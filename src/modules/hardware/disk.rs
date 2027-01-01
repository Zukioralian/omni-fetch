// mode_t/time_t are narrower on 32-bit Android; the casts below
// are no-ops on 64-bit targets.
#![allow(clippy::unnecessary_cast)]

use crate::utils;
use crate::utils::{FastMap, FastMapExt as _};
use std::borrow::Cow;

#[cfg(not(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku")))]
type Statfs = libc::statfs;
#[cfg(any(target_os = "netbsd", target_os = "illumos", target_os = "haiku"))]
type Statfs = libc::statvfs;

/// Device-selection options for `disk` (config `disk_folders`,
/// `disk_show_removable`, `disk_show_btrfs_subvolumes`). The default
/// is exactly the historical behaviour: every mount that passes the
/// built-in filters, removable media included, one row per device
/// (so btrfs subvolumes of one filesystem collapse to the first).
#[derive(Clone, Copy)]
pub struct DiskOptions<'a> {
    /// Explicit mountpoints; empty means automatic selection. A
    /// listed mountpoint is shown even if the automatic filters
    /// would hide it (pseudo-filesystem, snap, `/boot/efi`, a second
    /// subvolume of one device, removable media): naming it in the
    /// config is the request. Rows follow the list order.
    pub folders: &'a [String],
    pub show_removable: bool,
    pub show_btrfs_subvolumes: bool,
    /// Compute `{create_time}` / `{age_days}` (one `statx` on `/`).
    /// Only set when a `[format] disk` template references them, so
    /// the default run pays no extra syscall for the OS-age recipe.
    pub age_vars: bool,
}

impl Default for DiskOptions<'_> {
    fn default() -> Self {
        Self {
            folders: &[],
            show_removable: true,
            show_btrfs_subvolumes: false,
            age_vars: false,
        }
    }
}

/// Darwin getfsstat lists every APFS volume in the container
/// (`/System/Volumes/*`, MobileAsset, simulator images). Automatic
/// mode keeps `/` and user/external mounts; explicit `disk_folders`
/// still bypasses this.
#[cfg(darwin_like)]
fn skip_macos_auto_mount(mount: &str) -> bool {
    mount != "/"
        && (mount.starts_with("/System/")
            || mount.starts_with("/Library/Developer/CoreSimulator/")
            || mount.starts_with("/private/var/db/"))
}

fn is_pseudo_fs(fstype: &str) -> bool {
    // Ordered by how often these appear in a typical /proc/mounts so the
    // common cases hit after a few comparisons.
    matches!(
        fstype,
        "tmpfs"
            | "proc"
            | "sysfs"
            | "cgroup2"
            | "overlay"
            | "devtmpfs"
            | "devpts"
            | "cgroup"
            | "mqueue"
            | "hugetlbfs"
            | "securityfs"
            | "debugfs"
            | "tracefs"
            | "configfs"
            | "fusectl"
            | "pstore"
            | "bpf"
            | "efivarfs"
            | "autofs"
            | "squashfs"
            | "rpc_pipefs"
            | "nfsd"
            | "binfmt_misc"
            | "nsfs"
            | "ramfs"
            | "devfs"
            | "fdescfs"
    )
}

