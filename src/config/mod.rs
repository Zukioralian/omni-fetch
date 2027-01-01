//! Fast parser for the omni-fetch config format: a TOML subset with bare
//! words, unquoted identifiers and format templates. See CONFIG.md for the
//! supported syntax.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::ui::themes::{find_theme, valid_color_spec};

mod check;
#[allow(unused_imports)]
pub use check::{CheckOutcome, check_config};
use check::{Checker, known_module};

/// Language of the default module key labels (`[style] key_language`).
///
/// The default is `en`: the historical output, byte for byte, whatever
/// the locale says. `ru` always uses the Russian labels. `auto` is the
/// explicit opt-in to locale detection (`LC_ALL`, then `LC_MESSAGES`,
/// then `LANG`); only then is the environment consulted, so the
/// default run pays nothing for the feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyLanguage {
    #[default]
    En,
    Ru,
    Auto,
}

impl KeyLanguage {
    pub fn parse(text: &str) -> Option<Self> {
        if text.eq_ignore_ascii_case("en") {
            Some(Self::En)
        } else if text.eq_ignore_ascii_case("ru") {
            Some(Self::Ru)
        } else if text.eq_ignore_ascii_case("auto") {
            Some(Self::Auto)
        } else {
            None
        }
    }

    /// Whether labels should be Russian for this setting. The
    /// environment is read only for `auto` (plain `getenv`, no
    /// syscall).
    pub fn is_ru(self) -> bool {
        match self {
            Self::En => false,
            Self::Ru => true,
            Self::Auto => locale_is_ru(
                crate::utils::env_string(c"LC_ALL").as_deref(),
                crate::utils::env_string(c"LC_MESSAGES").as_deref(),
                crate::utils::env_string(c"LANG").as_deref(),
            ),
        }
    }
}

/// POSIX locale precedence: the first non-empty of `LC_ALL`,
/// `LC_MESSAGES`, `LANG` decides. Only a `ru` language subtag
/// (`ru_RU.UTF-8`, `ru-UA`, `ru`) selects Russian; `C`/`POSIX` and
/// everything else stay English.
fn locale_is_ru(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> bool {
    let Some(locale) = [lc_all, lc_messages, lang]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
    else {
        return false;
    };
    let language = locale
        .split(['_', '-', '.', '@'])
        .next()
        .unwrap_or_default();
    language.eq_ignore_ascii_case("ru")
}

/// JSON Schema for the config file, for editor completion and
/// validation (Taplo / VS Code TOML / Zed). Generated from the
/// module, theme and preset registries by
/// `tools/gen_config_schema.py`; `--print-config-schema` prints it.
/// `build.rs` embeds it deflated (34 KiB -> ~6 KiB); it is inflated
/// only when that flag is given, never on the default path.
pub fn config_schema() -> &'static str {
    static SCHEMA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(|| {
        let raw = crate::inflate::zlib_inflate(
            include_bytes!(concat!(env!("OUT_DIR"), "/schema.z")),
            1 << 20,
        )
        .expect("embedded config schema inflates");
        String::from_utf8(raw).expect("embedded config schema is UTF-8")
    })
}

#[derive(Debug, Clone)]
pub struct Config {
    pub logo: String,
    pub fast: bool,
    pub cache: bool,
    pub color: bool,
    pub theme: Option<String>,
    pub preset: Option<String>,
    /// Free-text description, meaningful in a user preset file
    /// (`--list-presets` shows it); ignored in the main config.
    pub description: Option<String>,
    /// Bitmask of scalar settings explicitly present in the parsed
    /// file (`explicit::*`). A user preset overlays only these onto
    /// the main config, so an omitted key inherits instead of
    /// resetting to the built-in default.
    pub explicit: u64,
    pub modules: Vec<String>,
    pub modules_explicit: bool,
    pub bar_width: usize,
    pub bar_fill: String,
    pub bar_empty: String,
    /// `[bar] yellow_at` / `red_at`: `bar_color` thresholds in
    /// percent (green below yellow, yellow up to and including red).
    pub bar_yellow_at: usize,
    pub bar_red_at: usize,
    /// `[bar] mono`: `bar_color` renders without its color scheme.
    pub bar_mono: bool,
    /// `--privacy` / top-level `privacy`: mask identity, IPs,
    /// serials and home paths for screenshots (see CONFIG.md).
    pub privacy: bool,
    /// `[style] separator` between key and value (default `": "`).
    pub separator: String,
    /// `[style] key_width`: pad keys to this visible width
    /// (0 = no padding, the historical output).
    pub key_width: usize,
    /// `[style] key_padding_left`: spaces before each key
    /// (0 = none, the historical output).
    pub key_padding_left: usize,
    /// `[style] separator_color`: color of the key/value separator,
    /// same spec as `key_color`; `None` = uncolored (historical).
    pub separator_color: Option<String>,
    pub key_color: Option<String>,
    pub title_color: Option<String>,
    /// Per-part title colours (`[style] title_user_color` etc.).
    /// A set part wins over `title_color`, which wins over the theme.
    pub title_user_color: Option<String>,
    pub title_at_color: Option<String>,
    pub title_host_color: Option<String>,
    /// `--show-errors` / `show_errors`: explain empty modules on stderr.
    pub show_errors: bool,
    /// `disk_folders`: explicit mountpoints for `disk`; empty = auto.
    pub disk_folders: Vec<String>,
    pub disk_show_removable: bool,
    pub disk_show_btrfs_subvolumes: bool,
    pub gpu_hide_integrated: bool,
    pub gpu_hide_discrete: bool,
    /// `title_fqdn`: show the fully qualified host name in `title`.
    pub title_fqdn: bool,
    pub bold_key: bool,
    pub key_language: KeyLanguage,
    /// Spaces before the ASCII logo (`logo_padding_left`).
    pub logo_padding_left: usize,
    /// Gap between the side ASCII logo and the text column
    /// (`logo_padding_right`); the historical gap is 3.
    pub logo_padding_right: usize,
    /// Blank lines before the ASCII logo (`logo_padding_top`); beside
    /// the table the logo starts that many rows down.
    pub logo_padding_top: usize,
    /// Blank lines after the ASCII logo (`logo_padding_bottom`).
    /// `None` keeps the historical layout: one blank line under a top
    /// logo, none beside the table. An explicit value is exact in
    /// both layouts.
    pub logo_padding_bottom: Option<usize>,
    /// `[style] disable_linewrap`: on a terminal, clip long lines at
    /// the right edge (DECAWM off) instead of letting the terminal
    /// wrap them. No effect in pipes, JSON or export.
    pub disable_linewrap: bool,
    pub keys: crate::utils::FastMap<String, String>,
    pub format: crate::utils::FastMap<String, String>,
    pub values: crate::utils::FastMap<String, String>,
    pub border: bool,
    pub border_title_align: String,
    /// Image logo path (`image`); `None` means the ASCII logo. Only
    /// read when set, so the default run pays nothing for the feature.
    pub image: Option<String>,
    /// Custom ASCII logo file (`logo_file` / `--logo-file`); `None`
    /// means the embedded distro art. Only read when set.
    pub logo_file: Option<String>,
    pub image_cols: Option<usize>,
    pub image_rows: Option<usize>,
    pub image_protocol: crate::ui::image::ProtocolChoice,
    pub weather_ip: String,
    pub weather_host: String,
    /// wttr.in location (`weather_location`); empty means "locate by
    /// source IP", which is wrong behind a VPN — the reason the key
    /// exists.
    pub weather_location: String,
    /// wttr.in `format` value (`weather_format`), raw as documented
    /// by wttr.in (`1`, `3`, `%l: %c %t`, ...); percent-encoded for
    /// transport by the weather collector.
    pub weather_format: String,
    /// `weather_unit = imperial`: adds `&u` to the wttr.in request
    /// (Fahrenheit/mph), like fastfetch. Metric (the default) adds
    /// nothing, keeping the historical request byte-for-byte.
    pub weather_imperial: bool,
    pub publicip_host: String,
    pub publicip_fallback: String,
    /// Long network deadline (ms): background refresh and explicit
    /// `--network --no-cache`. Never blocks a normal cached run.
    pub network_timeout_ms: u64,
    /// Short foreground deadline (ms) for a cold network module with
    /// no cached value yet; on timeout the value is fetched in the
    /// background for the next run instead of holding the shell.
    pub network_foreground_timeout_ms: u64,
    /// `[command] timeout_ms`: hard deadline for the `[format]
    /// command` shell command; on expiry the child is killed.
    pub command_timeout_ms: u64,
    /// `[media] timeout_ms`: hard deadline for one MPRIS/playerctl
    /// now-playing lookup (only with `--media`).
    pub media_timeout_ms: u64,
    /// `[units] binary_prefix = si`: decimal (1000-based) size units
    /// with `KB`/`MB`/`GB`/`TB` labels instead of the default IEC
    /// binary units. See `crate::utils::SizeUnits`.
    pub units_si: bool,
    /// `[units] ndigits`: decimal digits for sizes printed with a
    /// fraction. `None` keeps each place's built-in precision.
    pub units_ndigits: Option<u8>,
    /// `[units] space_before_unit` (default true, as historically).
    pub units_space_before_unit: bool,
    /// Validation errors found while parsing (invalid preset/theme/boolean
    /// and friends). The values themselves fall back to defaults; `main`
    /// prints a single warning when this is non-empty.
    pub diagnostics: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            logo: "auto".to_string(),
            fast: false,
            cache: true,
            color: true,
            theme: None,
            preset: None,
            description: None,
            explicit: 0,
            modules: vec![
                "title".into(),
                "separator".into(),
                "os".into(),
                "host".into(),
                "kernel".into(),
                "uptime".into(),
                "packages".into(),
                "shell".into(),
                "terminal".into(),
                "cpu".into(),
                "gpu".into(),
                "memory".into(),
                "disk".into(),
                "colors".into(),
            ],
            modules_explicit: false,
            bar_width: 16,
            bar_fill: "■".to_string(),
            bar_empty: " ".to_string(),
            bar_yellow_at: 60,
            bar_red_at: 85,
            bar_mono: false,
            privacy: false,
            separator: ": ".to_string(),
            key_width: 0,
            key_padding_left: 0,
            separator_color: None,
            key_color: None,
            title_color: None,
            title_user_color: None,
            title_at_color: None,
            title_host_color: None,
            show_errors: false,
            disk_folders: Vec::new(),
            disk_show_removable: true,
            disk_show_btrfs_subvolumes: false,
            gpu_hide_integrated: false,
            gpu_hide_discrete: false,
            title_fqdn: false,
            bold_key: true,
            key_language: KeyLanguage::En,
            logo_padding_left: 0,
            logo_padding_right: 3,
            logo_padding_top: 0,
            logo_padding_bottom: None,
            disable_linewrap: false,
            keys: Default::default(),
            format: Default::default(),
            values: Default::default(),
            border: false,
            border_title_align: "left".to_string(),
            image: None,
            logo_file: None,
            image_cols: None,
            image_rows: None,
            image_protocol: Default::default(),
            weather_ip: "5.9.243.187".to_string(),
            weather_host: "wttr.in".to_string(),
            weather_location: String::new(),
            weather_format: "1".to_string(),
            weather_imperial: false,
            publicip_host: "myip.opendns.com".to_string(),
            publicip_fallback: "icanhazip.com".to_string(),
            network_timeout_ms: 1500,
            network_foreground_timeout_ms: 150,
            command_timeout_ms: 1000,
            media_timeout_ms: 250,
            units_si: false,
            units_ndigits: None,
            units_space_before_unit: true,
            diagnostics: Vec::new(),
        }
    }
}

