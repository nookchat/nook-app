//! What you are doing, for the people in your spaces, as the Electron app tells them: the game
//! you have open, and the song Spotify plays on this computer. A game is a program in a store's
//! library folder, or one of the known programs below. Each is on unless turned off in Settings,
//! with the same keys as the web app, so the choice follows you to your other devices.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nook_core::store::store;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::Regex;
use serde_json::{json, Map, Value};

const PLAYING_KEY: &str = "nook.activity.v1";
const LISTENING_KEY: &str = "nook.listening.v1";
const GAMES_EVERY: Duration = Duration::from_secs(15);
const SONG_EVERY: Duration = Duration::from_secs(5);
/// A position this far from where the song should be is a jump: the others are told.
const JUMP_MS: f64 = 4000.0;
/// How long a Steam library's list of names is kept before it is read again.
const STEAM_NAMES_FOR: Duration = Duration::from_secs(60);
/// The longest game name sent, as the web app cuts it.
const GAME_NAME_MAX: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub name: String,
    /// Its Steam app id, for Steam's picture of it.
    pub steam: Option<u64>,
    /// When it started, in epoch milliseconds.
    pub since: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    /// Spotify's id of the track, for its link. Windows does not give it.
    pub track: Option<String>,
    pub art: Option<String>,
    /// Milliseconds.
    pub duration: Option<f64>,
    /// How far in, in milliseconds, at `at`.
    pub position: Option<f64>,
    /// When it was read, in epoch milliseconds.
    pub at: f64,
}

static NOW: Lazy<Mutex<(Option<Game>, Option<Song>)>> = Lazy::new(|| Mutex::new((None, None)));
static CHANGED: Lazy<(async_channel::Sender<()>, async_channel::Receiver<()>)> = Lazy::new(async_channel::unbounded);

fn now_ms() -> f64 {
    nook_core::bytes::now_ms() as f64
}

pub fn shows_playing() -> bool {
    store().get(PLAYING_KEY).as_deref() != Some("off")
}

pub fn shows_listening() -> bool {
    store().get(LISTENING_KEY).as_deref() != Some("off")
}

pub fn set_shows_playing(on: bool) {
    store().set(PLAYING_KEY, if on { "on" } else { "off" });
    if !on {
        NOW.lock().0 = None;
    }
    changed();
}

pub fn set_shows_listening(on: bool) {
    store().set(LISTENING_KEY, if on { "on" } else { "off" });
    if !on {
        NOW.lock().1 = None;
    }
    changed();
}

/// The game others are told you play.
pub fn playing() -> Option<Game> {
    shows_playing().then(|| NOW.lock().0.clone()).flatten()
}

/// The song others are told you listen to.
pub fn listening() -> Option<Song> {
    shows_listening().then(|| NOW.lock().1.clone()).flatten()
}

/// Says when what you play or listen to changes, for the window to draw it again.
pub fn changes() -> async_channel::Receiver<()> {
    CHANGED.1.clone()
}

fn changed() {
    let _ = CHANGED.0.try_send(());
    for space in nook_core::registry::all() {
        space.announce();
    }
}

/// What each announce carries, worked out as it goes: how long, not since when, since the clocks
/// of two devices differ.
pub fn extras() -> Map<String, Value> {
    let mut out = Map::new();
    let now = now_ms();
    if let Some(game) = playing() {
        out.insert("playing".into(), json!(game.name));
        if let Some(steam) = game.steam {
            out.insert("steam".into(), json!(steam));
        }
        out.insert("playingFor".into(), json!(((now - game.since).max(0.0)).round()));
    }
    if let Some(song) = listening() {
        let mut wire = Map::new();
        wire.insert("t".into(), json!(song.title));
        wire.insert("a".into(), json!(song.artist));
        if let Some(v) = &song.album {
            wire.insert("al".into(), json!(v));
        }
        if let Some(v) = &song.track {
            wire.insert("id".into(), json!(v));
        }
        if let Some(v) = &song.art {
            wire.insert("art".into(), json!(v));
        }
        if let Some(v) = song.duration {
            wire.insert("dur".into(), json!(v.round()));
        }
        if let Some(p) = song.position {
            let mut pos = p + (now - song.at).max(0.0);
            if let Some(d) = song.duration {
                pos = pos.min(d);
            }
            wire.insert("pos".into(), json!(pos.round()));
        }
        out.insert("listening".into(), Value::Object(wire));
    }
    out
}

