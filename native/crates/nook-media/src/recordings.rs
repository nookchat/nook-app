//! The game recordings on this computer, found as the Electron app finds them: Steam's clips and
//! background recordings, NVIDIA's folder, the system's Videos folder, and folders you add. A
//! Steam recording is a folder of three-second pieces, video and sound apart; a plain one is a
//! video file.

use std::path::{Path, PathBuf};

/// A folder of plain videos is read this deep, and to this many files.
const MAX_DEPTH: usize = 3;
const MAX_FILES: usize = 2000;
const VIDEO_EXTS: [&str; 5] = ["mp4", "m4v", "mov", "mkv", "webm"];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A Steam recording: its folder of pieces, and how long each piece is.
    Steam { dir: PathBuf, piece: f64 },
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub kind: Kind,
    pub title: String,
    /// Steam, NVIDIA, OBS, Videos, or the folder's name.
    pub source: String,
    /// When it was made, in ms since 1970.
    pub at: i64,
    /// Seconds, when it is known without opening it.
    pub duration: Option<f64>,
    pub size: u64,
    /// A picture of it, for a Steam clip.
    pub thumb: Option<PathBuf>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Recording {
    /// The file to show it from: a plain video, or a Steam recording's own folder.
    pub fn place(&self) -> &Path {
        match &self.kind {
            Kind::Steam { dir, .. } => dir,
            Kind::File(p) => p,
        }
    }
}

fn read_text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn dirs_in(p: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(p).map(|r| r.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    out.sort();
    out
}

/// A value from the registry, as `reg query` prints it.
#[cfg(windows)]
fn reg_value(key: &str, name: &str) -> Option<(String, String)> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg").args(["query", key, "/v", name]).creation_flags(0x0800_0000).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = text.lines().find(|l| l.trim_start().starts_with(name))?;
    let mut parts = line.split_whitespace();
    parts.next()?;
    let kind = parts.next()?.to_string();
    let rest = line.splitn(2, &kind).nth(1)?.trim().to_string();
    Some((kind, rest))
}

#[cfg(not(windows))]
fn reg_value(_: &str, _: &str) -> Option<(String, String)> {
    None
}

fn vdf_path(text: &str) -> String {
    text.replace("\\\\", "\\")
}

fn steam_roots() -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some((_, p)) = reg_value("HKCU\\Software\\Valve\\Steam", "SteamPath") {
        list.push(PathBuf::from(p.replace('/', "\\")));
    }
    list.push(PathBuf::from("C:\\Program Files (x86)\\Steam"));
    let mut out: Vec<PathBuf> = Vec::new();
    for p in list {
        if p.is_dir() && !out.iter().any(|o| o.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
            out.push(p);
        }
    }
    out
}

/// Each Steam account keeps its recordings in its own folder, or where its settings say.
fn steam_folders(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        for user in dirs_in(&root.join("userdata")).into_iter().filter(|n| n.chars().all(|c| c.is_ascii_digit())) {
            let base = root.join("userdata").join(&user);
            let own = base.join("gamerecordings");
            if own.is_dir() {
                out.push(own);
            }
            let config = read_text(&base.join("config").join("localconfig.vdf"));
            if let Some(at) = config.find("\"BackgroundRecordPath\"") {
                let rest = &config[at + 22..];
                let mut quoted = rest.split('"').skip(1);
                if let Some(p) = quoted.next().filter(|p| !p.is_empty()) {
                    out.push(PathBuf::from(vdf_path(p)));
                }
            }
        }
    }
    out
}

