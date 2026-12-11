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
    /// What the speakers play, brought to 48kHz and cut into 10ms.
    resampler: Resampler,
    render: Vec<f32>,
    scratch: Vec<f32>,
}

/// 10ms at 48kHz: what the audio processing and RNNoise take at a time.
const TEN_MS: usize = 480;

impl Apm {
    fn new(s: &MicSettings) -> Self {
        let mut apm = Self { proc: None, resampler: Resampler::new(RATE, RATE), render: Vec::new(), scratch: vec![0.0; TEN_MS] };
        apm.configure(s);
        apm
    }

    fn configure(&mut self, s: &MicSettings) {
        use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression};
        if !(s.echo || s.denoise || s.auto_gain) {
            self.proc = None;
            return;
        }
        let config = sonora::Config {
            high_pass_filter: Some(HighPassFilter::default()),
            echo_canceller: s.echo.then(EchoCanceller::default),
            noise_suppression: s.denoise.then(NoiseSuppression::default),
            gain_controller2: s.auto_gain.then(|| GainController2 { adaptive_digital: Some(AdaptiveDigital::default()), ..Default::default() }),
            ..Default::default()
        };
        match self.proc.as_mut() {
            Some(p) => p.apply_config(config),
            None => {
                self.proc = Some(
                    sonora::AudioProcessing::builder().config(config).capture_config(sonora::StreamConfig::new(RATE, 1)).render_config(sonora::StreamConfig::new(RATE, 1)).build(),
                );
            }
        }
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
}

/// RNNoise, which takes 10ms at a time, on samples the size of 16-bit ones.
struct Smart {
    state: Box<nnnoiseless::DenoiseState<'static>>,
    buf_in: Vec<f32>,
    buf_out: Vec<f32>,
}

impl Smart {
    fn new() -> Self {
        Self { state: nnnoiseless::DenoiseState::new(), buf_in: vec![0.0; TEN_MS], buf_out: vec![0.0; TEN_MS] }
    }

    fn run(&mut self, frame: &mut [f32]) {
        for chunk in frame.chunks_mut(TEN_MS) {
            if chunk.len() != TEN_MS {
                continue;
            }
            for (to, from) in self.buf_in.iter_mut().zip(chunk.iter()) {
                *to = *from * 32768.0;
            }
            self.state.process_frame(&mut self.buf_out, &self.buf_in);
            for (to, from) in chunk.iter_mut().zip(self.buf_out.iter()) {
                *to = *from / 32768.0;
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
    /// The neural denoiser (RNNoise), on top of the noise suppression.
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
    saved.insert("echo".into(), next.echo.into());
    saved.insert("denoise".into(), next.denoise.into());
    saved.insert("gain".into(), next.auto_gain.into());
    saved.insert("smart".into(), next.smart.into());
    saved.insert("voice".into(), next.voice.clone().into());
    saved.insert("eq".into(), crate::dsp::gains_json(&next.eq));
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
            smart: settings.smart.then(Smart::new),
            eq: crate::dsp::Equalizer::new(settings.eq),
            changer: crate::dsp::VoiceChanger::new(&settings.voice),
        }));
        let apm = Arc::new(Mutex::new(Apm::new(&settings)));
        let engine = Self { mixer, mic, apm, frames, streams: Mutex::new(Arc::new(AtomicBool::new(true))) };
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
            match (s.smart, mic.smart.is_some()) {
                (true, false) => mic.smart = Some(Smart::new()),
                (false, true) => mic.smart = None,
                _ => {}
            }
            mic.eq.set(s.eq);
            if mic.changer.as_ref().map(|c| c.id()).unwrap_or("off") != crate::dsp::clean_voice(&s.voice) {
                mic.changer = crate::dsp::VoiceChanger::new(&s.voice);
            }
        }
        self.apm.lock().configure(s);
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
        let apm = self.apm.clone();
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
                    apm.lock().set_out_rate(out_rate);
                    let apm_in = apm.clone();
                    let apm_out = apm.clone();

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
                            let tone = TEST_TONE.load(Ordering::Relaxed);
                            if tone {
                                frame.iter_mut().enumerate().for_each(|(i, s)| *s = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.3);
                            } else {
                                // As the web app: the driver's cleaning, then RNNoise, then the
                                // equalizer, the input volume and the voice changer; the gate last.
                                apm_in.lock().capture(&mut frame);
                                if let Some(smart) = mic.smart.as_mut() {
                                    smart.run(&mut frame);
                                }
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
                        drop(mixer);
                        for s in mixed.iter_mut() {
                            *s = s.clamp(-1.0, 1.0);
                        }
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
    fn cleaning_keeps_up_with_the_mic() {
        let settings = MicSettings::default();
        let mut apm = Apm::new(&settings);
        apm.set_out_rate(44_100);
        let mut smart = Smart::new();
        let started = Instant::now();
        let frames = 100; // two seconds of sound
        for n in 0..frames {
            let speaker: Vec<f32> = (0..882).map(|i| ((n * 882 + i) as f32 * 0.03).sin() * 0.2).collect();
            apm.played(&speaker);
            let mut frame: Vec<f32> = (0..FRAME).map(|i| ((n * FRAME + i) as f32 * 0.05).sin() * 0.1 + (rand::random::<f32>() - 0.5) * 0.02).collect();
            apm.capture(&mut frame);
            smart.run(&mut frame);
            assert!(frame.iter().all(|s| s.is_finite()));
        }
        let each = started.elapsed() / frames as u32;
        // 20ms of sound must take well under 20ms to clean, even in a slow build.
        assert!(each < Duration::from_millis(10), "{each:?} for each 20ms");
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
