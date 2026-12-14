//! The sealed files of each space, by their SHA-256, under NOOK_FILES/<space>/<id>.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use hyper::header::{self, HeaderMap};
use parking_lot::Mutex;
use ring::digest;
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::watch;
use tokio_postgres::types::Type;
use tokio_util::io::ReaderStream;

use crate::cluster::ask;
use crate::config::CONFIG;
use crate::db::db;
use crate::http::{answer, full, header as text_header, refuse, Answer, Fail, BODY_IDLE};
use crate::util::{hex, is_hash, is_id, random};

const CHUNK: usize = 128 * 1024;

fn path_of(room: &str, id: &str) -> PathBuf {
    CONFIG.files.join(room).join(id)
}

async fn size_of(room: &str, id: &str) -> Option<u64> {
    fs::metadata(path_of(room, id)).await.ok().map(|m| m.len())
}

async fn held_by(room: &str) -> Result<u64, Fail> {
    let rows = db()
        .await?
        .query_typed("select coalesce(sum(size), 0)::bigint as bytes from files where room = $1", &[(&room, Type::TEXT)])
        .await?;
    Ok(rows[0].get::<_, i64>(0).max(0) as u64)
}

fn too_big() -> Fail {
    refuse(413, "too_large", format!("A file may be at most {} MB on this server.", CONFIG.max_file_bytes / 1024 / 1024))
}

fn space_full() -> Fail {
    refuse(507, "space_full", "This space has used all the room this server gives it for files.")
}

/// A file on its way in. Unless it is put in its place, it is taken away again.
struct Incoming(PathBuf);

impl Incoming {
    async fn new() -> Result<Incoming, Fail> {
        let dir = CONFIG.files.join("incoming");
        fs::create_dir_all(&dir).await?;
        Ok(Incoming(dir.join(hex(&random::<12>()))))
    }
}

/// Files that were on their way in when the server stopped: nobody finishes them.
pub async fn clear_incoming() {
    let _ = fs::remove_dir_all(CONFIG.files.join("incoming")).await;
}

/// Has the database know of a file in its place, for the peers and for the space's limit.
async fn note(room: &str, kept: &Kept) -> Result<(), Fail> {
    db().await?
        .query_typed(
            "insert into files (room, id, size) values ($1, $2, $3) on conflict do nothing",
            &[(&room, Type::TEXT), (&kept.id, Type::TEXT), (&(kept.size as i64), Type::INT8)],
        )
        .await?;
    Ok(())
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // Once it has been put in its place there is nothing here to remove.
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Serialize)]
pub struct Kept {
    pub id: String,
    pub size: u64,
}

