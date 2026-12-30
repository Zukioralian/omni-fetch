use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared operstate snapshot with netio. `unknown` + IFF_UP
    // (tun/WireGuard) counts as up; `down`/`dormant` do not.
    let mut adapters = Vec::new();
    for iface in crate::utils::net_ifaces() {
        if iface.name == "lo" {
            continue;
        }
        if iface.is_up() {
            adapters.push(crate::utils::sanitize_external_text(&iface.name));
        }
    }
    adapters.sort();
    adapters.dedup();
    if adapters.is_empty() {
        None
    } else {
        let display = adapters.join(", ");
        let mut vars = FastMap::with_capacity(1);
        vars.insert("adapters".into(), display.clone());
        Some((display, vars))
    }
}
