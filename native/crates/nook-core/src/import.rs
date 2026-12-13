//! Brings this person over from the Nook desktop app built on Electron: the same identity, name,
//! servers and settings, read from that app's local storage. Spaces then come back from the
//! servers, as on any new device of theirs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusty_leveldb::{LdbIterator, Options, DB};

use crate::me::{MADE_UP_NAME_KEY, NAME_KEY, PRIV_KEY};
use crate::store::store;
use crate::words::clean_name;

/// The origin the Electron app's pages run on.
pub const ORIGINS: &[&str] = &["https://www.nookchat.app", "https://nookchat.app"];

/// Set when the account came over, until this person has been told so.
pub const CAME_OVER_KEY: &str = "nook.came-over.v1";
/// Set when this person turned the Electron app's account down, or deleted it: a fresh start stays
/// fresh.
pub const NO_ADOPT_KEY: &str = "nook.no-adopt.v1";

/// Where the Electron app keeps its data: `%APPDATA%\Nook` on Windows. Only ever read: what is
/// this app's own is a copy, in a folder of its own (`store::default_dir`), so it stays when the
/// Electron app goes. `NOOK_ELECTRON_DIR` moves it, for tests.
pub fn electron_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NOOK_ELECTRON_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(dirs::config_dir()?.join("Nook"))
}

