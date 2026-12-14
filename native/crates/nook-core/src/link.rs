//! Linking a device to an account, as src/net/link.ts does it: a 60 bit code, stretched, names a
//! sealed bundle (the key, the name, the servers) that waits ten minutes on the server.
//!
//! A new device takes an account two ways: from a code the other device made ("Link a device"
//! there), or by showing its own code for the signed-in device to type. Either way it is shown
//! whose account came before it becomes them. The same bundle goes into a backup file.

use std::time::Duration;

use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::Sha256;

use crate::book::{adopt_servers, known_servers, new_space_server, own_servers};
use crate::bytes::{from_base64, is_hex, now_ms, random_bytes, to_base64, to_hex};
use crate::cluster::{ask, ask_with, known_clusters, learn, Ask};
use crate::crypto::AesKey;
use crate::me::{display_name, save_display_name, secret_for_linking, take_identity};
use crate::room::{format_secret, new_secret, parse_secret, HOME};
use crate::rt;
use crate::server::{server_tag, server_url};

const LINK_ROUNDS: u32 = 200_000;
const SALT: &[u8] = b"nook device link v1";
const LINK_TTL_MS: i64 = 10 * 60 * 1000;
const BACKUP_ROUNDS: u32 = 600_000;
/// The most servers one account is left on, for a new device that shows the code.
const MOST_PLACES: usize = 8;

#[derive(Clone, Default, Serialize, Deserialize)]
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

async fn derive_aside(code: &str) -> Result<Derived, String> {
    let code = code.to_string();
    rt::handle().spawn_blocking(move || derive(&code)).await.map_err(|e| e.to_string())
}

/// This account, as another device takes it.
pub fn bundle_of_this_device() -> Result<Bundle, String> {
    let k = secret_for_linking();
    if k.is_empty() {
        return Err("This computer holds no account to copy.".into());
    }
    Ok(Bundle { k, n: display_name(), a: None, servers: known_servers(), own: own_servers(), pick: new_space_server(), clusters: known_clusters() })
}

pub(crate) fn seal_bundle(key: &AesKey, bundle: &Bundle) -> String {
    let iv: [u8; 12] = random_bytes();
    let plain = serde_json::to_vec(bundle).expect("a bundle is plain JSON");
    format!("{}.{}", to_base64(&iv), to_base64(&key.encrypt(&iv, &plain, &[])))
}

pub(crate) fn open_bundle(key: &AesKey, blob: &str) -> Option<Bundle> {
    let (iv, boxed) = blob.split_once('.')?;
    let plain = key.decrypt(&from_base64(iv)?, &from_base64(boxed)?, &[])?;
    let bundle: Bundle = serde_json::from_slice(&plain).ok()?;
    is_hex(&bundle.k, 64).then_some(bundle)
}

fn open_blob(key: &AesKey, blob: &str) -> Result<Bundle, String> {
    open_bundle(key, blob).ok_or_else(|| "That link would not open. Make a new one on the other device.".to_string())
}

/// An account that came to this device, before anybody said yes to it.
#[derive(Clone)]
pub struct Arrived {
    pub bundle: Bundle,
    /// The link it came by, to say how it went: its id and its server. A key or a file has none.
    link: Option<(String, String)>,
}

impl Arrived {
    pub fn of(bundle: Bundle) -> Self {
        Self { bundle, link: None }
    }

