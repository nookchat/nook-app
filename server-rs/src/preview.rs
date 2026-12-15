//! Link cards: what a page says about itself, and the pictures it names.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use hyper::header;
use indexmap::{IndexMap, IndexSet};
use parking_lot::Mutex;
use regex::{Captures, Regex, RegexBuilder};
use reqwest::Response;
use serde::Serialize;
use url::Url;

use crate::addresses::{names_private, outside_client};
use crate::config::CONFIG;
use crate::js::{squash_spaces, take16, trim};
use crate::util::encode_component;

const TIMEOUT: Duration = Duration::from_secs(5);
/// YouTube puts its tags about 700 KB in; reading stops at </head> anyway.
const MAX_BYTES: usize = 1536 * 1024;
const CACHE: Duration = Duration::from_secs(10 * 60);
const CACHE_MAX: usize = 500;
/// Says what it is. The facebookexternalhit token is what sites such as Reddit
/// look for before they hand a link preview its tags instead of a wall.
const AGENT: &str = "Mozilla/5.0 (compatible; Nook link preview; +https://github.com/nookchat/nook-app) facebookexternalhit/1.1";
const HOPS: usize = 4;

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| outside_client(CONFIG.preview_local));

/// The answer at an address, after a few redirects, each checked as the first one was.
async fn get(wanted: &str, accept: &str) -> Option<Response> {
    let mut url = Url::parse(wanted).ok()?;
    for _ in 0..HOPS {
        if !matches!(url.scheme(), "http" | "https") || (!CONFIG.preview_local && names_private(&url)) {
            return None;
        }
        let asked = CLIENT.get(url.clone()).header(header::USER_AGENT, AGENT).header(header::ACCEPT, accept);
        let res = asked.header(header::ACCEPT_LANGUAGE, "en").send().await.ok()?;
        if !res.status().is_redirection() {
            return Some(res);
        }
        let next = String::from_utf8_lossy(res.headers().get(header::LOCATION)?.as_bytes()).into_owned();
        url = url.join(&next).ok()?;
    }
    None
}

fn kind_of(res: &Response) -> &str {
    res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("")
}

// Pictures in a card come through this server: some sites (Reddit) only give a
// preview bot the real picture, and the reader's address stays with us.
// Only pictures a card here has named can be asked for, so this is not an open proxy.
const IMAGE_TYPES: [&str; 7] =
    ["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "image/x-icon", "image/vnd.microsoft.icon"];
const IMAGE_MAX_BYTES: usize = 5 * 1024 * 1024;
const IMAGES_HELD_BYTES: usize = 64 * 1024 * 1024;
const NAMED_MAX: usize = 5000;

#[derive(Clone)]
pub struct Picture {
    pub kind: String,
    pub body: Bytes,
}

#[derive(Default)]
struct Pictures {
    named: IndexSet<String>,
    held: IndexMap<String, Picture>,
    bytes: usize,
}

static PICTURES: LazyLock<Mutex<Pictures>> = LazyLock::new(Default::default);

/// Lets a picture be asked for through this server.
pub fn allow(url: &str) {
    if url.is_empty() {
        return;
    }
    let named = &mut PICTURES.lock().named;
    named.shift_remove(url);
    named.insert(url.to_string());
    if named.len() > NAMED_MAX {
        named.shift_remove_index(0);
    }
}

fn image_path(url: &str) -> String {
    allow(url);
    format!("/api/v1/preview/image?url={}", encode_component(url))
}

pub async fn picture(wanted: &str) -> Option<Picture> {
    {
        let mut pictures = PICTURES.lock();
        if !pictures.named.contains(wanted) {
            return None;
        }
        if let Some((at, _, held)) = pictures.held.get_full(wanted) {
            let held = held.clone();
            let last = pictures.held.len() - 1;
            pictures.held.move_index(at, last);
            return Some(held);
        }
    }
    let got = tokio::time::timeout(TIMEOUT, fetch_picture(wanted)).await.ok()??;
    let mut pictures = PICTURES.lock();
    pictures.bytes += got.body.len();
    if let Some(old) = pictures.held.insert(wanted.to_string(), got.clone()) {
        pictures.bytes -= old.body.len();
    }
    while pictures.bytes > IMAGES_HELD_BYTES && pictures.held.len() > 1 {
        let Some((_, old)) = pictures.held.shift_remove_index(0) else { break };
        pictures.bytes -= old.body.len();
    }
    Some(got)
}

async fn fetch_picture(wanted: &str) -> Option<Picture> {
    let mut res = get(wanted, "image/avif,image/webp,image/png,image/jpeg,image/*;q=0.8").await?;
    let kind = kind_of(&res).split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if res.status() != 200 || !IMAGE_TYPES.contains(&kind.as_str()) {
        return None;
    }
    let mut body = BytesMut::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if body.len() + chunk.len() > IMAGE_MAX_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(Picture { kind, body: body.freeze() })
}

async fn fetch_page(wanted: &str) -> Option<String> {
    const END: [&[u8]; 2] = [b"</head>", b"</HEAD>"];
    let mut res = get(wanted, "text/html").await?;
    if !res.status().is_success() || !kind_of(&res).contains("text/html") {
        return None;
    }
    let mut page = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        // The end of the head can lie across two chunks.
        let from = page.len().saturating_sub(END[0].len() - 1);
        page.extend_from_slice(&chunk);
        // Everything a preview needs is in the head.
        if page.len() >= MAX_BYTES || page[from..].windows(END[0].len()).any(|w| END.contains(&w)) {
            break;
        }
    }
    Some(String::from_utf8_lossy(&page).into_owned())
}