impl Config {
    pub fn find_config_path(custom: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = custom
            && p.exists()
        {
            return Some(p.to_path_buf());
        }

        if let Ok(env_path) = std::env::var("OMNI_FETCH_CONFIG") {
            let p = PathBuf::from(env_path);
            if p.exists() {
                return Some(p);
            }
        }

        // XDG spec: relative base directories are ignored, or the
        // current directory could supply the config.
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && Path::new(&xdg).is_absolute()
        {
            let p = PathBuf::from(xdg).join("omni-fetch/config.toml");
            if p.exists() {
                return Some(p);
            }
        }

        if let Ok(home) = std::env::var("HOME") {
            let p = PathBuf::from(home).join(".config/omni-fetch/config.toml");
            if p.exists() {
                return Some(p);
            }
        }

        #[cfg(windows)]
        if let Ok(appdata) = std::env::var("APPDATA") {
            let p = PathBuf::from(appdata).join("omni-fetch\\config.toml");
            if p.exists() {
                return Some(p);
            }
        }

        None
    }

    /// Load the config. An explicit `--config` path that cannot be read is
    /// an error (the user named that file; silently using another one would
    /// be a surprise). Discovery through `OMNI_FETCH_CONFIG`/XDG/HOME stays
    /// soft: missing files are skipped, an existing but unreadable file
    /// yields defaults plus a diagnostic.
    pub fn load(custom: Option<&Path>) -> Result<(Self, Option<PathBuf>), String> {
        if let Some(path) = custom {
            // Non-blocking capped read: a FIFO config cannot hang
            // the run, and an oversized one is an error, not OOM.
            return match crate::utils::read_to_string(path) {
                Some(content) => Ok((Self::parse_named(&content, path), Some(path.to_path_buf()))),
                None => Err(format!(
                    "omni-fetch: could not read config {}",
                    path.display()
                )),
            };
        }

        let mut candidates: Vec<PathBuf> = Vec::with_capacity(3);
        if let Some(env_path) = crate::utils::env_bytes(c"OMNI_FETCH_CONFIG")
            && let Ok(env_path) = std::str::from_utf8(env_path)
        {
            candidates.push(PathBuf::from(env_path));
        }
        if let Some(xdg) = crate::utils::xdg_dir_bytes(c"XDG_CONFIG_HOME")
            && let Ok(xdg) = std::str::from_utf8(xdg)
        {
            candidates.push(PathBuf::from(xdg).join("omni-fetch/config.toml"));
        }
        if let Some(home) = crate::utils::env_bytes(c"HOME")
            && let Ok(home) = std::str::from_utf8(home)
        {
            candidates.push(PathBuf::from(home).join(".config/omni-fetch/config.toml"));
        }
        #[cfg(windows)]
        if let Some(appdata) = crate::utils::env_bytes(c"APPDATA")
            && let Ok(appdata) = std::str::from_utf8(appdata)
        {
            candidates.push(PathBuf::from(appdata).join("omni-fetch\\config.toml"));
        }
        // XDG_CONFIG_HOME and HOME often resolve to the same file; do not
        // pay a failed open for each duplicate candidate.
        let mut unique: Vec<PathBuf> = Vec::with_capacity(candidates.len());
        for path in candidates {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        for path in unique {
            match crate::utils::read_to_string(&path) {
                Some(content) => return Ok((Self::parse_named(&content, &path), Some(path))),
                None => {
                    if path.exists() {
                        let mut cfg = Self::default();
                        cfg.diagnostics
                            .push(format!("could not read config {}", path.display()));
                        return Ok((cfg, None));
                    }
                }
            }
        }
        Ok((Self::default(), None))
    }

    #[allow(dead_code)] // Test/helper entry point; load() uses parse_named.
    pub fn parse(content: &str) -> Self {
        Self::parse_named(content, Path::new(""))
    }

    /// Like [`Config::parse`], but diagnostics carry `path:line`
    /// locations (user preset files).
    pub fn parse_named(content: &str, path: &Path) -> Self {
        let mut cfg = Self::default();
        // Validate while parsing so invalid values can be reported once by
        // the caller instead of silently falling back. Warnings (style
        // hints for --check-config) are not surfaced at runtime.
        let mut checker = Checker::new(path.to_path_buf());
        checker.full = false;
        parse_content(content, Some(&mut cfg), Some(&mut checker));
        cfg.diagnostics = checker.errors;
        cfg
    }

    /// Overlay a user preset file onto this config: scalar settings
    /// the preset explicitly sets win, `[keys]`/`[format]`/`[values]`
    /// merge per module, everything else is inherited. `preset`
    /// itself is not copied: it was the resolution key, and copying
    /// it would re-trigger selection. Diagnostics are the caller's
    /// problem and are not merged either.
    pub fn overlay_preset(&mut self, preset: Config) {
        let e = preset.explicit;
        if e & explicit::LOGO != 0 {
            self.logo = preset.logo;
        }
        if e & explicit::FAST != 0 {
            self.fast = preset.fast;
        }
        if e & explicit::CACHE != 0 {
            self.cache = preset.cache;
        }
        if e & explicit::COLOR != 0 {
            self.color = preset.color;
        }
        if e & explicit::THEME != 0 {
            self.theme = preset.theme;
        }
        if e & explicit::DESCRIPTION != 0 {
            self.description = preset.description;
        }
        if e & explicit::MODULES != 0 {
            self.modules = preset.modules;
            self.modules_explicit = true;
        }
        if e & explicit::BAR_WIDTH != 0 {
            self.bar_width = preset.bar_width;
        }
        if e & explicit::BAR_FILL != 0 {
            self.bar_fill = preset.bar_fill;
        }
        if e & explicit::BAR_EMPTY != 0 {
            self.bar_empty = preset.bar_empty;
        }
        if e & explicit::BAR_YELLOW != 0 {
            self.bar_yellow_at = preset.bar_yellow_at;
        }
        if e & explicit::BAR_RED != 0 {
            self.bar_red_at = preset.bar_red_at;
        }
        if e & explicit::BAR_MONO != 0 {
            self.bar_mono = preset.bar_mono;
        }
        if e & explicit::PRIVACY != 0 {
            self.privacy = preset.privacy;
        }
        if e & explicit::SEPARATOR != 0 {
            self.separator = preset.separator;
        }
        if e & explicit::KEY_WIDTH != 0 {
            self.key_width = preset.key_width;
        }
        if e & explicit::KEY_PADDING_LEFT != 0 {
            self.key_padding_left = preset.key_padding_left;
        }
        if e & explicit::SEPARATOR_COLOR != 0 {
            self.separator_color = preset.separator_color;
        }
        if e & explicit::KEY_COLOR != 0 {
            self.key_color = preset.key_color;
        }
        if e & explicit::TITLE_COLOR != 0 {
            self.title_color = preset.title_color;
        }
        if e & explicit::TITLE_USER_COLOR != 0 {
            self.title_user_color = preset.title_user_color;
        }
        if e & explicit::TITLE_AT_COLOR != 0 {
            self.title_at_color = preset.title_at_color;
        }
        if e & explicit::TITLE_HOST_COLOR != 0 {
            self.title_host_color = preset.title_host_color;
        }
        if e & explicit::SHOW_ERRORS != 0 {
            self.show_errors = preset.show_errors;
        }
        if e & explicit::DISK_FOLDERS != 0 {
            self.disk_folders = preset.disk_folders;
        }
        if e & explicit::DISK_SHOW_REMOVABLE != 0 {
            self.disk_show_removable = preset.disk_show_removable;
        }
        if e & explicit::DISK_SHOW_BTRFS_SUBVOLUMES != 0 {
            self.disk_show_btrfs_subvolumes = preset.disk_show_btrfs_subvolumes;
        }
        if e & explicit::GPU_HIDE_INTEGRATED != 0 {
            self.gpu_hide_integrated = preset.gpu_hide_integrated;
        }
        if e & explicit::GPU_HIDE_DISCRETE != 0 {
            self.gpu_hide_discrete = preset.gpu_hide_discrete;
        }
        if e & explicit::TITLE_FQDN != 0 {
            self.title_fqdn = preset.title_fqdn;
        }
        if e & explicit::BOLD_KEY != 0 {
            self.bold_key = preset.bold_key;
        }
        if e & explicit::KEY_LANGUAGE != 0 {
            self.key_language = preset.key_language;
        }
        if e & explicit::LOGO_PADDING_LEFT != 0 {
            self.logo_padding_left = preset.logo_padding_left;
        }
        if e & explicit::LOGO_PADDING_RIGHT != 0 {
            self.logo_padding_right = preset.logo_padding_right;
        }
        if e & explicit::LOGO_PADDING_TOP != 0 {
            self.logo_padding_top = preset.logo_padding_top;
        }
        if e & explicit::LOGO_PADDING_BOTTOM != 0 {
            self.logo_padding_bottom = preset.logo_padding_bottom;
        }
        if e & explicit::DISABLE_LINEWRAP != 0 {
            self.disable_linewrap = preset.disable_linewrap;
        }
        if e & explicit::BORDER != 0 {
            self.border = preset.border;
        }
        if e & explicit::BORDER_ALIGN != 0 {
            self.border_title_align = preset.border_title_align;
        }
        if e & explicit::WEATHER_IP != 0 {
            self.weather_ip = preset.weather_ip;
        }
        if e & explicit::WEATHER_HOST != 0 {
            self.weather_host = preset.weather_host;
        }
        if e & explicit::WEATHER_LOCATION != 0 {
            self.weather_location = preset.weather_location;
        }
        if e & explicit::WEATHER_FORMAT != 0 {
            self.weather_format = preset.weather_format;
        }
        if e & explicit::WEATHER_UNIT != 0 {
            self.weather_imperial = preset.weather_imperial;
        }
        if e & explicit::PUBLICIP_HOST != 0 {
            self.publicip_host = preset.publicip_host;
        }
        if e & explicit::PUBLICIP_FALLBACK != 0 {
            self.publicip_fallback = preset.publicip_fallback;
        }
        if e & explicit::NETWORK_TIMEOUT != 0 {
            self.network_timeout_ms = preset.network_timeout_ms;
        }
        if e & explicit::NETWORK_FG_TIMEOUT != 0 {
            self.network_foreground_timeout_ms = preset.network_foreground_timeout_ms;
        }
        if e & explicit::COMMAND_TIMEOUT != 0 {
            self.command_timeout_ms = preset.command_timeout_ms;
        }
        if e & explicit::MEDIA_TIMEOUT != 0 {
            self.media_timeout_ms = preset.media_timeout_ms;
        }
        // A preset touching one threshold can combine with the main
        // config's other threshold into an invalid pair even though
        // each file validated alone; fall back to the defaults
        // rather than render a nonsense color scheme.
        if e & (explicit::BAR_YELLOW | explicit::BAR_RED) != 0
            && self.bar_yellow_at >= self.bar_red_at
        {
            self.bar_yellow_at = 60;
            self.bar_red_at = 85;
        }
        if e & explicit::UNITS_SI != 0 {
            self.units_si = preset.units_si;
        }
        if e & explicit::UNITS_NDIGITS != 0 {
            self.units_ndigits = preset.units_ndigits;
        }
        if e & explicit::UNITS_SPACE != 0 {
            self.units_space_before_unit = preset.units_space_before_unit;
        }
        if e & explicit::LOGO_FILE != 0 {
            self.logo_file = preset.logo_file;
        }
        if e & explicit::IMAGE != 0 {
            self.image = preset.image;
        }
        if e & explicit::IMAGE_COLS != 0 {
            self.image_cols = preset.image_cols;
        }
        if e & explicit::IMAGE_ROWS != 0 {
            self.image_rows = preset.image_rows;
        }
        if e & explicit::IMAGE_PROTOCOL != 0 {
            self.image_protocol = preset.image_protocol;
        }
        self.keys.extend(preset.keys);
        self.format.extend(preset.format);
        self.values.extend(preset.values);
        self.explicit |= e;
    }
}

/// Bits for [`Config::explicit`].
pub mod explicit {
    pub const LOGO: u64 = 1u64 << 0;
    pub const FAST: u64 = 1u64 << 1;
    pub const CACHE: u64 = 1u64 << 2;
    pub const COLOR: u64 = 1u64 << 3;
    pub const THEME: u64 = 1u64 << 4;
    pub const PRESET: u64 = 1u64 << 5;
    pub const DESCRIPTION: u64 = 1u64 << 6;
    pub const MODULES: u64 = 1u64 << 7;
    pub const BAR_WIDTH: u64 = 1u64 << 8;
    pub const BAR_FILL: u64 = 1u64 << 9;
    pub const BAR_EMPTY: u64 = 1u64 << 10;
    pub const KEY_COLOR: u64 = 1u64 << 11;
    pub const TITLE_COLOR: u64 = 1u64 << 12;
    pub const BOLD_KEY: u64 = 1u64 << 13;
    pub const BORDER: u64 = 1u64 << 14;
    pub const BORDER_ALIGN: u64 = 1u64 << 15;
    pub const WEATHER_IP: u64 = 1u64 << 16;
    pub const WEATHER_HOST: u64 = 1u64 << 17;
    pub const PUBLICIP_HOST: u64 = 1u64 << 18;
    pub const PUBLICIP_FALLBACK: u64 = 1u64 << 19;
    pub const NETWORK_TIMEOUT: u64 = 1u64 << 20;
    pub const NETWORK_FG_TIMEOUT: u64 = 1u64 << 21;
    pub const BAR_YELLOW: u64 = 1u64 << 22;
    pub const BAR_RED: u64 = 1u64 << 23;
    pub const BAR_MONO: u64 = 1u64 << 24;
    pub const PRIVACY: u64 = 1u64 << 25;
    pub const SEPARATOR: u64 = 1u64 << 26;
    pub const KEY_WIDTH: u64 = 1u64 << 27;
    pub const KEY_PADDING_LEFT: u64 = 1u64 << 28;
    pub const SEPARATOR_COLOR: u64 = 1u64 << 29;
    pub const WEATHER_LOCATION: u64 = 1u64 << 30;
    pub const WEATHER_FORMAT: u64 = 1u64 << 31;
    pub const WEATHER_UNIT: u64 = 1u64 << 32;
    pub const UNITS_SI: u64 = 1u64 << 33;
    pub const UNITS_NDIGITS: u64 = 1u64 << 34;
    pub const UNITS_SPACE: u64 = 1u64 << 35;
    pub const SHOW_ERRORS: u64 = 1u64 << 36;
    pub const DISK_FOLDERS: u64 = 1u64 << 37;
    pub const DISK_SHOW_REMOVABLE: u64 = 1u64 << 38;
    pub const DISK_SHOW_BTRFS_SUBVOLUMES: u64 = 1u64 << 39;
    pub const GPU_HIDE_INTEGRATED: u64 = 1u64 << 40;
    pub const GPU_HIDE_DISCRETE: u64 = 1u64 << 41;
    pub const TITLE_FQDN: u64 = 1u64 << 42;
    pub const TITLE_USER_COLOR: u64 = 1u64 << 43;
    pub const TITLE_AT_COLOR: u64 = 1u64 << 44;
    pub const TITLE_HOST_COLOR: u64 = 1u64 << 45;
    pub const KEY_LANGUAGE: u64 = 1u64 << 46;
    pub const LOGO_PADDING_LEFT: u64 = 1u64 << 47;
    pub const LOGO_PADDING_RIGHT: u64 = 1u64 << 48;
    pub const LOGO_PADDING_TOP: u64 = 1u64 << 49;
    pub const LOGO_PADDING_BOTTOM: u64 = 1u64 << 50;
    pub const DISABLE_LINEWRAP: u64 = 1u64 << 51;
    pub const COMMAND_TIMEOUT: u64 = 1u64 << 52;
    pub const MEDIA_TIMEOUT: u64 = 1u64 << 53;
    pub const LOGO_FILE: u64 = 1u64 << 54;
    pub const IMAGE: u64 = 1u64 << 55;
    pub const IMAGE_COLS: u64 = 1u64 << 56;
    pub const IMAGE_ROWS: u64 = 1u64 << 57;
    pub const IMAGE_PROTOCOL: u64 = 1u64 << 58;
}

enum Setting<'a> {
    Text(Option<&'a mut String>),
    Logo(Option<&'a mut String>),
    Color(Option<&'a mut Option<String>>),
    Boolean(Option<&'a mut bool>),
    /// Integer width with an inclusive maximum (`usize::MAX` = the
    /// historical unbounded `[bar] width`).
    Width(Option<&'a mut usize>, usize),
    /// Percent threshold, 0..=100 (`[bar] yellow_at` / `red_at`).
    Percent(Option<&'a mut usize>),
    /// `[style] separator`: any string up to 32 chars, empty allowed.
    Separator(Option<&'a mut String>),
    TimeoutMs(Option<&'a mut u64>),
    BinaryPrefix(Option<&'a mut bool>),
    Ndigits(Option<&'a mut Option<u8>>),
    Preset(Option<&'a mut Option<String>>),
    Description(Option<&'a mut Option<String>>),
    Theme(Option<&'a mut Option<String>>),
    Alignment(Option<&'a mut String>),
    WeatherUnit(Option<&'a mut bool>),
    ImagePath(Option<&'a mut Option<String>>),
    ImageSize(Option<&'a mut Option<usize>>, usize),
    ImageProtocol(Option<&'a mut crate::ui::image::ProtocolChoice>),
    Module(Option<&'a mut crate::utils::FastMap<String, String>>),
    KeyLanguage(Option<&'a mut KeyLanguage>),
    LogoPadding(Option<&'a mut usize>),
    LogoPaddingBottom(Option<&'a mut Option<usize>>),
}

fn parse_content(content: &str, mut cfg: Option<&mut Config>, mut checker: Option<&mut Checker>) {
    // A UTF-8 BOM from a Windows editor is not part of the first key.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut section = "";
    // Last valid `[bar] yellow_at` / `red_at` with its line, for the
    // yellow < red cross-check after the whole file is parsed (the
    // two keys may appear in any order, and check-only mode has no
    // Config to read them back from).
    let mut bar_yellow: Option<(usize, usize)> = None;
    let mut bar_red: Option<(usize, usize)> = None;
    // (section, key, first line) for duplicate-key diagnostics.
    // Config files are small; a linear scan beats a hash set here
    // and keeps the default parse allocation-light.
    let mut seen_keys: Vec<(&str, String, usize)> = Vec::new();
    let mut lines = (1..).zip(content.lines()).peekable();
    while let Some((line_no, raw_line)) = lines.next() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if line.starts_with('[') {
            let header = line
                .split_once('#')
                .map_or(line, |(head, _)| head.trim_end());
            if let Some(name) = header.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = name.trim();
                if let Some(checker) = checker.as_deref_mut() {
                    if section.is_empty() || section.contains(['[', ']']) {
                        checker.error(line_no, format_args!("malformed section header"));
                    } else if !matches!(
                        section,
                        "bar"
                            | "border"
                            | "keys"
                            | "style"
                            | "format"
                            | "values"
                            | "network"
                            | "command"
                            | "media"
                            | "units"
                    ) {
                        checker.error(line_no, format_args!("unknown section `[{section}]`"));
                    }
                }
                continue;
            }
            if let Some(checker) = checker.as_deref_mut() {
                checker.error(line_no, format_args!("malformed section header"));
            }
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            if let Some(checker) = checker.as_deref_mut() {
                checker.error(line_no, format_args!("expected a `key = value` assignment"));
            }
            continue;
        };
        let raw_key = key.trim();
        // Module IDs are normalized to lowercase wherever they appear as
        // keys, so `Memory`, `MEMORY` and `memory` mean the same module.
        let lowered: Cow<'_, str> = if raw_key.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(raw_key.to_ascii_lowercase())
        } else {
            Cow::Borrowed(raw_key)
        };
        let key: &str = if (section.is_empty() || matches!(section, "keys" | "format" | "values"))
            && known_module(&lowered)
        {
            &lowered
        } else {
            raw_key
        };
        let modules = section.is_empty() && key == "modules";
        let disk_folders = section.is_empty() && key == "disk_folders";
        let raw_value = without_comment(value.trim(), modules || disk_folders);
        let value = Value::new(raw_value);
        if let Some(checker) = checker.as_deref_mut() {
            if raw_key.is_empty() || raw_key.contains(char::is_whitespace) {
                checker.error(line_no, format_args!("invalid property name `{raw_key}`"));
                continue;
            }
            if !Value::check(raw_value, line_no, raw_key, checker) {
                continue;
            }
            // Duplicate keys: the later (valid) value still wins, as
            // it always has, but it is no longer silent — a repeated
            // key is almost always a forgotten earlier line. The two
            // alias pairs (`border`/`[border] enabled`, top-level and
            // `[style]` theme) count as the same key.
            let canonical: (&str, &str) = match (section, key) {
                ("border", "enabled") => ("", "border"),
                ("style", "theme") => ("", "theme"),
                // A quoted top-level `theme` is a module value
                // override, not the palette: not a duplicate of
                // `[style] theme`.
                ("", "theme") if value.quoted => ("values", "theme"),
                _ => (section, key),
            };
            if let Some((_, _, first_line)) = seen_keys
                .iter()
                .find(|(sec, seen, _)| *sec == canonical.0 && seen == canonical.1)
            {
                let first_line = *first_line;
                let where_ = if canonical.0.is_empty() {
                    String::new()
                } else {
                    format!(" in `[{section}]`")
                };
                checker.error(
                    line_no,
                    format_args!(
                        "duplicate key `{raw_key}`{where_} (first defined at line {first_line}); \
                         the later value wins"
                    ),
                );
            } else {
                seen_keys.push((canonical.0, canonical.1.to_string(), line_no));
            }
            if section.is_empty() && key == "preset" {
                checker.note_preset(line_no, &value.text);
            }
            if modules {
                checker.note_modules(line_no);
            }
            if section.is_empty() && key == "theme" && value.quoted {
                checker.warning(
                    line_no,
                    format_args!(
                        "quoted `theme` overrides the theme module value; \
                         write it under [values] to make that explicit, \
                         or drop the quotes to select a color theme"
                    ),
                );
            }
        }

        if modules {
            let target = cfg.as_deref_mut().map(|cfg| {
                cfg.modules_explicit = true;
                cfg.explicit |= explicit::MODULES;
                &mut cfg.modules
            });
            parse_modules(
                &value.text,
                &mut lines,
                target,
                checker.as_deref_mut(),
                line_no,
            );
            continue;
        }
        if disk_folders {
            let target = cfg.as_deref_mut().map(|cfg| {
                cfg.explicit |= explicit::DISK_FOLDERS;
                &mut cfg.disk_folders
            });
            parse_disk_folders(
                &value.text,
                &mut lines,
                target,
                checker.as_deref_mut(),
                line_no,
            );
            continue;
        }

        let explicit_bit = match (section, key) {
            ("", "logo") => explicit::LOGO,
            ("", "fast") => explicit::FAST,
            ("", "cache") => explicit::CACHE,
            ("", "color") => explicit::COLOR,
            ("", "border") | ("border", "enabled") => explicit::BORDER,
            ("", "preset") => explicit::PRESET,
            ("", "description") => explicit::DESCRIPTION,
            ("", "theme") if !value.quoted => explicit::THEME,
            ("style", "theme") => explicit::THEME,
            ("bar", "width") => explicit::BAR_WIDTH,
            ("bar", "fill") => explicit::BAR_FILL,
            ("bar", "empty") => explicit::BAR_EMPTY,
            ("bar", "yellow_at") => explicit::BAR_YELLOW,
            ("bar", "red_at") => explicit::BAR_RED,
            ("bar", "mono") => explicit::BAR_MONO,
            ("", "privacy") => explicit::PRIVACY,
            ("style", "separator") => explicit::SEPARATOR,
            ("style", "key_width") => explicit::KEY_WIDTH,
            ("style", "key_padding_left") => explicit::KEY_PADDING_LEFT,
            ("style", "separator_color") => explicit::SEPARATOR_COLOR,
            ("border", "title_align") => explicit::BORDER_ALIGN,
            ("style", "key_color") => explicit::KEY_COLOR,
            ("style", "title_color") => explicit::TITLE_COLOR,
            ("style", "title_user_color") => explicit::TITLE_USER_COLOR,
            ("style", "title_at_color") => explicit::TITLE_AT_COLOR,
            ("style", "title_host_color") => explicit::TITLE_HOST_COLOR,
            ("", "show_errors") => explicit::SHOW_ERRORS,
            ("", "disk_show_removable") => explicit::DISK_SHOW_REMOVABLE,
            ("", "disk_show_btrfs_subvolumes") => explicit::DISK_SHOW_BTRFS_SUBVOLUMES,
            ("", "gpu_hide_integrated") => explicit::GPU_HIDE_INTEGRATED,
            ("", "gpu_hide_discrete") => explicit::GPU_HIDE_DISCRETE,
            ("", "title_fqdn") => explicit::TITLE_FQDN,
            ("style", "bold_key") => explicit::BOLD_KEY,
            ("style", "key_language") => explicit::KEY_LANGUAGE,
            ("style", "disable_linewrap") => explicit::DISABLE_LINEWRAP,
            ("", "logo_file") => explicit::LOGO_FILE,
            ("", "image") => explicit::IMAGE,
            ("", "image_cols") => explicit::IMAGE_COLS,
            ("", "image_rows") => explicit::IMAGE_ROWS,
            ("", "image_protocol") => explicit::IMAGE_PROTOCOL,
            ("", "logo_padding_left") => explicit::LOGO_PADDING_LEFT,
            ("", "logo_padding_right") => explicit::LOGO_PADDING_RIGHT,
            ("", "logo_padding_top") => explicit::LOGO_PADDING_TOP,
            ("", "logo_padding_bottom") => explicit::LOGO_PADDING_BOTTOM,
            ("network", "weather_ip") => explicit::WEATHER_IP,
            ("network", "weather_host") => explicit::WEATHER_HOST,
            ("network", "weather_location") => explicit::WEATHER_LOCATION,
            ("network", "weather_format") => explicit::WEATHER_FORMAT,
            ("network", "weather_unit") => explicit::WEATHER_UNIT,
            ("network", "publicip_host") => explicit::PUBLICIP_HOST,
            ("network", "publicip_fallback") => explicit::PUBLICIP_FALLBACK,
            ("network", "timeout_ms") => explicit::NETWORK_TIMEOUT,
            ("network", "foreground_timeout_ms") => explicit::NETWORK_FG_TIMEOUT,
            ("command", "timeout_ms") => explicit::COMMAND_TIMEOUT,
            ("media", "timeout_ms") => explicit::MEDIA_TIMEOUT,
            ("units", "binary_prefix") => explicit::UNITS_SI,
            ("units", "ndigits") => explicit::UNITS_NDIGITS,
            ("units", "space_before_unit") => explicit::UNITS_SPACE,
            _ => 0,
        };
        let was_explicit = cfg
            .as_deref()
            .is_some_and(|cfg| cfg.explicit & explicit_bit != 0);
        if let Some(cfg) = cfg.as_deref_mut() {
            cfg.explicit |= explicit_bit;
        }
        let setting = match (section, key) {
            ("", "logo") => Setting::Logo(cfg.as_deref_mut().map(|c| &mut c.logo)),
            ("", "fast") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.fast)),
            ("", "cache") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.cache)),
            ("", "color") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.color)),
            ("", "border") | ("border", "enabled") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.border))
            }
            ("", "preset") => Setting::Preset(cfg.as_deref_mut().map(|c| &mut c.preset)),
            ("", "description") => {
                Setting::Description(cfg.as_deref_mut().map(|c| &mut c.description))
            }
            ("", "theme") if value.quoted => {
                Setting::Module(cfg.as_deref_mut().map(|c| &mut c.values))
            }
            ("", "theme") | ("style", "theme") => {
                Setting::Theme(cfg.as_deref_mut().map(|c| &mut c.theme))
            }
            ("bar", "width") => {
                Setting::Width(cfg.as_deref_mut().map(|c| &mut c.bar_width), usize::MAX)
            }
            ("bar", "fill") => Setting::Text(cfg.as_deref_mut().map(|c| &mut c.bar_fill)),
            ("bar", "empty") => Setting::Text(cfg.as_deref_mut().map(|c| &mut c.bar_empty)),
            ("bar", "yellow_at") => {
                Setting::Percent(cfg.as_deref_mut().map(|c| &mut c.bar_yellow_at))
            }
            ("bar", "red_at") => Setting::Percent(cfg.as_deref_mut().map(|c| &mut c.bar_red_at)),
            ("bar", "mono") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.bar_mono)),
            ("", "privacy") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.privacy)),
            ("style", "separator") => {
                Setting::Separator(cfg.as_deref_mut().map(|c| &mut c.separator))
            }
            ("style", "key_width") => {
                Setting::Width(cfg.as_deref_mut().map(|c| &mut c.key_width), MAX_KEY_WIDTH)
            }
            ("style", "key_padding_left") => Setting::Width(
                cfg.as_deref_mut().map(|c| &mut c.key_padding_left),
                MAX_KEY_WIDTH,
            ),
            ("style", "separator_color") => {
                Setting::Color(cfg.as_deref_mut().map(|c| &mut c.separator_color))
            }
            ("border", "title_align") => {
                Setting::Alignment(cfg.as_deref_mut().map(|c| &mut c.border_title_align))
            }
            ("", "image") => Setting::ImagePath(cfg.as_deref_mut().map(|c| &mut c.image)),
            ("", "logo_file") => Setting::ImagePath(cfg.as_deref_mut().map(|c| &mut c.logo_file)),
            ("", "image_cols") => Setting::ImageSize(
                cfg.as_deref_mut().map(|c| &mut c.image_cols),
                crate::ui::image::MAX_COLS,
            ),
            ("", "image_rows") => Setting::ImageSize(
                cfg.as_deref_mut().map(|c| &mut c.image_rows),
                crate::ui::image::MAX_ROWS,
            ),
            ("", "image_protocol") => {
                Setting::ImageProtocol(cfg.as_deref_mut().map(|c| &mut c.image_protocol))
            }
            ("style", "key_color") => Setting::Color(cfg.as_deref_mut().map(|c| &mut c.key_color)),
            ("style", "title_color") => {
                Setting::Color(cfg.as_deref_mut().map(|c| &mut c.title_color))
            }
            ("style", "title_user_color") => {
                Setting::Color(cfg.as_deref_mut().map(|c| &mut c.title_user_color))
            }
            ("style", "title_at_color") => {
                Setting::Color(cfg.as_deref_mut().map(|c| &mut c.title_at_color))
            }
            ("style", "title_host_color") => {
                Setting::Color(cfg.as_deref_mut().map(|c| &mut c.title_host_color))
            }
            ("", "show_errors") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.show_errors)),
            ("", "disk_show_removable") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.disk_show_removable))
            }
            ("", "disk_show_btrfs_subvolumes") => Setting::Boolean(
                cfg.as_deref_mut()
                    .map(|c| &mut c.disk_show_btrfs_subvolumes),
            ),
            ("", "gpu_hide_integrated") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.gpu_hide_integrated))
            }
            ("", "gpu_hide_discrete") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.gpu_hide_discrete))
            }
            ("", "title_fqdn") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.title_fqdn)),
            ("style", "bold_key") => Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.bold_key)),
            ("style", "key_language") => {
                Setting::KeyLanguage(cfg.as_deref_mut().map(|c| &mut c.key_language))
            }
            ("style", "disable_linewrap") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.disable_linewrap))
            }
            ("", "logo_padding_left") => {
                Setting::LogoPadding(cfg.as_deref_mut().map(|c| &mut c.logo_padding_left))
            }
            ("", "logo_padding_right") => {
                Setting::LogoPadding(cfg.as_deref_mut().map(|c| &mut c.logo_padding_right))
            }
            ("", "logo_padding_top") => {
                Setting::LogoPadding(cfg.as_deref_mut().map(|c| &mut c.logo_padding_top))
            }
            ("", "logo_padding_bottom") => {
                Setting::LogoPaddingBottom(cfg.as_deref_mut().map(|c| &mut c.logo_padding_bottom))
            }
            ("network", "weather_ip") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.weather_ip))
            }
            ("network", "weather_host") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.weather_host))
            }
            ("network", "weather_location") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.weather_location))
            }
            ("network", "weather_format") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.weather_format))
            }
            ("network", "weather_unit") => {
                Setting::WeatherUnit(cfg.as_deref_mut().map(|c| &mut c.weather_imperial))
            }
            ("network", "publicip_host") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.publicip_host))
            }
            ("network", "publicip_fallback") => {
                Setting::Text(cfg.as_deref_mut().map(|c| &mut c.publicip_fallback))
            }
            ("network", "timeout_ms") => {
                Setting::TimeoutMs(cfg.as_deref_mut().map(|c| &mut c.network_timeout_ms))
            }
            ("network", "foreground_timeout_ms") => Setting::TimeoutMs(
                cfg.as_deref_mut()
                    .map(|c| &mut c.network_foreground_timeout_ms),
            ),
            ("command", "timeout_ms") => {
                Setting::TimeoutMs(cfg.as_deref_mut().map(|c| &mut c.command_timeout_ms))
            }
            ("media", "timeout_ms") => {
                Setting::TimeoutMs(cfg.as_deref_mut().map(|c| &mut c.media_timeout_ms))
            }
            ("units", "binary_prefix") => {
                Setting::BinaryPrefix(cfg.as_deref_mut().map(|c| &mut c.units_si))
            }
            ("units", "ndigits") => {
                Setting::Ndigits(cfg.as_deref_mut().map(|c| &mut c.units_ndigits))
            }
            ("units", "space_before_unit") => {
                Setting::Boolean(cfg.as_deref_mut().map(|c| &mut c.units_space_before_unit))
            }
            ("keys", _) => Setting::Module(cfg.as_deref_mut().map(|c| &mut c.keys)),
            ("format", _) => Setting::Module(cfg.as_deref_mut().map(|c| &mut c.format)),
            ("values" | "", _) => Setting::Module(cfg.as_deref_mut().map(|c| &mut c.values)),
            ("bar" | "border" | "style" | "network" | "command" | "media" | "units", _) => {
                if let Some(checker) = checker.as_deref_mut() {
                    checker.error(
                        line_no,
                        format_args!("unknown property `{raw_key}` in `[{section}]`"),
                    );
                }
                continue;
            }
            _ => continue,
        };
        if section == "bar"
            && matches!(key, "yellow_at" | "red_at")
            && !value.quoted
            && let Some(n) = value.text.parse::<usize>().ok().filter(|n| *n <= 100)
        {
            if key == "yellow_at" {
                bar_yellow = Some((n, line_no));
            } else {
                bar_red = Some((n, line_no));
            }
        }
        let applied = setting.apply(
            value,
            raw_key,
            key,
            section,
            line_no,
            checker.as_deref_mut(),
        );
        if !applied
            && !was_explicit
            && let Some(cfg) = cfg.as_deref_mut()
        {
            // The invalid value was not applied, so it must not count
            // as explicitly set either (a preset overlay would
            // otherwise replace the main config's value with this
            // file's default).
            cfg.explicit &= !explicit_bit;
        }
    }
    // Cross-field bar validation, same semantics as other invalid
    // values: an error diagnostic (check-config exits 1) and the
    // defaults at runtime.
    let yellow = bar_yellow.map_or(60, |(n, _)| n);
    let red = bar_red.map_or(85, |(n, _)| n);
    if yellow >= red {
        let line = match (bar_yellow, bar_red) {
            (Some((_, y)), Some((_, r))) => y.max(r),
            (Some((_, y)), None) => y,
            (None, Some((_, r))) => r,
            (None, None) => 1,
        };
        if let Some(checker) = checker {
            checker.error(
                line,
                format_args!(
                    "`yellow_at` must be less than `red_at` (got yellow_at = {yellow}, red_at = {red})"
                ),
            );
        }
        if let Some(cfg) = cfg {
            cfg.bar_yellow_at = 60;
            cfg.bar_red_at = 85;
        }
    }
}

