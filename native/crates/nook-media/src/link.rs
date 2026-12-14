//! What every WebRTC connection here starts from: the codecs the web app speaks, its STUN
//! servers or the ones a server hands out, and the sockets.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MIME_TYPE_OPUS};
use rtc::rtp_transceiver::rtp_sender::{RTCPFeedback, RTCRtpCodec, RTCRtpCodecParameters, RtpCodecKind};
use serde_json::Value;
use webrtc::peer_connection::{
    register_default_interceptors, MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCBundlePolicy, RTCConfigurationBuilder, RTCIceServer, RTCIceTransportPolicy,
    Registry,
};

pub const OPUS_PT: u8 = 111;
pub const H264_PT: u8 = 102;
/// A server that has not named its relays by now is not waited for.
const ANSWER: Duration = Duration::from_secs(4);

pub fn opus_codec() -> RTCRtpCodec {
    RTCRtpCodec { mime_type: MIME_TYPE_OPUS.to_owned(), clock_rate: 48_000, channels: 2, sdp_fmtp_line: "minptime=10;useinbandfec=1".to_owned(), rtcp_feedback: vec![] }
}

/// Asks whoever reads this offer or answer to send voices at their best. A browser keeps to about
/// 32kbps unless the other side names a figure. Put in the words sent and not in the codec above,
/// as an answer repeats the codec of the offer.
pub fn ask_for_best_sound(sdp: &str) -> String {
    let opus: Vec<&str> = sdp.lines().filter_map(|l| l.strip_prefix("a=rtpmap:")?.split_once(' ')).filter(|(_, codec)| codec.to_ascii_lowercase().starts_with("opus/")).map(|(pt, _)| pt).collect();
    let mut out = String::with_capacity(sdp.len() + 64);
    for line in sdp.lines() {
        out.push_str(line);
        let ours = line.strip_prefix("a=fmtp:").and_then(|l| l.split_once(' ')).is_some_and(|(pt, _)| opus.contains(&pt));
        if ours && !line.contains("maxaveragebitrate") {
            out.push_str(&format!(";maxaveragebitrate={}", crate::limits::voice_bitrate()));
        }
        out.push_str("\r\n");
    }
    out
}

fn feedback() -> Vec<RTCPFeedback> {
    [("goog-remb", ""), ("ccm", "fir"), ("nack", ""), ("nack", "pli")].into_iter().map(|(typ, parameter)| RTCPFeedback { typ: typ.into(), parameter: parameter.into() }).collect()
}

/// H.264 as browsers send it without hardware: constrained baseline, the kind OpenH264 reads.
pub fn h264_codec(profile: &str) -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: MIME_TYPE_H264.to_owned(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: format!("level-asymmetry-allowed=1;packetization-mode=1;profile-level-id={profile}"),
        rtcp_feedback: feedback(),
    }
}

fn media_engine() -> anyhow::Result<MediaEngine> {
    let mut engine = MediaEngine::default();
    engine.register_codec(RTCRtpCodecParameters { rtp_codec: opus_codec(), payload_type: OPUS_PT, ..Default::default() }, RtpCodecKind::Audio)?;
    engine.register_codec(RTCRtpCodecParameters { rtp_codec: h264_codec("42e01f"), payload_type: H264_PT, ..Default::default() }, RtpCodecKind::Video)?;
    engine.register_codec(RTCRtpCodecParameters { rtp_codec: h264_codec("42001f"), payload_type: 127, ..Default::default() }, RtpCodecKind::Video)?;
    Ok(engine)
}

#[derive(Clone, Default)]
pub struct Ice {
    pub servers: Vec<RTCIceServer>,
    pub relay_only: bool,
}

fn default_ice() -> Vec<RTCIceServer> {
    vec![
        RTCIceServer { urls: vec!["stun:stun.l.google.com:19302".into(), "stun:stun1.l.google.com:19302".into()], ..Default::default() },
        RTCIceServer { urls: vec!["stun:stun.cloudflare.com:3478".into()], ..Default::default() },
    ]
}

/// The relays a server hands out, as the web app asks for them. A server with relays answers
/// STUN too, and then nobody else hears where calls come from.
/// None when the server did not answer.
pub async fn fetch_ice(server: &str) -> Option<Ice> {
    let got = ask_ice(server).await;
    if let Some(ice) = &got {
        RELAY_ONLY.lock().insert(server.to_string(), ice.relay_only);
    }
    got
}

/// What to call with when the server does not answer. One that had every call go through its
/// relays is taken at its word still: without them the call waits, it does not go around them.
pub fn without_answer(server: &str) -> Ice {
    Ice { servers: Vec::new(), relay_only: RELAY_ONLY.lock().get(server).copied().unwrap_or(false) }
}

static RELAY_ONLY: Lazy<Mutex<HashMap<String, bool>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// How long relays are used before they are asked for again: what they let in runs out.
pub const ICE_FRESH: Duration = Duration::from_secs(30 * 60);

async fn ask_ice(server: &str) -> Option<Ice> {
    let url = format!("{}/api/v1/ice", server.trim_end_matches('/'));
    // A call waits for this: one without relays beats one that comes a minute late.
    let asked = tokio::time::timeout(ANSWER, nook_core::files::fetch_bytes(&url, 64 * 1024)).await;
    let Ok(Ok(bytes)) = asked else { return None };
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else { return None };
    let servers: Vec<RTCIceServer> = body
        .get("iceServers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    let urls = match s.get("urls")? {
                        Value::String(one) => vec![one.clone()],
                        Value::Array(many) => many.iter().filter_map(|u| u.as_str().map(str::to_string)).collect(),
                        _ => return None,
                    };
                    Some(RTCIceServer {
                        urls,
                        username: s.get("username").and_then(Value::as_str).unwrap_or("").into(),
                        credential: s.get("credential").and_then(Value::as_str).unwrap_or("").into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let relay_only = body.get("relayOnly").and_then(Value::as_bool).unwrap_or(false) && !servers.is_empty();
    Some(Ice { servers, relay_only })
}

pub async fn connection(handler: Arc<dyn PeerConnectionEventHandler>, ice: &Ice) -> anyhow::Result<Arc<dyn PeerConnection>> {
    let mut engine = media_engine()?;
    let registry = register_default_interceptors(Registry::new(), &mut engine)?;
    let servers = if ice.servers.is_empty() { default_ice() } else { ice.servers.clone() };
    let mut config = RTCConfigurationBuilder::new().with_ice_servers(servers).with_bundle_policy(RTCBundlePolicy::MaxBundle);
    if ice.relay_only {
        config = config.with_ice_transport_policy(RTCIceTransportPolicy::Relay);
    }
    let pc = PeerConnectionBuilder::new()
        .with_configuration(config.build())
        .with_media_engine(engine)
        .with_interceptor_registry(registry)
        .with_handler(handler)
        .with_udp_addrs(vec!["0.0.0.0:0"])
        .build()
        .await?;
    Ok(Arc::new(pc))
}
