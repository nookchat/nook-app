//! Videos played in the app, decoded by Windows' own Media Foundation: MP4 (H.264, HEVC where
//! installed) and whatever else the system can open, with no codec of our own. A player runs on
//! a thread of its own, keeps the newest frame for the window to draw, and plays the sound on
//! the speakers, the sound's clock leading the pictures. The graphics card decodes, shrinks and
//! colours the pictures where it can, and a few wait ready, so each is shown on its own time.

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
    shown_at: Mutex<Instant>,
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
            shown_at: Mutex::new(Instant::now()),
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

    /// The newest picture if it was not taken before, given away whole and not copied.
    pub fn take_picture(&self) -> Option<Picture> {
        self.0.frame.lock().take()
    }

    /// Whether any picture was shown yet.
    pub fn started(&self) -> bool {
        self.0.shown.load(Ordering::Relaxed) > 0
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

    /// Whether something waits that makes the pictures being read now useless.
    #[cfg(windows)]
    fn interrupted(&self) -> bool {
        let c = self.control.lock();
        c.stopped || c.seek_to.is_some()
    }
}

/// The sound of a video, waiting for the speakers, and how much of it they took.
struct Sound {
    queue: Mutex<VecDeque<f32>>,
    /// Frames the speakers have played since the last seek.
    played: AtomicU64,
    /// What `played` was when the speakers last asked for more, and when they asked.
    asked: Mutex<(u64, Instant)>,
    /// Silent until the first picture after a seek is ready, so the two start together.
    held: AtomicBool,
    rate: u32,
    channels: usize,
}

impl Sound {
    fn restart(&self) {
        self.played.store(0, Ordering::SeqCst);
        *self.asked.lock() = (0, Instant::now());
    }

    /// Seconds played. The speakers take the sound a lump at a time: between two lumps the time
    /// runs on by the clock, or the pictures would move in the same lumps.
    fn clock(&self) -> f64 {
        let (from, at) = *self.asked.lock();
        let taken = self.played.load(Ordering::SeqCst) as f64 / self.rate as f64;
        (from as f64 / self.rate as f64 + at.elapsed().as_secs_f64()).min(taken)
    }
}

/// The rows of a picture that are the picture, and not the filling under it.
fn seen_rows(width: u32, height: u32) -> u32 {
    match (width, height) {
        (_, 1088) => 1080,
        (_, 2176) => 2160,
        (1280 | 960, 736) => 720,
        (2560 | 1920, 1456) => 1440,
        _ => height,
    }
}

/// A picture of at most `most` wide, every pixel solid, from one whose fourth bytes are empty.
/// One pass: at 60 pictures a second each copy more is felt.
fn solid(width: u32, height: u32, bgrx: &[u8], most: u32) -> (u32, u32, Vec<u8>) {
    let step = if most == 0 || width <= most { 1 } else { width.div_ceil(most) as usize };
    let (w, h) = (width as usize / step, height as usize / step);
    let mut out = Vec::with_capacity(w * h * 4);
    for row in bgrx.chunks_exact(width as usize * 4).step_by(step).take(h) {
        if step == 1 {
            let at = out.len();
            out.extend_from_slice(row);
            out[at..].chunks_exact_mut(4).for_each(|px| px[3] = 255);
        } else {
            out.extend(row.chunks_exact(4).step_by(step).take(w).flat_map(|px| [px[0], px[1], px[2], 255]));
        }
    }
    (w as u32, h as u32, out)
}

#[cfg(windows)]
mod win {
    use super::*;
    use cpal::traits::{DeviceTrait, StreamTrait};
    use windows::core::{Interface, GUID};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::VT_I8;

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

    /// Pictures decoded and waiting their turn, so one that is slow to decode is not seen.
    const READY: usize = 4;

    /// Windows wakes a waiting thread to the nearest 15.6ms, which is most of a picture at 60 a
    /// second. While this is held it wakes to the nearest 1ms.
    struct Punctual;

    impl Punctual {
        fn new() -> Self {
            unsafe { timeBeginPeriod(1) };
            Self
        }
    }

    impl Drop for Punctual {
        fn drop(&mut self) {
            unsafe { timeEndPeriod(1) };
        }
    }

    struct Card(ID3D11Device, IMFDXGIDeviceManager);
    // Both are free-threaded: the device is told so when it is made, and the manager is made for it.
    unsafe impl Send for Card {}

