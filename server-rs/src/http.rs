//! Answers, refusals, bodies, and who is asking.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Response, StatusCode};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::addresses::is_private;
use crate::config::CONFIG;
use crate::js;

pub const MAX_BODY: usize = 4 * 1024 * 1024;
const BUCKET_IDLE: Duration = Duration::from_secs(60);
/// A body that sends nothing for this long is given up on.
pub const BODY_IDLE: Duration = Duration::from_secs(120);

pub type Body = UnsyncBoxBody<Bytes, std::io::Error>;
pub type Answer = Response<Body>;

#[derive(Debug)]
pub enum Fail {
    /// A refusal the asker is told about.
    Api { status: u16, code: &'static str, message: String },
    /// Anything else: it is logged here, and the asker learns only that it went wrong.
    Other(String),
}

pub fn refuse(status: u16, code: &'static str, message: impl Into<String>) -> Fail {
    Fail::Api { status, code, message: message.into() }
}

impl<E: std::error::Error> From<E> for Fail {
    fn from(err: E) -> Fail {
        let mut text = err.to_string();
        let mut source = err.source();
        while let Some(deeper) = source {
            text.push_str(&format!(": {deeper}"));
            source = deeper.source();
        }
        Fail::Other(text)
    }
}

impl Fail {
    pub fn text(&self) -> &str {
        match self {
            Fail::Api { message, .. } => message,
            Fail::Other(text) => text,
        }
    }
}

pub fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into()).map_err(|never| match never {}).boxed_unsync()
}

/// A header as text, if it is there and is text.
pub fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

pub fn add_cors(headers: &mut HeaderMap, origin: Option<&str>) {
    let allowed = if CONFIG.any_origin {
        HeaderValue::from_static("*")
    } else {
        origin
            .filter(|o| CONFIG.origin_allowed(Some(o)))
            .and_then(|o| HeaderValue::from_str(o).ok())
            .unwrap_or(HeaderValue::from_static("null"))
    };
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
    for (name, value) in [
        (header::VARY, "origin"),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, "content-type,x-nook-write,authorization,range"),
        (header::ACCESS_CONTROL_EXPOSE_HEADERS, "content-range,content-length,accept-ranges"),
        (header::ACCESS_CONTROL_ALLOW_METHODS, "GET,POST,PUT,DELETE,OPTIONS"),
        (header::ACCESS_CONTROL_MAX_AGE, "86400"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
}

/// An answer with these headers, and the ones that let a page on another address read it.
pub fn answer(status: u16, origin: Option<&str>, headers: &[(HeaderName, &str)], body: Body) -> Answer {
    let mut out = Response::new(body);
    *out.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    add_cors(out.headers_mut(), origin);
    out.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            out.headers_mut().insert(name.clone(), value);
        }
    }
    out
}

const JSON: &str = "application/json; charset=utf-8";

pub fn reply_text(status: u16, origin: Option<&str>, text: impl Into<Bytes>) -> Answer {
    answer(status, origin, &[(header::CONTENT_TYPE, JSON), (header::CACHE_CONTROL, "no-store")], full(text))
}

pub fn reply(status: u16, origin: Option<&str>, body: &impl Serialize) -> Answer {
    reply_text(status, origin, serde_json::to_vec(body).unwrap_or_default())
}

pub fn fail(origin: Option<&str>, err: Fail) -> Answer {
    match err {
        Fail::Api { status, code, message } => reply(status, origin, &json!({ "error": { "code": code, "message": message } })),
        Fail::Other(text) => {
            eprintln!("[nook] {text}");
            reply(500, origin, &json!({ "error": { "code": "internal", "message": "Something went wrong on the server." } }))
        }
    }
}

pub enum Unread {
    TooBig,
    Broken,
}

/// A whole body, up to `limit` bytes.
pub async fn read_all(body: &mut Incoming, limit: usize) -> Result<Bytes, Unread> {
    let mut out = BytesMut::new();
    loop {
        let frame = match tokio::time::timeout(BODY_IDLE, body.frame()).await {
            Ok(None) => return Ok(out.freeze()),
            Ok(Some(Ok(frame))) => frame,
            _ => return Err(Unread::Broken),
        };
        if let Some(data) = frame.data_ref() {
            if out.len() + data.len() > limit {
                return Err(Unread::TooBig);
            }
            out.extend_from_slice(data);
        }
    }
}

