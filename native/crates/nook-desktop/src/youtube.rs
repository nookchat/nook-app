//! Gets the sound of a YouTube video, for the soundboard, as the Electron app does. yt-dlp does
//! the work: Nook fetches it the first time from yt-dlp's own releases on GitHub, keeps it with
//! its settings, and lets it update itself once a week, since YouTube changes often. Only the audio
//! comes down, as YouTube serves it, so ffmpeg is not needed: the maker cuts out the part.
//!
//! YouTube needs a JavaScript runtime for yt-dlp to read its pages. Node, when this computer has
//! it; otherwise QuickJS, which is small, fetched the same way from its own releases.

use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::Mutex;
use url::Url;

/// As the maker opens them: a longer or bigger sound is not fetched.
const LONGEST_S: u32 = 600;
const MOST_MB: u32 = 40;
const UPDATE_EVERY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const HOSTS: &[&str] = &["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be"];
const YT_DLP: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";
const QUICKJS: &str = "https://github.com/quickjs-ng/quickjs/releases/latest/download/";

/// One fetch of a tool at a time.
static GETTING: Mutex<()> = Mutex::new(());

/// The link as a URL when it points at YouTube.
pub fn link(text: &str) -> Option<Url> {
    let url = Url::parse(text.trim()).ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(|h| HOSTS.contains(&h))).then_some(url)
}

/// Seconds from a t= or start= of a YouTube link: "90", "90s" or "1m30s".
pub fn start(url: &Url) -> f32 {
    let raw = url.query_pairs().find(|(k, _)| k == "t").or_else(|| url.query_pairs().find(|(k, _)| k == "start")).map(|(_, v)| v.to_string()).unwrap_or_default();
    if raw.is_empty() {
        return 0.0;
    }
    if let Ok(n) = raw.trim_end_matches('s').parse::<u32>() {
        return n as f32;
    }
    let mut total = 0u32;
    let mut number = String::new();
    for c in raw.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let n: u32 = number.parse().unwrap_or(0);
        number.clear();
        total += match c {
            'h' => n * 3600,
            'm' => n * 60,
            's' => n,
            _ => return 0.0,
        };
    }
    total as f32
}

fn tools_dir() -> PathBuf {
    nook_core::store::store().dir().join("tools")
}

fn yt_dlp_asset() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("yt-dlp_macos")
    } else if cfg!(windows) {
        Some("yt-dlp.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("yt-dlp_linux")
    } else {
        None
    }
}

fn quickjs_asset() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("qjs-darwin-arm64")
    } else if cfg!(target_os = "macos") {
        Some("qjs-darwin-x86_64")
    } else if cfg!(windows) {
        Some("qjs-windows-x86_64.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("qjs-linux-x86_64")
    } else {
        None
    }
}

