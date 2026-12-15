//! Voice channels, as the web app runs them: each person in the channel calls each other person
//! straight, the smaller session id calling. Signals go through the space (voffer, vanswer,
//! vice), so the web, phone and desktop apps all hear each other.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use nook_core::bytes::now_ms;
use nook_core::clean::clean_channel;
use nook_core::envelope::Envelope;
use nook_core::notice::{self, SpaceNotice};
use nook_core::rt;
use nook_core::space::{Space, VoiceLink};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind};
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use serde_json::{json, Map, Value};
use tokio::task::JoinHandle;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{PeerConnection, PeerConnectionEventHandler, RTCIceCandidateInit, RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription};
use webrtc::rtp_transceiver::RtpSender;

use crate::audio::{self, Decoder};
use crate::link::{self, Ice};

/// Others in one voice channel at once: each sends sound straight to each.
const MAX_CALLS: usize = 48;
const RETRY_MS: u64 = 5000;
const STALE_CALL: Duration = Duration::from_secs(8);
/// Addresses wait this long for the call they are for, from no more people than this.
const EARLY_FOR: Duration = Duration::from_secs(20);
const MOST_EARLY: usize = 64;

static VOICES: Lazy<Mutex<HashMap<String, Arc<Voice>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// Gives a space its voice. Call once per space when it starts.
pub fn attach(space: &Arc<Space>) -> Arc<Voice> {
    if let Some(had) = VOICES.lock().get(&space.self_id).cloned() {
        return had;
    }
    let voice = Arc::new_cyclic(|me| Voice { room: space.room.id.clone(), self_id: space.self_id.clone(), space: Arc::downgrade(space), state: Mutex::new(State::default()), screens: crate::screen::Screens::new(space), me: me.clone() });
    *space.voice.lock() = Some(voice.clone() as Arc<dyn VoiceLink>);
    // What the space heard before voice was there.
    let heard: Vec<Envelope> = space.presence.lock().values().cloned().collect();
    for env in heard {
        voice.note_announce(&env);
    }
    VOICES.lock().insert(space.self_id.clone(), voice.clone());
    voice
}

/// Each space's voice, by its session here.
pub fn voice_of(room: &str) -> Option<Arc<Voice>> {
    VOICES.lock().values().find(|v| v.room == room).cloned()
}

/// The space this device is in voice in, if any.
pub fn in_voice() -> Option<(String, String)> {
    VOICES.lock().values().find_map(|v| v.channel().map(|c| (v.room.clone(), c)))
}

#[derive(Default)]
struct State {
    channel: Option<String>,
    muted: bool,
    deafened: bool,
    muted_before_deaf: bool,
    since: i64,
    /// Where each session says it stands.
    standing: HashMap<String, String>,
    calls: HashMap<String, Arc<Call>>,
    failed: HashSet<String>,
    retry: Option<JoinHandle<()>>,
    ice: Option<(Ice, Instant)>,
    early: Early,
    /// Sessions in voice that say their camera is on.
    filming: HashSet<String>,
}

/// The addresses somebody can be reached at that come before there is a call to give them to: they
/// can overtake the offer they belong to, and answering an offer takes a moment. Without them the
/// two sides find each other late, or not at all.
#[derive(Default)]
struct Early {
    held: HashMap<String, (Instant, Vec<RTCIceCandidateInit>)>,
    /// Whose offer is being answered: what they send is for that call, not for one before it.
    answering: HashSet<String>,
}

impl Early {
    fn hold(&mut self, peer: &str, candidate: RTCIceCandidateInit) {
        self.held.retain(|_, (since, _)| since.elapsed() < EARLY_FOR);
        if !self.held.contains_key(peer) && self.held.len() >= MOST_EARLY {
            return;
        }
        let (_, list) = self.held.entry(peer.to_string()).or_insert_with(|| (Instant::now(), Vec::new()));
        if list.len() < MOST_EARLY {
            list.push(candidate);
        }
    }

    /// The call is there: what waited for it.
    fn take(&mut self, peer: &str) -> Vec<RTCIceCandidateInit> {
        self.answering.remove(peer);
        self.held.remove(peer).filter(|(since, _)| since.elapsed() < EARLY_FOR).map(|(_, list)| list).unwrap_or_default()
    }
}

