//! Who is in the space right now, by what their devices announce, and small messages between them.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::bus::SignalBus;
use crate::bytes::{is_hex, now_ms};
use crate::envelope::Envelope;
use crate::js;

#[derive(Debug, Clone, PartialEq)]
pub struct MeshPeer {
    pub id: String,
    /// The public key that signs their messages: the person, across sessions.
    pub key: String,
    pub name: String,
    pub last_seen: i64,
}

pub enum MeshEvent {
    /// Somebody came, went, or changed their name.
    Peers,
    Data { from: String, raw: String },
    None,
}

pub struct Mesh {
    self_id: String,
    name: String,
    seen: HashMap<String, MeshPeer>,
    stopped: bool,
}

impl Mesh {
    pub fn new(self_id: &str, name: &str) -> Self {
        Self { self_id: self_id.to_string(), name: name.to_string(), seen: HashMap::new(), stopped: false }
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = name.to_string();
    }

    pub fn peers(&self) -> Vec<MeshPeer> {
        let mut out: Vec<MeshPeer> = self.seen.values().cloned().collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn peer(&self, id: &str) -> Option<&MeshPeer> {
        self.seen.get(id)
    }

    pub fn forget(&mut self, id: &str) -> bool {
        self.seen.remove(id).is_some()
    }

    pub fn broadcast(&self, bus: &SignalBus, raw: &str) {
        bus.send("mdata", None, Some(json!(raw)));
    }

    pub fn send_to(&self, bus: &SignalBus, peer: &str, raw: &str) {
        bus.send("mdata", Some(peer), Some(json!(raw)));
    }

    pub fn stop(&mut self, bus: &SignalBus) {
        self.stopped = true;
        bus.send("bye", None, None);
        self.seen.clear();
    }

    /// Says this device is here, by name, with whatever else the space wants known.
    pub fn announce(&self, bus: &SignalBus, extra: Map<String, Value>) {
        if self.stopped {
            return;
        }
        let mut data = Map::new();
        data.insert("name".into(), json!(self.name));
        data.extend(extra);
        bus.send("announce", None, Some(Value::Object(data)));
    }

    pub fn handle(&mut self, env: &Envelope) -> MeshEvent {
        if self.stopped {
            return MeshEvent::None;
        }
        match env.kind.as_str() {
            "announce" => {
                let data = env.data_object();
                let name = data.get("name").and_then(Value::as_str).map(|n| js::take16(n, 24).to_string()).unwrap_or_default();
                let key = data.get("key").and_then(Value::as_str).filter(|k| is_hex(k, 64)).unwrap_or("").to_string();
                let known = self.seen.get(&env.from).cloned();
                let changed = known.as_ref().is_none_or(|k| k.name != name);
                self.seen.insert(
                    env.from.clone(),
                    MeshPeer {
                        id: env.from.clone(),
                        name: if name.is_empty() { known.as_ref().map(|k| k.name.clone()).unwrap_or_default() } else { name },
                        key: if key.is_empty() { known.map(|k| k.key).unwrap_or_default() } else { key },
                        last_seen: now_ms(),
                    },
                );
                if changed {
                    MeshEvent::Peers
                } else {
                    MeshEvent::None
                }
            }
            "bye" => {
                if self.seen.remove(&env.from).is_some() {
                    MeshEvent::Peers
                } else {
                    MeshEvent::None
                }
            }
            "mdata" => match env.data.as_ref().and_then(Value::as_str) {
                Some(raw) if env.from != self.self_id => MeshEvent::Data { from: env.from.clone(), raw: raw.to_string() },
                _ => MeshEvent::None,
            },
            _ => MeshEvent::None,
        }
    }
}
