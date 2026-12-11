//! A space starts with one key, made from its code. When somebody is removed, the device of
//! whoever removed them makes a new one, and seals a copy for each person still in the space
//! with a key only that person and the sealer can work out. What is written after that is
//! sealed with the new key, so the code alone no longer opens it.
//!
//! Somebody who joins later has only the code. The first device that is online and holds the
//! newest key seals a copy for them too, a few seconds after they arrive.
//!
//! A ban closes that door. After it, only people let in get a copy: those who had the key, and
//! newcomers who show the pass of an invite made since the ban.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::bytes::{from_base64, now_ms, random_bytes, to_base64};
use crate::clean::{is_key_id, pass_proof};
use crate::crypto::{sha256_hex, AesKey};
use crate::identity::Identity;
use crate::log::{is_hook_kind, RoomLog};

/// How many copies go in one event, so it stays well inside one line.
const BOXES_PER_EVENT: usize = 200;
/// Somebody else who may do it waits a while first, so only one of them does.
const OTHERS_WAIT_MS: (u64, u64) = (2000, 6000);
const GRANT_WAIT_MS: (u64, u64) = (800, 5000);
/// How far ahead of this clock a removal may count.
const KICK_LEAD_MS: i64 = 5 * 60 * 1000;

/// The id of a key: a hash of it, so a copy that opens to a different key is caught.
pub fn key_id_of(raw: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(raw.len() + 16);
    bytes.extend_from_slice(b"nook-space-key-1");
    bytes.extend_from_slice(raw);
    sha256_hex(&bytes)[..32].to_string()
}

fn seal_for(identity: &Identity, person: &str, raw: &[u8]) -> Option<String> {
    Some(to_base64(&identity.shared_key(person)?.seal(raw)))
}

fn open_from(identity: &Identity, author: &str, sealed: &str) -> Option<Vec<u8>> {
    identity.shared_key(author)?.open(&from_base64(sealed)?)
}

/// A line or a signal sealed with a newer key starts with that key's id and a dot.
pub fn tagged(tag: &str, wire: &str) -> String {
    if tag.is_empty() {
        wire.to_string()
    } else {
        format!("{tag}.{wire}")
    }
}

/// The key id a line names, '' for the code's own key, and the sealed part.
pub fn untag(line: &str) -> (&str, &str) {
    if line.len() > 33 && line.as_bytes()[32] == b'.' && line.is_char_boundary(32) && is_key_id(&line[..32]) {
        (&line[..32], &line[33..])
    } else {
        ("", line)
    }
}

struct HookKey {
    key: AesKey,
    pubs: HashSet<String>,
}

pub struct SpaceKeys {
    pub base: AesKey,
    held: HashMap<String, AesKey>,
    /// Each webhook's own key, by its id, and the webhooks that post with it. Their lines open
    /// with it; nothing is written with it here. The server holds this key too, so a line under
    /// it counts only when that webhook wrote it, and only as a post.
    hook_keys: HashMap<String, HookKey>,
    /// Raw bytes of each key held, to seal copies for somebody new.
    raw: HashMap<String, [u8; 32]>,
    tried: HashSet<String>,
    current: String,
    /// After a ban: the only keys a signal may come under. None is any key held.
    since: Option<HashSet<String>>,
}

impl SpaceKeys {
    pub fn new(base: AesKey) -> Self {
        Self { base, held: HashMap::new(), hook_keys: HashMap::new(), raw: HashMap::new(), tried: HashSet::new(), current: String::new(), since: None }
    }

    /// The key a line under this tag opens with, or None when this device does not hold it yet.
    pub fn key(&self, tag: &str) -> Option<&AesKey> {
        if tag.is_empty() {
            return Some(&self.base);
        }
        self.held.get(tag).or_else(|| self.hook_keys.get(tag).map(|h| &h.key))
    }

    /// The key a signal under this tag opens with. Never a webhook's: a webhook sends no signals.
    pub fn signal_key(&self, tag: &str) -> Option<&AesKey> {
        if tag.is_empty() {
            Some(&self.base)
        } else {
            self.held.get(tag)
        }
    }

    /// Whether a line opened under this tag may stand. Under a space key, anything may. Under a
    /// webhook's key, only a post by that webhook.
    pub fn may_stand(&self, tag: &str, event: &Value) -> bool {
        if tag.is_empty() || self.held.contains_key(tag) {
            return true;
        }
        let Some(hook) = self.hook_keys.get(tag) else { return false };
        let author = event.get("author").and_then(Value::as_str);
        let kind = event.get("kind").and_then(Value::as_str);
        matches!((author, kind), (Some(a), Some(k)) if hook.pubs.contains(a) && is_hook_kind(k))
    }

