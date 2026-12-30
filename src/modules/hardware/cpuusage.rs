use crate::utils::{FastMap, FastMapExt as _};

fn online_cpu_count(list: &str) -> Option<u64> {
    list.trim().split(',').try_fold(0u64, |count, range| {
        let width = if let Some((first, last)) = range.split_once('-') {
            let first = first.parse::<u64>().ok()?;
            let last = last.parse::<u64>().ok()?;
            last.checked_sub(first)?.checked_add(1)?
        } else {
            range.parse::<u64>().ok()?;
            1
        };
        count.checked_add(width)
    })
}

fn estimate_load(load: f64, cpus: u64) -> Option<u64> {
    if cpus == 0 || !load.is_finite() || load < 0.0 {
        return None;
    }
    Some((100.0 * load / cpus as f64).min(100.0).round() as u64)
}

#[cfg(test)]
fn estimate(loadavg: &str, cpus: u64) -> Option<u64> {
    let load = loadavg
        .split_ascii_whitespace()
        .next()?
        .parse::<f64>()
        .ok()?;
    estimate_load(load, cpus)
}

fn one_minute_load() -> Option<f64> {
    if let Some(loadavg) =
        crate::utils::loadavg_bytes().and_then(|bytes| std::str::from_utf8(bytes).ok())
        && let Some(load) = loadavg
            .split_ascii_whitespace()
            .next()
            .and_then(|value| value.parse::<f64>().ok())
    {
        return Some(load);
    }
    // Android denies /proc/loadavg to unprivileged apps; sysinfo(2)
    // carries the same 1-minute load, as the loadavg module uses.
    #[cfg(linux_like)]
    {
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        if unsafe { crate::utils::raw_sys::sys_sysinfo(&mut info) } == 0 {
            return Some(info.loads[0] as f64 / (1u64 << 16) as f64);
        }
    }
    None
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared loadavg + cpu/online snapshots with loadavg/cpucache,
    // with the sysinfo fallback Android needs.
    let load = one_minute_load()?;
    // Match the system-wide load, not the affinity of this process. Fall back
    // to libc's online CPU count on systems without the sysfs CPU list.
    let cpus = crate::utils::cpu_online_bytes()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(online_cpu_count)
        .or_else(|| u64::try_from(unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }).ok())?;
    let pct = estimate_load(load, cpus)?.to_string();
    let display = format!("~{pct}%");
    let vars = FastMap::from_array([
        ("pct".into(), pct.clone()),
        ("p".into(), pct.clone()),
        ("usage".into(), pct),
    ]);
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::{estimate, estimate_load, online_cpu_count};

    #[test]
    fn uses_one_minute_load_per_online_cpu_and_caps_the_percent() {
        let cpus = online_cpu_count("0-1,4,7\n").unwrap();
        assert_eq!(cpus, 4);
        assert_eq!(estimate("1.10 4.00 8.00 1/123 45", cpus), Some(28));
        assert_eq!(estimate("0.00 4.00 8.00", cpus), Some(0));
        assert_eq!(estimate("7.20 0.00 0.00", cpus), Some(100));
        assert_eq!(estimate("NaN", cpus), None);
        assert_eq!(estimate("1.00", 0), None);
        // The sysinfo fallback feeds the same estimator: the POCO
        // C85 loadavg of about 18.6 on 8 cores caps at 100%.
        assert_eq!(estimate_load(18.6, 8), Some(100));
        assert_eq!(estimate_load(2.0, 8), Some(25));
        assert_eq!(online_cpu_count("4-1\n"), None);
    }
}
