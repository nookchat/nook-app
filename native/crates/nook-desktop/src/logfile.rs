//! What goes wrong, written to nook.log beside the app's data, so it can be sent to whoever
//! helps. Warnings and errors, or everything with NOOK_LOG=info; the file starts again when it
//! passes a megabyte.

use std::io::Write;
use std::sync::Mutex;

const MOST_BYTES: u64 = 1024 * 1024;

struct FileLog {
    file: Mutex<std::fs::File>,
    level: log::Level,
}

impl log::Log for FileLog {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        meta.level() <= self.level
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if let Ok(mut file) = self.file.lock() {
            let _ = writeln!(file, "{} {} {}: {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

pub fn start() {
    let path = nook_core::store::store().dir().join("nook.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MOST_BYTES) {
        let _ = std::fs::remove_file(&path);
    }
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    let level = if std::env::var("NOOK_LOG").is_ok_and(|v| v == "info") { log::Level::Info } else { log::Level::Warn };
    if log::set_boxed_logger(Box::new(FileLog { file: Mutex::new(file), level })).is_ok() {
        log::set_max_level(level.to_level_filter());
    }
}