pub struct Voice {
    pub room: String,
    /// The screens shared here: the ones you watch, and yours.
    pub screens: crate::screen::Screens,
    self_id: String,
    space: Weak<Space>,
    state: Mutex<State>,
    me: Weak<Voice>,
}

struct Call {
    peer: String,
    generation: u64,
    pc: Arc<dyn PeerConnection>,
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    sender: Mutex<Option<Arc<dyn RtpSender>>>,
    /// The line for your camera, there from the start so turning it on needs no new handshake.
    camera: Arc<TrackLocalStaticSample>,
    camera_ssrc: u32,
    camera_sender: Mutex<Option<Arc<dyn RtpSender>>>,
    /// The newest picture from their camera.
    picture: Arc<Mutex<Option<crate::screen::Picture>>>,
    remote_set: AtomicBool,
    pending: Mutex<Vec<RTCIceCandidateInit>>,
    /// Our own addresses, held until the offer or answer they belong to has gone. None after.
    unsent: Mutex<Option<Vec<Value>>>,
    live: AtomicBool,
    started: Instant,
    closed: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Call {
    fn stale(&self) -> bool {
        !self.live.load(Ordering::SeqCst) && self.started.elapsed() > STALE_CALL
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.live.store(false, Ordering::SeqCst);
        for task in self.tasks.lock().drain(..) {
            task.abort();
        }
        if let Some(engine) = audio::running() {
            engine.remove_source(&self.peer);
        }
        let pc = self.pc.clone();
        rt::spawn(async move {
            let _ = pc.close().await;
        });
    }

    /// The other side is known: their addresses can be used, the ones that waited first.
    async fn drain(&self) {
        let waiting: Vec<RTCIceCandidateInit> = {
            let mut pending = self.pending.lock();
            self.remote_set.store(true, Ordering::SeqCst);
            std::mem::take(&mut *pending)
        };
        for candidate in waiting {
            let _ = self.pc.add_ice_candidate(candidate).await;
        }
    }
}

struct Handler {
    voice: Weak<Voice>,
    peer: String,
    generation: u64,
}

impl Handler {
    fn call(&self) -> Option<(Arc<Voice>, Arc<Call>)> {
        let voice = self.voice.upgrade()?;
        let call = voice.state.lock().calls.get(&self.peer).cloned()?;
        (call.generation == self.generation).then_some((voice, call))
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        let Some((voice, call)) = self.call() else { return };
        let Ok(init) = event.candidate.to_json() else { return };
        let Ok(data) = serde_json::to_value(&init) else { return };
        if let Some(unsent) = call.unsent.lock().as_mut() {
            unsent.push(data);
            return;
        }
        voice.send("vice", &self.peer, data);
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let Some((voice, call)) = self.call() else { return };
        call.live.store(state == RTCPeerConnectionState::Connected, Ordering::SeqCst);
        if state == RTCPeerConnectionState::Failed {
            log::warn!("voice: the call to {} failed", self.peer);
            voice.drop_call(&self.peer, call.generation);
            voice.state.lock().failed.insert(self.peer.clone());
        }
        voice.tell();
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let Some((voice, call)) = self.call() else { return };
        let kind = track.kind().await;
        let peer = self.peer.clone();
        let task = if kind == RtpCodecKind::Audio {
            let key = voice.space().map(|space| space.key_of(&peer));
            rt::spawn(async move {
                let Some(engine) = audio::running() else { return };
                match &key {
                    Some(key) if !key.is_empty() => engine.add_person(&peer, key),
                    _ => engine.add_source(&peer, 1.0),
                }
                let Some(mut decoder) = Decoder::new() else { return };
                let mut last: Option<u16> = None;
                while let Some(event) = track.poll().await {
                    let TrackRemoteEvent::OnRtpPacket(packet) = event else { continue };
                    let seq = packet.header.sequence_number;
                    if let Some(prev) = last {
                        let gap = seq.wrapping_sub(prev);
                        if gap == 0 || gap > 30_000 {
                            continue; // again, or from before
                        }
                        // A few lost: Opus guesses at them, so the sound does not jump.
                        for _ in 1..gap.min(4) {
                            let guess = decoder.decode(&[]);
                            engine.push(&peer, &guess);
                        }
                    }
                    last = Some(seq);
                    let pcm = decoder.decode(&packet.payload);
                    if !pcm.is_empty() {
                        engine.push(&peer, &pcm);
                    }
                }
            })
        } else {
            rt::spawn(crate::camera::watch(track, Arc::downgrade(&call.picture)))
        };
        call.tasks.lock().push(task);
    }
}

impl Voice {
    fn space(&self) -> Option<Arc<Space>> {
        self.space.upgrade()
    }

