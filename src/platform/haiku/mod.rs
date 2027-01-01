//! Haiku collectors: `get_system_info` and `get_cpu_info` from
//! the Kernel Kit (`OS.h`), `statvfs`, package directories and
//! plain files. No extra crates, no spawned processes. Modules
//! without a readable source return `None` and are listed in
//! `modules::haiku_unavailable`, so preset runs stay quiet
//! about known absences while an explicit `-m` still reports
//! them.
//!
//! The `system_info` and `cpu_info` layouts below follow the
//! current Haiku headers (`headers/os/kernel/OS.h`):
//! `B_FILE_NAME_LENGTH` is `NAME_MAX` (256) and
//! `B_OS_NAME_LENGTH` is 32. `get_cpu_info` is a macro over
//! `_get_cpu_info_etc` with the element size, so the FFI calls
//! that symbol directly.

use crate::modules::{CollectContext, content, detail, hardware, network, system, visual};
use crate::utils::{self, FastMap, FastMapExt as _};

pub type Collected = Option<(String, FastMap<String, String>)>;

fn needs_vars() -> bool {
    crate::modules::collect_needs_vars()
}

fn display_only(s: String) -> Collected {
    Some((s, FastMap::new()))
}

fn with_vars(display: String, pairs: &[(&str, String)]) -> Collected {
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(pairs.len() + 2);
    for (k, v) in pairs {
        vars.insert((*k).into(), v.clone());
    }
    Some((display, vars))
}