/// Decode the kernel's octal escapes in /proc/mounts fields
/// (`\040` space, `\011` tab, `\012` newline, `\134` backslash)
/// in one pass, so a literal `\040` in a directory name (encoded
/// `\134040`) is not decoded twice into a space.
fn unescape_mount(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let value =
                (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(value);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Cow::Owned(String::from_utf8_lossy(&out).into_owned())
}

/// Index of `mount` in the explicit folder list, if listed.
fn folder_index(folders: &[String], mount: &str) -> Option<usize> {
    folders.iter().position(|folder| folder == mount)
}

/// The `subvol=` mount option of a btrfs mount, if present.
fn subvol_of(opts: &str) -> Option<&str> {
    opts.split(',').find_map(|opt| opt.strip_prefix("subvol="))
}

/// Whole-disk name under `/sys/block` for a partition device node:
/// `/dev/sda1` -> `sda`, `/dev/nvme0n1p2` -> `nvme0n1`,
/// `/dev/mmcblk0p1` -> `mmcblk0`, `/dev/vda` -> `vda`. Anything we
/// cannot map confidently (device-mapper, `/dev/disk/by-*`, network
/// filesystems) yields `None`, and unknown is never treated as
/// removable: hiding a disk we failed to classify would be worse
/// than showing a removable one.
fn block_base_name(dev: &str) -> Option<&str> {
    let name = dev.strip_prefix("/dev/")?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    // nvme0n1p2 / mmcblk0p1 / loop0p1: partition suffix is `p<digits>`
    // after a name that itself ends in a digit.
    if let Some(p) = name.rfind('p') {
        let (base, part) = name.split_at(p);
        if !base.is_empty()
            && base.ends_with(|c: char| c.is_ascii_digit())
            && part.len() > 1
            && part[1..].bytes().all(|b| b.is_ascii_digit())
        {
            return Some(base);
        }
    }
    // Whole-disk names that end in a digit themselves.
    if ["nvme", "mmcblk", "loop"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        && name.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Some(name);
    }
    // sda1 / vda2 / xvda3: trailing partition digits after the
    // drive letters of the classic sd/vd/xvd/hd naming.
    for prefix in ["xvd", "sd", "vd", "hd", "sr"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let letters = rest.trim_end_matches(|c: char| c.is_ascii_digit());
            if !letters.is_empty() && letters.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Some(&name[..prefix.len() + letters.len()]);
            }
        }
    }
    None
}

/// Whether the device behind a mount is removable media, per
/// `/sys/block/<disk>/removable`. Only consulted when
/// `disk_show_removable = false`; unclassifiable devices count as
/// fixed (see `block_base_name`).
fn is_removable(dev: &str, cache: &mut Vec<(String, bool)>) -> bool {
    let Some(base) = block_base_name(dev) else {
        return false;
    };
    if let Some((_, removable)) = cache.iter().find(|(seen, _)| seen == base) {
        return *removable;
    }
    let removable = utils::read_first_line(format!("/sys/block/{base}/removable"))
        .is_some_and(|value| value == "1");
    cache.push((base.to_string(), removable));
    removable
}

/// Birth time of `/` in Unix seconds via `statx(STATX_BTIME)`: the
/// filesystem creation time of the root directory, the usual proxy
/// for "when was this OS installed". `None` when the filesystem
/// does not report a birth time (mask bit clear or `btime == 0`,
/// e.g. some tmpfs/overlay setups) — the caller then leaves the
/// variables honestly empty instead of inventing a date.
fn root_birth_time() -> Option<i64> {
    // bionic does not export statx, and stat has no birth time there.
    #[cfg(any(
        target_os = "android",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ))]
    {
        None
    }
    #[cfg(target_os = "linux")]
    {
        let mut stx: libc::statx = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::statx(
                libc::AT_FDCWD,
                c"/".as_ptr(),
                0,
                libc::STATX_BTIME,
                &mut stx,
            )
        };
        if rc != 0 || stx.stx_mask & libc::STATX_BTIME == 0 || stx.stx_btime.tv_sec <= 0 {
            return None;
        }
        Some(stx.stx_btime.tv_sec)
    }
    #[cfg(any(darwin_like, target_os = "netbsd"))]
    {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::stat(c"/".as_ptr(), &mut st) };
        if rc != 0 || st.st_birthtime <= 0 {
            return None;
        }
        Some(st.st_birthtime)
    }
}

/// Whole days between a birth time and now; a birth time in the
/// future (clock skew at install time) clamps to 0, never negative.
fn age_days(birth_secs: i64, now_secs: i64) -> u64 {
    if now_secs <= birth_secs {
        0
    } else {
        ((now_secs - birth_secs) / 86_400) as u64
    }
}

/// `YYYY-MM-DDTHH:MM:SSZ` (ISO 8601, UTC) for a Unix timestamp.
/// Pure civil-date arithmetic (Howard Hinnant's algorithm), so it
/// needs no `localtime`/`strftime` and is unit-testable.
fn format_iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hour, minute, second) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// One parsed /proc/mounts line.
#[derive(Clone, Debug, PartialEq)]
struct MountEntry {
    dev: String,
    mount: String,
    fstype: String,
    opts: String,
    /// Position in `disk_folders` when explicitly listed.
    listed: Option<usize>,
}

