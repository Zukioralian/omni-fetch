//! Display size, resolution, monitor EDID-ish registry data.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::LazyLock;

fn user32() -> Option<Handle> {
    static H: LazyLock<Option<LibHandle>> =
        LazyLock::new(|| load_lib("user32.dll").map(LibHandle::from_raw));
    H.map(LibHandle::as_raw)
}

pub(super) fn display() -> Collected {
    resolution()
}

pub(super) fn resolution() -> Collected {
    static RESOLUTION: LazyLock<Option<String>> = LazyLock::new(query_resolution);
    display_only(RESOLUTION.as_ref()?.clone())
}

fn query_resolution() -> Option<String> {
    type EnumFn = unsafe extern "system" fn(*const u16, u32, *mut DevModeW) -> i32;
    #[repr(C)]
    struct DevModeW {
        device: [u16; 32],
        spec: u16,
        driver: u16,
        size: u16,
        driver_extra: u16,
        fields: u32,
        _pad: [u8; 16],
        color: i16,
        duplex: i16,
        y_res: i16,
        tt_option: i16,
        collate: i16,
        form: [u16; 32],
        log_pixels: u16,
        bits: u32,
        pels_w: u32,
        pels_h: u32,
        display_flags: u32,
        display_freq: u32,
        icm_method: u32,
        icm_intent: u32,
        media: u32,
        dither: u32,
        reserved: u32,
        panning_w: u32,
        panning_h: u32,
    }
    let h = user32()?;
    let enum_fn: EnumFn = proc_addr(h, b"EnumDisplaySettingsW\0")?;
    let mut mode = MaybeUninit::<DevModeW>::zeroed();
    unsafe { (*mode.as_mut_ptr()).size = size_of::<DevModeW>() as u16 };
    if unsafe { enum_fn(ptr::null(), u32::MAX, mode.as_mut_ptr()) } == 0 {
        return None;
    }
    let mode = unsafe { mode.assume_init() };
    if mode.pels_w == 0 {
        return None;
    }
    Some(if mode.display_freq > 1 {
        format!("{}x{} @ {}Hz", mode.pels_w, mode.pels_h, mode.display_freq)
    } else {
        format!("{}x{}", mode.pels_w, mode.pels_h)
    })
}

