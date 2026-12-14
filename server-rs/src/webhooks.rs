//! Webhooks, as Discord has them: POST /api/webhooks/<id>/<token> with { content, username,
//! avatar_url, embeds } puts a message in a channel. The token holds the space, its write token,
//! the webhook's own key and the key it signs with (see src/space/webhook.ts, which makes it).
//! The server seals and signs the message as the app would, keeps it, and forgets the token.
//! So the server reads what a webhook posts, while it posts it, and nothing else.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use hyper::body::Incoming;
use hyper::header::{self, HeaderMap};
use hyper::Method;
use k256::schnorr::SigningKey;
use parking_lot::Mutex;
use regex::Regex;
use ring::aead;
use serde_json::{json, Map, Value};
use tokio_postgres::types::Type;
use url::Url;

use crate::config::CONFIG;
use crate::db::db;
use crate::http::{answer, full, header as text_header, read_all, Answer, Fail, Unread};
use crate::js::{self, len16, stringify, trim};
use crate::preview;
use crate::store::{append, may_write};
use crate::util::{b64url, from_b64_loose, hex, is_hash, now_ms, random, sha256};

const TOKEN_VERSION: u8 = 1;
const MAX_CONTENT: usize = 2000;
const MAX_REQUEST: usize = 1024 * 1024;
const KEY_LABEL: &str = "nook-space-key-1";
/// Discord's limit: five a webhook in two seconds.
const BURST: usize = 5;
const WINDOW: Duration = Duration::from_secs(2);

/// A refusal as Discord words it, or something that went wrong here.
enum Refusal {
    Hook { status: u16, code: u32, message: &'static str, extra: Value },
    Fail(Fail),
}

impl<E: Into<Fail>> From<E> for Refusal {
    fn from(err: E) -> Refusal {
        Refusal::Fail(err.into())
    }
}

fn no(status: u16, code: u32, message: &'static str) -> Refusal {
    Refusal::Hook { status, code, message, extra: Value::Null }
}

fn unknown() -> Refusal {
    no(404, 10015, "Unknown Webhook")
}

struct Hook {
    id: String,
    room: String,
    write: String,
    key: [u8; 32],
    signer: SigningKey,
    public: String,
    channel: String,
}

/// The id Discord would show, from the key the webhook signs with. The app works it out the same way.
fn id_of(public: &str) -> String {
    let hash = sha256(public.as_bytes());
    let n = u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"));
    (n % 900_000_000_000_000_000 + 100_000_000_000_000_000).to_string()
}

fn read_token(id: &str, token: &str) -> Result<Hook, Refusal> {
    let digits = (17..=20).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit());
    let letters = (150..=400).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !digits || !letters {
        return Err(unknown());
    }
    let bytes = from_b64_loose(token);
    if bytes.len() < 114 || bytes[0] != TOKEN_VERSION {
        return Err(unknown());
    }
    let signer = SigningKey::from_bytes(&bytes[81..113]).map_err(|_| unknown())?;
    let public = hex(&signer.verifying_key().to_bytes());
    if id_of(&public) != id {
        return Err(no(401, 50027, "Invalid Webhook Token"));
    }
    let channel = String::from_utf8_lossy(&bytes[113..]).into_owned();
    let named = (1..=24).contains(&channel.len()) && channel.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    if !named {
        return Err(unknown());
    }
    Ok(Hook {
        id: id.into(),
        room: hex(&bytes[1..17]),
        write: hex(&bytes[17..49]),
        key: bytes[49..81].try_into().expect("32 bytes"),
        signer,
        public,
        channel,
    })
}

static RECENT: LazyLock<Mutex<HashMap<String, Vec<Instant>>>> = LazyLock::new(Default::default);

fn slow_down(id: &str) -> Result<(), Refusal> {
    let now = Instant::now();
    let mut recent = RECENT.lock();
    let times = recent.entry(id.to_string()).or_default();
    times.retain(|t| now.duration_since(*t) < WINDOW);
    if times.len() >= BURST {
        let wait = (WINDOW - now.duration_since(times[0])).as_secs_f64();
        let extra = json!({ "retry_after": ((wait * 1000.0).round() / 1000.0).max(0.1), "global": false });
        return Err(Refusal::Hook { status: 429, code: 0, message: "You are being rate limited.", extra });
    }
    times.push(now);
    Ok(())
}

