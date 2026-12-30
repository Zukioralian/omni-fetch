use super::*;

/// The Android properties omni-fetch reads. Empty string = absent.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct AndroidProps {
    pub model: String,
    pub marketname: String,
    pub manufacturer: String,
    pub brand: String,
    pub device: String,
    pub product_name: String,
    pub board: String,
    pub platform: String,
    pub hardware: String,
    pub boot_hardware: String,
    pub soc_manufacturer: String,
    pub soc_model: String,
    pub chipname: String,
    pub release: String,
    pub sdk: String,
    pub build_id: String,
    pub density: String,
    pub opengles_version: String,
    pub egl: String,
    pub vulkan: String,
    pub locale: String,
    pub dns: [String; 4],
}

impl AndroidProps {
    pub(super) fn set(&mut self, key: &str, value: &str) {
        let slot = match key {
            "ro.product.model" => &mut self.model,
            "ro.product.marketname" => &mut self.marketname,
            "ro.product.manufacturer" => &mut self.manufacturer,
            "ro.product.brand" => &mut self.brand,
            "ro.product.device" => &mut self.device,
            "ro.product.name" => &mut self.product_name,
            "ro.product.board" => &mut self.board,
            "ro.board.platform" => &mut self.platform,
            "ro.hardware" => &mut self.hardware,
            "ro.boot.hardware" => &mut self.boot_hardware,
            "ro.soc.manufacturer" => &mut self.soc_manufacturer,
            "ro.soc.model" => &mut self.soc_model,
            "ro.chipname" => &mut self.chipname,
            "ro.build.version.release" => &mut self.release,
            "ro.build.version.sdk" => &mut self.sdk,
            "ro.build.id" => &mut self.build_id,
            "ro.sf.lcd_density" => &mut self.density,
            "ro.opengles.version" => &mut self.opengles_version,
            "ro.hardware.egl" => &mut self.egl,
            "ro.hardware.vulkan" => &mut self.vulkan,
            "persist.sys.locale" => &mut self.locale,
            "net.dns1" => &mut self.dns[0],
            "net.dns2" => &mut self.dns[1],
            "net.dns3" => &mut self.dns[2],
            "net.dns4" => &mut self.dns[3],
            _ => return,
        };
        // First non-empty value wins: build.prop files are read in
        // partition order and later partitions must not clobber the
        // system values with empties.
        if slot.is_empty() && !value.is_empty() {
            *slot = value.to_string();
        }
    }

    pub(super) fn is_complete(&self) -> bool {
        !self.model.is_empty() && !self.release.is_empty() && !self.sdk.is_empty()
    }

    pub(super) fn platform_name(&self) -> &str {
        if !self.platform.is_empty() {
            &self.platform
        } else if !self.hardware.is_empty() {
            &self.hardware
        } else {
            &self.boot_hardware
        }
    }

    pub(super) fn soc_name(&self) -> Option<String> {
        let model = if !self.soc_model.is_empty() {
            self.soc_model.as_str()
        } else if !self.chipname.is_empty() {
            self.chipname.as_str()
        } else {
            ""
        };
        if model.is_empty() {
            return None;
        }
        let vendor = normalize_soc_vendor(&self.soc_manufacturer);
        if vendor.is_empty()
            || model
                .to_ascii_lowercase()
                .starts_with(&vendor.to_ascii_lowercase())
        {
            Some(model.to_string())
        } else {
            Some(format!("{vendor} {model}"))
        }
    }
}

pub(super) fn normalize_soc_vendor(vendor: &str) -> String {
    match vendor.trim().to_ascii_lowercase().as_str() {
        "mediatek" => "MediaTek".to_string(),
        "qualcomm" => "Qualcomm".to_string(),
        "samsung" => "Samsung".to_string(),
        "hisilicon" => "HiSilicon".to_string(),
        "unisoc" => "Unisoc".to_string(),
        _ => vendor.trim().to_string(),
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
    pub(super) fn __system_property_get(
        name: *const libc::c_char,
        value: *mut libc::c_char,
    ) -> libc::c_int;
}

#[cfg(target_os = "android")]
pub(super) fn system_property(name: &std::ffi::CStr) -> Option<String> {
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
/// (authoritative, reflects runtime overrides), then `getprop` and
/// build.prop files when the core identity properties are missing.
/// Optional properties come from the same property service, so a
/// missing optional value does not justify spawning `getprop` on
/// every run.
pub fn props() -> &'static AndroidProps {
    static CACHE: std::sync::OnceLock<AndroidProps> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut props = AndroidProps::default();
        #[cfg(target_os = "android")]
        for (key, name) in [
            ("ro.product.model", c"ro.product.model"),
            ("ro.product.marketname", c"ro.product.marketname"),
            ("ro.product.manufacturer", c"ro.product.manufacturer"),
            ("ro.product.brand", c"ro.product.brand"),
            ("ro.product.device", c"ro.product.device"),
            ("ro.product.name", c"ro.product.name"),
            ("ro.product.board", c"ro.product.board"),
            ("ro.board.platform", c"ro.board.platform"),
            ("ro.hardware", c"ro.hardware"),
            ("ro.boot.hardware", c"ro.boot.hardware"),
            ("ro.soc.manufacturer", c"ro.soc.manufacturer"),
            ("ro.soc.model", c"ro.soc.model"),
            ("ro.chipname", c"ro.chipname"),
            ("ro.build.version.release", c"ro.build.version.release"),
            ("ro.build.version.sdk", c"ro.build.version.sdk"),
            ("ro.build.id", c"ro.build.id"),
            ("ro.sf.lcd_density", c"ro.sf.lcd_density"),
            ("ro.opengles.version", c"ro.opengles.version"),
            ("ro.hardware.egl", c"ro.hardware.egl"),
            ("ro.hardware.vulkan", c"ro.hardware.vulkan"),
            ("persist.sys.locale", c"persist.sys.locale"),
            ("net.dns1", c"net.dns1"),
            ("net.dns2", c"net.dns2"),
            ("net.dns3", c"net.dns3"),
            ("net.dns4", c"net.dns4"),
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

pub(super) fn vars_if_needed(pairs: Vec<(&str, String)>) -> FastMap<String, String> {
    if !crate::modules::collect_needs_vars() {
        return FastMap::new();
    }
    let mut vars = FastMap::with_capacity(pairs.len());
    for (key, value) in pairs {
        if !value.is_empty() {
            vars.insert(key.to_string(), value);
        }
    }
    vars
}
