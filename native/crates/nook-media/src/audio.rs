//! The microphone and the speakers. The microphone is cut into 20ms Opus frames, sent to every
//! call at once. What each person sends is decoded into a buffer of its own, and the speakers
//! play all of them, mixed.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ndarray::Array2;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tokio::sync::broadcast;

use crate::dsp::{Limiter, Resampler};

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

/// What voices are sent at, unless the space asks for less: past this, nobody can tell Opus from
/// the sound itself, for one channel.
pub const VOICE_BITRATE: i32 = 128_000;

/// The most a space may ask for. Opus itself stops at 260 for one channel.
pub const MOST_VOICE_BITRATE: i32 = 256_000;

/// Opus, from the C library turned into Rust.
pub struct Encoder(*mut unsafe_libopus::OpusEncoder, i32);
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new() -> Option<Self> {
        let mut err = 0;
        let st = unsafe { unsafe_libopus::opus_encoder_create(RATE as i32, 1, unsafe_libopus::OPUS_APPLICATION_AUDIO, &mut err) };
        if st.is_null() || err != 0 {
            return None;
        }
        unsafe {
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, VOICE_BITRATE);
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_COMPLEXITY_REQUEST, 10i32);
            // No spare copies of lost packets (in-band FEC): they hold Opus to its telephone codec
            // below 8kHz, for a worse sound all the time. Told of losses, it leans less on the
            // packet before, so one that is lost is guessed at better.
            unsafe_libopus::opus_encoder_ctl!(st, unsafe_libopus::OPUS_SET_PACKET_LOSS_PERC_REQUEST, 5i32);
        }
        Some(Self(st, VOICE_BITRATE))
    }

    /// Takes the space's limit as soon as it changes, in the middle of a call too.
    fn keep_to(&mut self, bitrate: i32) {
        if self.1 != bitrate {
            self.1 = bitrate;
            unsafe { unsafe_libopus::opus_encoder_ctl!(self.0, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, bitrate) };
        }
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

struct Source {
    waiting: VecDeque<f32>,
    playing: bool,
    volume: f32,
    resampler: Resampler,
    loud_at: Option<Instant>,
    /// Whose sound it is, when it is a person: their volume, mute and equalizer go with the key.
    key: Option<String>,
    eq: crate::dsp::Equalizer,
}

impl Source {
    fn new(volume: f32, out_rate: u32) -> Self {
        Self { waiting: VecDeque::new(), playing: false, volume, resampler: Resampler::new(RATE, out_rate), loud_at: None, key: None, eq: crate::dsp::Equalizer::new([0.0; 5]) }
    }
}

/// WebRTC's own audio processing, as a browser runs it under getUserMedia: echo cancellation,
/// noise suppression, automatic gain and a high-pass filter. The echo canceller is told what the
/// speakers play, so it can take that back out of the mic.
struct Apm {
    proc: Option<sonora::AudioProcessing>,
    /// Automatic gain, apart from the rest: it comes after the neural filter. Before it, it would
    /// turn the keyboard up between words, and hand the filter a louder noise to take out.
    gain: Option<sonora::AudioProcessing>,
    /// What the speakers play, brought to 48kHz and cut into 10ms.
    resampler: Resampler,
    render: Vec<f32>,
    scratch: Vec<f32>,
}

/// 10ms at 48kHz: what the audio processing and the neural filter take at a time.
const TEN_MS: usize = 480;

impl Apm {
    fn new(s: &MicSettings) -> Self {
        let mut apm = Self { proc: None, gain: None, resampler: Resampler::new(RATE, RATE), render: Vec::new(), scratch: vec![0.0; TEN_MS] };
        apm.configure(s);
        apm
    }

    fn configure(&mut self, s: &MicSettings) {
        use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression};
        fn put(slot: &mut Option<sonora::AudioProcessing>, config: Option<sonora::Config>) {
            match (slot.as_mut(), config) {
                (_, None) => *slot = None,
                (Some(p), Some(config)) => p.apply_config(config),
                (None, Some(config)) => {
                    *slot = Some(sonora::AudioProcessing::builder().config(config).capture_config(sonora::StreamConfig::new(RATE, 1)).render_config(sonora::StreamConfig::new(RATE, 1)).build());
                }
            }
        }
        // The neural filter takes out what the plain one does, and does it better on the sound as
        // it was: one after the other only wears the voice down.
        let denoise = s.denoise && !s.smart;
        let cleaning = (s.echo || s.denoise || s.auto_gain || s.smart).then(|| sonora::Config {
            high_pass_filter: Some(HighPassFilter::default()),
            echo_canceller: s.echo.then(EchoCanceller::default),
            noise_suppression: denoise.then(NoiseSuppression::default),
            ..Default::default()
        });
        put(&mut self.proc, cleaning);
        let gain = s.auto_gain.then(|| sonora::Config { gain_controller2: Some(GainController2 { adaptive_digital: Some(AdaptiveDigital::default()), ..Default::default() }), ..Default::default() });
        put(&mut self.gain, gain);
    }

    fn set_out_rate(&mut self, out_rate: u32) {
        self.resampler = Resampler::new(out_rate, RATE);
        self.render.clear();
    }

    /// What the speakers are about to play, at their own rate.
    fn played(&mut self, mono: &[f32]) {
        let Some(proc) = self.proc.as_mut() else { return };
        self.resampler.run(mono, &mut self.render);
        while self.render.len() >= TEN_MS {
            let chunk: Vec<f32> = self.render.drain(..TEN_MS).collect();
            let _ = proc.process_render_f32(&[&chunk], &mut [&mut self.scratch[..]]);
        }
        // The speakers ran ahead of the mic: the oldest goes, so the canceller does not fall behind.
        if self.render.len() > TEN_MS * 20 {
            self.render.clear();
        }
    }

    /// The mic's 20ms, cleaned in place.
    fn capture(&mut self, frame: &mut [f32]) {
        let Some(proc) = self.proc.as_mut() else { return };
        for chunk in frame.chunks_mut(TEN_MS) {
            if chunk.len() != TEN_MS {
                continue;
            }
            let src = chunk.to_vec();
            // About what a sound card adds both ways; the canceller finds the rest itself.
            let _ = proc.set_stream_delay_ms(40);
            let _ = proc.process_capture_f32(&[&src], &mut [chunk]);
        }
    }

    /// Automatic gain, on the mic's 20ms once it is clean.
    fn level(&mut self, frame: &mut [f32]) {
        let Some(gain) = self.gain.as_mut() else { return };
        for chunk in frame.chunks_exact_mut(TEN_MS) {
            let src = chunk.to_vec();
            let _ = gain.process_capture_f32(&[&src], &mut [chunk]);
        }
    }
}

