//! The WebSockets: one a device, each in as many spaces as that device has open.
//!
//! Everything about who is where lives in one [`Hub`] behind one lock, which is never held while
//! anything waits. Each socket has three tasks: one reads frames and answers pings, one handles
//! its messages in order, and one writes what is queued for it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::IoSlice;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use indexmap::{IndexMap, IndexSet};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Notify, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::config::CONFIG;
use crate::http::{address_of, full, header as text_header, Answer, Bucket, Fail};
use crate::js;
use crate::live::{self, Event};
use crate::store::{append, fits, is_line, may_write, newest, since, PAGE_LINES};
use crate::util::{b64, is_id, random, sha1};

const WS_MAGIC: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_FRAME: usize = 1024 * 1024;
const MAX_SIGNAL: usize = 512 * 1024;
const MAX_ROOMS_PER_SOCKET: usize = 500;
/// A peer that dies silently is dropped within two pings.
const PING: Duration = Duration::from_secs(10);
/// What may wait to go out on one socket. A page that does not read would otherwise have the
/// server hold everything sent to its room, for as long as it answers pings. Past this it is
/// closed, and it comes back from where it was, as after any drop.
const MAX_QUEUED: usize = 16 * 1024 * 1024;
/// What one socket may have sent that is not handled yet. Past this it is not read from.
const MAX_INBOUND: usize = 16 * 1024 * 1024;
/// A page of history waits for the one before it to go out, past this.
const DRAIN_AT: usize = 1024 * 1024;
/// What a frame costs here beyond its own bytes, counted against both limits: empty ones are not free.
const ITEM_COST: usize = 128;
/// A socket with bytes waiting that has taken none of them in this long is dropped.
const STUCK: Duration = Duration::from_secs(60);
/// Signals a socket may send: bytes a second, and the most at once. Far over what a call needs.
const SIGNAL_BYTES_PER_S: f64 = 2.0 * 1024.0 * 1024.0;
const SIGNAL_BURST: f64 = 8.0 * 1024.0 * 1024.0;
/// How long a socket that is being closed has to take its last words.
const GOODBYE: Duration = Duration::from_secs(2);

type Room = Arc<str>;

/// The end of a socket that others write to.
struct Sock {
    id: u64,
    single: bool,
    out: mpsc::UnboundedSender<Bytes>,
    /// Bytes waiting to go out, and bytes gone out so far.
    queued: AtomicUsize,
    flushed: AtomicU64,
    moved: Notify,
    /// Set when the socket is finished with: at once, or once what is queued has gone out.
    dead: CancellationToken,
    closing: CancellationToken,
}

impl Sock {
    fn gone(&self) -> bool {
        self.dead.is_cancelled() || self.closing.is_cancelled()
    }

    fn write(&self, frame: Bytes) {
        if self.gone() {
            return;
        }
        self.queued.fetch_add(frame.len() + ITEM_COST, Ordering::Relaxed);
        let _ = self.out.send(frame);
    }

    /// As `write`, but a socket that does not read what it has is dropped instead.
    fn answer(&self, frame: Bytes) {
        if self.queued.load(Ordering::Relaxed) > MAX_QUEUED {
            self.dead.cancel();
        } else {
            self.write(frame);
        }
    }

    /// Waits until what is queued has mostly gone out, or the socket has.
    async fn drained(&self) {
        loop {
            let moved = self.moved.notified();
            tokio::pin!(moved);
            moved.as_mut().enable();
            if self.gone() || self.queued.load(Ordering::Relaxed) < DRAIN_AT {
                return;
            }
            tokio::select! {
                _ = moved => {}
                _ = self.dead.cancelled() => return,
                _ = self.closing.cancelled() => return,
            }
        }
    }
}

struct State {
    id: String,
    d: Arc<str>,
    at: Instant,
}

/// One socket in one space.
struct Member {
    sock: Arc<Sock>,
    state: Option<State>,
    /// While it is sent the history, what happens meanwhile is held, to come after.
    streaming: bool,
    held: Vec<Bytes>,
    held_bytes: usize,
}

/// Somebody on another server of the cluster.
struct Session {
    d: Arc<str>,
    at: Instant,
}

/// One open socket, for this server's own use.
struct Open {
    sock: Arc<Sock>,
    rooms: HashSet<Room>,
    left: IndexSet<Room>,
    signals: Bucket,
    alive: bool,
    ping: Option<[u8; 8]>,
    flushed: u64,
    flushed_at: Instant,
}

