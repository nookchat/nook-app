//! Videos played in the app, decoded by Windows' own Media Foundation: MP4 (H.264, HEVC where
//! installed) and whatever else the system can open, with no codec of our own. A player runs on
//! a thread of its own, keeps the newest frame for the window to draw, and plays the sound on
//! the speakers, the sound's clock leading the pictures.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::screen::Picture;

/// What a player was asked to do, and where it is.
#[derive(Default)]
struct Control {
    playing: bool,
    seek_to: Option<f64>,
    stopped: bool,
}

struct Inner {
    control: Mutex<Control>,
    wake: Condvar,
    frame: Mutex<Option<Picture>>,
    /// Seconds into the video of the frame shown, and its length, in thousandths.
    position_ms: AtomicU64,
    duration_ms: AtomicU64,
    volume: Mutex<f32>,
    ended: AtomicBool,
    failed: Mutex<Option<String>>,
    /// Frames shown and their size, for whoever wants to know.
    shown: AtomicU64,
    seq: AtomicU64,
    on_frame: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Where a video comes from: its bytes, or an address the system fetches.
#[derive(Clone)]
pub enum Source {
    Bytes(Arc<Vec<u8>>),
    Url(String),
}

#[derive(Clone, Copy)]
pub struct Options {
    /// With sound: the speakers open for it.
    pub sound: bool,
    /// Starts again at the end.
    pub looping: bool,
    /// Plays as soon as it opens.
    pub autoplay: bool,
    /// Pictures no wider than this, to save memory for a small tile. 0 keeps them whole.
    pub most_width: u32,
}

#[derive(Clone)]
pub struct Player(Arc<Inner>);

impl Player {
    pub fn open(source: Source, options: Options, on_frame: Option<Arc<dyn Fn() + Send + Sync>>) -> Player {
        let inner = Arc::new(Inner {
            control: Mutex::new(Control { playing: options.autoplay, ..Default::default() }),
            wake: Condvar::new(),
            frame: Mutex::new(None),
            position_ms: AtomicU64::new(0),
            duration_ms: AtomicU64::new(0),
            volume: Mutex::new(1.0),
            ended: AtomicBool::new(false),
            failed: Mutex::new(None),
            shown: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            on_frame,
        });
        let held = inner.clone();
        std::thread::Builder::new()
            .name("nook-video".into())
            .spawn(move || {
                #[cfg(windows)]
                if let Err(err) = win::run(&held, source, options) {
                    log::warn!("video: {err}");
                    *held.failed.lock() = Some(err);
                    held.tell();
                }
                #[cfg(not(windows))]
                {
                    let _ = (source, options);
                    *held.failed.lock() = Some("Videos play in the app on Windows.".into());
                }
            })
            .ok();
        Player(inner)
    }

    pub fn picture(&self) -> Option<Picture> {
        self.0.frame.lock().clone()
    }

    pub fn playing(&self) -> bool {
        self.0.control.lock().playing
    }

    pub fn play(&self) {
        let mut c = self.0.control.lock();
        if self.0.ended.swap(false, Ordering::SeqCst) {
            c.seek_to = Some(0.0);
        }
        c.playing = true;
        self.0.wake.notify_all();
    }

    pub fn pause(&self) {
        self.0.control.lock().playing = false;
        self.0.wake.notify_all();
    }

    pub fn toggle(&self) {
        if self.playing() {
            self.pause()
        } else {
            self.play()
        }
    }

    pub fn seek(&self, seconds: f64) {
        self.0.ended.store(false, Ordering::SeqCst);
        self.0.control.lock().seek_to = Some(seconds.max(0.0));
        self.0.wake.notify_all();
    }

    pub fn position(&self) -> f64 {
        self.0.position_ms.load(Ordering::Relaxed) as f64 / 1000.0
    }

    pub fn duration(&self) -> f64 {
        self.0.duration_ms.load(Ordering::Relaxed) as f64 / 1000.0
    }

    pub fn set_volume(&self, volume: f32) {
        *self.0.volume.lock() = volume.clamp(0.0, 1.0);
    }

    pub fn volume(&self) -> f32 {
        *self.0.volume.lock()
    }

