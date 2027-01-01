use crate::utils::{FastMap, FastMapExt as _};
use std::path::Path;

const KNOWN_SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "csh",
    "tcsh",
    "dash",
    "ash",
    "ksh",
    "mksh",
    "pdksh",
    "yash",
    "xonsh",
    "nu",
    "elvish",
    "ion",
    "oil",
    "osh",
    "pwsh",
    "powershell",
];

/// Shell name from a process name or path, when it is a known
/// shell. A leading `-` is the login-shell argv[0] convention.
fn known_shell_name(raw: &str) -> Option<String> {
    let base = Path::new(raw.trim()).file_name()?.to_string_lossy();
    let name = base.strip_prefix('-').unwrap_or(&base);
    KNOWN_SHELLS.contains(&name).then(|| name.to_string())
}

/// Which shell to report: the parent process when it is a known
/// shell (inside `/bin/csh -c` the answer is csh, whatever the
/// login shell in `$SHELL` says), except that a plain `sh`/`dash`
/// parent is usually a script wrapper, so a different known
/// `$SHELL` wins over it. Falls back to `$SHELL`.
fn choose_shell(parent: Option<String>, env_shell: Option<String>) -> Option<String> {
    let env_name = env_shell.as_deref().and_then(known_shell_name);
    match parent {
        Some(parent)
            if matches!(parent.as_str(), "sh" | "dash" | "ash")
                && env_name.as_deref().is_some_and(|env| env != parent) =>
        {
            env_name
        }
        Some(parent) => Some(parent),
        None => env_shell
            .and_then(|shell| {
                Path::new(&shell)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
            })
            .filter(|name| !name.is_empty()),
    }
}

/// Parent process name on Linux/Android from `/proc/<ppid>/comm`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn parent_process_name(ppid: i32) -> Option<String> {
    let path = std::ffi::CString::new(format!("/proc/{ppid}/comm")).ok()?;
    let mut buf = [0u8; 64];
    let bytes = crate::utils::read_small_file(&path, &mut buf)?;
    Some(std::str::from_utf8(bytes).ok()?.trim().to_string())
}

/// Parent process path on FreeBSD from `kern.proc.pathname.<pid>`,
/// with `kern.proc.args.<pid>` (argv[0] first) as the fallback.
/// There is no `/proc` on a stock install.
#[cfg(target_os = "freebsd")]
fn parent_process_name(ppid: i32) -> Option<String> {
    for node in ["kern.proc.pathname", "kern.proc.args"] {
        let name = std::ffi::CString::new(format!("{node}.{ppid}")).ok()?;
        let mut buf = [0u8; 512];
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
        if rc != 0 || len == 0 {
            continue;
        }
        let bytes = &buf[..len.min(buf.len())];
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        if let Ok(text) = std::str::from_utf8(&bytes[..end]) {
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
fn parent_process_name(_ppid: i32) -> Option<String> {
    None
}

fn parent_shell() -> Option<String> {
    let ppid = unsafe { libc::getppid() };
    if ppid <= 1 {
        return None;
    }
    known_shell_name(&parent_process_name(ppid)?)
}

fn shell_from_passwd() -> Option<String> {
    let uid = unsafe { libc::getuid() };
    let mut uid_buf = [0u8; 24];
    let uid_s = crate::utils::u64_to_ascii(uid as u64, &mut uid_buf);
    let mut buf = [0u8; 4096];
    let bytes = crate::utils::read_small_file(c"/etc/passwd", &mut buf)?;
    let content = std::str::from_utf8(bytes).ok()?;
    for line in content.lines() {
        let mut fields = line.split(':');
        let _name = fields.next()?;
        let _pw = fields.next()?;
        if fields.next() == Some(uid_s)
            && let Some(sh) = fields.nth(3)
        {
            let sh = sh.trim();
            if !sh.is_empty() {
                return Some(sh.to_string());
            }
        }
    }
    None
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let env_shell = crate::utils::env_trimmed(c"SHELL")
        .or_else(shell_from_passwd)
        // Shared getpwuid snapshot with users.
        .or_else(|| crate::utils::passwd_entry().shell.clone());
    let name = choose_shell(parent_shell(), env_shell)?;
    if name.is_empty() {
        None
    } else {
        Some((name, FastMap::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::{choose_shell, known_shell_name};

    #[test]
    fn parent_shell_wins_over_login_shell() {
        // Inside /bin/csh -c under root: $SHELL says sh, parent csh.
        assert_eq!(
            choose_shell(Some("csh".into()), Some("/bin/sh".into())),
            Some("csh".into())
        );
        assert_eq!(
            choose_shell(Some("tcsh".into()), Some("/bin/sh".into())),
            Some("tcsh".into())
        );
        // A sh wrapper script under an interactive zsh: $SHELL wins.
        assert_eq!(
            choose_shell(Some("sh".into()), Some("/usr/bin/zsh".into())),
            Some("zsh".into())
        );
        // No shell parent: $SHELL as before, unknown names kept.
        assert_eq!(
            choose_shell(None, Some("/bin/fish".into())),
            Some("fish".into())
        );
        assert_eq!(
            choose_shell(None, Some("/opt/myshell".into())),
            Some("myshell".into())
        );
        assert_eq!(choose_shell(None, None), None);
    }

    #[test]
    fn known_shell_names() {
        assert_eq!(known_shell_name("/bin/csh"), Some("csh".into()));
        assert_eq!(known_shell_name("-zsh"), Some("zsh".into()));
        assert_eq!(known_shell_name("konsole"), None);
        assert_eq!(known_shell_name("/usr/bin/timeout"), None);
    }
}
