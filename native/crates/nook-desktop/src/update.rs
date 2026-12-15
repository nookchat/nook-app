//! Keeps the app up to date from the GitHub releases, as the Electron app does. Each release
//! carries the app as one exe, Nook-Native-x64.exe, and SHA256SUMS.txt. A newer one is fetched,
//! checked against the sums, and put in place of the running exe: Windows lets a running exe be
//! renamed, so the old one steps aside as nook.exe.old and goes at the next start. The new one
//! runs from the next start, or at once from "Restart".
//!
//! On a Mac the release carries the whole app as Nook-Native-mac.zip, and the new Nook.app takes
//! the place of the old one the same way: the old steps aside as Nook.app.old.
//!
//! On Linux the app is one AppImage, Nook-Native-linux-x64.AppImage, swapped as the exe is. Run any
//! other way (out of a package, or built by hand) it leaves itself alone.

use std::path::{Path, PathBuf};
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/nookchat/nook-app/releases/latest";
/// The page a person goes to when the exe cannot be swapped here.
pub const RELEASES: &str = "https://github.com/nookchat/nook-app/releases/latest";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const ASSET: &str = "Nook-Native-x64.exe";
#[cfg(target_os = "linux")]
const ASSET: &str = "Nook-Native-linux-x64.AppImage";
#[cfg(target_os = "macos")]
const ASSET: &str = "Nook-Native-mac.zip";
const SUMS: &str = "SHA256SUMS.txt";
/// The first look is soon after start, then every few hours.
const FIRST_LOOK: Duration = Duration::from_secs(20);
const LOOK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// How long GitHub has to say what the latest release is.
const ANSWER: Duration = Duration::from_secs(20);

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
/// The version being downloaded.
static FETCHING: Lazy<Mutex<Option<String>>> = Lazy::new(|| Mutex::new(None));
/// One look at a time: two would both swap the exe.
static LOOKING: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

/// What a look for a newer version came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Newest,
    /// A newer version is in place, or out and not in place: `state()` says which.
    Newer,
    /// A newer version is out, and its file for this system is not there.
    NoFile(String),
    /// A build from source, or one that cannot swap itself.
    Source,
    Failed,
}

pub fn state() -> State {
    STATE.lock().clone()
}

