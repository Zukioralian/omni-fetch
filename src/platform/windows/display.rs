//! Display size, resolution, monitor EDID-ish registry data.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::OnceLock;

fn user32() -> Option<Handle> {
    static H: OnceLock<Option<LibHandle>> = OnceLock::new();
    H.get_or_init(|| load_lib("user32.dll").map(LibHandle::from_raw))
        .map(LibHandle::as_raw)
}

pub(super) fn display() -> Collected {
    resolution()
}

pub(super) fn resolution() -> Collected {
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
    let display = if mode.display_freq > 1 {
        format!("{}x{} @ {}Hz", mode.pels_w, mode.pels_h, mode.display_freq)
    } else {
        format!("{}x{}", mode.pels_w, mode.pels_h)
    };
    display_only(display)
}

pub(super) fn monitor() -> Collected {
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
    let h = user32()?;
    let enum_fn: EnumDev = proc_addr(h, b"EnumDisplayDevicesW\0")?;
    let mut names = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dev = DisplayDeviceW {
            size: size_of::<DisplayDeviceW>() as u32,
            name: [0; 32],
            string: [0; 128],
            flags: 0,
            id: [0; 128],
            key: [0; 128],
        };
        if unsafe { enum_fn(ptr::null(), i, &mut dev, 0) } == 0 {
            break;
        }
        if dev.flags & 1 != 0 {
            let label = from_wide(&dev.string);
            if !label.is_empty() && !names.contains(&label) {
                names.push(label);
            }
        }
        i += 1;
        if i > 16 {
            break;
        }
    }
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}
