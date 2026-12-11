//! Voice messages, as the web app makes them: the microphone recorded on its own, up to five
//! minutes, and sent as "Voice message" with its length. The file is Opus in Ogg, which every app
//! plays; the ones browsers make, Opus in WebM or AAC in MP4, play here too.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::audio::{self, RATE};

/// A voice message never runs longer than this.
pub const MOST_SECONDS: f32 = 5.0 * 60.0;
/// Shorter than this holds nothing worth sending.
pub const LEAST_SECONDS: f32 = 0.5;
/// The name every voice message has, so the apps can tell one from another audio file.
pub const NAME: &str = "Voice message.ogg";
pub const MIME: &str = "audio/ogg";

pub fn is_voice_message(name: &str) -> bool {
    name.starts_with("Voice message.")
}

/// A recording going on.
pub struct Recording {
    stop: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    level: Arc<AtomicU32>,
    started: Instant,
    stopped: Mutex<Option<Instant>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Opens the microphone you chose in settings and starts recording.
pub fn record() -> Result<Recording, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
    let level = Arc::new(AtomicU32::new(0));
    let (tx, rx) = std::sync::mpsc::channel::<Result<u32, String>>();
    let (stop2, samples2, level2) = (stop.clone(), samples.clone(), level.clone());
    let thread = std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, StreamTrait};
        let host = cpal::default_host();
        let Some(device) = audio::pick(&host, &audio::mic_settings().input, true) else {
            let _ = tx.send(Err("No microphone was found.".into()));
            return;
        };
        let cfg = match device.default_input_config() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(format!("The microphone could not be opened: {e}")));
                return;
            }
        };
        let channels = cfg.channels() as usize;
        let rate = cfg.sample_rate();
        let most = (MOST_SECONDS * rate as f32) as usize + rate as usize;
        let take = move |mono: &mut dyn Iterator<Item = f32>| {
            let mut kept = samples2.lock();
            let mut peak = 0f32;
            for s in mono {
                peak = peak.max(s.abs());
                if kept.len() < most {
                    kept.push(s);
                }
            }
            level2.store((peak.min(1.0) * 1000.0) as u32, Ordering::Relaxed);
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream::<f32, _, _>(
                cfg.config(),
                move |data: &[f32], _| take(&mut data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32)),
                |e| log::warn!("voice message: {e}"),
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream::<i16, _, _>(
                cfg.config(),
                move |data: &[i16], _| take(&mut data.chunks(channels).map(|f| f.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / channels as f32)),
                |e| log::warn!("voice message: {e}"),
                None,
            ),
            other => {
                let _ = tx.send(Err(format!("The microphone gives {other:?} samples, which Nook cannot record.")));
                return;
            }
        };
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(Err(format!("The microphone could not be opened: {e}")));
                return;
            }
        };
        if let Err(e) = stream.play() {
            let _ = tx.send(Err(format!("The microphone could not start: {e}")));
            return;
        }
        let _ = tx.send(Ok(rate));
        while !stop2.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(stream);
    });
    let rate = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "The microphone did not answer.".to_string())??;
    Ok(Recording { stop, samples, rate, level, started: Instant::now(), stopped: Mutex::new(None), thread: Mutex::new(Some(thread)) })
}

impl Recording {
    pub fn seconds(&self) -> f32 {
        self.stopped.lock().unwrap_or_else(Instant::now).duration_since(self.started).as_secs_f32()
    }

    /// How loud it is now, from 0 to 1.
    pub fn level(&self) -> f32 {
        self.level.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Past the longest a voice message runs: it should be finished.
    pub fn full(&self) -> bool {
        self.seconds() >= MOST_SECONDS
    }

    fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stopped.lock().get_or_insert_with(Instant::now);
        if let Some(t) = self.thread.lock().take() {
            let _ = t.join();
        }
    }

    /// Ends it: what was said, mono at 48kHz, or None when it is too short to send.
    pub fn finish(&self) -> Option<Vec<f32>> {
        self.end();
        let raw = std::mem::take(&mut *self.samples.lock());
        let out = resample(&raw, self.rate, RATE);
        let most = (MOST_SECONDS * RATE as f32) as usize;
        let out: Vec<f32> = out.into_iter().take(most).collect();
        (out.len() as f32 / RATE as f32 >= LEAST_SECONDS).then_some(out)
    }

