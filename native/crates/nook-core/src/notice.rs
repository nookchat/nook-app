//! What the core tells whoever draws it. Listeners are called on whichever thread the change
//! happened on, so a screen hands each notice over to its own thread.

use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// The list of spaces, or something on it, changed.
    RoomsChanged,
    /// A space's read marks moved on, from another device.
    ReadChanged { room: String },
    /// Synced settings came from another device: these keys.
    PrefsChanged(Vec<String>),
    /// The account was deleted, on this device or another.
    AccountDeleted,
    /// Something in a running space changed.
    Space { room: String, what: SpaceNotice },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpaceNotice {
    /// Its log changed: messages, channels, people.
    Changed,
    /// Somebody came, went or changed what they announce.
    Peers,
    /// The socket's state changed.
    Status,
    /// Voice changed: who is in it, who talks, this device's mute.
    Voice,
    /// Something small from another device: typing, a note's cursor, a sound.
    Data { from: String, raw: String },
    /// New events came in, by id.
    Fresh(Vec<String>),
    /// A call rang, was answered, ended or failed.
    Call,
    /// The server would not keep a write.
    Refused(String),
}

type Listener = Arc<dyn Fn(&Notice) + Send + Sync>;

static LISTENERS: Lazy<Mutex<Vec<(u64, Listener)>>> = Lazy::new(|| Mutex::new(Vec::new()));
static NEXT: Lazy<Mutex<u64>> = Lazy::new(|| Mutex::new(0));

/// Returns an id to stop listening with.
pub fn listen(listener: impl Fn(&Notice) + Send + Sync + 'static) -> u64 {
    let mut next = NEXT.lock();
    *next += 1;
    LISTENERS.lock().push((*next, Arc::new(listener)));
    *next
}

pub fn unlisten(id: u64) {
    LISTENERS.lock().retain(|(held, _)| *held != id);
}

pub fn tell(notice: Notice) {
    let listeners: Vec<Listener> = LISTENERS.lock().iter().map(|(_, l)| l.clone()).collect();
    for listener in listeners {
        listener(&notice);
    }
}

pub fn space(room: &str, what: SpaceNotice) {
    tell(Notice::Space { room: room.to_string(), what });
}
