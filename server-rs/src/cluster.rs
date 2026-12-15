//! Servers that keep the same spaces. Each follows the others: their lines, their records, their
//! files, and who is on them now. A Rust server and a Node one can follow each other.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use hyper::header::{self, HeaderMap};
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::time::sleep;
use tokio_postgres::types::Type;

use crate::config::CONFIG;
use crate::db::db;
use crate::files::pull_files;
use crate::http::{header as text_header, Fail};
use crate::live::Event;
use crate::sockets::{from_peer as live_from_peer, peer_gone};
use crate::store::{append, fits, is_line, kept, take_claim, take_person, MAX_PERSON};
use crate::util::{from_hex, hex, is_hash, is_id, now_ms, same};

const PULL_LINES: i64 = 500;
const WAIT_S: u64 = 20;
const SIDE: Duration = Duration::from_secs(2);
/// A record's time from a peer: no further ahead of this clock than this, so it cannot freeze the record.
const PERSON_LEAD_MS: i64 = 5 * 60 * 1000;

#[derive(Default, Clone, Copy)]
struct PeerState {
    up: bool,
    seen: Option<i64>,
}

static PEERS: LazyLock<Mutex<IndexMap<&'static str, PeerState>>> =
    LazyLock::new(|| Mutex::new(CONFIG.peers.iter().map(|p| (p.as_str(), PeerState::default())).collect()));

pub fn peer_health() -> Vec<Value> {
    PEERS.lock().iter().map(|(peer, s)| json!({ "url": peer, "up": s.up, "seen": s.seen })).collect()
}

pub fn cluster_urls() -> Vec<&'static str> {
    std::iter::once(&CONFIG.public_url).chain(&CONFIG.peers).map(String::as_str).filter(|u| !u.is_empty()).collect()
}

/// Whether a server of this cluster is asking: it holds the cluster's secret.
pub fn from_peer(headers: &HeaderMap) -> bool {
    if !CONFIG.clustered {
        return false;
    }
    let given = text_header(headers, "authorization").unwrap_or("");
    let given = match given.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("bearer ") => given[7..].trim_start(),
        _ => given,
    };
    same(given.as_bytes(), CONFIG.cluster_secret.as_bytes())
}

static CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10)).build().expect("the HTTP client starts"));

/// A question for a peer, with what shows this server is one too.
pub fn ask(peer: &str, path: &str, within: Duration) -> reqwest::RequestBuilder {
    CLIENT
        .get(format!("{peer}{path}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", CONFIG.cluster_secret))
        .header("x-nook-peer", &CONFIG.public_url)
        .timeout(within)
}

async fn page<T: for<'a> Deserialize<'a>>(peer: &str, path: &str, within: Duration) -> Result<T, Fail> {
    Ok(ask(peer, path, within).send().await?.error_for_status()?.json().await?)
}

