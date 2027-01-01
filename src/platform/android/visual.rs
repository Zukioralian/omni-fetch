use super::*;

pub(super) fn is_termux_env(prefix: Option<&str>, home: Option<&str>) -> bool {
    [prefix, home]
        .into_iter()
        .flatten()
        .any(|path| path.contains("com.termux"))
}

/// `terminal` on Android: Termux is the terminal, `xterm-256color`
/// is only its `$TERM` value.
pub fn terminal() -> Option<(String, FastMap<String, String>)> {
    let prefix = crate::utils::env_trimmed_str(c"PREFIX");
    let home = crate::utils::env_trimmed_str(c"HOME");
    if is_termux_env(prefix, home) {
        return Some(("Termux".to_string(), FastMap::new()));
    }
    if let Some(program) = crate::utils::env_trimmed_str(c"TERM_PROGRAM") {
        let program = crate::modules::visual::terminal::terminal_name(program);
        if !program.is_empty() {
            return Some((program, FastMap::new()));
        }
    }
    // $TERM (xterm-256color) is a terminfo name, not a terminal
    // emulator; showing it as the terminal was a false value.
    None
}

/// `locale` on Android: the system locale property wins over the
/// Termux shell's `LANG`.
pub fn locale() -> Option<(String, FastMap<String, String>)> {
    let locale = if !props().locale.is_empty() {
        props().locale.clone()
    } else {
        [c"LC_ALL", c"LC_MESSAGES", c"LANG"]
            .into_iter()
            .find_map(crate::utils::env_trimmed_str)
            .unwrap_or("C")
            .to_string()
    };
    let vars = vars_if_needed(vec![("locale", locale.clone())]);
    Some((locale, vars))
}
