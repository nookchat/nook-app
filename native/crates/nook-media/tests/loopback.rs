//! Two connections on this machine, one calling the other, with Opus going across.

use std::sync::Arc;
use std::time::{Duration, Instant};

use nook_media::audio::{Encoder, FRAME};
use nook_media::link::{self, Ice};
use parking_lot::Mutex;
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind};
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use tokio::sync::mpsc;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{PeerConnectionEventHandler, RTCIceCandidateInit, RTCPeerConnectionIceEvent, RTCSessionDescription};

struct Side {
    candidates: mpsc::UnboundedSender<RTCIceCandidateInit>,
    got: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Side {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(c) = event.candidate.to_json() {
            let _ = self.candidates.send(c);
        }
    }
    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let got = self.got.clone();
        tokio::spawn(async move {
            while let Some(ev) = track.poll().await {
                if let TrackRemoteEvent::OnRtpPacket(p) = ev {
                    if !p.payload.is_empty() {
                        *got.lock() += 1;
                    }
                }
            }
        });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn opus_crosses_a_call() {
    let ice = Ice { servers: vec![], relay_only: false };
    let (a_tx, mut a_rx) = mpsc::unbounded_channel();
    let (b_tx, mut b_rx) = mpsc::unbounded_channel();
    let got_b = Arc::new(Mutex::new(0));
    let a = link::connection(Arc::new(Side { candidates: a_tx, got: Arc::new(Mutex::new(0)) }), &ice).await.unwrap();
    let b = link::connection(Arc::new(Side { candidates: b_tx, got: got_b.clone() }), &ice).await.unwrap();

    let ssrc = 1234u32;
    let track = Arc::new(
        TrackLocalStaticSample::new(
            Instant::now(),
            MediaStreamTrack::new(
                "s".into(),
                "t".into(),
                "l".into(),
                RtpCodecKind::Audio,
                vec![RTCRtpEncodingParameters { rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() }, codec: link::opus_codec(), ..Default::default() }],
            ),
        )
        .unwrap(),
    );
    let tr = a
        .add_transceiver_from_track(track.clone() as Arc<dyn TrackLocal>, Some(RTCRtpTransceiverInit { direction: RTCRtpTransceiverDirection::Sendrecv, streams: vec![], send_encodings: vec![] }))
        .await
        .unwrap();
    let sender = tr.sender().await.unwrap().unwrap();
    a.add_transceiver_from_kind(RtpCodecKind::Video, Some(RTCRtpTransceiverInit { direction: RTCRtpTransceiverDirection::Recvonly, streams: vec![], send_encodings: vec![] })).await.unwrap();

    let offer = a.create_offer(None).await.unwrap();
    a.set_local_description(offer).await.unwrap();
    let sdp = a.local_description().await.unwrap().sdp;
    assert!(link::ask_for_best_sound(&sdp).contains(";maxaveragebitrate=128000\r\n"), "{sdp}");
    b.set_remote_description(RTCSessionDescription::offer(link::ask_for_best_sound(&sdp)).unwrap()).await.unwrap();
    let answer = b.create_answer(None).await.unwrap();
    b.set_local_description(answer).await.unwrap();
    let sdp = b.local_description().await.unwrap().sdp;
    a.set_remote_description(RTCSessionDescription::answer(link::ask_for_best_sound(&sdp)).unwrap()).await.unwrap();

    let (a2, b2) = (a.clone(), b.clone());
    tokio::spawn(async move {
        while let Some(c) = a_rx.recv().await {
            let _ = b2.add_ice_candidate(c).await;
        }
    });
    tokio::spawn(async move {
        while let Some(c) = b_rx.recv().await {
            let _ = a2.add_ice_candidate(c).await;
        }
    });

    let mut enc = Encoder::new().unwrap();
    let tone: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16).collect();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut pt = None;
    while Instant::now() < deadline && *got_b.lock() < 20 {
        if pt.is_none() {
            pt = sender.get_parameters().await.ok().and_then(|p| p.rtp_parameters.codecs.first().map(|c| c.payload_type));
        }
        if let Some(pt) = pt {
            let packet = enc.encode(&tone).unwrap();
            let _ = track.sample_writer(ssrc, pt).write_sample(&Sample { data: packet.into(), duration: Duration::from_millis(20), ..Sample::new(Instant::now()) }).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = *got_b.lock();
    assert!(got >= 20, "only {got} packets crossed");
}

struct Counted {
    candidates: mpsc::UnboundedSender<RTCIceCandidateInit>,
    audio: Arc<Mutex<usize>>,
    video: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Counted {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(c) = event.candidate.to_json() {
            let _ = self.candidates.send(c);
        }
    }
    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let got = if track.kind().await == RtpCodecKind::Audio { self.audio.clone() } else { self.video.clone() };
        tokio::spawn(async move {
            while let Some(ev) = track.poll().await {
                if let TrackRemoteEvent::OnRtpPacket(p) = ev {
                    if !p.payload.is_empty() {
                        *got.lock() += 1;
                    }
                }
            }
        });
    }
}

fn local(kind: RtpCodecKind, ssrc: u32) -> Arc<TrackLocalStaticSample> {
    let codec = if kind == RtpCodecKind::Audio { link::opus_codec() } else { link::h264_codec("42e01f") };
    Arc::new(
        TrackLocalStaticSample::new(
            Instant::now(),
            MediaStreamTrack::new("s".into(), format!("t{ssrc}"), "l".into(), kind, vec![RTCRtpEncodingParameters { rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() }, codec, ..Default::default() }]),
        )
        .unwrap(),
    )
}

