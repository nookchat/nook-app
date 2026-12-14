//! Linking a new device: a sealed account waits here for a few minutes, to be taken once. And
//! vaults: a sealed account that a passkey or a recovery key opens.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio_postgres::types::Type;

use crate::db::db;
use crate::http::{refuse, Fail};
use crate::store::fits;
use crate::util::{now_ms, sha256};

const TTL: Duration = Duration::from_secs(10 * 60);
const MAX_WAITING: usize = 2000;
/// A link carries a key, a name and a few server addresses: a few kilobytes.
pub const MAX_LINK: usize = 64 * 1024;
/// Links waiting from one address: a person links a device or two at a time.
const MAX_PER_ADDRESS: usize = 5;
/// How long a question about a link's state waits for it to change. Under what a proxy lets wait.
const STATE_WAIT: Duration = Duration::from_secs(25);

/// A taken link stays, without what it carried, until it runs out, so the device that made it
/// can learn what happened: waiting, opened (taken), then linked or declined.
struct Link {
    blob: String,
    until: Instant,
    address: String,
    state: &'static str,
}

static LINKS: LazyLock<Mutex<HashMap<String, Link>>> = LazyLock::new(Default::default);
/// Counts the changes to any link, for whoever waits for one.
static CHANGES: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

fn changed() {
    CHANGES.send_modify(|n| *n += 1);
}

/// Takes away the links that have run out.
pub fn sweep() {
    let mut links = LINKS.lock();
    let before = links.len();
    let now = Instant::now();
    links.retain(|_, link| link.until > now);
    if links.len() < before {
        changed();
    }
}

/// Waits until `done` says so, for a while at most. Whoever asked may go away meanwhile.
async fn wait_until(done: impl Fn() -> bool) {
    let mut changes = CHANGES.subscribe();
    let waiting = async {
        while !done() && changes.changed().await.is_ok() {}
    };
    let _ = tokio::time::timeout(STATE_WAIT, waiting).await;
}

pub fn put(id: &str, blob: Option<&str>, address: &str) -> Result<Value, Fail> {
    sweep();
    let Some(blob) = blob.filter(|b| !b.is_empty() && fits(b, MAX_LINK)) else {
        return Err(refuse(400, "bad_body", "A link is one sealed string."));
    };
    let mut links = LINKS.lock();
    if links.contains_key(id) {
        return Err(refuse(409, "taken", "That link is already waiting."));
    }
    if links.len() >= MAX_WAITING {
        return Err(refuse(503, "busy", "Too many links are waiting. Try again in a few minutes."));
    }
    if links.values().filter(|l| l.address == address && l.state == "waiting").count() >= MAX_PER_ADDRESS {
        return Err(refuse(429, "slow_down", "Too many links are waiting from here. Try again in a few minutes."));
    }
    links.insert(id.into(), Link { blob: blob.into(), until: Instant::now() + TTL, address: address.into(), state: "waiting" });
    changed();
    Ok(json!({ "ok": true, "until": now_ms() + TTL.as_millis() as i64 }))
}

/// Takes a link. With `wait`, a link that is not there yet is waited for, up to 25 seconds: the
/// new device shows a code, and the device that is signed in types it and leaves the link after.
pub async fn take(id: &str, wait: bool) -> Result<Value, Fail> {
    sweep();
    let here = || LINKS.lock().contains_key(id);
    if wait && !here() {
        wait_until(here).await;
        sweep();
        if !here() {
            return Ok(json!({ "blob": null }));
        }
    }
    let mut links = LINKS.lock();
    let Some(link) = links.get_mut(id).filter(|l| l.state == "waiting") else {
        return Err(refuse(404, "gone", "That code has been used, or has run out."));
    };
    link.state = "opened";
    let blob = std::mem::take(&mut link.blob);
    changed();
    Ok(json!({ "blob": blob }))
}

/// The device that took a link says whether it became the account: `linked`, or `declined`.
pub fn end(id: &str, linked: bool) -> Result<Value, Fail> {
    sweep();
    let mut links = LINKS.lock();
    let Some(link) = links.get_mut(id).filter(|l| l.state == "opened") else {
        return Err(refuse(404, "gone", "That link was not opened, or has run out."));
    };
    link.state = if linked { "linked" } else { "declined" };
    changed();
    Ok(json!({ "ok": true }))
}