/// Forgets the webhooks that have not posted for a while.
pub fn sweep() {
    RECENT.lock().retain(|_, times| times.iter().any(|t| t.elapsed() < WINDOW));
}

/// The fields of a multipart body, as text. Files are not taken.
fn multipart(body: &str, kind: &str) -> Map<String, Value> {
    static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)boundary="?([^";]+)"?"#).expect("the pattern is right"));
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)name="([^"]+)""#).expect("the pattern is right"));
    let mut out = Map::new();
    let Some(boundary) = BOUNDARY.captures(kind) else { return out };
    for part in body.split(&format!("--{}", &boundary[1])) {
        let Some((head, value)) = part.split_once("\r\n\r\n") else { continue };
        if head.to_ascii_lowercase().contains("filename=") {
            continue;
        }
        if let Some(name) = NAME.captures(head) {
            out.insert(name[1].to_string(), value.strip_suffix("\r\n").unwrap_or(value).into());
        }
    }
    out
}

fn object(text: &[u8]) -> Result<Map<String, Value>, Refusal> {
    match js::parse(text) {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(no(400, 50109, "The request body contains invalid JSON.")),
    }
}

/// What was sent, from JSON, a form, or a multipart form with payload_json, as Discord takes them.
fn payload(kind: &str, body: &[u8]) -> Result<Map<String, Value>, Refusal> {
    let lower = kind.to_ascii_lowercase();
    let fields = if lower.contains("multipart/form-data") {
        multipart(&String::from_utf8_lossy(body), kind)
    } else if lower.contains("application/x-www-form-urlencoded") {
        url::form_urlencoded::parse(body).map(|(k, v)| (k.into_owned(), Value::String(v.into_owned()))).collect()
    } else {
        return object(if body.is_empty() { b"{}" } else { body });
    };
    match fields.get("payload_json").and_then(Value::as_str).filter(|p| !p.is_empty()) {
        Some(json) => object(json.as_bytes()),
        None => Ok(fields),
    }
}

async fn read_payload(headers: &HeaderMap, body: &mut Incoming) -> Result<Map<String, Value>, Refusal> {
    let bytes = read_all(body, MAX_REQUEST).await.map_err(|why| match why {
        Unread::TooBig => no(413, 40005, "Request entity too large"),
        Unread::Broken => no(400, 50109, "The request body did not arrive whole."),
    })?;
    payload(text_header(headers, "content-type").unwrap_or(""), &bytes)
}

fn web_address(raw: Option<&Value>) -> Option<String> {
    let raw = raw.and_then(Value::as_str).filter(|r| len16(r) <= 2048)?;
    let url = Url::parse(raw).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    Some(url.into())
}

/// The message as the app keeps it. The app checks every part again when it reads it.
fn message_body(sent: &Map<String, Value>, for_edit: bool) -> Result<Map<String, Value>, Refusal> {
    let said = sent.get("content").filter(|c| !c.is_null());
    let content = js::string_of(said);
    if len16(&content) > MAX_CONTENT {
        let why = json!({ "code": "BASE_TYPE_MAX_LENGTH", "message": format!("Must be {MAX_CONTENT} or fewer in length.") });
        let extra = json!({ "errors": { "content": { "_errors": [why] } } });
        return Err(Refusal::Hook { status: 400, code: 50035, message: "Invalid Form Body", extra });
    }
    let embeds = sent.get("embeds").and_then(Value::as_array);
    let given: Vec<Value> = embeds.into_iter().flatten().take(10).cloned().collect();
    if !for_edit && trim(&content).is_empty() && given.is_empty() {
        return Err(no(400, 50006, "Cannot send an empty message"));
    }
    // The order of the fields is part of what is signed, and the app keeps the order it is sent.
    let mut body = Map::new();
    // An edit that leaves out the words keeps them.
    if !for_edit || said.is_some() {
        body.insert("text".into(), content.into());
    }
    if !given.is_empty() || (for_edit && embeds.is_some()) {
        body.insert("embeds".into(), given.into());
    }
    if !for_edit {
        let name = sent.get("username").and_then(Value::as_str).map(|n| js::tidy(n, 80)).unwrap_or_default();
        if !name.is_empty() {
            body.insert("name".into(), name.into());
        }
        if let Some(avatar) = web_address(sent.get("avatar_url")) {
            body.insert("avatar".into(), avatar.into());
        }
    }
    Ok(body)
}

