//! What is kept: the sealed lines of each space, who may write to it, and each person's record.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::LazyLock;

use futures_util::future::try_join;
use parking_lot::Mutex;
use tokio::sync::{watch, Mutex as Turn};
use tokio_postgres::types::Type;

use crate::config::CONFIG;
use crate::db::db;
use crate::http::Fail;
use crate::js::len16;
use crate::sockets;
use crate::util::{now_ms, same, sha256};

/// Double the client's sealed event cap (MAX_BODY in src/store/log.ts). Counted as the client
/// counts, in UTF-16 units, as every length here is.
pub const MAX_LINE: usize = 128 * 1024;
pub const MAX_PERSON: usize = 512 * 1024;
pub const PAGE_LINES: i64 = 1000;
const PAGE_BYTES: i64 = 4 * 1024 * 1024;
pub const MAX_PAGE_LINES: i64 = 5000;
const WRITE_LOCK: i64 = 7418;
const MAX_CLAIMS_HELD: usize = 100_000;

pub fn fits(text: &str, most: usize) -> bool {
    text.len() <= most || len16(text) <= most
}

pub fn is_line(text: &str) -> bool {
    // Postgres keeps no text with a zero in it.
    !text.is_empty() && fits(text, MAX_LINE) && !text.contains('\0')
}

static CLAIMS: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Default::default);

/// Whether this token writes to the space. The first one to ask claims it.
pub async fn may_write(room: &str, token: Option<&str>) -> Result<bool, Fail> {
    let Some(token) = token.filter(|t| !t.is_empty() && fits(t, 256)) else { return Ok(false) };
    let hash = sha256(token.as_bytes());
    if let Some(held) = CLAIMS.lock().get(room) {
        return Ok(same(held, &hash));
    }
    let rows = db()
        .await?
        .query_typed(
            "insert into rooms (room, token_hash) values ($1, $2)
             on conflict (room) do update set token_hash = coalesce(rooms.token_hash, excluded.token_hash)
             returning token_hash",
            &[(&room, Type::TEXT), (&hash, Type::BYTEA)],
        )
        .await?;
    let held: Vec<u8> = rows[0].try_get(0)?;
    let ours = same(&held, &hash);
    let mut claims = CLAIMS.lock();
    if claims.len() >= MAX_CLAIMS_HELD {
        claims.clear();
    }
    claims.insert(room.to_string(), held);
    Ok(ours)
}

pub async fn take_claim(room: &str, token_hash: &[u8]) -> Result<(), Fail> {
    db().await?
        .query_typed(
            "insert into rooms (room, token_hash) values ($1, $2)
             on conflict (room) do update set token_hash = coalesce(rooms.token_hash, excluded.token_hash)",
            &[(&room, Type::TEXT), (&token_hash, Type::BYTEA)],
        )
        .await?;
    CLAIMS.lock().remove(room);
    Ok(())
}

/// Counts the writes that kept something new, for whoever waits for one.
static KEPT: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn kept() -> watch::Receiver<u64> {
    KEPT.subscribe()
}

/// The lines that were new, in order, and the place of the last.
#[derive(Default)]
pub struct Fresh {
    pub count: usize,
    pub last: Option<i64>,
}

/// One write at a time here. Every writer, of every process, takes the same lock in the database,
/// so the rest would only sit on connections that reads could use.
static WRITING: Turn<()> = Turn::const_new(());

/// Waits for the write that is going on, when the server stops.
pub async fn finish() {
    let _turn = WRITING.lock().await;
}

/// Keeps lines, and tells the sockets in the space about the new ones. Once it
/// has begun it ends, whether or not whoever asked still waits.
pub async fn append(room: &str, lines: Vec<String>, origin: &str) -> Result<Fresh, Fail> {
    if lines.is_empty() {
        return Ok(Fresh::default());
    }
    let (room, origin) = (room.to_string(), origin.to_string());
    tokio::spawn(async move { append_now(&room, &lines, &origin).await }).await?
}

