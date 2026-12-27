//! HID class devices and Bluetooth via SetupAPI (lazy, not default table).

use super::ffi::*;

pub(super) fn hid_class(guid: &str) -> Collected {
    let path = format!(r"SYSTEM\CurrentControlSet\Control\Class\{guid}");
    let mut names = Vec::new();
    for sub in enum_subkeys(HKEY_LOCAL_MACHINE, &path) {
        if !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let full = format!("{path}\\{sub}");
        if let Some(key) = reg_open(HKEY_LOCAL_MACHINE, &full) {
            if let Some(n) = reg_sz_key(key, "DriverDesc")
                && !n.to_ascii_lowercase().contains("hid-compliant")
                && !names.contains(&n)
            {
                names.push(n);
            }
            reg_close(key);
        }
    }
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn bluetooth() -> Collected {
    if hid_class("{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}").is_some() {
        display_only("On".into())
    } else {
        None
    }
}

pub(super) fn bluetoothradio() -> Collected {
    hid_class("{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}")
}
