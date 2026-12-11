//! This person: their key, kept on this device, and the name they go by. The same store keys
//! as the web client, so a linked device carries them the same way.

use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::bytes::is_hex;
use crate::identity::Identity;
use crate::store::store;
use crate::words::{clean_name, silly_name};

pub const PRIV_KEY: &str = "nook.identity.v1";
pub const NAME_KEY: &str = "nook.name.v1";
pub const MADE_UP_NAME_KEY: &str = "nook.name.auto.v1";

static IDENTITY: Lazy<Mutex<Option<Arc<Identity>>>> = Lazy::new(|| Mutex::new(None));

/// This device's key, made the first time.
pub fn identity() -> Arc<Identity> {
    let mut held = IDENTITY.lock();
    if let Some(identity) = held.as_ref() {
        return identity.clone();
    }
    let stored = store().get(PRIV_KEY).unwrap_or_default();
    let identity = match Identity::from_secret(&stored) {
        Some(identity) => identity,
        None => {
            let fresh = Identity::generate();
            store().set(PRIV_KEY, &fresh.secret_hex());
            fresh
        }
    };
    *held = Some(identity.clone());
    identity
}

/// The name this person goes by. A made-up one until they pick their own.
pub fn display_name() -> String {
    let saved = clean_name(&store().get(NAME_KEY).unwrap_or_default());
    if !saved.is_empty() {
        return saved;
    }
    let fresh = silly_name();
    store().set(NAME_KEY, &fresh);
    store().set(MADE_UP_NAME_KEY, &fresh);
    fresh
}

pub fn name_chosen() -> bool {
    let name = clean_name(&store().get(NAME_KEY).unwrap_or_default());
    !name.is_empty() && Some(&name) != store().get(MADE_UP_NAME_KEY).as_ref()
}

pub fn save_display_name(name: &str) {
    let clean = clean_name(name);
    if clean.is_empty() {
        return;
    }
    store().set(NAME_KEY, &clean);
    store().remove(MADE_UP_NAME_KEY);
}

pub fn secret_for_linking() -> String {
    store().get(PRIV_KEY).filter(|s| is_hex(s, 64)).unwrap_or_default()
}

/// Takes the key of another device of this person's.
pub fn take_identity(secret: &str) -> bool {
    let Some(identity) = Identity::from_secret(secret) else { return false };
    store().set(PRIV_KEY, secret);
    *IDENTITY.lock() = Some(identity);
    true
}

/// A log out: everything kept goes, the key first among it, so the next start is a first start.
pub fn forget_everything(keep: &[&str]) {
    store().clear_except(keep);
    *IDENTITY.lock() = None;
}
