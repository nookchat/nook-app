//! One socket to a server, shared by every space kept there, and a channel on it for each space.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use futures_util::{SinkExt, StreamExt};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::bytes::now_ms;
use crate::cluster::{answered, discover, endpoints};
use crate::envelope::{self, Envelope};
use crate::keys::{tagged, untag, SpaceKeys};
use crate::log::LogEvent;
use crate::room::Room;
use crate::rt;
use crate::server::{server_url, socket_address};
use crate::store::{drop_room, read_mine, read_room, write_mine, write_room};

const HELD_SIGNAL_LIMIT: usize = 120;
const HELD_SIGNAL_TTL_MS: i64 = 20_000;
/// Well under the largest frame the server accepts.
const PUT_BATCH_BYTES: usize = 600_000;
const FAILURES_BEFORE_NEXT_SERVER: u32 = 2;
/// Lines sealed with a key this device does not hold yet, kept to open once it does.
const HELD_LINES_LIMIT: usize = 20_000;
/// A room with more lines than this is not kept on this device: it loads from the server.
const KEEP_LIMIT_BYTES: usize = 60_000_000;
const KEEP_EVERY_MS: u64 = 800;
/// How many of this device's own lines are kept for a start, until the server's copy has them.
const KEEP_MINE: usize = 300;
/// A socket can look open and carry nothing. When the server has said nothing for this long,
/// it is asked who is here, and one that does not answer in time counts as gone.
const QUIET_MS: i64 = 30_000;
const ANSWER_MS: i64 = 10_000;
const LOOK_EVERY_MS: u64 = 10_000;
const DIAL_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Connecting,
    Open,
    Retrying,
    Failed,
}

/// Quick at first, since a server that restarts for an update is back in seconds: every 3 s
/// for the first two minutes or so, then every 15 s, then every 30 s for one that stays down.
pub fn backoff_delay(attempt: u32) -> u64 {
    let ceiling: f64 = if attempt < 40 { 3000.0 } else if attempt < 80 { 15_000.0 } else { 30_000.0 };
    let base = ceiling.min(500.0 * 2f64.powi(attempt.min(6) as i32));
    (base * (0.7 + rand::random::<f64>() * 0.6)).round() as u64
}

struct ConnState {
    status: Status,
    current: String,
    failures: u32,
    attempt: u32,
    channels: HashMap<String, Arc<Channel>>,
    out: Option<mpsc::UnboundedSender<String>>,
    heard_at: i64,
    answers_who: bool,
    asked_at: i64,
    running: bool,
    closed: bool,
}

pub struct Connection {
    pub base: String,
    state: Mutex<ConnState>,
    /// Dial now, or look at the socket now.
    wake: Notify,
}

static CONNECTIONS: Lazy<Mutex<HashMap<String, Arc<Connection>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn connection_to(server: &str) -> Arc<Connection> {
    let base = server_url(server);
    let mut all = CONNECTIONS.lock();
    all.entry(base.clone())
        .or_insert_with(|| {
            let primary = base.clone();
            rt::spawn(async move {
                discover(&primary).await;
            });
            Arc::new(Connection {
                base,
                state: Mutex::new(ConnState {
                    status: Status::Idle,
                    current: String::new(),
                    failures: 0,
                    attempt: 0,
                    channels: HashMap::new(),
                    out: None,
                    heard_at: 0,
                    answers_who: false,
                    asked_at: 0,
                    running: false,
                    closed: false,
                }),
                wake: Notify::new(),
            })
        })
        .clone()
}

/// Every socket, closed now: the app is going, and the servers tell the others at once.
pub fn close_connections() {
    let all: Vec<Arc<Connection>> = CONNECTIONS.lock().drain().map(|(_, c)| c).collect();
    for held in all {
        held.close();
    }
}

/// Back on the network, or back from sleep: every socket tries now.
pub fn wake_connections() {
    for held in CONNECTIONS.lock().values() {
        held.wake.notify_one();
    }
}

impl Connection {
    pub fn status(&self) -> Status {
        self.state.lock().status
    }

    pub fn is_open(&self) -> bool {
        self.status() == Status::Open
    }

    pub fn serving(&self) -> String {
        let state = self.state.lock();
        if state.current.is_empty() {
            self.base.clone()
        } else {
            state.current.clone()
        }
    }

