use crate::utils::{FastMap, FastMapExt as _};
use std::path::Path;

/// Second whitespace-separated field of `/proc/<pid>/statm` (resident
/// pages), parsed from bytes. Same acceptance as splitting on ASCII
/// whitespace and `str::parse::<u64>` on the second field: a trailing
/// non-digit in that field, a missing field, or overflow is `None`.
fn resident_pages(statm: &[u8]) -> Option<u64> {
    let mut i = 0;
    // Skip leading whitespace and the virtual-pages field.
    while i < statm.len() && statm[i].is_ascii_whitespace() {
        i += 1;
    }
    let field_start = i;
    while i < statm.len() && !statm[i].is_ascii_whitespace() {
        i += 1;
    }
    if i == field_start {
        return None;
    }
    while i < statm.len() && statm[i].is_ascii_whitespace() {
        i += 1;
    }
    let digits_start = i;
    let mut pages: u64 = 0;
    while i < statm.len() && statm[i].is_ascii_digit() {
        pages = pages
            .checked_mul(10)?
            .checked_add(u64::from(statm[i] - b'0'))?;
        i += 1;
    }
    if i == digits_start || (i < statm.len() && !statm[i].is_ascii_whitespace()) {
        return None;
    }
    Some(pages)
}

/// Extra scoped workers worth spawning for `pids` processes given the
/// caller's thread budget. The calling thread always scans too, so
/// `budget` is threads *beyond* the caller. Below 64 PIDs a spawn costs
/// more than the scan it would share; above that, roughly one worker
/// per 32 PIDs, capped at the historical 4.
fn top_workers(pids: usize, budget: usize) -> usize {
    if pids < 64 {
        return 0;
    }
    budget.min(4).min(pids / 32)
}
struct Leader {
    name: String,
    pid: u32,
    pages: u64,
}

#[cfg(test)]
fn rss_leader(proc_dir: &Path) -> Option<(Leader, usize)> {
    rss_leader_with_budget(proc_dir, crate::utils::local_worker_budget())
}

// Keep the directory open for relative statm/comm reads. Enumeration is
// complete before the RSS scan, so processes never waits for those reads.
pub(crate) struct ProcSnapshot {
    fd: i32,
    pids: Vec<u32>,
    #[cfg(target_os = "linux")]
    pub(crate) numeric_entries: u64,
}