/// DeepFilterNet 3: a neural filter that keeps the voice and takes out the rest, keyboards and
/// clicks too, and leaves the voice itself as it was. It takes 10ms at a time and adds 30ms.
struct Smart {
    net: deep_filter_rt::tract::DfTract,
    noisy: Array2<f32>,
    clean: Array2<f32>,
}

impl Smart {
    /// Reads the model, which takes about a tenth of a second: not for under a lock.
    fn new() -> Option<Self> {
        use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
        // Its own limits cut the quiet ends of words to nothing, and let a click through under a
        // loud voice. With these it works on all but what it is sure holds no voice (it answers from
        // -15dB, only noise, to 35dB, only voice), and that goes to silence.
        let params = RuntimeParams::default_with_ch(1).with_thresholds(-14.5, 35.0, 35.0);
        match DfTract::new(DfParams::default(), &params) {
            Ok(net) => Some(Self { net, noisy: Array2::zeros((1, TEN_MS)), clean: Array2::zeros((1, TEN_MS)) }),
            Err(err) => {
                log::warn!("the noise filter did not start: {err}");
                None
            }
        }
    }

    fn run(&mut self, frame: &mut [f32]) {
        for chunk in frame.chunks_exact_mut(TEN_MS) {
            for (to, from) in self.noisy.iter_mut().zip(chunk.iter()) {
                // The model logs a warning for each piece that touches full scale.
                *to = from.clamp(-0.999, 0.999);
            }
            if self.net.process(self.noisy.view(), self.clean.view_mut()).is_ok() {
                for (to, from) in chunk.iter_mut().zip(self.clean.iter()) {
                    *to = if from.is_finite() { *from } else { 0.0 };
                }
            }
        }
    }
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
    smart: Option<Smart>,
    eq: crate::dsp::Equalizer,
    changer: Option<crate::dsp::VoiceChanger>,
    limiter: Limiter,
    /// How far the gate is open, 0 to 1, where the last frame left it.
    gate: f32,
}

