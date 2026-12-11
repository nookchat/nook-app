//! Linking a device to an account, as src/net/link.ts does it: a 60 bit code, stretched, names a
//! sealed bundle (the key, the name, the servers) that waits ten minutes on the server.
//!
//! This app takes an account two ways: from a code another device made ("Link a device" there),
//! or by showing its own code for the signed-in device to type.

use std::time::Duration;

use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::Sha256;

use crate::book::adopt_servers;
use crate::bytes::{from_base64, now_ms, to_hex};
use crate::cluster::{ask, ask_with, learn, Ask};
use crate::crypto::AesKey;
use crate::me::{save_display_name, take_identity};
use crate::room::{format_secret, new_secret, parse_secret};
use crate::rt;
use crate::server::server_url;

const LINK_ROUNDS: u32 = 200_000;
const SALT: &[u8] = b"nook device link v1";
const LINK_TTL_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bundle {
    pub k: String,
    #[serde(default)]
    pub n: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a: Option<String>,
    #[serde(default)]
    pub servers: Vec<String>,
    #[serde(default)]
    pub own: Vec<String>,
    #[serde(default)]
    pub pick: String,
    #[serde(default)]
    pub clusters: Map<String, Value>,
}

struct Derived {
    id: String,
    key: AesKey,
}

fn derive(code: &str) -> Derived {
    let mut bits = [0u8; 48];
    pbkdf2_hmac::<Sha256>(code.as_bytes(), SALT, LINK_ROUNDS, &mut bits);
    Derived { id: to_hex(&bits[..16]), key: AesKey::new(&bits[16..48]).expect("a 32 byte key") }
}

fn open_blob(key: &AesKey, blob: &str) -> Result<Bundle, String> {
    let fail = || "That link would not open. Make a new one on the other device.".to_string();
    let (iv, boxed) = blob.split_once('.').ok_or_else(fail)?;
    let plain = key.decrypt(&from_base64(iv).ok_or_else(fail)?, &from_base64(boxed).ok_or_else(fail)?, &[]).ok_or_else(fail)?;
    let bundle: Bundle = serde_json::from_slice(&plain).map_err(|_| fail())?;
    if bundle.k.is_empty() {
        return Err(fail());
    }
    Ok(bundle)
}

/// Reads a link, a pasted link, or `code@server`.
pub fn read_offer(raw: &str, server: &str) -> Option<(String, String)> {
    let text = raw.trim();
    let tail = match text.find("link=") {
        Some(at) => &text[at + 5..],
        None => text,
    };
    let mut parts = tail.splitn(2, '@');
    let code = parse_secret(parts.next().unwrap_or(""))?;
    let where_ = server_url(parts.next().unwrap_or(server));
    (!where_.is_empty()).then_some((code, where_))
}

/// Makes this device the account a link carried. Returns the name it goes by.
pub fn adopt(bundle: &Bundle) -> Result<String, String> {
    if !take_identity(&bundle.k) {
        return Err("That link carries a key this app can't use.".into());
    }
    if !bundle.n.is_empty() {
        save_display_name(&bundle.n);
    }
    adopt_servers(&bundle.servers, &bundle.own, &bundle.pick);
    for (primary, others) in &bundle.clusters {
        if let Some(list) = others.as_array() {
            let urls: Vec<String> = list.iter().filter_map(|u| u.as_str().map(str::to_string)).collect();
            learn(primary, &urls);
        }
    }
    Ok(bundle.n.clone())
}

async fn say_linked(id: &str, server: &str, linked: bool) {
    let body = json!({ "linked": linked }).to_string().into_bytes();
    let _ = ask_with(server, &format!("/api/v1/links/{id}/done"), Ask { method: reqwest::Method::POST, headers: vec![("content-type", "application/json".into())], body: Some(body), ..Default::default() }).await;
}

/// Takes the account another device left under a code. Slow: the code is stretched.
pub async fn take_offer(code: &str, server: &str) -> Result<String, String> {
    let d = { let code = code.to_string(); rt::handle().spawn_blocking(move || derive(&code)).await.map_err(|e| e.to_string())? };
    let res = ask(server, &format!("/api/v1/links/{}", d.id)).await.ok_or_else(|| format!("{server} could not be reached."))?;
    if res.status().as_u16() == 404 {
        return Err("That code has been used, or has run out. Make a new one on the other device.".into());
    }
    if !res.status().is_success() {
        return Err(format!("The server said no ({}).", res.status().as_u16()));
    }
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    let bundle = open_blob(&d.key, body.get("blob").and_then(Value::as_str).unwrap_or(""))?;
    let name = adopt(&bundle)?;
    say_linked(&d.id, server, true).await;
    Ok(name)
}

/// A code this device shows, for the signed-in one to type.
#[derive(Debug, Clone)]
pub struct Waiting {
    /// As it is shown: three groups of four.
    pub code: String,
    pub server: String,
    pub bare: String,
}

pub fn start_waiting(server: &str) -> Waiting {
    let bare = new_secret();
    Waiting { code: format_secret(&bare), server: server_url(server), bare }
}

/// Waits at the server for the account to be left under the code, then takes it. Gives up after
/// ten minutes, or when `stopped` says so.
pub async fn wait_for_link(waiting: Waiting, stopped: impl Fn() -> bool) -> Result<String, String> {
    let d = { let bare = waiting.bare.clone(); rt::handle().spawn_blocking(move || derive(&bare)).await.map_err(|e| e.to_string())? };
    let until = now_ms() + LINK_TTL_MS;
    while !stopped() && now_ms() < until {
        let asked = ask_with(&waiting.server, &format!("/api/v1/links/{}?wait=1", d.id), Ask { timeout: Duration::from_secs(40), ..Default::default() }).await;
        let Some(res) = asked else {
            rt::sleep(3000).await;
            continue;
        };
        if res.status().as_u16() == 404 {
            rt::sleep(2000).await;
            continue;
        }
        if !res.status().is_success() {
            return Err(format!("The server said no ({}).", res.status().as_u16()));
        }
        let body: Value = res.json().await.map_err(|e| e.to_string())?;
        if let Some(blob) = body.get("blob").and_then(Value::as_str).filter(|b| !b.is_empty()) {
            let bundle = open_blob(&d.key, blob)?;
            return adopt(&bundle);
        }
    }
    Err(if stopped() { "Stopped.".into() } else { "The code ran out. Make a new one.".into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_offers() {
        let code = new_secret();
        let (c, s) = read_offer(&format!("https://nookchat.app/#link={code}@nook.example.com"), "").unwrap();
        assert_eq!(c, code);
        assert_eq!(s, "https://nook.example.com");
        assert_eq!(read_offer(&format_secret(&code), "https://x.y").unwrap().1, "https://x.y");
    }

    #[test]
    fn seals_like_the_web() {
        let d = derive("ABCDEFGHJKMN");
        assert_eq!(d.id.len(), 32);
        let iv = [7u8; 12];
        let bundle = json!({ "k": "00".repeat(32), "n": "Ann", "servers": [], "own": [], "pick": "", "clusters": {} }).to_string();
        let sealed = d.key.encrypt(&iv, bundle.as_bytes(), &[]);
        let blob = format!("{}.{}", crate::bytes::to_base64(&iv), crate::bytes::to_base64(&sealed));
        assert_eq!(open_blob(&d.key, &blob).unwrap().n, "Ann");
    }
}
