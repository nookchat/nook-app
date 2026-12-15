//! Files waiting under the composer to go with the next message: from the paperclip, pasted, or
//! dropped on the window. Pictures are made smaller first, as the web app makes them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nook_core::clean::Attachment;
use nook_core::space::Space;
use parking_lot::Mutex;
use tokio::task::AbortHandle;

/// A photo is made again before it goes up, no longer than this on its longest side.
const SHRINK_PICTURE_PX: u32 = 2560;
/// The most a message carries, as the web app allows.
pub const MOST_FILES: usize = 10;

#[derive(Clone)]
pub struct Pending {
    pub id: u64,
    pub name: String,
    pub mime: String,
    pub bytes: Arc<Vec<u8>>,
    /// A picture's size.
    pub size: Option<(u32, u32)>,
    /// A picture, made once for the chip under the composer.
    pub preview: Option<Arc<gpui::Image>>,
    /// The same, tiny, in the message itself: what others see while the picture comes.
    pub thumb: Option<String>,
}

impl Pending {
    /// What it goes by in `transfers` on its way up.
    pub fn key(&self) -> String {
        format!("up:{}", self.id)
    }
}

/// A message whose files are going up. It is written once they all have; until then, and when one
/// did not make it, everything in it stays here.
pub struct Sending {
    pub id: u64,
    pub space: Arc<Space>,
    pub channel: String,
    pub text: String,
    pub reply: Option<String>,
    pub files: Vec<Pending>,
    /// The ones that are up, in order: trying again goes on from there.
    pub sent: Arc<Mutex<Vec<Attachment>>>,
    pub error: Option<String>,
    pub task: Option<AbortHandle>,
}

/// A file being put in the Downloads folder, or that was.
pub enum Download {
    Going(AbortHandle),
    Done(PathBuf),
    Failed,
}

/// A tiny picture's longest side, and the most it may be as text: as the web app makes them.
const THUMB_PX: u32 = 48;
const THUMB_CHARS: usize = 4000;

fn thumb_of(picture: &image::DynamicImage) -> Option<String> {
    use base64::Engine;
    let small = picture.thumbnail(THUMB_PX, THUMB_PX).to_rgb8();
    let mut made = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut made, 60).encode_image(&small).ok()?;
    let text = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(made));
    (text.len() <= THUMB_CHARS).then_some(text)
}

pub fn mime_of(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Ready to send: a still picture is shrunk and its size read; anything else goes as it is.
pub fn prepare(id: u64, name: String, bytes: Vec<u8>) -> Pending {
    let mime = mime_of(&name).to_string();
    let mut out = Pending { id, name, mime, bytes: Arc::new(bytes), size: None, preview: None, thumb: None };
    out = shrink(out);
    let format = match out.mime.as_str() {
        "image/jpeg" => Some(gpui::ImageFormat::Jpeg),
        "image/png" => Some(gpui::ImageFormat::Png),
        "image/gif" => Some(gpui::ImageFormat::Gif),
        "image/webp" => Some(gpui::ImageFormat::Webp),
        "image/bmp" => Some(gpui::ImageFormat::Bmp),
        _ => None,
    };
    out.preview = format.map(|f| Arc::new(gpui::Image::from_bytes(f, (*out.bytes).clone())));
    out
}

fn shrink(mut out: Pending) -> Pending {
    let still = matches!(out.mime.as_str(), "image/png" | "image/jpeg" | "image/webp" | "image/bmp");
    if out.mime == "image/gif" {
        if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(out.bytes.as_slice())).with_guessed_format() {
            out.size = reader.into_dimensions().ok();
        }
        out.thumb = image::load_from_memory(&out.bytes).ok().and_then(|p| thumb_of(&p));
    }
    if !still {
        return out;
    }
    let Ok(picture) = image::load_from_memory(&out.bytes) else { return out };
    let (w, h) = (picture.width(), picture.height());
    out.size = Some((w, h));
    out.thumb = thumb_of(&picture);
    let longest = w.max(h);
    if longest <= SHRINK_PICTURE_PX && out.mime != "image/bmp" {
        return out;
    }
    let picture = if longest > SHRINK_PICTURE_PX { picture.resize(w * SHRINK_PICTURE_PX / longest, h * SHRINK_PICTURE_PX / longest, image::imageops::FilterType::Lanczos3) } else { picture };
    let clear = picture.color().has_alpha();
    let mut made = Vec::new();
    let done = if clear {
        picture.write_to(&mut std::io::Cursor::new(&mut made), image::ImageFormat::Png).map(|_| "image/png")
    } else {
        let rgb = picture.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut made, 85).encode_image(&rgb).map(|_| "image/jpeg")
    };
    if let Ok(mime) = done {
        if made.len() < out.bytes.len() || out.mime == "image/bmp" {
            out.size = Some((picture.width(), picture.height()));
            out.bytes = Arc::new(made);
            let stem = Path::new(&out.name).file_stem().and_then(|s| s.to_str()).unwrap_or("picture").to_string();
            out.name = format!("{stem}.{}", if mime == "image/png" { "png" } else { "jpg" });
            out.mime = mime.to_string();
        }
    }
    out
}

pub fn size_label(bytes: usize) -> String {
    let b = bytes as f64;
    if b < 1024. {
        format!("{bytes} B")
    } else if b < 1024. * 1024. {
        format!("{:.0} KB", b / 1024.)
    } else if b < 1024. * 1024. * 1024. {
        format!("{:.1} MB", b / 1024. / 1024.)
    } else {
        format!("{:.1} GB", b / 1024. / 1024. / 1024.)
    }
}

#[cfg(test)]
mod thumb_tests {
    use super::*;

    #[test]
    fn a_picture_goes_with_a_tiny_one() {
        let sharp = image::RgbImage::from_fn(900, 600, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8]));
        let mut bytes = Vec::new();
        sharp.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        let ready = prepare(1, "a.png".into(), bytes);
        let thumb = ready.thumb.expect("a tiny picture");
        assert!(thumb.starts_with("data:image/jpeg;base64,") && thumb.len() <= THUMB_CHARS, "{}", thumb.len());
        assert!(prepare(2, "a.txt".into(), b"words".to_vec()).thumb.is_none());
    }
}
