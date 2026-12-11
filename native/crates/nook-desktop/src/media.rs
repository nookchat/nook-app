//! Pictures and link cards, fetched in the background. A row asks for what it shows; until it
//! comes the row draws a placeholder, and when it comes every window is told to draw again.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use nook_core::clean::Attachment;
use nook_core::files::LinkPreview;
use once_cell::sync::{Lazy, OnceCell};
use parking_lot::Mutex;

#[derive(Clone)]
pub enum Media {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

static PICTURES: Lazy<Mutex<HashMap<String, Media>>> = Lazy::new(|| Mutex::new(HashMap::new()));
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
        None => Media::Failed,
    }
}

/// Starts the work once for a key; later asks get what is there.
fn picture(key: String, work: impl std::future::Future<Output = Result<Vec<u8>, String>> + Send + 'static) -> Media {
    {
        let mut all = PICTURES.lock();
        if let Some(found) = all.get(&key) {
            return found.clone();
        }
        all.insert(key.clone(), Media::Loading);
    }
    nook_core::rt::spawn(async move {
        let got = match work.await {
            Ok(bytes) => to_image(bytes),
            Err(why) => {
                log::debug!("a picture did not come: {why}");
                Media::Failed
            }
        };
        PICTURES.lock().insert(key, got);
        wake();
    });
    Media::Loading
}

/// A file in a space, opened.
pub fn file(server: &str, room: &str, att: &Attachment) -> Media {
    let (server, room, id, key, size, chunk) = (server.to_string(), room.to_string(), att.id.clone(), att.key.clone(), att.size, att.chunk);
    picture(format!("file:{id}"), async move { nook_core::files::open_file(&server, &room, &id, &key, size, chunk).await })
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
    picture(format!("web:{address}"), async move { nook_core::files::fetch_bytes(&address, 25 * 1024 * 1024).await })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_reads_tags() {
        assert_eq!(fit(Some(1000), Some(500), 440., 340.), (440., 220.));
        assert_eq!(fit(Some(100), Some(50), 440., 340.), (100., 50.));
        assert_eq!(size_tag("https://x/y.webm#498x430"), Some((498, 430)));
        assert_eq!(format_of(b"GIF89a...."), Some(ImageFormat::Gif));
    }
}
