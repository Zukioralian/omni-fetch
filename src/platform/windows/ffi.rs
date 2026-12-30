//! Shared Win32 FFI: types, kernel32/ntdll/advapi32, registry, version.

#![allow(
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::missing_safety_doc,
    unsafe_op_in_unsafe_fn
)]

use crate::utils::{FastMap, FastMapExt as _};
use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::OnceLock;

/// `HMODULE` as `usize` so lazy `OnceLock`s are `Send + Sync`.
#[derive(Clone, Copy)]
pub(super) struct LibHandle(pub usize);

impl LibHandle {
    pub(super) fn from_raw(h: Handle) -> Self {
        Self(h as usize)
    }

    pub(super) fn as_raw(self) -> Handle {
        self.0 as Handle
    }
}

pub(super) type Collected = Option<(String, FastMap<String, String>)>;
pub(super) type Handle = *mut c_void;
pub(super) type Hkey = *mut c_void;

/// Win32 `GUID` memory layout (Data1/2/3 little-endian, Data4 raw).
#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Guid {
    pub d1: u32,
    pub d2: u16,
    pub d3: u16,
    pub d4: [u8; 8],
}

pub(super) const INVALID_HANDLE: Handle = -1isize as Handle;
pub(super) const TH32CS_SNAPPROCESS: u32 = 0x2;
pub(super) const PROCESS_QUERY_LIMITED: u32 = 0x1000;
pub(super) const KEY_READ: u32 = 0x20019;
pub(super) const HKEY_CLASSES_ROOT: Hkey = 0x8000_0000u32 as Hkey;
pub(super) const HKEY_CURRENT_USER: Hkey = 0x8000_0001u32 as Hkey;
pub(super) const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002u32 as Hkey;
pub(super) const ERROR_SUCCESS: u32 = 0;
pub(super) const ERROR_MORE_DATA: u32 = 234;
pub(super) const REG_SZ: u32 = 1;
pub(super) const REG_EXPAND_SZ: u32 = 2;
pub(super) const REG_DWORD: u32 = 4;
pub(super) const DRIVE_REMOVABLE: u32 = 2;
pub(super) const DRIVE_FIXED: u32 = 3;
pub(super) const DRIVE_REMOTE: u32 = 4;
pub(super) const DRIVE_CDROM: u32 = 5;
pub(super) const DRIVE_RAMDISK: u32 = 6;
pub(super) const MAX_PATH: usize = 260;
pub(super) const GAA_FLAG_INCLUDE_PREFIX: u32 = 0x0010;
pub(super) const AF_UNSPEC: u32 = 0;
pub(super) const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
pub(super) const IF_TYPE_IEEE80211: u32 = 71;
pub(super) const IF_OPER_UP: u32 = 1;
pub(super) const RSMB: u32 = u32::from_le_bytes(*b"RSMB");
pub(super) const FIRMWARE_TYPE_UEFI: u32 = 2;
pub(super) const FILE_SHARE_READ: u32 = 1;
pub(super) const OPEN_EXISTING: u32 = 3;
pub(super) const GENERIC_READ: u32 = 0x8000_0000;
pub(super) const FILE_READ_ATTRIBUTES: u32 = 0x0080;
pub(super) const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
pub(super) const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_400C;
/// `CTL_CODE(FILE_DEVICE_DISK, 0x0008, METHOD_BUFFERED, FILE_ANY_ACCESS)`.
pub(super) const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;
pub(super) const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
pub(super) const StorageDeviceProperty: u32 = 0;
pub(super) const PropertyStandardQuery: u32 = 0;
pub(super) const RelationProcessorCore: u32 = 0;
pub(super) const RelationCache: u32 = 2;
pub(super) const CacheUnified: u8 = 0;
pub(super) const CacheInstruction: u8 = 1;
pub(super) const CacheData: u8 = 2;
pub(super) const WSA_INVALID: u32 = 0xFFFF_FFFF;
pub(super) const FIONBIO: i32 = -2147195266;
pub(super) const SOCK_STREAM: i32 = 1;
pub(super) const IPPROTO_TCP: i32 = 6;
pub(super) const AF_INET: i32 = 2;
pub(super) const POLLIN: i16 = 0x0100;
pub(super) const POLLOUT: i16 = 0x0010;
pub(super) const SD_BOTH: i32 = 2;
pub(super) const CP_UTF8: u32 = 65001;

