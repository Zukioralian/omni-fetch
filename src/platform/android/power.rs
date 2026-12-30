use super::*;

pub(super) fn direct_file(base: &str, name: &str, file: &str) -> Option<String> {
    read_trimmed(&format!("{base}/{name}/{file}"))
}

/// Whether one power-supply candidate is the system battery,
/// and its capacity. A candidate that is absent (`present=0`),
/// scoped to a peripheral (`scope=Device`, e.g. a stylus or
/// case battery), typed as something else, or reporting an
/// impossible capacity is skipped so the next name gets its
/// chance — the previous selector stopped at the first name
/// with a `capacity` file and returned empty for the rest.
pub(super) fn battery_candidate(
    capacity_raw: &str,
    present: Option<&str>,
    scope: Option<&str>,
    kind: Option<&str>,
) -> Option<u64> {
    if present == Some("0") {
        return None;
    }
    if scope.is_some_and(|scope| scope.eq_ignore_ascii_case("Device")) {
        return None;
    }
    if kind.is_some_and(|kind| !kind.eq_ignore_ascii_case("Battery")) {
        return None;
    }
    capacity_raw.parse::<u64>().ok().filter(|&v| v <= 100)
}

/// `battery` on Android by known power-supply names. SELinux often
/// forbids listing `/sys/class/power_supply`; a direct file may
/// still be readable. If every direct path is denied, the module is
/// empty and `--all` stays quiet.
pub fn battery() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/power_supply";
    let names = ["battery", "Battery", "BAT0", "bat0", "bms"];
    let mut selected: Option<(String, u64)> = None;
    for name in names {
        let Some(capacity_raw) = direct_file(base, name, "capacity") else {
            continue;
        };
        let capacity = battery_candidate(
            &capacity_raw,
            direct_file(base, name, "present").as_deref(),
            direct_file(base, name, "scope").as_deref(),
            direct_file(base, name, "type").as_deref(),
        );
        if let Some(capacity) = capacity {
            selected = Some((name.to_string(), capacity));
            break;
        }
    }
    let (name, capacity) = selected?;
    let status = direct_file(base, &name, "status").unwrap_or_else(|| "Unknown".to_string());
    let charging = status.eq_ignore_ascii_case("charging");
    let discharging = status.eq_ignore_ascii_case("discharging");
    let full = status.eq_ignore_ascii_case("full");
    let display = format!("{capacity}% [{status}]");
    let mut pairs = vec![
        ("p", capacity.to_string()),
        ("pct", capacity.to_string()),
        ("status", format!(" ({status})")),
        ("s", status.clone()),
        ("raw_status", status.to_ascii_lowercase()),
        ("charging", (charging || full).to_string()),
        ("discharging", discharging.to_string()),
    ];
    if let Some(cycles) = direct_file(base, &name, "cycle_count") {
        pairs.push(("cycle_count", cycles));
    }
    if let Some(temp) = direct_file(base, &name, "temp")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|&temp| (-500..=1500).contains(&temp))
    {
        pairs.push(("temp", format!("{:.1}°C", temp as f64 / 10.0)));
    }
    if let (Some(now), Some(full_energy)) = (
        direct_file(base, &name, "energy_now").and_then(|v| v.parse::<u64>().ok()),
        direct_file(base, &name, "energy_full").and_then(|v| v.parse::<u64>().ok()),
    ) && full_energy > 0
    {
        pairs.push(("energy_now", now.to_string()));
        pairs.push(("energy_full", full_energy.to_string()));
        pairs.push(("wh", format!("{:.1} Wh", now as f64 / 1_000_000.0)));
        pairs.push(("watthours", format!("{:.1}", now as f64 / 1_000_000.0)));
        if let Some(design) =
            direct_file(base, &name, "energy_full_design").and_then(|v| v.parse::<u64>().ok())
            && design > 0
        {
            let health = full_energy as f64 * 100.0 / design as f64;
            if health <= 150.0 {
                let text = format!("{health:.1}");
                pairs.push((
                    "health_pct",
                    text.strip_suffix(".0").map(str::to_string).unwrap_or(text),
                ));
            }
        }
    }
    Some((display, vars_if_needed(pairs)))
}

/// `poweradapter` on Android by known power-supply names; only an
/// online adapter is shown, matching the Linux collector.
pub fn poweradapter() -> Option<(String, FastMap<String, String>)> {
    let base = "/sys/class/power_supply";
    for name in [
        "ac",
        "AC",
        "usb",
        "USB",
        "usb_c",
        "usb_pd",
        "usb_type_c",
        "charger",
        "wireless",
    ] {
        if direct_file(base, name, "online").as_deref() != Some("1") {
            continue;
        }
        if direct_file(base, name, "present").as_deref() == Some("0") {
            continue;
        }
        if direct_file(base, name, "scope")
            .is_some_and(|scope| scope.eq_ignore_ascii_case("Device"))
        {
            continue;
        }
        let kind = direct_file(base, name, "type").unwrap_or_else(|| name.to_string());
        let label = if kind.eq_ignore_ascii_case("mains") || name.eq_ignore_ascii_case("ac") {
            "AC"
        } else if kind.to_ascii_lowercase().contains("wireless") {
            "Wireless"
        } else {
            "USB-C"
        };
        let watts = direct_file(base, name, "power_now")
            .or_else(|| direct_file(base, name, "input_power_limit"))
            .and_then(|value| value.parse::<u64>().ok())
            .map(|microwatts| microwatts / 1_000_000)
            .filter(|&watts| watts > 0);
        let display = match watts {
            Some(watts) => format!("{label} ({watts} W)"),
            None => label.to_string(),
        };
        let mut pairs = vec![("online", "true".to_string()), ("type", kind)];
        if let Some(watts) = watts {
            pairs.push(("wattage", watts.to_string()));
        }
        if let Some(manufacturer) = direct_file(base, name, "manufacturer") {
            pairs.push(("manufacturer", manufacturer));
        }
        if let Some(model) = direct_file(base, name, "model_name") {
            pairs.push(("model", model));
        }
        if let Some(serial) = direct_file(base, name, "serial_number") {
            pairs.push(("serial", serial));
        }
        return Some((display, vars_if_needed(pairs)));
    }
    None
}