    pub fn ended(&self) -> bool {
        self.0.ended.load(Ordering::Relaxed)
    }

    pub fn failed(&self) -> Option<String> {
        self.0.failed.lock().clone()
    }

    pub fn stop(&self) {
        self.0.control.lock().stopped = true;
        self.0.wake.notify_all();
    }
}

impl Inner {
    fn tell(&self) {
        if let Some(f) = &self.on_frame {
            f();
        }
    }

    fn stopped(&self) -> bool {
        self.control.lock().stopped
    }
}

/// The sound of a video, waiting for the speakers, and how much of it they took.
struct Sound {
    queue: Mutex<VecDeque<f32>>,
    /// Frames the speakers have played since the last seek.
    played: AtomicU64,
    rate: u32,
    channels: usize,
}

/// Shrinks a BGRA picture to at most `most` wide, by taking every nth pixel.
fn shrink(width: u32, height: u32, bgra: &[u8], most: u32) -> (u32, u32, Vec<u8>) {
    if most == 0 || width <= most {
        return (width, height, bgra.to_vec());
    }
    let step = (width as f32 / most as f32).ceil() as u32;
    let (w, h) = (width / step, height / step);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = ((y * step) * width * 4) as usize;
        for x in 0..w {
            let at = row + (x * step * 4) as usize;
            out.extend_from_slice(&bgra[at..at + 4]);
        }
    }
    (w, h, out)
}

#[cfg(windows)]
mod win {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use windows::core::GUID;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::VT_I8;

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

