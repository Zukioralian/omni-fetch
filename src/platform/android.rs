//! Android specifics. The kernel is Linux, so most collectors are the
//! Linux ones (`linux_like` cfg); this module only covers what Android
//! does differently: system properties (`ro.product.*`,
//! `ro.build.version.*`) instead of os-release/SMBIOS, and Termux
//! packages instead of a distribution package manager.
//!
//! Compiled on every OS so the property parser stays unit-testable on
//! Linux; the collectors are only dispatched to on Android.

use crate::utils::{FastMap, FastMapExt as _};

/// The `ro.*` properties omni-fetch reads. Empty string = absent.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct AndroidProps {
    pub model: String,
    pub manufacturer: String,
    pub brand: String,
    pub device: String,
    pub board: String,
    pub release: String,
    pub sdk: String,
    pub build_id: String,
}

impl AndroidProps {
    fn set(&mut self, key: &str, value: &str) {
        let slot = match key {
            "ro.product.model" => &mut self.model,
            "ro.product.manufacturer" => &mut self.manufacturer,
            "ro.product.brand" => &mut self.brand,
            "ro.product.device" => &mut self.device,
            "ro.product.board" => &mut self.board,
            "ro.build.version.release" => &mut self.release,
            "ro.build.version.sdk" => &mut self.sdk,
            "ro.build.id" => &mut self.build_id,
            _ => return,
        };
        // First non-empty value wins: build.prop files are read in
        // partition order and later partitions must not clobber the
        // system values with empties.
        if slot.is_empty() && !value.is_empty() {
            *slot = value.to_string();
        }
    }

    fn is_complete(&self) -> bool {
        !self.model.is_empty() && !self.release.is_empty() && !self.sdk.is_empty()
    }
}

/// Parse `key=value` lines from a build.prop file (also the shape of
/// `getprop` output without the brackets). Comments, blank lines and
/// lines without `=` are skipped; values are trimmed.
pub fn parse_build_prop_into(content: &str, props: &mut AndroidProps) {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        props.set(key.trim(), value.trim());
    }
}

/// Parse one `getprop` output line: `[ro.product.model]: [Pixel 8]`.
/// Returns the key/value pair, or `None` for anything else.
pub fn parse_getprop_line(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let rest = line.strip_prefix('[')?;
    let (key, rest) = rest.split_once("]: [")?;
    let value = rest.strip_suffix(']')?;
    Some((key, value))
}

#[cfg(target_os = "android")]
unsafe extern "C" {
    /// bionic system property lookup; the same source `getprop`
    /// reads, without spawning a process. Returns the value length,
    /// 0 when the property is unset. Buffer must hold
    /// `PROP_VALUE_MAX` (92) bytes.
    fn __system_property_get(name: *const libc::c_char, value: *mut libc::c_char) -> libc::c_int;
}

#[cfg(target_os = "android")]
fn system_property(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0u8; 92];
    let len = unsafe { __system_property_get(name.as_ptr(), buf.as_mut_ptr().cast()) };
    if len <= 0 {
        return None;
    }
    let len = (len as usize).min(buf.len() - 1);
    let value = String::from_utf8_lossy(&buf[..len]).into_owned();
    (!value.is_empty()).then_some(value)
}

/// Process-wide property snapshot: `__system_property_get` first
/// (authoritative, reflects runtime overrides), build.prop files as
/// fallback for anything it did not answer.
pub fn props() -> &'static AndroidProps {
    static CACHE: std::sync::OnceLock<AndroidProps> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut props = AndroidProps::default();
        #[cfg(target_os = "android")]
        for (key, name) in [
            ("ro.product.model", c"ro.product.model"),
            ("ro.product.manufacturer", c"ro.product.manufacturer"),
            ("ro.product.brand", c"ro.product.brand"),
            ("ro.product.device", c"ro.product.device"),
            ("ro.product.board", c"ro.product.board"),
            ("ro.build.version.release", c"ro.build.version.release"),
            ("ro.build.version.sdk", c"ro.build.version.sdk"),
            ("ro.build.id", c"ro.build.id"),
        ] {
            if let Some(value) = system_property(name) {
                props.set(key, &value);
            }
        }
        #[cfg(target_os = "android")]
        if !props.is_complete()
            && let Ok(output) = std::process::Command::new("getprop").output()
            && let Ok(text) = String::from_utf8(output.stdout)
        {
            for line in text.lines() {
                if let Some((key, value)) = parse_getprop_line(line) {
                    props.set(key, value);
                }
            }
        }
        if !props.is_complete() {
            for path in [
                "/system/build.prop",
                "/vendor/build.prop",
                "/product/build.prop",
                "/odm/build.prop",
                "/system_ext/build.prop",
            ] {
                if let Some(content) = crate::utils::read_to_string(path) {
                    parse_build_prop_into(&content, &mut props);
                }
            }
        }
        props
    })
}

