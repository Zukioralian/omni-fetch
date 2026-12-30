use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared getpwuid snapshot with shell. Both sources are
    // external text (passwd entry, $USER): sanitize before display
    // so a crafted value cannot inject terminal sequences.
    let user = match &crate::utils::passwd_entry().name {
        Some(name) => crate::utils::sanitize_external_text(name),
        None => crate::utils::env_string(c"USER")
            .map(|name| crate::utils::sanitize_external_text(&name))
            .unwrap_or_default(),
    };
    let user = if user.is_empty() {
        "user".to_string()
    } else {
        user
    };
    let mut vars = FastMap::with_capacity(1);
    vars.insert("user".into(), user.clone());
    Some((user, vars))
}
