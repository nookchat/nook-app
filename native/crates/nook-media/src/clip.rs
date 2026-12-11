//! A clip from a recording, as the web app makes one: the part you chose, as an MP4 of H.264 and
//! AAC that every app plays, small enough for the server. Windows' own Media Foundation decodes
//! the recording (HEVC too, where Windows can) and encodes the clip, on this device.

use std::sync::atomic::AtomicBool;

use crate::recordings::{Kind, Recording};

/// A clip is made to fill this much of the server's limit, for the MP4's own boxes and a bad guess.
const FILL: f64 = 0.9;
const AUDIO_BPS: f64 = 128_000.0;
/// Past this, more bits do not make a game clip look better.
const MOST_VIDEO_BPS: f64 = 12_000_000.0;
/// Below this a clip is mush, and a shorter one is the better answer.
const LEAST_VIDEO_BPS: f64 = 450_000.0;

/// How a clip is made: its size, bitrate, and whether every other frame is left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub longest: u32,
    pub video_bps: u32,
    /// Sixty frames a second become thirty: few bits look better over fewer frames.
    pub half_frames: bool,
}

/// The plan for a part this long, or None when no clip of it fits.
pub fn plan(seconds: f64, max_bytes: u64, fps: f64) -> Option<Plan> {
    plan_at(max_bytes as f64 * FILL * 8.0 / seconds.max(0.5) - AUDIO_BPS, fps)
}

fn plan_at(bps: f64, fps: f64) -> Option<Plan> {
    let video_bps = bps.min(MOST_VIDEO_BPS);
    if video_bps < LEAST_VIDEO_BPS {
        return None;
    }
    let longest = if video_bps >= 5_000_000.0 {
        1920
    } else if video_bps >= 2_500_000.0 {
        1280
    } else {
        854
    };
    Some(Plan { longest, video_bps: video_bps as u32, half_frames: video_bps < 4_000_000.0 && fps > 31.0 })
}

/// The longest part that still makes a clip for this server, in whole seconds.
pub fn longest_clip(max_bytes: u64) -> u32 {
    (max_bytes as f64 * FILL * 8.0 / (LEAST_VIDEO_BPS + AUDIO_BPS)) as u32
}

/// A name for the clip file: the game, and when it was recorded.
pub fn clip_name(rec: &Recording) -> String {
    let when = chrono::DateTime::from_timestamp_millis(rec.at).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H.%M").to_string()).unwrap_or_default();
    let base: String = rec.title.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let base: String = base.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let base = if base.is_empty() { "Clip".to_string() } else { base };
    format!("{base} {when}.mp4").replace("  ", " ")
}

/// Makes the clip from `start` to `end` seconds. `part` hears how far along it is, from 0 to 1.
pub fn make(rec: &Recording, start: f64, end: f64, max_bytes: u64, part: &(dyn Fn(f32) + Sync), stop: &AtomicBool) -> Result<Vec<u8>, String> {
    let seconds = (end - start).max(0.1);
    let (video, sound, from, joined) = match &rec.kind {
        Kind::Steam { dir, piece } => {
            let (v, a, offset) = crate::recordings::join_steam(dir, *piece, start, end, true)?;
            (v.clone(), a, offset, Some(v))
        }
        Kind::File(p) => (p.clone(), Some(p.clone()), start, None),
    };
    let hint = rec.width.zip(rec.height);
    let out = win::make(&video, sound.as_deref(), from, seconds, max_bytes, hint, part, stop);
    if let Some(v) = joined {
        crate::recordings::forget_joined(&v);
    }
    out
}

#[cfg(windows)]
mod win {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::VT_I8;

    use super::{plan, plan_at, Plan, AUDIO_BPS, FILL};

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    const TICKS: f64 = 10_000_000.0;

