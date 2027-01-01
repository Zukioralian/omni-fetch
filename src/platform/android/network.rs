use super::*;

/// `netadapter` on Android from `getifaddrs`, the same source that
/// makes `localip` work. `/sys/class/net` cannot be listed by an
/// unprivileged app.
pub fn netadapter() -> Option<(String, FastMap<String, String>)> {
    #[cfg(unix)]
    {
        let mut adapters: Vec<String> = Vec::new();
        unsafe {
            let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
                return None;
            }
            let mut current = ifap;
            while !current.is_null() {
                let ifa = &*current;
                let flags = ifa.ifa_flags as i32;
                // Haiku has no IFF_RUNNING; IFF_LINK is its
                // has-link flag.
                #[cfg(not(target_os = "haiku"))]
                let is_running = (flags & libc::IFF_RUNNING) != 0;
                #[cfg(target_os = "haiku")]
                let is_running = (flags & libc::IFF_LINK) != 0;
                if is_running
                    && (flags & libc::IFF_LOOPBACK) == 0
                    && !ifa.ifa_addr.is_null()
                    && !ifa.ifa_name.is_null()
                {
                    let family = (*ifa.ifa_addr).sa_family as i32;
                    if family == libc::AF_INET || family == libc::AF_INET6 {
                        let name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                            .to_string_lossy()
                            .into_owned();
                        if !name.is_empty() && !adapters.contains(&name) {
                            adapters.push(name);
                        }
                    }
                }
                current = ifa.ifa_next;
            }
            libc::freeifaddrs(ifap);
        }
        if adapters.is_empty() {
            return None;
        }
        adapters.sort();
        let display = adapters.join(", ");
        let vars = vars_if_needed(vec![("adapters", display.clone())]);
        Some((display, vars))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// A DNS server entry is only shown when it parses as an IP
/// address; property/resolv.conf garbage is not a server.
pub(super) fn usable_dns_server(server: &str) -> bool {
    server.trim().parse::<std::net::IpAddr>().is_ok()
}

pub(super) fn parse_resolv_conf(content: &str, servers: &mut Vec<String>) {
    for line in content.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(server) = parts.next()
            && usable_dns_server(server)
            && !servers.iter().any(|seen| seen == server)
        {
            servers.push(server.to_string());
        }
    }
}

/// `dns` on Android from `net.dns1..4`, then the system resolv.conf.
/// Modern Android usually keeps DNS in the network stack, so an
/// empty result is honest.
pub fn dns() -> Option<(String, FastMap<String, String>)> {
    let mut servers: Vec<String> = Vec::new();
    for server in &props().dns {
        let server = server.trim();
        if usable_dns_server(server) && !servers.iter().any(|seen| seen == server) {
            servers.push(server.to_string());
        }
    }
    if servers.is_empty()
        && let Some(content) = crate::utils::read_to_string("/system/etc/resolv.conf")
    {
        parse_resolv_conf(&content, &mut servers);
    }
    if servers.is_empty() {
        return None;
    }
    let display = servers.join(", ");
    let vars = vars_if_needed(vec![("dns", display.clone())]);
    Some((display, vars))
}