/// Cap for `[style] key_width` / `key_padding_left`: generous for
/// real layouts, small enough that a typo cannot pad every row by
/// megabytes.
const MAX_KEY_WIDTH: usize = 64;

impl Setting<'_> {
    fn apply(
        self,
        value: Value<'_>,
        raw_key: &str,
        key: &str,
        section: &str,
        line: usize,
        checker: Option<&mut Checker>,
    ) -> bool {
        // Returns whether the value was valid and applied. An
        // invalid value changes nothing: the previous/default value
        // stands, and the caller does not mark the setting explicit,
        // so a preset file cannot overlay a typo over the main
        // config's good value.
        let text: &str = &value.text;
        match self {
            Self::Text(target) => {
                set_text(target, text);
                true
            }
            Self::Logo(target) => {
                // Known modes are case-insensitive; anything else is a
                // distro ID and is passed through as written.
                if matches!(
                    text.to_ascii_lowercase().as_str(),
                    "auto" | "mini" | "none" | "top"
                ) {
                    set_text(target, &text.to_ascii_lowercase());
                } else {
                    set_text(target, text);
                }
                true
            }
            Self::Color(target) => {
                if !valid_color_spec(text) {
                    if let Some(checker) = checker {
                        checker.error(
                            line,
                            format_args!(
                                "`{raw_key}` must be a #RRGGBB color or a color name, got `{text}`"
                            ),
                        );
                    }
                    return false;
                }
                set_optional_text(target, text);
                true
            }
            Self::Alignment(target) => {
                let lowered = text.to_ascii_lowercase();
                if !matches!(lowered.as_str(), "left" | "center" | "right") {
                    if let Some(checker) = checker {
                        checker.error(
                            line,
                            format_args!("`{raw_key}` must be left, center, or right"),
                        );
                    }
                    return false;
                }
                set_text(target, &lowered);
                true
            }
            Self::WeatherUnit(target) => {
                // An invalid unit keeps the metric default instead of
                // guessing; the diagnostic names the two legal values.
                match text.to_ascii_lowercase().as_str() {
                    "metric" => {
                        if let Some(target) = target {
                            *target = false;
                        }
                        true
                    }
                    "imperial" => {
                        if let Some(target) = target {
                            *target = true;
                        }
                        true
                    }
                    _ => {
                        if let Some(checker) = checker {
                            checker.error(
                                line,
                                format_args!(
                                    "`{raw_key}` must be metric or imperial, got `{text}`"
                                ),
                            );
                        }
                        false
                    }
                }
            }
            Self::Preset(target) => {
                // Existence is not checked here: a name may resolve to
                // a user preset file, and probing the presets
                // directory on every config parse would tax the
                // default run. `--check-config` validates the name
                // (built-in or user file); at runtime an unknown name
                // is diagnosed when selection resolves it.
                let _ = checker;
                let _ = line;
                set_optional_text(target, text);
                true
            }
            Self::Description(target) => {
                set_optional_text(target, text);
                true
            }
            Self::Theme(target) => {
                if find_theme(text).is_none() {
                    if let Some(checker) = checker {
                        checker.error(line, format_args!("unknown theme `{text}`"));
                    }
                    return false;
                }
                set_optional_text(target, text);
                true
            }
            Self::Boolean(target) => {
                // Only the two literals apply. Anything else (`yes`,
                // `1`, a quoted "true") is diagnosed and leaves the
                // previous/default value standing instead of being
                // read as `false`.
                if value.quoted || !matches!(text, "true" | "false") {
                    if let Some(checker) = checker {
                        checker.error(
                            line,
                            format_args!("`{raw_key}` must be a boolean (true or false)"),
                        );
                    }
                    return false;
                }
                if let Some(target) = target {
                    *target = text == "true";
                }
                true
            }
            Self::TimeoutMs(target) => {
                let timeout = (!value.quoted)
                    .then(|| text.parse::<u64>().ok())
                    .flatten()
                    .filter(|ms| (10..=10_000).contains(ms));
                if let Some(checker) = checker
                    && (value.quoted || timeout.is_none())
                {
                    checker.error(
                        line,
                        format_args!("`{raw_key}` must be an integer in 10..=10000 (milliseconds)"),
                    );
                }
                if let (Some(target), Some(timeout)) = (target, timeout) {
                    *target = timeout;
                }
                timeout.is_some()
            }
            Self::BinaryPrefix(target) => {
                let lowered = text.to_ascii_lowercase();
                let si = match lowered.as_str() {
                    "iec" => Some(false),
                    "si" => Some(true),
                    _ => None,
                };
                if let Some(checker) = checker
                    && si.is_none()
                {
                    checker.error(
                        line,
                        format_args!("`binary_prefix` must be iec or si, got `{text}`"),
                    );
                }
                if let (Some(target), Some(si)) = (target, si) {
                    *target = si;
                }
                si.is_some()
            }
            Self::Ndigits(target) => {
                let ndigits = (!value.quoted)
                    .then(|| text.parse::<u8>().ok())
                    .flatten()
                    .filter(|n| *n <= 6);
                if let Some(checker) = checker
                    && ndigits.is_none()
                {
                    checker.error(line, format_args!("`ndigits` must be an integer in 0..=6"));
                }
                if let (Some(target), Some(ndigits)) = (target, ndigits) {
                    *target = Some(ndigits);
                }
                ndigits.is_some()
            }
            Self::Width(target, max) => {
                let width = (!value.quoted)
                    .then(|| text.parse::<usize>().ok())
                    .flatten()
                    .filter(|n| *n <= max);
                if let Some(checker) = checker
                    && width.is_none()
                {
                    if max == usize::MAX {
                        checker.error(
                            line,
                            format_args!("`{raw_key}` must be a non-negative integer"),
                        );
                    } else {
                        checker.error(
                            line,
                            format_args!("`{raw_key}` must be an integer in 0..={max}"),
                        );
                    }
                }
                if let (Some(target), Some(width)) = (target, width) {
                    *target = width;
                }
                width.is_some()
            }
            Self::Percent(target) => {
                let pct = (!value.quoted)
                    .then(|| text.parse::<usize>().ok())
                    .flatten()
                    .filter(|n| *n <= 100);
                if let Some(checker) = checker
                    && pct.is_none()
                {
                    checker.error(
                        line,
                        format_args!("`{raw_key}` must be an integer in 0..=100 (percent)"),
                    );
                }
                if let (Some(target), Some(pct)) = (target, pct) {
                    *target = pct;
                }
                pct.is_some()
            }
            Self::Separator(target) => {
                if let Some(checker) = checker
                    && text.chars().count() > 32
                {
                    checker.error(
                        line,
                        format_args!("`separator` must be at most 32 characters"),
                    );
                }
                if text.chars().count() <= 32 {
                    set_text(target, text);
                    true
                } else {
                    false
                }
            }
            Self::ImagePath(target) => {
                // An empty path means "no image", not a file named "".
                if let Some(target) = target {
                    *target = (!text.is_empty()).then(|| text.to_string());
                }
                true
            }
            Self::ImageSize(target, max) => {
                let size = (!value.quoted)
                    .then(|| text.parse::<usize>().ok())
                    .flatten()
                    .filter(|n| (1..=max).contains(n));
                if let Some(checker) = checker
                    && size.is_none()
                {
                    checker.error(
                        line,
                        format_args!(
                            "`{raw_key}` must be an integer in 1..={max} (terminal cells)"
                        ),
                    );
                }
                if let (Some(target), Some(size)) = (target, size) {
                    *target = Some(size);
                }
                size.is_some()
            }
            Self::ImageProtocol(target) => {
                let choice = crate::ui::image::ProtocolChoice::parse(text);
                if let Some(checker) = checker
                    && choice.is_none()
                {
                    checker.error(
                        line,
                        format_args!(
                            "`image_protocol` must be auto, kitty, iterm2, sixel, chafa, or none, got `{text}`"
                        ),
                    );
                }
                if let (Some(target), Some(choice)) = (target, choice) {
                    *target = choice;
                }
                choice.is_some()
            }
            Self::KeyLanguage(target) => {
                let language = KeyLanguage::parse(text);
                if let Some(checker) = checker
                    && language.is_none()
                {
                    checker.error(
                        line,
                        format_args!("`key_language` must be en, ru, or auto, got `{text}`"),
                    );
                }
                if let (Some(target), Some(language)) = (target, language) {
                    *target = language;
                }
                language.is_some()
            }
            Self::LogoPadding(target) => {
                let padding = logo_padding_value(value.quoted, text);
                if let Some(checker) = checker
                    && padding.is_none()
                {
                    checker.error(
                        line,
                        format_args!("`{raw_key}` must be an integer in 0..=64 (terminal cells)"),
                    );
                }
                if let (Some(target), Some(padding)) = (target, padding) {
                    *target = padding;
                }
                padding.is_some()
            }
            Self::LogoPaddingBottom(target) => {
                let padding = logo_padding_value(value.quoted, text);
                if let Some(checker) = checker
                    && padding.is_none()
                {
                    checker.error(
                        line,
                        format_args!("`{raw_key}` must be an integer in 0..=64 (terminal cells)"),
                    );
                }
                if let (Some(target), Some(padding)) = (target, padding) {
                    *target = Some(padding);
                }
                padding.is_some()
            }
            Self::Module(target) => {
                if let Some(checker) = checker {
                    check::check_module_setting(checker, raw_key, key, section, text, line);
                }
                if let Some(target) = target {
                    target.insert(key.to_string(), text.to_string());
                }
                true
            }
        }
    }
}

