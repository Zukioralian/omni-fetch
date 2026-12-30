use super::*;

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

pub(super) fn os() -> Collected {
    let version = sysctl_str(c"kern.osproductversion")?;
    let build = sysctl_str(c"kern.osversion").unwrap_or_default();
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    let codename = macos_codename(&version).unwrap_or("");
    let mut name = String::from("macOS");
    let mut display = format!("macOS {version}");
    if !codename.is_empty() {
        display.push(' ');
        display.push('(');
        display.push_str(codename);
        display.push(')');
        name = format!("macOS {codename}");
    }
    if arch != "unknown" && !display.contains(&arch) {
        display.push_str(" [");
        display.push_str(&arch);
        display.push(']');
    }
    with_vars(
        display,
        &[
            ("n", name.clone()),
            ("name", "macOS".into()),
            ("v", version.clone()),
            ("version", version.clone()),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", "macos".into()),
            ("version_id", version),
            ("codename", codename.into()),
            ("build_id", build),
        ],
    )
}

pub(super) fn host() -> Collected {
    let model = hw_model()?;
    let pretty = marketing_name(model)
        .map(|n| n.to_string())
        .unwrap_or_else(|| model.to_string());
    // Serial needs IOKit. The default table only prints the marketing
    // name; skip the framework bring-up unless a template asked for vars
    // *and* we already paid for IOKit (another module loaded it).
    let serial = if needs_vars() && IOKIT_READY.load(Ordering::Relaxed) {
        iokit_first(c"IOPlatformExpertDevice", c"IOPlatformSerialNumber")
    } else {
        None
    };
    if !needs_vars() {
        return display_only(pretty);
    }
    let mut pairs = vec![
        ("name", pretty.clone()),
        ("version", model.to_string()),
        ("vendor", "Apple".into()),
        ("family", pretty.clone()),
        ("sku", model.to_string()),
    ];
    if let Some(s) = serial {
        pairs.push(("serial", s));
    }
    with_vars(pretty, &pairs)
}

pub(super) fn board() -> Collected {
    let model = hw_model()?;
    let board =
        iokit_first(c"IOPlatformExpertDevice", c"board-id").unwrap_or_else(|| model.to_string());
    with_vars(
        board.clone(),
        &[
            ("name", board),
            ("vendor", "Apple".into()),
            ("version", model.to_string()),
        ],
    )
}

pub(super) fn bios() -> Collected {
    let build = sysctl_str(c"kern.osversion")?;
    let release = sysctl_str(c"kern.osproductversion").unwrap_or_default();
    let display = if release.is_empty() {
        format!("iBoot {build}")
    } else {
        format!("iBoot {release} ({build})")
    };
    with_vars(
        display,
        &[
            ("vendor", "Apple".into()),
            ("version", build.clone()),
            ("date", String::new()),
            ("firmware", build),
        ],
    )
}

pub(super) fn chassis() -> Collected {
    let model = hw_model().unwrap_or_default();
    let name = chassis_from_model(model);
    with_vars(
        name.into(),
        &[
            ("type", name.into()),
            ("vendor", "Apple".into()),
            ("version", model.into()),
        ],
    )
}

pub(super) fn tpm() -> Collected {
    if is_apple_silicon() {
        return display_only("Secure Enclave".into());
    }
    if !iokit_names(c"AppleT2").is_empty() {
        return display_only("Apple T2".into());
    }
    None
}

pub(super) fn processes() -> Collected {
    let mut buf = Vec::new();
    let n = list_pids(&mut buf);
    if n == 0 {
        return None;
    }
    let procs = buf[..n].iter().filter(|&&p| p > 0).count();
    let s = procs.to_string();
    with_vars(s.clone(), &[("count", s.clone()), ("threads", s)])
}

pub(crate) fn packages() -> Collected {
    let mut display = String::new();
    let brew = {
        let n = count_dir_children(c"/opt/homebrew/Cellar");
        if n > 0 {
            n
        } else {
            count_dir_children(c"/usr/local/Cellar")
        }
    };
    let cask = {
        let n = count_dir_children(c"/opt/homebrew/Caskroom");
        if n > 0 {
            n
        } else {
            count_dir_children(c"/usr/local/Caskroom")
        }
    };
    let macports = count_dir_children(c"/opt/local/var/macports/software");
    let mut push = |count: usize, manager: &str| {
        if count == 0 {
            return;
        }
        if !display.is_empty() {
            display.push_str(", ");
        }
        use std::fmt::Write;
        let _ = write!(display, "{count} ({manager})");
    };
    push(brew, "brew");
    push(cask, "cask");
    push(macports, "macports");
    if display.is_empty() {
        return None;
    }
    with_vars(display.clone(), &[("count", display)])
}

pub(super) fn bootmgr() -> Collected {
    let name = if is_apple_silicon() {
        "iBoot"
    } else {
        "boot.efi"
    };
    display_only(name.into())
}

pub(super) fn initsystem() -> Collected {
    display_only("launchd".into())
}

pub(super) fn security() -> Collected {
    // csr_config: 0 means SIP fully enabled. Missing sysctl still
    // reports SIP as the macOS default.
    let sip = match sysctl_i32(c"kern.sip") {
        Some(0) => "SIP disabled",
        Some(_) => "SIP",
        None => match sysctl_u64(c"kern.secure_kernel") {
            Some(0) => "SIP disabled",
            _ => "SIP",
        },
    };
    display_only(sip.into())
}

// ---------------------------------------------------------------------------
// Visual
// ---------------------------------------------------------------------------

pub(super) fn appearance() -> &'static str {
    static CACHE: OnceLock<&'static str> = OnceLock::new();
    CACHE.get_or_init(|| {
        let key = match cfstr(c"AppleInterfaceStyle") {
            Some(k) => k,
            None => return "Light",
        };
        let val = unsafe {
            CFPreferencesCopyAppValue(key, cf_api().map(|a| a.prefs_any).unwrap_or(ptr::null()))
        };
        unsafe { CFRelease(key) };
        if val.is_null() {
            return "Light";
        }
        let s = cf_to_string(val);
        unsafe { CFRelease(val) };
        match s.as_deref() {
            Some("Dark") => "Dark",
            _ => "Light",
        }
    })
}

pub(super) fn de() -> Collected {
    display_only("Aqua".into())
}

pub(super) fn wm() -> Collected {
    display_only("WindowServer".into())
}

pub(super) fn theme() -> Collected {
    display_only(appearance().into())
}

pub(super) fn icons() -> Collected {
    display_only("SF Symbols".into())
}

pub(super) fn font() -> Collected {
    display_only(".AppleSystemUIFont".into())
}

pub(super) fn cursor() -> Collected {
    display_only("Fill".into())
}

pub(super) fn terminalfont() -> Collected {
    match utils::env_trimmed_str(c"TERM_PROGRAM") {
        Some("Apple_Terminal") => display_only("SF Mono".into()),
        Some("iTerm.app") => display_only("iTerm".into()),
        Some(other) => display_only(other.into()),
        None => None,
    }
}

pub(super) fn terminaltheme() -> Collected {
    display_only(appearance().into())
}

pub(super) fn wallpaper() -> Collected {
    let home = utils::env_bytes(c"HOME")?;
    let mut path = home.to_vec();
    if !path.ends_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(b"Library/Application Support/com.apple.wallpaper/Store/Index.plist");
    if utils::is_file_bytes(&path) {
        return display_only("macOS Wallpaper".into());
    }
    None
}
