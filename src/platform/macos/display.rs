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

/// One display mode as `pixels @ Hz`, plus the logical size and
/// backing scale when they differ. CGDisplayPixelsWide/High return
/// points despite the name, so a Retina panel used to report half
/// its framebuffer; the mode's pixel size is the real resolution
/// and the points size is what the scale applies to.
pub(super) fn format_display_mode(
    pixel_w: usize,
    pixel_h: usize,
    logical_w: usize,
    logical_h: usize,
    hz: f64,
) -> String {
    let mut out = format!("{pixel_w}x{pixel_h}");
    if hz > 0.0 {
        use std::fmt::Write;
        let _ = write!(out, " @ {hz:.0} Hz");
    }
    if logical_w > 0 && logical_h > 0 && (logical_w != pixel_w || logical_h != pixel_h) {
        let scale = pixel_w as f64 / logical_w as f64;
        let scale = if (scale - scale.round()).abs() < 0.01 {
            format!("{:.0}", scale.round())
        } else {
            let s = format!("{scale:.2}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        };
        use std::fmt::Write;
        let _ = write!(out, " ({logical_w}x{logical_h} @ {scale}x)");
    }
    out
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
                // Points, despite the names.
                let logical_w = unsafe { (api.wide)(id) };
                let logical_h = unsafe { (api.high)(id) };
                if logical_w == 0 || logical_h == 0 {
                    continue;
                }
                let mode = unsafe { (api.copy_mode)(id) };
                let (mut pixel_w, mut pixel_h, mut hz) = (logical_w, logical_h, 0.0);
                if !mode.is_null() {
                    hz = unsafe { (api.mode_hz)(mode) };
                    if let (Some(get_w), Some(get_h)) = (api.mode_width, api.mode_height) {
                        let (w, h) = unsafe { (get_w(mode), get_h(mode)) };
                        if w > 0 && h > 0 {
                            // Mode points are authoritative; the
                            // display-wide values can lag a mode
                            // switch.
                            pixel_w = w;
                            pixel_h = h;
                        }
                    }
                    if let (Some(get_pw), Some(get_ph)) =
                        (api.mode_pixel_width, api.mode_pixel_height)
                    {
                        let (pw, ph) = unsafe { (get_pw(mode), get_ph(mode)) };
                        if pw > 0 && ph > 0 {
                            let logical = (pixel_w, pixel_h);
                            parts.push(format_display_mode(pw, ph, logical.0, logical.1, hz));
                            unsafe { (api.mode_release)(mode) };
                            continue;
                        }
                    }
                    unsafe { (api.mode_release)(mode) };
                }
                parts.push(format_display_mode(pixel_w, pixel_h, pixel_w, pixel_h, hz));
            }
            (!parts.is_empty()).then(|| parts.join(", "))
        })
        .as_deref()
}

pub(super) fn display() -> Collected {
    let display = display_lines()?.to_string();
    with_vars(
        display.clone(),
        &[
            ("display", display.clone()),
            ("resolution", display.clone()),
            ("res", display),
        ],
    )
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
