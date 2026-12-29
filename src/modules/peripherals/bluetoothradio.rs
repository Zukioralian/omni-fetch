use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared /sys/class/bluetooth scan with bluetooth.
    for name in crate::utils::bluetooth_names() {
        if !name.contains(':') {
            let mut vars = FastMap::with_capacity(1);
            vars.insert("bluetoothradio".into(), name.clone());
            return Some((name.clone(), vars));
        }
    }
    None
}