    fn e(err: windows::core::Error) -> String {
        err.to_string()
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reader(path: &Path, stream: u32) -> Result<IMFSourceReader, String> {
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(e)?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(e)?;
            let url = wide(&path.to_string_lossy());
            let r = MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &attrs).map_err(|err| format!("Windows could not open the recording: {err}"))?;
            let _ = r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            r.SetStreamSelection(stream, true).map_err(|_| if stream == VIDEO { "This recording has no picture.".to_string() } else { "no sound".to_string() })?;
            Ok(r)
        }
    }

    fn seek(reader: &IMFSourceReader, seconds: f64) {
        unsafe {
            let mut at = PROPVARIANT::default();
            (*at.Anonymous.Anonymous).vt = VT_I8;
            (*at.Anonymous.Anonymous).Anonymous.hVal = (seconds * TICKS) as i64;
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &at);
        }
    }

    /// The next sample of a stream and its time in ticks; None at the end.
    fn read(reader: &IMFSourceReader, stream: u32) -> Result<Option<(IMFSample, i64)>, String> {
        loop {
            let mut flags = 0u32;
            let mut stamp = 0i64;
            let mut sample: Option<IMFSample> = None;
            unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut stamp), Some(&mut sample)) }.map_err(|err| format!("The recording could not be read: {err}"))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            if let Some(s) = sample {
                return Ok(Some((s, stamp)));
            }
        }
    }

    fn bytes_of(sample: &IMFSample) -> Option<Vec<u8>> {
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len)).ok()?;
            let out = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            let _ = buffer.Unlock();
            Some(out)
        }
    }

    fn sample_of(bytes: &[u8], at: i64, length: i64) -> windows::core::Result<IMFSample> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(length)?;
            Ok(sample)
        }
    }

    fn pack(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | lo as u64
    }

    /// The visible part (`cw` by `ch`, rows `stride` pixels apart) of a BGRA picture, made smaller
    /// with a box over the pixels each new one covers, and turned to NV12 (BT.709, limited range,
    /// as players expect of HD). Bands of rows are done at once on every core.
    pub(super) fn to_nv12(src: &[u8], stride: usize, cw: usize, ch: usize, dw: usize, dh: usize) -> Vec<u8> {
        let span = |out: usize, from: usize| -> Vec<(usize, usize)> {
            let f = from as f32 / out as f32;
            (0..out)
                .map(|i| {
                    let a = (i as f32 * f) as usize;
                    (a, (((i + 1) as f32 * f) as usize).clamp(a + 1, from))
                })
                .collect()
        };
        let (xs, ys) = (span(dw, cw), span(dh, ch));
        let mut out = vec![0u8; dw * dh * 3 / 2];
        let (luma, chroma) = out.split_at_mut(dw * dh);
        let pairs = dh / 2;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let per = pairs.div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (band, (yc, uvc)) in luma.chunks_mut(per * 2 * dw).zip(chroma.chunks_mut(per * dw)).enumerate() {
                let (xs, ys) = (&xs, &ys);
                scope.spawn(move || {
                    let mut rows = vec![[0i32; 3]; dw * 2];
                    for p in 0..uvc.len() / dw {
                        for dy in 0..2 {
                            let y = (band * per + p) * 2 + dy;
                            let (y0, y1) = ys[y];
                            for (x, &(x0, x1)) in xs.iter().enumerate() {
                                let (mut b, mut g, mut r) = (0u32, 0u32, 0u32);
                                for yy in y0..y1 {
                                    let row = yy * stride * 4;
                                    for px in src[row + x0 * 4..row + x1 * 4].chunks_exact(4) {
                                        b += px[0] as u32;
                                        g += px[1] as u32;
                                        r += px[2] as u32;
                                    }
                                }
                                let n = ((y1 - y0) * (x1 - x0)) as u32;
                                let (r, g, b) = (((r + n / 2) / n) as i32, ((g + n / 2) / n) as i32, ((b + n / 2) / n) as i32);
                                yc[(p * 2 + dy) * dw + x] = (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8)).clamp(0, 255) as u8;
                                rows[dy * dw + x] = [r, g, b];
                            }
                        }
                        for x in 0..dw / 2 {
                            let mut sum = [0i32; 3];
                            for at in [x * 2, x * 2 + 1, dw + x * 2, dw + x * 2 + 1] {
                                for c in 0..3 {
                                    sum[c] += rows[at][c];
                                }
                            }
                            let (r, g, b) = (sum[0] / 4, sum[1] / 4, sum[2] / 4);
                            uvc[p * dw + x * 2] = (128 + ((-26 * r - 87 * g + 112 * b + 128) >> 8)).clamp(0, 255) as u8;
                            uvc[p * dw + x * 2 + 1] = (128 + ((112 * r - 102 * g - 10 * b + 128) >> 8)).clamp(0, 255) as u8;
                        }
                    }
                });
            }
        });
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn make(video: &Path, sound: Option<&Path>, from: f64, seconds: f64, max_bytes: u64, hint: Option<(u32, u32)>, part: &(dyn Fn(f32) + Sync), stop: &AtomicBool) -> Result<Vec<u8>, String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(e)?;
        }
        let fps = {
            let r = reader(video, VIDEO)?;
            unsafe { r.GetNativeMediaType(VIDEO, 0) }.ok().and_then(|t| unsafe { t.GetUINT64(&MF_MT_FRAME_RATE) }.ok()).map(|v| (v >> 32) as f64 / ((v & 0xffff_ffff).max(1)) as f64).unwrap_or(60.0)
        };
        let mut chosen = plan(seconds, max_bytes, fps).ok_or_else(|| format!("That part is too long for this server. Pick {} seconds or less.", super::longest_clip(max_bytes)))?;
        for _ in 0..3 {
            let bytes = encode(video, sound, from, seconds, fps, chosen, hint, part, stop)?;
            if bytes.len() as u64 <= max_bytes {
                return Ok(bytes);
            }
            // The guess was wrong: made again, smaller, by how far over it came out.
            let over = bytes.len() as f64 / (max_bytes as f64 * FILL);
            chosen = plan_at(chosen.video_bps as f64 / over / 1.1, fps).ok_or("That part would not fit on this server. Pick a shorter part.")?;
        }
        Err("That part would not fit on this server. Pick a shorter part.".into())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode(video_path: &Path, sound_path: Option<&Path>, from: f64, seconds: f64, fps: f64, plan: Plan, hint: Option<(u32, u32)>, part: &(dyn Fn(f32) + Sync), stop: &AtomicBool) -> Result<Vec<u8>, String> {
        let video = reader(video_path, VIDEO)?;
        unsafe {
            let ty = MFCreateMediaType().map_err(e)?;
            ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e)?;
            ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(e)?;
            video.SetCurrentMediaType(VIDEO, None, &ty).map_err(|err| format!("Windows cannot decode this recording's video: {err}. HEVC needs the HEVC Video Extensions from the Microsoft Store."))?;
        }
        // The decoder's frames can be taller than the picture (2176 rows for 2160): the
        // picture is the part the aperture says.
        let (sw, sh, cw, ch) = unsafe {
            let ty = video.GetCurrentMediaType(VIDEO).map_err(e)?;
            let size = ty.GetUINT64(&MF_MT_FRAME_SIZE).map_err(e)?;
            let (sw, sh) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
            let mut area = [0u8; 16];
            let native = video.GetNativeMediaType(VIDEO, 0).ok();
            let shown = [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE].iter().flat_map(|k| [(ty.clone(), *k)].into_iter().chain(native.clone().map(|n| (n, *k)))).find_map(|(ty, key)| {
                let mut got = 0u32;
                ty.GetBlob(key, &mut area, Some(&mut got)).ok()?;
                let cw = i32::from_le_bytes([area[8], area[9], area[10], area[11]]) as usize;
                let ch = i32::from_le_bytes([area[12], area[13], area[14], area[15]]) as usize;
                (got >= 16 && cw > 0 && ch > 0 && cw <= sw && ch <= sh).then_some((cw, ch))
            });
            // What the recording says of itself, then the heights decoders pad to sixteen.
            let hinted = hint.map(|(w, h)| (w as usize, h as usize)).filter(|&(w, h)| w > 0 && h > 0 && w <= sw && h <= sh && sh - h < 64);
            let padded = [(1088, 1080), (2176, 2160), (736, 720), (1456, 1440)].iter().find(|(p, _)| *p == sh).map(|&(_, h)| (sw, h));
            let (cw, ch) = shown.or(hinted).or(padded).unwrap_or((sw, sh));
            (sw, sh, cw, ch)
        };
        let scale = (plan.longest as f64 / cw.max(ch) as f64).min(1.0);
        let even = |v: f64| ((v / 2.0).round() as usize * 2).max(2);
        let (dw, dh) = (even(cw as f64 * scale), even(ch as f64 * scale));
        let out_fps = if plan.half_frames { fps / 2.0 } else { fps };
        let (fps_num, fps_den) = ((out_fps * 1000.0).round() as u32, 1000u32);
        let frame_ticks = (TICKS / out_fps) as i64;

        // The sound, as 16-bit PCM, stereo at most.
        let audio = match sound_path {
            Some(p) => reader(p, AUDIO).ok().and_then(|r| unsafe {
                let native = r.GetNativeMediaType(AUDIO, 0).ok()?;
                let channels = native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).clamp(1, 2);
                let ty = MFCreateMediaType().ok()?;
                ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
                ty.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).ok()?;
                ty.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
                ty.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).ok()?;
                r.SetCurrentMediaType(AUDIO, None, &ty).ok()?;
                let now = r.GetCurrentMediaType(AUDIO).ok()?;
                let rate = now.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).ok()?;
                let channels = now.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).ok()?;
                (rate == 44_100 || rate == 48_000).then_some((r, rate, channels))
            }),
            None => None,
        };

        let out_path = std::env::temp_dir().join("Nook").join("clips").join(format!("clip-{:x}.mp4", rand::random::<u64>()));
        let _ = std::fs::create_dir_all(out_path.parent().unwrap());
        let writer = unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(e)?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(e)?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4).map_err(e)?;
            let url = wide(&out_path.to_string_lossy());
            MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, &attrs).map_err(|err| format!("The clip could not be started: {err}"))?
        };
        let v_out = unsafe {
            let out = MFCreateMediaType().map_err(e)?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(e)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, plan.video_bps).map_err(e)?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(e)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(dw as u32, dh as u32)).map_err(e)?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_num, fps_den)).map_err(e)?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).map_err(e)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32).map_err(e)?;
            let index = writer.AddStream(&out).map_err(|err| format!("Windows has no H.264 encoder here: {err}"))?;
            let input = MFCreateMediaType().map_err(e)?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(e)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(e)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, pack(dw as u32, dh as u32)).map_err(e)?;
            input.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_num, fps_den)).map_err(e)?;
            input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).map_err(e)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, dw as u32).map_err(e)?;
            writer.SetInputMediaType(index, &input, None).map_err(|err| format!("The encoder would not take the pictures: {err}"))?;
            index
        };
        let a_out = match &audio {
            Some((_, rate, channels)) => unsafe {
                let out = MFCreateMediaType().map_err(e)?;
                out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(e)?;
                out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).map_err(e)?;
                out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(e)?;
                out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, *rate).map_err(e)?;
                out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, *channels).map_err(e)?;
                out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, (AUDIO_BPS / 8.0) as u32).map_err(e)?;
                let index = writer.AddStream(&out).map_err(e)?;
                let input = MFCreateMediaType().map_err(e)?;
                input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(e)?;
                input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(e)?;
                input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(e)?;
                input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, *rate).map_err(e)?;
                input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, *channels).map_err(e)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2).map_err(e)?;
                input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 2).map_err(e)?;
                writer.SetInputMediaType(index, &input, None).map_err(e)?;
                Some(index)
            },
            None => None,
        };
        unsafe { writer.BeginWriting().map_err(|err| format!("The clip could not be started: {err}"))? };

        // Where the part starts in each stream, in ticks. A joined Steam part starts at its first
        // sample, whatever time that says; a plain file is found by seeking.
        let start_of = |r: &IMFSourceReader, stream: u32| -> Result<(i64, Option<(IMFSample, i64)>), String> {
            if from > 0.0 && matches!(sound_path, Some(p) if p == video_path) {
                seek(r, from);
                return Ok(((from * TICKS) as i64, None));
            }
            let first = read(r, stream)?;
            let base = first.as_ref().map(|(_, t)| *t).unwrap_or(0);
            // A plain file whose part starts at nought, or a joined part `from` past its start.
            Ok((base + (from * TICKS) as i64, first))
        };
        let (v_start, mut v_held) = start_of(&video, VIDEO)?;
        let v_end = v_start + (seconds * TICKS) as i64;
        let (mut a_state, mut a_held) = match &audio {
            Some((r, _, _)) => {
                let (s, held) = start_of(r, AUDIO)?;
                (Some(s), held)
            }
            None => (None, None),
        };
        let mut frames_out: i64 = 0;
        let mut video_done = false;
        let mut audio_done = a_out.is_none();
        let mut a_written: i64 = 0;
        let mut last_frame: Option<Vec<u8>> = None;

        while !(video_done && audio_done) {
            if stop.load(Ordering::Relaxed) {
                unsafe {
                    let _ = writer.Finalize();
                }
                let _ = std::fs::remove_file(&out_path);
                return Err("Stopped.".into());
            }
            // The stream that is behind goes next, so the two stay together in the file.
            let video_turn = !video_done && (audio_done || frames_out * frame_ticks <= a_written);
            if video_turn {
                let next = match v_held.take() {
                    Some(s) => Some(s),
                    None => read(&video, VIDEO)?,
                };
                let Some((sample, at)) = next else {
                    video_done = true;
                    continue;
                };
                if at < v_start - frame_ticks / 2 {
                    continue;
                }
                if at >= v_end {
                    video_done = true;
                    continue;
                }
                // Each frame out takes the newest picture at or before its time.
                let want = v_start + frames_out * frame_ticks;
                if at + frame_ticks / 2 < want {
                    continue;
                }
                let Some(bgra) = bytes_of(&sample) else { continue };
                if bgra.len() < sw * sh * 4 {
                    continue;
                }
                let nv12 = to_nv12(&bgra, sw, cw, ch, dw, dh);
                // A gap in the recording is filled with the picture before it.
                while v_start + frames_out * frame_ticks + frame_ticks / 2 < at {
                    if let Some(prev) = &last_frame {
                        let s = sample_of(prev, frames_out * frame_ticks, frame_ticks).map_err(e)?;
                        unsafe { writer.WriteSample(v_out, &s).map_err(e)? };
                    }
                    frames_out += 1;
                }
                let s = sample_of(&nv12, frames_out * frame_ticks, frame_ticks).map_err(e)?;
                unsafe { writer.WriteSample(v_out, &s).map_err(|err| format!("The clip could not be encoded: {err}"))? };
                last_frame = Some(nv12);
                frames_out += 1;
                part((frames_out as f64 * frame_ticks as f64 / (seconds * TICKS)).min(1.0) as f32);
            } else if let (Some((r, rate, channels)), Some(index), Some(a_start)) = (&audio, a_out, a_state) {
                let next = match a_held.take() {
                    Some(s) => Some(s),
                    None => read(r, AUDIO)?,
                };
                let Some((sample, at)) = next else {
                    audio_done = true;
                    continue;
                };
                let Some(pcm) = bytes_of(&sample) else { continue };
                let frame = (*channels * 2) as usize;
                let count = pcm.len() / frame;
                let length = count as i64 * TICKS as i64 / *rate as i64;
                if at + length <= a_start {
                    continue;
                }
                if at >= v_end - v_start + a_start {
                    audio_done = true;
                    continue;
                }
                // The part of this sample inside the clip.
                let skip = if at < a_start { ((a_start - at) * *rate as i64 / TICKS as i64) as usize } else { 0 };
                let end_at = v_end - v_start + a_start;
                let keep = if at + length > end_at { ((end_at - at) * *rate as i64 / TICKS as i64) as usize } else { count };
                let keep = keep.min(count);
                if keep <= skip {
                    continue;
                }
                let bytes = &pcm[skip * frame..keep * frame];
                let n = (keep - skip) as i64;
                let dur = n * TICKS as i64 / *rate as i64;
                let s = sample_of(bytes, a_written, dur).map_err(e)?;
                unsafe { writer.WriteSample(index, &s).map_err(e)? };
                a_written += dur;
                let _ = a_start;
                a_state = Some(a_start);
            } else {
                audio_done = true;
            }
        }
        if frames_out == 0 {
            unsafe {
                let _ = writer.Finalize();
            }
            let _ = std::fs::remove_file(&out_path);
            return Err("That part of the recording has no pictures.".into());
        }
        unsafe { writer.Finalize().map_err(|err| format!("The clip could not be finished: {err}"))? };
        drop(writer);
        let bytes = std::fs::read(&out_path).map_err(|err| err.to_string())?;
        let _ = std::fs::remove_file(&out_path);
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod win {
    #[allow(clippy::too_many_arguments)]
    pub fn make(_: &std::path::Path, _: Option<&std::path::Path>, _: f64, _: f64, _: u64, _: Option<(u32, u32)>, _: &(dyn Fn(f32) + Sync), _: &std::sync::atomic::AtomicBool) -> Result<Vec<u8>, String> {
        Err("Clips are made on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_fit_the_server() {
        let max = 100 * 1024 * 1024;
        let p = plan(30.0, max, 60.0).unwrap();
        assert_eq!(p.longest, 1920);
        assert!(!p.half_frames);
        let long = plan(600.0, max, 60.0).unwrap();
        assert!(long.longest <= 1280 && long.half_frames);
        assert!(plan(5000.0, max, 60.0).is_none());
        assert!(longest_clip(max) > 600);
    }

    #[cfg(windows)]
    #[test]
    fn a_grey_picture_is_grey_in_nv12() {
        let bgra = vec![128u8; 8 * 4 * 4];
        let out = win::to_nv12(&bgra, 8, 8, 4, 4, 2);
        assert_eq!(out.len(), 4 * 2 * 3 / 2);
        assert!((out[0] as i32 - 126).abs() <= 2, "{}", out[0]);
        assert!((out[8] as i32 - 128).abs() <= 1);
    }
}
