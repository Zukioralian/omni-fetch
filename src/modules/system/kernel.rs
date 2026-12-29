use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let release = crate::utils::uname_release()?.to_string();
    let mut vars = FastMap::with_capacity(1);
    vars.insert("release".into(), release.clone());
    Some((release, vars))
}