    fn tell(&self) {
        notice::space(&self.room, SpaceNotice::Voice);
    }

    fn send(&self, kind: &str, to: &str, data: Value) {
        if let Some(space) = self.space() {
            space.bus.send(kind, Some(to), Some(data));
        }
    }

    pub fn muted(&self) -> bool {
        self.state.lock().muted
    }

    pub fn deafened(&self) -> bool {
        self.state.lock().deafened
    }

    /// The voice channel a session stands in, this device's own included.
    pub fn where_is(&self, session: &str) -> Option<String> {
        let state = self.state.lock();
        if session == self.self_id {
            return state.channel.clone();
        }
        state.standing.get(session).cloned()
    }

    /// The voice channel this device is in.
    pub fn here(&self) -> Option<String> {
        self.state.lock().channel.clone()
    }

    pub fn self_id(&self) -> &str {
        &self.self_id
    }

    /// When this device came into the channel.
    pub fn since(&self) -> i64 {
        self.state.lock().since
    }

    /// How many of the others the sound goes to and from right now.
    pub fn connected(&self) -> usize {
        self.state.lock().calls.values().filter(|c| c.live.load(Ordering::SeqCst)).count()
    }

    pub fn talking(&self, session: &str) -> bool {
        let Some(engine) = audio::running() else { return false };
        if session == self.self_id {
            return !self.muted() && engine.self_talking();
        }
        engine.talking(session)
    }

    /// Turns your camera on or off, in the channel you are in. Slow to turn on: not on the
    /// window's thread.
    pub fn set_camera(&self, on: bool) -> Result<(), String> {
        if on {
            if self.channel().is_none() {
                return Ok(());
            }
            crate::camera::start()?;
            // Left while it was starting.
            if self.channel().is_none() {
                crate::camera::stop();
                return Ok(());
            }
        } else {
            crate::camera::stop();
        }
        self.announce();
        Ok(())
    }

    /// Sessions in your channel with their camera on, not yours.
    pub fn filming(&self) -> Vec<String> {
        let state = self.state.lock();
        let Some(mine) = &state.channel else { return Vec::new() };
        let mut out: Vec<String> = state.filming.iter().filter(|s| state.standing.get(*s) == Some(mine)).cloned().collect();
        out.sort();
        out
    }

    /// The newest picture from somebody's camera, while it is on.
    pub fn camera_of(&self, session: &str) -> Option<crate::screen::Picture> {
        let state = self.state.lock();
        if !state.filming.contains(session) {
            return None;
        }
        state.calls.get(session).and_then(|c| c.picture.lock().clone())
    }

    pub fn set_muted(&self, muted: bool) {
        {
            let mut state = self.state.lock();
            if state.channel.is_none() {
                return;
            }
            // Talking again while deafened means hearing again too.
            if !muted && state.deafened {
                state.deafened = false;
                if let Some(engine) = audio::running() {
                    engine.set_deaf(false);
                }
            }
            state.muted = muted;
        }
        if let Some(engine) = audio::running() {
            engine.set_muted(muted);
        }
        self.announce();
    }

    pub fn set_deafened(&self, deafened: bool) {
        let mute = {
            let mut state = self.state.lock();
            if state.channel.is_none() || state.deafened == deafened {
                return;
            }
            if deafened {
                state.muted_before_deaf = state.muted;
            }
            state.deafened = deafened;
            if deafened {
                true
            } else {
                state.muted_before_deaf
            }
        };
        if let Some(engine) = audio::running() {
            engine.set_deaf(deafened);
        }
        self.set_muted(mute);
    }

