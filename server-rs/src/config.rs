//! Settings, all from the environment, by the same names as the Node server's.

use std::env;
use std::path::PathBuf;
use std::sync::LazyLock;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub data: PathBuf,
    pub files: PathBuf,
    pub max_file_bytes: u64,
    pub max_room_file_bytes: u64,
    pub max_room_bytes: i64,
    pub origins: Vec<String>,
    pub any_origin: bool,
    pub turn_urls: Vec<String>,
    pub turn_secret: String,
    pub turn_ttl_s: i64,
    pub turn_only: bool,
    pub klipy_key: String,
    pub tenor_key: String,
    pub giphy_key: String,
    pub previews: bool,
    /// Tests only: lets link cards fetch from localhost.
    pub preview_local: bool,
    /// Tests only: lets a push go to a fake push service on localhost.
    pub push_local: bool,
    pub public_url: String,
    pub peers: Vec<String>,
    pub cluster_secret: String,
    pub clustered: bool,
    pub max_room_sockets: usize,
    /// Open sockets from one address: a household or an office has a few people, each with a few tabs.
    pub max_ip_sockets: usize,
    pub rate_per_s: f64,
    pub rate_burst: f64,
    pub state_stale_ms: u64,
}

fn text(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

/// A number, or the default when it is missing, empty or not a number.
fn number(name: &str, default: f64) -> f64 {
    let raw = text(name);
    match raw.trim().parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => n,
        _ => {
            if !raw.trim().is_empty() {
                eprintln!("[nook] {name} is not a number; using {default}");
            }
            default
        }
    }
}

fn list(value: &str) -> Vec<String> {
    value.split(',').map(|v| v.trim().trim_end_matches('/').to_string()).filter(|v| !v.is_empty()).collect()
}

fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

impl Config {
    fn read() -> Config {
        let data = absolute(PathBuf::from(env::var("NOOK_DATA").unwrap_or_else(|_| "./data".into())));
        let files = env::var("NOOK_FILES").map(|f| absolute(PathBuf::from(f))).unwrap_or_else(|_| data.join("files"));
        let origins = list(&env::var("NOOK_ORIGINS").unwrap_or_else(|_| "*".into()));
        let any_origin = origins.is_empty() || origins.iter().any(|o| o == "*");

        let raw = text("NOOK_DOMAIN");
        let domain = raw.trim();
        let domain = domain.strip_prefix("https://").or_else(|| domain.strip_prefix("http://")).unwrap_or(domain);
        let domain = domain.trim_end_matches('/');

        let turn_secret = text("NOOK_TURN_SECRET");
        let mut turn_urls = list(&text("NOOK_TURN_URLS"));
        if turn_urls.is_empty() && !domain.is_empty() && !turn_secret.is_empty() {
            turn_urls = vec![format!("turn:{domain}:3478?transport=udp"), format!("turn:{domain}:3478?transport=tcp")];
        }

        let public_url = list(&text("NOOK_PUBLIC_URL")).into_iter().next().unwrap_or_else(|| {
            if domain.is_empty() { String::new() } else { format!("https://{domain}") }
        });
        let peers: Vec<String> = list(&text("NOOK_PEERS")).into_iter().filter(|p| *p != public_url).collect();
        let cluster_secret = text("NOOK_CLUSTER_SECRET");
        let clustered = !peers.is_empty() && cluster_secret.len() >= 16;
        let stale = number("NOOK_STATE_STALE_MS", 210_000.0);

        Config {
            port: number("PORT", 8787.0) as u16,
            database_url: env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://nook:nook@localhost:5432/nook".into()),
            data,
            files,
            max_file_bytes: number("NOOK_MAX_FILE_BYTES", 100.0 * 1024.0 * 1024.0) as u64,
            max_room_file_bytes: number("NOOK_MAX_ROOM_FILE_BYTES", 5.0 * 1024.0 * 1024.0 * 1024.0) as u64,
            max_room_bytes: number("NOOK_MAX_ROOM_BYTES", 256.0 * 1024.0 * 1024.0) as i64,
            origins,
            any_origin,
            turn_urls,
            turn_secret,
            turn_ttl_s: number("NOOK_TURN_TTL", 24.0 * 60.0 * 60.0) as i64,
            turn_only: text("NOOK_TURN_ONLY") != "0",
            klipy_key: text("NOOK_KLIPY_KEY"),
            tenor_key: text("NOOK_TENOR_KEY"),
            giphy_key: text("NOOK_GIPHY_KEY"),
            previews: text("NOOK_PREVIEWS") != "0",
            preview_local: text("NOOK_PREVIEW_LOCAL") == "1",
            push_local: text("NOOK_PUSH_LOCAL") == "1",
            public_url,
            peers,
            cluster_secret,
            clustered,
            max_room_sockets: number("NOOK_MAX_ROOM_SOCKETS", 200.0) as usize,
            max_ip_sockets: number("NOOK_MAX_IP_SOCKETS", 64.0) as usize,
            rate_per_s: number("NOOK_RATE", 30.0),
            rate_burst: number("NOOK_RATE_BURST", 120.0),
            state_stale_ms: if stale > 0.0 { stale as u64 } else { 210_000 },
        }
    }

    pub fn has_turn(&self) -> bool {
        !self.turn_urls.is_empty() && !self.turn_secret.is_empty()
    }

    pub fn origin_allowed(&self, origin: Option<&str>) -> bool {
        self.any_origin || origin.is_some_and(|o| self.origins.iter().any(|held| held == o))
    }
}

pub static CONFIG: LazyLock<Config> = LazyLock::new(Config::read);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_loses_its_spaces_and_last_slashes() {
        assert_eq!(list(" https://a.test/ , ,https://b.test//"), ["https://a.test", "https://b.test"]);
    }
}
