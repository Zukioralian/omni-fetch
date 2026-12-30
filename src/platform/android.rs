//! Android specifics. The kernel is Linux, so many collectors are the
//! Linux ones (`linux_like` cfg). This module covers the places where
//! Android differs in practice: system properties instead of
//! os-release/SMBIOS, Termux packages, the `/data` volume instead of
//! system partitions, and direct sysfs files where SELinux forbids
//! listing the parent directory.
//!
//! Compiled on every OS so the parsers stay unit-testable on Linux;
//! the collectors are only dispatched to on Android.

use crate::utils::{FastMap, FastMapExt as _};

/// The Android properties omni-fetch reads. Empty string = absent.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct AndroidProps {
    pub model: String,
    pub marketname: String,
    pub manufacturer: String,
    pub brand: String,
    pub device: String,
    pub product_name: String,
    pub board: String,
    pub platform: String,
    pub hardware: String,
    pub boot_hardware: String,
    pub soc_manufacturer: String,
    pub soc_model: String,
    pub chipname: String,
    pub release: String,
    pub sdk: String,
    pub build_id: String,
    pub density: String,
    pub opengles_version: String,
    pub egl: String,
    pub vulkan: String,
    pub locale: String,
    pub dns: [String; 4],
}

impl AndroidProps {
    fn set(&mut self, key: &str, value: &str) {
        let slot = match key {
            "ro.product.model" => &mut self.model,
            "ro.product.marketname" => &mut self.marketname,
            "ro.product.manufacturer" => &mut self.manufacturer,
            "ro.product.brand" => &mut self.brand,
            "ro.product.device" => &mut self.device,
            "ro.product.name" => &mut self.product_name,
            "ro.product.board" => &mut self.board,
            "ro.board.platform" => &mut self.platform,
            "ro.hardware" => &mut self.hardware,
            "ro.boot.hardware" => &mut self.boot_hardware,
            "ro.soc.manufacturer" => &mut self.soc_manufacturer,
            "ro.soc.model" => &mut self.soc_model,
            "ro.chipname" => &mut self.chipname,
            "ro.build.version.release" => &mut self.release,
            "ro.build.version.sdk" => &mut self.sdk,
            "ro.build.id" => &mut self.build_id,
            "ro.sf.lcd_density" => &mut self.density,
            "ro.opengles.version" => &mut self.opengles_version,
            "ro.hardware.egl" => &mut self.egl,
            "ro.hardware.vulkan" => &mut self.vulkan,
            "persist.sys.locale" => &mut self.locale,
            "net.dns1" => &mut self.dns[0],
            "net.dns2" => &mut self.dns[1],
            "net.dns3" => &mut self.dns[2],
            "net.dns4" => &mut self.dns[3],
            _ => return,
        };
        // First non-empty value wins: build.prop files are read in
        // partition order and later partitions must not clobber the
        // system values with empties.
        if slot.is_empty() && !value.is_empty() {
            *slot = value.to_string();
        }
    }

    fn is_complete(&self) -> bool {
        !self.model.is_empty() && !self.release.is_empty() && !self.sdk.is_empty()
    }

    fn platform_name(&self) -> &str {
        if !self.platform.is_empty() {
            &self.platform
        } else if !self.hardware.is_empty() {
            &self.hardware
        } else {
            &self.boot_hardware
        }
    }

    fn soc_name(&self) -> Option<String> {
        let model = if !self.soc_model.is_empty() {
            self.soc_model.as_str()
        } else if !self.chipname.is_empty() {
            self.chipname.as_str()
        } else {
            ""
        };
        if model.is_empty() {
            return None;
        }
        let vendor = normalize_soc_vendor(&self.soc_manufacturer);
        if vendor.is_empty()
            || model
                .to_ascii_lowercase()
                .starts_with(&vendor.to_ascii_lowercase())
        {
            Some(model.to_string())
        } else {
            Some(format!("{vendor} {model}"))
        }
    }
}

fn normalize_soc_vendor(vendor: &str) -> String {
    match vendor.trim().to_ascii_lowercase().as_str() {
        "mediatek" => "MediaTek".to_string(),
        "qualcomm" => "Qualcomm".to_string(),
        "samsung" => "Samsung".to_string(),
        "hisilicon" => "HiSilicon".to_string(),
        "unisoc" => "Unisoc".to_string(),
        _ => vendor.trim().to_string(),
    }
}

/// Parse `key=value` lines from a build.prop file (also the shape of
/// `getprop` output without the brackets). Comments, blank lines and
/// lines without `=` are skipped; values are trimmed.
pub fn parse_build_prop_into(content: &str, props: &mut AndroidProps) {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        props.set(key.trim(), value.trim());
    }
}

/// Parse one `getprop` output line: `[ro.product.model]: [Pixel 8]`.
/// Returns the key/value pair, or `None` for anything else.
pub fn parse_getprop_line(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let rest = line.strip_prefix('[')?;
    let (key, rest) = rest.split_once("]: [")?;
    let value = rest.strip_suffix(']')?;
    Some((key, value))
}

#[cfg(target_os = "android")]
unsafe extern "C" {
    /// bionic system property lookup; the same source `getprop`
    /// reads, without spawning a process. Returns the value length,
    /// 0 when the property is unset. Buffer must hold
    /// `PROP_VALUE_MAX` (92) bytes.
    fn __system_property_get(name: *const libc::c_char, value: *mut libc::c_char) -> libc::c_int;
}