impl Drop for ProcSnapshot {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

pub(crate) fn enumerate(proc_dir: &Path) -> Option<ProcSnapshot> {
    let prefix = proc_dir.as_os_str().as_encoded_bytes();
    let mut dir_cstr = Vec::with_capacity(prefix.len() + 1);
    dir_cstr.extend_from_slice(prefix);
    dir_cstr.push(0);
    let fd = unsafe {
        libc::open(
            dir_cstr.as_ptr() as *const libc::c_char,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }

    let mut snapshot = ProcSnapshot {
        fd,
        pids: Vec::with_capacity(512),
        #[cfg(target_os = "linux")]
        numeric_entries: 0,
    };
    crate::utils::scan_dir_fd_typed_while(fd, |name, _, _| {
        if name.is_empty() || !name.iter().all(u8::is_ascii_digit) {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            snapshot.numeric_entries += 1;
        }
        if name.len() <= 10 {
            let pid = name.iter().fold(0u64, |n, b| n * 10 + (b - b'0') as u64);
            if pid > 0 && pid <= u32::MAX as u64 {
                snapshot.pids.push(pid as u32);
            }
        }
        true
    });
    Some(snapshot)
}

#[cfg(test)]
fn rss_leader_with_budget(proc_dir: &Path, budget: usize) -> Option<(Leader, usize)> {
    rss_leader_in(&enumerate(proc_dir)?, budget)
}

fn read_statm(fd: i32, buf: &mut [u8]) -> usize {
    #[cfg(target_os = "linux")]
    {
        let n = crate::utils::read_fd(fd, buf.as_mut_ptr(), buf.len());
        if n <= 0 {
            return 0;
        }
        let n = n as usize;
        // Normal statm is one newline-terminated record. A short prefix
        // without the terminator must still be read through EOF.
        if buf[n - 1] == b'\n' {
            return n;
        }
        let rest = &mut buf[n..];
        n + crate::utils::read_fd_full(fd, rest.as_mut_ptr(), rest.len())
    }
    #[cfg(not(target_os = "linux"))]
    crate::utils::read_fd_full(fd, buf.as_mut_ptr(), buf.len())
}

fn rss_leader_in(snapshot: &ProcSnapshot, budget: usize) -> Option<(Leader, usize)> {
    let fd = snapshot.fd;
    let pids = snapshot.pids.as_slice();
    let scan_chunk = |chunk: &[u32]| -> (Option<Leader>, usize) {
        let mut rel_path = [0u8; 32];
        let mut buf = [0u8; 256];
        let mut pid_buf = [0u8; 24];
        let mut leader: Option<Leader> = None;
        let mut count = 0usize;

        for &pid in chunk {
            let pid_s = crate::utils::u64_to_ascii(pid as u64, &mut pid_buf);
            let plen = pid_s.len();
            rel_path[..plen].copy_from_slice(pid_s.as_bytes());
            rel_path[plen..plen + 7].copy_from_slice(b"/statm\0");
            let sfd = unsafe {
                crate::utils::raw_sys::sys_openat(
                    fd,
                    rel_path.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK,
                    0,
                )
            };
            if sfd < 0 {
                continue;
            }
            let n = read_statm(sfd as i32, &mut buf);
            unsafe { crate::utils::raw_sys::sys_close(sfd as i64) };
            if n == 0 {
                continue;
            }
            let Some(pages) = resident_pages(&buf[..n]) else {
                continue;
            };
            count += 1;
            if pages == 0
                || leader
                    .as_ref()
                    .is_some_and(|p| p.pages > pages || (p.pages == pages && p.pid <= pid))
            {
                continue;
            }
            rel_path[plen..plen + 6].copy_from_slice(b"/comm\0");
            let cfd = unsafe {
                crate::utils::raw_sys::sys_openat(
                    fd,
                    rel_path.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK,
                    0,
                )
            };
            if cfd < 0 {
                continue;
            }
            let cn = crate::utils::read_fd_full(cfd as i32, buf.as_mut_ptr(), buf.len());
            unsafe { crate::utils::raw_sys::sys_close(cfd as i64) };
            if cn == 0 {
                continue;
            }
            // comm is attacker-controlled text (any process can set
            // it via prctl): strip terminal sequences before display.
            let name = crate::utils::sanitize_external_text(&String::from_utf8_lossy(&buf[..cn]));
            if !name.is_empty() {
                leader = Some(Leader { name, pid, pages });
            }
        }
        (leader, count)
    };

    let workers = top_workers(pids.len(), budget);
    if workers == 0 {
        let (leader, count) = scan_chunk(pids);
        return Some((leader?, count));
    }

    // Workers pull batches of PIDs off a shared atomic index instead of
    // owning static chunks: per-PID cost varies (dead processes fail
    // fast, the leader pays a comm read), so static quarters leave the
    // slowest quarter as the tail. The calling thread scans too. If a
    // spawn fails, the remaining scanners still drain the whole index,
    // so no batch is ever lost to a failed spawn.
    const BATCH: usize = 16;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let scan_batches = |next: &std::sync::atomic::AtomicUsize| {
        let mut leader: Option<Leader> = None;
        let mut count = 0usize;
        loop {
            let start = next.fetch_add(BATCH, std::sync::atomic::Ordering::Relaxed);
            if start >= pids.len() {
                break;
            }
            let end = (start + BATCH).min(pids.len());
            let (batch_leader, batch_count) = scan_chunk(&pids[start..end]);
            count += batch_count;
            if let Some(cand) = batch_leader {
                // Same tie-break as inside a batch: smaller PID wins.
                let replace = leader.as_ref().is_none_or(|cur| {
                    cand.pages > cur.pages || (cand.pages == cur.pages && cand.pid < cur.pid)
                });
                if replace {
                    leader = Some(cand);
                }
            }
        }
        (leader, count)
    };
    let (mut best_leader, mut total_count): (Option<Leader>, usize) = (None, 0);
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(64 * 1024)
                    .spawn_scoped(s, || scan_batches(&next))
                    .ok()
            })
            .collect();
        // Caller participates; its result merges like any worker's.
        let (leader, count) = scan_batches(&next);
        total_count += count;
        best_leader = leader;
        for h in handles {
            if let Ok((l, c)) = h.join() {
                total_count += c;
                if let Some(cand) = l {
                    let replace = best_leader.as_ref().is_none_or(|cur| {
                        cand.pages > cur.pages || (cand.pages == cur.pages && cand.pid < cur.pid)
                    });
                    if replace {
                        best_leader = Some(cand);
                    }
                }
            }
        }
    });
    Some((best_leader?, total_count))
}

#[allow(dead_code)] // kept as the module's standard collect() entry point
pub fn collect() -> Option<(String, FastMap<String, String>)> {
    collect_with_budget(crate::utils::local_worker_budget())
}

/// `budget` = extra worker threads this scan may spawn beyond the
/// calling thread, from the process-wide affinity budget (see
/// `utils::local_worker_budget`); main charges prefetch threads
/// against the same budget before handing the remainder here.
pub fn collect_with_budget(budget: usize) -> Option<(String, FastMap<String, String>)> {
    collect_inner(None, budget)
}

#[cfg(target_os = "linux")]
pub(crate) fn collect_shared(
    snapshot: &ProcSnapshot,
    budget: usize,
) -> Option<(String, FastMap<String, String>)> {
    collect_inner(Some(snapshot), budget)
}