fn parse_mounts(content: &str) -> Vec<MountEntry> {
    let mut entries = Vec::new();
    for line in content.lines() {
        // Kernel separates the first fields with single spaces and
        // escapes spaces inside paths as \040, so a plain byte
        // split is exact.
        let mut parts = line.split(' ');
        let (Some(dev), Some(mount_raw), Some(fstype)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if dev.is_empty() || mount_raw.is_empty() {
            continue;
        }
        entries.push(MountEntry {
            dev: unescape_mount(dev).into_owned(),
            mount: unescape_mount(mount_raw).into_owned(),
            fstype: fstype.to_string(),
            opts: parts.next().unwrap_or("").to_string(),
            listed: None,
        });
    }
    entries
}

/// Mountpoints that are system plumbing, never user storage, even
/// when backed by a real filesystem (bind mounts into container and
/// snap trees, the EFI partition, runtime dirs). `/run/media` is
/// removable media and stays.
fn is_system_mount(mount: &str) -> bool {
    mount == "/boot/efi"
        || mount == "/efi"
        || mount.starts_with("/snap/")
        || mount.starts_with("/var/lib/snapd")
        || mount.starts_with("/var/lib/docker/")
        || mount.starts_with("/var/lib/containers/")
        || mount.starts_with("/run/containers/")
        || mount.starts_with("/bedrock/strata/")
        || mount.starts_with("/proc/")
        || mount.starts_with("/sys/")
        || mount.starts_with("/dev/")
        || (mount.starts_with("/run/") && !mount.starts_with("/run/media/"))
}

/// Filesystems whose device field is not a `/dev/...` path but which
/// still hold user data (network and FUSE mounts, ZFS datasets,
/// virtiofs tags). Everything else without a device path is a
/// pseudo-filesystem.
fn is_named_fs(fstype: &str) -> bool {
    matches!(
        fstype,
        "zfs" | "9p" | "nfs" | "nfs4" | "cifs" | "smb3" | "sshfs" | "virtiofs"
    ) || fstype.starts_with("fuse.")
}

/// How representative a mountpoint is for its device: lower wins.
/// `/` and `/home` describe the filesystem; a bind mount deep under
/// `/var/lib/...` does not, and used to win just by appearing first
/// in /proc/mounts (or shadow the real mount entirely).
fn mount_rank(mount: &str) -> (u8, usize, usize) {
    let depth = mount.matches('/').count();
    let class = if mount == "/" {
        0
    } else if mount == "/home" {
        1
    } else if mount.starts_with("/media/")
        || mount.starts_with("/run/media/")
        || mount == "/mnt"
        || mount.starts_with("/mnt/")
    {
        2
    } else if mount.starts_with("/home/") {
        3
    } else if mount.starts_with("/var/lib/")
        || mount.starts_with("/var/cache/")
        || mount.starts_with("/etc/")
        || mount.starts_with("/usr/lib/")
        || mount.starts_with("/opt/")
    {
        5
    } else {
        4
    };
    (class, depth, mount.len())
}

const LINEAR_MOUNT_LIMIT: usize = 32;

// Keep the last entry in the first slot assigned to each mountpoint.
fn collapse_overmounts(entries: Vec<MountEntry>) -> Vec<MountEntry> {
    // Avoid hashing small tables. On large Linux tables, borrow the paths
    // until we know which entries to move, without copying any strings.
    #[cfg(target_os = "linux")]
    if entries.len() > LINEAR_MOUNT_LIMIT {
        let mut slots = FastMap::with_capacity(entries.len());
        let mut winners = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let slot = *slots.entry(entry.mount.as_str()).or_insert(winners.len());
            if slot == winners.len() {
                winners.push(index);
            } else {
                winners[slot] = index;
            }
        }
        if winners.len() == entries.len() {
            return entries;
        }
        let mut entries = entries;
        // Each winner is at or after its destination, so moving one
        // cannot displace a winner we have yet to visit.
        for (slot, &winner) in winners.iter().enumerate() {
            if slot != winner {
                entries.swap(slot, winner);
            }
        }
        entries.truncate(winners.len());
        return entries;
    }

    let mut collapsed: Vec<MountEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(slot) = collapsed.iter_mut().find(|e| e.mount == entry.mount) {
            *slot = entry;
        } else {
            collapsed.push(entry);
        }
    }
    collapsed
}

