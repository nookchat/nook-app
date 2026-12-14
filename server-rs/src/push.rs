//! Web Push for a device whose Nook is closed. The page that sends a message seals the
//! notification for the other person's browser (RFC 8291), so this server only signs the
//! request for the push service (RFC 8292, VAPID) and passes on bytes it cannot read.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use hyper::header;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::OnceCell;
use tokio_postgres::types::Type;
use url::Url;

use crate::addresses::{names_private, outside_client};
use crate::config::CONFIG;
use crate::db::db;
use crate::http::{refuse, Bucket, Fail};
use crate::js::number_or_zero;
use crate::util::{b64url, from_b64_loose, from_hex, hex, now_ms, random, sha256};

/// RFC 8291 allows 4096 bytes in one push message.
const MAX_PUSH_BYTES: usize = 4096;
const MAX_TTL_S: f64 = 7.0 * 24.0 * 60.0 * 60.0;
const TOKEN_LIFE_S: i64 = 12 * 60 * 60;
/// Per device: a busy space may not bury somebody in notifications.
const BURST: f64 = 30.0;
const PER_S: f64 = 1.0;
const BUCKET_IDLE: Duration = Duration::from_secs(10 * 60);
const TIMEOUT: Duration = Duration::from_secs(10);
const RELAY_TIMEOUT: Duration = Duration::from_secs(15);

struct Vapid {
    key: SigningKey,
    public: String,
}

impl Vapid {
    fn new(secret: &[u8]) -> Result<Vapid, Fail> {
        let key = SigningKey::from_slice(secret).map_err(|_| Fail::Other("the push key cannot be used".into()))?;
        let public = b64url(key.verifying_key().to_encoded_point(false).as_bytes());
        Ok(Vapid { key, public })
    }

    /// A token that tells a push service who is asking, for half a day.
    fn token(&self, audience: &str, expires: i64) -> String {
        let contact = if CONFIG.public_url.is_empty() { "mailto:push@nook.invalid" } else { &CONFIG.public_url };
        let head = b64url(json!({ "typ": "JWT", "alg": "ES256" }).to_string().as_bytes());
        let claims = b64url(json!({ "aud": audience, "exp": expires, "sub": contact }).to_string().as_bytes());
        let signed = format!("{head}.{claims}");
        let signature: Signature = self.key.sign(signed.as_bytes());
        format!("{signed}.{}", b64url(&signature.to_bytes()))
    }
}

static VAPID: OnceCell<Vapid> = OnceCell::const_new();

/// One key for the whole cluster, made from its secret, so a device that subscribed on one
/// server can be reached through any of them. A server on its own keeps a key of its own.
async fn vapid() -> Result<&'static Vapid, Fail> {
    VAPID
        .get_or_try_init(|| async {
            if CONFIG.clustered {
                return Vapid::new(&sha256(format!("nook-push-vapid|{}", CONFIG.cluster_secret).as_bytes()));
            }
            let rows = db()
                .await?
                .query_typed(
                    "insert into push_key (id, d) values (1, $1) on conflict (id) do update set d = push_key.d returning d",
                    &[(&hex(&random::<32>()), Type::TEXT)],
                )
                .await?;
            Vapid::new(&from_hex(rows[0].get(0)).unwrap_or_default())
        })
        .await
}

pub async fn key() -> Result<Value, Fail> {
    Ok(json!({ "key": vapid().await?.public }))
}

fn is_local(url: &Url) -> bool {
    CONFIG.push_local && url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
}

fn signed_in(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some_and(|p| !p.is_empty())
}

/// The push services browsers use. Anything else would let a page make this server fetch any address.
fn is_push_host(host: &str) -> bool {
    const EXACT: [&str; 4] =
        ["fcm.googleapis.com", "android.googleapis.com", "updates.push.services.mozilla.com", "push.services.mozilla.com"];
    const UNDER: [&str; 2] = ["push.apple.com", "notify.windows.com"];
    EXACT.contains(&host) || UNDER.iter().any(|end| host.strip_suffix(end).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}

fn endpoint_of(raw: &str) -> Result<Url, Fail> {
    let bad = || refuse(400, "bad_endpoint", "That is not a push address.");
    let url = Url::parse(raw).map_err(|_| bad())?;
    if !is_local(&url) && (url.scheme() != "https" || !url.host_str().is_some_and(is_push_host)) {
        return Err(refuse(400, "bad_endpoint", "That is not the address of a push service."));
    }
    if signed_in(&url) || url.as_str().len() > 1024 {
        return Err(bad());
    }
    Ok(url)
}

static TOKENS: LazyLock<Mutex<HashMap<String, (String, i64)>>> = LazyLock::new(Default::default);
static BUCKETS: LazyLock<Mutex<HashMap<String, Bucket>>> = LazyLock::new(Default::default);

async fn token(audience: &str) -> Result<String, Fail> {
    let now = now_ms() / 1000;
    if let Some((held, _)) = TOKENS.lock().get(audience).filter(|(_, expires)| expires - now > 60 * 60) {
        return Ok(held.clone());
    }
    let expires = now + TOKEN_LIFE_S;
    let made = vapid().await?.token(audience, expires);
    let mut tokens = TOKENS.lock();
    tokens.retain(|_, (_, expires)| *expires > now);
    tokens.insert(audience.to_string(), (made.clone(), expires));
    Ok(made)
}

fn allowed(endpoint: &str) -> bool {
    let mut buckets = BUCKETS.lock();
    if buckets.len() > 10_000 {
        buckets.retain(|_, b| b.idle() <= BUCKET_IDLE);
    }
    buckets.entry(endpoint.to_string()).or_insert_with(|| Bucket::full(BURST)).take(1.0, BURST, PER_S)
}

fn upstream(message: impl Into<String>) -> Fail {
    refuse(502, "upstream", message)
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let builder = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none());
    builder.timeout(TIMEOUT).build().expect("the HTTP client starts")
});