/// A tool from a release, fetched when it is not here yet.
fn tool(base: &str, asset: &str, file: &str) -> Result<PathBuf, String> {
    let dir = tools_dir();
    let path = dir.join(file);
    if path.exists() {
        return Ok(path);
    }
    let _one = GETTING.lock();
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let url = format!("{base}{asset}");
    let bytes = nook_core::rt::wait(async move {
        let client = reqwest::Client::builder().user_agent(concat!("nook-native/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
        let res = client.get(&url).send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("Nook could not get {file} from GitHub ({}).", res.status().as_u16()));
        }
        res.bytes().await.map_err(|e| e.to_string())
    })?;
    let part = path.with_extension("part");
    std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

fn command(file: &Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// yt-dlp updates itself, at most once a week. A failed update keeps the one there is.
fn freshen(file: &Path) {
    let age = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_none_or(|a| a < UPDATE_EVERY) {
        return;
    }
    let _ = command(file).arg("--update").output();
    if let Ok(f) = std::fs::File::options().write(true).open(file) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Node, if this computer has it on its path.
fn node() -> Option<PathBuf> {
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // An app started from the Finder has a short path: where Homebrew puts it.
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// What yt-dlp said went wrong, in words for the person.
fn reason(err: &str) -> String {
    let text: String = err.lines().filter(|l| l.starts_with("ERROR:")).collect::<Vec<_>>().join(" ").to_lowercase();
    if text.contains("not a bot") || text.contains("sign in to confirm") {
        return "YouTube wants to check that this is not a bot. Try again later, or from another network.".into();
    }
    if text.contains("private video") || text.contains("members-only") || text.contains("age") {
        return "That video is private, for members only, or age restricted.".into();
    }
    if text.contains("unavailable") || text.contains("does not exist") || text.contains("not available") {
        return "That video is not there, or not available here.".into();
    }
    if text.contains("max-filesize") || text.contains("larger than max") {
        return format!("That sound is bigger than {MOST_MB} MB.");
    }
    "Nook could not get the sound of that video.".into()
}

/// The sound of one YouTube video: its title and the file's bytes. Blocks: call it off the
/// drawing thread.
pub fn audio(url: &Url) -> Result<(String, Vec<u8>), String> {
    let asset = yt_dlp_asset().ok_or("Nook cannot get YouTube sounds on this computer.")?;
    let yt = tool(YT_DLP, asset, if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" })?;
    freshen(&yt);
    let runtime = match node() {
        Some(node) => format!("node:{}", node.display()),
        None => {
            let asset = quickjs_asset().ok_or("Nook cannot get YouTube sounds on this computer.")?;
            let qjs = tool(QUICKJS, asset, if cfg!(windows) { "qjs.exe" } else { "qjs" })?;
            format!("quickjs:{}", qjs.display())
        }
    };
    let work = std::env::temp_dir().join(format!("nook-yt-{}", nook_core::bytes::random_hex(6)));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let result = (|| {
        let out = command(&yt)
            .args(["--ignore-config", "--no-playlist", "--no-warnings", "--no-part", "--no-mtime"])
            // AAC first: Nook plays it, and Opus in WebM it does not.
            .args(["--format", "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio"])
            .args(["--match-filter", &format!("duration <= {LONGEST_S}")])
            .args(["--max-filesize", &format!("{MOST_MB}M")])
            .arg("--output")
            .arg(work.join("sound.%(ext)s"))
            .args(["--print", "before_dl:%(duration)s %(title)s", "--print", "after_move:filepath", "--no-simulate"])
            .args(["--js-runtimes", &runtime])
            .arg("--")
            .arg(url.as_str())
            .output()
            .map_err(|e| format!("yt-dlp did not start: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let work_text = work.display().to_string();
        let Some(file) = lines.iter().find(|l| l.starts_with(&work_text)) else {
            // The filter skips a long video without an error.
            if out.status.success() {
                return Err(format!("That video is longer than {} minutes.", LONGEST_S / 60));
            }
            log::warn!("youtube: {}", String::from_utf8_lossy(&out.stderr).trim());
            return Err(reason(&String::from_utf8_lossy(&out.stderr)));
        };
        let first = lines.iter().find(|l| !l.starts_with(&work_text)).copied().unwrap_or("");
        let title = first.split_once(' ').map(|(_, t)| t.trim()).filter(|t| !t.is_empty()).unwrap_or("Sound").to_string();
        let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
        Ok((title, bytes))
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_links_are_taken() {
        assert!(link("https://www.youtube.com/watch?v=jNQXAC9IVRw").is_some());
        assert!(link("https://youtu.be/jNQXAC9IVRw?t=5").is_some());
        assert!(link("http://www.youtube.com/watch?v=x").is_none());
        assert!(link("https://evil.example/watch?v=x").is_none());
        assert!(link("not a link").is_none());
    }

    #[test]
    fn a_link_says_where_to_start() {
        let at = |s: &str| start(&link(s).unwrap());
        assert_eq!(at("https://youtu.be/x?t=90"), 90.0);
        assert_eq!(at("https://youtu.be/x?t=90s"), 90.0);
        assert_eq!(at("https://youtu.be/x?t=1m30s"), 90.0);
        assert_eq!(at("https://www.youtube.com/watch?v=x&start=12"), 12.0);
        assert_eq!(at("https://www.youtube.com/watch?v=x"), 0.0);
        assert_eq!(at("https://www.youtube.com/watch?v=x&t=bad"), 0.0);
    }

    #[test]
    fn what_went_wrong_is_said_plainly() {
        assert!(reason("ERROR: [youtube] x: Sign in to confirm you're not a bot").contains("not a bot"));
        assert!(reason("ERROR: [youtube] x: Private video").contains("private"));
        assert!(reason("something else").contains("could not get"));
    }

    /// Gets a real sound. `cargo test -p nook-desktop youtube_for_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn youtube_for_real() {
        let url = link("https://www.youtube.com/watch?v=jNQXAC9IVRw").unwrap();
        let (title, bytes) = audio(&url).unwrap();
        eprintln!("{title}: {} bytes", bytes.len());
        let samples = nook_media::board::decode_plain(&bytes).unwrap();
        eprintln!("{} s", samples.len() as f32 / nook_media::audio::RATE as f32);
    }
}