#[cfg(target_os = "linux")]
fn mount_group_key(entry: &MountEntry, show_btrfs_subvolumes: bool) -> (&str, Option<&str>) {
    // Some("") distinguishes btrfs without a subvol= from a plain device.
    let subvol = (show_btrfs_subvolumes && entry.fstype == "btrfs")
        .then(|| subvol_of(&entry.opts).unwrap_or(""));
    (&entry.dev, subvol)
}

#[cfg(not(target_os = "linux"))]
fn mount_group_key(entry: &MountEntry, show_btrfs_subvolumes: bool) -> String {
    if entry.listed.is_some() {
        format!("\0listed:{}", entry.mount)
    } else if show_btrfs_subvolumes && entry.fstype == "btrfs" {
        format!("{}\0{}", entry.dev, subvol_of(&entry.opts).unwrap_or(""))
    } else {
        entry.dev.clone()
    }
}

/// Select displayable mounts, grouped by device: each group lists
/// its candidate mounts best-first, so the caller can fall through
/// to the next candidate when the best one cannot be statfs'ed or
/// is removable-filtered, instead of losing the device entirely
/// (the old code marked devices seen before statfs succeeded).
///
/// Rules: a later mount on the same mountpoint shadows the earlier
/// one (overmounts); explicitly listed folders bypass the automatic
/// filters and keep list order; pseudo-filesystems are hidden
/// except a pseudo root (`overlay`/`tmpfs` on `/` in containers and
/// live systems is the real root filesystem); one row per device,
/// represented by its best mount, unless btrfs subvolumes were
/// requested.
fn select_mount_groups(
    entries: Vec<MountEntry>,
    folders: &[String],
    show_btrfs_subvolumes: bool,
) -> Vec<Vec<MountEntry>> {
    let mut collapsed = collapse_overmounts(entries);
    collapsed.retain_mut(|entry| {
        entry.listed = folder_index(folders, &entry.mount);
        if !folders.is_empty() {
            return entry.listed.is_some();
        }
        let pseudo_root =
            entry.mount == "/" && matches!(entry.fstype.as_str(), "overlay" | "tmpfs" | "rootfs");
        if is_pseudo_fs(&entry.fstype) && !pseudo_root {
            return false;
        }
        if entry.opts.split(',').any(|opt| opt == "x-gvfs-hide") {
            return false;
        }
        if entry.dev.starts_with("/dev/loop")
            || entry.dev.starts_with("/dev/ram")
            || entry.dev.starts_with("/dev/zram")
            || entry.dev.starts_with("/dev/fd")
        {
            return false;
        }
        if is_system_mount(&entry.mount) {
            return false;
        }
        #[cfg(darwin_like)]
        if skip_macos_auto_mount(&entry.mount) {
            return false;
        }
        pseudo_root || entry.dev.starts_with('/') || is_named_fs(&entry.fstype)
    });

    let mut groups: Vec<Vec<MountEntry>> = Vec::new();
    if cfg!(target_os = "linux") && !folders.is_empty() {
        // Overmounts are already unique by path; each listed path is a row.
        groups = collapsed.into_iter().map(|entry| vec![entry]).collect();
    } else if cfg!(target_os = "linux") && collapsed.len() > LINEAR_MOUNT_LIMIT {
        // Assign group numbers in encounter order while borrowing the keys,
        // then move the entries into their groups without cloning them.
        let mut lookup = FastMap::new();
        let mut assignments = Vec::with_capacity(collapsed.len());
        for entry in &collapsed {
            let key = mount_group_key(entry, show_btrfs_subvolumes);
            let slot = *lookup.entry(key).or_insert_with(|| {
                groups.push(Vec::with_capacity(1));
                groups.len() - 1
            });
            assignments.push(slot);
        }
        for (entry, slot) in collapsed.into_iter().zip(assignments) {
            groups[slot].push(entry);
        }
    } else {
        for entry in collapsed {
            let key = mount_group_key(&entry, show_btrfs_subvolumes);
            match groups
                .iter_mut()
                .find(|group| mount_group_key(&group[0], show_btrfs_subvolumes) == key)
            {
                Some(group) => group.push(entry),
                None => groups.push(vec![entry]),
            }
        }
    }
    for group in &mut groups {
        group.sort_by(|a, b| {
            mount_rank(&a.mount)
                .cmp(&mount_rank(&b.mount))
                .then_with(|| a.mount.cmp(&b.mount))
        });
    }
    if !folders.is_empty() {
        groups.sort_by_key(|group| group[0].listed.unwrap_or(usize::MAX));
    }
    groups
}