    fn announce(&self) {
        if let Some(space) = self.space() {
            space.announce();
        }
        self.tell();
    }

    fn note_announce(&self, env: &Envelope) {
        if env.kind != "announce" || env.from == self.self_id {
            return;
        }
        let said = env.data_object();
        let voice = said.get("voice").and_then(Value::as_str).map(clean_channel).filter(|c| !c.is_empty());
        let filming = voice.is_some() && said.get("camera").and_then(Value::as_bool) == Some(true);
        let filming_changed = {
            let mut state = self.state.lock();
            let changed = if filming { state.filming.insert(env.from.clone()) } else { state.filming.remove(&env.from) };
            if changed && !filming {
                // So their last picture does not show again when they turn it back on.
                if let Some(call) = state.calls.get(&env.from) {
                    *call.picture.lock() = None;
                }
            }
            changed
        };
        if filming_changed {
            self.tell();
        }
        let (mine, was) = {
            let mut state = self.state.lock();
            let was = match &voice {
                Some(v) => state.standing.insert(env.from.clone(), v.clone()),
                None => state.standing.remove(&env.from),
            };
            (state.channel.clone(), was)
        };
        if was == voice {
            return;
        }
        if mine.is_some() && voice == mine {
            self.consider_call(&env.from);
        }
        if was.is_some() && was == mine && voice != mine {
            self.forget_call(&env.from);
        }
        self.tell();
    }

    fn forget_call(&self, peer: &str) {
        if let Some(call) = self.state.lock().calls.remove(peer) {
            call.close();
        }
    }

    fn drop_call(&self, peer: &str, generation: u64) {
        let call = {
            let mut state = self.state.lock();
            match state.calls.get(peer) {
                Some(c) if c.generation == generation => state.calls.remove(peer),
                _ => None,
            }
        };
        if let Some(call) = call {
            call.close();
        }
    }

    /// Whether somebody may be in this voice channel with us: not removed, and allowed in.
    fn admit(&self, peer: &str, channel: &str) -> bool {
        let Some(space) = self.space() else { return false };
        let key = space.key_of(peer);
        let chat = space.chat.lock();
        if chat.log.authority().is_kicked(&key) {
            return false;
        }
        nook_core::space::is_call_channel(channel) || chat.log.may_enter(&key, channel, true)
    }

    fn consider_call(&self, peer: &str) {
        if peer == self.self_id {
            return;
        }
        let Some(channel) = self.channel() else { return };
        if !self.admit(peer, &channel) {
            return;
        }
        // The smaller id calls.
        if self.self_id.as_str() >= peer {
            return;
        }
        {
            let mut state = self.state.lock();
            if let Some(existing) = state.calls.get(peer) {
                if !existing.stale() {
                    return;
                }
                let old = state.calls.remove(peer);
                drop(state);
                if let Some(old) = old {
                    old.close();
                }
            }
        }
        let Some(me) = self.me.upgrade() else { return };
        let peer = peer.to_string();
        rt::spawn(async move {
            if let Err(err) = me.dial(&peer).await {
                log::warn!("voice: could not call {peer}: {err}");
            }
        });
    }

    async fn ice(&self) -> Ice {
        let held = self.state.lock().ice.clone();
        if let Some((ice, _)) = held.as_ref().filter(|(_, since)| since.elapsed() < link::ICE_FRESH) {
            return ice.clone();
        }
        if let Some(ice) = self.refresh_ice().await {
            return ice;
        }
        // Old ones may still do, and are better than none.
        held.map(|(ice, _)| ice).unwrap_or_else(|| link::without_answer(&self.space().map(|s| s.server.clone()).unwrap_or_default()))
    }

    /// No answer is not kept, so the next call asks again.
    async fn refresh_ice(&self) -> Option<Ice> {
        let server = self.space().map(|s| s.server.clone()).unwrap_or_default();
        let ice = link::fetch_ice(&server).await?;
        self.state.lock().ice = Some((ice.clone(), Instant::now()));
        Some(ice)
    }

