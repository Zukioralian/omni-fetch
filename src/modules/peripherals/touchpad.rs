use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared parsed /proc/bus/input/devices snapshot with keyboard/mouse.
    collect_from_devices(crate::utils::input_devices()?)
}

// Kept as a testable entry point over explicit content.
#[allow(dead_code)]
pub fn collect_from_content(content: &str) -> Option<(String, FastMap<String, String>)> {
    collect_from_devices(&crate::utils::parse_input_devices(content))
}

fn is_touchpad_name(lower: &str, explicit_only: bool) -> bool {
    // Pointing sticks share vendor names with touchpads (AlpsPS/2
    // ALPS DualPoint Stick is a TrackPoint, not the touchpad).
    if lower.contains("stick") || lower.contains("trackpoint") || lower.contains("pointing") {
        return false;
    }
    if lower.contains("touchpad") || lower.contains("trackpad") {
        return true;
    }
    !explicit_only
        && (lower.contains("synaptics")
            || lower.contains("syna")
            || lower.contains("elan")
            || lower.contains("pnp0c50")
            || lower.contains("alps"))
}

fn collect_from_devices(
    devices: &[crate::utils::InputDevice],
) -> Option<(String, FastMap<String, String>)> {
    // Explicit touchpad/trackpad names first, vendor-only names
    // second, so a stick or mouse sharing the vendor cannot win.
    for explicit_only in [true, false] {
        for device in devices {
            if device.has_handlers && (device.block_contains_mouse || device.block_contains_event)
            {
                for line in &device.name_lines {
                    let name = line.trim_start_matches("N: Name=").trim().trim_matches('"');
                    if is_touchpad_name(&name.to_lowercase(), explicit_only) {
                        let mut vars = FastMap::with_capacity(1);
                        vars.insert("touchpad".into(), name.to_string());
                        return Some((name.to_string(), vars));
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dualpoint_stick_is_not_a_touchpad() {
        let content = "N: Name=\"AlpsPS/2 ALPS DualPoint Stick\"\nH: Handlers=mouse0 event5\n\nN: Name=\"AlpsPS/2 ALPS DualPoint TouchPad\"\nH: Handlers=mouse1 event6\n";
        let (name, _) = collect_from_content(content).expect("touchpad");
        assert_eq!(name, "AlpsPS/2 ALPS DualPoint TouchPad");
        let only_stick =
            "N: Name=\"AlpsPS/2 ALPS DualPoint Stick\"\nH: Handlers=mouse0 event5\n";
        assert!(collect_from_content(only_stick).is_none());
    }
}
