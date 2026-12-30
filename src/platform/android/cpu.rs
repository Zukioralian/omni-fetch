use super::*;

pub(super) fn read_trimmed(path: &str) -> Option<String> {
    crate::utils::read_first_line(path).filter(|value| !value.is_empty())
}

/// Parse a kernel CPU list (`0-3,5,7-8`) into sorted unique ids.
/// Overlapping ranges count once; a list naming more than 1024
/// CPUs is rejected as corrupt rather than allocated.
pub(super) fn parse_cpu_list(list: &str) -> Option<Vec<usize>> {
    let mut ids: Vec<usize> = Vec::new();
    for part in list.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        let (first, last) = match part.split_once('-') {
            Some((first, last)) => (
                first.trim().parse::<usize>().ok()?,
                last.trim().parse::<usize>().ok()?,
            ),
            None => {
                let id = part.parse::<usize>().ok()?;
                (id, id)
            }
        };
        if last < first || last - first >= 1024 {
            return None;
        }
        for id in first..=last {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.len() > 1024 {
            return None;
        }
    }
    ids.sort_unstable();
    (!ids.is_empty()).then_some(ids)
}

pub(super) fn parse_cpu_list_count(list: &str) -> Option<usize> {
    parse_cpu_list(list).map(|ids| ids.len())
}

/// Online CPU ids, not just their count: with a core offline
/// (`0-3,5-7`) iterating `0..count` reads the offline cpu4 and
/// never reaches cpu7, which is often the big core whose max
/// frequency and cache the row is about.
pub(super) fn online_cpu_ids() -> Option<Vec<usize>> {
    if let Some(ids) =
        read_trimmed("/sys/devices/system/cpu/online").and_then(|list| parse_cpu_list(&list))
    {
        return Some(ids);
    }
    #[cfg(unix)]
    {
        let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        usize::try_from(count)
            .ok()
            .filter(|&count| count > 0 && count <= 1024)
            .map(|count| (0..count).collect())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub(super) fn online_cpu_count() -> Option<usize> {
    online_cpu_ids().map(|ids| ids.len())
}

/// ARM `CPU part` values from `/proc/cpuinfo`, in processor order.
pub fn parse_cpu_parts(content: &str) -> Vec<u32> {
    let mut parts = Vec::new();
    for line in content.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim() != "CPU part" {
            continue;
        }
        let value = value.trim();
        let parsed = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .or_else(|| value.parse::<u32>().ok());
        if let Some(part) = parsed {
            parts.push(part);
        }
    }
    parts
}

pub(super) fn core_name(part: u32) -> Option<&'static str> {
    Some(match part {
        0xd03 => "Cortex-A53",
        0xd04 => "Cortex-A35",
        0xd05 => "Cortex-A55",
        0xd06 => "Cortex-A65",
        0xd07 => "Cortex-A57",
        0xd08 => "Cortex-A72",
        0xd09 => "Cortex-A73",
        0xd0a => "Cortex-A75",
        0xd0b => "Cortex-A76",
        0xd0c => "Neoverse N1",
        0xd0d => "Cortex-A77",
        0xd0e => "Cortex-A76AE",
        0xd40 => "Neoverse V1",
        0xd41 => "Cortex-A78",
        0xd42 => "Cortex-A78AE",
        0xd43 => "Cortex-A65AE",
        0xd44 => "Cortex-X1",
        0xd46 => "Cortex-A510",
        0xd47 => "Cortex-A710",
        0xd48 => "Cortex-X2",
        0xd49 => "Neoverse N2",
        0xd4a => "Neoverse E1",
        0xd4b => "Cortex-A78C",
        0xd4c => "Cortex-X1C",
        0xd4d => "Cortex-A715",
        0xd4e => "Cortex-X3",
        0xd4f => "Neoverse V2",
        0xd80 => "Cortex-A520",
        0xd81 => "Cortex-A720",
        0xd82 => "Cortex-X4",
        0xd84 => "Neoverse V3",
        0xd85 => "Cortex-X925",
        0xd87 => "Cortex-A725",
        0xd88 => "Cortex-A520AE",
        0xd89 => "Cortex-A720AE",
        _ => return None,
    })
}

