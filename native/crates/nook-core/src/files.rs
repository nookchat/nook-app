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
