use super::*;

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

pub(super) fn os() -> Collected {
    let version = sysctl_str(c"kern.osproductversion")?;
    let build = sysctl_str(c"kern.osversion").unwrap_or_default();
    let arch = utils::uname_machine().unwrap_or("unknown").to_string();
    // kern.osproductversion is the marketing version on every
    // Darwin OS; only the name differs. iPadOS shares the iOS
    // target, so the device identifier decides, like fastfetch.
    #[cfg(target_os = "macos")]
    let os_name = "macOS";
    #[cfg(target_os = "tvos")]
    let os_name = "tvOS";
    #[cfg(target_os = "ios")]
    let os_name = if hw_model().is_some_and(|m| m.starts_with("iPad")) {
        "iPadOS"
    } else {
        "iOS"
    };
    let codename = if os_name == "macOS" {
        macos_codename(&version).unwrap_or("")
    } else {
        ""
    };
    let mut name = String::from(os_name);
    let mut display = format!("{os_name} {version}");
    if !codename.is_empty() {
        display.push(' ');
        display.push('(');
        display.push_str(codename);
        display.push(')');
        name = format!("{os_name} {codename}");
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
            ("name", os_name.into()),
            ("v", version.clone()),
            ("version", version.clone()),
            ("a", arch.clone()),
            ("arch", arch),
            ("id", os_name.to_ascii_lowercase()),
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
    // kern.osversion/osproductversion are the macOS build, not
    // firmware; printing them as "iBoot <version> (<build>)" was a
    // fabricated firmware version (and Intel Macs have no iBoot at
    // all). The real system firmware version is the
    // IOPlatformExpertDevice "firmware-version" property
    // ("iBoot-…"/"mBoot-…" on Apple silicon, a dotted EFI version
    // on Intel). Without it the module is unavailable.
    let firmware = iokit_first(c"IOPlatformExpertDevice", c"firmware-version")?;
    let firmware = firmware.trim().trim_end_matches('\0').trim();
    if firmware.is_empty() {
        return None;
    }
    let (kind, version) = match firmware.split_once('-') {
        Some((kind @ ("iBoot" | "mBoot"), version)) if !version.is_empty() => {
            (kind, version.to_string())
        }
        _ if is_apple_silicon() => ("iBoot", firmware.to_string()),
        _ => ("UEFI", firmware.to_string()),
    };
    let display = format!("Apple {kind} {version}");
    with_vars(
        display,
        &[
            ("vendor", "Apple".into()),
            ("version", version.clone()),
            ("date", String::new()),
            ("type", kind.into()),
            ("release", version),
        ],
    )
}

pub(super) fn chassis() -> Collected {
    let model = hw_model().unwrap_or_default();
    // Unknown identifier: an internal battery still proves a laptop
    // (future MacBooks), but nothing proves a desktop, so that case
    // stays unavailable instead of defaulting to "Desktop".
    let name = chassis_from_model(model).or_else(|| {
        if has_internal_battery() {
            Some("Laptop")
        } else {
            None
        }
    })?;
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

// Jailbreak bootstraps are dpkg-based (rootless under /var/jb,
// rootful at /). Count installed stanzas in the status file, the
// source fastfetch's iOS packages detector reads (MIT).
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) fn packages() -> Collected {
    for path in ["/var/jb/var/lib/dpkg/status", "/var/lib/dpkg/status"] {
        if let Some(content) = utils::read_to_string(path) {
            let n = content
                .lines()
                .filter(|l| l.starts_with("Package:"))
                .count();
            if n > 0 {
                let display = format!("{n} (dpkg)");
                return with_vars(display.clone(), &[("count", display)]);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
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
    let name = if is_apple_silicon() || cfg!(any(target_os = "ios", target_os = "tvos")) {
        "iBoot"
    } else {
        "boot.efi"
    };
    display_only(name.into())
}

pub(super) fn initsystem() -> Collected {
    display_only("launchd".into())
}

// No SIP/CSR on iOS/tvOS; AMFI state has no honest one-word
// readout here, so the module stays unavailable.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn security() -> Collected {
    None
}

#[cfg(target_os = "macos")]
pub(super) fn security() -> Collected {
    // The kernel's active CSR config is the only honest source:
    // config 0 is SIP fully enabled, CSR_DISABLE_FLAGS is disabled,
    // anything else is partial. When it cannot be read the module
    // is unavailable instead of claiming SIP is on.
    let config = csr_active_config()?;
    display_only(sip_label(config).into())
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
    #[cfg(target_os = "macos")]
    return display_only("Aqua".into());
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    display_only("SpringBoard".into())
}

pub(super) fn wm() -> Collected {
    #[cfg(target_os = "macos")]
    return display_only("WindowServer".into());
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    display_only("SpringBoard".into())
}

pub(super) fn theme() -> Collected {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    return None;
    #[cfg(target_os = "macos")]
    display_only(appearance().into())
}

pub(super) fn icons() -> Collected {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    return None;
    #[cfg(target_os = "macos")]
    display_only("SF Symbols".into())
}

pub(super) fn font() -> Collected {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    return None;
    #[cfg(target_os = "macos")]
    display_only(".AppleSystemUIFont".into())
}

pub(super) fn cursor() -> Collected {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    return None;
    #[cfg(target_os = "macos")]
    display_only("Fill".into())
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn terminalfont() -> Collected {
    None
}

#[cfg(target_os = "macos")]
pub(super) fn terminalfont() -> Collected {
    match utils::env_trimmed_str(c"TERM_PROGRAM") {
        Some("Apple_Terminal") => display_only("SF Mono".into()),
        Some("iTerm.app") => display_only("iTerm".into()),
        Some(other) => display_only(other.into()),
        None => None,
    }
}

pub(super) fn terminaltheme() -> Collected {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    return None;
    #[cfg(target_os = "macos")]
    display_only(appearance().into())
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn wallpaper() -> Collected {
    None
}

#[cfg(target_os = "macos")]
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