#[repr(C)]
pub(super) struct OsVersionInfoW {
    pub size: u32,
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub platform: u32,
    pub csd: [u16; 128],
}

#[repr(C)]
pub(super) struct MemoryStatusEx {
    pub length: u32,
    pub memory_load: u32,
    pub total_phys: u64,
    pub avail_phys: u64,
    pub total_page: u64,
    pub avail_page: u64,
    pub total_virtual: u64,
    pub avail_virtual: u64,
    pub avail_extended: u64,
}

#[repr(C)]
pub(super) struct SystemInfo {
    pub oem_id: u32,
    pub page_size: u32,
    pub min_app: *mut c_void,
    pub max_app: *mut c_void,
    pub active_mask: usize,
    pub num_processors: u32,
    pub proc_type: u32,
    pub alloc_granularity: u32,
    pub proc_level: u16,
    pub proc_revision: u16,
}

#[repr(C)]
pub(super) struct ProcessEntry32W {
    pub size: u32,
    pub usage: u32,
    pub pid: u32,
    pub default_heap: usize,
    pub module_id: u32,
    pub threads: u32,
    pub parent_pid: u32,
    pub pri_class_base: i32,
    pub flags: u32,
    pub exe: [u16; MAX_PATH],
}

#[repr(C)]
pub(super) struct SystemPowerStatus {
    pub ac_line: u8,
    pub battery_flag: u8,
    pub battery_percent: u8,
    pub system_status: u8,
    pub battery_life: u32,
    pub battery_full: u32,
}

