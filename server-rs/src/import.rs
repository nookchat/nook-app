//! Moves the files an early Nook server kept its spaces in into the database, once.

use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::config::CONFIG;
use crate::db::db;
use crate::http::Fail;
use crate::js::number_of;
use crate::store::{append, take_claim, take_person};
use crate::util::{from_hex, is_hash, is_id, now_ms};

const MARK: &str = ".imported-to-postgres";
const BATCH: usize = 1000;

async fn names_in(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(mut entries) = fs::read_dir(dir).await else { return out };
    while let Ok(Some(entry)) = entries.next_entry().await {
        out.extend(entry.file_name().into_string().ok());
    }
    out
}

async fn token_in(path: &Path) -> Option<Vec<u8>> {
    let text = fs::read_to_string(path).await.ok()?;
    Some(text.trim()).filter(|t| is_hash(t)).and_then(from_hex)
}

async fn import_room(room: &str) -> Result<(), Fail> {
    // One with no token was never claimed.
    if let Some(token) = token_in(&CONFIG.data.join(format!("{room}.token"))).await {
        take_claim(room, &token).await?;
    }
    let mut lines = BufReader::new(fs::File::open(CONFIG.data.join(format!("{room}.jsonl"))).await?).lines();
    let mut batch = Vec::new();
    while let Some(line) = lines.next_line().await? {
        if !line.is_empty() {
            batch.push(line);
        }
        if batch.len() == BATCH {
            append(room, std::mem::take(&mut batch), "import", None).await?;
        }
    }
    append(room, batch, "import", None).await?;
    Ok(())
}

/// A record that cannot be read is left where it is.
async fn import_person(id: &str) -> Option<()> {
    let dir = CONFIG.data.join("me");
    let path = dir.join(format!("{id}.json"));
    let record: Value = serde_json::from_slice(&fs::read(&path).await.ok()?).ok()?;
    let token = token_in(&dir.join(format!("{id}.token"))).await?;
    let updated = match record.get("at").filter(|at| !at.is_null()) {
        Some(at) => number_of(Some(at)).floor() as i64,
        None => fs::metadata(&path).await.ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64,
    };
    take_person(id, &token, record.get("blob")?.as_str()?, updated).await.ok()
}

pub async fn import_files() -> Result<(), Fail> {
    let names = names_in(&CONFIG.data).await;
    if names.iter().any(|n| n == MARK) {
        return Ok(());
    }
    let rooms: Vec<&str> = names.iter().filter_map(|n| n.strip_suffix(".jsonl")).filter(|r| is_id(r)).collect();
    let records = names_in(&CONFIG.data.join("me")).await;
    let people: Vec<&str> = records.iter().filter_map(|n| n.strip_suffix(".json")).filter(|p| is_hash(p)).collect();
    if rooms.is_empty() && people.is_empty() {
        return Ok(());
    }
    println!("[nook] moving {} spaces and {} records from {} into the database", rooms.len(), people.len(), CONFIG.data.display());
    for room in rooms {
        import_room(room).await?;
    }
    for id in people {
        import_person(id).await;
    }
    db().await?.query_typed("update lines set origin = '' where origin = 'import'", &[]).await?;
    fs::write(CONFIG.data.join(MARK), format!("{}\n", now_ms())).await?;
    println!("[nook] moved");
    Ok(())
}
