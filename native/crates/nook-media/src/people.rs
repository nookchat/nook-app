//! How loud you hear each person, whether you have muted them for yourself, and their equalizer.
//! Kept by their key, under the web app's own name and shape (`src/net/volume.ts`): a level from
//! 0 to 2, a mute, and five band gains.

use serde_json::{Map, Value};

use crate::dsp;

const KEY: &str = "nook.volume.v1";
/// Twice as loud as they send it.
pub const LOUDEST: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub volume: f32,
    pub muted: bool,
    pub eq: [f32; 5],
}

impl Heard {
    /// What the mixer plays them at.
    pub fn level(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.volume
        }
    }
}

fn load() -> Map<String, Value> {
    match nook_core::store::store().get_json(KEY) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn part<'a>(saved: &'a Map<String, Value>, name: &str) -> Option<&'a Map<String, Value>> {
    saved.get(name).and_then(|v| v.as_object())
}

pub fn heard(key: &str) -> Heard {
    let saved = load();
    let volume = part(&saved, "level").and_then(|m| m.get(key)).and_then(|v| v.as_f64()).filter(|v| (0.0..=LOUDEST as f64).contains(v)).map(|v| v as f32).unwrap_or(1.0);
    let muted = part(&saved, "muted").and_then(|m| m.get(key)).and_then(|v| v.as_bool()) == Some(true);
    let eq = dsp::gains_from(part(&saved, "eq").and_then(|m| m.get(key)));
    Heard { volume, muted, eq }
}

fn change(name: &str, key: &str, value: Option<Value>) {
    let mut saved = load();
    let mut inner = part(&saved, name).cloned().unwrap_or_default();
    match value {
        Some(v) => inner.insert(key.to_string(), v),
        None => inner.remove(key),
    };
    saved.insert(name.to_string(), Value::Object(inner));
    nook_core::store::store().set_json(KEY, &Value::Object(saved));
    if let Some(engine) = crate::audio::running() {
        engine.refresh_people();
    }
}

pub fn set_volume(key: &str, volume: f32) {
    let v = volume.clamp(0.0, LOUDEST);
    change("level", key, if (v - 1.0).abs() < 0.005 { None } else { Some(serde_json::json!(v)) });
}

pub fn set_muted(key: &str, muted: bool) {
    change("muted", key, muted.then_some(Value::Bool(true)));
}

pub fn set_eq(key: &str, gains: [f32; 5]) {
    change("eq", key, if dsp::is_flat(&gains) { None } else { Some(dsp::gains_json(&gains)) });
}
