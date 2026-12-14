//! GIF search, through whichever service this server holds a key for.

use std::sync::LazyLock;
use std::time::Duration;

use indexmap::IndexMap;
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_postgres::types::Type;

use crate::config::{Config, CONFIG};
use crate::db::db;
use crate::http::Fail;
use crate::js::{number_of, take16, trim};
use crate::util::{encode_component, now_ms};

const LIMIT: usize = 24;
const TIMEOUT: Duration = Duration::from_secs(5);
/// A search keeps for a week, in memory and in the database, so a restart does not ask again.
/// What is popular changes, so it keeps for an hour.
const CACHE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const POPULAR_MS: i64 = 60 * 60 * 1000;
const CACHE_MAX: usize = 500;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Service {
    Klipy,
    Tenor,
    Giphy,
}

impl Service {
    fn label(self) -> &'static str {
        match self {
            Service::Klipy => "Klipy",
            Service::Tenor => "Tenor",
            Service::Giphy => "Giphy",
        }
    }
}

/// Chosen by which variable holds the key, never by the key's shape: a wrong guess leaks a key.
fn using(config: &Config) -> Option<(Service, &str)> {
    let held = [(Service::Klipy, &config.klipy_key), (Service::Tenor, &config.tenor_key), (Service::Giphy, &config.giphy_key)];
    held.into_iter().find(|(_, key)| !key.is_empty()).map(|(service, key)| (service, key.as_str()))
}

pub fn has_gifs() -> bool {
    using(&CONFIG).is_some()
}

pub fn service() -> &'static str {
    using(&CONFIG).map_or("", |(service, _)| service.label())
}