#[cfg(target_os = "android")]
fn system_property(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0u8; 92];
    let len = unsafe { __system_property_get(name.as_ptr(), buf.as_mut_ptr().cast()) };
    if len <= 0 {
        return None;
    }
    let len = (len as usize).min(buf.len() - 1);
    let value = String::from_utf8_lossy(&buf[..len]).into_owned();
    (!value.is_empty()).then_some(value)
}

/// Process-wide property snapshot: `__system_property_get` first
/// (authoritative, reflects runtime overrides), then `getprop` and
/// build.prop files when the core identity properties are missing.
/// Optional properties come from the same property service, so a
/// missing optional value does not justify spawning `getprop` on
/// every run.
pub fn props() -> &'static AndroidProps {
    static CACHE: std::sync::OnceLock<AndroidProps> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut props = AndroidProps::default();
        #[cfg(target_os = "android")]
        for (key, name) in [
            ("ro.product.model", c"ro.product.model"),
            ("ro.product.marketname", c"ro.product.marketname"),
            ("ro.product.manufacturer", c"ro.product.manufacturer"),
            ("ro.product.brand", c"ro.product.brand"),
            ("ro.product.device", c"ro.product.device"),
            ("ro.product.name", c"ro.product.name"),
            ("ro.product.board", c"ro.product.board"),
            ("ro.board.platform", c"ro.board.platform"),
            ("ro.hardware", c"ro.hardware"),
            ("ro.boot.hardware", c"ro.boot.hardware"),
            ("ro.soc.manufacturer", c"ro.soc.manufacturer"),
            ("ro.soc.model", c"ro.soc.model"),
            ("ro.chipname", c"ro.chipname"),
            ("ro.build.version.release", c"ro.build.version.release"),
            ("ro.build.version.sdk", c"ro.build.version.sdk"),
            ("ro.build.id", c"ro.build.id"),
            ("ro.sf.lcd_density", c"ro.sf.lcd_density"),
            ("ro.opengles.version", c"ro.opengles.version"),
            ("ro.hardware.egl", c"ro.hardware.egl"),
            ("ro.hardware.vulkan", c"ro.hardware.vulkan"),
            ("persist.sys.locale", c"persist.sys.locale"),
            ("net.dns1", c"net.dns1"),
            ("net.dns2", c"net.dns2"),
            ("net.dns3", c"net.dns3"),
            ("net.dns4", c"net.dns4"),
        ] {
            if let Some(value) = system_property(name) {
                props.set(key, &value);
            }
        }
        #[cfg(target_os = "android")]
        if !props.is_complete()
            && let Ok(output) = std::process::Command::new("getprop").output()
            && let Ok(text) = String::from_utf8(output.stdout)
        {
            for line in text.lines() {
                if let Some((key, value)) = parse_getprop_line(line) {
                    props.set(key, value);
                }
            }
        }
        if !props.is_complete() {
            for path in [
                "/system/build.prop",
                "/vendor/build.prop",
                "/product/build.prop",
                "/odm/build.prop",
                "/system_ext/build.prop",
            ] {
                if let Some(content) = crate::utils::read_to_string(path) {
                    parse_build_prop_into(&content, &mut props);
                }
            }
        }
        props
    })
}

fn vars_if_needed(pairs: Vec<(&str, String)>) -> FastMap<String, String> {
    if !crate::modules::collect_needs_vars() {
        return FastMap::new();
    }
    let mut vars = FastMap::with_capacity(pairs.len());
    for (key, value) in pairs {
        if !value.is_empty() {
            vars.insert(key.to_string(), value);
        }
    }
    vars
}

/// `os` on Android: `Android 17 [aarch64]`, never the kernel release
/// (that is the `kernel` module's job). The `id` var is `android`,
/// which is also what selects the Android logo.
pub fn os() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let arch = crate::utils::uname_machine()
        .unwrap_or("unknown")
        .to_string();
    let base = if props.release.is_empty() {
        "Android".to_string()
    } else {
        format!("Android {}", props.release)
    };
    let display = if arch != "unknown" {
        format!("{base} [{arch}]")
    } else {
        base
    };
    let mut vars = FastMap::with_capacity(12);
    vars.insert("n".into(), "Android".into());
    vars.insert("name".into(), "Android".into());
    vars.insert("v".into(), props.release.clone());
    vars.insert("version".into(), props.release.clone());
    vars.insert("a".into(), arch.clone());
    vars.insert("arch".into(), arch);
    vars.insert("id".into(), "android".into());
    if !props.sdk.is_empty() {
        vars.insert("sdk".into(), props.sdk.clone());
        vars.insert("version_id".into(), props.sdk.clone());
    }
    if !props.build_id.is_empty() {
        vars.insert("build_id".into(), props.build_id.clone());
    }
    vars.insert("val".into(), display.clone());
    vars.insert("value".into(), display.clone());
    Some((display, vars))
}

