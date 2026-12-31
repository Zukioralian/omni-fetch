//! GPU list from the display-adapter registry; no DXGI on the default path.

use super::ffi::*;
use std::path::PathBuf;
use std::sync::LazyLock;

const DISPLAY_CLASS: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// A registry value that is an identifier, not a product name:
/// a braced GUID (`UserModeDriverGUID`) or a device instance
/// path (`PCI\VEN_10DE&DEV_...`, `MatchingDeviceId`). Showing
/// either as the GPU name was the bug; only `DriverDesc` is a
/// name, and even it is checked.
fn is_identifier(value: &str) -> bool {
    let v = value.trim();
    let braced_guid = v.len() == 38
        && v.starts_with('{')
        && v.ends_with('}')
        && v[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    braced_guid
        || v.to_ascii_uppercase().starts_with("PCI\\VEN_")
        || v.to_ascii_uppercase().starts_with("PCI\\")
        || v.contains("VEN_") && v.contains("DEV_")
}

fn usable_gpu_name(value: &str) -> Option<String> {
    let name = value.trim();
    if name.is_empty() || is_identifier(name) {
        None
    } else {
        Some(name.to_owned())
    }
}

fn is_basic_adapter(name: &str) -> bool {
    name.eq_ignore_ascii_case("Microsoft Basic Display Adapter")
        || name.eq_ignore_ascii_case("Microsoft Basic Render Driver")
}

/// Integrated-GPU guess from the name alone (no SetupAPI/DXGI
/// rewrite without a live Windows test): Intel iGPUs, AMD APUs
/// ("Radeon Graphics" without an RX model), and the Microsoft
/// basic adapter are integrated; named discrete cards are not.
fn is_igpu(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if is_basic_adapter(name) {
        return true;
    }
    if lower.contains("intel") {
        return true;
    }
    if lower.contains("amd") || lower.contains("radeon") {
        return !lower.contains("radeon rx")
            && !lower.contains("radeon pro")
            && !lower.contains("firepro");
    }
    false
}

struct GpuEntry {
    name: String,
    provider: String,
    version: Option<String>,
}

fn gpu_entries() -> &'static [GpuEntry] {
    static ENTRIES: LazyLock<Vec<GpuEntry>> = LazyLock::new(enumerate_gpu_entries);
    &ENTRIES
}

fn enumerate_gpu_entries() -> Vec<GpuEntry> {
    let mut entries: Vec<GpuEntry> = Vec::new();
    for sub in enum_subkeys(HKEY_LOCAL_MACHINE, DISPLAY_CLASS) {
        if sub.is_empty() || !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = format!("{DISPLAY_CLASS}\\{sub}");
        let Some(key) = reg_open(HKEY_LOCAL_MACHINE, &path) else {
            continue;
        };
        let name = reg_sz_key(key, "DriverDesc").and_then(|n| usable_gpu_name(&n));
        let provider = reg_sz_key(key, "ProviderName").unwrap_or_default();
        let version = reg_sz_key(key, "DriverVersion");
        reg_close(key);
        let Some(name) = name else {
            continue;
        };
        if !entries.iter().any(|e| e.name == name) {
            entries.push(GpuEntry {
                name,
                provider,
                version,
            });
        }
    }
    // The basic adapter is a fallback driver, not a second GPU:
    // drop it whenever a real adapter is present, regardless of
    // registry order (it used to survive when listed first).
    if entries.iter().any(|e| !is_basic_adapter(&e.name)) {
        entries.retain(|e| !is_basic_adapter(&e.name));
    }
    entries
}

pub(super) fn gpu(hide_igpu: bool, hide_dgpu: bool) -> Collected {
    let names: Vec<&str> = gpu_entries()
        .iter()
        .filter(|e| {
            let igpu = is_igpu(&e.name);
            !(igpu && hide_igpu) && !(!igpu && hide_dgpu)
        })
        .map(|e| e.name.as_str())
        .collect();
    if names.is_empty() {
        return None;
    }
    let display = names.join(", ");
    with_vars(display.clone(), &[("name", display)])
}

pub(super) fn gpudriver() -> Collected {
    // Same entry selection as gpu(): the driver of a real
    // adapter, not whichever class key enumerates first.
    let entry = gpu_entries().iter().find(|e| e.version.is_some())?;
    let version = entry.version.as_deref()?;
    let provider = entry.provider.trim();
    let display = if provider.is_empty() || is_identifier(provider) {
        version.to_owned()
    } else {
        format!("{provider} {version}")
    };
    display_only(display)
}

pub(super) fn vulkan() -> Collected {
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    let dll = sys.join(r"System32\vulkan-1.dll");
    if dll.is_file() {
        display_only("Vulkan".into())
    } else {
        None
    }
}

pub(super) fn opengl() -> Collected {
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    let dll = sys.join(r"System32\opengl32.dll");
    if dll.is_file() {
        display_only("OpenGL".into())
    } else {
        None
    }
}

pub(super) fn opencl() -> Collected {
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    let dll = sys.join(r"System32\OpenCL.dll");
    if dll.is_file() {
        display_only("OpenCL".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{is_igpu, usable_gpu_name};

    #[test]
    fn identifiers_are_not_gpu_names() {
        assert_eq!(
            usable_gpu_name("{4d36e968-e325-11ce-bfc1-08002be10318}"),
            None
        );
        assert_eq!(usable_gpu_name("PCI\\VEN_10DE&DEV_2684"), None);
        assert_eq!(usable_gpu_name(""), None);
        assert_eq!(
            usable_gpu_name("NVIDIA GeForce RTX 4070").as_deref(),
            Some("NVIDIA GeForce RTX 4070")
        );
    }

    #[test]
    fn igpu_classification_by_name() {
        assert!(is_igpu("Intel(R) Iris(R) Xe Graphics"));
        assert!(is_igpu("AMD Radeon Graphics"));
        assert!(is_igpu("Microsoft Basic Display Adapter"));
        assert!(!is_igpu("AMD Radeon RX 7800 XT"));
        assert!(!is_igpu("NVIDIA GeForce RTX 4070"));
    }
}