    /// Asked for ahead of the first call, and again before it is old, so no call waits for it.
    fn keep_ice(&self) {
        if self.state.lock().ice.as_ref().is_some_and(|(_, since)| since.elapsed() < link::ICE_FRESH) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        rt::spawn(async move {
            let _ = me.refresh_ice().await;
        });
    }

    /// Sends an offer or answer, then the addresses that waited for it.
    fn say(&self, kind: &str, call: &Call, data: Value) {
        self.send(kind, &call.peer, data);
        let waited = call.unsent.lock().take().unwrap_or_default();
        for candidate in waited {
            self.send("vice", &call.peer, candidate);
        }
    }

    async fn new_call(&self, peer: &str) -> anyhow::Result<Arc<Call>> {
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst);
        let handler = Arc::new(Handler { voice: self.me.clone(), peer: peer.to_string(), generation });
        let ice = self.ice().await;
        let pc = link::connection(handler, &ice).await?;
        let ssrc: u32 = rand::random();
        let track = Arc::new(TrackLocalStaticSample::new(
            Instant::now(),
            MediaStreamTrack::new(
                format!("nook-{}", self.self_id),
                format!("mic-{}", rand::random::<u32>()),
                "mic".into(),
                RtpCodecKind::Audio,
                vec![RTCRtpEncodingParameters { rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() }, codec: link::opus_codec(), ..Default::default() }],
            ),
        )?);
        let camera_ssrc: u32 = rand::random();
        let camera = Arc::new(TrackLocalStaticSample::new(
            Instant::now(),
            MediaStreamTrack::new(
                format!("nook-{}", self.self_id),
                format!("camera-{}", rand::random::<u32>()),
                "camera".into(),
                RtpCodecKind::Video,
                vec![RTCRtpEncodingParameters { rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(camera_ssrc), ..Default::default() }, codec: link::h264_codec("42e01f"), ..Default::default() }],
            ),
        )?);
        let call = Arc::new(Call {
            peer: peer.to_string(),
            generation,
            pc,
            track,
            ssrc,
            sender: Mutex::new(None),
            camera,
            camera_ssrc,
            camera_sender: Mutex::new(None),
            picture: Arc::new(Mutex::new(None)),
            remote_set: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
            unsent: Mutex::new(Some(Vec::new())),
            live: AtomicBool::new(false),
            started: Instant::now(),
            closed: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
        });
        let old = self.state.lock().calls.insert(peer.to_string(), call.clone());
        if let Some(old) = old {
            old.close();
        }
        Ok(call)
    }

    /// Sends your camera down the call while it is on, once a codec is agreed.
    fn feed_camera(&self, call: &Arc<Call>) {
        let mut units = crate::camera::units();
        let weak = Arc::downgrade(call);
        let task = rt::spawn(async move {
            let mut payload_type: Option<u8> = None;
            loop {
                let (unit, duration) = match units.recv().await {
                    Ok(u) => u,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        crate::camera::want_key();
                        continue;
                    }
                    Err(_) => break,
                };
                let Some(call) = weak.upgrade() else { break };
                if call.closed.load(Ordering::SeqCst) {
                    break;
                }
                if !call.live.load(Ordering::SeqCst) {
                    continue;
                }
                if payload_type.is_none() {
                    let sender = call.camera_sender.lock().clone();
                    let Some(sender) = sender else { continue };
                    if let Ok(params) = sender.get_parameters().await {
                        payload_type = params.rtp_parameters.codecs.first().map(|c| c.payload_type);
                    }
                    // Starting from a whole picture.
                    crate::camera::want_key();
                    continue;
                }
                let Some(pt) = payload_type else { continue };
                let sample = Sample { data: unit, duration, ..Sample::new(Instant::now()) };
                let _ = call.camera.sample_writer(call.camera_ssrc, pt).write_sample(&sample).await;
            }
        });
        call.tasks.lock().push(task);
    }

    /// Sends the microphone down the call, once a codec is agreed.
    fn feed(&self, call: &Arc<Call>) {
        let Some(engine) = audio::running() else { return };
        let mut frames = engine.frames();
        let weak = Arc::downgrade(call);
        let task = rt::spawn(async move {
            let mut payload_type: Option<u8> = None;
            let Some(ssrc) = weak.upgrade().map(|c| c.ssrc) else { return };
            loop {
                let frame = match frames.recv().await {
                    Ok(f) => f,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                let Some(call) = weak.upgrade() else { break };
                if call.closed.load(Ordering::SeqCst) {
                    break;
                }
                if payload_type.is_none() {
                    let sender = call.sender.lock().clone();
                    if let Some(sender) = sender {
                        if let Ok(params) = sender.get_parameters().await {
                            payload_type = params.rtp_parameters.codecs.first().map(|c| c.payload_type);
                        }
                    }
                }
                let Some(pt) = payload_type else { continue };
                let sample = Sample { data: frame, duration: Duration::from_millis(20), ..Sample::new(Instant::now()) };
                let _ = call.track.sample_writer(ssrc, pt).write_sample(&sample).await;
            }
        });
        call.tasks.lock().push(task);
    }

    async fn dial(&self, peer: &str) -> anyhow::Result<()> {
        let call = self.new_call(peer).await?;
        let transceiver = call
            .pc
            .add_transceiver_from_track(call.track.clone() as Arc<dyn TrackLocal>, Some(RTCRtpTransceiverInit { direction: RTCRtpTransceiverDirection::Sendrecv, streams: vec![], send_encodings: vec![] }))
            .await?;
        *call.sender.lock() = transceiver.sender().await?;
        // Always a line for cameras, so either can turn one on without a new handshake.
        let video = call
            .pc
            .add_transceiver_from_track(call.camera.clone() as Arc<dyn TrackLocal>, Some(RTCRtpTransceiverInit { direction: RTCRtpTransceiverDirection::Sendrecv, streams: vec![], send_encodings: vec![] }))
            .await?;
        *call.camera_sender.lock() = video.sender().await?;
        self.feed(&call);
        self.feed_camera(&call);
        let offer = call.pc.create_offer(None).await?;
        call.pc.set_local_description(offer).await?;
        let sdp = call.pc.local_description().await.map(|d| d.sdp).unwrap_or_default();
        self.say("voffer", &call, json!({ "sdp": link::ask_for_best_sound(&sdp), "type": "offer" }));
        Ok(())
    }

    async fn answer(&self, peer: &str, sdp: String) -> anyhow::Result<()> {
        let call = self.new_call(peer).await;
        let early = self.state.lock().early.take(peer);
        let call = call?;
        call.pending.lock().extend(early);
        let has_video = sdp.contains("m=video");
        call.pc.set_remote_description(RTCSessionDescription::offer(sdp)?).await?;
        call.drain().await;
        let sender = call.pc.add_track(call.track.clone() as Arc<dyn TrackLocal>).await?;
        *call.sender.lock() = Some(sender);
        // A caller from before cameras has no line for one.
        if has_video {
            let sender = call.pc.add_track(call.camera.clone() as Arc<dyn TrackLocal>).await?;
            *call.camera_sender.lock() = Some(sender);
        }
        self.feed(&call);
        self.feed_camera(&call);
        let answer = call.pc.create_answer(None).await?;
        call.pc.set_local_description(answer).await?;
        let sdp = call.pc.local_description().await.map(|d| d.sdp).unwrap_or_default();
        self.say("vanswer", &call, json!({ "sdp": link::ask_for_best_sound(&sdp), "type": "answer" }));
        Ok(())
    }

    /// Takes on how good voices and screens may be here, while this is where you talk, or where you
    /// share a screen outside any call.
    pub fn keep_limits(&self) {
        if self.channel().is_some() || in_voice().is_none() {
            let quality = self.space().map(|s| s.chat.lock().log.quality()).unwrap_or_default();
            crate::limits::set(quality);
        }
    }

    fn retry(&self) {
        let Some(channel) = self.channel() else { return };
        for peer in self.members_of(&channel) {
            self.consider_call(&peer);
        }
    }

    /// The fields voice adds to each announce, fresh each time.
    fn announce_fields(&self) -> Map<String, Value> {
        let state = self.state.lock();
        let mut out = Map::new();
        if let Some(channel) = &state.channel {
            out.insert("voice".into(), json!(channel));
            if state.muted {
                out.insert("muted".into(), json!(true));
            }
            if state.deafened {
                out.insert("deafened".into(), json!(true));
            }
            out.insert("voiceFor".into(), json!((now_ms() - state.since).max(0)));
            if crate::camera::on() {
                out.insert("camera".into(), json!(true));
            }
        }
        out
    }
}

