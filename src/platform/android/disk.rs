use super::*;

#[cfg(all(
    unix,
    not(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku"))
))]
type Statfs = libc::statfs;
#[cfg(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku"))]
type Statfs = libc::statvfs;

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

pub(super) fn statfs_usage(path: &str) -> Option<DiskUsage> {
    #[cfg(unix)]
    {
        let c_path = std::ffi::CString::new(path).ok()?;
        let mut st: Statfs = unsafe { std::mem::zeroed() };
        #[cfg(not(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku")))]
        let rc = unsafe { libc::statfs(c_path.as_ptr(), &mut st) };
        #[cfg(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku"))]
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut st) };
        if rc != 0 {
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

pub(super) fn disk_display(mount: &str, usage: DiskUsage) -> (String, String, String) {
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
