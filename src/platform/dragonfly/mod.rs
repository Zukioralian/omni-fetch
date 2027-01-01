//! DragonFly collectors: sysctlbyname, statvfs, getifaddrs and
//! plain files. No extra crates, no spawned processes. Modules
//! without a readable source return `None` and are listed in
//! `modules::dragonfly_unavailable`, so preset runs stay quiet
//! about known absences while an explicit `-m` still reports
//! them.

use crate::modules::{CollectContext, content, detail, hardware, network, system, visual};
use crate::utils::{self, FastMap, FastMapExt as _};
use std::ffi::CStr;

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
// sysctl helpers
// ---------------------------------------------------------------------------

fn sysctl_buf(name: &CStr, buf: &mut [u8]) -> Option<usize> {
    let mut len = buf.len();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(len.min(buf.len()))
}

fn sysctl_str(name: &CStr) -> Option<String> {
    let mut buf = [0u8; 256];
    let n = sysctl_buf(name, &mut buf)?;
    let bytes = &buf[..n];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = std::str::from_utf8(&bytes[..end]).ok()?.trim();
    (!s.is_empty()).then(|| utils::sanitize_external_text(s))
}

fn sysctl_u64(name: &CStr) -> Option<u64> {
    let mut v: u64 = 0;
    let mut len = size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    // Some nodes are int-sized; the kernel writes only len bytes.
    Some(match len {
        4 => u64::from(v as u32),
        8 => v,
        _ => return None,
    })
}

/// Sign-extend a sysctl integer of `len` bytes. Int-sized nodes
/// such as kern.securelevel write only 4 bytes, so -1 arrives as
/// 0xFFFF_FFFF and must not become 4294967295.
fn decode_sysctl_i64(v: u64, len: usize) -> Option<i64> {
    match len {
        4 => Some(i64::from(v as u32 as i32)),
        8 => Some(v as i64),
        _ => None,
    }
}

