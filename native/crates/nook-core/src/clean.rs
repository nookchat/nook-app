//! What comes off the wire is anything at all. These turn it into what the app shows, the same
//! way on every device, so everybody ends on the same space.

use indexmap::IndexSet;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use unicode_segmentation::UnicodeSegmentation;

use crate::bytes::is_hex;
use crate::js;

pub const MAX_BODY: usize = 48_000;
pub const MAX_TEXT: usize = 46_000;
/// Plaintext budget: sealed and base64 encoded, a DM body stays inside MAX_BODY.
pub const MAX_DM_BYTES: usize = 34_000;
/// A 48 px WebP thumbnail is about 1500 characters.
pub const MAX_AVATAR: usize = 2600;
/// A space's picture is drawn larger than a person's, so it may be bigger: 96 px of WebP.
pub const MAX_SPACE_PICTURE: usize = 9000;
/// A profile's cover is drawn across the top of its card: 480 x 108 px of WebP.
pub const MAX_COVER: usize = 24_000;
pub const MAX_ORDER: usize = 200;
pub const MAX_BOARD_SOUNDS: usize = 60;
pub const MAX_BOARD_GROUPS: usize = 20;
pub const MAX_RECORDS_PER_EVENT: usize = 400;
pub const MIN_CHUNK: f64 = 64.0 * 1024.0;
pub const MAX_CHUNK: f64 = 16.0 * 1024.0 * 1024.0;
pub const MAX_FILES: usize = 10;
pub const DEFAULT_CHANNEL: &str = "general";
pub const DEFAULT_VOICE: &str = "lounge";

pub fn is_person_key(s: &str) -> bool {
    is_hex(s, 64)
}

/// The id of a space key after the first.
pub fn is_key_id(s: &str) -> bool {
    is_hex(s, 32)
}

/// A webhook's id: digits, as Discord's are.
pub fn is_hook_id(s: &str) -> bool {
    let b = s.as_bytes();
    (17..=20).contains(&b.len()) && (b'1'..=b'9').contains(&b[0]) && b.iter().all(u8::is_ascii_digit)
}

pub fn str_of<'a>(body: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str)
}

pub fn is_true(body: &Map<String, Value>, key: &str) -> bool {
    body.get(key) == Some(&Value::Bool(true))
}

pub fn is_false(body: &Map<String, Value>, key: &str) -> bool {
    body.get(key) == Some(&Value::Bool(false))
}

fn trim_until(text: &str, max: usize, measure: impl Fn(&str) -> usize) -> String {
    let mut out: Vec<u16> = text.encode_utf16().collect();
    loop {
        if out.is_empty() {
            return String::new();
        }
        let now = String::from_utf16_lossy(&out);
        let size = measure(&now);
        if size <= max {
            return now;
        }
        let over = size - max;
        let cut = std::cmp::max(1, over.div_ceil(4));
        let keep = out.len().saturating_sub(cut);
        out.truncate(keep);
        // Half a pair left at the end is no character.
        if matches!(out.last(), Some(c) if (0xd800..=0xdbff).contains(c)) {
            out.pop();
        }
    }
}

/// As much of the text as fits `max` bytes once it is a JSON string.
pub fn trim_to_wire(text: &str, max: usize) -> String {
    trim_until(text, max, |s| js::stringify(&json!(s)).len())
}

pub fn trim_to_bytes(text: &str, max: usize) -> String {
    trim_until(text, max, str::len)
}

static DATA_IMAGE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^data:image/(png|jpeg|webp);base64,[A-Za-z0-9+/=]+$").unwrap());

fn clean_picture(raw: Option<&Value>, most: usize) -> String {
    let Some(text) = raw.and_then(Value::as_str) else { return String::new() };
    // No SVG: it is a document that can carry script.
    if text.is_empty() || js::len16(text) > most || !DATA_IMAGE.is_match(text) {
        return String::new();
    }
    text.to_string()
}

pub fn clean_avatar(raw: Option<&Value>) -> String {
    clean_picture(raw, MAX_AVATAR)
}

pub fn clean_avatar_str(raw: &str) -> String {
    clean_picture(Some(&json!(raw)), MAX_AVATAR)
}

