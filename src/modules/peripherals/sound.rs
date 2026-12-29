use crate::utils::read_to_string;
use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    if let Some(content) = read_to_string("/proc/asound/cards") {
        for line in content.lines() {
            if let Some((_, rest)) = line.split_once("]: ") {
                let name = rest.trim().to_string();
                let mut vars = FastMap::with_capacity(1);
                vars.insert("sound".into(), name.clone());
                return Some((name, vars));
            }
        }
    }
    None
}