/// `host` on Android: the marketing name when the vendor publishes
/// one (`POCO C85`), otherwise manufacturer + model. The model code
/// stays available as `{model}` either way.
pub fn host() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let model = if !props.model.is_empty() {
        props.model.clone()
    } else if !props.device.is_empty() {
        props.device.clone()
    } else {
        return None;
    };
    let vendor = if !props.manufacturer.is_empty() {
        props.manufacturer.clone()
    } else {
        props.brand.clone()
    };
    let display = if !props.marketname.is_empty() {
        props.marketname.clone()
    } else if vendor.is_empty() || model.starts_with(&vendor) {
        model.clone()
    } else {
        format!("{vendor} {model}")
    };
    let vars = vars_if_needed(vec![
        ("name", display.clone()),
        ("model", model),
        ("marketname", props.marketname.clone()),
        ("vendor", vendor),
        ("manufacturer", props.manufacturer.clone()),
        ("brand", props.brand.clone()),
        ("device", props.device.clone()),
        ("product", props.product_name.clone()),
        ("board", props.board.clone()),
    ]);
    Some((display, vars))
}

/// `board` on Android: the SoC, with the platform codename when it
/// differs from the SoC model (`MediaTek MT6769 (mt6768)`). The old
/// board codename (`dew`) stays in `{board}`.
pub fn board() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let platform = props.platform_name().to_string();
    let display = match props.soc_name() {
        Some(soc) => {
            if !platform.is_empty()
                && !soc
                    .to_ascii_lowercase()
                    .contains(&platform.to_ascii_lowercase())
            {
                format!("{soc} ({platform})")
            } else {
                soc
            }
        }
        None if !platform.is_empty() => platform.clone(),
        None if !props.board.is_empty() => props.board.clone(),
        None => return None,
    };
    let vars = vars_if_needed(vec![
        ("name", display.clone()),
        ("vendor", normalize_soc_vendor(&props.soc_manufacturer)),
        ("model", props.soc_model.clone()),
        ("soc", props.soc_model.clone()),
        ("platform", platform),
        ("hardware", props.hardware.clone()),
        ("device", props.device.clone()),
        ("board", props.board.clone()),
    ]);
    Some((display, vars))
}

/// Termux dpkg status path under `$PREFIX`, when running in Termux.
fn termux_dpkg_status() -> Option<String> {
    let prefix = crate::utils::env_string(c"PREFIX")?;
    if prefix.is_empty() {
        return None;
    }
    Some(format!("{prefix}/var/lib/dpkg/status"))
}

/// Count installed packages in a dpkg status file: one
/// `Status: install ok installed` line per installed package.
pub fn count_dpkg_status(content: &str) -> usize {
    content
        .lines()
        .filter(|line| line.trim() == "Status: install ok installed")
        .count()
}

/// `packages` on Android: Termux packages (dpkg under `$PREFIX`).
/// Outside Termux there is no user package database to count
/// honestly, so the module is empty rather than inventing a number
/// from `/data/app` (not readable without root anyway).
pub fn packages() -> Option<(String, FastMap<String, String>)> {
    let path = termux_dpkg_status()?;
    let content = crate::utils::read_to_string(&path)?;
    let count = count_dpkg_status(&content);
    if count == 0 {
        return None;
    }
    let display = format!("{count} (termux)");
    let vars = vars_if_needed(vec![
        ("count", display.clone()),
        ("termux", count.to_string()),
    ]);
    Some((display, vars))
}

/// `initsystem` on Android is always Android init (PID 1); the Linux
/// collector's fallback would claim systemd, which is never true here.
pub fn initsystem() -> Option<(String, FastMap<String, String>)> {
    Some(("init".to_string(), FastMap::new()))
}

fn read_trimmed(path: &str) -> Option<String> {
    crate::utils::read_first_line(path).filter(|value| !value.is_empty())
}

fn parse_cpu_list_count(list: &str) -> Option<usize> {
    let mut total = 0usize;
    for part in list.trim().split(',') {
        if part.is_empty() {
            return None;
        }
        let width = if let Some((first, last)) = part.split_once('-') {
            let first = first.trim().parse::<usize>().ok()?;
            let last = last.trim().parse::<usize>().ok()?;
            last.checked_sub(first)?.checked_add(1)?
        } else {
            part.trim().parse::<usize>().ok()?;
            1
        };
        total = total.checked_add(width)?;
    }
    (total > 0).then_some(total)
}