    /// Takes the key of each webhook in the log, so what they post opens. True when one was new.
    pub fn learn_hooks(&mut self, hooks: &[(String, String)]) -> bool {
        let mut learned = false;
        for (key, pubkey) in hooks {
            let Some(raw) = from_base64(key).filter(|r| r.len() == 32) else { continue };
            let id = key_id_of(&raw);
            match self.hook_keys.get_mut(&id) {
                Some(held) => {
                    if !held.pubs.insert(pubkey.clone()) {
                        continue;
                    }
                }
                None => {
                    let Some(key) = AesKey::new(&raw) else { continue };
                    self.hook_keys.insert(id, HookKey { key, pubs: HashSet::from([pubkey.clone()]) });
                }
            }
            learned = true;
        }
        learned
    }

    pub fn has(&self, tag: &str) -> bool {
        self.held.contains_key(tag)
    }

    /// Whether a signal under this key is heard: after a ban, only one under the ban's key or newer.
    pub fn hears(&self, tag: &str) -> bool {
        self.since.as_ref().is_none_or(|s| s.contains(tag))
    }

    /// After a ban, the keys a signal may come under. Only once this device holds one of them.
    pub fn hear_only(&mut self, ids: &[String]) {
        self.since = if ids.iter().any(|id| self.held.contains_key(id)) { Some(ids.iter().cloned().collect()) } else { None };
    }

    /// The key to seal with now, and its tag.
    pub fn writing(&self) -> (String, AesKey) {
        (self.current.clone(), self.key(&self.current).unwrap_or(&self.base).clone())
    }

    /// Opens every copy sealed for `me`, and picks the newest trusted key held to write with.
    /// True when a key was learned or the one to write with changed.
    pub fn learn(&mut self, log: &RoomLog, identity: &Identity) -> bool {
        let mut learned = false;
        for boxed in log.key_boxes(&identity.pubkey).iter() {
            let seen = format!("{}:{}:{}", boxed.author, boxed.id, boxed.sealed);
            if self.held.contains_key(&boxed.id) || self.tried.contains(&seen) {
                continue;
            }
            self.tried.insert(seen);
            let Some(raw) = open_from(identity, &boxed.author, &boxed.sealed) else { continue };
            let Ok(raw) = <[u8; 32]>::try_from(raw.as_slice()) else { continue };
            if key_id_of(&raw) != boxed.id {
                continue;
            }
            self.add(boxed.id.clone(), raw);
            learned = true;
        }
        let newest = log.key_epochs().iter().rev().find(|e| self.held.contains_key(&e.id)).map(|e| e.id.clone()).unwrap_or_default();
        if newest != self.current || learned {
            self.current = newest;
            return true;
        }
        false
    }

    fn add(&mut self, id: String, raw: [u8; 32]) {
        if let Some(key) = AesKey::new(&raw) {
            self.held.insert(id.clone(), key);
            self.raw.insert(id, raw);
        }
    }

    /// A new key, with a copy for each person. The first event makes it the space's key.
    pub fn make(&mut self, identity: &Identity, people: &[String], after: i64) -> (String, Vec<Map<String, Value>>) {
        let raw: [u8; 32] = random_bytes();
        let id = key_id_of(&raw);
        self.add(id.clone(), raw);
        let mut bodies = self.copies(identity, &id, people);
        if bodies.is_empty() {
            let mut body = Map::new();
            body.insert("id".into(), json!(id));
            body.insert("boxes".into(), json!({}));
            bodies.push(body);
        }
        bodies[0].insert("new".into(), json!(true));
        bodies[0].insert("after".into(), json!(after));
        (id, bodies)
    }

    /// Copies of a key this device holds, for these people, in events small enough for a line.
    pub fn copies(&self, identity: &Identity, id: &str, people: &[String]) -> Vec<Map<String, Value>> {
        let Some(raw) = self.raw.get(id) else { return vec![] };
        people
            .chunks(BOXES_PER_EVENT)
            .map(|chunk| {
                let mut boxes = Map::new();
                for person in chunk {
                    if let Some(sealed) = seal_for(identity, person, raw) {
                        boxes.insert(person.clone(), json!(sealed));
                    }
                }
                let mut body = Map::new();
                body.insert("id".into(), json!(id));
                body.insert("boxes".into(), Value::Object(boxes));
                body
            })
            .collect()
    }
}

fn between((least, most): (u64, u64)) -> u64 {
    least + (rand::random::<f64>() * (most - least) as f64) as u64
}

