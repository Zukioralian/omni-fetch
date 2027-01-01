//! `command` module: run a user-configured shell command and show its output.
//!
//! The collector entry point ([`collect`]) has no access to the configured
//! command text, so it stays a stub returning `None`; callers that do have
//! the spec (currently `main`, via `[format] command = "..."`) should use
//! [`collect_with`] / [`run_command`] instead of spawning a shell themselves,
//! so the timeout and output cap below always apply.

use crate::utils::{FastMap, FastMapExt as _};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Maximum number of stdout bytes kept from the command. Anything beyond
/// this prefix is read and discarded (see [`run_command`]), so a command
/// printing forever cannot exhaust memory or deadlock on a full pipe.
/// Note the cap applies to the raw output prefix: if the first
/// [`MAX_OUTPUT_BYTES`] are all blank lines, the result is `None`, and a
/// first line longer than the cap comes back truncated to it.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// How often the wait loop re-checks whether the child has exited.
const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// After the shell exits, how long to keep draining stdout that is still
/// in flight (pipe buffer, or a background grandchild holding the pipe
/// open) before giving up and using what has already arrived.
const EXIT_DRAIN_GRACE: Duration = Duration::from_millis(100);

/// Collector stub: without a configured spec there is nothing to run.
/// Kept for the generic collector dispatch; use [`collect_with`] when the
/// configured command text is available.
#[allow(dead_code)] // Collector stub for generic dispatch.
pub fn collect() -> Option<(String, FastMap<String, String>)> {
    None
}

/// Run `spec` via [`run_command`] and package the result the way other
/// collectors do: the display value plus `val`/`value` template variables
/// holding the same string.
#[allow(dead_code)] // Public library API; the binary passes an explicit timeout.
pub fn collect_with(spec: &str, timeout: Duration) -> Option<(String, FastMap<String, String>)> {
    let value = run_command(spec, timeout)?;
    let vars = FastMap::from_array([
        ("val".to_string(), value.clone()),
        ("value".to_string(), value.clone()),
    ]);
    Some((value, vars))
}