pub fn clean_cover(raw: Option<&Value>) -> String {
    clean_picture(raw, MAX_COVER)
}

pub fn clean_cover_str(raw: &str) -> String {
    clean_picture(Some(&json!(raw)), MAX_COVER)
}

pub fn clean_space_picture(raw: Option<&Value>) -> String {
    clean_picture(raw, MAX_SPACE_PICTURE)
}

pub fn clean_colour(raw: Option<&Value>) -> String {
    let text = raw.and_then(Value::as_str).map(|s| js::trim(s).to_lowercase()).unwrap_or_default();
    let b = text.as_bytes();
    if b.len() == 7 && b[0] == b'#' && is_hex(&text[1..], 6) {
        text
    } else {
        String::new()
    }
}

pub fn clean_level_ids(raw: &[Value]) -> Vec<String> {
    let mut out: IndexSet<String> = IndexSet::new();
    for v in raw {
        let id = js::to_js_string(v);
        let ok = (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
        if ok && id != "owner" {
            out.insert(id);
        }
    }
    out.into_iter().take(32).collect()
}

pub fn clean_channel(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut in_run = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('-');
            in_run = true;
        }
    }
    let trimmed = out.trim_matches('-');
    trimmed.chars().take(24).collect()
}

/// Channel names, each once, in the order given.
pub fn clean_order(raw: &[Value]) -> Vec<String> {
    let mut out: IndexSet<String> = IndexSet::new();
    for one in raw.iter().take(MAX_ORDER) {
        let name = one.as_str().map(clean_channel).unwrap_or_default();
        if !name.is_empty() {
            out.insert(name);
        }
    }
    out.into_iter().collect()
}

/// A pass in an invite: 16 letters of the same alphabet as a code.
pub fn clean_pass(raw: Option<&Value>) -> String {
    let text = raw.and_then(Value::as_str).map(str::to_uppercase).unwrap_or_default();
    let ok = text.len() == 16 && text.chars().all(|c| c != 'I' && c != 'L' && c != 'O' && c != 'U' && (c.is_ascii_digit() || c.is_ascii_uppercase()));
    if ok {
        text
    } else {
        String::new()
    }
}

/// What a newcomer shows for a pass: bound to their own key, so nobody else can show it.
pub fn pass_proof(pass: &str, person: &str) -> String {
    crate::crypto::sha256_hex(format!("nook-pass-1|{pass}|{person}").as_bytes())
}

pub fn clean_note_id(raw: Option<&Value>) -> String {
    let id = raw.and_then(Value::as_str).unwrap_or("");
    let ok = (8..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if ok {
        id.to_string()
    } else {
        String::new()
    }
}

pub fn clean_note_title(raw: &str) -> String {
    js::tidy(raw, 80)
}

pub fn clean_hook_name(raw: Option<&Value>) -> String {
    raw.and_then(Value::as_str).map(|s| js::tidy(s, 80)).unwrap_or_default()
}

/// An http or https address, or ''.
pub fn clean_web_address(raw: Option<&Value>) -> String {
    let Some(text) = raw.and_then(Value::as_str) else { return String::new() };
    if js::len16(text) > 2048 {
        return String::new();
    }
    match url::Url::parse(text.trim()) {
        Ok(url) if url.scheme() == "https" || url.scheme() == "http" => url.to_string(),
        _ => String::new(),
    }
}

pub fn is_pictographic(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0xa9 | 0xae | 0x203c | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21aa | 0x231a..=0x23ff | 0x24c2
        | 0x25aa..=0x25fe | 0x2600..=0x27bf | 0x2934 | 0x2935 | 0x2b05..=0x2b55 | 0x3030 | 0x303d
        | 0x3297 | 0x3299 | 0x1f000..=0x1faff)
}

pub fn is_regional(c: char) -> bool {
    (0x1f1e6..=0x1f1ff).contains(&(c as u32))
}

/// One emoji, or nothing: what shows before a channel's name in place of its mark.
pub fn clean_channel_emoji(raw: &str) -> String {
    let Some(first) = js::trim(raw).graphemes(true).next() else { return String::new() };
    let pictured = first.chars().any(|c| is_pictographic(c) || is_regional(c) || c == '\u{20e3}');
    if pictured && js::len16(first) <= 32 {
        first.to_string()
    } else {
        String::new()
    }
}