#[derive(Default)]
struct Hub {
    rooms: HashMap<Room, IndexMap<u64, Member>>,
    open: HashMap<u64, Open>,
    /// By space, then by peer and session.
    remote: HashMap<Room, IndexMap<(String, String), Session>>,
    /// Open sockets from each address.
    addresses: HashMap<String, usize>,
}

static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(Default::default);
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

fn is_session(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Every page says it is here once a minute. A session not heard from for a while has gone,
/// whatever its socket says: it is taken off the list, and the others are told it left.
fn is_fresh(at: Instant) -> bool {
    at.elapsed() < Duration::from_millis(CONFIG.state_stale_ms)
}

fn frame(opcode: u8, payload: &[u8]) -> Bytes {
    let len = payload.len();
    let mut out = BytesMut::with_capacity(len + 10);
    out.put_u8(0x80 | opcode);
    match len {
        0..126 => out.put_u8(len as u8),
        126..65_536 => {
            out.put_u8(126);
            out.put_u16(len as u16);
        }
        _ => {
            out.put_u8(127);
            out.put_u64(len as u64);
        }
    }
    out.put_slice(payload);
    out.freeze()
}

/// A message as a socket of one space gets it (`single`), or with its space named.
fn message(json: &str, room: &str, single: bool) -> Bytes {
    if single {
        return frame(1, json.as_bytes());
    }
    debug_assert!(json.ends_with('}') && is_id(room));
    frame(1, format!("{},\"room\":\"{room}\"}}", &json[..json.len() - 1]).as_bytes())
}

/// A message for many sockets, written out once for each of its two forms.
struct Frames<'a> {
    json: &'a str,
    room: &'a str,
    made: [Option<Bytes>; 2],
}

impl<'a> Frames<'a> {
    fn new(room: &'a str, json: &'a str) -> Self {
        Frames { json, room, made: [None, None] }
    }

    fn get(&mut self, single: bool) -> Bytes {
        self.made[single as usize].get_or_insert_with(|| message(self.json, self.room, single)).clone()
    }
}

fn signal(d: &str) -> String {
    json!({ "t": "sig", "d": d }).to_string()
}

impl Member {
    fn send(&mut self, frame: Bytes, live: bool) {
        if self.sock.gone() {
            return;
        }
        if live && self.streaming {
            self.held_bytes += frame.len() + ITEM_COST;
            self.held.push(frame);
            if self.held_bytes > MAX_QUEUED {
                self.sock.dead.cancel();
            }
        } else {
            self.sock.answer(frame);
        }
    }
}

impl Hub {
    fn to_room(&mut self, room: &str, json: &str, except: Option<u64>) {
        let Some(members) = self.rooms.get_mut(room) else { return };
        let mut frames = Frames::new(room, json);
        for (id, member) in members {
            if Some(*id) != except {
                let frame = frames.get(member.sock.single);
                member.send(frame, true);
            }
        }
    }

    /// Whether a socket here still holds this session.
    fn holds_here(&self, room: &str, id: &str) -> bool {
        self.rooms.get(room).is_some_and(|m| m.values().any(|m| m.state.as_ref().is_some_and(|s| s.id == id)))
    }

    /// Whether a socket here, or a peer, still holds this session.
    fn holds(&self, room: &str, id: &str) -> bool {
        self.holds_here(room, id) || self.remote.get(room).is_some_and(|s| s.keys().any(|(_, held)| held == id))
    }

    /// Every live session in the room, here and on the peers: the truth about who is here.
    fn here_now(&self, room: &str) -> String {
        let here = self.rooms.get(room).into_iter().flat_map(|m| m.values());
        let here = here.filter_map(|m| m.state.as_ref()).filter(|s| is_fresh(s.at)).map(|s| s.id.as_str());
        let there = self.remote.get(room).into_iter().flatten();
        let there = there.filter(|(_, s)| is_fresh(s.at)).map(|((_, id), _)| id.as_str());
        let ids: IndexSet<&str> = here.chain(there).collect();
        // How long this server has been up: just after a start, the others are still coming back.
        json!({ "t": "here", "ids": ids.into_iter().collect::<Vec<_>>(), "up": STARTED.elapsed().as_millis() as u64 }).to_string()
    }

    fn left(&mut self, room: &str, id: &str) {
        self.to_room(room, &json!({ "t": "left", "id": id }).to_string(), None);
    }

