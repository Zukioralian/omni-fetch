//! OpenBSD collectors: sysctl by MIB, statvfs, getifaddrs and
//! plain files. OpenBSD libc has no `sysctlbyname`, so every
//! read goes through a numeric MIB. No extra crates, no spawned
//! processes. Modules without a readable source return `None`
//! and are listed in `modules::openbsd_unavailable`, so preset
//! runs stay quiet about known absences while an explicit `-m`
//! still reports them.
//!
//! Battery and CPU temperature live behind the hw.sensors
//! interface, not a plain sysctl value. Board, BIOS and chassis
//! data have no sysctl nodes. Those rows stay empty instead of
//! guessing.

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
// sysctl helpers (MIB form; OpenBSD has no sysctlbyname)
// ---------------------------------------------------------------------------

// Second-level names the libc crate does not export.
const HW_MACHINE: libc::c_int = 1;
const HW_MODEL: libc::c_int = 2;
const HW_VENDOR: libc::c_int = 14;
const HW_PRODUCT: libc::c_int = 15;
const HW_VERSION: libc::c_int = 16;
const HW_PHYSMEM64: libc::c_int = 19;
const VM_UVMEXP: libc::c_int = 4;

fn sysctl_buf(mib: &mut [libc::c_int], buf: &mut [u8]) -> Option<usize> {
    let mut len = buf.len();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(len.min(buf.len()))
}

fn sysctl_str(mib: &mut [libc::c_int]) -> Option<String> {
    let mut buf = [0u8; 256];
    let n = sysctl_buf(mib, &mut buf)?;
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

fn sysctl_u64(mib: &mut [libc::c_int]) -> Option<u64> {
    let mut v: u64 = 0;
    let mut len = size_of::<u64>();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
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

fn sysctl_i64(mib: &mut [libc::c_int]) -> Option<i64> {
    let mut v: u64 = 0;
    let mut len = size_of::<u64>();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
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
    // kern.osrelease is like "7.6"; uname carries the same
    // release and the machine architecture.
    let release = sysctl_str(&mut [libc::CTL_KERN, libc::KERN_OSRELEASE])
        .or_else(|| utils::uname_release().map(str::to_string))?;
    let arch = sysctl_str(&mut [libc::CTL_HW, HW_MACHINE])
        .or_else(|| utils::uname_machine().map(str::to_string))
        .unwrap_or_else(|| "unknown".into());
    let version_id = release
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or(&release)
        .trim_end_matches('.')
        .to_string();
    let mut display = format!("OpenBSD {release}");
    if arch != "unknown" {
        display.push_str(" [");
        display.push_str(&arch);
        display.push(']');
    }
    with_vars(
        display,
        &[
            ("n", "OpenBSD".into()),
            ("name", "OpenBSD".into()),
            ("v", release.clone()),
            ("version", release),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", "openbsd".into()),
            ("version_id", version_id),
            ("codename", String::new()),
            ("build_id", String::new()),
        ],
    )
}

fn host() -> Collected {
    // hw.vendor and hw.product are the SMBIOS system vendor and
    // product name where firmware publishes them.
    let product = sysctl_str(&mut [libc::CTL_HW, HW_PRODUCT])?;
    let maker = sysctl_str(&mut [libc::CTL_HW, HW_VENDOR]).unwrap_or_default();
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
                sysctl_str(&mut [libc::CTL_HW, HW_VERSION]).unwrap_or_default(),
            ),
            ("family", String::new()),
        ],
    )
}

fn processes() -> Collected {
    // kern.nprocs is the current process count.
    let count = sysctl_u64(&mut [libc::CTL_KERN, libc::KERN_NPROCS]).filter(|&count| count > 0)?;
    with_vars(
        count.to_string(),
        &[("count", count.to_string()), ("n", count.to_string())],
    )
}

pub fn packages() -> Collected {
    let count = count_pkg_database()?;
    with_vars(
        format!("{count} (pkg_add)"),
        &[
            ("count", count.to_string()),
            ("pkg", count.to_string()),
            ("manager", "pkg_add".into()),
        ],
    )
}

/// Installed package count: one directory per package in
/// /var/db/pkg, the pkg_add database. Hidden entries and the
/// repos and triggers directories are not packages.
fn count_pkg_database() -> Option<u64> {
    let mut count = 0u64;
    let opened = utils::scan_dir_typed(c"/var/db/pkg", |name, dirfd, d_type| {
        if !name.starts_with(b".")
            && name != b"repos"
            && name != b"triggers"
            && utils::entry_is_dir(dirfd, name, d_type)
        {
            count += 1;
        }
    });
    (opened && count > 0).then_some(count)
}

fn initsystem() -> Collected {
    // OpenBSD boots through rc(8); there is no alternative init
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
    let level = sysctl_i64(&mut [libc::CTL_KERN, libc::KERN_SECURELVL])?;
    with_vars(
        securelevel_label(level),
        &[("securelevel", level.to_string())],
    )
}

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

