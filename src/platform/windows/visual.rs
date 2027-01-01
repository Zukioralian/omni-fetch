//! Shell, terminal, theme, font, wallpaper.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use super::process::{exe_stem, parent_chain};
use crate::utils;
use std::fs;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const SHELLS: &[&str] = &[
    "pwsh",
    "powershell",
    "cmd",
    "bash",
    "zsh",
    "fish",
    "nu",
    "elvish",
    "wsl",
];
const TERMINALS: &[&str] = &[
    "WindowsTerminal",
    "windows terminal",
    "wt",
    "conhost",
    "wezterm-gui",
    "wezterm",
    "alacritty",
    "kitty",
    "Code",
    "Cursor",
    "Tabby",
    "fluent-terminal",
    "Hyper",
    "Terminus",
];

pub(super) fn shell() -> Collected {
    if let Some(name) = utils::env_trimmed_str(c"SHELL") {
        let stem = exe_stem(name);
        return display_only(stem.to_string());
    }
    for row in parent_chain().iter().skip(1) {
        let stem = exe_stem(&row.exe);
        if SHELLS.iter().any(|s| s.eq_ignore_ascii_case(stem)) {
            return display_only(stem.to_string());
        }
    }
    if let Some(comspec) = utils::env_trimmed_str(c"COMSPEC") {
        return display_only(exe_stem(comspec).to_string());
    }
    display_only("cmd".into())
}

pub(super) fn terminal() -> Collected {
    if utils::env_trimmed_str(c"WT_SESSION").is_some() {
        return display_only("Windows Terminal".into());
    }
    if let Some(tp) = utils::env_trimmed_str(c"TERM_PROGRAM") {
        return display_only(tp.to_string());
    }
    for row in parent_chain().iter().skip(1) {
        let stem = exe_stem(&row.exe);
        if TERMINALS.iter().any(|s| s.eq_ignore_ascii_case(stem)) {
            let name = if stem.eq_ignore_ascii_case("WindowsTerminal")
                || stem.eq_ignore_ascii_case("wt")
            {
                "Windows Terminal"
            } else if stem.eq_ignore_ascii_case("conhost") {
                "conhost"
            } else {
                stem
            };
            return display_only(name.to_string());
        }
    }
    display_only("conhost".into())
}

fn wt_settings() -> Option<&'static str> {
    static SETTINGS: LazyLock<Option<String>> = LazyLock::new(|| {
        let local = std::env::var_os("LOCALAPPDATA")?;
        let packages = PathBuf::from(local).join(r"Packages");
        let rd = fs::read_dir(packages).ok()?;
        for ent in rd.flatten() {
            let name = ent.file_name();
            let n = name.to_string_lossy();
            if n.starts_with("Microsoft.WindowsTerminal") {
                let p = ent.path().join(r"LocalState\settings.json");
                return fs::read_to_string(p).ok();
            }
        }
        None
    });
    SETTINGS.as_deref()
}

fn json_string_field(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let rest = text.split(&pat).nth(1)?;
    let rest = rest.trim_start().trim_start_matches(':').trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let end = rest[1..].find('"')?;
    Some(rest[1..1 + end].to_string())
}

pub(super) fn terminalfont() -> Collected {
    if let Some(settings) = wt_settings()
        && let Some(face) = json_string_field(settings, "face")
    {
        return display_only(face);
    }
    if let Some(face) = reg_sz(HKEY_CURRENT_USER, r"Console", "FaceName") {
        return display_only(face);
    }
    None
}

/// Visible console window size in cells. Shared by the terminalsize
/// collector, the renderer, and the TUI so GetConsoleScreenBufferInfo
/// is declared once.
pub(crate) fn console_window_size() -> Option<(usize, usize)> {
    let h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if h.is_null() || h == INVALID_HANDLE {
        return None;
    }
    let mut info = MaybeUninit::<ConsoleScreenBufferInfo>::uninit();
    if unsafe { GetConsoleScreenBufferInfo(h, info.as_mut_ptr()) } == 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let cols = (info.window_right.saturating_sub(info.window_left) + 1) as usize;
    let rows = (info.window_bottom.saturating_sub(info.window_top) + 1) as usize;
    (cols > 0 && rows > 0).then_some((cols, rows))
}

pub(super) fn terminalsize() -> Collected {
    let (cols, rows) = console_window_size()?;
    display_only(format!("{cols}x{rows}"))
}

pub(super) fn terminaltheme() -> Collected {
    if let Some(settings) = wt_settings()
        && let Some(scheme) = json_string_field(settings, "colorScheme")
    {
        return display_only(scheme);
    }
    theme()
}

pub(super) fn editor() -> Collected {
    let ed = utils::env_trimmed_str(c"VISUAL").or_else(|| utils::env_trimmed_str(c"EDITOR"))?;
    let bin = ed.split_whitespace().next()?;
    let name = Path::new(bin).file_name()?.to_string_lossy().to_string();
    if name.is_empty() {
        None
    } else {
        display_only(name)
    }
}

fn light_theme() -> bool {
    let key = match reg_open(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
    ) {
        Some(k) => k,
        None => return true,
    };
    let v = reg_dword_key(key, "AppsUseLightTheme").unwrap_or(1);
    reg_close(key);
    v != 0
}

pub(super) fn theme() -> Collected {
    display_only(if light_theme() {
        "Light".into()
    } else {
        "Dark".into()
    })
}

pub(super) fn font() -> Collected {
    display_only(
        reg_sz(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\FontSubstitutes",
            "Segoe UI",
        )
        .unwrap_or_else(|| "Segoe UI".into()),
    )
}

pub(super) fn cursor() -> Collected {
    display_only(
        reg_sz(HKEY_CURRENT_USER, r"Control Panel\Cursors", "").unwrap_or_else(|| {
            reg_sz(HKEY_CURRENT_USER, r"Control Panel\Cursors", "Scheme Source")
                .unwrap_or_else(|| "Windows Default".into())
        }),
    )
}

pub(super) fn wallpaper() -> Collected {
    let path = reg_sz(HKEY_CURRENT_USER, r"Control Panel\Desktop", "WallPaper")?;
    if path.is_empty() {
        None
    } else {
        display_only(path)
    }
}
