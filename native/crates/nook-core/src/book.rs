//! This person's list of spaces, kept on each server they use, sealed with a key only their own
//! devices can make. Each device saves its copy there, and takes what the others saved, so the
//! list, what was read, and the synced settings are the same on all of them.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::task::JoinHandle;

use crate::bytes::{from_base64, now_ms, random_bytes, to_base64, to_hex};
use crate::cluster::{ask, ask_with, Ask};
use crate::crypto::{AesKey, IV_BYTES};
use crate::me::identity;
use crate::notice::{tell, Notice};
use crate::prefs::{local_prefs, take_prefs};
use crate::rt;
use crate::server::server_url;
use crate::store::{read_people, store, write_people};

const SERVERS_KEY: &str = "nook.servers.v1";
const OWN_KEY: &str = "nook.own.v1";
const DEFAULT_SERVER_KEY: &str = "nook.server.v1";
const SAVE_MS: u64 = 2000;
const SAVE_SOON_MS: u64 = 300;
const RETRY_MS: u64 = SAVE_MS * 10;
/// How often the list is asked for again while the app is in view.
pub const REFRESH_EVERY_MS: u64 = 20_000;

pub type Marks = HashMap<String, i64>;

/// One space on this person's list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomNote {
    pub room: String,
    pub secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(rename = "lastSeen", default)]
    pub last_seen: f64,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub founder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "marks")]
    pub read: Option<Marks>,
    #[serde(rename = "readDm", default, skip_serializing_if = "Option::is_none", deserialize_with = "marks")]
    pub read_dm: Option<Marks>,
    /// When it was last saved, by any device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<f64>,
    /// Left: kept, so a merge with an older copy does not bring the space back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<bool>,
    /// When this person last opened it themselves. Only that undoes a leave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<f64>,
    /// Whatever a newer client keeps that this one does not know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

fn marks<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Marks>, D::Error> {
    let raw = Option::<Value>::deserialize(d)?;
    Ok(raw.and_then(|v| v.as_object().cloned()).map(|m| m.into_iter().filter_map(|(k, v)| Some((k, v.as_f64()? as i64))).collect()))
}

impl RoomNote {
    pub fn is_gone(&self) -> bool {
        self.gone == Some(true)
    }

    pub fn is_closed(&self) -> bool {
        self.closed == Some(true)
    }

    /// Without what only the book uses.
    fn stripped(&self) -> RoomNote {
        RoomNote { changed: None, gone: None, joined: None, ..self.clone() }
    }

    /// Everything but the read marks and the times, to tell a save that only moved a mark.
    fn plain(&self) -> String {
        let bare = RoomNote { read: None, read_dm: None, last_seen: 0.0, changed: None, gone: None, joined: None, ..self.clone() };
        stable(&serde_json::to_value(bare).unwrap_or_default())
    }
}

/// JSON with sorted object keys, so equal values give equal strings.
pub fn stable(value: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&m[k]))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    crate::js::stringify(&sorted(value))
}

/// The furthest each device has read, channel by channel. A read mark never goes back.
fn furthest(a: &Option<Marks>, b: &Option<Marks>) -> Option<Marks> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let mut out = a.clone();
            for (key, at) in b {
                if *at > out.get(key).copied().unwrap_or(0) {
                    out.insert(key.clone(), *at);
                }
            }
            Some(out)
        }
        (a, b) => a.clone().or_else(|| b.clone()),
    }
}

fn marks_text(m: &Option<Marks>) -> String {
    stable(&serde_json::to_value(m).unwrap_or_default())
}

/// Which of two copies stands. A leave beats every save since by a device that only had the space
/// open in the background: only opening it again brings it back. Otherwise the newer copy stands.
fn winner(a: &RoomNote, b: &RoomNote) -> bool {
    // true: b stands.
    if a.is_gone() != b.is_gone() {
        let (gone, kept, b_is_kept) = if a.is_gone() { (a, b, true) } else { (b, a, false) };
        let kept_wins = kept.joined.unwrap_or(0.0) > gone.changed.unwrap_or(0.0);
        return kept_wins == b_is_kept;
    }
    b.changed.unwrap_or(0.0) > a.changed.unwrap_or(0.0)
}

struct Personal {
    id: String,
    token: String,
    key: AesKey,
}

fn personal() -> Personal {
    let me = identity();
    Personal {
        id: to_hex(&me.personal_bytes("nook-me-id")),
        token: to_hex(&me.personal_bytes("nook-me-write")),
        key: AesKey::new(&me.personal_bytes("nook-me-key")).unwrap(),
    }
}