#[derive(Serialize, Deserialize)]
pub struct Line {
    seq: i64,
    room: String,
    body: String,
    token_hash: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct LinePage {
    lines: Vec<Line>,
    at: i64,
    more: bool,
}

async fn read_lines(asker: &str, after: i64, limit: i64) -> Result<(Vec<Line>, i64), Fail> {
    let client = db().await?;
    // The top is read first, so every line at or below it is visible to the read after.
    let top: i64 = client.query_typed("select coalesce(max(seq), 0) as at from lines", &[]).await?[0].get(0);
    // Each line carries its space's claim, so a follower never holds a space without its token.
    let rows = client
        .query_typed(
            "select l.seq, l.room, l.body, r.token_hash
             from lines l join rooms r on r.room = l.room
             where l.seq > $1 and l.origin <> $2 order by l.seq limit $3",
            &[(&after, Type::INT8), (&asker, Type::TEXT), (&limit, Type::INT8)],
        )
        .await?;
    let line = |r: &tokio_postgres::Row| Line {
        seq: r.get(0),
        room: r.get(1),
        body: r.get(2),
        token_hash: r.get::<_, Option<&[u8]>>(3).map(hex),
    };
    Ok((rows.iter().map(line).collect(), top))
}

/// The lines after a place that did not come from whoever asks, waiting up to `wait` seconds for one.
pub async fn lines_for(asker: &str, after: i64, limit: i64, wait: u64) -> Result<LinePage, Fail> {
    let take = if limit == 0 { PULL_LINES } else { limit }.clamp(1, PULL_LINES);
    let mut news = kept();
    let (mut lines, mut top) = read_lines(asker, after, take + 1).await?;
    if lines.is_empty() && wait > 0 && top <= after {
        crate::wait_for(news.changed(), Duration::from_secs(wait.min(25))).await;
        (lines, top) = read_lines(asker, after, take + 1).await?;
    }
    let more = lines.len() as i64 > take;
    lines.truncate(take as usize);
    let last = lines.last().map_or(after, |l| l.seq);
    Ok(LinePage { at: if more { last } else { last.max(top).max(after) }, lines, more })
}

#[derive(Serialize, Deserialize)]
pub struct Claim {
    room: String,
    token_hash: String,
    change: i64,
}

#[derive(Serialize, Deserialize)]
pub struct RoomPage {
    rooms: Vec<Claim>,
    at: i64,
}

pub async fn rooms_for(after: i64) -> Result<RoomPage, Fail> {
    let rows = db()
        .await?
        .query_typed(
            "select room, token_hash, change from rooms
             where change > $1 and token_hash is not null order by change limit 2000",
            &[(&after, Type::INT8)],
        )
        .await?;
    let rooms: Vec<Claim> = rows.iter().map(|r| Claim { room: r.get(0), token_hash: hex(r.get(1)), change: r.get(2) }).collect();
    Ok(RoomPage { at: rooms.last().map_or(after, |r| r.change), rooms })
}

#[derive(Serialize, Deserialize)]
pub struct Record {
    id: String,
    token_hash: String,
    blob: Option<String>,
    updated: i64,
    change: i64,
}

#[derive(Serialize, Deserialize)]
pub struct PeoplePage {
    people: Vec<Record>,
    at: i64,
}

pub async fn people_for(after: i64) -> Result<PeoplePage, Fail> {
    let rows = db()
        .await?
        .query_typed(
            "select id, token_hash, blob, updated, change from people where change > $1 order by change limit 500",
            &[(&after, Type::INT8)],
        )
        .await?;
    let person = |r: &tokio_postgres::Row| Record { id: r.get(0), token_hash: hex(r.get(1)), blob: r.get(2), updated: r.get(3), change: r.get(4) };
    let people: Vec<Record> = rows.iter().map(person).collect();
    Ok(PeoplePage { at: people.last().map_or(after, |p| p.change), people })
}

/// How far this server has followed a peer, in each of the things it follows.
#[derive(Clone, Copy)]
enum Cursor {
    Lines,
    Rooms,
    People,
    Files,
}

impl Cursor {
    fn column(self) -> &'static str {
        match self {
            Cursor::Lines => "lines_after",
            Cursor::Rooms => "rooms_after",
            Cursor::People => "people_after",
            Cursor::Files => "files_after",
        }
    }

    async fn read(self, peer: &str) -> Result<i64, Fail> {
        let client = db().await?;
        client.query_typed("insert into peers (peer) values ($1) on conflict do nothing", &[(&peer, Type::TEXT)]).await?;
        let sql = format!("select {} from peers where peer = $1", self.column());
        Ok(client.query_typed(&sql, &[(&peer, Type::TEXT)]).await?[0].get(0))
    }

    async fn keep(self, peer: &str, value: i64) -> Result<(), Fail> {
        let sql = format!("update peers set {} = $2, seen = now() where peer = $1", self.column());
        db().await?.query_typed(&sql, &[(&peer, Type::TEXT), (&value, Type::INT8)]).await?;
        Ok(())
    }
}

fn token_hash(text: &str) -> Option<Vec<u8>> {
    is_hash(text).then(|| from_hex(text)).flatten()
}

async fn pull_rooms(peer: &str) -> Result<(), Fail> {
    let mut after = Cursor::Rooms.read(peer).await?;
    loop {
        let page: RoomPage = page(peer, &format!("/api/v1/cluster/rooms?after={after}"), Duration::from_secs(15)).await?;
        for claim in &page.rooms {
            if let Some(hash) = token_hash(&claim.token_hash).filter(|_| is_id(&claim.room)) {
                take_claim(&claim.room, &hash).await?;
            }
        }
        if page.at == after {
            return Ok(());
        }
        after = page.at;
        Cursor::Rooms.keep(peer, after).await?;
    }
}

async fn pull_people(peer: &str) -> Result<(), Fail> {
    let mut after = Cursor::People.read(peer).await?;
    loop {
        let page: PeoplePage = page(peer, &format!("/api/v1/cluster/people?after={after}"), Duration::from_secs(15)).await?;
        for record in &page.people {
            let (Some(hash), Some(blob)) = (token_hash(&record.token_hash), &record.blob) else { continue };
            // A time far ahead would win over every real write after it, for good.
            if is_hash(&record.id) && fits(blob, MAX_PERSON) && record.updated <= now_ms() + PERSON_LEAD_MS {
                take_person(&record.id, &hash, blob, record.updated).await?;
            }
        }
        if page.at == after {
            return Ok(());
        }
        after = page.at;
        Cursor::People.keep(peer, after).await?;
    }
}