/// A link's state: waiting, opened, linked, declined, or gone once it runs out. Given the state
/// the asker knows as `from`, it waits for a change, up to 25 seconds, so nobody has to ask often.
pub async fn state(id: &str, from: &str) -> Value {
    sweep();
    let now = || LINKS.lock().get(id).map_or("gone", |l| l.state);
    if !from.is_empty() && from != "gone" {
        wait_until(|| now() != from).await;
    }
    json!({ "state": now() })
}

/// A vault holds a key, a name and a few server addresses, sealed: a few kilobytes.
pub const MAX_VAULT: usize = 64 * 1024;

fn vault_token(token: Option<&str>) -> Result<Vec<u8>, Fail> {
    let token = token.filter(|t| !t.is_empty());
    token.map(|t| sha256(t.as_bytes())).ok_or_else(|| refuse(403, "wrong_token", "A vault needs its write token."))
}

fn not_its_token() -> Fail {
    refuse(403, "wrong_token", "That is not the write token this vault was claimed with.")
}

/// A sealed account that a passkey or a recovery key opens. The server sees only the sealed string.
pub async fn vault(id: &str) -> Result<Value, Fail> {
    let rows = db().await?.query_typed("select blob from vaults where id = $1", &[(&id, Type::TEXT)]).await?;
    let row = rows.first().ok_or_else(|| refuse(404, "not_found", "There is no account kept under that key."))?;
    Ok(json!({ "blob": row.get::<_, &str>(0) }))
}

/// The first write claims the vault with a token. Only that token changes or removes it.
pub async fn put_vault(id: &str, token: Option<&str>, blob: Option<&str>) -> Result<Value, Fail> {
    let hash = vault_token(token)?;
    let Some(blob) = blob.filter(|b| !b.is_empty() && fits(b, MAX_VAULT)) else {
        return Err(refuse(413, "too_large", "A vault is one sealed string of at most 64 KiB."));
    };
    let rows = db()
        .await?
        .query_typed(
            "insert into vaults (id, token_hash, blob, updated) values ($1, $2, $3, $4)
             on conflict (id) do update set blob = excluded.blob, updated = excluded.updated
             where vaults.token_hash = excluded.token_hash
             returning id",
            &[(&id, Type::TEXT), (&hash, Type::BYTEA), (&blob, Type::TEXT), (&now_ms(), Type::INT8)],
        )
        .await?;
    if rows.is_empty() {
        return Err(not_its_token());
    }
    Ok(json!({ "ok": true }))
}

pub async fn delete_vault(id: &str, token: Option<&str>) -> Result<Value, Fail> {
    let hash = vault_token(token)?;
    let rows = db()
        .await?
        .query_typed("delete from vaults where id = $1 and token_hash = $2 returning id", &[(&id, Type::TEXT), (&hash, Type::BYTEA)])
        .await?;
    if rows.is_empty() {
        return Err(not_its_token());
    }
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(result: Result<Value, Fail>) -> &'static str {
        match result {
            Err(Fail::Api { code, .. }) => code,
            Err(Fail::Other(_)) => "other",
            Ok(_) => "ok",
        }
    }

    #[tokio::test]
    async fn a_link_is_taken_once_and_tells_its_maker() {
        assert_eq!(code(put("one", Some("sealed"), "a")), "ok");
        assert_eq!(code(put("one", Some("sealed"), "a")), "taken");
        assert_eq!(state("one", "").await, json!({ "state": "waiting" }));
        let watching = tokio::spawn(state("one", "waiting"));
        assert_eq!(take("one", false).await.ok(), Some(json!({ "blob": "sealed" })));
        assert_eq!(watching.await.unwrap(), json!({ "state": "opened" }));
        assert_eq!(code(take("one", false).await), "gone");
        assert_eq!(code(end("one", true)), "ok");
        assert_eq!(state("one", "opened").await, json!({ "state": "linked" }));
        assert_eq!(code(end("one", true)), "gone");
    }

    #[tokio::test]
    async fn a_code_shown_first_waits_for_its_link() {
        let taking = tokio::spawn(take("two", true));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(code(put("two", Some("later"), "b")), "ok");
        assert_eq!(taking.await.unwrap().ok(), Some(json!({ "blob": "later" })));
    }

    #[test]
    fn one_address_leaves_only_so_many() {
        for n in 0..MAX_PER_ADDRESS {
            assert_eq!(code(put(&format!("many{n}"), Some("x"), "c")), "ok");
        }
        assert_eq!(code(put("many", Some("x"), "c")), "slow_down");
        assert_eq!(code(put("big", Some(&"x".repeat(MAX_LINK + 1)), "d")), "bad_body");
    }
}
