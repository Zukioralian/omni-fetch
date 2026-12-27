//! CPU name, topology, cache, usage.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use crate::utils;
use std::collections::HashMap;
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

pub(super) fn cpu() -> Collected {
    let name = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
    .unwrap_or_else(|| "CPU".into());
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let (cores, threads) = cpu_topology();
    let mhz = reg_sz(
        HKEY_LOCAL_MACHINE,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "~MHz",
    )
    .and_then(|s| s.parse::<u64>().ok());
    let mut display = name.clone();
    display.push_str(" (");
    display.push_str(&threads.to_string());
    display.push_str(" threads)");
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = HashMap::with_capacity(12);
    vars.insert("name".into(), name.clone());
    vars.insert("n".into(), name);
    vars.insert("cores".into(), threads.to_string());
    vars.insert("c".into(), threads.to_string());
    vars.insert("lcores".into(), threads.to_string());
    vars.insert("pcores".into(), cores.to_string());
    vars.insert("layout".into(), format!("{cores}c/{threads}t"));
    if let Some(mhz_val) = mhz {
        let freq = format!("{mhz_val} MHz");
        vars.insert("f".into(), freq.clone());
        vars.insert("freq".into(), freq);
        vars.insert("mhz".into(), mhz_val.to_string());
    }
    Some((display, vars))
}

fn cpu_topology() -> (usize, usize) {
    static CACHE: OnceLock<(usize, usize)> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut len = 0u32;
        unsafe { GetLogicalProcessorInformation(ptr::null_mut(), &mut len) };
        if len == 0 {
            let mut info = MaybeUninit::<SystemInfo>::uninit();
            unsafe { GetNativeSystemInfo(info.as_mut_ptr()) };
            let n = unsafe { info.assume_init() }.num_processors.max(1) as usize;
            return (n, n);
        }
        let count = (len as usize) / size_of::<SystemLogicalProcessorInformation>();
        let mut buf = vec![
            SystemLogicalProcessorInformation {
                processor_mask: 0,
                relationship: 0,
                _pad: 0,
                data: [0; 16],
            };
            count.max(1)
        ];
        let mut got = (buf.len() * size_of::<SystemLogicalProcessorInformation>()) as u32;
        if unsafe { GetLogicalProcessorInformation(buf.as_mut_ptr(), &mut got) } == 0 {
            let mut info = MaybeUninit::<SystemInfo>::uninit();
            unsafe { GetNativeSystemInfo(info.as_mut_ptr()) };
            let n = unsafe { info.assume_init() }.num_processors.max(1) as usize;
            return (n, n);
        }
        let n = (got as usize) / size_of::<SystemLogicalProcessorInformation>();
        let mut cores = 0usize;
        let mut threads = 0usize;
        for item in &buf[..n] {
            if item.relationship == RelationProcessorCore {
                cores += 1;
                threads += item.processor_mask.count_ones() as usize;
            }
        }
        if threads == 0 {
            let mut info = MaybeUninit::<SystemInfo>::uninit();
            unsafe { GetNativeSystemInfo(info.as_mut_ptr()) };
            let n = unsafe { info.assume_init() }.num_processors.max(1) as usize;
            (n, n)
        } else {
            (cores.max(1), threads)
        }
    })
}

pub(super) fn cpucache() -> Collected {
    let mut len = 0u32;
    unsafe { GetLogicalProcessorInformation(ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let count = (len as usize) / size_of::<SystemLogicalProcessorInformation>();
    let mut buf = vec![
        SystemLogicalProcessorInformation {
            processor_mask: 0,
            relationship: 0,
            _pad: 0,
            data: [0; 16],
        };
        count.max(1)
    ];
    let mut got = (buf.len() * size_of::<SystemLogicalProcessorInformation>()) as u32;
    if unsafe { GetLogicalProcessorInformation(buf.as_mut_ptr(), &mut got) } == 0 {
        return None;
    }
    let n = (got as usize) / size_of::<SystemLogicalProcessorInformation>();
    let mut l1 = 0u64;
    let mut l2 = 0u64;
    let mut l3 = 0u64;
    for item in &buf[..n] {
        if item.relationship != RelationCache {
            continue;
        }
        let cache = unsafe { ptr::read_unaligned(item.data.as_ptr() as *const CacheDescriptor) };
        match cache.level {
            1 => l1 = l1.max(cache.size as u64),
            2 => l2 = l2.max(cache.size as u64),
            3 => l3 = l3.max(cache.size as u64),
            _ => {}
        }
        let _ = cache.kind;
        let _ = CacheUnified;
        let _ = CacheInstruction;
        let _ = CacheData;
    }
    if l1 == 0 && l2 == 0 && l3 == 0 {
        return None;
    }
    let mut parts = Vec::new();
    if l1 > 0 {
        parts.push(format!("L1: {}", utils::format_bytes(l1)));
    }
    if l2 > 0 {
        parts.push(format!("L2: {}", utils::format_bytes(l2)));
    }
    if l3 > 0 {
        parts.push(format!("L3: {}", utils::format_bytes(l3)));
    }
    let display = parts.join(", ");
    with_vars(
        display,
        &[
            ("l1", utils::format_bytes(l1)),
            ("l2", utils::format_bytes(l2)),
            ("l3", utils::format_bytes(l3)),
        ],
    )
}

fn filetime_u64(ft: Filetime) -> u64 {
    ((ft.hi as u64) << 32) | ft.lo as u64
}

pub(super) fn cpuusage() -> Collected {
    let read = || {
        let mut idle = Filetime { lo: 0, hi: 0 };
        let mut kernel = Filetime { lo: 0, hi: 0 };
        let mut user = Filetime { lo: 0, hi: 0 };
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        Some((filetime_u64(idle), filetime_u64(kernel), filetime_u64(user)))
    };
    let (i0, k0, u0) = read()?;
    std::thread::sleep(Duration::from_millis(50));
    let (i1, k1, u1) = read()?;
    let idle = i1.saturating_sub(i0);
    let kernel = k1.saturating_sub(k0);
    let user = u1.saturating_sub(u0);
    let total = kernel.saturating_add(user);
    if total == 0 {
        return None;
    }
    // kernel includes idle time
    let busy = total.saturating_sub(idle);
    let pct = ((busy as u128 * 100) / total as u128) as u64;
    let display = format!("~{pct}%");
    with_vars(
        display,
        &[
            ("pct", pct.to_string()),
            ("p", pct.to_string()),
            ("usage", pct.to_string()),
        ],
    )
}
