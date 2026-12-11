//! Keeps the app up to date from the GitHub releases, as the Electron app does. Each release
//! carries the app as one exe, Nook-Native-x64.exe, and SHA256SUMS.txt. A newer one is fetched,
//! checked against the sums, and put in place of the running exe: Windows lets a running exe be
//! renamed, so the old one steps aside as nook.exe.old and goes at the next start. The new one
//! runs from the next start, or at once from "Restart".

use std::path::{Path, PathBuf};
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/nookchat/nook-app/releases/latest";
/// The page a person goes to when the exe cannot be swapped here.
pub const RELEASES: &str = "https://github.com/nookchat/nook-app/releases/latest";
const ASSET: &str = "Nook-Native-x64.exe";
const SUMS: &str = "SHA256SUMS.txt";
/// The first look is soon after start, then every few hours.
const FIRST_LOOK: Duration = Duration::from_secs(20);
const LOOK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Nothing newer, or not looked yet.
    Idle,
    /// A newer version is in place, and runs from the next start.
    Ready(String),
    /// A newer version is out, but the exe here could not be swapped: the release page has it.
    Manual(String),
}

static STATE: Lazy<Mutex<State>> = Lazy::new(|| Mutex::new(State::Idle));

pub fn state() -> State {
    STATE.lock().clone()
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Starts looking. A build from source (debug, or from the target folder) never swaps itself.
pub fn start() {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = std::fs::remove_file(old_path(&exe));
    if cfg!(debug_assertions) || exe.components().any(|c| c.as_os_str() == "target") {
        log::info!("update: a build from source, so no updates");
        return;
    }
    nook_core::rt::spawn(async move {
        tokio::time::sleep(FIRST_LOOK).await;
        loop {
            if matches!(state(), State::Idle) {
                if let Err(err) = look(&exe).await {
                    log::warn!("update: {err}");
                }
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// `1.2.10` is newer than `1.2.9`. Anything after a dash is ignored.
fn newer(theirs: &str, ours: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split('-').next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(theirs) > parts(ours)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(concat!("nook-native/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(600)).build().map_err(|e| e.to_string())
}

async fn look(exe: &Path) -> Result<(), String> {
    let http = client()?;
    let release: serde_json::Value = http.get(LATEST).header("accept", "application/vnd.github+json").send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let tag = release.get("tag_name").and_then(|v| v.as_str()).ok_or("the release has no tag")?;
    let version = tag.trim_start_matches('v').to_string();
    if !newer(&version, current()) {
        return Ok(());
    }
    let asset = |name: &str| -> Option<String> {
        release.get("assets")?.as_array()?.iter().find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name))?.get("browser_download_url")?.as_str().map(String::from)
    };
    // A release without the native app (or without its sums yet) is left alone: the next look sees.
    let (Some(exe_url), Some(sums_url)) = (asset(ASSET), asset(SUMS)) else {
        return Ok(());
    };
    let sums = http.get(&sums_url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    let want = sums
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == ASSET)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .ok_or("the sums do not name the app")?;
    log::info!("update: fetching {version}");
    let bytes = http.get(&exe_url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
    let got = hex::encode(Sha256::digest(&bytes));
    if got != want {
        return Err(format!("the download does not match its sum ({got})"));
    }
    match swap(exe, &bytes) {
        Ok(()) => {
            log::info!("update: {version} is in place");
            *STATE.lock() = State::Ready(version);
        }
        Err(err) => {
            log::warn!("update: could not put {version} in place: {err}");
            *STATE.lock() = State::Manual(version);
        }
    }
    Ok(())
}

/// The new exe beside the old, the old aside, the new in its place. Undone if a step fails.
fn swap(exe: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let fresh = exe.with_extension("exe.new");
    let old = old_path(exe);
    std::fs::write(&fresh, bytes)?;
    let _ = std::fs::remove_file(&old);
    if let Err(err) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&fresh);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&fresh, exe) {
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&fresh);
        return Err(err);
    }
    Ok(())
}

/// Starts the new version and closes this one.
pub fn restart(cx: &mut gpui::App) {
    if let Ok(exe) = std::env::current_exe() {
        nook_core::registry::stop_all();
        crate::tray::remove();
        if std::process::Command::new(&exe).spawn().is_ok() {
            cx.quit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("v0.3.27", "0.3.26"));
        assert!(newer("0.3.10", "0.3.9"));
        assert!(newer("1.0.0", "0.9.99"));
        assert!(!newer("0.3.26", "0.3.26"));
        assert!(!newer("0.3.25", "0.3.26"));
    }
}
