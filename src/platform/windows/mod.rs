//! Windows collectors: kernel32/ntdll/advapi32 plus lazy LoadLibrary
//! for DXGI/SetupAPI/iphlpapi/ws2_32, and — only when their modules
//! are selected — combase (SMTC media), dxva2 (DDC/CI brightness),
//! and advapi32 PerfLib/WMI-block entry points (cputemp/brightness).
//! No extra crates. The default table stays on RtlGetVersion,
//! registry, GetTickCount64, GlobalMemoryStatusEx, Toolhelp32,
//! SMBIOS, and drive letters — no COM, WMI, DXGI, SetupAPI, or
//! PerfLib unless those modules are selected.

mod cpu;
mod detail;
mod disk;
mod display;
mod ffi;
mod gpu;
mod hid;
mod media;
mod memory;
mod network;
mod power;
mod process;
mod smbios;
mod system;
mod visual;

use crate::modules::CollectContext;
use ffi::Collected;

#[allow(unused_imports)] // binary crate (`main.rs`) prefetches these.
pub(crate) use detail::top;
pub(crate) use network::{publicip, weather};
#[allow(unused_imports)]
pub(crate) use system::packages;
pub(crate) use visual::console_window_size;

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => system::os(),
        "kernel" => system::kernel(),
        "host" => system::host(),
        "board" => system::board(),
        "bios" => system::bios(),
        "chassis" => system::chassis(),
        "tpm" => system::tpm(),
        "uptime" => system::uptime(),
        // No honest Windows analogue: fastfetch is nosupport here
        // too. The PDH "Processor Queue Length" counter is an
        // instantaneous ready-queue length, not the 1/5/15-minute
        // exponentially damped runnable+uninterruptible average
        // loadavg means on Unix, and synthesizing the three windows
        // would need a resident sampler this one-shot fetch is not.
        // The registry already marks loadavg unix-only.
        "loadavg" => None,
        "processes" => system::processes(),
        "packages" => system::packages(),
        "datetime" => system::datetime(),
        "locale" => system::locale(),
        "users" => system::users(),
        "version" => system::version(),
        "bootmgr" => system::bootmgr(),
        "initsystem" => ffi::display_only("Service Control Manager".into()),
        "security" => system::security(),

        "shell" => visual::shell(),
        "terminal" => visual::terminal(),
        "terminalfont" => visual::terminalfont(),
        "terminalsize" => visual::terminalsize(),
        "terminaltheme" => visual::terminaltheme(),
        "editor" => visual::editor(),
        "wm" => ffi::display_only("DWM".into()),
        "wmtheme" => visual::theme(),
        "de" => ffi::display_only("Windows".into()),
        "theme" => visual::theme(),
        "icons" => ffi::display_only("Segoe Fluent Icons".into()),
        "font" => visual::font(),
        "cursor" => visual::cursor(),
        "wallpaper" => visual::wallpaper(),

        "cpu" => cpu::cpu(),
        "cpucache" => cpu::cpucache(),
        "cputemp" => cpu::cputemp(),
        "cpuusage" => cpu::cpuusage(),
        "gpu" => gpu::gpu(ctx.gpu_hide_integrated, ctx.gpu_hide_discrete),
        "gpudriver" => gpu::gpudriver(),
        "vulkan" => gpu::vulkan(),
        "opengl" => gpu::opengl(),
        "opencl" => gpu::opencl(),
        "memory" => memory::memory(),
        "swap" => memory::swap(),
        "disk" => disk::disk(ctx),
        "physicaldisk" => disk::physicaldisk(),
        "physicalmemory" => memory::physicalmemory(),
        "diskio" => disk::diskio(),
        "brightness" => display::brightness(),
        "battery" => power::battery(),
        "poweradapter" => power::poweradapter(),
        "powerprofile" => power::powerprofile(),
        "display" => display::display(),
        "displayserver" => ffi::display_only("WDDM".into()),
        "resolution" => display::resolution(),

        "keyboard" => hid::hid_class("{4d36e96b-e325-11ce-bfc1-08002be10318}"),
        "mouse" => hid::hid_class("{4d36e96f-e325-11ce-bfc1-08002be10318}"),
        "touchpad" => hid::hid_class("{745a17a0-74d3-11d0-b6fe-00a0c90f57da}"),
        "camera" => hid::hid_class("{ca3e7ab9-b4c3-4ae6-8251-579ef933890f}"),
        "gamepad" => hid::hid_class("{745a17a0-74d3-11d0-b6fe-00a0c90f57da}"),
        "bluetooth" => hid::bluetooth(),
        "bluetoothradio" => hid::bluetoothradio(),
        "monitor" => display::monitor(),
        "audioserver" => ffi::display_only("Windows Audio".into()),
        "sound" => hid::hid_class("{4d36e96c-e325-11ce-bfc1-08002be10318}"),

        "netadapter" => network::netadapter(),
        "localip" => network::localip(),
        "dns" => network::dns(),
        "wifi" => network::wifi(),
        "netio" => network::netio(),
        "publicip" => {
            if ctx.is_network_enabled {
                network::publicip(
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
                network::weather(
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

        "btrfs" | "zpool" | "lm" => None,
        "codec" => ffi::display_only("DXVA2".into()),
        "containers" => detail::containers(),
        "top" => detail::top(),
        "command" => None,
        "custom" => None,
        // SMTC via combase, only when media is enabled (mirrors the
        // Linux MPRIS dispatcher and its timeout budget).
        "media" => {
            if ctx.is_media_enabled {
                media::media(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "player" => {
            if ctx.is_media_enabled {
                media::player(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "quote" => detail::quote(ctx.quotes_file),
        "git" => detail::git(),
        "devenv" => detail::devenv(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    fn test_ctx<'a>(
        values: &'a crate::utils::FastMap<String, String>,
        folders: &'a [String],
    ) -> crate::modules::CollectContext<'a> {
        crate::modules::CollectContext {
            is_network_enabled: false,
            is_media_enabled: false,
            media_timeout_ms: 250,
            values_override: values,
            weather_ip: "",
            weather_host: "",
            weather_location: "",
            weather_format: "",
            weather_imperial: false,
            publicip_host: "",
            publicip_fallback: "",
            quotes_file: None,
            top_workers: 0,
            network_deadline: std::time::Instant::now(),
            disk_folders: folders,
            disk_show_removable: false,
            disk_show_btrfs_subvolumes: false,
            disk_age_vars: false,
            gpu_hide_integrated: false,
            gpu_hide_discrete: false,
        }
    }

    #[test]
    fn live_collectors_cover_this_windows() {
        let values = crate::utils::FastMap::default();
        let folders: Vec<String> = Vec::new();
        let ctx = test_ctx(&values, &folders);
        let os = super::collect("os", &ctx).expect("os");
        assert!(os.0.contains("Windows"), "os display was {}", os.0);
        assert!(
            os.0.ends_with("[x86_64]")
                || os.0.ends_with("[aarch64]")
                || os.0.ends_with("[x86]")
                || os.0.ends_with("[ARM]")
                || os.0.ends_with("[ia64]"),
            "os arch missing: {}",
            os.0
        );
        assert!(
            !os.0.ends_with("[x86]") || cfg!(target_pointer_width = "32"),
            "64-bit host reported as x86: {}",
            os.0
        );
        assert_eq!(os.1.get("id").map(String::as_str), Some("windows"));
        let init = super::collect("initsystem", &ctx).expect("initsystem");
        assert_eq!(init.0, "Service Control Manager");
        for id in [
            "kernel",
            "cpu",
            "memory",
            "uptime",
            "host",
            "bootmgr",
            "disk",
            "processes",
        ] {
            assert!(
                super::collect(id, &ctx).is_some(),
                "{id} missing on this Windows host"
            );
        }
        let disk = super::collect("disk", &ctx).expect("disk");
        assert!(
            !disk.0.to_ascii_lowercase().contains("cdrom"),
            "optical drive leaked into disk: {}",
            disk.0
        );
        assert!(super::collect("btrfs", &ctx).is_none());
        assert!(super::collect("zpool", &ctx).is_none());
        assert!(super::collect("lm", &ctx).is_none());
        // loadavg has no Windows analogue (see collect()); cputemp,
        // diskio, and brightness are hardware-dependent (no thermal
        // zone / virtual-only disks / no DDC panel on many hosts),
        // so only their absence of panics is exercised by the
        // all-modules sweep below.
        assert!(super::collect("loadavg", &ctx).is_none());
        // Media is gated: with is_media_enabled=false neither module
        // may touch SMTC/combase.
        assert!(super::collect("media", &ctx).is_none());
        assert!(super::collect("player", &ctx).is_none());
        for id in ["btrfs", "zpool", "lm"] {
            assert!(
                !crate::modules::available_on_host(id),
                "{id} should be Linux-only"
            );
        }
        assert!(
            !crate::modules::available_on_host("loadavg"),
            "loadavg should be Unix-only on Windows"
        );
        for module in crate::modules::ALL_MODULES {
            if module.is_layout {
                continue;
            }
            let _ = super::collect(module.id, &ctx);
        }
        if let Some(netio) = super::collect("netio", &ctx) {
            assert!(netio.0.starts_with("RX: "), "netio display was {}", netio.0);
        }
    }

    #[test]
    fn windows_product_from_build() {
        use super::ffi::{NtVersion, windows_product_name};
        assert_eq!(
            windows_product_name(&NtVersion {
                major: 10,
                minor: 0,
                build: 26100,
            }),
            "Windows 11"
        );
        assert_eq!(
            windows_product_name(&NtVersion {
                major: 10,
                minor: 0,
                build: 19045,
            }),
            "Windows 10"
        );
    }
}
