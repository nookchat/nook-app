//! A space is a code. From it come the room's public id, the key its lines are sealed with, and
//! the proof a writer shows the server.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;

use crate::bytes::{random_bytes, to_hex};
use crate::cluster;
use crate::crypto::{sha256, AesKey};
use crate::server::{server_tag, server_url};

pub const CROCKFORD_BASE32: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH: usize = 12;
const GROUP_SIZE: usize = 4;
/// A 60-bit code is too weak alone against offline grinding, so it is stretched.
const PBKDF2_ROUNDS: u32 = 250_000;
const MAX_LINK_SERVERS: usize = 5;
const LOCKED_SUFFIX: &str = ".P";
const SERVER_SEPARATOR: char = '@';
/// Before the servers: the pass of an invite made after a ban.
const PASS_SEPARATOR: char = '~';
const PASS_LENGTH: usize = 16;

/// The home site. Every link people share points here.
pub const HOME: &str = "https://nookchat.app/";

/// Passes read from links, by the space's code, until the space takes them.
static PASSES: Lazy<Mutex<HashMap<String, String>>> = Lazy::new(Default::default);

pub(crate) fn random_code(len: usize) -> String {
    let alphabet = CROCKFORD_BASE32.as_bytes();
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let bytes: [u8; 16] = random_bytes();
        for b in bytes {
            if out.len() < len {
                // 256 is a multiple of 32, so masking a uniform byte stays unbiased.
                out.push(alphabet[(b & 31) as usize] as char);
            }
        }
    }
    out
}

pub fn new_pass() -> String {
    random_code(PASS_LENGTH)
}

/// The pass a link to this space brought, once.
pub fn take_pass(secret: &str) -> String {
    PASSES.lock().remove(secret).unwrap_or_default()
}

#[derive(Clone)]
pub struct Room {
    pub secret: String,
    pub id: String,
    pub key: AesKey,
    /// Proof for the server that a writer holds the code: the room id is public.
    pub write: String,
}

pub fn new_secret() -> String {
    random_code(CODE_LENGTH)
}