/// `6x Cortex-A55 + 2x Cortex-A75`, grouped in first-seen order.
/// Unknown part numbers keep the whole layout empty rather than
/// printing a guessed core name.
pub fn cpu_layout(parts: &[u32]) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let mut groups: Vec<(&'static str, usize)> = Vec::new();
    for &part in parts {
        let name = core_name(part)?;
        if let Some((_, count)) = groups.iter_mut().find(|(seen, _)| *seen == name) {
            *count += 1;
        } else {
            groups.push((name, 1));
        }
    }
    Some(
        groups
            .iter()
            .map(|(name, count)| format!("{count}x {name}"))
            .collect::<Vec<_>>()
            .join(" + "),
    )
}

/// Highest advertised core frequency. `scaling_cur_freq` is
/// deliberately not a fallback: it is the instantaneous clock,
/// so an idle phone reported a few hundred MHz as its CPU
/// frequency. `cpuinfo_max_freq` is the hardware ceiling,
/// `scaling_max_freq` the policy cap, `base_frequency` the
/// guaranteed base where cpufreq exposes it.
pub(super) fn max_cpu_freq_khz(cpu_ids: &[usize]) -> Option<u64> {
    let mut best = 0u64;
    for &cpu in cpu_ids {
        for file in ["cpuinfo_max_freq", "scaling_max_freq", "base_frequency"] {
            let path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/{file}");
            if let Some(khz) = read_trimmed(&path)
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|&khz| (50_000..=10_000_000).contains(&khz))
            {
                best = best.max(khz);
                break;
            }
        }
    }
    (best > 0).then_some(best)
}

pub(super) fn format_ghz(khz: u64) -> String {
    let ghz = khz as f64 / 1_000_000.0;
    let text = format!("{ghz:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} GHz")
}

/// `cpu` on Android: SoC name from properties, core layout from the
/// ARM part numbers in `/proc/cpuinfo`, and the highest advertised
/// core frequency. The Linux collector needs a `model name` line,
/// which Android cpuinfo does not carry.
pub fn cpu() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let cpuinfo = crate::utils::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let parts = parse_cpu_parts(&cpuinfo);
    let cores = online_cpu_count()
        .or_else(|| (!parts.is_empty()).then_some(parts.len()))
        .unwrap_or(0);
    let layout = cpu_layout(&parts);
    let name = props.soc_name().or_else(|| layout.clone()).or_else(|| {
        let platform = props.platform_name();
        (!platform.is_empty()).then(|| platform.to_string())
    })?;
    let cpu_ids = online_cpu_ids().unwrap_or_default();
    let freq_khz = max_cpu_freq_khz(&cpu_ids);

    let mut display = name.clone();
    let mut details = Vec::new();
    if cores > 0 {
        details.push(format!("{cores} cores"));
    }
    if let Some(layout) = &layout
        && layout != &name
    {
        details.push(layout.clone());
    }
    if let Some(khz) = freq_khz {
        details.push(format!("@ {}", format_ghz(khz)));
    }
    if !details.is_empty() {
        display.push_str(" (");
        display.push_str(&details.join(", "));
        display.push(')');
    }

    let mut pairs = vec![
        ("name", name.clone()),
        ("n", name),
        ("cores", cores.to_string()),
        ("c", cores.to_string()),
        ("lcores", cores.to_string()),
        ("pcores", cores.to_string()),
    ];
    if cores == 0 {
        pairs.retain(|(key, _)| !matches!(*key, "cores" | "c" | "lcores" | "pcores"));
    }
    if let Some(layout) = layout {
        pairs.push(("layout", layout.clone()));
        pairs.push(("microarch", layout.clone()));
        pairs.push(("uarch", layout));
    } else if cores > 0 {
        pairs.push(("layout", format!("{cores}c/{cores}t")));
    }
    if let Some(khz) = freq_khz {
        let mhz = khz / 1000;
        pairs.push(("f", format!("{mhz} MHz")));
        pairs.push(("freq", format!("{mhz} MHz")));
        pairs.push(("mhz", mhz.to_string()));
    }
    Some((display, vars_if_needed(pairs)))
}

pub(super) fn parse_cache_size_kib(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Some(number) = value.strip_suffix('K') {
        number.trim().parse::<u64>().ok()
    } else if let Some(number) = value.strip_suffix('M') {
        number
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(|v| v.checked_mul(1024))
    } else if let Some(number) = value.strip_suffix('G') {
        number
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(|v| v.checked_mul(1024 * 1024))
    } else {
        value.parse::<u64>().ok().map(|v| v / 1024)
    }
}