fn seal(key: &AesKey, value: &Value) -> String {
    let iv: [u8; IV_BYTES] = random_bytes();
    let sealed = key.encrypt(&iv, crate::js::stringify(value).as_bytes(), &[]);
    format!("{}.{}", to_base64(&iv), to_base64(&sealed))
}

fn unseal(key: &AesKey, blob: &str) -> Option<Value> {
    let (iv, body) = blob.split_once('.')?;
    let plain = key.decrypt(&from_base64(iv)?, &from_base64(body)?, &[])?;
    serde_json::from_slice(&plain).ok()
}

fn notes_of(record: &Value) -> Vec<RoomNote> {
    record
        .get("notes")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter(|n| n.get("room").is_some_and(Value::is_string)).filter_map(|n| serde_json::from_value(n.clone()).ok()).collect())
        .unwrap_or_default()
}

struct BookState {
    notes: indexmap::IndexMap<String, RoomNote>,
    loaded: bool,
    timer: Option<JoinHandle<()>>,
    due: i64,
    erased: bool,
}

pub struct ServerBook {
    pub server: String,
    state: Mutex<BookState>,
    /// One load, one save at a time.
    loading: tokio::sync::Mutex<()>,
    saving: tokio::sync::Mutex<()>,
}

static BOOKS: Lazy<Mutex<HashMap<String, Arc<ServerBook>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn book_for(server: &str) -> Arc<ServerBook> {
    let url = server_url(server);
    BOOKS
        .lock()
        .entry(url.clone())
        .or_insert_with(|| {
            Arc::new(ServerBook {
                server: url,
                state: Mutex::new(BookState { notes: indexmap::IndexMap::new(), loaded: false, timer: None, due: 0, erased: false }),
                loading: tokio::sync::Mutex::new(()),
                saving: tokio::sync::Mutex::new(()),
            })
        })
        .clone()
}

/// Every book there is, so settings that changed are saved to each.
pub fn touch_all() {
    for server in known_servers() {
        book_for(&server).touch();
    }
}

/// Asks each server for what the other devices saved.
pub fn refresh_all() {
    let books: Vec<Arc<ServerBook>> = BOOKS.lock().values().cloned().collect();
    for book in books {
        rt::spawn(async move { book.refresh().await });
    }
}

/// This device lets go of the account, which stays as it is on the servers: no book saves again,
/// not even one that was about to.
pub fn let_go() {
    for book in BOOKS.lock().values() {
        let mut state = book.state.lock();
        state.erased = true;
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
    }
}

impl ServerBook {
    /// With a copy kept on this device, the list is there at once, and the server's answer comes
    /// after. Without one, it waits for the server.
    pub async fn load(self: &Arc<Self>) {
        let _one = self.loading.lock().await;
        if self.state.lock().loaded {
            return;
        }
        let kept = read_people(&self.server).and_then(|blob| unseal(&personal().key, &blob)).map(|r| notes_of(&r)).unwrap_or_default();
        if !kept.is_empty() {
            for note in kept {
                self.take(note);
            }
            self.state.lock().loaded = true;
            tell(Notice::RoomsChanged);
            let me = self.clone();
            rt::spawn(async move {
                if let Some(notes) = me.pull().await {
                    let any = !notes.is_empty();
                    for note in notes {
                        me.take(note);
                    }
                    if any {
                        tell(Notice::RoomsChanged);
                    }
                }
            });
            return;
        }
        if let Some(notes) = self.pull().await {
            self.state.lock().loaded = true;
            let any = !notes.is_empty();
            for note in notes {
                self.take(note);
            }
            if any {
                tell(Notice::RoomsChanged);
            }
        }
    }

    pub async fn list(self: &Arc<Self>) -> Vec<RoomNote> {
        self.load().await;
        self.state.lock().notes.values().filter(|n| !n.is_gone()).map(RoomNote::stripped).collect()
    }

    pub async fn get(self: &Arc<Self>, room: &str) -> Option<RoomNote> {
        self.load().await;
        self.state.lock().notes.get(room).filter(|n| !n.is_gone()).map(RoomNote::stripped)
    }