    /// A session has no socket here any more. It has left unless another socket here still holds it.
    fn session_gone(&mut self, room: &str, id: &str) {
        if self.holds_here(room, id) {
            return;
        }
        if !self.holds(room, id) {
            self.left(room, id);
        }
        live::emit(room, "left", Some(id), None);
    }

    fn join(&mut self, sock: &Arc<Sock>, room: &Room) -> bool {
        // A socket that has gone must never come back as a member: nothing would ever take it away.
        let Some(open) = self.open.get_mut(&sock.id).filter(|_| !sock.gone()) else { return false };
        if open.rooms.contains(room) {
            return true;
        }
        let here = self.rooms.get(room).map_or(0, IndexMap::len);
        if here >= CONFIG.max_room_sockets || open.rooms.len() >= MAX_ROOMS_PER_SOCKET {
            return false;
        }
        open.rooms.insert(room.clone());
        let member = Member { sock: sock.clone(), state: None, streaming: false, held: Vec::new(), held_bytes: 0 };
        self.rooms.entry(room.clone()).or_default().insert(sock.id, member);
        true
    }

    fn part(&mut self, sock: u64, room: &str) {
        if let Some(open) = self.open.get_mut(&sock) {
            open.rooms.remove(room);
        }
        let Some(members) = self.rooms.get_mut(room) else { return };
        let member = members.shift_remove(&sock);
        if members.is_empty() {
            self.rooms.remove(room);
        }
        if let Some(state) = member.and_then(|m| m.state) {
            self.session_gone(room, &state.id);
        }
    }

    fn away(&mut self, sock: u64, address: &str) {
        let Some(open) = self.open.remove(&sock) else { return };
        if let Some(count) = self.addresses.get_mut(address) {
            *count -= 1;
            if *count == 0 {
                self.addresses.remove(address);
            }
        }
        for room in &open.rooms {
            self.part(sock, room);
        }
    }

    fn deliver(&mut self, sock: u64, room: &str, json: &str, live: bool) {
        if let Some(member) = self.rooms.get_mut(room).and_then(|m| m.get_mut(&sock)) {
            let frame = message(json, room, member.sock.single);
            member.send(frame, live);
        }
    }

    /// Takes off every session that has not said it is here for a while, here and from the peers.
    fn drop_stale(&mut self) {
        let mut stale: Vec<(Room, String)> = Vec::new();
        for (room, members) in &mut self.rooms {
            for member in members.values_mut() {
                if let Some(state) = member.state.take_if(|s| !is_fresh(s.at)) {
                    stale.push((room.clone(), state.id));
                }
            }
        }
        for (room, id) in stale {
            self.session_gone(&room, &id);
        }
        self.drop_remote(|_, session| !is_fresh(session.at));
    }

    /// Takes off the peers' sessions that `lost` picks. One that is held elsewhere has not left.
    fn drop_remote(&mut self, lost: impl Fn(&str, &Session) -> bool) {
        let mut gone: Vec<(Room, String)> = Vec::new();
        self.remote.retain(|room, sessions| {
            sessions.retain(|(peer, id), session| {
                let keep = !lost(peer, session);
                if !keep {
                    gone.push((room.clone(), id.clone()));
                }
                keep
            });
            !sessions.is_empty()
        });
        for (room, id) in gone {
            if !self.holds(&room, &id) {
                self.left(&room, &id);
            }
        }
    }

    fn ping_all(&mut self) {
        for open in self.open.values_mut() {
            let sock = &open.sock;
            if sock.gone() {
                continue;
            }
            let flushed = sock.flushed.load(Ordering::Relaxed);
            let moving = flushed > open.flushed && sock.queued.load(Ordering::Relaxed) > DRAIN_AT;
            if !open.alive && !moving {
                sock.dead.cancel();
                continue;
            }
            // Bytes waiting, and none of them taken for a while: a page that stopped reading.
            if sock.queued.load(Ordering::Relaxed) == 0 || flushed > open.flushed {
                open.flushed = flushed;
                open.flushed_at = Instant::now();
            } else if open.flushed_at.elapsed() > STUCK {
                sock.dead.cancel();
                continue;
            }
            if !open.alive {
                // A long history on a slow link: the last ping is still behind it.
                continue;
            }
            open.alive = false;
            let ping = random::<8>();
            open.ping = Some(ping);
            sock.write(frame(9, &ping));
        }
    }
}