struct Value<'a> {
    text: Cow<'a, str>,
    quoted: bool,
}

fn set_text(target: Option<&mut String>, text: &str) {
    if let Some(target) = target {
        *target = text.to_string();
    }
}

fn set_optional_text(target: Option<&mut Option<String>>, text: &str) {
    if let Some(target) = target {
        *target = Some(text.to_string());
    }
}

/// Expand escape sequences in a double-quoted string: `\"`, `\\`, `\n`,
/// `\t`, `\r`. Unknown escapes are kept literally here and reported by
/// `Value::check`.
fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Cow::Owned(out)
}

impl<'a> Value<'a> {
    fn new(raw: &'a str) -> Self {
        let double_quoted = raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"');
        let single_quoted = raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'');
        let text = if double_quoted {
            unescape(&raw[1..raw.len() - 1])
        } else if single_quoted {
            // Single-quoted strings are literal, like TOML literal strings.
            Cow::Borrowed(&raw[1..raw.len() - 1])
        } else {
            Cow::Borrowed(raw)
        };
        Self {
            text,
            quoted: double_quoted || single_quoted,
        }
    }

    fn check(raw: &str, line: usize, key: &str, checker: &mut Checker) -> bool {
        if raw.is_empty() {
            checker.error(line, format_args!("missing value for `{key}`"));
            return false;
        }
        if raw.starts_with('=') {
            checker.error(
                line,
                format_args!("unexpected `=` before value for `{key}`"),
            );
            return false;
        }
        if raw.starts_with(['\'', '"']) {
            let error = match quoted_end(raw) {
                Some(end) if end == raw.len() => {
                    if raw.starts_with('"')
                        && let Some(bad) = invalid_escape(&raw[1..raw.len().saturating_sub(1)])
                    {
                        checker.error(
                            line,
                            format_args!(
                                "`{key}`: invalid escape `\\{bad}` \
                                     (supported: \\\" \\\\ \\n \\t \\r)"
                            ),
                        );
                        return false;
                    }
                    return true;
                }
                Some(_) => "unexpected text after quoted value",
                None => "unterminated quoted value",
            };
            checker.error(line, format_args!("`{key}`: {error}"));
            return false;
        }
        true
    }
}