async fn append_now(room: &str, lines: &[String], origin: &str) -> Result<Fresh, Fail> {
    let hashes: Vec<Vec<u8>> = lines.iter().map(|l| sha256(l.as_bytes())).collect();
    let _turn = WRITING.lock().await;
    let mut client = db().await?;
    let tx = client.transaction().await?;
    // One writer across every room and process, so seq order is commit order.
    tx.batch_execute(&format!("select pg_advisory_xact_lock({WRITE_LOCK})")).await?;
    // Sent together: the database takes them in this order.
    let (_, mut rows) = try_join(
        tx.query_typed("insert into rooms (room) values ($1) on conflict do nothing", &[(&room, Type::TEXT)]),
        tx.query_typed(
            "insert into lines (room, hash, body, origin)
             select $1, h, b, $4 from unnest($2::bytea[], $3::text[]) with ordinality as t (h, b, n)
             order by n
             on conflict (room, hash) do nothing
             returning seq, body",
            &[(&room, Type::TEXT), (&hashes, Type::BYTEA_ARRAY), (&lines, Type::TEXT_ARRAY), (&origin, Type::TEXT)],
        ),
    )
    .await?;
    rows.sort_by_key(|r| r.get::<_, i64>(0));
    if rows.is_empty() {
        tx.commit().await?;
        return Ok(Fresh::default());
    }
    let added: i64 = rows.iter().map(|r| r.get::<_, &str>(1).len() as i64).sum();
    let size = tx
        .query_typed(
            "update rooms set bytes = bytes + $2 where room = $1 returning bytes",
            &[(&room, Type::TEXT), (&added, Type::INT8)],
        )
        .await?;
    if size.first().is_some_and(|r| r.get::<_, i64>(0) > CONFIG.max_room_bytes) {
        trim_oldest_half(&tx, room).await?;
    }
    tx.commit().await?;
    drop(client);

    let last: i64 = rows[rows.len() - 1].get(0);
    let bodies: Vec<&str> = rows.iter().map(|r| r.get(1)).collect();
    sockets::told(room, last, &bodies);
    KEPT.send_modify(|n| *n += 1);
    Ok(Fresh { count: rows.len(), last: Some(last) })
}

async fn trim_oldest_half(tx: &deadpool_postgres::Transaction<'_>, room: &str) -> Result<(), Fail> {
    let rows = tx
        .query_typed(
            "select seq from lines where room = $1 order by seq
             offset (select count(*) / 2 from lines where room = $1) limit 1",
            &[(&room, Type::TEXT)],
        )
        .await?;
    let Some(row) = rows.first() else { return Ok(()) };
    let seq: i64 = row.get(0);
    tx.query_typed("delete from lines where room = $1 and seq < $2", &[(&room, Type::TEXT), (&seq, Type::INT8)]).await?;
    tx.query_typed(
        "update rooms set bytes = (select coalesce(sum(octet_length(body)), 0) from lines where room = $1)
         where room = $1",
        &[(&room, Type::TEXT)],
    )
    .await?;
    println!("[nook] trimmed {room}: the oldest half went");
    Ok(())
}

pub struct Page {
    pub at: i64,
    pub lines: Vec<String>,
    pub more: bool,
}

