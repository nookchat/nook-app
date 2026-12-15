//! A space is a log of signed events. Every device folds the same events, in the same order, into
//! the same space: its people, levels, channels, messages, notes and keys. Nothing here trusts a
//! server: an event counts only when its signature checks out and its writer could do it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};

use crate::bytes::{is_hex, now_ms};
use crate::clean::*;
use crate::crypto::sha256_hex;
use crate::identity::{public_key_of, verify, Identity};
use crate::js;
use crate::note_text::{NoteTexts, TextStep};
use crate::pictures::has_media;

pub const EVENT_KINDS: &[&str] = &[
    "said", "edit", "react", "retract", "profile", "channel", "pin", "poll", "vote", "reset", "role", "level", "space", "close", "dm", "note",
    "whiteboard", "board", "key", "push", "invite", "join", "relocate", "hook", "bot",
];

/// What a webhook writes: a post, a change to one, and its own deletion. Nothing else of its counts.
pub fn is_hook_kind(kind: &str) -> bool {
    matches!(kind, "said" | "edit" | "retract" | "hook")
}

const KEY_COVERS_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_CLOCK_LEAD_MS: i64 = 5 * 60 * 1000;
/// An event placed further ahead of this device's clock than this is not taken.
const MAX_FUTURE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Deeper than any event the app writes.
const MAX_DEPTH: usize = 24;
const MAX_NODES: usize = 20_000;

pub const OWNER: &str = "owner";
pub const MEMBER: &str = "member";
const OWNER_RANK: f64 = 1000.0;

pub struct PermissionInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub about: &'static str,
}

pub const PERMISSIONS: &[PermissionInfo] = &[
    PermissionInfo { id: "channels", label: "Channels", about: "Make, rename, order and delete channels" },
    PermissionInfo { id: "pin", label: "Pin messages", about: "Hold a message up at the top of a channel" },
    PermissionInfo { id: "delete", label: "Delete messages", about: "Take down what anybody wrote" },
    PermissionInfo { id: "relocate", label: "Move messages", about: "Put what anybody wrote in another channel" },
    PermissionInfo { id: "remove", label: "Remove people", about: "Remove somebody, or let them back in" },
    PermissionInfo { id: "move", label: "Move people", about: "Move somebody into a voice channel" },
    PermissionInfo { id: "soundboard", label: "Soundboard", about: "Play sounds in a voice channel, and add them" },
    PermissionInfo { id: "webhooks", label: "Webhooks", about: "Make and delete webhooks, and copy their links" },
    PermissionInfo { id: "levels", label: "Levels", about: "Change levels below theirs, and put people on them" },
    PermissionInfo { id: "space", label: "The space", about: "Rename it, clear its history, or delete it" },
];

/// The choices for how good voices may be, in kilobits a second, and shared screens, in rows.
pub const VOICE_QUALITIES: [u32; 4] = [32, 64, 96, 256];
pub const SCREEN_QUALITIES: [u32; 2] = [480, 720];

/// How good voices and shared screens may be in a space. 0 is as Nook sends them when nobody chose.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Quality {
    pub voice_kbps: u32,
    pub screen_rows: u32,
}

fn all_permissions() -> Vec<String> {
    PERMISSIONS.iter().map(|p| p.id.to_string()).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    pub id: String,
    pub name: String,
    /// `#rrggbb`, or empty.
    pub colour: String,
    pub rank: f64,
    pub can: Vec<String>,
}

impl Level {
    pub fn has(&self, what: &str) -> bool {
        self.can.iter().any(|p| p == what)
    }
}

fn starting_levels() -> IndexMap<String, Level> {
    let level = |id: &str, name: &str, colour: &str, rank: f64, can: Vec<String>| Level { id: id.into(), name: name.into(), colour: colour.into(), rank, can };
    let mod_can = ["pin", "delete", "relocate", "remove", "move", "soundboard"].iter().map(|s| s.to_string()).collect();
    [
        level(OWNER, "Owner", "#f0b232", OWNER_RANK, all_permissions()),
        level("admin", "Admin", "#f25f5c", 100.0, all_permissions()),
        level("mod", "Moderator", "#3ddc84", 50.0, mod_can),
        level(MEMBER, "Member", "", 0.0, vec![]),
    ]
    .into_iter()
    .map(|l| (l.id.clone(), l))
    .collect()
}

#[derive(Debug, Clone)]
pub struct LogEvent {
    /// SHA-256 of the canonical form.
    pub id: String,
    pub room: String,
    pub author: String,
    pub lamport: i64,
    pub kind: String,
    /// Author's wall clock: shown, never used for ordering.
    pub at: f64,
    pub body: Map<String, Value>,
    pub sig: String,
}

impl LogEvent {
    /// The fields in the order the web client writes them.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("room".into(), json!(self.room));
        map.insert("author".into(), json!(self.author));
        map.insert("lamport".into(), json!(self.lamport));
        map.insert("kind".into(), json!(self.kind));
        map.insert("at".into(), number_value(self.at));
        map.insert("body".into(), Value::Object(self.body.clone()));
        map.insert("id".into(), json!(self.id));
        map.insert("sig".into(), json!(self.sig));
        Value::Object(map)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        str_of(&self.body, key)
    }

    /// `String(body[key] ?? '')`.
    pub fn text(&self, key: &str) -> String {
        js::string_of(self.body.get(key))
    }

    pub fn is_true(&self, key: &str) -> bool {
        is_true(&self.body, key)
    }
}

fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// The exact bytes that get hashed. Field order is part of the format.
fn canonical(room: &str, author: &str, lamport: i64, kind: &str, at: f64, body: &Map<String, Value>) -> String {
    let mut out = String::from("[");
    out.push_str(&js::stringify(&json!(room)));
    out.push(',');
    out.push_str(&js::stringify(&json!(author)));
    out.push(',');
    out.push_str(&js::number_text(lamport as f64, true));
    out.push(',');
    out.push_str(&js::stringify(&json!(kind)));
    out.push(',');
    out.push_str(&js::number_text(at, true));
    out.push(',');
    out.push_str(&js::stringify_map(body));
    out.push(']');
    out
}

pub fn make_event(identity: &Identity, room: &str, lamport: i64, kind: &str, body: Map<String, Value>) -> LogEvent {
    let at = now_ms() as f64;
    let id = sha256_hex(canonical(room, &identity.pubkey, lamport, kind, at, &body).as_bytes());
    let sig = identity.sign(&id);
    LogEvent { id, room: room.to_string(), author: identity.pubkey.clone(), lamport, kind: kind.to_string(), at, body, sig }
}

/// Whether a value from the wire is plain enough to fold: shallow, and not huge.
pub fn plain_enough(value: &Value) -> bool {
    let mut stack: Vec<(&Value, usize)> = vec![(value, 0)];
    let mut nodes = 0usize;
    while let Some((v, depth)) = stack.pop() {
        match v {
            Value::Array(items) => {
                nodes += 1;
                if depth >= MAX_DEPTH || nodes > MAX_NODES {
                    return false;
                }
                stack.extend(items.iter().map(|i| (i, depth + 1)));
            }
            Value::Object(map) => {
                nodes += 1;
                if depth >= MAX_DEPTH || nodes > MAX_NODES {
                    return false;
                }
                for (key, item) in map {
                    // The web client drops these whole: there, such a key changes what a value turns into.
                    if matches!(key.as_str(), "__proto__" | "toString" | "valueOf" | "toLocaleString" | "toJSON") {
                        return false;
                    }
                    stack.push((item, depth + 1));
                }
            }
            _ => {}
        }
    }
    true
}

/// Checks an event from the wire. Room and id are never read from it: hashing the room it came
/// in stops replay into another space.
pub fn open_event(raw: &Value, room: &str) -> Option<LogEvent> {
    let e = raw.as_object()?;
    if !plain_enough(raw) {
        return None;
    }
    let sig = e.get("sig")?.as_str()?;
    if !is_hex(sig, 128) {
        return None;
    }
    let author = e.get("author")?.as_str()?;
    if !is_hex(author, 64) {
        return None;
    }
    let lamport = e.get("lamport").filter(|v| v.is_number())?.as_f64()?;
    if lamport.fract() != 0.0 || lamport < 0.0 {
        return None;
    }
    // A place far past any clock: it would stay the newest in its channel, ahead of all that comes.
    if lamport > (now_ms() + MAX_FUTURE_MS) as f64 {
        return None;
    }
    let lamport = lamport as i64;
    let at = e.get("at").filter(|v| v.is_number())?.as_f64()?;
    if !at.is_finite() {
        return None;
    }
    let kind = e.get("kind")?.as_str()?;
    if !EVENT_KINDS.contains(&kind) {
        return None;
    }
    let body = e.get("body")?.as_object()?;
    if js::stringify_map(body).len() > MAX_BODY {
        return None;
    }
    let id = sha256_hex(canonical(room, author, lamport, kind, at, body).as_bytes());
    if !verify(&id, sig, author) {
        return None;
    }
    Some(LogEvent { id, room: room.to_string(), author: author.to_string(), lamport, kind: kind.to_string(), at, body: body.clone(), sig: sig.to_string() })
}

fn clearable(kind: &str) -> bool {
    matches!(kind, "said" | "edit" | "react" | "retract" | "pin" | "poll" | "vote" | "relocate")
}

fn compare(a: &LogEvent, b: &LogEvent) -> Ordering {
    a.lamport.cmp(&b.lamport).then_with(|| a.author.cmp(&b.author)).then_with(|| a.id.cmp(&b.id))
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotInfo {
    /// 'ai' or 'bot'.
    pub kind: String,
    /// The key of the person it says it belongs to, or ''.
    pub owner: String,
}

/// What a profile says about a bot, ready to write.
pub fn bot_body(bot: Option<&BotInfo>) -> Map<String, Value> {
    let mut map = Map::new();
    if let Some(bot) = bot {
        map.insert("bot".into(), json!(bot.kind));
        if !bot.owner.is_empty() {
            map.insert("owner".into(), json!(bot.owner));
        }
    }
    map
}

fn bot_of(author: &str, body: &Map<String, Value>) -> Option<BotInfo> {
    let kind = str_of(body, "bot").filter(|k| *k == "ai" || *k == "bot")?;
    let owner = str_of(body, "owner").filter(|o| is_person_key(o) && *o != author).unwrap_or("");
    Some(BotInfo { kind: kind.to_string(), owner: owner.to_string() })
}

struct Given<'a> {
    bot: String,
    name: String,
    avatar: Option<&'a Value>,
}

