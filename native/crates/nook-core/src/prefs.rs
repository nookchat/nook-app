//! Settings that follow this person to their other devices, sealed in their record on each
//! server. Each key carries when it last changed, and the newer change wins.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Map, Value};

use crate::bytes::now_ms;
use crate::notice::{tell, Notice};
use crate::store::store;

pub const SYNCED: &[&str] = &[
    "nook.name.v1",
    "nook.avatar.v1",
    "nook.cover.v1",
    "nook.quick.v1",
    "nook.emoji.v1",
    "nook.gifstars.v1",
    "nook.volume.v1",
    "nook.sounds.v1",
    "nook.activity.v1",
    "nook.listening.v1",
    "nook.rail.v1",
    "nook.keys.v1",
    "nook.muted.v1",
    "nook.settings.v1",
    "nook.servers.v1",
    "nook.own.v1",
    "nook.status.v1",
];
const MERGED_LISTS: &[&str] = &["nook.servers.v1", "nook.own.v1"];
const STAMPS: &str = "nook.prefs.stamps.v1";

static APPLYING: AtomicBool = AtomicBool::new(false);

fn stamps() -> BTreeMap<String, f64> {
    store()
        .get_json(STAMPS)
        .and_then(|v| v.as_object().cloned())
        .map(|m| m.into_iter().filter_map(|(k, v)| Some((k, v.as_f64()?))).collect())
        .unwrap_or_default()
}

fn write_stamps(stamps: &BTreeMap<String, f64>) {
    let map: Map<String, Value> = stamps.iter().map(|(k, v)| (k.clone(), json!(*v as i64))).collect();
    store().set(STAMPS, &Value::Object(map).to_string());
}

/// Stamps a synced key each time it changes here, and tells `on_change`, so the record on each
/// server is saved again. Call once at start.
pub fn watch(on_change: impl Fn() + Send + Sync + 'static) {
    store().watch(move |key| {
        if APPLYING.load(Ordering::SeqCst) || !SYNCED.contains(&key) {
            return;
        }
        let mut when = stamps();
        when.insert(key.to_string(), now_ms() as f64);
        APPLYING.store(true, Ordering::SeqCst);
        write_stamps(&when);
        APPLYING.store(false, Ordering::SeqCst);
        on_change();
    });
}

/// What goes in the record: each synced value, and when it changed.
pub fn local_prefs() -> Value {
    let mut values = Map::new();
    for key in SYNCED {
        values.insert(key.to_string(), store().get(key).map(Value::String).unwrap_or(Value::Null));
    }
    let when: Map<String, Value> = stamps().into_iter().map(|(k, v)| (k, json!(v as i64))).collect();
    json!({ "values": values, "stamps": when })
}

fn merged_list(ours: Option<&str>, theirs: Option<&str>) -> String {
    let list = |raw: Option<&str>| -> Vec<String> {
        serde_json::from_str::<Value>(raw.unwrap_or("[]"))
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|a| a.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    let mut out: Vec<String> = Vec::new();
    for item in list(ours).into_iter().chain(list(theirs)) {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    serde_json::to_string(&out).unwrap()
}

/// Takes what another device saved, where it is newer. True when anything changed.
pub fn take_prefs(remote: Option<&Value>) -> bool {
    let Some(remote) = remote.and_then(Value::as_object) else { return false };
    let (Some(values), Some(theirs)) = (remote.get("values").and_then(Value::as_object), remote.get("stamps").and_then(Value::as_object)) else {
        return false;
    };
    let mut ours = stamps();
    let mut changed = false;
    let mut servers = false;
    let mut which = Vec::new();
    APPLYING.store(true, Ordering::SeqCst);
    for key in SYNCED {
        let when = theirs.get(*key).and_then(Value::as_f64).unwrap_or(0.0);
        let value = match values.get(*key) {
            Some(Value::String(s)) => Some(s.as_str()),
            Some(Value::Null) | None => None,
            Some(_) => continue,
        };
        if MERGED_LISTS.contains(key) {
            let held = store().get(key);
            let next = merged_list(held.as_deref(), value);
            if next != held.clone().unwrap_or_else(|| "[]".into()) {
                store().set(key, &next);
                servers = true;
                changed = true;
            }
            if when > ours.get(*key).copied().unwrap_or(0.0) {
                ours.insert(key.to_string(), when);
            }
            continue;
        }
        if when <= ours.get(*key).copied().unwrap_or(0.0) {
            continue;
        }
        match value {
            None => store().remove(key),
            Some(v) => store().set(key, v),
        }
        ours.insert(key.to_string(), when);
        changed = true;
        which.push(key.to_string());
    }
    write_stamps(&ours);
    APPLYING.store(false, Ordering::SeqCst);
    if !which.is_empty() {
        tell(Notice::PrefsChanged(which));
    }
    if servers {
        tell(Notice::RoomsChanged);
    }
    changed
}