async fn pull_lines(peer: &'static str) -> Result<(), Fail> {
    let after = Cursor::Lines.read(peer).await?;
    let path = format!("/api/v1/cluster/lines?after={after}&limit={PULL_LINES}&wait={WAIT_S}");
    let page: LinePage = page(peer, &path, Duration::from_secs(WAIT_S + 15)).await?;
    let mut by_room: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut claims: HashMap<String, Vec<u8>> = HashMap::new();
    for line in page.lines {
        if !is_id(&line.room) || !is_line(&line.body) {
            continue;
        }
        match line.token_hash.filter(|t| !t.is_empty()) {
            Some(text) => match token_hash(&text) {
                Some(hash) => claims.insert(line.room.clone(), hash),
                None => continue,
            },
            None => None,
        };
        by_room.entry(line.room).or_default().push(line.body);
    }
    // Claims first: a space is never here without the token that owns it.
    for (room, hash) in &claims {
        take_claim(room, hash).await?;
    }
    for (room, bodies) in by_room {
        append(&room, bodies, peer).await?;
    }
    if page.at != after {
        Cursor::Lines.keep(peer, page.at).await?;
    }
    Ok(())
}

async fn follow_lines(peer: &'static str) {
    let set = |state: PeerState| PEERS.lock().insert(peer, state).unwrap_or_default();
    let mut wait = 1;
    loop {
        match pull_lines(peer).await {
            Ok(()) => {
                if !set(PeerState { up: true, seen: Some(now_ms()) }).up {
                    println!("[nook] cluster: {peer} is up");
                }
                wait = 1;
            }
            Err(err) => {
                let seen = PEERS.lock().get(peer).and_then(|s| s.seen);
                if set(PeerState { up: false, seen }).up {
                    println!("[nook] cluster: {peer} is down ({})", err.text());
                }
                sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(30);
            }
        }
    }
}

async fn follow_side(peer: &'static str) {
    loop {
        // What goes wrong here is tried again: follow_lines tells whether the peer is up.
        let _ = async {
            pull_rooms(peer).await?;
            pull_people(peer).await?;
            // After the rooms, so a file never arrives for a space this server has not heard of.
            let after = Cursor::Files.read(peer).await?;
            pull_files(peer, after, |at| Cursor::Files.keep(peer, at)).await
        }
        .await;
        sleep(SIDE).await;
    }
}

#[derive(Deserialize)]
struct LivePage {
    boot: String,
    at: i64,
    #[serde(default)]
    reset: bool,
    #[serde(default)]
    events: Vec<Event>,
}

async fn follow_live(peer: &'static str) {
    let (mut after, mut boot, mut wait, mut connected) = (0, String::new(), 1, false);
    loop {
        let path = format!("/api/v1/cluster/live?after={after}&boot={boot}&wait={WAIT_S}");
        match page::<LivePage>(peer, &path, Duration::from_secs(WAIT_S + 15)).await {
            Ok(page) => {
                // A reset is a snapshot that replaces everything held from that peer.
                if page.reset {
                    peer_gone(peer);
                }
                for event in &page.events {
                    live_from_peer(peer, event);
                }
                (after, boot, wait, connected) = (page.at, page.boot, 1, true);
            }
            Err(_) => {
                if connected {
                    peer_gone(peer);
                }
                (after, boot, connected) = (0, String::new(), false);
                sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(15);
            }
        }
    }
}

pub fn start() {
    if !CONFIG.clustered {
        if !CONFIG.peers.is_empty() {
            println!("[nook] cluster: NOOK_CLUSTER_SECRET must be at least 16 characters; not syncing");
        }
        return;
    }
    if CONFIG.public_url.is_empty() {
        println!("[nook] cluster: set NOOK_PUBLIC_URL so the others know which server is asking");
    }
    println!("[nook] cluster: following {}", CONFIG.peers.join(", "));
    for peer in &CONFIG.peers {
        // Not past the end of this server: the next one follows from where this one was.
        tokio::spawn(async move {
            tokio::select! {
                _ = async { tokio::join!(follow_lines(peer), follow_side(peer), follow_live(peer)) } => {}
                _ = crate::STOPPING.cancelled() => {}
            }
        });
    }
}
