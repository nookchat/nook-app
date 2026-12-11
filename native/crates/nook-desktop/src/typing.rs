//! Who is typing, as the other apps tell it: a small note to everybody in the space every two
//! seconds while somebody types, which lasts five seconds unless their message comes first.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nook_core::space::Space;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;

/// Typing is told at most this often.
const EVERY: Duration = Duration::from_millis(2000);
/// And a note of it lasts this long.
pub const LASTS: Duration = Duration::from_millis(5000);

struct Typist {
    channel: String,
    at: Instant,
}

/// By space, then by the session that is typing.
static TYPING: Lazy<Mutex<HashMap<String, HashMap<String, Typist>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// When this device last told each space it was typing.
static SENT: Lazy<Mutex<HashMap<String, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// A note from another device. True when it was about typing.
pub fn heard(room: &str, from: &str, raw: &str) -> bool {
    let Ok(Value::Object(note)) = serde_json::from_str::<Value>(raw) else { return false };
    if note.get("t").and_then(Value::as_str) != Some("typing") {
        return false;
    }
    let channel = note.get("c").and_then(Value::as_str).map(nook_core::clean::clean_channel).filter(|c| !c.is_empty()).unwrap_or_else(|| "general".to_string());
    TYPING.lock().entry(room.to_string()).or_default().insert(from.to_string(), Typist { channel, at: Instant::now() });
    true
}

/// This device is typing in a channel.
pub fn say(space: &Space, channel: &str) {
    if channel.starts_with('@') || channel.is_empty() {
        return;
    }
    let now = Instant::now();
    {
        let mut sent = SENT.lock();
        if sent.get(&space.room.id).is_some_and(|at| now.duration_since(*at) < EVERY) {
            return;
        }
        sent.insert(space.room.id.clone(), now);
    }
    space.broadcast(&serde_json::json!({ "t": "typing", "c": channel }).to_string());
}

/// This device sent its message: the next keystroke tells the others again at once.
pub fn sent(room: &str) {
    SENT.lock().remove(room);
}

/// Messages came: whoever wrote them is not typing now, whatever their last note said.
pub fn done(space: &Space, ids: &[String]) {
    let authors: Vec<String> = {
        let chat = space.chat.lock();
        ids.iter().filter_map(|id| chat.log.get(id)).filter(|e| e.kind == "said").map(|e| e.author.clone()).collect()
    };
    if authors.is_empty() {
        return;
    }
    let mut all = TYPING.lock();
    let Some(here) = all.get_mut(&space.room.id) else { return };
    here.retain(|session, _| !authors.contains(&space.key_of(session)));
}

/// The names of who is typing in a channel now.
pub fn who(space: &Space, channel: &str) -> Vec<String> {
    let mut all = TYPING.lock();
    let Some(here) = all.get_mut(&space.room.id) else { return vec![] };
    here.retain(|_, t| t.at.elapsed() < LASTS);
    let me = space.chat.lock().me.clone();
    let mut keys: Vec<String> = here.iter().filter(|(_, t)| t.channel == channel).map(|(s, _)| space.key_of(s)).filter(|k| !k.is_empty() && *k != me).collect();
    keys.sort();
    keys.dedup();
    let chat = space.chat.lock();
    keys.iter().map(|k| chat.log.names().get(k).cloned().unwrap_or_else(|| k.chars().take(8).collect())).collect()
}

/// Whether anybody is typing anywhere, so the window looks again until they stop.
pub fn any() -> bool {
    TYPING.lock().values().any(|h| h.values().any(|t| t.at.elapsed() < LASTS))
}

pub fn words(names: &[String]) -> String {
    match names {
        [one] => format!("{one} is typing"),
        [a, b] => format!("{a} and {b} are typing"),
        _ => "Several people are typing".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_reads_as_the_other_apps_say_it() {
        assert_eq!(words(&["Jin".into()]), "Jin is typing");
        assert_eq!(words(&["Jin".into(), "Ann".into()]), "Jin and Ann are typing");
        assert_eq!(words(&["a".into(), "b".into(), "c".into()]), "Several people are typing");
    }

    #[test]
    fn only_typing_notes_are_taken() {
        assert!(heard("r", "s", r#"{"t":"typing","c":"dev"}"#));
        assert!(!heard("r", "s", r#"{"t":"sound","id":"x"}"#));
        assert!(!heard("r", "s", "not json"));
    }
}
