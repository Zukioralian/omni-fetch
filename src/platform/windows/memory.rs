//! RAM, pagefile, SMBIOS DIMM sticks.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use super::smbios::parse_smbios;
use crate::utils;
use std::mem::size_of;

fn mem_status() -> Option<MemoryStatusEx> {
    let mut st = MemoryStatusEx {
        length: size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page: 0,
        avail_page: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended: 0,
    };
    (unsafe { GlobalMemoryStatusEx(&mut st) } != 0 && st.total_phys > 0).then_some(st)
}

pub(super) fn memory() -> Collected {
    let st = mem_status()?;
    let total = st.total_phys;
    let avail = st.avail_phys;
    let used = total.saturating_sub(avail);
    let pct = ((used as u128 * 100 + (total as u128 / 2)) / total as u128) as u64;
    let used_fmt = utils::format_bytes(used);
    let total_fmt = utils::format_bytes(total);
    let free_fmt = utils::format_bytes(avail);
    let display = format!("{used_fmt} / {total_fmt} ({pct}%)");
    if !needs_vars() {
        return display_only(display);
    }
    with_vars(
        display,
        &[
            ("u", used_fmt.clone()),
            ("used", used_fmt),
            ("t", total_fmt.clone()),
            ("total", total_fmt),
            ("f", free_fmt.clone()),
            ("available", free_fmt.clone()),
            ("a", free_fmt.clone()),
            ("free", free_fmt),
            ("p", pct.to_string()),
            ("pct", pct.to_string()),
        ],
    )
}

pub(super) fn swap() -> Collected {
    let st = mem_status()?;
    let total = st.total_page.saturating_sub(st.total_phys);
    if total == 0 {
        return None;
    }
    let avail = st.avail_page.saturating_sub(st.avail_phys);
    let used = total.saturating_sub(avail);
    let pct = ((used as u128 * 100) / total as u128) as u64;
    let used_fmt = utils::format_bytes(used);
    let total_fmt = utils::format_bytes(total);
    let display = format!("{used_fmt} / {total_fmt} ({pct}%)");
    with_vars(
        display,
        &[
            ("used", used_fmt),
            ("total", total_fmt),
            ("pct", pct.to_string()),
        ],
    )
}

pub(super) fn physicalmemory() -> Collected {
    let sticks = parse_smbios()?.memory.as_slice();
    if sticks.is_empty() {
        let total = mem_status()?.total_phys;
        return display_only(format!("RAM ({})", utils::format_bytes(total)));
    }
    let total: u64 = sticks.iter().map(|s| s.size).sum();
    let kind = sticks
        .iter()
        .map(|s| s.kind.as_str())
        .find(|k| *k != "DRAM")
        .unwrap_or("DRAM");
    let speed = sticks.iter().map(|s| s.speed).max().unwrap_or(0);
    let vendor = sticks
        .iter()
        .map(|s| s.vendor.as_str())
        .find(|v| !v.is_empty())
        .unwrap_or("");
    let display = if speed > 0 {
        format!("{kind}-{speed} ({})", utils::format_bytes(total))
    } else {
        format!("{kind} ({})", utils::format_bytes(total))
    };
    with_vars(
        display,
        &[
            ("total", utils::format_bytes(total)),
            ("type", kind.to_string()),
            (
                "speed",
                if speed > 0 {
                    format!("{speed} MT/s")
                } else {
                    String::new()
                },
            ),
            ("vendor", vendor.to_string()),
        ],
    )
}