pub fn local_states() -> Vec<Event> {
    let hub = HUB.lock();
    let mut out = Vec::new();
    for (room, members) in &hub.rooms {
        for state in members.values().filter_map(|m| m.state.as_ref()).filter(|s| is_fresh(s.at)) {
            out.push(Event { n: None, room: room.to_string(), kind: "state".into(), id: Some(state.id.clone()), d: Some(state.d.to_string()) });
        }
    }
    out
}

/// What another server of the cluster says happened there.
pub fn from_peer(peer: &str, event: &Event) {
    if !is_id(&event.room) {
        return;
    }
    let room = event.room.as_str();
    let mut hub = HUB.lock();
    if let ("sig", Some(d)) = (event.kind.as_str(), &event.d) {
        hub.to_room(room, &signal(d), None);
        return;
    }
    let Some(id) = event.id.as_deref().filter(|id| is_session(id)) else { return };
    let key = (peer.to_string(), id.to_string());
    match (event.kind.as_str(), &event.d) {
        ("state", Some(d)) => {
            let session = Session { d: d.as_str().into(), at: Instant::now() };
            hub.remote.entry(room.into()).or_default().insert(key, session);
            hub.to_room(room, &signal(d), None);
        }
        ("left", _) => {
            let Some(sessions) = hub.remote.get_mut(room) else { return };
            let had = sessions.shift_remove(&key).is_some();
            if sessions.is_empty() {
                hub.remote.remove(room);
            }
            // A session that moved here from that peer has not left.
            if had && !hub.holds(room, id) {
                hub.left(room, id);
            }
        }
        _ => {}
    }
}

pub fn peer_gone(peer: &str) {
    HUB.lock().drop_remote(|held, _| held == peer);
}

/// New lines were kept in a space: everybody in it gets them. So does whoever wrote them: the next
/// line's number covers theirs, and their device would never ask for it again.
pub fn told(room: &str, last: i64, lines: &[&str]) {
    if !HUB.lock().rooms.contains_key(room) {
        return;
    }
    let json = json!({ "t": "ev", "at": last, "lines": lines }).to_string();
    HUB.lock().to_room(room, &json, None);
}

/// Ends the holding back of a member's frames and lets them go. If the history did not all go out,
/// the socket ends with it: what was held would cover lines that never went.
struct Streaming<'a> {
    sock: &'a Sock,
    room: &'a Room,
    whole: bool,
}

impl<'a> Streaming<'a> {
    fn start(sock: &'a Sock, room: &'a Room) -> Self {
        if let Some(member) = HUB.lock().rooms.get_mut(room).and_then(|m| m.get_mut(&sock.id)) {
            member.streaming = true;
        }
        Streaming { sock, room, whole: false }
    }
}

impl Drop for Streaming<'_> {
    fn drop(&mut self) {
        if !self.whole {
            self.sock.dead.cancel();
        }
        let mut hub = HUB.lock();
        let Some(member) = hub.rooms.get_mut(self.room).and_then(|m| m.get_mut(&self.sock.id)) else { return };
        member.streaming = false;
        member.held_bytes = 0;
        for frame in std::mem::take(&mut member.held) {
            member.sock.write(frame);
        }
    }
}

/// Sends a socket the history of a space from a place, a page at a time, then who is here.
async fn stream(sock: &Arc<Sock>, room: &Room, from: i64, live: bool) -> Result<(), Fail> {
    let mut streaming = Streaming::start(sock, room);
    let mut cursor = from;
    loop {
        // The next page is read only once the last one is mostly out: a page that does not read
        // keeps one page here, not the whole room.
        sock.drained().await;
        if sock.gone() {
            return Ok(());
        }
        let page = since(room, cursor, PAGE_LINES, PAGE_LINES).await?;
        if !page.lines.is_empty() || !page.more {
            let json = json!({ "t": "page", "at": page.at, "lines": page.lines, "more": page.more }).to_string();
            HUB.lock().deliver(sock.id, room, &json, false);
        }
        cursor = page.at;
        if !page.more {
            break;
        }
    }
    if !live {
        streaming.whole = true;
        return Ok(());
    }
    {
        let mut hub = HUB.lock();
        let here = hub.rooms.get(room).into_iter().flatten().filter(|(id, _)| **id != sock.id);
        let here = here.filter_map(|(_, m)| m.state.as_ref()).filter(|s| is_fresh(s.at)).map(|s| s.d.clone());
        let there = hub.remote.get(room).into_iter().flat_map(|s| s.values()).filter(|s| is_fresh(s.at)).map(|s| s.d.clone());
        let states: Vec<Arc<str>> = here.chain(there).collect();
        for d in states {
            hub.deliver(sock.id, room, &signal(&d), false);
        }
        let who = hub.here_now(room);
        hub.deliver(sock.id, room, &who, false);
    }
    let top = newest(room).await?;
    // `top` lets a device that kept lines see that this server holds fewer: it was started over.
    // `at` is what was sent, not `top`: a line newer than that is held here, and goes out next.
    HUB.lock().deliver(sock.id, room, &json!({ "t": "live", "at": cursor, "top": top }).to_string(), false);
    streaming.whole = true;
    Ok(())
}

