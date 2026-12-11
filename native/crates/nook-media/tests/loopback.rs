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
    b.set_remote_description(RTCSessionDescription::offer(sdp).unwrap()).await.unwrap();
    let answer = b.create_answer(None).await.unwrap();
    b.set_local_description(answer).await.unwrap();
    let sdp = b.local_description().await.unwrap().sdp;
    a.set_remote_description(RTCSessionDescription::answer(sdp).unwrap()).await.unwrap();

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
