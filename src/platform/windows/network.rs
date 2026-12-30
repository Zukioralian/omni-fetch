//! Adapters, IP, DNS, Wi-Fi, netio, public IP, weather.
//! iphlpapi/ws2_32 are LoadLibrary'd only when these modules run.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use crate::utils;
use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::OnceLock;
use std::time::Instant;

type GetAdapters = unsafe extern "system" fn(u32, u32, *mut c_void, *mut u8, *mut u32) -> u32;

fn get_adapters() -> Option<GetAdapters> {
    static API: OnceLock<Option<GetAdapters>> = OnceLock::new();
    *API.get_or_init(|| {
        let h = load_lib("iphlpapi.dll")?;
        proc_addr(h, b"GetAdaptersAddresses\0")
    })
}

fn adapters_blob() -> Option<&'static [u64]> {
    static CACHE: OnceLock<Option<Vec<u64>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let get = get_adapters()?;
            let mut size = 16 * 1024u32;
            for _ in 0..3 {
                let words = (size as usize).div_ceil(8);
                let mut buf = vec![0u64; words];
                let rc = unsafe {
                    get(
                        AF_UNSPEC,
                        GAA_FLAG_INCLUDE_PREFIX,
                        ptr::null_mut(),
                        buf.as_mut_ptr().cast(),
                        &mut size,
                    )
                };
                if rc == 0 {
                    buf.truncate((size as usize).div_ceil(8));
                    return Some(buf);
                }
                if rc != ERROR_MORE_DATA {
                    return None;
                }
            }
            None
        })
        .as_deref()
}

fn foreach_adapter(mut f: impl FnMut(&IpAdapterAddresses)) {
    let Some(buf) = adapters_blob() else {
        return;
    };
    if std::mem::size_of_val(buf) < size_of::<IpAdapterAddresses>() {
        return;
    }
    let mut cur = buf.as_ptr() as *const IpAdapterAddresses;
    while !cur.is_null() {
        let a = unsafe { &*cur };
        f(a);
        cur = a.next;
    }
}

pub(super) fn netadapter() -> Collected {
    let mut names = Vec::new();
    foreach_adapter(|a| {
        if a.if_type == IF_TYPE_SOFTWARE_LOOPBACK || a.oper_status != IF_OPER_UP {
            return;
        }
        if let Some(n) = utf16_to_string(a.friendly_name)
            && !names.contains(&n)
        {
            names.push(n);
        }
    });
    if names.is_empty() {
        None
    } else {
        let display = names.join(", ");
        with_vars(display.clone(), &[("adapters", display)])
    }
}

fn ip_from_sockaddr(sa: *mut Sockaddr) -> Option<String> {
    if sa.is_null() {
        return None;
    }
    let family = unsafe { (*sa).family };
    if family == AF_INET as u16 {
        let sin = unsafe { &*(sa as *const SockaddrIn) };
        let b = sin.addr.to_ne_bytes();
        Some(format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]))
    } else if family == 23 {
        // AF_INET6
        let bytes = unsafe { std::slice::from_raw_parts((sa as *const u8).add(8), 16) };
        if bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0x80 {
            return None;
        }
        let mut parts = [0u16; 8];
        for i in 0..8 {
            parts[i] = u16::from_be_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        }
        Some(format!(
            "{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}",
            parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6], parts[7]
        ))
    } else {
        None
    }
}