/// The version being downloaded now, if one is.
pub fn fetching() -> Option<String> {
    FETCHING.lock().clone()
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Starts looking. A build from source (debug, or from the target folder) never swaps itself.
pub fn start() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(exe) = installed(&exe) else {
        log::info!("update: not in an app bundle or AppImage, so no updates");
        return;
    };
    remove_old(&exe);
    if from_source(&exe) {
        log::info!("update: a build from source, so no updates");
        return;
    }
    nook_core::rt::spawn(async move {
        tokio::time::sleep(FIRST_LOOK).await;
        loop {
            look_once(&exe).await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

fn from_source(exe: &Path) -> bool {
    cfg!(debug_assertions) || exe.components().any(|c| c.as_os_str() == "target")
}

/// Check for updates, from the About page. Waits for a look already under way.
pub async fn check() -> Found {
    let exe = std::env::current_exe().ok().and_then(|e| installed(&e));
    match exe.filter(|e| !from_source(e)) {
        Some(exe) => look_once(&exe).await,
        None => Found::Source,
    }
}

async fn look_once(exe: &Path) -> Found {
    let _one = LOOKING.lock().await;
    // The exe has been swapped already, or could not be: another go waits for the next start.
    if state() != State::Idle {
        return Found::Newer;
    }
    let found = look(exe).await;
    *FETCHING.lock() = None;
    found.unwrap_or_else(|err| {
        log::warn!("update: {err}");
        Found::Failed
    })
}

/// What an update replaces: the exe, on a Mac the Nook.app it runs in, on Linux the AppImage.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn installed(exe: &Path) -> Option<PathBuf> {
    Some(exe.to_path_buf())
}

#[cfg(target_os = "macos")]
fn installed(exe: &Path) -> Option<PathBuf> {
    // Nook.app/Contents/MacOS/nook
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension().is_some_and(|e| e == "app")).then(|| bundle.to_path_buf())
}

/// The running exe is inside the AppImage, which is mounted read only: the file itself is named
/// by what started it. Another AppImage's name, handed down to a Nook it started, does not count.
#[cfg(target_os = "linux")]
fn installed(exe: &Path) -> Option<PathBuf> {
    let mounted = PathBuf::from(std::env::var_os("APPDIR")?);
    let file = PathBuf::from(std::env::var_os("APPIMAGE")?);
    (exe.starts_with(&mounted) && file.is_file()).then_some(file)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Added to the whole name: an AppImage may be kept under any name, with a version in it.
#[cfg(target_os = "linux")]
fn old_path(file: &Path) -> PathBuf {
    beside(file, ".old")
}

#[cfg(target_os = "linux")]
fn beside(file: &Path, end: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(end);
    PathBuf::from(name)
}

#[cfg(target_os = "macos")]
fn old_path(bundle: &Path) -> PathBuf {
    bundle.with_extension("app.old")
}

fn remove_old(exe: &Path) {
    let old = old_path(exe);
    if old.is_dir() {
        let _ = std::fs::remove_dir_all(&old);
    } else {
        let _ = std::fs::remove_file(&old);
    }
}

/// `1.2.10` is newer than `1.2.9`. Anything after a dash is ignored.
fn newer(theirs: &str, ours: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split('-').next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(theirs) > parts(ours)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(concat!("nook-native/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(600)).build().map_err(|e| e.to_string())
}

async fn look(exe: &Path) -> Result<Found, String> {
    let http = client()?;
    let release: serde_json::Value = http.get(LATEST).timeout(ANSWER).header("accept", "application/vnd.github+json").send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let tag = release.get("tag_name").and_then(|v| v.as_str()).ok_or("the release has no tag")?;
    let version = tag.trim_start_matches('v').to_string();
    if !newer(&version, current()) {
        return Ok(Found::Newest);
    }
    let asset = |name: &str| -> Option<String> {
        release.get("assets")?.as_array()?.iter().find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name))?.get("browser_download_url")?.as_str().map(String::from)
    };
    // A release without the native app (or without its sums yet) is left alone: the next look sees.
    let (Some(exe_url), Some(sums_url)) = (asset(ASSET), asset(SUMS)) else {
        return Ok(Found::NoFile(version));
    };
    *FETCHING.lock() = Some(version.clone());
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
    Ok(Found::Newer)
}

/// The new Nook.app out of the zip beside the old, the old aside, the new in its place. `ditto`
/// unpacks it as the Finder does, keeping its signature. Undone if a step fails.
#[cfg(target_os = "macos")]
fn swap(bundle: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let other = |e: String| std::io::Error::other(e);
    let parent = bundle.parent().ok_or_else(|| other("the app is in no folder".into()))?;
    let work = parent.join(".nook-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let result = (|| {
        let zip = work.join("nook.zip");
        std::fs::write(&zip, bytes)?;
        let out = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&zip).arg(&work).output()?;
        if !out.status.success() {
            return Err(other(format!("ditto: {}", String::from_utf8_lossy(&out.stderr).trim())));
        }
        let fresh = work.join("Nook.app");
        if !fresh.join("Contents").is_dir() {
            return Err(other("the zip has no Nook.app".into()));
        }
        let old = old_path(bundle);
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(bundle, &old)?;
        if let Err(err) = std::fs::rename(&fresh, bundle) {
            let _ = std::fs::rename(&old, bundle);
            return Err(err);
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// The new exe beside the old, the old aside, the new in its place. Undone if a step fails.
#[cfg(not(target_os = "macos"))]
fn swap(exe: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(not(target_os = "linux"))]
    let fresh = exe.with_extension("exe.new");
    #[cfg(target_os = "linux")]
    let fresh = beside(exe, ".new");
    let old = old_path(exe);
    std::fs::write(&fresh, bytes)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))?;
    }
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
    let Some(exe) = std::env::current_exe().ok().and_then(|e| installed(&e)) else { return };
    start_from(exe, cx);
}

/// This app again, from the start, wherever it runs from.
pub fn start_again(cx: &mut gpui::App) {
    let Ok(exe) = std::env::current_exe() else { return cx.quit() };
    start_from(installed(&exe).unwrap_or(exe), cx);
}

fn start_from(exe: std::path::PathBuf, cx: &mut gpui::App) {
    nook_core::registry::stop_all();
    crate::tray::remove();
    // A Mac starts an app bundle through `open`; -n starts it though this one still runs.
    #[cfg(target_os = "macos")]
    let started = std::process::Command::new("/usr/bin/open").arg("-n").arg(&exe).spawn();
    #[cfg(not(target_os = "macos"))]
    let started = std::process::Command::new(&exe).spawn();
    if started.is_ok() {
        cx.quit();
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

    #[cfg(target_os = "linux")]
    #[test]
    fn an_appimage_is_swapped_under_its_own_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nook-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("My Nook 0.3.AppImage");
        std::fs::write(&file, b"old").unwrap();
        super::swap(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        let old = dir.join("My Nook 0.3.AppImage.old");
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        super::remove_old(&file);
        assert!(!old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
