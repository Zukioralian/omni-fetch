//! NetBSD collectors: sysctlbyname, statvfs, getifaddrs and plain
//! files. No extra crates, no spawned processes. Modules without a
//! readable source return `None` and are listed in
//! `modules::netbsd_unavailable`, so preset runs stay quiet about
//! known absences while an explicit `-m` still reports them.
//!
//! Battery and CPU temperature have no sysctl source here: both
//! live behind the envsys proplib interface on `/dev/sysmon`.
//! The chassis type is only in the raw SMBIOS table, since
//! `machdep.dmi.chassis-type` repeats the chassis vendor. Those
//! rows stay empty instead of guessing.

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
    // Firmware placeholder strings carry no information.
    let placeholder = matches!(
        s,
        "To be filled by O.E.M."
            | "To Be Filled By O.E.M."
            | "System manufacturer"
            | "System Product Name"
            | "System Version"
            | "Not Specified"
            | "None"
    );
    (!s.is_empty() && !placeholder).then(|| utils::sanitize_external_text(s))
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
    // kern.osrelease is like "10.0" or "10.99.12"; uname carries
    // the same release and the machine architecture.
    let release =
        sysctl_str(c"kern.osrelease").or_else(|| utils::uname_release().map(str::to_string))?;
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    let version_id = release
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or(&release)
        .trim_end_matches('.')
        .to_string();
    let mut display = format!("NetBSD {release}");
    if arch != "unknown" {
        display.push_str(" [");
        display.push_str(&arch);
        display.push(']');
    }
    with_vars(
        display,
        &[
            ("n", "NetBSD".into()),
            ("name", "NetBSD".into()),
            ("v", release.clone()),
            ("version", release),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", "netbsd".into()),
            ("version_id", version_id),
            ("codename", String::new()),
            ("build_id", String::new()),
        ],
    )
}

fn dmi(field: &CStr) -> Option<String> {
    sysctl_str(field)
}

fn host() -> Collected {
    // SMBIOS system data under machdep.dmi on x86; the nodes are
    // absent where firmware publishes no table.
    let product = dmi(c"machdep.dmi.system-product")?;
    let maker = dmi(c"machdep.dmi.system-vendor").unwrap_or_default();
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
                dmi(c"machdep.dmi.system-version").unwrap_or_default(),
            ),
            ("family", String::new()),
        ],
    )
}

fn board() -> Collected {
    let name = dmi(c"machdep.dmi.board-product")?;
    let vendor = dmi(c"machdep.dmi.board-vendor").unwrap_or_default();
    let display = if vendor.is_empty() || name.starts_with(&vendor) {
        name.clone()
    } else {
        format!("{vendor} {name}")
    };
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(4);
    vars.insert("name".into(), name);
    vars.insert("vendor".into(), vendor);
    if let Some(version) = dmi(c"machdep.dmi.board-version") {
        vars.insert("version".into(), version);
    }
    // board-serial is private on NetBSD; it only reads for root.
    if let Some(serial) = dmi(c"machdep.dmi.board-serial") {
        vars.insert("serial".into(), serial);
    }
    Some((display, vars))
}

/// machdep.dmi.bios-date is YYYYMMDD. Print it the way the Linux
/// DMI collector prints bios_date: MM/DD/YYYY. A value that is
/// not eight digits with a plausible month and day passes
/// through unchanged.
fn bios_date_display(raw: &str) -> String {
    let b = raw.as_bytes();
    if b.len() == 8 && b.iter().all(u8::is_ascii_digit) {
        let month = &raw[4..6];
        let day = &raw[6..8];
        if ("01"..="12").contains(&month) && ("01"..="31").contains(&day) {
            return format!("{month}/{day}/{}", &raw[..4]);
        }
    }
    raw.to_string()
}

/// BIOS display from the machdep.dmi fields, in the same shape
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
    let vendor = dmi(c"machdep.dmi.bios-vendor").unwrap_or_default();
    let version = dmi(c"machdep.dmi.bios-version")?;
    let date = dmi(c"machdep.dmi.bios-date")
        .map(|raw| bios_date_display(&raw))
        .unwrap_or_default();
    let display = bios_display(&vendor, &version, &date);
    if display.is_empty() {
        return None;
    }
    // machdep.bootmethod is "UEFI" or "BIOS" on x86 NetBSD.
    let bios_type = match sysctl_str(c"machdep.bootmethod").as_deref() {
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

/// Process count from kern.proc2. The size query alone cannot be
/// divided by the entry size: the kernel adds KERN_PROCSLOP
/// (5 * sizeof(struct kinfo_proc)) to the reported size when no
/// buffer is given. So ask for the size, allocate it, fetch the
/// table with a small entry size (only the count matters, the
/// kernel copies at most elem_size bytes per process), and
/// divide the returned length. Retry with a larger buffer when
/// processes appeared between the two calls.
fn proc2_count() -> Option<u64> {
    const ELEM_SIZE: i32 = 8;
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROC2,
        libc::KERN_PROC_ALL,
        0,
        ELEM_SIZE,
        0,
    ];
    let mut len: usize = 0;
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    for _ in 0..4 {
        let mut buf = vec![0u8; len];
        mib[5] = i32::try_from(len / ELEM_SIZE as usize).unwrap_or(i32::MAX);
        let mut used = len;
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &mut used,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            let count = used / ELEM_SIZE as usize;
            return u64::try_from(count).ok().filter(|&count| count > 0);
        }
        // ENOMEM: the table grew. The kernel reports the needed
        // size in used; grow past it and try again.
        len = used.max(len.saturating_mul(2));
        if len > 64 * 1024 * 1024 {
            return None;
        }
    }
    None
}