/// Candidate score for `localip`, higher wins. The first
/// unicast address of the first up adapter used to win, which
/// is an APIPA 169.254 address, a VPN tunnel address, or a
/// virtual-switch address as often as the LAN one. A gateway
/// on the adapter is the strongest signal it carries the
/// default route; APIPA/link-local/loopback never win over a
/// real address.
fn ip_candidate_score(ip: &str, has_gateway: bool, if_type: u32) -> Option<i32> {
    use std::net::IpAddr;
    let addr: IpAddr = ip.parse().ok()?;
    let mut score = match addr {
        IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
                return None;
            }
            let o = v4.octets();
            if o[0] == 169 && o[1] == 254 {
                10 // APIPA: no DHCP lease, last resort
            } else if v4.is_private() {
                100
            } else if o[0] == 100 && (64..128).contains(&o[1]) {
                80 // CGNAT
            } else {
                90
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return None;
            }
            let seg = v6.segments();
            if seg[0] & 0xffc0 == 0xfe80 {
                return None; // link-local
            }
            if seg[0] & 0xfe00 == 0xfc00 {
                60 // unique local
            } else {
                70
            }
        }
    };
    if has_gateway {
        score += 20;
    }
    match if_type {
        6 | 71 => score += 5,    // ethernet / 802.11
        23 | 131 => score -= 20, // PPP / tunnel (VPN)
        _ => {}
    }
    Some(score)
}

pub(super) fn localip() -> Collected {
    let mut best: Option<(i32, String, String)> = None;
    foreach_adapter(|a| {
        if a.if_type == IF_TYPE_SOFTWARE_LOOPBACK || a.oper_status != IF_OPER_UP {
            return;
        }
        let name = utf16_to_string(a.friendly_name).unwrap_or_default();
        let has_gateway = !a.first_gateway.is_null();
        let mut uni = a.first_unicast;
        while !uni.is_null() {
            let u = unsafe { &*uni };
            if let Some(ip) = ip_from_sockaddr(u.addr)
                && let Some(score) = ip_candidate_score(&ip, has_gateway, a.if_type)
                && best.as_ref().is_none_or(|(s, _, _)| score > *s)
            {
                best = Some((score, ip, name.clone()));
            }
            uni = u.next;
        }
    });
    let (_, ip, ifname) = best?;
    let display = format!("{ip} ({ifname})");
    with_vars(display.clone(), &[("ip", display), ("ifname", ifname)])
}

pub(super) fn dns() -> Collected {
    let mut servers = Vec::new();
    foreach_adapter(|a| {
        if a.if_type == IF_TYPE_SOFTWARE_LOOPBACK || a.oper_status != IF_OPER_UP {
            return;
        }
        let mut d = a.first_dns;
        while !d.is_null() {
            let rec = unsafe { &*d };
            if let Some(ip) = ip_from_sockaddr(rec.addr)
                && !servers.contains(&ip)
            {
                servers.push(ip);
            }
            d = rec.next;
        }
    });
    if servers.is_empty() {
        None
    } else {
        let display = servers.join(", ");
        with_vars(display.clone(), &[("dns", display)])
    }
}