pub fn format_secret(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(GROUP_SIZE)
        .map(|c| String::from_utf8_lossy(c).to_string())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn parse_secret(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    if cleaned.chars().count() != CODE_LENGTH {
        return None;
    }
    if !cleaned.chars().all(|c| CROCKFORD_BASE32.contains(c)) {
        return None;
    }
    Some(cleaned)
}

pub fn new_peer_id() -> String {
    to_hex(&random_bytes::<6>())
}

/// Each value is a hash of the stretched bytes under its own label, so the public id reveals nothing.
fn labelled(stretched: &[u8], label: &str) -> [u8; 32] {
    let mut bytes = stretched.to_vec();
    bytes.extend(label.as_bytes());
    sha256(&bytes)
}

/// Slow on purpose (a quarter of a million rounds): call it off the thread that draws.
pub fn derive_room(secret: &str, password: &str) -> Option<Room> {
    let canonical = parse_secret(secret)?;
    static DERIVED: Lazy<Mutex<HashMap<String, Room>>> = Lazy::new(Default::default);
    let salted = if password.is_empty() { canonical.clone() } else { format!("{canonical}|{password}") };
    if let Some(held) = DERIVED.lock().get(&salted) {
        return Some(held.clone());
    }
    let mut stretched = [0u8; 32];
    pbkdf2_hmac::<Sha256>(salted.as_bytes(), b"nook-space-v3", PBKDF2_ROUNDS, &mut stretched);
    let id = to_hex(&labelled(&stretched, "topic"))[..32].to_string();
    let key = AesKey::new(&labelled(&stretched, "signal"))?;
    let write = to_hex(&labelled(&stretched, "archive"));
    let room = Room { secret: canonical, id, key, write };
    DERIVED.lock().insert(salted, room.clone());
    Some(room)
}

/// A link to one message. It carries no invite: it opens only for somebody already in the space.
pub fn message_link(room: &str, id: &str) -> String {
    format!("{HOME}?room={room}&m={}", urlencode(id))
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The space and message a link to a message names, or None when the address is not one of Nook's.
pub fn read_message_link(href: &str) -> Option<(String, String)> {
    let url = url::Url::parse(href).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    if host != "nookchat.app" && host != "www.nookchat.app" {
        return None;
    }
    let mut room = String::new();
    let mut m = String::new();
    for (k, v) in url.query_pairs() {
        if k == "room" && room.is_empty() {
            room = v.to_string();
        } else if k == "m" && m.is_empty() {
            m = v.to_string();
        }
    }
    let good_m = !m.is_empty() && m.len() <= 128 && m.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !crate::bytes::is_hex(&room, 32) || !good_m {
        return None;
    }
    Some((room, m))
}

pub fn room_link(secret: &str, locked: bool, server: &str, pass: &str) -> String {
    format!("{HOME}#{}", link_tail(secret, locked, server, pass))
}

fn link_tail(secret: &str, locked: bool, server: &str, pass: &str) -> String {
    let tags: Vec<String> = if server.is_empty() {
        vec![]
    } else {
        cluster::confirmed_endpoints(server)
            .into_iter()
            .take(MAX_LINK_SERVERS)
            .map(|u| server_tag(&u))
            .filter(|t| !t.is_empty())
            .collect()
    };
    let servers = if tags.is_empty() { String::new() } else { format!("{SERVER_SEPARATOR}{}", tags.join(",")) };
    format!(
        "{}{}{}{}",
        format_secret(secret),
        if locked { LOCKED_SUFFIX } else { "" },
        if pass.is_empty() { String::new() } else { format!("{PASS_SEPARATOR}{pass}") },
        servers
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkInfo {
    pub secret: String,
    pub locked: bool,
    /// None, not empty, when the link names no server: the device may know one.
    pub server: Option<String>,
}

fn percent_decode(tag: &str) -> String {
    let bytes = tag.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 0 && i + 2 <= bytes.len() - 1 + 0 {
            if let Ok(b) = u8::from_str_radix(&tag[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Reads what is pasted into Join: a whole link, the part after its `#`, or a bare code.
pub fn parse_link(raw: &str) -> Option<LinkInfo> {
    let mut trimmed = raw.trim();
    if let Some(at) = trimmed.find('#') {
        trimmed = &trimmed[at + 1..];
    }
    let at = trimmed.find(SERVER_SEPARATOR);
    let head = match at {
        Some(at) => &trimmed[..at],
        None => trimmed,
    };
    let tilde = head.find(PASS_SEPARATOR);
    let code = match tilde {
        Some(t) => &head[..t],
        None => head,
    };
    let pass = match tilde {
        Some(t) => head[t + 1..].to_uppercase(),
        None => String::new(),
    };
    let named: Vec<String> = match at {
        Some(at) => percent_decode(&trimmed[at + 1..]).split(',').map(server_url).collect(),
        None => vec![],
    };
    let server = named.first().cloned();
    if at.is_some() && server.as_deref().unwrap_or("").is_empty() {
        return None;
    }
    let locked = code.to_uppercase().ends_with(LOCKED_SUFFIX);
    let secret = parse_secret(if locked { &code[..code.len() - LOCKED_SUFFIX.len()] } else { code })?;
    if let Some(server) = &server {
        if named.len() > 1 {
            let others: Vec<String> = named[1..].iter().filter(|s| !s.is_empty()).cloned().collect();
            cluster::hint(server, &others);
        }
    }
    if pass.chars().count() == PASS_LENGTH && pass.chars().all(|c| CROCKFORD_BASE32.contains(c)) {
        PASSES.lock().insert(secret.clone(), pass);
    }
    Some(LinkInfo { secret, locked, server })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_parse_and_format() {
        assert_eq!(parse_secret("abcd-efgh-jkmn").as_deref(), Some("ABCDEFGHJKMN"));
        assert_eq!(parse_secret("OIL0-0000-0000").as_deref(), Some("011000000000"));
        assert_eq!(parse_secret("short"), None);
        assert_eq!(format_secret("ABCDEFGHJKMN"), "ABCD-EFGH-JKMN");
    }

    #[test]
    fn links_parse() {
        let link = parse_link("https://nookchat.app/#ABCD-EFGH-JKMN.P~0123456789ABCDEF@chat.example.com").unwrap();
        assert_eq!(link.secret, "ABCDEFGHJKMN");
        assert!(link.locked);
        assert_eq!(link.server.as_deref(), Some("https://chat.example.com"));
        assert_eq!(take_pass("ABCDEFGHJKMN"), "0123456789ABCDEF");
        assert_eq!(parse_link("ABCD-EFGH-JKMN").unwrap().server, None);
    }

    /// The same bytes the web client derives: PBKDF2-SHA256, then a hash per label.
    #[test]
    fn rooms_derive_the_same_every_time() {
        let a = derive_room("ABCD-EFGH-JKMN", "").unwrap();
        let b = derive_room("abcdefghjkmn", "").unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(a.write, b.write);
        assert_eq!(a.id.len(), 32);
        let locked = derive_room("ABCD-EFGH-JKMN", "pw").unwrap();
        assert_ne!(a.id, locked.id);
    }
}