fn collect_inner(
    snapshot: Option<&ProcSnapshot>,
    budget: usize,
) -> Option<(String, FastMap<String, String>)> {
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
        .ok()
        .filter(|size| *size > 0)?;
    let (leader, count) = match snapshot {
        Some(snapshot) => rss_leader_in(snapshot, budget),
        None => rss_leader_in(&enumerate(Path::new("/proc"))?, budget),
    }?;
    let rss = leader.pages.checked_mul(page_size)?;
    let formatted = crate::utils::format_bytes(rss);
    let display = format!("{} (PID {}) — {}", leader.name, leader.pid, formatted);
    if cfg!(target_os = "linux") && !crate::modules::collect_needs_vars() {
        return Some((display, FastMap::new()));
    }
    let vars = FastMap::from_array([
        ("name".into(), leader.name),
        ("pid".into(), leader.pid.to_string()),
        ("rss".into(), formatted),
        ("rss_bytes".into(), rss.to_string()),
        ("top".into(), display.clone()),
        ("count".into(), count.to_string()),
    ]);
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::{resident_pages, rss_leader, rss_leader_with_budget, top_workers};
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn ranks_resident_not_virtual_pages_and_skips_disappearing_processes() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!("omni-fetch-top-rss-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        for (pid, statm, name) in [
            (7, "9000 4 2\n", Some("large virtual")),
            (8, "200 40 3\n", Some("\x1b[31mRSS winner\x1b[0m")),
            (9, "500 40 2\n", Some("higher PID")),
            (10, "9000 80 3\n", None),
            (11, "not a statm record\n", Some("invalid")),
            (12, "400 0 0\n", Some("zero RSS")),
        ] {
            let dir = fixture.0.join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("statm"), statm).unwrap();
            if let Some(name) = name {
                fs::write(dir.join("comm"), format!("{name}\n")).unwrap();
            }
        }
        #[cfg(target_os = "linux")]
        {
            let snapshot = super::enumerate(&fixture.0).unwrap();
            assert_eq!(snapshot.numeric_entries, 6);
            assert_eq!(super::rss_leader_in(&snapshot, 0).unwrap().1, 5);
        }
        let (leader, count) = rss_leader(&fixture.0).unwrap();
        assert_eq!(
            (leader.pid, leader.pages, leader.name.as_str(), count),
            (8, 40, "RSS winner", 5)
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn statm_short_read_does_not_truncate_resident_field() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let writer = std::thread::spawn(move || unsafe {
            libc::write(fds[1], b"100 4".as_ptr().cast(), 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
            libc::write(fds[1], b"2".as_ptr().cast(), 1);
            libc::close(fds[1]);
        });
        let mut buf = [0; 256];
        let n = super::read_statm(fds[0], &mut buf);
        crate::utils::close_fd(fds[0]);
        writer.join().unwrap();
        assert_eq!(resident_pages(&buf[..n]), Some(42));
    }

    #[test]
    fn resident_pages_byte_parsing_matches_field_splitting() {
        assert_eq!(resident_pages(b"9000 40 2\n"), Some(40));
        assert_eq!(resident_pages(b"  9000\t40"), Some(40));
        assert_eq!(resident_pages(b"9000 0 0"), Some(0));
        assert_eq!(resident_pages(b"9000"), None);
        assert_eq!(resident_pages(b""), None);
        assert_eq!(resident_pages(b"9000 40x 2"), None);
        assert_eq!(resident_pages(b"9000 -1 2"), None);
        assert_eq!(resident_pages(b"not a statm record\n"), None);
        assert_eq!(resident_pages(b"1 18446744073709551615"), Some(u64::MAX));
        assert_eq!(resident_pages(b"1 18446744073709551616"), None);
    }

    #[test]
    fn worker_count_follows_budget_and_pid_count() {
        assert_eq!(top_workers(10_000, 0), 0);
        assert_eq!(top_workers(63, 8), 0);
        assert_eq!(top_workers(64, 8), 2);
        assert_eq!(top_workers(128, 8), 4);
        assert_eq!(top_workers(10_000, 1), 1);
        assert_eq!(top_workers(10_000, 64), 4);
    }

    #[test]
    fn parallel_merge_prefers_smaller_pid_on_equal_rss() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("omni-fetch-top-par-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        // 96 PIDs (>= 64, so workers engage with a budget); the RSS tie
        // is between PID 1005 and the later PID 1090.
        for pid in 1000..1096u32 {
            let dir = fixture.0.join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            let pages = if pid == 1005 || pid == 1090 { 50 } else { 10 };
            fs::write(dir.join("statm"), format!("9000 {pages} 2\n")).unwrap();
            fs::write(dir.join("comm"), format!("proc{pid}\n")).unwrap();
        }
        for budget in [0, 1, 3] {
            let (leader, count) = rss_leader_with_budget(&fixture.0, budget).unwrap();
            assert_eq!(
                (leader.pid, leader.pages, count),
                (1005, 50, 96),
                "budget {budget}"
            );
        }
    }
}
