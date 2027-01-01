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
            && let Ok(ip) = ns.parse::<IpAddr>()
        {
            let ip = ip.to_string();
            if servers.len() < MAX_SERVERS && !servers.contains(&ip) {
                servers.push(ip);
            }
        }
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
    }
}
