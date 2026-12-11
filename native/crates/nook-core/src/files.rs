//! Files in a space: fetched from the server, opened with the key the message carries, and kept
//! sealed on this device so the next time opens at once. Link cards come from the server too.

use std::path::PathBuf;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};

use crate::cluster::{ask_with, Ask};

const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
/// Files bigger than this are not kept on this device.
const KEEP_MOST_BYTES: u64 = 100 * 1024 * 1024;

fn kept_path(id: &str) -> Option<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    Some(crate::store::store().dir().join("files").join(id))
}

/// Whole files were sealed in one piece: an IV, then the box.
fn open_whole(cipher: &Aes256Gcm, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < IV_BYTES + TAG_BYTES {
        return None;
    }
    cipher.decrypt(Nonce::from_slice(&sealed[..IV_BYTES]), &sealed[IV_BYTES..]).ok()
}

/// Each piece's place, and whether it is the last, are bound in.
fn piece_label(index: u32, last: bool) -> [u8; 5] {
    let mut label = [0u8; 5];
    label[..4].copy_from_slice(&index.to_be_bytes());
    label[4] = u8::from(last);
    label
}

fn open_pieces(cipher: &Aes256Gcm, sealed: &[u8], size: u64, chunk: u32) -> Option<Vec<u8>> {
    let chunk = chunk.max(1) as u64;
    let count = size.div_ceil(chunk).max(1);
    let mut out = Vec::with_capacity(size as usize);
    let mut at = 0usize;
    for i in 0..count {
        let plain = if i < count - 1 { chunk } else { size - i * chunk } as usize;
        let end = at + IV_BYTES + plain + TAG_BYTES;
        if end > sealed.len() {
            return None;
        }
        let label = piece_label(i as u32, i == count - 1);
        let opened = cipher.decrypt(Nonce::from_slice(&sealed[at..at + IV_BYTES]), Payload { msg: &sealed[at + IV_BYTES..end], aad: &label }).ok()?;
        out.extend_from_slice(&opened);
        at = end;
    }
    Some(out)
}

/// Opens sealed bytes with the file's key, whole or in pieces.
pub fn open_sealed(key: &str, sealed: &[u8], size: u64, chunk: Option<u32>) -> Option<Vec<u8>> {
    let raw = crate::bytes::from_base64_url(key)?;
    let cipher = Aes256Gcm::new_from_slice(&raw).ok()?;
    match chunk {
        Some(c) if c > 0 => open_pieces(&cipher, sealed, size, c),
        _ => open_whole(&cipher, sealed),
    }
}

/// A file of a space, opened. From this device when it is kept here, else from the server.
pub async fn open_file(server: &str, room: &str, id: &str, key: &str, size: u64, chunk: Option<u32>) -> Result<Vec<u8>, String> {
    let kept = kept_path(id);
    if let Some(path) = &kept {
        if let Ok(sealed) = tokio::fs::read(path).await {
            if let Some(plain) = open_sealed(key, &sealed, size, chunk) {
                return Ok(plain);
            }
        }
    }
    let res = ask_with(server, &format!("/api/v1/spaces/{room}/files/{id}"), Ask { timeout: Duration::from_secs(180), ..Default::default() })
        .await
        .ok_or_else(|| "No server answered.".to_string())?;
    if res.status().as_u16() == 404 {
        return Err("That file is not on the server.".into());
    }
    if !res.status().is_success() {
        return Err(format!("The server said {}.", res.status().as_u16()));
    }
    let sealed = res.bytes().await.map_err(|e| e.to_string())?;
    let plain = open_sealed(key, &sealed, size, chunk).ok_or_else(|| "The file does not open.".to_string())?;
    if let Some(path) = kept {
        if (sealed.len() as u64) <= KEEP_MOST_BYTES {
            if let Some(dir) = path.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(path, &sealed).await;
        }
    }
    Ok(plain)
}

/// Bytes from the web: a link card's picture, a GIF, a favicon.
pub async fn fetch_bytes(url: &str, most: usize) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Not a web address.".into());
    }
    let res = crate::cluster::http().get(url).timeout(Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("The site said {}.", res.status().as_u16()));
    }
    if res.content_length().is_some_and(|n| n as usize > most) {
        return Err("Too big.".into());
    }
    let bytes = res.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > most {
        return Err("Too big.".into());
    }
    Ok(bytes.to_vec())
}

/// The card for a link, as the server reads the page.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LinkPreview {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub large: bool,
    #[serde(default)]
    pub colour: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub video: bool,
}

/// The server's card for a link, or None when the page has nothing to show.
pub async fn link_preview(server: &str, url: &str) -> Option<LinkPreview> {
    let path = format!("/api/v1/preview?url={}", url::form_urlencoded::byte_serialize(url.as_bytes()).collect::<String>());
    let res = ask_with(server, &path, Ask { timeout: Duration::from_secs(15), ..Default::default() }).await?;
    if !res.status().is_success() {
        return None;
    }
    let raw: serde_json::Value = res.json().await.ok()?;
    let mut card: LinkPreview = serde_json::from_value(clean_nulls(raw)).ok()?;
    if card.title.is_empty() && card.description.is_empty() && card.image.is_empty() {
        return None;
    }
    // Pictures come through the server that made the card, named by a path on it.
    let base = server.trim_end_matches('/');
    for field in [&mut card.image, &mut card.icon] {
        if field.starts_with("/api/") {
            *field = format!("{base}{field}");
        }
    }
    Some(card)
}