impl VoiceLink for Voice {
    fn handle(&self, _space: &Arc<Space>, env: &Envelope) {
        if matches!(env.kind.as_str(), "hello" | "offer" | "answer" | "ice" | "bye" | "announce") {
            self.screens.handle(env);
        }
        match env.kind.as_str() {
            "announce" => self.note_announce(env),
            "bye" => {
                {
                    let mut state = self.state.lock();
                    state.standing.remove(&env.from);
                    state.filming.remove(&env.from);
                }
                self.forget_call(&env.from);
                self.tell();
            }
            "voffer" => {
                let Some(channel) = self.channel() else { return };
                if !self.admit(&env.from, &channel) {
                    return;
                }
                {
                    let mut state = self.state.lock();
                    if !state.calls.contains_key(&env.from) && state.calls.len() >= MAX_CALLS {
                        return;
                    }
                    // The offer can overtake their announcement, and is itself proof they stand here.
                    state.standing.insert(env.from.clone(), channel);
                }
                let Some(sdp) = env.data_object().get("sdp").and_then(Value::as_str).map(str::to_string) else { return };
                let (Some(me), peer) = (self.me.upgrade(), env.from.clone()) else { return };
                // From here on their addresses are for the call being made.
                self.state.lock().early.answering.insert(peer.clone());
                rt::spawn(async move {
                    if let Err(err) = me.answer(&peer, sdp).await {
                        log::warn!("voice: could not answer {peer}: {err}");
                    }
                    me.tell();
                });
            }
            "vanswer" => {
                let Some(call) = self.state.lock().calls.get(&env.from).cloned() else { return };
                let Some(sdp) = env.data_object().get("sdp").and_then(Value::as_str).map(str::to_string) else { return };
                rt::spawn(async move {
                    let Ok(desc) = RTCSessionDescription::answer(sdp) else { return };
                    if let Err(err) = call.pc.set_remote_description(desc).await {
                        log::warn!("voice: their answer did not take: {err}");
                        return;
                    }
                    call.drain().await;
                });
            }
            "vice" => {
                let Some(data) = env.data.clone() else { return };
                let Ok(candidate) = serde_json::from_value::<RTCIceCandidateInit>(data) else { return };
                let call = {
                    let mut state = self.state.lock();
                    if state.channel.is_none() {
                        return;
                    }
                    let answering = state.early.answering.contains(&env.from);
                    match state.calls.get(&env.from).filter(|_| !answering).cloned() {
                        Some(call) => call,
                        None => return state.early.hold(&env.from, candidate),
                    }
                };
                {
                    let mut pending = call.pending.lock();
                    if !call.remote_set.load(Ordering::SeqCst) {
                        pending.push(candidate);
                        return;
                    }
                }
                rt::spawn(async move {
                    let _ = call.pc.add_ice_candidate(candidate).await;
                });
            }
            _ => {}
        }
    }