#[repr(C)]
pub(super) struct Filetime {
    pub lo: u32,
    pub hi: u32,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct SystemLogicalProcessorInformation {
    pub processor_mask: usize,
    pub relationship: u32,
    pub _pad: u32,
    pub data: [u8; 16],
}

#[repr(C)]
pub(super) struct CacheDescriptor {
    pub level: u8,
    pub associativity: u8,
    pub line_size: u16,
    pub size: u32,
    pub kind: u32,
}

#[repr(C)]
pub(super) struct DiskLength {
    pub length: i64,
}

#[repr(C)]
pub(super) struct StoragePropertyQuery {
    pub property_id: u32,
    pub query_type: u32,
    pub additional: [u8; 1],
}

#[repr(C)]
pub(super) struct StorageDeviceDescriptor {
    pub version: u32,
    pub size: u32,
    pub device_type: u8,
    pub device_type_modifier: u8,
    pub removable: u8,
    pub command_queueing: u8,
    pub vendor_offset: u32,
    pub product_offset: u32,
    pub revision_offset: u32,
    pub serial_offset: u32,
    pub bus_type: u8,
    pub raw_properties_length: u32,
}

#[repr(C)]
pub(super) struct WsaData {
    pub version: u16,
    pub high: u16,
    pub description: [i8; 257],
    pub system_status: [i8; 129],
    pub max_sockets: u16,
    pub max_udpdg: u16,
    pub vendor: *mut i8,
}

#[repr(C)]
pub(super) struct SockaddrIn {
    pub family: u16,
    pub port: u16,
    pub addr: u32,
    pub zero: [u8; 8],
}

#[repr(C)]
pub(super) struct Pollfd {
    pub fd: usize,
    pub events: i16,
    pub revents: i16,
}

#[repr(C)]
pub(super) struct AddrinfoW {
    pub flags: i32,
    pub family: i32,
    pub socktype: i32,
    pub protocol: i32,
    pub addrlen: usize,
    pub canonname: *mut u16,
    pub addr: *mut c_void,
    pub next: *mut AddrinfoW,
}

#[repr(C)]
pub(super) struct Sockaddr {
    pub family: u16,
    pub data: [u8; 14],
}

/// Win32 `SOCKET_ADDRESS`: pointer plus length, 8-aligned on x64.
#[repr(C)]
pub(super) struct SocketAddress {
    pub addr: *mut Sockaddr,
    pub length: i32,
}

#[repr(C)]
pub(super) struct IpAdapterUnicast {
    pub length: u32,
    pub flags: u32,
    pub next: *mut IpAdapterUnicast,
    pub addr: *mut Sockaddr,
    pub prefix_origin: i32,
    pub suffix_origin: i32,
    pub dad_state: i32,
    pub valid_lifetime: u32,
    pub preferred_lifetime: u32,
    pub lease_lifetime: u32,
    pub on_link_prefix: u8,
}

#[repr(C)]
pub(super) struct IpAdapterDns {
    pub length: u32,
    pub reserved: u32,
    pub next: *mut IpAdapterDns,
    pub addr: *mut Sockaddr,
}

#[repr(C)]
pub(super) struct IpAdapterAddresses {
    pub length: u32,
    pub if_index: u32,
    pub next: *mut IpAdapterAddresses,
    pub adapter_name: *mut i8,
    pub first_unicast: *mut IpAdapterUnicast,
    pub first_anycast: *mut c_void,
    pub first_multicast: *mut c_void,
    pub first_dns: *mut IpAdapterDns,
    pub dns_suffix: *mut u16,
    pub description: *mut u16,
    pub friendly_name: *mut u16,
    pub physical_address: [u8; 8],
    pub physical_address_length: u32,
    pub flags: u32,
    pub mtu: u32,
    pub if_type: u32,
    pub oper_status: u32,
    pub ipv6_if_index: u32,
    pub zone_indices: [u32; 16],
    pub first_prefix: *mut c_void,
    pub transmit_link_speed: u64,
    pub receive_link_speed: u64,
    pub first_wins: *mut c_void,
    pub first_gateway: *mut c_void,
    pub ipv4_metric: u32,
    pub ipv6_metric: u32,
    pub luid: u64,
    pub dhcpv4: SocketAddress,
    pub compartment_id: u32,
    pub network_guid: [u8; 16],
    pub connection_type: i32,
    pub tunnel_type: i32,
    pub dhcpv6_server: SocketAddress,
    pub dhcpv6_client_duid: [u8; 130],
    pub dhcpv6_client_duid_length: u32,
    pub dhcpv6_iaid: u32,
    pub first_dns_suffix: *mut c_void,
}

// kernel32 is on the MSVC link line via std. ntdll and advapi32 are not.
unsafe extern "system" {
    pub(super) fn LoadLibraryW(name: *const u16) -> Handle;
    pub(super) fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
    pub(super) fn GetTickCount64() -> u64;
    pub(super) fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    pub(super) fn GetComputerNameW(buf: *mut u16, size: *mut u32) -> i32;
    pub(super) fn GetNativeSystemInfo(info: *mut SystemInfo);
    pub(super) fn GetLogicalProcessorInformation(
        buf: *mut SystemLogicalProcessorInformation,
        len: *mut u32,
    ) -> i32;
    pub(super) fn GetSystemFirmwareTable(provider: u32, id: u32, buf: *mut u8, size: u32) -> u32;
    pub(super) fn GetFirmwareType(kind: *mut u32) -> i32;
    pub(super) fn GetDiskFreeSpaceExW(
        dir: *const u16,
        avail: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
    pub(super) fn GetLogicalDriveStringsW(n: u32, buf: *mut u16) -> u32;
    pub(super) fn GetDriveTypeW(root: *const u16) -> u32;
    pub(super) fn GetVolumeInformationW(
        root: *const u16,
        vol: *mut u16,
        vol_len: u32,
        serial: *mut u32,
        max_comp: *mut u32,
        flags: *mut u32,
        fs: *mut u16,
        fs_len: u32,
    ) -> i32;
    pub(super) fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    pub(super) fn Process32FirstW(snap: Handle, entry: *mut ProcessEntry32W) -> i32;
    pub(super) fn Process32NextW(snap: Handle, entry: *mut ProcessEntry32W) -> i32;
    pub(super) fn CloseHandle(h: Handle) -> i32;
    pub(super) fn GetCurrentProcessId() -> u32;
    pub(super) fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    pub(super) fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    pub(super) fn GetSystemTimes(
        idle: *mut Filetime,
        kernel: *mut Filetime,
        user: *mut Filetime,
    ) -> i32;
    pub(super) fn GetLocalTime(st: *mut SystemTime);
    pub(super) fn GetUserDefaultLocaleName(buf: *mut u16, size: i32) -> i32;
    pub(super) fn GetConsoleScreenBufferInfo(
        console: Handle,
        info: *mut ConsoleScreenBufferInfo,
    ) -> i32;
    pub(super) fn GetStdHandle(std: u32) -> Handle;
    pub(super) fn GetFileAttributesW(path: *const u16) -> u32;
    pub(super) fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        disp: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    pub(super) fn DeviceIoControl(
        dev: Handle,
        code: u32,
        in_buf: *const c_void,
        in_len: u32,
        out_buf: *mut c_void,
        out_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    pub(super) fn WideCharToMultiByte(
        cp: u32,
        flags: u32,
        wide: *const u16,
        wide_len: i32,
        utf8: *mut u8,
        utf8_len: i32,
        def: *const u8,
        used: *mut i32,
    ) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    pub(super) fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub(super) fn GetUserNameW(buf: *mut u16, size: *mut u32) -> i32;
    pub(super) fn RegOpenKeyExW(
        hive: Hkey,
        sub: *const u16,
        options: u32,
        sam: u32,
        result: *mut Hkey,
    ) -> u32;
    pub(super) fn RegQueryValueExW(
        key: Hkey,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> u32;
    pub(super) fn RegEnumKeyExW(
        key: Hkey,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write: *mut Filetime,
    ) -> u32;
    pub(super) fn RegCloseKey(key: Hkey) -> u32;
}

#[repr(C)]
pub(super) struct ProcessMemoryCounters {
    pub size: u32,
    pub page_faults: u32,
    pub peak_working: usize,
    pub working: usize,
    pub quota_peak_paged: usize,
    pub quota_paged: usize,
    pub quota_peak_nonpaged: usize,
    pub quota_nonpaged: usize,
    pub pagefile: usize,
    pub peak_pagefile: usize,
}

#[repr(C)]
pub(super) struct SystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u16,
}

#[repr(C)]
pub(super) struct ConsoleScreenBufferInfo {
    pub size: u16,
    pub size_y: u16,
    pub cursor_x: i16,
    pub cursor_y: i16,
    pub attributes: u16,
    pub window_left: i16,
    pub window_top: i16,
    pub window_right: i16,
    pub window_bottom: i16,
    pub max_x: u16,
    pub max_y: u16,
}

pub(super) const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub(super) fn utf16_to_string(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
            if len > 4096 {
                break;
            }
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_owned())
    }
}

pub(super) fn load_lib(name: &str) -> Option<Handle> {
    let w = wide(name);
    let h = unsafe { LoadLibraryW(w.as_ptr()) };
    if h.is_null() { None } else { Some(h) }
}

pub(super) fn proc_addr<T: Copy>(h: Handle, name: &[u8]) -> Option<T> {
    let p = unsafe { GetProcAddress(h, name.as_ptr()) };
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&p) })
    }
}

