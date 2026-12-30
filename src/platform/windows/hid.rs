//! HID class devices and Bluetooth via SetupAPI (lazy, not default table),
//! plus touchpad/gamepad via RawInput usage pages.
//!
//! Touchpad and gamepad used to both list the whole HID class
//! ({745a17a0-...}) from the registry, so one generic "USB Input
//! Device" showed up in both rows. They are now told apart the way
//! fastfetch tells gamepads apart: enumerate RawInput devices and
//! match the top-level collection usage — digitizer page 0x0D usage
//! 0x05 is a touchpad (Precision TouchPad), generic desktop page
//! 0x01 usage 0x04/0x05 is a joystick/gamepad. A device therefore
//! lands in at most one row, and a machine without either gets an
//! honest empty row instead of a generic HID name.

use super::ffi::*;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

pub(super) fn hid_class(guid: &str) -> Collected {
    let names = hid_class_names(guid);
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

fn hid_class_names(guid: &str) -> Vec<String> {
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
    names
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HidKind {
    Touchpad,
    Gamepad,
}

/// Top-level collection usage -> module. Digitizer (0x0D) usage 0x05
/// is the touchpad collection a Precision TouchPad exposes; pen
/// (0x02) and the mouse collection (page 0x01 usage 0x02) a touchpad
/// may also expose deliberately match nothing, so one physical
/// device is counted once. Generic desktop (0x01) usage 0x04/0x05
/// is joystick/gamepad, as in fastfetch's Windows gamepad detection.
fn classify(usage_page: u16, usage: u16) -> Option<HidKind> {
    match (usage_page, usage) {
        (0x0D, 0x05) => Some(HidKind::Touchpad),
        (0x01, 0x04 | 0x05) => Some(HidKind::Gamepad),
        _ => None,
    }
}

/// Names Windows invents for any HID device carry no information;
/// showing one was the original bug ("USB Input Device" in both
/// rows). Reject them so the caller can fall back to VID/PID.
fn usable_name(name: &str) -> Option<String> {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    if name.is_empty()
        || lower == "usb input device"
        || lower == "hid-compliant device"
        || lower.starts_with("hid-compliant ")
        || lower == "input device"
    {
        None
    } else {
        Some(name.to_owned())
    }
}

fn display_name(
    kind: HidKind,
    manufacturer: Option<String>,
    product: Option<String>,
    vendor: u32,
    product_id: u32,
) -> String {
    let product = product.as_deref().and_then(usable_name);
    let manufacturer = manufacturer.as_deref().and_then(usable_name);
    match (manufacturer, product) {
        (Some(m), Some(p)) if !p.to_ascii_lowercase().starts_with(&m.to_ascii_lowercase()) => {
            format!("{m} {p}")
        }
        (_, Some(p)) => p,
        (Some(m), None) => m,
        (None, None) => {
            let what = match kind {
                HidKind::Touchpad => "touchpad",
                HidKind::Gamepad => "gamepad",
            };
            if vendor != 0 || product_id != 0 {
                format!("Unknown {what} {vendor:04X}-{product_id:04X}")
            } else {
                format!("Unknown {what}")
            }
        }
    }
}

#[repr(C)]
struct RawInputDeviceList {
    device: Handle,
    kind: u32,
}

/// `RID_DEVICE_INFO` is 32 bytes: `cbSize` + `dwType`, then a
/// 24-byte union whose largest arm is the keyboard one (6 x u32).
/// The HID arm sits at offset 8: vendor, product, version, usage
/// page, usage, then 8 bytes of union tail. The previous layout
/// padded the tail with 3 x u32, making the struct 36 bytes;
/// `GetRawInputDeviceInfoW` checks `cbSize` against the real
/// size and rejected every device.
#[repr(C)]
#[derive(Clone, Copy)]
struct RidDeviceInfo {
    size: u32,
    kind: u32,
    vendor: u32,
    product: u32,
    version: u32,
    usage_page: u16,
    usage: u16,
    _union_tail: [u32; 2],
}

const RIM_TYPEHID: u32 = 2;
const RIDI_DEVICEINFO: u32 = 0x2000_000b;
const RIDI_DEVICENAME: u32 = 0x2000_0007;
const GENERIC_READ: u32 = 0x8000_0000;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const OPEN_EXISTING: u32 = 3;

type GetRawInputDeviceListFn =
    unsafe extern "system" fn(*mut RawInputDeviceList, *mut u32, u32) -> u32;
type GetRawInputDeviceInfoWFn =
    unsafe extern "system" fn(Handle, u32, *mut c_void, *mut u32) -> u32;
type HidStringFn = unsafe extern "system" fn(Handle, *mut c_void, u32) -> i32;

fn hid_string(f: HidStringFn, dev: Handle) -> Option<String> {
    // HidD_Get*String buffers are capped at 126 wide chars by the API.
    let mut buf = [0u16; 126];
    let ok = unsafe { f(dev, buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as u32) };
    (ok != 0).then(|| from_wide(&buf))
}

/// Product/manufacturer strings for one RawInput device path. The
/// touchpad collection often refuses GENERIC_READ, so retry with no
/// access rights, which is enough for the string ioctls.
fn device_strings(path: &[u16]) -> (Option<String>, Option<String>) {
    let Some(hid) = load_lib("hid.dll") else {
        return (None, None);
    };
    let (Some(product_fn), Some(manufacturer_fn)) = (
        proc_addr::<HidStringFn>(hid, b"HidD_GetProductString\0"),
        proc_addr::<HidStringFn>(hid, b"HidD_GetManufacturerString\0"),
    ) else {
        return (None, None);
    };
    for access in [GENERIC_READ, 0] {
        let dev = unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null_mut(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if dev.is_null() || dev == INVALID_HANDLE {
            continue;
        }
        let product = hid_string(product_fn, dev);
        let manufacturer = hid_string(manufacturer_fn, dev);
        unsafe {
            let _ = CloseHandle(dev);
        }
        if product.is_some() || manufacturer.is_some() {
            return (manufacturer, product);
        }
    }
    (None, None)
}

/// Enumerate RawInput HID devices of one kind. `None` means the
/// enumeration itself failed (user32 missing or the call errored),
/// which is the only case where the registry fallback may speak;
/// an empty list means no such device is connected right now.
fn raw_input_devices(kind: HidKind) -> Option<Vec<String>> {
    let user32 = load_lib("user32.dll")?;
    let list_fn = proc_addr::<GetRawInputDeviceListFn>(user32, b"GetRawInputDeviceList\0")?;
    let info_fn = proc_addr::<GetRawInputDeviceInfoWFn>(user32, b"GetRawInputDeviceInfoW\0")?;
    let entry_size = size_of::<RawInputDeviceList>() as u32;

    let mut count = 0u32;
    if unsafe { list_fn(ptr::null_mut(), &mut count, entry_size) } == u32::MAX {
        return None;
    }
    if count == 0 {
        return Some(Vec::new());
    }
    let mut devices: Vec<RawInputDeviceList> = Vec::with_capacity(count as usize);
    let got = unsafe { list_fn(devices.as_mut_ptr(), &mut count, entry_size) };
    if got == u32::MAX {
        return None;
    }
    // SAFETY: the call filled `got` entries (<= capacity); the rest of
    // the allocation stays uninitialised and outside the length.
    unsafe { devices.set_len((got as usize).min(devices.capacity())) };

    let mut names: Vec<String> = Vec::new();
    for entry in &devices {
        if entry.kind != RIM_TYPEHID {
            continue;
        }
        let mut info = RidDeviceInfo {
            size: size_of::<RidDeviceInfo>() as u32,
            kind: 0,
            vendor: 0,
            product: 0,
            version: 0,
            usage_page: 0,
            usage: 0,
            _union_tail: [0; 2],
        };
        let mut size = size_of::<RidDeviceInfo>() as u32;
        let rc = unsafe {
            info_fn(
                entry.device,
                RIDI_DEVICEINFO,
                &mut info as *mut _ as *mut c_void,
                &mut size,
            )
        };
        if rc == u32::MAX
            || info.kind != RIM_TYPEHID
            || classify(info.usage_page, info.usage) != Some(kind)
        {
            continue;
        }
        // Device path, for the product/manufacturer strings.
        let mut path_len = 0u32;
        unsafe {
            info_fn(
                entry.device,
                RIDI_DEVICENAME,
                ptr::null_mut(),
                &mut path_len,
            )
        };
        let (manufacturer, product) = if path_len > 0 && path_len <= 4096 {
            let mut path = vec![0u16; path_len as usize];
            let rc = unsafe {
                info_fn(
                    entry.device,
                    RIDI_DEVICENAME,
                    path.as_mut_ptr() as *mut c_void,
                    &mut path_len,
                )
            };
            if rc == u32::MAX {
                (None, None)
            } else {
                device_strings(&path)
            }
        } else {
            (None, None)
        };
        let name = display_name(kind, manufacturer, product, info.vendor, info.product);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Some(names)
}

/// Registry fallback, only when RawInput enumeration itself failed.
/// Class keys survive unplugging, so this must never override a
/// successful enumeration that found nothing. Names must say what
/// they are; the generic HID names are filtered by `usable_name`.
fn registry_fallback(kind: HidKind) -> Vec<String> {
    let (classes, keywords): (&[&str], &[&str]) = match kind {
        // PS/2 touchpads live in the mouse class, HID ones in the HID
        // class; both carry the word in DriverDesc when they are real.
        HidKind::Touchpad => (
            &[
                "{745a17a0-74d3-11d0-b6fe-00a0c90f57da}",
                "{4d36e96f-e325-11ce-bfc1-08002be10318}",
            ],
            &["touchpad", "trackpad"],
        ),
        HidKind::Gamepad => (
            &["{745a17a0-74d3-11d0-b6fe-00a0c90f57da}"],
            &["gamepad", "joystick"],
        ),
    };
    let mut names = Vec::new();
    for class in classes {
        for name in hid_class_names(class) {
            let lower = name.to_ascii_lowercase();
            if keywords.iter().any(|k| lower.contains(k))
                && let Some(name) = usable_name(&name)
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }
    names
}

fn hid_kind(kind: HidKind) -> Collected {
    let names = match raw_input_devices(kind) {
        Some(names) => names,
        None => registry_fallback(kind),
    };
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn touchpad() -> Collected {
    hid_kind(HidKind::Touchpad)
}

pub(super) fn gamepad() -> Collected {
    hid_kind(HidKind::Gamepad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rid_device_info_is_32_bytes_with_hid_arm_offsets() {
        assert_eq!(size_of::<RidDeviceInfo>(), 32);
        assert_eq!(std::mem::offset_of!(RidDeviceInfo, vendor), 8);
        assert_eq!(std::mem::offset_of!(RidDeviceInfo, product), 12);
        assert_eq!(std::mem::offset_of!(RidDeviceInfo, version), 16);
        assert_eq!(std::mem::offset_of!(RidDeviceInfo, usage_page), 20);
        assert_eq!(std::mem::offset_of!(RidDeviceInfo, usage), 22);
    }

    #[test]
    fn classify_by_usage() {
        // Precision TouchPad digitizer collection.
        assert_eq!(classify(0x0D, 0x05), Some(HidKind::Touchpad));
        // Pen and the mouse collection a touchpad also exposes: no row.
        assert_eq!(classify(0x0D, 0x02), None);
        assert_eq!(classify(0x01, 0x02), None);
        // Joystick / gamepad.
        assert_eq!(classify(0x01, 0x04), Some(HidKind::Gamepad));
        assert_eq!(classify(0x01, 0x05), Some(HidKind::Gamepad));
        // Keyboard, mouse, consumer control: no row.
        assert_eq!(classify(0x01, 0x06), None);
        assert_eq!(classify(0x0C, 0x01), None);
    }

    #[test]
    fn generic_names_are_rejected() {
        assert_eq!(usable_name("USB Input Device"), None);
        assert_eq!(usable_name("HID-compliant touch pad"), None);
        assert_eq!(usable_name("  "), None);
        assert_eq!(
            usable_name("Synaptics TouchPad").as_deref(),
            Some("Synaptics TouchPad")
        );
    }

    #[test]
    fn display_name_falls_back_to_vid_pid() {
        assert_eq!(
            display_name(
                HidKind::Gamepad,
                None,
                Some("USB Input Device".into()),
                0x045E,
                0x02FF
            ),
            "Unknown gamepad 045E-02FF"
        );
        assert_eq!(
            display_name(
                HidKind::Touchpad,
                Some("ELAN".into()),
                Some("ELAN Touchpad".into()),
                0x04F3,
                0x0001
            ),
            "ELAN Touchpad"
        );
        assert_eq!(
            display_name(
                HidKind::Gamepad,
                Some("Sony".into()),
                Some("Wireless Controller".into()),
                0x054C,
                0x0CE6
            ),
            "Sony Wireless Controller"
        );
    }
}
