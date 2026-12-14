//! Files in a space: fetched from the server, opened with the key the message carries, and kept
//! sealed on this device so the next time opens at once. Link cards come from the server too.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};

use crate::cluster::{answered, ask_with, endpoints, http, Ask};

const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
/// Files bigger than this are not kept on this device.
const KEEP_MOST_BYTES: u64 = 100 * 1024 * 1024;
/// How long a server has to begin sending a file: it may have to get it from another one first.
const START: Duration = Duration::from_secs(60);
/// A file may take as long as it takes, but not stand still for longer than this.
const STILL: Duration = Duration::from_secs(30);

/// Told how far a file has come: the bytes so far, and all of them, 0 until that is known.
pub type Told = Arc<dyn Fn(u64, u64) + Send + Sync>;

fn nobody() -> Told {
    Arc::new(|_, _| {})
}

/// An answer's bytes as they come, up to a most.
async fn read_body(mut res: reqwest::Response, most: u64, told: &Told) -> Result<Vec<u8>, String> {
    let total = res.content_length().unwrap_or(0);
    if total > most {
        return Err("Too big.".into());
    }
    told(0, total);
    let mut out = Vec::new();
    loop {
        let piece = tokio::time::timeout(STILL, res.chunk()).await.map_err(|_| "The connection stopped partway.".to_string())?;
        match piece.map_err(|_| "The connection dropped partway.".to_string())? {
            Some(piece) => out.extend_from_slice(&piece),
            None => return Ok(out),
        }
        if out.len() as u64 > most {
            return Err("Too big.".into());
        }
        told(out.len() as u64, total);
    }
}

/// A sealed file from one server. None when that server cannot say, and another may.
async fn fetch_from(base: &str, room: &str, id: &str, told: &Told) -> Option<Result<Vec<u8>, String>> {
    let asked = http().get(format!("{base}/api/v1/spaces/{room}/files/{id}")).send();
    let res = tokio::time::timeout(START, asked).await.ok()?.ok()?;
    let status = res.status().as_u16();
    Some(match status {
        200..=299 => read_body(res, u64::MAX, told).await,
        404 => Err("That file is not on the server.".into()),
        500.. if status != 501 => return None,
        _ => Err(format!("The server said {status}.")),
    })
}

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
    open_file_with(server, room, id, key, size, chunk, nobody()).await
}

/// The same, saying how far it has come. Nothing is said for a file kept here.
pub async fn open_file_with(server: &str, room: &str, id: &str, key: &str, size: u64, chunk: Option<u32>, told: Told) -> Result<Vec<u8>, String> {
    let kept = kept_path(id);
    if let Some(path) = &kept {
        if let Ok(sealed) = tokio::fs::read(path).await {
            if let Some(plain) = open_sealed(key, &sealed, size, chunk) {
                return Ok(plain);
            }
        }
    }
    told(0, 0);
    let mut sealed = Err("No server answered.".to_string());
    for base in endpoints(server) {
        if let Some(got) = fetch_from(&base, room, id, &told).await {
            answered(server, &base);
            sealed = got;
            break;
        }
    }
    let sealed = sealed?;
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
    fetch_bytes_with(url, most, nobody()).await
}

pub async fn fetch_bytes_with(url: &str, most: usize, told: Told) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Not a web address.".into());
    }
    told(0, 0);
    let res = tokio::time::timeout(STILL, http().get(url).send()).await.map_err(|_| "The site did not answer.".to_string())?.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("The site said {}.", res.status().as_u16()));
    }
    read_body(res, most as u64, &told).await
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

/// How much goes to the connection at a time, and so how often it is said how far it has come.
const PIECE_BYTES: usize = 64 * 1024;

/// Sealed bytes up to the server, which answers with their id. Tries each of the cluster's servers.
async fn upload(server: &str, room: &str, write: &str, sealed: Arc<Vec<u8>>, told: &Told) -> Result<String, String> {
    for base in endpoints(server) {
        if let Some(said) = upload_to(&base, room, write, sealed.clone(), told).await {
            answered(server, &base);
            return said;
        }
    }
    Err("The server could not be reached.".into())
}

/// The bytes to one server. None when it did not take them, and another may.
async fn upload_to(base: &str, room: &str, write: &str, sealed: Arc<Vec<u8>>, told: &Told) -> Option<Result<String, String>> {
    let total = sealed.len();
    told(0, total as u64);
    let on_the_way = told.clone();
    let pieces = (0..total.div_ceil(PIECE_BYTES)).map(move |i| {
        let end = ((i + 1) * PIECE_BYTES).min(total);
        on_the_way(end as u64, total as u64);
        Ok::<_, std::io::Error>(sealed[i * PIECE_BYTES..end].to_vec())
    });
    let res = http()
        .post(format!("{base}/api/v1/spaces/{room}/files"))
        .timeout(Duration::from_millis(SEND_MS))
        .header("content-type", "application/octet-stream")
        // Said, so the server can turn away what is too big before it comes.
        .header("content-length", total)
        .header("x-nook-write", write)
        .body(reqwest::Body::wrap_stream(futures_util::stream::iter(pieces)))
        .send()
        .await
        .ok()?;
    let status = res.status().as_u16();
    // 507 is an answer: the space is full.
    if status >= 500 && status != 501 && status != 507 {
        return None;
    }
    let body: serde_json::Value = res.json().await.unwrap_or_default();
    if status == 200 {
        if let Some(id) = body.get("id").and_then(|v| v.as_str()) {
            return Some(Ok(id.to_string()));
        }
    }
    let said = body.pointer("/error/message").and_then(|v| v.as_str());
    Some(Err(match said {
        Some(m) => m.to_string(),
        None if (400..500).contains(&status) || status == 507 => "The server would not take that file.".into(),
        None => format!("The server said {status}."),
    }))
}