pub enum KeyNeed {
    Rotate { after: i64, mine: bool },
    Grant { id: String, people: Vec<String> },
}

/// Looks after the space's key for this device: a new one after somebody is removed, if this
/// person may remove people, and a copy for anybody who does not have the newest one yet.
/// It holds no timer of its own: the space asks `wait`, sleeps, then calls `bodies`.
pub struct KeyKeeper {
    identity: Arc<Identity>,
    /// Newcomers who showed a pass that checks out, after a ban.
    passed: HashSet<String>,
    checked: HashSet<String>,
    /// A turn is waiting, or being written.
    pub pending: bool,
}

impl KeyKeeper {
    pub fn new(identity: Arc<Identity>) -> Self {
        Self { identity, passed: HashSet::new(), checked: HashSet::new(), pending: false }
    }

    /// Who may be given the key: after a ban, only people let in, and newcomers with a good pass.
    fn may_have(&self, log: &RoomLog, person: &str) -> bool {
        match log.admitted().as_ref() {
            None => true,
            Some(ok) => ok.contains(person) || self.passed.contains(person),
        }
    }

    /// Checks the passes newcomers showed against the invites made since the ban.
    pub fn check_passes(&mut self, log: &RoomLog) {
        let admitted = log.admitted();
        let Some(ok) = admitted.as_ref() else { return };
        let passes = log.passes();
        if passes.is_empty() {
            return;
        }
        let auth = log.authority();
        for (person, proofs) in log.joins().iter() {
            if ok.contains(person) || self.passed.contains(person) || auth.is_kicked(person) {
                continue;
            }
            for pass in passes.iter() {
                if !self.checked.insert(format!("{person}:{pass}")) {
                    continue;
                }
                if proofs.contains(&pass_proof(pass, person)) {
                    self.passed.insert(person.clone());
                    break;
                }
            }
        }
    }

    /// Whether somebody was removed after the newest key was made, or somebody still lacks it.
    pub fn need(&self, keys: &SpaceKeys, log: &RoomLog) -> Option<KeyNeed> {
        let me = &self.identity.pubkey;
        let auth = log.authority();
        if auth.is_kicked(me) || log.closed() {
            return None;
        }
        let epochs = log.key_epochs();
        let newest = epochs.last();
        // A removal placed far ahead would never be covered: a key covers at most a day past its
        // own place, so each new one would call for another. Past the clock, it counts as now.
        let last_kick = auth.kicked_at.values().copied().max().unwrap_or(0).max(0).min(now_ms() + KICK_LEAD_MS);
        if last_kick > newest.map(|k| k.covers).unwrap_or(0) {
            if !auth.can(me, "remove") {
                return None;
            }
            let mine = log.removal_at(last_kick).is_some_and(|kick| kick.author == *me);
            return Some(KeyNeed::Rotate { after: last_kick, mine });
        }
        let newest = newest.filter(|k| keys.has(&k.id))?;
        // Not until the removal it was made for is here too: see RoomLog::holds_removal_for.
        if !log.holds_removal_for(&newest.id) {
            return None;
        }
        let boxed = log.key_holders(&newest.id);
        let people: Vec<String> = log.key_members().iter().filter(|p| !boxed.contains(*p) && self.may_have(log, p)).cloned().collect();
        if people.is_empty() {
            None
        } else {
            Some(KeyNeed::Grant { id: newest.id.clone(), people })
        }
    }

    /// How long to wait before acting on what is needed now, or None when nothing is.
    pub fn wait(&mut self, keys: &SpaceKeys, log: &RoomLog) -> Option<u64> {
        self.check_passes(log);
        if self.pending {
            return None;
        }
        Some(match self.need(keys, log)? {
            KeyNeed::Rotate { mine: true, .. } => 0,
            KeyNeed::Rotate { .. } => between(OTHERS_WAIT_MS),
            KeyNeed::Grant { .. } => between(GRANT_WAIT_MS),
        })
    }

    /// The 'key' events to write now, if the need still stands after the wait.
    pub fn bodies(&self, keys: &mut SpaceKeys, log: &RoomLog) -> Vec<Map<String, Value>> {
        match self.need(keys, log) {
            None => vec![],
            Some(KeyNeed::Rotate { after, .. }) => {
                let mut people = vec![self.identity.pubkey.clone()];
                for p in log.key_members().iter() {
                    if self.may_have(log, p) && !people.contains(p) {
                        people.push(p.clone());
                    }
                }
                keys.make(&self.identity, &people, after).1
            }
            Some(KeyNeed::Grant { id, people }) => keys.copies(&self.identity, &id, &people),
        }
    }
}
