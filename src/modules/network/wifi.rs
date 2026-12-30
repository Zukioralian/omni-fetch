use crate::utils::{FastMap, FastMapExt as _};

#[derive(Debug, PartialEq)]
struct WifiRow {
    iface: String,
    quality: u64,
    signal_dbm: i64,
}

/// Parse /proc/net/wireless rows, keeping only associated-looking
/// interfaces (non-zero quality and a plausible dBm signal) and
/// returning the strongest. The old code returned the first row
/// verbatim — including unassociated interfaces with quality 0,
/// raw unvalidated strings, and aborted on the first bad line.
fn parse_wireless(content: &str) -> Option<WifiRow> {
    let mut best: Option<WifiRow> = None;
    for line in content.lines() {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty() || iface == "Inter" || iface == "face" {
            continue;
        }
        let mut it = rest.split_ascii_whitespace();
        let (_status, Some(quality), Some(signal)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let quality: u64 = match quality.trim_end_matches('.').parse() {
            Ok(q) if q <= 100 => q,
            _ => continue,
        };
        let signal_dbm: i64 = match signal.trim_end_matches('.').parse() {
            Ok(s) if (-120..=0).contains(&s) => s,
            _ => continue,
        };
        if quality == 0 || signal_dbm == 0 {
            continue; // not associated
        }
        let row = WifiRow {
            iface: crate::utils::sanitize_external_text(iface),
            quality,
            signal_dbm,
        };
        if best.as_ref().is_none_or(|b| row.quality > b.quality) {
            best = Some(row);
        }
    }
    best
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut buf = [0u8; 4096];
    let content =
        crate::utils::read_file_at_cow(libc::AT_FDCWD, b"/proc/net/wireless", b"", &mut buf)?;
    let content = std::str::from_utf8(&content).ok()?;
    let row = parse_wireless(content)?;
    let display = format!(
        "{} (Quality: {}, Signal: {} dBm)",
        row.iface, row.quality, row.signal_dbm
    );
    let mut vars = FastMap::with_capacity(4);
    vars.insert("interface".into(), row.iface);
    vars.insert("quality".into(), row.quality.to_string());
    vars.insert("signal".into(), row.signal_dbm.to_string());
    vars.insert("dbm".into(), row.signal_dbm.to_string());
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::parse_wireless;

    #[test]
    fn picks_strongest_associated_interface() {
        let content = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n\
                        face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n\
                        wlan0: 0000   0.  -256.  -256.       0      0      0      0      0        0\n\
                        wlan1: 0000  45.   -65.  -95.       0      0      0      0      0        0\n\
                        wlan2: 0000  70.   -40.  -95.       0      0      0      0      0        0\n";
        let row = parse_wireless(content).unwrap();
        assert_eq!(row.iface, "wlan2");
        assert_eq!(row.quality, 70);
        assert_eq!(row.signal_dbm, -40);
        // Only unassociated rows: unavailable, not quality 0.
        let content = " wlan0: 0000   0.  -256.  -256.       0\n";
        assert_eq!(parse_wireless(content), None);
    }
}
