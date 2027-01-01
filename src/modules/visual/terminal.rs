use crate::utils::env_trimmed_str;
use crate::utils::{FastMap, FastMapExt as _};

/// Longest terminal name shown. Real values (`xterm-256color`,
/// `Windows Terminal`) are far shorter; a 300-character `$TERM`
/// is truncated instead of printed whole.
pub const MAX_TERMINAL_NAME_CHARS: usize = 64;

/// Terminal display name from an environment value (`$TERM`,
/// `$TERM_PROGRAM`, `$TERMINAL`): sanitized external text, capped
/// at [`MAX_TERMINAL_NAME_CHARS`] characters.
pub fn terminal_name(raw: &str) -> String {
    let clean = crate::utils::sanitize_external_text(raw);
    clean.chars().take(MAX_TERMINAL_NAME_CHARS).collect()
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let term = env_trimmed_str(c"TERM_PROGRAM")
        .map(str::to_owned)
        .or_else(|| env_trimmed_str(c"KITTY_PID").map(|_| "kitty".to_string()))
        .or_else(|| env_trimmed_str(c"KONSOLE_VERSION").map(|_| "konsole".to_string()))
        .or_else(|| {
            env_trimmed_str(c"ALACRITTY_SOCKET")
                .or_else(|| env_trimmed_str(c"ALACRITTY_LOG"))
                .map(|_| "alacritty".to_string())
        })
        .or_else(|| env_trimmed_str(c"WT_SESSION").map(|_| "Windows Terminal".to_string()))
        .or_else(|| env_trimmed_str(c"TERMINAL").map(str::to_owned))
        .or_else(|| env_trimmed_str(c"TERM").map(str::to_owned))
        .or_else(|| env_trimmed_str(c"SSH_TTY").map(|_| "ssh".to_string()))
        .unwrap_or_else(|| "terminal".to_string());
    let term = terminal_name(&term);
    Some((
        if term.is_empty() {
            "terminal".to_string()
        } else {
            term
        },
        FastMap::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{MAX_TERMINAL_NAME_CHARS, terminal_name};

    #[test]
    fn terminal_name_sanitizes_and_caps_length() {
        assert_eq!(terminal_name("xterm-256color"), "xterm-256color");
        assert_eq!(terminal_name("xterm\x1b[31mINJ\x1b[0m"), "xtermINJ");
        let long = "x".repeat(300);
        assert_eq!(
            terminal_name(&long).chars().count(),
            MAX_TERMINAL_NAME_CHARS
        );
        // The cap counts characters, not bytes.
        let wide = "я".repeat(300);
        assert_eq!(
            terminal_name(&wide).chars().count(),
            MAX_TERMINAL_NAME_CHARS
        );
    }
}