/// df-style usage: `used` excludes reserved blocks (total - free,
/// not total - available, which counted the root reserve as used),
/// and the percentage is used / (used + available), clamped to
/// 0..=100. Returns `(used, available, pct)`.
fn disk_usage(total: u64, free: u64, available: u64) -> Option<(u64, u64, u64)> {
    if total == 0 {
        return None;
    }
    let free = free.min(total);
    let available = available.min(total);
    let used = total - free;
    let denom = used.saturating_add(available);
    if denom == 0 {
        return None;
    }
    let pct = ((used as u128 * 100 + denom as u128 / 2) / denom as u128).min(100) as u64;
    Some((used, available, pct))
}

struct Entry {
    /// Position in `disk_folders` (`usize::MAX` in automatic mode,
    /// where mount order is kept as before).
    order: usize,
    mount: String,
    display: String,
    used_fmt: String,
    total_fmt: String,
    avail_fmt: String,
    pct: u64,
}

#[allow(dead_code)] // default-options entry point (AGENTS.md module contract)
pub fn collect() -> Option<(String, FastMap<String, String>)> {
    collect_with_options(DiskOptions::default())
}

pub fn collect_with_options(options: DiskOptions<'_>) -> Option<(String, FastMap<String, String>)> {
    // Shared /proc/mounts snapshot with btrfs.
    let mounts_str: &str = std::str::from_utf8(crate::utils::mounts_bytes()?).ok()?;
    let groups = select_mount_groups(
        parse_mounts(mounts_str),
        options.folders,
        options.show_btrfs_subvolumes,
    );
    let mut removable_cache: Vec<(String, bool)> = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();

    for group in groups {
        // Candidates are best-first; a candidate that is
        // removable-filtered, unstatfs-able, or empty falls through
        // to the next mount of the same device.
        for candidate in group {
            if candidate.listed.is_none()
                && !options.show_removable
                && is_removable(&candidate.dev, &mut removable_cache)
            {
                continue;
            }
            let mount_bytes = candidate.mount.as_bytes();
            if mount_bytes.len() >= 4096 || mount_bytes.contains(&0) {
                continue;
            }
            let mut c_mount = [0u8; 4096];
            c_mount[..mount_bytes.len()].copy_from_slice(mount_bytes);
            let mut st: Statfs = unsafe { std::mem::zeroed() };
            if unsafe { crate::utils::raw_sys::sys_statfs(c_mount.as_ptr(), &mut st) } != 0 {
                continue;
            }
            #[cfg(linux_like)]
            let frsize = if st.f_frsize > 0 {
                st.f_frsize as u64
            } else {
                st.f_bsize as u64
            };
            #[cfg(not(linux_like))]
            let frsize = st.f_bsize as u64;
            if frsize == 0 {
                continue;
            }
            let total = (st.f_blocks as u64).saturating_mul(frsize);
            let free = (st.f_bfree as u64).saturating_mul(frsize);
            let available = (st.f_bavail as u64).saturating_mul(frsize);
            let Some((used, available, pct)) = disk_usage(total, free, available) else {
                continue;
            };

            let mut used_fmt = String::with_capacity(16);
            let mut total_fmt = String::with_capacity(16);
            let mut avail_fmt = String::with_capacity(16);
            utils::format_bytes_into(&mut used_fmt, used);
            utils::format_bytes_into(&mut total_fmt, total);
            utils::format_bytes_into(&mut avail_fmt, available);
            // Mountpoint names are external text: a crafted
            // directory name must not inject terminal sequences.
            let shown_mount = utils::sanitize_external_text(&candidate.mount);
            let mut display =
                String::with_capacity(shown_mount.len() + used_fmt.len() + total_fmt.len() + 16);
            display.push_str(&shown_mount);
            display.push_str(": ");
            display.push_str(&used_fmt);
            display.push_str(" / ");
            display.push_str(&total_fmt);
            display.push_str(" (");
            let mut pct_buf = [0u8; 24];
            display.push_str(utils::u64_to_ascii(pct, &mut pct_buf));
            display.push_str("%)");
            entries.push(Entry {
                order: candidate.listed.unwrap_or(usize::MAX),
                mount: candidate.mount,
                display,
                used_fmt,
                total_fmt,
                avail_fmt,
                pct,
            });
            break;
        }
    }

    if entries.is_empty() {
        return None;
    }
    if !options.folders.is_empty() {
        // Stable: rows follow the config list order.
        entries.sort_by_key(|entry| entry.order);
    }

    // Template variables describe `/` when it is shown, else the
    // first row — the historical choice.
    let primary = entries
        .iter()
        .find(|entry| entry.mount == "/")
        .unwrap_or(&entries[0]);
    if !crate::modules::collect_needs_vars() && !options.age_vars {
        let displays: Vec<&str> = entries.iter().map(|entry| entry.display.as_str()).collect();
        return Some((displays.join(", "), FastMap::new()));
    }
    let mut vars = disk_vars(primary);

    if options.age_vars {
        // OS-install age from the root directory's birth time. The
        // variables are always present when requested (empty when
        // the filesystem reports no birth time) so a template
        // renders an honest blank instead of a literal `{age_days}`.
        match root_birth_time() {
            Some(birth) => {
                let now = unsafe { libc::time(std::ptr::null_mut()) };
                vars.insert("create_time".into(), format_iso_utc(birth));
                vars.insert("age_days".into(), age_days(birth, now as i64).to_string());
            }
            None => {
                vars.insert("create_time".into(), String::new());
                vars.insert("age_days".into(), String::new());
            }
        }
    }

    let displays: Vec<&str> = entries.iter().map(|entry| entry.display.as_str()).collect();
    Some((displays.join(", "), vars))
}