    /// The graphics card, to decode on: one for every video. None where it cannot.
    fn card() -> Option<IMFDXGIDeviceManager> {
        static CARD: Mutex<Option<Card>> = Mutex::new(None);
        let mut held = CARD.lock();
        if let Some(Card(device, manager)) = held.as_ref() {
            // A driver that started again took the device with it.
            if unsafe { device.GetDeviceRemovedReason() }.is_ok() {
                return Some(manager.clone());
            }
            *held = None;
        }
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None).ok()?;
            let device = device?;
            // The decoder works on it from threads of its own.
            let _ = device.cast::<ID3D11Multithread>().ok()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0u32, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager).ok()?;
            let manager: IMFDXGIDeviceManager = manager?;
            manager.ResetDevice(&device, token).ok()?;
            *held = Some(Card(device, manager.clone()));
            Some(manager)
        }
    }

    fn reader(source: &Source, card: Option<&IMFDXGIDeviceManager>) -> Result<IMFSourceReader, String> {
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 3).map_err(|e| e.to_string())?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(|e| e.to_string())?;
            if let Some(card) = card {
                attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, card).map_err(|e| e.to_string())?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(|e| e.to_string())?;
            }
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

    /// The pictures of a video, and how to read them.
    struct Pictures {
        reader: IMFSourceReader,
        width: u32,
        height: u32,
        /// Rows worth showing: codecs fill a picture up to a whole number of blocks, 1080 to 1088.
        seen: u32,
        /// Made smaller here, where the system would not do it itself. 0 when it did.
        most: u32,
    }

    impl Pictures {
        fn open(source: &Source, most: u32, card: Option<&IMFDXGIDeviceManager>) -> Result<Self, String> {
            let reader = reader(source, card)?;
            unsafe {
                let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
                reader.SetStreamSelection(VIDEO, true).map_err(|_| "There is no picture in this video.".to_string())?;
            }
            set_type(&reader, VIDEO, MFMediaType_Video, MFVideoFormat_RGB32).map_err(|e| format!("Windows cannot play this kind of video: {e}"))?;
            let size = || -> windows::core::Result<(u32, u32)> {
                let size = unsafe { reader.GetCurrentMediaType(VIDEO)?.GetUINT64(&MF_MT_FRAME_SIZE)? };
                Ok(((size >> 32) as u32, size as u32))
            };
            let (w, h) = size().map_err(|e| e.to_string())?;
            let mut left = most;
            if most > 0 && w > most {
                // Even sides, the same shape. Asked of the system first: the card does it better and sooner.
                let (nw, nh) = (most & !1, ((h as u64 * most as u64 / w as u64) as u32 & !1).max(2));
                let smaller = unsafe {
                    reader.GetCurrentMediaType(VIDEO).and_then(|whole| {
                        let ty = MFCreateMediaType()?;
                        // Its own pace, or the system makes up one and shows pictures early and late.
                        if let Ok(rate) = whole.GetUINT64(&MF_MT_FRAME_RATE) {
                            ty.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
                        }
                        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                        ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                        ty.SetUINT64(&MF_MT_FRAME_SIZE, (nw as u64) << 32 | nh as u64)?;
                        reader.SetCurrentMediaType(VIDEO, None, &ty)
                    })
                };
                if smaller.is_ok() {
                    left = 0;
                }
            }
            let (width, height) = size().map_err(|e| e.to_string())?;
            let seen = (seen_rows(w, h) as u64 * height as u64 / h.max(1) as u64) as u32;
            Ok(Self { reader, width, height, seen, most: left })
        }

        fn picture(&self, inner: &Inner, sample: &IMFSample) -> Option<Picture> {
            let (width, height, bgra) = with_bytes(sample, |bytes| {
                let need = self.width as usize * self.height as usize * 4;
                (bytes.len() >= need).then(|| solid(self.width, self.seen, &bytes[..need], self.most))
            })??;
            Some(Picture { width, height, bgra: Arc::new(bgra), seq: inner.seq.fetch_add(1, Ordering::Relaxed) + 1 })
        }

        /// The picture at a time, or the next there is. A video can only be entered at its whole
        /// pictures, seconds apart, so those before the one asked for are read past.
        fn at(&self, inner: &Inner, to: Option<f64>) -> Option<(f64, Picture)> {
            let mut last = None;
            loop {
                let Some((sample, at)) = read(&self.reader, VIDEO) else { break };
                let Some(sample) = sample else { continue };
                let there = to.is_none_or(|to| at >= to - 0.004);
                last = Some((sample, at));
                if there || inner.interrupted() {
                    break;
                }
            }
            let (sample, at) = last?;
            Some((at, self.picture(inner, &sample)?))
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

    /// Reads one sample's bytes where they are.
    fn with_bytes<T>(sample: &IMFSample, take: impl FnOnce(&[u8]) -> T) -> Option<T> {
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len)).ok()?;
            let out = take(std::slice::from_raw_parts(ptr, len as usize));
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
            let playing = inner.control.lock().playing && !sound.held.load(Ordering::SeqCst);
            let volume = *inner.volume.lock();
            let mut queue = sound.queue.lock();
            *sound.asked.lock() = (sound.played.load(Ordering::SeqCst), Instant::now());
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
        // On the graphics card where it can; a card that will not take this video leaves it to the processor.
        let card = card();
        let video = match Pictures::open(&source, options.most_width, card.as_ref()) {
            Ok(v) => v,
            Err(_) if card.is_some() => Pictures::open(&source, options.most_width, None)?,
            Err(err) => return Err(err),
        };
        inner.duration_ms.store((duration(&video.reader) * 1000.0) as u64, Ordering::Relaxed);

        // The sound comes through a reader of its own, so each goes at its own pace.
        let mut sound: Option<(IMFSourceReader, Arc<Sound>)> = None;
        if options.sound {
            if let Ok(audio) = reader(&source, None) {
                let ok = unsafe { audio.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).is_ok() && audio.SetStreamSelection(AUDIO, true).is_ok() };
                if ok && set_type(&audio, AUDIO, MFMediaType_Audio, MFAudioFormat_Float).is_ok() {
                    let ty = unsafe { audio.GetCurrentMediaType(AUDIO) };
                    if let Ok(ty) = ty {
                        let rate = unsafe { ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(48_000);
                        let channels = unsafe { ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2).max(1) as usize;
                        sound = Some((audio, Arc::new(Sound { queue: Mutex::new(VecDeque::new()), played: AtomicU64::new(0), asked: Mutex::new((0, Instant::now())), held: AtomicBool::new(true), rate, channels })));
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
        // Pictures in hand, the next first; whether there are no more; and where a seek goes.
        let mut ready: VecDeque<(f64, Picture)> = VecDeque::new();
        let mut no_more = false;
        let mut target: Option<f64> = None;
        let mut punctual: Option<Punctual> = None;
        // About the longest one picture takes to read lately, in seconds.
        let mut cost = 0.004f64;
        loop {
            // Waits while paused, and takes a seek.
            {
                let mut c = inner.control.lock();
                if c.stopped {
                    break;
                }
                if let Some(to) = c.seek_to.take() {
                    let playing = c.playing;
                    drop(c);
                    seek(&video.reader, to);
                    ready.clear();
                    no_more = false;
                    if let Some((audio, s)) = &sound {
                        s.held.store(true, Ordering::SeqCst);
                        seek(audio, to);
                        s.queue.lock().clear();
                        s.restart();
                        sound_done = false;
                    }
                    base = to;
                    target = Some(to);
                    was_playing = false;
                    inner.position_ms.store((to * 1000.0) as u64, Ordering::Relaxed);
                    // The frame there is shown even while paused.
                    if !playing {
                        if let Some((at, picture)) = video.at(inner, target.take()) {
                            show(inner, at, picture);
                            base = at;
                        }
                    }
                    continue;
                }
                if !c.playing {
                    punctual = None;
                    if was_playing {
                        base = inner.position_ms.load(Ordering::Relaxed) as f64 / 1000.0;
                        was_playing = false;
                    }
                    if inner.shown.load(Ordering::Relaxed) == 0 && !no_more {
                        drop(c);
                        match video.at(inner, None) {
                            Some((at, picture)) => show(inner, at, picture),
                            None => no_more = true,
                        }
                        continue;
                    }
                    inner.wake.wait_for(&mut c, Duration::from_millis(250));
                    continue;
                }
            }
            if punctual.is_none() {
                punctual = Some(Punctual::new());
            }
            // Sound ahead of the speakers: about half a second waits.
            if let Some((audio, s)) = &sound {
                while !sound_done && s.queue.lock().len() < s.rate as usize * s.channels / 2 {
                    match read(audio, AUDIO) {
                        Some((Some(sample), _)) => {
                            with_bytes(&sample, |bytes| s.queue.lock().extend(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))));
                        }
                        Some((None, _)) => {}
                        None => sound_done = true,
                    }
                }
            }
            // Starting, or going on after a pause or a seek: the clock waits for the first picture.
            if !was_playing {
                if ready.is_empty() && !no_more {
                    match video.at(inner, target.take()) {
                        Some(first) => ready.push_back(first),
                        None => no_more = true,
                    }
                    if inner.interrupted() {
                        continue;
                    }
                }
                started = Instant::now();
                if let Some((_, s)) = &sound {
                    s.restart();
                    s.held.store(false, Ordering::SeqCst);
                }
                was_playing = true;
            }
            // Where the video should be: by the speakers when there is sound, else by the wall.
            let clock = || match &sound {
                // Speakers that stopped asking, as when they are pulled out, must not stop the picture.
                Some((_, s)) if (!sound_done || !s.queue.lock().is_empty()) && s.asked.lock().1.elapsed() < Duration::from_secs(1) => base + s.clock(),
                _ => base + started.elapsed().as_secs_f64(),
            };
            // Decodes ahead while there is time before the next picture is due.
            while ready.len() < READY && !no_more && ready.front().is_none_or(|(at, _)| at - clock() > cost) {
                let begun = Instant::now();
                match read(&video.reader, VIDEO) {
                    Some((Some(sample), at)) => {
                        // Far behind: left out before it costs a copy, to catch up.
                        if ready.is_empty() && at - clock() < -0.1 && inner.shown_at.lock().elapsed() < Duration::from_millis(250) {
                            break;
                        }
                        if let Some(picture) = video.picture(inner, &sample) {
                            ready.push_back((at, picture));
                        }
                    }
                    Some((None, _)) => {}
                    None => no_more = true,
                }
                cost = (begun.elapsed().as_secs_f64() * 1.25).max(cost * 0.97).clamp(0.002, 0.030);
            }
            // Two due at once: only the later is worth drawing.
            while ready.len() > 1 && ready[1].0 <= clock() {
                ready.pop_front();
            }
            let Some((at, _)) = ready.front() else {
                if !no_more {
                    continue;
                }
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
            let ahead = at - clock();
            if ahead > 0.0005 {
                let mut c = inner.control.lock();
                if !c.stopped && c.seek_to.is_none() && c.playing {
                    inner.wake.wait_for(&mut c, Duration::from_secs_f64(ahead.min(0.1)));
                }
                // Looked at again: a pause or a seek may have come, or there is time to decode more.
                continue;
            }
            if let Some((at, picture)) = ready.pop_front() {
                show(inner, at, picture);
            }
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

    fn show(inner: &Arc<Inner>, at: f64, picture: Picture) {
        *inner.frame.lock() = Some(picture);
        *inner.shown_at.lock() = Instant::now();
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
        let (w, h, out) = solid(1920, 1080, &bgra, 480);
        assert_eq!((w, h), (480, 270));
        assert_eq!(out.len(), (480 * 270 * 4) as usize);
    }

    #[test]
    fn every_pixel_is_solid_and_in_its_place() {
        let bgrx: Vec<u8> = (0..4 * 2).flat_map(|i| [i as u8, 10, 20, 0]).collect();
        let (w, h, whole) = solid(4, 2, &bgrx, 0);
        assert_eq!((w, h, whole.len()), (4, 2, 32));
        assert_eq!(whole.chunks(4).map(|p| (p[0], p[3])).collect::<Vec<_>>(), (0..8).map(|i| (i as u8, 255)).collect::<Vec<_>>());
        let (w, h, half) = solid(4, 2, &bgrx, 2);
        assert_eq!((w, h, half), (2, 1, vec![0, 10, 20, 255, 2, 10, 20, 255]));
    }

    #[test]
    fn the_filling_under_a_picture_is_left_out() {
        assert_eq!(seen_rows(1920, 1088), 1080);
        assert_eq!(seen_rows(2560, 1440), 1440);
        let bgrx: Vec<u8> = vec![9u8; 4 * 4 * 3];
        assert_eq!(solid(4, 2, &bgrx, 0).2.len(), 4 * 4 * 2);
    }

    #[test]
    fn the_sounds_clock_runs_between_lumps_and_never_past_them() {
        let s = Sound { queue: Mutex::new(VecDeque::new()), played: AtomicU64::new(480), asked: Mutex::new((0, Instant::now() - Duration::from_millis(4))), held: AtomicBool::new(false), rate: 48_000, channels: 2 };
        let now = s.clock();
        assert!((0.004..0.010).contains(&now), "{now}");
        *s.asked.lock() = (0, Instant::now() - Duration::from_secs(1));
        assert_eq!(s.clock(), 0.01);
    }
}
