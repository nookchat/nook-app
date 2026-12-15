//! Each server's cluster, as that server says, so a space keeps going when one of them is down.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use crate::server::server_url;
use crate::store::store;

/// Each server's cluster, as that server says.
const KEY: &str = "nook.clusters.v1";
/// The other servers an invite named, before its own server said. Anybody can write a link, so
/// these only help to reach a space whose server is down; they are never passed on in an invite.
const HINTS: &str = "nook.cluster-hints.v1";
pub const ANSWER_MS: u64 = 5000;
const MAX_HINTS: usize = 5;

static LAST_GOOD: Lazy<Mutex<HashMap<String, String>>> = Lazy::new(Default::default);

pub fn http() -> &'static reqwest::Client {
    static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
        reqwest::Client::builder()
            .user_agent("nook-native")
            .connect_timeout(Duration::from_secs(8))
            .build()
            .expect("an http client")
    });
    &CLIENT
}

fn load(key: &str) -> Map<String, Value> {
    match store().get_json(key) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn list(map: &Map<String, Value>, first: &str) -> Option<Vec<String>> {
    let items = map.get(first)?.as_array()?;
    Some(items.iter().filter_map(|v| v.as_str()).map(server_url).filter(|u| !u.is_empty()).collect())
}

pub fn known_clusters() -> Map<String, Value> {
    load(KEY)
}

pub fn endpoints(primary: &str) -> Vec<String> {
    let first = server_url(primary);
    let known = list(&load(KEY), &first).or_else(|| list(&load(HINTS), &first)).unwrap_or_default();
    let mut all = vec![first.clone()];
    for url in known {
        if !all.contains(&url) {
            all.push(url);
        }
    }
    if let Some(good) = LAST_GOOD.lock().get(&first).cloned() {
        if all.contains(&good) {
            all.retain(|u| *u != good);
            all.insert(0, good);
        }
    }
    all
}

fn unique(urls: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for url in urls {
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// A server's cluster, as that server says it. It replaces what was known.
pub fn learn(primary: &str, others: &[String]) {
    let first = server_url(primary);
    if first.is_empty() {
        return;
    }
    let mut all = load(KEY);
    let next: Vec<String> = unique(others.iter().map(|u| server_url(u))).into_iter().filter(|u| !u.is_empty() && *u != first).collect();
    if let Some(was) = list(&all, &first) {
        if was == next {
            return;
        }
    }
    all.insert(first, json!(next));
    store().set_json(KEY, &Value::Object(all));
}

/// The servers a link names beside its own, kept only until that server says which are its cluster.
pub fn hint(primary: &str, others: &[String]) {
    let first = server_url(primary);
    if first.is_empty() || load(KEY).contains_key(&first) {
        return;
    }
    let local = |u: &str| {
        u.strip_prefix("http://localhost").or_else(|| u.strip_prefix("http://127.0.0.1")).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    };
    let next: Vec<String> = unique(others.iter().map(|u| server_url(u)))
        .into_iter()
        .filter(|u| !u.is_empty() && *u != first && (u.starts_with("https://") || local(u)))
        .take(MAX_HINTS)
        .collect();
    if next.is_empty() {
        return;
    }
    let mut all = load(HINTS);
    all.insert(first, json!(next));
    store().set_json(HINTS, &Value::Object(all));
}

/// The servers to name in an invite: only those the server itself said are its cluster.
pub fn confirmed_endpoints(primary: &str) -> Vec<String> {
    let first = server_url(primary);
    if first.is_empty() {
        return vec![];
    }
    let mut out = vec![first.clone()];
    for url in list(&load(KEY), &first).unwrap_or_default() {
        if url != first && !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

pub fn answered(primary: &str, url: &str) {
    LAST_GOOD.lock().insert(server_url(primary), url.to_string());
}

pub async fn discover(primary: &str) -> bool {
    let url = format!("{}/api/v1/health", server_url(primary));
    let Ok(res) = http().get(url).timeout(Duration::from_millis(ANSWER_MS)).send().await else { return false };
    if !res.status().is_success() {
        return false;
    }
    let Ok(body) = res.json::<Value>().await else { return false };
    if let Some(cluster) = body.get("cluster").and_then(Value::as_array) {
        let urls: Vec<String> = cluster.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        learn(primary, &urls);
    }
    true
}

/// How a server answered a test of the connection to it.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// There and back, in milliseconds, and the server's version.
    Up { ms: u64, version: String },
    /// Something answered, and it is not a Nook server that works.
    NotNook,
    Silent,
}

/// Tries the server itself, and none of its cluster.
pub async fn test_server(server: &str) -> Answer {
    let url = format!("{}/api/v1/health", server_url(server));
    let ask = || http().get(&url).timeout(Duration::from_millis(ANSWER_MS)).send();
    let started = Instant::now();
    let Ok(res) = ask().await else { return Answer::Silent };
    let mut ms = started.elapsed().as_millis() as u64;
    let ok = res.status().is_success();
    let body = res.json::<Value>().await.unwrap_or_default();
    let Some(version) = nook_version(&body).filter(|_| ok) else { return Answer::NotNook };
    // The first one may have had to connect; the second is the time a message takes.
    let started = Instant::now();
    if ask().await.is_ok() {
        ms = ms.min(started.elapsed().as_millis() as u64);
    }
    Answer::Up { ms: ms.max(1), version }
}

/// The version in a Nook server's answer. Servers before 1.2 call themselves nook-archive.
fn nook_version(body: &Value) -> Option<String> {
    let service = body.get("service")?.as_str()?;
    // Anybody can run a server: no more of what it says than a version needs.
    let version = body.get("version").and_then(Value::as_str).unwrap_or_default();
    matches!(service, "nook-server" | "nook-archive").then(|| version.chars().filter(|c| c.is_ascii_graphic()).take(20).collect())
}

pub struct Ask<'a> {
    pub method: reqwest::Method,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl Default for Ask<'_> {
    fn default() -> Self {
        Self { method: reqwest::Method::GET, headers: vec![], body: None, timeout: Duration::from_millis(ANSWER_MS) }
    }
}

/// Only silence or a 5xx moves on to the next server: any other answer is about the request.
pub async fn ask_with(primary: &str, path: &str, ask: Ask<'_>) -> Option<reqwest::Response> {
    for base in endpoints(primary) {
        let mut req = http().request(ask.method.clone(), format!("{base}{path}")).timeout(ask.timeout);
        for (name, value) in &ask.headers {
            req = req.header(*name, value);
        }
        if let Some(body) = &ask.body {
            req = req.body(body.clone());
        }
        match req.send().await {
            Ok(res) => {
                let status = res.status().as_u16();
                if status >= 500 && status != 501 {
                    continue;
                }
                answered(primary, &base);
                return Some(res);
            }
            Err(_) => continue,
        }
    }
    None
}

pub async fn ask(primary: &str, path: &str) -> Option<reqwest::Response> {
    ask_with(primary, path, Ask::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_nook_server_passes_the_test() {
        assert_eq!(nook_version(&json!({ "service": "nook-server", "version": "1.5.1" })).as_deref(), Some("1.5.1"));
        assert_eq!(nook_version(&json!({ "service": "nook-archive" })).as_deref(), Some(""));
        assert_eq!(nook_version(&json!({ "service": "other", "version": "1.5.1" })), None);
        assert_eq!(nook_version(&Value::Null), None);
        let long = nook_version(&json!({ "service": "nook-server", "version": "1\n".repeat(50) })).unwrap();
        assert_eq!(long, "1".repeat(20));
    }
}
