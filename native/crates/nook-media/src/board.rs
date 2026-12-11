//! The soundboard's sounds, played on this device as the web app plays them: each person in the
//! voice channel plays the sound themselves when told to, so it is never sent as voice. Sounds
//! people add are WAV files (the web app's sound maker makes them); each is brought to the same
//! loudness and cut at ten seconds.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::audio::{self, RATE};

/// Longest a sound plays for.
pub const MOST_SECONDS: f32 = 10.0;
/// The loudness every sound is brought to: about EBU R128's -23 LUFS, measured as RMS.
const TARGET_DB: f32 = -23.0;
/// A quiet recording is turned up this much at most, so its hiss does not come up with it.
const MOST_GAIN: f32 = 4.0;

/// Sounds decoded once, by their file id.
static CLIPS: Lazy<Mutex<HashMap<String, Arc<Vec<f32>>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn cached(file_id: &str) -> Option<Arc<Vec<f32>>> {
    CLIPS.lock().get(file_id).cloned()
}

/// Decodes a WAV file to mono at 48kHz, levelled, at most ten seconds.
pub fn decode(file_id: &str, bytes: &[u8]) -> Option<Arc<Vec<f32>>> {
    let (rate, channels, samples) = read_sound(bytes, MOST_SECONDS + 1.0)?;
    let frames = samples.len() / channels.max(1);
    let most = (MOST_SECONDS * rate as f32) as usize;
    let mono: Vec<f32> = (0..frames.min(most)).map(|f| samples[f * channels..(f + 1) * channels].iter().sum::<f32>() / channels as f32).collect();
    let mut out = if rate == RATE {
        mono
    } else {
        let step = rate as f64 / RATE as f64;
        let n = (mono.len() as f64 / step) as usize;
        (0..n)
            .map(|i| {
                let at = i as f64 * step;
                let a = at.floor() as usize;
                let frac = (at - a as f64) as f32;
                let x = mono.get(a).copied().unwrap_or(0.0);
                let y = mono.get(a + 1).copied().unwrap_or(x);
                x + (y - x) * frac
            })
            .collect()
    };
    level(&mut out);
    // A short fade at the end, so a cut does not click.
    let fade = (RATE as usize / 100).min(out.len());
    let len = out.len();
    for (i, s) in out[len - fade..].iter_mut().enumerate() {
        *s *= 1.0 - i as f32 / fade as f32;
    }
    let clip = Arc::new(out);
    CLIPS.lock().insert(file_id.to_string(), clip.clone());
    Some(clip)
}

/// Any sound file to mono at 48kHz, as it is: the app's own cues are mastered already.
pub fn decode_plain(bytes: &[u8]) -> Option<Vec<f32>> {
    decode_up_to(bytes, SOURCE_MOST_SECONDS)
}

/// Rate, channels and samples of any sound file this app reads, up to `most` seconds of it.
fn read_sound(bytes: &[u8], most: f32) -> Option<(u32, usize, Vec<f32>)> {
    read_wav(bytes).or_else(|| read_ogg_opus(bytes, most)).or_else(|| read_any(bytes, most))
}

/// Any sound file to mono at 48kHz, as it is, up to `most` seconds of it.
pub fn decode_up_to(bytes: &[u8], most: f32) -> Option<Vec<f32>> {
    let (rate, channels, samples) = read_sound(bytes, most)?;
    let frames = samples.len() / channels.max(1);
    let mono: Vec<f32> = (0..frames).map(|f| samples[f * channels..(f + 1) * channels].iter().sum::<f32>() / channels as f32).collect();
    if rate == RATE {
        return Some(mono);
    }
    let step = rate as f64 / RATE as f64;
    let n = (mono.len() as f64 / step) as usize;
    Some(
        (0..n)
            .map(|i| {
                let at = i as f64 * step;
                let a = at.floor() as usize;
                let frac = (at - a as f64) as f32;
                let x = mono.get(a).copied().unwrap_or(0.0);
                let y = mono.get(a + 1).copied().unwrap_or(x);
                x + (y - x) * frac
            })
            .collect(),
    )
}

fn level(samples: &mut [f32]) {
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    if peak == 0.0 {
        return;
    }
    // Loudness over the parts that are not silence.
    let loud: Vec<f32> = samples.iter().copied().filter(|s| s.abs() > 0.001).collect();
    if loud.is_empty() {
        return;
    }
    let rms = (loud.iter().map(|s| s * s).sum::<f32>() / loud.len() as f32).sqrt();
    let db = 20.0 * rms.log10();
    let gain = 10f32.powf((TARGET_DB - db) / 20.0).min(MOST_GAIN).min(1.0 / peak);
    samples.iter_mut().for_each(|s| *s *= gain);
}

