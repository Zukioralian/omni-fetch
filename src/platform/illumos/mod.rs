//! illumos collectors: sysinfo(2), sysconf, statvfs, swapctl,
//! getifaddrs and plain files. No extra crates, no spawned
//! processes. Modules without a readable source return `None`
//! and are listed in `modules::illumos_unavailable`, so preset
//! runs stay quiet about known absences while an explicit `-m`
//! still reports them.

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
// sysinfo helpers
// ---------------------------------------------------------------------------

fn sysinfo_str(command: libc::c_int) -> Option<String> {
    let mut buf = [0u8; 256];
    let n = unsafe { libc::sysinfo(command, buf.as_mut_ptr().cast(), buf.len() as libc::c_long) };
    if n <= 0 {
        return None;
    }
    let bytes = &buf[..(n as usize).min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = std::str::from_utf8(&bytes[..end]).ok()?.trim();
    (!s.is_empty()).then(|| utils::sanitize_external_text(s))
}

fn sysconf_u64(name: libc::c_int) -> Option<u64> {
    let v = unsafe { libc::sysconf(name) };
    u64::try_from(v).ok().filter(|&v| v > 0)
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

/// Distribution name and version from the first line of
/// `/etc/release`, for example "OpenIndiana Hipster 2025.10"
/// or "OmniOS r151054". The line is free-form, so the version
/// starts at the first token that starts with a digit or with
/// `r` followed by digits (the OmniOS release shape).
fn parse_release_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // The version starts at the first version-like token after
    // the name and runs to the end of the line, so a suffix
    // after the version stays in the output instead of being
    // cut off or repeated inside the name.
    let mut offset = 0usize;
    for (index, token) in line.split_whitespace().enumerate() {
        let at = line[offset..].find(token).map(|found| offset + found)?;
        offset = at + token.len();
        let version_like = token.chars().next().is_some_and(|c| c.is_ascii_digit())
            || (token.len() > 1
                && token.starts_with('r')
                && token[1..].chars().all(|c| c.is_ascii_digit()));
        if index > 0 && version_like {
            let name = line[..at].trim_end().to_string();
            let version = line[at..].trim_end().to_string();
            return Some((name, version));
        }
    }
    Some((line.to_string(), String::new()))
}

fn os() -> Collected {
    // /etc/release names the distribution; uname only knows the
    // illumos kernel release (5.11) and version string.
    let release_line = utils::read_to_string("/etc/release")
        .and_then(|text| text.lines().next().map(str::to_string));
    let (name, version) = match release_line.as_deref().and_then(parse_release_line) {
        Some(pair) => pair,
        None => (
            sysinfo_str(libc::SI_SYSNAME).unwrap_or_else(|| "illumos".into()),
            utils::uname_release().unwrap_or_default().to_string(),
        ),
    };
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    let id = name
        .split(' ')
        .next()
        .unwrap_or("illumos")
        .to_ascii_lowercase();
    let mut display = name.clone();
    if !version.is_empty() {
        display.push(' ');
        display.push_str(&version);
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
            ("v", version.clone()),
            ("version", version.clone()),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", id),
            ("version_id", version),
            ("codename", String::new()),
            ("build_id", String::new()),
        ],
    )
}

fn host() -> Collected {
    // SI_PLATFORM is the platform name, for example a vendor
    // model string or "i86pc" on generic x86 hardware.
    let platform = sysinfo_str(libc::SI_PLATFORM)?;
    let provider = sysinfo_str(libc::SI_HW_PROVIDER).unwrap_or_default();
    let display = if provider.is_empty() || platform.starts_with(&provider) {
        platform.clone()
    } else {
        format!("{provider} {platform}")
    };
    with_vars(
        display,
        &[
            ("name", platform),
            ("vendor", provider),
            ("version", String::new()),
            ("family", String::new()),
        ],
    )
}

fn processes() -> Collected {
    // illumos procfs lists one numeric directory per process.
    let mut count = 0u64;
    let opened = utils::scan_dir(c"/proc", |name, _dirfd| {
        if !name.is_empty() && name.iter().all(u8::is_ascii_digit) {
            count += 1;
        }
    });
    if !opened || count == 0 {
        return None;
    }
    with_vars(
        count.to_string(),
        &[("count", count.to_string()), ("n", count.to_string())],
    )
}

pub fn packages() -> Collected {
    let (count, manager) = count_packages()?;
    with_vars(
        format!("{count} ({manager})"),
        &[
            ("count", count.to_string()),
            (manager, count.to_string()),
            ("manager", manager.into()),
        ],
    )
}

