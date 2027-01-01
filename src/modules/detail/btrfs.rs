use crate::utils::{FastMap, FastMapExt as _};
use std::ffi::CString;
use std::mem::MaybeUninit;

#[cfg(not(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku")))]
type Statfs = libc::statfs;
#[cfg(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku"))]
type Statfs = libc::statvfs;

fn usage_pct(used: u64, available: u64) -> f64 {
    let denom = used.saturating_add(available);
    if denom == 0 {
        0.0
    } else {
        (used as f64 * 100.0 / denom as f64).min(100.0)
    }
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared /proc/mounts snapshot with disk (/proc/self/mounts is
    // the same file).
    let mounts: &str = std::str::from_utf8(crate::utils::mounts_bytes()?).ok()?;
    for line in mounts.lines() {
        let mut fields = line.split(' ');
        let Some(_source) = fields.next() else {
            continue;
        };
        let Some(mount) = fields.next() else {
            continue;
        };
        if fields.next() != Some("btrfs") {
            continue;
        }
        let mount = mount.replace("\\040", " ");
        let c_mount = CString::new(mount.as_bytes()).ok()?;
        let mut stat: MaybeUninit<Statfs> = MaybeUninit::uninit();
        let rc = unsafe {
            crate::utils::raw_sys::sys_statfs(c_mount.as_ptr().cast::<u8>(), stat.as_mut_ptr())
        };
        if rc != 0 {
            continue;
        }
        let stat = unsafe { stat.assume_init() };
        // f_frsize/f_bsize are i64 on Linux x86_64, u64 on Android.
        #[allow(clippy::useless_conversion, clippy::unnecessary_fallible_conversions)]
        #[cfg(target_os = "linux")]
        let block = if stat.f_frsize > 0 {
            u64::try_from(stat.f_frsize).unwrap_or(0)
        } else {
            u64::try_from(stat.f_bsize).unwrap_or(0)
        };
        #[allow(clippy::useless_conversion, clippy::unnecessary_fallible_conversions)]
        #[cfg(not(target_os = "linux"))]
        let block = u64::try_from(stat.f_bsize).unwrap_or(0);
        #[allow(clippy::useless_conversion, clippy::unnecessary_fallible_conversions)]
        let total = u64::try_from(stat.f_blocks).unwrap_or(0) * block;
        #[allow(clippy::useless_conversion, clippy::unnecessary_fallible_conversions)]
        let free = u64::try_from(stat.f_bfree).unwrap_or(0) * block;
        #[allow(clippy::useless_conversion, clippy::unnecessary_fallible_conversions)]
        let avail = u64::try_from(stat.f_bavail).unwrap_or(0) * block;
        if total == 0 {
            continue;
        }
        let used = total - free;
        // Same df-style percentage as the disk module:
        // used / (used + available), so both rows agree on /.
        let pct = usage_pct(used, avail);
        let used_fmt = crate::utils::format_bytes(used);
        let total_fmt = crate::utils::format_bytes(total);
        let mut vars = FastMap::with_capacity(8);
        vars.insert("used".into(), used_fmt.clone());
        vars.insert("total".into(), total_fmt.clone());
        vars.insert("free".into(), crate::utils::format_bytes(avail));
        vars.insert("pct".into(), format!("{:.1}", pct));
        vars.insert("mount".into(), mount.clone());
        let mut line = [0u8; 128];
        crate::utils::scan_dir_while(c"/sys/fs/btrfs", |name, dirfd| {
            if let Some(n) = crate::utils::read_line_at(dirfd, name, b"/label", &mut line)
                && n > 0
            {
                vars.insert(
                    "label".into(),
                    String::from_utf8_lossy(&line[..n]).into_owned(),
                );
            }
            if let Some(n) = crate::utils::read_line_at(dirfd, name, b"/nodesize", &mut line) {
                vars.insert(
                    "nodesize".into(),
                    String::from_utf8_lossy(&line[..n]).into_owned(),
                );
            }
            if let Some(n) = crate::utils::read_line_at(dirfd, name, b"/sectorsize", &mut line) {
                vars.insert(
                    "sectorsize".into(),
                    String::from_utf8_lossy(&line[..n]).into_owned(),
                );
            }
            false
        });
        let display = format!("{} / {} ({:.0}%) on {}", used_fmt, total_fmt, pct, mount);
        return Some((display, vars));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pct_matches_disk_module_formula() {
        // Reserved blocks make used/total read lower than df.
        assert_eq!(usage_pct(30, 70), 30.0);
        assert!((usage_pct(29, 68) - 29.896).abs() < 0.01);
        assert_eq!(usage_pct(0, 0), 0.0);
    }
}
