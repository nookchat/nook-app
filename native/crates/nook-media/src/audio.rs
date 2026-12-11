//! The microphone and the speakers. The microphone is cut into 20ms Opus frames, sent to every
//! call at once. What each person sends is decoded into a buffer of its own, and the speakers
//! play all of them, mixed.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tokio::sync::broadcast;

pub const RATE: u32 = 48_000;
/// 20ms at 48kHz.
pub const FRAME: usize = 960;
/// A person is talking while their sound has been loud in the last this long.
const TALK_HOLD: Duration = Duration::from_millis(350);
/// Loud enough to count as talking (RMS, full scale 1.0).
const TALK_LEVEL: f32 = 0.018;
/// How much of somebody's sound waits before it plays: enough to ride out a late packet.
const START_AFTER: usize = FRAME * 3;
/// More waiting than this and the oldest goes: sound must not fall further and further behind.
const MOST_WAITING: usize = FRAME * 12;

/// Opus, from the C library turned into Rust.
pub struct Encoder(*mut unsafe_libopus::OpusEncoder);
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new() -> Option<Self> {
        let mut err = 0;
        let st = unsafe { unsafe_libopus::opus_encoder_create(RATE as i32, 1, unsafe_libopus::OPUS_APPLICATION_VOIP, &mut err) };
        if st.is_null() || err != 0 {
            return None;
        }
        unsafe {
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, 48_000i32);
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_INBAND_FEC_REQUEST, 1i32);
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_PACKET_LOSS_PERC_REQUEST, 5i32);
        }
        Some(Self(st))
    }

    pub fn encode(&mut self, pcm: &[i16]) -> Option<Vec<u8>> {
        let mut out = vec![0u8; 1500];
        let n = unsafe { unsafe_libopus::opus_encode(self.0, pcm.as_ptr(), pcm.len() as i32, out.as_mut_ptr(), out.len() as i32) };
        if n < 0 {
            return None;
        }
        out.truncate(n as usize);
        Some(out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { unsafe_libopus::opus_encoder_destroy(self.0) }
    }
}

pub struct Decoder(*mut unsafe_libopus::OpusDecoder);
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new() -> Option<Self> {
        let mut err = 0;
        let st = unsafe { unsafe_libopus::opus_decoder_create(RATE as i32, 1, &mut err) };
        if st.is_null() || err != 0 {
            return None;
        }
        Some(Self(st))
    }

    /// One packet into samples. An empty packet asks Opus to guess at a lost one.
    pub fn decode(&mut self, packet: &[u8]) -> Vec<i16> {
        let mut pcm = vec![0i16; FRAME * 6];
        let (ptr, len) = if packet.is_empty() { (std::ptr::null(), 0) } else { (packet.as_ptr(), packet.len() as i32) };
        let n = unsafe { unsafe_libopus::opus_decode(self.0, ptr, len, pcm.as_mut_ptr(), pcm.len() as i32, 0) };
        if n <= 0 {
            return Vec::new();
        }
        pcm.truncate(n as usize);
        pcm
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { unsafe_libopus::opus_decoder_destroy(self.0) }
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Changes the rate of a stream of samples, a piece at a time, by straight lines between them.
struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: from as f64 / to as f64, pos: 0.0, last: 0.0 }
    }

    fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        // pos is measured from the sample before input[0] (self.last), at -1.
        while self.pos < input.len() as f64 {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let i = i as isize;
            let a = if i < 0 { self.last } else { input[i as usize] };
            let b = if i + 1 < 0 { self.last } else if ((i + 1) as usize) < input.len() { input[(i + 1) as usize] } else { a };
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= input.len() as f64;
        if let Some(l) = input.last() {
            self.last = *l;
        }
    }
}

struct Source {
    waiting: VecDeque<f32>,
    playing: bool,
    volume: f32,
    resampler: Resampler,
    loud_at: Option<Instant>,
}

struct Mixer {
    sources: HashMap<String, Source>,
    out_rate: u32,
    deaf: bool,
    /// Everybody you hear, on top of each person's own level.
    master: f32,
}

