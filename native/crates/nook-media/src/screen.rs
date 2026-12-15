//! Shared screens, as the web app sends them. The sharer offers a connection to each watcher who
//! says hello, sending only; the watcher only answers. Signals: hello, offer, answer, ice (with a
//! side, since two people can watch each other at once) and bye.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use nook_core::bytes::now_ms;
use nook_core::rt;
use nook_core::space::Space;
use once_cell::sync::Lazy;
use openh264::encoder::{BitRate, EncoderConfig, FrameRate, RateControlMode, UsageType};
use openh264::formats::{BgraSliceU8, YUVBuffer, YUVSource};
use openh264::OpenH264API;
use parking_lot::Mutex;
use rtc::media::io::sample_builder::SampleBuilder;
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtp::codec::h264::H264Packet;
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind};
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use serde_json::{json, Map, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{PeerConnection, PeerConnectionEventHandler, RTCIceCandidateInit, RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription};
use webrtc::rtp_transceiver::RtpSender;

use crate::audio::{self, Decoder};
use crate::limits::Screen;
use crate::link::{self, Ice};

/// At most this many watch your screen at once, as in the web app.
const MAX_WATCHERS: usize = 12;
const FRAME_RATE: f32 = 30.0;

static GENERATION: AtomicU64 = AtomicU64::new(1);
static FRAME_SEQ: AtomicU64 = AtomicU64::new(1);

/// A picture to draw: BGRA, as gpui wants it.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
    pub seq: u64,
}

type Wake = Arc<dyn Fn() + Send + Sync>;
static WAKE: Lazy<Mutex<Option<Wake>>> = Lazy::new(|| Mutex::new(None));

/// Called each time a new picture of a screen comes, so the window draws it.
pub fn on_picture(wake: impl Fn() + Send + Sync + 'static) {
    *WAKE.lock() = Some(Arc::new(wake));
}

pub(crate) fn wake() {
    let held = WAKE.lock().clone();
    if let Some(wake) = held {
        wake();
    }
}

/// How a stream goes: its picture's size, pictures a second, and kilobits a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamStats {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub kbps: f32,
}

/// Counts the pictures of a stream and their bytes over the last two seconds.
#[derive(Default)]
struct Meter {
    seen: std::collections::VecDeque<(Instant, usize)>,
    width: u32,
    height: u32,
}

const METER_WINDOW: Duration = Duration::from_secs(2);

impl Meter {
    fn note(&mut self, bytes: usize, width: u32, height: u32) {
        let now = Instant::now();
        self.seen.push_back((now, bytes));
        while self.seen.front().is_some_and(|(at, _)| now.duration_since(*at) > METER_WINDOW) {
            self.seen.pop_front();
        }
        self.width = width;
        self.height = height;
    }

    fn stats(&self) -> StreamStats {
        let now = Instant::now();
        let span = METER_WINDOW.as_secs_f32();
        let recent: Vec<usize> = self.seen.iter().filter(|(at, _)| now.duration_since(*at) <= METER_WINDOW).map(|(_, b)| *b).collect();
        let bytes: usize = recent.iter().sum();
        StreamStats { width: self.width, height: self.height, fps: recent.len() as f32 / span, kbps: bytes as f32 * 8.0 / 1000.0 / span }
    }
}

/// Your own screen as it goes out: one share at a time.
static OWN_METER: Lazy<Mutex<Meter>> = Lazy::new(|| Mutex::new(Meter::default()));
/// What your screen was captured at, before it was made smaller to send.
static CAPTURED: Lazy<Mutex<(u32, u32)>> = Lazy::new(|| Mutex::new((0, 0)));

/// One side of a screen connection: ours as watcher, or ours as sharer for one watcher.
struct Link {
    peer: String,
    generation: u64,
    pc: Arc<dyn PeerConnection>,
    remote_set: AtomicBool,
    pending: Mutex<Vec<RTCIceCandidateInit>>,
    live: AtomicBool,
    closed: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    picture: Mutex<Option<Picture>>,
    meter: Mutex<Meter>,
    /// The sharer's side only: the track the picture goes down.
    track: Option<(Arc<TrackLocalStaticSample>, u32)>,
    sender: Mutex<Option<Arc<dyn RtpSender>>>,
}

