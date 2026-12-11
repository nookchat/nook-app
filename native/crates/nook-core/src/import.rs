//! Brings this person over from the Nook desktop app built on Electron: the same identity, name,
//! servers and settings, read from that app's local storage. Spaces then come back from the
//! servers, as on any new device of theirs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusty_leveldb::{LdbIterator, Options, DB};

use crate::me::PRIV_KEY;
use crate::store::store;

/// The origin the Electron app's pages run on.
pub const ORIGINS: &[&str] = &["https://www.nookchat.app", "https://nookchat.app"];

/// Where the Electron app keeps its data: `%APPDATA%\Nook` on Windows.
pub fn electron_dir() -> Option<PathBuf> {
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
    }
    Ok(Imported { origin, keys: values.len(), has_identity: values.contains_key(PRIV_KEY) })
}

/// On a first start, with nothing of its own yet: comes over from the Electron app if it is here.
pub fn adopt_if_new() -> Option<Imported> {
    // After a delete, a fresh start stays fresh.
    if store().get(PRIV_KEY).is_some() || store().get("nook.no-adopt.v1").is_some() {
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
