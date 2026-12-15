//! Small things used all over: hashes, hex, base64 as Node reads it, the time, shapes of ids.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD, URL_SAFE_NO_PAD};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine};
use ring::{digest, hmac};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn sha256(data: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, data).as_ref().to_vec()
}

pub fn sha1(data: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, data).as_ref().to_vec()
}

pub fn hmac_sha1(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key), data).as_ref().to_vec()
}

/// Whether two secrets are the same, in a time that does not tell how much of them is.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom;
    let mut out = [0u8; N];
    ring::rand::SystemRandom::new().fill(&mut out).expect("the system has random bytes");
    out
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A space, a link or a vault.
pub fn is_id(text: &str) -> bool {
    lower_hex(text, 32)
}

/// A person, a file, a message or a SHA-256.
pub fn is_hash(text: &str) -> bool {
    lower_hex(text, 64)
}

pub fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Base64 as `Buffer.from(text, 'base64url')` reads it: either alphabet, anything else skipped.
pub fn from_b64_loose(text: &str) -> Vec<u8> {
    const LOOSE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let mut clean: Vec<u8> = text
        .bytes()
        .take_while(|b| *b != b'=')
        .filter_map(|b| match b {
            b'+' => Some(b'-'),
            b'/' => Some(b'_'),
            b if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' => Some(b),
            _ => None,
        })
        .collect();
    // One letter over holds fewer than eight bits.
    if clean.len() % 4 == 1 {
        clean.pop();
    }
    LOOSE.decode(clean).unwrap_or_default()
}

/// `encodeURIComponent`.
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_read_as_node_reads_it() {
        assert_eq!(from_b64_loose("aGk"), b"hi");
        assert_eq!(from_b64_loose("aGk="), b"hi");
        assert_eq!(from_b64_loose("a G\nk"), b"hi");
        assert_eq!(from_b64_loose("-_-_"), from_b64_loose("+/+/"));
        // Bits left over at the end, and a letter too many.
        assert_eq!(from_b64_loose("aGl"), b"hi");
        assert_eq!(from_b64_loose("aGk0a"), from_b64_loose("aGk0"));
    }

    #[test]
    fn ids_have_one_shape() {
        assert!(is_id(&"a".repeat(32)));
        assert!(!is_id(&"A".repeat(32)));
        assert!(!is_id(&"a".repeat(33)));
        assert!(is_hash(&"0".repeat(64)));
        assert_eq!(from_hex("00ff"), Some(vec![0, 255]));
        assert_eq!(from_hex("0"), None);
    }

    #[test]
    fn a_component_is_escaped_as_a_browser_does() {
        assert_eq!(encode_component("https://a.test/é ?x=1&y='(z)'"), "https%3A%2F%2Fa.test%2F%C3%A9%20%3Fx%3D1%26y%3D'(z)'");
    }
}