fn invalid_escape(text: &str) -> Option<char> {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"' | '\\' | 'n' | 't' | 'r') => {}
                Some(other) => return Some(other),
                None => return Some('\\'),
            }
        }
    }
    None
}

fn quoted_end(text: &str) -> Option<usize> {
    let (quote, rest) = text.as_bytes().split_first()?;
    if !matches!(quote, b'\'' | b'"') {
        return None;
    }
    let mut escaped = false;
    for (index, &byte) in rest.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == *quote {
            return Some(index + 2);
        } else if *quote == b'"' && byte == b'\\' {
            escaped = true;
        }
    }
    None
}

fn without_comment(text: &str, list: bool) -> &str {
    let Some(hash) = text.find('#') else {
        return text;
    };
    if !list {
        let end = quoted_end(text).unwrap_or(0);
        return if hash >= end {
            text[..hash].trim_end()
        } else {
            text[end..]
                .find('#')
                .map_or(text, |i| text[..end + i].trim_end())
        };
    }

    let mut item = text.strip_prefix('[').unwrap_or(text);
    loop {
        item = item.trim_start();
        let tail = &item[quoted_end(item).unwrap_or(0)..];
        let Some(next) = tail.find([',', '#']) else {
            return text;
        };
        if tail.as_bytes()[next] == b'#' {
            return text[..text.len() - tail.len() + next].trim_end();
        }
        item = &tail[next + 1..];
    }
}

