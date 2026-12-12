//! A space this device is in: its log, its keys, its socket, and who is here right now.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::task::JoinHandle;

use crate::book::{book_for, stable, Marks, RoomNote};
use crate::bus::SignalBus;
use crate::bytes::{is_hex, now_ms, random_hex};
use crate::clean::{clean_channel, pass_proof};
use crate::connection::{connection_to, Channel, ChannelEvents, Status};
use crate::envelope::Envelope;
use crate::keys::{KeyKeeper, SpaceKeys};
use crate::log::LogEvent;
use crate::me::{display_name, identity};
use crate::mesh::{Mesh, MeshEvent, MeshPeer};
use crate::notice::{self, SpaceNotice};
use crate::room::{derive_room, new_peer_id, take_pass, Room};
use crate::room_chat::RoomChat;
use crate::rt;
use crate::server::server_tag;

const LAST_SEEN_REFRESH_MS: f64 = 60.0 * 60.0 * 1000.0;
/// After a reconnect, how long the others get to say hello before the silent ones count as gone.
const EVERYONE_WAIT_MS: u64 = 25_000;
const STILL_HERE_MS: u64 = 60_000;
/// Everybody says they are here each minute. Somebody not heard for three has gone.
const SILENT_GONE_MS: i64 = 3 * STILL_HERE_MS as i64;
const RING_TIMEOUT_MS: u64 = 30_000;

#[derive(Clone, Default)]
pub struct OpenSpace {
    pub secret: String,
    pub locked: bool,
    pub password: String,
    pub server: String,
    /// This person is making the space, so they claim it.
    pub fresh: bool,
    /// Started from the list of spaces in the background, not opened by this person.
    pub from_list: bool,
    pub name: String,
    /// The picture for a space this person is making.
    pub picture: String,
    /// Events a template sets up in a space this person is making, written after the claim.
    pub setup: Option<Arc<dyn Fn(&mut RoomChat) + Send + Sync>>,
}