/// Opens or shuts the gate over 5ms: at once, it clicks.
fn gate(frame: &mut [f32], at: &mut f32, open: bool) {
    let target = if open { 1.0 } else { 0.0 };
    let step = 1.0 / (RATE as f32 * 0.005);
    for s in frame.iter_mut() {
        *at += (target - *at).clamp(-step, step);
        *s *= *at;
    }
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
    /// Echo cancellation: what the speakers play is taken back out of the mic.
    pub echo: bool,
    /// Noise suppression, WebRTC's own, as a browser's driver does it.
    pub denoise: bool,
    /// Automatic gain: a quiet voice is brought up, a loud one down.
    pub auto_gain: bool,
    /// The neural filter (DeepFilterNet), in place of the noise suppression.
    pub smart: bool,
    /// The voice changer's effect, by id.
    pub voice: String,
    /// Your own voice's equalizer: five band gains in dB.
    pub eq: [f32; 5],
}

impl Default for MicSettings {
    fn default() -> Self {
        Self {
            input: String::new(),
            output: String::new(),
            input_volume: 1.0,
            output_volume: 1.0,
            auto_sensitivity: true,
            threshold: -45.0,
            echo: true,
            denoise: true,
            auto_gain: true,
            smart: true,
            voice: "off".into(),
            eq: [0.0; 5],
        }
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
        echo: saved.get("echo").and_then(|v| v.as_bool()) != Some(false),
        denoise: saved.get("denoise").and_then(|v| v.as_bool()) != Some(false),
        auto_gain: saved.get("gain").and_then(|v| v.as_bool()) != Some(false),
        smart: saved.get("smart").and_then(|v| v.as_bool()) != Some(false),
        voice: crate::dsp::clean_voice(saved.get("voice").and_then(|v| v.as_str()).unwrap_or("off")).to_string(),
        eq: crate::dsp::gains_from(saved.get("eq")),
    };
    *held = Some(s.clone());
    s
}

/// Saves the sound settings and puts them to work at once, in a call or the mic test. A new
/// microphone or speaker opens in place of the old one, and the calls carry on.
/// Err says why a device just picked did not open: the sound then stays on the one before.
pub fn set_mic_settings(next: MicSettings) -> Result<(), String> {
    let before = mic_settings();
    save_mic_settings(&next);
    let Some(engine) = running() else { return Ok(()) };
    engine.apply(&next);
    if before.input == next.input && before.output == next.output {
        return Ok(());
    }
    engine.reopen().map_err(|err| {
        log::warn!("sound: {err}");
        // What worked before goes on: a call must not go silent over a device that will not open.
        save_mic_settings(&MicSettings { input: before.input, output: before.output, ..mic_settings() });
        match engine.reopen() {
            Ok(()) => format!("{err} Nook went back to the one before."),
            Err(again) => {
                log::warn!("sound: {again}");
                err
            }
        }
    })
}

fn save_mic_settings(next: &MicSettings) {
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
    saved.insert("echo".into(), next.echo.into());
    saved.insert("denoise".into(), next.denoise.into());
    saved.insert("gain".into(), next.auto_gain.into());
    saved.insert("smart".into(), next.smart.into());
    saved.insert("voice".into(), next.voice.clone().into());
    saved.insert("eq".into(), crate::dsp::gains_json(&next.eq));
    store.set_json(SETTINGS_KEY, &serde_json::Value::Object(saved));
}

/// Runs something that touches the sound devices on a thread of its own. The sound library marks
/// the thread it is on for good, and Windows lends the app's worker threads out again: one marked
/// so makes opening a device fail later, with "Cannot change thread mode after it is set".
fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    std::thread::Builder::new().name("nook-devices".into()).spawn(work).ok()?.join().ok()
}

/// The microphones and the speakers there are, by name.
pub fn devices() -> (Vec<String>, Vec<String>) {
    apart(list_devices).unwrap_or_default()
}

fn list_devices() -> (Vec<String>, Vec<String>) {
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
    apart(|| system_names(&cpal::default_host())).unwrap_or_default()
}

