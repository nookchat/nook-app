//! The soundboard, as the web app has it: a sound is never sent as voice. Whoever plays one tells
//! the space `{"t":"sound","s":"c:<id>","v":<voice channel>}`, and everybody standing in that
//! channel plays it themselves. Each person may play twenty in an hour, and no faster than one
//! each 120ms; a sound from somebody past that, or whose level has no soundboard, is not played.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};

use nook_core::space::Space;

/// A sound somebody added: its id on the wire is this and the board id.
pub const CUSTOM: &str = "c:";
pub const PER_HOUR: usize = 20;
const HOUR_MS: i64 = 60 * 60 * 1000;
const EVERY_MS: i64 = 120;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// When each person's plays were, by key, and this device's own.
static HEARD: Lazy<Mutex<HashMap<String, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static SENT: Lazy<Mutex<Vec<i64>>> = Lazy::new(|| Mutex::new(Vec::new()));

/// How long until another may go, in ms: 0 when one may go now.
pub fn wait(times: &[i64], now: i64) -> i64 {
    let mut recent: Vec<i64> = times.iter().copied().filter(|t| *t > now - HOUR_MS && *t <= now).collect();
    recent.sort_unstable();
    if recent.len() < PER_HOUR {
        return 0;
    }
    recent[recent.len() - PER_HOUR] + HOUR_MS - now
}

/// Counts a play when it is within the allowance: false when it is too soon or past the hour's.
fn turn(times: &mut Vec<i64>, now: i64) -> bool {
    times.retain(|t| *t > now - HOUR_MS && *t <= now);
    if times.last().is_some_and(|last| now - last < EVERY_MS) || wait(times, now) > 0 {
        return false;
    }
    times.push(now);
    true
}

/// Fetched, decoded and played; fetched only once.
fn fetch_and_play(space: &Arc<Space>, board_id: &str) {
    let Some(sound) = space.chat.lock().log.board_sounds().iter().find(|b| b.id == board_id).cloned() else { return };
    if let Some(clip) = nook_media::board::cached(&sound.file.id) {
        nook_media::board::play(&sound.file.id, &clip);
        return;
    }
    let (server, room) = (space.server.clone(), space.room.id.clone());
    nook_core::rt::spawn(async move {
        let f = &sound.file;
        match nook_core::files::open_file(&server, &room, &f.id, &f.key, f.size, f.chunk).await {
            Ok(bytes) => match nook_media::board::decode(&f.id, &bytes) {
                Some(clip) => {
                    nook_media::board::play(&f.id, &clip);
                }
                None => log::warn!("sound {}: not a sound file this app can play", sound.label),
            },
            Err(err) => log::warn!("sound {}: {err}", sound.label),
        }
    });
}

/// Plays a sound to this device only.
pub fn preview(space: &Arc<Space>, board_id: &str) {
    let Some(sound) = space.chat.lock().log.board_sounds().iter().find(|b| b.id == board_id).cloned() else { return };
    if let Some(clip) = nook_media::board::cached(&sound.file.id) {
        nook_media::board::preview(&clip);
        return;
    }
    let (server, room) = (space.server.clone(), space.room.id.clone());
    nook_core::rt::spawn(async move {
        let f = &sound.file;
        if let Ok(bytes) = nook_core::files::open_file(&server, &room, &f.id, &f.key, f.size, f.chunk).await {
            match nook_media::board::decode(&f.id, &bytes) {
                Some(clip) => {
                    log::info!("sound {}: {} bytes, {:.1}s", sound.label, bytes.len(), clip.len() as f32 / 48_000.0);
                    nook_media::board::preview(&clip)
                }
                None => log::warn!("sound {}: not a sound file this app can play", sound.label),
            }
        }
    });
}