    fn add(self: &Arc<Self>, channel: Arc<Channel>) {
        let (open, start) = {
            let mut state = self.state.lock();
            state.channels.insert(channel.room.id.clone(), channel.clone());
            let start = !state.running;
            state.running = true;
            state.closed = false;
            (state.status == Status::Open, start)
        };
        if open {
            channel.opened();
        }
        if start {
            let me = self.clone();
            rt::spawn(async move { me.run().await });
        } else {
            self.wake.notify_one();
        }
    }

    /// A space closed and opened again at once already has a new channel, which must stay.
    fn remove(&self, room: &str, channel: &Channel) {
        {
            let mut state = self.state.lock();
            match state.channels.get(room) {
                Some(held) if std::ptr::eq(held.as_ref(), channel) => {}
                _ => return,
            }
            state.channels.remove(room);
        }
        self.send(json!({ "t": "leave", "room": room }));
    }

    /// Says so for each space, and closes the socket, with no try again.
    pub fn close(&self) {
        let rooms: Vec<String> = self.state.lock().channels.keys().cloned().collect();
        for room in rooms {
            self.send(json!({ "t": "leave", "room": room }));
        }
        {
            let mut state = self.state.lock();
            state.channels.clear();
            state.closed = true;
            state.out = None;
            state.status = Status::Idle;
        }
        self.wake.notify_one();
    }

    pub fn send(&self, message: Value) -> bool {
        let state = self.state.lock();
        if state.status != Status::Open {
            return false;
        }
        match &state.out {
            Some(out) => out.send(crate::js::stringify(&message)).is_ok(),
            None => false,
        }
    }

    fn pick(&self) -> String {
        let all = endpoints(&self.base);
        let mut state = self.state.lock();
        let at = all.iter().position(|u| *u == state.current);
        let Some(at) = at else { return all[0].clone() };
        if state.failures < FAILURES_BEFORE_NEXT_SERVER {
            return state.current.clone();
        }
        state.failures = 0;
        all[(at + 1) % all.len()].clone()
    }

    fn set_status(&self, status: Status, detail: Option<&str>) {
        let channels: Vec<Arc<Channel>> = {
            let mut state = self.state.lock();
            state.status = status;
            state.channels.values().cloned().collect()
        };
        for channel in channels {
            channel.status_changed(status, detail);
        }
    }

    fn channels(&self) -> Vec<Arc<Channel>> {
        self.state.lock().channels.values().cloned().collect()
    }