async fn receive<S, E>(source: S, to: &Path) -> Result<Kept, Fail>
where
    S: Stream<Item = Result<Bytes, E>>,
{
    tokio::pin!(source);
    let mut file = BufWriter::with_capacity(CHUNK, fs::File::create(to).await?);
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut size = 0u64;
    loop {
        let chunk = match tokio::time::timeout(BODY_IDLE, source.next()).await {
            Ok(None) => break,
            Ok(Some(Ok(chunk))) => chunk,
            _ => return Err(refuse(400, "upload_failed", "The upload did not arrive whole.")),
        };
        size += chunk.len() as u64;
        if size > CONFIG.max_file_bytes {
            return Err(too_big());
        }
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(Kept { id: hex(hash.finish().as_ref()), size })
}

/// Keeps what comes from `source`, which says it is `declared` bytes, or 0. A file from a peer
/// must be the one that was asked for.
pub async fn keep<S, E>(room: &str, declared: u64, source: S, expected: Option<&str>) -> Result<Kept, Fail>
where
    S: Stream<Item = Result<Bytes, E>>,
{
    if declared > CONFIG.max_file_bytes {
        return Err(too_big());
    }
    if declared > 0 && held_by(room).await? + declared > CONFIG.max_room_file_bytes {
        return Err(space_full());
    }
    let incoming = Incoming::new().await?;
    let kept = receive(source, &incoming.0).await?;
    if kept.size == 0 {
        return Err(refuse(400, "empty", "That file is empty."));
    }
    if let Some(expected) = expected.filter(|e| *e != kept.id) {
        return Err(Fail::Other(format!("a file sent on as {} was really {}", &expected[..12], &kept.id[..12])));
    }
    if size_of(room, &kept.id).await.is_some() {
        // It may have been put in its place while the database was away.
        note(room, &kept).await?;
        return Ok(kept);
    }
    if held_by(room).await? + kept.size > CONFIG.max_room_file_bytes {
        return Err(space_full());
    }
    // From here on it ends, whether or not whoever sent it still waits: a file in its place that
    // the database does not know would never reach the peers.
    let room = room.to_string();
    tokio::spawn(async move {
        let place = path_of(&room, &kept.id);
        fs::create_dir_all(CONFIG.files.join(&room)).await?;
        fs::rename(&incoming.0, &place).await?;
        note(&room, &kept).await?;
        Ok(kept)
    })
    .await?
}

#[derive(Debug, PartialEq)]
enum Part {
    Whole,
    /// From the first byte to the last, both in it.
    Some(u64, u64),
    Outside,
}

/// One range, so a video can be read a piece at a time and jumped about in. Anything else that a
/// Range header can say is answered with the whole file.
fn part_of(range: Option<&str>, size: u64) -> Part {
    let Some((first, last)) = range.and_then(|r| r.trim().strip_prefix("bytes=")).and_then(|r| r.split_once('-')) else {
        return Part::Whole;
    };
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if !digits(first) || !digits(last) || (first.is_empty() && last.is_empty()) {
        return Part::Whole;
    }
    let number = |t: &str| t.parse::<u64>().unwrap_or(u64::MAX);
    let (start, end) = match (first, last) {
        ("", last) => (size.saturating_sub(number(last)), size.saturating_sub(1)),
        (first, "") => (number(first), size.saturating_sub(1)),
        (first, last) => (number(first), number(last).min(size.saturating_sub(1))),
    };
    if start >= size || end < start {
        Part::Outside
    } else {
        Part::Some(start, end)
    }
}

pub async fn send(headers: &HeaderMap, origin: Option<&str>, room: &str, id: &str) -> Result<Answer, Fail> {
    let mut size = size_of(room, id).await;
    // A peer asking is never sent on to the peers: two servers that both lack a file would ask
    // each other for it for ever. Anybody may say they are a peer; that only spares this server work.
    let from_a_peer = headers.contains_key(header::AUTHORIZATION) || headers.contains_key("x-nook-peer");
    if size.is_none() && !from_a_peer && from_peers(room, id).await {
        size = size_of(room, id).await;
    }
    let size = size.ok_or_else(|| refuse(404, "not_found", "There is no such file here."))?;
    let part = part_of(text_header(headers, "range"), size);
    let (status, start, length, range) = match part {
        Part::Whole => (200, 0, size, None),
        Part::Some(start, end) => (206, start, end - start + 1, Some(format!("bytes {start}-{end}/{size}"))),
        Part::Outside => (416, 0, 0, Some(format!("bytes */{size}"))),
    };
    let body = if length == 0 {
        full("")
    } else {
        let mut file = fs::File::open(path_of(room, id)).await?;
        if start > 0 {
            file.seek(std::io::SeekFrom::Start(start)).await?;
        }
        StreamBody::new(ReaderStream::with_capacity(file.take(length), CHUNK).map_ok(Frame::data)).boxed_unsync()
    };
    let length = length.to_string();
    let mut sent = vec![
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::ACCEPT_RANGES, "bytes"),
        (header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
        (header::CONTENT_LENGTH, length.as_str()),
    ];
    if let Some(range) = &range {
        sent.push((header::CONTENT_RANGE, range));
    }
    Ok(answer(status, origin, &sent, body))
}

/// Fetches from the peers at once, for the whole server: anybody can ask for a file that is nowhere.
const MAX_PEER_FETCHES: usize = 8;
static FETCHING: LazyLock<Mutex<HashMap<String, watch::Receiver<Option<bool>>>>> = LazyLock::new(Default::default);

/// Whether a peer had the file, and it is here now. Many asking for one file wait on one fetch.
async fn from_peers(room: &str, id: &str) -> bool {
    if CONFIG.peers.is_empty() {
        return false;
    }
    let key = format!("{room}/{id}");
    let mut fetch = {
        let mut fetching = FETCHING.lock();
        match fetching.get(&key) {
            Some(held) => held.clone(),
            None if fetching.len() >= MAX_PEER_FETCHES => return false,
            None => {
                let (done, fetch) = watch::channel(None);
                fetching.insert(key.clone(), fetch.clone());
                let (room, id) = (room.to_string(), id.to_string());
                tokio::spawn(async move {
                    let mut got = false;
                    for peer in &CONFIG.peers {
                        // One that is down or lacks it: try the next.
                        if matches!(fetch_from(peer, &room, &id).await, Ok(true)) {
                            got = true;
                            break;
                        }
                    }
                    FETCHING.lock().remove(&key);
                    done.send_replace(Some(got));
                });
                fetch
            }
        }
    };
    let got = fetch.wait_for(Option::is_some).await.map(|got| *got == Some(true));
    got.unwrap_or(false)
}

async fn fetch_from(peer: &str, room: &str, id: &str) -> Result<bool, Fail> {
    let whole = Duration::from_secs(120);
    let res = ask(peer, &format!("/api/v1/spaces/{room}/files/{id}"), whole).send().await?;
    if !res.status().is_success() {
        return Ok(false);
    }
    let declared = res.content_length().unwrap_or(0);
    keep(room, declared, res.bytes_stream(), Some(id)).await?;
    Ok(true)
}

#[derive(Serialize, Deserialize)]
pub struct Named {
    room: String,
    id: String,
    size: i64,
    change: i64,
}

#[derive(Serialize, Deserialize)]
pub struct FilePage {
    files: Vec<Named>,
    at: i64,
}

pub async fn files_for(after: i64) -> Result<FilePage, Fail> {
    let rows = db()
        .await?
        .query_typed("select room, id, size, change from files where change > $1 order by change limit 200", &[(&after, Type::INT8)])
        .await?;
    let files: Vec<Named> = rows.iter().map(|r| Named { room: r.get(0), id: r.get(1), size: r.get(2), change: r.get(3) }).collect();
    let at = files.last().map_or(after, |f| f.change);
    Ok(FilePage { files, at })
}

/// Brings every file a peer has that is not here, in order, remembering each place with `remember`.
pub async fn pull_files<F>(peer: &str, mut after: i64, remember: impl Fn(i64) -> F) -> Result<(), Fail>
where
    F: std::future::Future<Output = Result<(), Fail>>,
{
    loop {
        let path = format!("/api/v1/cluster/files?after={after}");
        let page: FilePage = ask(peer, &path, Duration::from_secs(15)).send().await?.error_for_status()?.json().await?;
        if page.files.is_empty() {
            return Ok(());
        }
        for file in page.files {
            // What a peer names becomes a path here, so it has the shape this server's own routes check.
            if is_id(&file.room) && is_hash(&file.id) {
                // Stop at the first that will not come, so it is retried, not skipped.
                if size_of(&file.room, &file.id).await.is_none() && !fetch_from(peer, &file.room, &file.id).await? {
                    return Ok(());
                }
                remember(file.change).await?;
            }
            after = file.change;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_one_part() {
        assert_eq!(part_of(None, 100), Part::Whole);
        assert_eq!(part_of(Some("bytes=0-9"), 100), Part::Some(0, 9));
        assert_eq!(part_of(Some("bytes=90-"), 100), Part::Some(90, 99));
        assert_eq!(part_of(Some("bytes=90-5000"), 100), Part::Some(90, 99));
        assert_eq!(part_of(Some("bytes=-10"), 100), Part::Some(90, 99));
        assert_eq!(part_of(Some("bytes=-1000"), 100), Part::Some(0, 99));
        assert_eq!(part_of(Some("bytes=-0"), 100), Part::Outside);
        assert_eq!(part_of(Some("bytes=100-"), 100), Part::Outside);
        assert_eq!(part_of(Some("bytes=9-3"), 100), Part::Outside);
        assert_eq!(part_of(Some("bytes=99999999999999999999999-"), 100), Part::Outside);
        for odd in ["bytes=-", "bytes=1-2,4-5", "items=0-9", "bytes=a-b", ""] {
            assert_eq!(part_of(Some(odd), 100), Part::Whole, "{odd}");
        }
    }
}