fn disk_vars(primary: &Entry) -> FastMap<String, String> {
    let mut vars = FastMap::with_capacity(10);
    vars.insert("m".into(), primary.mount.clone());
    vars.insert("mount".into(), primary.mount.clone());
    vars.insert("u".into(), primary.used_fmt.clone());
    vars.insert("used".into(), primary.used_fmt.clone());
    vars.insert("t".into(), primary.total_fmt.clone());
    vars.insert("total".into(), primary.total_fmt.clone());
    vars.insert("f".into(), primary.avail_fmt.clone());
    vars.insert("free".into(), primary.avail_fmt.clone());
    vars.insert("available".into(), primary.avail_fmt.clone());
    let pct_s = primary.pct.to_string();
    vars.insert("p".into(), pct_s.clone());
    vars.insert("pct".into(), pct_s);
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_matching_is_exact() {
        let folders = vec!["/".to_string(), "/home".to_string()];
        assert_eq!(folder_index(&folders, "/"), Some(0));
        assert_eq!(folder_index(&folders, "/home"), Some(1));
        assert_eq!(folder_index(&folders, "/home/user"), None);
        assert_eq!(folder_index(&[], "/"), None);
    }

    #[test]
    fn block_base_names() {
        assert_eq!(block_base_name("/dev/sda1"), Some("sda"));
        assert_eq!(block_base_name("/dev/sdb"), Some("sdb"));
        assert_eq!(block_base_name("/dev/vda2"), Some("vda"));
        assert_eq!(block_base_name("/dev/nvme0n1p2"), Some("nvme0n1"));
        assert_eq!(block_base_name("/dev/nvme0n1"), Some("nvme0n1"));
        assert_eq!(block_base_name("/dev/mmcblk0p1"), Some("mmcblk0"));
        // Unclassifiable: never guessed, never hidden as removable.
        assert_eq!(block_base_name("/dev/mapper/vg-root"), None);
        assert_eq!(block_base_name("/dev/dm-0"), None);
        assert_eq!(block_base_name("tmpfs"), None);
        assert_eq!(block_base_name("/dev/"), None);
    }

    #[test]
    fn subvol_option_parsing() {
        assert_eq!(
            subvol_of("rw,relatime,compress=zstd,subvol=/@home"),
            Some("/@home")
        );
        assert_eq!(subvol_of("rw,subvolid=256,subvol=/@"), Some("/@"));
        assert_eq!(subvol_of("rw,relatime"), None);
    }

    #[test]
    fn iso_utc_and_age_arithmetic() {
        assert_eq!(format_iso_utc(0), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z, a leap day.
        assert_eq!(format_iso_utc(1_709_210_096), "2024-02-29T12:34:56Z");
        // 2026-12-13T00:00:00Z.
        assert_eq!(format_iso_utc(1_797_120_000), "2026-12-13T00:00:00Z");
        assert_eq!(age_days(0, 86_400 * 10 + 3_600), 10);
        assert_eq!(age_days(86_400, 86_400), 0);
        assert_eq!(age_days(200_000, 100_000), 0, "future birth clamps");
    }

    fn selected_mounts(content: &str) -> Vec<String> {
        select_mount_groups(parse_mounts(content), &[], false)
            .iter()
            .map(|group| group[0].mount.clone())
            .collect()
    }

    #[test]
    fn best_mount_wins_over_first_bind_mount() {
        // Same device bind-mounted deep in a system tree first,
        // then as / and /home: one row per device, represented by
        // the best mount, with the others as fallbacks.
        let groups = select_mount_groups(
            parse_mounts(
                "/dev/sda2 /var/lib/bind/x ext4 rw 0 0\n\
                 /dev/sda2 /home ext4 rw 0 0\n\
                 /dev/sda1 /boot vfat rw 0 0\n\
                 /dev/sda1 /boot/efi vfat rw 0 0\n",
            ),
            &[],
            false,
        );
        let mounts: Vec<&str> = groups.iter().map(|g| g[0].mount.as_str()).collect();
        assert_eq!(mounts, ["/home", "/boot"]);
        assert_eq!(groups[0].len(), 2, "bind mount stays as fallback");
        assert_eq!(groups[0][1].mount, "/var/lib/bind/x");
    }

    #[test]
    fn overmount_shadows_earlier_mount() {
        // A tmpfs overmounted on /home hides the disk underneath;
        // the old first-wins dedupe reported the hidden device.
        assert_eq!(
            selected_mounts(
                "/dev/sda2 / ext4 rw 0 0\n\
                 /dev/sda3 /home ext4 rw 0 0\n\
                 tmpfs /home tmpfs rw 0 0\n"
            ),
            ["/"]
        );
        // And a real filesystem overmounting a placeholder wins.
        assert_eq!(
            selected_mounts("tmpfs /data tmpfs rw 0 0\n/dev/sdb1 /data ext4 rw 0 0\n"),
            ["/data"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn large_overmount_table_keeps_last_entries_in_first_seen_order() {
        use std::fmt::Write as _;

        let mut content = String::new();
        for i in 0..512 {
            writeln!(content, "/dev/old{i} /mnt/{i} ext4 rw 0 0").unwrap();
        }
        for i in (1..512).step_by(2).rev() {
            writeln!(content, "/dev/new{i} /mnt/{i} ext4 rw 0 0").unwrap();
        }
        // Replace one winner again, and hide another before filtering.
        content.push_str("/dev/last /mnt/1 ext4 ro 0 0\ntmpfs /mnt/3 tmpfs rw 0 0\n");
        content.push_str("/dev/last /home ext4 rw 0 0\n");

        let groups = select_mount_groups(parse_mounts(&content), &[], false);
        assert_eq!(groups.len(), 511);
        assert_eq!(groups[1][0].mount, "/home");
        assert_eq!(groups[1][1].mount, "/mnt/1");
        assert_eq!(groups[1][1].opts, "ro");
        for (group, i) in groups.iter().zip((0..512).filter(|&i| i != 3)) {
            let expected = match i {
                1 => "/dev/last".to_string(),
                i if i % 2 == 1 => format!("/dev/new{i}"),
                _ => format!("/dev/old{i}"),
            };
            assert_eq!(group[0].dev, expected);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn btrfs_without_subvol_groups_separately_from_plain_device() {
        let groups = select_mount_groups(
            parse_mounts(
                "/dev/sda1 /data ext4 rw 0 0\n\
                 /dev/sda1 /mnt/a btrfs rw 0 0\n\
                 /dev/sda1 /home btrfs rw,subvol= 0 0\n",
            ),
            &[],
            true,
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0][0].mount, "/data");
        assert_eq!(groups[1][0].mount, "/home");
        assert_eq!(groups[1][1].mount, "/mnt/a");
    }

    #[test]
    fn pseudo_root_and_network_mounts_are_shown() {
        // Container root is overlay; NFS/CIFS devices are not paths.
        assert_eq!(
            selected_mounts(
                "overlay / overlay rw 0 0\n\
                 proc /proc proc rw 0 0\n\
                 server:/export /mnt/nfs nfs4 rw 0 0\n\
                 //server/share /media/share cifs rw 0 0\n\
                 tmpfs /run/user/1000 tmpfs rw 0 0\n\
                 /dev/loop0 /snap/core squashfs ro 0 0\n"
            ),
            ["/", "/mnt/nfs", "/media/share"]
        );
    }

    #[test]
    fn btrfs_subvolumes_collapse_to_root_mount() {
        let content = "/dev/nvme0n1p2 /var btrfs rw,subvol=/@var 0 0\n\
                       /dev/nvme0n1p2 /home btrfs rw,subvol=/@home 0 0\n\
                       /dev/nvme0n1p2 / btrfs rw,subvol=/@ 0 0\n";
        assert_eq!(selected_mounts(content), ["/"]);
        let groups = select_mount_groups(parse_mounts(content), &[], true);
        assert_eq!(groups.len(), 3, "opt-in keeps each subvolume");
    }

    #[test]
    fn explicit_folders_bypass_filters_in_list_order() {
        let folders = vec!["/boot/efi".to_string(), "/".to_string()];
        let groups = select_mount_groups(
            parse_mounts(
                "/dev/sda2 / ext4 rw 0 0\n/dev/sda1 /boot/efi vfat rw 0 0\n\
                 /dev/sdb1 /data ext4 rw 0 0\n",
            ),
            &folders,
            false,
        );
        let mounts: Vec<&str> = groups.iter().map(|g| g[0].mount.as_str()).collect();
        assert_eq!(mounts, ["/boot/efi", "/"]);
    }

    #[test]
    fn usage_excludes_reserved_blocks_and_clamps() {
        // 100 total, 40 free of which 35 available (5 reserved):
        // used is 60, pct is 60/(60+35) = 63, not 65.
        assert_eq!(disk_usage(100, 40, 35), Some((60, 35, 63)));
        assert_eq!(disk_usage(100, 0, 0), Some((100, 0, 100)));
        assert_eq!(disk_usage(0, 0, 0), None);
        // Crafted statfs values clamp instead of exceeding 100%.
        assert_eq!(disk_usage(100, 250, 250), Some((0, 100, 0)));
    }

    #[test]
    fn mount_unescape_is_single_pass() {
        assert_eq!(unescape_mount("/media/My\\040Drive"), "/media/My Drive");
        // Literal backslash+040 in the name is encoded \\134040 and
        // must not collapse into a space.
        assert_eq!(unescape_mount("/mnt/a\\134040b"), "/mnt/a\\040b");
        assert_eq!(unescape_mount("/plain"), "/plain");
    }

    #[cfg(darwin_like)]
    #[test]
    fn hides_darwin_synthetic_volumes() {
        assert!(!skip_macos_auto_mount("/"));
        assert!(!skip_macos_auto_mount("/Users"));
        assert!(!skip_macos_auto_mount("/Volumes/Backup"));
        assert!(skip_macos_auto_mount("/System/Volumes/Data"));
        assert!(skip_macos_auto_mount("/System/Library/AssetsV2/x"));
        assert!(skip_macos_auto_mount(
            "/Library/Developer/CoreSimulator/Volumes/iOS"
        ));
    }
}
