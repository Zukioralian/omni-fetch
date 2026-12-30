//! OS, host, packages, uptime, users, security.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use super::process::process_rows;
use super::smbios::parse_smbios;
use crate::utils::{FastMap, FastMapExt as _};
use std::fs;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};

pub(super) fn os() -> Collected {
    let ver = nt_version();
    let product_from_registry = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "ProductName",
    )
    .filter(|s| !s.is_empty());
    let product = product_from_registry
        .clone()
        .map(|name| corrected_product_name(&name, ver.build))
        .unwrap_or_else(|| windows_product_name(&ver).to_string());
    let display_version = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "DisplayVersion",
    )
    .or_else(|| {
        reg_sz(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "ReleaseId",
        )
    })
    .unwrap_or_default();
    let edition = if product_from_registry.is_some() {
        String::new()
    } else {
        reg_sz(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "EditionID",
        )
        .unwrap_or_default()
    };
    let arch = arch_name();
    let mut display = product.clone();
    if !display_version.is_empty() {
        display.push(' ');
        display.push_str(&display_version);
    }
    if !edition.is_empty() && !display.contains(&edition) {
        display.push(' ');
        display.push('(');
        display.push_str(&edition);
        display.push(')');
    }
    display.push_str(" [");
    display.push_str(arch);
    display.push(']');
    let version = if display_version.is_empty() {
        format!("{}.{}.{}", ver.major, ver.minor, ver.build)
    } else {
        display_version.clone()
    };
    with_vars(
        display,
        &[
            ("n", product.to_string()),
            ("name", product.to_string()),
            ("v", version.clone()),
            ("version", version.clone()),
            ("a", arch.to_string()),
            ("arch", arch.to_string()),
            ("id", "windows".into()),
            (
                "version_id",
                format!("{}.{}.{}", ver.major, ver.minor, ver.build),
            ),
            ("codename", display_version),
            ("build_id", ver.build.to_string()),
        ],
    )
}

pub(super) fn kernel() -> Collected {
    let ver = nt_version();
    let release = format!("{}.{}.{}", ver.major, ver.minor, ver.build);
    with_vars(release.clone(), &[("release", release)])
}

pub(super) fn host() -> Collected {
    let smbios = parse_smbios();
    let product = smbios
        .and_then(|s| s.sys_product.clone())
        .or_else(|| {
            reg_sz(
                HKEY_LOCAL_MACHINE,
                r"SYSTEM\CurrentControlSet\Control\SystemInformation",
                "SystemProductName",
            )
        })
        .unwrap_or_else(|| "PC".into());
    let vendor = smbios
        .and_then(|s| s.sys_vendor.clone())
        .unwrap_or_default();
    let version = smbios
        .and_then(|s| s.sys_version.clone())
        .unwrap_or_default();
    let serial = if needs_vars() {
        smbios
            .and_then(|s| s.sys_serial.clone())
            .unwrap_or_default()
    } else {
        String::new()
    };
    if !needs_vars() {
        return display_only(product);
    }
    let mut pairs = vec![
        ("name", product.clone()),
        ("version", version),
        ("vendor", vendor),
        ("family", product.clone()),
        ("sku", product.clone()),
    ];
    if !serial.is_empty() {
        pairs.push(("serial", serial));
    }
    with_vars(product, &pairs)
}

pub(super) fn board() -> Collected {
    let smbios = parse_smbios()?;
    let name = smbios
        .board_product
        .clone()
        .or_else(|| smbios.sys_product.clone())?;
    with_vars(
        name.clone(),
        &[
            ("name", name),
            ("vendor", smbios.board_vendor.clone().unwrap_or_default()),
            ("version", smbios.board_version.clone().unwrap_or_default()),
        ],
    )
}

pub(super) fn bios() -> Collected {
    let smbios = parse_smbios()?;
    let vendor = smbios.bios_vendor.clone().unwrap_or_else(|| "BIOS".into());
    let version = smbios.bios_version.clone().unwrap_or_default();
    let date = smbios.bios_date.clone().unwrap_or_default();
    let display = if version.is_empty() {
        vendor.clone()
    } else if date.is_empty() {
        format!("{vendor} {version}")
    } else {
        format!("{vendor} {version} ({date})")
    };
    with_vars(
        display,
        &[
            ("vendor", vendor),
            ("version", version.clone()),
            ("date", date),
            ("firmware", version),
        ],
    )
}

pub(super) fn chassis() -> Collected {
    // No SMBIOS chassis record means unknown, not "Desktop":
    // laptops without the record were misreported as desktops.
    let name = parse_smbios().and_then(|s| s.chassis.clone())?;
    with_vars(
        name.clone(),
        &[
            ("type", name),
            (
                "vendor",
                parse_smbios()
                    .and_then(|s| s.sys_vendor.clone())
                    .unwrap_or_default(),
            ),
            ("version", String::new()),
        ],
    )
}

pub(super) fn tpm() -> Collected {
    if reg_open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services\TPM").is_some() {
        // The service key proves a TPM driver is registered, not its
        // spec version; claiming 2.0 for a 1.2 part was a guess.
        display_only("TPM".into())
    } else {
        None
    }
}

