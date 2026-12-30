use super::*;

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

pub(super) fn netadapter() -> Collected {
    unsafe {
        let mut ifap: *mut libc::ifaddrs = ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut names = Vec::new();
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) != 0
                && (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_name.is_null()
            {
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                if !name.starts_with("awdl")
                    && !name.starts_with("llw")
                    && !name.starts_with("utun")
                    && !name.starts_with("bridge")
                    && !names.iter().any(|n| n == &name)
                {
                    names.push(name);
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
        if names.is_empty() {
            None
        } else {
            names.sort();
            let display = names.join(", ");
            with_vars(display.clone(), &[("adapters", display)])
        }
    }
}

pub(super) fn wifi() -> Collected {
    // SSID via IO80211 / AppleBCMWLAN. Best-effort: interface name only
    // when the SSID is not in IORegistry (common in VMs).
    let ssid =
        iokit_first(c"IO80211Interface", c"SSID").or_else(|| iokit_first(c"Airport", c"SSID"));
    if let Some(ssid) = ssid {
        return with_vars(ssid.clone(), &[("ssid", ssid)]);
    }
    unsafe {
        let mut ifap: *mut libc::ifaddrs = ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut found = None;
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_name.is_null() {
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                if name.starts_with("en") && (ifa.ifa_flags as i32 & libc::IFF_UP) != 0 {
                    found = Some(name.into_owned());
                    break;
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
        found.filter(|n| n == "en0").map(|n| {
            let mut vars = FastMap::new();
            vars.insert("ssid".into(), n.clone());
            (n, vars)
        })
    }
}

pub(super) fn netio() -> Collected {
    unsafe {
        let mut ifap: *mut libc::ifaddrs = ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut rx = 0u64;
        let mut tx = 0u64;
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_LOOPBACK) == 0
                && !ifa.ifa_addr.is_null()
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_LINK
                && !ifa.ifa_data.is_null()
            {
                let data = &*(ifa.ifa_data as *const libc::if_data);
                rx = rx.saturating_add(data.ifi_ibytes as u64);
                tx = tx.saturating_add(data.ifi_obytes as u64);
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
        if rx == 0 && tx == 0 {
            return None;
        }
        let rx_fmt = utils::format_bytes(rx);
        let tx_fmt = utils::format_bytes(tx);
        let display = format!("RX: {rx_fmt} | TX: {tx_fmt}");
        with_vars(
            display,
            &[
                ("rx", rx_fmt),
                ("tx", tx_fmt),
                ("total", utils::format_bytes(rx + tx)),
            ],
        )
    }
}

// ---------------------------------------------------------------------------
// Detail
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Media / player: private MediaRemote framework, like fastfetch's
// media_apple.m, with external fallbacks.
//
// Honest limitation: since macOS 15.4 mediaremoted only serves
// now-playing data to clients whose bundle id / signing identifier
// starts with "com.apple." or that hold the private
// com.apple.mediaremote.now-playing-read-access entitlement.
// fastfetch works there because its build embeds a com.apple.*
// Info.plist and re-signs ad-hoc with that identifier; a plain
// cargo-built omni-fetch gets an empty dictionary instead. Fixing