fn parse_modules<'a>(
    value: &str,
    lines: &mut std::iter::Peekable<impl Iterator<Item = (usize, &'a str)>>,
    mut target: Option<&mut Vec<String>>,
    mut checker: Option<&mut Checker>,
    start_line: usize,
) {
    // In check-only mode (no target) the parser recovers at the next
    // assignment or section instead of swallowing it; when actually
    // loading, the whole list is consumed as before.
    let recover = target.is_none();
    if let Some(target) = target.as_deref_mut() {
        target.clear();
    }
    let mut needs_comma = false;
    let mut part = value.strip_prefix('[').unwrap_or(value);
    let bracketed = value.starts_with('[');
    let mut line = start_line;
    loop {
        let closing = bracketed && part.ends_with(']');
        let items = if closing {
            &part[..part.len() - 1]
        } else {
            part
        }
        .trim();
        if !items.is_empty() {
            if needs_comma && let Some(checker) = checker.as_deref_mut() {
                checker.error(line, format_args!("missing comma between module IDs"));
            }
            needs_comma = !items.ends_with(',');
            for item in items.split_terminator(',').map(str::trim) {
                let value = Value::new(item);
                let normalized: Cow<'_, str> = if value.text.bytes().any(|b| b.is_ascii_uppercase())
                {
                    Cow::Owned(value.text.to_ascii_lowercase())
                } else {
                    Cow::Borrowed(&value.text)
                };
                if let Some(checker) = checker.as_deref_mut() {
                    if value.text.is_empty() {
                        checker.error(line, format_args!("empty module ID in `modules` list"));
                    } else if Value::check(item, line, "modules", checker) {
                        if !known_module(&normalized) {
                            checker.error(
                                line,
                                format_args!(
                                    "unknown module ID `{}` in `modules` list",
                                    value.text
                                ),
                            );
                        } else if normalized.as_ref() != value.text.as_ref() {
                            checker.warning(
                                line,
                                format_args!(
                                    "module ID `{}` is normalized to `{normalized}`",
                                    value.text
                                ),
                            );
                        }
                    }
                }
                if let Some(target) = target.as_deref_mut()
                    && !normalized.is_empty()
                {
                    target.push(normalized.into_owned());
                }
            }
        }
        if closing || !bracketed {
            break;
        }

        let next = if recover {
            lines.next_if(|(_, raw)| {
                let candidate = without_comment(raw.trim(), true);
                !candidate.starts_with('[') && !candidate.contains('=')
            })
        } else {
            lines.next()
        };
        let Some((next_line, raw)) = next else {
            if let Some(checker) = checker {
                checker.error(
                    start_line,
                    format_args!("unterminated `modules` list (expected `]`)"),
                );
            }
            break;
        };
        part = without_comment(raw.trim(), true);
        line = next_line;
    }
}