/// SSID of the connected WLAN interface via wlanapi.
///
/// The adapter friendly name from `GetAdaptersAddresses` is the
/// interface label ("Wi-Fi"), not the network name; showing it as
/// the SSID was the bug. `WlanQueryInterface` with
/// `wlan_intf_opcode_current_connection` returns
/// `WLAN_CONNECTION_ATTRIBUTES`, whose association block carries
/// the raw SSID bytes. wlanapi loads only when wifi runs, like
/// iphlpapi/ws2_32 here. No connected interface (or no WLAN
/// service) is an honest empty row, never the adapter name.
pub(super) fn wifi() -> Collected {
    // WLAN_INTERFACE_INFO: GUID (16) + description [u16; 256] +
    // state u32. The list header is two u32s (count, index).
    const INFO_SIZE: usize = 16 + 512 + 4;
    const STATE_CONNECTED: u32 = 1;
    const OPCODE_CURRENT_CONNECTION: u32 = 7;

    type OpenHandle = unsafe extern "system" fn(u32, *mut c_void, *mut u32, *mut Handle) -> u32;
    type EnumInterfaces = unsafe extern "system" fn(Handle, *mut c_void, *mut *mut u8) -> u32;
    type QueryInterface = unsafe extern "system" fn(
        Handle,
        *const u8,
        u32,
        *mut c_void,
        *mut u32,
        *mut *mut u8,
        *mut u32,
    ) -> u32;
    type FreeMemory = unsafe extern "system" fn(*mut c_void);
    type CloseHandleFn = unsafe extern "system" fn(Handle, *mut c_void) -> u32;

    let h = load_lib("wlanapi.dll")?;
    let open: OpenHandle = proc_addr(h, b"WlanOpenHandle\0")?;
    let enum_ifaces: EnumInterfaces = proc_addr(h, b"WlanEnumInterfaces\0")?;
    let query: QueryInterface = proc_addr(h, b"WlanQueryInterface\0")?;
    let free: FreeMemory = proc_addr(h, b"WlanFreeMemory\0")?;
    let close: CloseHandleFn = proc_addr(h, b"WlanCloseHandle\0")?;

    let mut negotiated = 0u32;
    let mut client: Handle = ptr::null_mut();
    if unsafe { open(2, ptr::null_mut(), &mut negotiated, &mut client) } != 0 || client.is_null() {
        return None;
    }
    let result = (|| {
        let mut list: *mut u8 = ptr::null_mut();
        if unsafe { enum_ifaces(client, ptr::null_mut(), &mut list) } != 0 || list.is_null() {
            return None;
        }
        // SAFETY: wlanapi allocated the list; freed below on every
        // path out of this closure after the copy.
        let count = unsafe { ptr::read_unaligned(list as *const u32) }.min(64) as usize;
        let mut guids: Vec<[u8; 16]> = Vec::new();
        for i in 0..count {
            let entry = unsafe { list.add(8 + i * INFO_SIZE) };
            let state = unsafe { ptr::read_unaligned(entry.add(16 + 512) as *const u32) };
            if state == STATE_CONNECTED {
                let mut guid = [0u8; 16];
                guid.copy_from_slice(unsafe { std::slice::from_raw_parts(entry, 16) });
                guids.push(guid);
            }
        }
        unsafe { free(list.cast()) };

        for guid in guids {
            let mut size = 0u32;
            let mut data: *mut u8 = ptr::null_mut();
            let rc = unsafe {
                query(
                    client,
                    guid.as_ptr(),
                    OPCODE_CURRENT_CONNECTION,
                    ptr::null_mut(),
                    &mut size,
                    &mut data,
                    ptr::null_mut(),
                )
            };
            if rc != 0 || data.is_null() {
                continue;
            }
            let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec();
            unsafe { free(data.cast()) };
            if let Some((ssid, signal)) = parse_wlan_connection(&bytes) {
                let mut pairs = vec![("ssid", ssid.clone())];
                if let Some(signal) = signal {
                    pairs.push(("signal", signal.to_string()));
                    pairs.push(("quality", signal.to_string()));
                }
                return with_vars(ssid, &pairs);
            }
        }
        None
    })();
    unsafe {
        let _ = close(client, ptr::null_mut());
    }
    result
}