pub async fn read_json(body: &mut Incoming, limit: usize) -> Result<Value, Fail> {
    let bytes = read_all(body, limit).await.map_err(|why| match why {
        Unread::TooBig => refuse(413, "too_large", "That is more than one request may carry."),
        Unread::Broken => refuse(400, "bad_json", "That did not arrive whole."),
    })?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    js::parse(&bytes).ok_or_else(|| refuse(400, "bad_json", "That is not JSON."))
}

/// Who is asking. Only a proxy on a private address may say who the client is, and the entry it
/// appended is the last.
pub fn address_of(peer: IpAddr, headers: &HeaderMap) -> String {
    let peer = peer.to_canonical();
    let forwarded = headers.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok());
    if let Some(forwarded) = forwarded.filter(|f| !f.is_empty() && is_private(peer)) {
        let last = forwarded.rsplit(',').next().unwrap_or("").trim();
        if !last.is_empty() {
            return match last.parse::<IpAddr>() {
                Ok(ip) => holder_of(ip),
                Err(_) => last.to_string(),
            };
        }
    }
    holder_of(peer)
}

/// Who an address belongs to, for the limits. One IPv6 home or server is given a whole /64, so
/// each of its addresses is one holder: counted one by one, a /64 would never be limited.
fn holder_of(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            format!("{}/64", Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
    }
}

/// So many at once, then so many a second.
pub struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    pub fn full(burst: f64) -> Bucket {
        Bucket { tokens: burst, at: Instant::now() }
    }

    pub fn take(&mut self, cost: f64, burst: f64, per_s: f64) -> bool {
        let now = Instant::now();
        self.tokens = burst.min(self.tokens + now.duration_since(self.at).as_secs_f64() * per_s);
        self.at = now;
        if self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }

    pub fn idle(&self) -> Duration {
        self.at.elapsed()
    }
}

static BUCKETS: LazyLock<Mutex<HashMap<String, Bucket>>> = LazyLock::new(Default::default);

pub fn limited(who: &str) -> Result<(), Fail> {
    let mut buckets = BUCKETS.lock();
    let bucket = match buckets.get_mut(who) {
        Some(bucket) => bucket,
        None => buckets.entry(who.to_string()).or_insert_with(|| Bucket::full(CONFIG.rate_burst)),
    };
    if bucket.take(1.0, CONFIG.rate_burst, CONFIG.rate_per_s) {
        Ok(())
    } else {
        Err(refuse(429, "slow_down", "Too many requests. Try again in a moment."))
    }
}

/// Forgets whoever has not asked for a while.
pub fn sweep() {
    BUCKETS.lock().retain(|_, b| b.idle() <= BUCKET_IDLE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(peer: &str, forwarded: &[&'static str]) -> String {
        let mut headers = HeaderMap::new();
        for f in forwarded {
            headers.append("x-forwarded-for", HeaderValue::from_static(f));
        }
        address_of(peer.parse().unwrap(), &headers)
    }

    #[test]
    fn only_a_private_proxy_says_who_asks() {
        assert_eq!(from("::ffff:172.18.0.2", &["6.6.6.6, 8.8.4.4"]), "8.8.4.4");
        assert_eq!(from("172.18.0.2", &["6.6.6.6", "8.8.4.4"]), "8.8.4.4");
        assert_eq!(from("8.8.8.8", &["1.1.1.1"]), "8.8.8.8");
        assert_eq!(from("::ffff:8.8.8.8", &[]), "8.8.8.8");
        assert_eq!(from("127.0.0.1", &[""]), "127.0.0.1");
    }

    #[test]
    fn one_home_is_one_holder() {
        assert_eq!(from("2a00:1450:1:2:3:4:5:6", &[]), from("2a00:1450:1:2:ffff::1", &[]));
        assert_ne!(from("2a00:1450:1:2::1", &[]), from("2a00:1450:1:3::1", &[]));
    }

    #[test]
    fn a_bucket_runs_out() {
        let mut b = Bucket::full(2.0);
        assert!(b.take(1.0, 2.0, 0.0) && b.take(1.0, 2.0, 0.0) && !b.take(1.0, 2.0, 0.0));
    }
}
