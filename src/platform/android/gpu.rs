use super::*;

/// A driver property is a short token (`mali`, `adreno`, ...).
/// Anything with spaces, slashes or other punctuation is not a
/// driver name and must not be capitalised into one.
pub(super) fn usable_driver_token(driver: &str) -> bool {
    !driver.is_empty()
        && driver.len() <= 32
        && driver
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(super) fn gpu_driver_name(props: &AndroidProps) -> Option<String> {
    for candidate in [&props.vulkan, &props.egl] {
        let driver = candidate.trim().to_ascii_lowercase();
        // `meow` is Xiaomi's EGL wrapper, not the GPU driver name.
        if driver != "meow" && usable_driver_token(&driver) {
            return Some(driver);
        }
    }
    // Vendor libraries are visible even when a property is absent.
    #[cfg(unix)]
    for (driver, paths) in [
        (
            "mali",
            &[
                "/vendor/lib64/egl/libGLES_mali.so",
                "/vendor/lib64/hw/vulkan.mali.so",
            ][..],
        ),
        (
            "adreno",
            &[
                "/vendor/lib64/egl/libGLESv2_adreno.so",
                "/vendor/lib64/hw/vulkan.adreno.so",
            ][..],
        ),
        (
            "powervr",
            &[
                "/vendor/lib64/egl/libGLESv2_POWERVR.so",
                "/vendor/lib64/hw/vulkan.powervr.so",
            ][..],
        ),
    ] {
        if paths
            .iter()
            .any(|path| crate::utils::exists_bytes(path.as_bytes()))
        {
            return Some(driver.to_string());
        }
    }
    None
}

pub(super) fn gpu_display_name(driver: &str) -> String {
    match driver {
        "mali" => "ARM Mali".to_string(),
        "adreno" => "Qualcomm Adreno".to_string(),
        "powervr" | "img" => "Imagination PowerVR".to_string(),
        "xclipse" => "Samsung Xclipse".to_string(),
        "mali-g" => "ARM Mali-G".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

pub(super) fn gpu_short_name(driver: &str) -> String {
    match driver {
        "mali" => "Mali".to_string(),
        "adreno" => "Adreno".to_string(),
        "powervr" | "img" => "PowerVR".to_string(),
        "xclipse" => "Xclipse".to_string(),
        _ => gpu_display_name(driver),
    }
}

/// `gpu` on Android from the Vulkan/EGL driver properties. No exact
/// silicon model is claimed: the properties only prove the family.
pub fn gpu_with_options(
    hide_integrated: bool,
    _hide_discrete: bool,
) -> Option<(String, FastMap<String, String>)> {
    if hide_integrated {
        return None;
    }
    let driver = gpu_driver_name(props())?;
    let name = gpu_display_name(&driver);
    let vars = vars_if_needed(vec![
        ("name", name.clone()),
        ("type", "Integrated".to_string()),
        ("driver", driver),
    ]);
    Some((name, vars))
}

pub fn gpu() -> Option<(String, FastMap<String, String>)> {
    gpu_with_options(false, false)
}

pub fn gpudriver() -> Option<(String, FastMap<String, String>)> {
    let driver = gpu_driver_name(props())?;
    let vars = vars_if_needed(vec![("driver", driver.clone())]);
    Some((driver, vars))
}

pub fn vulkan() -> Option<(String, FastMap<String, String>)> {
    if props().vulkan.trim().is_empty() {
        return None;
    }
    let driver = gpu_driver_name(props())?;
    let name = gpu_short_name(&driver);
    let vars = vars_if_needed(vec![("drivers", name.clone()), ("count", "1".to_string())]);
    Some((name, vars))
}

/// Decode `ro.opengles.version`: major in the high 16 bits, minor in
/// the low 16 (`196610` is OpenGL ES 3.2).
pub fn decode_opengles_version(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let value = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .or_else(|| raw.parse::<u32>().ok())?;
    let major = value >> 16;
    let minor = value & 0xffff;
    if major == 0 || major > 10 || minor > 99 {
        return None;
    }
    Some(format!("{major}.{minor}"))
}

pub fn opengl() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let version = decode_opengles_version(&props.opengles_version)?;
    let renderer = gpu_driver_name(props).map(|driver| gpu_short_name(&driver));
    let display = match &renderer {
        Some(renderer) => format!("OpenGL ES {version} ({renderer})"),
        None => format!("OpenGL ES {version}"),
    };
    let vars = vars_if_needed(vec![
        ("drivers", renderer.clone().unwrap_or_default()),
        (
            "count",
            if renderer.is_some() { "1" } else { "0" }.to_string(),
        ),
        ("version", version),
        ("renderer", renderer.unwrap_or_default()),
    ]);
    Some((display, vars))
}
