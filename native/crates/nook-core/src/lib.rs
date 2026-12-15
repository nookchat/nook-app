//! Nook without a screen: who you are, the spaces you are in, and how they reach a server.
//! The desktop app draws what this holds. It speaks the same wire format as the web client in
//! `src/`, so both can be in one space at once.

pub mod book;
pub mod bus;
pub mod bytes;
pub mod clean;
pub mod cluster;
pub mod connection;
pub mod crypto;
pub mod envelope;
pub mod files;
pub mod gifs;
pub mod identity;
pub mod import;
pub mod js;
pub mod keys;
pub mod link;
pub mod log;
pub mod me;
pub mod mesh;
pub mod note_text;
pub mod notice;
pub mod pictures;
pub mod prefs;
pub mod registry;
pub mod room;
pub mod room_chat;
pub mod rt;
pub mod server;
pub mod space;
pub mod store;
pub mod templates;
pub mod text_merge;
pub mod vault;
pub mod words;