fn pattern(text: &str) -> Regex {
    RegexBuilder::new(text).case_insensitive(true).build().expect("the pattern is right")
}

fn named_character(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "rsquo" => "’",
        "lsquo" => "‘",
        "rdquo" => "”",
        "ldquo" => "“",
        "middot" => "·",
        "bull" => "•",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        _ => return None,
    })
}

fn unescape_once(text: &str) -> String {
    static CODE: LazyLock<Regex> = LazyLock::new(|| pattern("&(#x[0-9a-f]+|#[0-9]+|[a-z]+);"));
    CODE.replace_all(text, |hit: &Captures| {
        let whole = || hit[0].to_string();
        let code = hit[1].to_ascii_lowercase();
        let number = match code.strip_prefix('#') {
            None => return named_character(&code).map_or_else(whole, String::from),
            Some(digits) => match digits.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => digits.parse(),
            },
        };
        match number {
            Ok(n @ 1..=0x10ffff) => char::from_u32(n).unwrap_or('\u{fffd}').to_string(),
            _ => whole(),
        }
    })
    .into_owned()
}

/// Some sites escape twice (Steam writes &amp;quot;), so it is undone until it stops changing.
fn unescape_html(text: &str) -> String {
    let mut out = text.to_string();
    for _ in 0..3 {
        let next = unescape_once(&out);
        if next == out {
            break;
        }
        out = next;
    }
    trim(&squash_spaces(&out)).to_string()
}

/// An attribute of a tag, one of the few that are ever asked for.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    static NAMES: LazyLock<HashMap<&str, Regex>> = LazyLock::new(|| {
        let names = ["property", "name", "itemprop", "content", "rel", "href", "sizes"];
        names.map(|n| (n, pattern(&format!(r#"\s{n}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)))).into()
    });
    let hit = NAMES[name].captures(tag)?;
    Some(hit.get(1).or_else(|| hit.get(2)).or_else(|| hit.get(3)).map_or("", |m| m.as_str()))
}

/// Every <meta> in the head, by its property or name, first one wins.
fn metas_of(html: &str) -> HashMap<String, String> {
    static META: LazyLock<Regex> = LazyLock::new(|| pattern(r"<meta(?-u:\b)[^>]*>"));
    let mut out = HashMap::new();
    for tag in META.find_iter(html).map(|m| m.as_str()) {
        let key = attr(tag, "property").or_else(|| attr(tag, "name")).or_else(|| attr(tag, "itemprop")).unwrap_or("").to_lowercase();
        let Some(content) = attr(tag, "content") else { continue };
        if !key.is_empty() && !out.contains_key(&key) {
            out.insert(key, unescape_html(content));
        }
    }
    out
}

fn absolute(raw: &str, page: &Url) -> String {
    if raw.is_empty() {
        return String::new();
    }
    match page.join(raw) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => take16(url.as_str(), 2048).to_string(),
        _ => String::new(),
    }
}

