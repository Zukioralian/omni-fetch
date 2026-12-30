use super::raw_net::{dns_query_a_servers, http_get_ipv4, resolve_ipv4_deadline};
use crate::utils::{FastMap, FastMapExt as _};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// Default deadline for the plain `collect()` contract; the SWR
/// paths in main pass an explicit deadline instead.
#[allow(dead_code)]
const DEFAULT_TIMEOUT_MS: u64 = 150;
const OPENDNS_SERVERS: [Ipv4Addr; 2] = [
    Ipv4Addr::new(208, 67, 222, 222),
    Ipv4Addr::new(208, 67, 220, 220),
];

/// A public IP answer must be a globally routable address: a
/// private, CGNAT, documentation or reserved answer means a
/// spoofed/misconfigured response, not our public address.
fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || a == 0
        || (a == 100 && (64..128).contains(&b)) // CGNAT
        || (a == 192 && b == 0) // 192.0.0.0/24 special
        || a >= 240) // reserved
}

fn validated(text: String) -> Option<String> {
    let ip: Ipv4Addr = text.trim().parse().ok()?;
    is_public_ipv4(ip).then(|| ip.to_string())
}

pub fn collect_with_deadline(
    primary_host: &str,
    fallback_host: &str,
    deadline: Instant,
) -> Option<(String, FastMap<String, String>)> {
    let ip_str = if primary_host.contains("opendns") {
        dns_query_a_servers(primary_host, &OPENDNS_SERVERS, deadline)
            .filter(|ip| is_public_ipv4(*ip))
            .map(|ip| ip.to_string())
            .or_else(|| {
                let host_ip = resolve_ipv4_deadline(fallback_host, deadline)?;
                http_get_ipv4(host_ip, 80, fallback_host, "/", deadline).and_then(validated)
            })
    } else {
        resolve_ipv4_deadline(primary_host, deadline)
            .and_then(|host_ip| {
                http_get_ipv4(host_ip, 80, primary_host, "/", deadline).and_then(validated)
            })
            .or_else(|| {
                let host_ip = resolve_ipv4_deadline(fallback_host, deadline)?;
                http_get_ipv4(host_ip, 80, fallback_host, "/", deadline).and_then(validated)
            })
    }?;

    let mut vars = FastMap::with_capacity(1);
    vars.insert("ip".into(), ip_str.clone());
    Some((ip_str, vars))
}

#[allow(dead_code)]
pub fn collect() -> Option<(String, FastMap<String, String>)> {
    collect_with_deadline(
        "myip.opendns.com",
        "icanhazip.com",
        Instant::now() + Duration::from_millis(DEFAULT_TIMEOUT_MS),
    )
}

#[cfg(test)]
mod tests {
    use super::{is_public_ipv4, validated};
    use std::net::Ipv4Addr;

    #[test]
    fn only_global_answers_are_public() {
        assert!(is_public_ipv4(Ipv4Addr::new(93, 184, 216, 34)));
        for ip in [
            Ipv4Addr::new(192, 168, 1, 1),
            Ipv4Addr::new(10, 0, 0, 1),
            Ipv4Addr::new(100, 64, 0, 1),
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::new(192, 0, 2, 1),
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(0, 0, 0, 0),
        ] {
            assert!(!is_public_ipv4(ip), "{ip}");
        }
        assert_eq!(
            validated("93.184.216.34\n".into()).as_deref(),
            Some("93.184.216.34")
        );
        assert_eq!(validated("93.184.216.34 extra".into()), None);
        assert_eq!(validated("<html>error</html>".into()), None);
    }
}
