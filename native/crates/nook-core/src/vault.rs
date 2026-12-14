//! A recovery key, as src/net/vault.ts makes it: this account, sealed on a server under a key only
//! the recovery key can make. The server holds the sealed string and cannot open it.

use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

use crate::book::{known_servers, new_space_server};
use crate::bytes::to_hex;
use crate::cluster::{ask, ask_with, Ask};
use crate::crypto::AesKey;
use crate::link::{bundle_of_this_device, open_bundle, seal_bundle, Arrived};
use crate::room::{random_code, CROCKFORD_BASE32};
use crate::rt;
use crate::server::{server_tag, server_url};
use crate::store::store;

const RECORDS_KEY: &str = "nook.vaults.v1";
const LENGTH: usize = 20;
const GROUP: usize = 5;
const ROUNDS: u32 = 200_000;
const SALT: &[u8] = b"nook recovery key v1";

/// What this device remembers of a vault it made: enough to show it and to remove it, never to open it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub kind: String,
    pub id: String,
    /// Only removes the vault. It opens nothing.
    pub token: String,
    pub server: String,
    pub at: String,
    #[serde(default)]
    pub label: String,
}

pub fn records() -> Vec<Record> {
    let raw: Vec<Value> = store().get(RECORDS_KEY).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
    raw.into_iter().filter_map(|each| serde_json::from_value(each).ok()).collect()
}

/// The recovery key in use, if one was made here.
pub fn recovery() -> Option<Record> {
    records().into_iter().rfind(|each| each.kind == "recovery")
}

fn save_records(list: &[Record]) {
    store().set(RECORDS_KEY, &serde_json::to_string(list).expect("plain JSON"));
}

pub fn format_key(key: &str) -> String {
    key.as_bytes().chunks(GROUP).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join("-")
}

/// The key as it is typed or pasted, in its plain form, with its server: the one after an @, or
/// else `fallback`.
pub fn read_key(raw: &str, fallback: &str) -> Option<(String, String)> {
    let mut parts = raw.trim().splitn(2, '@');
    let key: String = parts
        .next()?
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    let server = server_url(parts.next().unwrap_or(fallback));
    let good = key.chars().count() == LENGTH && key.chars().all(|c| CROCKFORD_BASE32.contains(c)) && !server.is_empty();
    good.then_some((key, server))
}

struct Parts {
    id: String,
    key: AesKey,
    token: String,
}

fn parts_of(key: &str) -> Parts {
    let mut bits = [0u8; 48];
    pbkdf2_hmac::<Sha256>(key.as_bytes(), SALT, ROUNDS, &mut bits);
    let make = |info: &str| {
        let mut out = [0u8; 32];
        hkdf::Hkdf::<Sha256>::new(Some(&[0; 32]), &bits[16..48]).expand(info.as_bytes(), &mut out).expect("32 bytes is a fine length");
        out
    };
    Parts { id: to_hex(&bits[..16]), key: AesKey::new(&make("nook vault key")).expect("a 32 byte key"), token: to_hex(&make("nook vault token")) }
}

async fn parts_aside(key: &str) -> Result<Parts, String> {
    let key = key.to_string();
    rt::handle().spawn_blocking(move || parts_of(&key)).await.map_err(|e| e.to_string())
}

/// Makes a recovery key and keeps this account under it, sealed. Any older one made here stops
/// working. Returns the key as it is shown, and its server. `at` is the time, as an ISO string.
pub async fn make_recovery_key(at: String) -> Result<(String, String), String> {
    let server = Some(new_space_server()).filter(|s| !s.is_empty()).or_else(|| known_servers().first().cloned()).ok_or("Add a server first: the account is kept there, sealed.")?;
    let bundle = bundle_of_this_device()?;
    let key = random_code(LENGTH);
    let parts = parts_aside(&key).await?;
    let body = json!({ "blob": seal_bundle(&parts.key, &bundle) }).to_string().into_bytes();
    let headers = vec![("content-type", "application/json".to_string()), ("x-nook-write", parts.token.clone())];
    let res = ask_with(&server, &format!("/api/v1/vaults/{}", parts.id), Ask { method: reqwest::Method::PUT, headers, body: Some(body), ..Default::default() })
        .await
        .ok_or_else(|| format!("{} could not be reached.", server_tag(&server)))?;
    if !res.status().is_success() {
        return Err(format!("{} would not keep it ({}).", server_tag(&server), res.status().as_u16()));
    }
    let old: Vec<Record> = records().into_iter().filter(|each| each.kind == "recovery").collect();
    let mut all = records();
    all.push(Record { kind: "recovery".into(), id: parts.id, token: parts.token, server: server.clone(), at, label: "Recovery key".into() });
    save_records(&all);
    for each in old {
        let _ = drop_vault(&each).await;
    }
    Ok((format_key(&key), server))
}

/// Opens the account a recovery key was made for.
pub async fn open_recovery_key(key: &str, server: &str) -> Result<Arrived, String> {
    let parts = parts_aside(key).await?;
    let tag = server_tag(server);
    let res = ask(server, &format!("/api/v1/vaults/{}", parts.id)).await.ok_or_else(|| format!("{tag} could not be reached. Check the server."))?;
    if res.status().as_u16() == 404 {
        return Err(format!("{tag} has no account kept under that key. Check the key and the server."));
    }
    if !res.status().is_success() {
        return Err(format!("{tag} said no ({}).", res.status().as_u16()));
    }
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    open_bundle(&parts.key, body.get("blob").and_then(Value::as_str).unwrap_or("")).map(Arrived::of).ok_or_else(|| "That key does not open this account.".into())
}

/// Takes a vault off its server and forgets it here. A server without it leaves nothing to remove.
pub async fn drop_vault(record: &Record) -> Result<(), String> {
    let ask = Ask { method: reqwest::Method::DELETE, headers: vec![("x-nook-write", record.token.clone())], ..Default::default() };
    let status = ask_with(&record.server, &format!("/api/v1/vaults/{}", record.id), ask).await.map_or(0, |r| r.status().as_u16());
    if !(200..300).contains(&status) && status != 404 && status != 403 {
        let tag = server_tag(&record.server);
        return Err(if status == 0 { format!("{tag} could not be reached.") } else { format!("{tag} said no ({status}).") });
    }
    let left: Vec<Record> = records().into_iter().filter(|each| each.id != record.id).collect();
    save_records(&left);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_people_type_them() {
        let key = random_code(LENGTH);
        let shown = format_key(&key);
        assert_eq!(shown.len(), 23);
        assert_eq!(read_key(&format!(" {}@a.b ", shown.to_lowercase()), ""), Some((key.clone(), "https://a.b".into())));
        assert_eq!(read_key(&shown, "a.b").unwrap().0, key);
        assert_eq!(read_key(&shown, ""), None);
        assert_eq!(read_key("ABCDE", "a.b"), None);
    }

    /// The web app's own numbers for this key, so a key made in one opens in the other.
    #[test]
    fn a_key_leads_where_the_web_app_goes() {
        let parts = parts_of("ABCDEFGHJKMNPQRSTVWX");
        assert_eq!(parts.id, "4c854ece9db2227c361af09c9e0c7081");
        assert_eq!(parts.token, "a43844ac4389fcd7df738e6467211dc7dbabc58fa5fa21f93ecc322d9d5f8aea");
    }
}
