use crate::utils::{self, read_small_file};
use crate::utils::{FastMap, FastMapExt as _};

/// Parse /proc/net/dev into `(iface, rx, tx)` rows. Malformed rows
/// are skipped; counters saturate instead of wrapping.
fn parse_net_dev(content: &str) -> Vec<(String, u64, u64)> {
    let mut rows = Vec::new();
    for line in content.lines() {
        let Some((iface, data)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let mut it = data.split_ascii_whitespace();
        let (Some(rx_s), Some(tx_s)) = (it.next(), it.nth(7)) else {
            continue;
        };
        let (Ok(rx), Ok(tx)) = (rx_s.parse::<u64>(), tx_s.parse::<u64>()) else {
            continue;
        };
        rows.push((iface.to_string(), rx, tx));
    }
    rows
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut buf = [0u8; 4096];
    let heap;
    let content: &str = match read_small_file(c"/proc/net/dev", &mut buf) {
        Some(bytes) if bytes.len() < 4096 => std::str::from_utf8(bytes).ok()?,
        // Many interfaces overflow the stack buffer; the old code
        // silently dropped every interface past 4 KiB.
        _ => {
            heap = crate::utils::read_to_string("/proc/net/dev")?;
            &heap
        }
    };

    let mut total_rx = 0u64;
    let mut total_tx = 0u64;
    for (iface, rx, tx) in parse_net_dev(content) {
        if rx == 0 && tx == 0 {
            continue;
        }
        // Shared operstate snapshot with netadapter. `unknown`
        // only counts with IFF_UP (tun/WireGuard), `down` and
        // `dormant` never do; an interface missing from the sysfs
        // snapshot (raced hot-unplug) is skipped, not assumed up.
        let up = crate::utils::net_ifaces()
            .iter()
            .find(|entry| entry.name == iface)
            .is_some_and(|entry| entry.is_up());
        if !up {
            continue;
        }
        total_rx = total_rx.saturating_add(rx);
        total_tx = total_tx.saturating_add(tx);
    }

    if total_rx > 0 || total_tx > 0 {
        let rx_fmt = utils::format_bytes(total_rx);
        let tx_fmt = utils::format_bytes(total_tx);
        let mut display = String::with_capacity(rx_fmt.len() + tx_fmt.len() + 10);
        display.push_str("RX: ");
        display.push_str(&rx_fmt);
        display.push_str(" | TX: ");
        display.push_str(&tx_fmt);
        if cfg!(target_os = "linux") && !crate::modules::collect_needs_vars() {
            return Some((display, FastMap::new()));
        }
        let mut vars = FastMap::with_capacity(3);
        vars.insert("rx".into(), rx_fmt);
        vars.insert("tx".into(), tx_fmt);
        vars.insert(
            "total".into(),
            utils::format_bytes(total_rx.saturating_add(total_tx)),
        );
        Some((display, vars))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::parse_net_dev;

    #[test]
    fn parses_rows_and_skips_garbage() {
        let content = "Inter-|   Receive                                                |  Transmit\n\
                       face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets\n\
                         lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0\n\
                         eth0: 5000 50 0 0 0 0 0 0 3000 30 0 0 0 0 0 0\n\
                         wg0: 2000 20 0 0 0 0 0 0 1000 10 0 0 0 0 0 0\n\
                         bad: x y\n";
        assert_eq!(
            parse_net_dev(content),
            [
                ("eth0".to_string(), 5000, 3000),
                ("wg0".to_string(), 2000, 1000),
            ]
        );
    }
}