/// Run `spec` through the platform shell (`/bin/sh -c` on unix,
/// `$PREFIX/bin/sh` or `/system/bin/sh` on Android,
/// `cmd /C` on Windows) and return its first non-empty stdout line,
/// trimmed and sanitized: escape sequences are stripped and control
/// characters become spaces. Output is decoded lossily, so invalid
/// UTF-8 becomes U+FFFD instead of failing the module.
///
/// Semantics, deliberately matching what `main` did inline before, plus
/// the limits it lacked:
///
/// - Empty/whitespace-only `spec`, or a zero `timeout`, returns `None`
///   without spawning anything. A `timeout` so large the deadline
///   overflows `Instant` is treated as "no deadline".
/// - Stdin and stderr are `/dev/null`: a command reading stdin gets EOF
///   instead of hanging on the terminal, and stderr never reaches the
///   display (so a missing command, whose complaint goes to stderr,
///   yields `None`).
/// - Stdout is drained on a reader thread and only the first
///   [`MAX_OUTPUT_BYTES`] are kept; the rest is discarded as it arrives,
///   so arbitrarily large output neither deadlocks nor grows memory.
/// - On timeout the command is killed — on unix its whole process group
///   (the shell is started in its own session via `setsid`, so the
///   group id is the shell pid on every unix, FreeBSD included), on
///   Windows just the `cmd` process, so grandchildren there may
///   survive — and `None` is returned, discarding any partial output.
///   A command that daemonizes itself into a new session escapes the
///   unix group kill too.
/// - Exit status is ignored: a command that prints something and then
///   exits non-zero (or dies by signal) still yields its output, since
///   plenty of useful one-liners do exactly that (`grep -c` finding
///   nothing, version probes, ...). Non-zero with no stdout is `None`,
///   as is a spawn failure.
/// - The call waits for the shell to exit even if a complete line has
///   already arrived (`echo hi; sleep 5` times out rather than returning
///   `hi` early). The one shortcut: once the shell has exited and a
///   complete non-empty line is in hand, leftover pipe data is not
///   waited for, so `echo hi; sleep 5 &` returns `hi` promptly instead
///   of blocking on the background job's inherited stdout. Whatever
///   is left in the process group after the shell exits is killed
///   and waited out (group empty, pipe at EOF) before returning, so
///   a background job cannot hold the run's own output pipe open
///   after printing — on FreeBSD it did exactly that, and the
///   capturing caller hung until its own timeout despite the result
///   already being printed. A background job that wants to outlive
///   the fetch must daemonize into its own session.
pub fn run_command(spec: &str, timeout: Duration) -> Option<String> {
    if spec.trim().is_empty() || timeout.is_zero() {
        return None;
    }

    let mut cmd = shell_command(spec);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own session (pgid == child pid) so a timeout, or the
        // leftover-group cleanup after exit, can kill the shell's
        // children too, not just the shell. `setsid` in pre_exec
        // instead of `process_group(0)`: the latter goes through
        // posix_spawn's SETPGROUP attribute where available, whose
        // pgroup-0 semantics are not portable (on FreeBSD the
        // background grandchild survived the group kill and held
        // the run's output pipe). setsid is async-signal-safe and
        // behaves the same everywhere; the shell also loses the
        // controlling terminal, which a fetch module with nulled
        // stdin does not need.
        // SAFETY: setsid(2) touches no memory and is safe to call
        // in the forked child before exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flash for a fetch module.
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    // Drain stdout on a thread: the wait loop below must be free to
    // enforce the deadline while the pipe is being emptied. The reader
    // only forwards the first MAX_OUTPUT_BYTES and discards the rest,
    // which also bounds the channel queue.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let reader = std::thread::Builder::new()
        .name("omni-fetch-command-stdout".to_string())
        .spawn(move || {
            let mut sent = 0usize;
            let mut chunk = [0u8; 8192];
            loop {
                match stdout.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if sent < MAX_OUTPUT_BYTES {
                            let take = n.min(MAX_OUTPUT_BYTES - sent);
                            if tx.send(chunk[..take].to_vec()).is_err() {
                                // Receiver gone (we already returned);
                                // closing the pipe is the right signal
                                // to a still-writing grandchild.
                                break;
                            }
                            sent += take;
                        }
                        // Beyond the cap: keep reading and discarding
                        // so the writer never blocks on a full pipe.
                    }
                }
            }
        });
    if reader.is_err() {
        kill_tree(&mut child);
        let _ = child.wait();
        return None;
    }

    let deadline = Instant::now().checked_add(timeout);
    let mut buf: Vec<u8> = Vec::new();
    let mut stdout_eof = false;
    loop {
        // Wait briefly for output; this doubles as the poll sleep.
        if stdout_eof {
            std::thread::sleep(POLL_INTERVAL);
        } else {
            let wait = match deadline {
                Some(d) => POLL_INTERVAL.min(d.saturating_duration_since(Instant::now())),
                None => POLL_INTERVAL,
            };
            match rx.recv_timeout(wait) {
                Ok(chunk) => push_capped(&mut buf, &chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => stdout_eof = true,
            }
            // Whatever else already arrived, without blocking.
            loop {
                match rx.try_recv() {
                    Ok(chunk) => push_capped(&mut buf, &chunk),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        stdout_eof = true;
                        break;
                    }
                }
            }
        }

        match child.try_wait() {
            Ok(Some(_status)) => {
                // Status deliberately ignored (see doc comment).
                if !stdout_eof {
                    drain_after_exit(&rx, &mut buf);
                }
                // Kill whatever is left in the group, whether or
                // not stdout reached EOF: a background grandchild
                // (`echo hi; sleep 5 &`) may have closed the command
                // pipe yet still hold inherited descriptors, and a
                // surviving one keeps the caller's capture pipe (and
                // with it the whole run) open long after the output
                // printed. Then wait until the group is actually
                // empty and the reader sees EOF, so returning means
                // no grandchild is left holding anything.
                kill_tree(&mut child);
                wait_group_empty(&child);
                if !stdout_eof {
                    drain_until_eof(&rx, &mut buf);
                }
                break;
            }
            Ok(None) => {
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    kill_tree(&mut child);
                    let _ = child.wait();
                    wait_group_empty(&child);
                    return None;
                }
            }
            Err(_) => {
                kill_tree(&mut child);
                let _ = child.wait();
                wait_group_empty(&child);
                return None;
            }
        }
    }

    first_non_empty_line(&buf)
}

#[cfg(all(not(windows), not(target_os = "android")))]
fn shell_command(spec: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(spec);
    cmd
}