/// The names of the Steam games, by app id, from every library's app manifests.
fn game_names(roots: &[PathBuf]) -> std::collections::HashMap<u64, String> {
    let mut libraries: Vec<PathBuf> = roots.to_vec();
    for root in roots {
        let vdf = read_text(&root.join("steamapps").join("libraryfolders.vdf"));
        for line in vdf.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("\"path\"") {
                if let Some(p) = rest.split('"').nth(1) {
                    libraries.push(PathBuf::from(vdf_path(p)));
                }
            }
        }
    }
    let mut found = std::collections::HashMap::new();
    for library in libraries {
        let apps = library.join("steamapps");
        let Ok(list) = std::fs::read_dir(&apps) else { continue };
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix("appmanifest_").and_then(|n| n.strip_suffix(".acf")).and_then(|n| n.parse::<u64>().ok()) else { continue };
            let text = read_text(&e.path());
            if let Some(line) = text.lines().find(|l| l.trim_start().starts_with("\"name\"")) {
                if let Some(game) = line.split('"').nth(3) {
                    found.insert(id, game.to_string());
                }
            }
        }
    }
    found
}

/// NVIDIA keeps its folder in the registry, as the bytes of a UTF-16 path.
fn nvidia_folder() -> Option<PathBuf> {
    let (_, hex) = reg_value("HKCU\\Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS", "DefaultPathW")?;
    let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect();
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    let p = String::from_utf16_lossy(&wide);
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// A folder to look in, and what to call what is found there.
#[derive(Clone, Debug)]
pub struct Folder {
    pub path: PathBuf,
    pub label: String,
    pub steam: bool,
}

/// The folders found without help, and those added.
pub fn folders(added: &[PathBuf]) -> Vec<Folder> {
    let roots = steam_roots();
    let mut out: Vec<Folder> = steam_folders(&roots).into_iter().map(|p| Folder { path: p, label: "Steam".into(), steam: true }).collect();
    if let Some(p) = nvidia_folder() {
        out.push(Folder { path: p, label: "NVIDIA".into(), steam: false });
    }
    if let Some(p) = dirs::video_dir() {
        out.push(Folder { path: p, label: "Videos".into(), steam: false });
    }
    for p in added {
        let label = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into());
        out.push(Folder { path: p.clone(), label, steam: looks_steam(p) });
    }
    let mut seen: Vec<String> = Vec::new();
    out.retain(|f| {
        let key = f.path.to_string_lossy().to_lowercase();
        let fresh = f.path.is_dir() && !seen.contains(&key);
        seen.push(key);
        fresh
    });
    out
}

fn looks_steam(p: &Path) -> bool {
    dirs_in(p).iter().any(|n| n == "clips" || n == "video" || n.starts_with("clip_") || n.starts_with("bg_"))
}

/// clip_730_20260929_201500: the game's app id, and the local time Steam started it.
fn steam_name(name: &str) -> (Option<u64>, i64) {
    let mut parts = name.splitn(4, '_');
    let _ = parts.next();
    let app = parts.next().and_then(|a| a.parse::<u64>().ok()).filter(|a| *a > 0);
    let (Some(date), Some(time)) = (parts.next(), parts.next()) else { return (app, 0) };
    let time: String = time.chars().take(6).collect();
    let at = chrono::NaiveDateTime::parse_from_str(&format!("{date}{time}"), "%Y%m%d%H%M%S")
        .ok()
        .and_then(|d| d.and_local_timezone(chrono::Local).single())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0);
    (app, at)
}

/// PT1M0.5S in seconds.
fn iso_seconds(text: &str) -> Option<f64> {
    let t = text.strip_prefix("PT")?;
    let mut total = 0.0;
    let mut num = String::new();
    for c in t.chars() {
        match c {
            '0'..='9' | '.' => num.push(c),
            'H' | 'M' | 'S' => {
                let v: f64 = num.parse().ok()?;
                total += v * match c {
                    'H' => 3600.0,
                    'M' => 60.0,
                    _ => 1.0,
                };
                num.clear();
            }
            _ => return None,
        }
    }
    (total > 0.0).then_some(total)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[at..].split('"').next()
}

struct Session {
    size: u64,
    newest: i64,
    duration: Option<f64>,
    piece: f64,
    width: Option<u32>,
    height: Option<u32>,
}

