//! GPU list from the display-adapter registry; no DXGI on the default path.

use super::ffi::*;
use std::path::PathBuf;

fn gpu_registry() -> Vec<(String, bool)> {
    let class = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let mut gpus = Vec::new();
    for sub in enum_subkeys(HKEY_LOCAL_MACHINE, class) {
        if !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = format!("{class}\\{sub}");
        let Some(key) = reg_open(HKEY_LOCAL_MACHINE, &path) else {
            continue;
        };
        let name = reg_sz_key(key, "DriverDesc")
            .or_else(|| reg_sz_key(key, "UserModeDriverGUID"))
            .or_else(|| reg_sz_key(key, "MatchingDeviceId"));
        let provider = reg_sz_key(key, "ProviderName").unwrap_or_default();
        reg_close(key);
        let Some(name) = name else {
            continue;
        };
        if name.eq_ignore_ascii_case("Microsoft Basic Display Adapter")
            && gpus.iter().any(|(n, _)| n != &name)
        {
            continue;
        }
        let igpu = name.to_ascii_lowercase().contains("intel")
            || (name.to_ascii_lowercase().contains("amd")
                && name.to_ascii_lowercase().contains("graphics")
                && !name.to_ascii_lowercase().contains("radeon rx"));
        let _ = provider;
        if !gpus.iter().any(|(n, _)| n == &name) {
            gpus.push((name, igpu));
        }
    }
    gpus
}

pub(super) fn gpu(hide_igpu: bool, hide_dgpu: bool) -> Collected {
    let names: Vec<String> = gpu_registry()
        .into_iter()
        .filter(|(_, igpu)| {
            if *igpu && hide_igpu {
                return false;
            }
            if !*igpu && hide_dgpu {
                return false;
            }
            true
        })
        .map(|(n, _)| n)
        .collect();
    if names.is_empty() {
        return None;
    }
    let display = names.join(", ");
    with_vars(display.clone(), &[("name", display)])
}

pub(super) fn gpudriver() -> Collected {
    let class = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    for sub in enum_subkeys(HKEY_LOCAL_MACHINE, class) {
        if !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = format!("{class}\\{sub}");
        if let Some(key) = reg_open(HKEY_LOCAL_MACHINE, &path) {
            let ver = reg_sz_key(key, "DriverVersion");
            let prov = reg_sz_key(key, "ProviderName");
            reg_close(key);
            if let Some(ver) = ver {
                let display = match prov {
                    Some(p) => format!("{p} {ver}"),
                    None => ver,
                };
                return display_only(display);
            }
        }
    }
    None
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