    /// Ends it and throws it away.
    pub fn cancel(&self) {
        self.end();
        self.samples.lock().clear();
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 {
        return samples.to_vec();
    }
    let step = from as f64 / to as f64;
    let n = (samples.len() as f64 / step) as usize;
    (0..n)
        .map(|i| {
            let at = i as f64 * step;
            let a = at.floor() as usize;
            let frac = (at - a as f64) as f32;
            let x = samples.get(a).copied().unwrap_or(0.0);
            let y = samples.get(a + 1).copied().unwrap_or(x);
            x + (y - x) * frac
        })
        .collect()
}

/// The length, in seconds, rounded to a tenth as the web app keeps it.
pub fn seconds_of(samples: &[f32]) -> f64 {
    (samples.len() as f64 / RATE as f64 * 10.0).round() / 10.0
}

// ---- Opus in Ogg ----

/// 20ms at 48kHz.
const FRAME: usize = 960;

/// Mono at 48kHz to an Ogg Opus file, at 64kbps as the web app records.
pub fn encode(samples: &[f32]) -> Option<Vec<u8>> {
    let mut err = 0;
    let enc = unsafe { unsafe_libopus::opus_encoder_create(RATE as i32, 1, unsafe_libopus::OPUS_APPLICATION_VOIP, &mut err) };
    if enc.is_null() || err != 0 {
        return None;
    }
    let mut look_ahead = 0i32;
    unsafe {
        unsafe_libopus::opus_encoder_ctl!(enc, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, 64_000i32);
        unsafe_libopus::opus_encoder_ctl!(enc, unsafe_libopus::OPUS_GET_LOOKAHEAD_REQUEST, &mut look_ahead);
    }
    let pre_skip = look_ahead.max(0) as u16;
    let serial: u32 = rand::random();
    let mut ogg = OggWriter { out: Vec::new(), serial, page: 0 };

    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(1);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    ogg.page(&[&head], 0, 0x02);

    let vendor = b"Nook";
    let mut tags = Vec::new();
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    ogg.page(&[&tags], 0, 0);

    // The end padded with silence, so the last frame is whole and the look-ahead comes out.
    let mut pcm = samples.to_vec();
    let total = pcm.len() + pre_skip as usize;
    pcm.resize(total.div_ceil(FRAME) * FRAME, 0.0);
    let mut packet = vec![0u8; 4000];
    let mut pending: Vec<Vec<u8>> = Vec::new();
    let mut granule: u64 = 0;
    let frames = pcm.len() / FRAME;
    for (i, frame) in pcm.chunks_exact(FRAME).enumerate() {
        let n = unsafe { unsafe_libopus::opus_encode_float(enc, frame.as_ptr(), FRAME as i32, packet.as_mut_ptr(), packet.len() as i32) };
        if n < 0 {
            unsafe { unsafe_libopus::opus_encoder_destroy(enc) };
            return None;
        }
        pending.push(packet[..n as usize].to_vec());
        granule += FRAME as u64;
        let last = i + 1 == frames;
        // About a second a page, as encoders do.
        if pending.len() >= 50 || last {
            let shown = if last { (samples.len() + pre_skip as usize) as u64 } else { granule };
            let parts: Vec<&[u8]> = pending.iter().map(|p| p.as_slice()).collect();
            ogg.page(&parts, shown, if last { 0x04 } else { 0 });
            pending.clear();
        }
    }
    unsafe { unsafe_libopus::opus_encoder_destroy(enc) };
    Some(ogg.out)
}

struct OggWriter {
    out: Vec<u8>,
    serial: u32,
    page: u32,
}

impl OggWriter {
    fn page(&mut self, packets: &[&[u8]], granule: u64, flags: u8) {
        let mut lacing: Vec<u8> = Vec::new();
        for p in packets {
            let mut left = p.len();
            while left >= 255 {
                lacing.push(255);
                left -= 255;
            }
            lacing.push(left as u8);
        }
        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0);
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&self.serial.to_le_bytes());
        self.out.extend_from_slice(&self.page.to_le_bytes());
        self.out.extend_from_slice(&[0, 0, 0, 0]);
        self.out.push(lacing.len() as u8);
        self.out.extend_from_slice(&lacing);
        for p in packets {
            self.out.extend_from_slice(p);
        }
        let crc = crc32(&self.out[start..]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.page += 1;
    }
}