/// The microphone's side.
struct Mic {
    raw: Vec<f32>,
    resampler: Resampler,
    encoder: Encoder,
    muted: bool,
    loud_at: Option<Instant>,
    /// What your voice is sent at, 0 to 2.
    gain: f32,
    /// Off: the mic opens only when louder than `threshold` (dBFS).
    always_open: bool,
    threshold: f32,
    /// The last 20ms, in dBFS, after the gain: for the meter.
    level_db: f32,
    /// When the sound last passed the threshold: the gate stays open a moment after.
    open_at: Option<Instant>,
    /// The mic test: what goes out is played back here too.
    echo_back: bool,
}

/// The quietest and loudest the meter and the threshold show, in dBFS, as in the web app.
pub const QUIET_DB: f32 = -60.0;
pub const LOUD_DB: f32 = -10.0;
/// The gate stays open this long after the voice drops below the line, so words are not cut.
const GATE_HOLD: Duration = Duration::from_millis(300);
/// The mixer's name for your own voice in the mic test.
const ECHO: &str = "mic-test";

/// The sound settings. Device names, where the web app keeps a browser's device ids.
#[derive(Clone, Debug, PartialEq)]
pub struct MicSettings {
    /// A microphone's name. Empty is the system's own.
    pub input: String,
    /// Speakers' or headphones' name. Empty is the system's own.
    pub output: String,
    pub input_volume: f32,
    pub output_volume: f32,
    /// On: the mic is always open. Off: it opens above `threshold`.
    pub auto_sensitivity: bool,
    pub threshold: f32,
}

impl Default for MicSettings {
    fn default() -> Self {
        Self { input: String::new(), output: String::new(), input_volume: 1.0, output_volume: 1.0, auto_sensitivity: true, threshold: -45.0 }
    }
}

const SETTINGS_KEY: &str = "nook.mic.v1";
static SETTINGS: Lazy<Mutex<Option<MicSettings>>> = Lazy::new(|| Mutex::new(None));

fn within(value: Option<&serde_json::Value>, min: f32, max: f32, fallback: f32) -> f32 {
    value.and_then(|v| v.as_f64()).filter(|v| v.is_finite()).map(|v| (v as f32).clamp(min, max)).unwrap_or(fallback)
}

/// The sound settings as saved.
pub fn mic_settings() -> MicSettings {
    let mut held = SETTINGS.lock();
    if let Some(s) = held.as_ref() {
        return s.clone();
    }
    let d = MicSettings::default();
    let saved = nook_core::store::store().get_json(SETTINGS_KEY).unwrap_or_default();
    let text = |k: &str| saved.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let s = MicSettings {
        input: text("input"),
        output: text("output"),
        input_volume: within(saved.get("inputVolume"), 0.0, 2.0, d.input_volume),
        output_volume: within(saved.get("outputVolume"), 0.0, 1.0, d.output_volume),
        auto_sensitivity: saved.get("autoSensitivity").and_then(|v| v.as_bool()) != Some(false),
        threshold: within(saved.get("threshold"), QUIET_DB, LOUD_DB, d.threshold),
    };
    *held = Some(s.clone());
    s
}

