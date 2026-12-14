//! Pictures and link cards, fetched in the background. A row asks for what it shows; until it
//! comes the row draws a placeholder, and when it comes every window is told to draw again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Image, ImageFormat};
use nook_core::clean::Attachment;
use nook_core::files::LinkPreview;
use once_cell::sync::{Lazy, OnceCell};
use parking_lot::Mutex;

#[derive(Clone)]
pub enum Media {
    Loading,
    Ready(Arc<Image>),
    /// It did not arrive: asking again may help.
    Failed,
    /// It arrived, and is of a kind that cannot be drawn here (AVIF, HEIC).
    Unreadable,
}

struct Held {
    media: Media,
    /// When a row last asked for it.
    used: Instant,
}

/// A picture nobody has drawn for this long is let go of. It is on the disk, or comes again.
const KEEP_UNUSED: Duration = Duration::from_secs(180);
const SWEEP_EVERY: Duration = Duration::from_secs(20);

static PICTURES: Lazy<Mutex<HashMap<String, Held>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// The blurred picture for each one hidden, by the picture's own id. None while it is made, or
/// when it could not be: then nothing of the picture is drawn.
static VEILS: Lazy<Mutex<HashMap<u64, Option<Arc<Image>>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// The same for clips, from their first frame, by address, with the size of the clip.
static CLIP_VEILS: Lazy<Mutex<HashMap<String, ClipVeil>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static CARDS: Lazy<Mutex<HashMap<String, Option<Option<LinkPreview>>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static WAKE: OnceCell<async_channel::Sender<()>> = OnceCell::new();

/// The app listens here, and draws again when something arrives.
pub fn listen() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::unbounded();
    let _ = WAKE.set(tx);
    rx
}

fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

/// What the bytes say they are: gpui needs to be told.
pub fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF8") {
        Some(ImageFormat::Gif)
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else if bytes.len() > 12 && &bytes[4..8] == b"ftyp" {
        None
    } else {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_lowercase();
        (head.contains("<svg")).then_some(ImageFormat::Svg)
    }
}

fn to_image(bytes: Vec<u8>) -> Media {
    match format_of(&bytes) {
        Some(format) => Media::Ready(Arc::new(Image::from_bytes(format, bytes))),
        None => Media::Unreadable,
    }
}

/// Starts the work once for a key; later asks get what is there.
fn picture(key: String, work: impl std::future::Future<Output = Result<Vec<u8>, String>> + Send + 'static) -> Media {
    {
        let mut all = PICTURES.lock();
        if let Some(found) = all.get_mut(&key) {
            found.used = Instant::now();
            return found.media.clone();
        }
        all.insert(key.clone(), Held { media: Media::Loading, used: Instant::now() });
    }
    nook_core::rt::spawn(async move {
        let got = match work.await {
            Ok(bytes) => to_image(bytes),
            Err(why) => {
                log::debug!("a picture did not come: {why}");
                Media::Failed
            }
        };
        PICTURES.lock().insert(key, Held { media: got, used: Instant::now() });
        wake();
    });
    Media::Loading
}

/// A file in a space, opened.
pub fn file(server: &str, room: &str, att: &Attachment) -> Media {
    let (server, room, id, key, size, chunk) = (server.to_string(), room.to_string(), att.id.clone(), att.key.clone(), att.size, att.chunk);
    picture(file_key(att), async move {
        let watch = crate::transfers::watch(format!("file:{id}"));
        nook_core::files::open_file_with(&server, &room, &id, &key, size, chunk, watch.told()).await
    })
}

/// What a file's picture goes by, here and in `transfers`.
pub fn file_key(att: &Attachment) -> String {
    format!("file:{}", att.id)
}

pub fn web_key(url: &str) -> String {
    format!("web:{}", url.split('#').next().unwrap_or(url))
}

/// One that did not come is asked for again as it is next drawn.
pub fn again(key: &str) {
    let mut all = PICTURES.lock();
    if matches!(all.get(key).map(|h| &h.media), Some(Media::Failed)) {
        all.remove(key);
    }
}

/// Lets go of pictures that have not been drawn for a while: each is held opened, in memory and on
/// the graphics card, and a long evening of scrolling would keep every one.
pub fn sweep(window: &mut gpui::Window, cx: &mut gpui::App) {
    static LAST: Lazy<Mutex<Instant>> = Lazy::new(|| Mutex::new(Instant::now()));
    let before = {
        let mut last = LAST.lock();
        if last.elapsed() < SWEEP_EVERY {
            return;
        }
        std::mem::replace(&mut *last, Instant::now())
    };
    let mut gone = Vec::new();
    PICTURES.lock().retain(|_, held| {
        let Media::Ready(image) = &held.media else { return true };
        // A window nobody touched draws nothing: what it shows was drawn after the last time here.
        let keep = held.used.elapsed() < KEEP_UNUSED || held.used >= before;
        if !keep {
            gone.push(image.clone());
        }
        keep
    });
    for image in gone {
        let veil = VEILS.lock().remove(&image.id()).flatten();
        for image in std::iter::once(image).chain(veil) {
            if let Some(drawn) = image.clone().get_render_image(window, cx) {
                let _ = window.drop_image(drawn);
            }
            image.remove_asset(cx);
        }
    }
}

/// The first frame of a video, kept as a file of its own.
pub fn poster(server: &str, room: &str, att: &Attachment) -> Option<Media> {
    let poster = att.poster.clone()?;
    let (server, room, key) = (server.to_string(), room.to_string(), att.key.clone());
    Some(picture(format!("file:{poster}"), async move {
        // A poster is sealed whole; its size is not known, and a whole file does not need it.
        nook_core::files::open_file(&server, &room, &poster, &key, 0, None).await
    }))
}

