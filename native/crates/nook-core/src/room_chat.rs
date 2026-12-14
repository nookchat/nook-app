//! One space's chat as this person sees it, and every change they can make to it. What they
//! write goes into the log at once and into `outbox`, for the space to send.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::bytes::{from_base64, from_hex, now_ms, random_bytes, to_base64, to_base64_url};
use crate::clean::*;
use crate::crypto::{sha256, IV_BYTES};
use crate::identity::Identity;
use crate::js;
use crate::log::*;
use crate::text_merge::{diff_text, hunks_json, u16s};
use crate::words::{known_names, mentions_me};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Unread {
    pub count: usize,
    pub mentions: usize,
    pub newest: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirectInfo {
    pub key: String,
    pub name: String,
    pub last: f64,
    pub unread: usize,
}

/// A webhook made here: its link is made from what its event holds.
pub struct NewHook {
    pub id: String,
    pub pubkey: String,
    /// The secret half of `pubkey`, hex.
    pub seed: String,
    /// Its own key, base64.
    pub key: String,
}

/// A webhook's id, from its key: digits, as Discord's are.
pub fn hook_id(pubkey: &str) -> String {
    let digest = sha256(pubkey.as_bytes());
    let n = u64::from_be_bytes(digest[..8].try_into().unwrap());
    (n % 900_000_000_000_000_000 + 100_000_000_000_000_000).to_string()
}

pub fn make_hook() -> NewHook {
    let signer = Identity::generate();
    NewHook { id: hook_id(&signer.pubkey), pubkey: signer.pubkey.clone(), seed: signer.secret_hex(), key: to_base64(&random_bytes::<32>()) }
}

/// What the server needs to post for a webhook. server/src/webhooks.mjs reads the same token.
pub fn hook_token(room: &str, write: &str, key: &str, seed: &str, channel: &str) -> Option<String> {
    if !crate::bytes::is_hex(room, 32) || !crate::bytes::is_hex(write, 64) {
        return None;
    }
    let mut out = vec![1u8];
    out.extend(from_hex(room)?);
    out.extend(from_hex(write)?);
    let key = from_base64(key).filter(|k| k.len() == 32)?;
    out.extend(key);
    out.extend(from_hex(seed).filter(|s| s.len() == 32)?);
    out.extend(channel.as_bytes());
    Some(to_base64_url(&out))
}

pub fn hook_url(server: &str, room: &str, write: &str, hook: &HookInfo) -> Option<String> {
    let token = hook_token(room, write, &hook.key, &hook.seed, &hook.channel)?;
    Some(format!("{}/api/webhooks/{}/{}", server.trim_end_matches('/'), hook.id, token))
}

fn obj(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn channel_or_default(name: &str) -> String {
    let clean = clean_channel(name);
    if clean.is_empty() {
        DEFAULT_CHANNEL.to_string()
    } else {
        clean
    }
}

pub struct RoomChat {
    pub log: RoomLog,
    pub identity: Arc<Identity>,
    pub me: String,
    name: String,
    /// Set only by a program: its profile then says it is one.
    pub bot: Option<BotInfo>,
    opened: HashMap<String, String>,
    opened_files: HashMap<String, Vec<Attachment>>,
    read_dm: HashMap<String, i64>,
    /// The first claim to have made the space, in the order the server kept the lines.
    first_claim: String,
    /// Written here and not yet sent.
    pub outbox: Vec<LogEvent>,
}

impl RoomChat {
    pub fn new(room: &str, founder: &str, identity: Arc<Identity>, name: &str) -> Self {
        let mut log = RoomLog::new(room);
        log.set_founder(founder);
        log.me = identity.pubkey.clone();
        Self {
            log,
            me: identity.pubkey.clone(),
            identity,
            name: name.to_string(),
            bot: None,
            opened: HashMap::new(),
            opened_files: HashMap::new(),
            read_dm: HashMap::new(),
            first_claim: String::new(),
            outbox: Vec::new(),
        }
    }

    pub fn display_name(&self) -> &str {
        &self.name
    }

    pub fn founder(&self) -> &str {
        self.log.founder()
    }

    pub fn name_of(&self, author: &str) -> String {
        self.log.names().get(author).cloned().unwrap_or_default()
    }

    pub fn avatar_of(&self, author: &str) -> String {
        self.log.avatars().get(author).cloned().unwrap_or_default()
    }

    pub fn cover_of(&self, author: &str) -> String {
        self.log.covers().get(author).cloned().unwrap_or_default()
    }

    pub fn can(&self, what: &str) -> bool {
        self.log.can(&self.me, what)
    }

    pub fn is_closed(&self) -> bool {
        self.log.closed()
    }

    fn write(&mut self, kind: &str, body: Map<String, Value>) -> LogEvent {
        let event = make_event(&self.identity, &self.log.room, self.log.next_lamport(), kind, body);
        self.log.add(event.clone(), None);
        self.outbox.push(event.clone());
        event
    }

    /// A body of any shape, as one written by other parts of the app (keys, push targets).
    pub fn write_raw(&mut self, kind: &str, body: Map<String, Value>) -> LogEvent {
        self.write(kind, body)
    }

    // ---- Notes and whiteboards ----

    /// Makes the note when the id is new. None keeps what is there. With `base`, the version the
    /// text was written from, what others changed since then is kept.
    pub fn save_note(&mut self, id: &str, title: Option<&str>, text: Option<&str>, base: Option<&str>) -> LogEvent {
        let mut body = obj(vec![("id", json!(id))]);
        if let Some(title) = title {
            let clean = clean_note_title(title);
            body.insert("title".into(), json!(if clean.is_empty() { "Untitled".to_string() } else { clean }));
        }
        if let Some(text) = text {
            body.insert("text".into(), json!(trim_to_wire(text, MAX_TEXT)));
            if let Some(base) = base.filter(|b| !b.is_empty()) {
                body.insert("base".into(), json!(base));
            }
        }
        self.write("note", body)
    }

    /// Changes a note's text from the version `base`, whose text was `was`. Only the parts that
    /// changed go out, and what others changed since that version is kept.
    pub fn edit_note(&mut self, id: &str, base: &str, was: &str, text: &str) -> LogEvent {
        if base.is_empty() {
            return self.save_note(id, None, Some(text), None);
        }
        let edits = hunks_json(&diff_text(&u16s(was), &u16s(text)));
        if js::stringify(&edits).len() > MAX_TEXT {
            return self.save_note(id, None, Some(text), Some(base));
        }
        self.write("note", obj(vec![("id", json!(id)), ("base", json!(base)), ("edits", edits)]))
    }

    pub fn set_note_levels(&mut self, id: &str, levels: &[String]) -> LogEvent {
        self.write("note", obj(vec![("id", json!(id)), ("levels", json!(levels))]))
    }

    pub fn drop_note(&mut self, id: &str) -> LogEvent {
        self.write("note", obj(vec![("id", json!(id)), ("gone", json!(true))]))
    }

    pub fn save_whiteboard(&mut self, id: &str, title: &str) -> LogEvent {
        let clean = clean_note_title(title);
        self.write("whiteboard", obj(vec![("id", json!(id)), ("title", json!(if clean.is_empty() { "Untitled".to_string() } else { clean }))]))
    }

    /// Writes the records that changed, and the ones taken away, in as few lines as fit. Returns
    /// how many were too big for a line of their own, and so were not sent.
    pub fn draw_on_whiteboard(&mut self, id: &str, records: &[Map<String, Value>]) -> usize {
        // Room for the id and the rest of the body around the records.
        let room = MAX_BODY - 200;
        let mut batch: Vec<Value> = Vec::new();
        let mut size = 0;
        let mut too_big = 0;
        for record in records {
            let bytes = js::stringify_map(record).len() + 1;
            if bytes > room {
                too_big += 1;
                continue;
            }
            if size + bytes > room || batch.len() >= MAX_RECORDS_PER_EVENT {
                self.write("whiteboard", obj(vec![("id", json!(id)), ("records", Value::Array(std::mem::take(&mut batch)))]));
                size = 0;
            }
            batch.push(Value::Object(record.clone()));
            size += bytes;
        }
        if !batch.is_empty() {
            self.write("whiteboard", obj(vec![("id", json!(id)), ("records", Value::Array(batch))]));
        }
        too_big
    }

    pub fn set_whiteboard_levels(&mut self, id: &str, levels: &[String]) -> LogEvent {
        self.write("whiteboard", obj(vec![("id", json!(id)), ("levels", json!(levels))]))
    }

    pub fn drop_whiteboard(&mut self, id: &str) -> LogEvent {
        self.write("whiteboard", obj(vec![("id", json!(id)), ("gone", json!(true))]))
    }

    // ---- Soundboard ----

    /// `group` is the id of the group it goes in, or '' for none.
    pub fn add_board_sound(&mut self, id: &str, label: &str, emoji: &str, file: &Attachment, group: &str) -> LogEvent {
        let mut body = obj(vec![("id", json!(id)), ("label", json!(js::take16(label, 24))), ("emoji", json!(one_emoji(emoji))), ("file", file.to_json())]);
        if !group.is_empty() {
            body.insert("in".into(), json!(group));
        }
        self.write("board", body)
    }

    pub fn move_board_sound(&mut self, id: &str, group: &str) -> LogEvent {
        self.write("board", obj(vec![("id", json!(id)), ("in", json!(group))]))
    }

    pub fn save_board_group(&mut self, id: &str, label: &str, emoji: &str) -> LogEvent {
        self.write("board", obj(vec![("id", json!(id)), ("group", json!(true)), ("label", json!(js::take16(label, 24))), ("emoji", json!(one_emoji(emoji)))]))
    }

    pub fn drop_board_group(&mut self, id: &str) -> LogEvent {
        self.write("board", obj(vec![("id", json!(id)), ("group", json!(true)), ("gone", json!(true))]))
    }

    pub fn edit_board_sound(&mut self, id: &str, label: &str, emoji: &str) -> LogEvent {
        self.write("board", obj(vec![("id", json!(id)), ("label", json!(js::take16(label, 24))), ("emoji", json!(one_emoji(emoji)))]))
    }

    pub fn drop_board_sound(&mut self, id: &str) -> LogEvent {
        self.write("board", obj(vec![("id", json!(id)), ("gone", json!(true))]))
    }

    // ---- Invites after a ban ----

    /// Shows the pass of an invite, bound to this person's key.
    pub fn show_pass(&mut self, proof: &str) -> LogEvent {
        self.write("join", obj(vec![("proof", json!(proof))]))
    }

    /// An invite's pass, for the people in the space to know when a newcomer shows it.
    pub fn add_pass(&mut self, pass: &str) -> LogEvent {
        self.write("invite", obj(vec![("pass", json!(pass))]))
    }

    // ---- Reading ----

    /// What waits unread in each channel, past each channel's mark.
    pub fn unread(&self, marks: &HashMap<String, i64>) -> HashMap<String, Unread> {
        let mut out: HashMap<String, Unread> = HashMap::new();
        let names = self.log.names();
        let known = known_names(&names);
        for m in self.log.messages().iter() {
            if m.author == self.me {
                continue;
            }
            let mark = marks.get(&m.channel).copied().unwrap_or(0);
            if m.lamport <= mark {
                continue;
            }
            let was = out.entry(m.channel.clone()).or_default();
            was.count += 1;
            if mentions_me(&m.text, &known, &self.me) {
                was.mentions += 1;
            }
            was.newest = was.newest.max(m.lamport);
        }
        out
    }

    pub fn high_water(&self, channel: &str) -> i64 {
        self.log.messages().iter().filter(|m| m.channel == channel).map(|m| m.lamport).max().unwrap_or(0)
    }

    // ---- Who made the space ----

    /// The first claim, in the order the server kept the lines: whoever made it wrote first, and
    /// nobody can write before that. Not the first by its place in the log, which anybody picks.
    fn note_claims(&mut self, events: &[Arc<LogEvent>]) {
        if !self.first_claim.is_empty() {
            return;
        }
        if let Some(claim) = events.iter().find(|e| e.kind == "role" && e.str("subject") == Some(e.author.as_str()) && e.str("role") == Some("admin")) {
            self.first_claim = claim.author.clone();
        }
    }

    /// Pins the founder when the log first shows one. Returns them when it did.
    fn pin_founder(&mut self) -> Option<String> {
        if !self.log.founder().is_empty() || self.first_claim.is_empty() {
            return None;
        }
        let claim = self.first_claim.clone();
        self.log.set_founder(&claim);
        Some(claim)
    }

    pub fn claim_founder(&mut self) -> LogEvent {
        let me = self.me.clone();
        self.log.set_founder(&me);
        self.write("role", obj(vec![("subject", json!(me)), ("role", json!("admin"))]))
    }

    // ---- The space ----

    /// '' takes the picture away, and the space shows its initials again.
    pub fn set_space_picture(&mut self, picture: &str) -> LogEvent {
        self.write("space", obj(vec![("picture", json!(clean_space_picture(Some(&json!(picture)))))]))
    }

    pub fn set_space_name(&mut self, name: &str) -> LogEvent {
        self.write("space", obj(vec![("name", json!(js::take_trim(name, 32)))]))
    }

    /// How good voices may be here, in kilobits a second: one of `VOICE_QUALITIES`, or 0 for the 128 it starts with.
    pub fn set_voice_quality(&mut self, kbps: u32) -> LogEvent {
        self.write("space", obj(vec![("voiceKbps", json!(kbps))]))
    }

    /// How good shared screens may be here, in rows: one of `SCREEN_QUALITIES`, or 0 for no limit.
    pub fn set_screen_quality(&mut self, rows: u32) -> LogEvent {
        self.write("space", obj(vec![("screenRows", json!(rows))]))
    }

    /// A ban is a removal that also closes the space's old invites.
    pub fn set_role(&mut self, subject: &str, role: &str, ban: bool) -> LogEvent {
        let mut body = obj(vec![("subject", json!(subject)), ("role", json!(role))]);
        if ban && role == "kicked" {
            body.insert("ban".into(), json!(true));
        }
        self.write("role", body)
    }

    pub fn set_level(&mut self, level: &Level) -> LogEvent {
        self.write(
            "level",
            obj(vec![("id", json!(level.id)), ("name", json!(level.name)), ("colour", json!(level.colour)), ("rank", json!(level.rank)), ("can", json!(level.can))]),
        )
    }

    pub fn drop_level(&mut self, id: &str) -> LogEvent {
        self.write("level", obj(vec![("id", json!(id)), ("gone", json!(true))]))
    }

    pub fn reset(&mut self) -> LogEvent {
        let before = self.log.next_lamport();
        self.write("reset", obj(vec![("before", json!(before))]))
    }

    pub fn close_space(&mut self) -> LogEvent {
        self.write("close", obj(vec![("at", json!(now_ms()))]))
    }

    // ---- Messages ----

    pub fn say(&mut self, text: &str, channel: &str, reply_to: Option<&str>, in_thread: bool, emote: bool, files: &[Attachment]) -> LogEvent {
        let mut body = obj(vec![("text", json!(trim_to_wire(text, MAX_TEXT))), ("channel", json!(channel_or_default(channel)))]);
        if let Some(reply) = reply_to.filter(|r| !r.is_empty()) {
            body.insert("replyTo".into(), json!(reply));
            if in_thread {
                body.insert("thread".into(), json!(true));
            }
        }
        if emote {
            body.insert("emote".into(), json!(true));
        }
        let attached = clean_files(Some(&files_json(files)));
        if !attached.is_empty() {
            body.insert("files".into(), files_json(&attached));
        }
        self.write("said", body)
    }

    pub fn edit(&mut self, target: &str, text: &str) -> LogEvent {
        self.write("edit", obj(vec![("target", json!(target)), ("text", json!(trim_to_wire(text, MAX_TEXT)))]))
    }

    /// Puts a message, and its thread, in another channel. It keeps its time.
    pub fn relocate(&mut self, target: &str, channel: &str) -> LogEvent {
        self.write("relocate", obj(vec![("target", json!(target)), ("channel", json!(channel_or_default(channel)))]))
    }

    pub fn react(&mut self, target: &str, emoji: &str, on: bool) -> LogEvent {
        self.write("react", obj(vec![("target", json!(target)), ("emoji", json!(one_emoji(emoji))), ("on", json!(on))]))
    }

    pub fn retract(&mut self, target: &str) -> LogEvent {
        self.write("retract", obj(vec![("target", json!(target))]))
    }

    pub fn ask_poll(&mut self, question: &str, options: &[String], channel: &str) -> LogEvent {
        let options: Vec<&String> = options.iter().take(6).collect();
        self.write("poll", obj(vec![("question", json!(js::take16(question, 200))), ("options", json!(options)), ("channel", json!(channel_or_default(channel)))]))
    }

    pub fn vote(&mut self, target: &str, choice: usize) -> LogEvent {
        self.write("vote", obj(vec![("target", json!(target)), ("choice", json!(choice))]))
    }

    pub fn pin(&mut self, target: &str, on: bool) -> LogEvent {
        self.write("pin", obj(vec![("target", json!(target)), ("on", json!(on))]))
    }

    // ---- Channels ----

    /// `levels` keeps it to those levels from the start. None is everybody.
    pub fn make_channel(&mut self, name: &str, voice: bool, levels: &[String]) -> LogEvent {
        let mut body = obj(vec![("name", json!(clean_channel(name)))]);
        if voice {
            body.insert("voice".into(), json!(true));
        }
        if !levels.is_empty() {
            body.insert("levels".into(), json!(levels));
        }
        self.write("channel", body)
    }

    /// A channel with all it is at once, in one event.
    pub fn set_up_channel(&mut self, channel: &ChannelInfo, voice: bool) -> LogEvent {
        let mut body = obj(vec![
            ("name", json!(clean_channel(&channel.name))),
            ("label", json!(js::take_trim(&channel.label, 32))),
            ("topic", json!(js::take_trim(&channel.topic, 140))),
            ("levels", json!(channel.levels)),
        ]);
        for (flag, on) in [("voice", voice), ("nsfw", channel.nsfw), ("mediaOnly", channel.media_only), ("noTalking", channel.no_talking)] {
            if on {
                body.insert(flag.into(), json!(true));
            }
        }
        let emoji = clean_channel_emoji(&channel.emoji);
        if !emoji.is_empty() {
            body.insert("emoji".into(), json!(emoji));
        }
        self.write("channel", body)
    }

    fn channel_change(&mut self, name: &str, voice: bool, more: Vec<(&str, Value)>) -> LogEvent {
        let mut body = obj(vec![("name", json!(clean_channel(name)))]);
        for (k, v) in more {
            body.insert(k.to_string(), v);
        }
        if voice {
            body.insert("voice".into(), json!(true));
        }
        self.write("channel", body)
    }

    pub fn label_channel(&mut self, name: &str, label: &str, voice: bool) -> LogEvent {
        self.channel_change(name, voice, vec![("label", json!(js::take_trim(label, 32)))])
    }

    pub fn set_topic(&mut self, name: &str, topic: &str, voice: bool) -> LogEvent {
        self.channel_change(name, voice, vec![("topic", json!(js::take_trim(topic, 140)))])
    }

    /// Puts one emoji before a channel's name, in place of its mark. Empty takes it away.
    pub fn set_channel_emoji(&mut self, name: &str, emoji: &str, voice: bool) -> LogEvent {
        self.channel_change(name, voice, vec![("emoji", json!(clean_channel_emoji(emoji)))])
    }

    pub fn set_nsfw(&mut self, name: &str, nsfw: bool) -> LogEvent {
        self.channel_change(name, false, vec![("nsfw", json!(nsfw))])
    }

    pub fn set_media_only(&mut self, name: &str, media_only: bool) -> LogEvent {
        self.channel_change(name, false, vec![("mediaOnly", json!(media_only))])
    }

    /// The web client writes `voice` before `noTalking` here.
    pub fn set_no_talking(&mut self, name: &str, no_talking: bool) -> LogEvent {
        self.write("channel", obj(vec![("name", json!(clean_channel(name))), ("voice", json!(true)), ("noTalking", json!(no_talking))]))
    }

    pub fn set_channel_levels(&mut self, name: &str, levels: &[String], voice: bool) -> LogEvent {
        self.channel_change(name, voice, vec![("levels", json!(levels))])
    }

    /// Puts the channels in this order, for everybody. Channels it does not name go after, by name.
    pub fn order_channels(&mut self, names: &[String], voice: bool) -> LogEvent {
        let order = clean_order(&names.iter().map(|n| json!(n)).collect::<Vec<_>>());
        let mut body = obj(vec![("order", json!(order))]);
        if voice {
            body.insert("voice".into(), json!(true));
        }
        self.write("channel", body)
    }

    pub fn drop_channel(&mut self, name: &str, voice: bool) -> LogEvent {
        self.channel_change(name, voice, vec![("gone", json!(true))])
    }

    // ---- Webhooks ----

    /// The webhooks there are, stopped ones too, and not deleted ones.
    pub fn hooks(&self) -> Vec<HookInfo> {
        self.log.hooks().iter().filter(|h| h.gone_at.is_none()).cloned().collect()
    }

    pub fn add_hook(&mut self, name: &str, channel: &str) -> String {
        let hook = make_hook();
        let clean = clean_hook_name(Some(&json!(name)));
        self.write(
            "hook",
            obj(vec![
                ("id", json!(hook.id)),
                ("name", json!(if clean.is_empty() { "Webhook".to_string() } else { clean })),
                ("channel", json!(channel_or_default(channel))),
                ("pub", json!(hook.pubkey)),
                ("key", json!(hook.key)),
                ("seed", json!(hook.seed)),
            ]),
        );
        hook.id
    }

    pub fn rename_hook(&mut self, id: &str, name: &str) -> LogEvent {
        let clean = clean_hook_name(Some(&json!(name)));
        self.write("hook", obj(vec![("id", json!(id)), ("name", json!(if clean.is_empty() { "Webhook".to_string() } else { clean }))]))
    }

    pub fn drop_hook(&mut self, id: &str) -> LogEvent {
        self.write("hook", obj(vec![("id", json!(id)), ("gone", json!(true))]))
    }

    // ---- Direct messages ----

    pub fn say_direct(&mut self, to: &str, text: &str, files: &[Attachment]) -> Option<LogEvent> {
        let key = self.identity.shared_key(to)?;
        let seal = |plain: &str| -> (String, String) {
            let iv: [u8; IV_BYTES] = random_bytes();
            (to_base64(&iv), to_base64(&key.encrypt(&iv, plain.as_bytes(), &[])))
        };
        let plain = trim_to_bytes(text, MAX_DM_BYTES);
        let (iv, sealed) = seal(&plain);
        let mut body = obj(vec![("to", json!(to)), ("iv", json!(iv)), ("box", json!(sealed))]);
        // Files are sealed in their own box so clients that know only `box` still open the words.
        let attached = clean_files(Some(&files_json(files)));
        if !attached.is_empty() {
            let (fiv, fbox) = seal(&js::stringify(&files_json(&attached)));
            body.insert("fiv".into(), json!(fiv));
            body.insert("fbox".into(), json!(fbox));
        }
        let event = self.write("dm", body);
        self.opened.insert(event.id.clone(), plain);
        if !attached.is_empty() {
            self.opened_files.insert(event.id.clone(), attached);
        }
        Some(event)
    }

    /// Opens every direct message to or from this person not opened yet. True when one opened.
    pub fn read_direct(&mut self) -> bool {
        let mut fresh = false;
        for e in self.log.all().iter() {
            if e.kind != "dm" || self.opened.contains_key(&e.id) {
                continue;
            }
            let to = e.text("to");
            if e.author != self.me && to != self.me {
                continue;
            }
            let other = if e.author == self.me { to } else { e.author.clone() };
            let open = |iv: &str, sealed: &str| -> Option<Vec<u8>> {
                let key = self.identity.shared_key(&other)?;
                key.decrypt(&from_base64(iv)?, &from_base64(sealed)?, &[])
            };
            match open(&e.text("iv"), &e.text("box")) {
                Some(plain) => {
                    self.opened.insert(e.id.clone(), String::from_utf8_lossy(&plain).into_owned());
                    if let Some(fbox) = e.str("fbox") {
                        let files = open(&e.text("fiv"), fbox).and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                        self.opened_files.insert(e.id.clone(), clean_files(files.as_ref()));
                    }
                    fresh = true;
                }
                None => {
                    self.opened.insert(e.id.clone(), String::new());
                }
            }
        }
        fresh
    }

    pub fn direct_files(&self, id: &str) -> Vec<Attachment> {
        self.opened_files.get(id).cloned().unwrap_or_default()
    }

    pub fn direct_text(&self, id: &str) -> String {
        self.opened.get(id).cloned().unwrap_or_default()
    }

    pub fn directs(&self) -> Vec<DirectInfo> {
        let names = self.log.names();
        let mut out: indexmap::IndexMap<String, DirectInfo> = indexmap::IndexMap::new();
        for e in self.log.all().iter() {
            if e.kind != "dm" {
                continue;
            }
            let to = e.text("to");
            let mine = e.author == self.me;
            if !mine && to != self.me {
                continue;
            }
            let other = if mine { to } else { e.author.clone() };
            if !is_person_key(&other) {
                continue;
            }
            let was = out.entry(other.clone()).or_insert_with(|| DirectInfo { key: other.clone(), name: String::new(), last: 0.0, unread: 0 });
            if let Some(name) = names.get(&other) {
                was.name = name.clone();
            }
            if e.at > was.last {
                was.last = e.at;
            }
            if !mine && e.lamport > self.read_dm.get(&other).copied().unwrap_or(0) {
                was.unread += 1;
            }
        }
        let mut list: Vec<DirectInfo> = out.into_values().collect();
        list.sort_by(|a, b| b.last.partial_cmp(&a.last).unwrap_or(std::cmp::Ordering::Equal));
        list
    }

    pub fn direct_with(&self, other: &str) -> Vec<Message> {
        let names = self.log.names();
        let mut out = Vec::new();
        for e in self.log.all().iter() {
            if e.kind != "dm" {
                continue;
            }
            let to = e.text("to");
            let mine = e.author == self.me;
            let them = if mine { to.as_str() } else { e.author.as_str() };
            if them != other || (!mine && to != self.me) {
                continue;
            }
            let text = self.opened.get(&e.id).cloned().unwrap_or_default();
            let files = self.direct_files(&e.id);
            if text.is_empty() && files.is_empty() {
                continue;
            }
            out.push(Message {
                id: e.id.clone(),
                author: e.author.clone(),
                name: names.get(&e.author).cloned().unwrap_or_default(),
                at: e.at,
                lamport: e.lamport,
                text,
                files,
                ..Default::default()
            });
        }
        out
    }

    pub fn set_direct_read(&mut self, marks: &HashMap<String, i64>) {
        self.read_dm = marks.clone();
    }

    pub fn direct_high_water(&self, other: &str) -> i64 {
        self.direct_with(other).iter().map(|m| m.lamport).max().unwrap_or(0)
    }

    // ---- Profiles ----

    /// Says who this person is here, when it differs from what the log holds. None keeps the
    /// picture or cover the log has.
    pub fn announce_name(&mut self, name: &str, avatar: Option<&str>, cover: Option<&str>) -> Option<LogEvent> {
        self.name = name.to_string();
        let picture = match avatar {
            None => self.avatar_of(&self.me),
            Some(raw) => clean_avatar_str(raw),
        };
        let banner = match cover {
            None => self.cover_of(&self.me),
            Some(raw) => clean_cover_str(raw),
        };
        let same_name = self.log.names().get(&self.me).map(String::as_str) == Some(name);
        let same_picture = self.avatar_of(&self.me) == picture;
        let same_cover = self.cover_of(&self.me) == banner;
        let said = self.log.bots().get(&self.me).cloned();
        let same_bot = bot_body(said.as_ref()) == bot_body(self.bot.as_ref());
        if same_name && same_picture && same_cover && same_bot {
            return None;
        }
        let mut body = obj(vec![("name", json!(name)), ("avatar", json!(picture)), ("cover", json!(banner))]);
        body.extend(bot_body(self.bot.as_ref()));
        Some(self.write("profile", body))
    }

    /// The picture of a bot that says it is yours. '' takes it away.
    pub fn set_bot_picture(&mut self, bot: &str, picture: &str) -> LogEvent {
        let picture = if picture.is_empty() { String::new() } else { clean_avatar_str(picture) };
        self.write("bot", obj(vec![("bot", json!(bot)), ("avatar", json!(picture))]))
    }

    pub fn rename_bot(&mut self, bot: &str, name: &str) -> LogEvent {
        self.write("bot", obj(vec![("bot", json!(bot)), ("name", json!(js::take16(name, 24)))]))
    }

    // ---- Taking in what others wrote ----

    /// Opens and checks events from the wire, and adds the new ones. `places` is where each came
    /// in the order the server sent them. Returns the new events, and the founder when this
    /// batch first showed who made the space.
    pub fn absorb(&mut self, candidates: &[Value], places: &[f64]) -> (Vec<Arc<LogEvent>>, Option<String>) {
        let room = self.log.room.clone();
        let opened: Vec<Option<LogEvent>> = candidates.iter().map(|raw| open_event(raw, &room)).collect();
        let mut fresh = Vec::new();
        for (i, event) in opened.into_iter().enumerate() {
            let Some(event) = event else { continue };
            let id = event.id.clone();
            if self.log.add(event, places.get(i).copied()) {
                if let Some(added) = self.log.get(&id) {
                    fresh.push(added.clone());
                }
            }
        }
        // In the order they came, which is the order the server kept them.
        self.note_claims(&fresh);
        let founder = if fresh.is_empty() { None } else { self.pin_founder() };
        (fresh, founder)
    }

    /// Who this person has not met yet, for the members list: every key that wrote here.
    pub fn members(&self) -> Vec<String> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut out = Vec::new();
        let all = self.log.all();
        for e in all.iter() {
            if seen.insert(e.author.as_str()) {
                out.push(e.author.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> RoomChat {
        RoomChat::new(&"ab".repeat(16), "", Identity::generate(), "Tester")
    }

    #[test]
    fn what_you_write_shows() {
        let mut chat = chat();
        chat.claim_founder();
        let said = chat.say("hello", "general", None, false, false, &[]);
        chat.react(&said.id, "👍", true);
        chat.edit(&said.id, "hello there");
        let messages = chat.log.messages_in("general");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "hello there");
        assert!(messages[0].edited);
        assert_eq!(messages[0].reactions["👍"].len(), 1);
        assert_eq!(chat.outbox.len(), 4);
        assert_eq!(chat.log.role_of(&chat.me), "owner");
    }

    #[test]
    fn another_device_reads_the_same() {
        let mut a = chat();
        a.claim_founder();
        a.set_space_name("Our place");
        a.make_channel("music", false, &[]);
        a.say("first", "music", None, false, false, &[]);
        let lines: Vec<Value> = a.outbox.iter().map(LogEvent::to_json).collect();
        let places: Vec<f64> = (0..lines.len()).map(|i| i as f64).collect();
        let mut b = RoomChat::new(&a.log.room, "", Identity::generate(), "Other");
        let (fresh, founder) = b.absorb(&lines, &places);
        assert_eq!(fresh.len(), 4);
        assert_eq!(founder.as_deref(), Some(a.me.as_str()));
        assert_eq!(b.log.space_name(), "Our place");
        assert_eq!(b.log.channels(false), vec!["general".to_string(), "music".to_string()]);
        assert_eq!(b.log.messages_in("music")[0].text, "first");
        // Into another room, nothing opens.
        let mut c = RoomChat::new(&"cd".repeat(16), "", Identity::generate(), "Third");
        assert!(c.absorb(&lines, &places).0.is_empty());
    }

    #[test]
    fn only_keepers_set_how_good_calls_may_be() {
        use crate::log::Quality;
        let mut owner = chat();
        owner.claim_founder();
        owner.set_space_name("Ours");
        assert_eq!(owner.log.quality(), Quality::default());
        owner.set_voice_quality(64);
        owner.set_screen_quality(720);
        assert_eq!(owner.log.quality(), Quality { voice_kbps: 64, screen_rows: 720 });
        // The name stays: an older app reads these as a change of nothing.
        assert_eq!(owner.log.space_name(), "Ours");
        let mut guest = RoomChat::new(&owner.log.room, "", Identity::generate(), "Guest");
        let theirs = guest.set_voice_quality(32);
        owner.log.add(theirs, Some(50.0));
        assert_eq!(owner.log.quality().voice_kbps, 64);
        // Not one of the choices, and no limit again.
        owner.write_raw("space", obj(vec![("voiceKbps", json!(7))]));
        owner.set_screen_quality(0);
        assert_eq!(owner.log.quality(), Quality::default());
    }

    #[test]
    fn direct_messages_open_only_for_the_two() {
        let mut a = chat();
        let b_id = Identity::generate();
        a.say_direct(&b_id.pubkey, "psst", &[]).unwrap();
        let lines: Vec<Value> = a.outbox.iter().map(LogEvent::to_json).collect();
        let mut b = RoomChat::new(&a.log.room, "", b_id, "B");
        b.absorb(&lines, &[0.0]);
        assert!(b.read_direct());
        assert_eq!(b.direct_with(&a.me)[0].text, "psst");
        assert_eq!(b.directs()[0].unread, 1);
        let mut c = RoomChat::new(&a.log.room, "", Identity::generate(), "C");
        c.absorb(&lines, &[0.0]);
        c.read_direct();
        assert!(c.directs().is_empty());
    }

    #[test]
    fn a_removed_person_is_left_out_and_keys_rotate() {
        let mut owner = chat();
        owner.claim_founder();
        let other = Identity::generate();
        let mut theirs = RoomChat::new(&owner.log.room, "", other.clone(), "Them");
        let said = theirs.say("hi", "general", None, false, false, &[]);
        owner.log.add(said, Some(10.0));
        owner.set_role(&other.pubkey, "kicked", true);
        let late = theirs.say("still here?", "general", None, false, false, &[]);
        owner.log.add(late, Some(20.0));
        let texts: Vec<String> = owner.log.messages_in("general").iter().map(|m| m.text.clone()).collect();
        assert_eq!(texts, vec!["hi".to_string()]);
        let mut keys = crate::keys::SpaceKeys::new(crate::crypto::AesKey::new(&[7u8; 32]).unwrap());
        let keeper = crate::keys::KeyKeeper::new(owner.identity.clone());
        assert!(matches!(keeper.need(&keys, &owner.log), Some(crate::keys::KeyNeed::Rotate { .. })));
        for body in keeper.bodies(&mut keys, &owner.log) {
            owner.write_raw("key", body);
        }
        assert!(keys.learn(&owner.log, &owner.identity));
        assert!(owner.log.invites_closed());
        assert!(keeper.need(&keys, &owner.log).is_none());
        assert!(!owner.log.admitted().as_ref().as_ref().unwrap().contains(&other.pubkey));
    }

    #[test]
    fn webhook_ids_are_digits() {
        let id = hook_id(&"ab".repeat(32));
        assert_eq!(id.len(), 18);
        assert!(id.bytes().all(|b| b.is_ascii_digit()));
        let hook = make_hook();
        assert_eq!(crate::identity::public_key_of(&hook.seed), hook.pubkey);
        let token = hook_token(&"ab".repeat(16), &"cd".repeat(32), &hook.key, &hook.seed, "general").unwrap();
        assert_eq!(crate::bytes::from_base64_url(&token).unwrap().len(), 113 + 7);
    }
}