/// Lets the app show the pictures a webhook names, through this server, as a link card's are.
fn name_pictures(body: &Map<String, Value>) {
    if !CONFIG.previews {
        return;
    }
    let avatar = web_address(body.get("avatar"));
    let embeds = body.get("embeds").and_then(Value::as_array).into_iter().flatten();
    let pictures = embeds.flat_map(|e| ["/image/url", "/thumbnail/url", "/author/icon_url"].map(|path| web_address(e.pointer(path))));
    avatar.into_iter().chain(pictures.flatten()).for_each(|url| preview::allow(&url));
}

/// A line as the app seals one: the key's tag, then the nonce and what it sealed.
fn seal_line(key: &[u8; 32], event: &Value) -> Result<String, Fail> {
    let envelope = json!({ "v": 1, "id": event["id"], "from": event["author"], "t": event["at"], "type": "ping", "data": event });
    let broken = |_| Fail::Other("a line could not be sealed".into());
    let sealer = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(broken)?);
    let nonce = random::<12>();
    let mut sealed = stringify(&envelope).into_bytes();
    sealer.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::empty(), &mut sealed).map_err(broken)?;
    let tag = hex(&sha256(&[KEY_LABEL.as_bytes(), key].concat()));
    Ok(format!("{}.{}", &tag[..32], b64url(&[&nonce[..], &sealed].concat())))
}

/// An event signed as the webhook. Its place in the log is the time now, as the app's clock
/// gives a place: see nextLamport in src/store/log.ts.
fn sign(hook: &Hook, kind: &str, body: Map<String, Value>) -> Result<Value, Fail> {
    let now = now_ms();
    let parts = json!([hook.room, hook.public, now, kind, now, body]);
    let id = sha256(stringify(&parts).as_bytes());
    let signature = hook.signer.sign_prehash_with_aux_rand(&id[..].try_into().expect("32 bytes"), &random::<32>());
    let signature = signature.map_err(|_| Fail::Other("a message could not be signed".into()))?;
    Ok(json!({
        "room": hook.room, "author": hook.public, "lamport": now, "kind": kind, "at": now, "body": body,
        "id": hex(&id), "sig": hex(&signature.to_bytes()),
    }))
}

async fn post(hook: &Hook, kind: &str, body: Map<String, Value>) -> Result<Value, Refusal> {
    let held = db()
        .await?
        .query_typed("select exists (select 1 from lines where room = $1) as held", &[(&hook.room, Type::TEXT)])
        .await?;
    if !held[0].get::<_, bool>(0) || !may_write(&hook.room, Some(&hook.write)).await? {
        return Err(unknown());
    }
    name_pictures(&body);
    let event = sign(hook, kind, body)?;
    append(&hook.room, vec![seal_line(&hook.key, &event)?], "", None).await?;
    Ok(event)
}

/// A time in milliseconds as `toISOString` writes it.
fn iso(ms: i64) -> String {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Days to a date: Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s, ms) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