fn url_for(service: Service, key: &str, q: &str) -> String {
    let (k, query) = (encode_component(key), encode_component(q));
    match service {
        Service::Tenor => {
            let what = if q.is_empty() { "featured?".into() } else { format!("search?q={query}&") };
            format!("https://tenor.googleapis.com/v2/{what}key={k}&limit={LIMIT}&media_filter=gif,tinygif&contentfilter=medium&client_key=nook")
        }
        Service::Giphy => {
            let what = if q.is_empty() { "trending?".into() } else { format!("search?q={query}&") };
            format!("https://api.giphy.com/v1/gifs/{what}api_key={k}&limit={LIMIT}&rating=pg-13")
        }
        // One customer for everybody, so Klipy cannot follow a person.
        Service::Klipy => {
            let what = if q.is_empty() { "trending?".into() } else { format!("search?q={query}&") };
            format!("https://api.klipy.com/api/v1/{k}/gifs/{what}per_page={LIMIT}&page=1&customer_id=nook&content_filter=medium")
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Gif {
    url: String,
    preview: String,
    width: i64,
    height: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Gifs {
    gifs: Vec<Gif>,
    from: String,
}

/// An address at a path in an answer, if it is one over HTTPS.
fn address(value: &Value, path: &str) -> String {
    value.pointer(path).and_then(Value::as_str).filter(|u| u.starts_with("https://")).unwrap_or("").to_string()
}

/// A size in pixels, or 0. Giphy sends its sizes as strings.
fn pixels(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(_) | Value::String(_)) => match number_of(value) {
            n if n > 0.0 && n < 10_000.0 => n.round() as i64,
            _ => 0,
        },
        _ => 0,
    }
}

fn from_tenor(g: &Value) -> Gif {
    let url = address(g, "/media_formats/gif/url");
    Gif {
        preview: address(g, "/media_formats/tinygif/url"),
        width: pixels(g.pointer("/media_formats/gif/dims/0")),
        height: pixels(g.pointer("/media_formats/gif/dims/1")),
        url,
    }
}

fn from_giphy(g: &Value) -> Gif {
    let small = address(g, "/images/fixed_width_small/url");
    Gif {
        url: address(g, "/images/original/url"),
        preview: if small.is_empty() { address(g, "/images/fixed_width/url") } else { small },
        width: pixels(g.pointer("/images/original/width")),
        height: pixels(g.pointer("/images/original/height")),
    }
}

/// Klipy's size names are not stable, so every address is ranked by its kind, then its width.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Still,
    Mp4,
    Webp,
    Gif,
    Webm,
}

struct Picture {
    url: String,
    width: i64,
    height: i64,
    kind: Kind,
}

fn pictures(node: &Value, depth: usize, out: &mut Vec<Picture>) {
    static ENDING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.(gif|webp|png|jpe?g|webm|mp4|m4v)(\?|$)").expect("the pattern is right"));
    if depth > 5 {
        return;
    }
    let url = address(node, "/url");
    if let Some(hit) = ENDING.captures(&url) {
        let kind = match hit[1].to_ascii_lowercase().as_str() {
            "webm" => Kind::Webm,
            "gif" => Kind::Gif,
            "webp" => Kind::Webp,
            "mp4" | "m4v" => Kind::Mp4,
            _ => Kind::Still,
        };
        out.push(Picture { width: pixels(node.get("width")), height: pixels(node.get("height")), kind, url });
        return;
    }
    match node {
        Value::Object(map) => map.values().for_each(|v| pictures(v, depth + 1, out)),
        Value::Array(items) => items.iter().for_each(|v| pictures(v, depth + 1, out)),
        _ => {}
    }
}

fn from_klipy(item: &Value) -> Gif {
    let mut found = Vec::new();
    let file = ["file", "files"].iter().filter_map(|k| item.get(k)).find(|v| !v.is_null());
    pictures(file.unwrap_or(item), 0, &mut found);
    // The first of the widest, of the best kind.
    let Some(said) = found.iter().rev().max_by_key(|p| (p.kind, p.width)) else { return Gif::default() };
    let drawable = found.iter().filter(|p| matches!(p.kind, Kind::Gif | Kind::Webp)).min_by_key(|p| p.width);
    Gif { url: said.url.clone(), preview: drawable.unwrap_or(said).url.clone(), width: said.width, height: said.height }
}

fn read_gifs(service: Service, body: &Value) -> Vec<Gif> {
    let (path, read): (_, fn(&Value) -> Gif) = match service {
        Service::Tenor => ("/results", from_tenor),
        Service::Giphy => ("/data", from_giphy),
        Service::Klipy => ("/data/data", from_klipy),
    };
    let list = body.pointer(path).and_then(Value::as_array).into_iter().flatten();
    list.map(read)
        .filter(|g| !g.url.is_empty())
        .map(|g| {
            let sized = g.width > 0 && g.height > 0;
            let preview = if g.preview.is_empty() { g.url.clone() } else { g.preview };
            Gif { preview, width: if sized { g.width } else { 0 }, height: if sized { g.height } else { 0 }, url: g.url }
        })
        .take(LIMIT)
        .collect()
}

static CACHED: LazyLock<Mutex<IndexMap<String, (i64, Gifs)>>> = LazyLock::new(Default::default);

fn remember(key: &str, gifs: &Gifs, at: i64) {
    let mut cached = CACHED.lock();
    if cached.len() >= CACHE_MAX {
        cached.shift_remove_index(0);
    }
    cached.insert(key.to_string(), (at, gifs.clone()));
}

async fn from_database(key: &str, keep_ms: i64) -> Result<Option<(i64, Gifs)>, Fail> {
    let rows = db()
        .await?
        .query_typed(
            "select body, (extract(epoch from at) * 1000)::float8 as at from gif_cache
              where term = $1 and at > now() - make_interval(secs => $2)",
            &[(&key, Type::TEXT), (&(keep_ms as f64 / 1000.0), Type::FLOAT8)],
        )
        .await?;
    let Some(row) = rows.first() else { return Ok(None) };
    Ok(Some((row.get::<_, f64>(1) as i64, serde_json::from_value(row.get(0))?)))
}

async fn to_database(key: String, gifs: Gifs) -> Result<(), Fail> {
    let client = db().await?;
    client
        .query_typed(
            "insert into gif_cache (term, body) values ($1, $2)
             on conflict (term) do update set body = excluded.body, at = now()",
            &[(&key, Type::TEXT), (&serde_json::to_value(gifs)?, Type::JSONB)],
        )
        .await?;
    client.query_typed("delete from gif_cache where at < now() - interval '8 days'", &[]).await?;
    Ok(())
}

static CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().no_proxy().timeout(TIMEOUT).build().expect("the HTTP client starts"));

