//! Containers, top, quote, git, devenv.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use super::process::{exe_stem, process_rows, working_set};
use crate::utils;
use std::path::Path;

pub(super) fn containers() -> Collected {
    let pipe = wide(r"\\.\pipe\docker_engine");
    let attr = unsafe { GetFileAttributesW(pipe.as_ptr()) };
    if attr != u32::MAX {
        return display_only("Docker".into());
    }
    if Path::new(r"C:\Program Files\Docker\Docker\Docker Desktop.exe").is_file() {
        return display_only("Docker Desktop".into());
    }
    None
}

pub(crate) fn top() -> Collected {
    let mut best_pid = 0u32;
    let mut best_rss = 0u64;
    let mut best_name = String::from("process");
    for row in process_rows() {
        if row.pid == 0 {
            continue;
        }
        if let Some(rss) = working_set(row.pid)
            && rss > best_rss
        {
            best_rss = rss;
            best_pid = row.pid;
            best_name = exe_stem(&row.exe).to_string();
        }
    }
    if best_pid == 0 || best_rss == 0 {
        return None;
    }
    let formatted = utils::format_bytes(best_rss);
    let display = format!("{best_name} (PID {best_pid}) — {formatted}");
    with_vars(
        display.clone(),
        &[
            ("name", best_name),
            ("pid", best_pid.to_string()),
            ("rss", formatted),
            ("rss_bytes", best_rss.to_string()),
            ("top", display),
            ("count", process_rows().len().to_string()),
        ],
    )
}

pub(super) fn quote(file: Option<&str>) -> Collected {
    crate::modules::content::quote::collect_with_file(file)
}

pub(super) fn git() -> Collected {
    crate::modules::content::git::collect()
}

pub(super) fn devenv() -> Collected {
    crate::modules::content::devenv::collect()
}
