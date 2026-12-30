use super::*;

pub(super) fn battery() -> Collected {
    let blob = unsafe { IOPSCopyPowerSourcesInfo() };
    if blob.is_null() {
        return None;
    }
    let _blob = CfRet(blob);
    let list = unsafe { IOPSCopyPowerSourcesList(blob) };
    if list.is_null() {
        return None;
    }
    let _list = CfRet(list);
    let n = unsafe { CFArrayGetCount(list) };
    let mut displays = Vec::new();
    let mut vars = FastMap::new();
    for i in 0..n {
        let ps = unsafe { CFArrayGetValueAtIndex(list, i) };
        if ps.is_null() {
            continue;
        }
        let desc = unsafe { IOPSGetPowerSourceDescription(blob, ps) };
        if desc.is_null() {
            continue;
        }
        let ty = dict_string(desc, c"Type").unwrap_or_default();
        if !ty.is_empty() && ty != "InternalBattery" && ty != "Battery" {
            continue;
        }
        let cur = dict_i64(desc, c"Current Capacity");
        let max = dict_i64(desc, c"Max Capacity");
        let charging = dict_bool(desc, c"Is Charging").unwrap_or(false);
        let state = dict_string(desc, c"Power Source State").unwrap_or_default();
        let pct = match (cur, max) {
            (Some(c), Some(m)) if m > 0 => c * 100 / m,
            _ => dict_i64(desc, c"Current Capacity").unwrap_or(0),
        };
        if pct <= 0 && cur.is_none() {
            continue;
        }
        let status = if charging {
            "Charging"
        } else if state == "AC Power" {
            "AC"
        } else {
            "Discharging"
        };
        displays.push(format!("{pct}% [{status}]"));
        vars.insert("pct".into(), pct.to_string());
        vars.insert("status".into(), status.into());
        if let Some(h) = dict_string(desc, c"BatteryHealth") {
            vars.insert("health".into(), h);
        }
    }
    if displays.is_empty() {
        None
    } else {
        Some((displays.join(", "), vars))
    }
}

pub(super) fn poweradapter() -> Collected {
    let blob = unsafe { IOPSCopyPowerSourcesInfo() };
    if blob.is_null() {
        return None;
    }
    let _blob = CfRet(blob);
    let list = unsafe { IOPSCopyPowerSourcesList(blob) };
    if list.is_null() {
        return None;
    }
    let _list = CfRet(list);
    let n = unsafe { CFArrayGetCount(list) };
    for i in 0..n {
        let ps = unsafe { CFArrayGetValueAtIndex(list, i) };
        if ps.is_null() {
            continue;
        }
        let desc = unsafe { IOPSGetPowerSourceDescription(blob, ps) };
        if desc.is_null() {
            continue;
        }
        let state = dict_string(desc, c"Power Source State").unwrap_or_default();
        if state == "AC Power" {
            let watts =
                dict_i64(desc, c"Watts").or_else(|| dict_f64(desc, c"Watts").map(|w| w as i64));
            let display = match watts {
                Some(w) if w > 0 => format!("Connected ({w} W)"),
                _ => "Connected".into(),
            };
            return display_only(display);
        }
    }
    display_only("Disconnected".into())
}

pub(super) fn powerprofile() -> Collected {
    match sysctl_i32(c"kern.powermanagement.lowpowermode") {
        Some(1) => display_only("Low Power".into()),
        Some(_) => display_only("Automatic".into()),
        None => display_only("Automatic".into()),
    }
}