/// A file, sealed and sent: what goes in the message. `w` and `h` for a picture or a video.
pub async fn send_file(server: &str, room: &str, write: &str, name: &str, mime: &str, plain: Vec<u8>, size: Option<(u32, u32)>) -> Result<crate::clean::Attachment, String> {
    send_file_with(server, room, write, name, mime, Arc::new(plain), size, nobody()).await
}

/// The same, saying how far it has come once it is sealed.
#[allow(clippy::too_many_arguments)]
pub async fn send_file_with(server: &str, room: &str, write: &str, name: &str, mime: &str, plain: Arc<Vec<u8>>, size: Option<(u32, u32)>, told: Told) -> Result<crate::clean::Attachment, String> {
    use rand::RngCore;
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    let len = plain.len() as u64;
    let sealed = Arc::new(tokio::task::spawn_blocking(move || seal_pieces(&key, &plain)).await.map_err(|e| e.to_string())?);
    let id = upload(server, room, write, sealed.clone(), &told).await?;
    // Kept here, as what others send is, so it shows at once.
    if len <= KEEP_MOST_BYTES {
        if let Some(path) = kept_path(&id) {
            if let Some(dir) = path.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(path, sealed.as_slice()).await;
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

/// Against a small server here on this computer.
#[cfg(test)]
mod on_the_way {
    use super::*;
    use parking_lot::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type Said = Arc<Mutex<Vec<(u64, u64)>>>;

    fn listener() -> (Told, Said) {
        let said: Said = Default::default();
        let into = said.clone();
        (Arc::new(move |done, total| into.lock().push((done, total))), said)
    }

    /// Takes one request: its head, as much of the body as asked for, then answers.
    async fn server(read_body: bool, answer: Vec<u8>) -> (String, tokio::task::JoinHandle<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let work = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = vec![0u8; 65536];
            let head = loop {
                let n = socket.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                    break String::from_utf8_lossy(&got.drain(..at + 4).collect::<Vec<_>>()).to_lowercase();
                }
            };
            let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).and_then(|v| v.parse().ok()).unwrap_or(0);
            while read_body && got.len() < len {
                let n = socket.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            socket.write_all(&answer).await.unwrap();
            socket.flush().await.unwrap();
            // Time to read the answer before the connection goes.
            tokio::time::sleep(Duration::from_millis(200)).await;
            (head, got)
        });
        (base, work)
    }

    fn json(status: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[tokio::test]
    async fn a_file_going_up_says_how_far_it_is() {
        let sealed: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let (base, work) = server(true, json("200 OK", r#"{"id":"abc"}"#)).await;
        let (told, said) = listener();
        let id = upload_to(&base, "room", "proof", Arc::new(sealed.clone()), &told).await;
        assert_eq!(id, Some(Ok("abc".to_string())));
        let (head, got) = work.await.unwrap();
        assert!(head.contains("content-length: 1000000") && !head.contains("chunked"), "{head}");
        assert!(got == sealed, "the bytes arrive as they were");
        let said = said.lock();
        assert_eq!((said.first(), said.last()), (Some(&(0, 1_000_000)), Some(&(1_000_000, 1_000_000))));
        assert!(said.len() > 10 && said.windows(2).all(|w| w[0].0 <= w[1].0));
    }

    #[tokio::test]
    async fn a_server_that_turns_a_file_away_says_why() {
        let (told, _) = listener();
        let (base, _work) = server(true, json("413 Payload Too Large", r#"{"error":{"message":"That file is too big."}}"#)).await;
        assert_eq!(upload_to(&base, "room", "proof", Arc::new(vec![1; 5000]), &told).await, Some(Err("That file is too big.".into())));
        let (base, _work) = server(true, json("502 Bad Gateway", "{}")).await;
        assert_eq!(upload_to(&base, "room", "proof", Arc::new(vec![1; 5000]), &told).await, None);
    }

    #[tokio::test]
    async fn a_file_coming_down_says_how_far_it_is() {
        let file = vec![7u8; 500_000];
        let mut answer = b"HTTP/1.1 200 OK\r\ncontent-length: 500000\r\n\r\n".to_vec();
        answer.extend_from_slice(&file);
        let (base, _work) = server(false, answer).await;
        let (told, said) = listener();
        assert!(fetch_from(&base, "room", "id", &told).await == Some(Ok(file)));
        let said = said.lock();
        assert_eq!((said.first(), said.last()), (Some(&(0, 500_000)), Some(&(500_000, 500_000))));
    }

    #[tokio::test]
    async fn half_a_file_is_not_a_file() {
        let (told, _) = listener();
        let (base, _work) = server(false, b"HTTP/1.1 200 OK\r\ncontent-length: 500000\r\n\r\nshort".to_vec()).await;
        assert_eq!(fetch_from(&base, "room", "id", &told).await, Some(Err("The connection dropped partway.".into())));
        let (base, _work) = server(false, json("404 Not Found", "{}")).await;
        assert_eq!(fetch_from(&base, "room", "id", &told).await, Some(Err("That file is not on the server.".into())));
    }
}
