//! macOS collectors: sysctl, IOKit, CoreFoundation, POSIX. No extra crates.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]
// Shared Darwin backend: macOS-only helpers (SIP, appearance) are
// dead code on iOS/tvOS by design.
#![cfg_attr(any(target_os = "ios", target_os = "tvos"), allow(dead_code))]

use crate::modules::CollectContext;
use crate::utils;
use crate::utils::{FastMap, FastMapExt as _};
use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) type Collected = Option<(String, FastMap<String, String>)>;

mod cpu;
mod detail;
mod disk;
mod display;
mod ffi;
mod hid;
mod media;
mod network;
mod power;
mod system;

use cpu::*;
use detail::*;
use disk::*;
use display::*;
use ffi::*;
use hid::*;
use media::*;
use network::*;
use power::*;
use system::*;

pub(crate) use detail::top;
pub(crate) use system::packages;

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => crate::modules::system::kernel::collect(),
        "host" => host(),
        "board" => board(),
        "bios" => bios(),
        "chassis" => chassis(),
        "tpm" => tpm(),
        "uptime" => crate::modules::system::uptime::collect(),
        "loadavg" => crate::modules::system::loadavg::collect(),
        "processes" => processes(),
        "packages" => packages(),
        "datetime" => crate::modules::system::datetime::collect(),
        "locale" => crate::modules::system::locale::collect(),
        "users" => crate::modules::system::users::collect(),
        "version" => crate::modules::system::version::collect(),
        "bootmgr" => bootmgr(),
        "initsystem" => initsystem(),
        "security" => security(),

        "shell" => crate::modules::visual::shell::collect(),
        "terminal" => crate::modules::visual::terminal::collect(),
        "terminalfont" => terminalfont(),
        "terminalsize" => crate::modules::visual::terminalsize::collect(),
        "terminaltheme" => terminaltheme(),
        "editor" => crate::modules::visual::editor::collect(),
        "wm" => wm(),
        "wmtheme" => theme(),
        "de" => de(),
        "theme" => theme(),
        "icons" => icons(),
        "font" => font(),
        "cursor" => cursor(),
        "wallpaper" => wallpaper(),

        "cpu" => cpu(),
        "cpucache" => cpucache(),
        "cputemp" => cputemp(),
        "cpuusage" => crate::modules::hardware::cpuusage::collect(),
        "gpu" => gpu(ctx.gpu_hide_integrated, ctx.gpu_hide_discrete),
        "gpudriver" => gpudriver(),
        "vulkan" => vulkan(),
        "opengl" => opengl(),
        "opencl" => opencl(),
        "memory" => crate::modules::hardware::memory::collect(),
        "swap" => crate::modules::hardware::swap::collect(),
        "disk" => disk(ctx),
        "physicaldisk" => physicaldisk(),
        "physicalmemory" => physicalmemory(),
        "diskio" => diskio(),
        "brightness" => brightness(),
        "battery" => battery(),
        "poweradapter" => poweradapter(),
        "powerprofile" => powerprofile(),
        "display" => display(),
        "displayserver" => displayserver(),
        "resolution" => resolution(),

        "keyboard" => hid("keyboard", c"IOHIDKeyboard"),
        "mouse" => hid("mouse", c"IOHIDPointing"),
        "touchpad" => touchpad(),
        "camera" => camera(),
        "gamepad" => gamepad(),
        "bluetooth" => bluetooth(),
        "bluetoothradio" => bluetoothradio(),
        "monitor" => monitor(),
        "audioserver" => audioserver(),
        "sound" => sound(),

        "netadapter" => netadapter(),
        "localip" => crate::modules::network::localip::collect(),
        "dns" => crate::modules::network::dns::collect(),
        "wifi" => wifi(),
        "netio" => netio(),
        "publicip" => {
            if ctx.is_network_enabled {
                crate::modules::network::publicip::collect_with_deadline(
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
                crate::modules::network::weather::collect_with_deadline(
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
        "codec" => codec(),
        "containers" => containers(),
        "top" => top(ctx.top_workers),
        "command" => crate::modules::detail::command::collect(),
        "custom" => crate::modules::detail::custom::collect(),
        "media" => {
            if cfg!(any(target_os = "ios", target_os = "tvos")) {
                None
            } else if ctx.is_media_enabled {
                media(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "player" => {
            if cfg!(any(target_os = "ios", target_os = "tvos")) {
                None
            } else if ctx.is_media_enabled {
                player(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "quote" => crate::modules::content::quote::collect_with_file(ctx.quotes_file),
        "git" => crate::modules::content::git::collect(),
        "devenv" => crate::modules::content::devenv::collect(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        chassis_from_model, json_bool, json_number, json_string, macos_codename, marketing_name,
        player_name_from_bundle_id,
    };

    #[test]
    fn media_control_json_fields() {
        let json = r#"{"bundleIdentifier":"com.spotify.client","playing":true,"title":"Blue \"in\" Green","artist":"Miles Davis","duration":327.5,"album":null}"#;
        assert_eq!(
            json_string(json, "title").as_deref(),
            Some("Blue \"in\" Green")
        );
        assert_eq!(json_string(json, "artist").as_deref(), Some("Miles Davis"));
        assert_eq!(json_string(json, "album"), None);
        assert_eq!(json_bool(json, "playing"), Some(true));
        assert_eq!(json_number(json, "duration"), Some(327.5));
        assert_eq!(
            player_name_from_bundle_id("com.spotify.client"),
            "spotify client"
        );
    }

    #[test]
    fn sip_label_from_csr_config() {
        assert_eq!(super::sip_label(0), "SIP");
        // csrutil disable: CSR_DISABLE_FLAGS, with and without the
        // Apple-internal bit (0x10) and unauthenticated-root (0x800).
        assert_eq!(super::sip_label(0x7f), "SIP disabled");
        assert_eq!(super::sip_label(0x67), "SIP disabled");
        assert_eq!(super::sip_label(0x867), "SIP disabled");
        // Partial configs are not "SIP" and not fully disabled.
        assert_eq!(super::sip_label(0x02), "SIP partially disabled");
        assert_eq!(super::sip_label(0x800), "SIP partially disabled");
    }

    #[test]
    fn pid_list_exactly_full_buffer_grows() {
        // 512 pids in a 512-slot buffer may be truncated: grow.
        assert_eq!(super::pid_count_or_grow(512 * 4, 512), None);
        assert_eq!(super::pid_count_or_grow(1024 * 4, 1024), None);
        // A spare slot proves the list is complete.
        assert_eq!(super::pid_count_or_grow(511 * 4, 512), Some(511));
        assert_eq!(super::pid_count_or_grow(4, 512), Some(1));
        assert_eq!(super::pid_count_or_grow(0, 512), Some(0));
        assert_eq!(super::pid_count_or_grow(-1, 512), Some(0));
    }

    #[test]
    fn netio_counts_only_physical_up_interfaces() {
        let up = libc::IFF_UP;
        assert!(super::netio_counted("en0", up));
        assert!(super::netio_counted("en5", up | libc::IFF_RUNNING));
        assert!(!super::netio_counted("en0", 0));
        assert!(!super::netio_counted("lo0", up | libc::IFF_LOOPBACK));
        for virtual_iface in [
            "awdl0", "llw0", "utun3", "bridge0", "gif0", "stf0", "anpi1", "ap1", "p2p0", "vmenet0",
            "vlan0", "bond0",
        ] {
            assert!(
                !super::netio_counted(virtual_iface, up),
                "{virtual_iface} must not be counted"
            );
        }
    }

    #[test]
    fn version_maps_to_codename() {
        assert_eq!(macos_codename("26.6.2"), Some("Tahoe"));
        assert_eq!(macos_codename("15.2"), Some("Sequoia"));
        assert_eq!(macos_codename("10.9"), None);
    }

    #[test]
    fn disk_image_media_names_are_detected() {
        assert!(super::is_disk_image_label("Apple Disk Image Media"));
        assert!(super::is_disk_image_label("Apple disk image Media"));
        assert!(super::is_disk_image_label("Disk Image"));
        assert!(!super::is_disk_image_label("Apple Inc. VirtIO Block Media"));
        assert!(!super::is_disk_image_label("APPLE SSD AP0512Z"));
    }

    #[test]
    fn chassis_and_marketing_from_hw_model() {
        assert_eq!(chassis_from_model("VirtualMac2,1"), Some("Virtual Machine"));
        assert_eq!(chassis_from_model("MacBookPro18,3"), Some("Laptop"));
        assert_eq!(chassis_from_model("Macmini9,1"), Some("Desktop"));
        assert_eq!(chassis_from_model("iMac21,1"), Some("All in One"));
        // Generic Apple silicon identifiers: exact table, not prefix.
        assert_eq!(chassis_from_model("Mac14,2"), Some("Laptop")); // Air M2
        assert_eq!(chassis_from_model("Mac15,12"), Some("Laptop")); // Air M3
        assert_eq!(chassis_from_model("Mac16,1"), Some("Laptop")); // Pro M4
        assert_eq!(chassis_from_model("Mac16,10"), Some("Desktop")); // mini M4
        assert_eq!(chassis_from_model("Mac16,9"), Some("Desktop")); // Studio
        assert_eq!(chassis_from_model("Mac16,2"), Some("All in One")); // iMac
        assert_eq!(chassis_from_model("Mac14,8"), Some("Desktop")); // Pro
        // Unknown generation/variant: no invented Desktop.
        assert_eq!(chassis_from_model("Mac99,1"), None);
        assert_eq!(chassis_from_model("Mac16,99"), None);
        assert_eq!(chassis_from_model(""), None);
        assert_eq!(marketing_name("VirtualMac2,1"), Some("Apple Virtual Mac"));
        assert_eq!(marketing_name("MacBookPro18,3"), Some("MacBook Pro"));
        assert_eq!(marketing_name("Mac14,2"), Some("MacBook Air"));
        assert_eq!(marketing_name("Mac16,11"), Some("Mac mini"));
        assert_eq!(marketing_name("Mac99,1"), None);
        assert_eq!(marketing_name("UnknownBoard1,1"), None);
    }

    #[test]
    fn display_mode_pixels_and_scale() {
        // Retina: framebuffer pixels, logical points, 2x scale.
        assert_eq!(
            super::format_display_mode(3024, 1964, 1512, 982, 120.0),
            "3024x1964 @ 120 Hz (1512x982 @ 2x)"
        );
        // Scaled mode: non-integer backing scale.
        assert_eq!(
            super::format_display_mode(2560, 1440, 2048, 1152, 60.0),
            "2560x1440 @ 60 Hz (2048x1152 @ 1.25x)"
        );
        // Non-Retina: no scale suffix.
        assert_eq!(
            super::format_display_mode(1920, 1080, 1920, 1080, 60.0),
            "1920x1080 @ 60 Hz"
        );
        assert_eq!(
            super::format_display_mode(1920, 1080, 1920, 1080, 0.0),
            "1920x1080"
        );
    }

    #[test]
    fn wifi_ssid_validation() {
        assert!(super::valid_ssid("HomeNet"));
        assert!(!super::valid_ssid(""));
        assert!(!super::valid_ssid("  "));
        assert!(!super::valid_ssid("<redacted>"));
        assert!(!super::valid_ssid("<unknown ssid>"));
    }

    #[test]
    fn battery_pct_and_status() {
        assert_eq!(super::battery_pct(Some(85), Some(100)), Some(85));
        assert_eq!(super::battery_pct(Some(1), Some(3)), Some(33));
        assert_eq!(super::battery_pct(Some(2), Some(3)), Some(67));
        // Calibration overshoot clamps instead of printing 104%.
        assert_eq!(super::battery_pct(Some(104), Some(100)), Some(100));
        assert_eq!(super::battery_pct(Some(0), Some(100)), Some(0));
        assert_eq!(super::battery_pct(Some(85), None), Some(85));
        assert_eq!(super::battery_pct(Some(4200), None), None);
        assert_eq!(super::battery_pct(None, Some(100)), None);
        assert_eq!(super::battery_status(true, false, "AC Power"), "Charging");
        assert_eq!(super::battery_status(false, true, "AC Power"), "Full");
        assert_eq!(super::battery_status(false, false, "AC Power"), "AC");
        assert_eq!(
            super::battery_status(false, false, "Battery Power"),
            "Discharging"
        );
        assert_eq!(super::battery_status(false, false, ""), "Unknown");
    }

    #[test]
    fn powerprofile_label_states() {
        assert_eq!(super::powerprofile_label(Some(1), None), Some("Low Power"));
        assert_eq!(
            super::powerprofile_label(Some(0), Some(1)),
            Some("High Power")
        );
        assert_eq!(super::powerprofile_label(Some(0), None), Some("Automatic"));
        assert_eq!(super::powerprofile_label(None, None), None);
        assert_eq!(super::powerprofile_label(Some(2), None), None);
    }

    #[test]
    fn gpu_hide_filtering() {
        use super::{GpuKind, gpu_hidden, gpu_kind};
        assert_eq!(gpu_kind("Intel Iris Plus Graphics"), GpuKind::Integrated);
        assert_eq!(gpu_kind("Apple M4 Pro GPU"), GpuKind::Integrated);
        assert_eq!(gpu_kind("AMD Radeon Pro 5500M"), GpuKind::Discrete);
        assert_eq!(gpu_kind("NVIDIA GeForce GT 750M"), GpuKind::Discrete);
        assert_eq!(gpu_kind("Mystery Accelerator"), GpuKind::Unknown);
        assert!(gpu_hidden(GpuKind::Integrated, true, false));
        assert!(!gpu_hidden(GpuKind::Discrete, true, false));
        assert!(gpu_hidden(GpuKind::Discrete, false, true));
        assert!(!gpu_hidden(GpuKind::Integrated, false, true));
        assert!(gpu_hidden(GpuKind::Unknown, true, true));
        assert!(!gpu_hidden(GpuKind::Unknown, true, false));
    }

    #[test]
    fn physical_disk_naming() {
        assert_eq!(
            super::physical_disk_name("APPLE SSD AP0512Z", "x Media", "disk0"),
            "APPLE SSD AP0512Z"
        );
        assert_eq!(
            super::physical_disk_name("", "APPLE SSD AP0512Z Media", "disk0"),
            "APPLE SSD AP0512Z"
        );
        assert_eq!(super::physical_disk_name("", "disk0", "disk0"), "disk0");
        assert_eq!(
            super::physical_disk_name("", "Container disk3", "disk3"),
            "disk3"
        );
        assert_eq!(super::physical_disk_name("", "", ""), "Disk");
    }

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
    fn live_collectors_cover_this_mac() {
        let values = crate::utils::FastMap::default();
        let folders: Vec<String> = Vec::new();
        let ctx = test_ctx(&values, &folders);
        let os = super::collect("os", &ctx).expect("os");
        assert!(os.0.contains("macOS"), "os display was {}", os.0);
        assert_eq!(os.1.get("id").map(String::as_str), Some("macos"));
        let init = super::collect("initsystem", &ctx).expect("initsystem");
        assert_eq!(init.0, "launchd");
        for id in [
            "kernel",
            "cpu",
            "memory",
            "uptime",
            "loadavg",
            "host",
            "bootmgr",
            "security",
            "disk",
            "processes",
        ] {
            assert!(
                super::collect(id, &ctx).is_some(),
                "{id} missing on this Mac"
            );
        }
        let disk = super::collect("disk", &ctx).expect("disk");
        assert!(disk.0.contains("/:"), "disk display was {}", disk.0);
        assert!(
            !disk.0.contains("/System/Volumes/"),
            "synthetic APFS volumes leaked into disk: {}",
            disk.0
        );
        assert!(super::collect("btrfs", &ctx).is_none());
        assert!(super::collect("zpool", &ctx).is_none());
        assert!(super::collect("lm", &ctx).is_none());
        let diskio = super::collect("diskio", &ctx).expect("diskio");
        let read_bytes: u64 = diskio.1["read_bytes"].parse().expect("read_bytes");
        assert!(read_bytes > 0, "diskio read_bytes was {read_bytes}");
        for id in ["btrfs", "zpool", "lm"] {
            assert!(
                !crate::modules::available_on_host(id),
                "{id} should be Linux-only"
            );
        }
        for module in crate::modules::ALL_MODULES {
            if module.is_layout {
                continue;
            }
            let _ = super::collect(module.id, &ctx);
        }
    }
}