    fn channel(&self) -> Option<String> {
        self.state.lock().channel.clone()
    }

    fn in_call_with(&self, session: &str) -> bool {
        self.state.lock().calls.get(session).is_some_and(|c| c.live.load(Ordering::SeqCst))
    }

    fn members_of(&self, channel: &str) -> Vec<String> {
        let state = self.state.lock();
        let mut out: Vec<String> = state.standing.iter().filter(|(_, c)| c.as_str() == channel).map(|(id, _)| id.clone()).collect();
        if state.channel.as_deref() == Some(channel) {
            out.push(self.self_id.clone());
        }
        out
    }

    fn recheck_talk(&self) {
        if self.channel().is_some() || self.screens.sharing() {
            self.keep_limits();
        }
        self.tell();
    }

    fn prune(&self, here: &HashSet<String>) {
        let gone: Vec<String> = {
            let state = self.state.lock();
            state.standing.keys().filter(|id| !here.contains(*id) && !state.calls.get(*id).is_some_and(|c| c.live.load(Ordering::SeqCst))).cloned().collect()
        };
        if gone.is_empty() {
            return;
        }
        {
            let mut state = self.state.lock();
            for id in &gone {
                state.standing.remove(id);
            }
        }
        self.tell();
    }

    fn leave(&self) {
        let (calls, retry, was) = {
            let mut state = self.state.lock();
            let was = state.channel.take();
            state.muted = false;
            state.deafened = false;
            if was.is_some() {
                crate::camera::stop();
            }
            (state.calls.drain().map(|(_, c)| c).collect::<Vec<_>>(), state.retry.take(), was)
        };
        for call in calls {
            call.close();
        }
        if let Some(retry) = retry {
            retry.abort();
        }
        if let Some(was) = was {
            self.screens.leave_call(&was);
            if in_voice().is_none() {
                crate::limits::set(Default::default());
                audio::stop();
            }
            self.announce();
        }
    }