/// Rate, channels, and the samples interleaved from -1 to 1. PCM of 8, 16, 24 or 32 bits, or float.
fn read_wav(b: &[u8]) -> Option<(u32, usize, Vec<f32>)> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut at = 12;
    let mut fmt: Option<(u16, usize, u32, u16)> = None;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let size = u32_at(at + 4) as usize;
        let body = at + 8;
        let end = (body + size).min(b.len());
        if id == b"fmt " && size >= 16 {
            let mut format = u16_at(body);
            // WAVE_FORMAT_EXTENSIBLE: the real format is the first two bytes of the sub-format.
            if format == 0xFFFE && size >= 26 {
                format = u16_at(body + 24);
            }
            fmt = Some((format, u16_at(body + 2) as usize, u32_at(body + 4), u16_at(body + 14)));
        } else if id == b"data" {
            let (format, channels, rate, bits) = fmt?;
            let data = &b[body..end];
            let samples: Vec<f32> = match (format, bits) {
                (1, 8) => data.iter().map(|v| (*v as f32 - 128.0) / 128.0).collect(),
                (1, 16) => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
                (1, 24) => data.chunks_exact(3).map(|c| (((c[2] as i32) << 24 | (c[1] as i32) << 16 | (c[0] as i32) << 8) >> 8) as f32 / 8_388_608.0).collect(),
                (1, 32) => data.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0).collect(),
                (3, 32) => data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
                _ => return None,
            };
            return (channels > 0 && rate > 0).then_some((rate, channels, samples));
        }
        at = body + size + (size & 1);
    }
    None
}

/// Opus in Ogg, as a browser records it: the pages read here, the packets decoded by libopus.
fn read_ogg_opus(b: &[u8], most: f32) -> Option<(u32, usize, Vec<f32>)> {
    if b.len() < 27 || &b[0..4] != b"OggS" {
        return None;
    }
    // The packets of the first stream, put back together from the pages' segments.
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    let mut serial: Option<u32> = None;
    let mut at = 0;
    while at + 27 <= b.len() && &b[at..at + 4] == b"OggS" {
        let page_serial = u32::from_le_bytes([b[at + 14], b[at + 15], b[at + 16], b[at + 17]]);
        let count = b[at + 26] as usize;
        let table = at + 27;
        if table + count > b.len() {
            break;
        }
        let mut body = table + count;
        let mine = *serial.get_or_insert(page_serial) == page_serial;
        for &lace in &b[table..table + count] {
            let end = (body + lace as usize).min(b.len());
            if mine {
                partial.extend_from_slice(&b[body..end]);
                if lace < 255 {
                    packets.push(std::mem::take(&mut partial));
                }
            }
            body = end;
        }
        at = body;
    }
    let head = packets.first()?;
    if head.len() < 19 || &head[0..8] != b"OpusHead" {
        return None;
    }
    let pre_skip = u16::from_le_bytes([head[10], head[11]]) as usize;
    let mut err = 0;
    let decoder = unsafe { unsafe_libopus::opus_decoder_create(RATE as i32, 1, &mut err) };
    if decoder.is_null() || err != 0 {
        return None;
    }
    let mut out: Vec<f32> = Vec::new();
    // The longest an Opus packet lasts: 120ms.
    let mut pcm = vec![0f32; 5760];
    for packet in packets.iter().skip(2).filter(|p| !p.is_empty()) {
        let n = unsafe { unsafe_libopus::opus_decode_float(decoder, packet.as_ptr(), packet.len() as i32, pcm.as_mut_ptr(), pcm.len() as i32, 0) };
        if n > 0 {
            out.extend_from_slice(&pcm[..n as usize]);
        }
        if out.len() as f32 > most * RATE as f32 {
            break;
        }
    }
    unsafe { unsafe_libopus::opus_decoder_destroy(decoder) };
    let out: Vec<f32> = out.into_iter().skip(pre_skip).collect();
    (!out.is_empty()).then_some((RATE, 1, out))
}