pub(super) fn needs_vars() -> bool {
    crate::modules::collect_needs_vars()
}

pub(super) fn display_only(s: String) -> Collected {
    Some((s, FastMap::new()))
}

pub(super) fn with_vars(display: String, pairs: &[(&str, String)]) -> Collected {
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(pairs.len() + 2);
    for (k, v) in pairs {
        vars.insert((*k).into(), v.clone());
    }
    Some((display, vars))
}

pub(super) fn reg_open(hive: Hkey, sub: &str) -> Option<Hkey> {
    let w = wide(sub);
    let mut key = ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(hive, w.as_ptr(), 0, KEY_READ, &mut key) };
    (rc == ERROR_SUCCESS && !key.is_null()).then_some(key)
}

pub(super) fn reg_close(key: Hkey) {
    unsafe {
        let _ = RegCloseKey(key);
    }
}

pub(super) fn reg_sz_key(key: Hkey, value: &str) -> Option<String> {
    let name = wide(value);
    let mut kind = 0u32;
    let mut len = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            ptr::null_mut(),
            &mut len,
        )
    };
    if rc != ERROR_SUCCESS && rc != ERROR_MORE_DATA {
        return None;
    }
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return None;
    }
    let units = (len as usize / 2).saturating_add(1);
    let mut buf = vec![0u16; units];
    let mut got = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut got,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let n = (got as usize / 2).min(buf.len());
    let s = from_wide(&buf[..n]);
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