/// A JSON null reads as the field's default.
fn clean_nulls(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_pieces_and_whole() {
        let key = [7u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let plain: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        // In pieces of 300: four of them, the last 100 long.
        let mut sealed = Vec::new();
        for (i, piece) in plain.chunks(300).enumerate() {
            let iv = [i as u8; 12];
            let label = piece_label(i as u32, i == 3);
            sealed.extend_from_slice(&iv);
            sealed.extend(cipher.encrypt(Nonce::from_slice(&iv), Payload { msg: piece, aad: &label }).unwrap());
        }
        let text = crate::bytes::to_base64_url(&key);
        assert_eq!(open_sealed(&text, &sealed, 1000, Some(300)).unwrap(), plain);
        let iv = [9u8; 12];
        let mut whole = iv.to_vec();
        whole.extend(cipher.encrypt(Nonce::from_slice(&iv), plain.as_slice()).unwrap());
        assert_eq!(open_sealed(&text, &whole, 1000, None).unwrap(), plain);
    }
}

// ---------------------------------------------------------------------------------------------
// Sending: as the web app does it (src/net/files.ts). A new key for each file, the file sealed
// piece by piece, the sealed bytes to the server, which names them by their hash.

/// Plain bytes in each sealed piece.
pub const CHUNK_BYTES: u32 = 256 * 1024;
/// Sending gives up after this long.
const SEND_MS: u64 = 15 * 60 * 1000;

/// Each piece: a fresh IV, then the piece sealed with its place bound in.
pub fn seal_pieces(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    use rand::RngCore;
    let cipher = Aes256Gcm::new_from_slice(key).expect("a 32 byte key");
    let chunk = CHUNK_BYTES as usize;
    let count = plain.len().div_ceil(chunk).max(1);
    let mut out = Vec::with_capacity(plain.len() + count * (IV_BYTES + TAG_BYTES));
    for i in 0..count {
        let piece = &plain[(i * chunk).min(plain.len())..((i + 1) * chunk).min(plain.len())];
        let mut iv = [0u8; IV_BYTES];
        rand::thread_rng().fill_bytes(&mut iv);
        let label = piece_label(i as u32, i == count - 1);
        let sealed = cipher.encrypt(Nonce::from_slice(&iv), Payload { msg: piece, aad: &label }).expect("sealing never fails");
        out.extend_from_slice(&iv);
        out.extend_from_slice(&sealed);
    }
    out
}

/// Sealed bytes up to the server, which answers with their id. Tries each of the cluster's servers.
pub async fn upload(server: &str, room: &str, write: &str, sealed: Vec<u8>) -> Result<String, String> {
    let ask = Ask {
        method: reqwest::Method::POST,
        headers: vec![("content-type", "application/octet-stream".into()), ("x-nook-write", write.to_string())],
        body: Some(sealed),
        timeout: Duration::from_millis(SEND_MS),
    };
    let res = ask_with(server, &format!("/api/v1/spaces/{room}/files"), ask).await.ok_or("The server could not be reached.")?;
    let status = res.status().as_u16();
    let body: serde_json::Value = res.json().await.unwrap_or_default();
    if status == 200 {
        if let Some(id) = body.get("id").and_then(|v| v.as_str()) {
            return Ok(id.to_string());
        }
    }
    let said = body.pointer("/error/message").and_then(|v| v.as_str());
    Err(match said {
        Some(m) => m.to_string(),
        None if (400..500).contains(&status) || status == 507 => "The server would not take that file.".into(),
        None => format!("The server said {status}."),
    })
}

/// A file, sealed and sent: what goes in the message. `w` and `h` for a picture or a video.
pub async fn send_file(server: &str, room: &str, write: &str, name: &str, mime: &str, plain: Vec<u8>, size: Option<(u32, u32)>) -> Result<crate::clean::Attachment, String> {
    use rand::RngCore;
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    let len = plain.len() as u64;
    let sealed = tokio::task::spawn_blocking(move || seal_pieces(&key, &plain)).await.map_err(|e| e.to_string())?;
    let kept = sealed.clone();
    let id = upload(server, room, write, sealed).await?;
    // Kept here, as what others send is, so it shows at once.
    if len <= KEEP_MOST_BYTES {
        if let Some(path) = kept_path(&id) {
            if let Some(dir) = path.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(path, kept).await;
        }
    }
    Ok(crate::clean::Attachment {
        id,
        name: if name.is_empty() { "file".into() } else { name.to_string() },
        mime: if mime.is_empty() { "application/octet-stream".into() } else { mime.to_string() },
        size: len,
        key: crate::bytes::to_base64_url(&key),
        w: size.map(|s| s.0),
        h: size.map(|s| s.1),
        dur: None,
        thumb: None,
        poster: None,
        chunk: Some(CHUNK_BYTES),
    })
}

#[cfg(test)]
mod sending {
    use super::*;

    #[test]
    fn sealed_pieces_open_again() {
        let key = [7u8; 32];
        for len in [0usize, 10, CHUNK_BYTES as usize, CHUNK_BYTES as usize * 2 + 5] {
            let plain: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let sealed = seal_pieces(&key, &plain);
            let opened = open_sealed(&crate::bytes::to_base64_url(&key), &sealed, len as u64, Some(CHUNK_BYTES)).expect("opens");
            assert_eq!(opened, plain);
        }
    }
}