/// Parse `WLAN_CONNECTION_ATTRIBUTES` bytes: state (0), connection
/// mode (4), profile name [u16; 256] (8..520), then
/// `WLAN_ASSOCIATION_ATTRIBUTES` at 520 — `DOT11_SSID`
/// {length u32, bytes[32]} first, signal quality (0..=100) at
/// 520 + 56. Returns the SSID and signal quality when the
/// interface is connected and the SSID is present. SSID bytes are
/// not guaranteed UTF-8; invalid sequences decode lossily and a
/// result that is only replacement characters is rejected rather
/// than shown as garbage.
fn parse_wlan_connection(bytes: &[u8]) -> Option<(String, Option<u32>)> {
    fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
        bytes
            .get(off..off + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    if read_u32(bytes, 0)? != 1 {
        return None; // not wlan_interface_state_connected
    }
    let ssid_len = read_u32(bytes, 520)? as usize;
    if ssid_len == 0 || ssid_len > 32 {
        return None; // hidden network or corrupt block
    }
    let raw = bytes.get(524..524 + ssid_len)?;
    if raw.iter().all(|&b| b == 0) {
        return None;
    }
    let ssid = String::from_utf8_lossy(raw);
    let ssid = ssid.trim().trim_matches('\0').trim();
    if ssid.is_empty() || ssid.chars().all(|c| c == '\u{fffd}') {
        return None;
    }
    let signal = read_u32(bytes, 520 + 56).filter(|&v| v <= 100);
    Some((ssid.to_owned(), signal))
}

/// `MIB_IF_ROW2` from netioapi.h. x64 size is 1352; GUID is 4-aligned,
/// so `InterfaceGuid` sits at offset 12, not 16. A short buffer makes
/// `GetIfEntry2` write past the stack frame.
#[repr(C)]
struct MibIfRow2 {
    luid: u64,
    index: u32,
    guid: [u8; 16],
    alias: [u16; 257],
    description: [u16; 257],
    phys_len: u32,
    phys: [u8; 32],
    perm_phys: [u8; 32],
    mtu: u32,
    if_type: u32,
    tunnel_type: u32,
    media_type: u32,
    physical_medium: u32,
    access_type: u32,
    direction_type: u32,
    flags: u8,
    oper_status: u32,
    admin_status: u32,
    media_connect: u32,
    network_guid: [u8; 16],
    connection_type: u32,
    transmit_link_speed: u64,
    receive_link_speed: u64,
    in_octets: u64,
    in_ucast_pkts: u64,
    in_nucast_pkts: u64,
    in_discards: u64,
    in_errors: u64,
    in_unknown_protos: u64,
    in_ucast_octets: u64,
    in_multicast_octets: u64,
    in_broadcast_octets: u64,
    out_octets: u64,
    out_ucast_pkts: u64,
    out_nucast_pkts: u64,
    out_discards: u64,
    out_errors: u64,
    out_ucast_octets: u64,
    out_multicast_octets: u64,
    out_broadcast_octets: u64,
    out_qlen: u64,
}

pub(super) fn netio() -> Collected {
    let mut rx = 0u64;
    let mut tx = 0u64;
    type GetIf = unsafe extern "system" fn(*mut MibIfRow2) -> u32;
    static API: OnceLock<Option<GetIf>> = OnceLock::new();
    let get = API.get_or_init(|| {
        let h = load_lib("iphlpapi.dll")?;
        proc_addr(h, b"GetIfEntry2\0")
    });
    if let Some(get) = *get {
        let mut seen_luids: Vec<u64> = Vec::new();
        foreach_adapter(|a| {
            // Linux netio counts operstate-up interfaces only;
            // counting every adapter summed stale counters from
            // disconnected and virtual adapters on top of the
            // live ones. Dedup by LUID for the same reason.
            if a.if_type == IF_TYPE_SOFTWARE_LOOPBACK || a.oper_status != IF_OPER_UP {
                return;
            }
            if a.luid != 0 {
                if seen_luids.contains(&a.luid) {
                    return;
                }
                seen_luids.push(a.luid);
            }
            let mut row: MibIfRow2 = unsafe { std::mem::zeroed() };
            row.luid = a.luid;
            row.index = a.if_index;
            if unsafe { get(&mut row) } == 0 {
                rx = rx.saturating_add(row.in_octets);
                tx = tx.saturating_add(row.out_octets);
            }
        });
    }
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
            ("total", utils::format_bytes(rx.saturating_add(tx))),
        ],
    )
}

// ---------------------------------------------------------------------------
// Winsock HTTP (publicip / weather), lazy
// ---------------------------------------------------------------------------