pub(super) fn format_cache_kib(kib: u64) -> String {
    if kib >= 1024 && kib.is_multiple_of(1024) {
        format!("{}M", kib / 1024)
    } else {
        format!("{kib}K")
    }
}

/// `cpucache` on Android by direct cache-index paths. Directory
/// scans are not needed, and a missing `size` file (the POCO C85
/// case) stays an honest empty result.
pub fn cpucache() -> Option<(String, FastMap<String, String>)> {
    let cpu_ids = online_cpu_ids().unwrap_or_else(|| vec![0]);
    let mut seen: Vec<(u8, String, String)> = Vec::new();
    let mut totals = [0u64; 4];
    for cpu in cpu_ids {
        for index in 0..8 {
            let base = format!("/sys/devices/system/cpu/cpu{cpu}/cache/index{index}");
            let Some(level) = read_trimmed(&format!("{base}/level"))
                .and_then(|value| value.parse::<u8>().ok())
                .filter(|level| (1..=3).contains(level))
            else {
                continue;
            };
            let kind = read_trimmed(&format!("{base}/type")).unwrap_or_default();
            let shared =
                read_trimmed(&format!("{base}/shared_cpu_list")).unwrap_or_else(|| cpu.to_string());
            let key = (level, kind, shared);
            if seen.contains(&key) {
                continue;
            }
            let Some(size) = read_trimmed(&format!("{base}/size"))
                .and_then(|value| parse_cache_size_kib(&value))
                .filter(|&size| size > 0)
            else {
                continue;
            };
            seen.push(key);
            totals[level as usize] += size;
        }
    }
    let mut parts = Vec::new();
    let mut pairs = Vec::new();
    for (level, &total) in totals.iter().enumerate().skip(1).take(3) {
        if total > 0 {
            let formatted = format_cache_kib(total);
            parts.push(format!("L{level}: {formatted}"));
            pairs.push((format!("l{level}"), formatted));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let vars = if crate::modules::collect_needs_vars() {
        let mut vars = FastMap::with_capacity(pairs.len());
        for (key, value) in pairs {
            vars.insert(key, value);
        }
        vars
    } else {
        FastMap::new()
    };
    Some((parts.join(", "), vars))
}

pub(super) fn normalize_thermal_raw(raw: i64) -> Option<i64> {
    // Android thermal zones usually report millidegrees; a few
    // vendor zones report whole degrees.
    let celsius = if (-50..=150).contains(&raw) {
        raw as f64
    } else {
        raw as f64 / 1000.0
    };
    if (-50.0..=150.0).contains(&celsius) && celsius != 0.0 {
        Some(celsius.round() as i64)
    } else {
        None
    }
}

/// `cputemp` on Android by direct thermal-zone paths. Only zones
/// whose type names the CPU/SoC are used.
pub fn cputemp() -> Option<(String, FastMap<String, String>)> {
    for zone in 0..32 {
        let base = format!("/sys/class/thermal/thermal_zone{zone}");
        let Some(kind) = read_trimmed(&format!("{base}/type")) else {
            continue;
        };
        let kind_lower = kind.to_ascii_lowercase();
        let known = kind_lower.contains("cpu")
            || kind_lower.contains("soc")
            || kind_lower.contains("mtktscpu")
            || kind_lower.contains("tscpu")
            || kind_lower == "x86_pkg_temp";
        if !known {
            continue;
        }
        let Some(raw) =
            read_trimmed(&format!("{base}/temp")).and_then(|value| value.parse::<i64>().ok())
        else {
            continue;
        };
        let Some(celsius) = normalize_thermal_raw(raw) else {
            continue;
        };
        let fahrenheit = ((celsius as f64 * 9.0 / 5.0) + 32.0).round() as i64;
        let display = format!("{celsius}°C");
        let color = if celsius < 60 {
            "\x1b[32m"
        } else if celsius <= 80 {
            "\x1b[33m"
        } else {
            "\x1b[31m"
        };
        let vars = vars_if_needed(vec![
            ("temp", display.clone()),
            ("t", display.clone()),
            ("celsius", celsius.to_string()),
            ("c", celsius.to_string()),
            ("fahrenheit", fahrenheit.to_string()),
            ("f", fahrenheit.to_string()),
            ("color", color.to_string()),
            ("reset", "\x1b[0m".to_string()),
        ]);
        return Some((display, vars));
    }
    None
}
