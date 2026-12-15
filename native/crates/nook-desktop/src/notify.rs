//! New messages: a sound, and a Windows notification while Nook is not in front, as the web app
//! does. The same settings as the other apps: on or off, mentions or everything, with the words
//! or without, quiet in Do not disturb and for muted spaces and channels.

use std::sync::Arc;

use nook_core::space::Space;
use nook_core::store::store;
use nook_core::words::{known_names, mentions_me};

use crate::cues::{self, Cue};

/// The id Windows knows the app by, so it shows Nook's name and icon on what it sends.
pub const APP_ID: &str = "Nook.Native";
/// Older than this is catching up, not news.
const NEWS_MS: f64 = 45_000.0;

const KEY: &str = "nook.notify.v1";
const WHAT_KEY: &str = "nook.notify.what.v1";
const TEXT_KEY: &str = "nook.notify.text.v1";
/// Set once this device has asked whether to turn notifications on.
const OFFERED_KEY: &str = "nook.notify.offered.v1";
const MUTED_KEY: &str = "nook.muted.v1";

/// Where a notification leads when it is clicked: a space, and a channel or "@" and a person.
#[derive(Clone, Debug)]
pub struct Target {
    pub room: String,
    pub channel: String,
}

static CLICKED: once_cell::sync::Lazy<(async_channel::Sender<Target>, async_channel::Receiver<Target>)> = once_cell::sync::Lazy::new(async_channel::unbounded);

/// Notifications clicked, for the window to open what they were about.
pub fn clicks() -> async_channel::Receiver<Target> {
    CLICKED.1.clone()
}

// ---- Settings ----

pub fn enabled() -> bool {
    store().get(KEY).as_deref() == Some("on")
}

pub fn set_enabled(on: bool) {
    let s = store();
    s.set(KEY, if on { "on" } else { "off" });
    s.set(OFFERED_KEY, &chrono::Utc::now().timestamp_millis().to_string());
}

/// Whether to ask: never answered on this device, and not on already.
pub fn should_offer() -> bool {
    store().get(OFFERED_KEY).is_none() && !enabled()
}

pub fn every_message() -> bool {
    store().get(WHAT_KEY).as_deref() == Some("all")
}

pub fn set_every_message(all: bool) {
    store().set(WHAT_KEY, if all { "all" } else { "mentions" });
}

pub fn show_words() -> bool {
    store().get(TEXT_KEY).as_deref() != Some("off")
}

pub fn set_show_words(on: bool) {
    store().set(TEXT_KEY, if on { "on" } else { "off" });
}

/// Muted spaces and channels, shared with the other apps through synced settings.
pub fn channel_muted(room: &str, channel: &str) -> bool {
    let Some(muted) = store().get_json(MUTED_KEY) else { return false };
    let in_list = |v: Option<&serde_json::Value>, want: &str| v.and_then(|l| l.as_array()).is_some_and(|l| l.iter().any(|x| x.as_str() == Some(want)));
    in_list(muted.get("spaces"), room) || in_list(muted.get("channels").and_then(|c| c.get(room)), channel)
}

// ---- Windows ----

/// Tells Windows who this app is: its id for the process, and a name and icon for that id, so
/// its notifications show as Nook's whether it was installed or runs from anywhere.
pub fn register() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(wide(APP_ID).as_ptr());
        let icon = store().dir().join("nook-icon.png");
        if !icon.exists() {
            let _ = std::fs::write(&icon, include_bytes!("../../../../public/icons/app-icon-rounded-192.png"));
        }
        let key = wide(&format!("Software\\Classes\\AppUserModelId\\{APP_ID}"));
        for (name, value) in [("DisplayName", "Nook".to_string()), ("IconUri", icon.display().to_string())] {
            let data = wide(&value);
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), wide(name).as_ptr(), REG_SZ, data.as_ptr() as *const _, (data.len() * 2) as u32);
        }
    }
}

/// Windows itself has notifications off, for Nook or for every app.
pub fn blocked_by_windows() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let read = |key: &str, name: &str| -> Option<u32> {
            let mut value: u32 = 0;
            let mut size: u32 = 4;
            let got = RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut value as *mut u32 as *mut _, &mut size);
            (got == 0).then_some(value)
        };
        if read("Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications", "ToastEnabled") == Some(0) {
            return true;
        }
        if read(&format!("Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings\\{APP_ID}"), "Enabled") == Some(0) {
            return true;
        }
    }
    false
}

/// Opens the system's notification settings.
pub fn open_windows_settings() {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg("ms-settings:notifications").spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension").spawn();
}