struct WsApi {
    // WSAStartup(WORD wVersionRequested, LPWSADATA lpWSAData):
    // version first, data pointer second. The reversed order
    // passed the buffer address as the version and 0x0202 as a
    // pointer, so Winsock never initialised.
    startup: unsafe extern "system" fn(u16, *mut WsaData) -> i32,
    socket: unsafe extern "system" fn(i32, i32, i32) -> usize,
    closesocket: unsafe extern "system" fn(usize) -> i32,
    connect: unsafe extern "system" fn(usize, *const c_void, i32) -> i32,
    send: unsafe extern "system" fn(usize, *const u8, i32, i32) -> i32,
    recv: unsafe extern "system" fn(usize, *mut u8, i32, i32) -> i32,
    ioctlsocket: unsafe extern "system" fn(usize, i32, *mut u32) -> i32,
    poll: unsafe extern "system" fn(*mut Pollfd, u32, i32) -> i32,
    getaddrinfo: unsafe extern "system" fn(
        *const u16,
        *const u16,
        *const AddrinfoW,
        *mut *mut AddrinfoW,
    ) -> i32,
    freeaddrinfo: unsafe extern "system" fn(*mut AddrinfoW),
}

fn ws_api() -> Option<&'static WsApi> {
    static API: OnceLock<Option<WsApi>> = OnceLock::new();
    API.get_or_init(|| {
        let h = load_lib("ws2_32.dll")?;
        let api = WsApi {
            startup: proc_addr(h, b"WSAStartup\0")?,
            socket: proc_addr(h, b"socket\0")?,
            closesocket: proc_addr(h, b"closesocket\0")?,
            connect: proc_addr(h, b"connect\0")?,
            send: proc_addr(h, b"send\0")?,
            recv: proc_addr(h, b"recv\0")?,
            ioctlsocket: proc_addr(h, b"ioctlsocket\0")?,
            poll: proc_addr(h, b"WSAPoll\0")?,
            getaddrinfo: proc_addr(h, b"GetAddrInfoW\0")?,
            freeaddrinfo: proc_addr(h, b"FreeAddrInfoW\0")?,
        };
        let mut data = MaybeUninit::<WsaData>::uninit();
        if unsafe { (api.startup)(0x0202, data.as_mut_ptr()) } != 0 {
            return None;
        }
        Some(api)
    })
    .as_ref()
}

fn remaining_ms(deadline: Instant) -> i32 {
    let now = Instant::now();
    if now >= deadline {
        0
    } else {
        deadline
            .duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32
    }
}