fn processes() -> Collected {
    let count = proc2_count()?;
    with_vars(
        count.to_string(),
        &[("count", count.to_string()), ("n", count.to_string())],
    )
}

pub fn packages() -> Collected {
    let count = count_pkgsrc_database()?;
    // pkgin is the binary package manager on top of pkgsrc; name
    // it when it is installed, pkgsrc otherwise.
    let manager = if utils::exists_bytes(b"/usr/pkg/bin/pkgin") {
        "pkgin"
    } else {
        "pkgsrc"
    };
    with_vars(
        format!("{count} ({manager})"),
        &[
            ("count", count.to_string()),
            ("pkg", count.to_string()),
            ("manager", manager.into()),
        ],
    )
}

/// Installed pkgsrc package count: one directory per package in
/// the package database. The database lives in /usr/pkg/pkgdb
/// on current installs and /var/db/pkg on older ones, so the
/// current location is checked first: a leftover /var/db/pkg
/// with a stray entry or two must not shadow the real database.
/// The first directory that holds packages wins, so an empty
/// directory does not shadow the real one either, and the two
/// are never summed. Hidden entries are not packages, and
/// neither are the repos and triggers directories other BSD
/// package databases keep beside the packages.
fn is_package_dir_name(name: &[u8]) -> bool {
    !name.starts_with(b".") && name != b"repos" && name != b"triggers"
}

fn count_pkgsrc_database() -> Option<u64> {
    for path in [c"/usr/pkg/pkgdb", c"/var/db/pkg"] {
        let mut count = 0u64;
        let opened = utils::scan_dir_typed(path, |name, dirfd, d_type| {
            if is_package_dir_name(name) && utils::entry_is_dir(dirfd, name, d_type) {
                count += 1;
            }
        });
        if opened && count > 0 {
            return Some(count);
        }
    }
    None
}

fn initsystem() -> Collected {
    // NetBSD boots through rc(8); there is no alternative init
    // in the base system.
    with_vars("rc".into(), &[("name", "rc".into())])
}

fn securelevel_label(level: i64) -> String {
    match level {
        i64::MIN..=-1 => "securelevel -1 (permanently insecure)".into(),
        0 => "securelevel 0".into(),
        1 => "securelevel 1 (secure)".into(),
        2 => "securelevel 2 (highly secure)".into(),
        _ => format!("securelevel {level}"),
    }
}

fn security() -> Collected {
    // kern.securelevel: -1 permanently insecure, 0 insecure,
    // 1 secure, 2 highly secure.
    let level = sysctl_i64(c"kern.securelevel")?;
    with_vars(
        securelevel_label(level),
        &[("securelevel", level.to_string())],
    )
}

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

