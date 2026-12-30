use crate::utils::{self, parse_u64_bytes, read_small_file};
use crate::utils::{FastMap, FastMapExt as _};

/// Parse /proc/swaps content into `(used, total)` bytes. Malformed
/// lines are skipped instead of aborting the whole module, per-line
/// used is clamped to its size, and the sums saturate: a crafted
/// swaps file must not overflow or print used > total.
fn parse_swaps(bytes: &[u8]) -> Option<(u64, u64)> {
    let mut total_kib = 0u64;
    let mut used_kib = 0u64;
    let mut found = false;

    for (idx, line) in bytes.split(|&b| b == b'\n').enumerate() {
        if idx == 0 || line.is_empty() {
            continue;
        }
        // Format: Filename Type Size Used Priority
        let mut cols = line
            .split(|&b| b == b' ' || b == b'\t')
            .filter(|s| !s.is_empty());
        let (Some(_name), Some(_stype), Some(size), Some(used)) = (
            cols.next(),
            cols.next(),
            cols.next().and_then(parse_u64_bytes),
            cols.next().and_then(parse_u64_bytes),
        ) else {
            continue;
        };
        total_kib = total_kib.saturating_add(size);
        used_kib = used_kib.saturating_add(used.min(size));
        found = true;
    }

    if found && total_kib > 0 {
        Some((
            used_kib.saturating_mul(1024),
            total_kib.saturating_mul(1024),
        ))
    } else {
        None
    }
}

fn collect_proc_swaps() -> Option<(u64, u64)> {
    let mut buf = [0u8; 4096];
    match read_small_file(c"/proc/swaps", &mut buf) {
        Some(bytes) if bytes.len() < 4096 => parse_swaps(bytes),
        // Many swap areas overflow the stack buffer; read whole
        // instead of silently dropping the tail entries.
        _ => {
            let content = crate::utils::read_to_string("/proc/swaps")?;
            parse_swaps(content.as_bytes())
        }
    }
}

fn collect_meminfo() -> Option<(u64, u64)> {
    // Parsed meminfo snapshot shared with memory/physicalmemory.
    let info = crate::utils::meminfo()?;
    if info.swap_total == 0 {
        None
    } else {
        Some((
            info.swap_total
                .saturating_sub(info.swap_free.min(info.swap_total)),
            info.swap_total,
        ))
    }
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let (used, total) = collect_proc_swaps().or_else(collect_meminfo)?;
    let pct = (((used.min(total) as f64 / total as f64) * 100.0).round() as u64).min(100);

    let used_fmt = utils::format_bytes(used);
    let total_fmt = utils::format_bytes(total);
    let mut display = String::with_capacity(used_fmt.len() + total_fmt.len() + 10);
    display.push_str(&used_fmt);
    display.push_str(" / ");
    display.push_str(&total_fmt);
    display.push_str(" (");
    let mut pct_buf = [0u8; 24];
    display.push_str(utils::u64_to_ascii(pct, &mut pct_buf));
    display.push_str("%)");

    let mut vars = FastMap::with_capacity(3);
    vars.insert("used".into(), used_fmt);
    vars.insert("total".into(), total_fmt);
    vars.insert("pct".into(), pct.to_string());
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::parse_swaps;

    #[test]
    fn swaps_sum_clamps_and_skips_bad_lines() {
        let content = b"Filename Type Size Used Priority\n\
                        /swapfile file 1048576 262144 -2\n\
                        garbage line\n\
                        /dev/sda2 partition 2097152 999999999 -3\n";
        // Second area's used clamps to its size; garbage is skipped.
        assert_eq!(
            parse_swaps(content),
            Some(((262144 + 2097152) * 1024, (1048576 + 2097152) * 1024))
        );
        assert_eq!(parse_swaps(b"Filename Type Size Used Priority\n"), None);
        assert_eq!(parse_swaps(b""), None);
    }
}
