use super::*;

/// `os` on Android: `Android 17 [aarch64]`, never the kernel release
/// (that is the `kernel` module's job). The `id` var is `android`,
/// which is also what selects the Android logo.
pub fn os() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let arch = crate::utils::uname_machine()
        .unwrap_or("unknown")
        .to_string();
    let base = if props.release.is_empty() {
        "Android".to_string()
    } else {
        format!("Android {}", props.release)
    };
    let display = if arch != "unknown" {
        format!("{base} [{arch}]")
    } else {
        base
    };
    let mut vars = FastMap::with_capacity(12);
    vars.insert("n".into(), "Android".into());
    vars.insert("name".into(), "Android".into());
    vars.insert("v".into(), props.release.clone());
    vars.insert("version".into(), props.release.clone());
    vars.insert("a".into(), arch.clone());
    vars.insert("arch".into(), arch);
    vars.insert("id".into(), "android".into());
    if !props.sdk.is_empty() {
        vars.insert("sdk".into(), props.sdk.clone());
        vars.insert("version_id".into(), props.sdk.clone());
    }
    if !props.build_id.is_empty() {
        vars.insert("build_id".into(), props.build_id.clone());
    }
    vars.insert("val".into(), display.clone());
    vars.insert("value".into(), display.clone());
    Some((display, vars))
}

/// `host` on Android: the marketing name when the vendor publishes
/// one (`POCO C85`), otherwise manufacturer + model. The model code
/// stays available as `{model}` either way.
pub fn host() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let model = if !props.model.is_empty() {
        props.model.clone()
    } else if !props.device.is_empty() {
        props.device.clone()
    } else {
        return None;
    };
    let vendor = if !props.manufacturer.is_empty() {
        props.manufacturer.clone()
    } else {
        props.brand.clone()
    };
    let display = if !props.marketname.is_empty() {
        props.marketname.clone()
    } else if vendor.is_empty()
        || model
            .to_ascii_lowercase()
            .starts_with(&vendor.to_ascii_lowercase())
    {
        model.clone()
    } else {
        format!("{vendor} {model}")
    };
    let vars = vars_if_needed(vec![
        ("name", display.clone()),
        ("model", model),
        ("marketname", props.marketname.clone()),
        ("vendor", vendor),
        ("manufacturer", props.manufacturer.clone()),
        ("brand", props.brand.clone()),
        ("device", props.device.clone()),
        ("product", props.product_name.clone()),
        ("board", props.board.clone()),
    ]);
    Some((display, vars))
}

/// `board` on Android: the SoC, with the platform codename when it
/// differs from the SoC model (`MediaTek MT6769 (mt6768)`). The old
/// board codename (`dew`) stays in `{board}`.
pub fn board() -> Option<(String, FastMap<String, String>)> {
    let props = props();
    let platform = props.platform_name().to_string();
    let display = match props.soc_name() {
        Some(soc) => {
            if !platform.is_empty()
                && !soc
                    .to_ascii_lowercase()
                    .contains(&platform.to_ascii_lowercase())
            {
                format!("{soc} ({platform})")
            } else {
                soc
            }
        }
        None if !platform.is_empty() => platform.clone(),
        None if !props.board.is_empty() => props.board.clone(),
        None => return None,
    };
    let vars = vars_if_needed(vec![
        ("name", display.clone()),
        ("vendor", normalize_soc_vendor(&props.soc_manufacturer)),
        ("model", props.soc_model.clone()),
        ("soc", props.soc_model.clone()),
        ("platform", platform),
        ("hardware", props.hardware.clone()),
        ("device", props.device.clone()),
        ("board", props.board.clone()),
    ]);
    Some((display, vars))
}

/// Termux dpkg status path under `$PREFIX`, when running in Termux.
pub(super) fn termux_dpkg_status() -> Option<String> {
    let prefix = crate::utils::env_string(c"PREFIX")?;
    if prefix.is_empty() {
        return None;
    }
    // A stray $PREFIX from another environment is not Termux;
    // counting its dpkg database under the termux label would
    // be a false claim.
    let home = crate::utils::env_string(c"HOME");
    if !is_termux_env(Some(&prefix), home.as_deref()) {
        return None;
    }
    Some(format!("{prefix}/var/lib/dpkg/status"))
}

/// Count installed packages in a dpkg status file: one
/// `Status: install ok installed` line per installed package.
pub fn count_dpkg_status(content: &str) -> usize {
    // `hold ok installed` is installed too; counting only the
    // `install` form undercounts held packages.
    content
        .lines()
        .filter(|line| {
            let line = line.trim();
            line == "Status: install ok installed" || line == "Status: hold ok installed"
        })
        .count()
}

/// `packages` on Android: Termux packages (dpkg under `$PREFIX`).
/// Outside Termux there is no user package database to count
/// honestly, so the module is empty rather than inventing a number
/// from `/data/app` (not readable without root anyway).
pub fn packages() -> Option<(String, FastMap<String, String>)> {
    let path = termux_dpkg_status()?;
    let content = crate::utils::read_to_string(&path)?;
    let count = count_dpkg_status(&content);
    if count == 0 {
        return None;
    }
    let display = format!("{count} (termux)");
    let vars = vars_if_needed(vec![
        ("count", display.clone()),
        ("termux", count.to_string()),
    ]);
    Some((display, vars))
}

/// `initsystem` on Android is always Android init (PID 1); the Linux
/// collector's fallback would claim systemd, which is never true here.
pub fn initsystem() -> Option<(String, FastMap<String, String>)> {
    Some(("init".to_string(), FastMap::new()))
}