impl Link {
    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        for task in self.tasks.lock().drain(..) {
            task.abort();
        }
        if let Some(engine) = audio::running() {
            engine.remove_source(&format!("screen:{}", self.peer));
        }
        let pc = self.pc.clone();
        rt::spawn(async move {
            let _ = pc.close().await;
        });
    }

    async fn drain(&self) {
        let waiting: Vec<RTCIceCandidateInit> = std::mem::take(&mut *self.pending.lock());
        for candidate in waiting {
            let _ = self.pc.add_ice_candidate(candidate).await;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Watching,
    Sharing,
}

struct Handler {
    screens: Weak<ScreensInner>,
    peer: String,
    generation: u64,
    side: Side,
}

impl Handler {
    fn link(&self) -> Option<(Arc<ScreensInner>, Arc<Link>)> {
        let screens = self.screens.upgrade()?;
        let link = match self.side {
            Side::Watching => screens.watching.lock().get(&self.peer).cloned(),
            Side::Sharing => screens.host.lock().as_ref().and_then(|h| h.watchers.lock().get(&self.peer).cloned()),
        }?;
        (link.generation == self.generation).then_some((screens, link))
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        let Some((screens, _)) = self.link() else { return };
        let Ok(init) = event.candidate.to_json() else { return };
        let Ok(Value::Object(mut data)) = serde_json::to_value(&init) else { return };
        data.insert("side".into(), json!(if self.side == Side::Sharing { "host" } else { "viewer" }));
        screens.send("ice", &self.peer, Value::Object(data));
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let Some((screens, link)) = self.link() else { return };
        link.live.store(state == RTCPeerConnectionState::Connected, Ordering::SeqCst);
        if state == RTCPeerConnectionState::Failed {
            log::warn!("screen: the connection with {} failed", self.peer);
        }
        screens.tell();
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let Some((_, link)) = self.link() else { return };
        if self.side != Side::Watching {
            return;
        }
        let kind = track.kind().await;
        let weak = Arc::downgrade(&link);
        let peer = self.peer.clone();
        let task = if kind == RtpCodecKind::Video {
            rt::spawn(watch_video(track, weak))
        } else {
            rt::spawn(async move {
                let Some(engine) = audio::start().ok() else { return };
                let id = format!("screen:{peer}");
                engine.add_source(&id, 1.0);
                let Some(mut decoder) = Decoder::new() else { return };
                while let Some(event) = track.poll().await {
                    if let TrackRemoteEvent::OnRtpPacket(packet) = event {
                        let pcm = decoder.decode(&packet.payload);
                        if !pcm.is_empty() {
                            engine.push(&id, &pcm);
                        }
                    }
                }
            })
        };
        link.tasks.lock().push(task);
    }
}

/// Puts the pieces of each picture back together, decodes it, and keeps the newest to draw.
async fn watch_video(track: Arc<dyn TrackRemote>, link: Weak<Link>) {
    let ssrc = track.ssrcs().await.first().copied().unwrap_or(0);
    let mut builder = SampleBuilder::new(512, H264Packet::default(), 90_000);
    let Ok(mut decoder) = openh264::decoder::Decoder::new() else { return };
    let mut shown_any = false;
    let mut asked_at = Instant::now() - Duration::from_secs(10);
    let mut rgba: Vec<u8> = Vec::new();
    loop {
        // Until a picture shows, and now and then after, ask the sharer for a whole one.
        let ask_every = if shown_any { Duration::from_secs(10) } else { Duration::from_millis(1000) };
        if asked_at.elapsed() > ask_every {
            asked_at = Instant::now();
            let _ = track.write_rtcp(vec![Box::new(PictureLossIndication { sender_ssrc: 0, media_ssrc: ssrc })]).await;
        }
        let event = match tokio::time::timeout(Duration::from_millis(500), track.poll()).await {
            Ok(Some(e)) => e,
            Ok(None) => break,
            Err(_) => continue,
        };
        let TrackRemoteEvent::OnRtpPacket(packet) = event else { continue };
        builder.push(Instant::now(), packet);
        while let Some(sample) = builder.pop(Instant::now()) {
            let size = sample.data.len();
            let decoded = match decoder.decode(&sample.data) {
                Ok(Some(yuv)) => {
                    let (w, h) = yuv.dimensions();
                    rgba.resize(w * h * 4, 0);
                    yuv.write_rgba8(&mut rgba);
                    Some((w, h))
                }
                Ok(None) => None,
                Err(_) => {
                    // A gap the decoder cannot cross: ask for a whole picture again.
                    asked_at = Instant::now() - Duration::from_secs(10);
                    None
                }
            };
            let Some((w, h)) = decoded else { continue };
            let mut bgra = rgba.clone();
            for px in bgra.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            let Some(link) = link.upgrade() else { return };
            link.meter.lock().note(size, w as u32, h as u32);
            *link.picture.lock() = Some(Picture { width: w as u32, height: h as u32, bgra: Arc::new(bgra), seq: FRAME_SEQ.fetch_add(1, Ordering::SeqCst) });
            shown_any = true;
            wake();
        }
    }
}

/// Your own screen going out.
struct Host {
    stop: Arc<AtomicBool>,
    units: broadcast::Sender<(Bytes, Duration)>,
    want_key: Arc<AtomicBool>,
    watchers: Mutex<HashMap<String, Arc<Link>>>,
    since: i64,
    channel: Option<String>,
    preview: Arc<Mutex<Option<Picture>>>,
}

/// Turns captured pictures into what is sent: smaller, then H.264, and a preview now and then.
/// The same on every system; only where the pictures come from differs.
pub(crate) struct Feeder {
    pub(crate) stop: Arc<AtomicBool>,
    encoder: openh264::encoder::Encoder,
    /// What the encoder was made for.
    limit: Screen,
    units: broadcast::Sender<(Bytes, Duration)>,
    want_key: Arc<AtomicBool>,
    last: Option<Instant>,
    small: Vec<u8>,
    preview: Arc<Mutex<Option<Picture>>>,
    preview_at: Instant,
}

pub(crate) type GrabberFlags = (broadcast::Sender<(Bytes, Duration)>, Arc<AtomicBool>, Arc<Mutex<Option<Picture>>>, Arc<AtomicBool>);

/// An encoder for a screen as good as the space allows.
fn encoder_for(limit: Screen) -> anyhow::Result<openh264::encoder::Encoder> {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(limit.bitrate))
        .max_frame_rate(FrameRate::from_hz(FRAME_RATE))
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .skip_frames(true);
    Ok(openh264::encoder::Encoder::with_api_config(OpenH264API::from_source(), config)?)
}