fn cpu() -> Collected {
    // hw.model is the CPU model string on amd64 and arm64.
    let model = sysctl_str(&mut [libc::CTL_HW, HW_MODEL])?;
    let threads = sysctl_u64(&mut [libc::CTL_HW, libc::HW_NCPU])
        .unwrap_or(1)
        .max(1);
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

/// The leading fields of `struct uvmexp`, exported by
/// vm.uvmexp. Every field is int. OpenBSD inserts percpucaches,
/// vnodepages and vtextpages after reserve_kernel, and anonmin,
/// vtextmin, vnodemin, anonminpct, vtextminpct and vnodeminpct
/// before nswapdev, so swpages sits at index 26 and swpginuse
/// at 27. The NetBSD layout puts them at 17 and 18.
#[derive(Clone, Copy, Default)]
struct UvmExp {
    pagesize: i32,
    npages: i32,
    free: i32,
    inactive: i32,
    swpages: i32,
    swpginuse: i32,
}

fn parse_uvmexp(fields: &[i32]) -> Option<UvmExp> {
    if fields.len() < 28 || fields[0] <= 0 {
        return None;
    }
    Some(UvmExp {
        pagesize: fields[0],
        npages: fields[3],
        free: fields[4],
        inactive: fields[6],
        swpages: fields[26],
        swpginuse: fields[27],
    })
}

fn uvmexp() -> Option<UvmExp> {
    // The full struct is a few hundred bytes and grows by
    // appending fields; a 512-byte buffer covers the current
    // form with room to spare. The kernel reports the real
    // size in len.
    let mut fields = [0i32; 128];
    let mut len = size_of_val(&fields);
    let mut mib = [libc::CTL_VM, VM_UVMEXP];
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            fields.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    parse_uvmexp(&fields[..(len / size_of::<i32>()).min(fields.len())])
}

fn pages_to_bytes(pages: i32, pagesize: i32) -> u64 {
    u64::try_from(pages.max(0))
        .unwrap_or(0)
        .saturating_mul(u64::try_from(pagesize.max(0)).unwrap_or(0))
}

fn memory() -> Collected {
    let exp = uvmexp();
    // hw.physmem64 is the installed RAM in bytes. The managed
    // page count is the fallback when the node is absent.
    let total = sysctl_u64(&mut [libc::CTL_HW, HW_PHYSMEM64])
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
    // NetBSD backend uses.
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
    // use, both from vm.uvmexp. No swap configured means no row.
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
/// f_frsize units, not f_bsize. f_frsize can be zero on some
/// file systems, where f_bsize is the only unit left. The
/// percentage follows df, used / (used + available), so
/// reserved blocks count against the user the same way df
/// reports them.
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

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => system::kernel::collect(),
        "host" => host(),
        // board, bios and chassis: no sysctl nodes, see module docs.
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
        // cputemp and battery: hw.sensors only, see module docs.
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
    use super::{decode_sysctl_i64, disk_usage, pages_to_bytes, parse_uvmexp, securelevel_label};

    #[test]
    fn disk_counts_use_frsize_not_bsize() {
        let (used, total, avail, pct) =
            disk_usage(4_028_787, 3_628_637, 3_628_637, 4096, 32768).expect("nonzero fs");
        assert_eq!(total, 4_028_787 * 4096);
        assert_eq!(used, 400_150 * 4096);
        assert_eq!(avail, 3_628_637 * 4096);
        assert!((pct - 9.93).abs() < 0.01, "pct {pct}");
        // Reserved blocks: df divides by used + available.
        let (_, _, _, pct) = disk_usage(100, 50, 40, 4096, 4096).expect("nonzero fs");
        assert!((pct - 55.56).abs() < 0.01, "pct {pct}");
        // No fragment size: fall back to f_bsize.
        let (_, total, _, _) = disk_usage(10, 5, 5, 0, 512).expect("nonzero fs");
        assert_eq!(total, 5120);
        assert!(disk_usage(0, 0, 0, 4096, 4096).is_none());
    }

    #[test]
    fn sysctl_i64_sign_extends_int_nodes() {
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
    fn uvmexp_field_offsets() {
        let mut fields = [0i32; 32];
        fields[0] = 4096;
        fields[3] = 2_000_000;
        fields[4] = 500_000;
        fields[6] = 300_000;
        fields[26] = 1_000_000;
        fields[27] = 12_345;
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
        assert!(parse_uvmexp(&fields[..10]).is_none());
        assert!(parse_uvmexp(&[0i32; 32]).is_none());
        assert_eq!(pages_to_bytes(-5, 4096), 0);
    }
    #[test]
    fn pages_to_bytes_clamps_and_saturates() {
        assert_eq!(pages_to_bytes(0, 4096), 0);
        assert_eq!(pages_to_bytes(-5, 4096), 0);
        assert_eq!(pages_to_bytes(10, 0), 0);
        assert_eq!(pages_to_bytes(10, -4096), 0);
        assert_eq!(
            pages_to_bytes(i32::MAX, i32::MAX),
            u64::from(i32::MAX as u32) * u64::from(i32::MAX as u32)
        );
    }

    #[test]
    fn uvmexp_rejects_short_and_degenerate() {
        assert!(parse_uvmexp(&[0i32; 32]).is_none());
        assert!(parse_uvmexp(&[4096i32; 10]).is_none());
        assert!(parse_uvmexp(&[]).is_none());
    }

    #[test]
    fn disk_usage_edge_cases() {
        let (used, total, avail, pct) = disk_usage(100, 0, 0, 512, 512).unwrap();
        assert_eq!((used, total, avail), (100 * 512, 100 * 512, 0));
        assert!((pct - 100.0).abs() < 0.01);
        let (_, _, _, pct) = disk_usage(100, 100, 100, 512, 512).unwrap();
        assert!(pct.abs() < 0.01);
        assert!(disk_usage(100, 50, 50, 0, 0).is_none());
    }
}
