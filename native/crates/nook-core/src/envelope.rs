//! What goes between devices, sealed.
//!
//! Wire format: base64url(12 byte IV || AES-GCM ciphertext of the JSON envelope).

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::bytes::{from_base64_url, now_ms, random_hex, to_base64_url};
use crate::crypto::{sha256_hex, AesKey, IV_BYTES, TAG_BYTES};
use crate::js;

const MIN_SEALED_BYTES: usize = IV_BYTES + TAG_BYTES + 1;
const GUARD_TTL_MS: i64 = 120_000;

#[derive(Debug, Clone)]
pub struct Envelope {
    pub id: String,
    pub from: String,
    /// Absent means broadcast to the room.
    pub to: Option<String>,
    /// The sender's clock, so information only: never checked against ours.
    pub t: Value,
    pub kind: String,
    pub data: Option<Value>,
    /// The sender's public key, and their signature over the space and everything above.
    pub k: Option<Value>,
    pub s: Option<Value>,
    /// Set here, never sent: the key that signed it, checked, or '' when it came unsigned.
    pub signer: String,
}

impl Envelope {
    pub fn build(from: &str, kind: &str, to: Option<&str>, data: Option<Value>) -> Self {
        Self {
            id: random_hex(8),
            from: from.to_string(),
            to: to.filter(|t| !t.is_empty()).map(str::to_string),
            t: json!(now_ms()),
            kind: kind.to_string(),
            data,
            k: None,
            s: None,
            signer: String::new(),
        }
    }

    /// A message made here rather than received, such as a server saying somebody left.
    pub fn local(from: &str, kind: &str, id: String) -> Self {
        Self {
            id,
            from: from.to_string(),
            to: None,
            t: json!(now_ms()),
            kind: kind.to_string(),
            data: None,
            k: None,
            s: None,
            signer: String::new(),
        }
    }

    pub fn data_object(&self) -> Map<String, Value> {
        match &self.data {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        }
    }

    /// The fields in the order the web client writes them.
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("v".into(), json!(1));
        map.insert("id".into(), json!(self.id));
        map.insert("from".into(), json!(self.from));
        map.insert("t".into(), self.t.clone());
        map.insert("type".into(), json!(self.kind));
        if let Some(to) = &self.to {
            map.insert("to".into(), json!(to));
        }
        if let Some(data) = &self.data {
            map.insert("data".into(), data.clone());
        }
        if let Some(k) = &self.k {
            map.insert("k".into(), k.clone());
        }
        if let Some(s) = &self.s {
            map.insert("s".into(), s.clone());
        }
        Value::Object(map)
    }

    /// What a signature covers: the space, so it cannot be sent to another, and every field.
    pub fn signed_digest(&self, room: &str) -> String {
        let k = match &self.k {
            Some(Value::Null) | None => json!(""),
            Some(k) => k.clone(),
        };
        let parts = json!([
            room,
            1,
            self.id,
            self.from,
            self.to.clone().unwrap_or_default(),
            self.t,
            self.kind,
            self.data.clone().unwrap_or(Value::Null),
            k
        ]);
        sha256_hex(js::stringify(&parts).as_bytes())
    }
}

pub fn seal(key: &AesKey, env: &Envelope) -> String {
    to_base64_url(&key.seal(js::stringify(&env.to_json()).as_bytes()))
}

/// Seals any JSON value as an envelope's whole plain text.
pub fn seal_json(key: &AesKey, value: &Value) -> String {
    to_base64_url(&key.seal(js::stringify(value).as_bytes()))
}

/// The opened JSON of a sealed line, unchecked.
pub fn open_json(key: &AesKey, wire: &str) -> Option<Value> {
    if wire.len() < 20 || wire.len() > 400_000 {
        return None;
    }
    let bytes = from_base64_url(wire)?;
    if bytes.len() < MIN_SEALED_BYTES {
        return None;
    }
    let plain = key.open(&bytes)?;
    serde_json::from_slice(&plain).ok()
}

/// None for anything that cannot be trusted.
pub fn open(key: &AesKey, wire: &str) -> Option<Envelope> {
    let Value::Object(map) = open_json(key, wire)? else { return None };
    if map.get("v").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let id = map.get("id")?.as_str()?.to_string();
    let from = map.get("from")?.as_str()?.to_string();
    let kind = map.get("type")?.as_str()?.to_string();
    // A `to` that is not a string names nobody this device is: as the web client, it is dropped.
    let to = match map.get("to") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Bool(false)) => None,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => None,
        Some(_) => return None,
    };
    Some(Envelope {
        id,
        from,
        to,
        t: map.get("t").cloned().unwrap_or(Value::Null),
        kind,
        data: map.get("data").cloned(),
        k: map.get("k").cloned(),
        s: map.get("s").cloned(),
        signer: String::new(),
    })
}

#[derive(Default)]
pub struct ReplayGuard {
    seen: HashMap<String, i64>,
}

impl ReplayGuard {
    pub fn accept(&mut self, id: &str) -> bool {
        let now = now_ms();
        if self.seen.len() > 500 {
            self.seen.retain(|_, expiry| *expiry >= now);
        }
        if self.seen.contains_key(id) {
            return false;
        }
        self.seen.insert(id.to_string(), now + GUARD_TTL_MS);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens() {
        let key = AesKey::new(&[7u8; 32]).unwrap();
        let env = Envelope::build("aabbccddeeff", "announce", None, Some(json!({ "name": "Ada" })));
        let wire = seal(&key, &env);
        let back = open(&key, &wire).unwrap();
        assert_eq!(back.id, env.id);
        assert_eq!(back.kind, "announce");
        assert_eq!(back.signed_digest("room"), env.signed_digest("room"));
        let other = AesKey::new(&[8u8; 32]).unwrap();
        assert!(open(&other, &wire).is_none());
    }
}