/// Hand-written, not a grapheme segmenter: every client must bucket a reaction identically.
pub fn one_emoji(raw: &str) -> String {
    let points: Vec<char> = raw.chars().collect();
    if points.is_empty() {
        return String::new();
    }
    if is_regional(points[0]) && points.len() > 1 && is_regional(points[1]) {
        return points[..2].iter().collect();
    }
    let mut out = String::new();
    out.push(points[0]);
    let mut i = 1;
    while i < points.len() && js::len16(&out) < 32 {
        let cp = points[i] as u32;
        let skin_tone = (0x1f3fb..=0x1f3ff).contains(&cp);
        let variation = cp == 0xfe0f || cp == 0xfe0e;
        let keycap = cp == 0x20e3;
        let tag = (0xe0020..=0xe007f).contains(&cp);
        if skin_tone || variation || keycap || tag {
            out.push(points[i]);
            i += 1;
            continue;
        }
        if cp == 0x200d && i + 1 < points.len() {
            out.push(points[i]);
            out.push(points[i + 1]);
            i += 2;
            continue;
        }
        break;
    }
    out
}

/// Stored on the server under `id` (SHA-256 of the sealed bytes), sealed with `key`, which the
/// server never sees.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    /// Plaintext bytes.
    pub size: u64,
    pub key: String,
    pub w: Option<u32>,
    pub h: Option<u32>,
    /// Seconds.
    pub dur: Option<f64>,
    pub thumb: Option<String>,
    /// Id of the sealed first frame, stored as its own file.
    pub poster: Option<String>,
    /// Sealed in pieces of this many plain bytes, so it can be read a piece at a time.
    pub chunk: Option<u32>,
}

impl Attachment {
    /// The fields in the order the web client writes them.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("key".into(), json!(self.key));
        map.insert("size".into(), json!(self.size));
        map.insert("name".into(), json!(self.name));
        map.insert("type".into(), json!(self.mime));
        if let (Some(w), Some(h)) = (self.w, self.h) {
            map.insert("w".into(), json!(w));
            map.insert("h".into(), json!(h));
        }
        if let Some(dur) = self.dur {
            map.insert("dur".into(), json!(dur));
        }
        if let Some(thumb) = &self.thumb {
            map.insert("thumb".into(), json!(thumb));
        }
        if let Some(poster) = &self.poster {
            map.insert("poster".into(), json!(poster));
        }
        if let Some(chunk) = self.chunk {
            map.insert("chunk".into(), json!(chunk));
        }
        Value::Object(map)
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video/")
    }

    pub fn is_audio(&self) -> bool {
        self.mime.starts_with("audio/")
    }
}

static MIME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_.+-]+/[A-Za-z0-9_.+-]+$").unwrap());
static CONTROL: Lazy<Regex> = Lazy::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").unwrap());
static THUMB: Lazy<Regex> = Lazy::new(|| Regex::new(r"^data:image/(jpeg|png|webp);base64,[A-Za-z0-9+/=]+$").unwrap());