    fn reader(source: &Source) -> Result<IMFSourceReader, String> {
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(|e| e.to_string())?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(|e| e.to_string())?;
            let reader = match source {
                Source::Bytes(bytes) => {
                    let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(bytes.as_slice())).ok_or("could not hold the video")?;
                    let bytes = MFCreateMFByteStreamOnStream(&stream).map_err(|e| e.to_string())?;
                    MFCreateSourceReaderFromByteStream(&bytes, &attrs)
                }
                Source::Url(url) => {
                    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
                    MFCreateSourceReaderFromURL(windows::core::PCWSTR(wide.as_ptr()), &attrs)
                }
            };
            reader.map_err(|e| format!("Windows could not open the video: {e}"))
        }
    }

    fn set_type(reader: &IMFSourceReader, stream: u32, major: GUID, sub: GUID) -> windows::core::Result<()> {
        unsafe {
            let ty = MFCreateMediaType()?;
            ty.SetGUID(&MF_MT_MAJOR_TYPE, &major)?;
            ty.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            reader.SetCurrentMediaType(stream, None, &ty)
        }
    }

    fn seek(reader: &IMFSourceReader, seconds: f64) {
        unsafe {
            let mut at = PROPVARIANT::default();
            (*at.Anonymous.Anonymous).vt = VT_I8;
            (*at.Anonymous.Anonymous).Anonymous.hVal = (seconds * 10_000_000.0) as i64;
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &at);
        }
    }

    fn duration(reader: &IMFSourceReader) -> f64 {
        unsafe {
            match reader.GetPresentationAttribute(SOURCE, &MF_PD_DURATION) {
                Ok(v) => v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 10_000_000.0,
                Err(_) => 0.0,
            }
        }
    }

    /// One sample's bytes.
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

    /// Opens the speakers for the sound; the stream lives as long as what it returns.
    fn speakers(sound: Arc<Sound>, inner: Arc<Inner>) -> Option<cpal::Stream> {
        let host = cpal::default_host();
        let device = crate::audio::pick(&host, &crate::audio::mic_settings().output, false)?;
        let cfg = device.default_output_config().ok()?;
        let channels = cfg.channels() as usize;
        let step = sound.rate as f64 / cfg.sample_rate() as f64;
        let mut at = 0f64;
        let mut fill = move |data: &mut [f32]| {
            let playing = inner.control.lock().playing;
            let volume = *inner.volume.lock();
            let mut queue = sound.queue.lock();
            for frame in data.chunks_mut(channels) {
                if !playing || queue.len() < sound.channels {
                    frame.iter_mut().for_each(|x| *x = 0.0);
                    continue;
                }
                // Each output frame takes its share of the video's frames: mixed down, then out.
                let src = sound.channels;
                let mono: f32 = queue.iter().take(src).sum::<f32>() / src as f32;
                frame.iter_mut().for_each(|x| *x = mono * volume);
                at += step;
                while at >= 1.0 && queue.len() >= src {
                    for _ in 0..src {
                        queue.pop_front();
                    }
                    at -= 1.0;
                    sound.played.fetch_add(1, Ordering::Relaxed);
                }
            }
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream::<f32, _, _>(cfg.config(), move |d: &mut [f32], _| fill(d), |e| log::warn!("video sound: {e}"), None),
            cpal::SampleFormat::I16 => {
                let mut scratch = Vec::new();
                device.build_output_stream::<i16, _, _>(
                    cfg.config(),
                    move |d: &mut [i16], _| {
                        scratch.resize(d.len(), 0.0);
                        fill(&mut scratch);
                        for (o, s) in d.iter_mut().zip(scratch.iter()) {
                            *o = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                        }
                    },
                    |e| log::warn!("video sound: {e}"),
                    None,
                )
            }
            _ => return None,
        }
        .ok()?;
        stream.play().ok()?;
        Some(stream)
    }

    pub fn run(inner: &Arc<Inner>, source: Source, options: Options) -> Result<(), String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.to_string())?;
        }
        let video = reader(&source)?;
        unsafe {
            let _ = video.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            video.SetStreamSelection(VIDEO, true).map_err(|_| "There is no picture in this video.".to_string())?;
        }
        set_type(&video, VIDEO, MFMediaType_Video, MFVideoFormat_RGB32).map_err(|e| format!("Windows cannot play this kind of video: {e}"))?;
        let (width, height) = unsafe {
            let ty = video.GetCurrentMediaType(VIDEO).map_err(|e| e.to_string())?;
            let size = ty.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| e.to_string())?;
            ((size >> 32) as u32, (size & 0xffff_ffff) as u32)
        };
        inner.duration_ms.store((duration(&video) * 1000.0) as u64, Ordering::Relaxed);

        // The sound comes through a reader of its own, so each goes at its own pace.
        let mut sound: Option<(IMFSourceReader, Arc<Sound>)> = None;
        if options.sound {
            if let Ok(audio) = reader(&source) {
                let ok = unsafe { audio.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).is_ok() && audio.SetStreamSelection(AUDIO, true).is_ok() };
                if ok && set_type(&audio, AUDIO, MFMediaType_Audio, MFAudioFormat_Float).is_ok() {
                    let ty = unsafe { audio.GetCurrentMediaType(AUDIO) };
                    if let Ok(ty) = ty {
                        let rate = unsafe { ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(48_000);
                        let channels = unsafe { ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2).max(1) as usize;
                        sound = Some((audio, Arc::new(Sound { queue: Mutex::new(VecDeque::new()), played: AtomicU64::new(0), rate, channels })));
                    }
                }
            }
        }
        let _speakers = sound.as_ref().and_then(|(_, s)| speakers(s.clone(), inner.clone()));
        let sound = if _speakers.is_some() { sound } else { None };

        // The clock: where the video was when it last started, and since when.
        let mut base = 0f64;
        let mut started = Instant::now();
        let mut was_playing = false;
        let mut sound_done = false;
        loop {
            // Waits while paused, and takes a seek.
            {
                let mut c = inner.control.lock();
                if c.stopped {
                    break;
                }
                if let Some(to) = c.seek_to.take() {
                    drop(c);
                    seek(&video, to);
                    if let Some((audio, s)) = &sound {
                        seek(audio, to);
                        s.queue.lock().clear();
                        s.played.store(0, Ordering::Relaxed);
                        sound_done = false;
                    }
                    base = to;
                    started = Instant::now();
                    inner.position_ms.store((to * 1000.0) as u64, Ordering::Relaxed);
                    // The frame there is shown even while paused.
                    c = inner.control.lock();
                    if !c.playing {
                        drop(c);
                        let _ = next_frame(inner, &video, width, height, options.most_width);
                        continue;
                    }
                }
                if !c.playing {
                    if was_playing {
                        base = inner.position_ms.load(Ordering::Relaxed) as f64 / 1000.0;
                        was_playing = false;
                    }
                    if inner.frame.lock().is_none() {
                        drop(c);
                        let _ = next_frame(inner, &video, width, height, options.most_width);
                        continue;
                    }
                    inner.wake.wait_for(&mut c, Duration::from_millis(250));
                    continue;
                }
                if !was_playing {
                    started = Instant::now();
                    if let Some((_, s)) = &sound {
                        s.played.store(0, Ordering::Relaxed);
                    }
                    was_playing = true;
                }
            }
            // Sound ahead of the speakers: about half a second waits.
            if let Some((audio, s)) = &sound {
                while !sound_done && s.queue.lock().len() < s.rate as usize * s.channels / 2 {
                    match read(audio, AUDIO) {
                        Some((Some(sample), _)) => {
                            if let Some(bytes) = bytes_of(&sample) {
                                let floats: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                                s.queue.lock().extend(floats);
                            }
                        }
                        Some((None, _)) => {}
                        None => sound_done = true,
                    }
                }
            }
            let Some((sample, at)) = read(&video, VIDEO) else {
                // The end: again from the start, or stop on the last frame.
                if options.looping {
                    inner.control.lock().seek_to = Some(0.0);
                    continue;
                }
                inner.ended.store(true, Ordering::SeqCst);
                inner.control.lock().playing = false;
                was_playing = false;
                inner.tell();
                continue;
            };
            let Some(sample) = sample else { continue };
            // When this frame is due: by the speakers when there is sound, else by the wall.
            let now = match &sound {
                Some((_, s)) if !sound_done => base + s.played.load(Ordering::Relaxed) as f64 / s.rate as f64,
                _ => base + started.elapsed().as_secs_f64(),
            };
            let ahead = at - now;
            if ahead < -0.25 {
                // Late: dropped, to catch up.
                continue;
            }
            if ahead > 0.0 {
                let mut c = inner.control.lock();
                if !c.stopped && c.seek_to.is_none() {
                    inner.wake.wait_for(&mut c, Duration::from_secs_f64(ahead.min(1.0)));
                }
            }
            show(inner, &sample, at, width, height, options.most_width);
        }
        Ok(())
    }

    /// The next sample of a stream and its time in seconds; None at the end or on a failure.
    fn read(reader: &IMFSourceReader, stream: u32) -> Option<(Option<IMFSample>, f64)> {
        let mut flags = 0u32;
        let mut stamp = 0i64;
        let mut sample: Option<IMFSample> = None;
        unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut stamp), Some(&mut sample)) }.ok()?;
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return None;
        }
        Some((sample, stamp as f64 / 10_000_000.0))
    }

    fn next_frame(inner: &Arc<Inner>, video: &IMFSourceReader, width: u32, height: u32, most: u32) -> Option<()> {
        for _ in 0..8 {
            let (sample, at) = read(video, VIDEO)?;
            if let Some(sample) = sample {
                show(inner, &sample, at, width, height, most);
                return Some(());
            }
        }
        None
    }

    fn show(inner: &Arc<Inner>, sample: &IMFSample, at: f64, width: u32, height: u32, most: u32) {
        let Some(mut bytes) = bytes_of(sample) else { return };
        let need = (width * height * 4) as usize;
        if bytes.len() < need {
            return;
        }
        bytes.truncate(need);
        // RGB32 leaves the fourth byte empty: every pixel is solid.
        for px in bytes.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let (w, h, bgra) = shrink(width, height, &bytes, most);
        let seq = inner.seq.fetch_add(1, Ordering::Relaxed) + 1;
        *inner.frame.lock() = Some(Picture { width: w, height: h, bgra: Arc::new(bgra), seq });
        inner.position_ms.store((at.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        inner.shown.fetch_add(1, Ordering::Relaxed);
        inner.tell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_picture_shrinks() {
        let bgra = vec![7u8; 1920 * 1080 * 4];
        let (w, h, out) = shrink(1920, 1080, &bgra, 480);
        assert_eq!((w, h), (480, 270));
        assert_eq!(out.len(), (480 * 270 * 4) as usize);
    }
}
