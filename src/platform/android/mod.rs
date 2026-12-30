//! Android specifics. The kernel is Linux, so many collectors are the
//! Linux ones (`linux_like` cfg). This module covers the places where
//! Android differs in practice: system properties instead of
//! os-release/SMBIOS, Termux packages, the `/data` volume instead of
//! system partitions, and direct sysfs files where SELinux forbids
//! listing the parent directory.
//!
//! Compiled on every OS so the parsers stay unit-testable on Linux;
//! the collectors are only dispatched to on Android.

use crate::utils::{FastMap, FastMapExt as _};

mod cpu;
mod disk;
mod display;
mod gpu;
mod network;
mod power;
mod props;
mod system;
mod visual;

#[allow(unused_imports)]
use cpu::*;
#[allow(unused_imports)]
use disk::*;
#[allow(unused_imports)]
use display::*;
#[allow(unused_imports)]
use gpu::*;
#[allow(unused_imports)]
use network::*;
#[allow(unused_imports)]
use power::*;
#[allow(unused_imports)]
use props::*;
#[allow(unused_imports)]
use system::*;
#[allow(unused_imports)]
use visual::*;

#[allow(unused_imports)]
pub use cpu::{cpu, cpu_layout, cpucache, cputemp, parse_cpu_parts};
#[allow(unused_imports)]
pub use disk::{DiskUsage, disk, disk_usage, disk_with_options};
#[allow(unused_imports)]
pub use display::{brightness, display, resolution};
#[allow(unused_imports)]
pub use gpu::{decode_opengles_version, gpu, gpu_with_options, gpudriver, opengl, vulkan};
#[allow(unused_imports)]
pub use network::{dns, netadapter};
#[allow(unused_imports)]
pub use power::{battery, poweradapter};
#[allow(unused_imports)]
pub use props::{AndroidProps, parse_build_prop_into, parse_getprop_line, props};
#[allow(unused_imports)]
pub use system::{board, count_dpkg_status, host, initsystem, os, packages};
#[allow(unused_imports)]
pub use visual::{locale, terminal};