/// Chromium writes a string as Latin-1 behind a 1, or as UTF-16 (little end first) behind a 0.
fn chromium_string(bytes: &[u8]) -> Option<String> {
    let (&kind, rest) = bytes.split_first()?;
    match kind {
        1 => Some(rest.iter().map(|&b| b as char).collect()),
        0 => {
            if rest.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

/// Every local-storage value, by origin and key. Reads a copy, so the app may stay open.
pub fn read_local_storage(app_dir: &Path) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
    let source = app_dir.join("Local Storage").join("leveldb");
    if !source.is_dir() {
        return Err(format!("no local storage at {}", source.display()));
    }
    let copy = std::env::temp_dir().join(format!("nook-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(&copy).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(&source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == "LOCK" {
            continue;
        }
        std::fs::copy(entry.path(), copy.join(&name)).map_err(|e| format!("{}: {e}", name.to_string_lossy()))?;
    }
    let result = (|| {
        let mut options = Options::default();
        options.create_if_missing = false;
        let mut db = DB::open(&copy, options).map_err(|e| e.to_string())?;
        let mut it = db.new_iter().map_err(|e| e.to_string())?;
        let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let (mut k, mut v) = (Vec::new(), Vec::new());
        while it.advance() {
            if !it.current(&mut k, &mut v) {
                continue;
            }
            // `_` origin NUL encoded-key → encoded-value.
            let Some(rest) = k.strip_prefix(b"_") else { continue };
            let Some(nul) = rest.iter().position(|&b| b == 0) else { continue };
            let origin = String::from_utf8_lossy(&rest[..nul]).to_string();
            let (Some(key), Some(value)) = (chromium_string(&rest[nul + 1..]), chromium_string(&v)) else { continue };
            out.entry(origin).or_default().insert(key, value);
        }
        Ok(out)
    })();
    let _ = std::fs::remove_dir_all(&copy);
    result
}

#[derive(Debug, Clone, Default)]
pub struct Imported {
    pub origin: String,
    pub keys: usize,
    pub has_identity: bool,
}

/// The Nook values from the Electron app, from the origin that holds an identity.
pub fn electron_values() -> Result<(String, BTreeMap<String, String>), String> {
    let dir = electron_dir().ok_or("no app data folder")?;
    let all = read_local_storage(&dir)?;
    let pick = ORIGINS
        .iter()
        .find(|o| all.get(**o).is_some_and(|v| v.contains_key(PRIV_KEY)))
        .map(|o| o.to_string())
        .or_else(|| all.iter().find(|(_, v)| v.contains_key(PRIV_KEY)).map(|(o, _)| o.clone()))
        .ok_or("the Nook app has no account on this computer")?;
    let values = all.get(&pick).cloned().unwrap_or_default().into_iter().filter(|(k, _)| k.starts_with("nook.")).collect();
    Ok((pick, values))
}

/// Whose account the Electron app holds, to show before taking it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub secret: String,
    pub name: String,
    pub picture: String,
}

/// The account in the Electron app, if somebody set one up there: with a name they picked.
pub fn electron_account() -> Option<Found> {
    found_in(&electron_values().ok()?.1)
}

fn found_in(values: &BTreeMap<String, String>) -> Option<Found> {
    let get = |key: &str| values.get(key).cloned().unwrap_or_default();
    let (secret, name) = (get(PRIV_KEY), clean_name(&get(NAME_KEY)));
    if !crate::bytes::is_hex(&secret, 64) || name.is_empty() || name == get(MADE_UP_NAME_KEY) {
        return None;
    }
    Some(Found { secret, name, picture: get("nook.avatar.v1") })
}

/// The Electron app on this computer is signed in as the same person as this one.
pub fn electron_is_me() -> bool {
    electron_account().is_some_and(|found| store().get(PRIV_KEY).as_deref() == Some(found.secret.as_str()))
}

/// Takes this person's identity and settings from the Electron app into this app's store.
pub fn import_from_electron() -> Result<Imported, String> {
    let (origin, values) = electron_values()?;
    let s = store();
    for (key, value) in &values {
        s.set(key, value);
    }
    // The key now in the store is the one in use, even if one was read before.
    if let Some(secret) = values.get(PRIV_KEY) {
        crate::me::take_identity(secret);
        s.set(CAME_OVER_KEY, "1");
    }
    Ok(Imported { origin, keys: values.len(), has_identity: values.contains_key(PRIV_KEY) })
}

/// On a first start, with nothing of its own yet: comes over from the Electron app if it is here.
pub fn adopt_if_new() -> Option<Imported> {
    // After a delete, a fresh start stays fresh.
    if store().get(PRIV_KEY).is_some() || store().get(NO_ADOPT_KEY).is_some() {
        return None;
    }
    match import_from_electron() {
        Ok(done) => Some(done),
        Err(e) => {
            log::info!("nothing to bring over from the Electron app: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn an_account_somebody_named_is_found() {
        let key = "ab".repeat(32);
        let found = found_in(&values(&[(PRIV_KEY, &key), (NAME_KEY, "Maya"), ("nook.avatar.v1", "data:x")])).unwrap();
        assert_eq!(found, Found { secret: key.clone(), name: "Maya".into(), picture: "data:x".into() });
        // Opened once and never set up: the name is one Nook made up.
        assert_eq!(found_in(&values(&[(PRIV_KEY, &key), (NAME_KEY, "Sleepy Fox"), (MADE_UP_NAME_KEY, "Sleepy Fox")])), None);
        assert_eq!(found_in(&values(&[(PRIV_KEY, "not a key"), (NAME_KEY, "Maya")])), None);
        assert_eq!(found_in(&values(&[(NAME_KEY, "Maya")])), None);
    }

    /// The Electron app's uninstaller can take its own folder. This app's must not be in it.
    #[test]
    fn this_app_keeps_its_own_copy_elsewhere() {
        let (theirs, ours) = (electron_dir().unwrap(), crate::store::default_dir());
        assert!(!ours.starts_with(&theirs) && !theirs.starts_with(&ours), "{} and {}", ours.display(), theirs.display());
    }

    /// Reads what Chromium writes, without changing it.
    #[test]
    fn local_storage_is_read_from_a_copy() {
        let dir = std::env::temp_dir().join(format!("nook-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db_dir = dir.join("Local Storage").join("leveldb");
        std::fs::create_dir_all(&db_dir).unwrap();
        {
            let mut db = DB::open(&db_dir, Options::default()).unwrap();
            let key = [b"_https://www.nookchat.app\0\x01".as_slice(), NAME_KEY.as_bytes()].concat();
            let wide: Vec<u8> = std::iter::once(0).chain("Zoë ✨".encode_utf16().flat_map(u16::to_le_bytes)).collect();
            db.put(&key, &wide).unwrap();
            db.flush().unwrap();
        }
        let files = || {
            let mut all: Vec<(String, u64)> = std::fs::read_dir(&db_dir).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().to_string(), e.metadata().unwrap().len())).collect();
            all.sort();
            all
        };
        let before = files();
        let read = read_local_storage(&dir).unwrap();
        assert_eq!(read[ORIGINS[0]][NAME_KEY], "Zoë ✨");
        assert_eq!(files(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