async fn on_message(sock: &Arc<Sock>, single: Option<&Room>, payload: &[u8]) -> Result<(), Fail> {
    if sock.gone() {
        return Ok(());
    }
    let Some(said) = js::parse(payload) else { return Ok(()) };
    let text = |name: &str| said.get(name).and_then(Value::as_str);
    let room: Room = match single {
        Some(room) => room.clone(),
        None => match text("room").filter(|r| is_id(r)) {
            Some(room) => room.into(),
            None => return Ok(()),
        },
    };
    let kind = text("t").unwrap_or("");

    {
        let mut hub = HUB.lock();
        let Some(open) = hub.open.get_mut(&sock.id) else { return Ok(()) };
        if kind == "leave" {
            // Only the newest rooms left are kept: a socket can leave rooms it never joined.
            if open.left.len() >= MAX_ROOMS_PER_SOCKET {
                open.left.shift_remove_index(0);
            }
            open.left.insert(room.clone());
            if open.rooms.contains(&room) {
                hub.part(sock.id, &room);
            }
            return Ok(());
        }
        // After a leave, only a hello comes back in. A last announce that was on its way would
        // have the session back, on a socket that stays open, and nothing would take it away.
        if kind == "hello" || kind == "get" {
            open.left.shift_remove(&room);
        } else if open.left.contains(&room) {
            return Ok(());
        }
        if !hub.join(sock, &room) {
            let refusal = json!({ "t": "nack", "code": "full", "message": "Too many connections." }).to_string();
            sock.answer(message(&refusal, &room, sock.single));
            return Ok(());
        }
        // What happens from here on is held until the history has gone out: a live line that came
        // first would have the client think it had everything before it.
        if kind == "hello" || kind == "get" {
            if let Some(member) = hub.rooms.get_mut(&room).and_then(|m| m.get_mut(&sock.id)) {
                member.streaming = true;
            }
        }
    }

    match kind {
        "hello" | "get" => {
            let from = js::number_or_zero(said.get("from")).floor().max(0.0) as i64;
            stream(sock, &room, from, kind == "hello").await
        }
        "put" => {
            let id = js::string_of(said.get("id"));
            let id = js::take16(&id, 64);
            if !may_write(&room, text("w")).await? {
                let no = json!({ "t": "nack", "id": id, "code": "wrong_token", "message": "That is not the write token this space was claimed with." });
                HUB.lock().deliver(sock.id, &room, &no.to_string(), true);
                return Ok(());
            }
            let lines = said.get("lines").and_then(Value::as_array).into_iter().flatten();
            let lines = lines.filter_map(Value::as_str).filter(|l| is_line(l)).map(String::from).collect();
            let at = match append(&room, lines, "").await?.last {
                Some(at) => at,
                None => newest(&room).await?,
            };
            HUB.lock().deliver(sock.id, &room, &json!({ "t": "ack", "id": id, "at": at }).to_string(), true);
            Ok(())
        }
        "sig" | "state" => {
            let Some(d) = text("d").filter(|d| fits(d, MAX_SIGNAL)) else { return Ok(()) };
            let session = match kind {
                "state" => match text("id").filter(|id| is_session(id)) {
                    Some(id) => Some(id.to_string()),
                    None => return Ok(()),
                },
                _ => None,
            };
            let json = signal(d);
            let mut hub = HUB.lock();
            let Some(open) = hub.open.get_mut(&sock.id) else { return Ok(()) };
            if !open.signals.take(d.len() as f64, SIGNAL_BURST, SIGNAL_BYTES_PER_S) {
                return Ok(());
            }
            if let Some(id) = &session {
                let Some(member) = hub.rooms.get_mut(&room).and_then(|m| m.get_mut(&sock.id)) else { return Ok(()) };
                let was = member.state.replace(State { id: id.clone(), d: d.into(), at: Instant::now() });
                if let Some(was) = was.filter(|was| was.id != *id) {
                    hub.session_gone(&room, &was.id);
                }
            }
            hub.to_room(&room, &json, Some(sock.id));
            live::emit(&room, kind, session.as_deref(), Some(d));
            Ok(())
        }
        "who" => {
            let mut hub = HUB.lock();
            let who = hub.here_now(&room);
            hub.deliver(sock.id, &room, &who, true);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// What a client's bytes hold next.
#[derive(Debug, PartialEq)]
enum Next {
    /// Nothing whole yet: this many bytes are needed for it.
    Need(usize),
    Frame { opcode: u8, payload: BytesMut },
    /// It broke the rules: close with this code.
    Close(u16),
}

/// Takes the next frame off `buf`. RFC 6455: a client frame is always masked. Fragmented frames
/// are refused.
fn next_frame(buf: &mut BytesMut) -> Next {
    if buf.len() < 2 {
        return Next::Need(2);
    }
    let (first, second) = (buf[0], buf[1]);
    let (head, len) = match second & 0x7f {
        126 if buf.len() < 4 => return Next::Need(4),
        126 => (4, u16::from_be_bytes([buf[2], buf[3]]) as u64),
        127 if buf.len() < 10 => return Next::Need(10),
        127 => (10, u64::from_be_bytes(buf[2..10].try_into().expect("eight bytes"))),
        len => (2, len as u64),
    };
    if len > MAX_FRAME as u64 {
        return Next::Close(1009);
    }
    if second & 0x80 == 0 {
        return Next::Close(1002);
    }
    let whole = head + 4 + len as usize;
    if buf.len() < whole {
        return Next::Need(whole);
    }
    let mut payload = buf.split_to(whole);
    let mask: [u8; 4] = payload[head..head + 4].try_into().expect("four bytes");
    payload.advance(head + 4);
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    let opcode = first & 0x0f;
    if first & 0x80 == 0 || !matches!(opcode, 1 | 8 | 9 | 10) {
        return Next::Close(1003);
    }
    Next::Frame { opcode, payload }
}

type Handed = (BytesMut, OwnedSemaphorePermit);

/// Reads frames until the socket ends. Returns the code to say goodbye with, if it can be said.
async fn read_frames(from: OwnedReadHalf, mut buf: BytesMut, sock: &Arc<Sock>, to: mpsc::UnboundedSender<Handed>) -> Option<u16> {
    let room_for = Arc::new(Semaphore::new(MAX_INBOUND));
    loop {
        let need = loop {
            match next_frame(&mut buf) {
                Next::Need(need) => break need,
                Next::Close(code) => return Some(code),
                Next::Frame { opcode: 8, .. } => return Some(1000),
                Next::Frame { opcode: 9, payload } => {
                    // One that asks and does not read is dropped like any other that does not.
                    if sock.queued.load(Ordering::Relaxed) > MAX_QUEUED {
                        return None;
                    }
                    sock.write(frame(10, &payload));
                }
                Next::Frame { opcode: 10, payload } => {
                    // Only a pong that gives back the ping's own bytes counts (RFC 6455 5.5.3), as a
                    // browser's does: one sent unasked would keep alive a socket that reads nothing.
                    let mut hub = HUB.lock();
                    if let Some(open) = hub.open.get_mut(&sock.id) {
                        if open.ping.take_if(|ping| payload[..] == ping[..]).is_some() {
                            open.alive = true;
                        }
                    }
                }
                Next::Frame { payload, .. } => {
                    let cost = (payload.len() + ITEM_COST) as u32;
                    let permit = tokio::select! {
                        permit = room_for.clone().acquire_many_owned(cost) => permit.ok()?,
                        _ = sock.dead.cancelled() => return None,
                    };
                    to.send((payload, permit)).ok()?;
                }
            }
        };
        if buf.is_empty() {
            // A quiet socket holds no buffer.
            buf = BytesMut::new();
        }
        loop {
            tokio::select! {
                ready = from.readable() => ready.ok()?,
                _ = sock.dead.cancelled() => return None,
            }
            buf.reserve(need.saturating_sub(buf.len()).clamp(4096, 64 * 1024));
            match from.try_read_buf(&mut buf) {
                Ok(0) => return None,
                Ok(_) => break,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(_) => return None,
            }
        }
    }
}

/// Writes what is queued, many frames at a time, until the socket ends.
async fn write_frames(mut to: OwnedWriteHalf, mut from: mpsc::UnboundedReceiver<Bytes>, sock: Arc<Sock>) {
    const AT_ONCE: usize = 32;
    let mut waiting: VecDeque<Bytes> = VecDeque::new();
    loop {
        while waiting.len() < AT_ONCE {
            let Ok(frame) = from.try_recv() else { break };
            waiting.push_back(frame);
        }
        if waiting.is_empty() {
            tokio::select! {
                biased;
                _ = sock.dead.cancelled() => return,
                frame = from.recv() => match frame {
                    Some(frame) => waiting.push_back(frame),
                    None => break,
                },
                _ = sock.closing.cancelled() => break,
            }
            continue;
        }
        let slices: Vec<IoSlice> = waiting.iter().map(|b| IoSlice::new(b)).collect();
        let wrote = tokio::select! {
            biased;
            _ = sock.dead.cancelled() => return,
            wrote = to.write_vectored(&slices) => wrote,
        };
        let Ok(wrote @ 1..) = wrote else {
            sock.dead.cancel();
            return;
        };
        let mut left = wrote;
        let mut done = wrote;
        while let Some(frame) = waiting.front_mut() {
            if left < frame.len() {
                frame.advance(left);
                break;
            }
            left -= frame.len();
            done += ITEM_COST;
            waiting.pop_front();
        }
        sock.flushed.fetch_add(wrote as u64, Ordering::Relaxed);
        if sock.queued.fetch_sub(done, Ordering::Relaxed) - done < DRAIN_AT {
            sock.moved.notify_waiters();
        }
    }
    let _ = to.shutdown().await;
    sock.dead.cancel();
}

/// A socket's place in the hub, and its count against its address, until it is dropped.
struct Counted {
    id: u64,
    address: String,
}

impl Drop for Counted {
    fn drop(&mut self) {
        HUB.lock().away(self.id, &self.address);
    }
}

async fn run(stream: TcpStream, early: Bytes, sock: Arc<Sock>, frames: mpsc::UnboundedReceiver<Bytes>, single: Option<Room>, counted: Counted) {
    let _ = stream.set_nodelay(true);
    let (from, to) = stream.into_split();
    tokio::spawn(write_frames(to, frames, sock.clone()));

    // One message at a time per connection, so a page is never interleaved with an ack.
    let (hand, mut handed) = mpsc::unbounded_channel::<Handed>();
    let handler = sock.clone();
    tokio::spawn(async move {
        while let Some((payload, _permit)) = handed.recv().await {
            if let Err(err) = on_message(&handler, single.as_ref(), &payload).await {
                // The client sends again what got no answer, and asks again for what it missed, only
                // on a new socket. Left open, this one would have it wait for ever.
                eprintln!("[nook] a socket ends: {}", err.text());
                handler.dead.cancel();
                return;
            }
        }
    });

    let code = read_frames(from, BytesMut::from(&early[..]), &sock, hand).await;
    if let Some(code) = code {
        sock.write(frame(8, &code.to_be_bytes()));
        sock.closing.cancel();
        drop(counted);
        let _ = tokio::time::timeout(GOODBYE, sock.dead.cancelled()).await;
    }
    sock.dead.cancel();
}

fn bare(status: StatusCode) -> Answer {
    let mut out = Response::new(full(""));
    *out.status_mut() = status;
    out.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    out
}

/// Whether a request asks to become a WebSocket.
pub fn wants(req: &Request<Incoming>) -> bool {
    text_header(req.headers(), "upgrade").is_some_and(|u| u.to_ascii_lowercase().contains("websocket"))
}

pub fn upgrade(mut req: Request<Incoming>, peer: IpAddr) -> Answer {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let path = req.uri().path();
    let one = path.strip_prefix("/api/v1/spaces/").and_then(|p| p.strip_suffix("/socket")).filter(|r| is_id(r)).map(Room::from);
    let key = text_header(req.headers(), "sec-websocket-key").map(|key| b64(&sha1(format!("{key}{WS_MAGIC}").as_bytes())));
    let Some(accept) = key.filter(|_| one.is_some() || path == "/api/v1/socket") else { return bare(StatusCode::BAD_REQUEST) };
    if !CONFIG.origin_allowed(text_header(req.headers(), "origin")) {
        return bare(StatusCode::FORBIDDEN);
    }

    let address = address_of(peer, req.headers());
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (out, frames) = mpsc::unbounded_channel();
    let sock = Arc::new(Sock {
        id,
        single: one.is_some(),
        out,
        queued: AtomicUsize::new(0),
        flushed: AtomicU64::new(0),
        moved: Notify::new(),
        dead: CancellationToken::new(),
        closing: CancellationToken::new(),
    });
    {
        let mut hub = HUB.lock();
        if hub.addresses.get(&address).copied().unwrap_or(0) >= CONFIG.max_ip_sockets {
            return bare(StatusCode::TOO_MANY_REQUESTS);
        }
        *hub.addresses.entry(address.clone()).or_insert(0) += 1;
        let open = Open {
            sock: sock.clone(),
            rooms: HashSet::new(),
            left: IndexSet::new(),
            signals: Bucket::full(SIGNAL_BURST),
            alive: true,
            ping: None,
            flushed: 0,
            flushed_at: Instant::now(),
        };
        hub.open.insert(id, open);
    }
    let counted = Counted { id, address };
    let upgraded = hyper::upgrade::on(&mut req);
    tokio::spawn(async move {
        let Ok(upgraded) = upgraded.await else { return drop(counted) };
        let Ok(parts) = upgraded.downcast::<TokioIo<TcpStream>>() else { return drop(counted) };
        run(parts.io.into_inner(), parts.read_buf, sock, frames, one, counted).await;
    });

    let mut answer = Response::new(full(""));
    *answer.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = answer.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(accept) = HeaderValue::from_str(&accept) {
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    }
    answer
}

pub fn close_all() {
    for open in HUB.lock().open.values() {
        open.sock.dead.cancel();
    }
}

/// Pings every socket, and takes off whoever has gone quiet, for as long as the server runs.
pub async fn keep_time() {
    LazyLock::force(&STARTED);
    let mut every = tokio::time::interval(PING);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    every.tick().await;
    loop {
        every.tick().await;
        let mut hub = HUB.lock();
        hub.drop_stale();
        hub.ping_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_frame(first: u8, body: &[u8]) -> BytesMut {
        let mut out = BytesMut::from(&frame(first & 0x0f, body)[..]);
        out[0] = first;
        out[1] |= 0x80;
        let head = out.len() - body.len();
        let mask = [1, 2, 3, 4];
        let mut whole = BytesMut::from(&out[..head]);
        whole.extend_from_slice(&mask);
        whole.extend(body.iter().enumerate().map(|(i, b)| b ^ mask[i & 3]));
        whole
    }

    #[test]
    fn frames_come_off_whole_at_any_length() {
        for len in [0, 1, 125, 126, 65_535, 65_536, MAX_FRAME] {
            let body: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let mut buf = client_frame(0x81, &body);
            buf.extend_from_slice(b"rest");
            match next_frame(&mut buf) {
                Next::Frame { opcode: 1, payload } => assert!(payload[..] == body[..], "{len}"),
                other => panic!("{len}: {other:?}"),
            }
            assert_eq!(&buf[..], b"rest");
        }
    }

    #[test]
    fn half_a_frame_waits() {
        let whole = client_frame(0x81, &[7; 300]);
        for cut in 0..whole.len() {
            let mut buf = BytesMut::from(&whole[..cut]);
            assert!(matches!(next_frame(&mut buf), Next::Need(need) if need > cut), "{cut}");
            assert_eq!(buf.len(), cut);
        }
    }

    #[test]
    fn a_frame_that_breaks_the_rules_closes() {
        assert_eq!(next_frame(&mut client_frame(0x01, b"part")), Next::Close(1003));
        assert_eq!(next_frame(&mut client_frame(0x82, b"bytes")), Next::Close(1003));
        assert_eq!(next_frame(&mut BytesMut::from(&frame(1, b"bare")[..])), Next::Close(1002));
        assert_eq!(next_frame(&mut BytesMut::from(&[0x81, 0xff, 0, 0, 0, 1, 0, 0, 0, 0][..])), Next::Close(1009));
    }

    #[test]
    fn a_message_names_its_space_to_a_socket_of_many() {
        let room = "a".repeat(32);
        let body = |single| {
            let frame = message(r#"{"t":"who"}"#, &room, single);
            String::from_utf8_lossy(&frame[2..]).into_owned()
        };
        assert_eq!(body(true), r#"{"t":"who"}"#);
        assert_eq!(body(false), format!(r#"{{"t":"who","room":"{room}"}}"#));
    }
}
