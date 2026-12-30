//! Linux backend. The collectors themselves still live in
//! `crate::modules::*` (they are the Linux/POSIX implementations);
//! this folder is the platform entry point that dispatches to them,
//! so a new OS adds a sibling folder instead of cfg branches in the
//! shared dispatcher. Android layers its overrides on top of this
//! backend (see `super::android::collect`).

use crate::modules::{
    CollectContext, content, detail, hardware, network, peripherals, system, visual,
};
use crate::utils::FastMap;

pub type Collected = Option<(String, FastMap<String, String>)>;

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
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
