//! Battery, AC adapter, power plan.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::mem::MaybeUninit;

pub(super) fn battery() -> Collected {
    let mut st = MaybeUninit::<SystemPowerStatus>::uninit();
    if unsafe { GetSystemPowerStatus(st.as_mut_ptr()) } == 0 {
        return None;
    }
    let st = unsafe { st.assume_init() };
    if st.battery_flag == 128 || st.battery_percent == 255 {
        return None;
    }
    let pct = st.battery_percent as u64;
    let status = if st.ac_line == 1 {
        "Charging"
    } else {
        "Discharging"
    };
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

pub(super) fn powerprofile() -> Collected {
    let scheme = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes",
        "ActivePowerScheme",
    )
    .or_else(|| {
        reg_sz(
            HKEY_CURRENT_USER,
            r"Control Panel\PowerCfg",
            "CurrentPowerPolicy",
        )
    })?;
    let label = match scheme.to_ascii_lowercase().as_str() {
        "381b4222-f694-41f0-9685-ff5bb260df2e" => "Balanced",
        "a1841308-3541-4fab-bc81-f71556f20b4a" => "Power saver",
        "8c5e7cfa-e8a3-4f4e-a109-431b95b7223e" | "e9a42b02-d5df-448d-aa00-03f14749eb61" => {
            "High performance"
        }
        "ded574b5-45a0-4f42-8737-46345c09c238" => "Ultimate performance",
        _ => return display_only(scheme),
    };
    display_only(label.into())
}
