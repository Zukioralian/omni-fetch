//! Shell completion scripts. The script bodies live in
//! `bash.txt` / `zsh.txt` / `fish.txt` / `powershell.txt` next to
//! this file and are deflated with the help text by `build.rs`
//! (see `crate::embedded_text`); generating one inflates ~14.6 KiB
//! of text, only on an explicit `--completion`.

use crate::embedded_text;

pub fn generate_completion(shell: &str) -> String {
    // eq_ignore_ascii_case chain: no lowercase allocation.
    if shell.eq_ignore_ascii_case("bash") {
        embedded_text::text(embedded_text::BASH)
    } else if shell.eq_ignore_ascii_case("zsh") {
        embedded_text::text(embedded_text::ZSH)
    } else if shell.eq_ignore_ascii_case("fish") {
        embedded_text::text(embedded_text::FISH)
    } else if shell.eq_ignore_ascii_case("powershell") || shell.eq_ignore_ascii_case("pwsh") {
        embedded_text::text(embedded_text::POWERSHELL)
    } else {
        "# Unknown shell. Supported: bash, zsh, fish, powershell".to_string()
    }
}
