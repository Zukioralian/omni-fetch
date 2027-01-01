use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared parsed /proc/bus/input/devices snapshot with mouse/touchpad.
    collect_from_devices(crate::utils::input_devices()?)
}

// Kept as a testable entry point over explicit content.
#[allow(dead_code)]
pub fn collect_from_content(content: &str) -> Option<(String, FastMap<String, String>)> {
    collect_from_devices(&crate::utils::parse_input_devices(content))
}

/// Dedup key: one physical keyboard often registers several
/// input devices ("Rockfall 3 Wireless" and "Rockfall 3 Wireless
/// Keyboard" for the same board).
fn keyboard_key(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower
        .strip_suffix(" keyboard")
        .unwrap_or(&lower)
        .trim()
        .to_string()
}

fn is_keyboard_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    !lower.contains("mouse")
        && !lower.contains("touchpad")
        && !lower.contains("trackpoint")
        && !lower.contains("accelerometer")
        && !lower.contains("multi axis")
}

fn collect_from_devices(
    devices: &[crate::utils::InputDevice],
) -> Option<(String, FastMap<String, String>)> {
    let mut keyboards = Vec::new();
    let mut serials = Vec::new();

    for device in devices {
        if device.ev_rep && device.key_a {
            // Last N: Name= line wins, as in the original line scan.
            if let Some(line) = device.name_lines.last() {
                let name = line
                    .strip_prefix("N: Name=")
                    .unwrap_or(line)
                    .trim()
                    .trim_matches('"');
                if !name.is_empty()
                    && is_keyboard_name(name)
                    && !keyboards
                        .iter()
                        .any(|k: &String| keyboard_key(k) == keyboard_key(name))
                {
                    keyboards.push(name.to_string());
                    if let Some(u) = &device.uniq {
                        serials.push(u.clone());
                    }
                }
            }
        }
    }

    if keyboards.is_empty() {
        None
    } else {
        let display = keyboards.join(", ");
        let mut vars = FastMap::with_capacity(2);
        vars.insert("keyboard".into(), display.clone());
        if !serials.is_empty() {
            vars.insert("serial".into(), serials.join(", "));
        }
        Some((display, vars))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_board_registers_once() {
        let block = |name: &str| {
            format!(
                "N: Name=\"{name}\"\nH: Handlers=sysrq kbd event3\nB: EV=120013\nB: KEY=402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe\n"
            )
        };
        let content = format!(
            "{}\n{}",
            block("Rockfall 3 Wireless"),
            block("Rockfall 3 Wireless Keyboard")
        );
        let (name, _) = collect_from_content(&content).expect("keyboard");
        assert_eq!(name, "Rockfall 3 Wireless");
    }
}