/// A pkgsrc database entry that names a package. Hidden
/// entries and the repos and triggers directories other BSD
/// package tools keep in the same database are not packages.
fn is_pkgsrc_package_name(name: &[u8]) -> bool {
    !name.starts_with(b".") && name != b"repos" && name != b"triggers"
}

/// Installed package count. IPS keeps one directory per package
/// name under each publisher in `/var/pkg/publisher/*/pkg/`,
/// with the installed version manifests inside it. pkgsrc
/// installs (SmartOS, OmniOS extra) keep one directory per
/// package in the pkg database directory. The first layout
/// found wins; hidden entries are not packages.
fn count_packages() -> Option<(u64, &'static str)> {
    let mut ips = 0u64;
    let opened = utils::scan_dir(c"/var/pkg/publisher", |publisher, dirfd| {
        if publisher.starts_with(b".") {
            return;
        }
        let mut pkg_path = Vec::with_capacity(publisher.len() + 5);
        pkg_path.extend_from_slice(publisher);
        pkg_path.extend_from_slice(b"/pkg");
        let _ = utils::scan_dir_at_typed(dirfd, &pkg_path, |name, pkg_fd, d_type| {
            // Only a real, non-empty directory is an installed
            // package. Files, FIFOs, symlinks and empty stray
            // directories in the database do not count.
            if name.starts_with(b".") || !utils::entry_is_dir(pkg_fd, name, d_type) {
                return;
            }
            let mut has_entry = false;
            let _ = utils::scan_dir_at_while(pkg_fd, name, |_entry, _fd| {
                has_entry = true;
                false
            });
            if has_entry {
                ips += 1;
            }
        });
    });
    if opened && ips > 0 {
        return Some((ips, "ips"));
    }
    for db in [
        c"/opt/local/var/db/pkg",
        c"/var/db/pkg",
        c"/opt/pkg/var/db/pkg",
    ] {
        let mut count = 0u64;
        let opened = utils::scan_dir_typed(db, |name, dirfd, d_type| {
            if is_pkgsrc_package_name(name) && utils::entry_is_dir(dirfd, name, d_type) {
                count += 1;
            }
        });
        if opened && count > 0 {
            return Some((count, "pkgsrc"));
        }
    }
    None
}

fn initsystem() -> Collected {
    // illumos boots through SMF; there is no alternative init
    // in the base system.
    with_vars("smf".into(), &[("name", "smf".into())])
}

unsafe extern "C" {
    fn getzoneid() -> i32;
}

fn security() -> Collected {
    // The zone is the visible isolation boundary: id 0 is the
    // global zone, anything else is a non-global zone.
    let zone = unsafe { getzoneid() };
    if zone < 0 {
        return None;
    }
    let label = if zone == 0 {
        "global zone".to_string()
    } else {
        format!("non-global zone (id {zone})")
    };
    with_vars(label, &[("zoneid", zone.to_string())])
}

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

/// CPU brand string from the x86 CPUID leaves 0x8000_0002 to
/// 0x8000_0004, the same source the kernel reads. illumos has
/// no /proc/cpuinfo and the brand otherwise lives in kstat.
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
    // Collapse the padding runs some vendors leave in the brand.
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

