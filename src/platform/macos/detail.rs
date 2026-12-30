use super::*;

pub(super) fn codec() -> Collected {
    display_only("VideoToolbox".into())
}

pub(super) fn containers() -> Collected {
    if utils::exists_bytes(b"/.dockerenv") {
        return display_only("Docker".into());
    }
    if utils::is_dir_bytes(b"/var/run/docker.sock")
        || utils::exists_bytes(b"/var/run/docker.sock")
        || utils::exists_bytes(b"/Users") && utils::is_dir_bytes(b"/Applications/Docker.app")
    {
        // Presence of Docker.app is not a running container. Probe the
        // default socket without connecting.
        if utils::exists_bytes(b"/var/run/docker.sock")
            || std::path::Path::new("/var/run/docker.sock").exists()
        {
            return display_only("Docker".into());
        }
    }
    crate::modules::detail::containers::collect()
}

/// `proc_listpids` returns bytes written, capped at the buffer size:
/// a return that exactly fills the buffer may be truncated (the
/// common case once a Mac passes 512 processes), so only a return
/// with a spare slot proves the list is complete. `None` = grow and
/// retry; `Some(0)` = the call failed.
pub(super) fn pid_count_or_grow(returned: i32, capacity: usize) -> Option<usize> {
    if returned <= 0 {
        return Some(0);
    }
    let count = returned as usize / size_of::<i32>();
    (count < capacity).then_some(count)
}

pub(super) fn list_pids(buf: &mut Vec<i32>) -> usize {
    if buf.len() < 512 {
        buf.resize(512, 0);
    }
    loop {
        let Ok(bytes) = i32::try_from(buf.len() * size_of::<i32>()) else {
            return 0;
        };
        let n = unsafe { proc_listpids(PROC_ALL_PIDS, 0, buf.as_mut_ptr().cast(), bytes) };
        match pid_count_or_grow(n, buf.len()) {
            Some(count) => return count,
            None => {
                // Doubling also absorbs processes spawned between
                // the two calls. The cap is far above any real pid
                // table; hitting it means the return is nonsense.
                let Some(grown) = buf.len().checked_mul(2).filter(|&len| len <= 1 << 20) else {
                    return 0;
                };
                buf.resize(grown, 0);
            }
        }
    }
}

pub(crate) fn top(_budget: usize) -> Collected {
    let mut pids = Vec::new();
    let count = list_pids(&mut pids);
    if count == 0 {
        return None;
    }
    let mut best_pid = 0i32;
    let mut best_rss = 0u64;
    let mut info = MaybeUninit::<ProcTaskInfo>::uninit();
    for &pid in &pids[..count] {
        if pid <= 0 {
            continue;
        }
        let got = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTASKINFO,
                0,
                info.as_mut_ptr().cast(),
                size_of::<ProcTaskInfo>() as i32,
            )
        };
        if got < size_of::<ProcTaskInfo>() as i32 {
            continue;
        }
        let rss = unsafe { info.assume_init_ref().pti_resident_size };
        if rss > best_rss {
            best_rss = rss;
            best_pid = pid;
        }
    }
    if best_pid <= 0 || best_rss == 0 {
        return None;
    }
    let mut path = [0u8; 4096];
    let npath = unsafe { proc_pidpath(best_pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let name = if npath > 0 {
        let s = std::str::from_utf8(&path[..npath as usize]).unwrap_or("process");
        std::path::Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "process".into())
    } else {
        "process".into()
    };
    let formatted = utils::format_bytes(best_rss);
    let display = format!("{name} (PID {best_pid}) — {formatted}");
    with_vars(
        display.clone(),
        &[
            ("name", name),
            ("pid", best_pid.to_string()),
            ("rss", formatted),
            ("rss_bytes", best_rss.to_string()),
            ("top", display),
            // Zero entries pad the pid list; they are not processes.
            (
                "count",
                pids[..count].iter().filter(|&&p| p > 0).count().to_string(),
            ),
        ],
    )
}

pub(super) fn swap_usage() -> Option<XswUsage> {
    let mut usage = XswUsage {
        xsu_total: 0,
        xsu_avail: 0,
        xsu_used: 0,
        xsu_pagesize: 0,
        xsu_encrypted: 0,
    };
    let mut len = size_of::<XswUsage>();
    let rc = unsafe {
        libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            (&raw mut usage).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && usage.xsu_total > 0).then_some(usage)
}

#[allow(dead_code)]
pub(super) fn darwin_swap() -> (u64, u64) {
    match swap_usage() {
        Some(u) => (u.xsu_total, u.xsu_total.saturating_sub(u.xsu_used)),
        None => (0, 0),
    }
}