// ---------------------------------------------------------------------------
// Kernel Kit FFI
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct SystemInfo {
    boot_time: i64,
    cpu_count: u32,
    max_pages: u64,
    used_pages: u64,
    cached_pages: u64,
    block_cache_pages: u64,
    ignored_pages: u64,
    needed_memory: u64,
    free_memory: u64,
    max_swap_pages: u64,
    free_swap_pages: u64,
    page_faults: u32,
    max_sems: u32,
    used_sems: u32,
    max_ports: u32,
    used_ports: u32,
    max_threads: u32,
    used_threads: u32,
    max_teams: u32,
    used_teams: u32,
    kernel_name: [libc::c_char; 256],
    kernel_build_date: [libc::c_char; 32],
    kernel_build_time: [libc::c_char; 32],
    kernel_version: i64,
    abi: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CpuInfo {
    active_time: i64,
    enabled: bool,
    current_frequency: u64,
}

unsafe extern "C" {
    fn get_system_info(info: *mut SystemInfo) -> i32;
    fn _get_cpu_info_etc(
        first_cpu: u32,
        cpu_count: u32,
        info: *mut CpuInfo,
        size: libc::size_t,
    ) -> i32;
}

fn system_info() -> Option<SystemInfo> {
    let mut info: SystemInfo = unsafe { std::mem::zeroed() };
    if unsafe { get_system_info(&mut info) } != 0 {
        return None;
    }
    Some(info)
}

fn page_size() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(v).ok().filter(|&v| v > 0).unwrap_or(4096)
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

fn os() -> Collected {
    // uname release carries the Haiku branch on current
    // systems, for example "R1~beta5+development", and plain
    // "1" on older ones. The hrev lives in uname version.
    let release = utils::uname_release().unwrap_or_default().to_string();
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    let name = "Haiku".to_string();
    let mut display = name.clone();
    if !release.is_empty() && release != "1" {
        display.push(' ');
        display.push_str(&release);
    }
    if arch != "unknown" {
        display.push_str(" [");
        display.push_str(&arch);
        display.push(']');
    }
    with_vars(
        display,
        &[
            ("n", name.clone()),
            ("name", name),
            ("v", release.clone()),
            ("version", release.clone()),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", "haiku".into()),
            ("version_id", release),
            ("codename", String::new()),
            ("build_id", String::new()),
        ],
    )
}

fn processes() -> Collected {
    // Teams are the Haiku process unit; used_teams counts
    // them directly, no team walk needed.
    let count = u64::from(system_info()?.used_teams);
    if count == 0 {
        return None;
    }
    with_vars(
        count.to_string(),
        &[("count", count.to_string()), ("n", count.to_string())],
    )
}

pub fn packages() -> Collected {
    let count = count_packages()?;
    with_vars(
        format!("{count} (pkgman)"),
        &[
            ("count", count.to_string()),
            ("pkgman", count.to_string()),
            ("manager", "pkgman".into()),
        ],
    )
}

/// Installed package count. Activated packages live as `.hpkg`
/// files in the packages directory of each installation
/// location: `/boot/system/packages` for the system and
/// `~/config/packages` for the user. Hidden entries and the
/// administrative subdirectory are not packages.
fn count_packages() -> Option<u64> {
    let mut total = 0u64;
    let mut opened_any = false;
    for dir in [c"/boot/system/packages", c"/system/packages"] {
        let mut count = 0u64;
        let opened = utils::scan_dir(dir, |name, _dirfd| {
            if is_package_file(name) {
                count += 1;
            }
        });
        if opened && count > 0 {
            total += count;
            opened_any = true;
            break;
        }
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        let path = format!("{home}/config/packages");
        if let Ok(cpath) = std::ffi::CString::new(path) {
            let mut count = 0u64;
            let opened = utils::scan_dir(&cpath, |name, _dirfd| {
                if is_package_file(name) {
                    count += 1;
                }
            });
            if opened {
                total += count;
                opened_any = true;
            }
        }
    }
    (opened_any && total > 0).then_some(total)
}

fn is_package_file(name: &[u8]) -> bool {
    !name.starts_with(b".") && name.ends_with(b".hpkg")
}

fn initsystem() -> Collected {
    // Haiku boots through launch_daemon; there is no
    // alternative init in the base system.
    with_vars("launch_daemon".into(), &[("name", "launch_daemon".into())])
}

fn de() -> Collected {
    with_vars("Haiku".into(), &[("name", "Haiku".into())])
}

fn wm() -> Collected {
    with_vars("app_server".into(), &[("name", "app_server".into())])
}

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

/// CPU brand string from the x86 CPUID leaves 0x8000_0002 to
/// 0x8000_0004, the same source the kernel reads.
#[cfg(target_arch = "x86_64")]
fn cpu_brand() -> Option<String> {
    use core::arch::x86_64::__cpuid;
    let max_extended = __cpuid(0x8000_0000).eax;
    if max_extended < 0x8000_0004 {
        return None;
    }
    let mut bytes = [0u8; 48];
    for (index, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004]
        .iter()
        .enumerate()
    {
        let regs = __cpuid(*leaf);
        for (slot, value) in [regs.eax, regs.ebx, regs.ecx, regs.edx].iter().enumerate() {
            bytes[index * 16 + slot * 4..index * 16 + slot * 4 + 4]
                .copy_from_slice(&value.to_le_bytes());
        }
    }
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let brand = std::str::from_utf8(&bytes[..end]).ok()?.trim();
    let mut model = String::with_capacity(brand.len());
    for word in brand.split_ascii_whitespace() {
        if !model.is_empty() {
            model.push(' ');
        }
        model.push_str(word);
    }
    (!model.is_empty()).then(|| utils::sanitize_external_text(&model))
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_brand() -> Option<String> {
    None
}

/// Current frequency of the first enabled CPU in Hz, from
/// `get_cpu_info`. Zero when the kernel does not report one.
fn cpu_frequency_hz(cpu_count: u32) -> u64 {
    if cpu_count == 0 || cpu_count > 1024 {
        return 0;
    }
    let mut infos: Vec<CpuInfo> = vec![
        CpuInfo {
            active_time: 0,
            enabled: false,
            current_frequency: 0,
        };
        cpu_count as usize
    ];
    let rc = unsafe {
        _get_cpu_info_etc(
            0,
            cpu_count,
            infos.as_mut_ptr(),
            std::mem::size_of::<CpuInfo>(),
        )
    };
    if rc != 0 {
        return 0;
    }
    infos
        .iter()
        .find(|info| info.enabled && info.current_frequency > 0)
        .map_or(0, |info| info.current_frequency)
}

fn cpu() -> Collected {
    let info = system_info()?;
    let threads = u64::from(info.cpu_count).max(1);
    let model = cpu_brand().or_else(|| utils::uname_machine().map(str::to_string))?;
    let freq_hz = cpu_frequency_hz(info.cpu_count);
    let display = if freq_hz > 0 {
        format!(
            "{model} ({threads} threads) @ {:.2} GHz",
            freq_hz as f64 / 1_000_000_000.0
        )
    } else {
        format!("{model} ({threads} threads)")
    };
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(6);
    vars.insert("name".into(), model.clone());
    vars.insert("n".into(), model);
    vars.insert("cores".into(), threads.to_string());
    vars.insert("c".into(), threads.to_string());
    vars.insert("lcores".into(), threads.to_string());
    Some((display, vars))
}

/// Used, total and percent from page counters. `used_pages`
/// already excludes cached pages in the kernel accounting,
/// so no cache subtraction happens here.
fn memory_usage(max_pages: u64, used_pages: u64, page: u64) -> Option<(u64, u64, u64)> {
    let total = max_pages.checked_mul(page)?;
    if total == 0 {
        return None;
    }
    let used = used_pages.saturating_mul(page).min(total);
    let pct = ((used as u128 * 100 + total as u128 / 2) / total as u128) as u64;
    Some((used, total, pct))
}

fn memory() -> Collected {
    let info = system_info()?;
    let (used, total, pct) = memory_usage(info.max_pages, info.used_pages, page_size())?;
    let available = total - used;
    let used_fmt = utils::format_bytes(used);
    let total_fmt = utils::format_bytes(total);
    let display = format!("{used_fmt} / {total_fmt} ({pct}%)");
    if !needs_vars() {
        return display_only(display);
    }
    let free_fmt = utils::format_bytes(available);
    let mut vars = FastMap::with_capacity(10);
    vars.insert("u".into(), used_fmt.clone());
    vars.insert("used".into(), used_fmt);
    vars.insert("t".into(), total_fmt.clone());
    vars.insert("total".into(), total_fmt);
    vars.insert("f".into(), free_fmt.clone());
    vars.insert("available".into(), free_fmt.clone());
    vars.insert("a".into(), free_fmt.clone());
    vars.insert("free".into(), free_fmt);
    vars.insert("p".into(), pct.to_string());
    vars.insert("pct".into(), pct.to_string());
    Some((display, vars))
}

fn swap() -> Collected {
    let info = system_info()?;
    let page = page_size();
    let total = info.max_swap_pages.saturating_mul(page);
    if total == 0 {
        return None;
    }
    let free = info.free_swap_pages.saturating_mul(page).min(total);
    let used = total - free;
    let pct = ((used as u128 * 100 + total as u128 / 2) / total as u128) as u64;
    let used_fmt = utils::format_bytes(used);
    let total_fmt = utils::format_bytes(total);
    let display = format!("{used_fmt} / {total_fmt} ({pct}%)");
    with_vars(
        display,
        &[
            ("used", used_fmt),
            ("total", total_fmt),
            ("pct", pct.to_string()),
        ],
    )
}

/// Byte counts and the df percentage from raw statvfs fields.
/// The counters are measured in f_frsize units, not f_bsize;
/// f_frsize can be zero on some file systems, where f_bsize
/// is the only unit left.
fn disk_usage(
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_frsize: u64,
    f_bsize: u64,
) -> Option<(u64, u64, u64, f64)> {
    let unit = if f_frsize > 0 { f_frsize } else { f_bsize };
    let total = f_blocks.checked_mul(unit)?;
    if total == 0 {
        return None;
    }
    let free = f_bfree.saturating_mul(unit);
    let avail = f_bavail.saturating_mul(unit);
    let used = total.saturating_sub(free);
    let denom = used.saturating_add(avail);
    let pct = if denom > 0 {
        used as f64 * 100.0 / denom as f64
    } else {
        0.0
    };
    Some((used, total, avail, pct))
}

fn disk(ctx: &CollectContext<'_>) -> Collected {
    // The boot volume mounts at /boot; the root directory is
    // a kernel virtual file system with no useful counters.
    // Extra folders from the config are statvfs'ed the same
    // way and appended.
    let mut parts: Vec<String> = Vec::new();
    let mut vars = FastMap::with_capacity(8);
    let mut folders: Vec<&str> = vec!["/boot"];
    for f in ctx.disk_folders {
        if f != "/boot" {
            folders.push(f);
        }
    }
    for folder in folders {
        let Ok(cpath) = std::ffi::CString::new(folder) else {
            continue;
        };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(cpath.as_ptr(), &mut st) } != 0 {
            continue;
        }
        let Some((used, total, avail, pct)) = disk_usage(
            st.f_blocks as u64,
            st.f_bfree as u64,
            st.f_bavail as u64,
            st.f_frsize as u64,
            st.f_bsize as u64,
        ) else {
            continue;
        };
        let used_fmt = utils::format_bytes(used);
        let total_fmt = utils::format_bytes(total);
        parts.push(format!("{used_fmt} / {total_fmt} ({pct:.0}%) - {folder}"));
        if folder == "/boot" && needs_vars() {
            vars.insert("used".into(), used_fmt);
            vars.insert("total".into(), total_fmt);
            vars.insert("free".into(), utils::format_bytes(avail));
            vars.insert("pct".into(), format!("{pct:.1}"));
            vars.insert("mount".into(), "/boot".into());
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join(", "), vars))
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => system::kernel::collect(),
        "uptime" => system::uptime::collect(),
        "processes" => processes(),
        "packages" => packages(),
        "datetime" => system::datetime::collect(),
        "locale" => system::locale::collect(),
        "users" => system::users::collect(),
        "version" => system::version::collect(),
        "initsystem" => initsystem(),

        "shell" => visual::shell::collect(),
        "terminal" => visual::terminal::collect(),
        "terminalsize" => visual::terminalsize::collect(),
        "editor" => visual::editor::collect(),
        "wm" => wm(),
        "de" => de(),
        "theme" => visual::theme::collect(),
        "icons" => visual::icons::collect(),
        "font" => visual::font::collect(),
        "cursor" => visual::cursor::collect(),
        "wallpaper" => visual::wallpaper::collect(),

        "cpu" => cpu(),
        "cpuusage" => hardware::cpuusage::collect(),
        "memory" => memory(),
        "swap" => swap(),
        "disk" => disk(ctx),
        "displayserver" => wm(),

        "localip" => network::localip::collect(),
        "dns" => network::dns::collect(),
        "publicip" => {
            if ctx.is_network_enabled {
                network::publicip::collect_with_deadline(
                    ctx.publicip_host,
                    ctx.publicip_fallback,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }
        "weather" => {
            if ctx.is_network_enabled {
                network::weather::collect_with_deadline(
                    ctx.weather_ip,
                    ctx.weather_host,
                    ctx.weather_location,
                    ctx.weather_format,
                    ctx.weather_imperial,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }

        "command" => detail::command::collect(),
        "custom" => detail::custom::collect(),
        "quote" => content::quote::collect_with_file(ctx.quotes_file),
        "git" => content::git::collect(),
        "devenv" => content::devenv::collect(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{disk_usage, is_package_file, memory_usage};

    #[test]
    fn package_files_are_hpkg_only() {
        assert!(is_package_file(b"haiku-r1~beta5-1-x86_64.hpkg"));
        assert!(!is_package_file(b"administrative"));
        assert!(!is_package_file(b".hidden.hpkg"));
        assert!(!is_package_file(b"notes.txt"));
    }

    #[test]
    fn memory_pages_to_bytes() {
        assert_eq!(
            memory_usage(1_000_000, 250_000, 4096),
            Some((250_000 * 4096, 1_000_000 * 4096, 25))
        );
        assert_eq!(memory_usage(0, 0, 4096), None);
        let (used, total, pct) = memory_usage(100, 140, 4096).expect("nonzero");
        assert_eq!(used, total);
        assert_eq!(pct, 100);
    }

    #[test]
    fn disk_counts_use_frsize_not_bsize() {
        let (used, total, avail, pct) =
            disk_usage(4_028_787, 3_628_637, 3_628_637, 4096, 32768).expect("nonzero fs");
        assert_eq!(total, 4_028_787 * 4096);
        assert_eq!(used, 400_150 * 4096);
        assert_eq!(avail, 3_628_637 * 4096);
        assert!((pct - 9.93).abs() < 0.01, "pct {pct}");
        assert!(disk_usage(0, 0, 0, 4096, 4096).is_none());
    }
}