/// A page of a space's lines after a place: so many lines, and so many bytes, at most.
pub async fn since(room: &str, after: i64, limit: i64, most: i64) -> Result<Page, Fail> {
    let take = if limit == 0 { PAGE_LINES } else { limit }.min(most).max(1);
    // The database stops at the page's bytes, so a room of big lines never comes into memory whole.
    // The first line past them still comes, so the loop below knows there is more.
    let rows = db()
        .await?
        .query_typed(
            "select seq, body from (
               select seq, body, sum(octet_length(body)) over (order by seq rows unbounded preceding) as run
               from lines where room = $1 and seq > $2 order by seq limit $3
             ) page where run - octet_length(body) <= $4 order by seq",
            &[(&room, Type::TEXT), (&after, Type::INT8), (&(take + 1), Type::INT8), (&PAGE_BYTES, Type::INT8)],
        )
        .await?;
    let mut page = Page { at: after, lines: Vec::with_capacity(rows.len()), more: rows.len() as i64 > take };
    let mut bytes = 0;
    for row in rows.iter().take(take as usize) {
        let body: &str = row.get(1);
        bytes += len16(body) as i64;
        if bytes > PAGE_BYTES && !page.lines.is_empty() {
            page.more = true;
            break;
        }
        page.lines.push(body.to_string());
        page.at = row.get(0);
    }
    Ok(page)
}

pub async fn newest(room: &str) -> Result<i64, Fail> {
    let rows = db().await?.query_typed("select coalesce(max(seq), 0) as at from lines where room = $1", &[(&room, Type::TEXT)]).await?;
    Ok(rows[0].get(0))
}

pub struct Person {
    pub blob: Option<String>,
    pub updated: i64,
}

pub async fn person(id: &str) -> Result<Person, Fail> {
    let rows = db().await?.query_typed("select blob, updated from people where id = $1", &[(&id, Type::TEXT)]).await?;
    Ok(rows.first().map_or(Person { blob: None, updated: 0 }, |r| Person { blob: r.get(0), updated: r.get(1) }))
}

/// Turns for writing a record: two writes to one take theirs one after the other.
static PEOPLE: [Turn<()>; 64] = [const { Turn::const_new(()) }; 64];

async fn turn_for(id: &str) -> tokio::sync::MutexGuard<'static, ()> {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    PEOPLE[hasher.finish() as usize % PEOPLE.len()].lock().await
}

/// Keeps a record, or says the token is not the one it was claimed with. The newest `updated`
/// wins, so two servers that each took a write agree on one.
pub async fn put_person(id: &str, token: &str, blob: &str) -> Result<bool, Fail> {
    let mut updated = now_ms();
    let hash = sha256(token.as_bytes());
    let _turn = turn_for(id).await;
    let client = db().await?;
    let rows = client.query_typed("select token_hash, updated from people where id = $1", &[(&id, Type::TEXT)]).await?;
    if let Some(row) = rows.first() {
        if !same(row.get(0), &hash) {
            return Ok(false);
        }
        // The newest wins even when the one held came from a peer whose clock is ahead.
        updated = updated.max(row.get::<_, i64>(1) + 1);
        client
            .query_typed(
                "update people set blob = $2, updated = $3, change = nextval('people_change_seq') where id = $1",
                &[(&id, Type::TEXT), (&blob, Type::TEXT), (&updated, Type::INT8)],
            )
            .await?;
        return Ok(true);
    }
    client
        .query_typed(
            "insert into people (id, token_hash, blob, updated) values ($1, $2, $3, $4) on conflict do nothing",
            &[(&id, Type::TEXT), (&hash, Type::BYTEA), (&blob, Type::TEXT), (&updated, Type::INT8)],
        )
        .await?;
    Ok(true)
}

/// Keeps a record another server has, when it is newer and was claimed with the same token.
pub async fn take_person(id: &str, token_hash: &[u8], blob: &str, updated: i64) -> Result<(), Fail> {
    let _turn = turn_for(id).await;
    db().await?
        .query_typed(
            "insert into people (id, token_hash, blob, updated) values ($1, $2, $3, $4)
             on conflict (id) do update set blob = excluded.blob, updated = excluded.updated,
               change = nextval('people_change_seq')
             where people.updated < excluded.updated and people.token_hash = excluded.token_hash",
            &[(&id, Type::TEXT), (&token_hash, Type::BYTEA), (&blob, Type::TEXT), (&updated, Type::INT8)],
        )
        .await?;
    Ok(())
}