/// What a 'bot' event changes, when the person who wrote it is the owner the bot names.
fn given_to_bot<'a>(e: &'a LogEvent, bots: &HashMap<String, BotInfo>) -> Option<Given<'a>> {
    if e.kind != "bot" {
        return None;
    }
    let bot = e.text("bot");
    let owner = &bots.get(&bot)?.owner;
    if owner.is_empty() || *owner != e.author {
        return None;
    }
    Some(Given { bot, name: js::take_trim(&e.text("name"), 24), avatar: e.body.get("avatar") })
}

#[derive(Debug, Clone)]
pub struct Authority {
    pub founder: String,
    levels: IndexMap<String, Level>,
    placed: HashMap<String, String>,
    pub kicked_at: HashMap<String, i64>,
    /// Who is banned now: removed, and the space's old invites closed to them.
    pub banned_at: HashMap<String, i64>,
    /// When each person removed was let back in.
    pub let_back_at: HashMap<String, i64>,
    /// Every ban there has been, in order, those since lifted too.
    pub bans: Vec<i64>,
    /// When each removal still standing came to this device.
    pub kicked_arrival: HashMap<String, f64>,
}

impl Authority {
    fn new(founder: &str) -> Self {
        Self {
            founder: founder.to_string(),
            levels: starting_levels(),
            placed: HashMap::new(),
            kicked_at: HashMap::new(),
            banned_at: HashMap::new(),
            let_back_at: HashMap::new(),
            bans: Vec::new(),
            kicked_arrival: HashMap::new(),
        }
    }

    /// Whether what this person wrote is left out because they were removed: written after the
    /// removal by its place in the log, or come after the removal did, whatever place it claims.
    pub fn removed_by(&self, author: &str, lamport: i64, arrived: f64) -> bool {
        match self.kicked_at.get(author) {
            None => false,
            Some(at) => lamport > *at || arrived > self.kicked_arrival.get(author).copied().unwrap_or(f64::INFINITY),
        }
    }

    pub fn is_banned(&self, key: &str) -> bool {
        self.banned_at.contains_key(key)
    }

    pub fn list(&self) -> Vec<Level> {
        let mut out: Vec<Level> = self.levels.values().cloned().collect();
        out.sort_by(|a, b| b.rank.partial_cmp(&a.rank).unwrap_or(Ordering::Equal).then_with(|| locale_cmp(&a.name, &b.name)));
        out
    }

    pub fn level(&self, id: &str) -> Option<&Level> {
        self.levels.get(id)
    }

    pub fn level_of(&self, key: &str) -> &Level {
        if !key.is_empty() && key == self.founder {
            return &self.levels[OWNER];
        }
        let id = self.placed.get(key).map(String::as_str).unwrap_or(MEMBER);
        self.levels.get(id).unwrap_or_else(|| &self.levels[MEMBER])
    }

    pub fn role_of(&self, key: &str) -> String {
        if self.kicked_at.contains_key(key) {
            "kicked".into()
        } else {
            self.level_of(key).id.clone()
        }
    }

    pub fn is_kicked(&self, key: &str) -> bool {
        self.kicked_at.contains_key(key)
    }

    pub fn can(&self, key: &str, what: &str) -> bool {
        !self.kicked_at.contains_key(key) && self.level_of(key).has(what)
    }

    pub fn may_place(&self, who: &str, subject: &str) -> bool {
        subject != self.founder && self.can(who, "levels") && self.level_of(subject).rank <= self.level_of(who).rank
    }

    pub fn may_remove(&self, who: &str, subject: &str) -> bool {
        subject != self.founder && who != subject && self.can(who, "remove") && self.level_of(subject).rank <= self.level_of(who).rank
    }

    /// Whether this person may put somebody on this level: none above theirs, and none that can do more than they can.
    pub fn may_give(&self, who: &str, level: &Level) -> bool {
        let mine = self.level_of(who);
        level.rank <= mine.rank && level.can.iter().all(|p| mine.has(p))
    }

    /// The owner's own level: only its name and colour, and only by the owner.
    pub fn may_edit(&self, who: &str, level: &Level) -> bool {
        if level.id == OWNER {
            return !who.is_empty() && who == self.founder;
        }
        self.can(who, "levels") && level.rank < self.level_of(who).rank
    }
}

/// The owner and whoever looks after channels see them all, so they can open one up again.
fn may_enter(auth: &Authority, key: &str, levels: &[String]) -> bool {
    if levels.is_empty() {
        return true;
    }
    if key.is_empty() || auth.is_kicked(key) {
        return false;
    }
    key == auth.founder || auth.can(key, "channels") || levels.contains(&auth.level_of(key).id)
}

