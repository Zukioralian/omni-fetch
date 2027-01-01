use crate::utils::{FastMap, FastMapExt as _};
use std::net::IpAddr;

/// Nameservers from one resolv.conf. Only literal IP addresses are
/// accepted — a crafted resolv.conf must not inject arbitrary text
/// (terminal sequences included) into the output — and the list is
/// capped so a pathological file cannot flood the row.
fn parse_resolv(content: &str, servers: &mut Vec<String>) {
    const MAX_SERVERS: usize = 8;
    // A UTF-8 BOM must not hide the first nameserver line.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    for line in content.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(ns) = parts.next()
            && let Some(ip) = parse_nameserver(ns)
        {
            if servers.len() < MAX_SERVERS && !servers.contains(&ip) {
                servers.push(ip);
            }
        }
    }
}

/// One nameserver value: a literal IP, or an IPv6 address with a
/// zone ID (`fe80::1%lo0`), which resolv.conf allows on BSD and
/// Linux. The zone is kept in the display; it names the interface
/// the link-local address belongs to. Zone characters stay within
/// interface-name characters, so a crafted file still cannot
/// inject arbitrary text.
fn parse_nameserver(ns: &str) -> Option<String> {
    match ns.split_once('%') {
        Some((addr, zone)) => {
            let ip: std::net::Ipv6Addr = addr.parse().ok()?;
            let zone_ok = !zone.is_empty()
                && zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
            zone_ok.then(|| format!("{ip}%{zone}"))
        }
        None => ns.parse::<IpAddr>().ok().map(|ip| ip.to_string()),
    }
}

fn read_resolv(path: &str, servers: &mut Vec<String>) {
    // Stack buffer first, heap fallback only for oversized files;
    // invalid UTF-8 skips the file, as read_to_string did. A FIFO
    // resolv.conf fails fast via the non-blocking reader.
    let mut buf = [0u8; 8192];
    let Some(content) =
        crate::utils::read_file_at_cow(libc::AT_FDCWD, path.as_bytes(), b"", &mut buf)
    else {
        return;
    };
    let Ok(content) = std::str::from_utf8(&content) else {
        return;
    };
    parse_resolv(content, servers);
}

/// Local stub resolvers whose upstream list is more informative
/// than the stub address itself.
const STUBS: [(&str, &str); 3] = [
    ("127.0.0.53", "/run/systemd/resolve/resolv.conf"),
    ("127.0.0.54", "/run/systemd/resolve/resolv.conf"),
    ("127.0.0.1", "/var/run/NetworkManager/resolv.conf"),
];

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut servers = Vec::new();
    read_resolv("/etc/resolv.conf", &mut servers);

    // Replace a stub entry with its upstreams instead of listing
    // both the stub and the real servers.
    for (stub, upstream_path) in STUBS {
        if servers.iter().any(|s| s == stub) {
            let mut upstream = Vec::new();
            read_resolv(upstream_path, &mut upstream);
            upstream.retain(|s| s != stub);
            if !upstream.is_empty() {
                servers.retain(|s| s != stub);
                for server in upstream {
                    if !servers.contains(&server) {
                        servers.push(server);
                    }
                }
            }
        }
    }
    if servers.is_empty() {
        for fallback in &[
            "/run/resolvconf/resolv.conf",
            "/var/run/dnsmasq/resolv.conf",
            "/etc/resolv.conf.openresolv",
        ] {
            read_resolv(fallback, &mut servers);
            if !servers.is_empty() {
                break;
            }
        }
    }

    if servers.is_empty() {
        None
    } else {
        let display = servers.join(", ");
        let mut vars = FastMap::with_capacity(1);
        vars.insert("dns".into(), display.clone());
        Some((display, vars))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_resolv;

    #[test]
    fn only_literal_ips_are_accepted() {
        let mut servers = Vec::new();
        parse_resolv(
            "# comment\n\
             nameserver 1.1.1.1\n\
             nameserver \x1b[31mevil\x1b[0m\n\
             nameserver dns.example.com\n\
             nameserver 2606:4700:4700::1111 # v6\n\
             nameserver 1.1.1.1\n\
             search example.com\n",
            &mut servers,
        );
        assert_eq!(servers, ["1.1.1.1", "2606:4700:4700::1111"]);
        let mut servers = Vec::new();
        parse_resolv(
            "\u{feff}nameserver 1.1.1.1\nnameserver 8.8.8.8\n",
            &mut servers,
        );
        assert_eq!(servers, ["1.1.1.1", "8.8.8.8"]);
        // Link-local IPv6 with a zone ID is a valid nameserver;
        // a zone on IPv4, an empty zone and a zone carrying
        // terminal escapes are not.
        let mut servers = Vec::new();
        parse_resolv(
            "nameserver fe80::1%lo0\n\
             nameserver fe80::1%eth0.100\n\
             nameserver 1.1.1.1%lo0\n\
             nameserver fe80::1%\n\
             nameserver fe80::1%\x1b[31m\n",
            &mut servers,
        );
        assert_eq!(servers, ["fe80::1%lo0", "fe80::1%eth0.100"]);
    }
}
