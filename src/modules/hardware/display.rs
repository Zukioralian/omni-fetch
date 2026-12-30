use crate::utils::{FastMap, FastMapExt as _};

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // Shared DRM connector snapshot with resolution/monitor.
    let mut displays = Vec::new();
    for entry in crate::utils::drm_entries() {
        if entry.is_connector && entry.active {
            let connector = entry
                .name
                .split_once('-')
                .map(|(_, c)| c)
                .unwrap_or(&entry.name);
            // EDID names and connector strings are external text.
            let label = crate::utils::sanitize_external_text(
                entry.edid_name().unwrap_or(connector),
            );
            if label.is_empty() {
                continue;
            }
            match &entry.mode {
                Some(mode) => displays.push(format!(
                    "{} @ {}",
                    label,
                    crate::utils::sanitize_external_text(mode)
                )),
                None => displays.push(label),
            }
        }
    }

    if displays.is_empty() {
        None
    } else {
        let display = displays.join(", ");
        let mut vars = FastMap::with_capacity(1);
        vars.insert("display".into(), display.clone());
        Some((display, vars))
    }
}
