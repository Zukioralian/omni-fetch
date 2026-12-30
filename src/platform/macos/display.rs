use super::*;

pub(super) fn brightness() -> Collected {
    // Internal panel via the private DisplayServices framework, the
    // path fastfetch takes first (brightness_apple.c). External
    // monitors need DDC/CI over I2C there; not ported, so an external
    // display simply does not appear unless DisplayServices answers
    // for it (Apple displays do).
    let mut panels: Vec<u64> = Vec::new();
    if let Some(cg) = cg_api() {
        let mut ids = [0u32; 16];
        let mut n = 0u32;
        if unsafe { (cg.active)(16, ids.as_mut_ptr(), &mut n) } == 0 && n > 0 {
            let get_brightness = unsafe {
                let h = dlopen_fw(
                    c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
                );
                if h.is_null() {
                    None
                } else {
                    dlsym_fn::<unsafe extern "C" fn(u32, *mut f32) -> i32>(
                        h,
                        c"DisplayServicesGetBrightness",
                    )
                }
            };
            if let Some(get_brightness) = get_brightness {
                for id in ids.iter().copied().take(n as usize) {
                    let mut value = 0.0f32;
                    if unsafe { get_brightness(id, &mut value) } == 0
                        && (0.0..=1.0).contains(&value)
                    {
                        panels.push((value as f64 * 100.0).round() as u64);
                    }
                }
            }
        }
    }
    if panels.is_empty() {
        // Intel-era fallback: IODisplayConnect float parameter, the
        // pre-DisplayServices route. Apple Silicon has no such service.
        if let Some(get_param) = iokit_api().and_then(|a| a.display_float_param) {
            let matching = unsafe { IOServiceMatching(c"IODisplayConnect".as_ptr()) };
            if !matching.is_null() {
                let mut it: IoIterator = 0;
                if unsafe { IOServiceGetMatchingServices(0, matching, &mut it) } == KERN_SUCCESS {
                    if let Some(key) = cfstr(c"brightness") {
                        loop {
                            let service = unsafe { IOIteratorNext(it) };
                            if service == 0 {
                                break;
                            }
                            let mut value = 0.0f32;
                            if unsafe { get_param(service, 0, key, &mut value) } == KERN_SUCCESS
                                && (0.0..=1.0).contains(&value)
                            {
                                panels.push((value as f64 * 100.0).round() as u64);
                            }
                            unsafe { IOObjectRelease(service) };
                        }
                        unsafe { CFRelease(key) };
                    }
                    unsafe { IOObjectRelease(it) };
                }
            }
        }
    }
    let pct = *panels.first()?;
    // Format and vars mirror Linux hardware::brightness.
    let display = if panels.len() == 1 {
        format!("{pct}%")
    } else {
        panels
            .iter()
            .enumerate()
            .map(|(i, p)| format!("Display {}: {p}%", i + 1))
            .collect::<Vec<_>>()
            .join(", ")
    };
    with_vars(display, &[("pct", pct.to_string())])
}

pub(super) fn display_lines() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let api = cg_api()?;
            let mut ids = [0u32; 16];
            let mut n = 0u32;
            let rc = unsafe { (api.active)(16, ids.as_mut_ptr(), &mut n) };
            if rc != 0 || n == 0 {
                return None;
            }
            let mut parts = Vec::new();
            for id in ids.iter().copied().take(n as usize) {
                let w = unsafe { (api.wide)(id) };
                let h = unsafe { (api.high)(id) };
                if w == 0 || h == 0 {
                    continue;
                }
                let mode = unsafe { (api.copy_mode)(id) };
                let hz = if mode.is_null() {
                    0.0
                } else {
                    let r = unsafe { (api.mode_hz)(mode) };
                    unsafe { (api.mode_release)(mode) };
                    r
                };
                if hz > 0.0 {
                    parts.push(format!("{w}x{h} @ {hz:.0} Hz"));
                } else {
                    parts.push(format!("{w}x{h}"));
                }
            }
            (!parts.is_empty()).then(|| parts.join(", "))
        })
        .as_deref()
}

pub(super) fn display() -> Collected {
    let display = display_lines()?.to_string();
    with_vars(display.clone(), &[("resolution", display)])
}

pub(super) fn displayserver() -> Collected {
    display_only("Quartz Compositor".into())
}

pub(super) fn resolution() -> Collected {
    display()
}

pub(super) fn monitor() -> Collected {
    display()
}