/// The number a text starts with, as `parseInt` reads it, or 0.
fn leading_number(text: &str) -> i64 {
    let text = text.trim_start();
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    text[..digits].parse().unwrap_or(0)
}

fn icon_of(html: &str, page: &Url) -> String {
    static LINK: LazyLock<Regex> = LazyLock::new(|| pattern(r"<link(?-u:\b)[^>]*>"));
    static ICON: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?-u:\b)icon(?-u:\b)"));
    let mut best = (String::new(), -1);
    for tag in LINK.find_iter(html).map(|m| m.as_str()) {
        let rel = attr(tag, "rel").unwrap_or("").to_lowercase();
        if !ICON.is_match(&rel) {
            continue;
        }
        let href = absolute(attr(tag, "href").unwrap_or(""), page);
        if href.is_empty() {
            continue;
        }
        let size = match leading_number(attr(tag, "sizes").unwrap_or("")) {
            0 if rel.contains("apple") => 180,
            0 => 16,
            size => size,
        };
        // About 32 to 64 pixels reads best at the size it is shown.
        let score = if (32..=96).contains(&size) { 200 - (size - 48).abs() } else { size };
        if score > best.1 {
            best = (href, score);
        }
    }
    if best.0.is_empty() {
        absolute("/favicon.ico", page)
    } else {
        best.0
    }
}

fn colour_of(raw: &str) -> Option<String> {
    static COLOUR: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"^(#[0-9a-f]{3}([0-9a-f]{3})?|rgba?\(\s*[0-9]{1,3}\s*,\s*[0-9]{1,3}\s*,\s*[0-9]{1,3}\s*(,\s*[0-9.]+\s*)?\))$")
    });
    let text = trim(raw);
    COLOUR.is_match(text).then(|| text.to_string())
}

#[derive(Serialize, Clone, Default, Debug, PartialEq)]
pub struct Card {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    large: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    colour: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    video: Option<bool>,
    /// The pictures it names, by their own addresses.
    #[serde(skip)]
    names: Vec<String>,
}

fn some(text: &str, most: usize) -> Option<String> {
    (!text.is_empty()).then(|| take16(text, most).to_string())
}

fn card_of(html: &str, page: &Url) -> Card {
    static TITLE: LazyLock<Regex> = LazyLock::new(|| pattern("<title[^>]*>([^<]*)</title>"));
    static REDDIT: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?s)^From the (.+?) community on Reddit: (.+)$").expect("the pattern is right"));
    let meta = metas_of(html);
    let pick = |keys: &[&str]| keys.iter().filter_map(|k| meta.get(*k)).find(|v| !v.is_empty()).cloned().unwrap_or_default();

    let mut title = pick(&["og:title", "twitter:title"]);
    if title.is_empty() {
        title = TITLE.captures(html).map(|hit| unescape_html(&hit[1])).unwrap_or_default();
    }
    let mut description = pick(&["og:description", "twitter:description", "description"]);
    let mut site = pick(&["og:site_name", "og:site", "application-name", "apple-mobile-web-app-title"]);

    // Reddit writes the community into the title and a stock line into the description.
    let reddit = REDDIT.captures(&title).map(|hit| (hit[1].to_string(), hit[2].to_string()));
    if let Some((community, said)) = reddit {
        title = said;
        site = format!("r/{community} · Reddit");
        if description.to_lowercase().starts_with("explore this post and more") {
            description.clear();
        }
    }

    let image = absolute(&pick(&["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src"]), page);
    let width = leading_number(&pick(&["og:image:width"]));
    let height = leading_number(&pick(&["og:image:height"]));
    let card = pick(&["twitter:card"]);
    let icon = icon_of(html, page);
    let sized = width > 0 && height > 0;
    let wide = width >= 400 && width as f64 / if height > 0 { height } else { width } as f64 >= 1.3;
    let yes = |is: bool| is.then_some(true);
    Card {
        title: some(&title, 200),
        description: some(&description, 350),
        image: (!image.is_empty()).then(|| image_path(&image)),
        width: sized.then_some(width),
        height: sized.then_some(height),
        // A wide picture is shown big under the words, as Discord does; a square one sits beside them.
        large: yes(!image.is_empty() && (card == "summary_large_image" || card == "player" || wide)),
        site: some(&site, 80),
        colour: colour_of(&pick(&["theme-color"])),
        icon: (!icon.is_empty()).then(|| image_path(&icon)),
        video: yes(pick(&["og:type"]).starts_with("video") || card == "player"),
        names: [image, icon].into_iter().filter(|n| !n.is_empty()).collect(),
    }
}

