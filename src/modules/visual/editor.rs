use crate::utils::{FastMap, FastMapExt as _};
use std::path::Path;

/// Editor display name from a `$VISUAL`/`$EDITOR` value: the file
/// name of the first word, sanitized. The value is external text;
/// an escape sequence in it must not reach the terminal, even
/// under `--no-color`.
pub fn editor_name(ed: &str) -> Option<String> {
    let bin = ed.split_whitespace().next()?;
    let name = Path::new(bin).file_name()?.to_string_lossy();
    let name = crate::utils::sanitize_external_text(&name);
    if name.is_empty() { None } else { Some(name) }
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let ed = crate::utils::env_trimmed_str(c"VISUAL")
        .or_else(|| crate::utils::env_trimmed_str(c"EDITOR"))?;
    Some((editor_name(ed)?, FastMap::new()))
}

#[cfg(test)]
mod tests {
    use super::editor_name;

    #[test]
    fn editor_name_sanitizes_escapes() {
        assert_eq!(editor_name("vi").as_deref(), Some("vi"));
        assert_eq!(editor_name("/usr/bin/nvim -f").as_deref(), Some("nvim"));
        // ANSI injection in $EDITOR must not survive to the display.
        assert_eq!(
            editor_name("vi\x1b[31mINJ\x1b[0m;rm -rf /").as_deref(),
            Some("viINJ;rm")
        );
        assert_eq!(editor_name("\x1b[31m\x1b[0m"), None);
        assert_eq!(editor_name(""), None);
    }
}
