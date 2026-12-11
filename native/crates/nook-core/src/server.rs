//! A server's address, cleaned the same way by everything that names one.

use url::Url;

fn has_scheme(s: &str) -> bool {
    let Some(at) = s.find("://") else { return false };
    let scheme = &s[..at];
    let mut chars = scheme.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

fn is_loopback(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    for host in ["localhost", "127.0.0.1", "[::1]"] {
        if let Some(rest) = lower.strip_prefix(host) {
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with('/') {
                return true;
            }
        }
    }
    false
}

/// `https://host[:port][/path]`, with no slash at the end, or '' when it is no server's address.
pub fn server_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let with_scheme = if has_scheme(trimmed) {
        trimmed.to_string()
    } else {
        format!("{}://{}", if is_loopback(trimmed) { "http" } else { "https" }, trimmed)
    };
    let Ok(url) = Url::parse(&with_scheme) else { return String::new() };
    if url.scheme() != "https" && url.scheme() != "http" {
        return String::new();
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return String::new();
    }
    let Some(host) = url.host_str() else { return String::new() };
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    format!("{}://{}{}", url.scheme(), host, url.path().trim_end_matches('/'))
}

/// Leaves the scheme out when `server_url` would add the same one back.
pub fn server_tag(url: &str) -> String {
    let clean = server_url(url);
    if clean.is_empty() {
        return String::new();
    }
    let bare = clean.trim_start_matches("https://").trim_start_matches("http://").to_string();
    if server_url(&bare) == clean {
        bare
    } else {
        clean
    }
}

/// The address of the server's socket.
pub fn socket_address(base: &str) -> Option<String> {
    let mut url = Url::parse(base).ok()?;
    let scheme = if url.scheme() == "http" { "ws" } else { "wss" };
    let path = format!("{}/api/v1/socket", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_query(None);
    let rest = url.as_str().splitn(2, "://").nth(1)?.to_string();
    Some(format!("{scheme}://{rest}"))
}

/// The page origin this app speaks for: a server that lists the origins it answers sees the same one
/// as the Nook app's pages. `NOOK_ORIGIN` changes it.
pub fn app_origin() -> String {
    std::env::var("NOOK_ORIGIN").ok().filter(|o| !o.is_empty()).unwrap_or_else(|| "https://www.nookchat.app".to_string())
}

/// The request that opens a socket, with the origin a browser would send.
pub fn socket_request(address: &str) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = address.into_client_request().expect("a socket address");
    if let Ok(origin) = app_origin().parse() {
        request.headers_mut().insert("origin", origin);
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_cleaned() {
        assert_eq!(server_url("chat.example.com/"), "https://chat.example.com");
        assert_eq!(server_url("localhost:8787"), "http://localhost:8787");
        assert_eq!(server_url("https://a.b/c/"), "https://a.b/c");
        assert_eq!(server_url("ftp://a.b"), "");
        assert_eq!(server_url("https://u:p@a.b"), "");
        assert_eq!(server_tag("https://chat.example.com"), "chat.example.com");
        assert_eq!(server_tag("http://chat.example.com"), "http://chat.example.com");
        assert_eq!(socket_address("http://localhost:8787").unwrap(), "ws://localhost:8787/api/v1/socket");
        assert_eq!(socket_address("https://a.b/x").unwrap(), "wss://a.b/x/api/v1/socket");
    }
}