static CARDS: LazyLock<Mutex<IndexMap<String, (Instant, Card)>>> = LazyLock::new(Default::default);

pub async fn card(wanted: &str) -> Card {
    let held = CARDS.lock().get(wanted).filter(|(at, _)| at.elapsed() < CACHE).map(|(_, card)| card.clone());
    if let Some(card) = held {
        card.names.iter().for_each(|name| allow(name));
        return card;
    }
    let html = tokio::time::timeout(TIMEOUT, fetch_page(wanted)).await.ok().flatten();
    // Cache failures too, so a dead link costs one fetch, not one per reader.
    let card = match (html, Url::parse(wanted)) {
        (Some(html), Ok(page)) => card_of(&html, &page),
        _ => Card::default(),
    };
    let mut cards = CARDS.lock();
    if cards.len() >= CACHE_MAX {
        cards.shift_remove_index(0);
    }
    cards.insert(wanted.to_string(), (Instant::now(), card.clone()));
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(html: &str) -> Card {
        card_of(html, &Url::parse("https://site.test/a/b").unwrap())
    }

    #[test]
    fn a_page_says_what_it_is() {
        let c = card(
            r##"<html><head><title>Plain &amp; simple</title>
            <meta property="og:title" content="Big &amp;quot;news&amp;quot; &#x1F600; &#33;">
            <META NAME='description' CONTENT='  Two
               lines '>
            <meta property=og:image content=/pic.png><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630px">
            <meta name="theme-color" content="#FF0000"><meta property="og:type" content="video.other">
            <link rel="apple-touch-icon" href="/apple.png"><link rel="shortcut icon" sizes="32x32" href="small.png">
            </head>"##,
        );
        assert_eq!(c.title.as_deref(), Some("Big \"news\" 😀 !"));
        assert_eq!(c.description.as_deref(), Some("Two lines"));
        assert_eq!(c.image.as_deref(), Some("/api/v1/preview/image?url=https%3A%2F%2Fsite.test%2Fpic.png"));
        assert_eq!((c.width, c.height, c.large, c.video), (Some(1200), Some(630), Some(true), Some(true)));
        assert_eq!(c.colour.as_deref(), Some("#FF0000"));
        assert_eq!(c.names, ["https://site.test/pic.png", "https://site.test/a/small.png"]);
    }

    #[test]
    fn a_page_that_says_little_has_a_title_and_an_icon() {
        let c = card("<title>Only &lt;this&gt;</title>");
        assert_eq!(c.title.as_deref(), Some("Only <this>"));
        assert_eq!(c.names, ["https://site.test/favicon.ico"]);
        assert_eq!((c.image, c.large, c.video, c.width), (None, None, None, None));
    }

    #[test]
    fn reddit_names_its_community() {
        let c = card(
            r#"<meta property="og:title" content="From the rust community on Reddit: Hello there"><meta property="og:description" content="Explore this post and more from it">"#,
        );
        assert_eq!((c.title.as_deref(), c.site.as_deref(), c.description), (Some("Hello there"), Some("r/rust · Reddit"), None));
    }

    #[test]
    fn colours_and_numbers() {
        assert_eq!(colour_of(" rgba(1, 2,3 , .5) ").as_deref(), Some("rgba(1, 2,3 , .5)"));
        assert_eq!(colour_of("red; background: url(x)"), None);
        assert_eq!(leading_number(" 48x48"), 48);
        assert_eq!(leading_number("any"), 0);
        assert_eq!(unescape_html("&#0; &#xD800; &nope; &#99999999999;"), "&#0; \u{fffd} &nope; &#99999999999;");
    }
}
