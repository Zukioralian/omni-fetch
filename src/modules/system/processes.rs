use crate::utils::FastMap;
#[cfg(linux_like)]
use crate::utils::FastMapExt as _;

/// Thread total from /proc/loadavg (`0.10 0.20 0.30 2/345 6789`:
/// running/total kernel scheduling entities). `None` when the
/// field is absent or malformed.
fn threads_from_loadavg(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let field = text.split_ascii_whitespace().nth(3)?;
    let (_, total) = field.split_once('/')?;
    total.parse().ok()
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    #[cfg(linux_like)]
    {
        // Count numeric /proc entries: sysinfo's `procs` field is a
        // u16 thread count that wraps past 65535 threads and counts
        // threads, not processes, so it was neither. The getdents
        // scan is the same one `top` already pays for.
        let mut count = 0u64;
        let opened = crate::utils::scan_dir(c"/proc", |name, _| {
            if !name.is_empty() && name.iter().all(|b| b.is_ascii_digit()) {
                count += 1;
            }
        });
        if !opened {
            return None;
        }
        from_count(count)
    }
    #[cfg(not(linux_like))]
    {
        None
    }
}

#[cfg(linux_like)]
pub(crate) fn from_count(count: u64) -> Option<(String, FastMap<String, String>)> {
    if count == 0 {
        return None;
    }
    let mut buf = [0u8; 24];
    let s = crate::utils::u64_to_ascii(count, &mut buf).to_string();
    if cfg!(target_os = "linux") && !crate::modules::collect_needs_vars() {
        return Some((s, FastMap::new()));
    }
    let mut vars = FastMap::with_capacity(2);
    vars.insert("count".into(), s.clone());
    if let Some(threads) = crate::utils::loadavg_bytes().and_then(threads_from_loadavg) {
        vars.insert("threads".into(), threads.to_string());
    }
    Some((s, vars))
}

#[cfg(test)]
mod tests {
    use super::threads_from_loadavg;

    #[test]
    fn loadavg_thread_total_parsing() {
        assert_eq!(
            threads_from_loadavg(b"0.10 0.20 0.30 2/345 6789\n"),
            Some(345)
        );
        assert_eq!(threads_from_loadavg(b"0.10 0.20 0.30\n"), None);
        assert_eq!(threads_from_loadavg(b"0.10 0.20 0.30 2/x 6789"), None);
        assert_eq!(threads_from_loadavg(b""), None);
    }
}