fn is_file_key(s: &str) -> bool {
    s.len() == 43 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn clean_files(raw: Option<&Value>) -> Vec<Attachment> {
    let Some(items) = raw.and_then(Value::as_array) else { return vec![] };
    let mut out = Vec::new();
    let bounded = |v: Option<&Value>, most: f64| -> Option<f64> {
        let n = v.filter(|v| v.is_number())?.as_f64()?;
        (n.is_finite() && n > 0.0 && n <= most).then_some(n)
    };
    for item in items.iter().take(MAX_FILES) {
        let Some(f) = item.as_object() else { continue };
        let id = js::string_of(f.get("id"));
        let key = js::string_of(f.get("key"));
        let size = js::number_of(f.get("size"));
        if !is_hex(&id, 64) || !is_file_key(&key) {
            continue;
        }
        if !size.is_finite() || size < 0.0 {
            continue;
        }
        // No control or direction marks: one could turn `fdp.exe` round to show as `exe.pdf`.
        let name = CONTROL.replace_all(&js::string_of(f.get("name")), "").to_string();
        let name = js::take_trim(&name, 120);
        let mime = js::string_of(f.get("type"));
        let mut file = Attachment {
            id,
            key,
            size: size.floor() as u64,
            name: if name.is_empty() { "file".into() } else { name },
            mime: if MIME.is_match(&mime) { js::take16(&mime, 80).to_string() } else { "application/octet-stream".into() },
            w: None,
            h: None,
            dur: None,
            thumb: None,
            poster: None,
            chunk: None,
        };
        if let (Some(w), Some(h)) = (bounded(f.get("w"), 20_000.0), bounded(f.get("h"), 20_000.0)) {
            file.w = Some(js_round(w) as u32);
            file.h = Some(js_round(h) as u32);
        }
        file.dur = bounded(f.get("dur"), 1_000_000.0);
        if let Some(thumb) = f.get("thumb").and_then(Value::as_str) {
            if js::len16(thumb) <= 4000 && THUMB.is_match(thumb) {
                file.thumb = Some(thumb.to_string());
            }
        }
        if let Some(poster) = f.get("poster").and_then(Value::as_str) {
            if is_hex(poster, 64) {
                file.poster = Some(poster.to_string());
            }
        }
        if let Some(chunk) = f.get("chunk").filter(|v| v.is_number()).and_then(Value::as_f64) {
            if chunk.fract() == 0.0 && (MIN_CHUNK..=MAX_CHUNK).contains(&chunk) {
                file.chunk = Some(chunk as u32);
            }
        }
        out.push(file);
    }
    out
}

/// `Math.round`: halves go up.
pub fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

pub fn files_json(files: &[Attachment]) -> Value {
    Value::Array(files.iter().map(Attachment::to_json).collect())
}

/// A Discord embed, the parts Nook shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Embed {
    pub title: String,
    pub description: String,
    pub url: String,
    /// `#rrggbb`.
    pub colour: String,
    pub author_name: String,
    pub author_url: String,
    pub author_icon: String,
    pub fields: Vec<EmbedField>,
    pub footer: String,
    pub image: String,
    pub thumbnail: String,
    /// Epoch milliseconds.
    pub at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

fn words(raw: Option<&Value>, most: usize) -> String {
    raw.and_then(Value::as_str).map(|s| js::trim_take(s, most)).unwrap_or_default()
}

/// At most ten, with Discord's limits on each part.
pub fn clean_embeds(raw: Option<&Value>) -> Vec<Embed> {
    let Some(items) = raw.and_then(Value::as_array) else { return vec![] };
    let mut out = Vec::new();
    for item in items.iter().take(10) {
        let Some(e) = item.as_object() else { continue };
        let mut embed = Embed { title: words(e.get("title"), 256), description: words(e.get("description"), 4096), url: clean_web_address(e.get("url")), ..Default::default() };
        if let Some(colour) = e.get("color").filter(|v| v.is_number()).and_then(Value::as_f64) {
            if colour.fract() == 0.0 && (0.0..=16_777_215.0).contains(&colour) {
                embed.colour = format!("#{:06x}", colour as u32);
            }
        }
        let author = e.get("author").and_then(Value::as_object);
        embed.author_name = words(author.and_then(|a| a.get("name")), 256);
        if !embed.author_name.is_empty() {
            embed.author_url = clean_web_address(author.and_then(|a| a.get("url")));
            embed.author_icon = clean_web_address(author.and_then(|a| a.get("icon_url")));
        }
        if let Some(fields) = e.get("fields").and_then(Value::as_array) {
            for f in fields.iter().take(25) {
                let f = f.as_object();
                let field = EmbedField {
                    name: words(f.and_then(|f| f.get("name")), 256),
                    value: words(f.and_then(|f| f.get("value")), 1024),
                    inline: f.and_then(|f| f.get("inline")) == Some(&Value::Bool(true)),
                };
                if !field.name.is_empty() || !field.value.is_empty() {
                    embed.fields.push(field);
                }
            }
        }
        embed.footer = words(e.get("footer").and_then(Value::as_object).and_then(|f| f.get("text")), 2048);
        embed.image = clean_web_address(e.get("image").and_then(Value::as_object).and_then(|f| f.get("url")));
        embed.thumbnail = clean_web_address(e.get("thumbnail").and_then(Value::as_object).and_then(|f| f.get("url")));
        if let Some(stamp) = e.get("timestamp").and_then(Value::as_str) {
            embed.at = parse_date(stamp);
        }
        if embed != Embed::default() {
            out.push(embed);
        }
    }
    out
}

/// An ISO 8601 time, as a webhook gives one, in epoch milliseconds.
fn parse_date(text: &str) -> Option<f64> {
    static ISO: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^(\d{4})-(\d{2})-(\d{2})(?:[Tt ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?)?\s*(Z|z|[+-]\d{2}:?\d{2})?$").unwrap()
    });
    let c = ISO.captures(text.trim())?;
    let num = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<i64>().ok()).unwrap_or(0);
    let (y, mo, d) = (num(1), num(2), num(3));
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let frac = c.get(7).map(|m| format!("0.{}", m.as_str()).parse::<f64>().unwrap_or(0.0)).unwrap_or(0.0);
    let mut ms = (days * 86_400 + num(4) * 3600 + num(5) * 60 + num(6)) as f64 * 1000.0 + (frac * 1000.0).floor();
    if let Some(zone) = c.get(8).map(|m| m.as_str()) {
        if zone != "Z" && zone != "z" {
            let sign = if zone.starts_with('-') { -1.0 } else { 1.0 };
            let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
            let hours: f64 = digits[..2].parse().unwrap_or(0.0);
            let minutes: f64 = digits[2..].parse().unwrap_or(0.0);
            ms -= sign * (hours * 60.0 + minutes) * 60_000.0;
        }
    }
    Some(ms)
}