/// Words put safely in an AppleScript string.
#[cfg(any(target_os = "macos", test))]
fn applescript_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---- What came in ----

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// New events in a space. `shown` is whether this space is on screen, `looking` the channel (or
/// "@" and a person) in front of you while the window is in front.
pub fn consider(space: &Arc<Space>, ids: &[String], shown: bool, looking: Option<&str>) {
    let now = now_ms();
    let room = space.room.id.clone();
    let mut cue: Option<Cue> = None;
    let mut notes: Vec<(String, String, Target)> = Vec::new();
    {
        let chat = space.chat.lock();
        let me = chat.me.clone();
        let names = chat.log.names();
        let known = known_names(&names);
        let space_name = chat.log.space_name();
        let messages = chat.log.messages();
        for id in ids {
            if let Some(m) = messages.iter().find(|m| &m.id == id) {
                if m.author == me || m.retracted || now - m.at > NEWS_MS {
                    continue;
                }
                // A channel you may not see, or one they may not write in, says nothing, and so does a muted one.
                if !chat.log.may_enter(&me, &m.channel, false) || !chat.log.may_enter(&m.author, &m.channel, false) || channel_muted(&room, &m.channel) {
                    continue;
                }
                let mention = mentions_me(&m.text, &known, &me);
                if mention {
                    cue = Some(Cue::Mention);
                } else if shown && cue.is_none() {
                    cue = Some(Cue::Message);
                }
                // While you look at Nook there is no notification, as Discord does.
                if looking.is_some() || !(mention || every_message()) {
                    continue;
                }
                let who = names.get(&m.author).cloned().unwrap_or_else(|| m.name.clone());
                let words = if !show_words() {
                    if mention { "Mentioned you".to_string() } else { "Sent a message".to_string() }
                } else if m.text.is_empty() {
                    files_words(m.files.len())
                } else {
                    crate::format::preview(&m.text, &known, None).text
                };
                notes.push((format!("{who} in #{} · {space_name}", m.channel), words, Target { room: room.clone(), channel: m.channel.clone() }));
                continue;
            }
            // A direct message: opened only for the two in it.
            let Some(event) = chat.log.all().iter().find(|e| &e.id == id && e.kind == "dm").cloned() else { continue };
            if event.author == me || event.text("to") != me || now - event.at > NEWS_MS {
                continue;
            }
            let here = format!("@{}", event.author);
            if looking == Some(here.as_str()) {
                continue;
            }
            cue = Some(Cue::Mention);
            if looking.is_some() {
                continue;
            }
            if let Some(m) = chat.direct_with(&event.author).into_iter().find(|m| &m.id == id) {
                let who = names.get(&m.author).cloned().unwrap_or_else(|| "Someone".into());
                let words = if !show_words() {
                    "Sent you a message".to_string()
                } else if m.text.is_empty() {
                    files_words(m.files.len())
                } else {
                    crate::format::preview(&m.text, &known, None).text
                };
                notes.push((who, words, Target { room: room.clone(), channel: here }));
            }
        }
    }
    if let Some(cue) = cue {
        cues::play(cue);
    }
    if !enabled() || cues::do_not_disturb() {
        return;
    }
    for (title, words, target) in notes {
        show(title, words, Some(target));
    }
}

fn files_words(n: usize) -> String {
    if n == 1 {
        "Sent a file".into()
    } else {
        format!("Sent {n} files")
    }
}

/// A notification now. Clicking it opens `target`.
pub fn show(title: String, words: String, target: Option<Target>) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use tauri_winrt_notification::Toast;
        let words: String = words.chars().take(240).collect();
        let toast = Toast::new(APP_ID).title(&title).text1(&words).on_activated(move |_| {
            if let Some(target) = target.clone() {
                let _ = CLICKED.0.try_send(target);
            }
            Ok(())
        });
        if let Err(err) = toast.show() {
            log::warn!("notify: {err}");
        }
    });
    // A Mac shows it through AppleScript: no click back to Nook, but the words get there.
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let _ = target;
        let words: String = words.chars().take(240).collect();
        let script = format!("display notification {} with title {}", applescript_string(&words), applescript_string(&title));
        if let Err(err) = std::process::Command::new("osascript").arg("-e").arg(script).output() {
            log::warn!("notify: {err}");
        }
    });
    // Linux desktops come with notify-send: no click back to Nook here either.
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || {
        let _ = target;
        let words: String = words.chars().take(240).collect();
        // After the two dashes nothing reads as an option. Some desktops read the words as
        // markup, so what would start a tag or an entity is written out.
        let words = words.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        if let Err(err) = std::process::Command::new("notify-send").args(["-a", "Nook", "-i", "app.nook.native", "--", &title, &words]).output() {
            log::warn!("notify: {err}");
        }
    });
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let _ = (title, words, target);
}

#[cfg(test)]
mod tests {
    use super::applescript_string;

    #[test]
    fn words_cannot_break_out_of_the_applescript_string() {
        assert_eq!(applescript_string(r#"say "hi" \ bye"#), r#""say \"hi\" \\ bye""#);
        assert_eq!(applescript_string("two\nlines\u{7}"), "\"two lines\"");
    }
}