#[derive(Debug, Clone, Default)]
pub struct NotePatch {
    pub founder: Option<String>,
    pub name: Option<String>,
    pub read: Option<Marks>,
    pub read_dm: Option<Marks>,
    pub closed: bool,
    pub pass: Option<String>,
    /// This person opened it themselves: it goes back on their list even after they left it.
    pub joined: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallState {
    pub id: String,
    pub channel: String,
    /// The other person's key.
    pub with: String,
    pub outgoing: bool,
    pub live: bool,
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ringing {
    pub id: String,
    pub from: String,
    pub session: String,
}

pub fn is_call_channel(channel: &str) -> bool {
    channel.starts_with("call-")
}

/// What the media side of the app does for a space: voice, calls. The core only signals.
pub trait VoiceLink: Send + Sync {
    /// Every signal that came in, after the mesh saw it.
    fn handle(&self, space: &Arc<Space>, env: &Envelope);
    /// The voice channel this device is in here, if any.
    fn channel(&self) -> Option<String>;
    /// Whether this session is in a call with sound going both ways.
    fn in_call_with(&self, session: &str) -> bool;
    /// Sessions in a voice channel.
    fn members_of(&self, channel: &str) -> Vec<String>;
    /// Somebody's level or a channel changed: who may talk may have too.
    fn recheck_talk(&self);
    /// The people here changed: let go of any who left.
    fn prune(&self, here: &HashSet<String>);
    /// Leaves voice.
    fn leave(&self);
    /// Joins voice in a channel. Called off the drawing thread.
    fn join(&self, space: &Arc<Space>, channel: &str) -> Result<(), String>;
    /// What voice adds to each announce (the channel, mute, how long), worked out fresh.
    fn extras(&self) -> Map<String, Value> {
        Map::new()
    }
}

#[derive(Default)]
struct SpaceState {
    note: Option<RoomNote>,
    history_in: bool,
    syncing: bool,
    stopped: bool,
    introduced: bool,
    status: Option<Status>,
    status_detail: String,
    call: Option<CallState>,
    ringing: Option<Ringing>,
    /// Why the last call ended, until the app has said so.
    call_end: Option<String>,
    ring_timer: Option<JoinHandle<()>>,
    key_timer: Option<JoinHandle<()>>,
    look_timer: Option<JoinHandle<()>>,
    last_look: i64,
    /// What the app adds to each announce: status, activity, voice.
    extras: Map<String, Value>,
    /// Lines the server would not keep, newest last.
    refused: Vec<String>,
}

pub struct Space {
    pub secret: String,
    pub locked: bool,
    pub password: String,
    pub server: String,
    pub self_id: String,
    pub room: Room,
    pub keys: Arc<Mutex<SpaceKeys>>,
    pub chat: Mutex<RoomChat>,
    pub channel: Arc<Channel>,
    pub bus: SignalBus,
    pub mesh: Mutex<Mesh>,
    /// The last announce of each session here.
    pub presence: Mutex<HashMap<String, Envelope>>,
    pub voice: Mutex<Option<Arc<dyn VoiceLink>>>,
    keeper: Mutex<Option<KeyKeeper>>,
    state: Mutex<SpaceState>,
    me: Weak<Space>,
}

/// Parts of each announce the app works out as it goes, such as how long you have played a game:
/// they would be stale if kept.
static LIVE_EXTRAS: once_cell::sync::OnceCell<fn() -> Map<String, Value>> = once_cell::sync::OnceCell::new();

pub fn set_live_extras(f: fn() -> Map<String, Value>) {
    let _ = LIVE_EXTRAS.set(f);
}

impl Space {
    /// Starts a space. Slow (the room's key is stretched): call it off the drawing thread.
    pub fn start(open: OpenSpace) -> Option<Arc<Space>> {
        let room = derive_room(&open.secret, &open.password)?;
        let id = identity();
        let note = rt::wait(book_for(&open.server).get(&room.id));
        let chat = RoomChat::new(&room.id, note.as_ref().and_then(|n| n.founder.as_deref()).unwrap_or(""), id.clone(), &display_name());
        let keys = Arc::new(Mutex::new(SpaceKeys::new(room.key.clone())));
        let channel = Channel::new(connection_to(&open.server), room.clone(), &server_tag(&open.server), keys.clone());
        let self_id = new_peer_id();
        let bus = SignalBus::new(keys.clone(), id.clone(), &self_id, channel.clone(), &room.id);
        let space = Arc::new_cyclic(|me| Space {
            secret: room.secret.clone(),
            locked: open.locked,
            password: open.password.clone(),
            server: open.server.clone(),
            mesh: Mutex::new(Mesh::new(&self_id, &display_name())),
            self_id,
            room: room.clone(),
            keys,
            chat: Mutex::new(chat),
            channel: channel.clone(),
            bus,
            presence: Mutex::new(HashMap::new()),
            voice: Mutex::new(None),
            keeper: Mutex::new(None),
            state: Mutex::new(SpaceState { note: note.clone(), ..Default::default() }),
            me: me.clone(),
        });
        if let Some(note) = &note {
            if let Some(read_dm) = &note.read_dm {
                space.chat.lock().set_direct_read(read_dm);
            }
        }
        // First, so the space is on the list even if the app closes at once. Only one this person
        // opened brings back a space they left.
        space.remember(NotePatch { joined: !open.from_list, ..Default::default() });
        // Listening first, then the kept copy, before the connection starts, so its hello asks
        // only for what came after the copy.
        let events: Weak<dyn ChannelEvents> = Arc::downgrade(&space) as Weak<dyn ChannelEvents>;
        channel.set_events(events.clone());
        let syncing = channel.restore();
        space.state.lock().syncing = syncing;
        channel.connect(events);
        space.announce();
        space.look_later();
        space.show_pass();
        space.chat.lock().read_direct();
        let me = space.clone();
        rt::spawn(async move {
            // What this device kept is on screen already. What it says about this person waits
            // for the server's side of the log, so an old copy never speaks over a newer one.
            // Never before it: said over an empty log, the profile would take away the picture
            // and cover this person already has here, for everybody.
            while !me.channel.synced() && !me.stopped() {
                rt::sleep(100).await;
            }
            if !me.stopped() {
                me.introduce(&open);
            }
        });
        Some(space)
    }

    fn arc(&self) -> Option<Arc<Space>> {
        self.me.upgrade()
    }

    pub fn stopped(&self) -> bool {
        self.state.lock().stopped
    }

    pub fn history_in(&self) -> bool {
        self.state.lock().history_in
    }

    pub fn syncing(&self) -> bool {
        self.state.lock().syncing
    }

    pub fn status(&self) -> (Status, String) {
        let state = self.state.lock();
        (state.status.unwrap_or(Status::Idle), state.status_detail.clone())
    }

    pub fn note(&self) -> Option<RoomNote> {
        self.state.lock().note.clone()
    }

    pub fn call(&self) -> Option<CallState> {
        self.state.lock().call.clone()
    }

    /// Why the last call ended, once: "They declined.", "No answer.", "Call ended.".
    pub fn take_call_end(&self) -> Option<String> {
        self.state.lock().call_end.take()
    }

    pub fn ringing(&self) -> Option<Ringing> {
        self.state.lock().ringing.clone()
    }

    fn tell(&self, what: SpaceNotice) {
        notice::space(&self.room.id, what);
    }

    /// Changes the chat, and sends what it wrote.
    pub fn write<T>(&self, change: impl FnOnce(&mut RoomChat) -> T) -> T {
        let (out, events, voice_too) = {
            let mut chat = self.chat.lock();
            let out = change(&mut chat);
            let events: Vec<LogEvent> = std::mem::take(&mut chat.outbox);
            let voice_too = events.iter().any(|e| matches!(e.kind.as_str(), "channel" | "role" | "level" | "space"));
            (out, events, voice_too)
        };
        if !events.is_empty() {
            self.channel.put(&events);
            if voice_too {
                let taken = self.voice.lock().clone();
                if let Some(voice) = taken {
                    voice.recheck_talk();
                }
            }
            self.keys_changed();
            self.tell(SpaceNotice::Changed);
        }
        out
    }

    fn introduce(&self, open: &OpenSpace) {
        {
            let mut state = self.state.lock();
            if state.introduced {
                return;
            }
            state.introduced = true;
        }
        let claim = open.fresh && self.chat.lock().founder().is_empty();
        if claim {
            let me = self.chat.lock().me.clone();
            self.write(|chat| {
                chat.claim_founder();
                if !open.name.is_empty() {
                    chat.set_space_name(&open.name);
                }
                if let Some(setup) = &open.setup {
                    setup(chat);
                }
                if !open.picture.is_empty() {
                    chat.set_space_picture(&open.picture);
                }
            });
            self.remember(NotePatch { founder: Some(me), ..Default::default() });
        }
        self.announce_profile();
    }

    /// Says who this person is here: name, picture, cover. Only what differs from the log is written.
    pub fn announce_profile(&self) {
        // The log's side is needed to know what not to change: wait for it.
        if !self.channel.synced() {
            return;
        }
        let name = display_name();
        self.mesh.lock().set_name(&name);
        let avatar = crate::store::store().get("nook.avatar.v1");
        let cover = crate::store::store().get("nook.cover.v1");
        self.write(|chat| chat.announce_name(&name, avatar.as_deref(), cover.as_deref()));
        self.announce();
    }

    /// A deleted account's last word here: its new name, with no picture or cover.
    pub fn announce_deleted(&self, name: &str) {
        self.mesh.lock().set_name(name);
        self.write(|chat| chat.announce_name(name, Some(""), Some("")));
        self.announce();
    }

    /// A picture or cover you chose (or removed, with ""), told to this space. None keeps what is
    /// there. Waits, as the name does, until the log is known.
    pub fn announce_picture(&self, avatar: Option<&str>, cover: Option<&str>) {
        if !self.channel.synced() {
            return;
        }
        let name = display_name();
        self.write(|chat| chat.announce_name(&name, avatar, cover));
        self.announce();
    }

    /// The app's own part of each announce: status, activity, voice.
    pub fn set_extras(&self, extras: Map<String, Value>) {
        let changed = {
            let mut state = self.state.lock();
            let changed = state.extras != extras;
            state.extras = extras;
            changed
        };
        if changed {
            self.announce();
        }
    }

    pub fn announce(&self) {
        let mut extra = Map::new();
        extra.insert("key".into(), json!(identity().pubkey));
        extra.extend(self.state.lock().extras.clone());
        if let Some(live) = LIVE_EXTRAS.get() {
            extra.extend(live());
        }
        let taken = self.voice.lock().clone();
        if let Some(voice) = taken {
            extra.extend(voice.extras());
        }
        self.mesh.lock().announce(&self.bus, extra);
    }

    /// Something small to everybody here, such as typing.
    pub fn broadcast(&self, raw: &str) {
        self.mesh.lock().broadcast(&self.bus, raw);
    }

    pub fn send_to(&self, session: &str, raw: &str) {
        self.mesh.lock().send_to(&self.bus, session, raw);
    }

    pub fn peers(&self) -> Vec<MeshPeer> {
        self.mesh.lock().peers()
    }

    pub fn key_of(&self, session: &str) -> String {
        self.mesh.lock().peer(session).map(|p| p.key.clone()).unwrap_or_default()
    }

    pub fn sessions_of(&self, key: &str) -> Vec<String> {
        self.peers().into_iter().filter(|p| p.key == key && p.id != self.self_id).map(|p| p.id).collect()
    }

    /// The people here now, by key.
    pub fn online(&self) -> HashSet<String> {
        self.peers().into_iter().map(|p| p.key).filter(|k| !k.is_empty()).collect()
    }

    /// As if the session had said goodbye: off the list of people, out of voice, its calls closed.
    fn drop_session(&self, session: &str, why: &str) {
        let env = Envelope::local(session, "bye", format!("{why}:{session}:{}", now_ms()));
        self.handle_signal(env);
    }

    fn in_call_with(&self, session: &str) -> bool {
        self.voice.lock().as_ref().is_some_and(|v| v.in_call_with(session))
    }

    /// Sessions not heard from since a hello went out left while we could not hear it.
    fn drop_silent(&self, since: i64) {
        for peer in self.peers() {
            if peer.last_seen >= since || self.in_call_with(&peer.id) {
                continue;
            }
            self.drop_session(&peer.id, "gone");
        }
    }

    /// Each minute: say we are here, ask the server who else is, and let go of the long silent.
    fn look_later(&self) {
        let Some(me) = self.arc() else { return };
        let timer = rt::spawn(async move {
            loop {
                rt::sleep(STILL_HERE_MS).await;
                if me.stopped() {
                    return;
                }
                me.announce();
                me.channel.ask_who();
                let now = now_ms();
                let slept = {
                    let mut state = me.state.lock();
                    let slept = now - state.last_look > 2 * STILL_HERE_MS as i64;
                    state.last_look = now;
                    slept
                };
                if slept {
                    continue;
                }
                for peer in me.peers() {
                    if now - peer.last_seen < SILENT_GONE_MS || me.in_call_with(&peer.id) {
                        continue;
                    }
                    me.drop_session(&peer.id, "silent");
                }
            }
        });
        let mut state = self.state.lock();
        state.last_look = now_ms();
        state.look_timer = Some(timer);
    }

    /// Opens any new copy of a space key, then sees whether one needs making or passing on.
    fn keys_changed(&self) {
        let learned = {
            let chat = self.chat.lock();
            let mut keys = self.keys.lock();
            let mut learned = keys.learn(&chat.log, &chat.identity);
            let hooks: Vec<(String, String)> = chat.log.hooks().iter().map(|h| (h.key.clone(), h.pubkey.clone())).collect();
            learned |= keys.learn_hooks(&hooks);
            keys.hear_only(&chat.log.keys_since_ban());
            learned
        };
        if learned {
            // Lines under a key just learned open now, and what we say goes out under the new key.
            self.channel.open_waiting();
            self.announce();
        }
        self.consider_keys();
    }

    fn consider_keys(&self) {
        if self.state.lock().key_timer.is_some() {
            return;
        }
        let wait = {
            let mut keeper = self.keeper.lock();
            let Some(keeper) = keeper.as_mut() else { return };
            let chat = self.chat.lock();
            let keys = self.keys.lock();
            keeper.wait(&keys, &chat.log)
        };
        let Some(wait) = wait else { return };
        let Some(me) = self.arc() else { return };
        let timer = rt::after(wait, move || {
            me.state.lock().key_timer = None;
            if me.stopped() {
                return;
            }
            let bodies = {
                let keeper = me.keeper.lock();
                let Some(keeper) = keeper.as_ref() else { return };
                let chat = me.chat.lock();
                let mut keys = me.keys.lock();
                keeper.bodies(&mut keys, &chat.log)
            };
            if !bodies.is_empty() {
                me.write(|chat| {
                    for body in bodies {
                        chat.write_raw("key", body);
                    }
                });
            }
        });
        self.state.lock().key_timer = Some(timer);
    }

    /// The space has a newer key than this device holds, and nobody has given it a copy.
    pub fn waiting_for_key(&self) -> bool {
        let chat = self.chat.lock();
        let epochs = chat.log.key_epochs();
        epochs.last().is_some_and(|newest| !self.keys.lock().has(&newest.id) && !chat.log.authority().is_kicked(&chat.me))
    }

    /// Came in with an invite made after a ban: show its pass, bound to our own key, so somebody
    /// in the space gives us the key. Once is enough.
    fn show_pass(&self) {
        let mut pass = take_pass(&self.secret);
        if pass.is_empty() {
            pass = self.note().and_then(|n| n.pass).unwrap_or_default();
        }
        if pass.is_empty() {
            return;
        }
        if self.note().and_then(|n| n.pass).as_deref() != Some(pass.as_str()) {
            self.remember(NotePatch { pass: Some(pass.clone()), ..Default::default() });
        }
        let Some(me) = self.arc() else { return };
        rt::spawn(async move {
            while !me.channel.synced() && !me.stopped() {
                rt::sleep(200).await;
            }
            if me.stopped() {
                return;
            }
            let mine = me.chat.lock().me.clone();
            let proof = pass_proof(&pass, &mine);
            if me.chat.lock().log.joins().get(&mine).is_some_and(|list| list.contains(&proof)) {
                return;
            }
            me.write(|chat| chat.show_pass(&proof));
        });
    }

    /// What waits in this space. A muted channel adds nothing; direct messages always count.
    pub fn unread(&self, muted: impl Fn(&str) -> bool) -> (usize, usize, usize) {
        let marks = self.note().and_then(|n| n.read).unwrap_or_default();
        let chat = self.chat.lock();
        let mut count = 0;
        let mut mentions = 0;
        for (channel, u) in chat.unread(&marks) {
            if muted(&channel) {
                continue;
            }
            count += u.count;
            mentions += u.mentions;
        }
        let direct = chat.directs().iter().map(|d| d.unread).sum();
        (count, mentions, direct)
    }

    /// Marks a channel read as far as its newest message.
    pub fn mark_read(&self, channel: &str) {
        let top = self.chat.lock().high_water(channel);
        let mut read = self.note().and_then(|n| n.read).unwrap_or_default();
        if top <= read.get(channel).copied().unwrap_or(0) {
            return;
        }
        read.insert(channel.to_string(), top);
        self.remember(NotePatch { read: Some(read), ..Default::default() });
    }

    pub fn mark_direct_read(&self, other: &str) {
        let top = self.chat.lock().direct_high_water(other);
        let mut read = self.note().and_then(|n| n.read_dm).unwrap_or_default();
        if top <= read.get(other).copied().unwrap_or(0) {
            return;
        }
        read.insert(other.to_string(), top);
        self.remember(NotePatch { read_dm: Some(read), ..Default::default() });
    }

    /// Read on another device: read here too.
    pub fn read_elsewhere(&self, read: Option<Marks>, read_dm: Option<Marks>) {
        {
            let mut state = self.state.lock();
            let Some(note) = state.note.as_mut() else { return };
            note.read = read;
            note.read_dm = read_dm.clone();
        }
        if let Some(read_dm) = read_dm {
            self.chat.lock().set_direct_read(&read_dm);
        }
        self.tell(SpaceNotice::Changed);
    }

    /// Updates this space's note on the person's list.
    pub fn remember(&self, patch: NotePatch) {
        if self.stopped() {
            return;
        }
        let (name, picture, founder) = {
            let chat = self.chat.lock();
            let name = chat.log.space_name();
            let picture = if name.is_empty() { None } else { Some(chat.log.space_picture()) };
            (name, picture, chat.founder().to_string())
        };
        let (existing, next) = {
            let mut state = self.state.lock();
            let existing = state.note.clone();
            let title = patch.name.clone().filter(|n| !n.is_empty()).or(Some(name.clone()).filter(|n| !n.is_empty())).or(existing.as_ref().map(|e| e.title.clone())).unwrap_or_default();
            let picture = match picture {
                Some(p) => Some(p).filter(|p| !p.is_empty()),
                None => existing.as_ref().and_then(|e| e.picture.clone()),
            };
            let next = RoomNote {
                room: self.room.id.clone(),
                secret: self.secret.clone(),
                server: Some(self.server.clone()),
                last_seen: now_ms() as f64,
                title,
                picture,
                locked: Some(self.locked),
                password: Some(self.password.clone()).filter(|p| !p.is_empty()).or(existing.as_ref().and_then(|e| e.password.clone())),
                closed: if patch.closed { Some(true) } else { existing.as_ref().and_then(|e| e.closed) },
                pass: patch.pass.clone().filter(|p| !p.is_empty()).or(existing.as_ref().and_then(|e| e.pass.clone())),
                read: patch.read.clone().or(existing.as_ref().and_then(|e| e.read.clone())),
                read_dm: patch.read_dm.clone().or(existing.as_ref().and_then(|e| e.read_dm.clone())),
                founder: Some(patch.founder.clone().or(existing.as_ref().and_then(|e| e.founder.clone())).unwrap_or(founder)),
                ..Default::default()
            };
            state.note = Some(next.clone());
            (existing, next)
        };
        if let Some(read_dm) = &patch.read_dm {
            self.chat.lock().set_direct_read(read_dm);
        }
        let plain = |n: &RoomNote| {
            let mut v = serde_json::to_value(n).unwrap_or_default();
            if let Value::Object(m) = &mut v {
                m.remove("lastSeen");
            }
            stable(&v)
        };
        if let Some(existing) = &existing {
            if now_ms() as f64 - existing.last_seen < LAST_SEEN_REFRESH_MS && plain(existing) == plain(&next) {
                return;
            }
        }
        let book = book_for(&self.server);
        let joined = patch.joined;
        rt::spawn(async move { book.put(next, joined).await });
    }

    // ---- Calls ----

    /// Rings somebody: joins a call channel of its own, and asks each of their sessions.
    pub fn start_call(&self, key: &str) -> Result<(), String> {
        let sessions = self.sessions_of(key);
        if sessions.is_empty() {
            return Err("They are not here right now, so they cannot be called.".into());
        }
        let id = random_hex(8);
        let call = CallState { id: id.clone(), channel: format!("call-{id}"), with: key.to_string(), outgoing: true, live: false, since: now_ms() };
        self.state.lock().call = Some(call.clone());
        if let Err(err) = self.join_voice(&call.channel) {
            self.state.lock().call = None;
            return Err(err);
        }
        let me = identity().pubkey.clone();
        for session in sessions {
            self.bus.send("ring", Some(&session), Some(json!({ "call": id, "by": me })));
        }
        let space = self.arc();
        let timer = rt::after(RING_TIMEOUT_MS, move || {
            if let Some(space) = space {
                if space.call().is_some_and(|c| c.id == id && !c.live) {
                    space.end_call("No answer.");
                }
            }
        });
        self.state.lock().ring_timer = Some(timer);
        self.tell(SpaceNotice::Call);
        Ok(())
    }

    pub fn answer(&self) -> Result<(), String> {
        let Some(ring) = self.ringing() else { return Ok(()) };
        self.clear_ringing();
        let call = CallState { id: ring.id.clone(), channel: format!("call-{}", ring.id), with: ring.from.clone(), outgoing: false, live: false, since: now_ms() };
        self.state.lock().call = Some(call.clone());
        if let Err(err) = self.join_voice(&call.channel) {
            self.state.lock().call = None;
            self.bus.send("ring-no", Some(&ring.session), Some(json!({ "call": ring.id })));
            return Err(err);
        }
        if self.other_is_in(&call) {
            if let Some(c) = self.state.lock().call.as_mut() {
                c.live = true;
                c.since = now_ms();
            }
        }
        self.tell(SpaceNotice::Call);
        Ok(())
    }

    fn other_is_in(&self, call: &CallState) -> bool {
        let members = self.voice.lock().as_ref().map(|v| v.members_of(&call.channel)).unwrap_or_default();
        members.iter().any(|id| *id != self.self_id && self.key_of(id) == call.with)
    }

    pub fn decline(&self) {
        let Some(ring) = self.ringing() else { return };
        self.clear_ringing();
        self.bus.send("ring-no", Some(&ring.session), Some(json!({ "call": ring.id })));
    }

    pub fn end_call(&self, reason: &str) {
        let Some(call) = self.state.lock().call.take() else { return };
        if let Some(timer) = self.state.lock().ring_timer.take() {
            timer.abort();
        }
        if call.outgoing && !call.live {
            for session in self.sessions_of(&call.with) {
                self.bus.send("ring-stop", Some(&session), Some(json!({ "call": call.id })));
            }
        }
        let taken = self.voice.lock().clone();
        if let Some(voice) = taken {
            if voice.channel().as_deref() == Some(call.channel.as_str()) {
                voice.leave();
            }
        }
        if !reason.is_empty() {
            self.state.lock().call_end = Some(reason.to_string());
        }
        self.tell(SpaceNotice::Call);
    }

    fn clear_ringing(&self) {
        let mut state = self.state.lock();
        if state.ringing.take().is_none() {
            return;
        }
        if let Some(timer) = state.ring_timer.take() {
            timer.abort();
        }
        drop(state);
        self.tell(SpaceNotice::Call);
    }

    /// Somebody came into or left the voice channel of a call.
    pub fn call_arrival(&self, arrived: bool, session: &str) {
        let Some(call) = self.call() else { return };
        let in_it = self.voice.lock().as_ref().and_then(|v| v.channel()).as_deref() == Some(call.channel.as_str());
        if !in_it || self.key_of(session) != call.with {
            return;
        }
        if arrived {
            let mut state = self.state.lock();
            if let Some(c) = state.call.as_mut() {
                c.live = true;
                c.since = now_ms();
            }
            if let Some(timer) = state.ring_timer.take() {
                timer.abort();
            }
            drop(state);
            self.tell(SpaceNotice::Call);
        } else if !self.other_is_in(&call) {
            self.end_call("Call ended.");
        }
    }

    fn call_signal(&self, env: &Envelope) {
        let data = env.data_object();
        let id = data.get("call").and_then(Value::as_str).filter(|c| is_hex(c, 16)).unwrap_or("").to_string();
        if id.is_empty() {
            return;
        }
        match env.kind.as_str() {
            "ring" => {
                // Trust a ring only when its claimed key is the sender's own presence key.
                let by = data.get("by").and_then(Value::as_str).unwrap_or("").to_string();
                if by.is_empty() || self.key_of(&env.from) != by {
                    return;
                }
                let busy = self.call().is_some() || self.ringing().is_some() || self.voice.lock().as_ref().and_then(|v| v.channel()).is_some();
                if busy {
                    self.bus.send("ring-busy", Some(&env.from), Some(json!({ "call": id })));
                    return;
                }
                self.state.lock().ringing = Some(Ringing { id: id.clone(), from: by, session: env.from.clone() });
                let space = self.arc();
                let timer = rt::after(RING_TIMEOUT_MS, move || {
                    if let Some(space) = space {
                        if space.ringing().is_some_and(|r| r.id == id) {
                            space.clear_ringing();
                        }
                    }
                });
                self.state.lock().ring_timer = Some(timer);
                self.tell(SpaceNotice::Call);
            }
            "ring-no" | "ring-busy" => {
                if let Some(call) = self.call() {
                    if call.outgoing && call.id == id && !call.live && self.key_of(&env.from) == call.with {
                        self.end_call(if env.kind == "ring-busy" { "They are on another call." } else { "They declined." });
                    }
                }
            }
            "ring-stop" => {
                if self.ringing().is_some_and(|r| r.id == id && r.session == env.from) {
                    self.clear_ringing();
                }
            }
            _ => {}
        }
    }

    /// Joins voice in a channel here, leaving it anywhere else first.
    pub fn join_voice(&self, channel: &str) -> Result<(), String> {
        let voice = self.voice.lock().clone().ok_or("Voice is not ready yet.")?;
        if voice.channel().as_deref() == Some(channel) {
            return Ok(());
        }
        if let Some(call) = self.call() {
            if call.channel != channel {
                self.end_call("");
            }
        }
        let me = self.arc().ok_or("The space has closed.")?;
        voice.join(&me, channel)
    }

    pub fn leave_voice(&self) {
        if self.call().is_some() {
            self.end_call("");
            return;
        }
        let taken = self.voice.lock().clone();
        if let Some(voice) = taken {
            voice.leave();
        }
    }

    // ---- Signals ----

    fn handle_signal(&self, env: Envelope) {
        // Somebody removed still has the code, and so an older key: what they sign is not heard.
        if !env.signer.is_empty() && self.chat.lock().log.authority().is_kicked(&env.signer) {
            return;
        }
        let event = self.mesh.lock().handle(&env);
        match env.kind.as_str() {
            "announce" => {
                self.presence.lock().insert(env.from.clone(), env.clone());
            }
            "bye" => {
                self.presence.lock().remove(&env.from);
            }
            _ => {}
        }
        match event {
            MeshEvent::Peers => {
                let here: HashSet<String> = self.peers().into_iter().map(|p| p.id).collect();
                let taken = self.voice.lock().clone();
                if let Some(voice) = taken {
                    voice.prune(&here);
                }
                self.tell(SpaceNotice::Peers);
            }
            MeshEvent::Data { from, raw } => self.tell(SpaceNotice::Data { from, raw }),
            MeshEvent::None => {
                if env.kind == "announce" {
                    // Same name, but what they say about themselves may have changed.
                    self.tell(SpaceNotice::Peers);
                }
            }
        }
        if let (Some(voice), Some(me)) = (self.voice.lock().clone(), self.arc()) {
            voice.handle(&me, &env);
        }
        self.call_signal(&env);
    }

    /// What the last announce of each session says, by key: the freshest per person.
    pub fn said_by(&self, key: &str) -> Option<Map<String, Value>> {
        let presence = self.presence.lock();
        presence
            .values()
            .filter(|env| env.signer == key)
            .max_by(|a, b| a.t.as_f64().unwrap_or(0.0).partial_cmp(&b.t.as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
            .map(Envelope::data_object)
    }

    /// When a person last said what they do, by their clock, in milliseconds.
    pub fn said_at(&self, key: &str) -> Option<f64> {
        self.presence.lock().values().filter(|env| env.signer == key).filter_map(|env| env.t.as_f64()).fold(None, |most: Option<f64>, t| Some(most.map_or(t, |m| m.max(t))))
    }

    /// The voice channel a session says it is in.
    pub fn voice_of(&self, session: &str) -> Option<String> {
        let presence = self.presence.lock();
        let said = presence.get(session)?.data_object();
        let channel = clean_channel(said.get("voice")?.as_str()?);
        if channel.is_empty() {
            None
        } else {
            Some(channel)
        }
    }

    pub fn stop(&self) {
        {
            let mut state = self.state.lock();
            if state.stopped {
                return;
            }
            state.stopped = true;
            for timer in [state.ring_timer.take(), state.key_timer.take(), state.look_timer.take()].into_iter().flatten() {
                timer.abort();
            }
        }
        self.end_call("");
        let taken = self.voice.lock().take();
        if let Some(voice) = taken {
            voice.leave();
        }
        self.mesh.lock().stop(&self.bus);
        let channel = self.channel.clone();
        rt::after(200, move || channel.close());
    }
}

impl ChannelEvents for Space {
    fn on_events(&self, events: Vec<Value>, places: Vec<f64>) {
        let (fresh, founder) = self.chat.lock().absorb(&events, &places);
        if let Some(founder) = founder {
            self.remember(NotePatch { founder: Some(founder), ..Default::default() });
        }
        if fresh.is_empty() {
            return;
        }
        self.keys_changed();
        let kinds: HashSet<&str> = fresh.iter().map(|e| e.kind.as_str()).collect();
        if ["channel", "role", "level", "space"].iter().any(|k| kinds.contains(k)) {
            let taken = self.voice.lock().clone();
            if let Some(voice) = taken {
                voice.recheck_talk();
            }
        }
        if kinds.contains("dm") {
            self.chat.lock().read_direct();
        }
        if kinds.contains("space") {
            self.remember(NotePatch::default());
        }
        self.tell(SpaceNotice::Fresh(fresh.iter().map(|e| e.id.clone()).collect()));
        self.tell(SpaceNotice::Changed);
    }

    fn on_wire(&self, wire: &str) {
        if let Some(env) = self.bus.open(wire) {
            self.handle_signal(env);
        }
    }

    fn on_left(&self, session: &str) {
        self.drop_session(session, "left");
    }

    fn on_everyone(&self, since: i64) {
        // The others reconnect too after a server restart, some later than us.
        let Some(me) = self.arc() else { return };
        rt::after(EVERYONE_WAIT_MS, move || {
            if !me.stopped() {
                me.drop_silent(since);
            }
        });
    }

    fn on_here(&self, ids: HashSet<String>, up: f64) {
        // Just after the server starts, the others are still on their way back.
        if up < EVERYONE_WAIT_MS as f64 {
            return;
        }
        let at = now_ms();
        for peer in self.peers() {
            if ids.contains(&peer.id) || peer.last_seen > at || self.in_call_with(&peer.id) {
                continue;
            }
            self.drop_session(&peer.id, "not-here");
        }
    }

    fn on_refused(&self, why: &str) {
        log::warn!("the server would not keep a write: {why}");
        self.state.lock().refused.push(why.to_string());
        self.tell(SpaceNotice::Refused(why.to_string()));
    }

    fn on_status(&self, status: Status, detail: Option<&str>) {
        {
            let mut state = self.state.lock();
            state.status = Some(status);
            state.status_detail = detail.unwrap_or("").to_string();
        }
        self.tell(SpaceNotice::Status);
    }

    fn on_loaded(&self) {
        let first = {
            let mut state = self.state.lock();
            let first = !state.history_in;
            state.history_in = true;
            state.syncing = false;
            first
        };
        if first {
            // Only once the history is in: a device part way through it could think a key is missing.
            *self.keeper.lock() = Some(KeyKeeper::new(identity()));
            self.keys_changed();
        }
        self.tell(SpaceNotice::Changed);
    }
}
