use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared operstate snapshot with netio.
    let mut adapters = Vec::new();
    for iface in crate::utils::net_ifaces() {
        if iface.name == "lo" {
            continue;
        }
        if iface.operstate() == Some("up") {
            adapters.push(iface.name.clone());
        }
    }
    adapters.sort();
    if adapters.is_empty() {
        None
    } else {
        let display = adapters.join(", ");
        let mut vars = FastMap::with_capacity(1);
        vars.insert("adapters".into(), display.clone());
        Some((display, vars))
    }
}