/// `disk_folders = ["/", "/home"]`: a list of absolute mountpoints,
/// single- or multi-line like `modules`. Entries are normalised
/// (trailing slash dropped except for `/` itself) and deduplicated.
/// A non-absolute entry is a config error and is dropped, so a typo
/// cannot silently turn into a relative-path mount lookup.
fn parse_disk_folders<'a>(
    value: &str,
    lines: &mut std::iter::Peekable<impl Iterator<Item = (usize, &'a str)>>,
    mut target: Option<&mut Vec<String>>,
    mut checker: Option<&mut Checker>,
    start_line: usize,
) {
    if let Some(target) = target.as_deref_mut() {
        target.clear();
    }
    let bracketed = value.starts_with('[');
    let mut part = value.strip_prefix('[').unwrap_or(value);
    let mut line = start_line;
    loop {
        let closing = bracketed && part.ends_with(']');
        let items = if closing {
            &part[..part.len() - 1]
        } else {
            part
        }
        .trim();
        if !items.is_empty() {
            for item in items.split_terminator(',').map(str::trim) {
                if item.is_empty() {
                    if let Some(checker) = checker.as_deref_mut() {
                        checker.error(line, format_args!("empty entry in `disk_folders` list"));
                    }
                    continue;
                }
                let value = Value::new(item);
                if let Some(checker) = checker.as_deref_mut()
                    && !Value::check(item, line, "disk_folders", checker)
                {
                    continue;
                }
                let mut folder = value.text.as_ref();
                while folder.len() > 1 && folder.ends_with('/') {
                    folder = &folder[..folder.len() - 1];
                }
                if !folder.starts_with('/') {
                    if let Some(checker) = checker.as_deref_mut() {
                        checker.error(
                            line,
                            format_args!(
                                "`disk_folders` entries must be absolute mountpoints, got `{folder}`"
                            ),
                        );
                    }
                    continue;
                }
                if let Some(target) = target.as_deref_mut()
                    && !target.iter().any(|seen| seen == folder)
                {
                    target.push(folder.to_string());
                }
            }
        }
        if closing || !bracketed {
            break;
        }
        // Check-only mode recovers at the next assignment/section,
        // like `parse_modules`; loading consumes the whole list.
        let next = if target.is_none() {
            lines.next_if(|(_, raw)| {
                let candidate = without_comment(raw.trim(), true);
                !candidate.starts_with('[') && !candidate.contains('=')
            })
        } else {
            lines.next()
        };
        let Some((next_line, raw)) = next else {
            if let Some(checker) = checker {
                checker.error(
                    start_line,
                    format_args!("unterminated `disk_folders` list (expected `]`)"),
                );
            }
            break;
        };
        part = without_comment(raw.trim(), true);
        line = next_line;
    }
}

