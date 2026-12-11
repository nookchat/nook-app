//! Your camera in a voice channel, as the web app sends it: about 640 wide, 24 a second, 600 kbps
//! of H.264, down the video line each voice call keeps for it. Media Foundation reads the camera;
//! OpenH264 makes the pictures small, once for every call.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rtc::media::io::sample_builder::SampleBuilder;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtp::codec::h264::H264Packet;
use tokio::sync::broadcast;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};

use crate::screen::Picture;

pub const WIDTH: u32 = 640;
pub const FRAME_RATE: f32 = 24.0;
pub const BITRATE: u32 = 600_000;
/// A whole picture this often, so somebody who lost some catches up.
const KEY_EVERY: Duration = Duration::from_secs(3);

static SEQ: AtomicU64 = AtomicU64::new(1 << 40);
static UNITS: Lazy<broadcast::Sender<(Bytes, Duration)>> = Lazy::new(|| broadcast::channel(64).0);
static WANT_KEY: AtomicBool = AtomicBool::new(false);
static RUNNING: Lazy<Mutex<Option<Running>>> = Lazy::new(|| Mutex::new(None));

struct Running {
    stop: Arc<AtomicBool>,
    preview: Arc<Mutex<Option<Picture>>>,
}

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

/// The camera's pictures, made small, for each call to send.
pub fn units() -> broadcast::Receiver<(Bytes, Duration)> {
    UNITS.subscribe()
}

/// Asks for a whole picture next, for somebody who just started to watch.
pub fn want_key() {
    WANT_KEY.store(true, Ordering::SeqCst);
}

pub fn on() -> bool {
    RUNNING.lock().is_some()
}

/// What your camera sees, to show you.
pub fn preview() -> Option<Picture> {
    RUNNING.lock().as_ref().and_then(|r| r.preview.lock().clone())
}

pub fn stop() {
    if let Some(r) = RUNNING.lock().take() {
        r.stop.store(true, Ordering::SeqCst);
    }
}

/// Whether this device has a camera at all.
pub fn has_camera() -> bool {
    win::count() > 0
}

/// Turns the camera on. Slow (a second or so), so not on the window's thread; the error says
/// what to do.
pub fn start() -> Result<(), String> {
    if on() {
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let preview = Arc::new(Mutex::new(None));
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let (stop, preview) = (stop.clone(), preview.clone());
        std::thread::Builder::new().name("camera".into()).spawn(move || win::run(stop, preview, tx)).map_err(|e| e.to_string())?;
    }
    match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => {
            *RUNNING.lock() = Some(Running { stop, preview });
            want_key();
            Ok(())
        }
        Ok(Err(err)) => Err(err),
        Err(_) => {
            stop.store(true, Ordering::SeqCst);
            Err("The camera did not start.".into())
        }
    }
}

