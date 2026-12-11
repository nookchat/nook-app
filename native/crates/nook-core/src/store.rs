//! What this device keeps: the same keys the web client keeps in `localStorage`, in one JSON
//! file, and a folder of bigger things (kept lines of each space, files).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use once_cell::sync::OnceCell;
use parking_lot::Mutex;

type Listener = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Store {
    dir: PathBuf,
    values: Mutex<BTreeMap<String, String>>,
    listeners: Mutex<Vec<Listener>>,
    dirty: Mutex<bool>,
}

static STORE: OnceCell<Arc<Store>> = OnceCell::new();

/// Where everything is kept. `NOOK_DATA_DIR` moves it, for tests and for a second account.
pub fn default_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("NOOK_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("Nook Native")
}

/// Opens the store. The first call decides the folder.
pub fn open(dir: Option<PathBuf>) -> Arc<Store> {
    STORE
        .get_or_init(|| {
            let dir = dir.unwrap_or_else(default_dir);
            let _ = std::fs::create_dir_all(&dir);
            let values = std::fs::read(dir.join("prefs.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, String>>(&bytes).ok())
                .unwrap_or_default();
            Arc::new(Store { dir, values: Mutex::new(values), listeners: Mutex::new(Vec::new()), dirty: Mutex::new(false) })
        })
        .clone()
}

pub fn store() -> Arc<Store> {
    open(None)
}

impl Store {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.values.lock().get(key).cloned()
    }

    pub fn get_json(&self, key: &str) -> Option<serde_json::Value> {
        serde_json::from_str(&self.get(key)?).ok()
    }

    pub fn set(&self, key: &str, value: &str) {
        {
            let mut values = self.values.lock();
            if values.get(key).map(String::as_str) == Some(value) {
                return;
            }
            values.insert(key.to_string(), value.to_string());
        }
        self.changed(key);
    }

    pub fn set_json(&self, key: &str, value: &serde_json::Value) {
        self.set(key, &value.to_string());
    }

    pub fn remove(&self, key: &str) {
        if self.values.lock().remove(key).is_none() {
            return;
        }
        self.changed(key);
    }

    /// Everything goes but these keys: a log out.
    pub fn clear_except(&self, keep: &[&str]) {
        {
            let mut values = self.values.lock();
            values.retain(|key, _| keep.contains(&key.as_str()));
        }
        self.save();
        let _ = std::fs::remove_dir_all(self.dir.join("rooms"));
        let _ = std::fs::remove_dir_all(self.dir.join("files"));
        let _ = std::fs::remove_dir_all(self.dir.join("people"));
    }

    /// Called with the key that changed, on whichever thread changed it.
    pub fn watch(&self, listener: impl Fn(&str) + Send + Sync + 'static) {
        self.listeners.lock().push(Arc::new(listener));
    }

    fn changed(&self, key: &str) {
        self.save();
        let listeners: Vec<Listener> = self.listeners.lock().clone();
        for listener in listeners {
            listener(key);
        }
    }

    fn save(&self) {
        let _guard = self.dirty.lock();
        let text = serde_json::to_vec(&*self.values.lock()).unwrap_or_default();
        let path = self.dir.join("prefs.json");
        let tmp = self.dir.join("prefs.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn sub_dir(&self, name: &str) -> PathBuf {
        let dir = self.dir.join(name);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

/// The lines of a space this device kept, so the next start shows them at once.
pub struct RoomCopy {
    pub server: String,
    pub at: i64,
    pub lines: Vec<String>,
}

fn room_path(room: &str) -> PathBuf {
    store().sub_dir("rooms").join(format!("{room}.lines"))
}

fn room_meta_path(room: &str) -> PathBuf {
    store().sub_dir("rooms").join(format!("{room}.json"))
}

fn mine_path(room: &str) -> PathBuf {
    store().sub_dir("rooms").join(format!("{room}.mine"))
}

pub fn read_room(room: &str) -> Option<RoomCopy> {
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(room_meta_path(room)).ok()?).ok()?;
    let server = meta.get("server")?.as_str()?.to_string();
    let at = meta.get("at")?.as_i64()?;
    let count = meta.get("count")?.as_u64()? as usize;
    let text = std::fs::read_to_string(room_path(room)).ok()?;
    let lines: Vec<String> = text.lines().take(count).map(str::to_string).collect();
    // Fewer lines than the note says were written: the copy has a hole at its end, and is no true one.
    if lines.len() != count {
        return None;
    }
    Some(RoomCopy { server, at, lines })
}

/// Adds lines to the kept copy. `from` is how many it held before: anything else starts it over.
pub fn write_room(room: &str, server: &str, from: usize, lines: &[String], at: i64) {
    use std::io::Write;
    let path = room_path(room);
    let held = if from == 0 {
        0
    } else {
        std::fs::read(room_meta_path(room))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|m| m.get("count").and_then(|c| c.as_u64()))
            .unwrap_or(0) as usize
    };
    if held != from {
        drop_room(room);
        if from != 0 {
            return;
        }
    }
    let file = std::fs::OpenOptions::new().create(true).append(from != 0).write(true).truncate(from == 0).open(&path);
    let Ok(mut file) = file else { return };
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    if file.write_all(text.as_bytes()).is_err() {
        return;
    }
    let meta = serde_json::json!({ "server": server, "at": at, "count": from + lines.len() });
    let _ = std::fs::write(room_meta_path(room), meta.to_string());
}

pub fn drop_room(room: &str) {
    let _ = std::fs::remove_file(room_path(room));
    let _ = std::fs::remove_file(room_meta_path(room));
}

pub fn read_mine(room: &str) -> Vec<String> {
    std::fs::read_to_string(mine_path(room)).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default()
}

pub fn write_mine(room: &str, lines: &[String]) {
    if lines.is_empty() {
        let _ = std::fs::remove_file(mine_path(room));
    } else {
        let _ = std::fs::write(mine_path(room), lines.join("\n"));
    }
}

fn people_path(server: &str) -> PathBuf {
    store().sub_dir("people").join(format!("{}.blob", crate::crypto::sha256_hex(server.as_bytes())))
}

/// The sealed list of spaces as a server last gave it.
pub fn read_people(server: &str) -> Option<String> {
    std::fs::read_to_string(people_path(server)).ok().filter(|s| !s.is_empty())
}

pub fn write_people(server: &str, blob: &str) {
    if blob.is_empty() {
        let _ = std::fs::remove_file(people_path(server));
    } else {
        let _ = std::fs::write(people_path(server), blob);
    }
}

/// A file bigger than this is not kept on this device.
pub const FILE_MOST_BYTES: u64 = 64 * 1024 * 1024;

pub fn file_path(id: &str) -> PathBuf {
    store().sub_dir("files").join(id)
}

pub fn file_kept(id: &str) -> bool {
    file_path(id).is_file()
}

pub fn read_file(id: &str) -> Option<Vec<u8>> {
    std::fs::read(file_path(id)).ok()
}

pub fn write_file(id: &str, sealed: &[u8]) {
    if sealed.len() as u64 > FILE_MOST_BYTES {
        return;
    }
    let path = file_path(id);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, sealed).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn read_preview(key: &str) -> Option<serde_json::Value> {
    let path = store().sub_dir("previews").join(crate::crypto::sha256_hex(key.as_bytes()));
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn write_preview(key: &str, value: &serde_json::Value) {
    let path = store().sub_dir("previews").join(crate::crypto::sha256_hex(key.as_bytes()));
    let _ = std::fs::write(path, value.to_string());
}
