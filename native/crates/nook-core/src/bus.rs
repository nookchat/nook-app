//! Signals: what people's devices say to each other through the server while they are here.
//! Sealed with the space's key, signed by the sender, and never kept.

use std::sync::Arc;

use indexmap::IndexMap;
use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::connection::Channel;
use crate::envelope::{self, Envelope, ReplayGuard};
use crate::identity::{verify, Identity};
use crate::keys::{tagged, untag, SpaceKeys};

/// Sessions whose key is remembered: far more than ever share a space at once.
const MAX_SESSIONS: usize = 5000;

struct BusState {
    guard: ReplayGuard,
    /// The key each session signed with. A session that signed once always signs, with that key:
    /// a message in its name signed by anybody else, or unsigned, is somebody pretending to be it.
    signers: IndexMap<String, String>,
}

pub struct SignalBus {
    keys: Arc<Mutex<SpaceKeys>>,
    identity: Arc<Identity>,
    pub self_id: String,
    room: String,
    channel: Arc<Channel>,
    state: Mutex<BusState>,
}

impl SignalBus {
    pub fn new(keys: Arc<Mutex<SpaceKeys>>, identity: Arc<Identity>, self_id: &str, channel: Arc<Channel>, room: &str) -> Self {
        Self { keys, identity, self_id: self_id.to_string(), room: room.to_string(), channel, state: Mutex::new(BusState { guard: ReplayGuard::default(), signers: IndexMap::new() }) }
    }

    /// A signal off the wire, opened and checked, or None when it is not for this device.
    pub fn open(&self, wire: &str) -> Option<Envelope> {
        // A signal under a key this device does not hold is not for it. After a ban, one under
        // a key from before it came from somebody with only the old code.
        let (tag, sealed) = untag(wire);
        let opened = {
            let keys = self.keys.lock();
            let key = keys.signal_key(tag)?;
            if !keys.hears(tag) {
                return None;
            }
            envelope::open(key, sealed)?
        };
        let env = self.checked(opened)?;
        if env.from == self.self_id {
            return None;
        }
        if env.to.as_ref().is_some_and(|to| *to != self.self_id) {
            return None;
        }
        // The server sends everybody's last announce again after a reconnect, and that says they
        // are still here. Hearing an announce twice changes nothing else.
        let fresh = self.state.lock().guard.accept(&env.id);
        if !fresh && !(env.kind == "announce" && env.to.is_none()) {
            return None;
        }
        Some(env)
    }

    pub fn send(&self, kind: &str, to: Option<&str>, data: Option<Value>) {
        let mut env = Envelope::build(&self.self_id, kind, to, data);
        env.k = Some(json!(self.identity.pubkey));
        env.s = Some(json!(self.identity.sign(&env.signed_digest(&self.room))));
        let (tag, key) = self.keys.lock().writing();
        let wire = tagged(&tag, &envelope::seal(&key, &env));
        if kind == "announce" && env.to.is_none() {
            self.channel.publish_state(&wire, &self.self_id);
        } else {
            self.channel.publish(&wire);
        }
    }

    /// Who signed it, checked. A bad signature is dropped. So is one in the name of a session
    /// that signed with another key, or that signed before and now sends nothing. Unsigned, it
    /// still counts, but names no key: it is nobody in particular.
    fn checked(&self, mut env: Envelope) -> Option<Envelope> {
        let mut signer = String::new();
        if env.s.is_some() || env.k.is_some() {
            let k = env.k.as_ref().and_then(Value::as_str)?.to_string();
            let s = env.s.as_ref().and_then(Value::as_str)?;
            if !verify(&env.signed_digest(&self.room), s, &k) {
                return None;
            }
            signer = k;
        }
        {
            let mut state = self.state.lock();
            match state.signers.get(&env.from) {
                Some(bound) if *bound != signer => return None,
                Some(_) => {}
                None if !signer.is_empty() => {
                    if state.signers.len() >= MAX_SESSIONS {
                        state.signers.shift_remove_index(0);
                    }
                    state.signers.insert(env.from.clone(), signer.clone());
                }
                None => {}
            }
        }
        // The key an announce names is the one that signed it, or none.
        if env.kind == "announce" {
            if let Some(Value::Object(data)) = env.data.as_mut() {
                if signer.is_empty() {
                    data.remove("key");
                } else {
                    data.insert("key".into(), json!(signer));
                }
            }
        }
        env.signer = signer;
        Some(env)
    }
}
