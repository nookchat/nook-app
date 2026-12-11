//! Where the others are in a shared note, as the web app tells it: a small note to everybody in
//! the space, `{"t":"ncur","n":note,"s":start,"e":end}`, as the cursor moves and every five seconds
//! while the note is open, and `{"t":"ncur","n":null}` once it closes. Places count UTF-16 units,
//! as a browser's textarea does; -1 is a note open with no cursor in it yet.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nook_core::space::Space;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};

/// Sent again this often while the note is open, so somebody who comes later sees it.
pub const EVERY: Duration = Duration::from_secs(5);
/// A cursor not heard of for this long has gone.
const LASTS: Duration = Duration::from_secs(15);
/// The longest a note may be, as the web app checks a place.
const MAX_TEXT: i64 = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub note: String,
    pub start: i64,
    pub end: i64,
    heard: Instant,
    pub moved: Instant,
}

/// By space, then by the session.
static CURSORS: Lazy<Mutex<HashMap<String, HashMap<String, Cursor>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// What this device last sent each space, and when.
static MINE: Lazy<Mutex<HashMap<String, (String, Instant)>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// A note from another device. True when it was about a note cursor.
pub fn heard(room: &str, from: &str, raw: &str) -> bool {
    let Ok(Value::Object(line)) = serde_json::from_str::<Value>(raw) else { return false };
    if line.get("t").and_then(Value::as_str) != Some("ncur") {
        return false;
    }
    let note = Some(nook_core::clean::clean_note_id(line.get("n"))).filter(|n| !n.is_empty());
    let mut all = CURSORS.lock();
    let here = all.entry(room.to_string()).or_default();
    let Some(note) = note else {
        here.remove(from);
        return true;
    };
    let place = |v: Option<&Value>| -> i64 { v.and_then(Value::as_i64).filter(|n| (-1..=MAX_TEXT).contains(n)).unwrap_or(-1) };
    let start = place(line.get("s"));
    let end = if start < 0 { -1 } else { Some(place(line.get("e"))).filter(|e| *e >= 0).unwrap_or(start) };
    let now = Instant::now();
    let moved = match here.get(from) {
        Some(had) if had.note == note && had.start == start && had.end == end => had.moved,
        _ => now,
    };
    here.insert(from.to_string(), Cursor { note: note.to_string(), start, end, heard: now, moved });
    true
}

/// Tells the space where this device's cursor is in a note, or that no note is open. `None` for
/// the places while the box has not had the focus. Sends only what changed, or after `EVERY`.
pub fn say(space: &Space, note: Option<&str>, places: Option<(i64, i64)>) {
    let raw = match note {
        Some(n) => {
            let (s, e) = places.unwrap_or((-1, -1));
            json!({ "t": "ncur", "n": n, "s": s, "e": e }).to_string()
        }
        None => json!({ "t": "ncur", "n": null }).to_string(),
    };
    let room = space.room.id.clone();
    {
        let mut mine = MINE.lock();
        match mine.get(&room) {
            Some((last, at)) if *last == raw && at.elapsed() < EVERY => return,
            // Nothing open, and the others were told so.
            None if note.is_none() => return,
            _ => {}
        }
        if note.is_some() {
            mine.insert(room, (raw.clone(), Instant::now()));
        } else {
            mine.remove(&room);
        }
    }
    space.broadcast(&raw);
}

/// The others in a note, once each by person: the session that moved last for somebody on two
/// devices. As (their key, start, end) in UTF-16 units, start -1 for no cursor yet.
pub fn in_note(space: &Space, note: &str, me: &str) -> Vec<(String, i64, i64)> {
    let mut all = CURSORS.lock();
    let Some(here) = all.get_mut(&space.room.id) else { return Vec::new() };
    here.retain(|_, c| c.heard.elapsed() < LASTS);
    let mut by_key: HashMap<String, &Cursor> = HashMap::new();
    for (session, c) in here.iter() {
        if c.note != note {
            continue;
        }
        let key = space.key_of(session);
        if key.is_empty() || key == me {
            continue;
        }
        if by_key.get(&key).is_none_or(|o| c.moved > o.moved) {
            by_key.insert(key, c);
        }
    }
    let mut out: Vec<(String, i64, i64)> = by_key.into_iter().map(|(k, c)| (k, c.start, c.end)).collect();
    out.sort();
    out
}

/// UTF-16 units into the text, as a byte offset; past the end is the end.
pub fn byte_of(text: &str, units: i64) -> usize {
    let mut count = 0i64;
    for (i, c) in text.char_indices() {
        if count >= units {
            return i;
        }
        count += c.len_utf16() as i64;
    }
    text.len()
}

/// A byte offset as UTF-16 units into the text.
pub fn units_of(text: &str, byte: usize) -> i64 {
    text[..byte.min(text.len())].encode_utf16().count() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_count_as_a_browser_counts_them() {
        let text = "a😀b";
        assert_eq!(units_of(text, text.len()), 4);
        assert_eq!(byte_of(text, 3), "a😀".len());
        assert_eq!(byte_of(text, 99), text.len());
        assert_eq!(units_of(text, byte_of(text, 3)), 3);
    }

    #[test]
    fn cursors_are_read_as_the_web_app_sends_them() {
        assert!(!heard("r", "s1", r#"{"t":"typing","c":"x"}"#));
        assert!(heard("r", "s1", r#"{"t":"ncur","n":"0123abcd","s":3,"e":7}"#));
        let c = CURSORS.lock().get("r").and_then(|h| h.get("s1")).cloned().unwrap();
        assert_eq!((c.note.as_str(), c.start, c.end), ("0123abcd", 3, 7));
        // A caret, an open note with none yet, and a bad place.
        assert!(heard("r", "s2", r#"{"t":"ncur","n":"0123abcd","s":5}"#));
        assert_eq!(CURSORS.lock()["r"]["s2"].end, 5);
        assert!(heard("r", "s3", r#"{"t":"ncur","n":"0123abcd","s":-1,"e":-1}"#));
        assert_eq!(CURSORS.lock()["r"]["s3"].start, -1);
        assert!(heard("r", "s4", r#"{"t":"ncur","n":"0123abcd","s":"x"}"#));
        assert_eq!(CURSORS.lock()["r"]["s4"].start, -1);
        // Closed.
        assert!(heard("r", "s1", r#"{"t":"ncur","n":null}"#));
        assert!(!CURSORS.lock()["r"].contains_key("s1"));
    }
}
