//! Your own picture and cover, made small enough to go in every space's log: the same shapes and
//! limits as the web app (a 48px square, a 480 x 108 strip).

use std::io::Cursor;

use anyhow::{anyhow, Result};
use base64::Engine;
use image::{imageops::FilterType, DynamicImage, ImageFormat, RgbaImage};

const AVATAR_SIDE: u32 = 48;
const MAX_AVATAR: usize = 2600;
const COVER_W: u32 = 480;
const COVER_H: u32 = 108;
const MAX_COVER: usize = 24_000;

fn open(bytes: &[u8]) -> Result<DynamicImage> {
    image::load_from_memory(bytes).map_err(|_| anyhow!("That is not a picture Nook can read."))
}

/// The middle of the picture, as a 48px square.
pub fn square_thumb(bytes: &[u8]) -> Result<String> {
    let picture = open(bytes)?;
    let crop = picture.width().min(picture.height());
    let x = (picture.width() - crop) / 2;
    let y = (picture.height() - crop) / 2;
    let square = picture.crop_imm(x, y, crop, crop).resize_exact(AVATAR_SIDE, AVATAR_SIDE, FilterType::Lanczos3);
    shrink(&square.to_rgba8(), MAX_AVATAR)
}

/// The part of the picture that fills a 480 x 108 strip, cut from its middle.
pub fn cover_thumb(bytes: &[u8]) -> Result<String> {
    let picture = open(bytes)?;
    let fit = (COVER_W as f64 / picture.width() as f64).max(COVER_H as f64 / picture.height() as f64);
    let w = ((COVER_W as f64 / fit).round() as u32).clamp(1, picture.width());
    let h = ((COVER_H as f64 / fit).round() as u32).clamp(1, picture.height());
    let x = (picture.width() - w) / 2;
    let y = (picture.height() - h) / 2;
    let strip = picture.crop_imm(x, y, w, h).resize_exact(COVER_W, COVER_H, FilterType::Lanczos3);
    shrink(&strip.to_rgba8(), MAX_COVER)
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// WebP and PNG keep a clear background clear; JPEG has none, so it is the last try.
fn shrink(picture: &RgbaImage, most: usize) -> Result<String> {
    let mut webp = Vec::new();
    if image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
        .encode(picture.as_raw(), picture.width(), picture.height(), image::ExtendedColorType::Rgba8)
        .is_ok()
    {
        let url = data_url("image/webp", &webp);
        if url.len() <= most {
            return Ok(url);
        }
    }
    let mut png = Cursor::new(Vec::new());
    if picture.write_to(&mut png, ImageFormat::Png).is_ok() {
        let url = data_url("image/png", png.get_ref());
        if url.len() <= most {
            return Ok(url);
        }
    }
    let flat = DynamicImage::ImageRgba8(picture.clone()).to_rgb8();
    for quality in [80u8, 70, 55, 40, 30] {
        let mut jpeg = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality);
        if flat.write_with_encoder(encoder).is_ok() {
            let url = data_url("image/jpeg", &jpeg);
            if url.len() <= most {
                return Ok(url);
            }
        }
    }
    Err(anyhow!("That picture will not shrink small enough. Try a simpler one."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_small_pictures() {
        let mut noisy = RgbaImage::new(640, 400);
        for (x, y, p) in noisy.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x ^ y) % 256) as u8, 255]);
        }
        let mut png = Cursor::new(Vec::new());
        noisy.write_to(&mut png, ImageFormat::Png).unwrap();
        let avatar = square_thumb(png.get_ref()).unwrap();
        assert!(avatar.starts_with("data:image/") && avatar.len() <= MAX_AVATAR);
        let cover = cover_thumb(png.get_ref()).unwrap();
        assert!(cover.starts_with("data:image/") && cover.len() <= MAX_COVER);
    }
}