/// A note kept to some levels opens to them, to its maker, and to whoever may keep a channel.
fn may_open_note(auth: &Authority, key: &str, note: &NoteInfo) -> bool {
    note.levels.is_empty() || key == note.maker || may_enter(auth, key, &note.levels)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelInfo {
    pub name: String,
    pub label: String,
    pub topic: String,
    /// One emoji shown before its name, in place of its mark. Empty for none.
    pub emoji: String,
    /// The levels that may see and use it. Empty is everybody.
    pub levels: Vec<String>,
    /// Its pictures and videos are blurred until somebody clicks one.
    pub nsfw: bool,
    /// A message in it needs a picture, a video or a file.
    pub media_only: bool,
    /// A voice channel to listen in: only the owner and whoever may keep channels are heard.
    pub no_talking: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteInfo {
    pub id: String,
    pub title: String,
    /// Markdown. Empty for a whiteboard.
    pub text: String,
    /// The id of the change the text is at, for the next change to name as its base.
    pub version: String,
    pub maker: String,
    /// Who wrote the newest version, and when by their clock.
    pub by: String,
    pub at: f64,
    pub lamport: i64,
    /// The levels that may see it. Empty is everybody.
    pub levels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardSound {
    pub id: String,
    pub label: String,
    pub emoji: String,
    pub file: Attachment,
    pub maker: String,
    /// The id of its group, or '' when it is in none.
    pub group: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardGroup {
    pub id: String,
    pub label: String,
    pub emoji: String,
    pub maker: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookInfo {
    pub id: String,
    /// The key it signs with.
    pub pubkey: String,
    /// Its own key, base64: what it posts is sealed with it.
    pub key: String,
    /// The secret half of `pubkey`, hex. It is in the link.
    pub seed: String,
    pub channel: String,
    pub name: String,
    pub maker: String,
    pub made: i64,
    /// The removal after which it stopped, as a lamport time.
    pub stopped_at: Option<i64>,
    pub gone_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyEpoch {
    pub id: String,
    pub lamport: i64,
    pub covers: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyBox {
    pub id: String,
    pub author: String,
    pub sealed: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PushTarget {
    pub person: String,
    /// This device's own id, so a new address takes the place of its old one.
    pub id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    /// The server that signs for the push service.
    pub via: String,
    /// 'mentions' or 'all'.
    pub what: String,
    /// Whether a notification shows what was said.
    pub text: bool,
    pub muted: bool,
    pub mute: Vec<String>,
    pub dnd: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    pub votes: BTreeMap<usize, IndexSet<String>>,
    pub mine: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub name: String,
    pub channel: String,
    pub at: f64,
    pub lamport: i64,
    pub text: String,
    pub reply_to: Option<String>,
    pub in_thread: bool,
    pub emote: bool,
    pub files: Vec<Attachment>,
    pub live: bool,
    pub replies: usize,
    pub edited: bool,
    pub retracted: bool,
    pub pinned: bool,
    pub poll: Option<Poll>,
    /// Posted by a webhook: its id, and the picture it asked for, a web address.
    pub hook: Option<(String, String)>,
    pub embeds: Vec<Embed>,
    pub reactions: IndexMap<String, IndexSet<String>>,
}

#[derive(Debug, Clone)]
pub struct ThreadInfo {
    pub root: Arc<Message>,
    pub replies: usize,
    /// Wall clock.
    pub last: f64,
    /// Lamport clock.
    pub newest: i64,
}

type Events = Arc<Vec<Arc<LogEvent>>>;

pub struct RoomLog {
    pub room: String,
    pub me: String,
    // Trust on first use: pinned the first time this device sees the space.
    founder: String,
    by_id: HashMap<String, Arc<LogEvent>>,
    /// The order events came to this device: the order the server kept them. A place in the log
    /// is the writer's to pick; this order is not.
    arrival: HashMap<String, f64>,
    /// The furthest place yet. What this device writes goes just after it.
    furthest: f64,
    clock: i64,
    ordered: RefCell<Option<Events>>,
    generation: Cell<u64>,
    memo_generation: Cell<u64>,
    memo: RefCell<HashMap<String, Arc<dyn Any + Send + Sync>>>,
    /// The notes' texts as last folded: a change added at the end folds in alone.
    note_texts: RefCell<NoteTexts>,
}

impl RoomLog {
    pub fn new(room: &str) -> Self {
        Self {
            room: room.to_string(),
            me: String::new(),
            founder: String::new(),
            by_id: HashMap::new(),
            arrival: HashMap::new(),
            furthest: -1.0,
            clock: 0,
            ordered: RefCell::new(None),
            generation: Cell::new(1),
            memo_generation: Cell::new(0),
            memo: RefCell::new(HashMap::new()),
            note_texts: RefCell::new(NoteTexts::new(MAX_TEXT)),
        }
    }

    pub fn founder(&self) -> &str {
        &self.founder
    }

    /// Moves on with every change to the log: what was read from it may be stale.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    pub fn set_founder(&mut self, founder: &str) {
        if self.founder != founder {
            self.founder = founder.to_string();
            self.generation.set(self.generation.get() + 1);
        }
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub fn next_lamport(&self) -> i64 {
        std::cmp::max(self.clock + 1, now_ms())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<LogEvent>> {
        self.by_id.get(id)
    }

    /// Returns true when the event was new. `place` is where it came among the lines the server
    /// sent, which is the order it kept them. One with no place, as this device's own, goes after
    /// everything here so far.
    pub fn add(&mut self, event: LogEvent, place: Option<f64>) -> bool {
        if self.by_id.contains_key(&event.id) {
            return false;
        }
        let event = Arc::new(event);
        self.by_id.insert(event.id.clone(), event.clone());
        let at = place.unwrap_or(self.furthest + 1e-6);
        if at > self.furthest {
            self.furthest = at;
        }
        self.arrival.insert(event.id.clone(), at);
        let capped = std::cmp::min(event.lamport, now_ms() + MAX_CLOCK_LEAD_MS);
        if capped > self.clock {
            self.clock = capped;
        }
        let mut ordered = self.ordered.borrow_mut();
        let appends = match ordered.as_ref() {
            Some(list) => list.last().is_none_or(|last| compare(last, &event) == Ordering::Less),
            None => false,
        };
        if appends {
            // A new list once it went out: holders of the old one rely on it never changing.
            Arc::make_mut(ordered.as_mut().unwrap()).push(event);
        } else {
            *ordered = None;
        }
        self.generation.set(self.generation.get() + 1);
        true
    }

    /// Where an event came in the order this device got them.
    pub fn arrived_at(&self, id: &str) -> f64 {
        self.arrival.get(id).copied().unwrap_or(f64::INFINITY)
    }

    /// Computed once per state of the log.
    fn cached<T: Send + Sync + 'static>(&self, key: &str, make: impl FnOnce() -> T) -> Arc<T> {
        if self.memo_generation.get() != self.generation.get() {
            self.memo.borrow_mut().clear();
            self.memo_generation.set(self.generation.get());
        }
        if let Some(held) = self.memo.borrow().get(key) {
            if let Ok(value) = held.clone().downcast::<T>() {
                return value;
            }
        }
        let made = Arc::new(make());
        self.memo.borrow_mut().insert(key.to_string(), made.clone());
        made
    }

    /// Every event in agreed order, even from people a ban keeps out.
    pub fn everything(&self) -> Events {
        let mut ordered = self.ordered.borrow_mut();
        if let Some(list) = ordered.as_ref() {
            return list.clone();
        }
        let mut list: Vec<Arc<LogEvent>> = self.by_id.values().cloned().collect();
        list.sort_by(|a, b| compare(a, b));
        let list = Arc::new(list);
        *ordered = Some(list.clone());
        list
    }

    pub fn authority(&self) -> Arc<Authority> {
        self.cached("authority", || self.fold_authority_of(&self.authority_events()).0)
    }

    /// The changes to levels that count, in the agreed order.
    ///
    /// The place an event claims is its writer's to pick, so on its own a person who was removed,
    /// or put on a lower level, could sign a change with a place just before that, and undo it. So
    /// a change to somebody is first judged against only what had come before it; if it stands
    /// then, what that person signs later with a place before it does not count.
    fn authority_events(&self) -> Events {
        (*self.cached("authorityEvents", || {
            let events: Vec<Arc<LogEvent>> = self.everything().iter().filter(|e| e.kind == "level" || e.kind == "role").cloned().collect();
            let dropped = self.backdated(&events);
            if dropped.is_empty() {
                Arc::new(events)
            } else {
                Arc::new(events.into_iter().filter(|e| !dropped.contains(&e.id)).collect::<Vec<_>>())
            }
        }))
        .clone()
    }

    /// Who could do what just before this place in the log.
    fn authority_at(&self, lamport: i64) -> Arc<Authority> {
        self.cached(&format!("authorityAt:{lamport}"), || {
            let before: Vec<Arc<LogEvent>> = self.authority_events().iter().filter(|e| e.lamport < lamport).cloned().collect();
            self.fold_authority_of(&before).0
        })
    }

    /// The changes signed with a place before a change to their writer that had already come.
    fn backdated(&self, events: &[Arc<LogEvent>]) -> HashSet<String> {
        let mut dropped: HashSet<String> = HashSet::new();
        let subject_of = |e: &LogEvent| -> String {
            if e.kind == "role" {
                e.str("subject").unwrap_or("").to_string()
            } else {
                String::new()
            }
        };
        // Changes to somebody by somebody else, and whether anything of theirs came after with an earlier place.
        let mut about: Vec<&Arc<LogEvent>> = events
            .iter()
            .filter(|d| {
                let subject = subject_of(d);
                if !is_person_key(&subject) || subject == d.author {
                    return false;
                }
                let came = self.arrived_at(&d.id);
                events.iter().any(|e| e.author == subject && e.lamport < d.lamport && self.arrived_at(&e.id) > came)
            })
            .collect();
        if about.is_empty() {
            return dropped;
        }
        about.sort_by(|a, b| self.arrived_at(&a.id).partial_cmp(&self.arrived_at(&b.id)).unwrap_or(Ordering::Equal));
        for d in about {
            if dropped.contains(&d.id) {
                continue;
            }
            let came = self.arrived_at(&d.id);
            let before: Vec<Arc<LogEvent>> = events.iter().filter(|e| !dropped.contains(&e.id) && self.arrived_at(&e.id) <= came).cloned().collect();
            if !self.fold_authority_of(&before).1.contains(&d.id) {
                continue;
            }
            let subject = subject_of(d);
            for e in events {
                if e.author == subject && e.lamport < d.lamport && self.arrived_at(&e.id) > came {
                    dropped.insert(e.id.clone());
                }
            }
        }
        dropped
    }

    fn fold_authority_of(&self, all: &[Arc<LogEvent>]) -> (Authority, HashSet<String>) {
        let mut auth = Authority::new(&self.founder);
        let mut took: HashSet<String> = HashSet::new();
        for e in all {
            if self.authority_step(&mut auth, e) {
                took.insert(e.id.clone());
            }
        }
        (auth, took)
    }

    fn authority_step(&self, auth: &mut Authority, e: &LogEvent) -> bool {
        if e.kind == "level" {
            let id = e.text("id");
            if !((1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())) {
                return false;
            }
            let was = auth.levels.get(&id).cloned();
            let name = js::take_trim(&e.text("name"), 24);
            if id == OWNER {
                // A name and a colour: what the owner may do, and where the level sits, never change.
                let Some(was) = was else { return false };
                if !auth.may_edit(&e.author, &was) || e.is_true("gone") || name.is_empty() {
                    return false;
                }
                auth.levels.insert(id, Level { name, colour: clean_colour(e.body.get("colour")), ..was });
                return true;
            }
            match &was {
                Some(was) if !auth.may_edit(&e.author, was) => return false,
                None if !auth.can(&e.author, "levels") => return false,
                _ => {}
            }
            let mine = auth.level_of(&e.author).clone();
            if e.is_true("gone") {
                if id == MEMBER || was.is_none() {
                    return false;
                }
                auth.levels.shift_remove(&id);
                auth.placed.retain(|_, at| *at != id);
                return true;
            }
            if name.is_empty() {
                return false;
            }
            let rank = if id == MEMBER { 0.0 } else { js::number_of(e.body.get("rank")) };
            if !rank.is_finite() || (id != MEMBER && (rank <= 0.0 || rank >= mine.rank)) {
                return false;
            }
            let asked: Vec<String> = e.body.get("can").and_then(Value::as_array).map(|a| a.iter().map(js::to_js_string).collect()).unwrap_or_default();
            let can: Vec<String> = all_permissions().into_iter().filter(|p| asked.contains(p) && mine.has(p)).collect();
            auth.levels.insert(id.clone(), Level { id, name, colour: clean_colour(e.body.get("colour")), rank, can });
            return true;
        }
        if e.kind != "role" {
            return false;
        }
        let subject = e.text("subject");
        if !is_person_key(&subject) || subject == auth.founder {
            return false;
        }
        let role = e.text("role");
        if role == "kicked" {
            if !auth.may_remove(&e.author, &subject) {
                return false;
            }
            auth.kicked_at.insert(subject.clone(), e.lamport);
            auth.kicked_arrival.insert(subject.clone(), self.arrived_at(&e.id));
            if e.is_true("ban") {
                auth.banned_at.insert(subject, e.lamport);
                auth.bans.push(e.lamport);
            }
            return true;
        }
        let Some(level) = auth.levels.get(&role).cloned() else { return false };
        if level.id == OWNER {
            return false;
        }
        if auth.kicked_at.contains_key(&subject) {
            if !auth.may_remove(&e.author, &subject) && !auth.may_place(&e.author, &subject) {
                return false;
            }
            auth.kicked_at.remove(&subject);
            auth.kicked_arrival.remove(&subject);
            auth.banned_at.remove(&subject);
            auth.let_back_at.insert(subject.clone(), e.lamport);
            if level.id == MEMBER {
                auth.placed.remove(&subject);
                return true;
            }
        }
        if !auth.may_place(&e.author, &subject) || !auth.may_give(&e.author, &level) {
            return false;
        }
        if level.id == MEMBER {
            auth.placed.remove(&subject);
        } else {
            auth.placed.insert(subject, level.id);
        }
        true
    }

    pub fn roles(&self) -> Arc<IndexMap<String, String>> {
        self.cached("roles", || {
            let auth = self.authority();
            let mut out = IndexMap::new();
            if !self.founder.is_empty() {
                out.insert(self.founder.clone(), OWNER.to_string());
            }
            for e in self.all().iter() {
                if e.kind != "role" {
                    continue;
                }
                let subject = e.text("subject");
                if is_person_key(&subject) {
                    let role = auth.role_of(&subject);
                    out.insert(subject, role);
                }
            }
            out
        })
    }

    pub fn can(&self, key: &str, what: &str) -> bool {
        self.authority().can(key, what)
    }

    pub fn reset_at(&self) -> f64 {
        *self.cached("resetAt", || {
            let auth = self.authority();
            let mut mark = 0.0;
            for e in self.all().iter() {
                if e.kind != "reset" || !auth.can(&e.author, "space") {
                    continue;
                }
                let before = match e.body.get("before") {
                    None | Some(Value::Null) => 0.0,
                    v => js::number_of(v),
                };
                if before.is_finite() && before > mark {
                    mark = before;
                }
            }
            mark
        })
    }

    pub fn closed(&self) -> bool {
        *self.cached("closed", || {
            let auth = self.authority();
            self.all().iter().any(|e| e.kind == "close" && auth.can(&e.author, "space"))
        })
    }

    pub fn pinned(&self) -> Arc<HashSet<String>> {
        self.cached("pinned", || {
            let auth = self.authority();
            let mut on = HashSet::new();
            for e in self.all().iter() {
                if e.kind != "pin" || !auth.can(&e.author, "pin") {
                    continue;
                }
                let target = e.text("target");
                if !is_hex(&target, 64) {
                    continue;
                }
                if is_false(&e.body, "on") {
                    on.remove(&target);
                } else {
                    on.insert(target);
                }
            }
            on
        })
    }

    pub fn role_of(&self, pubkey: &str) -> String {
        self.authority().role_of(pubkey)
    }

    pub fn space_name(&self) -> String {
        (*self.cached("spaceName", || {
            let mut name = String::new();
            let auth = self.authority();
            for e in self.all().iter() {
                if e.kind != "space" || !auth.can(&e.author, "space") {
                    continue;
                }
                let claimed = js::take_trim(&e.text("name"), 32);
                if !claimed.is_empty() {
                    name = claimed;
                }
            }
            name
        }))
        .clone()
    }

    /// The space's picture, or '' for its initials. The newest one from a level that may change the space wins.
    pub fn space_picture(&self) -> String {
        (*self.cached("spacePicture", || {
            let mut picture = String::new();
            let auth = self.authority();
            for e in self.all().iter() {
                if e.kind != "space" || !e.body.contains_key("picture") || !auth.can(&e.author, "space") {
                    continue;
                }
                picture = clean_space_picture(e.body.get("picture"));
            }
            picture
        }))
        .clone()
    }

    /// How good voices and shared screens may be. The newest choice from a level that may change the
    /// space wins, for each of the two. Anything but one of the choices is no limit.
    pub fn quality(&self) -> Quality {
        *self.cached("quality", || {
            let mut q = Quality::default();
            let auth = self.authority();
            for e in self.all().iter() {
                if e.kind != "space" || !(e.body.contains_key("voiceKbps") || e.body.contains_key("screenRows")) || !auth.can(&e.author, "space") {
                    continue;
                }
                let chosen = |key: &str, choices: &[u32]| e.body.get(key).map(|v| v.as_u64().filter(|n| choices.iter().any(|c| *c as u64 == *n)).unwrap_or(0) as u32);
                q.voice_kbps = chosen("voiceKbps", &VOICE_QUALITIES).unwrap_or(q.voice_kbps);
                q.screen_rows = chosen("screenRows", &SCREEN_QUALITIES).unwrap_or(q.screen_rows);
            }
            q
        })
    }

    fn hook_pubs(&self) -> Arc<HashSet<String>> {
        self.cached("hookPubs", || self.hooks().iter().map(|h| h.pubkey.clone()).collect())
    }

    /// Every event that counts, in agreed order. After a ban, what people without admission write
    /// is left out: they came in with an old invite.
    pub fn all(&self) -> Events {
        (*self.cached("visible", || {
            let ok = self.admitted();
            let raw = self.everything();
            let hooks = self.hook_pubs();
            // A webhook only posts. Its key is in the log, so anything else signed with it is not its own.
            let Some(ok) = ok.as_ref() else {
                if hooks.is_empty() {
                    return raw;
                }
                return Arc::new(raw.iter().filter(|e| !hooks.contains(&e.author) || is_hook_kind(&e.kind)).cloned().collect::<Vec<_>>());
            };
            let auth = self.authority();
            // A removed person's own events stay: the removal already decides what of theirs is shown.
            Arc::new(
                raw.iter()
                    .filter(|e| {
                        if hooks.contains(&e.author) {
                            is_hook_kind(&e.kind)
                        } else {
                            ok.contains(&e.author) || auth.is_kicked(&e.author) || e.kind == "key" || e.kind == "join"
                        }
                    })
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        }))
        .clone()
    }

    /// The ban whose new key is made, and that key's place in key_epochs(). A ban whose key is
    /// still to come waits: until then the ban before it stands.
    fn ban_epoch(&self) -> Option<(i64, usize)> {
        *self.cached("banEpoch", || {
            let auth = self.authority();
            let epochs = self.key_epochs();
            for ban in auth.bans.iter().rev() {
                if let Some(at) = epochs.iter().position(|e| e.covers >= *ban) {
                    return Some((*ban, at));
                }
            }
            None
        })
    }

    /// Whether somebody was ever banned here, so the code alone no longer lets a person in.
    pub fn invites_closed(&self) -> bool {
        self.ban_epoch().is_some()
    }

    /// After a ban, the people let in: whoever made the space, whoever may remove people, whoever
    /// was let back in since, and whoever was given the key made for the ban or a newer one by
    /// somebody already let in. None when nobody was banned: then the code lets anybody in.
    pub fn admitted(&self) -> Arc<Option<HashSet<String>>> {
        self.cached("admitted", || {
            let (ban, at) = self.ban_epoch()?;
            let auth = self.authority();
            let ids: HashSet<String> = self.key_epochs()[at..].iter().map(|e| e.id.clone()).collect();
            let mut out: HashSet<String> = HashSet::new();
            if !self.founder.is_empty() {
                out.insert(self.founder.clone());
            }
            for (key, when) in &auth.let_back_at {
                if *when > ban {
                    out.insert(key.clone());
                }
            }
            let everything = self.everything();
            let copies: Vec<&Arc<LogEvent>> = everything.iter().filter(|e| e.kind == "key" && ids.contains(&e.text("id"))).collect();
            // Round again while it grows: a copy counts once its giver counts.
            let mut grew = true;
            while grew {
                grew = false;
                for e in &copies {
                    if !out.contains(&e.author) && !auth.can(&e.author, "remove") {
                        continue;
                    }
                    let Some(boxes) = e.body.get("boxes").and_then(Value::as_object) else { continue };
                    for person in boxes.keys() {
                        if !is_person_key(person) || out.contains(person) {
                            continue;
                        }
                        out.insert(person.clone());
                        grew = true;
                    }
                }
            }
            out.retain(|key| !auth.is_kicked(key));
            Some(out)
        })
    }

    /// The keys made for the ban and after it: after a ban, a signal under an older key is not heard.
    pub fn keys_since_ban(&self) -> Vec<String> {
        match self.ban_epoch() {
            Some((_, at)) => self.key_epochs()[at..].iter().map(|e| e.id.clone()).collect(),
            None => vec![],
        }
    }

    /// Passes in invites made since the ban, by people let in. A newcomer shows one to get the key.
    pub fn passes(&self) -> Arc<Vec<String>> {
        self.cached("passes", || {
            let Some((ban, _)) = self.ban_epoch() else { return vec![] };
            let admitted = self.admitted();
            let Some(ok) = admitted.as_ref() else { return vec![] };
            let auth = self.authority();
            let mut out: IndexSet<String> = IndexSet::new();
            for e in self.everything().iter() {
                if e.kind != "invite" || e.lamport <= ban {
                    continue;
                }
                if !ok.contains(&e.author) && !auth.can(&e.author, "remove") {
                    continue;
                }
                let pass = clean_pass(e.body.get("pass"));
                if !pass.is_empty() {
                    out.insert(pass);
                }
            }
            out.into_iter().collect()
        })
    }

    /// The newest pass this person put in an invite since the ban, or ''.
    pub fn pass_of(&self, author: &str) -> String {
        let Some((ban, _)) = self.ban_epoch() else { return String::new() };
        for e in self.everything().iter().rev() {
            if e.lamport <= ban {
                break;
            }
            if e.kind == "invite" && e.author == author {
                let pass = clean_pass(e.body.get("pass"));
                if !pass.is_empty() {
                    return pass;
                }
            }
        }
        String::new()
    }

    /// What each person showed when they came in with an invite made after a ban.
    pub fn joins(&self) -> Arc<IndexMap<String, Vec<String>>> {
        self.cached("joins", || {
            let mut out: IndexMap<String, Vec<String>> = IndexMap::new();
            for e in self.everything().iter() {
                if e.kind != "join" {
                    continue;
                }
                let proof = e.text("proof");
                if !is_hex(&proof, 64) {
                    continue;
                }
                let list = out.entry(e.author.clone()).or_default();
                list.push(proof);
                if list.len() > 8 {
                    list.remove(0);
                }
            }
            out
        })
    }

    /// The channels you may see.
    pub fn channels(&self, voice: bool) -> Vec<String> {
        self.channel_list(voice).into_iter().map(|c| c.name).collect()
    }

    /// The channels you may see, as `me`.
    pub fn channel_list(&self, voice: bool) -> Vec<ChannelInfo> {
        let auth = self.authority();
        self.every_channel(voice).iter().filter(|c| may_enter(&auth, &self.me, &c.levels)).cloned().collect()
    }

    /// Whether this person is heard in this voice channel.
    pub fn may_talk(&self, key: &str, name: &str) -> bool {
        let channels = self.every_channel(true);
        let Some(info) = channels.iter().find(|c| c.name == name) else { return true };
        if !info.no_talking {
            return true;
        }
        let auth = self.authority();
        key == auth.founder || auth.can(key, "channels")
    }

    /// Whether this person may see and use this channel.
    pub fn may_enter(&self, key: &str, name: &str, voice: bool) -> bool {
        let channels = self.every_channel(voice);
        match channels.iter().find(|c| c.name == name) {
            None => true,
            Some(info) => may_enter(&self.authority(), key, &info.levels),
        }
    }

    /// Deleted by somebody who could, and not made again since. A channel not heard of yet is not.
    pub fn was_dropped(&self, name: &str, voice: bool) -> bool {
        self.cached(if voice { "voiceDropped" } else { "textDropped" }, || {
            let auth = self.authority();
            let mut gone: HashSet<String> = HashSet::new();
            for e in self.all().iter() {
                if e.kind != "channel" || e.is_true("voice") != voice || !auth.can(&e.author, "channels") {
                    continue;
                }
                let channel = clean_channel(&e.text("name"));
                if e.is_true("gone") {
                    gone.insert(channel);
                } else {
                    gone.remove(&channel);
                }
            }
            gone
        })
        .contains(name)
    }

    /// Every channel, those kept to some levels too.
    pub fn every_channel(&self, voice: bool) -> Arc<Vec<ChannelInfo>> {
        self.cached(if voice { "voiceChannels" } else { "textChannels" }, || self.fold_channels(voice))
    }

    fn fold_channels(&self, voice: bool) -> Vec<ChannelInfo> {
        let default_name = if voice { DEFAULT_VOICE } else { DEFAULT_CHANNEL };
        let mut names: IndexSet<String> = IndexSet::new();
        names.insert(default_name.to_string());
        let mut label: HashMap<String, String> = HashMap::new();
        let mut topic: HashMap<String, String> = HashMap::new();
        let mut emoji: HashMap<String, String> = HashMap::new();
        let mut levels: HashMap<String, Vec<String>> = HashMap::new();
        let mut nsfw: HashSet<String> = HashSet::new();
        let mut media_only: HashSet<String> = HashSet::new();
        let mut no_talking: HashSet<String> = HashSet::new();
        let mut gone: HashSet<String> = HashSet::new();
        let auth = self.authority();
        // The newest order somebody who keeps the channels put them in.
        let mut order: Vec<String> = Vec::new();

        fn flag(set: &mut HashSet<String>, body: &Map<String, Value>, key: &str, name: &str) {
            if is_true(body, key) {
                set.insert(name.to_string());
            } else if is_false(body, key) {
                set.remove(name);
            }
        }

        for e in self.all().iter() {
            if e.kind == "channel" {
                if !auth.can(&e.author, "channels") || e.is_true("voice") != voice {
                    continue;
                }
                if let Some(list) = e.body.get("order").and_then(Value::as_array) {
                    order = clean_order(list);
                    continue;
                }
                let name = clean_channel(&e.text("name"));
                if name.is_empty() {
                    continue;
                }
                names.insert(name.clone());
                if let Some(shown) = e.str("label") {
                    let shown = js::take_trim(shown, 32);
                    if !shown.is_empty() {
                        label.insert(name.clone(), shown);
                    }
                }
                if let Some(words) = e.str("topic") {
                    topic.insert(name.clone(), js::take_trim(words, 140));
                }
                if let Some(one) = e.str("emoji") {
                    emoji.insert(name.clone(), clean_channel_emoji(one));
                }
                if let Some(list) = e.body.get("levels").and_then(Value::as_array) {
                    levels.insert(name.clone(), clean_level_ids(list));
                }
                flag(&mut nsfw, &e.body, "nsfw", &name);
                flag(&mut media_only, &e.body, "mediaOnly", &name);
                flag(&mut no_talking, &e.body, "noTalking", &name);
                if e.is_true("gone") {
                    gone.insert(name);
                } else {
                    gone.remove(&name);
                }
            } else if !voice && e.kind == "said" && auth.can(&e.author, "channels") {
                names.insert(channel_of(e));
            }
        }

        gone.remove(default_name);
        // Everybody lands in the default channels, so they stay open to all.
        levels.remove(default_name);

        // In the order they were put in, and any channel it does not name after them, by name.
        let place: HashMap<&String, usize> = order.iter().enumerate().map(|(at, name)| (name, at)).collect();
        let rank = |name: &String| place.get(name).copied().unwrap_or(usize::MAX);
        let mut shown: Vec<String> = names.into_iter().filter(|name| !gone.contains(name)).collect();
        shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
        shown
            .into_iter()
            .map(|name| ChannelInfo {
                label: label.get(&name).filter(|l| !l.is_empty()).cloned().unwrap_or_else(|| name.clone()),
                topic: topic.get(&name).cloned().unwrap_or_default(),
                emoji: emoji.get(&name).cloned().unwrap_or_default(),
                levels: levels.get(&name).cloned().unwrap_or_default(),
                nsfw: nsfw.contains(&name),
                media_only: media_only.contains(&name),
                no_talking: no_talking.contains(&name),
                name,
            })
            .collect()
    }

    /// Shared notes. Anybody still in the space may write; the maker or a channel keeper may
    /// delete one, or keep it to some levels.
    pub fn notes(&self) -> Arc<Vec<NoteInfo>> {
        self.cached("notes", || self.fold_notes("note"))
    }

    /// Shared whiteboards: kept, seen and deleted as a note is.
    pub fn whiteboards(&self) -> Arc<Vec<NoteInfo>> {
        self.cached("whiteboards", || self.fold_notes("whiteboard"))
    }

    /// The tldraw records on a whiteboard: its shapes, the arrows' bindings, and its pages. The
    /// last write to a record, in the order of the log, wins, so every device ends on the same
    /// board. A record taken away stays as { id, gone: true }.
    pub fn whiteboard_records(&self, id: &str) -> Arc<Vec<Map<String, Value>>> {
        self.cached(&format!("whiteboardRecords:{id}"), || {
            let boards = self.whiteboards();
            let Some(board) = boards.iter().find(|b| b.id == id) else { return vec![] };
            let auth = self.authority();
            let hooks = self.hook_pubs();
            let mut records: IndexMap<String, Map<String, Value>> = IndexMap::new();
            for e in self.all().iter() {
                if e.kind != "whiteboard" || e.str("id") != Some(id) {
                    continue;
                }
                let Some(list) = e.body.get("records").and_then(Value::as_array) else { continue };
                if auth.is_kicked(&e.author) || hooks.contains(&e.author) || !may_open_note(&auth, &e.author, board) {
                    continue;
                }
                for raw in list.iter().take(MAX_RECORDS_PER_EVENT) {
                    if let Some(entry) = clean_whiteboard_entry(raw) {
                        let key = entry.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                        records.insert(key, entry);
                    }
                }
            }
            records.into_values().collect()
        })
    }

    /// The notes and the whiteboards, which are kept the same way.
    fn fold_notes(&self, kind: &str) -> Vec<NoteInfo> {
        let auth = self.authority();
        let mut notes: IndexMap<String, NoteInfo> = IndexMap::new();
        let mut gone: HashSet<String> = HashSet::new();
        let hooks = self.hook_pubs();
        let all = self.all();
        // Its maker wrote to it first, in the order the server kept them. Not first by place, which
        // anybody can sign as earlier, and so take a note over.
        let mut makers: HashMap<String, String> = HashMap::new();
        let mut steps: HashMap<String, Vec<TextStep>> = HashMap::new();
        let mut arrived: Vec<&Arc<LogEvent>> = all.iter().filter(|e| e.kind == kind && !e.is_true("gone")).collect();
        arrived.sort_by(|a, b| self.arrived_at(&a.id).partial_cmp(&self.arrived_at(&b.id)).unwrap_or(Ordering::Equal));
        for e in arrived {
            let id = clean_note_id(e.body.get("id"));
            if !id.is_empty() {
                makers.entry(id).or_insert_with(|| e.author.clone());
            }
        }
        for e in all.iter() {
            if e.kind != kind || auth.is_kicked(&e.author) || hooks.contains(&e.author) {
                continue;
            }
            let id = clean_note_id(e.body.get("id"));
            if id.is_empty() || gone.contains(&id) {
                continue;
            }
            if !notes.contains_key(&id) {
                if e.is_true("gone") {
                    continue;
                }
                let maker = makers.get(&id).cloned().unwrap_or_else(|| e.author.clone());
                notes.insert(
                    id.clone(),
                    NoteInfo { id: id.clone(), title: "Untitled".into(), text: String::new(), version: String::new(), maker, by: e.author.clone(), at: e.at, lamport: e.lamport, levels: vec![] },
                );
            }
            let note = notes.get_mut(&id).unwrap();
            let keeper = e.author == note.maker || auth.can(&e.author, "channels");
            if e.is_true("gone") {
                if !keeper {
                    continue;
                }
                notes.shift_remove(&id);
                gone.insert(id);
                continue;
            }
            if !may_open_note(&auth, &e.author, note) {
                continue;
            }
            if let Some(list) = e.body.get("levels").and_then(Value::as_array) {
                if keeper {
                    note.levels = clean_level_ids(list);
                }
            }
            if let Some(title) = e.str("title") {
                let title = clean_note_title(title);
                note.title = if title.is_empty() { "Untitled".into() } else { title };
            }
            let writes = kind == "note" && (e.str("text").is_some() || e.body.contains_key("edits"));
            if writes {
                steps.entry(id.clone()).or_default().push(TextStep {
                    id: e.id.clone(),
                    base: e.str("base").map(str::to_string),
                    text: e.str("text").map(str::to_string),
                    edits: e.body.get("edits").cloned(),
                });
            }
            let changed = e.str("title").is_some() || if kind == "note" { writes } else { e.body.get("records").is_some_and(Value::is_array) };
            if !changed {
                continue;
            }
            note.by = e.author.clone();
            note.at = e.at;
            note.lamport = e.lamport;
        }
        if kind == "note" {
            let mut texts = self.note_texts.borrow_mut();
            for note in notes.values_mut() {
                let (text, version) = texts.fold(&note.id, steps.get(&note.id).map(Vec::as_slice).unwrap_or(&[]));
                note.text = text;
                note.version = version;
            }
            texts.keep_only(&notes.keys().cloned().collect());
        }
        let mut out: Vec<NoteInfo> = notes.into_values().filter(|note| may_open_note(&auth, &self.me, note)).collect();
        out.sort_by(|a, b| locale_cmp(&a.title, &b.title));
        out
    }

    /// Sounds people added to the soundboard. The adder or a channel keeper may rename one or take it off.
    pub fn board_sounds(&self) -> Arc<Vec<BoardSound>> {
        self.cached("board", || {
            let auth = self.authority();
            let mut sounds: IndexMap<String, BoardSound> = IndexMap::new();
            let mut gone: HashSet<String> = HashSet::new();
            let label_of = |e: &LogEvent| js::tidy(&e.text("label"), 24);
            for e in self.all().iter() {
                if e.kind != "board" || e.is_true("group") || auth.is_kicked(&e.author) {
                    continue;
                }
                // Only somebody whose level has the soundboard adds to it, or changes a sound on it.
                if !e.is_true("gone") && !auth.can(&e.author, "soundboard") {
                    continue;
                }
                let id = clean_note_id(e.body.get("id"));
                if id.is_empty() || gone.contains(&id) {
                    continue;
                }
                let had = sounds.get(&id).cloned();
                if e.is_true("gone") {
                    let Some(had) = had else { continue };
                    if e.author != had.maker && !auth.can(&e.author, "channels") {
                        continue;
                    }
                    sounds.shift_remove(&id);
                    gone.insert(id);
                    continue;
                }
                if let Some(had) = had {
                    // A move to another group: anybody who may add a sound may sort the board.
                    if e.str("in").is_some() && !e.body.contains_key("label") {
                        sounds.insert(id, BoardSound { group: clean_note_id(e.body.get("in")), ..had });
                        continue;
                    }
                    // A new name or emoji, from whoever added it or a channel keeper. The sound stays.
                    if e.author != had.maker && !auth.can(&e.author, "channels") {
                        continue;
                    }
                    let label = label_of(e);
                    let emoji = one_emoji(&e.text("emoji"));
                    sounds.insert(
                        id,
                        BoardSound { label: if label.is_empty() { had.label.clone() } else { label }, emoji: if emoji.is_empty() { had.emoji.clone() } else { emoji }, ..had },
                    );
                    continue;
                }
                let files = clean_files(Some(&Value::Array(vec![e.body.get("file").cloned().unwrap_or(Value::Null)])));
                let Some(file) = files.into_iter().next() else { continue };
                if sounds.len() >= MAX_BOARD_SOUNDS {
                    continue;
                }
                let label = label_of(e);
                let emoji = one_emoji(&e.text("emoji"));
                sounds.insert(
                    id.clone(),
                    BoardSound {
                        id,
                        label: if label.is_empty() { "Sound".into() } else { label },
                        emoji: if emoji.is_empty() { "🔊".into() } else { emoji },
                        file,
                        maker: e.author.clone(),
                        group: clean_note_id(e.body.get("in")),
                    },
                );
            }
            sounds.into_values().collect()
        })
    }

    /// The groups the soundboard is sorted into.
    pub fn board_groups(&self) -> Arc<Vec<BoardGroup>> {
        self.cached("board-groups", || {
            let auth = self.authority();
            let mut groups: IndexMap<String, BoardGroup> = IndexMap::new();
            let mut gone: HashSet<String> = HashSet::new();
            for e in self.all().iter() {
                if e.kind != "board" || !e.is_true("group") || auth.is_kicked(&e.author) {
                    continue;
                }
                if !e.is_true("gone") && !auth.can(&e.author, "soundboard") {
                    continue;
                }
                let id = clean_note_id(e.body.get("id"));
                if id.is_empty() || gone.contains(&id) {
                    continue;
                }
                let had = groups.get(&id).cloned();
                if let Some(had) = &had {
                    if e.author != had.maker && !auth.can(&e.author, "channels") {
                        continue;
                    }
                }
                if e.is_true("gone") {
                    if had.is_none() {
                        continue;
                    }
                    groups.shift_remove(&id);
                    gone.insert(id);
                    continue;
                }
                let label = js::tidy(&e.text("label"), 24);
                let emoji = one_emoji(&e.text("emoji"));
                if let Some(had) = had {
                    groups.insert(id, BoardGroup { label: if label.is_empty() { had.label.clone() } else { label }, emoji: if emoji.is_empty() { had.emoji.clone() } else { emoji }, ..had });
                    continue;
                }
                if groups.len() >= MAX_BOARD_GROUPS {
                    continue;
                }
                groups.insert(
                    id.clone(),
                    BoardGroup { id, label: if label.is_empty() { "Group".into() } else { label }, emoji: if emoji.is_empty() { "📁".into() } else { emoji }, maker: e.author.clone() },
                );
            }
            groups.into_values().collect()
        })
    }

    fn deleted_channels(&self) -> HashSet<String> {
        let live: HashSet<String> = self.every_channel(false).iter().map(|c| c.name.clone()).collect();
        let mut gone = HashSet::new();
        let auth = self.authority();
        for e in self.all().iter() {
            if e.kind != "channel" || !auth.can(&e.author, "channels") || e.is_true("voice") {
                continue;
            }
            let name = clean_channel(&e.text("name"));
            if !name.is_empty() && !live.contains(&name) {
                gone.insert(name);
            }
        }
        gone
    }

    /// When each text channel was Media only, in log order: from the event that turned it on to
    /// the one that turned it off, or the end of time.
    fn media_only_spans(&self) -> Arc<HashMap<String, Vec<(i64, i64)>>> {
        self.cached("mediaOnly", || {
            let auth = self.authority();
            let mut spans: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
            for e in self.all().iter() {
                let Some(on) = e.body.get("mediaOnly").and_then(Value::as_bool) else { continue };
                if e.kind != "channel" || e.is_true("voice") || !auth.can(&e.author, "channels") {
                    continue;
                }
                let name = clean_channel(&e.text("name"));
                if name.is_empty() {
                    continue;
                }
                let list = spans.entry(name).or_default();
                let open = list.last().is_some_and(|s| s.1 == i64::MAX);
                if on && !open {
                    list.push((e.lamport, i64::MAX));
                } else if !on && open {
                    list.last_mut().unwrap().1 = e.lamport;
                }
            }
            spans
        })
    }

    /// Where each moved message is now, by its id. The newest move stands. Its writer may move it,
    /// and so may whoever may move messages, to a channel there is that the mover may enter.
    fn moved(&self, auth: &Authority) -> HashMap<String, String> {
        let mut writers: HashMap<&str, &str> = HashMap::new();
        let mut to: HashMap<String, String> = HashMap::new();
        let channels = self.every_channel(false);
        let there: HashMap<&str, &ChannelInfo> = channels.iter().map(|c| (c.name.as_str(), c)).collect();
        let hooks = self.hook_pubs();
        let all = self.all();
        for e in all.iter() {
            if e.kind == "said" || e.kind == "poll" {
                writers.insert(&e.id, &e.author);
                continue;
            }
            // Anybody can sign as a webhook: its key is in the log. It moves nothing, its own posts neither.
            if e.kind != "relocate" || hooks.contains(&e.author) {
                continue;
            }
            if auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                continue;
            }
            let target = e.text("target");
            let Some(writer) = writers.get(target.as_str()) else { continue };
            if e.author != *writer && !auth.can(&e.author, "relocate") {
                continue;
            }
            let channel = clean_channel(&e.text("channel"));
            if let Some(info) = there.get(channel.as_str()) {
                if may_enter(auth, &e.author, &info.levels) {
                    to.insert(target, channel);
                }
            }
        }
        to
    }

    /// Every message its readers see, in order, thread replies too.
    pub fn messages(&self) -> Arc<Vec<Arc<Message>>> {
        self.cached("messages", || self.fold_messages())
    }

    /// What a channel's readers see, thread replies excluded.
    pub fn messages_in(&self, channel: &str) -> Arc<Vec<Arc<Message>>> {
        self.cached(&format!("messages:{channel}"), || self.messages().iter().filter(|m| m.channel == channel && !m.in_thread).cloned().collect())
    }

    fn fold_messages(&self) -> Vec<Arc<Message>> {
        let mut out: Vec<Message> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let auth = self.authority();
        let cleared = self.reset_at();
        let removed = self.deleted_channels();
        let every = self.every_channel(false);
        let kept: HashMap<&str, &ChannelInfo> = every.iter().filter(|c| !c.levels.is_empty()).map(|c| (c.name.as_str(), c)).collect();
        let moved = self.moved(&auth);
        let hooks = self.hooks();
        let hook_by: HashMap<&str, &HookInfo> = hooks.iter().map(|h| (h.pubkey.as_str(), h)).collect();
        // What a webhook posts after it stopped, or after it was deleted, is not shown.
        let hook_late = |e: &LogEvent, hook: &HookInfo| hook.stopped_at.is_some_and(|at| e.lamport > at) || hook.gone_at.is_some_and(|at| e.lamport > at);
        // A thread's replies go where their first message goes.
        let place_of = |e: &LogEvent| -> String {
            if let Some(to) = moved.get(&e.id) {
                return to.clone();
            }
            if e.is_true("thread") {
                if let Some(to) = e.str("replyTo").and_then(|root| moved.get(root)) {
                    return to.clone();
                }
            }
            channel_of(e)
        };
        // Not for you to read, or written by somebody it is not for. Anybody with the space's key
        // can still open these lines; the app only keeps them out of sight.
        let shut = |e: &LogEvent, place: &str| -> bool {
            let Some(info) = kept.get(place) else { return false };
            // A webhook posts only into its own channel, so it counts as let in there.
            !may_enter(&auth, &self.me, &info.levels) || (!hook_by.contains_key(e.author.as_str()) && !may_enter(&auth, &e.author, &info.levels))
        };

        for e in self.all().iter() {
            if (e.lamport as f64) < cleared && clearable(&e.kind) {
                continue;
            }
            let hook = hook_by.get(e.author.as_str()).copied();
            if let Some(hook) = hook {
                if hook_late(e, hook) || !matches!(e.kind.as_str(), "said" | "edit" | "retract") {
                    continue;
                }
                if e.kind == "said" && channel_of(e) != hook.channel {
                    continue;
                }
            }
            if auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                continue;
            }
            match e.kind.as_str() {
                "poll" => {
                    let place = place_of(e);
                    if removed.contains(&place) || shut(e, &place) {
                        continue;
                    }
                    let question = js::take_trim(&e.text("question"), 200);
                    let options: Vec<String> = e
                        .body
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|raw| raw.iter().map(|o| js::take_trim(&js::to_js_string(o), 80)).filter(|o| !o.is_empty()).take(6).collect())
                        .unwrap_or_default();
                    if question.is_empty() || options.len() < 2 {
                        continue;
                    }
                    index.insert(e.id.clone(), out.len());
                    out.push(Message {
                        id: e.id.clone(),
                        author: e.author.clone(),
                        at: e.at,
                        lamport: e.lamport,
                        channel: place,
                        text: question.clone(),
                        poll: Some(Poll { question, options, ..Default::default() }),
                        ..Default::default()
                    });
                }
                "vote" => {
                    let Some(target) = index.get(&e.text("target")).map(|i| &mut out[*i]) else { continue };
                    let Some(poll) = target.poll.as_mut() else { continue };
                    let choice = js::number_of(e.body.get("choice"));
                    if choice.fract() != 0.0 || choice < 0.0 || choice >= poll.options.len() as f64 {
                        continue;
                    }
                    for who in poll.votes.values_mut() {
                        who.shift_remove(&e.author);
                    }
                    poll.votes.entry(choice as usize).or_default().insert(e.author.clone());
                }
                "said" => {
                    let place = place_of(e);
                    if removed.contains(&place) || shut(e, &place) {
                        continue;
                    }
                    let mut message = Message {
                        id: e.id.clone(),
                        author: e.author.clone(),
                        at: e.at,
                        lamport: e.lamport,
                        channel: place,
                        text: e.text("text"),
                        reply_to: e.str("replyTo").map(str::to_string),
                        in_thread: e.is_true("thread"),
                        emote: e.is_true("emote"),
                        live: e.is_true("live"),
                        files: clean_files(e.body.get("files")),
                        ..Default::default()
                    };
                    if let Some(hook) = hook {
                        message.hook = Some((hook.id.clone(), clean_web_address(e.body.get("avatar"))));
                        let name = clean_hook_name(e.body.get("name"));
                        message.name = if name.is_empty() { hook.name.clone() } else { name };
                        message.embeds = clean_embeds(e.body.get("embeds"));
                    }
                    index.insert(e.id.clone(), out.len());
                    out.push(message);
                }
                "edit" | "retract" | "react" => {
                    let Some(target) = index.get(&e.text("target")).map(|i| &mut out[*i]) else { continue };
                    if e.kind == "edit" {
                        if e.author != target.author {
                            continue;
                        }
                        // A webhook's edit that leaves out the words keeps them, as Discord's does.
                        if hook.is_none() || e.body.contains_key("text") {
                            target.text = e.text("text");
                        }
                        target.edited = true;
                        if hook.is_some() && e.body.get("embeds").is_some_and(Value::is_array) {
                            target.embeds = clean_embeds(e.body.get("embeds"));
                        }
                    } else if e.kind == "retract" {
                        if e.author != target.author && !auth.can(&e.author, "delete") {
                            continue;
                        }
                        target.retracted = true;
                        target.text.clear();
                        target.files.clear();
                        target.reactions.clear();
                    } else {
                        let emoji = one_emoji(&e.text("emoji"));
                        if emoji.is_empty() {
                            continue;
                        }
                        let who = target.reactions.entry(emoji.clone()).or_default();
                        if is_false(&e.body, "on") {
                            who.shift_remove(&e.author);
                        } else {
                            who.insert(e.author.clone());
                        }
                        if who.is_empty() {
                            target.reactions.shift_remove(&emoji);
                        }
                    }
                }
                _ => {}
            }
        }

        let pins = self.pinned();
        let names = self.names();
        let mut replies: HashMap<String, usize> = HashMap::new();
        for m in out.iter_mut() {
            if let Some(name) = names.get(&m.author) {
                m.name = name.clone();
            }
            m.pinned = pins.contains(&m.id);
            if m.in_thread && !m.retracted {
                if let Some(root) = &m.reply_to {
                    *replies.entry(root.clone()).or_default() += 1;
                }
            }
            if let Some(poll) = m.poll.as_mut() {
                let mut total = 0;
                for (choice, who) in &poll.votes {
                    total += who.len();
                    if who.contains(&self.me) {
                        poll.mine = Some(*choice);
                    }
                }
                poll.total = total;
            }
        }
        for m in out.iter_mut() {
            if let Some(count) = replies.get(&m.id) {
                m.replies = *count;
            }
        }

        // In a Media only channel, words alone are kept out of sight, as they stand after any edit.
        let spans = self.media_only_spans();
        let words_only = |m: &Message| -> bool {
            !m.in_thread
                && m.hook.is_none()
                && spans.get(&m.channel).is_some_and(|list| list.iter().any(|(from, to)| m.lamport > *from && m.lamport < *to))
                && !auth.can(&m.author, "channels")
                && (m.poll.is_some() || !has_media(&m.text, m.files.len()))
        };
        out.into_iter().filter(|m| !m.retracted && !words_only(m)).map(Arc::new).collect()
    }

    pub fn threads(&self) -> Arc<Vec<ThreadInfo>> {
        self.cached("threads", || {
            let all = self.messages();
            let mut latest: HashMap<&str, (f64, i64)> = HashMap::new();
            for m in all.iter() {
                let (true, Some(root)) = (m.in_thread, &m.reply_to) else { continue };
                let was = latest.entry(root.as_str()).or_insert((m.at, m.lamport));
                if m.at > was.0 {
                    was.0 = m.at;
                }
                if m.lamport > was.1 {
                    was.1 = m.lamport;
                }
            }
            let mut out: Vec<ThreadInfo> = Vec::new();
            for root in all.iter() {
                if root.replies == 0 {
                    continue;
                }
                let reply = latest.get(root.id.as_str());
                let last = reply.filter(|r| r.0 > root.at).map(|r| r.0).unwrap_or(root.at);
                let newest = reply.filter(|r| r.1 > root.lamport).map(|r| r.1).unwrap_or(root.lamport);
                out.push(ThreadInfo { root: root.clone(), replies: root.replies, last, newest });
            }
            out.sort_by(|a, b| b.last.partial_cmp(&a.last).unwrap_or(Ordering::Equal));
            out
        })
    }

    pub fn thread(&self, root_id: &str) -> Vec<Arc<Message>> {
        let all = self.messages();
        let Some(root) = all.iter().find(|m| m.id == root_id) else { return vec![] };
        let mut out = vec![root.clone()];
        out.extend(all.iter().filter(|m| m.in_thread && m.reply_to.as_deref() == Some(root_id)).cloned());
        out
    }

    /// Where each person's devices take a notification while Nook is closed, and what they want
    /// one for. The newest word from each device stands. Somebody removed gets none.
    pub fn push_targets(&self) -> Arc<IndexMap<String, Vec<PushTarget>>> {
        self.cached("pushTargets", || {
            let auth = self.authority();
            let mut devices: IndexMap<String, Option<PushTarget>> = IndexMap::new();
            for e in self.all().iter() {
                if e.kind != "push" {
                    continue;
                }
                let id = clean_note_id(e.body.get("id"));
                if id.is_empty() {
                    continue;
                }
                let target = if e.is_true("gone") { None } else { clean_push_target(&e.author, &id, &e.body) };
                devices.insert(format!("{}:{id}", e.author), target);
            }
            let mut out: IndexMap<String, Vec<PushTarget>> = IndexMap::new();
            for target in devices.into_values().flatten() {
                if auth.is_kicked(&target.person) {
                    continue;
                }
                out.entry(target.person.clone()).or_default().push(target);
            }
            out
        })
    }

    /// The webhooks: each posts as its own key, into one channel. Whoever may manage webhooks
    /// makes, renames and deletes them, and a webhook may delete itself. When somebody is removed,
    /// the space gets a new key and every webhook made before that stops.
    pub fn hooks(&self) -> Arc<Vec<HookInfo>> {
        self.cached("hooks", || {
            let auth = self.authority();
            let epochs = self.key_epochs();
            let mut by_id: IndexMap<String, HookInfo> = IndexMap::new();
            for e in self.everything().iter() {
                if e.kind != "hook" {
                    continue;
                }
                let id = e.text("id");
                if !is_hook_id(&id) {
                    continue;
                }
                let manager = auth.can(&e.author, "webhooks");
                let Some(held) = by_id.get_mut(&id) else {
                    if !manager {
                        continue;
                    }
                    let pubkey = e.text("pub");
                    let key = e.text("key");
                    let seed = e.text("seed");
                    let channel = clean_channel(&e.text("channel"));
                    let key_ok = key.len() == 44 && key.ends_with('=') && key[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
                    if !is_person_key(&pubkey) || !key_ok || !is_hex(&seed, 64) || channel.is_empty() {
                        continue;
                    }
                    // Its key is the one its seed makes. Otherwise a manager could name somebody's own
                    // key a webhook's, and what that person writes would be taken for the webhook's.
                    if public_key_of(&seed) != pubkey {
                        continue;
                    }
                    let stop = epochs.iter().find(|k| k.covers > e.lamport);
                    let name = clean_hook_name(e.body.get("name"));
                    by_id.insert(
                        id.clone(),
                        HookInfo {
                            id,
                            pubkey,
                            key,
                            seed,
                            channel,
                            name: if name.is_empty() { "Webhook".into() } else { name },
                            maker: e.author.clone(),
                            made: e.lamport,
                            stopped_at: stop.map(|k| k.covers),
                            gone_at: None,
                        },
                    );
                    continue;
                };
                if held.gone_at.is_some() || !(manager || e.author == held.pubkey) {
                    continue;
                }
                if e.is_true("gone") {
                    held.gone_at = Some(e.lamport);
                } else if manager && e.str("name").is_some() {
                    let name = clean_hook_name(e.body.get("name"));
                    if !name.is_empty() {
                        held.name = name;
                    }
                }
            }
            by_id.into_values().collect()
        })
    }

    /// The space's newer keys, oldest first: each made by somebody who may remove people.
    pub fn key_epochs(&self) -> Arc<Vec<KeyEpoch>> {
        self.cached("keyEpochs", || {
            let mut out: Vec<KeyEpoch> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for e in self.everything().iter() {
                // Made by somebody who could remove people then: one put on a lower level later does
                // not undo the keys they made, and one raised later did not make theirs as somebody trusted.
                if e.kind != "key" || !e.is_true("new") || !self.authority_at(e.lamport).can(&e.author, "remove") {
                    continue;
                }
                let id = e.text("id");
                if !is_key_id(&id) || seen.contains(&id) {
                    continue;
                }
                seen.insert(id.clone());
                // The removal it was made for, which a clock ahead of this one can put after it.
                // Within a day, so a key cannot claim to cover removals still to come.
                let after = js::number_or_zero(e.body.get("after")).min((e.lamport + KEY_COVERS_MS) as f64);
                out.push(KeyEpoch { id, lamport: e.lamport, covers: std::cmp::max(e.lamport, after as i64) });
            }
            out
        })
    }

    /// Whether this device holds the removal a key was made for. A server that keeps the removal
    /// back, and passes on the new key, would have the removed person look like somebody still
    /// here who lacks it, and be given a copy.
    pub fn holds_removal_for(&self, id: &str) -> bool {
        let everything = self.everything();
        let Some(made) = everything.iter().find(|e| e.kind == "key" && e.is_true("new") && e.str("id") == Some(id)) else { return true };
        let after = js::number_or_zero(made.body.get("after"));
        if after <= 0.0 {
            return true;
        }
        // At or after: a removal placed ahead of the clock is made a key for as if it were now.
        everything.iter().any(|e| e.kind == "role" && e.str("role") == Some("kicked") && e.lamport as f64 >= after)
    }

    /// The newest removal there is, and who wrote it.
    pub fn removal_at(&self, lamport: i64) -> Option<Arc<LogEvent>> {
        self.everything().iter().find(|e| e.kind == "role" && e.str("role") == Some("kicked") && e.lamport == lamport).cloned()
    }

    /// Every copy of a key sealed for this person. Whoever sealed it, it opens only to the key its id names.
    pub fn key_boxes(&self, person: &str) -> Arc<Vec<KeyBox>> {
        self.cached(&format!("keyBoxes:{person}"), || {
            let mut out = Vec::new();
            for e in self.everything().iter() {
                if e.kind != "key" {
                    continue;
                }
                let id = e.text("id");
                let sealed = e.body.get("boxes").and_then(Value::as_object).and_then(|b| b.get(person)).and_then(Value::as_str);
                if let Some(sealed) = sealed {
                    if is_key_id(&id) && js::len16(sealed) < 200 {
                        out.push(KeyBox { id, author: e.author.clone(), sealed: sealed.to_string() });
                    }
                }
            }
            out
        })
    }

    /// Who has a copy of this key: whoever made it, and whoever was given one by somebody who had it.
    pub fn key_holders(&self, id: &str) -> Arc<HashSet<String>> {
        self.cached(&format!("keyHolders:{id}"), || {
            let everything = self.everything();
            let copies: Vec<&Arc<LogEvent>> = everything.iter().filter(|e| e.kind == "key" && e.str("id") == Some(id)).collect();
            let mut out: HashSet<String> = HashSet::new();
            if let Some(made) = copies.iter().find(|e| e.is_true("new")) {
                out.insert(made.author.clone());
            }
            // Round again while it grows: a copy counts once its giver counts.
            let mut grew = true;
            while grew {
                grew = false;
                for e in &copies {
                    if !out.contains(&e.author) {
                        continue;
                    }
                    let Some(boxes) = e.body.get("boxes").and_then(Value::as_object) else { continue };
                    for person in boxes.keys() {
                        if !is_person_key(person) || out.contains(person) {
                            continue;
                        }
                        out.insert(person.clone());
                        grew = true;
                    }
                }
            }
            out
        })
    }

    /// Everybody in the space who is not removed: whoever made it, and whoever has written in it.
    pub fn key_members(&self) -> Arc<Vec<String>> {
        self.cached("keyMembers", || {
            let auth = self.authority();
            let mut people: IndexSet<String> = IndexSet::new();
            if !self.founder.is_empty() {
                people.insert(self.founder.clone());
            }
            for e in self.everything().iter() {
                people.insert(e.author.clone());
            }
            // A webhook is not a person. It never gets the space's key: its link would open the space.
            for hook in self.hooks().iter() {
                people.shift_remove(&hook.pubkey);
            }
            people.into_iter().filter(|p| is_person_key(p) && !auth.is_kicked(p)).collect()
        })
    }

    pub fn last_profile_at(&self, author: &str) -> f64 {
        self.all().iter().rev().find(|e| e.kind == "profile" && e.author == author).map(|e| e.at).unwrap_or(0.0)
    }

    pub fn avatars(&self) -> Arc<HashMap<String, String>> {
        self.cached("avatars", || {
            let mut out = HashMap::new();
            let auth = self.authority();
            let bots = self.bots();
            for e in self.all().iter() {
                if e.kind != "profile" && e.kind != "bot" {
                    continue;
                }
                // Somebody removed keeps the name and picture they had: they cannot pass as somebody else.
                if auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                    continue;
                }
                // A bot's picture, set by the person the bot says it belongs to.
                let given = given_to_bot(e, &bots);
                if e.kind == "bot" && given.is_none() {
                    continue;
                }
                let (whose, raw) = match &given {
                    Some(g) => (g.bot.clone(), g.avatar),
                    None => (e.author.clone(), e.body.get("avatar")),
                };
                let picture = clean_avatar(raw);
                if !picture.is_empty() {
                    out.insert(whose, picture);
                } else if raw.and_then(Value::as_str) == Some("") {
                    out.remove(&whose);
                }
            }
            out
        })
    }

    /// The name a bot's owner gave it, when that is its newest name: '' when the bot's own came after.
    pub fn name_from_owner(&self, bot: &str) -> String {
        let bots = self.bots();
        for e in self.all().iter().rev() {
            if e.kind == "profile" && e.author == bot && !e.text("name").is_empty() {
                return String::new();
            }
            if let Some(given) = given_to_bot(e, &bots) {
                if given.bot == bot && !given.name.is_empty() {
                    return given.name;
                }
            }
        }
        String::new()
    }

    /// The members that are programs, by what their newest profile says.
    pub fn bots(&self) -> Arc<HashMap<String, BotInfo>> {
        self.cached("bots", || {
            let mut out = HashMap::new();
            let auth = self.authority();
            for e in self.all().iter() {
                if e.kind != "profile" || auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                    continue;
                }
                match bot_of(&e.author, &e.body) {
                    Some(bot) => out.insert(e.author.clone(), bot),
                    None => out.remove(&e.author),
                };
            }
            out
        })
    }

    /// Like the pictures: a profile that says nothing about a cover leaves the last one alone.
    pub fn covers(&self) -> Arc<HashMap<String, String>> {
        self.cached("covers", || {
            let mut out = HashMap::new();
            let auth = self.authority();
            for e in self.all().iter() {
                if e.kind != "profile" || auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                    continue;
                }
                let cover = clean_cover(e.body.get("cover"));
                if !cover.is_empty() {
                    out.insert(e.author.clone(), cover);
                } else if e.str("cover") == Some("") {
                    out.remove(&e.author);
                }
            }
            out
        })
    }

    /// The newest name wins: what somebody calls themselves, or what a bot's owner calls it.
    pub fn names(&self) -> Arc<HashMap<String, String>> {
        self.cached("names", || {
            let mut names = HashMap::new();
            let auth = self.authority();
            let bots = self.bots();
            for e in self.all().iter() {
                if (e.kind != "profile" && e.kind != "bot") || auth.removed_by(&e.author, e.lamport, self.arrived_at(&e.id)) {
                    continue;
                }
                if e.kind == "bot" {
                    if let Some(given) = given_to_bot(e, &bots) {
                        if !given.name.is_empty() {
                            names.insert(given.bot, given.name);
                        }
                    }
                    continue;
                }
                let name = js::take16(&e.text("name"), 24).to_string();
                if !name.is_empty() {
                    names.insert(e.author.clone(), name);
                }
            }
            names
        })
    }

    pub fn last_seen(&self) -> Arc<HashMap<String, f64>> {
        self.cached("lastSeen", || {
            let mut out: HashMap<String, f64> = HashMap::new();
            for e in self.all().iter() {
                let was = out.entry(e.author.clone()).or_insert(0.0);
                if e.at > *was {
                    *was = e.at;
                }
            }
            out
        })
    }
}

pub fn channel_of(e: &LogEvent) -> String {
    let name = clean_channel(&e.text("channel"));
    if name.is_empty() {
        DEFAULT_CHANNEL.to_string()
    } else {
        name
    }
}

fn clean_push_target(person: &str, id: &str, body: &Map<String, Value>) -> Option<PushTarget> {
    let endpoint = str_of(body, "endpoint").unwrap_or("");
    let via = str_of(body, "via").unwrap_or("");
    let web = |raw: &str| -> bool {
        let Ok(url) = url::Url::parse(raw) else { return false };
        let local = url.scheme() == "http" && matches!(url.host_str(), Some("localhost") | Some("127.0.0.1"));
        js::len16(raw) <= 1024 && (url.scheme() == "https" || local) && url.username().is_empty() && url.password().is_none()
    };
    if !web(endpoint) || !web(via) {
        return None;
    }
    let p256dh = js::string_of(body.get("p256dh"));
    let secret = js::string_of(body.get("auth"));
    let b64url = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    // 65 bytes of an uncompressed point, and 16 of secret.
    if !b64url(&p256dh, 87) || !b64url(&secret, 22) {
        return None;
    }
    Some(PushTarget {
        person: person.to_string(),
        id: id.to_string(),
        endpoint: endpoint.to_string(),
        p256dh,
        auth: secret,
        via: via.trim_end_matches('/').to_string(),
        what: if str_of(body, "what") == Some("all") { "all".into() } else { "mentions".into() },
        text: !is_false(body, "text"),
        muted: is_true(body, "muted"),
        mute: body.get("mute").and_then(Value::as_array).map(|a| clean_order(a)).unwrap_or_default(),
        dnd: is_true(body, "dnd"),
    })
}
