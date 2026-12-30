#![allow(clippy::missing_const_for_thread_local)] // nightly clippy flags the const thread_local initializer on Android; stable requires it

#[cfg(linux_like)]
use super::content;
#[cfg(linux_like)]
use super::detail;
#[cfg(linux_like)]
use super::hardware;
#[cfg(linux_like)]
use super::network;
#[cfg(linux_like)]
use super::peripherals;
#[cfg(linux_like)]
use super::system;
#[cfg(linux_like)]
use super::visual;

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

    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::collect(id, ctx)
    }

    #[cfg(target_os = "windows")]
    {
        crate::platform::windows::collect(id, ctx)
    }

    // Android overrides: properties instead of os-release/SMBIOS,
    // Termux packages, `/data` storage, direct sysfs files where
    // SELinux forbids directory scans, and honest empties for
    // desktop-session/peripheral modules with no readable Android
    // source for an unprivileged app. Everything else falls through
    // to the Linux collectors below.
    #[cfg(target_os = "android")]
    match id {
        "os" => return crate::platform::android::os(),
        "host" => return crate::platform::android::host(),
        "board" => return crate::platform::android::board(),
        "packages" => return crate::platform::android::packages(),
        "initsystem" => return crate::platform::android::initsystem(),
        "locale" => return crate::platform::android::locale(),
        "terminal" => return crate::platform::android::terminal(),
        "cpu" => return crate::platform::android::cpu(),
        "cpucache" => return crate::platform::android::cpucache(),
        "cputemp" => return crate::platform::android::cputemp(),
        "gpu" => {
            return crate::platform::android::gpu_with_options(
                ctx.gpu_hide_integrated,
                ctx.gpu_hide_discrete,
            );
        }
        "gpudriver" => return crate::platform::android::gpudriver(),
        "vulkan" => return crate::platform::android::vulkan(),
        "opengl" => return crate::platform::android::opengl(),
        "disk" => {
            return crate::platform::android::disk_with_options(
                ctx.disk_folders,
                ctx.disk_age_vars,
            );
        }
        "brightness" => return crate::platform::android::brightness(),
        "battery" => return crate::platform::android::battery(),
        "poweradapter" => return crate::platform::android::poweradapter(),
        "display" => return crate::platform::android::display(),
        "resolution" => return crate::platform::android::resolution(),
        "netadapter" => return crate::platform::android::netadapter(),
        "dns" => return crate::platform::android::dns(),
        "bios" | "tpm" | "chassis" | "bootmgr" | "wm" | "wmtheme" | "de" | "theme" | "icons"
        | "font" | "cursor" | "wallpaper" | "terminalfont" | "terminaltheme" | "displayserver"
        | "containers" | "media" | "player" | "physicaldisk" | "physicalmemory" | "diskio"
        | "powerprofile" | "npu" | "opencl" | "codec" | "wifi" | "netio" | "keyboard" | "mouse"
        | "touchpad" | "camera" | "gamepad" | "bluetooth" | "bluetoothradio" | "monitor"
        | "audioserver" | "sound" => {
            return None;
        }
        _ => {}
    }

    #[cfg(linux_like)]
    match id {
        // System
        "os" => system::os::collect(),
        "kernel" => system::kernel::collect(),
        "host" => system::host::collect(),
        "board" => system::board::collect(),
        "bios" => system::bios::collect(),
        "chassis" => system::chassis::collect(),
        "tpm" => system::tpm::collect(),
        "uptime" => system::uptime::collect(),
        "loadavg" => system::loadavg::collect(),
        "processes" => system::processes::collect(),
        "packages" => system::packages::collect(),
        "datetime" => system::datetime::collect(),
        "locale" => system::locale::collect(),
        "users" => system::users::collect(),
        "version" => system::version::collect(),
        "bootmgr" => system::bootmgr::collect(),
        "initsystem" => system::initsystem::collect(),
        "security" => system::security::collect(),

        // Visual
        "shell" => visual::shell::collect(),
        "terminal" => visual::terminal::collect(),
        "terminalfont" => visual::terminalfont::collect(),
        "terminalsize" => visual::terminalsize::collect(),
        "terminaltheme" => visual::terminaltheme::collect(),
        "editor" => visual::editor::collect(),
        "wm" => visual::wm::collect(),
        "wmtheme" => visual::wmtheme::collect(),
        "de" => visual::de::collect(),
        "theme" => visual::theme::collect(),
        "icons" => visual::icons::collect(),
        "font" => visual::font::collect(),
        "cursor" => visual::cursor::collect(),
        "wallpaper" => visual::wallpaper::collect(),

        // Hardware
        "cpu" => hardware::cpu::collect(),
        "cpucache" => hardware::cpucache::collect(),
        "cputemp" => hardware::cputemp::collect(),
        "cpuusage" => hardware::cpuusage::collect(),
        "gpu" => {
            hardware::gpu::collect_with_options(ctx.gpu_hide_integrated, ctx.gpu_hide_discrete)
        }
        "gpudriver" => hardware::gpudriver::collect(),
        "npu" => hardware::npu::collect(),
        "vulkan" => hardware::vulkan::collect(),
        "opengl" => hardware::opengl::collect(),
        "opencl" => hardware::opencl::collect(),
        "memory" => hardware::memory::collect(),
        "swap" => hardware::swap::collect(),
        "disk" => hardware::disk::collect_with_options(hardware::disk::DiskOptions {
            folders: ctx.disk_folders,
            show_removable: ctx.disk_show_removable,
            show_btrfs_subvolumes: ctx.disk_show_btrfs_subvolumes,
            age_vars: ctx.disk_age_vars,
        }),
        "physicaldisk" => hardware::physicaldisk::collect(),
        "physicalmemory" => hardware::physicalmemory::collect(),
        "diskio" => hardware::diskio::collect(),
        "brightness" => hardware::brightness::collect(),
        "battery" => hardware::battery::collect(),
        "poweradapter" => hardware::poweradapter::collect(),
        "powerprofile" => hardware::powerprofile::collect(),
        "display" => hardware::display::collect(),
        "displayserver" => hardware::displayserver::collect(),
        "resolution" => hardware::resolution::collect(),

        // Peripherals
        "keyboard" => peripherals::keyboard::collect(),
        "mouse" => peripherals::mouse::collect(),
        "touchpad" => peripherals::touchpad::collect(),
        "camera" => peripherals::camera::collect(),
        "gamepad" => peripherals::gamepad::collect(),
        "bluetooth" => peripherals::bluetooth::collect(),
        "bluetoothradio" => peripherals::bluetoothradio::collect(),
        "monitor" => peripherals::monitor::collect(),
        "audioserver" => peripherals::audioserver::collect(),
        "sound" => peripherals::sound::collect(),

        // Network
        "netadapter" => network::netadapter::collect(),
        "localip" => network::localip::collect(),
        "dns" => network::dns::collect(),
        "wifi" => network::wifi::collect(),
        "netio" => network::netio::collect(),
        "publicip" => {
            if ctx.is_network_enabled {
                network::publicip::collect_with_deadline(
                    ctx.publicip_host,
                    ctx.publicip_fallback,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }
        "weather" => {
            if ctx.is_network_enabled {
                network::weather::collect_with_deadline(
                    ctx.weather_ip,
                    ctx.weather_host,
                    ctx.weather_location,
                    ctx.weather_format,
                    ctx.weather_imperial,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }

        // System Detail & Content
        "btrfs" => detail::btrfs::collect(),
        "zpool" => detail::zpool::collect(),
        "codec" => detail::codec::collect(),
        "lm" => detail::lm::collect(),
        "containers" => detail::containers::collect(),
        "top" => detail::top::collect_with_budget(ctx.top_workers),
        "command" => detail::command::collect(),
        "custom" => detail::custom::collect(),

        "media" => {
            if ctx.is_media_enabled {
                content::media::collect_media_with_timeout(std::time::Duration::from_millis(
                    ctx.media_timeout_ms,
                ))
            } else {
                None
            }
        }
        "player" => {
            if ctx.is_media_enabled {
                content::media::collect_player_with_timeout(std::time::Duration::from_millis(
                    ctx.media_timeout_ms,
                ))
            } else {
                None
            }
        }
        "quote" => content::quote::collect_with_file(ctx.quotes_file),
        "git" => content::git::collect(),
        "devenv" => content::devenv::collect(),

        _ => None,
    }
}