    /// Keeps a space's note. `joined` says this person opened it themselves: only that brings
    /// back a space they left.
    pub async fn put(self: &Arc<Self>, note: RoomNote, joined: bool) {
        self.load().await;
        let delay = {
            let mut state = self.state.lock();
            let was = state.notes.get(&note.room).cloned();
            if was.as_ref().is_some_and(RoomNote::is_gone) && !joined {
                return;
            }
            let now = now_ms() as f64;
            let mut own = note.clone();
            // What a newer client kept in it, this one does not know: it stays.
            if let Some(was) = was.as_ref() {
                for (k, v) in &was.rest {
                    own.rest.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            // Read on another device since this one last looked: that stays read.
            if let Some(was) = was.as_ref().filter(|w| !w.is_gone()) {
                own.read = furthest(&was.read, &own.read);
                own.read_dm = furthest(&was.read_dm, &own.read_dm);
            }
            own.server = Some(self.server.clone());
            own.changed = Some(now);
            own.joined = if joined { Some(now) } else { was.as_ref().and_then(|w| w.joined) };
            own.gone = None;
            state.notes.insert(note.room.clone(), own);
            let fresh = was.as_ref().is_none_or(RoomNote::is_gone);
            let only_read = !fresh && was.as_ref().unwrap().plain() == note.plain();
            if fresh {
                0
            } else if only_read {
                SAVE_MS
            } else {
                SAVE_SOON_MS
            }
        };
        self.later(delay);
    }

    pub async fn forget(self: &Arc<Self>, room: &str) {
        self.load().await;
        {
            let mut state = self.state.lock();
            let secret = state.notes.get(room).map(|n| n.secret.clone()).unwrap_or_default();
            state.notes.insert(
                room.to_string(),
                RoomNote { room: room.to_string(), secret, server: Some(self.server.clone()), changed: Some(now_ms() as f64), gone: Some(true), ..Default::default() },
            );
        }
        self.later(0);
    }

    pub fn touch(self: &Arc<Self>) {
        let me = self.clone();
        rt::spawn(async move {
            me.load().await;
            me.later(SAVE_MS);
        });
    }

    /// Saves now what is waiting to be saved.
    pub async fn flush(self: &Arc<Self>) {
        let waiting = self.state.lock().timer.take();
        if let Some(timer) = waiting {
            timer.abort();
            self.state.lock().due = 0;
            self.push().await;
        }
    }

    pub async fn refresh(self: &Arc<Self>) {
        if !self.state.lock().loaded {
            return;
        }
        if let Some(notes) = self.pull().await {
            for note in notes {
                self.take(note);
            }
        }
    }

    fn take(&self, note: RoomNote) {
        let (gone_now, read_moved) = {
            let mut state = self.state.lock();
            let held = state.notes.get(&note.room).cloned();
            let mut kept = match &held {
                Some(held) if !winner(held, &note) => held.clone(),
                _ => note.clone(),
            };
            // Whichever copy stands, each channel is read as far as any device read it.
            if let Some(held) = held.as_ref().filter(|_| !kept.is_gone()) {
                let read = furthest(&held.read, &note.read);
                let read_dm = furthest(&held.read_dm, &note.read_dm);
                if marks_text(&read) != marks_text(&kept.read) || marks_text(&read_dm) != marks_text(&kept.read_dm) {
                    kept.read = read;
                    kept.read_dm = read_dm;
                }
            }
            if held.as_ref() == Some(&kept) {
                return;
            }
            state.notes.insert(note.room.clone(), kept.clone());
            let gone_now = kept.is_gone() && held.as_ref().is_some_and(|h| !h.is_gone());
            let read_moved = held.as_ref().is_some_and(|h| !kept.is_gone() && (marks_text(&kept.read) != marks_text(&h.read) || marks_text(&kept.read_dm) != marks_text(&h.read_dm)));
            (gone_now, read_moved)
        };
        if gone_now {
            tell(Notice::RoomsChanged);
        }
        if read_moved {
            tell(Notice::ReadChanged { room: note.room });
        }
    }

    /// Empties this person's record on the server: what a deleted account leaves.
    pub async fn erase(self: &Arc<Self>) -> Result<(), String> {
        if let Some(timer) = self.state.lock().timer.take() {
            timer.abort();
        }
        self.state.lock().erased = true;
        let _saving = self.saving.lock().await;
        let Personal { id, token, .. } = personal();
        let res = ask_with(
            &self.server,
            &format!("/api/v1/people/{id}"),
            Ask { method: reqwest::Method::PUT, headers: vec![("content-type", "application/json".into()), ("x-nook-write", token)], body: Some(br#"{"blob":""}"#.to_vec()), ..Default::default() },
        )
        .await;
        match res {
            Some(res) if res.status().is_success() => {
                write_people(&self.server, "");
                Ok(())
            }
            other => {
                self.state.lock().erased = false;
                Err(format!("{} did not empty your record ({}).", self.server, other.map(|r| r.status().as_u16().to_string()).unwrap_or_else(|| "no answer".into())))
            }
        }
    }

    fn later(self: &Arc<Self>, delay: u64) {
        tell(Notice::RoomsChanged);
        self.schedule(delay);
    }

    fn schedule(self: &Arc<Self>, delay: u64) {
        let at = now_ms() + delay as i64;
        let mut state = self.state.lock();
        if state.timer.is_some() && state.due <= at {
            return;
        }
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        state.due = at;
        let me = self.clone();
        state.timer = Some(rt::spawn(async move {
            rt::sleep(delay).await;
            {
                let mut state = me.state.lock();
                state.timer = None;
                state.due = 0;
            }
            me.push().await;
        }));
    }

    /// None when unreadable: a save must never overwrite a record it could not read.
    async fn pull(&self) -> Option<Vec<RoomNote>> {
        let Personal { id, key, .. } = personal();
        let res = ask(&self.server, &format!("/api/v1/people/{id}")).await?;
        if !res.status().is_success() {
            return None;
        }
        let body: Value = res.json().await.ok()?;
        match body.get("blob") {
            None | Some(Value::Null) => Some(vec![]),
            Some(Value::String(blob)) if blob.is_empty() => {
                if !self.state.lock().erased {
                    tell(Notice::AccountDeleted);
                }
                None
            }
            Some(Value::String(blob)) => {
                let record = unseal(&key, blob)?;
                write_people(&self.server, blob);
                take_prefs(record.get("prefs"));
                Some(notes_of(&record))
            }
            Some(_) => None,
        }
    }

    async fn push(self: &Arc<Self>) {
        let _saving = self.saving.lock().await;
        if self.state.lock().erased {
            return;
        }
        let Some(theirs) = self.pull().await else {
            self.schedule(RETRY_MS);
            return;
        };
        // Let go of while it waited for the answer: what is here now is no longer theirs to save.
        if self.state.lock().erased {
            return;
        }
        for note in theirs {
            self.take(note);
        }
        let Personal { id, token, key } = personal();
        let notes: Vec<Value> = self.state.lock().notes.values().map(|n| serde_json::to_value(n).unwrap_or_default()).collect();
        let blob = seal(&key, &json!({ "notes": notes, "prefs": local_prefs() }));
        write_people(&self.server, &blob);
        let body = crate::js::stringify(&json!({ "blob": blob }));
        let _ = ask_with(
            &self.server,
            &format!("/api/v1/people/{id}"),
            Ask { method: reqwest::Method::PUT, headers: vec![("content-type", "application/json".into()), ("x-nook-write", token)], body: Some(body.into_bytes()), ..Default::default() },
        )
        .await;
    }
}

// ---- Which servers this person uses ----

/// A server every start knows, from `NOOK_SERVER`: for development and tests.
pub fn built_in_server() -> String {
    server_url(&std::env::var("NOOK_SERVER").unwrap_or_default())
}

fn read_list(key: &str) -> Option<Vec<String>> {
    let raw = store().get(key)?;
    serde_json::from_str::<Value>(&raw).ok()?.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

fn write_list(key: &str, list: &[String]) {
    let mut out: Vec<String> = Vec::new();
    for item in list {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    store().set(key, &serde_json::to_string(&out).unwrap());
}

fn unique_urls(list: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let url = server_url(&raw);
        if !url.is_empty() && !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

pub fn known_servers() -> Vec<String> {
    let built = built_in_server();
    unique_urls(std::iter::once(built).chain(read_list(SERVERS_KEY).unwrap_or_default()).chain(own_servers()))
}

pub fn own_servers() -> Vec<String> {
    let own = read_list(OWN_KEY).unwrap_or_else(|| {
        // Before OWN_KEY existed, the picked server was always the person's own.
        let picked = server_url(&store().get(DEFAULT_SERVER_KEY).unwrap_or_default());
        if picked.is_empty() {
            vec![]
        } else {
            vec![picked]
        }
    });
    unique_urls(std::iter::once(built_in_server()).chain(own))
}

pub fn default_server() -> String {
    let picked = server_url(&store().get(DEFAULT_SERVER_KEY).unwrap_or_default());
    if picked.is_empty() {
        built_in_server()
    } else {
        picked
    }
}

pub fn set_default_server(url: &str) {
    let clean = server_url(url);
    if !clean.is_empty() && clean != built_in_server() {
        store().set(DEFAULT_SERVER_KEY, &clean);
    } else {
        store().remove(DEFAULT_SERVER_KEY);
    }
}

/// Where a space made now goes: the picked server when it is one of this person's own.
pub fn new_space_server() -> String {
    let own = own_servers();
    let picked = default_server();
    if own.contains(&picked) {
        picked
    } else {
        own.first().cloned().unwrap_or_default()
    }
}

pub fn add_server(server: &str, mine: bool) {
    let url = server_url(server);
    if url.is_empty() {
        return;
    }
    if !known_servers().contains(&url) {
        let mut list = read_list(SERVERS_KEY).unwrap_or_default();
        list.push(url.clone());
        write_list(SERVERS_KEY, &list);
    }
    if mine && !own_servers().contains(&url) {
        let first = new_space_server().is_empty();
        let mut list = read_list(OWN_KEY).unwrap_or_else(own_servers);
        list.push(url.clone());
        write_list(OWN_KEY, &list);
        if first {
            set_default_server(&url);
        }
    }
}

/// Takes the servers of another device, when linking.
pub fn adopt_servers(known: &[String], own: &[String], pick: &str) {
    let mut list = read_list(SERVERS_KEY).unwrap_or_default();
    list.extend(unique_urls(known.iter().cloned()));
    write_list(SERVERS_KEY, &list);
    let mut mine = read_list(OWN_KEY).unwrap_or_else(own_servers);
    mine.extend(unique_urls(own.iter().cloned()));
    write_list(OWN_KEY, &mine);
    if !server_url(pick).is_empty() {
        set_default_server(pick);
    }
}

/// Every space on every server, newest first.
pub async fn list_spaces() -> Vec<RoomNote> {
    let mut all = Vec::new();
    for server in known_servers() {
        all.extend(book_for(&server).list().await);
    }
    all.sort_by(|a, b| b.last_seen.partial_cmp(&a.last_seen).unwrap_or(std::cmp::Ordering::Equal));
    all
}

/// The note for a space, the one with its password first.
pub async fn find_space(secret: &str, server: Option<&str>) -> Option<RoomNote> {
    let mine: Vec<RoomNote> = list_spaces().await.into_iter().filter(|r| r.secret == secret && server.is_none_or(|s| r.server.as_deref().unwrap_or("") == s)).collect();
    let locked = |r: &&RoomNote| r.locked == Some(true) && r.password.as_ref().is_some_and(|p| !p.is_empty());
    mine.iter().find(|r| locked(r) && !r.title.is_empty()).or_else(|| mine.iter().find(locked)).or(mine.first()).cloned()
}

/// This person's record on a server exactly as it is kept there, sealed, and how many spaces it
/// lists: a copy to put back if anything goes wrong. Writes nothing.
pub async fn sealed_record(server: &str) -> Option<(String, usize)> {
    let Personal { id, key, .. } = personal();
    let res = ask(&server_url(server), &format!("/api/v1/people/{id}")).await?;
    if !res.status().is_success() {
        return None;
    }
    let raw = res.text().await.ok()?;
    let body: Value = serde_json::from_str(&raw).ok()?;
    let count = match body.get("blob") {
        Some(Value::String(blob)) if !blob.is_empty() => notes_of(&unseal(&key, blob)?).len(),
        _ => 0,
    };
    Some((raw, count))
}

/// Opens a record as `sealed_record` gives it: its notes and prefs, as plain JSON.
pub fn open_record(raw: &str) -> Option<Value> {
    let Personal { key, .. } = personal();
    let body: Value = serde_json::from_str(raw).ok()?;
    unseal(&key, body.get("blob")?.as_str()?)
}

pub async fn forget_space(note: &RoomNote) {
    if let Some(server) = note.server.as_ref().filter(|s| !s.is_empty()) {
        book_for(server).forget(&note.room).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_keep_what_they_do_not_know() {
        let raw = json!({ "room": "ab", "secret": "X", "lastSeen": 5, "title": "T", "read": { "general": 9 }, "future": [1] });
        let note: RoomNote = serde_json::from_value(raw).unwrap();
        assert_eq!(note.read.as_ref().unwrap()["general"], 9);
        let back = serde_json::to_value(&note).unwrap();
        assert_eq!(back["future"], json!([1]));
        assert!(back.get("gone").is_none());
    }

    #[test]
    fn a_leave_beats_a_background_save() {
        let gone = RoomNote { room: "a".into(), changed: Some(10.0), gone: Some(true), ..Default::default() };
        let kept = RoomNote { room: "a".into(), changed: Some(20.0), joined: Some(5.0), ..Default::default() };
        assert!(!winner(&gone, &kept));
        let rejoined = RoomNote { joined: Some(30.0), ..kept };
        assert!(winner(&gone, &rejoined));
    }
}