    async fn run(self: Arc<Self>) {
        loop {
            {
                let mut state = self.state.lock();
                if state.closed || state.channels.is_empty() {
                    state.running = false;
                    state.out = None;
                    if state.status != Status::Idle {
                        state.status = Status::Idle;
                    }
                    return;
                }
            }
            let attempt = self.state.lock().attempt;
            self.set_status(if attempt == 0 { Status::Connecting } else { Status::Retrying }, None);
            let current = self.pick();
            {
                let mut state = self.state.lock();
                state.current = current.clone();
                // Each server of a cluster may be older or newer: this one says so with its first list.
                state.answers_who = false;
            }
            let detail = match socket_address(&current) {
                None => "The server's address is not one.".to_string(),
                Some(address) => match tokio::time::timeout(std::time::Duration::from_millis(DIAL_MS), tokio_tungstenite::connect_async(crate::server::socket_request(&address))).await {
                    Ok(Ok((socket, _))) => {
                        self.serve(socket, &current).await;
                        "The server closed the connection.".to_string()
                    }
                    Ok(Err(err)) => err.to_string(),
                    Err(_) => "The server did not answer.".to_string(),
                },
            };
            let wait = {
                let mut state = self.state.lock();
                state.out = None;
                if state.closed {
                    continue;
                }
                state.failures += 1;
                let wait = backoff_delay(state.attempt);
                state.attempt += 1;
                wait
            };
            self.set_status(Status::Retrying, Some(&detail));
            tokio::select! {
                _ = rt::sleep(wait) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    async fn serve<S>(self: &Arc<Self>, socket: tokio_tungstenite::WebSocketStream<S>, current: &str)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let (mut sink, mut stream) = socket.split();
        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        {
            let mut state = self.state.lock();
            state.attempt = 0;
            state.failures = 0;
            state.heard_at = now_ms();
            state.asked_at = 0;
            state.out = Some(out);
        }
        answered(&self.base, current);
        self.set_status(Status::Open, None);
        for channel in self.channels() {
            channel.opened();
        }
        let mut look = tokio::time::interval(std::time::Duration::from_millis(LOOK_EVERY_MS));
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut looked_at = now_ms();
        loop {
            tokio::select! {
                incoming = stream.next() => {
                    let text = match incoming {
                        Some(Ok(WsMessage::Text(text))) => text.to_string(),
                        Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => return,
                        Some(Ok(_)) => { self.state.lock().heard_at = now_ms(); continue }
                    };
                    self.state.lock().heard_at = now_ms();
                    let Ok(Value::Object(message)) = serde_json::from_str::<Value>(&text) else { continue };
                    if message.get("t").and_then(Value::as_str) == Some("here") {
                        self.state.lock().answers_who = true;
                    }
                    let room = message.get("room").and_then(Value::as_str).unwrap_or("");
                    let channel = self.state.lock().channels.get(room).cloned();
                    if let Some(channel) = channel {
                        channel.take(&message);
                    }
                }
                line = outgoing.recv() => {
                    let Some(line) = line else { let _ = sink.close().await; return };
                    if sink.send(WsMessage::Text(line.into())).await.is_err() {
                        return;
                    }
                }
                _ = look.tick() => {
                    let now = now_ms();
                    // A timer this late means the computer slept: the socket may not have come through it.
                    let slept = now - looked_at > 3 * LOOK_EVERY_MS as i64;
                    looked_at = now;
                    if !self.look(slept, now) {
                        return;
                    }
                }
                _ = self.wake.notified() => {
                    let (closed, empty) = { let s = self.state.lock(); (s.closed, s.channels.is_empty()) };
                    if closed || empty {
                        // Let the goodbyes out before the socket goes.
                        while let Ok(line) = outgoing.try_recv() {
                            let _ = sink.send(WsMessage::Text(line.into())).await;
                        }
                        let _ = sink.close().await;
                        return;
                    }
                    if !self.look(true, now_ms()) {
                        return;
                    }
                }
            }
        }
    }

    /// Asks the server who is here, in any space, when it has been quiet. False when a question
    /// asked before went unanswered: the socket is gone.
    fn look(&self, asked_to: bool, now: i64) -> bool {
        let room = {
            let mut state = self.state.lock();
            if state.asked_at > 0 {
                if state.heard_at >= state.asked_at {
                    state.asked_at = 0;
                } else if now - state.asked_at >= ANSWER_MS {
                    return false;
                } else {
                    return true;
                }
            }
            if !(asked_to || now - state.heard_at > QUIET_MS) || !state.answers_who {
                return true;
            }
            let Some(room) = state.channels.keys().next().cloned() else { return true };
            state.asked_at = now;
            room
        };
        self.send(json!({ "t": "who", "room": room }));
        true
    }
}

/// What a channel tells the space it belongs to. Called from the socket's thread.
pub trait ChannelEvents: Send + Sync {
    /// Events opened, each with its place in the order the server sent the lines.
    fn on_events(&self, events: Vec<Value>, places: Vec<f64>);
    fn on_wire(&self, wire: &str);
    fn on_left(&self, session: &str);
    /// The server has sent everybody here now, after a hello sent at `since`.
    fn on_everyone(&self, since: i64);
    /// The server's list of every live session in the space, and how long it has been up.
    fn on_here(&self, ids: HashSet<String>, up: f64);
    fn on_refused(&self, why: &str);
    fn on_status(&self, status: Status, detail: Option<&str>);
    /// The server has sent all it had.
    fn on_loaded(&self);
}

struct Kept {
    server: String,
    bytes: usize,
    written: usize,
    waiting: Vec<String>,
    at: i64,
    timer: Option<JoinHandle<()>>,
    /// This device's own lines the server has not sent back, and how many came from an earlier start.
    mine: Vec<String>,
    older: usize,
}

impl Kept {
    fn forget_mine(&mut self, gone: impl Fn(&str) -> bool) {
        self.older = self.mine[..self.older].iter().filter(|line| !gone(line)).count();
        self.mine.retain(|line| !gone(line));
    }
}

struct ChannelState {
    events: Option<Weak<dyn ChannelEvents>>,
    /// Each server numbers lines its own way, so the read position is kept per server.
    read_to: HashMap<String, i64>,
    signals: Vec<(String, i64)>,
    state: Option<(String, String)>,
    /// Kept sealed so a resend is byte for byte: the server keeps one copy of a line it already has.
    unacked: Vec<(String, Vec<String>)>,
    next_id: u64,
    hello_at: i64,
    /// Lines under a key this device does not hold yet, each with its place among the lines sent.
    waiting: Vec<(String, f64)>,
    /// How many lines the server has sent: a line's place.
    sent: usize,
    closed: bool,
    synced: bool,
    /// The copy of the lines kept on this device. None once it stopped being a true one.
    kept: Option<Kept>,
}

pub struct Channel {
    pub name: String,
    pub room: Room,
    pub keys: Arc<Mutex<SpaceKeys>>,
    connection: Arc<Connection>,
    state: Mutex<ChannelState>,
    me: Weak<Channel>,
}

impl Channel {
    pub fn new(connection: Arc<Connection>, room: Room, name: &str, keys: Arc<Mutex<SpaceKeys>>) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            name: name.to_string(),
            room,
            keys,
            connection,
            me: me.clone(),
            state: Mutex::new(ChannelState {
                events: None,
                read_to: HashMap::new(),
                signals: Vec::new(),
                state: None,
                unacked: Vec::new(),
                next_id: 0,
                hello_at: 0,
                waiting: Vec::new(),
                sent: 0,
                closed: false,
                synced: false,
                kept: Some(Kept { server: String::new(), bytes: 0, written: 0, waiting: Vec::new(), at: 0, timer: None, mine: Vec::new(), older: 0 }),
            }),
        })
    }

    fn events(&self) -> Option<Arc<dyn ChannelEvents>> {
        self.state.lock().events.as_ref().and_then(Weak::upgrade)
    }

    pub fn set_events(&self, events: Weak<dyn ChannelEvents>) {
        self.state.lock().events = Some(events);
    }

    /// The server has sent all it had. Until then, what shows may be only what this device kept.
    pub fn synced(&self) -> bool {
        self.state.lock().synced
    }

    pub fn serving(&self) -> String {
        self.connection.serving()
    }

    pub fn status(&self) -> Status {
        self.connection.status()
    }

    /// A key event goes out under the code's own key, so somebody who has only the code can find their copy.
    fn seal_line(&self, event: &LogEvent) -> String {
        let keys = self.keys.lock();
        let (tag, key) = if event.kind == "key" { (String::new(), keys.base.clone()) } else { keys.writing() };
        let env = Envelope {
            id: event.id.clone(),
            from: event.author.clone(),
            to: None,
            t: event.to_json()["at"].clone(),
            kind: "ping".into(),
            data: Some(event.to_json()),
            k: None,
            s: None,
            signer: String::new(),
        };
        tagged(&tag, &envelope::seal(&key, &env))
    }

    /// Opens lines, and hands on those that open. One under a key not held yet waits for it.
    fn deliver_lines(&self, lines: Vec<(String, f64)>) {
        let mut events = Vec::new();
        let mut places = Vec::new();
        let mut wait = Vec::new();
        {
            let keys = self.keys.lock();
            for (line, place) in lines {
                let (tag, wire) = untag(&line);
                match keys.key(tag) {
                    Some(key) => {
                        let Some(event) = envelope::open(key, wire).and_then(|env| env.data) else { continue };
                        if keys.may_stand(tag, &event) {
                            events.push(event);
                            places.push(place);
                        }
                    }
                    None => wait.push((line, place)),
                }
            }
        }
        if !wait.is_empty() {
            let mut state = self.state.lock();
            state.waiting.extend(wait);
            let over = state.waiting.len().saturating_sub(HELD_LINES_LIMIT);
            state.waiting.drain(..over);
        }
        if !events.is_empty() {
            if let Some(handler) = self.events() {
                handler.on_events(events, places);
            }
        }
    }

    /// A key has come: the lines kept for it open now, each still at the place it came in.
    pub fn open_waiting(&self) {
        let ready: Vec<(String, f64)> = {
            let mut state = self.state.lock();
            if state.waiting.is_empty() {
                return;
            }
            let keys = self.keys.lock();
            let (ready, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut state.waiting).into_iter().partition(|(line, _)| keys.key(untag(line).0).is_some());
            state.waiting = rest;
            ready
        };
        if !ready.is_empty() {
            self.deliver_lines(ready);
        }
    }

    /// Puts the copy this device kept into the log, and has the next hello ask only for what came
    /// after it. Call before the connection starts. Returns whether there was a copy.
    pub fn restore(&self) -> bool {
        let mine = read_mine(&self.room.id);
        let Some(copy) = read_room(&self.room.id) else {
            // With no copy to show them in, they are only asked after: see "live".
            let mut state = self.state.lock();
            if state.sent == 0 {
                if let Some(kept) = state.kept.as_mut() {
                    kept.older = mine.len();
                    kept.mine.splice(0..0, mine);
                }
            }
            return false;
        };
        {
            let mut state = self.state.lock();
            if state.kept.is_none() || state.sent > 0 || copy.lines.len() + mine.len() == 0 {
                return false;
            }
            state.read_to.insert(copy.server.clone(), copy.at);
            state.sent = copy.lines.len();
            let kept = state.kept.as_mut().unwrap();
            kept.server = copy.server.clone();
            kept.written = copy.lines.len();
            kept.at = copy.at;
            kept.bytes = copy.lines.iter().map(String::len).sum();
            kept.mine = mine.clone();
            kept.older = mine.len();
        }
        let count = copy.lines.len();
        self.deliver_lines(copy.lines.into_iter().enumerate().map(|(i, line)| (line, i as f64)).collect());
        // Between the last kept line and the first the server sends next.
        let most = mine.len() as f64 + 1.0;
        self.deliver_lines(mine.into_iter().enumerate().map(|(i, line)| (line, count as f64 - 1.0 + (i as f64 + 1.0) / most)).collect());
        true
    }

    /// Remembers lines to keep on this device, soon. A copy with a hole in it is worse than none.
    fn keep(&self, state: &mut ChannelState, lines: &[Value], first: usize) {
        let server = self.connection.serving();
        let at = state.read_to.get(&server).copied().unwrap_or(0);
        let Some(kept) = state.kept.as_mut() else { return };
        if kept.server.is_empty() {
            kept.server = server.clone();
        }
        let whole = first == kept.written + kept.waiting.len() && server == kept.server;
        let text: Vec<String> = lines.iter().filter_map(|l| l.as_str().map(str::to_string)).collect();
        kept.bytes += text.iter().map(String::len).sum::<usize>();
        // Another server numbers lines its own way, and one too big to keep is not kept at all.
        if !whole || text.len() != lines.len() || kept.bytes > KEEP_LIMIT_BYTES {
            Self::stop_keeping(state, &self.room.id);
            return;
        }
        if !kept.mine.is_empty() {
            let came: HashSet<&str> = text.iter().map(String::as_str).collect();
            kept.forget_mine(|line| came.contains(line));
        }
        kept.waiting.extend(text);
        kept.at = kept.at.max(at);
        if kept.timer.is_none() {
            let me = self.me.clone();
            kept.timer = Some(rt::after(KEEP_EVERY_MS, move || {
                if let Some(me) = me.upgrade() {
                    let mut state = me.state.lock();
                    Self::write_kept(&mut state, &me.room.id);
                }
            }));
        }
    }

    fn write_kept(state: &mut ChannelState, room: &str) {
        let Some(kept) = state.kept.as_mut() else { return };
        if let Some(timer) = kept.timer.take() {
            timer.abort();
        }
        let lines = std::mem::take(&mut kept.waiting);
        let from = kept.written;
        kept.written += lines.len();
        write_room(room, &kept.server, from, &lines, kept.at);
        // After the copy, which holds by now what has gone from here.
        write_mine(room, &kept.mine);
    }

    fn stop_keeping(state: &mut ChannelState, room: &str) {
        let Some(kept) = state.kept.take() else { return };
        if let Some(timer) = kept.timer {
            timer.abort();
        }
        drop_room(room);
    }

    fn send(&self, mut message: Map<String, Value>) -> bool {
        if self.state.lock().closed {
            return false;
        }
        message.insert("room".into(), json!(self.room.id));
        self.connection.send(Value::Object(message))
    }

    fn send_json(&self, message: Value) -> bool {
        match message {
            Value::Object(map) => self.send(map),
            _ => false,
        }
    }

    pub fn connect(self: &Arc<Self>, events: Weak<dyn ChannelEvents>) {
        self.set_events(events);
        self.connection.add(self.clone());
    }

    pub fn publish(&self, wire: &str) {
        if self.send_json(json!({ "t": "sig", "d": wire })) {
            return;
        }
        let now = now_ms();
        let mut state = self.state.lock();
        state.signals.retain(|(_, expires)| *expires > now);
        if state.signals.len() >= HELD_SIGNAL_LIMIT {
            state.signals.remove(0);
        }
        state.signals.push((wire.to_string(), now + HELD_SIGNAL_TTL_MS));
    }

    pub fn publish_state(&self, wire: &str, session: &str) {
        self.state.lock().state = Some((wire.to_string(), session.to_string()));
        self.send_json(json!({ "t": "state", "d": wire, "id": session }));
    }

    /// Asks the server who is here. The answer comes as on_here.
    pub fn ask_who(&self) {
        self.send_json(json!({ "t": "who" }));
    }

    pub fn close(&self) {
        {
            let mut state = self.state.lock();
            state.closed = true;
            if state.kept.as_ref().is_some_and(|k| !k.waiting.is_empty()) {
                Self::write_kept(&mut state, &self.room.id);
            }
            state.signals.clear();
            state.waiting.clear();
        }
        self.connection.remove(&self.room.id, self);
        self.status_changed(Status::Idle, None);
    }

    pub fn put(&self, events: &[LogEvent]) {
        if events.is_empty() {
            return;
        }
        let lines: Vec<String> = events.iter().map(|e| self.seal_line(e)).collect();
        {
            let mut state = self.state.lock();
            // Lines this device wrote, to show at the next start before the server has sent them back.
            if let Some(kept) = state.kept.as_mut() {
                kept.mine.extend(lines.iter().cloned());
                let over = kept.mine.len().saturating_sub(KEEP_MINE);
                kept.mine.drain(..over);
                kept.older = kept.older.min(kept.mine.len());
                write_mine(&self.room.id, &kept.mine);
            }
        }
        self.send_lines(lines);
    }

    fn send_lines(&self, lines: Vec<String>) {
        let mut batches: Vec<(String, Vec<String>)> = Vec::new();
        {
            let mut state = self.state.lock();
            let mut batch: Vec<String> = Vec::new();
            let mut size = 0;
            for line in lines {
                if !batch.is_empty() && size + line.len() > PUT_BATCH_BYTES {
                    state.next_id += 1;
                    batches.push((format!("{}-{}", now_ms(), state.next_id), std::mem::take(&mut batch)));
                    size = 0;
                }
                size += line.len();
                batch.push(line);
            }
            if !batch.is_empty() {
                state.next_id += 1;
                batches.push((format!("{}-{}", now_ms(), state.next_id), batch));
            }
            state.unacked.extend(batches.iter().cloned());
        }
        for (id, lines) in batches {
            self.send_json(json!({ "t": "put", "id": id, "lines": lines, "w": self.room.write }));
        }
    }

    fn status_changed(&self, status: Status, detail: Option<&str>) {
        if let Some(handler) = self.events() {
            handler.on_status(status, detail);
        }
    }

    fn opened(&self) {
        self.status_changed(Status::Open, None);
        let serving = self.connection.serving();
        let (state_wire, from, unacked, held) = {
            let mut state = self.state.lock();
            state.hello_at = now_ms();
            let now = now_ms();
            let held: Vec<String> = std::mem::take(&mut state.signals).into_iter().filter(|(_, expires)| *expires > now).map(|(wire, _)| wire).collect();
            (state.state.clone(), state.read_to.get(&serving).copied().unwrap_or(0), state.unacked.clone(), held)
        };
        if let Some((d, id)) = state_wire {
            self.send_json(json!({ "t": "state", "d": d, "id": id }));
        }
        self.send_json(json!({ "t": "hello", "from": from }));
        for (id, lines) in unacked {
            self.send_json(json!({ "t": "put", "id": id, "lines": lines, "w": self.room.write }));
        }
        for wire in held {
            self.publish(&wire);
        }
    }

    fn take(&self, message: &Map<String, Value>) {
        let serving = self.connection.serving();
        match message.get("t").and_then(Value::as_str).unwrap_or("") {
            "sig" => {
                if let (Some(d), Some(handler)) = (message.get("d").and_then(Value::as_str), self.events()) {
                    handler.on_wire(d);
                }
            }
            "left" => {
                if let (Some(id), Some(handler)) = (message.get("id").and_then(Value::as_str), self.events()) {
                    handler.on_left(id);
                }
            }
            "here" => {
                let Some(ids) = message.get("ids").and_then(Value::as_array) else { return };
                let ids: HashSet<String> = ids.iter().filter_map(|id| id.as_str().map(str::to_string)).collect();
                let up = message.get("up").and_then(Value::as_f64).unwrap_or(0.0);
                if let Some(handler) = self.events() {
                    handler.on_here(ids, up);
                }
            }
            "page" | "ev" => {
                let Some(lines) = message.get("lines").and_then(Value::as_array) else { return };
                let at = message.get("at").and_then(Value::as_f64).unwrap_or(0.0) as i64;
                let first = {
                    let mut state = self.state.lock();
                    // Lines arrive in order, so the highest number seen covers everything below it.
                    let read = state.read_to.entry(serving).or_insert(0);
                    if at > *read {
                        *read = at;
                    }
                    let first = state.sent;
                    state.sent += lines.len();
                    self.keep(&mut state, lines, first);
                    first
                };
                self.deliver_lines(lines.iter().enumerate().filter_map(|(i, line)| Some((line.as_str()?.to_string(), (first + i) as f64))).collect());
            }
            "live" => {
                let (since, lost) = {
                    let mut state = self.state.lock();
                    let at = message.get("at").and_then(Value::as_f64).unwrap_or(0.0) as i64;
                    let read = state.read_to.get(&serving).copied().unwrap_or(0);
                    // A server with less than this device kept has been started over: the copy is no true one.
                    if message.get("top").and_then(Value::as_f64).is_some_and(|top| (top as i64) < read) {
                        Self::stop_keeping(&mut state, &self.room.id);
                    }
                    if at > read {
                        state.read_to.insert(serving, at);
                    }
                    // What this device wrote in an earlier start and is not in all that came may
                    // never have gone out: it goes again. The server keeps one copy of a line.
                    let lost = state.kept.as_mut().map(|k| k.mine[..std::mem::take(&mut k.older)].to_vec()).unwrap_or_default();
                    state.synced = true;
                    (std::mem::take(&mut state.hello_at), lost)
                };
                if !lost.is_empty() {
                    self.send_lines(lost);
                }
                if let Some(handler) = self.events() {
                    handler.on_loaded();
                    if since > 0 {
                        handler.on_everyone(since);
                    }
                }
            }
            "ack" => {
                // `at` stays: lines before this one may still be on their way down.
                let id = message.get("id").and_then(Value::as_str).unwrap_or("");
                self.state.lock().unacked.retain(|(held, _)| held != id);
            }
            "nack" => {
                if let Some(id) = message.get("id").and_then(Value::as_str) {
                    let mut state = self.state.lock();
                    // Refused lines are not shown as said at the next start, nor sent again.
                    let refused: HashSet<String> = state.unacked.iter().filter(|(held, _)| held == id).flat_map(|(_, lines)| lines.iter().cloned()).collect();
                    state.unacked.retain(|(held, _)| held != id);
                    if let Some(kept) = state.kept.as_mut().filter(|_| !refused.is_empty()) {
                        kept.forget_mine(|line| refused.contains(line));
                        write_mine(&self.room.id, &kept.mine);
                    }
                }
                if let Some(handler) = self.events() {
                    handler.on_refused(message.get("message").and_then(Value::as_str).unwrap_or("The server refused a write."));
                }
            }
            _ => {}
        }
    }
}
