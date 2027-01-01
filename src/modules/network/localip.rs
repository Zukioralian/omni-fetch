use crate::utils::{FastMap, FastMapExt as _};
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Default-route interface from /proc/net/route content: the
/// `00000000` destination with the lowest metric among up routes.
/// The first running interface in getifaddrs order used to win,
/// which is routinely a Docker bridge or VPN-less tunnel.
fn default_route_iface_v4(content: &str) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    for line in content.lines().skip(1) {
        let mut fields = line.split_ascii_whitespace();
        let (Some(iface), Some(dest), Some(_gateway), Some(flags)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if dest != "00000000" {
            continue;
        }
        let flags = u64::from_str_radix(flags, 16).unwrap_or(0);
        if flags & 0x1 == 0 {
            continue; // RTF_UP
        }
        let metric = fields
            .nth(2) // RefCnt, Use, Metric
            .and_then(|m| m.parse::<u64>().ok())
            .unwrap_or(u64::MAX);
        if best
            .as_ref()
            .is_none_or(|(best_metric, _)| metric < *best_metric)
        {
            best = Some((metric, iface.to_string()));
        }
    }
    best.map(|(_, iface)| iface)
}

/// Default-route interface from /proc/net/ipv6_route content
/// (all-zero destination, prefix length 0, lowest metric).
fn default_route_iface_v6(content: &str) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    for line in content.lines() {
        let fields: Vec<&str> = line.split_ascii_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let (dest, prefix, metric, flags, iface) =
            (fields[0], fields[1], fields[5], fields[8], fields[9]);
        if prefix != "00" || !dest.bytes().all(|b| b == b'0') {
            continue;
        }
        let flags = u64::from_str_radix(flags, 16).unwrap_or(0);
        if flags & 0x1 == 0 {
            continue; // RTF_UP
        }
        let metric = u64::from_str_radix(metric, 16).unwrap_or(u64::MAX);
        if best
            .as_ref()
            .is_none_or(|(best_metric, _)| metric < *best_metric)
        {
            best = Some((metric, iface.to_string()));
        }
    }
    best.map(|(_, iface)| iface)
}

/// Address desirability: global first, then private/ULA, CGNAT,
/// link-local. `None` rejects loopback, unspecified, multicast
/// and broadcast addresses outright.
fn ip_score(ip: IpAddr) -> Option<u8> {
    match ip {
        IpAddr::V4(ip) => {
            if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
                None
            } else if ip.is_private() {
                Some(1)
            } else if ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]) {
                Some(2) // CGNAT 100.64.0.0/10
            } else if ip.is_link_local() {
                Some(3)
            } else if ip.is_documentation() {
                Some(4)
            } else {
                Some(0)
            }
        }
        IpAddr::V6(ip) => {
            if ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || (ip.segments()[0] & 0xffc0) == 0xfe80
            {
                None // link-local fe80::/10 rejected too, as before
            } else if (ip.segments()[0] & 0xffc0) == 0xfec0 {
                Some(3) // deprecated site-local fec0::/10, below private IPv4
            } else if (ip.segments()[0] & 0xfe00) == 0xfc00 {
                Some(1) // ULA
            } else if ip.segments()[0] == 0x2001 && ip.segments()[1] == 0x0db8 {
                Some(4) // documentation
            } else {
                Some(0)
            }
        }
    }
}

