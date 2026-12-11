//! The app's own sounds, the same as the web app's (public/sounds): a message, a mention, somebody
//! joining, your own mute and deafen, a share starting, a call ringing. Off with Sounds off in
//! Settings, and the message ones are quiet in Do not disturb.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use nook_core::store::store;

pub const SOUNDS_KEY: &str = "nook.sounds.v1";
const STATUS_KEY: &str = "nook.status.v1";
/// A burst of the same cue is one sound.
const MIN_GAP: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cue {
    Join,
    Leave,
    Message,
    Mention,
    Ring,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    Hangup,
    Stream,
}

impl Cue {
    fn bytes(self) -> &'static [u8] {
        match self {
            Cue::Join => include_bytes!("../../../../public/sounds/join.mp3"),
            Cue::Leave => include_bytes!("../../../../public/sounds/leave.mp3"),
            Cue::Message => include_bytes!("../../../../public/sounds/message.mp3"),
            Cue::Mention => include_bytes!("../../../../public/sounds/mention.mp3"),
            Cue::Ring => include_bytes!("../../../../public/sounds/ring.mp3"),
            Cue::Mute => include_bytes!("../../../../public/sounds/mute.mp3"),
            Cue::Unmute => include_bytes!("../../../../public/sounds/unmute.mp3"),
            Cue::Deafen => include_bytes!("../../../../public/sounds/deafen.mp3"),
            Cue::Undeafen => include_bytes!("../../../../public/sounds/undeafen.mp3"),
            Cue::Hangup => include_bytes!("../../../../public/sounds/hangup.mp3"),
            Cue::Stream => include_bytes!("../../../../public/sounds/stream.mp3"),
        }
    }

    /// How loud each plays: the clips are mastered loud, and these sit under a voice.
    fn loudness(self) -> f32 {
        match self {
            Cue::Join | Cue::Leave | Cue::Hangup | Cue::Stream => 0.7,
            Cue::Mention => 0.65,
            Cue::Ring => 0.6,
            _ => 0.55,
        }
    }

    fn id(self) -> String {
        format!("cue:{self:?}")
    }
}

static CLIPS: Lazy<Mutex<HashMap<Cue, Arc<Vec<f32>>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static LAST: Lazy<Mutex<HashMap<Cue, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn sounds_on() -> bool {
    store().get(SOUNDS_KEY).as_deref() != Some("off")
}

pub fn set_sounds(on: bool) {
    store().set(SOUNDS_KEY, if on { "on" } else { "off" });
}

/// Do not disturb: no notifications, and no sounds for messages. Calls still ring.
pub fn do_not_disturb() -> bool {
    store().get_json(STATUS_KEY).and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(|m| m == "dnd")).unwrap_or(false)
}

fn clip(cue: Cue) -> Option<Arc<Vec<f32>>> {
    if let Some(had) = CLIPS.lock().get(&cue) {
        return Some(had.clone());
    }
    let mut samples = nook_media::board::decode_plain(cue.bytes())?;
    let gain = cue.loudness();
    samples.iter_mut().for_each(|s| *s *= gain);
    let clip = Arc::new(samples);
    CLIPS.lock().insert(cue, clip.clone());
    Some(clip)
}

/// Plays a cue, unless sounds are off or the same one just played. Off the drawing thread.
pub fn play(cue: Cue) {
    if !sounds_on() {
        return;
    }
    if matches!(cue, Cue::Message | Cue::Mention) && do_not_disturb() {
        return;
    }
    {
        let mut last = LAST.lock();
        let now = Instant::now();
        if last.get(&cue).is_some_and(|at| now.duration_since(*at) < MIN_GAP) {
            return;
        }
        last.insert(cue, now);
    }
    std::thread::spawn(move || {
        if let Some(clip) = clip(cue) {
            nook_media::board::play_here(&cue.id(), &clip);
        }
    });
}