/// What a search finds, or what is popular for an empty one. Nothing when the service is down
/// and no answer, old or new, is held.
pub async fn gifs(term: &str) -> Option<Gifs> {
    let (service, secret) = using(&CONFIG)?;
    let q = take16(trim(term), 80);
    // The service is in the key, so a new key for another service asks again.
    let key = format!("{}:{}", service.label().to_lowercase(), q.to_lowercase());
    let keep_ms = if q.is_empty() { POPULAR_MS } else { CACHE_MS };
    let was = CACHED.lock().get(&key).cloned();
    if let Some((_, gifs)) = was.as_ref().filter(|(at, _)| now_ms() - at < keep_ms) {
        return Some(gifs.clone());
    }
    if let Ok(Some((at, gifs))) = from_database(&key, keep_ms).await {
        remember(&key, &gifs, at);
        return Some(gifs);
    }
    let asked = async { CLIENT.get(url_for(service, secret, q)).send().await?.error_for_status()?.json::<Value>().await };
    match asked.await {
        Ok(body) => {
            let gifs = Gifs { gifs: read_gifs(service, &body), from: service.label().into() };
            remember(&key, &gifs, now_ms());
            tokio::spawn(to_database(key, gifs.clone()));
            Some(gifs)
        }
        // An old answer beats none when the service is down.
        Err(_) => was.map(|(_, gifs)| gifs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_service_is_asked_at_its_own_address() {
        assert!(url_for(Service::Klipy, "k/1", "").starts_with("https://api.klipy.com/api/v1/k%2F1/gifs/trending?per_page=24"));
        assert!(url_for(Service::Tenor, "k", "a b").starts_with("https://tenor.googleapis.com/v2/search?q=a%20b&key=k&"));
        assert!(url_for(Service::Giphy, "k", "").starts_with("https://api.giphy.com/v1/gifs/trending?api_key=k&"));
    }

    #[test]
    fn tenor_and_giphy_answer_a_big_one_and_a_small_one() {
        let tenor = json!({ "results": [
            { "media_formats": { "gif": { "url": "https://t.test/big.gif", "dims": [400, 300] }, "tinygif": { "url": "https://t.test/small.gif" } } },
            { "media_formats": { "gif": { "url": "http://t.test/plain.gif" } } },
        ] });
        let expected = Gif { url: "https://t.test/big.gif".into(), preview: "https://t.test/small.gif".into(), width: 400, height: 300 };
        assert_eq!(read_gifs(Service::Tenor, &tenor), [expected]);
        let giphy = json!({ "data": [{ "images": { "original": { "url": "https://g.test/o.gif", "width": "480", "height": "x" } } }] });
        let expected = Gif { url: "https://g.test/o.gif".into(), preview: "https://g.test/o.gif".into(), width: 0, height: 0 };
        assert_eq!(read_gifs(Service::Giphy, &giphy), [expected]);
    }

    #[test]
    fn klipy_gives_the_best_kind_and_the_smallest_that_can_be_drawn() {
        let klipy = json!({ "data": { "data": [{ "file": {
            "hd": { "gif": { "url": "https://k.test/hd.gif", "width": 500, "height": 400 }, "webm": { "url": "https://k.test/hd.webm", "width": 500, "height": 400 } },
            "xs": { "gif": { "url": "https://k.test/xs.gif", "width": 90, "height": 72 }, "webm": { "url": "https://k.test/xs.webm?x=1", "width": 90, "height": 72 } },
        } }, { "file": {} }] } });
        let expected = Gif { url: "https://k.test/hd.webm".into(), preview: "https://k.test/xs.gif".into(), width: 500, height: 400 };
        assert_eq!(read_gifs(Service::Klipy, &klipy), [expected]);
        assert!(read_gifs(Service::Klipy, &json!({ "data": null })).is_empty());
    }
}