    fn join(&self, space: &Arc<Space>, channel: &str) -> Result<(), String> {
        // One voice channel at a time, across every space.
        let others: Vec<Arc<Voice>> = VOICES.lock().values().filter(|v| v.room != self.room).cloned().collect();
        for other in others {
            if other.channel().is_some() {
                if let Some(s) = other.space() {
                    s.leave_voice();
                } else {
                    other.leave();
                }
            }
        }
        if let Some(was) = self.channel() {
            if was != channel {
                self.screens.leave_call(&was);
            }
            let calls: Vec<Arc<Call>> = self.state.lock().calls.drain().map(|(_, c)| c).collect();
            for call in calls {
                call.close();
            }
        }
        // While the sound opens.
        self.keep_ice();
        let engine = audio::start()?;
        engine.set_muted(false);
        engine.set_deaf(false);
        {
            let mut state = self.state.lock();
            state.channel = Some(channel.to_string());
            state.muted = false;
            state.deafened = false;
            state.since = now_ms();
            state.failed.clear();
            if state.retry.is_none() {
                let me = self.me.clone();
                state.retry = Some(rt::spawn(async move {
                    loop {
                        rt::sleep(RETRY_MS).await;
                        let Some(me) = me.upgrade() else { break };
                        me.keep_ice();
                        me.retry();
                    }
                }));
            }
        }
        let _ = space;
        self.keep_limits();
        self.announce();
        self.retry();
        Ok(())
    }

    fn extras(&self) -> Map<String, Value> {
        let mut out = self.announce_fields();
        out.extend(self.screens.extras());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> RTCIceCandidateInit {
        RTCIceCandidateInit { candidate: address.into(), ..Default::default() }
    }

    #[test]
    fn addresses_that_come_early_wait_for_their_call() {
        let mut early = Early::default();
        early.hold("ann", at("one"));
        early.answering.insert("ann".into());
        early.hold("ann", at("two"));
        early.hold("bob", at("other"));
        let got: Vec<String> = early.take("ann").into_iter().map(|c| c.candidate).collect();
        assert_eq!(got, ["one", "two"]);
        assert!(!early.answering.contains("ann"));
        assert!(early.take("ann").is_empty(), "only once");
        assert_eq!(early.take("bob").len(), 1);
    }

    #[test]
    fn nobody_can_fill_the_waiting_room() {
        let mut early = Early::default();
        for i in 0..200 {
            early.hold("ann", at("again"));
            early.hold(&format!("person {i}"), at("one"));
        }
        assert_eq!(early.held.len(), MOST_EARLY);
        assert_eq!(early.take("ann").len(), MOST_EARLY);
        early.held.insert("old".into(), (Instant::now() - EARLY_FOR, vec![at("gone")]));
        assert!(early.take("old").is_empty());
    }
}