/// Rings until the call is answered or ends: the ringtone is seven and a half seconds, and goes
/// again after eight.
pub struct Ringing {
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Ringing {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        nook_media::board::stop_here(&Cue::Ring.id());
    }
}

pub fn ring() -> Option<Ringing> {
    if !sounds_on() {
        return None;
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let Some(clip) = clip(Cue::Ring) else { return };
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
            nook_media::board::play_here(&Cue::Ring.id(), &clip);
            for _ in 0..80 {
                if flag.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    Some(Ringing { stop })
}

/// Where this device stands in voice, to hear what changed: each change has its sound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoiceSnap {
    pub channel: Option<(String, String)>,
    pub muted: bool,
    pub deafened: bool,
    /// The others in the same voice channel.
    pub others: Vec<String>,
    /// Who shares a screen in the same voice channel, this device too.
    pub sharing: Vec<String>,
}

pub fn voice_snap() -> VoiceSnap {
    let Some((room, channel)) = nook_media::voice::in_voice() else { return VoiceSnap::default() };
    let Some(voice) = nook_media::voice::voice_of(&room) else { return VoiceSnap::default() };
    let me = voice.self_id().to_string();
    let mut others: Vec<String> = nook_core::space::VoiceLink::members_of(&*voice, &channel).into_iter().filter(|id| *id != me).collect();
    others.sort();
    let mut sharing: Vec<String> = voice.screens.sharers().into_iter().filter(|(_, at)| *at == channel).map(|(id, _)| id).collect();
    if voice.screens.sharing() {
        sharing.push(me);
    }
    sharing.sort();
    VoiceSnap { channel: Some((room, channel)), muted: voice.muted(), deafened: voice.deafened(), others, sharing }
}

/// What to play for a change: coming in and going out, your own mute and deafen, somebody coming
/// into your channel (somebody going is quiet), and a share starting.
pub fn voice_cues(was: &VoiceSnap, now: &VoiceSnap) -> Vec<Cue> {
    let mut out = Vec::new();
    match (&was.channel, &now.channel) {
        (None, Some(_)) => out.push(Cue::Join),
        (Some(_), None) => out.push(Cue::Leave),
        (Some(a), Some(b)) if a != b => out.push(Cue::Join),
        (Some(_), Some(_)) => {
            if was.deafened != now.deafened {
                out.push(if now.deafened { Cue::Deafen } else { Cue::Undeafen });
            } else if was.muted != now.muted {
                out.push(if now.muted { Cue::Mute } else { Cue::Unmute });
            }
            if now.others.iter().any(|id| !was.others.contains(id)) {
                out.push(Cue::Join);
            }
            if now.sharing.iter().any(|id| !was.sharing.contains(id)) {
                out.push(Cue::Stream);
            }
        }
        (None, None) => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_changes_have_their_sounds() {
        let here = |muted: bool, others: &[&str]| VoiceSnap {
            channel: Some(("r".into(), "lounge".into())),
            muted,
            others: others.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        assert_eq!(voice_cues(&VoiceSnap::default(), &here(false, &[])), vec![Cue::Join]);
        assert_eq!(voice_cues(&here(false, &[]), &VoiceSnap::default()), vec![Cue::Leave]);
        assert_eq!(voice_cues(&here(false, &[]), &here(true, &[])), vec![Cue::Mute]);
        assert_eq!(voice_cues(&here(false, &[]), &here(false, &["a"])), vec![Cue::Join]);
        assert!(voice_cues(&here(false, &["a"]), &here(false, &[])).is_empty());
    }

    #[test]
    fn every_cue_decodes() {
        for cue in [Cue::Join, Cue::Leave, Cue::Message, Cue::Mention, Cue::Ring, Cue::Mute, Cue::Unmute, Cue::Deafen, Cue::Undeafen, Cue::Hangup, Cue::Stream] {
            let clip = clip(cue).unwrap_or_else(|| panic!("{cue:?} decodes"));
            assert!(clip.len() > 2400, "{cue:?} is {} samples", clip.len());
        }
    }
}