/// Android dispatch: property/Termux overrides first, honest empties
/// for desktop/peripheral modules, everything else falls through to
/// the Linux backend (Android's kernel is Linux; `linux_like`).
#[cfg(target_os = "android")]
pub fn collect(
    id: &str,
    ctx: &crate::modules::CollectContext<'_>,
) -> Option<(String, FastMap<String, String>)> {
    match id {
        "os" => os(),
        "host" => host(),
        "board" => board(),
        "packages" => packages(),
        "initsystem" => initsystem(),
        "locale" => locale(),
        "terminal" => terminal(),
        "cpu" => cpu(),
        "cpucache" => cpucache(),
        "cputemp" => cputemp(),
        "gpu" => gpu_with_options(ctx.gpu_hide_integrated, ctx.gpu_hide_discrete),
        "gpudriver" => gpudriver(),
        "vulkan" => vulkan(),
        "opengl" => opengl(),
        "disk" => disk_with_options(ctx.disk_folders, ctx.disk_age_vars),
        "brightness" => brightness(),
        "battery" => battery(),
        "poweradapter" => poweradapter(),
        "display" => display(),
        "resolution" => resolution(),
        "netadapter" => netadapter(),
        "dns" => dns(),
        "bios" | "tpm" | "chassis" | "bootmgr" | "wm" | "wmtheme" | "de" | "theme" | "icons"
        | "font" | "cursor" | "wallpaper" | "terminalfont" | "terminaltheme" | "displayserver"
        | "containers" | "media" | "player" | "physicaldisk" | "physicalmemory" | "diskio"
        | "powerprofile" | "npu" | "opencl" | "codec" | "wifi" | "netio" | "keyboard" | "mouse"
        | "touchpad" | "camera" | "gamepad" | "bluetooth" | "bluetoothradio" | "monitor"
        | "audioserver" | "sound" | "top" => None,
        _ => super::linux::collect(id, ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poco_props() -> AndroidProps {
        let mut props = AndroidProps::default();
        parse_build_prop_into(
            "ro.product.model=25078PC3EE\n\
             ro.product.marketname=POCO C85\n\
             ro.product.manufacturer=Xiaomi\n\
             ro.product.brand=POCO\n\
             ro.product.device=dew\n\
             ro.product.name=dew_p_eea\n\
             ro.product.board=dew\n\
             ro.board.platform=mt6768\n\
             ro.hardware=mt6768\n\
             ro.boot.hardware=mt6768\n\
             ro.soc.manufacturer=Mediatek\n\
             ro.soc.model=MT6769\n\
             ro.build.version.release=17\n\
             ro.build.version.sdk=37\n\
             ro.build.id=CP2A.260605.016\n\
             ro.sf.lcd_density=320\n\
             ro.opengles.version=196610\n\
             ro.hardware.egl=meow\n\
             ro.hardware.vulkan=mali\n\
             persist.sys.locale=ru-RU\n\
             net.dns1=1.1.1.1\n\
             net.dns2=1.1.1.1\n",
            &mut props,
        );
        props
    }

    #[test]
    fn parses_android_props_including_marketname_and_soc() {
        let props = poco_props();
        assert_eq!(props.model, "25078PC3EE");
        assert_eq!(props.marketname, "POCO C85");
        assert_eq!(props.manufacturer, "Xiaomi");
        assert_eq!(props.brand, "POCO");
        assert_eq!(props.device, "dew");
        assert_eq!(props.product_name, "dew_p_eea");
        assert_eq!(props.board, "dew");
        assert_eq!(props.platform_name(), "mt6768");
        assert_eq!(props.soc_name().as_deref(), Some("MediaTek MT6769"));
        assert_eq!(props.release, "17");
        assert_eq!(props.sdk, "37");
        assert_eq!(props.density, "320");
        assert_eq!(props.locale, "ru-RU");
        assert_eq!(props.dns[0], "1.1.1.1");
    }

    #[test]
    fn first_non_empty_build_prop_value_wins() {
        let mut props = AndroidProps::default();
        parse_build_prop_into("ro.product.model=First\n", &mut props);
        parse_build_prop_into(
            "ro.product.model=Second\nro.build.version.release= 14 \n",
            &mut props,
        );
        assert_eq!(props.model, "First");
        assert_eq!(props.release, "14");
    }

    #[test]
    fn parses_getprop_lines() {
        assert_eq!(
            parse_getprop_line("[ro.product.marketname]: [POCO C85]"),
            Some(("ro.product.marketname", "POCO C85"))
        );
        assert_eq!(
            parse_getprop_line("[ro.build.version.sdk]: [37]"),
            Some(("ro.build.version.sdk", "37"))
        );
        assert_eq!(parse_getprop_line("ro.product.model=Pixel 8"), None);
        assert_eq!(parse_getprop_line(""), None);
        assert_eq!(parse_getprop_line("[broken"), None);
    }

    #[test]
    fn counts_termux_dpkg_status() {
        let status = "Package: bash\nStatus: install ok installed\n\n\
                      Package: coreutils\nStatus: install ok installed\n\n\
                      Package: removed\nStatus: deinstall ok config-files\n";
        assert_eq!(count_dpkg_status(status), 2);
        assert_eq!(
            count_dpkg_status("Status: hold ok installed\nStatus: purge ok not-installed\n"),
            1
        );
        assert_eq!(count_dpkg_status(""), 0);
    }

    #[test]
    fn cpu_parts_and_layout_match_poco_c85() {
        let cpuinfo = "processor\t: 0\nCPU part\t: 0xd05\n\
                       processor\t: 1\nCPU part\t: 0xd05\n\
                       processor\t: 2\nCPU part\t: 0xd05\n\
                       processor\t: 3\nCPU part\t: 0xd05\n\
                       processor\t: 4\nCPU part\t: 0xd05\n\
                       processor\t: 5\nCPU part\t: 0xd05\n\
                       processor\t: 6\nCPU part\t: 0xd0a\n\
                       processor\t: 7\nCPU part\t: 0xd0a\n";
        let parts = parse_cpu_parts(cpuinfo);
        assert_eq!(parts.len(), 8);
        assert_eq!(
            cpu_layout(&parts).as_deref(),
            Some("6x Cortex-A55 + 2x Cortex-A75")
        );
        assert_eq!(cpu_layout(&[0x9999]), None);
        assert_eq!(parse_cpu_list_count("0-7\n"), Some(8));
        assert_eq!(parse_cpu_list_count("0-1,4,7"), Some(4));
        assert_eq!(parse_cpu_list_count("7-0"), None);
        // Offline middle core: ids keep the hole, so cpu7 is
        // still visited for freq/cache; overlaps count once.
        assert_eq!(parse_cpu_list("0-3,5-7"), Some(vec![0, 1, 2, 3, 5, 6, 7]));
        assert_eq!(parse_cpu_list("2-5,0-3"), Some(vec![0, 1, 2, 3, 4, 5]));
        assert_eq!(parse_cpu_list(""), None);
        assert_eq!(parse_cpu_list("0-"), None);
        assert_eq!(parse_cpu_list("0-99999"), None);
        assert_eq!(format_ghz(2_000_000), "2 GHz");
        assert_eq!(format_ghz(1_700_000), "1.7 GHz");
    }

    #[test]
    fn disk_usage_matches_df_percent_for_poco_storage() {
        // df -k on the device: total 110701536 KiB, available
        // 67790940 KiB, 39%. Blocks here are KiB-sized for the test.
        let usage = disk_usage(110_701_536, 67_790_940, 1024).unwrap();
        assert_eq!(usage.total, 110_701_536 * 1024);
        assert_eq!(usage.used, (110_701_536 - 67_790_940) * 1024);
        assert_eq!(usage.pct, 39);
        assert_eq!(disk_usage(0, 0, 4096), None);
    }

    #[test]
    fn opengles_version_decodes_major_minor() {
        assert_eq!(decode_opengles_version("196610").as_deref(), Some("3.2"));
        assert_eq!(decode_opengles_version("196608").as_deref(), Some("3.0"));
        assert_eq!(decode_opengles_version("0"), None);
        assert_eq!(decode_opengles_version("junk"), None);
    }

    #[test]
    fn gpu_names_stay_at_family_level() {
        let props = poco_props();
        assert_eq!(gpu_driver_name(&props).as_deref(), Some("mali"));
        assert_eq!(gpu_display_name("mali"), "ARM Mali");
        assert_eq!(gpu_short_name("mali"), "Mali");
        assert_eq!(gpu_display_name("adreno"), "Qualcomm Adreno");
    }

    #[test]
    fn direct_path_parsers_are_conservative() {
        assert_eq!(parse_resolution("1080,2400").as_deref(), Some("1080x2400"));
        assert_eq!(
            parse_resolution("1080x2400@120\n1080x2400@60").as_deref(),
            Some("1080x2400@120")
        );
        assert_eq!(parse_resolution("0,0"), None);
        assert_eq!(
            parse_resolution("U:1080x2400p-60").as_deref(),
            Some("1080x2400")
        );
        assert_eq!(
            parse_resolution("1080x2400@120.00").as_deref(),
            Some("1080x2400@120")
        );
        assert_eq!(
            parse_resolution("1080x2400@junk").as_deref(),
            Some("1080x2400")
        );
        assert_eq!(parse_resolution("99999x2400"), None);
        assert_eq!(normalize_thermal_raw(45_000), Some(45));
        assert_eq!(normalize_thermal_raw(45), Some(45));
        assert_eq!(normalize_thermal_raw(0), None);
        assert_eq!(normalize_thermal_raw(999_000), None);
        assert!(is_termux_env(
            Some("/data/data/com.termux/files/usr"),
            Some("/data/data/com.termux/files/home")
        ));
        assert!(!is_termux_env(Some("/usr"), Some("/home/user")));
    }

    #[test]
    fn battery_selector_skips_unsuitable_candidates() {
        assert_eq!(
            battery_candidate("87", Some("1"), Some("System"), Some("Battery")),
            Some(87)
        );
        assert_eq!(battery_candidate("87", None, None, None), Some(87));
        // Each of these used to end the search with an empty row
        // even when a later name was the real battery.
        assert_eq!(battery_candidate("87", Some("0"), None, None), None);
        assert_eq!(
            battery_candidate("87", None, Some("Device"), Some("Battery")),
            None
        );
        assert_eq!(battery_candidate("87", None, None, Some("USB")), None);
        assert_eq!(battery_candidate("255", None, None, None), None);
        assert_eq!(battery_candidate("junk", None, None, None), None);
    }

    #[test]
    fn resolv_conf_parser_dedupes() {
        let mut servers = Vec::new();
        parse_resolv_conf(
            "nameserver 1.1.1.1\nnameserver 1.1.1.1 # dup\nnameserver 8.8.8.8\nnameserver junk\n",
            &mut servers,
        );
        assert_eq!(servers, ["1.1.1.1", "8.8.8.8"]);
        assert!(usable_dns_server("2606:4700:4700::1111"));
        assert!(!usable_dns_server("dns.google"));
        assert!(usable_driver_token("mali"));
        assert!(!usable_driver_token("/vendor/lib64/egl/libGLES_mali.so"));
        assert!(!usable_driver_token(""));
    }
}
