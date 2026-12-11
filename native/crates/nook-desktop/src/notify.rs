//! Windows notifications for what is meant for you: a direct message, or a message that mentions
//! you (or @everyone), while the window is not in front or shows another channel.

use std::sync::Arc;

use nook_core::space::Space;
use nook_core::words::{known_names, mentions_me};

/// The id the installer's Start menu shortcut carries, so Windows shows Nook's name and icon.
pub const APP_ID: &str = "Nook.Native";
/// Older than this is catching up, not news.
const FRESH_MS: f64 = 60_000.0;

/// Tells Windows which app this is. Called once, before any window.
pub fn claim_app_id() {
    #[cfg(windows)]
    unsafe {
        let wide: Vec<u16> = APP_ID.encode_utf16().chain(std::iter::once(0)).collect();
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// New events in a space: each that is for you becomes a notification. `seeing` is the channel
/// in front of you, when the window is.
pub fn consider(space: &Arc<Space>, ids: &[String], seeing: Option<&str>) {
    let now = now_ms();
    let mut said: Vec<(String, String)> = Vec::new();
    {
        let chat = space.chat.lock();
        let me = chat.me.clone();
        let names = chat.log.names();
        let known = known_names(&names);
        let space_name = chat.log.space_name();
        let messages = chat.log.messages();
        for id in ids {
            if let Some(m) = messages.iter().find(|m| &m.id == id) {
                if m.author == me || m.retracted || now - m.at > FRESH_MS || seeing == Some(m.channel.as_str()) {
                    continue;
                }
                if mentions_me(&m.text, &known, &me) {
                    let who = names.get(&m.author).cloned().unwrap_or_else(|| m.name.clone());
                    said.push((format!("{who} in #{} · {space_name}", m.channel), crate::format::preview(&m.text, &known).text));
                }
                continue;
            }
            // A direct message: opened only for the two in it.
            let Some(event) = chat.log.all().iter().find(|e| &e.id == id && e.kind == "dm").cloned() else { continue };
            if event.author == me || event.text("to") != me || now - event.at > FRESH_MS || seeing == Some(format!("@{}", event.author).as_str()) {
                continue;
            }
            if let Some(m) = chat.direct_with(&event.author).into_iter().find(|m| &m.id == id) {
                let who = names.get(&m.author).cloned().unwrap_or_else(|| "Someone".into());
                let words = if m.text.is_empty() { format!("Sent {} file{}", m.files.len(), if m.files.len() == 1 { "" } else { "s" }) } else { crate::format::preview(&m.text, &known).text };
                said.push((who, words));
            }
        }
    }
    for (title, words) in said {
        show(title, words);
    }
}

fn show(title: String, words: String) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use tauri_winrt_notification::Toast;
        // A build from source has no shortcut to carry the app's id: Windows would drop it.
        let installed = std::env::current_exe().map(|p| !p.components().any(|c| c.as_os_str() == "target")).unwrap_or(false);
        let id = if installed { APP_ID } else { Toast::POWERSHELL_APP_ID };
        let words: String = words.chars().take(240).collect();
        if let Err(err) = Toast::new(id).title(&title).text1(&words).show() {
            log::warn!("notify: {err}");
        }
    });
    #[cfg(not(windows))]
    let _ = (title, words);
}