fn is_virtual_iface(name: &str) -> bool {
    [
        "docker", "veth", "virbr", "br-", "vmnet", "vboxnet", "podman", "cni", "flannel",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    ip: IpAddr,
    iface: String,
}

/// Rank key, lower wins: default-route interface first, then
/// address class, then non-virtual interfaces, then IPv4.
fn candidate_rank(candidate: &Candidate, default_iface: Option<&str>) -> (u8, u8, u8, u8) {
    (
        u8::from(default_iface != Some(candidate.iface.as_str())),
        ip_score(candidate.ip).unwrap_or(9),
        u8::from(is_virtual_iface(&candidate.iface)),
        u8::from(candidate.ip.is_ipv6()),
    )
}

fn best_candidate(candidates: &[Candidate], default_iface: Option<&str>) -> Option<Candidate> {
    candidates
        .iter()
        .filter(|c| ip_score(c.ip).is_some())
        .min_by_key(|c| candidate_rank(c, default_iface))
        .cloned()
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let default_v4 = crate::utils::read_to_string("/proc/net/route")
        .and_then(|content| default_route_iface_v4(&content));
    let default_v6 = crate::utils::read_to_string("/proc/net/ipv6_route")
        .and_then(|content| default_route_iface_v6(&content));

    let mut candidates: Vec<Candidate> = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            let is_up = (flags & libc::IFF_UP) != 0;
            // Haiku has no IFF_RUNNING; IFF_LINK is its
            // has-link flag.
            #[cfg(not(target_os = "haiku"))]
            let is_running = (flags & libc::IFF_RUNNING) != 0;
            #[cfg(target_os = "haiku")]
            let is_running = (flags & libc::IFF_LINK) != 0;
            let is_pointopoint = (flags & libc::IFF_POINTOPOINT) != 0;
            let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;

            if is_up
                && (is_running || is_pointopoint)
                && !is_loopback
                && !ifa.ifa_addr.is_null()
                && !ifa.ifa_name.is_null()
            {
                let family = (*ifa.ifa_addr).sa_family as i32;
                let ifname = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let ip = if family == libc::AF_INET {
                    let addr_in = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    Some(IpAddr::V4(Ipv4Addr::from(
                        addr_in.sin_addr.s_addr.to_ne_bytes(),
                    )))
                } else if family == libc::AF_INET6 {
                    let addr_in6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    Some(IpAddr::V6(Ipv6Addr::from(addr_in6.sin6_addr.s6_addr)))
                } else {
                    None
                };
                if let Some(ip) = ip
                    && ip_score(ip).is_some()
                {
                    candidates.push(Candidate { ip, iface: ifname });
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }

    let v4: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.ip.is_ipv4())
        .cloned()
        .collect();
    let v6: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.ip.is_ipv6())
        .cloned()
        .collect();
    let best_v4 = best_candidate(&v4, default_v4.as_deref());
    let best_v6 = best_candidate(&v6, default_v6.as_deref());
    // Primary display follows the default route of either family;
    // IPv4 wins ties, as before.
    let primary = match (&best_v4, &best_v6) {
        (Some(a), Some(b)) => {
            if candidate_rank(b, default_v6.as_deref()) < candidate_rank(a, default_v4.as_deref()) {
                Some(b.clone())
            } else {
                Some(a.clone())
            }
        }
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    }?;

    let iface = crate::utils::sanitize_external_text(&primary.iface);
    let display = format!("{} ({})", primary.ip, iface);
    let mut vars = FastMap::with_capacity(4);
    // {ip} is the bare address; the interface rides in {ifname}
    // (it used to be baked into both).
    vars.insert("ip".into(), primary.ip.to_string());
    vars.insert("ifname".into(), iface);
    if let Some(candidate) = best_v4 {
        vars.insert("ipv4".into(), candidate.ip.to_string());
    }
    if let Some(candidate) = best_v6 {
        vars.insert("ipv6".into(), candidate.ip.to_string());
    }
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_route_picks_lowest_metric_up_route() {
        let content = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
                       docker0 00000000 010011AC 0003 0 0 0 00000000 0 0 0\n\
                       eth0 00000000 0101A8C0 0003 0 0 100 00000000 0 0 0\n\
                       wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0\n\
                       eth1 0000FEA9 00000000 0001 0 0 1000 FFFF0000 0 0 0\n";
        // docker0 metric 0 is the real default here and must win;
        // with it down (no RTF_UP), eth0 beats wlan0 on metric.
        assert_eq!(default_route_iface_v4(content).as_deref(), Some("docker0"));
        let content = content.replace(
            "docker0 00000000 010011AC 0003",
            "docker0 00000000 010011AC 0002",
        );
        assert_eq!(default_route_iface_v4(&content).as_deref(), Some("eth0"));
        assert_eq!(default_route_iface_v4(""), None);
    }

    #[test]
    fn site_local_ipv6_loses_to_private_ipv4() {
        // FreeBSD QEMU guest: vtnet0 has 10.0.2.15 and a
        // deprecated site-local fec0:: address; the IPv4 wins.
        let v4 = Candidate {
            ip: "10.0.2.15".parse().unwrap(),
            iface: "vtnet0".into(),
        };
        let v6 = Candidate {
            ip: "fec0::5054:ff:fe12:3456".parse().unwrap(),
            iface: "vtnet0".into(),
        };
        assert!(candidate_rank(&v4, None) < candidate_rank(&v6, None));
        assert_eq!(ip_score(v6.ip), Some(3));
    }

    #[test]
    fn ranking_prefers_default_route_over_bridges() {
        let candidates = vec![
            Candidate {
                ip: "172.17.0.1".parse().unwrap(),
                iface: "docker0".into(),
            },
            Candidate {
                ip: "192.168.1.50".parse().unwrap(),
                iface: "eth0".into(),
            },
            Candidate {
                ip: "169.254.1.2".parse().unwrap(),
                iface: "eth1".into(),
            },
        ];
        assert_eq!(
            best_candidate(&candidates, Some("eth0")).unwrap().iface,
            "eth0"
        );
        // Without a default route the bridge still loses to eth0,
        // and link-local loses to both.
        assert_eq!(best_candidate(&candidates, None).unwrap().iface, "eth0");
        // A VPN default route wins even though it is a tunnel.
        let candidates = vec![
            Candidate {
                ip: "192.168.1.50".parse().unwrap(),
                iface: "eth0".into(),
            },
            Candidate {
                ip: "10.8.0.2".parse().unwrap(),
                iface: "wg0".into(),
            },
        ];
        assert_eq!(
            best_candidate(&candidates, Some("wg0")).unwrap().iface,
            "wg0"
        );
    }
}
