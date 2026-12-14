//! Every address this server answers.

use std::net::IpAddr;
use std::time::Duration;

use futures_util::StreamExt;
use http_body_util::BodyExt;
use hyper::body::{Body as _, Incoming};
use hyper::header;
use hyper::http::request::Parts;
use hyper::{Method, Request};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::time::timeout;
use url::Url;

use crate::cluster::{cluster_urls, from_peer, lines_for, peer_health, people_for, rooms_for};
use crate::config::{CONFIG, VERSION};
use crate::files::{files_for, keep, send};
use crate::http::{address_of, answer, fail, full, header as text_header, limited, read_json, refuse, reply, reply_text, Answer, Fail, MAX_BODY};
use crate::js::number_of;
use crate::store::{self, append, fits, is_line, may_write, put_person, since, MAX_PAGE_LINES, MAX_PERSON};
use crate::util::{b64, hmac_sha1, is_hash, is_id, now_ms};
use crate::{gifs, links, live, preview, push, sockets, webhooks};

/// The description of this API: what the Node server answers. test/server-twin.test.mjs checks that
/// it still is.
const OPENAPI: &str = include_str!("../openapi.json");

/// One question: where it was asked, by whom, and its body, if it has one.
struct Ask<'a> {
    url: Url,
    head: &'a Parts,
    peer: IpAddr,
    origin: Option<&'a str>,
    body: &'a mut Incoming,
}

impl Ask<'_> {
    fn param(&self, name: &str) -> Option<String> {
        self.url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
    }

    /// A count from the address: 0 when it is missing or is not one.
    fn count(&self, name: &str) -> i64 {
        let given = self.param(name).map(Value::String);
        match number_of(given.as_ref()).floor() {
            n if n.is_finite() && n >= 0.0 => n as i64,
            _ => 0,
        }
    }

    fn address(&self) -> String {
        address_of(self.peer, &self.head.headers)
    }

    fn limited(&self) -> Result<(), Fail> {
        limited(&self.address())
    }

    fn token(&self) -> Option<&str> {
        text_header(&self.head.headers, "x-nook-write")
    }

    async fn json(&mut self, limit: usize) -> Result<Value, Fail> {
        read_json(self.body, limit).await
    }

    fn ok(&self, body: &impl Serialize) -> Result<Answer, Fail> {
        Ok(reply(200, self.origin, body))
    }

    async fn must_write(&self, room: &str) -> Result<(), Fail> {
        self.limited()?;
        if may_write(room, self.token()).await? {
            return Ok(());
        }
        Err(refuse(403, "wrong_token", "That is not the write token this space was claimed with."))
    }
}

fn text_of<'a>(body: &'a Value, name: &str) -> Option<&'a str> {
    body.get(name).and_then(Value::as_str)
}

fn nothing_there() -> Fail {
    refuse(404, "not_found", "There is nothing at that address.")
}

fn health() -> Value {
    json!({
        "ok": true,
        // Pages check this to know they found a Nook server.
        "service": "nook-server",
        "name": "nook",
        "version": VERSION,
        "api": 1,
        "database": "postgres",
        "turn": CONFIG.has_turn(),
        "relayOnly": CONFIG.has_turn() && CONFIG.turn_only,
        "previews": CONFIG.previews,
        "gifs": gifs::has_gifs(),
        "gifService": gifs::service(),
        "push": true,
        // Hands a push on to the server a device took its pushes through: see push.rs.
        "pushRelay": true,
        "files": { "max": CONFIG.max_file_bytes },
        "cluster": cluster_urls(),
        "peers": peer_health(),
    })
}

/// Short lived TURN credentials for calls and screen shares.
fn ice_servers() -> Value {
    if !CONFIG.has_turn() {
        return json!({ "iceServers": [], "relayOnly": false });
    }
    let username = format!("{}:nook", now_ms() / 1000 + CONFIG.turn_ttl_s);
    let credential = b64(&hmac_sha1(CONFIG.turn_secret.as_bytes(), username.as_bytes()));
    json!({ "iceServers": [{ "urls": CONFIG.turn_urls, "username": username, "credential": credential }], "relayOnly": CONFIG.turn_only })
}

async fn read_events(ask: &Ask<'_>, room: &str) -> Result<Answer, Fail> {
    ask.limited()?;
    let after = if ask.param("after").is_some() { "after" } else { "from" };
    let page = since(room, ask.count(after), ask.count("limit"), MAX_PAGE_LINES).await?;
    ask.ok(&json!({ "at": page.at, "events": page.lines, "more": page.more }))
}

async fn write_events(ask: &mut Ask<'_>, room: &str) -> Result<Answer, Fail> {
    ask.must_write(room).await?;
    let body = ask.json(MAX_BODY).await?;
    let Some(list) = body.as_array().or_else(|| body.get("events").and_then(Value::as_array)) else {
        return Err(refuse(400, "bad_body", "Expected a list of sealed lines."));
    };
    let clean: Vec<String> = list.iter().filter_map(Value::as_str).filter(|l| is_line(l)).map(String::from).collect();
    let added = clean.len();
    let fresh = append(room, clean, "", None).await?;
    let mut said = json!({ "added": added, "fresh": fresh.count });
    if let Some(at) = fresh.last {
        said["at"] = at.into();
    }
    ask.ok(&said)
}

