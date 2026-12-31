use super::*;
use std::sync::LazyLock;

struct BatteryReading {
    pct: i64,
    status: &'static str,
    charging: bool,
}

#[derive(Default)]
struct PowerSources {
    on_ac: bool,
    has_internal_battery: bool,
    batteries: Vec<BatteryReading>,
    first_battery_health: Option<String>,
}

// Keep only owned data; the IOPS descriptions borrow from the CF snapshot.
static POWER_SOURCES: LazyLock<PowerSources> = LazyLock::new(|| {
    let mut sources = PowerSources::default();
    for_each_power_source(|desc| {
        let state = dict_string(desc, c"Power Source State");
        sources.on_ac |= state.as_deref() == Some("AC Power");
        if !is_internal_battery(desc) {
            return;
        }
        sources.has_internal_battery = true;
        let Some(pct) = battery_pct(
            dict_i64(desc, c"Current Capacity"),
            dict_i64(desc, c"Max Capacity"),
        ) else {
            return;
        };
        let charging = dict_bool(desc, c"Is Charging").unwrap_or(false);
        let charged = dict_bool(desc, c"Is Charged").unwrap_or(false);
        let status = battery_status(charging, charged, state.as_deref().unwrap_or_default());
        if sources.batteries.is_empty() {
            sources.first_battery_health = dict_string(desc, c"BatteryHealth");
        }
        sources.batteries.push(BatteryReading {
            pct,
            status,
            charging,
        });
    });
    sources
});

/// Run `f` over every IOPS power-source description dictionary.
fn for_each_power_source(mut f: impl FnMut(CfDictRef)) {
    let blob = unsafe { IOPSCopyPowerSourcesInfo() };
    if blob.is_null() {
        return;
    }
    let _blob = CfRet(blob);
    let list = unsafe { IOPSCopyPowerSourcesList(blob) };
    if list.is_null() {
        return;
    }
    let _list = CfRet(list);
    let n = unsafe { CFArrayGetCount(list) };
    for i in 0..n {
        let ps = unsafe { CFArrayGetValueAtIndex(list, i) };
        if ps.is_null() {
            continue;
        }
        let desc = unsafe { IOPSGetPowerSourceDescription(blob, ps) };
        if !desc.is_null() {
            f(desc);
        }
    }
}

fn is_internal_battery(desc: CfDictRef) -> bool {
    let ty = dict_string(desc, c"Type").unwrap_or_default();
    (ty == "InternalBattery" || ty == "Battery") && dict_bool(desc, c"Is Present").unwrap_or(true)
}

pub(super) fn has_internal_battery() -> bool {
    POWER_SOURCES.has_internal_battery
}

/// Charge percentage from IOPS capacities. Max is normally 100 (the
/// values are already percentages), but the ratio is computed and
/// rounded either way and clamped: a calibrating battery can report
/// current above max, and >100% is not a displayable charge. When
/// max is missing, current only counts if it is itself a plausible
/// percentage.
pub(super) fn battery_pct(current: Option<i64>, max: Option<i64>) -> Option<i64> {
    let current = current?;
    match max {
        Some(max) if max > 0 => {
            let pct = (i128::from(current) * 100 + i128::from(max) / 2) / i128::from(max);
            Some(pct.clamp(0, 100) as i64)
        }
        _ => (0..=100).contains(&current).then_some(current),
    }
}

/// Battery status without inventing a state: an unrecognised power
/// source state is "Unknown", not "Discharging", and a full battery
/// on AC is "Full", not merely "AC".
pub(super) fn battery_status(charging: bool, charged: bool, state: &str) -> &'static str {
    if charging {
        "Charging"
    } else if charged {
        "Full"
    } else {
        match state {
            "AC Power" => "AC",
            "Battery Power" => "Discharging",
            _ => "Unknown",
        }
    }
}

pub(super) fn battery() -> Collected {
    let sources = &*POWER_SOURCES;
    let &BatteryReading {
        pct,
        status,
        charging,
    } = sources.batteries.first()?;
    let display = sources
        .batteries
        .iter()
        .map(|b| format!("{}% [{}]", b.pct, b.status))
        .collect::<Vec<_>>()
        .join(", ");
    let mut vars = FastMap::new();
    vars.insert("pct".into(), pct.to_string());
    vars.insert("p".into(), pct.to_string());
    vars.insert("status".into(), status.into());
    vars.insert("s".into(), status.into());
    vars.insert("charging".into(), charging.to_string());
    vars.insert("discharging".into(), (status == "Discharging").to_string());
    if let Some(health) = &sources.first_battery_health {
        vars.insert("health".into(), health.clone());
    }
    Some((display, vars))
}

#[derive(Default)]
struct AdapterDetails {
    watts: Option<i64>,
    name: Option<String>,
    manufacturer: Option<String>,
}

pub(super) fn poweradapter() -> Collected {
    let sources = &*POWER_SOURCES;
    if !sources.on_ac {
        // Only a battery running on its own charge proves the
        // adapter is disconnected. A desktop/VM with no power
        // sources at all is not "Disconnected"; it is unknown.
        return sources
            .has_internal_battery
            .then(|| display_only("Disconnected".into()))?;
    }
    // Wattage/name live in the external adapter details, not in the
    // battery's description dictionary. Query only for an AC adapter.
    static DETAILS: LazyLock<AdapterDetails> = LazyLock::new(|| {
        let details = unsafe { IOPSCopyExternalPowerAdapterDetails() };
        let _details = CfRet(details);
        if details.is_null() {
            return AdapterDetails::default();
        }
        AdapterDetails {
            watts: dict_i64(details, c"Watts")
                .or_else(|| dict_f64(details, c"Watts").map(|w| w.round() as i64))
                .filter(|&w| w > 0),
            name: dict_string(details, c"Name"),
            manufacturer: dict_string(details, c"Manufacturer"),
        }
    });
    let watts = DETAILS.watts;
    let display = match watts {
        Some(w) => format!("Connected ({w} W)"),
        None => "Connected".into(),
    };
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(4);
    vars.insert("online".into(), "true".into());
    if let Some(w) = watts {
        vars.insert("wattage".into(), w.to_string());
    }
    if let Some(name) = &DETAILS.name {
        vars.insert("model".into(), name.clone());
    }
    if let Some(manufacturer) = &DETAILS.manufacturer {
        vars.insert("manufacturer".into(), manufacturer.clone());
    }
    Some((display, vars))
}

/// Power profile from the low/high power mode sysctls. A missing or
/// unrecognised value is unavailable, not "Automatic".
pub(super) fn powerprofile_label(low: Option<i32>, high: Option<i32>) -> Option<&'static str> {
    if high == Some(1) {
        Some("High Power")
    } else {
        match low {
            Some(1) => Some("Low Power"),
            Some(0) => Some("Automatic"),
            _ => None,
        }
    }
}

pub(super) fn powerprofile() -> Collected {
    let label = powerprofile_label(
        sysctl_i32(c"kern.powermanagement.lowpowermode"),
        sysctl_i32(c"kern.powermanagement.highpowermode"),
    )?;
    with_vars(
        label.into(),
        &[("profile", label.into()), ("p", label.into())],
    )
}