/// Starts looking, on a thread of its own: games every 15 seconds, Spotify every 5.
pub fn start() {
    nook_core::space::set_live_extras(extras);
    let _ = std::thread::Builder::new().name("activity".into()).spawn(|| {
        let mut steam = SteamNames::default();
        let mut last_games: Option<Instant> = None;
        loop {
            if shows_playing() && last_games.is_none_or(|t| t.elapsed() >= GAMES_EVERY) {
                last_games = Some(Instant::now());
                let keep = NOW.lock().0.as_ref().map(|g| g.name.clone());
                let found = game_in(&programs(), &mut |dir, folder| steam.name(dir, folder), keep.as_deref());
                let mut now = NOW.lock();
                if found.as_ref().map(|g| &g.0) != now.0.as_ref().map(|g| &g.name) {
                    now.0 = found.map(|(name, steam)| Game { name, steam, since: now_ms() });
                    drop(now);
                    changed();
                }
            }
            if shows_listening() {
                let found = read_song();
                let mut now = NOW.lock();
                let at = now_ms();
                if !same_song(now.1.as_ref(), found.as_ref(), at) || now.1.is_some() != found.is_some() {
                    now.1 = found.map(|s| Song { at, ..s });
                    drop(now);
                    changed();
                }
            }
            std::thread::sleep(SONG_EVERY);
        }
    });
}

/// The same song, at about the place it should have got to by now.
fn same_song(was: Option<&Song>, next: Option<&Song>, now: f64) -> bool {
    let (Some(was), Some(next)) = (was, next) else { return false };
    if was.title != next.title || was.artist != next.artist {
        return false;
    }
    match (was.position, next.position) {
        (Some(a), Some(b)) => (b - (a + (now - was.at))).abs() < JUMP_MS,
        _ => true,
    }
}

// ---- Games ----

static LIBRARIES: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"(?i)[\\/]steamapps[\\/]common[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]Epic Games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]GOG Galaxy[\\/]Games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]GOG Games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]Riot Games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]Ubisoft Game Launcher[\\/]games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]EA Games[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]XboxGames[\\/]([^\\/]+)[\\/]",
        r"(?i)[\\/]Rockstar Games[\\/]([^\\/]+)[\\/]",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

/// In a library folder, but a launcher or a tool that runs all day, not a game.
const NOT_GAMES: &[&str] = &[
    "steamworks common redistributables",
    "steam controller configs",
    "steamvr",
    "wallpaper_engine",
    "wallpaper engine",
    "lossless scaling",
    "soundpad",
    "voicemod",
    "ovr toolkit",
    "fpsvr",
    "bongocat",
    "desktop mate",
    "launcher",
    "epic online services",
    "epiconlineservices",
    "directxredist",
    "riot client",
    "social club",
    "rockstar games launcher",
];
const NOT_GAME_PREFIXES: &[&str] = &["proton", "steam linux runtime", "steamlinuxruntime"];