/// As voice calls are set up now: the caller offers sound and a camera line, both ways; the
/// answerer puts its own on them. Sound and pictures cross both ways.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sound_and_camera_cross_both_ways() {
    use openh264::encoder::{BitRate, EncoderConfig, FrameRate, UsageType};
    use openh264::formats::{BgraSliceU8, YUVBuffer};
    let ice = Ice { servers: vec![], relay_only: false };
    let (a_tx, mut a_rx) = mpsc::unbounded_channel();
    let (b_tx, mut b_rx) = mpsc::unbounded_channel();
    let (a_audio, a_video, b_audio, b_video) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(0)), Arc::new(Mutex::new(0)), Arc::new(Mutex::new(0)));
    let a = link::connection(Arc::new(Counted { candidates: a_tx, audio: a_audio.clone(), video: a_video.clone() }), &ice).await.unwrap();
    let b = link::connection(Arc::new(Counted { candidates: b_tx, audio: b_audio.clone(), video: b_video.clone() }), &ice).await.unwrap();
    let both = |d| Some(RTCRtpTransceiverInit { direction: d, streams: vec![], send_encodings: vec![] });

    let (a_mic, a_cam) = (local(RtpCodecKind::Audio, 11), local(RtpCodecKind::Video, 12));
    let a_mic_tx = a.add_transceiver_from_track(a_mic.clone() as Arc<dyn TrackLocal>, both(RTCRtpTransceiverDirection::Sendrecv)).await.unwrap();
    let a_cam_tx = a.add_transceiver_from_track(a_cam.clone() as Arc<dyn TrackLocal>, both(RTCRtpTransceiverDirection::Sendrecv)).await.unwrap();
    let a_senders = (a_mic_tx.sender().await.unwrap().unwrap(), a_cam_tx.sender().await.unwrap().unwrap());

    let offer = a.create_offer(None).await.unwrap();
    a.set_local_description(offer).await.unwrap();
    let sdp = a.local_description().await.unwrap().sdp;
    assert!(sdp.contains("m=video"));
    b.set_remote_description(RTCSessionDescription::offer(link::ask_for_best_sound(&sdp)).unwrap()).await.unwrap();
    let (b_mic, b_cam) = (local(RtpCodecKind::Audio, 21), local(RtpCodecKind::Video, 22));
    let b_senders = (b.add_track(b_mic.clone() as Arc<dyn TrackLocal>).await.unwrap(), b.add_track(b_cam.clone() as Arc<dyn TrackLocal>).await.unwrap());
    let answer = b.create_answer(None).await.unwrap();
    b.set_local_description(answer).await.unwrap();
    let sdp = b.local_description().await.unwrap().sdp;
    assert_eq!(sdp.matches("m=").count(), 2, "the answer has the offer's two lines: {sdp}");
    a.set_remote_description(RTCSessionDescription::answer(link::ask_for_best_sound(&sdp)).unwrap()).await.unwrap();

    let (a2, b2) = (a.clone(), b.clone());
    tokio::spawn(async move {
        while let Some(c) = a_rx.recv().await {
            let _ = b2.add_ice_candidate(c).await;
        }
    });
    tokio::spawn(async move {
        while let Some(c) = b_rx.recv().await {
            let _ = a2.add_ice_candidate(c).await;
        }
    });

    let mut opus = Encoder::new().unwrap();
    let tone: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16).collect();
    let config = EncoderConfig::new().bitrate(BitRate::from_bps(600_000)).max_frame_rate(FrameRate::from_hz(24.0)).usage_type(UsageType::CameraVideoRealTime);
    let mut h264 = openh264::encoder::Encoder::with_api_config(openh264::OpenH264API::from_source(), config).unwrap();
    let picture = vec![128u8; 320 * 180 * 4];
    let deadline = Instant::now() + Duration::from_secs(20);
    let pt = |s: Arc<dyn webrtc::rtp_transceiver::RtpSender>| async move { s.get_parameters().await.ok().and_then(|p| p.rtp_parameters.codecs.first().map(|c| c.payload_type)) };
    let enough = || *a_audio.lock() >= 10 && *a_video.lock() >= 10 && *b_audio.lock() >= 10 && *b_video.lock() >= 10;
    while Instant::now() < deadline && !enough() {
        let sound = opus.encode(&tone).unwrap();
        h264.force_intra_frame();
        let unit = h264.encode(&YUVBuffer::from_bgra8_source(BgraSliceU8::new(&picture, (320, 180)))).unwrap().to_vec();
        for (track, ssrc, sender, data, ms) in [
            (&a_mic, 11, a_senders.0.clone(), sound.clone(), 20),
            (&a_cam, 12, a_senders.1.clone(), unit.clone(), 40),
            (&b_mic, 21, b_senders.0.clone(), sound.clone(), 20),
            (&b_cam, 22, b_senders.1.clone(), unit.clone(), 40),
        ] {
            if let Some(pt) = pt(sender).await {
                let _ = track.sample_writer(ssrc, pt).write_sample(&Sample { data: data.into(), duration: Duration::from_millis(ms), ..Sample::new(Instant::now()) }).await;
            }
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let got = (*a_audio.lock(), *a_video.lock(), *b_audio.lock(), *b_video.lock());
    assert!(enough(), "audio/video at the caller, audio/video at the answerer: {got:?}");
}