/// Ogg's CRC: polynomial 0x04c11db7, no reflection, starting at zero.
fn crc32(data: &[u8]) -> u32 {
    static TABLE: once_cell::sync::Lazy<[u32; 256]> = once_cell::sync::Lazy::new(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 { (r << 1) ^ 0x04c1_1db7 } else { r << 1 };
            }
            *slot = r;
        }
        t
    });
    data.iter().fold(0u32, |crc, b| (crc << 8) ^ TABLE[((crc >> 24) as u8 ^ b) as usize])
}

// ---- Playing ----

/// Voice messages decoded once, by file id.
static NOTES: once_cell::sync::Lazy<Mutex<std::collections::HashMap<String, Arc<Vec<f32>>>>> = once_cell::sync::Lazy::new(|| Mutex::new(std::collections::HashMap::new()));

/// A voice message's sound, mono at 48kHz: Ogg or WebM Opus, MP4 or any sound file.
pub fn decode(file_id: &str, bytes: &[u8]) -> Option<Arc<Vec<f32>>> {
    if let Some(done) = NOTES.lock().get(file_id) {
        return Some(done.clone());
    }
    let samples = Arc::new(crate::board::decode_up_to(bytes, MOST_SECONDS + 1.0)?);
    NOTES.lock().insert(file_id.to_string(), samples.clone());
    Some(samples)
}

pub fn decoded(file_id: &str) -> Option<Arc<Vec<f32>>> {
    NOTES.lock().get(file_id).cloned()
}

/// What plays now: its id, where in it it started, and when.
static PLAYING: once_cell::sync::Lazy<Mutex<Option<(String, f32, Instant, f32)>>> = once_cell::sync::Lazy::new(|| Mutex::new(None));

const PLAY_ID: &str = "voice-message";

/// Plays a voice message from `from` seconds, stopping any other.
pub fn play(id: &str, samples: &Arc<Vec<f32>>, from: f32) {
    let start = ((from.max(0.0) * RATE as f32) as usize).min(samples.len());
    let rest = Arc::new(samples[start..].to_vec());
    let length = samples.len() as f32 / RATE as f32;
    crate::board::play_here(PLAY_ID, &rest);
    *PLAYING.lock() = Some((id.to_string(), from, Instant::now(), length));
}

pub fn pause() {
    crate::board::stop_here(PLAY_ID);
    *PLAYING.lock() = None;
}

/// The one playing and how far in it is, in seconds; None once it has played to its end.
pub fn playing() -> Option<(String, f32)> {
    let mut now = PLAYING.lock();
    let (id, from, at, length) = now.clone()?;
    let pos = from + at.elapsed().as_secs_f32();
    if pos >= length {
        *now = None;
        return None;
    }
    Some((id, pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_message_comes_back_as_it_went() {
        // A second of a 440Hz tone.
        let tone: Vec<f32> = (0..RATE as usize).map(|i| (i as f32 / RATE as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.5).collect();
        let file = encode(&tone).expect("encoded");
        assert_eq!(&file[0..4], b"OggS");
        let back = crate::board::decode_up_to(&file, 10.0).expect("decoded");
        // The same length, give or take a frame.
        assert!((back.len() as i64 - tone.len() as i64).abs() <= FRAME as i64, "{} against {}", back.len(), tone.len());
        let loud = (back.iter().map(|s| s * s).sum::<f32>() / back.len() as f32).sqrt();
        assert!(loud > 0.25 && loud < 0.45, "loudness {loud}");
    }

    #[test]
    fn ogg_crc_is_the_standard_one() {
        // The CRC of "OggS" with no other bytes, as libogg computes it.
        assert_eq!(crc32(b"OggS"), 0x5fb0_a94f);
    }
}