/// Halves the picture (by whole steps) until it is no wider than the most.
/// `stride` is the bytes in one row of the source, which can be more than its width.
fn shrink(bgra: &[u8], w: usize, h: usize, stride: usize, most: usize, out: &mut Vec<u8>) -> (usize, usize) {
    let mut step = 1;
    while w / step > most {
        step += 1;
    }
    // Even sizes: H.264's colour is at half size.
    let (nw, nh) = ((w / step) & !1, (h / step) & !1);
    out.resize(nw * nh * 4, 0);
    for y in 0..nh {
        let src_row = y * step * stride;
        let dst_row = y * nw * 4;
        for x in 0..nw {
            let s = src_row + x * step * 4;
            let d = dst_row + x * 4;
            out[d..d + 4].copy_from_slice(&bgra[s..s + 4]);
        }
    }
    (nw, nh)
}

/// A number for a new picture, so the window knows it changed.
pub(crate) fn next_seq() -> u64 {
    FRAME_SEQ.fetch_add(1, Ordering::SeqCst)
}

impl Feeder {
    pub(crate) fn new(flags: GrabberFlags) -> anyhow::Result<Self> {
        let (units, want_key, preview, stop) = flags;
        // Software H.264 keeps up to 1080p; a space may ask for less.
        let limit = crate::limits::screen();
        let encoder = encoder_for(limit)?;
        Ok(Self { stop, encoder, limit, units, want_key, last: None, small: Vec::new(), preview, preview_at: Instant::now() - Duration::from_secs(1) })
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Whether a picture now would be sent: false while it is too soon after the last.
    pub(crate) fn due(&self) -> bool {
        !self.last.is_some_and(|l| l.elapsed() < Duration::from_secs_f32(1.0 / FRAME_RATE))
    }

    /// One captured picture, BGRA, `stride` bytes a row.
    pub(crate) fn feed(&mut self, bgra: &[u8], w: usize, h: usize, stride: usize) -> anyhow::Result<()> {
        let now = Instant::now();
        if !self.due() {
            return Ok(());
        }
        let since = self.last.map(|l| now - l).unwrap_or(Duration::from_millis(33));
        self.last = Some(now);
        *CAPTURED.lock() = (w as u32, h as u32);
        let limit = crate::limits::screen();
        if limit != self.limit {
            self.encoder = encoder_for(limit)?;
            self.limit = limit;
        }
        let (nw, nh) = shrink(bgra, w, h, stride, limit.width, &mut self.small);
        if nw < 16 || nh < 16 {
            return Ok(());
        }
        if self.preview_at.elapsed() > Duration::from_millis(100) {
            self.preview_at = now;
            *self.preview.lock() = Some(Picture { width: nw as u32, height: nh as u32, bgra: Arc::new(self.small.clone()), seq: FRAME_SEQ.fetch_add(1, Ordering::SeqCst) });
            wake();
        }
        if self.units.receiver_count() == 0 {
            return Ok(());
        }
        if self.want_key.swap(false, Ordering::SeqCst) {
            self.encoder.force_intra_frame();
        }
        let yuv = YUVBuffer::from_bgra8_source(BgraSliceU8::new(&self.small, (nw, nh)));
        let _ = yuv.dimensions();
        let encoded = self.encoder.encode(&yuv)?.to_vec();
        if !encoded.is_empty() {
            OWN_METER.lock().note(encoded.len(), nw as u32, nh as u32);
            let _ = self.units.send((Bytes::from(encoded), since));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod grab {
    use std::time::Duration;

    use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
    use windows_capture::frame::Frame as CapturedFrame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::graphics_capture_picker::GraphicsCapturePicker;
    use windows_capture::settings::{ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings};

    use super::{Feeder, GrabberFlags};
    use crate::sources::Target;

    struct Grabber {
        feeder: Feeder,
        flat: Vec<u8>,
    }

    /// Captures one screen or window until told to stop, on the thread it was picked on.
    fn capture<T: TryInto<windows_capture::settings::GraphicsCaptureItemType>>(item: T, flags: GrabberFlags) {
        let settings = Settings::new(
            item,
            CursorCaptureSettings::WithCursor,
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Custom(Duration::from_millis(16)),
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            flags,
        );
        if let Err(e) = Grabber::start(settings) {
            log::warn!("screen: the capture stopped: {e}");
        }
    }

    impl GraphicsCaptureApiHandler for Grabber {
        type Flags = GrabberFlags;
        type Error = anyhow::Error;

        fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
            Ok(Self { feeder: Feeder::new(ctx.flags)?, flat: Vec::new() })
        }

        fn on_frame_arrived(&mut self, frame: &mut CapturedFrame, control: InternalCaptureControl) -> Result<(), Self::Error> {
            if self.feeder.stopped() {
                control.stop();
                return Ok(());
            }
            if !self.feeder.due() {
                return Ok(());
            }
            let (w, h) = (frame.width() as usize, frame.height() as usize);
            let buffer = frame.buffer()?;
            let raw = buffer.as_nopadding_buffer(&mut self.flat);
            self.feeder.feed(raw, w, h, w * 4)
        }

        fn on_closed(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    /// Runs on its own thread: says through `told` whether it started, then captures until stopped.
    pub(super) fn run(target: Option<Target>, flags: GrabberFlags, told: std::sync::mpsc::Sender<Result<bool, String>>) {
        let target = if std::env::var("NOOK_TEST_SHARE_PRIMARY").is_ok() {
            match windows_capture::monitor::Monitor::primary() {
                Ok(m) => Some(Target::Screen(m.as_raw_hmonitor() as isize)),
                Err(_) => {
                    let _ = told.send(Err("No screen.".into()));
                    return;
                }
            }
        } else {
            target
        };
        match target {
            Some(Target::Screen(handle)) => {
                let _ = told.send(Ok(true));
                capture(windows_capture::monitor::Monitor::from_raw_hmonitor(handle as _), flags);
            }
            Some(Target::Window(handle)) => {
                let window = windows_capture::window::Window::from_raw_hwnd(handle as _);
                if !window.is_valid() {
                    let _ = told.send(Err("That window has closed.".into()));
                    return;
                }
                let _ = told.send(Ok(true));
                capture(window, flags);
            }
            None => {
                let picked = match GraphicsCapturePicker::pick_item() {
                    Ok(Some(item)) => item,
                    Ok(None) => {
                        let _ = told.send(Ok(false));
                        return;
                    }
                    Err(e) => {
                        let _ = told.send(Err(format!("The screen picker did not open: {e}")));
                        return;
                    }
                };
                let _ = told.send(Ok(true));
                capture(picked, flags);
            }
        }
    }
}

#[cfg(not(windows))]
mod grab {
    pub(super) fn run(_: Option<crate::sources::Target>, _: super::GrabberFlags, told: std::sync::mpsc::Sender<Result<bool, String>>) {
        let _ = told.send(Err("Sharing your screen is not in this app yet.".into()));
    }
}

pub(crate) struct ScreensInner {
    room: String,
    self_id: String,
    space: Weak<Space>,
    watching: Mutex<HashMap<String, Arc<Link>>>,
    host: Mutex<Option<Arc<Host>>>,
    ice: Mutex<Option<(Ice, Instant)>>,
    me: Weak<ScreensInner>,
}

/// The screens of one space: the ones you watch and your own.
#[derive(Clone)]
pub struct Screens(pub(crate) Arc<ScreensInner>);

impl Screens {
    pub(crate) fn new(space: &Arc<Space>) -> Self {
        Self(Arc::new_cyclic(|me| ScreensInner {
            room: space.room.id.clone(),
            self_id: space.self_id.clone(),
            space: Arc::downgrade(space),
            watching: Mutex::new(HashMap::new()),
            host: Mutex::new(None),
            ice: Mutex::new(None),
            me: me.clone(),
        }))
    }

    /// Sessions sharing a screen here, by what they say, with where (their voice channel, or "").
    pub fn sharers(&self) -> Vec<(String, String)> {
        let Some(space) = self.0.space.upgrade() else { return Vec::new() };
        let presence = space.presence.lock();
        let mut out: Vec<(String, String)> = presence
            .values()
            .filter(|env| env.from != self.0.self_id)
            .filter_map(|env| {
                let data = env.data_object();
                match data.get("sharing")? {
                    Value::Bool(true) => Some((env.from.clone(), String::new())),
                    Value::String(c) => Some((env.from.clone(), nook_core::clean::clean_channel(c))),
                    _ => None,
                }
            })
            .collect();
        out.sort();
        out
    }

    pub fn watching(&self) -> Vec<String> {
        let mut out: Vec<String> = self.0.watching.lock().keys().cloned().collect();
        out.sort();
        out
    }

    pub fn is_watching(&self, sharer: &str) -> bool {
        self.0.watching.lock().contains_key(sharer)
    }

    /// The newest picture of a screen you watch, or of your own.
    pub fn picture(&self, sharer: &str) -> Option<Picture> {
        if sharer == self.0.self_id {
            return self.0.host.lock().as_ref().and_then(|h| h.preview.lock().clone());
        }
        self.0.watching.lock().get(sharer).and_then(|l| l.picture.lock().clone())
    }

    /// How a stream you watch comes in.
    pub fn stats(&self, sharer: &str) -> Option<StreamStats> {
        let link = self.0.watching.lock().get(sharer).cloned();
        link.map(|link| link.meter.lock().stats())
    }

    /// How your own screen goes out, and what it was captured at.
    pub fn own_stats(&self) -> (StreamStats, (u32, u32)) {
        (OWN_METER.lock().stats(), *CAPTURED.lock())
    }

    pub fn sharing(&self) -> bool {
        self.0.host.lock().is_some()
    }

    pub fn watcher_count(&self) -> usize {
        self.0.host.lock().as_ref().map(|h| h.watchers.lock().len()).unwrap_or(0)
    }

    /// Starts watching somebody's screen: says hello, and their app offers a connection.
    pub fn watch(&self, sharer: &str) {
        let inner = self.0.clone();
        let sharer = sharer.to_string();
        rt::spawn(async move {
            let generation = GENERATION.fetch_add(1, Ordering::SeqCst);
            let handler = Arc::new(Handler { screens: inner.me.clone(), peer: sharer.clone(), generation, side: Side::Watching });
            let ice = inner.ice().await;
            let pc = match link::connection(handler, &ice).await {
                Ok(pc) => pc,
                Err(err) => {
                    log::warn!("screen: no connection to watch with: {err}");
                    return;
                }
            };
            let link = Arc::new(Link {
                peer: sharer.clone(),
                generation,
                pc,
                remote_set: AtomicBool::new(false),
                pending: Mutex::new(Vec::new()),
                live: AtomicBool::new(false),
                closed: AtomicBool::new(false),
                tasks: Mutex::new(Vec::new()),
                picture: Mutex::new(None),
                meter: Mutex::new(Meter::default()),
                track: None,
                sender: Mutex::new(None),
            });
            if let Some(old) = inner.watching.lock().insert(sharer.clone(), link) {
                old.close();
            }
            inner.send("hello", &sharer, Value::Null);
            inner.announce();
        });
    }

    pub fn stop_watching(&self, sharer: &str) {
        let taken = self.0.watching.lock().remove(sharer);
        if let Some(link) = taken {
            link.close();
        }
        self.0.announce();
    }

    pub fn stop_watching_all(&self) {
        let all: Vec<Arc<Link>> = self.0.watching.lock().drain().map(|(_, l)| l).collect();
        for link in all {
            link.close();
        }
        self.0.announce();
    }

    /// Asks Windows which screen or window to share, then shares it. Blocks while the picker is
    /// open: call it off the drawing thread. Ok(false) when the picker was closed.
    pub fn share(&self, channel: Option<String>) -> Result<bool, String> {
        self.share_target(channel, None)
    }

    /// Shares one screen or window, or with None asks Windows which.
    pub fn share_target(&self, channel: Option<String>, target: Option<crate::sources::Target>) -> Result<bool, String> {
        if self.sharing() {
            return Ok(true);
        }
        let (units, _) = broadcast::channel(8);
        let want_key = Arc::new(AtomicBool::new(true));
        let preview = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (told, answer) = std::sync::mpsc::channel::<Result<bool, String>>();
        let flags = (units.clone(), want_key.clone(), preview.clone(), stop.clone());
        // The picked item stays on the thread that picked it: the capture runs there too.
        std::thread::Builder::new()
            .name("nook-screen".into())
            .spawn(move || grab::run(target, flags, told))
            .map_err(|e| e.to_string())?;
        if !answer.recv().map_err(|_| "The screen picker went away.".to_string())?? {
            return Ok(false);
        }
        *self.0.host.lock() = Some(Arc::new(Host { stop, units, want_key, watchers: Mutex::new(HashMap::new()), since: now_ms(), channel, preview }));
        self.0.announce();
        Ok(true)
    }

    pub fn stop_sharing(&self) {
        let Some(host) = self.0.host.lock().take() else { return };
        for (peer, link) in host.watchers.lock().drain() {
            link.close();
            self.0.send("bye", &peer, Value::Null);
        }
        host.stop.store(true, Ordering::SeqCst);
        self.0.announce();
    }

    /// You left a voice channel: your share in it ends, and so do the ones in it that you watch. A
    /// share started outside any call goes on.
    pub fn leave_call(&self, channel: &str) {
        let mine = self.0.host.lock().as_ref().is_some_and(|h| h.channel.as_deref() == Some(channel));
        if mine {
            self.stop_sharing();
        }
        for (sharer, at) in self.sharers() {
            if at == channel && self.is_watching(&sharer) {
                self.stop_watching(&sharer);
            }
        }
    }

    /// What the screens add to each announce.
    pub fn extras(&self) -> Map<String, Value> {
        let mut out = Map::new();
        if let Some(host) = self.0.host.lock().as_ref() {
            out.insert("sharing".into(), host.channel.clone().map(Value::String).unwrap_or(Value::Bool(true)));
            out.insert("sharingFor".into(), json!((now_ms() - host.since).max(0)));
        }
        let watching = self.watching();
        if !watching.is_empty() {
            out.insert("watching".into(), json!(watching));
        }
        out
    }

    pub(crate) fn handle(&self, env: &nook_core::envelope::Envelope) {
        let inner = &self.0;
        match env.kind.as_str() {
            "hello" => {
                let Some(host) = inner.host.lock().clone() else { return };
                if !host.watchers.lock().contains_key(&env.from) && host.watchers.lock().len() >= MAX_WATCHERS {
                    return;
                }
                if !inner.may_watch(&env.from, host.channel.as_deref()) {
                    return;
                }
                let taken = host.watchers.lock().remove(&env.from);
                if let Some(old) = taken {
                    old.close();
                }
                let me = inner.clone();
                let peer = env.from.clone();
                rt::spawn(async move {
                    if let Err(err) = me.offer_to(&host, &peer).await {
                        log::warn!("screen: could not offer to {peer}: {err}");
                    }
                    me.tell();
                });
            }
            "offer" => {
                // Only a session we asked to watch can put a picture here.
                let Some(link) = inner.watching.lock().get(&env.from).cloned() else { return };
                let Some(sdp) = env.data_object().get("sdp").and_then(Value::as_str).map(str::to_string) else { return };
                let me = inner.clone();
                let peer = env.from.clone();
                rt::spawn(async move {
                    let answered = async {
                        link.pc.set_remote_description(RTCSessionDescription::offer(sdp)?).await?;
                        link.remote_set.store(true, Ordering::SeqCst);
                        link.drain().await;
                        let answer = link.pc.create_answer(None).await?;
                        link.pc.set_local_description(answer).await?;
                        anyhow::Ok(link.pc.local_description().await.map(|d| d.sdp).unwrap_or_default())
                    };
                    match answered.await {
                        Ok(sdp) => me.send("answer", &peer, json!({ "sdp": sdp, "type": "answer" })),
                        Err(err) => log::warn!("screen: could not answer {peer}: {err}"),
                    }
                });
            }
            "answer" => {
                let Some(link) = inner.host.lock().as_ref().and_then(|h| h.watchers.lock().get(&env.from).cloned()) else { return };
                let Some(sdp) = env.data_object().get("sdp").and_then(Value::as_str).map(str::to_string) else { return };
                let host = inner.host.lock().clone();
                rt::spawn(async move {
                    let Ok(desc) = RTCSessionDescription::answer(sdp) else { return };
                    if link.pc.set_remote_description(desc).await.is_ok() {
                        link.remote_set.store(true, Ordering::SeqCst);
                        link.drain().await;
                        if let Some(host) = host {
                            host.want_key.store(true, Ordering::SeqCst);
                        }
                    }
                });
            }
            "ice" => {
                let data = env.data_object();
                let side = data.get("side").and_then(Value::as_str).unwrap_or("");
                let as_watcher = inner.host.lock().as_ref().and_then(|h| h.watchers.lock().get(&env.from).cloned());
                let as_viewer = inner.watching.lock().get(&env.from).cloned();
                let link = match side {
                    "host" => as_viewer,
                    "viewer" => as_watcher,
                    _ => as_watcher.or(as_viewer),
                };
                let Some(link) = link else { return };
                let mut data = data;
                data.remove("side");
                let Ok(candidate) = serde_json::from_value::<RTCIceCandidateInit>(Value::Object(data)) else { return };
                if !link.remote_set.load(Ordering::SeqCst) {
                    link.pending.lock().push(candidate);
                    return;
                }
                rt::spawn(async move {
                    let _ = link.pc.add_ice_candidate(candidate).await;
                });
            }
            "bye" => {
                let taken = inner.watching.lock().remove(&env.from);
                if let Some(link) = taken {
                    link.close();
                }
                let taken = inner.host.lock().clone();
                if let Some(host) = taken {
                    let taken = host.watchers.lock().remove(&env.from);
                    if let Some(link) = taken {
                        link.close();
                    }
                }
                inner.tell();
            }
            "announce" => {
                // A sharer who stopped: the picture of them goes.
                let still = env.data_object().get("sharing").is_some_and(|s| !s.is_null() && *s != Value::Bool(false));
                if !still {
                    let taken = inner.watching.lock().remove(&env.from);
                    if let Some(link) = taken {
                        link.close();
                        inner.tell();
                    }
                }
            }
            _ => {}
        }
    }

    pub fn stop(&self) {
        self.stop_sharing();
        let all: Vec<Arc<Link>> = self.0.watching.lock().drain().map(|(_, l)| l).collect();
        for link in all {
            link.close();
        }
    }
}

impl ScreensInner {
    fn tell(&self) {
        nook_core::notice::space(&self.room, nook_core::notice::SpaceNotice::Voice);
        wake();
    }

    fn send(&self, kind: &str, to: &str, data: Value) {
        if let Some(space) = self.space.upgrade() {
            space.bus.send(kind, Some(to), if data.is_null() { None } else { Some(data) });
        }
    }

    fn announce(&self) {
        if let Some(space) = self.space.upgrade() {
            space.announce();
        }
        self.tell();
    }

    async fn ice(&self) -> Ice {
        let held = self.ice.lock().clone();
        if let Some((ice, _)) = held.as_ref().filter(|(_, since)| since.elapsed() < link::ICE_FRESH) {
            return ice.clone();
        }
        let server = self.space.upgrade().map(|s| s.server.clone()).unwrap_or_default();
        // No answer is not kept: the next one to watch asks again.
        let Some(ice) = link::fetch_ice(&server).await else {
            return held.map(|(ice, _)| ice).unwrap_or_else(|| link::without_answer(&server));
        };
        *self.ice.lock() = Some((ice.clone(), Instant::now()));
        ice
    }

    /// Somebody not removed, who may go in the voice channel it is shared from.
    fn may_watch(&self, session: &str, channel: Option<&str>) -> bool {
        let Some(space) = self.space.upgrade() else { return false };
        let key = space.key_of(session);
        let chat = space.chat.lock();
        if chat.log.authority().is_kicked(&key) {
            return false;
        }
        match channel {
            None => true,
            Some(c) if nook_core::space::is_call_channel(c) => space.call().is_some_and(|call| call.with == key),
            Some(c) => chat.log.may_enter(&key, c, true),
        }
    }

    async fn offer_to(&self, host: &Arc<Host>, peer: &str) -> anyhow::Result<()> {
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst);
        let handler = Arc::new(Handler { screens: self.me.clone(), peer: peer.to_string(), generation, side: Side::Sharing });
        let ice = self.ice().await;
        let pc = link::connection(handler, &ice).await?;
        let ssrc: u32 = rand::random();
        let track = Arc::new(TrackLocalStaticSample::new(
            Instant::now(),
            MediaStreamTrack::new(
                format!("screen-{}", self.self_id),
                format!("screen-{}", rand::random::<u32>()),
                "screen".into(),
                RtpCodecKind::Video,
                vec![RTCRtpEncodingParameters { rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() }, codec: link::h264_codec("42e01f"), ..Default::default() }],
            ),
        )?);
        let link = Arc::new(Link {
            peer: peer.to_string(),
            generation,
            pc: pc.clone(),
            remote_set: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
            live: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
            picture: Mutex::new(None),
            meter: Mutex::new(Meter::default()),
            track: Some((track.clone(), ssrc)),
            sender: Mutex::new(None),
        });
        host.watchers.lock().insert(peer.to_string(), link.clone());
        let transceiver = pc
            .add_transceiver_from_track(track.clone() as Arc<dyn TrackLocal>, Some(RTCRtpTransceiverInit { direction: RTCRtpTransceiverDirection::Sendonly, streams: vec![], send_encodings: vec![] }))
            .await?;
        *link.sender.lock() = transceiver.sender().await?;

        // The pictures go down this link once a codec is agreed, starting from a whole one.
        let mut units = host.units.subscribe();
        let want_key = host.want_key.clone();
        let weak = Arc::downgrade(&link);
        let feeding = rt::spawn(async move {
            let mut payload_type: Option<u8> = None;
            loop {
                let (unit, duration) = match units.recv().await {
                    Ok(u) => u,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        want_key.store(true, Ordering::SeqCst);
                        continue;
                    }
                    Err(_) => break,
                };
                let Some(link) = weak.upgrade() else { break };
                if link.closed.load(Ordering::SeqCst) {
                    break;
                }
                if payload_type.is_none() {
                    let sender = link.sender.lock().clone();
                    if let Some(sender) = sender {
                        if let Ok(params) = sender.get_parameters().await {
                            payload_type = params.rtp_parameters.codecs.first().map(|c| c.payload_type);
                            if payload_type.is_some() {
                                want_key.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
                let (Some(pt), Some((track, ssrc))) = (payload_type, link.track.clone()) else { continue };
                let sample = Sample { data: unit, duration, ..Sample::new(Instant::now()) };
                let _ = track.sample_writer(ssrc, pt).write_sample(&sample).await;
            }
        });
        link.tasks.lock().push(feeding);
        // Every few seconds a whole picture, so a watcher who lost some catches up.
        let want_key = host.want_key.clone();
        let weak = Arc::downgrade(&link);
        link.tasks.lock().push(rt::spawn(async move {
            loop {
                rt::sleep(3000).await;
                if weak.upgrade().is_none_or(|l| l.closed.load(Ordering::SeqCst)) {
                    break;
                }
                want_key.store(true, Ordering::SeqCst);
            }
        }));

        let offer = pc.create_offer(None).await?;
        pc.set_local_description(offer).await?;
        let sdp = pc.local_description().await.map(|d| d.sdp).unwrap_or_default();
        self.send("offer", peer, json!({ "sdp": sdp, "type": "offer" }));
        Ok(())
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;

    #[test]
    fn counts_pictures_and_bits_over_two_seconds() {
        let mut meter = Meter::default();
        for _ in 0..60 {
            meter.note(5_000, 1920, 1080);
        }
        let s = meter.stats();
        assert_eq!((s.width, s.height), (1920, 1080));
        assert_eq!(s.fps, 30.0);
        assert_eq!(s.kbps, 1200.0);
    }

    #[test]
    fn nothing_seen_is_nothing() {
        assert_eq!(Meter::default().stats(), StreamStats::default());
    }
}