    /// The device that made the link, or typed the code, hears whether this one became the account.
    pub async fn answer(&self, linked: bool) {
        if let Some((id, server)) = &self.link {
            say_linked(id, server, linked).await;
        }
    }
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
    // An old link or backup may still carry the picture.
    if let Some(picture) = bundle.a.as_ref().filter(|a| !a.is_empty()) {
        crate::store::store().set("nook.avatar.v1", picture);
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

/// Fetches the account another device left under a code. Slow: the code is stretched.
pub async fn open_offer(code: &str, server: &str) -> Result<Arrived, String> {
    let d = derive_aside(code).await?;
    let tag = server_tag(server);
    let res = ask(server, &format!("/api/v1/links/{}", d.id)).await.ok_or_else(|| format!("{tag} could not be reached. Check the server under the code."))?;
    if res.status().as_u16() == 404 {
        return Err("That code has been used, or has run out. Make a new one on the other device.".into());
    }
    if !res.status().is_success() {
        return Err(format!("{tag} said no ({}).", res.status().as_u16()));
    }
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    let bundle = open_blob(&d.key, body.get("blob").and_then(Value::as_str).unwrap_or(""))?;
    Ok(Arrived { bundle, link: Some((d.id, server_url(server))) })
}

/// This account, left for another device to take.
#[derive(Debug, Clone)]
pub struct Offer {
    /// As it is typed: three groups of four.
    pub code: String,
    /// Every server it waits on: more than one when the new device made the code.
    pub servers: Vec<String>,
    pub link: String,
    /// When it runs out, by this computer's own clock.
    pub until: i64,
    id: String,
}

/// Leaves this account for another device to take. Without `asked` the code is new, and the other
/// device is given it. With it, the other device made the code and shows it: people miss which
/// server it shows, so the account is left on every server this one knows. Only the code opens it.
pub async fn offer_link(asked: Option<(String, String)>) -> Result<Offer, String> {
    let typed = asked.is_some();
    let (code, server) = match asked {
        Some((code, server)) => (code, server_url(&server)),
        None => (new_secret(), new_space_server()),
    };
    let known = known_servers();
    let server = if server.is_empty() { known.first().cloned().unwrap_or_default() } else { server };
    if server.is_empty() {
        return Err("Add a server first: the link waits there for the other device.".into());
    }
    let bundle = bundle_of_this_device()?;
    let d = derive_aside(&code).await?;
    let body = json!({ "blob": seal_bundle(&d.key, &bundle) }).to_string().into_bytes();
    let mut places = vec![server.clone()];
    if typed {
        places.extend(known.into_iter().filter(|s| *s != server));
        places.truncate(MOST_PLACES);
    }
    let until = now_ms() + LINK_TTL_MS;
    let path = format!("/api/v1/links/{}", d.id);
    let asks = places.iter().map(|place| {
        let ask = Ask { method: reqwest::Method::PUT, headers: vec![("content-type", "application/json".into())], body: Some(body.clone()), ..Default::default() };
        ask_with(place, &path, ask)
    });
    let said: Vec<u16> = futures_util::future::join_all(asks).await.into_iter().map(|res| res.map_or(0, |r| r.status().as_u16())).collect();
    let servers: Vec<String> = places.iter().zip(&said).filter(|(_, s)| (200..300).contains(*s)).map(|(p, _)| p.clone()).collect();
    if servers.is_empty() {
        return Err(if said.contains(&409) {
            "That code is already in use. Ask the other device for a new one.".into()
        } else if said.contains(&429) {
            "You made a lot of codes just now. Wait ten minutes, then try again.".into()
        } else if said.iter().all(|s| *s == 0) {
            format!("{} could not be reached. Check your connection.", server_tag(&server))
        } else {
            "Your server would not keep the link. Try again in a moment.".into()
        });
    }
    Ok(Offer { link: format!("{HOME}#link={code}@{}", server_tag(&server)), code: format_secret(&code), servers, until, id: d.id })
}

/// What became of a link: still waiting, opened on the other device, then linked or declined
/// there, or run out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkState {
    Waiting,
    Opened,
    Linked,
    Declined,
    Gone,
}

impl LinkState {
    fn read(word: &str) -> Option<Self> {
        Some(match word {
            "waiting" => Self::Waiting,
            "opened" => Self::Opened,
            "linked" => Self::Linked,
            "declined" => Self::Declined,
            "gone" => Self::Gone,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Opened => "opened",
            Self::Linked => "linked",
            Self::Declined => "declined",
            Self::Gone => "gone",
        }
    }
}

/// Waits until a link is no longer what it `was` on one server, and says what it became. None when
/// the server cannot tell.
async fn next_state(server: &str, id: &str, was: LinkState, until: i64) -> Option<LinkState> {
    while now_ms() < until + 5000 {
        let path = format!("/api/v1/links/{id}/state?from={}", was.word());
        let asked = ask_with(server, &path, Ask { timeout: Duration::from_secs(40), ..Default::default() }).await;
        let status = asked.as_ref().map_or(0, |r| r.status().as_u16());
        let Some(res) = asked.filter(|_| status < 500 && status != 429) else {
            rt::sleep(3000).await;
            continue;
        };
        if !res.status().is_success() {
            return None;
        }
        let body: Value = res.json().await.ok()?;
        let now = LinkState::read(body.get("state")?.as_str()?)?;
        if now != was {
            return Some(now);
        }
    }
    Some(LinkState::Gone)
}

/// Waits for the next news of a link this device left, after `was`. `at` is where the other device
/// took it, once it is known. Copies that wait on other servers are taken back then.
pub async fn watch_offer(offer: &Offer, was: LinkState, at: &mut Option<String>) -> Option<LinkState> {
    if let Some(server) = at.clone() {
        return next_state(&server, &offer.id, was, offer.until).await;
    }
    let mut asks: futures_util::stream::FuturesUnordered<_> =
        offer.servers.iter().map(|server| async move { (server.clone(), next_state(server, &offer.id, was, offer.until).await) }).collect();
    let mut last = None;
    while let Some((server, state)) = futures_util::StreamExt::next(&mut asks).await {
        if matches!(state, None | Some(LinkState::Gone)) {
            last = last.or(state);
            continue;
        }
        for other in offer.servers.iter().filter(|s| **s != server) {
            // A link is read once, so reading one nobody needs any more ends it.
            let (other, path) = (other.clone(), format!("/api/v1/links/{}", offer.id));
            rt::spawn(async move {
                ask(&other, &path).await;
            });
        }
        *at = Some(server);
        return state;
    }
    last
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

/// Waits at the server for the account to be left under the code. Gives up after ten minutes, or
/// when `stopped` says so: an account that comes after that is turned down.
pub async fn wait_for_link(waiting: Waiting, stopped: impl Fn() -> bool) -> Result<Arrived, String> {
    let d = derive_aside(&waiting.bare).await?;
    let until = now_ms() + LINK_TTL_MS;
    while !stopped() && now_ms() < until {
        let asked = ask_with(&waiting.server, &format!("/api/v1/links/{}?wait=1", d.id), Ask { timeout: Duration::from_secs(40), ..Default::default() }).await;
        let status = asked.as_ref().map_or(0, |r| r.status().as_u16());
        // A server that starts again, or is busy, is back in a moment. One from before waiting
        // answers 404 at once.
        let Some(res) = asked.filter(|_| status < 500 && status != 429 && status != 404) else {
            rt::sleep(if status == 404 { 2000 } else { 3000 }).await;
            continue;
        };
        if !res.status().is_success() {
            return Err(format!("{} said no ({status}).", server_tag(&waiting.server)));
        }
        let Ok(body) = res.json::<Value>().await else { continue };
        if let Some(blob) = body.get("blob").and_then(Value::as_str).filter(|b| !b.is_empty()) {
            let arrived = Arrived { bundle: open_blob(&d.key, blob)?, link: Some((d.id, waiting.server.clone())) };
            if stopped() {
                arrived.answer(false).await;
                break;
            }
            return Ok(arrived);
        }
    }
    Err(if stopped() { "Stopped.".into() } else { "The code ran out. Make a new one.".into() })
}

// ---- A backup file ----

const KEEP: &str = "This file is your Nook account. Anybody who has it can be you, so keep it somewhere private. To use it, open Nook, choose \"I have an account\", then \"Use a backup file\".";

fn password_key(password: &str, salt: &[u8]) -> AesKey {
    let mut bits = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, BACKUP_ROUNDS, &mut bits);
    AesKey::new(&bits).expect("a 32 byte key")
}

/// This account in one small file, the same one the web app saves: its name and what is in it.
/// `saved` is the time, as an ISO string. Slow with a password.
pub fn backup_file(password: &str, saved: &str) -> Result<(String, String), String> {
    let account = bundle_of_this_device()?;
    let safe: String = account.n.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | '-')).collect();
    let safe = safe.split_whitespace().collect::<Vec<_>>().join("-");
    let name = format!("nook-{}.json", if safe.is_empty() { "account" } else { &safe });
    Ok((name, backup_text(&account, password, saved)))
}