/// A folder with one Steam recording in it, as its session.mpd and its pieces say.
fn read_session(dir: &Path) -> Option<Session> {
    let list: Vec<std::fs::DirEntry> = std::fs::read_dir(dir).ok()?.flatten().collect();
    if !list.iter().any(|e| e.file_name().to_string_lossy() == "init-stream0.m4s") {
        return None;
    }
    let mut size = 0;
    let mut newest = 0i64;
    let mut pieces = 0;
    for e in &list {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".m4s") {
            continue;
        }
        if let Ok(m) = e.metadata() {
            size += m.len();
            if name.starts_with("chunk-") {
                let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                newest = newest.max(t);
            }
        }
        if name.starts_with("chunk-stream0-") {
            pieces += 1;
        }
    }
    let mpd = read_text(&dir.join("session.mpd"));
    let mut piece = 3.0;
    if let Some(at) = mpd.find("<SegmentTemplate") {
        let tag = &mpd[at..mpd[at..].find('>').map(|e| at + e).unwrap_or(mpd.len())];
        let step: f64 = attr(tag, "duration").and_then(|d| d.parse().ok()).unwrap_or(0.0);
        let scale: f64 = attr(tag, "timescale").and_then(|d| d.parse().ok()).unwrap_or(1.0);
        if step > 0.0 && scale > 0.0 {
            piece = step / scale;
        }
    }
    let duration = mpd.find("mediaPresentationDuration=\"").and_then(|at| iso_seconds(mpd[at + 27..].split('"').next().unwrap_or(""))).or((pieces > 0).then(|| pieces as f64 * piece));
    let video_tag = mpd.find("<Representation").map(|at| &mpd[at..mpd[at..].find('>').map(|e| at + e).unwrap_or(mpd.len())]);
    let width = video_tag.and_then(|t| attr(t, "width")).and_then(|w| w.parse().ok());
    let height = video_tag.and_then(|t| attr(t, "height")).and_then(|w| w.parse().ok());
    Some(Session { size, newest, duration, piece, width, height })
}

fn scan_steam(folder: &Path, names: &std::collections::HashMap<u64, String>, out: &mut Vec<Recording>) {
    let mut places = vec![folder.to_path_buf(), folder.join("clips"), folder.join("video")];
    places.dedup();
    for place in places {
        for name in dirs_in(&place) {
            let dir = place.join(&name);
            let (sessions, thumb) = if name.starts_with("clip_") {
                let thumb = Some(dir.join("thumbnail.jpg")).filter(|t| t.is_file());
                (dirs_in(&dir.join("video")).into_iter().map(|s| dir.join("video").join(s)).collect::<Vec<_>>(), thumb)
            } else if name.starts_with("bg_") {
                (vec![dir.clone()], None)
            } else {
                continue;
            };
            let (app, at) = steam_name(&name);
            let base = app.and_then(|a| names.get(&a).cloned()).unwrap_or_else(|| app.map(|a| format!("Steam game {a}")).unwrap_or_else(|| "Steam recording".into()));
            let many = sessions.len() > 1;
            for (i, session) in sessions.into_iter().enumerate() {
                let Some(info) = read_session(&session) else { continue };
                let title = if many { format!("{base} (part {})", i + 1) } else if name.starts_with("bg_") { format!("{base}, background") } else { base.clone() };
                out.push(Recording {
                    kind: Kind::Steam { dir: session, piece: info.piece },
                    title,
                    source: "Steam".into(),
                    at: if at > 0 { at } else { info.newest },
                    duration: info.duration,
                    size: info.size,
                    thumb: thumb.clone(),
                    width: info.width,
                    height: info.height,
                });
            }
        }
    }
}