fn cpu() -> Collected {
    let threads = sysconf_u64(libc::_SC_NPROCESSORS_ONLN).unwrap_or(1).max(1);
    let model = cpu_brand()
        .or_else(|| sysinfo_str(libc::SI_ARCHITECTURE))
        .or_else(|| utils::uname_machine().map(str::to_string))?;
    let display = format!("{model} ({threads} threads)");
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

fn memory() -> Collected {
    let page = sysconf_u64(libc::_SC_PAGESIZE).unwrap_or(4096);
    let total = sysconf_u64(libc::_SC_PHYS_PAGES)?.saturating_mul(page);
    if total == 0 {
        return None;
    }
    let available = sysconf_u64(libc::_SC_AVPHYS_PAGES)
        .unwrap_or(0)
        .saturating_mul(page)
        .min(total);
    let used = total - available;
    let pct = ((used as u128 * 100 + total as u128 / 2) / total as u128) as u64;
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

// swapctl(2) is not in the libc crate. The layout is the
// public sys/swap.h one: ste_pages and ste_free count pages.
#[repr(C)]
struct SwapEnt {
    ste_path: *mut libc::c_char,
    ste_start: libc::off_t,
    ste_length: libc::off_t,
    ste_pages: libc::c_long,
    ste_free: libc::c_long,
    ste_flags: libc::c_int,
}

#[repr(C)]
struct SwapTbl {
    swt_n: libc::c_int,
    swt_ent: [SwapEnt; 1],
}

unsafe extern "C" {
    fn swapctl(cmd: libc::c_int, arg: *mut libc::c_void) -> libc::c_int;
}

const SC_LIST: libc::c_int = 2;
const SC_GETNSWP: libc::c_int = 4;

/// Total and free swap pages from a swapctl SC_LIST table.
fn swap_pages(entries: &[(i64, i64)]) -> Option<(u64, u64)> {
    let mut total = 0u64;
    let mut free = 0u64;
    for &(pages, free_pages) in entries {
        if pages > 0 {
            total = total.saturating_add(pages as u64);
            free = free.saturating_add(free_pages.clamp(0, pages) as u64);
        }
    }
    (total > 0).then_some((total, free.min(total)))
}

fn swap() -> Collected {
    // The device count can grow between SC_GETNSWP and SC_LIST.
    // Retry with a fresh count a few times instead of reporting
    // a truncated table or giving up on the first race.
    for _ in 0..4 {
        let count = unsafe { swapctl(SC_GETNSWP, std::ptr::null_mut()) };
        if count <= 0 {
            return None;
        }
        // One MAXPATHLEN path buffer per entry, as SC_LIST
        // requires. The table itself is u64 words so the entry
        // array keeps its 8-byte alignment: an int count, four
        // bytes of padding, then the entries.
        let mut paths: Vec<[u8; 1024]> = vec![[0u8; 1024]; count as usize];
        let words = (8 + count as usize * size_of::<SwapEnt>()).div_ceil(8);
        let mut table: Vec<u64> = vec![0u64; words];
        let tbl = table.as_mut_ptr().cast::<SwapTbl>();
        let listed = unsafe {
            (*tbl).swt_n = count;
            let entries = std::ptr::addr_of_mut!((*tbl).swt_ent).cast::<SwapEnt>();
            for (index, path) in paths.iter_mut().enumerate() {
                (*entries.add(index)).ste_path = path.as_mut_ptr().cast();
            }
            swapctl(SC_LIST, tbl.cast())
        };
        if listed < 0 {
            return None;
        }
        if listed >= count {
            // The table filled up. One more count check tells a
            // stable full table from a device added mid-call.
            let now = unsafe { swapctl(SC_GETNSWP, std::ptr::null_mut()) };
            if now > count {
                continue;
            }
        }
        let entries = unsafe { std::ptr::addr_of!((*tbl).swt_ent).cast::<SwapEnt>() };
        let mut pages = Vec::with_capacity(listed as usize);
        for index in 0..listed as usize {
            let entry = unsafe { &*entries.add(index) };
            pages.push((entry.ste_pages as i64, entry.ste_free as i64));
        }
        let (total_pages, free_pages) = swap_pages(&pages)?;
        let page = sysconf_u64(libc::_SC_PAGESIZE).unwrap_or(4096);
        let total = total_pages.saturating_mul(page);
        let free = free_pages.saturating_mul(page).min(total);
        let used = total - free;
        let pct = ((used as u128 * 100 + total as u128 / 2) / total as u128) as u64;
        let used_fmt = utils::format_bytes(used);
        let total_fmt = utils::format_bytes(total);
        let display = format!("{used_fmt} / {total_fmt} ({pct}%)");
        return with_vars(
            display,
            &[
                ("used", used_fmt),
                ("total", total_fmt),
                ("pct", pct.to_string()),
            ],
        );
    }
    None
}

/// Byte counts and the df percentage from raw statvfs fields.
/// The counters are measured in f_frsize units, not f_bsize;
/// f_frsize can be zero on some file systems, where f_bsize is
/// the only unit left. The percentage follows df, used /
/// (used + available).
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

/// The whole percentage df prints for a usage fraction. df
/// rounds up, so 14.22 percent reads as 15, not 14.
fn df_pct_ceil(pct: f64) -> u64 {
    if pct <= 0.0 {
        0
    } else {
        pct.ceil().min(100.0) as u64
    }
}

fn disk(ctx: &CollectContext<'_>) -> Collected {
    // Root filesystem through statvfs; extra folders from the
    // config are statvfs'ed the same way and appended.
    let mut parts: Vec<String> = Vec::new();
    let mut vars = FastMap::with_capacity(8);
    let mut folders: Vec<&str> = vec!["/"];
    for f in ctx.disk_folders {
        if f != "/" {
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
            st.f_blocks,
            st.f_bfree,
            st.f_bavail,
            st.f_frsize,
            st.f_bsize,
        ) else {
            continue;
        };
        let used_fmt = utils::format_bytes(used);
        let total_fmt = utils::format_bytes(total);
        parts.push(format!(
            "{used_fmt} / {total_fmt} ({}%) - {folder}",
            df_pct_ceil(pct)
        ));
        if folder == "/" && needs_vars() {
            vars.insert("used".into(), used_fmt);
            vars.insert("total".into(), total_fmt);
            vars.insert("free".into(), utils::format_bytes(avail));
            vars.insert("pct".into(), format!("{pct:.1}"));
            vars.insert("mount".into(), "/".into());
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
        "host" => host(),
        "uptime" => system::uptime::collect(),
        "loadavg" => system::loadavg::collect(),
        "processes" => processes(),
        "packages" => packages(),
        "datetime" => system::datetime::collect(),
        "locale" => system::locale::collect(),
        "users" => system::users::collect(),
        "version" => system::version::collect(),
        "initsystem" => initsystem(),
        "security" => security(),

        "shell" => visual::shell::collect(),
        "terminal" => visual::terminal::collect(),
        "terminalsize" => visual::terminalsize::collect(),
        "editor" => visual::editor::collect(),
        "wm" => visual::wm::collect(),
        "de" => visual::de::collect(),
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
        "displayserver" => hardware::displayserver::collect(),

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
    use super::{df_pct_ceil, disk_usage, is_pkgsrc_package_name, parse_release_line, swap_pages};

    #[test]
    fn release_line_shapes() {
        assert_eq!(
            parse_release_line(" OpenIndiana Hipster 2025.10"),
            Some(("OpenIndiana Hipster".into(), "2025.10".into()))
        );
        assert_eq!(
            parse_release_line("OmniOS r151054"),
            Some(("OmniOS".into(), "r151054".into()))
        );
        assert_eq!(
            parse_release_line("OmniOS v11 r151060"),
            Some(("OmniOS v11".into(), "r151060".into()))
        );
        assert_eq!(
            parse_release_line("OmniOS r151060 TESTING"),
            Some(("OmniOS".into(), "r151060 TESTING".into()))
        );
        assert_eq!(
            parse_release_line("illumos 5.11 custom build"),
            Some(("illumos".into(), "5.11 custom build".into()))
        );
        assert_eq!(
            parse_release_line("illumos"),
            Some(("illumos".into(), String::new()))
        );
        assert_eq!(parse_release_line("  "), None);
        assert_eq!(parse_release_line(""), None);
    }

    #[test]
    fn disk_counts_use_frsize_not_bsize() {
        let (used, total, avail, pct) =
            disk_usage(4_028_787, 3_628_637, 3_628_637, 4096, 32768).expect("nonzero fs");
        assert_eq!(total, 4_028_787 * 4096);
        assert_eq!(used, 400_150 * 4096);
        assert_eq!(avail, 3_628_637 * 4096);
        assert!((pct - 9.93).abs() < 0.01, "pct {pct}");
        let (_, _, _, pct) = disk_usage(100, 50, 40, 4096, 4096).expect("nonzero fs");
        assert!((pct - 55.56).abs() < 0.01, "pct {pct}");
        let (_, total, _, _) = disk_usage(10, 5, 5, 0, 512).expect("nonzero fs");
        assert_eq!(total, 5120);
        assert!(disk_usage(0, 0, 0, 4096, 4096).is_none());
    }

    #[test]
    fn disk_percent_rounds_up_like_df() {
        assert_eq!(df_pct_ceil(0.0), 0);
        assert_eq!(df_pct_ceil(0.01), 1);
        assert_eq!(df_pct_ceil(14.22119140625), 15);
        assert_eq!(df_pct_ceil(50.0), 50);
        assert_eq!(df_pct_ceil(99.99), 100);
    }

    #[test]
    fn pkgsrc_package_names_skip_metadata_dirs() {
        assert!(is_pkgsrc_package_name(b"bash-5.2"));
        assert!(!is_pkgsrc_package_name(b".hidden"));
        assert!(!is_pkgsrc_package_name(b"repos"));
        assert!(!is_pkgsrc_package_name(b"triggers"));
    }

    #[test]
    fn swap_pages_sum_and_clamp() {
        assert_eq!(swap_pages(&[(100, 40), (50, 50)]), Some((150, 90)));
        assert_eq!(swap_pages(&[(100, 140)]), Some((100, 100)));
        assert_eq!(swap_pages(&[(100, -5)]), Some((100, 0)));
        assert_eq!(swap_pages(&[(0, 0)]), None);
        assert_eq!(swap_pages(&[]), None);
    }
}