fn backup_text(account: &Bundle, password: &str, saved: &str) -> String {
    let mut file = json!({ "nook": "backup", "version": 1, "keep": KEEP, "saved": saved, "name": account.n });
    if password.is_empty() {
        file["account"] = json!(account);
    } else {
        let (salt, iv): ([u8; 16], [u8; 12]) = (random_bytes(), random_bytes());
        let plain = serde_json::to_vec(account).expect("a bundle is plain JSON");
        let sealed = password_key(password, &salt).encrypt(&iv, &plain, &[]);
        file["sealed"] = json!({ "salt": to_base64(&salt), "iv": to_base64(&iv), "box": to_base64(&sealed) });
    }
    serde_json::to_string_pretty(&file).expect("plain JSON")
}

/// Whether a text is a backup: the name in it, and whether it has a password.
pub fn read_backup(text: &str) -> Option<(String, bool)> {
    let file: Value = serde_json::from_str(text).ok()?;
    if file.get("nook")?.as_str()? != "backup" {
        return None;
    }
    let locked = file.get("sealed").is_some_and(Value::is_object);
    (locked || file.get("account").is_some_and(Value::is_object)).then(|| (file.get("name").and_then(Value::as_str).unwrap_or("").to_string(), locked))
}

/// The account in a backup. Slow with a password.
pub fn open_backup(text: &str, password: &str) -> Result<Arrived, String> {
    let not_one = || "That file is not a Nook backup. Its name starts with nook-.".to_string();
    let file: Value = serde_json::from_str(text).map_err(|_| not_one())?;
    let bundle: Option<Bundle> = match file.get("sealed").filter(|s| s.is_object()) {
        Some(sealed) => {
            let part = |key: &str| sealed.get(key).and_then(Value::as_str).and_then(from_base64);
            let (salt, iv, boxed) = (part("salt").ok_or_else(not_one)?, part("iv").ok_or_else(not_one)?, part("box").ok_or_else(not_one)?);
            let plain = password_key(password, &salt).decrypt(&iv, &boxed, &[]).ok_or("That is not the password this backup was saved with.")?;
            serde_json::from_slice(&plain).ok()
        }
        None => file.get("account").and_then(|a| serde_json::from_value(a.clone()).ok()),
    };
    bundle.filter(|b| is_hex(&b.k, 64)).map(Arrived::of).ok_or_else(not_one)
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

    fn ann() -> Bundle {
        Bundle { k: "ab".repeat(32), n: "Ann".into(), servers: vec!["https://a.b".into()], ..Default::default() }
    }

    #[test]
    fn a_sealed_account_opens_only_with_its_key() {
        let key = AesKey::new(&[1; 32]).unwrap();
        let blob = seal_bundle(&key, &ann());
        assert_eq!(open_bundle(&key, &blob).unwrap().k, ann().k);
        assert!(open_bundle(&AesKey::new(&[2; 32]).unwrap(), &blob).is_none());
        let broken = Bundle { k: "not a key".into(), ..ann() };
        assert!(open_bundle(&key, &seal_bundle(&key, &broken)).is_none());
    }

    #[test]
    fn a_backup_opens_again() {
        let open = backup_text(&ann(), "", "2026-12-14T00:00:00Z");
        assert_eq!(read_backup(&open), Some(("Ann".into(), false)));
        assert_eq!(open_backup(&open, "").unwrap().bundle.servers, ann().servers);
        let locked = backup_text(&ann(), "pass", "2026-12-14T00:00:00Z");
        assert!(!locked.contains(&ann().k));
        assert_eq!(read_backup(&locked), Some(("Ann".into(), true)));
        assert_eq!(open_backup(&locked, "pass").unwrap().bundle.k, ann().k);
        assert!(open_backup(&locked, "wrong").err().unwrap().contains("password"));
        assert_eq!(read_backup("{}"), None);
        assert!(open_backup("not json", "").is_err());
    }
}
