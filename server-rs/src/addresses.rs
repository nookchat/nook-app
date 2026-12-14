//! Which addresses are private, and a DNS lookup that refuses names leading to one.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

const PRIVATE_V4: [(Ipv4Addr, u32); 10] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(224, 0, 0, 0), 3),
];

const PRIVATE_V6: [(Ipv6Addr, u32); 9] = [
    // Unspecified, loopback, and IPv4 written inside IPv6 the old way (::a.b.c.d).
    (Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0), 96),
    // IPv4 behind NAT64, and 6to4: an IPv4 address inside, which may be a private one.
    (Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96),
    (Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48),
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),
    // Discard, and documentation.
    (Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 0), 64),
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
];

pub fn is_private(address: IpAddr) -> bool {
    // IPv4 inside IPv6 (::ffff:a.b.c.d) is the IPv4 address.
    match address.to_canonical() {
        IpAddr::V4(ip) => {
            let ip = ip.to_bits();
            PRIVATE_V4.iter().any(|(net, bits)| (ip ^ net.to_bits()) >> (32 - bits) == 0)
        }
        IpAddr::V6(ip) => {
            let ip = ip.to_bits();
            PRIVATE_V6.iter().any(|(net, bits)| (ip ^ net.to_bits()) >> (128 - bits) == 0)
        }
    }
}

/// Whether an address names a private machine by its number. One never reaches the lookup below,
/// so it is checked before a request.
pub fn names_private(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => is_private(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => is_private(IpAddr::V6(ip)),
        _ => false,
    }
}

/// A DNS lookup for a request this server makes for somebody else: it refuses a name that leads
/// to a private address. The connection uses the address checked here, so a name that changes its
/// answer between a check and the request cannot slip past.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if found.iter().any(|a| is_private(a.ip())) {
                return Err(format!("{host} is a private address").into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// A client for addresses other people name. It follows no redirect: each hop is checked.
pub fn outside_client(allow_private: bool) -> reqwest::Client {
    let builder = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none());
    let builder = if allow_private { builder } else { builder.dns_resolver(Arc::new(PublicOnly)) };
    builder.build().expect("the HTTP client starts")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_are_known() {
        for a in [
            "127.0.0.1", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0",
            "224.0.0.1", "255.255.255.255", "198.19.0.1", "::1", "::", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::7f00:1", "fe80::1", "fd00::1",
            "64:ff9b::a00:1", "2002:a00:1::", "2001:db8::1", "ff02::1",
        ] {
            assert!(is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["1.1.1.1", "8.8.8.8", "172.32.0.1", "100.128.0.1", "198.20.0.1", "::ffff:8.8.8.8", "2606:4700::1111", "2a00:1450::1"] {
            assert!(!is_private(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn a_number_in_any_spelling_is_a_private_address() {
        for a in ["http://127.1/", "http://0x7f000001/", "http://2130706433/", "http://[::ffff:127.0.0.1]/", "http://[::1]:80/"] {
            assert!(names_private(&Url::parse(a).unwrap()), "{a}");
        }
        assert!(!names_private(&Url::parse("http://example.com/").unwrap()));
    }
}
