use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let v = env!("CARGO_PKG_VERSION").to_string();
    let mut vars = FastMap::with_capacity(1);
    vars.insert("version".into(), v.clone());
    Some((v, vars))
}