pub(super) fn reg_dword_key(key: Hkey, value: &str) -> Option<u32> {
    let name = wide(value);
    let mut kind = 0u32;
    let mut data = 0u32;
    let mut len = 4u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            (&raw mut data).cast(),
            &mut len,
        )
    };
    (rc == ERROR_SUCCESS && kind == REG_DWORD).then_some(data)
}

pub(super) fn reg_sz(hive: Hkey, sub: &str, value: &str) -> Option<String> {
    let key = reg_open(hive, sub)?;
    let v = reg_sz_key(key, value);
    reg_close(key);
    v
}

pub(super) fn reg_dword(hive: Hkey, sub: &str, value: &str) -> Option<u32> {
    let key = reg_open(hive, sub)?;
    let v = reg_dword_key(key, value);
    reg_close(key);
    v
}

pub(super) fn enum_subkeys(hive: Hkey, sub: &str) -> Vec<String> {
    let Some(key) = reg_open(hive, sub) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut i = 0u32;
    loop {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                key,
                i,
                buf.as_mut_ptr(),
                &mut len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        names.push(from_wide(&buf));
        i += 1;
    }
    reg_close(key);
    names
}

#[derive(Clone, Copy)]
pub(super) struct NtVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

pub(super) fn nt_version() -> NtVersion {
    static CACHE: OnceLock<NtVersion> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut info = OsVersionInfoW {
            size: size_of::<OsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd: [0; 128],
        };
        let rc = unsafe { RtlGetVersion(&mut info) };
        if rc == 0 {
            NtVersion {
                major: info.major,
                minor: info.minor,
                build: info.build,
            }
        } else {
            NtVersion {
                major: 10,
                minor: 0,
                build: 0,
            }
        }
    })
}

pub(super) fn windows_product_name(ver: &NtVersion) -> &'static str {
    match (ver.major, ver.minor, ver.build) {
        (10, 0, b) if b >= 22000 => "Windows 11",
        (10, 0, _) => "Windows 10",
        (6, 3, _) => "Windows 8.1",
        (6, 2, _) => "Windows 8",
        (6, 1, _) => "Windows 7",
        (6, 0, _) => "Windows Vista",
        (5, _, _) => "Windows XP",
        _ => "Windows",
    }
}

pub(super) fn arch_name() -> &'static str {
    let mut info = MaybeUninit::<SystemInfo>::uninit();
    unsafe { GetNativeSystemInfo(info.as_mut_ptr()) };
    // dwOemId low word is wProcessorArchitecture (the union overlay).
    match unsafe { info.assume_init() }.oem_id & 0xffff {
        0 => "x86",
        5 => "ARM",
        6 => "ia64",
        9 => "x86_64",
        12 => "aarch64",
        _ => "unknown",
    }
}