async fn write_file(ask: &mut Ask<'_>, room: &str) -> Result<Answer, Fail> {
    ask.must_write(room).await?;
    let declared = text_header(&ask.head.headers, "content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    let chunks = (&mut *ask.body).into_data_stream();
    let kept = keep(room, declared, chunks.map(|c| c.map_err(|_| ())), None).await?;
    ask.ok(&kept)
}

async fn write_person(ask: &mut Ask<'_>, id: &str) -> Result<Answer, Fail> {
    ask.limited()?;
    let body = ask.json(MAX_PERSON + 1024).await?;
    let Some(blob) = text_of(&body, "blob").filter(|b| fits(b, MAX_PERSON)) else {
        return Err(refuse(413, "too_large", "A record is a sealed string of at most 512 KiB."));
    };
    let Some(token) = ask.token().filter(|t| !t.is_empty()) else {
        return Err(refuse(403, "wrong_token", "A record needs its write token."));
    };
    if !put_person(id, token, blob).await? {
        return Err(refuse(403, "wrong_token", "That is not the write token this record was claimed with."));
    }
    ask.ok(&json!({ "ok": true }))
}

async fn link(ask: &mut Ask<'_>, id: &str, rest: &[&str]) -> Result<Answer, Fail> {
    let method = ask.head.method.clone();
    if !is_id(id) {
        return Err(refuse(400, "bad_link", "That is not a link id."));
    }
    ask.limited()?;
    let said = match (rest, method) {
        ([], Method::PUT) => {
            let body = ask.json(links::MAX_LINK + 1024).await?;
            links::put(id, text_of(&body, "blob"), &ask.address())?
        }
        ([], Method::GET) => links::take(id, ask.param("wait").as_deref() == Some("1")).await?,
        (["state"], Method::GET) => {
            let from = ask.param("from").unwrap_or_default();
            let known = (1..=10).contains(&from.len()) && from.bytes().all(|b| b.is_ascii_lowercase());
            links::state(id, if known { &from } else { "" }).await
        }
        (["done"], Method::POST) => links::end(id, ask.json(1024).await?.get("linked") == Some(&Value::Bool(true)))?,
        _ => return Err(nothing_there()),
    };
    ask.ok(&said)
}

async fn vault(ask: &mut Ask<'_>, id: &str) -> Result<Answer, Fail> {
    if !is_id(id) {
        return Err(refuse(400, "bad_vault", "That is not a vault id."));
    }
    ask.limited()?;
    let said = match ask.head.method {
        Method::GET => links::vault(id).await?,
        Method::PUT => {
            let body = ask.json(links::MAX_VAULT + 1024).await?;
            links::put_vault(id, ask.token(), text_of(&body, "blob")).await?
        }
        Method::DELETE => links::delete_vault(id, ask.token()).await?,
        _ => return Err(nothing_there()),
    };
    ask.ok(&said)
}

fn previews_on() -> Result<(), Fail> {
    if CONFIG.previews {
        Ok(())
    } else {
        Err(refuse(404, "off", "Link cards are turned off on this server."))
    }
}

async fn preview_image(ask: &Ask<'_>) -> Result<Answer, Fail> {
    previews_on()?;
    let picture = preview::picture(&ask.param("url").unwrap_or_default()).await;
    let picture = picture.ok_or_else(|| refuse(404, "not_found", "There is no such picture here."))?;
    let headers = [
        (header::CONTENT_TYPE, picture.kind.as_str()),
        (header::CACHE_CONTROL, "public, max-age=2592000"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
        (header::HeaderName::from_static("cross-origin-resource-policy"), "cross-origin"),
    ];
    Ok(answer(200, ask.origin, &headers, full(picture.body)))
}

async fn link_card(ask: &Ask<'_>) -> Result<Answer, Fail> {
    ask.limited()?;
    previews_on()?;
    let wanted = ask.param("url").filter(|u| !u.is_empty() && fits(u, 2048));
    let wanted = wanted.ok_or_else(|| refuse(400, "bad_url", "That is not a link."))?;
    ask.ok(&preview::card(&wanted).await)
}

async fn gif_search(ask: &Ask<'_>) -> Result<Answer, Fail> {
    ask.limited()?;
    if !gifs::has_gifs() {
        return Err(refuse(404, "off", "This server has no GIF key."));
    }
    match gifs::gifs(&ask.param("q").unwrap_or_default()).await {
        Some(found) => ask.ok(&found),
        None => Err(refuse(502, "upstream", format!("{} did not answer.", gifs::service()))),
    }
}

async fn cluster(ask: &Ask<'_>, what: &str) -> Result<Answer, Fail> {
    if !from_peer(&ask.head.headers) {
        return Err(refuse(401, "not_a_peer", "Only a server in this cluster may ask that."));
    }
    let asker = text_header(&ask.head.headers, "x-nook-peer").unwrap_or("");
    let after = ask.count("after");
    let wait = ask.count("wait").min(25) as u64;
    match what {
        "lines" => ask.ok(&lines_for(asker, after, ask.count("limit"), wait).await?),
        "rooms" => ask.ok(&rooms_for(after).await?),
        "people" => ask.ok(&people_for(after).await?),
        "files" => ask.ok(&files_for(after).await?),
        "live" => ask.ok(&live::news(after, &ask.param("boot").unwrap_or_default(), wait, sockets::local_states).await),
        _ => Err(nothing_there()),
    }
}

async fn route(mut ask: Ask<'_>) -> Result<Answer, Fail> {
    let method = ask.head.method.clone();
    if method == Method::OPTIONS {
        return Ok(reply_text(204, ask.origin, ""));
    }
    let path = ask.url.path().to_string();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if ask.origin.is_some() && !CONFIG.origin_allowed(ask.origin) && path != "/api/v1/health" {
        return Err(refuse(403, "origin", "This server does not answer that page."));
    }

    // Other servers post to a webhook, and they send no Origin.
    if let ["api", "webhooks", rest @ ..] = &parts[..] {
        let wait = ask.param("wait").is_some_and(|w| w == "1" || w.eq_ignore_ascii_case("true"));
        return webhooks::handle(&method, &ask.head.headers, ask.origin, ask.body, rest, wait).await;
    }
    let ["api", "v1", rest @ ..] = &parts[..] else { return Err(nothing_there()) };

    match (rest, &method) {
        (["health", ..], &Method::GET) => ask.ok(&health()),
        (["openapi.json", ..], &Method::GET) => Ok(reply_text(200, ask.origin, OPENAPI)),
        (["ice", ..], &Method::GET) => {
            ask.limited()?;
            ask.ok(&ice_servers())
        }
        (["spaces", room, what @ ("events" | "files"), id @ ..], _) => {
            if !is_id(room) {
                return Err(refuse(400, "bad_room", "That is not a space id."));
            }
            match (*what, id, &method) {
                ("events", _, &Method::GET) => read_events(&ask, room).await,
                ("events", _, &Method::POST) => write_events(&mut ask, room).await,
                ("files", [], &Method::POST) => write_file(&mut ask, room).await,
                ("files", [id, ..], &Method::GET) if !is_hash(id) => Err(refuse(400, "bad_file", "That is not a file id.")),
                ("files", [id, ..], &Method::GET) => send(&ask.head.headers, ask.origin, room, id).await,
                _ => Err(nothing_there()),
            }
        }
        (["links", id, rest @ ..], _) => link(&mut ask, id, rest).await,
        (["vaults", id], _) => vault(&mut ask, id).await,
        (["people", id], _) => {
            if !is_hash(id) {
                return Err(refuse(400, "bad_person", "That is not a person id."));
            }
            match method {
                Method::GET => {
                    let person = store::person(id).await?;
                    ask.ok(&json!({ "blob": person.blob, "updated": person.updated }))
                }
                Method::PUT | Method::POST => write_person(&mut ask, id).await,
                _ => Err(nothing_there()),
            }
        }
        (["preview", "image", ..], &Method::GET) => preview_image(&ask).await,
        (["preview", ..], &Method::GET) => link_card(&ask).await,
        (["push"], &Method::GET) => ask.ok(&push::key().await?),
        (["push"], &Method::POST) => {
            ask.limited()?;
            let body = ask.json(16 * 1024).await?;
            ask.ok(&push::push(body).await?)
        }
        (["gifs", ..], &Method::GET) => gif_search(&ask).await,
        (["cluster", what, ..], &Method::GET) => cluster(&ask, what).await,
        _ => Err(nothing_there()),
    }
}

/// Reads what is left of a body and lets it go. An answer can be ready before all of the question
/// has come (a file there is no room for), and a browser that is cut off while it still sends
/// never sees the answer: it sees a connection that broke.
async fn drain(mut body: Incoming) {
    let reading = async { while let Ok(Some(Ok(_))) = timeout(Duration::from_secs(30), body.frame()).await {} };
    let _ = timeout(Duration::from_secs(5 * 60), reading).await;
}

pub async fn handle(req: Request<Incoming>, peer: IpAddr) -> Answer {
    if sockets::wants(&req) {
        return sockets::upgrade(req, peer);
    }
    let (head, mut body) = req.into_parts();
    let origin = text_header(&head.headers, "origin");
    let base = Url::parse("http://localhost").expect("an address");
    let asked = head.uri.path_and_query().map_or("/", |p| p.as_str());
    let Ok(url) = base.join(asked) else { return fail(origin, nothing_there()) };
    let answer = route(Ask { url, head: &head, peer, origin, body: &mut body }).await.unwrap_or_else(|err| fail(origin, err));
    if !body.is_end_stream() {
        tokio::spawn(drain(body));
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::stringify;

    #[test]
    fn the_description_is_of_this_version() {
        let openapi: Value = serde_json::from_str(OPENAPI).unwrap();
        assert_eq!(openapi["info"]["version"], VERSION);
        assert!(stringify(&openapi["paths"]).contains("/api/v1/health"));
    }
}
