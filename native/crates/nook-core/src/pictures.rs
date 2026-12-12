//! What counts as a picture in a message: a link to one, or a drawing. The chat draws them, and
//! a channel marked Media only lets through only messages that have one, or a file.

use once_cell::sync::Lazy;
use regex::Regex;

static URL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"\bhttps?://[^\s<>"']+"#).unwrap());
static IMAGE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(gif|png|jpe?g|webp|avif|apng|bmp|svg)(\?[^\s]*)?$").unwrap());
static IMAGE_PATH_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(gif|png|jpe?g|webp|avif|apng)(/|$)").unwrap());
static IMAGE_QUERY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)(?:^|&)(?:format|fm|ext|type)=(gif|png|jpe?g|webp|avif)(?:&|$)").unwrap());
static CLIP_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(webm|mp4|m4v)(\?[^\s]*)?$").unwrap());
static SVG_OPEN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^<svg[\s>]").unwrap());
static SVG_CLOSE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)</svg>$").unwrap());

const IMAGE_HOSTS: &[&str] = &[
    "i.imgur.com",
    "pbs.twimg.com",
    "i.redd.it",
    "preview.redd.it",
    "cdn.discordapp.com",
    "media.discordapp.net",
    "media.tenor.com",
    "c.tenor.com",
    "media.giphy.com",
    "i.giphy.com",
    "i.ibb.co",
    "files.catbox.moe",
    "images.unsplash.com",
    "user-images.githubusercontent.com",
];

const MAX_PICTURES: usize = 4;

pub fn is_clip(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(url) => CLIP_RE.is_match(&path_and_query(&url)),
        Err(_) => false,
    }
}

/// A linked clip that stands for a GIF, as GIF sites serve them: short, silent and looping.
pub fn is_gif_clip(address: &str) -> bool {
    let Ok(url) = url::Url::parse(address) else { return false };
    let host = url.host_str().unwrap_or("").to_lowercase();
    let from_a_gif_site = ["tenor.com", "giphy.com", "klipy.com", "gfycat.com", "redgifs.com", "gifer.com"].iter().any(|s| host == *s || host.ends_with(&format!(".{s}")));
    // The GIF picker writes the size after the address: #480x270.
    let picked = url.fragment().and_then(|f| f.split_once('x')).is_some_and(|(w, h)| w.parse::<u32>().is_ok() && h.parse::<u32>().is_ok());
    is_clip(address) && (from_a_gif_site || picked)
}

fn path_and_query(url: &url::Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => url.path().to_string(),
    }
}

fn looks_like_picture(url: &url::Url) -> bool {
    let both = path_and_query(url);
    CLIP_RE.is_match(&both)
        || IMAGE_RE.is_match(&both)
        || IMAGE_PATH_RE.is_match(url.path())
        || IMAGE_QUERY_RE.is_match(url.query().unwrap_or(""))
        || url.host_str().is_some_and(|h| IMAGE_HOSTS.contains(&h.to_lowercase().as_str()))
}

/// Every web address in the text, as written.
pub fn links(text: &str) -> Vec<(usize, usize)> {
    URL_RE.find_iter(text).map(|m| (m.start(), m.end())).collect()
}

pub fn image_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in URL_RE.find_iter(text) {
        let raw = m.as_str();
        let Ok(url) = url::Url::parse(raw) else { continue };
        if url.scheme() != "https" || !looks_like_picture(&url) {
            continue;
        }
        if !out.iter().any(|u| u == raw) {
            out.push(raw.to_string());
        }
        if out.len() == MAX_PICTURES {
            break;
        }
    }
    out
}

/// The whole message is one SVG, which the chat draws as a picture.
pub fn is_drawing(text: &str) -> bool {
    let t = crate::js::trim(text);
    SVG_OPEN.is_match(t) && SVG_CLOSE.is_match(t)
}

/// A file, a picture or clip link, or a drawing: what a channel marked Media only lets through.
pub fn has_media(text: &str, files: usize) -> bool {
    files > 0 || !image_links(text).is_empty() || is_drawing(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gifs_are_told_from_videos() {
        assert!(is_gif_clip("https://media.tenor.com/abc/cat.mp4"));
        assert!(is_gif_clip("https://static.klipy.com/a/b.mp4"));
        assert!(is_gif_clip("https://example.com/a.webm#480x270"));
        assert!(!is_gif_clip("https://files.catbox.moe/round.mp4"));
        assert!(!is_gif_clip("https://nottenor.com/round.mp4"));
        assert!(!is_gif_clip("https://media.tenor.com/abc/cat.png"));
    }
}