/// Games that install outside a store's library, or have a better name than their folder. By
/// program name, with the game's Steam app id for its picture.
const PROGRAMS: &[(&str, &str, Option<u64>)] = &[
    ("overwatch", "Overwatch 2", Some(2357570)),
    ("wow", "World of Warcraft", None),
    ("wowclassic", "World of Warcraft Classic", None),
    ("hearthstone", "Hearthstone", None),
    ("diablo iv", "Diablo IV", Some(2344520)),
    ("sc2", "StarCraft II", None),
    ("sc2_x64", "StarCraft II", None),
    ("cod", "Call of Duty", Some(1938090)),
    ("robloxplayerbeta", "Roblox", None),
    ("robloxplayer", "Roblox", None),
    ("minecraft.windows", "Minecraft", None),
    ("osu!", "osu!", None),
    ("league of legends", "League of Legends", None),
    ("leagueclient", "League of Legends", None),
    ("valorant-win64-shipping", "VALORANT", None),
    ("fortniteclient-win64-shipping", "Fortnite", None),
    ("gta5", "Grand Theft Auto V", Some(271590)),
    ("gta5_enhanced", "Grand Theft Auto V", Some(3240220)),
    ("rocketleague", "Rocket League", Some(252950)),
    ("r5apex", "Apex Legends", Some(1172470)),
    ("r5apex_dx12", "Apex Legends", Some(1172470)),
    ("cs2", "Counter-Strike 2", Some(730)),
    ("dota2", "Dota 2", Some(570)),
    ("eldenring", "ELDEN RING", Some(1245620)),
    ("fallguys_client", "Fall Guys", Some(1097150)),
    ("destiny2", "Destiny 2", Some(1085660)),
    ("rainbowsix", "Rainbow Six Siege", Some(359550)),
    ("eurotrucks2", "Euro Truck Simulator 2", Some(227300)),
    ("terraria", "Terraria", Some(105600)),
    ("stardew valley", "Stardew Valley", Some(413150)),
    ("factorio", "Factorio", Some(427520)),
];

/// The name of a program without its folder or .exe, in lower case. Windows and POSIX paths.
fn program_name(exe: &str) -> String {
    let base = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    let lower = base.to_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

fn is_not_game(folder: &str) -> bool {
    let name = folder.to_lowercase();
    NOT_GAMES.contains(&name.as_str()) || NOT_GAME_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(GAME_NAME_MAX).collect()
}

/// A running program: its file, and its whole command line (empty where it is not known).
pub struct Program {
    pub exe: String,
    pub line: String,
}

/// The game among these programs, as its name and Steam id. `steam_name` turns a Steam library and
/// one of its folders into the game as Steam knows it. `keep` wins while it still runs, so two
/// games at once do not take turns.
fn game_in(programs: &[Program], steam_name: &mut dyn FnMut(&str, &str) -> Option<(String, Option<u64>)>, keep: Option<&str>) -> Option<(String, Option<u64>)> {
    static WINE_PROGRAM: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z]:\\").unwrap());
    static COMMON: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[\\/]common[\\/]").unwrap());
    let mut found: Vec<(String, Option<u64>)> = Vec::new();
    for p in programs {
        // The path, not the arguments: a shell or an editor can name a game folder without being
        // the game. Wine is the exception: its command line is the Windows program it runs.
        let text = if WINE_PROGRAM.is_match(&p.line) { format!("{}\n{}", p.exe, p.line) } else { p.exe.clone() };
        let name = program_name(&p.exe);
        if let Some((_, game, steam)) = PROGRAMS.iter().find(|(prog, _, _)| *prog == name) {
            found.push((game.to_string(), *steam));
            continue;
        }
        if (name == "java" || name == "javaw") && p.line.to_lowercase().contains("minecraft") {
            found.push(("Minecraft".into(), None));
            continue;
        }
        for library in LIBRARIES.iter() {
            let Some(hit) = library.captures(&text) else { continue };
            let folder = hit.get(1).unwrap().as_str();
            if is_not_game(folder) {
                continue;
            }
            let whole = hit.get(0).unwrap();
            let named = if whole.as_str().to_lowercase().contains("steamapps") {
                let cut = whole.start() + COMMON.find(whole.as_str()).map(|m| m.start()).unwrap_or(0);
                steam_name(&text[..cut], folder)
            } else {
                None
            };
            found.push(named.unwrap_or_else(|| (folder.to_string(), None)));
            break;
        }
    }
    let found: Vec<(String, Option<u64>)> = found.into_iter().map(|(n, s)| (clean_name(&n), s)).filter(|(n, _)| !n.is_empty()).collect();
    found.iter().find(|g| Some(g.0.as_str()) == keep).or(found.first()).cloned()
}

/// Steam's names for the games in each library, from its appmanifest files.
#[derive(Default)]
struct SteamNames {
    libraries: HashMap<PathBuf, (Instant, HashMap<String, (String, Option<u64>)>)>,
}