/// Any other sound file: MP3, OGG, FLAC, AAC or M4A, as older apps added them before they made WAVs.
fn read_any(bytes: &[u8], most: f32) -> Option<(u32, usize, Vec<f32>)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let stream = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default());
    let probed = symphonia::default::get_probe().format(&Hint::new(), stream, &FormatOptions::default(), &MetadataOptions::default()).ok()?;
    let mut format = probed.format;
    // A video's first track is its picture: the sound is the first track something can decode.
    let found = format.tracks().iter().find_map(|t| symphonia::default::get_codecs().make(&t.codec_params, &DecoderOptions::default()).ok().map(|d| (t.clone(), d)));
    let Some((track, mut decoder)) = found else {
        // Opus in WebM, as Chrome records a voice message: symphonia reads the packets, libopus
        // decodes them.
        let opus = format.tracks().iter().find(|t| t.codec_params.codec == symphonia::core::codecs::CODEC_TYPE_OPUS)?.id;
        let mut err = 0;
        let decoder = unsafe { unsafe_libopus::opus_decoder_create(RATE as i32, 1, &mut err) };
        if decoder.is_null() || err != 0 {
            return None;
        }
        let mut out: Vec<f32> = Vec::new();
        let mut pcm = vec![0f32; 5760];
        while let Ok(packet) = format.next_packet() {
            if packet.track_id() != opus || packet.data.is_empty() {
                continue;
            }
            let n = unsafe { unsafe_libopus::opus_decode_float(decoder, packet.data.as_ptr(), packet.data.len() as i32, pcm.as_mut_ptr(), pcm.len() as i32, 0) };
            if n > 0 {
                out.extend_from_slice(&pcm[..n as usize]);
            }
            if out.len() as f32 > most * RATE as f32 {
                break;
            }
        }
        unsafe { unsafe_libopus::opus_decoder_destroy(decoder) };
        return (!out.is_empty()).then_some((RATE, 1, out));
    };
    let mut rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels = track.codec_params.channels.map(|c| c.count()).unwrap_or(0);
    let mut out: Vec<f32> = Vec::new();
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track.id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else { continue };
        let spec = *decoded.spec();
        rate = spec.rate;
        channels = spec.channels.count();
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        out.extend_from_slice(buf.samples());
        // Enough of it, and no more.
        if rate > 0 && channels > 0 && (out.len() / channels) as f32 > most * rate as f32 {
            break;
        }
    }
    (rate > 0 && channels > 0 && !out.is_empty()).then_some((rate, channels, out))
}

/// Plays a sound through the speakers, with the voices: a fresh play of the same sound replaces it.
pub fn play(file_id: &str, clip: &Arc<Vec<f32>>) -> f32 {
    let Some(engine) = audio::running() else { return 0.0 };
    let id = format!("board:{file_id}");
    engine.remove_source(&id);
    engine.add_source(&id, 1.0);
    engine.push_f32(&id, clip);
    clip.len() as f32 / RATE as f32
}

/// Plays a sound to this device only, to hear it before playing it for everybody. In a call it
/// goes with the voices; out of one, through speakers opened for it alone, never the microphone.
pub fn preview(clip: &Arc<Vec<f32>>) {
    play_here("board:preview", clip);
}

