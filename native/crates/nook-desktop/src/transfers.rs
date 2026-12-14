//! How far each file has come, on its way up or down. Whoever moves a file holds a `Watch` for as
//! long as it moves; rows ask `along` as they draw, and the window draws again as it goes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nook_core::files::Told;
use once_cell::sync::{Lazy, OnceCell};
use parking_lot::Mutex;

/// The window draws again for one file no more often than this.
const DRAW_EVERY: Duration = Duration::from_millis(80);

static MOVING: Lazy<Mutex<HashMap<String, (Along, Instant)>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static WAKE: OnceCell<async_channel::Sender<()>> = OnceCell::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Along {
    pub done: u64,
    /// 0 until it is known.
    pub total: u64,
}

impl Along {
    pub fn part(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }

    pub fn whole(&self) -> bool {
        self.total > 0 && self.done >= self.total
    }

    /// "42%", or nothing while the size is not known.
    pub fn percent(&self) -> Option<String> {
        (self.total > 0).then(|| format!("{}%", self.done.min(self.total) * 100 / self.total))
    }

    /// "42% · 4.2 MB of 10.0 MB"
    pub fn words(&self) -> String {
        match self.percent() {
            Some(percent) => format!("{percent} · {} of {}", size(self.done), size(self.total)),
            None if self.done > 0 => size(self.done),
            None => "Starting…".into(),
        }
    }
}

fn size(bytes: u64) -> String {
    crate::outbox::size_label(bytes as usize)
}

/// The app listens here, and draws again as files move.
pub fn listen() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(1);
    let _ = WAKE.set(tx);
    rx
}

fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

pub fn along(key: &str) -> Option<Along> {
    MOVING.lock().get(key).map(|(along, _)| *along)
}

/// A file on its way. Dropped when it has come, failed or been called off.
pub struct Watch(String);

pub fn watch(key: impl Into<String>) -> Watch {
    Watch(key.into())
}

impl Watch {
    pub fn told(&self) -> Told {
        let key = self.0.clone();
        Arc::new(move |done, total| {
            let now = Instant::now();
            let along = Along { done, total };
            let draw = {
                let mut all = MOVING.lock();
                let drawn = all.get(&key).map(|(_, at)| *at);
                let draw = along.whole() || drawn.is_none_or(|at| now.duration_since(at) >= DRAW_EVERY);
                all.insert(key.clone(), (along, if draw { now } else { drawn.unwrap_or(now) }));
                draw
            };
            if draw {
                wake();
            }
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if MOVING.lock().remove(&self.0).is_some() {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_said_plainly() {
        let along = |done, total| Along { done, total };
        assert_eq!(along(0, 0).words(), "Starting…");
        assert_eq!(along(2048, 0).words(), "2 KB");
        assert_eq!(along(1_572_864, 3_145_728).words(), "50% · 1.5 MB of 3.0 MB");
        // Not 100% before it is all there.
        assert_eq!(along(9_999, 10_000).percent().unwrap(), "99%");
        assert!(along(10, 10).whole() && !along(0, 0).whole());
    }

    #[test]
    fn a_file_is_on_its_way_while_it_is_watched() {
        let held = watch("test:one");
        assert_eq!(along("test:one"), None);
        held.told()(5, 10);
        assert_eq!(along("test:one"), Some(Along { done: 5, total: 10 }));
        drop(held);
        assert_eq!(along("test:one"), None);
    }
}
