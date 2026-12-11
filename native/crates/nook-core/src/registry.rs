//! Every space running on this device, by room. Each starts once, whoever asks for it.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::book::{book_for, built_in_server, known_servers, RoomNote};
use crate::notice::{tell, Notice};
use crate::room::derive_room;
use crate::server::server_url;
use crate::space::{OpenSpace, Space};

static RUNNING: Lazy<Mutex<HashMap<String, Arc<Space>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// The list of spaces has come from the servers, so an empty one is empty, not still coming.
static LISTED: Lazy<Mutex<bool>> = Lazy::new(|| Mutex::new(false));
static OPENING: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub fn listed() -> bool {
    *LISTED.lock()
}

/// Starts every space on this person's list. Slow: call it off the drawing thread.
pub async fn load() {
    let mut servers = known_servers();
    let built = built_in_server();
    if !built.is_empty() && !servers.contains(&built) {
        servers.insert(0, built);
    }
    let mut notes: Vec<RoomNote> = Vec::new();
    for server in &servers {
        notes.extend(book_for(server).list().await);
    }
    *LISTED.lock() = true;
    tell(Notice::RoomsChanged);
    for note in notes {
        start_from(&note);
    }
}

/// Starts any space on the list not running yet: one joined on another device.
pub async fn catch_up() {
    for server in known_servers() {
        for note in book_for(&server).list().await {
            if !RUNNING.lock().contains_key(&note.room) {
                start_from(&note);
            }
        }
    }
}

fn start_from(note: &RoomNote) {
    let Some(server) = note.server.clone().filter(|s| !s.is_empty()) else { return };
    if note.is_closed() {
        return;
    }
    open(OpenSpace { secret: note.secret.clone(), locked: note.locked == Some(true), password: note.password.clone().unwrap_or_default(), server, from_list: true, ..Default::default() });
}

/// Opens a space, or gives the one already running. Slow the first time: call it off the drawing thread.
pub fn open(mut open: OpenSpace) -> Option<Arc<Space>> {
    open.server = server_url(&open.server);
    let _one = OPENING.lock();
    let room = derive_room(&open.secret, &open.password)?;
    if let Some(held) = RUNNING.lock().get(&room.id) {
        return Some(held.clone());
    }
    let space = Space::start(open)?;
    RUNNING.lock().insert(room.id.clone(), space.clone());
    tell(Notice::RoomsChanged);
    Some(space)
}

pub fn get(room: &str) -> Option<Arc<Space>> {
    RUNNING.lock().get(room).cloned()
}

pub fn all() -> Vec<Arc<Space>> {
    RUNNING.lock().values().cloned().collect()
}

/// Stops a space and takes it off the running list. Its note stays: see `forget_space` for that.
pub fn drop_space(room: &str) {
    if let Some(space) = RUNNING.lock().remove(room) {
        space.stop();
    }
    tell(Notice::RoomsChanged);
}

/// Stops everything: the app is closing.
pub fn stop_all() {
    let all: Vec<Arc<Space>> = RUNNING.lock().drain().map(|(_, s)| s).collect();
    for space in all {
        space.stop();
    }
}