/// Monitor names via `EnumDisplayDevicesW`.
///
/// The top-level enumeration (`lpDevice = NULL`) lists display
/// *adapters* — GPUs — so the previous version reported the GPU
/// as the monitor. Monitors are the second level: enumerate each
/// attached adapter's device name and collect those entries.
/// `DISPLAY_DEVICE_ATTACHED_TO_DESKTOP` (0x1) on an adapter means
/// it drives a desktop; on a monitor entry the same bit is
/// `DISPLAY_DEVICE_ACTIVE`.
pub(super) fn monitor() -> Collected {
    const ATTACHED_TO_DESKTOP: u32 = 0x1;
    const MIRRORING_DRIVER: u32 = 0x8;
    type EnumDev = unsafe extern "system" fn(*const u16, u32, *mut DisplayDeviceW, u32) -> i32;
    #[repr(C)]
    struct DisplayDeviceW {
        size: u32,
        name: [u16; 32],
        string: [u16; 128],
        flags: u32,
        id: [u16; 128],
        key: [u16; 128],
    }
    fn blank() -> DisplayDeviceW {
        DisplayDeviceW {
            size: size_of::<DisplayDeviceW>() as u32,
            name: [0; 32],
            string: [0; 128],
            flags: 0,
            id: [0; 128],
            key: [0; 128],
        }
    }
    let h = user32()?;
    let enum_fn: EnumDev = proc_addr(h, b"EnumDisplayDevicesW\0")?;
    let mut names: Vec<String> = Vec::new();
    for adapter_index in 0..32u32 {
        let mut adapter = blank();
        if unsafe { enum_fn(ptr::null(), adapter_index, &mut adapter, 0) } == 0 {
            break;
        }
        if adapter.flags & ATTACHED_TO_DESKTOP == 0 || adapter.flags & MIRRORING_DRIVER != 0 {
            continue;
        }
        for monitor_index in 0..16u32 {
            let mut monitor = blank();
            if unsafe { enum_fn(adapter.name.as_ptr(), monitor_index, &mut monitor, 0) } == 0 {
                break;
            }
            if monitor.flags & ATTACHED_TO_DESKTOP == 0 {
                continue; // not active on this adapter
            }
            let label = monitor_label(&from_wide(&monitor.string));
            if let Some(label) = label
                && !names.contains(&label)
            {
                names.push(label);
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

/// A monitor entry's `DeviceString` is the monitor name
/// ("Generic PnP Monitor", a model name, ...). Adapter-shaped
/// strings never reach here because only second-level entries
/// are read; empty strings are dropped.
fn monitor_label(device_string: &str) -> Option<String> {
    let label = device_string.trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// Panel brightness, fastfetch's two Windows sources:
/// 1. the `WmiMonitorBrightness` WMI data block (advapi32
///    WmiOpenBlock/WmiQueryAllDataW — the kernel WNODE interface,
///    not COM WMI) for built-in laptop panels, current byte 0..=100;
/// 2. DDC/CI for external monitors. fastfetch calls undocumented
///    gdi32 entry points; the documented equivalent is dxva2's
///    GetMonitorBrightness over GetPhysicalMonitorsFromHMONITOR,
///    which is what we use. It normally fails on internal panels
///    (no DDC/CI), so the two sources do not double-count in
///    practice. DDC/CI is an I2C round-trip per monitor and can
///    take tens of ms; both DLLs load only when brightness runs.
pub(super) fn brightness() -> Collected {
    let mut panels: Vec<(String, u64)> = Vec::new();
    brightness_wmi(&mut panels);
    brightness_ddcci(&mut panels);
    panels.truncate(16);
    let first_pct = panels.first()?.1;
    let display = if panels.len() == 1 {
        format!("{first_pct}%")
    } else {
        panels
            .iter()
            .map(|(name, pct)| format!("{name}: {pct}%"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    with_vars(display, &[("pct", first_pct.to_string())])
}

fn brightness_wmi(panels: &mut Vec<(String, u64)>) {
    // WmiMonitorBrightness class GUID.
    const GUID_WMI_MONITOR_BRIGHTNESS: Guid = Guid {
        d1: 0xd434_12ac,
        d2: 0x67f9,
        d3: 0x4fbb,
        d4: [0xa0, 0x81, 0x17, 0x52, 0xa2, 0xc3, 0x3e, 0x84],
    };
    const WMIGUID_QUERY: u32 = 0x0001;
    const WNODE_FLAG_FIXED_INSTANCE_SIZE: u32 = 0x10;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    type OpenBlock = unsafe extern "system" fn(*const Guid, u32, *mut Handle) -> u32;
    type QueryAll = unsafe extern "system" fn(Handle, *mut u32, *mut u8) -> u32;
    type CloseBlock = unsafe extern "system" fn(Handle) -> u32;

    let Some(h) = load_lib("advapi32.dll") else {
        return;
    };
    let (Some(open), Some(query), Some(close)): (
        Option<OpenBlock>,
        Option<QueryAll>,
        Option<CloseBlock>,
    ) = (
        proc_addr(h, b"WmiOpenBlock\0"),
        proc_addr(h, b"WmiQueryAllDataW\0"),
        proc_addr(h, b"WmiCloseBlock\0"),
    ) else {
        return;
    };
    let mut block: Handle = ptr::null_mut();
    if unsafe { open(&GUID_WMI_MONITOR_BRIGHTNESS, WMIGUID_QUERY, &mut block) } != 0
        || block.is_null()
    {
        return;
    }
    let mut size = 0u32;
    let rc = unsafe { query(block, &mut size, ptr::null_mut()) };
    if (rc != 0 && rc != ERROR_INSUFFICIENT_BUFFER) || size == 0 || size > 1 << 20 {
        unsafe {
            let _ = close(block);
        }
        return;
    }
    let mut buf = vec![0u8; size as usize];
    let mut got = size;
    let rc = unsafe { query(block, &mut got, buf.as_mut_ptr()) };
    unsafe {
        let _ = close(block);
    }
    if rc != 0 {
        return;
    }
    buf.truncate((got as usize).min(buf.len()));

    fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
        buf.get(off..off + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    // WNODE_ALL_DATA: WNODE_HEADER (48, Flags at +44), then
    // DataBlockOffset, InstanceCount, OffsetInstanceNameOffsets,
    // and FixedInstanceSize / OffsetInstanceDataAndLength[].
    if buf.len() < 64 {
        return;
    }
    let (Some(flags), Some(data_offset), Some(count), Some(name_offsets)) = (
        read_u32(&buf, 44),
        read_u32(&buf, 48).map(|v| v as usize),
        read_u32(&buf, 52),
        read_u32(&buf, 56).map(|v| v as usize),
    ) else {
        return;
    };
    for i in 0..count.min(64) as usize {
        let (off, len) = if flags & WNODE_FLAG_FIXED_INSTANCE_SIZE != 0 {
            let Some(fixed) = read_u32(&buf, 60).map(|v| v as usize) else {
                return;
            };
            (data_offset.saturating_add(i.saturating_mul(fixed)), fixed)
        } else {
            let (Some(off), Some(len)) = (
                read_u32(&buf, 60 + i * 8).map(|v| v as usize),
                read_u32(&buf, 64 + i * 8).map(|v| v as usize),
            ) else {
                continue;
            };
            (off, len)
        };
        if len == 0 || off >= buf.len() || len > buf.len() - off {
            continue;
        }
        // WmiMonitorBrightness data block: CurrentBrightness first.
        let current = buf[off];
        if current > 100 {
            continue;
        }
        // Instance name: u16 byte length + UTF-16, e.g.
        // `DISPLAY\BOE0A1F\4&..._0`; keep the panel id segment.
        let mut name = String::new();
        if let Some(name_off) = read_u32(&buf, name_offsets + i * 4).map(|v| v as usize)
            && name_off + 2 <= buf.len()
        {
            let byte_len = u16::from_le_bytes([buf[name_off], buf[name_off + 1]]) as usize;
            let start = name_off + 2;
            let end = (start + byte_len).min(buf.len());
            let units: Vec<u16> = buf[start..end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|&c| c != 0)
                .collect();
            let full = String::from_utf16_lossy(&units);
            name = full
                .split('\\')
                .nth(1)
                .unwrap_or(full.as_str())
                .trim()
                .to_owned();
        }
        if name.is_empty() {
            name = "Display".into();
        }
        panels.push((name, current as u64));
    }
}

fn brightness_ddcci(panels: &mut Vec<(String, u64)>) {
    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    struct PhysicalMonitor {
        handle: Handle,
        description: [u16; 128],
    }
    type EnumMonitors = unsafe extern "system" fn(
        Handle,
        *const Rect,
        unsafe extern "system" fn(Handle, Handle, *const Rect, isize) -> i32,
        isize,
    ) -> i32;
    type GetCount = unsafe extern "system" fn(Handle, *mut u32) -> i32;
    type GetMonitors = unsafe extern "system" fn(Handle, u32, *mut PhysicalMonitor) -> i32;
    type GetBrightness = unsafe extern "system" fn(Handle, *mut u32, *mut u32, *mut u32) -> i32;
    type DestroyMonitors = unsafe extern "system" fn(u32, *mut PhysicalMonitor) -> i32;

    unsafe extern "system" fn collect_monitor(
        monitor: Handle,
        _dc: Handle,
        _rect: *const Rect,
        data: isize,
    ) -> i32 {
        let list = unsafe { &mut *(data as *mut Vec<Handle>) };
        if list.len() < 16 {
            list.push(monitor);
        }
        1
    }

    let (Some(user32), Some(dxva2)) = (user32(), load_lib("dxva2.dll")) else {
        return;
    };
    #[derive(Clone, Copy)]
    struct DdcciApi {
        enum_monitors: EnumMonitors,
        get_count: GetCount,
        get_monitors: GetMonitors,
        get_brightness: GetBrightness,
        destroy: DestroyMonitors,
    }
    let Some(api) = (|| {
        Some(DdcciApi {
            enum_monitors: proc_addr(user32, b"EnumDisplayMonitors\0")?,
            get_count: proc_addr(dxva2, b"GetNumberOfPhysicalMonitorsFromHMONITOR\0")?,
            get_monitors: proc_addr(dxva2, b"GetPhysicalMonitorsFromHMONITOR\0")?,
            get_brightness: proc_addr(dxva2, b"GetMonitorBrightness\0")?,
            destroy: proc_addr(dxva2, b"DestroyPhysicalMonitors\0")?,
        })
    })() else {
        return;
    };
    let DdcciApi {
        enum_monitors,
        get_count,
        get_monitors,
        get_brightness,
        destroy,
    } = api;

    let mut monitors: Vec<Handle> = Vec::new();
    unsafe {
        let _ = enum_monitors(
            ptr::null_mut(),
            ptr::null(),
            collect_monitor,
            &raw mut monitors as isize,
        );
    }
    for monitor in monitors {
        let mut count = 0u32;
        if unsafe { get_count(monitor, &mut count) } == 0 || count == 0 || count > 8 {
            continue;
        }
        let mut physical: Vec<PhysicalMonitor> = (0..count)
            .map(|_| PhysicalMonitor {
                handle: ptr::null_mut(),
                description: [0; 128],
            })
            .collect();
        if unsafe { get_monitors(monitor, count, physical.as_mut_ptr()) } != 0 {
            for entry in &physical {
                if entry.handle.is_null() {
                    continue;
                }
                let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
                if unsafe { get_brightness(entry.handle, &mut min, &mut cur, &mut max) } == 0
                    || max <= min
                    || cur < min
                    || cur > max
                {
                    continue;
                }
                let span = (max - min) as u64;
                let pct = ((cur - min) as u64 * 100 + span / 2) / span;
                let name = from_wide(&entry.description);
                let name = name.trim();
                panels.push((
                    if name.is_empty() {
                        "Monitor".into()
                    } else {
                        name.to_owned()
                    },
                    pct,
                ));
            }
        }
        unsafe {
            let _ = destroy(count, physical.as_mut_ptr());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::monitor_label;

    #[test]
    fn monitor_label_keeps_monitor_names_only() {
        assert_eq!(
            monitor_label("Generic PnP Monitor").as_deref(),
            Some("Generic PnP Monitor")
        );
        assert_eq!(
            monitor_label("  Dell U2723QE ").as_deref(),
            Some("Dell U2723QE")
        );
        assert_eq!(monitor_label(""), None);
        assert_eq!(monitor_label("   "), None);
    }
}