fn system_names(host: &cpal::Host) -> (String, String) {
    (host.default_input_device().map(|d| d.to_string()).unwrap_or_default(), host.default_output_device().map(|d| d.to_string()).unwrap_or_default())
}

/// Whether a stream is over after this, and the sound has to be opened again. The rest are passing
/// troubles: a late buffer, or a device the stream has already followed.
fn ends_stream(kind: cpal::ErrorKind) -> bool {
    !matches!(kind, cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged)
}

/// Writes down what a stream says went wrong, and marks the sound lost when that ended it.
fn on_trouble(what: &'static str, lost: &Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    let lost = lost.clone();
    move |e| {
        log::warn!("{what}: {e}");
        if ends_stream(e.kind()) {
            lost.store(true, Ordering::SeqCst);
        }
    }
}

/// Whether the device picked by name is here. The system's own always counts as here.
fn is_here(host: &cpal::Host, name: &str, input: bool) -> bool {
    name.is_empty() || pick(host, name, input).is_some_and(|d| d.to_string() == name)
}

/// For checks: the sound is lost, as when its device is unplugged.
#[cfg(test)]
static LOSE: AtomicBool = AtomicBool::new(false);

/// How long to wait before opening lost sound again, and between tries.
const REOPEN_AFTER: Duration = Duration::from_millis(700);
/// How often to look for the device picked, while another stands in for it.
const LOOK_EVERY: Duration = Duration::from_secs(3);

/// Waits, unless told to stop. Whether to go on.
fn wait(stop: &AtomicBool, time: Duration) -> bool {
    let until = Instant::now() + time;
    while Instant::now() < until {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !stop.load(Ordering::SeqCst)
}

/// Says in the log why nobody hears the mic, once each time it goes quiet: the device gives
/// nothing, the cleaning takes it all out, or it stays under the sensitivity line.
#[derive(Default)]
struct Hush {
    frames: usize,
    heard: f32,
    cleaned: f32,
    sent: bool,
    said: Option<&'static str>,
}

impl Hush {
    /// Ten seconds of 20ms frames.
    const SPAN: usize = 500;
    /// As loud as talking close by, as RMS (-45dB).
    const VOICE: f32 = 0.0056;

    /// One frame: its level from the device and once cleaned, and whether it went out. Gives what
    /// to write down, when there is something new to say.
    fn note(&mut self, heard: f32, cleaned: f32, open: bool) -> Option<&'static str> {
        self.heard = self.heard.max(heard);
        self.cleaned = self.cleaned.max(cleaned);
        self.sent |= open && cleaned > 0.0;
        self.frames += 1;
        if self.frames < Self::SPAN {
            return None;
        }
        let why = if self.heard == 0.0 {
            Some("the device gives only silence: it may be muted in the system")
        } else if self.heard < Self::VOICE || self.sent {
            None
        } else if self.cleaned < Self::VOICE {
            Some("it hears sound, but the cleaning takes it all out")
        } else {
            Some("it hears sound, but it stays under the sensitivity line")
        };
        let fresh = why.filter(|w| self.said != Some(*w));
        *self = Self { said: why, ..Self::default() };
        fresh
    }
}