fn scan_files(folder: &Folder, out: &mut Vec<Recording>) {
    fn walk(dir: &Path, depth: usize, folder: &Folder, found: &mut usize, out: &mut Vec<Recording>) {
        let Ok(list) = std::fs::read_dir(dir) else { return };
        let mut list: Vec<std::fs::DirEntry> = list.flatten().collect();
        list.sort_by_key(|e| e.file_name());
        for e in list {
            if *found >= MAX_FILES {
                return;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = e.file_type() else { continue };
            let path = e.path();
            if kind.is_dir() {
                if depth >= MAX_DEPTH || name.starts_with("clip_") || name.starts_with("bg_") || name == "gamerecordings" || name == "node_modules" || looks_steam(&path) {
                    continue;
                }
                walk(&path, depth + 1, folder, found, out);
            } else if kind.is_file() {
                let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if !VIDEO_EXTS.contains(&ext.as_str()) {
                    continue;
                }
                let Ok(meta) = e.metadata() else { continue };
                *found += 1;
                let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name.clone());
                let source = if name.contains(".DVR.") || (folder.label == "NVIDIA") { "NVIDIA".to_string() } else { folder.label.clone() };
                let at = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                out.push(Recording { kind: Kind::File(path), title, source, at, duration: None, size: meta.len(), thumb: None, width: None, height: None });
            }
        }
    }
    let mut found = 0;
    walk(&folder.path, 0, folder, &mut found, out);
}

/// Every recording in every folder, newest first.
pub fn list(added: &[PathBuf]) -> Vec<Recording> {
    let names = game_names(&steam_roots());
    let mut out = Vec::new();
    for folder in folders(added) {
        if folder.steam {
            scan_steam(&folder.path, &names, &mut out);
        } else {
            scan_files(&folder, &mut out);
        }
    }
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out.dedup_by(|a, b| a.kind == b.kind);
    out
}

/// The pieces of a Steam recording from `start` to `end` seconds, joined into one fragmented MP4
/// for each stream, in a folder of their own: (video, sound, seconds into the joined files the
/// part starts). Stream 0 is the picture and 1 the sound.
pub fn join_steam(dir: &Path, piece: f64, start: f64, end: f64, with_sound: bool) -> Result<(PathBuf, Option<PathBuf>, f64), String> {
    let first = (start / piece).floor().max(0.0) as usize + 1;
    let last = ((end / piece).ceil() as usize).max(first);
    let out = std::env::temp_dir().join("Nook").join("clips").join(format!("{:x}", rand::random::<u64>()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let join = |stream: u32| -> Result<PathBuf, String> {
        let target = out.join(format!("stream{stream}.mp4"));
        let mut file = std::fs::File::create(&target).map_err(|e| e.to_string())?;
        let mut copy = |p: PathBuf| -> Result<(), String> {
            let mut f = std::fs::File::open(&p).map_err(|_| format!("A piece of the recording is missing: {}", p.display()))?;
            std::io::copy(&mut f, &mut file).map(|_| ()).map_err(|e| e.to_string())
        };
        copy(dir.join(format!("init-stream{stream}.m4s")))?;
        let mut any = false;
        for n in first..=last {
            let p = dir.join(format!("chunk-stream{stream}-{n:05}.m4s"));
            if !p.is_file() {
                break;
            }
            copy(p)?;
            any = true;
        }
        if !any {
            return Err("That part of the recording is not there.".into());
        }
        Ok(target)
    };
    let video = join(0)?;
    let sound = if with_sound && dir.join("init-stream1.m4s").is_file() { join(1).ok() } else { None };
    Ok((video, sound, start - (first - 1) as f64 * piece))
}

/// Takes away the joined files of a Steam part.
pub fn forget_joined(video: &Path) {
    if let Some(dir) = video.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_names_and_times() {
        let (app, at) = steam_name("clip_1599600_20260822_213711");
        assert_eq!(app, Some(1599600));
        assert!(at > 0);
        assert_eq!(steam_name("bg_0_20260101_000000").0, None);
        assert_eq!(iso_seconds("PT30.0S"), Some(30.0));
        assert_eq!(iso_seconds("PT1M0.5S"), Some(60.5));
        assert_eq!(iso_seconds("PT1H2M3S"), Some(3723.0));
    }
}