/// Makes a picture about `WIDTH` wide from BGRA, averaging, with even sides for H.264.
fn shrink(src: &[u8], stride: usize, w: usize, h: usize, out: &mut Vec<u8>) -> (usize, usize) {
    let (dw, dh) = if w as u32 > WIDTH { (WIDTH as usize, ((h * WIDTH as usize / w) & !1).max(2)) } else { (w & !1, h & !1) };
    out.resize(dw * dh * 4, 0);
    for y in 0..dh {
        let (y0, y1) = (y * h / dh, ((y + 1) * h / dh).max(y * h / dh + 1));
        for x in 0..dw {
            let (x0, x1) = (x * w / dw, ((x + 1) * w / dw).max(x * w / dw + 1));
            let mut sum = [0u32; 3];
            for sy in y0..y1 {
                let row = &src[sy * stride..];
                for sx in x0..x1 {
                    let p = &row[sx * 4..sx * 4 + 3];
                    sum[0] += p[0] as u32;
                    sum[1] += p[1] as u32;
                    sum[2] += p[2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (y * dw + x) * 4;
            out[o] = (sum[0] / n) as u8;
            out[o + 1] = (sum[1] / n) as u8;
            out[o + 2] = (sum[2] / n) as u8;
            out[o + 3] = 255;
        }
    }
    (dw, dh)
}

struct Encoder {
    inner: openh264::encoder::Encoder,
    last_key: Instant,
}

impl Encoder {
    fn new() -> Result<Self, String> {
        use openh264::encoder::{BitRate, EncoderConfig, FrameRate, RateControlMode, UsageType};
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(BITRATE))
            .max_frame_rate(FrameRate::from_hz(FRAME_RATE))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(true);
        let inner = openh264::encoder::Encoder::with_api_config(openh264::OpenH264API::from_source(), config).map_err(|e| e.to_string())?;
        Ok(Self { inner, last_key: Instant::now() - KEY_EVERY })
    }

    fn encode(&mut self, bgra: &[u8], w: usize, h: usize, since: Duration) {
        use openh264::formats::{BgraSliceU8, YUVBuffer};
        if UNITS.receiver_count() == 0 {
            return;
        }
        if WANT_KEY.swap(false, Ordering::SeqCst) || self.last_key.elapsed() > KEY_EVERY {
            self.last_key = Instant::now();
            self.inner.force_intra_frame();
        }
        let yuv = YUVBuffer::from_bgra8_source(BgraSliceU8::new(bgra, (w, h)));
        if let Ok(encoded) = self.inner.encode(&yuv) {
            let encoded = encoded.to_vec();
            if !encoded.is_empty() {
                let _ = UNITS.send((Bytes::from(encoded), since));
            }
        }
    }
}

/// Puts the pieces of somebody's camera back together and keeps the newest picture to draw.
pub(crate) async fn watch(track: Arc<dyn TrackRemote>, into: Weak<Mutex<Option<Picture>>>) {
    let ssrc = track.ssrcs().await.first().copied().unwrap_or(0);
    let mut builder = SampleBuilder::new(512, H264Packet::default(), 90_000);
    let Ok(mut decoder) = openh264::decoder::Decoder::new() else { return };
    let mut asked_at = Instant::now() - Duration::from_secs(10);
    let mut shown_at: Option<Instant> = None;
    let mut rgba: Vec<u8> = Vec::new();
    loop {
        // Pictures flow only while their camera is on: ask for a whole one when they start.
        let quiet = shown_at.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if quiet && asked_at.elapsed() > Duration::from_secs(1) {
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
            let (w, h) = match decoder.decode(&sample.data) {
                Ok(Some(yuv)) => {
                    use openh264::formats::YUVSource;
                    let (w, h) = yuv.dimensions();
                    rgba.resize(w * h * 4, 0);
                    yuv.write_rgba8(&mut rgba);
                    (w, h)
                }
                Ok(None) => continue,
                Err(_) => {
                    shown_at = None;
                    continue;
                }
            };
            let mut bgra = rgba.clone();
            for px in bgra.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            let Some(into) = into.upgrade() else { return };
            *into.lock() = Some(Picture { width: w as u32, height: h as u32, bgra: Arc::new(bgra), seq: next_seq() });
            shown_at = Some(Instant::now());
            crate::screen::wake();
        }
    }
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use windows::core::Interface;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

    use super::{next_seq, shrink, Encoder, Picture, FRAME_RATE, WIDTH};

    fn devices() -> windows::core::Result<Vec<IMFActivate>> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(windows::core::Error::empty)?;
            attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
            let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFEnumDeviceSources(&attrs, &mut list, &mut count)?;
            let mut out = Vec::new();
            if !list.is_null() {
                for i in 0..count as usize {
                    if let Some(a) = (*list.add(i)).take() {
                        out.push(a);
                    }
                }
                CoTaskMemFree(Some(list as *const _));
            }
            Ok(out)
        }
    }

    pub fn count() -> usize {
        devices().map(|d| d.len()).unwrap_or(0)
    }

    fn why(err: &windows::core::Error) -> String {
        let code = err.code().0 as u32;
        match code {
            0x80070005 => "Windows will not let Nook use the camera. Turn on Let desktop apps access your camera in Settings, Privacy & security, Camera, then try again.".into(),
            0xC00D3704 | 0xC00D3EA3 | 0x800700AA => "Another program is using the camera. Close it, then try again.".into(),
            _ => format!("The camera did not start: {}", err.message()),
        }
    }

    /// The camera's own size closest above `WIDTH` at a smooth rate, so little is thrown away.
    fn pick_type(reader: &IMFSourceReader) -> Option<IMFMediaType> {
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut best: Option<(i64, IMFMediaType)> = None;
        for i in 0..512 {
            let Ok(ty) = (unsafe { reader.GetNativeMediaType(stream, i) }) else { break };
            let Ok(size) = (unsafe { ty.GetUINT64(&MF_MT_FRAME_SIZE) }) else { continue };
            let (w, h) = ((size >> 32) as i64, (size & 0xffff_ffff) as i64);
            let rate = unsafe { ty.GetUINT64(&MF_MT_FRAME_RATE) }.map(|r| (r >> 32) as f64 / ((r & 0xffff_ffff).max(1)) as f64).unwrap_or(30.0);
            if w <= 0 || h <= 0 {
                continue;
            }
            // Wide enough, then smooth enough, then as small as can be; 16:9 before 4:3.
            let mut score = 0i64;
            if w < WIDTH as i64 {
                score += 1_000_000 + (WIDTH as i64 - w) * 1000;
            } else {
                score += (w - WIDTH as i64) * 10;
            }
            if rate < FRAME_RATE as f64 - 1.0 {
                score += 500_000;
            }
            if (w * 9 - h * 16).abs() > w {
                score += 2000;
            }
            if best.as_ref().is_none_or(|(s, _)| score < *s) {
                best = Some((score, ty));
            }
        }
        best.map(|(_, t)| t)
    }

    fn open() -> Result<(IMFSourceReader, usize, usize), String> {
        let list = devices().map_err(|e| why(&e))?;
        let first = list.into_iter().next().ok_or("There is no camera on this device.")?;
        unsafe {
            let source: IMFMediaSource = first.ActivateObject().map_err(|e| why(&e))?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(|e| why(&e))?;
            let attrs = attrs.ok_or("The camera did not start.")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(|e| why(&e))?;
            let reader = MFCreateSourceReaderFromMediaSource(&source, &attrs).map_err(|e| why(&e))?;
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            if let Some(native) = pick_type(&reader) {
                let _ = reader.SetCurrentMediaType(stream, None, &native);
            }
            let ty = MFCreateMediaType().map_err(|e| why(&e))?;
            ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| why(&e))?;
            ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(|e| why(&e))?;
            reader.SetCurrentMediaType(stream, None, &ty).map_err(|e| why(&e))?;
            let now = reader.GetCurrentMediaType(stream).map_err(|e| why(&e))?;
            let size = now.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| why(&e))?;
            Ok((reader, (size >> 32) as usize, (size & 0xffff_ffff) as usize))
        }
    }

    /// One picture as BGRA rows, top first, whatever way up the buffer holds them.
    fn rows(sample: &IMFSample, w: usize, h: usize, out: &mut Vec<u8>) -> bool {
        unsafe {
            let Ok(buffer) = sample.GetBufferByIndex(0) else { return false };
            out.resize(w * h * 4, 0);
            if let Ok(two) = buffer.cast::<IMF2DBuffer>() {
                let mut line0: *mut u8 = std::ptr::null_mut();
                let mut pitch = 0i32;
                if two.Lock2D(&mut line0, &mut pitch).is_ok() {
                    for y in 0..h {
                        let row = line0.offset(y as isize * pitch as isize);
                        std::ptr::copy_nonoverlapping(row, out.as_mut_ptr().add(y * w * 4), w * 4);
                    }
                    let _ = two.Unlock2D();
                    return true;
                }
            }
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            if buffer.Lock(&mut ptr, None, Some(&mut len)).is_err() {
                return false;
            }
            let have = (len as usize).min(out.len());
            // A plain buffer of RGB32 is bottom-up.
            let stride = w * 4;
            if have >= stride * h {
                for y in 0..h {
                    std::ptr::copy_nonoverlapping(ptr.add((h - 1 - y) * stride), out.as_mut_ptr().add(y * stride), stride);
                }
            }
            let _ = buffer.Unlock();
            have >= stride * h
        }
    }

    pub fn run(stop: Arc<AtomicBool>, preview: Arc<Mutex<Option<Picture>>>, ready: Sender<Result<(), String>>) {
        let (reader, w, h) = match open() {
            Ok(r) => r,
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };
        let mut encoder = match Encoder::new() {
            Ok(e) => e,
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut told = false;
        let (mut full, mut small) = (Vec::new(), Vec::new());
        let gap = Duration::from_secs_f32(1.0 / FRAME_RATE);
        let mut last: Option<Instant> = None;
        let mut failures = 0;
        while !stop.load(Ordering::SeqCst) {
            let mut flags = 0u32;
            let mut sample: Option<IMFSample> = None;
            let read = unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample)) };
            if let Err(err) = read {
                if !told {
                    let _ = ready.send(Err(why(&err)));
                    return;
                }
                failures += 1;
                if failures > 20 {
                    log::warn!("camera: {err}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let now = Instant::now();
            if last.is_some_and(|l| now - l < gap.mul_f32(0.8)) {
                continue;
            }
            let since = last.map(|l| now - l).unwrap_or(gap);
            last = Some(now);
            if !rows(&sample, w, h, &mut full) {
                continue;
            }
            let (dw, dh) = shrink(&full, w * 4, w, h, &mut small);
            if !told {
                told = true;
                let _ = ready.send(Ok(()));
            }
            *preview.lock() = Some(Picture { width: dw as u32, height: dh as u32, bgra: Arc::new(small.clone()), seq: next_seq() });
            crate::screen::wake();
            encoder.encode(&small, dw, dh, since);
        }
        if !told {
            let _ = ready.send(Err("The camera did not start.".into()));
        }
        // Stopped by itself: the camera was taken away or unplugged.
        if !stop.load(Ordering::SeqCst) {
            super::stop();
            crate::screen::wake();
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::Picture;
    use parking_lot::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    pub fn count() -> usize {
        0
    }
    pub fn run(_: Arc<AtomicBool>, _: Arc<Mutex<Option<Picture>>>, ready: std::sync::mpsc::Sender<Result<(), String>>) {
        let _ = ready.send(Err("There is no camera on this device.".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_to_even_sides_about_640_wide() {
        let (w, h) = (1280, 720);
        let src = vec![100u8; w * h * 4];
        let mut out = Vec::new();
        assert_eq!(shrink(&src, w * 4, w, h, &mut out), (640, 360));
        assert!(out.chunks_exact(4).all(|p| p == [100, 100, 100, 255]));
        assert_eq!(shrink(&src[..(321 * 241 * 4)], 321 * 4, 321, 241, &mut out), (320, 240));
    }

    #[test]
    fn what_is_sent_decodes_to_the_picture() {
        let mut units = units();
        let mut enc = Encoder::new().unwrap();
        let (w, h) = (640usize, 360usize);
        // Left half reddish, right half blue, in BGRA.
        let mut pic = vec![0u8; w * h * 4];
        for (i, px) in pic.chunks_exact_mut(4).enumerate() {
            let left = i % w < w / 2;
            px.copy_from_slice(if left { &[40, 60, 200, 255] } else { &[200, 80, 30, 255] });
        }
        for _ in 0..5 {
            enc.encode(&pic, w, h, Duration::from_millis(41));
        }
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let mut got = None;
        while let Ok((unit, _)) = units.try_recv() {
            if let Ok(Some(yuv)) = decoder.decode(&unit) {
                use openh264::formats::YUVSource;
                let (dw, dh) = yuv.dimensions();
                let mut rgba = vec![0u8; dw * dh * 4];
                yuv.write_rgba8(&mut rgba);
                got = Some((dw, dh, rgba));
            }
        }
        let (dw, dh, rgba) = got.expect("a decoded picture");
        assert_eq!((dw, dh), (w, h));
        let at = |x: usize, y: usize| &rgba[(y * dw + x) * 4..(y * dw + x) * 4 + 3];
        let (l, r) = (at(100, 180), at(540, 180));
        assert!(l[0] > 150 && l[2] < 90, "left {l:?}");
        assert!(r[2] > 150 && r[0] < 90, "right {r:?}");
    }

    #[test]
    #[ignore]
    fn cameras_here() {
        eprintln!("cameras: {}", win::count());
    }

    #[test]
    #[ignore]
    fn the_camera_shows_something() {
        start().unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let p = preview().expect("a picture");
        eprintln!("{}x{}", p.width, p.height);
        stop();
    }
}