pub struct Engine {
    mixer: Arc<Mutex<Mixer>>,
    mic: Arc<Mutex<Mic>>,
    apm: Arc<Mutex<Apm>>,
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
    let taken = ENGINE.lock().take();
    if let Some(engine) = taken {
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
pub(crate) fn pick(host: &cpal::Host, name: &str, input: bool) -> Option<cpal::Device> {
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

/// The system's own device as `pick` gives it follows the system when another is chosen there, but
/// opens by way of Windows' shared worker threads, which can refuse. This is the same device opened
/// straight.
fn pick_straight(host: &cpal::Host, name: &str, input: bool) -> Option<cpal::Device> {
    if !name.is_empty() {
        return pick(host, name, input);
    }
    let (own_in, own_out) = system_names(host);
    pick(host, if input { &own_in } else { &own_out }, input)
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
            smart: if settings.smart { Smart::new() } else { None },
            eq: crate::dsp::Equalizer::new(settings.eq),
            changer: crate::dsp::VoiceChanger::new(&settings.voice),
            limiter: Limiter::new(),
            gate: 0.0,
        }));
        let apm = Arc::new(Mutex::new(Apm::new(&settings)));
        let engine = Self { mixer, mic, apm, frames, streams: Mutex::new(Arc::new(AtomicBool::new(true))) };
        engine.reopen()?;
        Ok(engine)
    }

    /// Puts the settings to work: the volumes and the gate.
    fn apply(&self, s: &MicSettings) {
        // Before the lock: reading the model would hold up the mic.
        let fresh = if s.smart && self.mic.lock().smart.is_none() { Smart::new() } else { None };
        {
            let mut mic = self.mic.lock();
            mic.gain = s.input_volume;
            mic.always_open = s.auto_sensitivity;
            mic.threshold = s.threshold;
            if !s.smart {
                mic.smart = None;
            } else if fresh.is_some() {
                mic.smart = fresh;
            }
            mic.eq.set(s.eq);
            if mic.changer.as_ref().map(|c| c.id()).unwrap_or("off") != crate::dsp::clean_voice(&s.voice) {
                mic.changer = crate::dsp::VoiceChanger::new(&s.voice);
            }
        }
        self.apm.lock().configure(s);
        self.mixer.lock().master = s.output_volume;
    }

    /// Opens the chosen microphone and speakers, letting go of any open before. Should they go
    /// away, they are opened again once they are back.
    pub fn reopen(&self) -> Result<(), String> {
        self.streams.lock().store(true, Ordering::SeqCst);
        self.open_streams(pick).or_else(|err| {
            log::warn!("sound: {err} Trying again.");
            self.open_streams(pick_straight)
        })
    }

    fn open_streams(&self, pick: fn(&cpal::Host, &str, bool) -> Option<cpal::Device>) -> Result<(), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let settings = mic_settings();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let frames_out = self.frames.clone();
        let stop_seen = stop.clone();
        let mixer = self.mixer.clone();
        let mic = self.mic.clone();
        let apm = self.apm.clone();
        // The streams live on a thread of their own, and stop when told.
        std::thread::Builder::new()
            .name("nook-audio".into())
            .spawn(move || {
                let build = |pick: fn(&cpal::Host, &str, bool) -> Option<cpal::Device>, lost: &Arc<AtomicBool>| -> Result<_, String> {
                    let host = cpal::default_host();
                    let here = (is_here(&host, &settings.input, true), is_here(&host, &settings.output, false));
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
                    apm.lock().set_out_rate(out_rate);
                    let apm_in = apm.clone();
                    let apm_out = apm.clone();

                    let mic_in = mic.clone();
                    let mixer_echo = mixer.clone();
                    let frames_in = frames_out.clone();
                    let mut hush = Hush::default();
                    let mut take = move |mono: &[f32]| {
                        let mut mic = mic_in.lock();
                        let mut fresh = Vec::with_capacity(mono.len() * 2);
                        mic.resampler.run(mono, &mut fresh);
                        mic.raw.extend_from_slice(&fresh);
                        while mic.raw.len() >= FRAME {
                            let mut frame: Vec<f32> = mic.raw.drain(..FRAME).collect();
                            let tone = TEST_TONE.load(Ordering::Relaxed);
                            let heard = rms(&frame);
                            if tone {
                                frame.iter_mut().enumerate().for_each(|(i, s)| *s = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.3);
                            } else {
                                // The echo first, then the neural filter, and only then automatic
                                // gain, so it brings up a voice and not the room. Then the equalizer,
                                // the input volume and the voice changer; the gate last.
                                apm_in.lock().capture(&mut frame);
                                if let Some(smart) = mic.smart.as_mut() {
                                    smart.run(&mut frame);
                                }
                                apm_in.lock().level(&mut frame);
                                mic.eq.run(&mut frame);
                            }
                            let gain = mic.gain;
                            if (gain - 1.0).abs() > 1e-3 {
                                frame.iter_mut().for_each(|s| *s *= gain);
                            }
                            if !tone {
                                if let Some(changer) = mic.changer.as_mut() {
                                    changer.run(&mut frame);
                                }
                            }
                            let level = rms(&frame);
                            let db = if level > 0.0 { 20.0 * level.log10() } else { -120.0 };
                            mic.level_db = db;
                            if db > mic.threshold {
                                mic.open_at = Some(Instant::now());
                            }
                            let open = mic.always_open || mic.open_at.is_some_and(|at| at.elapsed() < GATE_HOLD);
                            let open = open && !mic.muted;
                            if mic.muted {
                                hush = Hush::default();
                            } else if let Some(why) = hush.note(heard, level, open) {
                                log::warn!("microphone: {why}");
                            }
                            if open && level > TALK_LEVEL {
                                mic.loud_at = Some(Instant::now());
                            }
                            let Mic { limiter, gate: at, .. } = &mut *mic;
                            limiter.run(&mut frame);
                            gate(&mut frame, at, open);
                            let pcm: Vec<i16> = frame.iter().map(|s| (s * 32767.0).round() as i16).collect();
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
                            mic.encoder.keep_to(crate::limits::voice_bitrate());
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
                            on_trouble("microphone", lost),
                            None,
                        ),
                        cpal::SampleFormat::I16 => input.build_input_stream::<i16, _, _>(
                            in_cfg.config(),
                            move |data, _| {
                                let mono: Vec<f32> = data.chunks(in_channels).map(|c| c.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / in_channels as f32).collect();
                                take(&mono);
                            },
                            on_trouble("microphone", lost),
                            None,
                        ),
                        other => return Err(format!("The microphone speaks a format Nook does not: {other:?}")),
                    }
                    .map_err(|e| format!("The microphone would not open: {e}"))?;

                    let mixer_out = mixer.clone();
                    let mut mixed: Vec<f32> = Vec::new();
                    let mut limiter = Limiter::new();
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
                        drop(mixer);
                        limiter.run(&mut mixed);
                        apm_out.lock().played(&mixed);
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
                            on_trouble("speakers", lost),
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
                            on_trouble("speakers", lost),
                            None,
                        ),
                        other => return Err(format!("The speakers speak a format Nook does not: {other:?}")),
                    }
                    .map_err(|e| format!("The speakers would not open: {e}"))?;
                    in_stream.play().map_err(|e| format!("The microphone would not start: {e}"))?;
                    out_stream.play().map_err(|e| format!("The speakers would not start: {e}"))?;
                    Ok((in_stream, out_stream, here))
                };
                let mut lost = Arc::new(AtomicBool::new(false));
                let mut held = match build(pick, &lost) {
                    Ok(streams) => {
                        let _ = ready_tx.send(Ok(()));
                        streams
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                loop {
                    let mut looked = Instant::now();
                    loop {
                        if stop_seen.load(Ordering::SeqCst) {
                            return;
                        }
                        #[cfg(test)]
                        if LOSE.swap(false, Ordering::SeqCst) {
                            lost.store(true, Ordering::SeqCst);
                        }
                        if lost.load(Ordering::SeqCst) {
                            log::warn!("sound: a device went away. Opening the sound again.");
                            break;
                        }
                        // Another device stands in for the one picked: back to that once it is here.
                        let (input_here, output_here) = held.2;
                        if !(input_here && output_here) && looked.elapsed() >= LOOK_EVERY {
                            looked = Instant::now();
                            let host = cpal::default_host();
                            if (!input_here && is_here(&host, &settings.input, true)) || (!output_here && is_here(&host, &settings.output, false)) {
                                log::info!("sound: the device picked is back.");
                                break;
                            }
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    drop(held);
                    {
                        let mut mic = mic.lock();
                        mic.level_db = QUIET_DB;
                        mic.open_at = None;
                        mic.loud_at = None;
                    }
                    let mut told = false;
                    held = loop {
                        // Windows takes a moment to settle after a device comes or goes.
                        if !wait(&stop_seen, REOPEN_AFTER) {
                            return;
                        }
                        lost = Arc::new(AtomicBool::new(false));
                        match build(pick, &lost).or_else(|_| build(pick_straight, &lost)) {
                            Ok(streams) => break streams,
                            Err(err) if !told => {
                                told = true;
                                log::warn!("sound: {err} Trying until it opens.");
                            }
                            Err(_) => {}
                        }
                    };
                    log::info!("sound: open again.");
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
        mixer.sources.entry(id.to_string()).or_insert_with(|| Source::new(volume, rate));
    }

    /// A person's sound: their volume, mute and equalizer, as you keep them for their key.
    pub fn add_person(&self, id: &str, key: &str) {
        let heard = crate::people::heard(key);
        let mut mixer = self.mixer.lock();
        let rate = mixer.out_rate;
        let source = mixer.sources.entry(id.to_string()).or_insert_with(|| Source::new(1.0, rate));
        source.key = Some(key.to_string());
        source.volume = heard.level();
        source.eq.set(heard.eq);
    }

    /// Reads each person's volume, mute and equalizer again, after one changed.
    pub fn refresh_people(&self) {
        let mut mixer = self.mixer.lock();
        for source in mixer.sources.values_mut() {
            if let Some(key) = &source.key {
                let heard = crate::people::heard(key);
                source.volume = heard.level();
                source.eq.set(heard.eq);
            }
        }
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
        let mut samples: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        let loud = rms(&samples) > TALK_LEVEL;
        let mut mixer = self.mixer.lock();
        let Some(source) = mixer.sources.get_mut(id) else { return };
        source.eq.run(&mut samples);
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

    /// A whole sound at 48kHz, queued at once: not trimmed as a voice is, so it plays to its end.
    pub fn push_f32(&self, id: &str, samples: &[f32]) {
        let mut mixer = self.mixer.lock();
        let Some(source) = mixer.sources.get_mut(id) else { return };
        let mut out = Vec::with_capacity(samples.len() * 2);
        source.resampler.run(samples, &mut out);
        source.waiting.extend(out);
        source.playing = true;
    }

    pub fn talking(&self, id: &str) -> bool {
        self.mixer.lock().sources.get(id).and_then(|s| s.loud_at).is_some_and(|at| at.elapsed() < TALK_HOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lost_device_opens_the_sound_again() {
        use cpal::ErrorKind::*;
        assert!([DeviceNotAvailable, StreamInvalidated, BackendError].into_iter().all(ends_stream));
        assert!(![Xrun, RealtimeDenied, DeviceChanged].into_iter().any(ends_stream));
    }

    #[test]
    fn a_silent_mic_says_why_once() {
        let run = |hush: &mut Hush, heard, cleaned, open| (0..Hush::SPAN).filter_map(|_| hush.note(heard, cleaned, open)).collect::<Vec<_>>();
        let mut hush = Hush::default();
        assert!(run(&mut hush, 0.0, 0.0, true)[0].contains("muted"));
        assert!(run(&mut hush, 0.0, 0.0, true).is_empty());
        assert!(run(&mut hush, 0.05, 0.05, true).is_empty());
        assert!(run(&mut hush, 0.05, 0.0, false)[0].contains("cleaning"));
        assert!(run(&mut hush, 0.05, 0.05, false)[0].contains("line"));
        // A quiet room is no trouble.
        assert!(run(&mut hush, 0.001, 0.0, false).is_empty());
    }

    /// Needs a real microphone and speakers: cargo test -- --ignored the_mic_comes_back
    #[test]
    #[ignore]
    fn the_mic_comes_back() {
        let engine = Engine::open().unwrap();
        let mut frames = engine.frames();
        let mut count = |time: Duration| {
            std::thread::sleep(time);
            let mut n = 0;
            loop {
                match frames.try_recv() {
                    Ok(_) => n += 1,
                    Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                    Err(_) => return n,
                }
            }
        };
        assert!(count(Duration::from_secs(1)) > 20, "the mic opens");
        for _ in 0..3 {
            LOSE.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(400));
            count(Duration::ZERO);
            assert_eq!(count(Duration::from_millis(200)), 0, "the mic is let go");
            std::thread::sleep(Duration::from_secs(2));
            count(Duration::ZERO);
            assert!(count(Duration::from_secs(1)) > 20, "the mic is back");
        }
        engine.streams.lock().store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        count(Duration::ZERO);
        assert_eq!(count(Duration::from_secs(2)), 0, "it stays closed once stopped");
    }

    #[test]
    fn cleaning_keeps_up_with_the_mic() {
        let settings = MicSettings::default();
        let mut apm = Apm::new(&settings);
        apm.set_out_rate(44_100);
        let mut smart = Smart::new().expect("the filter's model reads");
        let started = Instant::now();
        let frames = 100; // two seconds of sound
        for n in 0..frames {
            let speaker: Vec<f32> = (0..882).map(|i| ((n * 882 + i) as f32 * 0.03).sin() * 0.2).collect();
            apm.played(&speaker);
            let mut frame: Vec<f32> = (0..FRAME).map(|i| ((n * FRAME + i) as f32 * 0.05).sin() * 0.1 + (rand::random::<f32>() - 0.5) * 0.02).collect();
            apm.capture(&mut frame);
            smart.run(&mut frame);
            apm.level(&mut frame);
            assert!(frame.iter().all(|s| s.is_finite()));
        }
        let each = started.elapsed() / frames as u32;
        // 20ms of sound must take well under 20ms to clean, even in a slow build.
        assert!(each < Duration::from_millis(10), "{each:?} for each 20ms");
    }

    #[test]
    fn the_most_a_space_may_ask_for_is_sent() {
        let sent = |bitrate: i32| {
            let mut enc = Encoder::new().unwrap();
            let mut dec = Decoder::new().unwrap();
            enc.keep_to(bitrate);
            let mut bytes = 0;
            for n in 0..100 {
                let frame: Vec<i16> = (0..FRAME).map(|i| ((((n * FRAME + i) as f32 * 0.05).sin() * 0.3 + (rand::random::<f32>() - 0.5) * 0.4) * 16000.0) as i16).collect();
                let packet = enc.encode(&frame).unwrap();
                // One packet of the network, with room for what goes round it.
                assert!(packet.len() < 1150, "{}", packet.len());
                assert_eq!(dec.decode(&packet).len(), FRAME);
                bytes += packet.len();
            }
            bytes as i32 * 8 / 2 // two seconds
        };
        let (usual, most) = (sent(VOICE_BITRATE), sent(MOST_VOICE_BITRATE));
        assert!(usual < 140_000 && most > 240_000, "{usual} and {most} bits a second");
    }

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

    /// Sharp clicks of noise, a few each second, as keys make.
    fn typing(seconds: usize) -> Vec<f32> {
        let mut seed = 7u32;
        (0..seconds * RATE as usize)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / 8_388_608.0 - 1.0;
                let since = (i % 6_700) as f32 / RATE as f32;
                noise * 0.3 * (-since * 250.0).exp() + noise * 0.0005
            })
            .collect()
    }

    /// A keyboard goes, even with automatic gain on, which brings up whatever the filter leaves.
    /// These even clicks of plain noise are harder than a real keyboard, which goes to silence.
    #[test]
    fn typing_is_taken_out() {
        let settings = MicSettings::default();
        let mut apm = Apm::new(&settings);
        let mut smart = Smart::new().unwrap();
        let heard = typing(6);
        let mut sent = Vec::new();
        for frame in heard.chunks_exact(FRAME) {
            let mut frame = frame.to_vec();
            apm.capture(&mut frame);
            smart.run(&mut frame);
            apm.level(&mut frame);
            sent.extend(frame);
        }
        let from = RATE as usize * 2;
        let (before, after) = (rms(&heard[from..]), rms(&sent[from..]));
        assert!(after < before * 0.0316, "{before} in, {after} out: less than 30dB taken out");
    }

    /// The whole range of hearing goes out, in Opus's music codec: the first byte of a packet says.
    #[test]
    fn opus_sends_the_whole_range() {
        let mut enc = Encoder::new().unwrap();
        let mut bytes = 0;
        for n in 0..100 {
            let pcm: Vec<i16> = (0..FRAME).map(|i| ((((n * FRAME + i) as f32 * 0.03).sin() * 6000.0) + (rand::random::<f32>() - 0.5) * 3000.0) as i16).collect();
            let packet = enc.encode(&pcm).unwrap();
            let config = packet[0] >> 3;
            assert!((28..=31).contains(&config), "config {config} is not full band CELT");
            bytes += packet.len();
        }
        assert!(bytes * 8 / 2 > 100_000, "{} bits a second", bytes * 8 / 2);
    }

    #[test]
    fn the_gate_does_not_click() {
        let mut at = 0.0;
        let mut frame = vec![1.0; FRAME];
        gate(&mut frame, &mut at, true);
        assert!(frame.windows(2).all(|w| (w[1] - w[0]).abs() < 0.01));
        assert_eq!(at, 1.0);
        let mut frame = vec![1.0; FRAME];
        gate(&mut frame, &mut at, false);
        assert_eq!(frame[FRAME - 1], 0.0);
        assert_eq!(at, 0.0);
    }
}