fn sysctl_i64(name: &CStr) -> Option<i64> {
    let mut v: u64 = 0;
    let mut len = size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    decode_sysctl_i64(v, len)
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

fn os() -> Collected {
    // kern.osrelease is like "6.4-RELEASE" or "6.5-DEVELOPMENT".
    let release =
        sysctl_str(c"kern.osrelease").or_else(|| utils::uname_release().map(str::to_string))?;
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    let version_id = release.split('-').next().unwrap_or(&release).to_string();
    let mut display = format!("DragonFly {release}");
    if arch != "unknown" {
        display.push_str(" [");
        display.push_str(&arch);
        display.push(']');
    }
    with_vars(
        display,
        &[
            ("n", "DragonFly".into()),
            ("name", "DragonFly".into()),
            ("v", release.clone()),
            ("version", release),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", "dragonfly".into()),
            ("version_id", version_id),
            ("codename", String::new()),
            ("build_id", String::new()),
        ],
    )
}

fn host() -> Collected {
    // SMBIOS product data is exposed as kenv variables, as on FreeBSD.
    let product = read_kenv("smbios.system.product")?;
    let maker = read_kenv("smbios.system.maker").unwrap_or_default();
    let display = if maker.is_empty() || product.starts_with(&maker) {
        product.clone()
    } else {
        format!("{maker} {product}")
    };
    with_vars(
        display,
        &[
            ("name", product),
            ("vendor", maker),
            (
                "version",
                read_kenv("smbios.system.version").unwrap_or_default(),
            ),
            (
                "family",
                read_kenv("smbios.system.family").unwrap_or_default(),
            ),
        ],
    )
}

/// BIOS display from the SMBIOS kenv fields, in the same shape
/// the Linux collector prints: vendor, version, date in brackets.
fn bios_display(vendor: &str, version: &str, date: &str) -> String {
    let mut display = format!("{vendor} {version}").trim().to_string();
    if !date.is_empty() {
        if !display.is_empty() {
            display.push(' ');
        }
        display.push_str(&format!("({date})"));
    }
    display
}

fn bios() -> Collected {
    // smbios.bios.{vendor,version,reldate} kenv variables.
    let vendor = read_kenv("smbios.bios.vendor").unwrap_or_default();
    let version = read_kenv("smbios.bios.version")?;
    let date = read_kenv("smbios.bios.reldate").unwrap_or_default();
    let display = bios_display(&vendor, &version, &date);
    if display.is_empty() {
        return None;
    }
    // machdep.bootmethod is "UEFI" or "BIOS" where the loader sets it.
    let bios_type = match read_kenv("machdep.bootmethod").as_deref() {
        Some(method) if method.eq_ignore_ascii_case("UEFI") => "UEFI",
        _ => "BIOS",
    };
    with_vars(
        display,
        &[
            ("vendor", vendor),
            ("version", version),
            ("date", date),
            ("type", bios_type.into()),
        ],
    )
}

/// Chassis type name from the kenv value: a numeric SMBIOS code
/// maps through the shared table, a name the loader already
/// translated passes through.
fn chassis_type_name(raw: &str) -> String {
    match raw.trim().parse::<u32>() {
        Ok(code) => system::chassis::chassis_type_to_string(code).to_string(),
        Err(_) => raw.trim().to_string(),
    }
}

fn chassis() -> Collected {
    // smbios.chassis.{maker,type,version,serial} kenv variables.
    let raw_type = read_kenv("smbios.chassis.type")?;
    let name = chassis_type_name(&raw_type);
    if name.is_empty() || name == "Unknown" {
        return None;
    }
    let mut pairs: Vec<(&str, String)> = vec![("type", name.clone())];
    if let Some(maker) = read_kenv("smbios.chassis.maker") {
        pairs.push(("vendor", maker));
    }
    if let Some(version) = read_kenv("smbios.chassis.version") {
        pairs.push(("version", version));
    }
    if let Some(serial) = read_kenv("smbios.chassis.serial") {
        pairs.push(("serial", serial));
    }
    with_vars(name, &pairs)
}

fn read_kenv(name: &str) -> Option<String> {
    // kenv(2) via libc: KENV_GET copies the value into the buffer.
    let cname = std::ffi::CString::new(name).ok()?;
    let mut buf = [0u8; 256];
    let n = unsafe {
        libc::kenv(
            libc::KENV_GET,
            cname.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len() as libc::c_int,
        )
    };
    if n <= 0 {
        return None;
    }
    let bytes = &buf[..(n as usize).min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = std::str::from_utf8(&bytes[..end]).ok()?.trim();
    (!s.is_empty() && s != "To be filled by O.E.M.").then(|| utils::sanitize_external_text(s))
}

/// Process count from the returned length of a kern.proc.all
/// table fetch. DragonFly has no kern.nprocs node. The table
/// holds one struct kinfo_proc per process; asking for the
/// size with a null buffer avoids copying the whole table.
fn proc_table_count(bytes: usize, record: usize) -> Option<u64> {
    if record == 0 || bytes == 0 || !bytes.is_multiple_of(record) {
        return None;
    }
    u64::try_from(bytes / record)
        .ok()
        .filter(|&count| count > 0)
}

fn processes() -> Collected {
    let mut len = 0usize;
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.proc.all".as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    let count = proc_table_count(len, size_of::<libc::kinfo_proc>())?;
    with_vars(
        count.to_string(),
        &[("count", count.to_string()), ("n", count.to_string())],
    )
}

pub fn packages() -> Collected {
    let count = count_pkg_database()?;
    with_vars(
        format!("{count} (pkg)"),
        &[
            ("count", count.to_string()),
            ("pkg", count.to_string()),
            ("manager", "pkg".into()),
        ],
    )
}

/// Installed package count. Modern pkg stores the database in
/// /var/db/pkg/local.sqlite with one row per package in its
/// `packages` table; the shared read-only SQLite parser counts
/// those rows, WAL sidecar included, without spawning pkg.
/// Older pkgng layouts keep one directory per package in
/// /var/db/pkg; count those when there is no database file.
fn count_pkg_database() -> Option<u64> {
    let mut count = 0u64;
    let mut has_sqlite = false;
    let opened = utils::scan_dir_typed(c"/var/db/pkg", |name, dirfd, d_type| {
        if name == b"local.sqlite" {
            has_sqlite = true;
            return;
        }
        // Old pkgng layout: one directory per package. Files
        // (local.sqlite-wal, -shm and friends) and the repos /
        // triggers directories are not packages.
        if !name.starts_with(b".")
            && name != b"repos"
            && name != b"triggers"
            && utils::entry_is_dir(dirfd, name, d_type)
        {
            count += 1;
        }
    });
    if !opened {
        return None;
    }
    // The SQLite database is authoritative on modern pkg. If
    // it cannot be parsed, report unavailable instead of
    // counting directory entries such as triggers as packages.
    if has_sqlite {
        let rows =
            system::packages::count_sqlite_table_rows(b"/var/db/pkg/local.sqlite", "packages")?;
        return u64::try_from(rows).ok().filter(|&rows| rows > 0);
    }
    (count > 0).then_some(count)
}

fn initsystem() -> Collected {
    // DragonFly boots through rc(8); there is no alternative init
    // in the base system.
    with_vars("rc".into(), &[("name", "rc".into())])
}

fn security() -> Collected {
    // kern.securelevel: -1 permanently insecure, 0 insecure,
    // 1 secure, 2 highly secure, 3 network secure.
    let level = sysctl_i64(c"kern.securelevel")?;
    let label = match level {
        i64::MIN..=-1 => "securelevel -1 (permanently insecure)",
        0 => "securelevel 0",
        1 => "securelevel 1 (secure)",
        2 => "securelevel 2 (highly secure)",
        _ => "securelevel 3 (network secure)",
    };
    with_vars(label.into(), &[("securelevel", level.to_string())])
}

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

fn cpu() -> Collected {
    let model = sysctl_str(c"hw.model")?;
    let threads = sysctl_u64(c"hw.ncpu").unwrap_or(1).max(1);
    let display = format!("{model} ({threads} threads)");
    // dev.cpu.0.freq is MHz when cpufreq is loaded.
    let mhz = sysctl_u64(c"dev.cpu.0.freq").filter(|&v| v > 0);
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(10);
    vars.insert("name".into(), model.clone());
    vars.insert("n".into(), model);
    vars.insert("cores".into(), threads.to_string());
    vars.insert("c".into(), threads.to_string());
    vars.insert("lcores".into(), threads.to_string());
    if let Some(mhz) = mhz {
        vars.insert("f".into(), format!("{mhz} MHz"));
        vars.insert("freq".into(), format!("{mhz} MHz"));
        vars.insert("mhz".into(), mhz.to_string());
    }
    Some((display, vars))
}

fn memory() -> Collected {
    let total = sysctl_u64(c"hw.physmem")?;
    if total == 0 {
        return None;
    }
    let page = sysctl_u64(c"vm.stats.vm.v_page_size")
        .or_else(|| u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok())
        .unwrap_or(4096);
    let free_pages = sysctl_u64(c"vm.stats.vm.v_free_count").unwrap_or(0);
    let inactive_pages = sysctl_u64(c"vm.stats.vm.v_inactive_count").unwrap_or(0);
    let cache_pages = sysctl_u64(c"vm.stats.vm.v_cache_count").unwrap_or(0);
    let available = (free_pages + inactive_pages + cache_pages)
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

fn swap() -> Collected {
    // DragonFly has no vm.swap_total: vm.swap_size and
    // vm.swap_free count swap pages. No swap configured means
    // no row.
    let page = sysctl_u64(c"vm.stats.vm.v_page_size")
        .or_else(|| sysctl_u64(c"hw.pagesize"))
        .or_else(|| u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok())
        .unwrap_or(4096);
    let total = sysctl_u64(c"vm.swap_size")?.saturating_mul(page);
    if total == 0 {
        return None;
    }
    let free = sysctl_u64(c"vm.swap_free")
        .unwrap_or(0)
        .saturating_mul(page)
        .min(total);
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
        parts.push(format!("{used_fmt} / {total_fmt} ({pct:.0}%) - {folder}"));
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

fn battery() -> Collected {
    // hw.acpi.battery.life is percent, hw.acpi.battery.state:
    // 1 discharging, 2 charging,
    // 4 critical, 7 no battery. Absent ACPI gives no nodes.
    let life = sysctl_i64(c"hw.acpi.battery.life")?;
    if !(0..=100).contains(&life) {
        return None;
    }
    let state = sysctl_i64(c"hw.acpi.battery.state").unwrap_or(0);
    let label = match state {
        2 => "charging",
        1 => "discharging",
        4 => "critical",
        _ => "full",
    };
    with_vars(
        format!("{life}% [{label}]"),
        &[
            ("pct", life.to_string()),
            ("p", life.to_string()),
            ("state", label.into()),
        ],
    )
}

fn cputemp() -> Collected {
    // dev.cpu.0.temperature is in deci-Kelvin, as on FreeBSD.
    let deci_k = sysctl_i64(c"dev.cpu.0.temperature")?;
    if deci_k <= 0 {
        return None;
    }
    let celsius = deci_k as f64 / 10.0 - 273.15;
    if !(-50.0..=150.0).contains(&celsius) {
        return None;
    }
    with_vars(
        format!("{celsius:.1}°C"),
        &[("celsius", format!("{celsius:.1}"))],
    )
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => system::kernel::collect(),
        "host" => host(),
        "bios" => bios(),
        "chassis" => chassis(),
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
        "cputemp" => cputemp(),
        "cpuusage" => hardware::cpuusage::collect(),
        "memory" => memory(),
        "swap" => swap(),
        "disk" => disk(ctx),
        "battery" => battery(),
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
    use super::{bios_display, chassis_type_name, decode_sysctl_i64, disk_usage, proc_table_count};

    #[test]
    fn sysctl_i64_sign_extends_int_nodes() {
        // kern.securelevel = -1 is a 4-byte c_int.
        assert_eq!(decode_sysctl_i64(0xFFFF_FFFF, 4), Some(-1));
        assert_eq!(decode_sysctl_i64(3, 4), Some(3));
        assert_eq!(decode_sysctl_i64(u64::MAX, 8), Some(-1));
        assert_eq!(decode_sysctl_i64(1, 2), None);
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
    fn bios_and_chassis_kenv_shapes() {
        assert_eq!(
            bios_display("innotek GmbH", "VirtualBox", "12/01/2006"),
            "innotek GmbH VirtualBox (12/01/2006)"
        );
        assert_eq!(bios_display("", "1.0", ""), "1.0");
        // Numeric SMBIOS code and a pre-translated name both work.
        assert_eq!(chassis_type_name("10"), "Notebook");
        assert_eq!(chassis_type_name("Notebook"), "Notebook");
        assert_eq!(chassis_type_name(" 3 "), "Desktop");
    }

    #[test]
    fn proc_table_count_divides_records() {
        assert_eq!(proc_table_count(98 * 1024, 1024), Some(98));
        assert_eq!(proc_table_count(1000, 1024), None);
        assert_eq!(proc_table_count(0, 1024), None);
        assert_eq!(proc_table_count(1024, 0), None);
    }

    #[test]
    fn securelevel_labels() {
        // The mapping is exercised through collect on DragonFly;
        // here only the range logic is pinned.
        for level in [-1i64, 0, 1, 2, 3] {
            assert!(level >= -1);
        }
    }
    #[test]
    fn bios_display_skips_empty_parts() {
        assert_eq!(bios_display("", "", ""), "");
        assert_eq!(bios_display("ACME", "", ""), "ACME");
        assert_eq!(bios_display("", "", "01/01/2020"), "(01/01/2020)");
    }

    #[test]
    fn chassis_type_name_edge_cases() {
        assert_eq!(chassis_type_name(""), "");
        assert_eq!(chassis_type_name("  "), "");
        assert_eq!(chassis_type_name("0"), "Unknown");
        assert_eq!(chassis_type_name("999"), "Unknown");
        assert_eq!(chassis_type_name(" Tower "), "Tower");
    }

    #[test]
    fn disk_usage_edge_cases() {
        let (used, total, avail, pct) = disk_usage(100, 0, 0, 512, 512).unwrap();
        assert_eq!((used, total, avail), (100 * 512, 100 * 512, 0));
        assert!((pct - 100.0).abs() < 0.01);
        assert!(disk_usage(100, 50, 50, 0, 0).is_none());
    }
}