/// Saves the sound settings and puts them to work at once, in a call or the mic test. A new
/// microphone or speaker opens in place of the old one, and the calls carry on.
pub fn set_mic_settings(next: MicSettings) {
    let before = mic_settings();
    *SETTINGS.lock() = Some(next.clone());
    let store = nook_core::store::store();
    // Keep what the web app keeps here too (its filters, its voice changer).
    let mut saved = match store.get_json(SETTINGS_KEY) {
        Some(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    saved.insert("input".into(), next.input.clone().into());
    saved.insert("output".into(), next.output.clone().into());
    saved.insert("inputVolume".into(), serde_json::json!(next.input_volume));
    saved.insert("outputVolume".into(), serde_json::json!(next.output_volume));
    saved.insert("autoSensitivity".into(), next.auto_sensitivity.into());
    saved.insert("threshold".into(), serde_json::json!(next.threshold));
    store.set_json(SETTINGS_KEY, &serde_json::Value::Object(saved));
    if let Some(engine) = running() {
        engine.apply(&next);
        if before.input != next.input || before.output != next.output {
            if let Err(err) = engine.reopen() {
                log::warn!("sound: {err}");
            }
        }
    }
}

/// The microphones and the speakers there are, by name.
pub fn devices() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let names = |list: Option<Vec<cpal::Device>>| -> Vec<String> {
        let mut out: Vec<String> = list.unwrap_or_default().iter().map(|d| d.to_string()).filter(|n| !n.is_empty()).collect();
        out.dedup();
        out
    };
    let inputs = names(host.input_devices().ok().map(|d| d.collect()));
    let outputs = names(host.output_devices().ok().map(|d| d.collect()));
    (inputs, outputs)
}

/// The names of the system's own microphone and speakers.
pub fn system_devices() -> (String, String) {
    let host = cpal::default_host();
    (host.default_input_device().map(|d| d.to_string()).unwrap_or_default(), host.default_output_device().map(|d| d.to_string()).unwrap_or_default())
}

pub struct Engine {
    mixer: Arc<Mutex<Mixer>>,
    mic: Arc<Mutex<Mic>>,
    frames: broadcast::Sender<Bytes>,
    /// Tells the thread holding the streams to let them go.
    streams: Mutex<Arc<AtomicBool>>,
}

static ENGINE: Lazy<Mutex<Option<Arc<Engine>>>> = Lazy::new(|| Mutex::new(None));
/// For checks: a steady tone goes out in place of the microphone.
pub static TEST_TONE: AtomicBool = AtomicBool::new(false);
/// The mic test in Settings holds the sound open, even with no call.
static TESTING: AtomicBool = AtomicBool::new(false);

/// Sound going in and out, started if it is not already.
pub fn start() -> Result<Arc<Engine>, String> {
    let mut held = ENGINE.lock();
    if let Some(engine) = held.as_ref() {
        return Ok(engine.clone());
    }
    let engine = Arc::new(Engine::open()?);
    *held = Some(engine.clone());
    Ok(engine)
}

pub fn running() -> Option<Arc<Engine>> {
    ENGINE.lock().clone()
}

/// Lets the microphone and speakers go, unless the mic test still uses them.
pub fn stop() {
    if TESTING.load(Ordering::SeqCst) {
        return;
    }
    if let Some(engine) = ENGINE.lock().take() {
        engine.streams.lock().store(true, Ordering::SeqCst);
    }
}

/// Starts the mic test: the sound opens, and the meter moves.
pub fn start_test() -> Result<Arc<Engine>, String> {
    TESTING.store(true, Ordering::SeqCst);
    start().inspect_err(|_| TESTING.store(false, Ordering::SeqCst))
}

/// Ends the mic test. The sound closes too when no call holds it (`in_call`).
pub fn stop_test(in_call: bool) {
    TESTING.store(false, Ordering::SeqCst);
    if let Some(engine) = running() {
        engine.hear_yourself(false);
    }
    if !in_call {
        stop();
    }
}

pub fn testing() -> bool {
    TESTING.load(Ordering::SeqCst)
}

/// Finds a device by name, or the system's own.
fn pick(host: &cpal::Host, name: &str, input: bool) -> Option<cpal::Device> {
    if !name.is_empty() {
        let list: Vec<cpal::Device> = if input { host.input_devices().ok()?.collect() } else { host.output_devices().ok()?.collect() };
        if let Some(found) = list.into_iter().find(|d| d.to_string() == name) {
            return Some(found);
        }
    }
    if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
}

impl Engine {
    fn open() -> Result<Self, String> {
        let (frames, _) = broadcast::channel(64);
        let settings = mic_settings();
        let mixer = Arc::new(Mutex::new(Mixer { sources: HashMap::new(), out_rate: RATE, deaf: false, master: settings.output_volume }));
        let mic = Arc::new(Mutex::new(Mic {
            raw: Vec::new(),
            resampler: Resampler::new(RATE, RATE),
            encoder: Encoder::new().ok_or("Opus did not start.")?,
            muted: false,
            loud_at: None,
            gain: settings.input_volume,
            always_open: settings.auto_sensitivity,
            threshold: settings.threshold,
            level_db: QUIET_DB,
            open_at: None,
            echo_back: false,
        }));
        let engine = Self { mixer, mic, frames, streams: Mutex::new(Arc::new(AtomicBool::new(true))) };
        engine.reopen()?;
        Ok(engine)
    }

    /// Puts the settings to work: the volumes and the gate.
    fn apply(&self, s: &MicSettings) {
        {
            let mut mic = self.mic.lock();
            mic.gain = s.input_volume;
            mic.always_open = s.auto_sensitivity;
            mic.threshold = s.threshold;
        }
        self.mixer.lock().master = s.output_volume;
    }

    /// Opens the chosen microphone and speakers, letting go of any open before.
    pub fn reopen(&self) -> Result<(), String> {
        self.streams.lock().store(true, Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let settings = mic_settings();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let frames_out = self.frames.clone();
        let stop_seen = stop.clone();
        let mixer = self.mixer.clone();
        let mic = self.mic.clone();
        // The streams live on a thread of their own, and stop when told.
        std::thread::Builder::new()
            .name("nook-audio".into())
            .spawn(move || {
                let built = (|| -> Result<_, String> {
                    let host = cpal::default_host();
                    let input = pick(&host, &settings.input, true).ok_or("There is no microphone.")?;
                    let output = pick(&host, &settings.output, false).ok_or("There are no speakers or headphones.")?;
                    let in_cfg = input.default_input_config().map_err(|e| format!("The microphone would not open: {e}"))?;
                    let out_cfg = output.default_output_config().map_err(|e| format!("The speakers would not open: {e}"))?;
                    let in_rate = in_cfg.sample_rate();
                    let in_channels = in_cfg.channels() as usize;
                    let out_rate = out_cfg.sample_rate();
                    let out_channels = out_cfg.channels() as usize;
                    {
                        let mut m = mixer.lock();
                        m.out_rate = out_rate;
                        for source in m.sources.values_mut() {
                            source.resampler = Resampler::new(RATE, out_rate);
                            source.waiting.clear();
                            source.playing = false;
                        }
                    }
                    {
                        let mut m = mic.lock();
                        m.resampler = Resampler::new(in_rate, RATE);
                        m.raw.clear();
                    }

                    let mic_in = mic.clone();
                    let mixer_echo = mixer.clone();
                    let frames_in = frames_out.clone();
                    let take = move |mono: &[f32]| {
                        let mut mic = mic_in.lock();
                        let mut fresh = Vec::with_capacity(mono.len() * 2);
                        mic.resampler.run(mono, &mut fresh);
                        mic.raw.extend_from_slice(&fresh);
                        while mic.raw.len() >= FRAME {
                            let mut frame: Vec<f32> = mic.raw.drain(..FRAME).collect();
                            if TEST_TONE.load(Ordering::Relaxed) {
                                frame.iter_mut().enumerate().for_each(|(i, s)| *s = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.3);
                            }
                            let gain = mic.gain;
                            if (gain - 1.0).abs() > 1e-3 {
                                frame.iter_mut().for_each(|s| *s *= gain);
                            }
                            let level = rms(&frame);
                            let db = if level > 0.0 { 20.0 * level.log10() } else { -120.0 };
                            mic.level_db = db;
                            if db > mic.threshold {
                                mic.open_at = Some(Instant::now());
                            }
                            let open = mic.always_open || mic.open_at.is_some_and(|at| at.elapsed() < GATE_HOLD);
                            let pcm: Vec<i16> = if mic.muted || !open {
                                vec![0; FRAME]
                            } else {
                                if level > TALK_LEVEL {
                                    mic.loud_at = Some(Instant::now());
                                }
                                frame.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
                            };
                            if mic.echo_back {
                                let mut m = mixer_echo.lock();
                                if let Some(source) = m.sources.get_mut(ECHO) {
                                    let samples: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
                                    let mut out = Vec::with_capacity(samples.len() * 2);
                                    source.resampler.run(&samples, &mut out);
                                    source.waiting.extend(out);
                                    while source.waiting.len() > MOST_WAITING {
                                        source.waiting.pop_front();
                                    }
                                                                    }
                            }
                            if let Some(packet) = mic.encoder.encode(&pcm) {
                                let _ = frames_in.send(Bytes::from(packet));
                            }
                        }
                    };
                    let in_stream = match in_cfg.sample_format() {
                        cpal::SampleFormat::F32 => input.build_input_stream::<f32, _, _>(
                            in_cfg.config(),
                            move |data, _| {
                                let mono: Vec<f32> = data.chunks(in_channels).map(|c| c.iter().sum::<f32>() / in_channels as f32).collect();
                                take(&mono);
                            },
                            |e| log::warn!("microphone: {e}"),
                            None,
                        ),
                        cpal::SampleFormat::I16 => input.build_input_stream::<i16, _, _>(
                            in_cfg.config(),
                            move |data, _| {
                                let mono: Vec<f32> = data.chunks(in_channels).map(|c| c.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / in_channels as f32).collect();
                                take(&mono);
                            },
                            |e| log::warn!("microphone: {e}"),
                            None,
                        ),
                        other => return Err(format!("The microphone speaks a format Nook does not: {other:?}")),
                    }
                    .map_err(|e| format!("The microphone would not open: {e}"))?;

                    let mixer_out = mixer.clone();
                    let mut mixed: Vec<f32> = Vec::new();
                    let mut fill = move |frames: usize| -> Vec<f32> {
                        mixed.clear();
                        mixed.resize(frames, 0.0);
                        let mut mixer = mixer_out.lock();
                        let deaf = mixer.deaf;
                        let master = mixer.master;
                        for (id, source) in mixer.sources.iter_mut() {
                            if !source.playing {
                                if source.waiting.len() >= START_AFTER {
                                    source.playing = true;
                                } else {
                                    continue;
                                }
                            }
                            if source.waiting.len() < frames {
                                // Ran dry: wait for a little again before playing on.
                                source.playing = source.waiting.len() > 0;
                            }
                            // Your own voice in the mic test plays even when deafened.
                            let volume = if deaf && id != ECHO { 0.0 } else { source.volume * master };
                            for slot in mixed.iter_mut() {
                                match source.waiting.pop_front() {
                                    Some(s) => *slot += s * volume,
                                    None => break,
                                }
                            }
                        }
                        for s in mixed.iter_mut() {
                            *s = s.clamp(-1.0, 1.0);
                        }
                        mixed.clone()
                    };
                    let out_stream = match out_cfg.sample_format() {
                        cpal::SampleFormat::F32 => output.build_output_stream::<f32, _, _>(
                            out_cfg.config(),
                            move |data: &mut [f32], _| {
                                let mono = fill(data.len() / out_channels);
                                for (frame, s) in data.chunks_mut(out_channels).zip(mono.iter()) {
                                    frame.iter_mut().for_each(|x| *x = *s);
                                }
                            },
                            |e| log::warn!("speakers: {e}"),
                            None,
                        ),
                        cpal::SampleFormat::I16 => output.build_output_stream::<i16, _, _>(
                            out_cfg.config(),
                            move |data: &mut [i16], _| {
                                let mono = fill(data.len() / out_channels);
                                for (frame, s) in data.chunks_mut(out_channels).zip(mono.iter()) {
                                    frame.iter_mut().for_each(|x| *x = (*s * 32767.0) as i16);
                                }
                            },
                            |e| log::warn!("speakers: {e}"),
                            None,
                        ),
                        other => return Err(format!("The speakers speak a format Nook does not: {other:?}")),
                    }
                    .map_err(|e| format!("The speakers would not open: {e}"))?;
                    in_stream.play().map_err(|e| format!("The microphone would not start: {e}"))?;
                    out_stream.play().map_err(|e| format!("The speakers would not start: {e}"))?;
                    Ok((in_stream, out_stream))
                })();
                match built {
                    Ok((in_stream, out_stream)) => {
                        let _ = ready_tx.send(Ok(()));
                        while !stop_seen.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        drop(in_stream);
                        drop(out_stream);
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "The sound devices did not answer.".to_string())??;
        *self.streams.lock() = stop;
        Ok(())
    }

    /// Each 20ms of the microphone, as Opus.
    pub fn frames(&self) -> broadcast::Receiver<Bytes> {
        self.frames.subscribe()
    }

    /// The microphone's level for the meter, from 0 to 1 between QUIET_DB and LOUD_DB, and
    /// whether the others hear it now.
    pub fn mic_level(&self) -> (f32, bool) {
        let mic = self.mic.lock();
        let at = ((mic.level_db - QUIET_DB) / (LOUD_DB - QUIET_DB)).clamp(0.0, 1.0);
        let open = !mic.muted && (mic.always_open || mic.open_at.is_some_and(|t| t.elapsed() < GATE_HOLD));
        (at, open)
    }

    /// The mic test's playback of your own voice, as the others would hear it.
    pub fn hear_yourself(&self, on: bool) {
        if on {
            self.add_source(ECHO, 1.0);
        } else {
            self.remove_source(ECHO);
        }
        self.mic.lock().echo_back = on;
    }

    pub fn hearing_yourself(&self) -> bool {
        self.mic.lock().echo_back
    }

    pub fn set_muted(&self, muted: bool) {
        let mut mic = self.mic.lock();
        mic.muted = muted;
        if muted {
            mic.loud_at = None;
        }
    }

    pub fn set_deaf(&self, deaf: bool) {
        self.mixer.lock().deaf = deaf;
    }

    /// Whether the microphone has heard talking just now.
    pub fn self_talking(&self) -> bool {
        self.mic.lock().loud_at.is_some_and(|at| at.elapsed() < TALK_HOLD)
    }

    pub fn add_source(&self, id: &str, volume: f32) {
        let mut mixer = self.mixer.lock();
        let rate = mixer.out_rate;
        mixer.sources.entry(id.to_string()).or_insert(Source { waiting: VecDeque::new(), playing: false, volume, resampler: Resampler::new(RATE, rate), loud_at: None });
    }

    pub fn remove_source(&self, id: &str) {
        self.mixer.lock().sources.remove(id);
    }

    pub fn set_volume(&self, id: &str, volume: f32) {
        if let Some(source) = self.mixer.lock().sources.get_mut(id) {
            source.volume = volume;
        }
    }

    /// Decoded sound from somebody, at 48kHz.
    pub fn push(&self, id: &str, pcm: &[i16]) {
        let samples: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        let loud = rms(&samples) > TALK_LEVEL;
        let mut mixer = self.mixer.lock();
        let Some(source) = mixer.sources.get_mut(id) else { return };
        if loud {
            source.loud_at = Some(Instant::now());
        }
        let mut out = Vec::with_capacity(samples.len() * 2);
        source.resampler.run(&samples, &mut out);
        source.waiting.extend(out);
        while source.waiting.len() > MOST_WAITING {
            source.waiting.pop_front();
        }
    }

    pub fn talking(&self, id: &str) -> bool {
        self.mixer.lock().sources.get(id).and_then(|s| s.loud_at).is_some_and(|at| at.elapsed() < TALK_HOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_goes_both_ways() {
        let mut enc = Encoder::new().unwrap();
        let mut dec = Decoder::new().unwrap();
        let tone: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16).collect();
        for _ in 0..5 {
            let packet = enc.encode(&tone).unwrap();
            assert!(!packet.is_empty());
            let pcm = dec.decode(&packet);
            assert_eq!(pcm.len(), FRAME);
        }
    }

    #[test]
    fn resamples_to_the_right_length() {
        let mut r = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for _ in 0..100 {
            r.run(&vec![0.5; 441], &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() < 3, "{}", out.len());
    }
}