// Android has no /bin/sh. Termux keeps its shell under $PREFIX/bin,
// and the system shell lives in /system/bin.
#[cfg(target_os = "android")]
fn shell_command(spec: &str) -> Command {
    let shell = std::env::var_os("PREFIX")
        .map(|prefix| std::path::PathBuf::from(prefix).join("bin/sh"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("/system/bin/sh"));
    let mut cmd = Command::new(shell);
    cmd.arg("-c").arg(spec);
    cmd
}

#[cfg(windows)]
fn shell_command(spec: &str) -> Command {
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg(spec);
    cmd
}

/// How long to wait for a killed process group to empty out, and for
/// the stdout reader to reach EOF afterwards. SIGKILL is not
/// instantaneous, but a group that is still populated after this is
/// stuck in uninterruptible sleep and not worth blocking a fetch on.
const GROUP_EMPTY_GRACE: Duration = Duration::from_millis(200);

/// Kill the child and, on unix, everything left in its process group.
/// Best effort: races with a just-exited child are expected and ignored.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        // Negative pid targets the session/group created via setsid.
        // If the shell already exited but grandchildren remain in the
        // group, this still reaches them; child.kill() below then just
        // fails harmlessly on the reaped-or-zombie shell.
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            // SAFETY: plain kill(2) with a pid we spawned; no memory
            // is accessed through the arguments.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

/// Wait until no process remains in the child's group (unix), so a
/// killed grandchild is provably gone — descriptors closed — before
/// the caller returns. Bounded by [`GROUP_EMPTY_GRACE`]; a no-op on
/// Windows, where there is no group to poll.
fn wait_group_empty(child: &Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid <= 0 {
            return;
        }
        let grace_end = Instant::now() + GROUP_EMPTY_GRACE;
        loop {
            // SAFETY: signal 0 only probes existence of the group.
            let alive = unsafe { libc::kill(-pgid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
            if !alive || Instant::now() >= grace_end {
                return;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// After the leftover group is killed, collect stdout until the
/// reader reports EOF, bounded by [`GROUP_EMPTY_GRACE`] in case a
/// grandchild escaped into its own session while holding the pipe.
fn drain_until_eof(rx: &Receiver<Vec<u8>>, buf: &mut Vec<u8>) {
    let grace_end = Instant::now() + GROUP_EMPTY_GRACE;
    loop {
        let remaining = grace_end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        match rx.recv_timeout(remaining) {
            Ok(chunk) => push_capped(buf, &chunk),
            Err(_) => return,
        }
    }
}

fn push_capped(buf: &mut Vec<u8>, chunk: &[u8]) {
    if buf.len() < MAX_OUTPUT_BYTES {
        let take = chunk.len().min(MAX_OUTPUT_BYTES - buf.len());
        buf.extend_from_slice(&chunk[..take]);
    }
}

/// The shell has exited but stdout may still deliver buffered bytes, or
/// stay open in a background grandchild. Collect what arrives within
/// [`EXIT_DRAIN_GRACE`]; stop early once a complete non-empty line is
/// in hand, since nothing after it can change the result. The reader
/// thread is left detached if the pipe outlives the grace period.
fn drain_after_exit(rx: &Receiver<Vec<u8>>, buf: &mut Vec<u8>) {
    let grace_end = Instant::now() + EXIT_DRAIN_GRACE;
    loop {
        loop {
            match rx.try_recv() {
                Ok(chunk) => push_capped(buf, &chunk),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if has_complete_non_empty_line(buf) {
            return;
        }
        let remaining = grace_end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        match rx.recv_timeout(remaining.min(POLL_INTERVAL)) {
            Ok(chunk) => push_capped(buf, &chunk),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// True if `buf` contains a newline-terminated line with content
/// that survives sanitizing, i.e. the eventual result is already
/// decided.
fn has_complete_non_empty_line(buf: &[u8]) -> bool {
    match buf.iter().rposition(|&b| b == b'\n') {
        Some(end) => first_non_empty_line(&buf[..end]).is_some(),
        None => false,
    }
}

/// Drop a UTF-8 sequence cut in half by the output cap. The kept
/// prefix ends at exactly [`MAX_OUTPUT_BYTES`]; when a multi-byte
/// character straddles that boundary, its leading bytes are in
/// the buffer and the rest was discarded, and lossy decoding
/// would print U+FFFD for a character that was never invalid.
/// A genuinely invalid tail stays, and lossy decoding reports it
/// as before.
fn trim_incomplete_utf8_tail(buf: &[u8]) -> &[u8] {
    if buf.len() < MAX_OUTPUT_BYTES {
        return buf;
    }
    // The lead byte of a cut sequence sits within the last
    // three bytes; continuation bytes follow it.
    for back in 1..=3.min(buf.len()) {
        let lead = buf[buf.len() - back];
        let expected = match lead {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => continue,
        };
        if back < expected
            && buf[buf.len() - back + 1..]
                .iter()
                .all(|byte| (0x80..=0xBF).contains(byte))
        {
            return &buf[..buf.len() - back];
        }
        return buf;
    }
    buf
}

/// First line with displayable content, sanitized the way other
/// external text is: raw escape sequences are stripped and
/// control characters (NUL included) become spaces, so command
/// output cannot inject ANSI into the table, `--no-color` runs
/// and exports included. A line that is only escapes or control
/// characters has nothing to show and is skipped.
fn first_non_empty_line(buf: &[u8]) -> Option<String> {
    String::from_utf8_lossy(trim_incomplete_utf8_tail(buf))
        .lines()
        .map(crate::utils::sanitize_external_text)
        .find(|line| !line.is_empty())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::MAX_OUTPUT_BYTES;
    use super::{collect, collect_with, first_non_empty_line, run_command};
    use std::time::Duration;
    #[cfg(unix)]
    use std::time::Instant;

    const GENEROUS: Duration = Duration::from_secs(10);

    #[test]
    fn echo_returns_trimmed_line() {
        assert_eq!(
            run_command("echo hello", GENEROUS).as_deref(),
            Some("hello")
        );
    }

    #[test]
    fn collect_stub_and_collect_with_vars() {
        assert!(collect().is_none());
        let (value, vars) = collect_with("echo hello", GENEROUS).expect("echo should succeed");
        assert_eq!(value, "hello");
        assert_eq!(vars.get("val").map(String::as_str), Some("hello"));
        assert_eq!(vars.get("value").map(String::as_str), Some("hello"));
        assert_eq!(vars.len(), 2);
    }

    #[test]
    fn empty_spec_and_zero_timeout_spawn_nothing() {
        assert!(run_command("", GENEROUS).is_none());
        assert!(run_command("   \n\t ", GENEROUS).is_none());
        assert!(run_command("echo hello", Duration::ZERO).is_none());
        assert!(collect_with("", GENEROUS).is_none());
    }

    #[test]
    fn nonexistent_command_is_none() {
        // Shell reports 127 on stderr, which is nulled; no stdout.
        assert!(run_command("omni-fetch-no-such-command-xyz", GENEROUS).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn first_non_empty_line_wins_and_is_trimmed() {
        let spec = "printf '  \\n\\n   second line  \\nthird\\n'";
        assert_eq!(run_command(spec, GENEROUS).as_deref(), Some("second line"));
        // No trailing newline: the partial last line still counts.
        assert_eq!(
            run_command("printf '  tail  '", GENEROUS).as_deref(),
            Some("tail")
        );
        // Blank output only.
        assert!(run_command("printf '\\n  \\n'", GENEROUS).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn output_is_sanitized() {
        // Raw ANSI in the output does not reach the display.
        assert_eq!(
            run_command("printf '\\033[31mRED\\033[0m\\n'", GENEROUS).as_deref(),
            Some("RED")
        );
        // NUL becomes a space instead of a raw control byte.
        assert_eq!(
            run_command("printf 'AAA\\000BBB\\n'", GENEROUS).as_deref(),
            Some("AAA BBB")
        );
        // A line of escapes only has nothing to show; the next
        // line wins, and escapes alone yield no row at all.
        assert_eq!(
            run_command("printf '\\033[31m\\033[0m\\nreal\\n'", GENEROUS).as_deref(),
            Some("real")
        );
        assert!(run_command("printf '\\033[31m\\033[0m\\n'", GENEROUS).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn stderr_is_ignored() {
        assert_eq!(
            run_command("echo out; echo err >&2", GENEROUS).as_deref(),
            Some("out")
        );
        assert!(run_command("echo err >&2", GENEROUS).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn stdin_is_null_not_terminal() {
        // `cat` would block forever on a terminal; with stdin nulled it
        // sees EOF and exits immediately with no output.
        let start = Instant::now();
        assert!(run_command("cat", GENEROUS).is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn nonzero_exit_keeps_output_but_not_emptiness() {
        // Documented choice: exit status is ignored when stdout has a
        // usable line; with no stdout there is simply nothing to show.
        #[cfg(unix)]
        let (with_output, without_output) = ("echo oops; exit 3", "exit 3");
        #[cfg(windows)]
        let (with_output, without_output) = ("echo oops& exit 3", "exit 3");
        assert_eq!(run_command(with_output, GENEROUS).as_deref(), Some("oops"));
        assert!(run_command(without_output, GENEROUS).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_and_returns_none() {
        let start = Instant::now();
        assert!(run_command("sleep 5", Duration::from_millis(100)).is_none());
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timeout took {:?}",
            start.elapsed()
        );
        // Partial output before the hang is discarded on timeout.
        let start = Instant::now();
        assert!(run_command("echo hi; sleep 5", Duration::from_millis(100)).is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_whole_process_group() {
        // The shell waits on a background child; killing only the shell
        // would leave `sleep` holding stdout and stall the drain.
        let start = Instant::now();
        assert!(run_command("sleep 5 & wait", Duration::from_millis(100)).is_none());
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "group kill took {:?}",
            start.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn background_grandchild_holding_stdout_does_not_block() {
        // Shell exits at once; the background sleep inherits stdout.
        // The complete line is already in hand, so no waiting for EOF.
        let start = Instant::now();
        assert_eq!(
            run_command("echo hi; sleep 5 &", GENEROUS).as_deref(),
            Some("hi")
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "background grandchild blocked for {:?}",
            start.elapsed()
        );
        // The leftover group is killed, not left holding inherited
        // descriptors: a grandchild that would write a file after
        // a delay never gets to.
        let marker =
            std::env::temp_dir().join(format!("omni-fetch-grandchild-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let spec = format!("echo hi; (sleep 0.3; touch {}) &", marker.display());
        assert_eq!(run_command(&spec, GENEROUS).as_deref(), Some("hi"));
        std::thread::sleep(Duration::from_millis(600));
        assert!(!marker.exists(), "background grandchild survived");

        // Same when the grandchild closes stdout, so the pipe
        // reaches EOF while it lives: the leftover group is killed
        // unconditionally, not only when the pipe stays open. This
        // is the FreeBSD hang: result printed, caller still blocked
        // on descriptors the grandchild inherited.
        let _ = std::fs::remove_file(&marker);
        let spec = format!(
            "echo hi; (sleep 0.3; touch {}) >/dev/null 2>&1 &",
            marker.display()
        );
        let start = Instant::now();
        assert_eq!(run_command(&spec, GENEROUS).as_deref(), Some("hi"));
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(600));
        assert!(
            !marker.exists(),
            "stdout-closing background grandchild survived"
        );
    }

    #[cfg(unix)]
    #[test]
    fn large_output_is_capped_and_drained() {
        // ~1 MiB single line: kept prefix is exactly the cap, and the
        // writer never deadlocks on a full pipe.
        let spec = "head -c 1048576 /dev/zero | tr '\\0' 'x'";
        let start = Instant::now();
        let value = run_command(spec, GENEROUS).expect("large output should succeed");
        assert_eq!(value.len(), MAX_OUTPUT_BYTES);
        assert!(value.bytes().all(|b| b == b'x'));
        assert!(start.elapsed() < Duration::from_secs(5));

        // Large tail after a usable first line is drained, not waited
        // on beyond the command's own runtime.
        let spec = "echo first; head -c 1048576 /dev/zero | tr '\\0' 'x'";
        assert_eq!(run_command(spec, GENEROUS).as_deref(), Some("first"));
    }

    #[test]
    fn cap_cut_character_leaves_no_replacement() {
        // 65535 ASCII bytes plus a 4-byte rocket: the cap keeps
        // one rocket byte, which must drop instead of decoding
        // as U+FFFD.
        let cap = super::MAX_OUTPUT_BYTES;
        let mut buf = vec![b'A'; cap - 1];
        buf.extend_from_slice("🚀".as_bytes());
        buf.truncate(cap);
        let value = first_non_empty_line(&buf).expect("line");
        assert_eq!(value.len(), cap - 1);
        assert!(value.bytes().all(|b| b == b'A'));
        // A character ending exactly at the cap survives whole.
        let mut buf = vec![b'A'; cap - 4];
        buf.extend_from_slice("🚀".as_bytes());
        let value = first_non_empty_line(&buf).expect("line");
        assert!(value.ends_with('🚀'));
        assert_eq!(value.len(), cap);
    }
}