impl SteamNames {
    fn name(&mut self, steamapps: &str, folder: &str) -> Option<(String, Option<u64>)> {
        let dir = local_path(steamapps);
        let key = folder.to_lowercase();
        let stale = match self.libraries.get(&dir) {
            None => true,
            Some((at, names)) => at.elapsed() > STEAM_NAMES_FOR && !names.contains_key(&key),
        };
        if stale {
            self.libraries.insert(dir.clone(), (Instant::now(), read_steam_names(&dir)));
        }
        self.libraries.get(&dir)?.1.get(&key).cloned()
    }
}

/// Proton gives a Windows path to a Linux file: Z:\home\... is /home/...
fn local_path(p: &str) -> PathBuf {
    if cfg!(windows) || !p.get(1..3).is_some_and(|s| s == ":\\") {
        return PathBuf::from(p);
    }
    PathBuf::from(p[2..].replace('\\', "/"))
}

fn acf_field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let at = text.find(&format!("\"{name}\""))? + name.len() + 2;
    let rest = &text[at..];
    let start = rest.find('"')? + 1;
    let end = start + rest[start..].find('"')?;
    Some(&rest[start..end])
}

fn read_steam_names(steamapps: &Path) -> HashMap<String, (String, Option<u64>)> {
    let mut names = HashMap::new();
    let Ok(entries) = std::fs::read_dir(steamapps) else { return names };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().to_string();
        if !(file.starts_with("appmanifest_") && file.ends_with(".acf")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        if let (Some(name), Some(dir)) = (acf_field(&text, "name"), acf_field(&text, "installdir")) {
            let steam = acf_field(&text, "appid").and_then(|v| v.parse().ok()).filter(|v| *v > 0);
            names.insert(dir.to_lowercase(), (name.to_string(), steam));
        }
    }
    names
}

/// Every running program.
#[cfg(windows)]
fn programs() -> Vec<Program> {
    win::programs().into_iter().map(|(_, exe)| Program { exe, line: String::new() }).collect()
}

/// `comm` is the program's whole path on a Mac, `args` its command line. Joined by process id.
#[cfg(not(windows))]
fn programs() -> Vec<Program> {
    let run = |what: &str| -> String {
        std::process::Command::new("ps").args(["-axww", "-o", &format!("pid=,{what}=")]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
    };
    let split = |row: &str| -> Option<(String, String)> {
        let row = row.trim_start();
        let (pid, rest) = row.split_once(char::is_whitespace)?;
        Some((pid.to_string(), rest.trim().to_string()))
    };
    let lines: HashMap<String, String> = run("args").lines().filter_map(split).collect();
    run("comm").lines().filter_map(split).map(|(pid, exe)| Program { line: lines.get(&pid).cloned().unwrap_or_default(), exe }).collect()
}

// ---- Spotify ----

const TRACK_PREFIX: &str = "spotify:track:";

fn song_from(title: &str, artist: &str, album: &str, uri: &str, duration: Option<f64>, position: Option<f64>, art: &str) -> Option<Song> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let track = uri.trim().strip_prefix(TRACK_PREFIX).filter(|id| id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric())).map(str::to_string);
    let art = art.trim();
    let art = (art.starts_with("https://i.scdn.co/image/") && art["https://i.scdn.co/image/".len()..].chars().all(|c| c.is_ascii_alphanumeric()) && art.len() > "https://i.scdn.co/image/".len()).then(|| art.to_string());
    Some(Song {
        title: title.chars().take(200).collect(),
        artist: artist.trim().chars().take(200).collect(),
        album: Some(album.trim()).filter(|a| !a.is_empty()).map(|a| a.chars().take(200).collect()),
        track,
        art,
        duration: duration.filter(|d| *d > 0.0),
        position,
        at: 0.0,
    })
}

/// Spotify's window says "Artist - Song" while it plays, and "Spotify", "Spotify Free" or
/// "Spotify Premium" when it does not. The song's own name may hold " - ", the artist's rarely.
fn parse_windows_title(title: &str) -> Option<Song> {
    let text = title.trim();
    let lower = text.to_lowercase();
    if text.is_empty() || ["spotify", "spotify free", "spotify premium", "advertisement", "n/a"].contains(&lower.as_str()) {
        return None;
    }
    let cut = text.find(" - ").filter(|c| *c > 0)?;
    song_from(&text[cut + 3..], &text[..cut], "", "", None, None, "")
}

