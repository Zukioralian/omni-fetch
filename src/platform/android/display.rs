use super::*;

/// `brightness` on Android by known backlight names.
pub fn brightness() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/backlight";
    for name in [
        "lcd-backlight",
        "panel0-backlight",
        "backlight",
        "lcd0-backlight",
        "disp-bl",
        "mtk-backlight",
        "panel",
    ] {
        let current = direct_file(base, name, "actual_brightness")
            .or_else(|| direct_file(base, name, "brightness"))
            .and_then(|value| value.parse::<f64>().ok());
        let max =
            direct_file(base, name, "max_brightness").and_then(|value| value.parse::<f64>().ok());
        if let (Some(current), Some(max)) = (current, max)
            && max > 0.0
            && current >= 0.0
        {
            let pct = ((current / max) * 100.0).round().min(100.0) as u64;
            let vars = vars_if_needed(vec![("pct", pct.to_string())]);
            return Some((format!("{pct}%"), vars));
        }
    }
    None
}

pub(super) fn parse_resolution(value: &str) -> Option<String> {
    let value = value.trim();
    let first = value.lines().next()?.trim();
    // fbdev modes carry a prefix and suffix: `U:1080x2400p-60`.
    let first = first
        .strip_prefix("U:")
        .or_else(|| first.strip_prefix("S:"))
        .unwrap_or(first);
    let normalized = first.replace(',', "x");
    let (width, height_and_rest) = normalized.split_once('x')?;
    let height: String = height_and_rest
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    let width = width.trim().parse::<u64>().ok()?;
    let height_len = height.len();
    let height = height.parse::<u64>().ok()?;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return None;
    }
    // DRM modes may carry a refresh suffix (`1080x2400@120`);
    // keep it only when it is a plausible numeric rate, never
    // trailing garbage from the mode line.
    let rest = height_and_rest[height_len..].trim();
    if let Some(refresh) = rest.strip_prefix('@') {
        let refresh = refresh.trim();
        let rate: String = refresh
            .chars()
            .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
            .collect();
        if let Ok(rate) = rate.parse::<f64>()
            && (1.0..=1000.0).contains(&rate)
        {
            let rate = if rate.fract() == 0.0 {
                format!("{}", rate as u64)
            } else {
                format!("{rate}")
            };
            return Some(format!("{width}x{height}@{rate}"));
        }
    }
    Some(format!("{width}x{height}"))
}

/// Panel resolution, DRM first. The framebuffer `virtual_size`
/// is the virtual surface (often double height for page
/// flipping, or a scaled composition size), not the panel mode,
/// so it is the last resort; DRM connector modes name the real
/// mode, and fbdev `modes` at least names a real fb mode.
pub(super) fn android_resolution() -> Option<String> {
    for connector in [
        "card0-DSI-1",
        "card0-DSI",
        "card0-DSI-2",
        "card0-eDP-1",
        "card0-LVDS-1",
        "card0-HDMI-A-1",
        "card0-DP-1",
        "card1-DSI-1",
        "card1-eDP-1",
        "card1-HDMI-A-1",
        "card1-DP-1",
    ] {
        let base = format!("/sys/class/drm/{connector}");
        if read_trimmed(&format!("{base}/status"))
            .is_some_and(|status| status.eq_ignore_ascii_case("disconnected"))
        {
            continue;
        }
        if let Some(modes) = crate::utils::read_to_string(format!("{base}/modes"))
            && let Some(resolution) = parse_resolution(&modes)
        {
            return Some(resolution);
        }
    }
    for path in [
        "/sys/class/graphics/fb0/modes",
        "/sys/class/graphics/fb0/virtual_size",
        "/sys/class/graphics/fb1/modes",
        "/sys/class/graphics/fb1/virtual_size",
    ] {
        if let Some(value) = crate::utils::read_to_string(path)
            && let Some(resolution) = parse_resolution(&value)
        {
            return Some(resolution);
        }
    }
    None
}

pub fn resolution() -> Option<(String, FastMap<String, String>)> {
    let resolution = android_resolution()?;
    let vars = vars_if_needed(vec![("res", resolution.clone())]);
    Some((resolution, vars))
}

pub fn display() -> Option<(String, FastMap<String, String>)> {
    let resolution = android_resolution()?;
    let vars = vars_if_needed(vec![("display", resolution.clone())]);
    Some((resolution, vars))
}