fn discord_message(hook: &Hook, event: &Value, sent: &Map<String, Value>) -> Value {
    let when = iso(event["at"].as_i64().unwrap_or(0));
    let body = &event["body"];
    let name = body.get("name").or_else(|| sent.get("username").filter(|n| !n.is_null())).cloned().unwrap_or_else(|| "Webhook".into());
    json!({
        "id": event["id"],
        "type": 0,
        "content": body.get("text").cloned().unwrap_or_else(|| "".into()),
        "channel_id": hook.channel,
        "author": { "id": hook.id, "username": name, "avatar": null, "discriminator": "0000", "bot": true },
        "attachments": [],
        "embeds": body.get("embeds").cloned().unwrap_or_else(|| json!([])),
        "mentions": [],
        "mention_roles": [],
        "pinned": false,
        "mention_everyone": false,
        "tts": false,
        "timestamp": when,
        "edited_timestamp": if event["kind"] == "edit" { Value::String(when.clone()) } else { Value::Null },
        "flags": 0,
        "components": [],
        "webhook_id": hook.id,
    })
}

/// What to answer: a status, and a body unless there is none.
type Said = (u16, Option<Value>);

async fn act(method: &Method, headers: &HeaderMap, body: &mut Incoming, parts: &[&str], wait: bool) -> Result<Said, Refusal> {
    let hook = read_token(parts.first().unwrap_or(&""), parts.get(1).unwrap_or(&""))?;
    match (&parts[2..], method) {
        ([], &Method::GET) => Ok((
            200,
            Some(json!({
                "id": hook.id, "type": 1, "name": null, "avatar": null, "channel_id": hook.channel,
                "guild_id": null, "application_id": null, "token": parts[1],
            })),
        )),
        ([], &Method::POST) => {
            slow_down(&hook.id)?;
            let sent = read_payload(headers, body).await?;
            let mut said = message_body(&sent, false)?;
            said.insert("channel".into(), hook.channel.clone().into());
            let event = post(&hook, "said", said).await?;
            Ok(if wait { (200, Some(discord_message(&hook, &event, &sent))) } else { (204, None) })
        }
        ([], &Method::DELETE) => {
            let gone = Map::from_iter([("id".into(), hook.id.clone().into()), ("gone".into(), true.into())]);
            post(&hook, "hook", gone).await?;
            Ok((204, None))
        }
        (["messages", message], _) => {
            if !is_hash(message) {
                return Err(no(404, 10008, "Unknown Message"));
            }
            slow_down(&hook.id)?;
            let mut said = Map::from_iter([("target".into(), (*message).into())]);
            match *method {
                Method::PATCH => {
                    let sent = read_payload(headers, body).await?;
                    said.extend(message_body(&sent, true)?);
                    let event = post(&hook, "edit", said).await?;
                    Ok((200, Some(discord_message(&hook, &event, &sent))))
                }
                Method::DELETE => {
                    post(&hook, "retract", said).await?;
                    Ok((204, None))
                }
                _ => Err(no(405, 0, "405: Method Not Allowed")),
            }
        }
        _ => Err(no(405, 0, "405: Method Not Allowed")),
    }
}