/// One tldraw record, as somebody wrote it, or `{ id, gone: true }` for one taken away.
pub fn clean_whiteboard_entry(raw: &Value) -> Option<Map<String, Value>> {
    static RECORD_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(shape|binding|page):[A-Za-z0-9_-]{1,64}$").unwrap());
    let record = raw.as_object()?;
    let id = record.get("id")?.as_str()?;
    if !RECORD_ID.is_match(id) {
        return None;
    }
    if is_true(record, "gone") {
        let mut gone = Map::new();
        gone.insert("id".into(), json!(id));
        gone.insert("gone".into(), json!(true));
        return Some(gone);
    }
    let type_name = record.get("typeName")?.as_str()?;
    if !matches!(type_name, "shape" | "binding" | "page") {
        return None;
    }
    if !id.starts_with(&format!("{type_name}:")) {
        return None;
    }
    if type_name == "shape" {
        // No picture, video, bookmark or web page: each would load from somewhere on every device.
        let kind = record.get("type").and_then(Value::as_str)?;
        if matches!(kind, "image" | "video" | "bookmark" | "embed") {
            return None;
        }
    }
    Some(record.clone())
}

/// Sorts as `localeCompare` roughly does: letters before their case.
pub fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_cleaned() {
        assert_eq!(clean_channel("  My Channel!! "), "my-channel");
        assert_eq!(clean_channel("General"), "general");
        assert_eq!(clean_channel("---"), "");
        assert_eq!(clean_channel("a_b"), "a-b");
    }

    #[test]
    fn one_emoji_takes_one() {
        assert_eq!(one_emoji("👍👍"), "👍");
        assert_eq!(one_emoji("👍🏽x"), "👍🏽");
        assert_eq!(one_emoji("🇬🇧🇫🇷"), "🇬🇧");
        assert_eq!(one_emoji("👨‍👩‍👧 hi"), "👨‍👩‍👧");
        assert_eq!(one_emoji(""), "");
    }

    #[test]
    fn dates_parse() {
        assert_eq!(parse_date("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(parse_date("2024-01-01T00:00:00.500+01:00"), Some(1_704_063_600_500.0));
    }

    #[test]
    fn text_is_trimmed_to_the_wire() {
        let long = "é".repeat(100);
        let cut = trim_to_wire(&long, 52);
        assert!(js::stringify(&json!(cut)).len() <= 52);
        assert!(!cut.is_empty());
    }
}
