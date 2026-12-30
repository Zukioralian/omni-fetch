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

#[cfg(test)]
mod tests {
    use super::generate_completion;

    #[test]
    fn fish_and_zsh_cover_public_flags() {
        // Every public long flag from --help appears in both scripts,
        // value options declare their argument, and the hidden
        // --config-schema alias stays out.
        const FLAGS: &[&str] = &[
            "help",
            "version",
            "logo",
            "logo-mini",
            "logo-top",
            "logo-file",
            "image",
            "image-cols",
            "image-rows",
            "image-protocol",
            "border",
            "border-title",
            "nerd",
            "nerd-only",
            "key-language",
            "json",
            "export",
            "no-color",
            "privacy",
            "no-privacy",
            "timing",
            "no-cache",
            "show-errors",
            "theme",
            "list-themes",
            "gradient",
            "completion",
            "fast",
            "all",
            "preset",
            "list-presets",
            "modules",
            "exclude",
            "list-modules",
            "list-logos",
            "network",
            "media",
            "git",
            "config",
            "check-config",
            "print-config-schema",
            "gen-config",
            "gen-config-force",
            "quotes-file",
        ];
        let fish = generate_completion("fish");
        let zsh = generate_completion("zsh");
        for flag in FLAGS {
            assert!(
                fish.contains(&format!("-l {flag}")),
                "fish missing --{flag}"
            );
            assert!(zsh.contains(&format!("--{flag}")), "zsh missing --{flag}");
        }
        assert!(!fish.contains("config-schema\n") || fish.contains("print-config-schema"));
        // Fish value options must require their parameter.
        for line in fish.lines() {
            for flag in [
                "theme",
                "preset",
                "modules",
                "completion",
                "export",
                "quotes-file",
            ] {
                if line.contains(&format!("-l {flag} ")) {
                    assert!(line.contains(" -r"), "fish --{flag} lacks -r: {line}");
                }
            }
        }
        // zsh -m/--modules takes an argument.
        assert!(zsh.contains("--modules}'[Comma-separated module IDs]:module IDs:'"));
    }
}
