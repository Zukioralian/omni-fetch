use super::*;

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

/// Virtual interfaces whose traffic is already counted on the
/// physical interface underneath (VPN tunnels, AWDL/LLW peer links,
/// bridges and their members, VM/vlan aggregates), or that are not
/// user traffic at all (anpi/ap management links, gif/stf tunnels).
/// Summing them double-counts; listing them as adapters is noise.
pub(super) fn is_virtual_iface(name: &str) -> bool {
    [
        "awdl", "llw", "utun", "bridge", "gif", "stf", "anpi", "ap", "p2p", "vmenet", "vmnet",
        "vlan", "bond",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// Whether an interface's counters belong in the netio total: up,
/// not loopback, not virtual. Down interfaces keep stale counters
/// from before they dropped, matching the Linux operstate filter.
pub(super) fn netio_counted(name: &str, flags: i32) -> bool {
    flags & libc::IFF_UP != 0 && flags & libc::IFF_LOOPBACK == 0 && !is_virtual_iface(name)
}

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
                if !is_virtual_iface(&name) && !names.iter().any(|n| n == &name) {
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

/// `struct if_data64` from <net/if_var.h>: the 64-bit counterpart of
/// the `if_data` getifaddrs hands out, whose byte counters are
/// 32-bit and wrap every 4 GiB.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IfData64 {
    ifi_type: u8,
    ifi_typelen: u8,
    ifi_physical: u8,
    ifi_addrlen: u8,
    ifi_hdrlen: u8,
    ifi_recvquota: u8,
    ifi_xmitquota: u8,
    ifi_unused1: u8,
    ifi_mtu: u32,
    ifi_metric: u32,
    ifi_baudrate: u64,
    ifi_ipackets: u64,
    ifi_ierrors: u64,
    ifi_opackets: u64,
    ifi_oerrors: u64,
    ifi_collisions: u64,
    ifi_ibytes: u64,
    ifi_obytes: u64,
    ifi_imcasts: u64,
    ifi_omcasts: u64,
    ifi_iqdrops: u64,
    ifi_noproto: u64,
    ifi_recvtiming: u32,
    ifi_xmittiming: u32,
    ifi_lastchange: [i32; 2],
}

/// `struct ifmibdata` from <net/if_mib.h>.
#[repr(C)]
#[derive(Clone, Copy)]
struct IfMibData {
    ifmd_name: [u8; 16],
    ifmd_pcount: i32,
    ifmd_flags: i32,
    ifmd_snd_len: i32,
    ifmd_snd_maxlen: i32,
    ifmd_snd_drops: i32,
    ifmd_filler: [i32; 4],
    ifmd_data: IfData64,
}

const _: () = assert!(size_of::<IfData64>() == 128);
const _: () = assert!(size_of::<IfMibData>() == 184);

/// 64-bit byte counters for one interface via the IFMIB sysctl
/// (net.link.generic.ifdata.<index>.general). NET_RT_IFLIST2 also
/// carries if_data64, but recent macOS truncates its byte counters
/// at 4 GiB and batches them to whole KiB; IFMIB does neither.
/// The name the kernel echoes back must match the interface asked
/// for, so a layout drift yields "unavailable", not wrong numbers.
fn ifmib_counters(name: &CStr) -> Option<(u64, u64)> {
    // CTL_NET, PF_LINK, NETLINK_GENERIC, IFMIB_IFDATA, index,
    // IFDATA_GENERAL (<sys/sysctl.h>, <net/if_mib.h>).
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return None;
    }
    let mut mib: [i32; 6] = [4, libc::PF_LINK, 0, 2, index as i32, 1];
    let mut data: IfMibData = unsafe { std::mem::zeroed() };
    let mut len = size_of::<IfMibData>();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            (&raw mut data).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len < size_of::<IfMibData>() {
        return None;
    }
    let echoed = CStr::from_bytes_until_nul(&data.ifmd_name).ok()?;
    if echoed != name {
        return None;
    }
    Some((data.ifmd_data.ifi_ibytes, data.ifmd_data.ifi_obytes))
}

pub(super) fn netio() -> Collected {
    let mut ifaces: Vec<(String, i32)> = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_name.is_null()
                && !ifa.ifa_addr.is_null()
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_LINK
            {
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                if !ifaces.iter().any(|(n, _)| n == &name) {
                    ifaces.push((name, ifa.ifa_flags as i32));
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    let mut rx = 0u64;
    let mut tx = 0u64;
    let mut counted = 0usize;
    for (name, flags) in &ifaces {
        if !netio_counted(name, *flags) {
            continue;
        }
        let Ok(cname) = std::ffi::CString::new(name.as_str()) else {
            continue;
        };
        if let Some((ibytes, obytes)) = ifmib_counters(&cname) {
            rx = rx.saturating_add(ibytes);
            tx = tx.saturating_add(obytes);
            counted += 1;
        }
    }
    if counted == 0 || (rx == 0 && tx == 0) {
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
            ("total", utils::format_bytes(rx.saturating_add(tx))),
        ],
    )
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