/// Sounds playing on speakers of their own, by id: a fresh play of one stops the last.
static ALONE: Lazy<Mutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// Stops a sound played here, at once.
pub fn stop_here(id: &str) {
    if let Some(engine) = audio::running() {
        engine.remove_source(id);
    }
    if let Some(flag) = ALONE.lock().remove(id) {
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Plays a sound on this device only: with the voices in a call, else on speakers opened for it.
pub fn play_here(id: &str, clip: &Arc<Vec<f32>>) {
    stop_here(id);
    if let Some(engine) = audio::running() {
        engine.add_source(id, 1.0);
        engine.push_f32(id, clip);
        return;
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    ALONE.lock().insert(id.to_string(), stop.clone());
    use cpal::traits::{DeviceTrait, StreamTrait};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let clip = clip.clone();
    std::thread::spawn(move || {
        let host = cpal::default_host();
        let Some(device) = audio::pick(&host, &audio::mic_settings().output, false) else { return };
        let Ok(cfg) = device.default_output_config() else { return };
        let channels = cfg.channels() as usize;
        let step = RATE as f64 / cfg.sample_rate() as f64;
        let at = Arc::new(AtomicUsize::new(0));
        let total = (clip.len() as f64 / step) as usize;
        let (c2, a2) = (clip.clone(), at.clone());
        let sample = move |i: usize| -> f32 {
            let pos = i as f64 * step;
            let a = pos.floor() as usize;
            let frac = (pos - a as f64) as f32;
            let x = c2.get(a).copied().unwrap_or(0.0);
            let y = c2.get(a + 1).copied().unwrap_or(x);
            x + (y - x) * frac
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream::<f32, _, _>(
                cfg.config(),
                move |data: &mut [f32], _| {
                    for frame in data.chunks_mut(channels) {
                        let s = sample(a2.fetch_add(1, Ordering::Relaxed));
                        frame.iter_mut().for_each(|x| *x = s);
                    }
                },
                |e| log::warn!("preview: {e}"),
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream::<i16, _, _>(
                cfg.config(),
                move |data: &mut [i16], _| {
                    for frame in data.chunks_mut(channels) {
                        let s = sample(a2.fetch_add(1, Ordering::Relaxed));
                        frame.iter_mut().for_each(|x| *x = (s * 32767.0) as i16);
                    }
                },
                |e| log::warn!("preview: {e}"),
                None,
            ),
            _ => return,
        };
        let Ok(stream) = stream else { return };
        if stream.play().is_err() {
            return;
        }
        while at.load(Ordering::Relaxed) < total + 4800 && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        drop(stream);
    });
}

/// Longest source a sound is cut from, and its biggest file.
pub const SOURCE_MOST_SECONDS: f32 = 600.0;
pub const SOURCE_MOST_BYTES: usize = 40 * 1024 * 1024;
/// The biggest sound file the board takes, as the web app's.
pub const MOST_SOUND_BYTES: usize = 2 * 1024 * 1024;
/// The ends of a cut fade this long, so it does not click.
const FADE_SECONDS: f32 = 0.008;

/// The part of `samples` (mono at 48kHz) from `start` to `end` seconds, faded at both ends.
pub fn cut(samples: &[f32], start: f32, end: f32) -> Vec<f32> {
    let from = ((start.max(0.0) * RATE as f32) as usize).min(samples.len());
    let to = ((end.max(0.0) * RATE as f32) as usize).clamp(from, samples.len());
    let mut part = samples[from..to].to_vec();
    let fade = ((FADE_SECONDS * RATE as f32) as usize).min(part.len() / 2);
    let n = part.len();
    for i in 0..fade {
        let g = i as f32 / fade as f32;
        part[i] *= g;
        part[n - 1 - i] *= g;
    }
    part
}

/// Mono 48kHz samples as a 16-bit WAV file, which every Nook app plays.
pub fn wav_of(samples: &[f32]) -> Vec<u8> {
    let bytes = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(bytes as u32).to_le_bytes());
    for &v in samples {
        let v = v.clamp(-1.0, 1.0);
        let n = if v < 0.0 { v * 32768.0 } else { v * 32767.0 } as i16;
        out.extend_from_slice(&n.to_le_bytes());
    }
    out
}

/// The loudest point in each of `bins` even parts of `samples`, for drawing the wave.
pub fn peaks(samples: &[f32], bins: usize) -> Vec<f32> {
    if samples.is_empty() || bins == 0 {
        return vec![0.0; bins];
    }
    (0..bins)
        .map(|b| {
            let from = b * samples.len() / bins;
            let to = ((b + 1) * samples.len() / bins).max(from + 1).min(samples.len());
            samples[from..to].iter().fold(0f32, |m, v| m.max(v.abs()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cut_comes_back_as_it_went() {
        let tone: Vec<f32> = (0..RATE as usize).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let part = cut(&tone, 0.25, 0.75);
        assert_eq!(part.len(), RATE as usize / 2);
        assert_eq!(part[0], 0.0);
        let wav = wav_of(&part);
        let back = decode_plain(&wav).unwrap();
        assert_eq!(back.len(), part.len());
        assert!((back[1000] - part[1000]).abs() < 0.001);
        assert_eq!(peaks(&tone, 10).len(), 10);
    }

    use super::*;

    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut b = Vec::new();
        let data_len = (samples.len() * 2) as u32;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_wav_decodes_to_mono_at_48k() {
        let tone: Vec<i16> = (0..44_100 * 2).map(|i| (((i / 2) as f32 * 0.05).sin() * 8000.0) as i16).collect();
        let clip = decode("t1", &wav(44_100, 2, &tone)).expect("decodes");
        assert!((clip.len() as i64 - 48_000).abs() < 10, "{}", clip.len());
        assert!(clip.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn a_long_sound_is_cut_at_ten_seconds() {
        let long: Vec<i16> = (0..48_000 * 15).map(|i| ((i as f32 * 0.01).sin() * 3000.0) as i16).collect();
        let clip = decode("t2", &wav(48_000, 1, &long)).expect("decodes");
        assert_eq!(clip.len(), 48_000 * 10);
    }

    #[test]
    fn an_mp3_decodes_too() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../public/sounds/join.mp3");
        let bytes = std::fs::read(path).expect("the app's join sound");
        let clip = decode("t4", &bytes).expect("decodes");
        assert!(clip.len() > 4800, "{}", clip.len());
        assert!(clip.iter().any(|s| s.abs() > 0.01));
    }

    #[test]
    fn not_a_wav_is_nothing() {
        assert!(decode("t3", b"ID3 not a wav").is_none());
    }
}
