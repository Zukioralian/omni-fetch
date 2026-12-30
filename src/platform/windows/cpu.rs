//! CPU name, topology, cache, usage.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use crate::utils;
use crate::utils::{FastMap, FastMapExt as _};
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
    // `~MHz` is a REG_DWORD; reading it as a string always
    // failed the type check in reg_sz, so the freq vars never
    // existed. Fall back to the "@ x.xxGHz" base clock in the
    // processor name when the value is absent or implausible.
    let mhz = reg_dword(
        HKEY_LOCAL_MACHINE,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "~MHz",
    )
    .map(u64::from)
    .filter(|&mhz| (100..=10_000).contains(&mhz))
    .or_else(|| freq_mhz_from_name(&name));
    let mut display = name.clone();
    display.push_str(" (");
    display.push_str(&threads.to_string());
    display.push_str(" threads)");
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(12);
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

/// CPU temperature from the PerfLib "Thermal Zone Information"
/// counterset — fastfetch's non-driver Windows path. This is the
/// ACPI thermal zone (`\_TZ.CPUZ` when present), not a die sensor:
/// on many desktops the counterset is absent or reports a static
/// value, and then this honestly returns `None` (range-checked).
/// fastfetch's other path reads Intel MSRs through the PawnIO kernel
/// driver (installed driver + elevation + an embedded signed module
/// blob); that is not ported. COM WMI `MSAcpi_ThermalZoneTemperature`
/// would need the whole WMI stack and usually admin rights for the
/// same ACPI zone, so PerfLib is the lighter honest source.
/// advapi32 is already linked for the registry; the Perf* entry
/// points are still resolved lazily so nothing extra loads unless
/// cputemp is selected.
pub(super) fn cputemp() -> Collected {
    // Thermal Zone Information counterset.
    const THERMAL_ZONE: Guid = Guid {
        d1: 0x52bc_5412,
        d2: 0xdac2,
        d3: 0x449c,
        d4: [0x8b, 0xc2, 0x96, 0x44, 0x38, 0x88, 0xfe, 0x6b],
    };
    const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
    const PERF_WILDCARD: u32 = 0xFFFF_FFFF;
    const PERF_MULTIPLE_COUNTERS: u32 = 2;

    type Enumerate =
        unsafe extern "system" fn(*const u16, *const Guid, *mut u8, u32, *mut u32) -> u32;
    type OpenQuery = unsafe extern "system" fn(*const u16, *mut Handle) -> u32;
    type CloseQuery = unsafe extern "system" fn(Handle) -> u32;
    type AddCounters = unsafe extern "system" fn(Handle, *mut u8, u32) -> u32;
    type QueryData = unsafe extern "system" fn(Handle, *mut u8, u32, *mut u32) -> u32;

    #[derive(Clone, Copy)]
    struct PerfApi {
        enumerate: Enumerate,
        open: OpenQuery,
        close: CloseQuery,
        add: AddCounters,
        query: QueryData,
    }
    static API: OnceLock<Option<PerfApi>> = OnceLock::new();
    let api = (*API.get_or_init(|| {
        let h = load_lib("advapi32.dll")?;
        Some(PerfApi {
            enumerate: proc_addr(h, b"PerfEnumerateCounterSetInstances\0")?,
            open: proc_addr(h, b"PerfOpenQueryHandle\0")?,
            close: proc_addr(h, b"PerfCloseQueryHandle\0")?,
            add: proc_addr(h, b"PerfAddCounters\0")?,
            query: proc_addr(h, b"PerfQueryCounterData\0")?,
        })
    }))?;

    fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
        buf.get(off..off + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    // Instance names: PERF_INSTANCE_HEADER {Size, InstanceId, name[]}.
    let mut size = 0u32;
    let rc = unsafe { (api.enumerate)(ptr::null(), &THERMAL_ZONE, ptr::null_mut(), 0, &mut size) };
    if rc != ERROR_NOT_ENOUGH_MEMORY || size <= 8 || size > 1 << 20 {
        return None;
    }
    let mut instances: Vec<String> = Vec::new();
    for _ in 0..3 {
        let mut buf = vec![0u8; size as usize];
        let mut got = size;
        let rc = unsafe {
            (api.enumerate)(ptr::null(), &THERMAL_ZONE, buf.as_mut_ptr(), size, &mut got)
        };
        if rc == ERROR_NOT_ENOUGH_MEMORY && got > size && got <= 1 << 20 {
            size = got;
            continue;
        }
        if rc != 0 {
            return None;
        }
        buf.truncate((got as usize).min(buf.len()));
        let mut off = 0usize;
        while off + 8 <= buf.len() {
            let Some(inst_size) = read_u32(&buf, off).map(|v| v as usize) else {
                break;
            };
            if inst_size < 8 || off + inst_size > buf.len() {
                break;
            }
            let name_bytes = &buf[off + 8..off + inst_size];
            let units: Vec<u16> = name_bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|&c| c != 0)
                .collect();
            let name = String::from_utf16_lossy(&units);
            if !name.is_empty() {
                instances.push(name);
            }
            off += inst_size;
        }
        break;
    }
    // Prefer the CPU zone, then any CPU-named zone, then the first.
    let instance = instances
        .iter()
        .find(|n| n.eq_ignore_ascii_case(r"\_TZ.CPUZ"))
        .or_else(|| {
            instances
                .iter()
                .find(|n| n.to_ascii_uppercase().contains("CPU"))
        })
        .or_else(|| instances.first())?
        .clone();
    if instance.encode_utf16().count() >= 64 {
        return None;
    }

    // PERF_COUNTER_IDENTIFIER followed by the instance name.
    #[repr(C)]
    struct CounterIdentifier {
        guid: Guid,
        status: u32,
        size: u32,
        counter_id: u32,
        instance_id: u32,
        index: u32,
        reserved: u32,
        name: [u16; 64],
    }
    let mut ident = CounterIdentifier {
        guid: THERMAL_ZONE,
        status: 0,
        size: size_of::<CounterIdentifier>() as u32,
        counter_id: PERF_WILDCARD,
        instance_id: PERF_WILDCARD,
        index: 0,
        reserved: 0,
        name: [0; 64],
    };
    for (dst, src) in ident.name.iter_mut().zip(instance.encode_utf16()) {
        *dst = src;
    }

    let mut query: Handle = ptr::null_mut();
    if unsafe { (api.open)(ptr::null(), &mut query) } != 0 || query.is_null() {
        return None;
    }
    let celsius = (|| {
        if unsafe {
            (api.add)(
                query,
                (&raw mut ident).cast(),
                size_of::<CounterIdentifier>() as u32,
            )
        } != 0
            || ident.status != 0
        {
            return None;
        }
        let mut size = 0u32;
        let rc = unsafe { (api.query)(query, ptr::null_mut(), 0, &mut size) };
        if rc != ERROR_NOT_ENOUGH_MEMORY || size == 0 || size > 1 << 20 {
            return None;
        }
        let mut buf = Vec::new();
        for _ in 0..3 {
            buf = vec![0u8; size as usize];
            let mut got = size;
            let rc = unsafe { (api.query)(query, buf.as_mut_ptr(), size, &mut got) };
            if rc == ERROR_NOT_ENOUGH_MEMORY && got > size && got <= 1 << 20 {
                size = got;
                continue;
            }
            if rc != 0 {
                return None;
            }
            buf.truncate((got as usize).min(buf.len()));
            break;
        }
        // PERF_DATA_HEADER (48) + PERF_COUNTER_HEADER (16), then
        // PERF_MULTI_COUNTERS {dwSize, dwCounters, ids[]} and one
        // PERF_COUNTER_DATA {dwDataSize, dwSize, data} per counter.
        if read_u32(&buf, 48)? != 0 || read_u32(&buf, 52)? != PERF_MULTIPLE_COUNTERS {
            return None;
        }
        let multi_size = read_u32(&buf, 64)? as usize;
        let counters = read_u32(&buf, 68)? as usize;
        if multi_size < 8 || counters > 64 || 64 + multi_size > buf.len() {
            return None;
        }
        let mut plain: Option<i32> = None; // counter 0: Kelvin
        let mut precise: Option<i32> = None; // counter 3: tenths of Kelvin
        let mut off = 64 + multi_size;
        for i in 0..counters {
            let id = read_u32(&buf, 72 + i * 4)?;
            let data_size = read_u32(&buf, off)? as usize;
            let block_size = read_u32(&buf, off + 4)? as usize;
            if block_size < 8 || off + block_size > buf.len() {
                return None;
            }
            if data_size == 4
                && let Some(raw) = read_u32(&buf, off + 8)
            {
                match id {
                    0 => plain = Some(raw as i32),
                    3 => precise = Some(raw as i32),
                    _ => {}
                }
            }
            off += block_size;
        }
        let from_precise = precise
            .filter(|&v| v != 0)
            .map(|v| v as f64 / 10.0 - 273.15);
        let from_plain = plain.filter(|&v| v != 0).map(|v| v as f64 - 273.15);
        [from_precise, from_plain]
            .into_iter()
            .flatten()
            .find(|c| (-50.0..=150.0).contains(c))
    })();
    unsafe {
        let _ = (api.close)(query);
    }

    let c = celsius?.round() as i64;
    let f = ((c as f64 * 9.0 / 5.0) + 32.0).round() as i64;
    let display = format!("{c}°C");
    let color = if c < 60 {
        "\x1b[32m"
    } else if c <= 80 {
        "\x1b[33m"
    } else {
        "\x1b[31m"
    };
    with_vars(
        display.clone(),
        &[
            ("temp", display.clone()),
            ("t", display),
            ("celsius", c.to_string()),
            ("c", c.to_string()),
            ("fahrenheit", f.to_string()),
            ("f", f.to_string()),
            ("color", color.into()),
            ("reset", "\x1b[0m".into()),
        ],
    )
}