/// Passes one sealed notification on. `gone` says the device no longer takes them. With `via`,
/// the device took its pushes through another Nook server, whose key it was made with: this one
/// hands it on there, so that server sees this one, not the address of whoever wrote.
pub async fn push(body: Value) -> Result<Value, Fail> {
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    if let Some(via) = text("via").filter(|v| !v.is_empty()) {
        return relay(via, body.as_object().cloned().unwrap_or_default()).await;
    }
    let endpoint = endpoint_of(text("endpoint").unwrap_or(""))?;
    let sealed = text("body").map(from_b64_loose).filter(|b| (86..=MAX_PUSH_BYTES).contains(&b.len()));
    let Some(sealed) = sealed else { return Err(refuse(400, "bad_body", "A push is sealed bytes, at most 4096 of them.")) };
    if !allowed(endpoint.as_str()) {
        return Err(refuse(429, "slow_down", "That device has had enough for now."));
    }
    let ttl = match number_or_zero(body.get("ttl")) {
        0.0 => 86_400.0,
        ttl => ttl.floor().clamp(0.0, MAX_TTL_S),
    };
    let token = token(&endpoint.origin().ascii_serialization()).await?;
    let mut asked = CLIENT
        .post(endpoint)
        .header(header::AUTHORIZATION, format!("vapid t={token}, k={}", vapid().await?.public))
        .header(header::CONTENT_ENCODING, "aes128gcm")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header("ttl", ttl as u64)
        .header("urgency", if text("urgency") == Some("normal") { "normal" } else { "high" });
    let topic = |t: &&str| (1..=32).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if let Some(topic) = text("topic").filter(topic) {
        asked = asked.header("topic", topic);
    }
    let silent = || upstream("The push service did not answer.");
    let status = asked.body(sealed).send().await.map_err(|_| silent())?.status();
    if status.is_redirection() {
        return Err(silent());
    }
    if status == 404 || status == 410 {
        return Ok(json!({ "ok": false, "gone": true }));
    }
    if !status.is_success() {
        return Err(upstream(format!("The push service said {}.", status.as_u16())));
    }
    Ok(json!({ "ok": true }))
}

static PUBLIC: LazyLock<reqwest::Client> = LazyLock::new(|| outside_client(false));

async fn relay(via: &str, mut body: Map<String, Value>) -> Result<Value, Fail> {
    let bad = || refuse(400, "bad_via", "That is not a server.");
    let url = Url::parse(via).and_then(|u| u.join("/api/v1/push")).map_err(|_| bad())?;
    let local = is_local(&url);
    // A literal address never reaches the lookup, so it is checked here.
    if (!local && (url.scheme() != "https" || names_private(&url))) || signed_in(&url) || via.len() > 1024 {
        return Err(bad());
    }
    body.shift_remove("via");
    let host = match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (host, _) => host.unwrap_or("").to_string(),
    };
    let client: &reqwest::Client = if local { &CLIENT } else { &PUBLIC };
    let silent = |_| upstream(format!("{host} did not answer."));
    let mut res = client.post(url).timeout(RELAY_TIMEOUT).json(&body).send().await.map_err(silent)?;
    match res.status().as_u16() {
        200 => {}
        429 => return Err(refuse(429, "slow_down", "That device has had enough for now.")),
        status => return Err(upstream(format!("{host} said {status}."))),
    }
    let mut text = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(silent)? {
        text.extend_from_slice(&chunk);
        if text.len() > 4096 {
            break;
        }
    }
    let Ok(answer) = serde_json::from_slice::<Value>(&text) else { return Ok(json!({ "ok": true })) };
    let yes = |name: &str| answer.get(name) == Some(&Value::Bool(true));
    Ok(if yes("gone") { json!({ "ok": yes("ok"), "gone": true }) } else { json!({ "ok": yes("ok") }) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;

    #[test]
    fn only_push_services_are_sent_to() {
        for ok in ["fcm.googleapis.com", "web.push.apple.com", "push.apple.com", "db5p.notify.windows.com"] {
            assert!(is_push_host(ok), "{ok}");
        }
        for no in ["evilpush.apple.com", "fcm.googleapis.com.evil.test", "apple.com", "localhost", "xnotify.windows.com"] {
            assert!(!is_push_host(no), "{no}");
        }
        assert!(endpoint_of("http://fcm.googleapis.com/x").is_err());
        assert!(endpoint_of("https://a:b@fcm.googleapis.com/x").is_err());
        assert!(endpoint_of("https://fcm.googleapis.com/x").is_ok());
    }

    #[test]
    fn a_token_is_signed_with_the_key_devices_hold() {
        let vapid = Vapid::new(&[7; 32]).unwrap();
        let token = vapid.token("https://fcm.googleapis.com", 1_700_000_000);
        let (signed, signature) = token.rsplit_once('.').unwrap();
        let signature = Signature::from_slice(&from_b64_loose(signature)).unwrap();
        vapid.key.verifying_key().verify(signed.as_bytes(), &signature).unwrap();
        assert_eq!(from_b64_loose(&vapid.public).len(), 65);
    }
}