fn wait_fd(api: &WsApi, fd: usize, events: i16, deadline: Instant) -> bool {
    loop {
        let rem = remaining_ms(deadline);
        if rem <= 0 {
            return false;
        }
        let mut pfd = Pollfd {
            fd,
            events,
            revents: 0,
        };
        let rc = unsafe { (api.poll)(&mut pfd, 1, rem) };
        if rc > 0 {
            return pfd.revents != 0;
        }
        if rc == 0 {
            return false;
        }
        // Poll error: back off briefly instead of spinning
        // until the deadline; the loop re-checks the deadline.
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Resolve `host` with the caller's deadline honoured.
/// `GetAddrInfoW` has no timeout parameter and can block for
/// tens of seconds on a dead DNS server, blowing the network
/// budget the deadline exists to enforce. The lookup runs on a
/// detached thread; on timeout the caller gives up and the
/// thread frees its result when it eventually returns (the
/// channel send fails and the copied sockaddr is dropped).
fn resolve_ipv4(api: &WsApi, host: &str, deadline: Instant) -> Option<Vec<u8>> {
    let remaining = deadline.checked_duration_since(Instant::now())?;
    if remaining.is_zero() {
        return None;
    }
    let getaddrinfo = api.getaddrinfo;
    let freeaddrinfo = api.freeaddrinfo;
    let host_w = wide(host);
    let port_w = wide("80");
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    std::thread::spawn(move || {
        let mut hint = unsafe { std::mem::zeroed::<AddrinfoW>() };
        hint.family = AF_INET;
        hint.socktype = SOCK_STREAM;
        hint.protocol = IPPROTO_TCP;
        let mut result: *mut AddrinfoW = ptr::null_mut();
        let resolved =
            if unsafe { getaddrinfo(host_w.as_ptr(), port_w.as_ptr(), &hint, &mut result) } == 0
                && !result.is_null()
            {
                let addr = unsafe { &*result };
                let copied = if addr.addr.is_null() || addr.addrlen == 0 || addr.addrlen > 128 {
                    None
                } else {
                    Some(
                        unsafe { std::slice::from_raw_parts(addr.addr as *const u8, addr.addrlen) }
                            .to_vec(),
                    )
                };
                unsafe { freeaddrinfo(result) };
                copied
            } else {
                None
            };
        let _ = tx.send(resolved);
    });
    rx.recv_timeout(remaining).ok().flatten()
}

fn http_get(host: &str, path: &str, deadline: Instant) -> Option<String> {
    let api = ws_api()?;
    if Instant::now() >= deadline {
        return None;
    }
    let sockaddr = resolve_ipv4(api, host, deadline)?;
    let fd = unsafe { (api.socket)(AF_INET, SOCK_STREAM, IPPROTO_TCP) };
    if fd == WSA_INVALID as usize {
        return None;
    }
    let mut nb = 1u32;
    unsafe {
        let _ = (api.ioctlsocket)(fd, FIONBIO, &mut nb);
    }
    let _ = unsafe { (api.connect)(fd, sockaddr.as_ptr().cast(), sockaddr.len() as i32) };
    if !wait_fd(api, fd, POLLOUT, deadline) {
        unsafe {
            let _ = (api.closesocket)(fd);
        }
        return None;
    }
    let req = format!(
        "GET {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n"
    );
    let mut sent = 0usize;
    let bytes = req.as_bytes();
    while sent < bytes.len() {
        if !wait_fd(api, fd, POLLOUT, deadline) {
            unsafe {
                let _ = (api.closesocket)(fd);
            }
            return None;
        }
        let n = unsafe { (api.send)(fd, bytes[sent..].as_ptr(), (bytes.len() - sent) as i32, 0) };
        if n <= 0 {
            unsafe {
                let _ = (api.closesocket)(fd);
            }
            return None;
        }
        sent += n as usize;
    }
    let mut buf = [0u8; 4096];
    let mut total = 0usize;
    while total < buf.len() {
        if !wait_fd(api, fd, POLLIN, deadline) {
            break;
        }
        let n = unsafe { (api.recv)(fd, buf[total..].as_mut_ptr(), (buf.len() - total) as i32, 0) };
        if n <= 0 {
            break;
        }
        total += n as usize;
    }
    unsafe {
        let _ = (api.closesocket)(fd);
    }
    let resp = std::str::from_utf8(&buf[..total]).ok()?;
    let (headers, body) = resp.split_once("\r\n\r\n")?;
    if !headers.lines().next()?.contains(" 200") {
        return None;
    }
    let trimmed = body.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn publicip(primary: &str, fallback: &str, deadline: Instant) -> Collected {
    let host = if primary.contains("opendns") {
        fallback
    } else {
        primary
    };
    let ip = http_get(host, "/", deadline).or_else(|| http_get(fallback, "/", deadline))?;
    let ip = ip.lines().next().unwrap_or(&ip).trim().to_string();
    with_vars(ip.clone(), &[("ip", ip)])
}

pub(crate) fn weather(
    ip: &str,
    host: &str,
    location: &str,
    format: &str,
    imperial: bool,
    deadline: Instant,
) -> Collected {
    let loc = if location.is_empty() { ip } else { location };
    let unit = if imperial { "u" } else { "m" };
    let path = format!("/{loc}?{format}&{unit}");
    let body = http_get(host, &path, deadline)?;
    let line = body.lines().next().unwrap_or(&body).trim().to_string();
    if line.is_empty() {
        None
    } else {
        display_only(line)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ffi::IpAdapterAddresses;
    use std::mem::{offset_of, size_of};

    #[test]
    fn ip_adapter_addresses_matches_sdk_layout() {
        assert_eq!(size_of::<IpAdapterAddresses>(), 448);
        assert_eq!(offset_of!(IpAdapterAddresses, if_index), 4);
        assert_eq!(offset_of!(IpAdapterAddresses, first_unicast), 24);
        assert_eq!(offset_of!(IpAdapterAddresses, first_dns), 48);
        assert_eq!(offset_of!(IpAdapterAddresses, friendly_name), 72);
        assert_eq!(offset_of!(IpAdapterAddresses, if_type), 100);
        assert_eq!(offset_of!(IpAdapterAddresses, oper_status), 104);
        assert_eq!(offset_of!(IpAdapterAddresses, transmit_link_speed), 184);
        assert_eq!(offset_of!(IpAdapterAddresses, receive_link_speed), 192);
        assert_eq!(offset_of!(IpAdapterAddresses, luid), 224);
        assert_eq!(offset_of!(IpAdapterAddresses, dhcpv6_server), 280);
        assert_eq!(offset_of!(IpAdapterAddresses, first_dns_suffix), 440);
    }

    #[test]
    fn wlan_connection_parses_ssid_and_signal() {
        let mut buf = vec![0u8; 604];
        buf[0..4].copy_from_slice(&1u32.to_le_bytes()); // connected
        let ssid = b"HomeNet-5G";
        buf[520..524].copy_from_slice(&(ssid.len() as u32).to_le_bytes());
        buf[524..524 + ssid.len()].copy_from_slice(ssid);
        buf[576..580].copy_from_slice(&87u32.to_le_bytes());
        assert_eq!(
            super::parse_wlan_connection(&buf),
            Some(("HomeNet-5G".to_string(), Some(87)))
        );
        // Disconnected, hidden (zero-length) and oversized SSIDs
        // are not networks to report.
        buf[0..4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(super::parse_wlan_connection(&buf), None);
        buf[0..4].copy_from_slice(&1u32.to_le_bytes());
        buf[520..524].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(super::parse_wlan_connection(&buf), None);
        buf[520..524].copy_from_slice(&33u32.to_le_bytes());
        assert_eq!(super::parse_wlan_connection(&buf), None);
        assert_eq!(super::parse_wlan_connection(&buf[..100]), None);
        // Non-UTF8 SSID bytes decode lossily, not as the adapter
        // friendly name and not as raw bytes.
        buf[520..524].copy_from_slice(&3u32.to_le_bytes());
        buf[524..527].copy_from_slice(&[b'A', 0xFF, b'B']);
        let (ssid, _) = super::parse_wlan_connection(&buf).unwrap();
        assert!(ssid.starts_with('A') && ssid.ends_with('B'), "{ssid}");
    }

    #[test]
    fn localip_scoring_prefers_routed_lan_over_apipa_and_vpn() {
        use super::ip_candidate_score;
        let lan = ip_candidate_score("192.168.1.20", true, 6).unwrap();
        let apipa = ip_candidate_score("169.254.10.5", false, 6).unwrap();
        let vpn = ip_candidate_score("10.8.0.2", false, 131).unwrap();
        let v6 = ip_candidate_score("2001:db8::1", true, 71).unwrap();
        assert!(lan > vpn && vpn > apipa && lan > v6);
        assert_eq!(ip_candidate_score("127.0.0.1", true, 6), None);
        assert_eq!(ip_candidate_score("fe80::1", true, 71), None);
        assert_eq!(ip_candidate_score("0.0.0.0", true, 6), None);
        assert_eq!(ip_candidate_score("junk", true, 6), None);
    }

    #[test]
    fn mib_if_row2_matches_sdk_layout() {
        assert_eq!(size_of::<super::MibIfRow2>(), 1352);
        assert_eq!(offset_of!(super::MibIfRow2, guid), 12);
        assert_eq!(offset_of!(super::MibIfRow2, alias), 28);
        assert_eq!(offset_of!(super::MibIfRow2, in_octets), 1208);
        assert_eq!(offset_of!(super::MibIfRow2, out_octets), 1280);
        assert_eq!(offset_of!(super::MibIfRow2, out_qlen), 1344);
    }
}
