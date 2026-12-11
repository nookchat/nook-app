//! GIFs: found through the space's server, which holds the key for the GIF service, and the ones
//! you starred, which follow you to your other devices with your settings.

use std::time::Duration;

use serde_json::{json, Value};

use crate::cluster::{ask_with, Ask};
use crate::store::store;

pub const FAVOURITES_KEY: &str = "nook.gifstars.v1";
/// About 30 KB at most, in the sealed record that carries your settings.
pub const MOST_FAVOURITES: usize = 100;
const MOST_FOUND: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Gif {
    pub url: String,
    /// A smaller version for the picker: often a short clip, not a GIF.
    pub preview: String,
    /// 0 when the service did not say.
    pub width: u32,
    pub height: u32,
}

/// What goes in the message: the size rides after a #, so the chat can hold its place.
pub fn link(g: &Gif) -> String {
    if g.width > 0 && g.height > 0 {
        format!("{}#{}x{}", g.url, g.width, g.height)
    } else {
        g.url.clone()
    }
}

fn https(v: Option<&Value>) -> String {
    match v.and_then(Value::as_str) {
        Some(s) if s.starts_with("https://") && s.len() <= 2048 => s.to_string(),
        _ => String::new(),
    }
}

fn size(v: Option<&Value>) -> u32 {
    match v.and_then(Value::as_f64) {
        Some(n) if n.is_finite() && n > 0.0 && n < 10_000.0 => n.round() as u32,
        _ => 0,
    }
}

fn clean(raw: &Value) -> Option<Gif> {
    let url = https(raw.get("url"));
    if url.is_empty() {
        return None;
    }
    let preview = https(raw.get("preview"));
    Some(Gif { preview: if preview.is_empty() { url.clone() } else { preview }, url, width: size(raw.get("width")), height: size(raw.get("height")) })
}

/// What the server found for `term`, or what is popular for an empty one, and the service that
/// answered. None when the server has GIFs turned off or did not answer.
pub async fn search(server: &str, term: &str) -> Option<(Vec<Gif>, String)> {
    let q: String = url::form_urlencoded::byte_serialize(term.trim().as_bytes()).collect();
    let res = ask_with(server, &format!("/api/v1/gifs?q={q}"), Ask { timeout: Duration::from_secs(10), ..Default::default() }).await?;
    if !res.status().is_success() {
        return None;
    }
    let body: Value = res.json().await.ok()?;
    let found: Vec<Gif> = body.get("gifs").and_then(Value::as_array).map(|list| list.iter().filter_map(clean).take(MOST_FOUND).collect()).unwrap_or_default();
    let from = body.get("from").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("the server").to_string();
    Some((found, from))
}

/// The GIFs you starred, the newest first.
pub fn favourites() -> Vec<Gif> {
    store()
        .get_json(FAVOURITES_KEY)
        .and_then(|v| v.as_array().cloned())
        .map(|list| list.iter().filter_map(clean).take(MOST_FAVOURITES).collect())
        .unwrap_or_default()
}

pub fn is_favourite(g: &Gif) -> bool {
    favourites().iter().any(|f| f.url == g.url)
}

/// Stars a GIF, or takes the star off. Returns whether it is a favourite now.
pub fn toggle_favourite(g: &Gif) -> bool {
    let had = favourites();
    let on = !had.iter().any(|f| f.url == g.url);
    let next: Vec<Gif> = if on { std::iter::once(g.clone()).chain(had).take(MOST_FAVOURITES).collect() } else { had.into_iter().filter(|f| f.url != g.url).collect() };
    let list: Vec<Value> = next.iter().map(|g| json!({ "url": g.url, "preview": g.preview, "width": g.width, "height": g.height })).collect();
    store().set_json(FAVOURITES_KEY, &Value::Array(list));
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_carries_its_size() {
        let g = Gif { url: "https://media.tenor.com/a.gif".into(), preview: String::new(), width: 480, height: 270 };
        assert_eq!(link(&g), "https://media.tenor.com/a.gif#480x270");
        assert_eq!(link(&Gif { width: 0, ..g }), "https://media.tenor.com/a.gif");
    }

    #[test]
    fn only_https_gifs_are_kept() {
        assert!(clean(&json!({ "url": "http://x/a.gif" })).is_none());
        let g = clean(&json!({ "url": "https://x/a.gif", "width": 200.4, "height": -1 })).unwrap();
        assert_eq!((g.width, g.height, g.preview.as_str()), (200, 0, "https://x/a.gif"));
    }
}