/// A picture on the web.
pub fn web(url: &str) -> Media {
    let address = url.split('#').next().unwrap_or(url).to_string();
    let key = web_key(url);
    picture(key.clone(), async move {
        let watch = crate::transfers::watch(key);
        nook_core::files::fetch_bytes_with(&address, 25 * 1024 * 1024, watch.told()).await
    })
}

/// The card for a link: None while it comes, then the card or nothing.
pub fn card(server: &str, url: &str) -> Option<Option<LinkPreview>> {
    let key = format!("{server} {url}");
    {
        let mut all = CARDS.lock();
        if let Some(found) = all.get(&key) {
            return found.clone();
        }
        all.insert(key.clone(), None);
    }
    let (server, url) = (server.to_string(), url.to_string());
    nook_core::rt::spawn(async move {
        let got = nook_core::files::link_preview(&server, &url).await;
        CARDS.lock().insert(key, Some(got));
        wake();
    });
    None
}

/// The size a picture gets: no wider or taller than the most, never bigger than it is.
pub fn fit(w: Option<u32>, h: Option<u32>, most_w: f32, most_h: f32) -> (f32, f32) {
    match (w, h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let (w, h) = (w as f32, h as f32);
            let scale = (most_w / w).min(most_h / h).min(1.0);
            ((w * scale).round().max(48.), (h * scale).round().max(48.))
        }
        _ => (most_w.min(320.), most_h.min(240.)),
    }
}

/// The size after a # on a link from the GIF picker: "#480x270".
pub fn size_tag(url: &str) -> Option<(u32, u32)> {
    let tag = url.rsplit_once('#')?.1;
    let (w, h) = tag.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// A clip nobody asked to see: its first frame blurred, and its size.
#[derive(Clone)]
pub struct ClipVeil {
    pub image: Option<Arc<Image>>,
    pub size: (u32, u32),
}

/// How few pixels a hidden picture is brought down to: too few to make anything out.
const VEIL_PX: u32 = 24;

/// A picture as it looks in a channel marked NSFW until somebody clicks it: soft colours, with
/// nothing in them to make out.
fn blurred(picture: &image::DynamicImage) -> Option<Arc<Image>> {
    use image::imageops::{blur, resize, FilterType};
    let small = picture.resize(VEIL_PX, VEIL_PX, FilterType::Triangle).to_rgba8();
    let mut soft = blur(&small, 2.0);
    for p in soft.pixels_mut() {
        let grey = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
        for c in 0..3 {
            p[c] = (grey + (p[c] as f32 - grey) * 0.6).round() as u8;
        }
    }
    // Made large again here: the window's own stretching would show the few pixels as squares.
    let large = resize(&soft, soft.width() * 12, soft.height() * 12, FilterType::CatmullRom);
    let mut png = Vec::new();
    large.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

/// The blurred copy of a picture, made in the background. None until it is there, and for a
/// picture that cannot be read.
pub fn veil(picture: &Arc<Image>) -> Option<Arc<Image>> {
    let id = picture.id();
    {
        let mut all = VEILS.lock();
        if let Some(found) = all.get(&id) {
            return found.clone();
        }
        all.insert(id, None);
    }
    let picture = picture.clone();
    std::thread::spawn(move || {
        let made = image::load_from_memory(picture.bytes()).ok().and_then(|p| blurred(&p));
        VEILS.lock().insert(id, made);
        wake();
    });
    None
}

/// The blurred first frame of a clip, once it has been made.
pub fn clip_veil(url: &str) -> Option<ClipVeil> {
    CLIP_VEILS.lock().get(url).cloned()
}

/// Keeps a clip's frame blurred. Frames come as blue, green, red.
pub fn veil_clip(url: &str, frame: &gpui::RenderImage) {
    let size = frame.size(0);
    let size = (size.width.0 as u32, size.height.0 as u32);
    let picture = frame.as_bytes(0).and_then(|bytes| {
        let mut bytes = bytes.to_vec();
        bytes.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        image::RgbaImage::from_raw(size.0, size.1, bytes)
    });
    let image = picture.and_then(|p| blurred(&image::DynamicImage::ImageRgba8(p)));
    CLIP_VEILS.lock().insert(url.to_string(), ClipVeil { image, size });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_picture_has_nothing_to_make_out() {
        // Black and white squares of 20: as sharp as a picture gets.
        let sharp = image::RgbaImage::from_fn(400, 200, |x, y| if (x / 20 + y / 20) % 2 == 0 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) });
        let made = blurred(&image::DynamicImage::ImageRgba8(sharp)).unwrap();
        let soft = image::load_from_memory(made.bytes()).unwrap().to_rgba8();
        assert_eq!((soft.width(), soft.height()), (288, 144));
        let (least, most) = soft.pixels().fold((255, 0), |(l, m), p| (l.min(p[0]), m.max(p[0])));
        // From 255 down to a third at most, and that at the corners.
        assert!(most - least < 85, "{least} to {most}");
    }

    #[test]
    fn fits_and_reads_tags() {
        assert_eq!(fit(Some(1000), Some(500), 440., 340.), (440., 220.));
        assert_eq!(fit(Some(100), Some(50), 440., 340.), (100., 50.));
        assert_eq!(size_tag("https://x/y.webm#498x430"), Some((498, 430)));
        assert_eq!(format_of(b"GIF89a...."), Some(ImageFormat::Gif));
    }
}