/// `os` on Android: `Android 15 [aarch64]`, never the kernel release
/// (that is the `kernel` module's job). The `id` var is `android`,
/// which is also what selects the Android logo.
pub fn os() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let arch = crate::utils::uname_machine()
        .unwrap_or("unknown")
        .to_string();
    let base = if props.release.is_empty() {
        "Android".to_string()
    } else {
        format!("Android {}", props.release)
    };
    let display = if arch != "unknown" {
        format!("{base} [{arch}]")
    } else {
        base
    };
    let mut vars = FastMap::with_capacity(10);
    vars.insert("n".into(), "Android".into());
    vars.insert("name".into(), "Android".into());
    vars.insert("v".into(), props.release.clone());
    vars.insert("version".into(), props.release.clone());
    vars.insert("a".into(), arch.clone());
    vars.insert("arch".into(), arch);
    vars.insert("id".into(), "android".into());
    if !props.sdk.is_empty() {
        vars.insert("sdk".into(), props.sdk.clone());
        vars.insert("version_id".into(), props.sdk.clone());
    }
    if !props.build_id.is_empty() {
        vars.insert("build_id".into(), props.build_id.clone());
    }
    vars.insert("val".into(), display.clone());
    vars.insert("value".into(), display.clone());
    Some((display, vars))
}

/// `host` on Android: manufacturer + model (`Xiaomi 24117RN76G`-style
/// model codes stay as reported; the marketing name is not in props).
/// Falls back to brand, then device codename.
pub fn host() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let model = if !props.model.is_empty() {
        props.model.clone()
    } else if !props.device.is_empty() {
        props.device.clone()
    } else {
        return None;
    };
    let vendor = if !props.manufacturer.is_empty() {
        &props.manufacturer
    } else {
        &props.brand
    };
    let display = if vendor.is_empty() || model.starts_with(vendor.as_str()) {
        model.clone()
    } else {
        format!("{vendor} {model}")
    };
    if !crate::modules::collect_needs_vars() {
        return Some((display, FastMap::new()));
    }
    let mut vars = FastMap::with_capacity(5);
    vars.insert("name".into(), model);
    if !vendor.is_empty() {
        vars.insert("vendor".into(), vendor.clone());
    }
    if !props.device.is_empty() {
        vars.insert("device".into(), props.device.clone());
    }
    if !props.board.is_empty() {
        vars.insert("board".into(), props.board.clone());
    }
    Some((display, vars))
}

/// `board` on Android: the SoC/board codename from props.
pub fn board() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    if props.board.is_empty() {
        return None;
    }
    let mut vars = FastMap::with_capacity(1);
    vars.insert("name".into(), props.board.clone());
    Some((props.board.clone(), vars))
}

/// Termux dpkg status path under `$PREFIX`, when running in Termux.
fn termux_dpkg_status() -> Option<String> {
    let prefix = crate::utils::env_string(c"PREFIX")?;
    if prefix.is_empty() {
        return None;
    }
    Some(format!("{prefix}/var/lib/dpkg/status"))
}

/// Count installed packages in a dpkg status file: one
/// `Status: install ok installed` line per installed package.
pub fn count_dpkg_status(content: &str) -> usize {
    content
        .lines()
        .filter(|line| line.trim() == "Status: install ok installed")
        .count()
}

/// `packages` on Android: Termux packages (dpkg under `$PREFIX`).
/// Outside Termux there is no user package database to count
/// honestly, so the module is empty rather than inventing a number
/// from `/data/app` (not readable without root anyway).
pub fn packages() -> Option<(String, FastMap<String, String>)> {
    let path = termux_dpkg_status()?;
    let content = crate::utils::read_to_string(&path)?;
    let count = count_dpkg_status(&content);
    if count == 0 {
        return None;
    }
    let display = format!("{count} (termux)");
    let mut vars = FastMap::with_capacity(2);
    vars.insert("count".into(), display.clone());
    vars.insert("termux".into(), count.to_string());
    Some((display, vars))
}

/// `initsystem` on Android is always Android init (PID 1); the Linux
/// collector's fallback would claim systemd, which is never true here.
pub fn initsystem() -> Option<(String, FastMap<String, String>)> {
    Some(("init".to_string(), FastMap::new()))
}

#[cfg(test)]
mod tests {
    use super::{AndroidProps, count_dpkg_status, parse_build_prop_into, parse_getprop_line};

    #[test]
    fn parses_build_prop() {
        let mut props = AndroidProps::default();
        parse_build_prop_into(
            "# comment\n\
             ro.product.model=POCO C85\n\
             ro.product.manufacturer=Xiaomi\n\
             ro.product.brand=POCO\n\
             ro.product.device=pond\n\
             ro.product.board=pond\n\
             ro.build.version.release=15\n\
             ro.build.version.sdk=35\n\
             ro.build.id=AP3A.240905.015\n\
             ro.unrelated.thing=ignored\n\
             garbage line without equals\n\
             \n\
             ro.product.model=\n",
            &mut props,
        );
        assert_eq!(props.model, "POCO C85");
        assert_eq!(props.manufacturer, "Xiaomi");
        assert_eq!(props.brand, "POCO");
        assert_eq!(props.device, "pond");
        assert_eq!(props.board, "pond");
        assert_eq!(props.release, "15");
        assert_eq!(props.sdk, "35");
        assert_eq!(props.build_id, "AP3A.240905.015");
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
            parse_getprop_line("[ro.product.model]: [Pixel 8]"),
            Some(("ro.product.model", "Pixel 8"))
        );
        assert_eq!(
            parse_getprop_line("[ro.build.version.sdk]: [34]"),
            Some(("ro.build.version.sdk", "34"))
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
        assert_eq!(count_dpkg_status(""), 0);
    }
}
