#![allow(clippy::missing_const_for_thread_local)] // nightly clippy flags the const thread_local initializer on Android; stable requires it

use crate::utils::{FastMap, FastMapExt as _};
use std::cell::Cell;

thread_local! {
    /// Default `true` so unit tests that call `collect()` still see
    /// template variables. `main` clears it for modules whose output
    /// is printed as-is, skipping FastMap fills on the hot path.
    #[allow(clippy::missing_const_for_thread_local)] // nightly clippy flags the const block itself on Android
    static COLLECT_NEEDS_VARS: Cell<bool> = const { Cell::new(true) };
}

pub fn set_collect_needs_vars(needs: bool) {
    COLLECT_NEEDS_VARS.with(|flag| flag.set(needs));
}

pub fn collect_needs_vars() -> bool {
    COLLECT_NEEDS_VARS.with(|flag| flag.get())
}

#[allow(dead_code)] // Linux-only fields stay in the shared context on every OS.
pub struct CollectContext<'a> {
    pub is_network_enabled: bool,
    pub is_media_enabled: bool,
    pub media_timeout_ms: u64,
    pub values_override: &'a crate::utils::FastMap<String, String>,
    pub weather_ip: &'a str,
    pub weather_host: &'a str,
    pub weather_location: &'a str,
    pub weather_format: &'a str,
    pub weather_imperial: bool,
    pub publicip_host: &'a str,
    pub publicip_fallback: &'a str,
    pub quotes_file: Option<&'a str>,
    /// Extra worker threads `top` may spawn beyond the calling thread,
    /// from the process-wide affinity budget after prefetch threads
    /// have been charged against it (see `utils::local_worker_budget`).
    pub top_workers: usize,
    /// Wall-clock deadline for inline network collectors, chosen by
    /// main's stale-while-revalidate plan (short foreground budget,
    /// or the long budget for explicit `--network --no-cache`).
    pub network_deadline: std::time::Instant,
    /// Device selection (`disk_folders` & friends, `gpu_hide_*`).
    pub disk_folders: &'a [String],
    pub disk_show_removable: bool,
    pub disk_show_btrfs_subvolumes: bool,
    /// A `[format] disk` template references `{create_time}` /
    /// `{age_days}`; only then does `disk` pay one `statx` on `/`.
    pub disk_age_vars: bool,
    pub gpu_hide_integrated: bool,
    pub gpu_hide_discrete: bool,
}

pub fn collect_module_data_with_input_devices(
    id: &str,
    ctx: &CollectContext,
    // Kept for signature compatibility with main.rs; the parsed
    // /proc/bus/input/devices snapshot now lives in utils (OnceLock),
    // shared by keyboard/mouse/touchpad without dispatcher state.
    _input_devices: &mut Option<Option<String>>,
) -> Option<(String, FastMap<String, String>)> {
    collect_module_data(id, ctx)
}

pub fn collect_module_data(
    id: &str,
    ctx: &CollectContext,
) -> Option<(String, FastMap<String, String>)> {
    if let Some(val) = ctx.values_override.get(id) {
        let mut vars = FastMap::with_capacity(2);
        vars.insert("val".to_string(), val.clone());
        vars.insert("value".to_string(), val.clone());
        return Some((val.clone(), vars));
    }

    crate::platform::collect(id, ctx)
}