fn cpu() -> Collected {
    // machdep.cpu_brand is the CPUID brand string on x86;
    // hw.model is the generic fallback ("Intel 686-class" on
    // amd64, a real model name on many other ports).
    let model = sysctl_str(c"machdep.cpu_brand").or_else(|| sysctl_str(c"hw.model"))?;
    let threads = sysctl_u64(c"hw.ncpu").unwrap_or(1).max(1);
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

/// The leading fields of `struct uvmexp_sysctl`, exported by
/// vm.uvmexp2. Every field is int64_t, in this order: pagesize,
/// pagemask, pageshift, npages, free, active, inactive, paging,
/// wired, zeropages, reserve_pagedaemon, reserve_kernel,
/// freemin, freetarg, inactarg, wiredmax, nswapdev, swpages,
/// swpginuse, swpgonly, then counters this backend does not
/// read. vm.uvmexp is the older struct uvmexp with int fields;
/// vm.uvmexp2 is the 64-bit form.
#[derive(Clone, Copy, Default)]
struct UvmExp {
    pagesize: i64,
    npages: i64,
    free: i64,
    inactive: i64,
    swpages: i64,
    swpginuse: i64,
}

fn parse_uvmexp(fields: &[i64]) -> Option<UvmExp> {
    if fields.len() < 20 || fields[0] <= 0 {
        return None;
    }
    Some(UvmExp {
        pagesize: fields[0],
        npages: fields[3],
        free: fields[4],
        inactive: fields[6],
        swpages: fields[17],
        swpginuse: fields[18],
    })
}

fn uvmexp() -> Option<UvmExp> {
    // The full struct is a few hundred bytes and grows by
    // appending fields; a 512-byte buffer covers the current
    // form with room to spare. The kernel reports the real
    // size in len.
    let mut fields = [0i64; 64];
    let mut len = size_of_val(&fields);
    let rc = unsafe {
        libc::sysctlbyname(
            c"vm.uvmexp2".as_ptr(),
            fields.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    parse_uvmexp(&fields[..(len / size_of::<i64>()).min(fields.len())])
}

fn pages_to_bytes(pages: i64, pagesize: i64) -> u64 {
    u64::try_from(pages.max(0))
        .unwrap_or(0)
        .saturating_mul(u64::try_from(pagesize.max(0)).unwrap_or(0))
}

fn memory() -> Collected {
    let exp = uvmexp();
    // hw.physmem64 is the installed RAM in bytes. The managed
    // page count is the fallback when the node is absent.
    let total = sysctl_u64(c"hw.physmem64")
        .filter(|&total| total > 0)
        .or_else(|| exp.map(|exp| pages_to_bytes(exp.npages, exp.pagesize)))
        .filter(|&total| total > 0)?;
    let Some(exp) = exp else {
        // No page counters: report the total alone rather than
        // inventing a used figure.
        let total_fmt = utils::format_bytes(total);
        return with_vars(
            total_fmt.clone(),
            &[("t", total_fmt.clone()), ("total", total_fmt)],
        );
    };
    // Available is free plus inactive pages: inactive pages are
    // reclaimable without swap-out, the same accounting the
    // FreeBSD backend uses for its inactive and cache pages.
    let available = pages_to_bytes(exp.free.saturating_add(exp.inactive), exp.pagesize).min(total);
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
    // swpages is the swap area in pages, swpginuse the pages in
    // use, both from vm.uvmexp2. No swap configured means no row.
    let exp = uvmexp()?;
    let total = pages_to_bytes(exp.swpages, exp.pagesize);
    if total == 0 {
        return None;
    }
    let used = pages_to_bytes(exp.swpginuse, exp.pagesize).min(total);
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
/// The f_blocks/f_bfree/f_bavail counters are measured in
/// f_frsize units, not f_bsize: on FFSv2 f_bsize is the file
/// system block size (32768) and f_frsize the fragment size
/// (4096), so multiplying by f_bsize inflates every count
/// eightfold. f_frsize can be zero on some file systems, where
/// f_bsize is the only unit left. The percentage follows df,
/// used / (used + available), so reserved blocks count against
/// the user the same way df reports them.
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
    // Root filesystem through statvfs (NetBSD libc has no
    // statfs); extra folders from the config are statvfs'ed the
    // same way and appended.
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

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => system::kernel::collect(),
        "host" => host(),
        "board" => board(),
        "bios" => bios(),
        // chassis: no readable type source, see the module docs.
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
        // cputemp and battery: envsys proplib only, see module docs.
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
    use super::{
        bios_date_display, bios_display, decode_sysctl_i64, disk_usage, is_package_dir_name,
        pages_to_bytes, parse_uvmexp, securelevel_label,
    };

    #[test]
    fn package_dir_names_skip_repos_and_triggers() {
        assert!(is_package_dir_name(b"bash-5.2"));
        assert!(!is_package_dir_name(b"repos"));
        assert!(!is_package_dir_name(b"triggers"));
        assert!(!is_package_dir_name(b".hidden"));
    }

    #[test]
    fn disk_counts_use_frsize_not_bsize() {
        // FFSv2 as in the live test: f_bsize 32768, f_frsize
        // 4096, df -k reported 1600600 used of 16115150 total
        // 1K blocks. In 4096-byte fragments that is 400150 used
        // of 4028787, with the rest free and available.
        let (used, total, avail, pct) =
            disk_usage(4_028_787, 3_628_637, 3_628_637, 4096, 32768).expect("nonzero fs");
        assert_eq!(total, 4_028_787 * 4096);
        assert_eq!(used, 400_150 * 4096);
        assert_eq!(avail, 3_628_637 * 4096);
        assert!((pct - 9.93).abs() < 0.01, "pct {pct}");
        // Reserved blocks: df divides by used + available, so a
        // file system with free-but-reserved space reads fuller
        // than used / total.
        let (_, _, _, pct) = disk_usage(100, 50, 40, 4096, 4096).expect("nonzero fs");
        assert!((pct - 55.56).abs() < 0.01, "pct {pct}");
        // No fragment size: fall back to f_bsize. Empty file
        // system: no row.
        let (_, total, _, _) = disk_usage(10, 5, 5, 0, 512).expect("nonzero fs");
        assert_eq!(total, 5120);
        assert!(disk_usage(0, 0, 0, 4096, 4096).is_none());
    }

    #[test]
    fn sysctl_i64_sign_extends_int_nodes() {
        // kern.securelevel = -1 is a 4-byte c_int.
        assert_eq!(decode_sysctl_i64(0xFFFF_FFFF, 4), Some(-1));
        assert_eq!(decode_sysctl_i64(2, 4), Some(2));
        assert_eq!(decode_sysctl_i64(u64::MAX, 8), Some(-1));
        assert_eq!(decode_sysctl_i64(1, 2), None);
    }

    #[test]
    fn securelevel_labels() {
        assert_eq!(
            securelevel_label(-1),
            "securelevel -1 (permanently insecure)"
        );
        assert_eq!(securelevel_label(0), "securelevel 0");
        assert_eq!(securelevel_label(1), "securelevel 1 (secure)");
        assert_eq!(securelevel_label(2), "securelevel 2 (highly secure)");
        assert_eq!(securelevel_label(3), "securelevel 3");
    }

    #[test]
    fn bios_date_yyyymmdd() {
        assert_eq!(bios_date_display("20140306"), "03/06/2014");
        assert_eq!(bios_date_display("20080807"), "08/07/2008");
        // Not a date: passes through unchanged.
        assert_eq!(bios_date_display("20141306"), "20141306");
        assert_eq!(bios_date_display("06/03/2014"), "06/03/2014");
        assert_eq!(bios_date_display(""), "");
        assert_eq!(
            bios_display("FUJITSU", "V4.6.5.4", "03/06/2014"),
            "FUJITSU V4.6.5.4 (03/06/2014)"
        );
        assert_eq!(bios_display("", "1.0", ""), "1.0");
    }

    #[test]
    fn uvmexp_field_offsets() {
        // pagesize, pagemask, pageshift, npages, free, active,
        // inactive, paging, wired, then the swap counters at
        // 17 and 18.
        let mut fields = [0i64; 24];
        fields[0] = 4096;
        fields[3] = 2_000_000;
        fields[4] = 500_000;
        fields[6] = 300_000;
        fields[17] = 1_000_000;
        fields[18] = 12_345;
        let exp = parse_uvmexp(&fields).expect("full struct parses");
        assert_eq!(exp.pagesize, 4096);
        assert_eq!(exp.npages, 2_000_000);
        assert_eq!(exp.free, 500_000);
        assert_eq!(exp.inactive, 300_000);
        assert_eq!(exp.swpages, 1_000_000);
        assert_eq!(exp.swpginuse, 12_345);
        assert_eq!(
            pages_to_bytes(exp.free + exp.inactive, exp.pagesize),
            800_000 * 4096
        );
        // Short or degenerate images do not parse.
        assert!(parse_uvmexp(&fields[..10]).is_none());
        assert!(parse_uvmexp(&[0i64; 24]).is_none());
        assert_eq!(pages_to_bytes(-5, 4096), 0);
    }
    #[test]
    fn pages_to_bytes_clamps_and_saturates() {
        assert_eq!(pages_to_bytes(0, 4096), 0);
        assert_eq!(pages_to_bytes(10, 0), 0);
        assert_eq!(pages_to_bytes(10, -4096), 0);
        assert_eq!(pages_to_bytes(i64::MAX, i64::MAX), u64::MAX);
    }

    #[test]
    fn disk_usage_edge_cases() {
        // Fully used: 100 percent, nothing available.
        let (used, total, avail, pct) = disk_usage(100, 0, 0, 512, 512).unwrap();
        assert_eq!((used, total, avail), (100 * 512, 100 * 512, 0));
        assert!((pct - 100.0).abs() < 0.01);
        // Empty: 0 percent.
        let (_, _, _, pct) = disk_usage(100, 100, 100, 512, 512).unwrap();
        assert!(pct.abs() < 0.01);
        // Both sizes zero: no row instead of dividing by zero.
        assert!(disk_usage(100, 50, 50, 0, 0).is_none());
    }

    #[test]
    fn bios_display_skips_empty_parts() {
        assert_eq!(bios_display("", "", ""), "");
        assert_eq!(bios_display("ACME", "", ""), "ACME");
        assert_eq!(bios_display("", "", "01/01/2020"), "(01/01/2020)");
        assert_eq!(bios_date_display("20240229"), "02/29/2024");
        assert_eq!(bios_date_display("20240010"), "20240010");
        assert_eq!(bios_date_display("20240100"), "20240100");
        assert_eq!(bios_date_display("2024011"), "2024011");
    }
}