/// Base clock from a processor name: `... @ 3.40GHz` -> 3400,
/// `... @ 800MHz` -> 800. Only the `@` form is trusted; a bare
/// number elsewhere in the name is a model number, not a clock.
fn freq_mhz_from_name(name: &str) -> Option<u64> {
    let rest = name.rsplit('@').next()?.trim();
    if rest.len() == name.len() {
        return None; // no '@' present
    }
    let (number, scale) = if let Some(n) = rest.strip_suffix("GHz") {
        (n.trim(), 1000.0)
    } else {
        (rest.strip_suffix("MHz")?.trim(), 1.0)
    };
    let mhz = (number.parse::<f64>().ok()? * scale).round() as u64;
    (100..=10_000).contains(&mhz).then_some(mhz)
}

#[cfg(test)]
mod tests {
    use super::freq_mhz_from_name;

    #[test]
    fn freq_from_processor_name() {
        assert_eq!(
            freq_mhz_from_name("Intel(R) Core(TM) i7-12700H @ 2.30GHz"),
            Some(2300)
        );
        assert_eq!(freq_mhz_from_name("AMD Ryzen 5 5600 @ 3.5 GHz"), Some(3500));
        assert_eq!(freq_mhz_from_name("ARM Cortex-A78 @ 800MHz"), Some(800));
        assert_eq!(freq_mhz_from_name("Intel Core i5-12400"), None);
        assert_eq!(freq_mhz_from_name("CPU @ 99GHz"), None);
    }
}
