//! Battery, AC adapter, power plan.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::mem::MaybeUninit;

/// Battery status from `SYSTEM_POWER_STATUS` fields.
/// `BatteryFlag` bit 3 (8) is charging, 128 is no battery, 255
/// unknown. AC connected alone does not mean charging: a full
/// laptop on AC reported "Charging" forever.
fn battery_status(ac_line: u8, battery_flag: u8, percent: u8) -> Option<&'static str> {
    if battery_flag == 128 || battery_flag == 255 || percent == 255 {
        return None; // no battery / unknown
    }
    Some(if battery_flag & 8 != 0 {
        "Charging"
    } else if ac_line == 1 && percent >= 100 {
        "Full"
    } else if ac_line == 1 {
        "Not charging"
    } else if ac_line == 0 {
        "Discharging"
    } else {
        "Unknown"
    })
}

pub(super) fn battery() -> Collected {
    let mut st = MaybeUninit::<SystemPowerStatus>::uninit();
    if unsafe { GetSystemPowerStatus(st.as_mut_ptr()) } == 0 {
        return None;
    }
    let st = unsafe { st.assume_init() };
    let status = battery_status(st.ac_line, st.battery_flag, st.battery_percent)?;
    let pct = (st.battery_percent as u64).min(100);
    let display = format!("{pct}% [{status}]");
    with_vars(
        display,
        &[("pct", pct.to_string()), ("status", status.into())],
    )
}

pub(super) fn poweradapter() -> Collected {
    let mut st = MaybeUninit::<SystemPowerStatus>::uninit();
    if unsafe { GetSystemPowerStatus(st.as_mut_ptr()) } == 0 {
        return None;
    }
    let st = unsafe { st.assume_init() };
    let s = match st.ac_line {
        0 => "Disconnected",
        1 => "Connected",
        _ => return None,
    };
    display_only(s.into())
}

/// Label for a power scheme GUID. The registry value is
/// braced (`{381b4222-...}`); matching it against bare GUIDs
/// never hit, so the row showed the raw GUID. The Ultimate
/// Performance GUID (e9a42b02) was also mapped to High
/// performance.
fn power_scheme_label(scheme: &str) -> Option<&'static str> {
    let guid = scheme
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_ascii_lowercase();
    Some(match guid.as_str() {
        "381b4222-f694-41f0-9685-ff5bb260df2e" => "Balanced",
        "a1841308-3541-4fab-bc81-f71556f20b4a" => "Power saver",
        "8c5e7cfa-e8a3-4f4e-a109-431b95b7223e" => "High performance",
        "e9a42b02-d5df-448d-aa00-03f14749eb61" | "ded574b5-45a0-4f42-8737-46345c09c238" => {
            "Ultimate performance"
        }
        _ => return None,
    })
}

pub(super) fn powerprofile() -> Collected {
    // The HKCU CurrentPowerPolicy fallback was a legacy numeric
    // index ("0", "1"), not a scheme name; it is not shown.
    let scheme = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes",
        "ActivePowerScheme",
    )?;
    if let Some(label) = power_scheme_label(&scheme) {
        return display_only(label.into());
    }
    // Custom scheme: its FriendlyName, unless it is a resource
    // reference ("@%SystemRoot%\..., -123") we cannot resolve.
    let guid = scheme.trim().trim_start_matches('{').trim_end_matches('}');
    let friendly = reg_sz(
        HKEY_LOCAL_MACHINE,
        &format!(r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes\{{{guid}}}"),
        "FriendlyName",
    )
    .filter(|name| !name.starts_with('@'));
    display_only(friendly.unwrap_or_else(|| "Custom".into()))
}

#[cfg(test)]
mod tests {
    use super::{battery_status, power_scheme_label};

    #[test]
    fn battery_status_uses_charging_flag_not_ac() {
        assert_eq!(battery_status(1, 8, 55), Some("Charging"));
        assert_eq!(battery_status(1, 1, 100), Some("Full"));
        assert_eq!(battery_status(1, 1, 80), Some("Not charging"));
        assert_eq!(battery_status(0, 1, 80), Some("Discharging"));
        assert_eq!(battery_status(1, 128, 255), None);
        assert_eq!(battery_status(0, 255, 255), None);
    }

    #[test]
    fn power_scheme_guids_are_braced_in_registry() {
        assert_eq!(
            power_scheme_label("{381b4222-f694-41f0-9685-ff5bb260df2e}"),
            Some("Balanced")
        );
        assert_eq!(
            power_scheme_label("{E9A42B02-D5DF-448D-AA00-03F14749EB61}"),
            Some("Ultimate performance")
        );
        assert_eq!(
            power_scheme_label("8c5e7cfa-e8a3-4f4e-a109-431b95b7223e"),
            Some("High performance")
        );
        assert_eq!(
            power_scheme_label("{11111111-2222-3333-4444-555555555555}"),
            None
        );
        assert_eq!(power_scheme_label("0"), None);
    }
}