fn online_cpu_count() -> Option<usize> {
    read_trimmed("/sys/devices/system/cpu/online")
        .and_then(|list| parse_cpu_list_count(&list))
        .or_else(|| {
            #[cfg(unix)]
            {
                let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
                usize::try_from(count).ok().filter(|&count| count > 0)
            }
            #[cfg(not(unix))]
            {
                None
            }
        })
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

fn core_name(part: u32) -> Option<&'static str> {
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

fn max_cpu_freq_khz(cores: usize) -> Option<u64> {
    let mut best = 0u64;
    for cpu in 0..cores.max(1) {
        for file in ["cpuinfo_max_freq", "scaling_max_freq", "scaling_cur_freq"] {
            let path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/{file}");
            if let Some(khz) = read_trimmed(&path).and_then(|value| value.parse::<u64>().ok()) {
                best = best.max(khz);
                break;
            }
        }
    }
    (best > 0).then_some(best)
}

fn format_ghz(khz: u64) -> String {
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
    let freq_khz = (cores > 0).then(|| max_cpu_freq_khz(cores)).flatten();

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

fn parse_cache_size_kib(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Some(number) = value.strip_suffix('K') {
        number.trim().parse::<u64>().ok()
    } else if let Some(number) = value.strip_suffix('M') {
        number.trim().parse::<u64>().ok().map(|v| v * 1024)
    } else if let Some(number) = value.strip_suffix('G') {
        number.trim().parse::<u64>().ok().map(|v| v * 1024 * 1024)
    } else {
        value.parse::<u64>().ok().map(|v| v / 1024)
    }
}

fn format_cache_kib(kib: u64) -> String {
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
    let cores = online_cpu_count().unwrap_or(1);
    let mut seen: Vec<(u8, String, String)> = Vec::new();
    let mut totals = [0u64; 4];
    for cpu in 0..cores {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskUsage {
    pub used: u64,
    pub total: u64,
    pub pct: u64,
}

/// The existing disk contract: used is total minus blocks available
/// to an unprivileged user, percent is used over total.
pub fn disk_usage(total_blocks: u64, available_blocks: u64, block_size: u64) -> Option<DiskUsage> {
    let total = total_blocks.checked_mul(block_size)?;
    if total == 0 {
        return None;
    }
    let available = available_blocks.saturating_mul(block_size).min(total);
    let used = total - available;
    let pct = ((used as f64 / total as f64) * 100.0).round() as u64;
    Some(DiskUsage { used, total, pct })
}

fn statfs_usage(path: &str) -> Option<DiskUsage> {
    #[cfg(unix)]
    {
        let c_path = std::ffi::CString::new(path).ok()?;
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut st) } != 0 {
            return None;
        }
        #[cfg(linux_like)]
        let block_size = if st.f_frsize > 0 {
            st.f_frsize as u64
        } else {
            st.f_bsize as u64
        };
        #[cfg(not(linux_like))]
        let block_size = st.f_bsize as u64;
        disk_usage(st.f_blocks as u64, st.f_bavail as u64, block_size)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn disk_display(mount: &str, usage: DiskUsage) -> (String, String, String) {
    let used = crate::utils::format_bytes(usage.used);
    let total = crate::utils::format_bytes(usage.total);
    let display = format!("{mount}: {used} / {total} ({}%)", usage.pct);
    (display, used, total)
}

/// `disk` on Android: user storage, not the read-only system
/// partitions. `statfs` runs on `$HOME` (or another readable path on
/// the same volume) and the row is labelled `/data`. Explicit
/// `disk_folders` keep their own paths and labels.
pub fn disk_with_options(
    folders: &[String],
    age_vars: bool,
) -> Option<(String, FastMap<String, String>)> {
    let mut entries: Vec<(String, DiskUsage)> = Vec::new();
    if folders.is_empty() {
        let mut candidates: Vec<String> = Vec::new();
        for name in [c"HOME", c"PREFIX"] {
            if let Some(path) = crate::utils::env_string(name)
                && !path.is_empty()
            {
                candidates.push(path);
            }
        }
        candidates.extend(
            ["/storage/emulated/0", "/data/user/0", "/data"]
                .into_iter()
                .map(str::to_string),
        );
        for path in candidates {
            if let Some(usage) = statfs_usage(&path) {
                entries.push(("/data".to_string(), usage));
                break;
            }
        }
    } else {
        for folder in folders {
            if let Some(usage) = statfs_usage(folder) {
                entries.push((folder.clone(), usage));
            }
        }
    }
    let (mount, usage) = entries.first()?.clone();
    let displays: Vec<String> = entries
        .iter()
        .map(|(mount, usage)| disk_display(mount, *usage).0)
        .collect();
    let (_, used, total) = disk_display(&mount, usage);
    let mut pairs = vec![
        ("m", mount.clone()),
        ("mount", mount),
        ("u", used.clone()),
        ("used", used),
        ("t", total.clone()),
        ("total", total),
        ("p", usage.pct.to_string()),
        ("pct", usage.pct.to_string()),
    ];
    if age_vars {
        // Android exposes no birth time to an unprivileged app here;
        // keep the variables present and empty, as the Linux
        // collector does when statx has no btime.
        pairs.push(("create_time", String::new()));
        pairs.push(("age_days", String::new()));
    }
    let vars = if crate::modules::collect_needs_vars() || age_vars {
        let mut vars = FastMap::with_capacity(pairs.len());
        for (key, value) in pairs {
            vars.insert(key.to_string(), value);
        }
        vars
    } else {
        FastMap::new()
    };
    Some((displays.join(", "), vars))
}

pub fn disk() -> Option<(String, FastMap<String, String>)> {
    disk_with_options(&[], false)
}

fn gpu_driver_name(props: &AndroidProps) -> Option<String> {
    for candidate in [&props.vulkan, &props.egl] {
        let driver = candidate.trim().to_ascii_lowercase();
        // `meow` is Xiaomi's EGL wrapper, not the GPU driver name.
        if !driver.is_empty() && driver != "meow" {
            return Some(driver);
        }
    }
    // Vendor libraries are visible even when a property is absent.
    #[cfg(unix)]
    for (driver, paths) in [
        (
            "mali",
            &[
                "/vendor/lib64/egl/libGLES_mali.so",
                "/vendor/lib64/hw/vulkan.mali.so",
            ][..],
        ),
        (
            "adreno",
            &[
                "/vendor/lib64/egl/libGLESv2_adreno.so",
                "/vendor/lib64/hw/vulkan.adreno.so",
            ][..],
        ),
        (
            "powervr",
            &[
                "/vendor/lib64/egl/libGLESv2_POWERVR.so",
                "/vendor/lib64/hw/vulkan.powervr.so",
            ][..],
        ),
    ] {
        if paths
            .iter()
            .any(|path| crate::utils::exists_bytes(path.as_bytes()))
        {
            return Some(driver.to_string());
        }
    }
    None
}

fn gpu_display_name(driver: &str) -> String {
    match driver {
        "mali" => "ARM Mali".to_string(),
        "adreno" => "Qualcomm Adreno".to_string(),
        "powervr" | "img" => "Imagination PowerVR".to_string(),
        "xclipse" => "Samsung Xclipse".to_string(),
        "mali-g" => "ARM Mali-G".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

fn gpu_short_name(driver: &str) -> String {
    match driver {
        "mali" => "Mali".to_string(),
        "adreno" => "Adreno".to_string(),
        "powervr" | "img" => "PowerVR".to_string(),
        "xclipse" => "Xclipse".to_string(),
        _ => gpu_display_name(driver),
    }
}

/// `gpu` on Android from the Vulkan/EGL driver properties. No exact
/// silicon model is claimed: the properties only prove the family.
pub fn gpu_with_options(
    hide_integrated: bool,
    _hide_discrete: bool,
) -> Option<(String, FastMap<String, String>)> {
    if hide_integrated {
        return None;
    }
    let driver = gpu_driver_name(props())?;
    let name = gpu_display_name(&driver);
    let vars = vars_if_needed(vec![
        ("name", name.clone()),
        ("type", "Integrated".to_string()),
        ("driver", driver),
    ]);
    Some((name, vars))
}

pub fn gpu() -> Option<(String, FastMap<String, String>)> {
    gpu_with_options(false, false)
}

pub fn gpudriver() -> Option<(String, FastMap<String, String>)> {
    let driver = gpu_driver_name(props())?;
    let vars = vars_if_needed(vec![("driver", driver.clone())]);
    Some((driver, vars))
}

pub fn vulkan() -> Option<(String, FastMap<String, String>)> {
    if props().vulkan.trim().is_empty() {
        return None;
    }
    let driver = gpu_driver_name(props())?;
    let name = gpu_short_name(&driver);
    let vars = vars_if_needed(vec![("drivers", name.clone()), ("count", "1".to_string())]);
    Some((name, vars))
}

/// Decode `ro.opengles.version`: major in the high 16 bits, minor in
/// the low 16 (`196610` is OpenGL ES 3.2).
pub fn decode_opengles_version(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let value = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .or_else(|| raw.parse::<u32>().ok())?;
    let major = value >> 16;
    let minor = value & 0xffff;
    if major == 0 || major > 10 || minor > 99 {
        return None;
    }
    Some(format!("{major}.{minor}"))
}

pub fn opengl() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let version = decode_opengles_version(&props.opengles_version)?;
    let renderer = gpu_driver_name(props).map(|driver| gpu_short_name(&driver));
    let display = match &renderer {
        Some(renderer) => format!("OpenGL ES {version} ({renderer})"),
        None => format!("OpenGL ES {version}"),
    };
    let vars = vars_if_needed(vec![
        ("drivers", renderer.clone().unwrap_or_default()),
        (
            "count",
            if renderer.is_some() { "1" } else { "0" }.to_string(),
        ),
        ("version", version),
        ("renderer", renderer.unwrap_or_default()),
    ]);
    Some((display, vars))
}

fn first_direct_file(base: &str, names: &[&str], file: &str) -> Option<(String, String)> {
    for name in names {
        let path = format!("{base}/{name}/{file}");
        if let Some(value) = read_trimmed(&path) {
            return Some((name.to_string(), value));
        }
    }
    None
}

fn direct_file(base: &str, name: &str, file: &str) -> Option<String> {
    read_trimmed(&format!("{base}/{name}/{file}"))
}

/// `battery` on Android by known power-supply names. SELinux often
/// forbids listing `/sys/class/power_supply`; a direct file may
/// still be readable. If every direct path is denied, the module is
/// empty and `--all` stays quiet.
pub fn battery() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/power_supply";
    let names = ["battery", "Battery", "BAT0", "bat0", "bms"];
    let (name, capacity_raw) = first_direct_file(base, &names, "capacity")?;
    let capacity = capacity_raw.parse::<u64>().ok().filter(|&v| v <= 100)?;
    if direct_file(base, &name, "present").as_deref() == Some("0") {
        return None;
    }
    if direct_file(base, &name, "scope").is_some_and(|scope| scope.eq_ignore_ascii_case("Device")) {
        return None;
    }
    let status = direct_file(base, &name, "status").unwrap_or_else(|| "Unknown".to_string());
    let charging = status.eq_ignore_ascii_case("charging");
    let discharging = status.eq_ignore_ascii_case("discharging");
    let full = status.eq_ignore_ascii_case("full");
    let display = format!("{capacity}% [{status}]");
    let mut pairs = vec![
        ("p", capacity.to_string()),
        ("pct", capacity.to_string()),
        ("status", format!(" ({status})")),
        ("s", status.clone()),
        ("raw_status", status.to_ascii_lowercase()),
        ("charging", (charging || full).to_string()),
        ("discharging", discharging.to_string()),
    ];
    if let Some(cycles) = direct_file(base, &name, "cycle_count") {
        pairs.push(("cycle_count", cycles));
    }
    if let Some(temp) = direct_file(base, &name, "temp")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|&temp| (-500..=1500).contains(&temp))
    {
        pairs.push(("temp", format!("{:.1}°C", temp as f64 / 10.0)));
    }
    if let (Some(now), Some(full_energy)) = (
        direct_file(base, &name, "energy_now").and_then(|v| v.parse::<u64>().ok()),
        direct_file(base, &name, "energy_full").and_then(|v| v.parse::<u64>().ok()),
    ) && full_energy > 0
    {
        pairs.push(("energy_now", now.to_string()));
        pairs.push(("energy_full", full_energy.to_string()));
        pairs.push(("wh", format!("{:.1} Wh", now as f64 / 1_000_000.0)));
        pairs.push(("watthours", format!("{:.1}", now as f64 / 1_000_000.0)));
        if let Some(design) =
            direct_file(base, &name, "energy_full_design").and_then(|v| v.parse::<u64>().ok())
            && design > 0
        {
            let health = full_energy as f64 * 100.0 / design as f64;
            if health <= 150.0 {
                let text = format!("{health:.1}");
                pairs.push((
                    "health_pct",
                    text.strip_suffix(".0").map(str::to_string).unwrap_or(text),
                ));
            }
        }
    }
    Some((display, vars_if_needed(pairs)))
}

/// `poweradapter` on Android by known power-supply names; only an
/// online adapter is shown, matching the Linux collector.
pub fn poweradapter() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/power_supply";
    for name in [
        "ac",
        "AC",
        "usb",
        "USB",
        "usb_c",
        "usb_pd",
        "usb_type_c",
        "charger",
        "wireless",
    ] {
        if direct_file(base, name, "online").as_deref() != Some("1") {
            continue;
        }
        if direct_file(base, name, "present").as_deref() == Some("0") {
            continue;
        }
        if direct_file(base, name, "scope")
            .is_some_and(|scope| scope.eq_ignore_ascii_case("Device"))
        {
            continue;
        }
        let kind = direct_file(base, name, "type").unwrap_or_else(|| name.to_string());
        let label = if kind.eq_ignore_ascii_case("mains") || name.eq_ignore_ascii_case("ac") {
            "AC"
        } else if kind.to_ascii_lowercase().contains("wireless") {
            "Wireless"
        } else {
            "USB-C"
        };
        let watts = direct_file(base, name, "power_now")
            .or_else(|| direct_file(base, name, "input_power_limit"))
            .and_then(|value| value.parse::<u64>().ok())
            .map(|microwatts| microwatts / 1_000_000)
            .filter(|&watts| watts > 0);
        let display = match watts {
            Some(watts) => format!("{label} ({watts} W)"),
            None => label.to_string(),
        };
        let mut pairs = vec![("online", "true".to_string()), ("type", kind)];
        if let Some(watts) = watts {
            pairs.push(("wattage", watts.to_string()));
        }
        if let Some(manufacturer) = direct_file(base, name, "manufacturer") {
            pairs.push(("manufacturer", manufacturer));
        }
        if let Some(model) = direct_file(base, name, "model_name") {
            pairs.push(("model", model));
        }
        if let Some(serial) = direct_file(base, name, "serial_number") {
            pairs.push(("serial", serial));
        }
        return Some((display, vars_if_needed(pairs)));
    }
    None
}

/// `brightness` on Android by known backlight names.
pub fn brightness() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/backlight";
    for name in [
        "lcd-backlight",
        "panel0-backlight",
        "backlight",
        "lcd0-backlight",
        "disp-bl",
        "mtk-backlight",
    ] {
        let current = direct_file(base, name, "actual_brightness")
            .or_else(|| direct_file(base, name, "brightness"))
            .and_then(|value| value.parse::<f64>().ok());
        let max =
            direct_file(base, name, "max_brightness").and_then(|value| value.parse::<f64>().ok());
        if let (Some(current), Some(max)) = (current, max)
            && max > 0.0
            && current >= 0.0
        {
            let pct = ((current / max) * 100.0).round().min(100.0) as u64;
            let vars = vars_if_needed(vec![("pct", pct.to_string())]);
            return Some((format!("{pct}%"), vars));
        }
    }
    None
}

fn parse_resolution(value: &str) -> Option<String> {
    let value = value.trim();
    let first = value.lines().next()?.trim();
    let normalized = first.replace(',', "x");
    let (width, height_and_rest) = normalized.split_once('x')?;
    let height: String = height_and_rest
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    let width = width.trim().parse::<u64>().ok()?;
    let height_len = height.len();
    let height = height.parse::<u64>().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    // DRM modes may carry a refresh suffix (`1080x2400@120` or
    // `1080x2400 120.00`); keep it when it is already there.
    let rest = height_and_rest[height_len..].trim();
    if let Some(refresh) = rest.strip_prefix('@') {
        let refresh = refresh.trim();
        if !refresh.is_empty() {
            return Some(format!("{width}x{height}@{refresh}"));
        }
    }
    Some(format!("{width}x{height}"))
}

fn android_resolution() -> Option<String> {
    for path in [
        "/sys/class/graphics/fb0/virtual_size",
        "/sys/class/graphics/fb0/modes",
        "/sys/class/graphics/fb1/virtual_size",
    ] {
        if let Some(value) = crate::utils::read_to_string(path)
            && let Some(resolution) = parse_resolution(&value)
        {
            return Some(resolution);
        }
    }
    for connector in [
        "card0-DSI-1",
        "card0-DSI",
        "card0-eDP-1",
        "card0-LVDS-1",
        "card0-HDMI-A-1",
        "card0-DP-1",
    ] {
        let base = format!("/sys/class/drm/{connector}");
        if read_trimmed(&format!("{base}/status"))
            .is_some_and(|status| status.eq_ignore_ascii_case("disconnected"))
        {
            continue;
        }
        if let Some(modes) = crate::utils::read_to_string(format!("{base}/modes"))
            && let Some(resolution) = parse_resolution(&modes)
        {
            return Some(resolution);
        }
    }
    None
}

pub fn resolution() -> Option<(String, FastMap<String, String>)> {
    let resolution = android_resolution()?;
    let vars = vars_if_needed(vec![("res", resolution.clone())]);
    Some((resolution, vars))
}

pub fn display() -> Option<(String, FastMap<String, String>)> {
    let resolution = android_resolution()?;
    let vars = vars_if_needed(vec![("display", resolution.clone())]);
    Some((resolution, vars))
}

fn normalize_thermal_raw(raw: i64) -> Option<i64> {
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

fn is_termux_env(prefix: Option<&str>, home: Option<&str>) -> bool {
    [prefix, home]
        .into_iter()
        .flatten()
        .any(|path| path.contains("com.termux"))
}

/// `terminal` on Android: Termux is the terminal, `xterm-256color`
/// is only its `$TERM` value.
pub fn terminal() -> Option<(String, FastMap<String, String>)> {
    let prefix = crate::utils::env_trimmed_str(c"PREFIX");
    let home = crate::utils::env_trimmed_str(c"HOME");
    if is_termux_env(prefix, home) {
        return Some(("Termux".to_string(), FastMap::new()));
    }
    if let Some(program) = crate::utils::env_trimmed_str(c"TERM_PROGRAM") {
        return Some((program.to_string(), FastMap::new()));
    }
    crate::utils::env_trimmed_str(c"TERM").map(|term| (term.to_string(), FastMap::new()))
}

/// `locale` on Android: the system locale property wins over the
/// Termux shell's `LANG`.
pub fn locale() -> Option<(String, FastMap<String, String>)> {
    let locale = if !props().locale.is_empty() {
        props().locale.clone()
    } else {
        [c"LC_ALL", c"LC_MESSAGES", c"LANG"]
            .into_iter()
            .find_map(crate::utils::env_trimmed_str)
            .unwrap_or("C")
            .to_string()
    };
    let vars = vars_if_needed(vec![("locale", locale.clone())]);
    Some((locale, vars))
}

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
                if (flags & libc::IFF_RUNNING) != 0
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

fn parse_resolv_conf(content: &str, servers: &mut Vec<String>) {
    for line in content.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(server) = parts.next()
            && !server.is_empty()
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
        if !server.is_empty() && !servers.iter().any(|seen| seen == server) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn poco_props() -> AndroidProps {
        let mut props = AndroidProps::default();
        parse_build_prop_into(
            "ro.product.model=25078PC3EE\n\
             ro.product.marketname=POCO C85\n\
             ro.product.manufacturer=Xiaomi\n\
             ro.product.brand=POCO\n\
             ro.product.device=dew\n\
             ro.product.name=dew_p_eea\n\
             ro.product.board=dew\n\
             ro.board.platform=mt6768\n\
             ro.hardware=mt6768\n\
             ro.boot.hardware=mt6768\n\
             ro.soc.manufacturer=Mediatek\n\
             ro.soc.model=MT6769\n\
             ro.build.version.release=17\n\
             ro.build.version.sdk=37\n\
             ro.build.id=CP2A.260605.016\n\
             ro.sf.lcd_density=320\n\
             ro.opengles.version=196610\n\
             ro.hardware.egl=meow\n\
             ro.hardware.vulkan=mali\n\
             persist.sys.locale=ru-RU\n\
             net.dns1=1.1.1.1\n\
             net.dns2=1.1.1.1\n",
            &mut props,
        );
        props
    }

    #[test]
    fn parses_android_props_including_marketname_and_soc() {
        let props = poco_props();
        assert_eq!(props.model, "25078PC3EE");
        assert_eq!(props.marketname, "POCO C85");
        assert_eq!(props.manufacturer, "Xiaomi");
        assert_eq!(props.brand, "POCO");
        assert_eq!(props.device, "dew");
        assert_eq!(props.product_name, "dew_p_eea");
        assert_eq!(props.board, "dew");
        assert_eq!(props.platform_name(), "mt6768");
        assert_eq!(props.soc_name().as_deref(), Some("MediaTek MT6769"));
        assert_eq!(props.release, "17");
        assert_eq!(props.sdk, "37");
        assert_eq!(props.density, "320");
        assert_eq!(props.locale, "ru-RU");
        assert_eq!(props.dns[0], "1.1.1.1");
    }

    #[test]
    fn first_non_empty_build_prop_value_wins() {
        let mut props = AndroidProps::default();
        parse_build_prop_into("ro.product.model=First\n", &mut props);
        parse_build_prop_into(
            "ro.product.model=Second\nro.build.version.release= 14 \n",
            &mut props,
        );
        assert_eq!(props.model, "First");
        assert_eq!(props.release, "14");
    }

    #[test]
    fn parses_getprop_lines() {
        assert_eq!(
            parse_getprop_line("[ro.product.marketname]: [POCO C85]"),
            Some(("ro.product.marketname", "POCO C85"))
        );
        assert_eq!(
            parse_getprop_line("[ro.build.version.sdk]: [37]"),
            Some(("ro.build.version.sdk", "37"))
        );
        assert_eq!(parse_getprop_line("ro.product.model=Pixel 8"), None);
        assert_eq!(parse_getprop_line(""), None);
        assert_eq!(parse_getprop_line("[broken"), None);
    }

    #[test]
    fn counts_termux_dpkg_status() {
        let status = "Package: bash\nStatus: install ok installed\n\n\
                      Package: coreutils\nStatus: install ok installed\n\n\
                      Package: removed\nStatus: deinstall ok config-files\n";
        assert_eq!(count_dpkg_status(status), 2);
        assert_eq!(count_dpkg_status(""), 0);
    }

    #[test]
    fn cpu_parts_and_layout_match_poco_c85() {
        let cpuinfo = "processor\t: 0\nCPU part\t: 0xd05\n\
                       processor\t: 1\nCPU part\t: 0xd05\n\
                       processor\t: 2\nCPU part\t: 0xd05\n\
                       processor\t: 3\nCPU part\t: 0xd05\n\
                       processor\t: 4\nCPU part\t: 0xd05\n\
                       processor\t: 5\nCPU part\t: 0xd05\n\
                       processor\t: 6\nCPU part\t: 0xd0a\n\
                       processor\t: 7\nCPU part\t: 0xd0a\n";
        let parts = parse_cpu_parts(cpuinfo);
        assert_eq!(parts.len(), 8);
        assert_eq!(
            cpu_layout(&parts).as_deref(),
            Some("6x Cortex-A55 + 2x Cortex-A75")
        );
        assert_eq!(cpu_layout(&[0x9999]), None);
        assert_eq!(parse_cpu_list_count("0-7\n"), Some(8));
        assert_eq!(parse_cpu_list_count("0-1,4,7"), Some(4));
        assert_eq!(parse_cpu_list_count("7-0"), None);
        assert_eq!(format_ghz(2_000_000), "2 GHz");
        assert_eq!(format_ghz(1_700_000), "1.7 GHz");
    }

    #[test]
    fn disk_usage_matches_df_percent_for_poco_storage() {
        // df -k on the device: total 110701536 KiB, available
        // 67790940 KiB, 39%. Blocks here are KiB-sized for the test.
        let usage = disk_usage(110_701_536, 67_790_940, 1024).unwrap();
        assert_eq!(usage.total, 110_701_536 * 1024);
        assert_eq!(usage.used, (110_701_536 - 67_790_940) * 1024);
        assert_eq!(usage.pct, 39);
        assert_eq!(disk_usage(0, 0, 4096), None);
    }

    #[test]
    fn opengles_version_decodes_major_minor() {
        assert_eq!(decode_opengles_version("196610").as_deref(), Some("3.2"));
        assert_eq!(decode_opengles_version("196608").as_deref(), Some("3.0"));
        assert_eq!(decode_opengles_version("0"), None);
        assert_eq!(decode_opengles_version("junk"), None);
    }

    #[test]
    fn gpu_names_stay_at_family_level() {
        let props = poco_props();
        assert_eq!(gpu_driver_name(&props).as_deref(), Some("mali"));
        assert_eq!(gpu_display_name("mali"), "ARM Mali");
        assert_eq!(gpu_short_name("mali"), "Mali");
        assert_eq!(gpu_display_name("adreno"), "Qualcomm Adreno");
    }

    #[test]
    fn direct_path_parsers_are_conservative() {
        assert_eq!(parse_resolution("1080,2400").as_deref(), Some("1080x2400"));
        assert_eq!(
            parse_resolution("1080x2400@120\n1080x2400@60").as_deref(),
            Some("1080x2400@120")
        );
        assert_eq!(parse_resolution("0,0"), None);
        assert_eq!(normalize_thermal_raw(45_000), Some(45));
        assert_eq!(normalize_thermal_raw(45), Some(45));
        assert_eq!(normalize_thermal_raw(0), None);
        assert_eq!(normalize_thermal_raw(999_000), None);
        assert!(is_termux_env(
            Some("/data/data/com.termux/files/usr"),
            Some("/data/data/com.termux/files/home")
        ));
        assert!(!is_termux_env(Some("/usr"), Some("/home/user")));
    }

    #[test]
    fn resolv_conf_parser_dedupes() {
        let mut servers = Vec::new();
        parse_resolv_conf(
            "nameserver 1.1.1.1\nnameserver 1.1.1.1 # dup\nnameserver 8.8.8.8\n",
            &mut servers,
        );
        assert_eq!(servers, ["1.1.1.1", "8.8.8.8"]);
    }
}