pub(super) fn uptime() -> Collected {
    let ms = unsafe { GetTickCount64() };
    let secs = ms / 1000;
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    let display = if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m {s}s")
    };
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(13);
    vars.insert("uptime".into(), display.clone());
    vars.insert("days".into(), days.to_string());
    vars.insert("d".into(), days.to_string());
    vars.insert("hours".into(), hours.to_string());
    vars.insert("h".into(), hours.to_string());
    vars.insert("minutes".into(), mins.to_string());
    vars.insert("mins".into(), mins.to_string());
    vars.insert("m".into(), mins.to_string());
    vars.insert("seconds".into(), s.to_string());
    vars.insert("secs".into(), s.to_string());
    vars.insert("s".into(), s.to_string());
    vars.insert("total_secs".into(), secs.to_string());
    Some((display, vars))
}

pub(super) fn processes() -> Collected {
    let rows = process_rows();
    if rows.is_empty() {
        return None;
    }
    let procs = rows.len();
    let threads: u64 = rows.iter().map(|r| r.threads as u64).sum();
    with_vars(
        procs.to_string(),
        &[
            ("count", procs.to_string()),
            ("threads", threads.to_string()),
        ],
    )
}

fn count_dirs(path: &Path) -> usize {
    fs::read_dir(path)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter(|e| {
                    let name = e.file_name();
                    let n = name.to_string_lossy();
                    n != "." && n != ".."
                })
                .count()
        })
        .unwrap_or(0)
}

pub(crate) fn packages() -> Collected {
    let mut parts = Vec::new();
    let mut push = |count: usize, manager: &str| {
        if count == 0 {
            return;
        }
        parts.push(format!("{count} ({manager})"));
    };
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let winget = PathBuf::from(&local).join(r"Microsoft\WinGet\Packages");
        push(count_dirs(&winget), "winget");
        let store = PathBuf::from(&local).join("Packages");
        let store_n = count_dirs(&store);
        if store_n > 0 {
            push(store_n, "store");
        }
    }
    let choco = Path::new(r"C:\ProgramData\chocolatey\lib");
    push(count_dirs(choco), "choco");
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let scoop = PathBuf::from(&home).join(r"scoop\apps");
        push(count_dirs(&scoop), "scoop");
    }
    for msys in [
        Path::new(r"C:\msys64\var\lib\pacman\local"),
        Path::new(r"C:\msys32\var\lib\pacman\local"),
    ] {
        let n = count_dirs(msys);
        if n > 0 {
            push(n, "msys2");
            break;
        }
    }
    if parts.is_empty() {
        return None;
    }
    let display = parts.join(", ");
    with_vars(display.clone(), &[("count", display)])
}

pub(super) fn datetime() -> Collected {
    let mut st = MaybeUninit::<SystemTime>::uninit();
    unsafe { GetLocalTime(st.as_mut_ptr()) };
    let st = unsafe { st.assume_init() };
    let s = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    );
    with_vars(s.clone(), &[("datetime", s)])
}

pub(super) fn locale() -> Collected {
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 1 {
        return None;
    }
    let s = from_wide(&buf);
    with_vars(s.clone(), &[("locale", s)])
}

pub(super) fn users() -> Collected {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    let name = from_wide(&buf);
    if name.is_empty() {
        None
    } else {
        display_only(name)
    }
}

pub(super) fn version() -> Collected {
    let v = env!("CARGO_PKG_VERSION").to_string();
    with_vars(v.clone(), &[("version", v)])
}

pub(super) fn bootmgr() -> Collected {
    // The firmware type does not change the boot manager's name,
    // and a failed GetFirmwareType does not prove legacy BIOS,
    // so no "(BIOS)" suffix is guessed here.
    display_only("Windows Boot Manager".into())
}

pub(super) fn security() -> Collected {
    let disabled = reg_open(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows Defender\Real-Time Protection",
    )
    .and_then(|key| {
        let v = reg_dword_key(key, "DisableRealtimeMonitoring");
        reg_close(key);
        v
    });
    display_only(if disabled == Some(1) {
        "Windows Defender (realtime off)".into()
    } else {
        "Windows Defender".into()
    })
}

/// The registry `ProductName` still says "Windows 10 ..." on
/// Windows 11 (Microsoft never updated the string); the build
/// number is the discriminator: 22000+ is Windows 11. Server
/// product names ("Windows Server 2022") carry no "Windows 10"
/// and pass through untouched, as does a real Windows 10 build.
fn corrected_product_name(product: &str, build: u32) -> String {
    if build >= 22000 {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::corrected_product_name;

    #[test]
    fn product_name_follows_build_not_registry_string() {
        assert_eq!(
            corrected_product_name("Windows 10 Pro", 26100),
            "Windows 11 Pro"
        );
        assert_eq!(
            corrected_product_name("Windows 10 Home", 22000),
            "Windows 11 Home"
        );
        assert_eq!(
            corrected_product_name("Windows 10 Pro", 19045),
            "Windows 10 Pro"
        );
        assert_eq!(
            corrected_product_name("Windows Server 2025 Datacenter", 26100),
            "Windows Server 2025 Datacenter"
        );
        assert_eq!(
            corrected_product_name("Windows 11 Pro", 26100),
            "Windows 11 Pro"
        );
    }
}