/// Answers /api/webhooks/... `parts` is the path after that.
pub async fn handle(
    method: &Method,
    headers: &HeaderMap,
    origin: Option<&str>,
    body: &mut Incoming,
    parts: &[&str],
    wait: bool,
) -> Result<Answer, Fail> {
    let (status, said) = match act(method, headers, body, parts, wait).await {
        Ok(said) => said,
        Err(Refusal::Fail(err)) => return Err(err),
        Err(Refusal::Hook { status, code, message, extra }) => {
            let mut said = json!({ "message": message, "code": code });
            if let (Value::Object(said), Value::Object(extra)) = (&mut said, extra) {
                said.extend(extra);
            }
            (status, Some(said))
        }
    };
    let mut sent = vec![(header::CACHE_CONTROL, "no-store")];
    if said.is_some() {
        sent.push((header::CONTENT_TYPE, "application/json; charset=utf-8"));
    }
    Ok(answer(status, origin, &sent, full(said.map(|s| s.to_string()).unwrap_or_default())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::schnorr::signature::hazmat::PrehashVerifier;

    fn hook() -> Hook {
        let mut bytes = vec![TOKEN_VERSION];
        bytes.extend([1; 16]);
        bytes.extend([2; 32]);
        bytes.extend([3; 32]);
        bytes.extend([4; 32]);
        bytes.extend(b"general");
        let signer = SigningKey::from_bytes(&[4; 32]).unwrap();
        let id = id_of(&hex(&signer.verifying_key().to_bytes()));
        match read_token(&id, &b64url(&bytes)) {
            Ok(hook) => hook,
            Err(_) => panic!("the token is right"),
        }
    }

    fn body_of(sent: Value) -> Value {
        match message_body(sent.as_object().unwrap(), false) {
            Ok(body) => Value::Object(body),
            Err(_) => Value::Null,
        }
    }

    #[test]
    fn a_token_says_where_and_as_whom() {
        let hook = hook();
        assert_eq!((hook.room.as_str(), hook.channel.as_str()), ("01".repeat(16).as_str(), "general"));
        assert_eq!(hook.write, "02".repeat(32));
        assert!(read_token("12345678901234567", &"A".repeat(200)).is_err());
    }

    #[test]
    fn a_message_is_signed_over_what_the_app_hashes() {
        let hook = hook();
        let body = body_of(json!({ "content": "hi", "embeds": [{ "b": 1.50, "2": "é", "1": null }] }));
        let event = sign(&hook, "said", body.as_object().unwrap().clone()).ok().unwrap();
        let at = event["at"].as_i64().unwrap();
        // As JSON.stringify writes it: number keys first, and no trailing zeros.
        let text = format!(
            r#"["{}","{}",{at},"said",{at},{{"text":"hi","embeds":[{{"1":null,"2":"é","b":1.5}}]}}]"#,
            hook.room, hook.public
        );
        let id = sha256(text.as_bytes());
        assert_eq!(event["id"], hex(&id));
        let signature = crate::util::from_hex(event["sig"].as_str().unwrap()).unwrap();
        let signature = k256::schnorr::Signature::try_from(&signature[..]).unwrap();
        hook.signer.verifying_key().verify_prehash(&id, &signature).unwrap();
    }

    #[test]
    fn a_line_opens_with_the_key_that_sealed_it() {
        let key = [9; 32];
        let line = seal_line(&key, &json!({ "id": "x", "author": "y", "at": 5 })).ok().unwrap();
        let (tag, sealed) = line.split_once('.').unwrap();
        assert_eq!(tag.len(), 32);
        let mut bytes = from_b64_loose(sealed);
        let nonce = aead::Nonce::try_assume_unique_for_key(&bytes[..12]).unwrap();
        let opener = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).unwrap());
        let plain = opener.open_in_place(nonce, aead::Aad::empty(), &mut bytes[12..]).unwrap();
        let envelope: Value = serde_json::from_slice(plain).unwrap();
        assert_eq!((&envelope["from"], &envelope["t"], &envelope["type"]), (&json!("y"), &json!(5), &json!("ping")));
    }

    #[test]
    fn bodies_come_in_three_shapes() {
        let read = |kind: &str, body: &str| payload(kind, body.as_bytes()).ok().map(Value::Object);
        assert_eq!(read("application/json", r#"{"content":"a"}"#), Some(json!({ "content": "a" })));
        assert_eq!(read("", ""), Some(json!({})));
        assert_eq!(read("", "[1]"), None);
        assert_eq!(read("application/x-www-form-urlencoded", "content=a+b%21"), Some(json!({ "content": "a b!" })));
        let form = "--XX\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\r\n{\"content\":\"c\"}\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\r\nzzz\r\n--XX--\r\n";
        assert_eq!(read("multipart/form-data; boundary=XX", form), Some(json!({ "content": "c" })));
    }

    #[test]
    fn a_message_is_tidied() {
        assert_eq!(body_of(json!({ "content": 5, "username": "  A \n B ", "avatar_url": "javascript:x" })), json!({ "text": "5", "name": "A B" }));
        assert_eq!(body_of(json!({ "content": "  " })), Value::Null);
        assert_eq!(body_of(json!({ "content": "x".repeat(2001) })), Value::Null);
    }

    #[test]
    fn times_are_written_as_javascript_writes_them() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso(1_797_265_419_331), "2026-12-14T16:23:39.331Z");
    }
}