/// A `logo_padding_*` value: an unquoted integer in `0..=64` cells.
/// The cap keeps a typo from pushing the table off any real terminal
/// or emitting kilobytes of spaces.
fn logo_padding_value(quoted: bool, text: &str) -> Option<usize> {
    (!quoted)
        .then(|| text.parse::<usize>().ok())
        .flatten()
        .filter(|n| *n <= 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_language_parses_and_defaults_to_en() {
        assert_eq!(Config::default().key_language, KeyLanguage::En);
        assert!(!KeyLanguage::En.is_ru());
        assert!(KeyLanguage::Ru.is_ru());
        for (text, expected) in [
            ("en", KeyLanguage::En),
            ("ru", KeyLanguage::Ru),
            ("auto", KeyLanguage::Auto),
            ("RU", KeyLanguage::Ru),
            ("Auto", KeyLanguage::Auto),
        ] {
            let cfg = Config::parse(&format!("[style]\nkey_language = {text}\n"));
            assert_eq!(cfg.key_language, expected, "{text}");
            assert!(cfg.diagnostics.is_empty(), "{text}: {:?}", cfg.diagnostics);
        }
        // Invalid values keep the default and are diagnosed.
        let cfg = Config::parse("[style]\nkey_language = de\n");
        assert_eq!(cfg.key_language, KeyLanguage::En);
        assert_eq!(cfg.diagnostics.len(), 1, "{:?}", cfg.diagnostics);
        assert!(
            cfg.diagnostics[0].contains("key_language"),
            "{:?}",
            cfg.diagnostics
        );
    }

    #[test]
    fn utf8_bom_before_first_key_is_ignored() {
        let cfg = Config::parse("\u{feff}modules = [os]\ncolor = false\n");
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        assert!(!cfg.color);
    }

    #[test]
    fn embedded_schema_covers_modules_themes_and_logo_file() {
        // The schema is generated by tools/gen_config_schema.py;
        // this catches a new module or theme that nobody regenerated
        // it for.
        for module in crate::modules::ALL_MODULES {
            assert!(
                config_schema().contains(&format!("\"const\": \"{}\"", module.id)),
                "schema misses module {}",
                module.id
            );
        }
        for theme in crate::ui::themes::THEMES {
            assert!(
                config_schema().contains(theme.name),
                "schema misses {}",
                theme.name
            );
        }
        assert!(config_schema().contains("\"logo_file\""));
    }

    #[test]
    fn auto_locale_detection_follows_posix_precedence() {
        assert!(locale_is_ru(None, None, Some("ru_RU.UTF-8")));
        assert!(locale_is_ru(None, Some("ru_UA.UTF-8"), Some("en_US.UTF-8")));
        assert!(!locale_is_ru(
            Some("en_US.UTF-8"),
            None,
            Some("ru_RU.UTF-8")
        ));
        assert!(locale_is_ru(Some(""), None, Some("ru")));
        assert!(locale_is_ru(None, None, Some("ru-UA")));
        assert!(!locale_is_ru(None, None, Some("C.UTF-8")));
        assert!(!locale_is_ru(None, None, Some("POSIX")));
        assert!(!locale_is_ru(None, None, None));
        assert!(!locale_is_ru(None, None, Some("uk_UA.UTF-8")));
    }

    #[test]
    fn logo_padding_and_linewrap_parse_with_historical_defaults() {
        let cfg = Config::default();
        assert_eq!(
            (
                cfg.logo_padding_left,
                cfg.logo_padding_right,
                cfg.logo_padding_top
            ),
            (0, 3, 0)
        );
        assert_eq!(cfg.logo_padding_bottom, None);
        assert!(!cfg.disable_linewrap);

        let cfg = Config::parse(
            "logo_padding_left = 2\nlogo_padding_right = 5\nlogo_padding_top = 1\n\
             logo_padding_bottom = 0\n[style]\ndisable_linewrap = true\n",
        );
        assert_eq!(
            (
                cfg.logo_padding_left,
                cfg.logo_padding_right,
                cfg.logo_padding_top
            ),
            (2, 5, 1)
        );
        assert_eq!(cfg.logo_padding_bottom, Some(0));
        assert!(cfg.disable_linewrap);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);

        // Out of range / quoted / negative: diagnosed, default kept.
        for bad in [
            "logo_padding_left = 65\n",
            "logo_padding_right = \"3\"\n",
            "logo_padding_top = -1\n",
            "logo_padding_bottom = many\n",
        ] {
            let cfg = Config::parse(bad);
            assert_eq!(cfg.diagnostics.len(), 1, "{bad}: {:?}", cfg.diagnostics);
            assert_eq!(cfg.logo_padding_left, 0, "{bad}");
            assert_eq!(cfg.logo_padding_right, 3, "{bad}");
            assert_eq!(cfg.logo_padding_bottom, None, "{bad}");
        }
    }

    #[test]
    fn preset_overlay_carries_slice_e_settings_per_key() {
        let mut cfg = Config::parse("logo_padding_left = 4\n[style]\nkey_language = ru\n");
        // The preset sets only right padding and linewrap: the main
        // config's left padding and language must survive.
        let preset = Config::parse("logo_padding_right = 1\n[style]\ndisable_linewrap = true\n");
        cfg.overlay_preset(preset);
        assert_eq!(cfg.logo_padding_left, 4);
        assert_eq!(cfg.logo_padding_right, 1);
        assert_eq!(cfg.key_language, KeyLanguage::Ru);
        assert!(cfg.disable_linewrap);

        let preset = Config::parse("[style]\nkey_language = auto\n");
        cfg.overlay_preset(preset);
        assert_eq!(cfg.key_language, KeyLanguage::Auto);
    }
    #[test]
    fn invalid_boolean_keeps_previous_value() {
        // Defaults that are true must survive a typo instead of
        // being read as false.
        let cfg = Config::parse("color = yes\ncache = 1\n[style]\nbold_key = \"true\"\n");
        assert!(cfg.color && cfg.cache && cfg.bold_key, "{cfg:?}");
        assert_eq!(cfg.diagnostics.len(), 3, "{:?}", cfg.diagnostics);
        // An earlier valid value survives a later invalid duplicate.
        let cfg = Config::parse("color = false\ncolor = maybe\n");
        assert!(!cfg.color);
        assert_eq!(cfg.diagnostics.len(), 2, "{:?}", cfg.diagnostics);
        // Valid literals still apply, both ways.
        let cfg = Config::parse("color = false\ncache = true\n");
        assert!(!cfg.color && cfg.cache);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
    }

    #[test]
    fn invalid_preset_value_does_not_overlay() {
        // A preset typo must not replace the main config's value
        // with the preset file's default.
        let mut cfg = Config::parse("color = false\ntheme = nord\n[bar]\nwidth = 24\n");
        let preset = Config::parse("color = yes\ntheme = nope\n[bar]\nwidth = -1\n");
        assert_eq!(preset.diagnostics.len(), 3, "{:?}", preset.diagnostics);
        cfg.overlay_preset(preset);
        assert!(!cfg.color);
        assert_eq!(cfg.theme.as_deref(), Some("nord"));
        assert_eq!(cfg.bar_width, 24);
    }

    #[test]
    fn duplicate_keys_are_diagnosed_last_valid_wins() {
        let cfg =
            Config::parse("color = false\ncolor = true\n[style]\nkey_width = 8\nkey_width = 9\n");
        assert!(cfg.color, "later value wins");
        assert_eq!(cfg.key_width, 9);
        assert_eq!(cfg.diagnostics.len(), 2, "{:?}", cfg.diagnostics);
        assert!(
            cfg.diagnostics[0].contains("duplicate key `color`")
                && cfg.diagnostics[0].contains("line 1"),
            "{:?}",
            cfg.diagnostics
        );
        // Alias pairs count as duplicates; distinct keys in a
        // reopened section do not.
        let cfg = Config::parse(
            "border = true\n[border]\nenabled = false\n[style]\nkey_width = 8\n[bar]\nwidth = 10\n[style]\nbold_key = false\n",
        );
        assert!(!cfg.border);
        assert_eq!(cfg.diagnostics.len(), 1, "{:?}", cfg.diagnostics);
        // Module sections: case-normalized duplicates count too.
        let cfg = Config::parse("[values]\nMemory = a\nmemory = b\n");
        assert_eq!(cfg.values["memory"], "b");
        assert_eq!(cfg.diagnostics.len(), 1, "{:?}", cfg.diagnostics);
    }
    #[test]
    fn empty_and_comment_only_config_is_default() {
        for text in ["", "\n\n", "# just a comment\n", "   \n# x\n  # y\n"] {
            let cfg = Config::parse(text);
            assert!(
                cfg.diagnostics.is_empty(),
                "{text:?}: {:?}",
                cfg.diagnostics
            );
            assert_eq!(cfg.modules, Config::default().modules);
            assert_eq!(cfg.logo, "auto");
        }
    }

    #[test]
    fn modules_list_bare_quoted_and_multiline() {
        let cfg = Config::parse("modules = [title, os, memory]\n");
        assert_eq!(cfg.modules, vec!["title", "os", "memory"]);
        assert!(cfg.modules_explicit);
        let cfg = Config::parse("modules = [\n  \"os\",\n  'kernel',\n  cpu,\n]\n");
        assert_eq!(cfg.modules, vec!["os", "kernel", "cpu"]);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        let cfg = Config::parse("modules = []\n");
        assert!(cfg.modules.is_empty());
        assert!(cfg.modules_explicit);
    }

    #[test]
    fn bar_thresholds_validate_as_a_pair() {
        let cfg = Config::parse("[bar]\nwidth = 24\nyellow_at = 50\nred_at = 90\n");
        assert_eq!(
            (cfg.bar_width, cfg.bar_yellow_at, cfg.bar_red_at),
            (24, 50, 90)
        );
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        // yellow >= red falls back to the default pair.
        let cfg = Config::parse("[bar]\nyellow_at = 90\nred_at = 80\n");
        assert_eq!((cfg.bar_yellow_at, cfg.bar_red_at), (60, 85));
        assert!(!cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        // Out of percent range is diagnosed.
        let cfg = Config::parse("[bar]\nred_at = 101\n");
        assert_eq!(cfg.bar_red_at, 85);
        assert!(!cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
    }

    #[test]
    fn timeouts_and_units_parse() {
        let cfg = Config::parse(
            "[network]\ntimeout_ms = 3000\nforeground_timeout_ms = 200\n[command]\ntimeout_ms = 500\n[units]\nbinary_prefix = si\nndigits = 1\nspace_before_unit = false\n",
        );
        assert_eq!(cfg.network_timeout_ms, 3000);
        assert_eq!(cfg.network_foreground_timeout_ms, 200);
        assert_eq!(cfg.command_timeout_ms, 500);
        assert!(cfg.units_si);
        assert_eq!(cfg.units_ndigits, Some(1));
        assert!(!cfg.units_space_before_unit);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        let cfg = Config::parse("[units]\nbinary_prefix = decimal\nndigits = 99\n");
        assert!(!cfg.units_si);
        assert_eq!(cfg.units_ndigits, None);
        assert_eq!(cfg.diagnostics.len(), 2, "{:?}", cfg.diagnostics);
    }

    #[test]
    fn weather_unit_and_hosts_parse() {
        let cfg = Config::parse(
            "[network]\nweather_unit = imperial\nweather_location = Kyiv\nweather_format = 3\n",
        );
        assert!(cfg.weather_imperial);
        assert_eq!(cfg.weather_location, "Kyiv");
        assert_eq!(cfg.weather_format, "3");
        let cfg = Config::parse("[network]\nweather_unit = metric\n");
        assert!(!cfg.weather_imperial);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        let cfg = Config::parse("[network]\nweather_unit = kelvin\n");
        assert!(!cfg.weather_imperial);
        assert_eq!(cfg.diagnostics.len(), 1, "{:?}", cfg.diagnostics);
    }

    #[test]
    fn keys_format_values_sections_merge_case_insensitively() {
        let cfg = Config::parse(
            "[keys]\nMemory = RAM\n[format]\nmemory = {used}\n[values]\ndisk = fixed\n",
        );
        assert_eq!(cfg.keys["memory"], "RAM");
        assert_eq!(cfg.format["memory"], "{used}");
        assert_eq!(cfg.values["disk"], "fixed");
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
    }

    #[test]
    fn malformed_lines_are_diagnosed_not_fatal() {
        let cfg = Config::parse("this is not a setting\ncolor = false\n[unclosed\ncache = false\n");
        assert!(!cfg.color);
        assert!(!cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        // CRLF line endings parse like LF.
        let cfg = Config::parse("color = false\r\ncache = false\r\n");
        assert!(!cfg.color && !cfg.cache);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
    }

    #[test]
    fn quoted_strings_keep_inner_spaces_and_hashes() {
        let cfg = Config::parse("[style]\nseparator = \" :: \"\n[keys]\nos = \"My OS #1\"\n");
        assert_eq!(cfg.separator, " :: ");
        assert_eq!(cfg.keys["os"], "My OS #1");
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
    }
}
