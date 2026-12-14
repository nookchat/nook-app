//! What happens here that is not kept (who is here, signals), for the other servers of a cluster.

use std::collections::VecDeque;
use std::sync::LazyLock;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::config::CONFIG;
use crate::util::{hex, random};

const OUTBOX_MAX: usize = 5000;
/// A signal can be half a megabyte, so the count alone would let the outbox hold gigabytes.
const OUTBOX_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<i64>,
    pub room: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d: Option<String>,
}

impl Event {
    fn size(&self) -> usize {
        self.d.as_ref().map_or(0, String::len) + 64
    }
}

#[derive(Default)]
struct Outbox {
    events: VecDeque<Event>,
    bytes: usize,
    count: i64,
}

static BOOT: LazyLock<String> = LazyLock::new(|| hex(&random::<8>()));
static OUTBOX: LazyLock<Mutex<Outbox>> = LazyLock::new(Default::default);
static NEWS: LazyLock<watch::Sender<i64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn emit(room: &str, kind: &str, id: Option<&str>, d: Option<&str>) {
    if !CONFIG.clustered {
        return;
    }
    let mut out = OUTBOX.lock();
    out.count += 1;
    let event = Event { n: Some(out.count), room: room.into(), kind: kind.into(), id: id.map(Into::into), d: d.map(Into::into) };
    out.bytes += event.size();
    out.events.push_back(event);
    while out.events.len() > OUTBOX_MAX || (out.bytes > OUTBOX_MAX_BYTES && out.events.len() > 1) {
        let Some(old) = out.events.pop_front() else { break };
        out.bytes -= old.size();
    }
    NEWS.send_replace(out.count);
}

impl Outbox {
    fn first(&self) -> Option<i64> {
        self.events.front().and_then(|e| e.n)
    }

    fn after(&self, after: i64) -> Vec<Event> {
        let skip = self.first().map_or(0, |first| (after.saturating_add(1) - first).max(0) as usize);
        self.events.iter().skip(skip).cloned().collect()
    }
}

#[derive(Serialize)]
pub struct News {
    boot: &'static str,
    at: i64,
    reset: bool,
    events: Vec<Event>,
}

/// What happened after `after`, waiting up to `wait` seconds for something. An asker that is too
/// far behind, or that knew this server before a restart, gets a snapshot to start over from.
pub async fn news(after: i64, boot: &str, wait: u64, snapshot: impl FnOnce() -> Vec<Event>) -> News {
    let mut changes = NEWS.subscribe();
    let behind = {
        let out = OUTBOX.lock();
        // A restart is told by the boot id, since a quiet server's count stays at 0.
        (boot != *BOOT || out.first().is_some_and(|first| after < first - 1)).then_some(out.count)
    };
    if let Some(at) = behind {
        // `at` was read first: what happens during the snapshot is sent again, not missed.
        return News { boot: &BOOT, at, reset: true, events: snapshot() };
    }
    let read = || {
        let out = OUTBOX.lock();
        (out.count, out.after(after))
    };
    let (mut at, mut events) = read();
    if events.is_empty() && wait > 0 {
        let _ = tokio::time::timeout(Duration::from_secs(wait), changes.changed()).await;
        (at, events) = read();
    }
    News { boot: &BOOT, at, reset: false, events }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outbox_gives_what_came_after() {
        let mut out = Outbox::default();
        for n in 5..9 {
            out.events.push_back(Event { n: Some(n), ..Event::default() });
        }
        let ns = |after| out.after(after).iter().filter_map(|e| e.n).collect::<Vec<_>>();
        assert_eq!(ns(4), [5, 6, 7, 8]);
        assert_eq!(ns(6), [7, 8]);
        assert!(ns(8).is_empty());
        assert!(ns(100).is_empty());
    }
}