/// What the AppleScript below answers: seven fields, a tab between each.
#[cfg(any(target_os = "macos", test))]
fn parse_mac(out: &str) -> Option<Song> {
    let out = out.trim_end_matches(['\r', '\n']);
    let f: Vec<&str> = out.split('\t').collect();
    if f.len() < 4 || f[0].is_empty() {
        return None;
    }
    let num = |s: Option<&&str>| s.and_then(|s| s.trim().parse::<f64>().ok()).filter(|n| n.is_finite() && *n >= 0.0).map(f64::round);
    song_from(f[0], f.get(1).unwrap_or(&""), f.get(2).unwrap_or(&""), f[3], num(f.get(4)), num(f.get(5)), f.get(6).unwrap_or(&""))
}

#[cfg(windows)]
fn read_song() -> Option<Song> {
    let spotify: Vec<u32> = win::programs().into_iter().filter(|(_, exe)| program_name(exe) == "spotify").map(|(pid, _)| pid).collect();
    if spotify.is_empty() {
        return None;
    }
    win::window_titles(&spotify).iter().find_map(|t| parse_windows_title(t))
}

#[cfg(target_os = "macos")]
fn read_song() -> Option<Song> {
    // Spotify by its bundle id, and only while it runs: asking would start it.
    const SCRIPT: &str = r#"
tell application id "com.spotify.client"
  if player state is not playing then return ""
  set t to current track
  set a to ""
  try
    set a to artwork url of t
  end try
  return (name of t) & tab & (artist of t) & tab & (album of t) & tab & (id of t) & tab & (duration of t) & tab & (round (player position * 1000)) & tab & a
end tell"#;
    let running = std::process::Command::new("pgrep").args(["-x", "Spotify"]).output().ok()?;
    if !running.status.success() {
        return None;
    }
    let out = std::process::Command::new("osascript").args(["-e", SCRIPT]).output().ok()?;
    parse_mac(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read_song() -> Option<Song> {
    None
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId};

    /// Every running program: its process id and its whole path, or its name where the path is
    /// not ours to read.
    pub fn programs() -> Vec<(u32, String)> {
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return out;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut entry) != 0;
            while more {
                let pid = entry.th32ProcessID;
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let mut exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !handle.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut size = buf.len() as u32;
                    if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) != 0 {
                        exe = String::from_utf16_lossy(&buf[..size as usize]);
                    }
                    CloseHandle(handle);
                }
                out.push((pid, exe));
                more = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    /// The titles of the windows of these processes.
    pub fn window_titles(pids: &[u32]) -> Vec<String> {
        struct Found<'a> {
            pids: &'a [u32],
            titles: Vec<String>,
        }
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            let found = &mut *(data as *mut Found);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if found.pids.contains(&pid) {
                let len = GetWindowTextLengthW(hwnd);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                    if got > 0 {
                        found.titles.push(String::from_utf16_lossy(&buf[..got as usize]));
                    }
                }
            }
            1
        }
        let mut found = Found { pids, titles: Vec::new() };
        unsafe {
            EnumWindows(Some(each), &mut found as *mut Found as LPARAM);
        }
        found.titles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(exe: &str) -> Program {
        Program { exe: exe.into(), line: String::new() }
    }

    #[test]
    fn games_are_found_as_the_electron_app_finds_them() {
        let mut none = |_: &str, _: &str| None;
        assert_eq!(game_in(&[p(r"C:\Windows\explorer.exe")], &mut none, None), None);
        assert_eq!(game_in(&[p(r"D:\SteamLibrary\steamapps\common\Hades\x64\Hades.exe")], &mut none, None), Some(("Hades".into(), None)));
        assert_eq!(game_in(&[p(r"C:\Games\Overwatch\_retail_\Overwatch.exe")], &mut none, None), Some(("Overwatch 2".into(), Some(2357570))));
        assert_eq!(game_in(&[p(r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper64.exe")], &mut none, None), None);
        assert_eq!(game_in(&[p("/home/a/.steam/steamapps/common/Proton 9.0/proton")], &mut none, None), None);
        let java = Program { exe: "/usr/bin/java".into(), line: "java -cp minecraft.jar net.minecraft.client.main.Main".into() };
        assert_eq!(game_in(&[java], &mut none, None).map(|g| g.0), Some("Minecraft".into()));
        // A shell in a game folder is not the game.
        let shell = Program { exe: "/bin/zsh".into(), line: "zsh /games/steamapps/common/Hades/".into() };
        assert_eq!(game_in(&[shell], &mut none, None), None);
    }

    #[test]
    fn steam_names_its_games_and_the_one_playing_stays() {
        let mut named = |dir: &str, folder: &str| {
            assert_eq!(dir, r"D:\SteamLibrary\steamapps");
            (folder == "HollowKnight").then(|| ("Hollow Knight".to_string(), Some(367520)))
        };
        let both = [p(r"D:\SteamLibrary\steamapps\common\HollowKnight\hollow_knight.exe"), p(r"D:\SteamLibrary\steamapps\common\Hades\Hades.exe")];
        assert_eq!(game_in(&both, &mut named, None), Some(("Hollow Knight".into(), Some(367520))));
        assert_eq!(game_in(&both, &mut named, Some("Hades")), Some(("Hades".into(), None)));
    }

    #[test]
    fn steam_manifests_are_read() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"367520\"\n\t\"name\"\t\t\"Hollow Knight\"\n\t\"installdir\"\t\t\"Hollow Knight\"\n}";
        assert_eq!(acf_field(text, "appid"), Some("367520"));
        assert_eq!(acf_field(text, "name"), Some("Hollow Knight"));
        assert_eq!(acf_field(text, "installdir"), Some("Hollow Knight"));
    }

    #[test]
    fn spotify_songs_are_read() {
        let s = parse_windows_title("Daft Punk - One More Time - Radio Edit").unwrap();
        assert_eq!((s.artist.as_str(), s.title.as_str()), ("Daft Punk", "One More Time - Radio Edit"));
        assert!(parse_windows_title("Spotify Premium").is_none());
        assert!(parse_windows_title("Advertisement").is_none());
        let m = parse_mac("Song\tBand\tRecord\tspotify:track:4uLU6hMCjMI75M1A2tKUQC\t212000\t15500\thttps://i.scdn.co/image/ab67616d0000b273abc\n").unwrap();
        assert_eq!(m.track.as_deref(), Some("4uLU6hMCjMI75M1A2tKUQC"));
        assert_eq!((m.duration, m.position), (Some(212000.0), Some(15500.0)));
        assert_eq!(m.art.as_deref(), Some("https://i.scdn.co/image/ab67616d0000b273abc"));
        assert!(parse_mac("").is_none());
    }

    #[test]
    fn a_song_that_plays_on_is_the_same_song() {
        let was = Song { title: "A".into(), artist: "B".into(), position: Some(1000.0), at: 0.0, ..Default::default() };
        let on = Song { position: Some(6000.0), ..was.clone() };
        let jumped = Song { position: Some(60_000.0), ..was.clone() };
        assert!(same_song(Some(&was), Some(&on), 5000.0));
        assert!(!same_song(Some(&was), Some(&jumped), 5000.0));
        assert!(!same_song(Some(&was), None, 5000.0));
    }
}

#[cfg(test)]
mod here {
    /// What this computer runs now. `cargo test -p nook-desktop what_runs_here -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn what_runs_here() {
        let programs = super::programs();
        let mut steam = super::SteamNames::default();
        let with_paths = programs.iter().filter(|p| p.exe.contains('\\') || p.exe.contains('/')).count();
        eprintln!("programs: {} ({} with paths)", programs.len(), with_paths);
        eprintln!("game: {:?}", super::game_in(&programs, &mut |d, f| steam.name(d, f), None));
        eprintln!("song: {:?}", super::read_song().map(|s| (s.title, s.artist)));
    }
}
