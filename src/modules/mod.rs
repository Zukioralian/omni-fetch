//! Core registry for all 89 omni-fetch modules.

pub mod collectors;
pub mod command;
pub mod content;
#[cfg(unix)]
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ),
    allow(dead_code)
)]
pub mod detail;
#[cfg(unix)]
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ),
    allow(dead_code)
)]
pub mod hardware;
pub mod key_labels;
#[cfg(unix)]
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ),
    allow(dead_code)
)]
pub mod network;
#[cfg(unix)]
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ),
    allow(dead_code)
)]
pub mod peripherals;
#[cfg(unix)]
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ),
    allow(dead_code)
)]
pub mod system;
#[cfg_attr(
    any(
        darwin_like,
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku",
        windows
    ),
    allow(dead_code)
)]
pub mod visual;
pub use collectors::*;

use crate::utils::FastMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleCategory {
    System,
    Visual,
    Hardware,
    Peripherals,
    Network,
    SystemDetail,
    Content,
    Layout,
}

impl ModuleCategory {
    pub fn name(&self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Visual => "Visual",
            Self::Hardware => "Hardware",
            Self::Peripherals => "Peripherals",
            Self::Network => "Network",
            Self::SystemDetail => "System Detail",
            Self::Content => "Content",
            Self::Layout => "Layout",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // Registry metadata consumed by external tools and future UI surfaces.
pub struct ModuleInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub nerd_icon: &'static str,
    pub category: ModuleCategory,
    pub description: &'static str,
    pub is_network: bool,
    /// Gated behind `--media` (now-playing can block on D-Bus).
    pub is_media: bool,
    pub is_layout: bool,
    pub default_key: &'static str,
}

pub struct ModuleOutput {
    pub id: &'static str,
    pub key: String,
    pub value: String,
    pub raw_data: FastMap<String, String>,
}

pub const ALL_MODULES: &[ModuleInfo] = &[
    // System (18)
    ModuleInfo {
        id: "os",
        name: "Operating System",
        nerd_icon: "",
        category: ModuleCategory::System,
        description: "OS name, version and architecture",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "OS",
    },
    ModuleInfo {
        id: "kernel",
        name: "Kernel",
        nerd_icon: "",
        category: ModuleCategory::System,
        description: "Kernel release and build version",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Kernel",
    },
    ModuleInfo {
        id: "bootmgr",
        name: "Boot Manager",
        nerd_icon: "",
        category: ModuleCategory::System,
        description: "Active bootloader / UEFI boot manager (OMNI_FETCH_EFIVARS=1 for entry name)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Boot Manager",
    },
    ModuleInfo {
        id: "initsystem",
        name: "Init System",
        nerd_icon: "",
        category: ModuleCategory::System,
        description: "PID 1 init system (systemd, runit, OpenRC, etc.)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Init System",
    },
    ModuleInfo {
        id: "security",
        name: "Security",
        nerd_icon: "󰌾",
        category: ModuleCategory::System,
        description: "LSM status (SELinux, AppArmor, Landlock)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Security",
    },
    ModuleInfo {
        id: "host",
        name: "Host",
        nerd_icon: "󰌢",
        category: ModuleCategory::System,
        description: "Product name and model from DMI / sysfs",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Host",
    },
    ModuleInfo {
        id: "board",
        name: "Motherboard",
        nerd_icon: "󰌢",
        category: ModuleCategory::System,
        description: "Motherboard name and vendor",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Board",
    },
    ModuleInfo {
        id: "bios",
        name: "BIOS",
        nerd_icon: "󰒋",
        category: ModuleCategory::System,
        description: "BIOS/UEFI vendor, version and release date",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "BIOS",
    },
    ModuleInfo {
        id: "tpm",
        name: "TPM",
        nerd_icon: "󰄛",
        category: ModuleCategory::System,
        description: "TPM version and chip description",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "TPM",
    },
    ModuleInfo {
        id: "chassis",
        name: "Chassis",
        nerd_icon: "󰍹",
        category: ModuleCategory::System,
        description: "Chassis form factor (Desktop, Laptop, Server, etc.)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Chassis",
    },
    ModuleInfo {
        id: "uptime",
        name: "Uptime",
        nerd_icon: "󱎫",
        category: ModuleCategory::System,
        description: "System uptime in human units",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Uptime",
    },
    ModuleInfo {
        id: "loadavg",
        name: "Load Average",
        nerd_icon: "󰊚",
        category: ModuleCategory::System,
        description: "1, 5, 15 minute system load averages",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Load Avg",
    },
    ModuleInfo {
        id: "processes",
        name: "Processes",
        nerd_icon: "󰒋",
        category: ModuleCategory::System,
        description: "Total count of active processes/threads",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Processes",
    },
    ModuleInfo {
        id: "packages",
        name: "Packages",
        nerd_icon: "󰏖",
        category: ModuleCategory::System,
        description: "Installed packages across pacman, dpkg, rpm, flatpak, etc.",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Packages",
    },
    ModuleInfo {
        id: "datetime",
        name: "Date & Time",
        nerd_icon: "󰸗",
        category: ModuleCategory::System,
        description: "Current local date, time and timezone",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Date & Time",
    },
    ModuleInfo {
        id: "locale",
        name: "Locale",
        nerd_icon: "󰗊",
        category: ModuleCategory::System,
        description: "System default locale (LANG/LC_ALL)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Locale",
    },
    ModuleInfo {
        id: "users",
        name: "Users",
        nerd_icon: "󰋑",
        category: ModuleCategory::System,
        description: "Active logged-in user sessions",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Users",
    },
    ModuleInfo {
        id: "version",
        name: "omni-fetch Version",
        nerd_icon: "󰋜",
        category: ModuleCategory::System,
        description: "Version of omni-fetch itself",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "omni-fetch",
    },
    // Visual / Shell (14)
    ModuleInfo {
        id: "shell",
        name: "Shell",
        nerd_icon: "󰞷",
        category: ModuleCategory::Visual,
        description: "Current shell name and version",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Shell",
    },
    ModuleInfo {
        id: "terminal",
        name: "Terminal",
        nerd_icon: "󰞷",
        category: ModuleCategory::Visual,
        description: "Terminal emulator name and version",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Terminal",
    },
    ModuleInfo {
        id: "terminalfont",
        name: "Terminal Font",
        nerd_icon: "󰛖",
        category: ModuleCategory::Visual,
        description: "Font configured in the terminal emulator",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Term Font",
    },
    ModuleInfo {
        id: "terminalsize",
        name: "Terminal Size",
        nerd_icon: "󰞷",
        category: ModuleCategory::Visual,
        description: "Terminal dimensions in columns and lines",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Term Size",
    },
    ModuleInfo {
        id: "terminaltheme",
        name: "Terminal Theme",
        nerd_icon: "󰔎",
        category: ModuleCategory::Visual,
        description: "Active color scheme in terminal emulator",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Term Theme",
    },
    ModuleInfo {
        id: "editor",
        name: "Editor",
        nerd_icon: "󰷈",
        category: ModuleCategory::Visual,
        description: "Default editor ($VISUAL or $EDITOR)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Editor",
    },
    ModuleInfo {
        id: "wm",
        name: "Window Manager",
        nerd_icon: "󱂬",
        category: ModuleCategory::Visual,
        description: "Active Window Manager or Wayland compositor",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "WM",
    },
    ModuleInfo {
        id: "wmtheme",
        name: "WM Theme",
        nerd_icon: "󰔎",
        category: ModuleCategory::Visual,
        description: "Theme configured in window manager",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "WM Theme",
    },
    ModuleInfo {
        id: "de",
        name: "Desktop Environment",
        nerd_icon: "󰍹",
        category: ModuleCategory::Visual,
        description: "Desktop Environment (GNOME, KDE, XFCE, etc.)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "DE",
    },
    ModuleInfo {
        id: "theme",
        name: "Theme",
        nerd_icon: "󰔎",
        category: ModuleCategory::Visual,
        description: "GTK/Qt desktop theme",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Theme",
    },
    ModuleInfo {
        id: "icons",
        name: "Icons",
        nerd_icon: "󰀻",
        category: ModuleCategory::Visual,
        description: "Desktop icon theme",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Icons",
    },
    ModuleInfo {
        id: "font",
        name: "Font",
        nerd_icon: "󰛖",
        category: ModuleCategory::Visual,
        description: "Desktop interface font",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Font",
    },
    ModuleInfo {
        id: "cursor",
        name: "Cursor",
        nerd_icon: "󰆾",
        category: ModuleCategory::Visual,
        description: "Cursor theme and size",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Cursor",
    },
    ModuleInfo {
        id: "wallpaper",
        name: "Wallpaper",
        nerd_icon: "󰸉",
        category: ModuleCategory::Visual,
        description: "Current desktop wallpaper image path",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Wallpaper",
    },
    // Hardware (22)
    ModuleInfo {
        id: "cpu",
        name: "CPU",
        nerd_icon: "󰻠",
        category: ModuleCategory::Hardware,
        description: "CPU model, core/thread count and frequency",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "CPU",
    },
    ModuleInfo {
        id: "cpucache",
        name: "CPU Cache",
        nerd_icon: "󰻠",
        category: ModuleCategory::Hardware,
        description: "L1, L2, L3 CPU cache sizes",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "CPU Cache",
    },
    ModuleInfo {
        id: "cputemp",
        name: "CPU Temperature",
        nerd_icon: "󰔏",
        category: ModuleCategory::Hardware,
        description: "Current CPU package/core temperature",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "CPU Temp",
    },
    ModuleInfo {
        id: "cpuusage",
        name: "CPU Load",
        nerd_icon: "󰻠",
        category: ModuleCategory::Hardware,
        description: "Estimated CPU load from the 1-minute load average per online CPU",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "CPU Load",
    },
    ModuleInfo {
        id: "powerprofile",
        name: "Power Profile",
        nerd_icon: "󰌪",
        category: ModuleCategory::Hardware,
        description: "Power profile daemon mode (performance/balanced/saver)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Power Profile",
    },
    ModuleInfo {
        id: "poweradapter",
        name: "Power Adapter",
        nerd_icon: "󰚥",
        category: ModuleCategory::Hardware,
        description: "AC adapter state and wattage",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "AC Adapter",
    },
    ModuleInfo {
        id: "gpu",
        name: "GPU",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "GPU model name(s)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "GPU",
    },
    ModuleInfo {
        id: "gpudriver",
        name: "GPU Driver",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "Active graphics kernel driver / proprietary driver",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "GPU Driver",
    },
    ModuleInfo {
        id: "npu",
        name: "NPU",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "Neural processing unit (accel subsystem)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "NPU",
    },
    ModuleInfo {
        id: "vulkan",
        name: "Vulkan",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "Supported Vulkan API version and device",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Vulkan",
    },
    ModuleInfo {
        id: "opengl",
        name: "OpenGL",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "Supported OpenGL version and renderer",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "OpenGL",
    },
    ModuleInfo {
        id: "opencl",
        name: "OpenCL",
        nerd_icon: "󰢮",
        category: ModuleCategory::Hardware,
        description: "Supported OpenCL version and platform",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "OpenCL",
    },
    ModuleInfo {
        id: "memory",
        name: "Memory",
        nerd_icon: "󰍛",
        category: ModuleCategory::Hardware,
        description: "RAM usage, total and percentage",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Memory",
    },
    ModuleInfo {
        id: "swap",
        name: "Swap",
        nerd_icon: "󰍛",
        category: ModuleCategory::Hardware,
        description: "Swap space used, total and percentage",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Swap",
    },
    ModuleInfo {
        id: "disk",
        name: "Disk",
        nerd_icon: "󰋊",
        category: ModuleCategory::Hardware,
        description: "Mounted filesystem usage, mount point and total",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Disk",
    },
    ModuleInfo {
        id: "physicaldisk",
        name: "Physical Disk",
        nerd_icon: "󰋊",
        category: ModuleCategory::Hardware,
        description: "Block device models and sizes (NVMe, SSD, HDD)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Drive",
    },
    ModuleInfo {
        id: "physicalmemory",
        name: "Physical Memory",
        nerd_icon: "󰍛",
        category: ModuleCategory::Hardware,
        description: "DMI RAM slots, speed, type and capacity",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "RAM Type",
    },
    ModuleInfo {
        id: "diskio",
        name: "Disk I/O",
        nerd_icon: "󰋊",
        category: ModuleCategory::Hardware,
        description: "Bytes read and written to disks",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Disk I/O",
    },
    ModuleInfo {
        id: "brightness",
        name: "Brightness",
        nerd_icon: "󰃠",
        category: ModuleCategory::Hardware,
        description: "Screen backlight brightness level",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Brightness",
    },
    ModuleInfo {
        id: "battery",
        name: "Battery",
        nerd_icon: "󰂂",
        category: ModuleCategory::Hardware,
        description: "Battery percentage, health and charging status",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Battery",
    },
    ModuleInfo {
        id: "display",
        name: "Display",
        nerd_icon: "󰍹",
        category: ModuleCategory::Hardware,
        description: "Connected display connector and resolution/refresh rate",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Display",
    },
    ModuleInfo {
        id: "displayserver",
        name: "Display Server",
        nerd_icon: "󰍹",
        category: ModuleCategory::Hardware,
        description: "Wayland or X11 session",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Display Server",
    },
    ModuleInfo {
        id: "resolution",
        name: "Resolution",
        nerd_icon: "󰍹",
        category: ModuleCategory::Hardware,
        description: "Screen resolution (width x height @ refresh)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Resolution",
    },
    // Peripherals (10)
    ModuleInfo {
        id: "keyboard",
        name: "Keyboard",
        nerd_icon: "󰌌",
        category: ModuleCategory::Peripherals,
        description: "Connected keyboard models",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Keyboard",
    },
    ModuleInfo {
        id: "mouse",
        name: "Mouse",
        nerd_icon: "󰍽",
        category: ModuleCategory::Peripherals,
        description: "Connected pointing devices / mice",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Mouse",
    },
    ModuleInfo {
        id: "touchpad",
        name: "Touchpad",
        nerd_icon: "󰟒",
        category: ModuleCategory::Peripherals,
        description: "Touchpad hardware device",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Touchpad",
    },
    ModuleInfo {
        id: "camera",
        name: "Camera",
        nerd_icon: "󰄀",
        category: ModuleCategory::Peripherals,
        description: "Connected V4L2 webcams",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Camera",
    },
    ModuleInfo {
        id: "gamepad",
        name: "Gamepad",
        nerd_icon: "󰊴",
        category: ModuleCategory::Peripherals,
        description: "Connected joysticks / game controllers",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Gamepad",
    },
    ModuleInfo {
        id: "bluetooth",
        name: "Bluetooth",
        nerd_icon: "󰂯",
        category: ModuleCategory::Peripherals,
        description: "Bluetooth status and paired devices",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Bluetooth",
    },
    ModuleInfo {
        id: "bluetoothradio",
        name: "Bluetooth Radio",
        nerd_icon: "󰂯",
        category: ModuleCategory::Peripherals,
        description: "Bluetooth controller hardware/chip",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "BT Controller",
    },
    ModuleInfo {
        id: "monitor",
        name: "Monitor",
        nerd_icon: "󰍹",
        category: ModuleCategory::Peripherals,
        description: "Monitor model name and EDID information",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Monitor",
    },
    ModuleInfo {
        id: "audioserver",
        name: "Audio Server",
        nerd_icon: "󰓃",
        category: ModuleCategory::Peripherals,
        description: "PipeWire, PulseAudio or ALSA",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Audio",
    },
    ModuleInfo {
        id: "sound",
        name: "Sound Card",
        nerd_icon: "󰓃",
        category: ModuleCategory::Peripherals,
        description: "Audio hardware / DAC / sound card",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Sound Card",
    },
    // Network (7)
    ModuleInfo {
        id: "netadapter",
        name: "Network Adapter",
        nerd_icon: "󰈀",
        category: ModuleCategory::Network,
        description: "Ethernet and wireless network interface controllers",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Net Adapter",
    },
    ModuleInfo {
        id: "localip",
        name: "Local IP",
        nerd_icon: "󰈀",
        category: ModuleCategory::Network,
        description: "IPv4 and IPv6 addresses on local interfaces",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Local IP",
    },
    ModuleInfo {
        id: "dns",
        name: "DNS Servers",
        nerd_icon: "󰲝",
        category: ModuleCategory::Network,
        description: "Configured nameservers from resolv.conf",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "DNS",
    },
    ModuleInfo {
        id: "wifi",
        name: "Wi-Fi",
        nerd_icon: "󰖩",
        category: ModuleCategory::Network,
        description: "Connected Wi-Fi SSID, signal quality, and rate",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Wi-Fi",
    },
    ModuleInfo {
        id: "netio",
        name: "Network I/O",
        nerd_icon: "󰛳",
        category: ModuleCategory::Network,
        description: "Total received and transmitted network bytes",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Net I/O",
    },
    ModuleInfo {
        id: "publicip",
        name: "Public IP",
        nerd_icon: "󰖟",
        category: ModuleCategory::Network,
        description: "External IPv4 address (requires --network)",
        is_network: true,
        is_media: false,
        is_layout: false,
        default_key: "Public IP",
    },
    ModuleInfo {
        id: "weather",
        name: "Weather",
        nerd_icon: "󰖐",
        category: ModuleCategory::Network,
        description: "Current local weather condition and temperature",
        is_network: true,
        is_media: false,
        is_layout: false,
        default_key: "Weather",
    },
    // System Detail (8)
    ModuleInfo {
        id: "btrfs",
        name: "Btrfs",
        nerd_icon: "󰋊",
        category: ModuleCategory::SystemDetail,
        description: "Btrfs filesystem volume details",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Btrfs",
    },
    ModuleInfo {
        id: "zpool",
        name: "Zpool",
        nerd_icon: "󰋊",
        category: ModuleCategory::SystemDetail,
        description: "ZFS pool status and health",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Zpool",
    },
    ModuleInfo {
        id: "codec",
        name: "Codecs",
        nerd_icon: "󰿎",
        category: ModuleCategory::SystemDetail,
        description: "Hardware video acceleration codecs (VA-API/NVDEC)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Codecs",
    },
    ModuleInfo {
        id: "lm",
        name: "Hardware Sensors",
        nerd_icon: "󰔏",
        category: ModuleCategory::SystemDetail,
        description: "Hwmon fan speeds and voltages",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Sensors",
    },
    ModuleInfo {
        id: "containers",
        name: "Containers",
        nerd_icon: "󰡨",
        category: ModuleCategory::SystemDetail,
        description: "Active Docker/Podman container counts",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Containers",
    },
    ModuleInfo {
        id: "command",
        name: "Command",
        nerd_icon: "",
        category: ModuleCategory::SystemDetail,
        description: "User-defined command output",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Command",
    },
    ModuleInfo {
        id: "custom",
        name: "Custom",
        nerd_icon: "󰌢",
        category: ModuleCategory::SystemDetail,
        description: "Custom configured text output",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Custom",
    },
    ModuleInfo {
        id: "top",
        name: "Top Process by RSS",
        nerd_icon: "󰒋",
        category: ModuleCategory::SystemDetail,
        description: "Process with the largest resident memory (RSS)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Top",
    },
    // Content (5)
    ModuleInfo {
        id: "quote",
        name: "Quote",
        nerd_icon: "󰝤",
        category: ModuleCategory::Content,
        description: "Inspirational quote or user quote",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Quote",
    },
    ModuleInfo {
        id: "git",
        name: "Git Status",
        nerd_icon: "󰊢",
        category: ModuleCategory::Content,
        description: "Current git branch and commit stats",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Git",
    },
    ModuleInfo {
        id: "devenv",
        name: "Development Tools",
        nerd_icon: "󰅩",
        category: ModuleCategory::Content,
        description: "Detected compiler and runtime versions (rust, go, python)",
        is_network: false,
        is_media: false,
        is_layout: false,
        default_key: "Dev Env",
    },
    ModuleInfo {
        id: "media",
        name: "Media",
        nerd_icon: "󰝚",
        category: ModuleCategory::Content,
        description: "Now playing track via MPRIS (requires --media)",
        is_network: false,
        is_media: true,
        is_layout: false,
        default_key: "Media",
    },
    ModuleInfo {
        id: "player",
        name: "Player",
        nerd_icon: "󰐊",
        category: ModuleCategory::Content,
        description: "Active MPRIS media player (requires --media)",
        is_network: false,
        is_media: true,
        is_layout: false,
        default_key: "Player",
    },
    // Layout / Style (4)
    ModuleInfo {
        id: "title",
        name: "Title",
        nerd_icon: "󰋑",
        category: ModuleCategory::Layout,
        description: "user@hostname title block",
        is_network: false,
        is_media: false,
        is_layout: true,
        default_key: "",
    },
    ModuleInfo {
        id: "separator",
        name: "Separator",
        nerd_icon: "─",
        category: ModuleCategory::Layout,
        description: "Horizontal rule / line separator",
        is_network: false,
        is_media: false,
        is_layout: true,
        default_key: "",
    },
    ModuleInfo {
        id: "break",
        name: "Break",
        nerd_icon: " ",
        category: ModuleCategory::Layout,
        description: "Blank spacing line",
        is_network: false,
        is_media: false,
        is_layout: true,
        default_key: "",
    },
    ModuleInfo {
        id: "colors",
        name: "Colors",
        nerd_icon: "󰏘",
        category: ModuleCategory::Layout,
        description: "Color palette test blocks",
        is_network: false,
        is_media: false,
        is_layout: true,
        default_key: "Colors",
    },
];

/// Collectors that only have a Linux data source: `/sys/fs/btrfs`,
/// `/proc/spl/kstat/zfs`, `/sys/class/hwmon`. Non-Linux hosts drop
/// them from the run list instead of emitting an empty row.
pub fn linux_only(id: &str) -> bool {
    matches!(id, "btrfs" | "zpool" | "lm")
}

/// Collectors with a Unix source (Linux and Darwin) and no honest
/// Windows equivalent. Windows drops them from the run list instead
/// of emitting an empty row. Do not put Darwin-working modules
/// (`initsystem`, `security`, `codec`, …) here.
pub fn unix_only(id: &str) -> bool {
    matches!(id, "loadavg")
}

/// Whether this host will collect `id`. Linux-only and Unix-only
/// modules stay in the registry (and in `--list-modules`) but are
/// not available here.
#[inline]
pub fn available_on_host(id: &str) -> bool {
    (!linux_only(id) || cfg!(target_os = "linux")) && (!unix_only(id) || cfg!(unix))
}

/// Modules with no honest Android source for an unprivileged app,
/// whose only source is a direct sysfs file that SELinux may deny,
/// or whose value depends on what the Termux environment happens to
/// provide (`$EDITOR`, DNS properties, a git checkout, dev tools).
/// They stay in the registry and still collect when a source is
/// readable; the list only keeps preset runs (`--all`) from warning
/// about every known absence. An explicit `-m` selection and
/// `--show-errors` still report them.
#[cfg(any(target_os = "android", test))]
pub fn android_unavailable(id: &str) -> bool {
    matches!(
        id,
        "bootmgr"
            | "bios"
            | "tpm"
            | "chassis"
            | "terminalfont"
            | "terminaltheme"
            | "wm"
            | "wmtheme"
            | "de"
            | "theme"
            | "icons"
            | "font"
            | "cursor"
            | "wallpaper"
            | "cpucache"
            | "cputemp"
            | "powerprofile"
            | "poweradapter"
            | "npu"
            | "opencl"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "display"
            | "displayserver"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "media"
            | "player"
            | "editor"
            | "dns"
            | "git"
            | "devenv"
            | "top"
    )
}

/// Modules with no honest iOS/iPadOS/tvOS source: no public or
/// jailbreak-readable data behind them (Wi-Fi SSID, Bluetooth,
/// camera, HID, SMC temperatures, CoreGraphics displays, media
/// now-playing, desktop theming). They stay in the registry; the
/// list only keeps preset runs (`--all`) from warning about every
/// known absence, like `android_unavailable`. An explicit `-m`
/// selection and `--show-errors` still report them. The split
/// follows the one fastfetch uses for its iOS port (MIT): sysctl,
/// IOKit battery/GPU, disks, network and processes work, the rest
/// is honestly absent.
#[cfg(any(target_os = "ios", target_os = "tvos", test))]
pub fn ios_unavailable(id: &str) -> bool {
    matches!(
        id,
        "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "theme"
            | "icons"
            | "font"
            | "cursor"
            | "wallpaper"
            | "cputemp"
            | "brightness"
            | "display"
            | "displayserver"
            | "resolution"
            | "monitor"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "audioserver"
            | "sound"
            | "wifi"
            | "codec"
            | "containers"
            | "media"
            | "player"
            | "security"
            | "btrfs"
            | "zpool"
            | "lm"
            | "opencl"
            | "vulkan"
    )
}

/// Modules with no readable FreeBSD source in this backend:
/// hardware detail behind kvm/ACPI/devfs nodes that are not
/// present on typical installs, desktop and peripheral data
/// with no base-system interface, and Linux-specific sources.
/// They stay in the registry; the list only keeps preset runs
/// (`--all`) from warning about every known absence, like
/// `android_unavailable`. An explicit `-m` selection and
/// `--show-errors` still report them.
#[cfg(any(target_os = "freebsd", test))]
pub fn freebsd_unavailable(id: &str) -> bool {
    matches!(
        id,
        "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

/// Modules with no readable NetBSD source in this backend:
/// battery and CPU temperature live behind the envsys proplib
/// interface on `/dev/sysmon`, not a sysctl node; the chassis
/// type is only in the raw SMBIOS table, since
/// `machdep.dmi.chassis-type` repeats the chassis vendor;
/// desktop, peripheral and Linux-specific rows have no
/// base-system interface. `board`, `bios`, `host`, `packages`
/// and `swap` are implemented but stay in the list like on
/// FreeBSD, so preset runs stay quiet when firmware or pkgsrc
/// data is absent. An explicit `-m` selection and
/// `--show-errors` still report them.
#[cfg(any(target_os = "netbsd", test))]
pub fn netbsd_unavailable(id: &str) -> bool {
    matches!(
        id,
        "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

/// Modules with no readable OpenBSD source in this backend:
/// battery and CPU temperature live behind the hw.sensors
/// interface, not a plain sysctl value; board, BIOS and
/// chassis data have no sysctl nodes at all; desktop,
/// peripheral and Linux-specific rows have no base-system
/// interface. `host`, `packages` and `swap` are implemented
/// but stay in the list like on FreeBSD, so preset runs stay
/// quiet when firmware or package data is absent. An explicit `-m` selection and
/// `--show-errors` still report them.
#[cfg(any(target_os = "openbsd", test))]
pub fn openbsd_unavailable(id: &str) -> bool {
    matches!(
        id,
        "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

/// Modules with no readable DragonFly source in this backend:
/// hardware detail behind kvm and device nodes that are not
/// present on typical installs, desktop and peripheral data
/// with no base-system interface, and Linux-specific sources.
/// `host`, `bios`, `chassis`, `packages`, `swap`, `battery`
/// and `cputemp` are implemented but stay in the list like on
/// FreeBSD, so preset runs stay quiet when firmware, package
/// or ACPI data is absent. An explicit `-m` selection and
/// `--show-errors` still report them.
#[cfg(any(target_os = "dragonfly", test))]
pub fn dragonfly_unavailable(id: &str) -> bool {
    matches!(
        id,
        "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

/// Modules with no readable illumos source in this backend:
/// board, BIOS and chassis data live behind the SMBIOS device
/// interface, battery and CPU temperature behind kstat and
/// device nodes, desktop and peripheral data have no
/// base-system interface, and Linux-specific sources do not
/// exist. `host`, `packages` and `swap` are implemented but
/// stay in the list like on FreeBSD, so preset runs stay quiet
/// when platform or package data is absent. An explicit `-m`
/// selection and `--show-errors` still report them.
#[cfg(any(target_os = "illumos", test))]
pub fn illumos_unavailable(id: &str) -> bool {
    matches!(
        id,
        "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

/// Modules with no readable Haiku source in this backend:
/// board, BIOS and chassis data live behind the SMBIOS device
/// interface, battery and CPU temperature behind device
/// nodes, peripheral data has no base-system interface in
/// this backend, loadavg lives in libbsd, and Linux-specific
/// sources do not exist. `host`, `packages` and `swap` are
/// implemented or may be absent and
/// stay in the list like on FreeBSD, so preset runs stay quiet
/// when platform or package data is absent. An explicit `-m`
/// selection and `--show-errors` still report them.
#[cfg(any(target_os = "haiku", test))]
pub fn Haiku_unavailable(id: &str) -> bool {
    matches!(
        id,
        "loadavg"
            | "board"
            | "bios"
            | "chassis"
            | "tpm"
            | "bootmgr"
            | "host"
            | "packages"
            | "terminalfont"
            | "terminaltheme"
            | "wmtheme"
            | "cpucache"
            | "cputemp"
            | "gpu"
            | "gpudriver"
            | "npu"
            | "vulkan"
            | "opengl"
            | "opencl"
            | "swap"
            | "physicaldisk"
            | "physicalmemory"
            | "diskio"
            | "brightness"
            | "battery"
            | "poweradapter"
            | "powerprofile"
            | "display"
            | "resolution"
            | "keyboard"
            | "mouse"
            | "touchpad"
            | "camera"
            | "gamepad"
            | "bluetooth"
            | "bluetoothradio"
            | "monitor"
            | "audioserver"
            | "sound"
            | "netadapter"
            | "wifi"
            | "netio"
            | "btrfs"
            | "zpool"
            | "codec"
            | "lm"
            | "containers"
            | "top"
            | "media"
            | "player"
    )
}

pub fn find_module(id: &str) -> Option<&'static ModuleInfo> {
    // Fast path: IDs reaching here are normally already lowercase
    // (normalised in CLI/config parsing), so a match on the string
    // itself resolves without scanning all 89 entries. The index arms
    // must stay in ALL_MODULES order; the registry test checks every
    // ID round-trips. Mixed-case input keeps the old
    // case-insensitive scan.
    if id.bytes().any(|b| b.is_ascii_uppercase()) {
        return ALL_MODULES.iter().find(|m| m.id.eq_ignore_ascii_case(id));
    }
    let index = match id {
        "os" => 0,
        "kernel" => 1,
        "bootmgr" => 2,
        "initsystem" => 3,
        "security" => 4,
        "host" => 5,
        "board" => 6,
        "bios" => 7,
        "tpm" => 8,
        "chassis" => 9,
        "uptime" => 10,
        "loadavg" => 11,
        "processes" => 12,
        "packages" => 13,
        "datetime" => 14,
        "locale" => 15,
        "users" => 16,
        "version" => 17,
        "shell" => 18,
        "terminal" => 19,
        "terminalfont" => 20,
        "terminalsize" => 21,
        "terminaltheme" => 22,
        "editor" => 23,
        "wm" => 24,
        "wmtheme" => 25,
        "de" => 26,
        "theme" => 27,
        "icons" => 28,
        "font" => 29,
        "cursor" => 30,
        "wallpaper" => 31,
        "cpu" => 32,
        "cpucache" => 33,
        "cputemp" => 34,
        "cpuusage" => 35,
        "powerprofile" => 36,
        "poweradapter" => 37,
        "gpu" => 38,
        "gpudriver" => 39,
        "npu" => 40,
        "vulkan" => 41,
        "opengl" => 42,
        "opencl" => 43,
        "memory" => 44,
        "swap" => 45,
        "disk" => 46,
        "physicaldisk" => 47,
        "physicalmemory" => 48,
        "diskio" => 49,
        "brightness" => 50,
        "battery" => 51,
        "display" => 52,
        "displayserver" => 53,
        "resolution" => 54,
        "keyboard" => 55,
        "mouse" => 56,
        "touchpad" => 57,
        "camera" => 58,
        "gamepad" => 59,
        "bluetooth" => 60,
        "bluetoothradio" => 61,
        "monitor" => 62,
        "audioserver" => 63,
        "sound" => 64,
        "netadapter" => 65,
        "localip" => 66,
        "dns" => 67,
        "wifi" => 68,
        "netio" => 69,
        "publicip" => 70,
        "weather" => 71,
        "btrfs" => 72,
        "zpool" => 73,
        "codec" => 74,
        "lm" => 75,
        "containers" => 76,
        "command" => 77,
        "custom" => 78,
        "top" => 79,
        "quote" => 80,
        "git" => 81,
        "devenv" => 82,
        "media" => 83,
        "player" => 84,
        "title" => 85,
        "separator" => 86,
        "break" => 87,
        "colors" => 88,
        _ => return None,
    };
    Some(&ALL_MODULES[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_counts_match_documentation() {
        assert_eq!(ALL_MODULES.len(), 89);
        let count = |category: ModuleCategory| {
            ALL_MODULES
                .iter()
                .filter(|m| m.category == category)
                .count()
        };
        assert_eq!(count(ModuleCategory::System), 18);
        assert_eq!(count(ModuleCategory::Visual), 14);
        assert_eq!(count(ModuleCategory::Hardware), 23);
        assert_eq!(count(ModuleCategory::Peripherals), 10);
        assert_eq!(count(ModuleCategory::Network), 7);
        assert_eq!(count(ModuleCategory::SystemDetail), 8);
        assert_eq!(count(ModuleCategory::Content), 5);
        assert_eq!(count(ModuleCategory::Layout), 4);
        // No duplicate IDs, and the README headline count stays in sync.
        let mut ids: Vec<&str> = ALL_MODULES.iter().map(|m| m.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ALL_MODULES.len());
        for module in ALL_MODULES {
            assert_eq!(find_module(module.id).map(|m| m.id), Some(module.id));
            assert_eq!(
                find_module(&module.id.to_ascii_uppercase()).map(|m| m.id),
                Some(module.id)
            );
        }
        assert!(find_module("no-such-module").is_none());
        for id in ["btrfs", "zpool", "lm"] {
            assert!(linux_only(id), "{id}");
        }
        assert!(!linux_only("os"));
        assert!(!linux_only("disk"));
        assert!(!linux_only("codec"));
        assert!(unix_only("loadavg"));
        assert!(!unix_only("os"));
        assert!(!unix_only("initsystem"));
        assert!(!unix_only("codec"));
        for id in ["gpu", "wifi", "media", "top", "packages"] {
            assert!(freebsd_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!freebsd_unavailable(id), "{id}");
        }
        for id in [
            "gpu", "wifi", "media", "top", "packages", "chassis", "battery",
        ] {
            assert!(netbsd_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!netbsd_unavailable(id), "{id}");
        }
        for id in [
            "gpu", "wifi", "media", "top", "packages", "chassis", "battery",
        ] {
            assert!(openbsd_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!openbsd_unavailable(id), "{id}");
        }
        for id in [
            "gpu", "wifi", "media", "top", "packages", "chassis", "battery",
        ] {
            assert!(dragonfly_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!dragonfly_unavailable(id), "{id}");
        }
        for id in [
            "gpu", "wifi", "media", "top", "packages", "chassis", "battery",
        ] {
            assert!(illumos_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!illumos_unavailable(id), "{id}");
        }
        for id in [
            "gpu", "wifi", "media", "top", "packages", "chassis", "battery", "loadavg",
        ] {
            assert!(haiku_unavailable(id), "{id}");
        }
        for id in ["os", "cpu", "memory", "disk", "kernel", "uptime"] {
            assert!(!haiku_unavailable(id), "{id}");
        }
        assert_eq!(available_on_host("btrfs"), cfg!(target_os = "linux"));
        assert_eq!(available_on_host("loadavg"), cfg!(unix));
        assert!(available_on_host("os"));
        for id in [
            "battery",
            "display",
            "physicalmemory",
            "wm",
            "wifi",
            "media",
            "editor",
            "dns",
            "git",
            "devenv",
            "top",
        ] {
            assert!(android_unavailable(id), "{id}");
        }
        for id in [
            "os",
            "host",
            "cpu",
            "gpu",
            "disk",
            "packages",
            "terminal",
            "locale",
            "netadapter",
            "command",
            "custom",
        ] {
            assert!(!android_unavailable(id), "{id}");
        }
        for id in [
            "wifi",
            "bluetooth",
            "camera",
            "display",
            "resolution",
            "brightness",
            "cputemp",
            "media",
            "player",
            "security",
            "theme",
            "wallpaper",
        ] {
            assert!(ios_unavailable(id), "{id}");
        }
        for id in [
            "os",
            "host",
            "cpu",
            "gpu",
            "disk",
            "packages",
            "battery",
            "netadapter",
            "processes",
            "command",
        ] {
            assert!(!ios_unavailable(id), "{id}");
        }
        let readme_en = include_str!("../../README.md");
        assert!(
            readme_en.contains("89 entries"),
            "English README module count drifted from registry"
        );
        assert!(
            !readme_en.contains("87 entries"),
            "English README still promises 87 modules"
        );
        let readme_ru = include_str!("../../README.ru.md");
        assert!(
            readme_ru.contains("89 модулей"),
            "Russian README module count drifted from registry"
        );
        assert!(
            !readme_ru.contains("87 модулей"),
            "Russian README still promises 87 modules"
        );
    }
}
