use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let profile = crate::utils::read_first_line("/sys/firmware/acpi/platform_profile")?;
    if profile.is_empty() {
        return None;
    }
    let mut vars = FastMap::with_capacity(2);
    vars.insert("profile".into(), profile.clone());
    vars.insert("p".into(), profile.clone());
    Some((profile, vars))
}