/// Opens every sound of a space ahead, so the first play is not late.
pub fn warm(space: &Arc<Space>) {
    let sounds = space.chat.lock().log.board_sounds();
    for sound in sounds.iter() {
        if nook_media::board::cached(&sound.file.id).is_some() {
            continue;
        }
        let (server, room, f, label) = (space.server.clone(), space.room.id.clone(), sound.file.clone(), sound.label.clone());
        nook_core::rt::spawn(async move {
            match nook_core::files::open_file(&server, &room, &f.id, &f.key, f.size, f.chunk).await {
                Ok(bytes) => match nook_media::board::decode(&f.id, &bytes) {
                    Some(clip) => log::info!("sound {}: {} bytes, {:.1}s", label, bytes.len(), clip.len() as f32 / 48_000.0),
                    None => log::warn!("sound {label}: not a sound file this app can play"),
                },
                Err(err) => log::warn!("sound {label}: {err}"),
            }
        });
    }
}

/// Plays a sound for everybody in this device's voice channel. Err says why it did not go.
pub fn send(space: &Arc<Space>, board_id: &str) -> Result<(), String> {
    if !space.chat.lock().can("soundboard") {
        return Err("Your level cannot use the soundboard.".into());
    }
    let voice = nook_media::voice::voice_of(&space.room.id);
    let Some(here) = voice.as_ref().and_then(|v| v.here()) else {
        return Err("Join a voice channel to play sounds. Only the people in it hear them.".into());
    };
    let now = now_ms();
    {
        let mut sent = SENT.lock();
        let left = wait(&sent, now);
        if left > 0 {
            let minutes = ((left + 59_999) / 60_000).max(1);
            return Err(format!("That is {PER_HOUR} sounds in the last hour. The next one can go in {minutes} minute{}.", if minutes == 1 { "" } else { "s" }));
        }
        if !turn(&mut sent, now) {
            return Ok(());
        }
    }
    space.broadcast(&json!({ "t": "sound", "s": format!("{CUSTOM}{board_id}"), "v": here }).to_string());
    if !voice.is_some_and(|v| v.deafened()) {
        fetch_and_play(space, board_id);
    }
    Ok(())
}

/// Something small came from another device: plays it when it is a sound meant for here.
pub fn heard(room: &str, from: &str, raw: &str) {
    if !raw.starts_with(r#"{"t":"sound""#) {
        return;
    }
    let Ok(note) = serde_json::from_str::<Value>(raw) else { return };
    let (Some(id), Some(channel)) = (note.get("s").and_then(Value::as_str), note.get("v").and_then(Value::as_str)) else { return };
    let Some(board_id) = id.strip_prefix(CUSTOM) else { return };
    let Some(space) = nook_core::registry::get(room) else { return };
    let Some(voice) = nook_media::voice::voice_of(room) else { return };
    // Only for the people standing in the same voice channel as the one who played it.
    if voice.here().as_deref() != Some(channel) || voice.where_is(from).as_deref() != Some(channel) {
        return;
    }
    let key = space.key_of(from);
    // Played by somebody whose level has no soundboard: a changed app, so nobody hears it.
    if !space.chat.lock().log.can(&key, "soundboard") {
        return;
    }
    if !turn(HEARD.lock().entry(key).or_default(), now_ms()) || voice.deafened() {
        return;
    }
    fetch_and_play(&space, board_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twenty_an_hour_then_a_wait() {
        let mut times = Vec::new();
        let start = 1_000_000_000;
        for i in 0..PER_HOUR as i64 {
            assert!(turn(&mut times, start + i * 1000));
        }
        let now = start + PER_HOUR as i64 * 1000;
        assert!(!turn(&mut times, now));
        assert_eq!(wait(&times, now), HOUR_MS - PER_HOUR as i64 * 1000);
        assert!(turn(&mut times, start + HOUR_MS + 1));
    }

    #[test]
    fn not_faster_than_every_120ms() {
        let mut times = Vec::new();
        assert!(turn(&mut times, 5_000));
        assert!(!turn(&mut times, 5_050));
        assert!(turn(&mut times, 5_200));
    }
}
