//! macOS collectors: sysctl, IOKit, CoreFoundation, POSIX. No extra crates.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use crate::modules::CollectContext;
use crate::utils;
use crate::utils::{FastMap, FastMapExt as _};
use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

type Collected = Option<(String, FastMap<String, String>)>;

// ---------------------------------------------------------------------------
// FFI
// ---------------------------------------------------------------------------

type MachPort = u32;
type IoObject = u32;
type IoIterator = u32;
type KernReturn = i32;
type CfTypeRef = *const libc::c_void;
type CfStringRef = *const libc::c_void;
type CfDictRef = *const libc::c_void;
type CfMutDictRef = *mut libc::c_void;
type CfAllocatorRef = *const libc::c_void;

const KERN_SUCCESS: KernReturn = 0;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64: i32 = 4;
const K_CF_NUMBER_DOUBLE: i32 = 13;
const PROC_ALL_PIDS: u32 = 1;
const PROC_PIDTASKINFO: i32 = 4;

#[repr(C)]
struct ProcTaskInfo {
    pti_virtual_size: u64,
    pti_resident_size: u64,
    pti_total_user: u64,
    pti_total_system: u64,
    pti_threads_user: u64,
    pti_threads_system: u64,
    pti_policy: i32,
    pti_faults: i32,
    pti_pageins: i32,
    pti_cow_faults: i32,
    pti_messages_sent: i32,
    pti_messages_received: i32,
    pti_syscalls_mach: i32,
    pti_syscalls_unix: i32,
    pti_csw: i32,
    pti_threadnum: i32,
    pti_numrunning: i32,
    pti_priority: i32,
}

#[repr(C)]
struct XswUsage {
    xsu_total: u64,
    xsu_avail: u64,
    xsu_used: u64,
    xsu_pagesize: u32,
    xsu_encrypted: i32,
}

// libproc is in libSystem. Frameworks are dlopen'd on first use so the
// default table (sysctl/POSIX only) does not pay for IOKit/CF/CG.
unsafe extern "C" {
    fn proc_listpids(kind: u32, typeinfo: u32, buffer: *mut libc::c_void, buffersize: i32) -> i32;
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut libc::c_void,
        buffersize: i32,
    ) -> i32;
    fn proc_pidpath(pid: i32, buffer: *mut libc::c_void, buffersize: u32) -> i32;
}

struct CfApi {
    allocator: CfAllocatorRef,
    boolean_true: CfTypeRef,
    prefs_any: CfStringRef,
    release: unsafe extern "C" fn(CfTypeRef),
    str_create: unsafe extern "C" fn(CfAllocatorRef, *const libc::c_char, u32) -> CfStringRef,
    str_get: unsafe extern "C" fn(CfStringRef, *mut libc::c_char, isize, u32) -> u8,
    get_type_id: unsafe extern "C" fn(CfTypeRef) -> usize,
    str_type_id: unsafe extern "C" fn() -> usize,
    data_type_id: unsafe extern "C" fn() -> usize,
    data_bytes: unsafe extern "C" fn(CfTypeRef) -> *const u8,
    data_len: unsafe extern "C" fn(CfTypeRef) -> isize,
    num_type_id: unsafe extern "C" fn() -> usize,
    num_value: unsafe extern "C" fn(CfTypeRef, i32, *mut libc::c_void) -> u8,
    bool_type_id: unsafe extern "C" fn() -> usize,
    bool_value: unsafe extern "C" fn(CfTypeRef) -> u8,
    array_count: unsafe extern "C" fn(CfTypeRef) -> isize,
    array_at: unsafe extern "C" fn(CfTypeRef, isize) -> CfTypeRef,
    dict_get: unsafe extern "C" fn(CfDictRef, CfTypeRef) -> CfTypeRef,
    dict_set: unsafe extern "C" fn(CfMutDictRef, CfTypeRef, CfTypeRef),
    prefs_copy: unsafe extern "C" fn(CfStringRef, CfStringRef) -> CfTypeRef,
}
unsafe impl Send for CfApi {}
unsafe impl Sync for CfApi {}

struct IokitApi {
    matching: unsafe extern "C" fn(*const libc::c_char) -> CfMutDictRef,
    get_matching: unsafe extern "C" fn(MachPort, CfDictRef, *mut IoIterator) -> KernReturn,
    iter_next: unsafe extern "C" fn(IoIterator) -> IoObject,
    obj_release: unsafe extern "C" fn(IoObject) -> KernReturn,
    obj_class: unsafe extern "C" fn(IoObject, *mut libc::c_char) -> KernReturn,
    entry_prop: unsafe extern "C" fn(IoObject, CfStringRef, CfAllocatorRef, u32) -> CfTypeRef,
    ps_info: Option<unsafe extern "C" fn() -> CfTypeRef>,
    ps_list: Option<unsafe extern "C" fn(CfTypeRef) -> CfTypeRef>,
    ps_desc: Option<unsafe extern "C" fn(CfTypeRef, CfTypeRef) -> CfDictRef>,
    // Optional: only cputemp/diskio/brightness need these, and a missing
    // symbol must not take down the collectors above.
    get_matching_service: Option<unsafe extern "C" fn(MachPort, CfDictRef) -> IoObject>,
    service_open: Option<unsafe extern "C" fn(IoObject, u32, u32, *mut u32) -> KernReturn>,
    service_close: Option<unsafe extern "C" fn(u32) -> KernReturn>,
    connect_call_struct: Option<
        unsafe extern "C" fn(
            u32,
            u32,
            *const libc::c_void,
            usize,
            *mut libc::c_void,
            *mut usize,
        ) -> KernReturn,
    >,
    child_entry:
        Option<unsafe extern "C" fn(IoObject, *const libc::c_char, *mut IoObject) -> KernReturn>,
    entry_name: Option<unsafe extern "C" fn(IoObject, *mut libc::c_char) -> KernReturn>,
    search_prop: Option<
        unsafe extern "C" fn(
            IoObject,
            *const libc::c_char,
            CfStringRef,
            CfAllocatorRef,
            u32,
        ) -> CfTypeRef,
    >,
    display_float_param:
        Option<unsafe extern "C" fn(IoObject, u32, CfStringRef, *mut f32) -> KernReturn>,
}

struct CgApi {
    active: unsafe extern "C" fn(u32, *mut u32, *mut u32) -> i32,
    wide: unsafe extern "C" fn(u32) -> usize,
    high: unsafe extern "C" fn(u32) -> usize,
    copy_mode: unsafe extern "C" fn(u32) -> *mut libc::c_void,
    mode_hz: unsafe extern "C" fn(*mut libc::c_void) -> f64,
    mode_release: unsafe extern "C" fn(*mut libc::c_void),
}

unsafe fn dlopen_fw(path: &CStr) -> *mut libc::c_void {
    libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL)
}

unsafe fn dlsym_ptr(h: *mut libc::c_void, name: &CStr) -> *mut libc::c_void {
    libc::dlsym(h, name.as_ptr())
}

unsafe fn dlsym_fn<T: Copy>(h: *mut libc::c_void, name: &CStr) -> Option<T> {
    let p = dlsym_ptr(h, name);
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}

unsafe fn dlsym_data<T: Copy>(h: *mut libc::c_void, name: &CStr) -> Option<T> {
    let p = dlsym_ptr(h, name);
    if p.is_null() {
        None
    } else {
        Some(ptr::read(p as *const T))
    }
}

fn cf_api() -> Option<&'static CfApi> {
    static API: OnceLock<Option<CfApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let h = dlopen_fw(c"/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation");
        if h.is_null() {
            return None;
        }
        Some(CfApi {
            allocator: dlsym_data(h, c"kCFAllocatorDefault")?,
            boolean_true: dlsym_data(h, c"kCFBooleanTrue")?,
            prefs_any: dlsym_data(h, c"kCFPreferencesAnyApplication")?,
            release: dlsym_fn(h, c"CFRelease")?,
            str_create: dlsym_fn(h, c"CFStringCreateWithCString")?,
            str_get: dlsym_fn(h, c"CFStringGetCString")?,
            get_type_id: dlsym_fn(h, c"CFGetTypeID")?,
            str_type_id: dlsym_fn(h, c"CFStringGetTypeID")?,
            data_type_id: dlsym_fn(h, c"CFDataGetTypeID")?,
            data_bytes: dlsym_fn(h, c"CFDataGetBytePtr")?,
            data_len: dlsym_fn(h, c"CFDataGetLength")?,
            num_type_id: dlsym_fn(h, c"CFNumberGetTypeID")?,
            num_value: dlsym_fn(h, c"CFNumberGetValue")?,
            bool_type_id: dlsym_fn(h, c"CFBooleanGetTypeID")?,
            bool_value: dlsym_fn(h, c"CFBooleanGetValue")?,
            array_count: dlsym_fn(h, c"CFArrayGetCount")?,
            array_at: dlsym_fn(h, c"CFArrayGetValueAtIndex")?,
            dict_get: dlsym_fn(h, c"CFDictionaryGetValue")?,
            dict_set: dlsym_fn(h, c"CFDictionarySetValue")?,
            prefs_copy: dlsym_fn(h, c"CFPreferencesCopyAppValue")?,
        })
    })
    .as_ref()
}

static IOKIT_READY: AtomicBool = AtomicBool::new(false);

fn iokit_api() -> Option<&'static IokitApi> {
    static API: OnceLock<Option<IokitApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let _ = cf_api()?;
        let h = dlopen_fw(c"/System/Library/Frameworks/IOKit.framework/IOKit");
        if h.is_null() {
            return None;
        }
        let api = IokitApi {
            matching: dlsym_fn(h, c"IOServiceMatching")?,
            get_matching: dlsym_fn(h, c"IOServiceGetMatchingServices")?,
            iter_next: dlsym_fn(h, c"IOIteratorNext")?,
            obj_release: dlsym_fn(h, c"IOObjectRelease")?,
            obj_class: dlsym_fn(h, c"IOObjectGetClass")?,
            entry_prop: dlsym_fn(h, c"IORegistryEntryCreateCFProperty")?,
            ps_info: dlsym_fn(h, c"IOPSCopyPowerSourcesInfo"),
            ps_list: dlsym_fn(h, c"IOPSCopyPowerSourcesList"),
            ps_desc: dlsym_fn(h, c"IOPSGetPowerSourceDescription"),
            get_matching_service: dlsym_fn(h, c"IOServiceGetMatchingService"),
            service_open: dlsym_fn(h, c"IOServiceOpen"),
            service_close: dlsym_fn(h, c"IOServiceClose"),
            connect_call_struct: dlsym_fn(h, c"IOConnectCallStructMethod"),
            child_entry: dlsym_fn(h, c"IORegistryEntryGetChildEntry"),
            entry_name: dlsym_fn(h, c"IORegistryEntryGetName"),
            search_prop: dlsym_fn(h, c"IORegistryEntrySearchCFProperty"),
            display_float_param: dlsym_fn(h, c"IODisplayGetFloatParameter"),
        };
        IOKIT_READY.store(true, Ordering::Relaxed);
        Some(api)
    })
    .as_ref()
}

fn cg_api() -> Option<&'static CgApi> {
    static API: OnceLock<Option<CgApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let h = dlopen_fw(c"/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics");
        if h.is_null() {
            return None;
        }
        Some(CgApi {
            active: dlsym_fn(h, c"CGGetActiveDisplayList")?,
            wide: dlsym_fn(h, c"CGDisplayPixelsWide")?,
            high: dlsym_fn(h, c"CGDisplayPixelsHigh")?,
            copy_mode: dlsym_fn(h, c"CGDisplayCopyDisplayMode")?,
            mode_hz: dlsym_fn(h, c"CGDisplayModeGetRefreshRate")?,
            mode_release: dlsym_fn(h, c"CGDisplayModeRelease")?,
        })
    })
    .as_ref()
}

#[inline]
fn kcf_allocator() -> CfAllocatorRef {
    cf_api().map(|a| a.allocator).unwrap_or(ptr::null())
}

unsafe fn CFRelease(cf: CfTypeRef) {
    if let Some(api) = cf_api() {
        (api.release)(cf);
    }
}
unsafe fn CFStringCreateWithCString(
    alloc: CfAllocatorRef,
    c_str: *const libc::c_char,
    encoding: u32,
) -> CfStringRef {
    cf_api()
        .map(|a| (a.str_create)(alloc, c_str, encoding))
        .unwrap_or(ptr::null())
}
unsafe fn CFStringGetCString(
    the_string: CfStringRef,
    buffer: *mut libc::c_char,
    buffer_size: isize,
    encoding: u32,
) -> u8 {
    cf_api()
        .map(|a| (a.str_get)(the_string, buffer, buffer_size, encoding))
        .unwrap_or(0)
}
unsafe fn CFGetTypeID(cf: CfTypeRef) -> usize {
    cf_api().map(|a| (a.get_type_id)(cf)).unwrap_or(0)
}
unsafe fn CFStringGetTypeID() -> usize {
    cf_api().map(|a| (a.str_type_id)()).unwrap_or(0)
}
unsafe fn CFDataGetTypeID() -> usize {
    cf_api().map(|a| (a.data_type_id)()).unwrap_or(0)
}
unsafe fn CFDataGetBytePtr(the_data: CfTypeRef) -> *const u8 {
    cf_api()
        .map(|a| (a.data_bytes)(the_data))
        .unwrap_or(ptr::null())
}
unsafe fn CFDataGetLength(the_data: CfTypeRef) -> isize {
    cf_api().map(|a| (a.data_len)(the_data)).unwrap_or(0)
}
unsafe fn CFNumberGetTypeID() -> usize {
    cf_api().map(|a| (a.num_type_id)()).unwrap_or(0)
}
unsafe fn CFNumberGetValue(number: CfTypeRef, the_type: i32, value_ptr: *mut libc::c_void) -> u8 {
    cf_api()
        .map(|a| (a.num_value)(number, the_type, value_ptr))
        .unwrap_or(0)
}
unsafe fn CFBooleanGetTypeID() -> usize {
    cf_api().map(|a| (a.bool_type_id)()).unwrap_or(0)
}
unsafe fn CFBooleanGetValue(boolean: CfTypeRef) -> u8 {
    cf_api().map(|a| (a.bool_value)(boolean)).unwrap_or(0)
}
unsafe fn CFArrayGetCount(the_array: CfTypeRef) -> isize {
    cf_api().map(|a| (a.array_count)(the_array)).unwrap_or(0)
}
unsafe fn CFArrayGetValueAtIndex(the_array: CfTypeRef, idx: isize) -> CfTypeRef {
    cf_api()
        .map(|a| (a.array_at)(the_array, idx))
        .unwrap_or(ptr::null())
}
unsafe fn CFDictionaryGetValue(the_dict: CfDictRef, key: CfTypeRef) -> CfTypeRef {
    cf_api()
        .map(|a| (a.dict_get)(the_dict, key))
        .unwrap_or(ptr::null())
}
unsafe fn CFPreferencesCopyAppValue(key: CfStringRef, application_id: CfStringRef) -> CfTypeRef {
    cf_api()
        .map(|a| (a.prefs_copy)(key, application_id))
        .unwrap_or(ptr::null())
}
unsafe fn IOServiceMatching(name: *const libc::c_char) -> CfMutDictRef {
    iokit_api()
        .map(|a| (a.matching)(name))
        .unwrap_or(ptr::null_mut())
}
unsafe fn IOServiceGetMatchingServices(
    main_port: MachPort,
    matching: CfDictRef,
    existing: *mut IoIterator,
) -> KernReturn {
    iokit_api()
        .map(|a| (a.get_matching)(main_port, matching, existing))
        .unwrap_or(-1)
}
unsafe fn IOIteratorNext(iterator: IoIterator) -> IoObject {
    iokit_api().map(|a| (a.iter_next)(iterator)).unwrap_or(0)
}
unsafe fn IOObjectRelease(object: IoObject) -> KernReturn {
    iokit_api().map(|a| (a.obj_release)(object)).unwrap_or(-1)
}
unsafe fn IOObjectGetClass(object: IoObject, class_name: *mut libc::c_char) -> KernReturn {
    iokit_api()
        .map(|a| (a.obj_class)(object, class_name))
        .unwrap_or(-1)
}
unsafe fn IORegistryEntryGetName(entry: IoObject, name: *mut libc::c_char) -> KernReturn {
    iokit_api()
        .and_then(|a| a.entry_name)
        .map(|f| f(entry, name))
        .unwrap_or(-1)
}

/// Disk-image media show up as their own IOBlockStorageDriver, and
/// their IO already landed on the host disk. Product is often missing
/// on Apple Virtual Mac and recent macOS, so the registry name
/// ("Apple Disk Image Media" / "Apple disk image Media") is the
/// reliable signal. Matching is case-insensitive.
fn is_disk_image_label(label: &str) -> bool {
    label.to_ascii_lowercase().contains("disk image")
}
unsafe fn IORegistryEntryCreateCFProperty(
    entry: IoObject,
    key: CfStringRef,
    allocator: CfAllocatorRef,
    options: u32,
) -> CfTypeRef {
    iokit_api()
        .map(|a| (a.entry_prop)(entry, key, allocator, options))
        .unwrap_or(ptr::null())
}
unsafe fn IOPSCopyPowerSourcesInfo() -> CfTypeRef {
    iokit_api()
        .and_then(|a| a.ps_info)
        .map(|f| f())
        .unwrap_or(ptr::null())
}
unsafe fn IOPSCopyPowerSourcesList(blob: CfTypeRef) -> CfTypeRef {
    iokit_api()
        .and_then(|a| a.ps_list)
        .map(|f| f(blob))
        .unwrap_or(ptr::null())
}
unsafe fn IOPSGetPowerSourceDescription(blob: CfTypeRef, ps: CfTypeRef) -> CfDictRef {
    iokit_api()
        .and_then(|a| a.ps_desc)
        .map(|f| f(blob, ps))
        .unwrap_or(ptr::null())
}

// ---------------------------------------------------------------------------
// sysctl
// ---------------------------------------------------------------------------

pub fn sysctl_buf(name: &CStr, buf: &mut [u8]) -> Option<usize> {
    let mut len = buf.len();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if rc == 0 && len > 0 { Some(len) } else { None }
}

pub fn sysctl_str(name: &CStr) -> Option<String> {
    let mut buf = [0u8; 256];
    let n = sysctl_buf(name, &mut buf)?;
    let bytes = &buf[..n.min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = std::str::from_utf8(&bytes[..end]).ok()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

pub fn sysctl_u64(name: &CStr) -> Option<u64> {
    let mut v: u64 = 0;
    let mut len = size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len > 0).then_some(v)
}

pub fn sysctl_i32(name: &CStr) -> Option<i32> {
    let mut v: i32 = 0;
    let mut len = size_of::<i32>();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut v).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len > 0).then_some(v)
}

fn hw_model() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE.get_or_init(|| sysctl_str(c"hw.model")).as_deref()
}

fn cpu_brand() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| sysctl_str(c"machdep.cpu.brand_string"))
        .as_deref()
}

fn is_apple_silicon() -> bool {
    cfg!(target_arch = "aarch64") || sysctl_i32(c"hw.optional.arm64").is_some_and(|v| v != 0)
}

// ---------------------------------------------------------------------------
// IOKit / CoreFoundation
// ---------------------------------------------------------------------------

struct CfRet(CfTypeRef);
impl Drop for CfRet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

fn cfstr(s: &CStr) -> Option<CfStringRef> {
    let p = unsafe {
        CFStringCreateWithCString(kcf_allocator(), s.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    };
    (!p.is_null()).then_some(p)
}

fn cf_to_string(cf: CfTypeRef) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) == CFStringGetTypeID() {
            let mut buf = [0u8; 512];
            if CFStringGetCString(
                cf,
                buf.as_mut_ptr().cast(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            ) != 0
            {
                let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                let s = std::str::from_utf8(&buf[..n]).ok()?.trim();
                return (!s.is_empty()).then(|| s.to_owned());
            }
        } else if CFGetTypeID(cf) == CFDataGetTypeID() {
            let len = CFDataGetLength(cf) as usize;
            let ptr = CFDataGetBytePtr(cf);
            if ptr.is_null() || len == 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr, len);
            let end = bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(bytes.len())
                .min(bytes.len());
            let s = std::str::from_utf8(&bytes[..end]).ok()?.trim();
            return (!s.is_empty()).then(|| s.to_owned());
        } else if CFGetTypeID(cf) == CFNumberGetTypeID() {
            let mut v: i64 = 0;
            if CFNumberGetValue(cf, K_CF_NUMBER_SINT64, (&raw mut v).cast()) != 0 {
                return Some(v.to_string());
            }
        } else if CFGetTypeID(cf) == CFBooleanGetTypeID() {
            return Some(if CFBooleanGetValue(cf) != 0 {
                "true".into()
            } else {
                "false".into()
            });
        }
    }
    None
}

fn dict_string(dict: CfDictRef, key: &CStr) -> Option<String> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k) };
    unsafe { CFRelease(k) };
    cf_to_string(v)
}

fn dict_bool(dict: CfDictRef, key: &CStr) -> Option<bool> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k) };
    unsafe { CFRelease(k) };
    if v.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(v) == CFBooleanGetTypeID() {
            Some(CFBooleanGetValue(v) != 0)
        } else {
            None
        }
    }
}

fn dict_i64(dict: CfDictRef, key: &CStr) -> Option<i64> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k) };
    unsafe { CFRelease(k) };
    if v.is_null() {
        return None;
    }
    let mut n: i64 = 0;
    unsafe {
        if CFGetTypeID(v) == CFNumberGetTypeID()
            && CFNumberGetValue(v, K_CF_NUMBER_SINT64, (&raw mut n).cast()) != 0
        {
            Some(n)
        } else {
            None
        }
    }
}

fn dict_f64(dict: CfDictRef, key: &CStr) -> Option<f64> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k) };
    unsafe { CFRelease(k) };
    if v.is_null() {
        return None;
    }
    let mut n: f64 = 0.0;
    unsafe {
        if CFGetTypeID(v) == CFNumberGetTypeID()
            && CFNumberGetValue(v, K_CF_NUMBER_DOUBLE, (&raw mut n).cast()) != 0
        {
            Some(n)
        } else {
            None
        }
    }
}

fn iokit_props(class: &CStr, keys: &[&CStr]) -> Vec<FastMap<String, String>> {
    iokit_scan(class, keys, false, false)
}

fn iokit_scan(
    class: &CStr,
    keys: &[&CStr],
    whole_only: bool,
    first_only: bool,
) -> Vec<FastMap<String, String>> {
    let Some(cf) = cf_api() else {
        return Vec::new();
    };
    let matching = unsafe { IOServiceMatching(class.as_ptr()) };
    if matching.is_null() {
        return Vec::new();
    }
    if whole_only && let Some(k) = cfstr(c"Whole") {
        unsafe { (cf.dict_set)(matching, k, cf.boolean_true) };
        unsafe { CFRelease(k) };
    }
    let mut it: IoIterator = 0;
    let rc = unsafe { IOServiceGetMatchingServices(0, matching, &mut it) };
    // matching is consumed by IOServiceGetMatchingServices.
    if rc != KERN_SUCCESS {
        return Vec::new();
    }
    let alloc = kcf_allocator();
    let cfkeys: Vec<(&CStr, CfStringRef)> = keys
        .iter()
        .copied()
        .filter_map(|k| cfstr(k).map(|cfk| (k, cfk)))
        .collect();
    let mut out = Vec::new();
    loop {
        let obj = unsafe { IOIteratorNext(it) };
        if obj == 0 {
            break;
        }
        let mut row = FastMap::new();
        let mut class_buf = [0u8; 128];
        if unsafe { IOObjectGetClass(obj, class_buf.as_mut_ptr().cast()) } == KERN_SUCCESS
            && let Some(n) = class_buf.iter().position(|&b| b == 0)
            && let Ok(class) = std::str::from_utf8(&class_buf[..n])
            && !class.is_empty()
        {
            row.insert("Class".into(), class.to_string());
        }
        for (key, cfkey) in &cfkeys {
            let prop = unsafe { IORegistryEntryCreateCFProperty(obj, *cfkey, alloc, 0) };
            if !prop.is_null() {
                if let Some(s) = cf_to_string(prop)
                    && let Ok(name) = key.to_str()
                {
                    row.insert(name.to_string(), s);
                }
                unsafe { CFRelease(prop) };
            }
        }
        unsafe { IOObjectRelease(obj) };
        if !row.is_empty() {
            out.push(row);
            if first_only {
                break;
            }
        }
    }
    for (_, k) in cfkeys {
        unsafe { CFRelease(k) };
    }
    unsafe { IOObjectRelease(it) };
    out
}

fn iokit_first(class: &CStr, key: &CStr) -> Option<String> {
    iokit_scan(class, &[key], false, true)
        .into_iter()
        .find_map(|mut row| row.remove(key.to_str().ok()?))
}

fn iokit_names(class: &CStr) -> Vec<String> {
    let mut names = Vec::new();
    for row in iokit_props(
        class,
        &[c"product-name", c"Product", c"model", c"IOModel", c"name"],
    ) {
        for key in ["product-name", "Product", "model", "IOModel", "name"] {
            if let Some(v) = row.get(key)
                && !v.is_empty()
                && !names.iter().any(|s| s == v)
            {
                names.push(v.clone());
                break;
            }
        }
    }
    names
}

// ---------------------------------------------------------------------------
// Model / version tables
// ---------------------------------------------------------------------------

pub fn macos_codename(version: &str) -> Option<&'static str> {
    let major = version
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())?;
    Some(match major {
        26 => "Tahoe",
        15 => "Sequoia",
        14 => "Sonoma",
        13 => "Ventura",
        12 => "Monterey",
        11 => "Big Sur",
        _ => return None,
    })
}

pub fn chassis_from_model(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.contains("macbook") || m.contains("macbookair") || m.contains("macbookpro") {
        "Laptop"
    } else if m.contains("imac") {
        "All in One"
    } else if m.contains("macpro") || m.contains("macmini") || m.contains("macstudio") {
        "Desktop"
    } else if m.contains("virtual") || m.starts_with("vma") || m.contains("vmapple") {
        "Virtual Machine"
    } else {
        "Desktop"
    }
}

pub fn marketing_name(model: &str) -> Option<&'static str> {
    // Compact table: identifier prefix -> marketing name. Unknown
    // identifiers keep the raw hw.model string.
    Some(match model {
        "VirtualMac2,1" | "VirtualMac2,2" => "Apple Virtual Mac",
        m if m.starts_with("Mac16,") => "Mac",
        m if m.starts_with("Mac15,") => "Mac",
        m if m.starts_with("Mac14,") => "Mac",
        m if m.starts_with("Mac13,") => "Mac Studio",
        m if m.starts_with("MacBookPro") => "MacBook Pro",
        m if m.starts_with("MacBookAir") => "MacBook Air",
        m if m.starts_with("MacBook") => "MacBook",
        m if m.starts_with("Macmini") => "Mac mini",
        m if m.starts_with("MacPro") => "Mac Pro",
        m if m.starts_with("iMac") => "iMac",
        _ => return None,
    })
}

fn count_dir_children(path: &CStr) -> usize {
    let mut n = 0usize;
    utils::scan_dir_typed(path, |name, dirfd, d_type| {
        if name != b"." && name != b".." && utils::entry_is_dir(dirfd, name, d_type) {
            n += 1;
        }
    });
    n
}

fn needs_vars() -> bool {
    crate::modules::collect_needs_vars()
}

fn display_only(s: String) -> Collected {
    Some((s, FastMap::new()))
}

fn with_vars(display: String, pairs: &[(&str, String)]) -> Collected {
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(pairs.len() + 2);
    for (k, v) in pairs {
        vars.insert((*k).into(), v.clone());
    }
    Some((display, vars))
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    match id {
        "os" => os(),
        "kernel" => crate::modules::system::kernel::collect(),
        "host" => host(),
        "board" => board(),
        "bios" => bios(),
        "chassis" => chassis(),
        "tpm" => tpm(),
        "uptime" => crate::modules::system::uptime::collect(),
        "loadavg" => crate::modules::system::loadavg::collect(),
        "processes" => processes(),
        "packages" => packages(),
        "datetime" => crate::modules::system::datetime::collect(),
        "locale" => crate::modules::system::locale::collect(),
        "users" => crate::modules::system::users::collect(),
        "version" => crate::modules::system::version::collect(),
        "bootmgr" => bootmgr(),
        "initsystem" => initsystem(),
        "security" => security(),

        "shell" => crate::modules::visual::shell::collect(),
        "terminal" => crate::modules::visual::terminal::collect(),
        "terminalfont" => terminalfont(),
        "terminalsize" => crate::modules::visual::terminalsize::collect(),
        "terminaltheme" => terminaltheme(),
        "editor" => crate::modules::visual::editor::collect(),
        "wm" => wm(),
        "wmtheme" => theme(),
        "de" => de(),
        "theme" => theme(),
        "icons" => icons(),
        "font" => font(),
        "cursor" => cursor(),
        "wallpaper" => wallpaper(),

        "cpu" => cpu(),
        "cpucache" => cpucache(),
        "cputemp" => cputemp(),
        "cpuusage" => crate::modules::hardware::cpuusage::collect(),
        "gpu" => gpu(ctx.gpu_hide_integrated, ctx.gpu_hide_discrete),
        "gpudriver" => gpudriver(),
        "vulkan" => vulkan(),
        "opengl" => opengl(),
        "opencl" => opencl(),
        "memory" => crate::modules::hardware::memory::collect(),
        "swap" => crate::modules::hardware::swap::collect(),
        "disk" => disk(ctx),
        "physicaldisk" => physicaldisk(),
        "physicalmemory" => physicalmemory(),
        "diskio" => diskio(),
        "brightness" => brightness(),
        "battery" => battery(),
        "poweradapter" => poweradapter(),
        "powerprofile" => powerprofile(),
        "display" => display(),
        "displayserver" => displayserver(),
        "resolution" => resolution(),

        "keyboard" => hid("keyboard", c"IOHIDKeyboard"),
        "mouse" => hid("mouse", c"IOHIDPointing"),
        "touchpad" => touchpad(),
        "camera" => camera(),
        "gamepad" => gamepad(),
        "bluetooth" => bluetooth(),
        "bluetoothradio" => bluetoothradio(),
        "monitor" => monitor(),
        "audioserver" => audioserver(),
        "sound" => sound(),

        "netadapter" => netadapter(),
        "localip" => crate::modules::network::localip::collect(),
        "dns" => crate::modules::network::dns::collect(),
        "wifi" => wifi(),
        "netio" => netio(),
        "publicip" => {
            if ctx.is_network_enabled {
                crate::modules::network::publicip::collect_with_deadline(
                    ctx.publicip_host,
                    ctx.publicip_fallback,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }
        "weather" => {
            if ctx.is_network_enabled {
                crate::modules::network::weather::collect_with_deadline(
                    ctx.weather_ip,
                    ctx.weather_host,
                    ctx.weather_location,
                    ctx.weather_format,
                    ctx.weather_imperial,
                    ctx.network_deadline,
                )
            } else {
                None
            }
        }

        "btrfs" | "zpool" | "lm" => None,
        "codec" => codec(),
        "containers" => containers(),
        "top" => top(ctx.top_workers),
        "command" => crate::modules::detail::command::collect(),
        "custom" => crate::modules::detail::custom::collect(),
        "media" => {
            if ctx.is_media_enabled {
                media(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "player" => {
            if ctx.is_media_enabled {
                player(ctx.media_timeout_ms)
            } else {
                None
            }
        }
        "quote" => crate::modules::content::quote::collect_with_file(ctx.quotes_file),
        "git" => crate::modules::content::git::collect(),
        "devenv" => crate::modules::content::devenv::collect(),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

fn os() -> Collected {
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

fn host() -> Collected {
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

fn board() -> Collected {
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

fn bios() -> Collected {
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

fn chassis() -> Collected {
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

fn tpm() -> Collected {
    if is_apple_silicon() {
        return display_only("Secure Enclave".into());
    }
    if !iokit_names(c"AppleT2").is_empty() {
        return display_only("Apple T2".into());
    }
    None
}

fn processes() -> Collected {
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

fn bootmgr() -> Collected {
    let name = if is_apple_silicon() {
        "iBoot"
    } else {
        "boot.efi"
    };
    display_only(name.into())
}

fn initsystem() -> Collected {
    display_only("launchd".into())
}

fn security() -> Collected {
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

fn appearance() -> &'static str {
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

fn de() -> Collected {
    display_only("Aqua".into())
}

fn wm() -> Collected {
    display_only("WindowServer".into())
}

fn theme() -> Collected {
    display_only(appearance().into())
}

fn icons() -> Collected {
    display_only("SF Symbols".into())
}

fn font() -> Collected {
    display_only(".AppleSystemUIFont".into())
}

fn cursor() -> Collected {
    display_only("Fill".into())
}

fn terminalfont() -> Collected {
    match utils::env_trimmed_str(c"TERM_PROGRAM") {
        Some("Apple_Terminal") => display_only("SF Mono".into()),
        Some("iTerm.app") => display_only("iTerm".into()),
        Some(other) => display_only(other.into()),
        None => None,
    }
}

fn terminaltheme() -> Collected {
    display_only(appearance().into())
}

fn wallpaper() -> Collected {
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

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

fn cpu() -> Collected {
    let model = cpu_brand()
        .map(|s| s.to_string())
        .or_else(|| sysctl_str(c"hw.machine"))
        .unwrap_or_else(|| "Apple CPU".into());
    let threads = sysctl_i32(c"hw.logicalcpu")
        .or_else(|| sysctl_i32(c"hw.ncpu"))
        .unwrap_or(1)
        .max(1) as usize;
    let pcores = sysctl_i32(c"hw.physicalcpu")
        .unwrap_or(threads as i32)
        .max(1) as usize;
    let mut cores_buf = [0u8; 24];
    let cores_s = utils::u64_to_ascii(threads as u64, &mut cores_buf);
    let mut display = String::with_capacity(model.len() + 2 + cores_s.len() + 9);
    display.push_str(&model);
    display.push_str(" (");
    display.push_str(cores_s);
    display.push_str(" threads)");
    let freq_hz = sysctl_u64(c"hw.cpufrequency").unwrap_or(0);
    let mhz = if freq_hz > 0 {
        Some(freq_hz as f64 / 1_000_000.0)
    } else {
        None
    };
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = FastMap::with_capacity(12);
    vars.insert("name".into(), model.clone());
    vars.insert("n".into(), model);
    vars.insert("cores".into(), cores_s.to_owned());
    vars.insert("c".into(), cores_s.to_owned());
    vars.insert("lcores".into(), cores_s.to_owned());
    vars.insert("pcores".into(), pcores.to_string());
    vars.insert("layout".into(), format!("{pcores}c/{threads}t"));
    if let Some(mhz_val) = mhz {
        let freq = format!("{:.0} MHz", mhz_val);
        vars.insert("f".into(), freq.clone());
        vars.insert("freq".into(), freq);
        vars.insert("mhz".into(), format!("{:.0}", mhz_val));
        let gflops = threads as f64 * (mhz_val / 1000.0) * 16.0;
        vars.insert("gflops".into(), format!("{:.1}", gflops));
    }
    if is_apple_silicon() {
        vars.insert("microarch".into(), "Apple Silicon".into());
        vars.insert("uarch".into(), "Apple Silicon".into());
        vars.insert("simd".into(), "NEON, SME".into());
    }
    Some((display, vars))
}

fn cpucache() -> Collected {
    let l1d = sysctl_u64(c"hw.l1dcachesize").unwrap_or(0);
    let l1i = sysctl_u64(c"hw.l1icachesize").unwrap_or(0);
    let l2 = sysctl_u64(c"hw.l2cachesize").unwrap_or(0);
    let l3 = sysctl_u64(c"hw.l3cachesize").unwrap_or(0);
    if l1d == 0 && l1i == 0 && l2 == 0 && l3 == 0 {
        return None;
    }
    let mut parts = Vec::new();
    let mut push = |label: &str, n: u64| {
        if n > 0 {
            parts.push(format!("{label}: {}", utils::format_bytes(n)));
        }
    };
    push("L1d", l1d);
    push("L1i", l1i);
    push("L2", l2);
    push("L3", l3);
    let display = parts.join(", ");
    with_vars(
        display,
        &[
            ("l1", utils::format_bytes(l1d + l1i)),
            ("l2", utils::format_bytes(l2)),
            ("l3", utils::format_bytes(l3)),
        ],
    )
}

// ---------------------------------------------------------------------------
// CPU temperature: AppleSMC, same key sets fastfetch averages
// (src/common/apple/smc_temps.c there). SMC serves Intel and Apple
// Silicon alike; there is no separate IOHID path in fastfetch.
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcKeyInfo {
    data_size: u32,
    data_type: u32,
    data_attributes: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SmcKeyData {
    key: u32,
    vers: [u8; 6],
    p_limit: [u8; 16],
    key_info: SmcKeyInfo,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

impl SmcKeyData {
    fn zeroed() -> Self {
        // SAFETY: plain-old-data struct, all-zero is a valid value.
        unsafe { std::mem::zeroed() }
    }
}

// Layout must match the kernel's SMCKeyData_t (80 bytes); the fields
// used here sit at offsets 0 (key), 28 (key_info), 42 (data8) and
// 48 (bytes) in both definitions.
const _: () = assert!(size_of::<SmcKeyData>() == 80);

const SMC_CMD_READ_BYTES: u8 = 5;
const SMC_CMD_READ_KEY_INFO: u8 = 9;
const SMC_KERNEL_INDEX: u32 = 2;

fn mach_task_self() -> Option<u32> {
    static TASK: OnceLock<Option<unsafe extern "C" fn() -> u32>> = OnceLock::new();
    let f = TASK.get_or_init(|| unsafe {
        let h = dlopen_fw(c"/usr/lib/libSystem.B.dylib");
        if h.is_null() {
            None
        } else {
            dlsym_fn(h, c"mach_task_self")
        }
    });
    f.map(|f| unsafe { f() })
}

/// Open AppleSMC user client; caller closes with IOServiceClose.
fn smc_open() -> Option<u32> {
    let api = iokit_api()?;
    let get_service = api.get_matching_service?;
    let open = api.service_open?;
    let matching = unsafe { IOServiceMatching(c"AppleSMC".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    // matching is consumed by IOServiceGetMatchingService.
    let device = unsafe { get_service(0, matching) };
    if device == 0 {
        return None;
    }
    let mut conn = 0u32;
    let rc = match mach_task_self() {
        Some(task) => unsafe { open(device, task, 0, &mut conn) },
        None => -1,
    };
    unsafe { IOObjectRelease(device) };
    (rc == KERN_SUCCESS && conn != 0).then_some(conn)
}

fn smc_call(conn: u32, input: &SmcKeyData) -> Option<SmcKeyData> {
    let call = iokit_api()?.connect_call_struct?;
    let mut output = SmcKeyData::zeroed();
    let mut out_size = size_of::<SmcKeyData>();
    let rc = unsafe {
        call(
            conn,
            SMC_KERNEL_INDEX,
            (input as *const SmcKeyData).cast(),
            size_of::<SmcKeyData>(),
            (&raw mut output).cast(),
            &mut out_size,
        )
    };
    (rc == KERN_SUCCESS).then_some(output)
}

fn smc_read_value(conn: u32, key: &[u8; 4]) -> Option<f64> {
    let key_u32 = u32::from_be_bytes(*key);
    let mut input = SmcKeyData::zeroed();
    input.key = key_u32;
    input.data8 = SMC_CMD_READ_KEY_INFO;
    let info = smc_call(conn, &input)?.key_info;
    if info.data_size == 0 || info.data_size > 32 {
        return None;
    }
    input.key_info.data_size = info.data_size;
    input.data8 = SMC_CMD_READ_BYTES;
    let output = smc_call(conn, &input)?;
    let bytes = &output.bytes;
    let data_type = info.data_type.to_be_bytes();
    let be_u16 = u16::from_be_bytes([bytes[0], bytes[1]]);
    let be_i16 = be_u16 as i16;
    // Type decoding mirrors fastfetch's smcReadValue; temperature keys
    // are "sp78" (Intel) or "flt " (Apple Silicon) in practice.
    let value = match (&data_type, info.data_size) {
        (b"flt ", 4) => f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
        (b"fp1f", 2) => be_u16 as f64 / 32768.0,
        (b"fp4c", 2) => be_u16 as f64 / 4096.0,
        (b"fp5b", 2) => be_u16 as f64 / 2048.0,
        (b"fp6a", 2) => be_u16 as f64 / 1024.0,
        (b"fp79", 2) => be_u16 as f64 / 512.0,
        (b"fp88", 2) => be_u16 as f64 / 256.0,
        (b"fpa6", 2) => be_u16 as f64 / 64.0,
        (b"fpc4", 2) => be_u16 as f64 / 16.0,
        (b"fpe2", 2) => be_u16 as f64 / 4.0,
        (b"sp1e", 2) => be_i16 as f64 / 16384.0,
        (b"sp3c", 2) => be_i16 as f64 / 4096.0,
        (b"sp4b", 2) => be_i16 as f64 / 2048.0,
        (b"sp5a", 2) => be_i16 as f64 / 1024.0,
        (b"sp69", 2) => be_i16 as f64 / 512.0,
        (b"sp78", 2) => be_i16 as f64 / 256.0,
        (b"sp87", 2) => be_i16 as f64 / 128.0,
        (b"sp96", 2) => be_i16 as f64 / 64.0,
        (b"spb4", 2) => be_i16 as f64 / 16.0,
        (b"spf0", 2) => be_i16 as f64,
        _ if data_type.starts_with(b"ui") => match info.data_size {
            1 => bytes[0] as f64,
            2 => be_u16 as f64,
            4 => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
            8 => u64::from_be_bytes(bytes[..8].try_into().ok()?) as f64,
            _ => return None,
        },
        _ if data_type.starts_with(b"si") => match info.data_size {
            1 => bytes[0] as i8 as f64,
            2 => be_i16 as f64,
            4 => i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
            8 => i64::from_be_bytes(bytes[..8].try_into().ok()?) as f64,
            _ => return None,
        },
        _ => return None,
    };
    // Same plausibility window fastfetch applies per sensor.
    (10.0..=120.0).contains(&value).then_some(value)
}

fn smc_average(conn: u32, keys: &[&[u8; 4]]) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0u32;
    for key in keys {
        if let Some(t) = smc_read_value(conn, key) {
            sum += t;
            count += 1;
        }
    }
    if count > 0 {
        Some(sum / count as f64)
    } else {
        None
    }
}

// Per-generation CPU sensor keys, copied from fastfetch's
// ffDetectSmcTemps (which in turn follows exelban/stats).
const SMC_CPU_X64: &[&[u8; 4]] = &[b"TC0D", b"TC0E", b"TC0F", b"TC0P"];
const SMC_CPU_M1: &[&[u8; 4]] = &[
    b"Tp09", b"Tp0T", b"Tp01", b"Tp05", b"Tp0D", b"Tp0H", b"Tp0L", b"Tp0P", b"Tp0X", b"Tp0b",
];
const SMC_CPU_M2: &[&[u8; 4]] = &[
    b"Tp1h", b"Tp1t", b"Tp1p", b"Tp1l", b"Tp01", b"Tp05", b"Tp09", b"Tp0D", b"Tp0X", b"Tp0b",
    b"Tp0f", b"Tp0j",
];
const SMC_CPU_M3: &[&[u8; 4]] = &[
    b"Te05", b"Te0L", b"Te0P", b"Te0S", b"Tf04", b"Tf09", b"Tf0A", b"Tf0B", b"Tf0D", b"Tf0E",
    b"Tf44", b"Tf49", b"Tf4A", b"Tf4B", b"Tf4D", b"Tf4E",
];
const SMC_CPU_M4: &[&[u8; 4]] = &[
    b"Te05", b"Te0S", b"Te09", b"Te0H", b"Tp01", b"Tp05", b"Tp09", b"Tp0D", b"Tp0V", b"Tp0Y",
    b"Tp0b", b"Tp0e",
];
const SMC_CPU_M5: &[&[u8; 4]] = &[
    b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0G", b"Tp0K", b"Tp0O", b"Tp0R", b"Tp0U", b"Tp0X",
    b"Tp0a", b"Tp0d", b"Tp0g", b"Tp0j", b"Tp0m", b"Tp0p", b"Tp0u", b"Tp0y",
];
const SMC_CPU_M6: &[&[u8; 4]] = &[
    b"Tp07", b"Tp09", b"Tp0j", b"Tp0g", b"Tp0I", b"Tp0E", b"Tp0L", b"Tp0G", b"Tp0d", b"Tp05",
    b"Tp0m", b"Tp0b", b"Te07", b"Te08", b"Te09",
];
const SMC_CPU_M_SERIES: &[&[&[u8; 4]]] = &[
    SMC_CPU_M1, SMC_CPU_M2, SMC_CPU_M3, SMC_CPU_M4, SMC_CPU_M5, SMC_CPU_M6,
];

fn cpu_temp_celsius() -> Option<f64> {
    let conn = smc_open()?;
    let result = (|| {
        if !is_apple_silicon() {
            return smc_average(conn, SMC_CPU_X64);
        }
        // "Apple M4 Pro" -> generation 4, like fastfetch. A future
        // generation has no known key set; probe the known sets
        // newest-first and average the first that answers (its keys
        // that exist on the new chip are still CPU core sensors).
        let generation = cpu_brand()
            .and_then(|brand| brand.strip_prefix("Apple M"))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse::<usize>().ok());
        match generation {
            Some(g @ 1..=6) => smc_average(conn, SMC_CPU_M_SERIES[g - 1]),
            _ => SMC_CPU_M_SERIES
                .iter()
                .rev()
                .find_map(|keys| smc_average(conn, keys)),
        }
    })();
    if let Some(close) = iokit_api().and_then(|a| a.service_close) {
        unsafe { close(conn) };
    }
    result
}

fn cputemp() -> Collected {
    let celsius = cpu_temp_celsius()?;
    // Format and vars mirror Linux hardware::cputemp::format_temp.
    let c = celsius.round() as i64;
    let f = ((c as f64 * 9.0 / 5.0) + 32.0).round() as i64;
    let display = format!("{c}°C");
    let color = if c < 60 {
        "\x1b[32m"
    } else if c <= 80 {
        "\x1b[33m"
    } else {
        "\x1b[31m"
    };
    with_vars(
        display.clone(),
        &[
            ("temp", display.clone()),
            ("t", display),
            ("celsius", c.to_string()),
            ("c", c.to_string()),
            ("fahrenheit", f.to_string()),
            ("f", f.to_string()),
            ("color", color.into()),
            ("reset", "\x1b[0m".into()),
        ],
    )
}

fn gpu(hide_igpu: bool, hide_dgpu: bool) -> Collected {
    if hide_igpu && !hide_dgpu {
        // Apple GPUs are integrated; honour hide-integrated.
        return None;
    }
    // Apple Silicon: the GPU name is the SoC brand. Skip IOKit on the
    // default path so dyld never maps the framework.
    let mut names = if is_apple_silicon() {
        cpu_brand()
            .map(|brand| vec![format!("{brand} GPU")])
            .unwrap_or_default()
    } else {
        let mut names = iokit_names(c"IOAccelerator");
        if names.is_empty() {
            names = iokit_names(c"AGXAccelerator");
        }
        names
    };
    if names.is_empty()
        && let Some(brand) = cpu_brand()
    {
        names.push(format!("{brand} GPU"));
    }
    if names.is_empty() {
        return None;
    }
    let display = names.join(", ");
    with_vars(display.clone(), &[("name", display)])
}

fn gpudriver() -> Collected {
    display_only(if is_apple_silicon() {
        "macOS GPU Driver (Metal)".into()
    } else {
        "macOS GPU Driver".into()
    })
}

fn vulkan() -> Collected {
    if utils::exists_bytes(b"/usr/local/lib/libMoltenVK.dylib")
        || utils::exists_bytes(b"/opt/homebrew/lib/libMoltenVK.dylib")
    {
        display_only("MoltenVK".into())
    } else {
        None
    }
}

fn opengl() -> Collected {
    if utils::is_dir_bytes(b"/System/Library/Frameworks/OpenGL.framework") {
        display_only("Apple OpenGL".into())
    } else {
        None
    }
}

fn opencl() -> Collected {
    if utils::is_dir_bytes(b"/System/Library/Frameworks/OpenCL.framework") {
        display_only("Apple OpenCL".into())
    } else {
        None
    }
}

fn disk(ctx: &CollectContext<'_>) -> Collected {
    crate::modules::hardware::disk::collect_with_options(
        crate::modules::hardware::disk::DiskOptions {
            folders: ctx.disk_folders,
            show_removable: ctx.disk_show_removable,
            show_btrfs_subvolumes: ctx.disk_show_btrfs_subvolumes,
            age_vars: ctx.disk_age_vars,
        },
    )
}

fn physicaldisk() -> Collected {
    let rows = iokit_scan(
        c"IOMedia",
        &[
            c"BSD Name",
            c"Size",
            c"Whole",
            c"Product",
            c"Model",
            c"Removable",
        ],
        true,
        false,
    );
    let mut parts = Vec::new();
    for row in rows {
        if !row.get("Whole").is_some_and(|w| w == "true" || w == "1") {
            continue;
        }
        if row
            .get("Removable")
            .is_some_and(|r| r == "true" || r == "1")
        {
            continue;
        }
        if row.get("Class").is_some_and(|c| c.contains("APFS")) {
            continue;
        }
        let product = row
            .get("Product")
            .or_else(|| row.get("Model"))
            .map(String::as_str)
            .unwrap_or("");
        // Disk images are synthesized from the real block device.
        if product.to_ascii_lowercase().contains("disk image") {
            continue;
        }
        let name = if product.is_empty() {
            row.get("BSD Name")
                .cloned()
                .unwrap_or_else(|| "Disk".into())
        } else {
            product.to_string()
        };
        if let Some(sz) = row.get("Size").and_then(|s| s.parse::<u64>().ok()) {
            if sz == 0 {
                continue;
            }
            parts.push(format!("{} ({})", name, utils::format_bytes(sz)));
        } else if !name.is_empty() {
            parts.push(name);
        }
    }
    parts.sort();
    parts.dedup();
    if parts.is_empty() {
        None
    } else {
        let display = parts.join(", ");
        with_vars(display.clone(), &[("name", display)])
    }
}

fn physicalmemory() -> Collected {
    let total = sysctl_u64(c"hw.memsize")?;
    let display = utils::format_bytes(total);
    with_vars(
        format!("Apple ({display})"),
        &[
            ("total", display.clone()),
            ("type", "LPDDR".into()),
            ("speed", String::new()),
        ],
    )
}

fn diskio() -> Collected {
    // IOBlockStorageDriver "Statistics" counters, summed over whole
    // physical disks like Linux diskio sums /proc/diskstats. Disk
    // images are skipped (their IO already lands on the host disk),
    // as are non-whole media and APFS synthesized media. Product is
    // not always published, so the IOMedia registry name is checked
    // as well.
    let api = iokit_api()?;
    let matching = unsafe { IOServiceMatching(c"IOBlockStorageDriver".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut it: IoIterator = 0;
    // matching is consumed by IOServiceGetMatchingServices.
    if unsafe { IOServiceGetMatchingServices(0, matching, &mut it) } != KERN_SUCCESS {
        return None;
    }
    let alloc = kcf_allocator();
    let stats_key = cfstr(c"Statistics");
    let whole_key = cfstr(c"Whole");
    let product_key = cfstr(c"Product");
    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    let mut drivers = 0u32;
    loop {
        let driver = unsafe { IOIteratorNext(it) };
        if driver == 0 {
            break;
        }
        let mut skip = false;
        if let Some(child_entry) = api.child_entry {
            let mut media: IoObject = 0;
            if unsafe { child_entry(driver, c"IOService".as_ptr(), &mut media) } == KERN_SUCCESS
                && media != 0
            {
                let mut class_buf = [0u8; 128];
                if unsafe { IOObjectGetClass(media, class_buf.as_mut_ptr().cast()) } == KERN_SUCCESS
                    && let Some(n) = class_buf.iter().position(|&b| b == 0)
                    && let Ok(class) = std::str::from_utf8(&class_buf[..n])
                    && class.contains("APFS")
                {
                    skip = true;
                }
                if !skip {
                    let mut name_buf = [0u8; 128];
                    if unsafe { IORegistryEntryGetName(media, name_buf.as_mut_ptr().cast()) }
                        == KERN_SUCCESS
                        && let Some(n) = name_buf.iter().position(|&b| b == 0)
                        && let Ok(name) = std::str::from_utf8(&name_buf[..n])
                        && is_disk_image_label(name)
                    {
                        skip = true;
                    }
                }
                if !skip && let Some(key) = whole_key {
                    let whole = unsafe { IORegistryEntryCreateCFProperty(media, key, alloc, 0) };
                    if !whole.is_null() {
                        // Whole=false means a partition slipped in as the
                        // child; a missing property keeps the driver.
                        if cf_to_string(whole).is_some_and(|w| w != "true" && w != "1") {
                            skip = true;
                        }
                        unsafe { CFRelease(whole) };
                    }
                }
                if !skip && let (Some(search), Some(key)) = (api.search_prop, product_key) {
                    // kIORegistryIterateRecursively | kIORegistryIterateParents
                    let product =
                        unsafe { search(media, c"IOService".as_ptr(), key, alloc, 1 | 2) };
                    if !product.is_null() {
                        if cf_to_string(product).is_some_and(|p| is_disk_image_label(&p)) {
                            skip = true;
                        }
                        unsafe { CFRelease(product) };
                    }
                }
                unsafe { IOObjectRelease(media) };
            }
        }
        if !skip && let Some(key) = stats_key {
            let stats = unsafe { IORegistryEntryCreateCFProperty(driver, key, alloc, 0) };
            if !stats.is_null() {
                if let Some(r) = dict_i64(stats, c"Bytes (Read)") {
                    read_bytes = read_bytes.saturating_add(r.max(0) as u64);
                }
                if let Some(w) = dict_i64(stats, c"Bytes (Write)") {
                    write_bytes = write_bytes.saturating_add(w.max(0) as u64);
                }
                drivers += 1;
                unsafe { CFRelease(stats) };
            }
        }
        unsafe { IOObjectRelease(driver) };
    }
    for key in [stats_key, whole_key, product_key].into_iter().flatten() {
        unsafe { CFRelease(key) };
    }
    unsafe { IOObjectRelease(it) };
    if drivers == 0 {
        return None;
    }
    // Display and vars mirror Linux hardware::diskio.
    let read_fmt = utils::format_bytes(read_bytes);
    let write_fmt = utils::format_bytes(write_bytes);
    let display = format!("R: {read_fmt} / W: {write_fmt}");
    with_vars(
        display,
        &[
            ("read", read_fmt),
            ("write", write_fmt),
            (
                "total",
                utils::format_bytes(read_bytes.saturating_add(write_bytes)),
            ),
            ("read_bytes", read_bytes.to_string()),
            ("write_bytes", write_bytes.to_string()),
        ],
    )
}

fn brightness() -> Collected {
    // Internal panel via the private DisplayServices framework, the
    // path fastfetch takes first (brightness_apple.c). External
    // monitors need DDC/CI over I2C there; not ported, so an external
    // display simply does not appear unless DisplayServices answers
    // for it (Apple displays do).
    let mut panels: Vec<u64> = Vec::new();
    if let Some(cg) = cg_api() {
        let mut ids = [0u32; 16];
        let mut n = 0u32;
        if unsafe { (cg.active)(16, ids.as_mut_ptr(), &mut n) } == 0 && n > 0 {
            let get_brightness = unsafe {
                let h = dlopen_fw(
                    c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
                );
                if h.is_null() {
                    None
                } else {
                    dlsym_fn::<unsafe extern "C" fn(u32, *mut f32) -> i32>(
                        h,
                        c"DisplayServicesGetBrightness",
                    )
                }
            };
            if let Some(get_brightness) = get_brightness {
                for id in ids.iter().copied().take(n as usize) {
                    let mut value = 0.0f32;
                    if unsafe { get_brightness(id, &mut value) } == 0
                        && (0.0..=1.0).contains(&value)
                    {
                        panels.push((value as f64 * 100.0).round() as u64);
                    }
                }
            }
        }
    }
    if panels.is_empty() {
        // Intel-era fallback: IODisplayConnect float parameter, the
        // pre-DisplayServices route. Apple Silicon has no such service.
        if let Some(get_param) = iokit_api().and_then(|a| a.display_float_param) {
            let matching = unsafe { IOServiceMatching(c"IODisplayConnect".as_ptr()) };
            if !matching.is_null() {
                let mut it: IoIterator = 0;
                if unsafe { IOServiceGetMatchingServices(0, matching, &mut it) } == KERN_SUCCESS {
                    if let Some(key) = cfstr(c"brightness") {
                        loop {
                            let service = unsafe { IOIteratorNext(it) };
                            if service == 0 {
                                break;
                            }
                            let mut value = 0.0f32;
                            if unsafe { get_param(service, 0, key, &mut value) } == KERN_SUCCESS
                                && (0.0..=1.0).contains(&value)
                            {
                                panels.push((value as f64 * 100.0).round() as u64);
                            }
                            unsafe { IOObjectRelease(service) };
                        }
                        unsafe { CFRelease(key) };
                    }
                    unsafe { IOObjectRelease(it) };
                }
            }
        }
    }
    let pct = *panels.first()?;
    // Format and vars mirror Linux hardware::brightness.
    let display = if panels.len() == 1 {
        format!("{pct}%")
    } else {
        panels
            .iter()
            .enumerate()
            .map(|(i, p)| format!("Display {}: {p}%", i + 1))
            .collect::<Vec<_>>()
            .join(", ")
    };
    with_vars(display, &[("pct", pct.to_string())])
}

fn battery() -> Collected {
    let blob = unsafe { IOPSCopyPowerSourcesInfo() };
    if blob.is_null() {
        return None;
    }
    let _blob = CfRet(blob);
    let list = unsafe { IOPSCopyPowerSourcesList(blob) };
    if list.is_null() {
        return None;
    }
    let _list = CfRet(list);
    let n = unsafe { CFArrayGetCount(list) };
    let mut displays = Vec::new();
    let mut vars = FastMap::new();
    for i in 0..n {
        let ps = unsafe { CFArrayGetValueAtIndex(list, i) };
        if ps.is_null() {
            continue;
        }
        let desc = unsafe { IOPSGetPowerSourceDescription(blob, ps) };
        if desc.is_null() {
            continue;
        }
        let ty = dict_string(desc, c"Type").unwrap_or_default();
        if !ty.is_empty() && ty != "InternalBattery" && ty != "Battery" {
            continue;
        }
        let cur = dict_i64(desc, c"Current Capacity");
        let max = dict_i64(desc, c"Max Capacity");
        let charging = dict_bool(desc, c"Is Charging").unwrap_or(false);
        let state = dict_string(desc, c"Power Source State").unwrap_or_default();
        let pct = match (cur, max) {
            (Some(c), Some(m)) if m > 0 => c * 100 / m,
            _ => dict_i64(desc, c"Current Capacity").unwrap_or(0),
        };
        if pct <= 0 && cur.is_none() {
            continue;
        }
        let status = if charging {
            "Charging"
        } else if state == "AC Power" {
            "AC"
        } else {
            "Discharging"
        };
        displays.push(format!("{pct}% [{status}]"));
        vars.insert("pct".into(), pct.to_string());
        vars.insert("status".into(), status.into());
        if let Some(h) = dict_string(desc, c"BatteryHealth") {
            vars.insert("health".into(), h);
        }
    }
    if displays.is_empty() {
        None
    } else {
        Some((displays.join(", "), vars))
    }
}

fn poweradapter() -> Collected {
    let blob = unsafe { IOPSCopyPowerSourcesInfo() };
    if blob.is_null() {
        return None;
    }
    let _blob = CfRet(blob);
    let list = unsafe { IOPSCopyPowerSourcesList(blob) };
    if list.is_null() {
        return None;
    }
    let _list = CfRet(list);
    let n = unsafe { CFArrayGetCount(list) };
    for i in 0..n {
        let ps = unsafe { CFArrayGetValueAtIndex(list, i) };
        if ps.is_null() {
            continue;
        }
        let desc = unsafe { IOPSGetPowerSourceDescription(blob, ps) };
        if desc.is_null() {
            continue;
        }
        let state = dict_string(desc, c"Power Source State").unwrap_or_default();
        if state == "AC Power" {
            let watts =
                dict_i64(desc, c"Watts").or_else(|| dict_f64(desc, c"Watts").map(|w| w as i64));
            let display = match watts {
                Some(w) if w > 0 => format!("Connected ({w} W)"),
                _ => "Connected".into(),
            };
            return display_only(display);
        }
    }
    display_only("Disconnected".into())
}

fn powerprofile() -> Collected {
    match sysctl_i32(c"kern.powermanagement.lowpowermode") {
        Some(1) => display_only("Low Power".into()),
        Some(_) => display_only("Automatic".into()),
        None => display_only("Automatic".into()),
    }
}

fn display_lines() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let api = cg_api()?;
            let mut ids = [0u32; 16];
            let mut n = 0u32;
            let rc = unsafe { (api.active)(16, ids.as_mut_ptr(), &mut n) };
            if rc != 0 || n == 0 {
                return None;
            }
            let mut parts = Vec::new();
            for id in ids.iter().copied().take(n as usize) {
                let w = unsafe { (api.wide)(id) };
                let h = unsafe { (api.high)(id) };
                if w == 0 || h == 0 {
                    continue;
                }
                let mode = unsafe { (api.copy_mode)(id) };
                let hz = if mode.is_null() {
                    0.0
                } else {
                    let r = unsafe { (api.mode_hz)(mode) };
                    unsafe { (api.mode_release)(mode) };
                    r
                };
                if hz > 0.0 {
                    parts.push(format!("{w}x{h} @ {hz:.0} Hz"));
                } else {
                    parts.push(format!("{w}x{h}"));
                }
            }
            (!parts.is_empty()).then(|| parts.join(", "))
        })
        .as_deref()
}

fn display() -> Collected {
    let display = display_lines()?.to_string();
    with_vars(display.clone(), &[("resolution", display)])
}

fn displayserver() -> Collected {
    display_only("Quartz Compositor".into())
}

fn resolution() -> Collected {
    display()
}

fn monitor() -> Collected {
    display()
}

// ---------------------------------------------------------------------------
// Peripherals
// ---------------------------------------------------------------------------

fn hid(_kind: &str, class: &CStr) -> Collected {
    let mut names = iokit_names(class);
    names.sort();
    names.dedup();
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

fn touchpad() -> Collected {
    let names = iokit_names(c"AppleMultitouchDevice");
    if names.is_empty() {
        hid("touchpad", c"AppleUSBMultitouch")
    } else {
        display_only(names.join(", "))
    }
}

fn camera() -> Collected {
    let mut names = iokit_names(c"AppleCameraInterface");
    names.sort();
    names.dedup();
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

fn gamepad() -> Collected {
    hid("gamepad", c"AppleGCGamepad")
}

fn bluetooth() -> Collected {
    let controllers = iokit_names(c"IOBluetoothHCIController");
    if controllers.is_empty() && iokit_names(c"IOBluetoothDevice").is_empty() {
        return None;
    }
    display_only("On".into())
}

fn bluetoothradio() -> Collected {
    let names = iokit_names(c"IOBluetoothHCIController");
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

fn audioserver() -> Collected {
    display_only("CoreAudio".into())
}

fn sound() -> Collected {
    let names = iokit_names(c"IOAudioEngine");
    if names.is_empty() {
        display_only("Apple Audio".into())
    } else {
        display_only(names.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

fn netadapter() -> Collected {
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

fn wifi() -> Collected {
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

fn netio() -> Collected {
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
// that needs build/packaging changes outside this file. Until then
// the in-process path covers macOS < 15.4 (and com.apple.*-signed
// builds), and on newer systems an installed `media-control`
// (ungive/media-control, works on all versions via an entitled
// helper) or `nowplaying-cli` is used when present, mirroring the
// playerctl fallback on Linux. nowplaying-cli itself reads through
// MediaRemote, so it is subject to the same 15.4 gate.
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct MediaInfo {
    player: String,
    status: String,
    title: String,
    artist: String,
    album: String,
    url: String,
    length_us: Option<i64>,
}

fn media_clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn media(timeout_ms: u64) -> Collected {
    let info = collect_media_cached(timeout_ms)?;
    if media_clean(&info.title).is_empty() {
        return None;
    }
    // Display and vars mirror Linux content::media::format_media.
    let title = media_clean(&info.title);
    let artist = media_clean(&info.artist);
    let album = media_clean(&info.album);
    let status = media_clean(&info.status);
    let player = media_clean(&info.player);
    let url = media_clean(&info.url);
    let display = match (artist.is_empty(), album.is_empty()) {
        (false, false) => format!("{artist} - {title} ({album})"),
        (false, true) => format!("{artist} - {title}"),
        (true, false) => format!("{title} ({album})"),
        (true, true) => title.clone(),
    };
    let mut pairs: Vec<(&str, String)> = vec![("title", title)];
    if !artist.is_empty() {
        pairs.push(("artist", artist));
    }
    if !album.is_empty() {
        pairs.push(("album", album));
    }
    if !status.is_empty() {
        pairs.push(("status", status));
    }
    if !player.is_empty() {
        pairs.push(("player", player));
    }
    if !url.is_empty() {
        pairs.push(("url", url));
    }
    if let Some(length) = info.length_us.filter(|l| *l > 0) {
        pairs.push(("length_us", length.to_string()));
    }
    with_vars(display, &pairs)
}

fn player(timeout_ms: u64) -> Collected {
    let info = collect_media_cached(timeout_ms)?;
    // Display and vars mirror Linux content::media::format_player.
    let player = media_clean(&info.player);
    if player.is_empty() {
        return None;
    }
    let status = media_clean(&info.status);
    let display = if status.is_empty() {
        player.clone()
    } else {
        format!("{player} ({status})")
    };
    let mut pairs: Vec<(&str, String)> = vec![("player", player)];
    if !status.is_empty() {
        pairs.push(("status", status));
    }
    with_vars(display, &pairs)
}

/// One collection serves both `media` and `player` in a run, cached
/// for 500 ms like the Linux collector.
fn collect_media_cached(timeout_ms: u64) -> Option<MediaInfo> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type MediaCache = Mutex<Option<(Instant, Option<MediaInfo>)>>;
    static CACHE: OnceLock<MediaCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, info)) = &*guard
        && at.elapsed() < Duration::from_millis(500)
    {
        return info.clone();
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let info = collect_media_uncached(deadline);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), info.clone()));
    }
    info
}

fn collect_media_uncached(deadline: std::time::Instant) -> Option<MediaInfo> {
    // Split the budget like Linux (D-Bus first, playerctl gets the
    // rest): MediaRemote normally answers in milliseconds or with an
    // empty dictionary on macOS 15.4+, so half is plenty, and the
    // external fallback keeps the other half. With no fallback
    // installed MediaRemote gets the whole budget.
    let fallback = ["media-control", "nowplaying-cli"]
        .into_iter()
        .find(|name| find_in_path(name).is_some());
    let mr_deadline = if fallback.is_some() {
        let half = deadline.saturating_duration_since(std::time::Instant::now()) / 2;
        std::time::Instant::now() + half
    } else {
        deadline
    };
    if let Some(info) = media_remote(mr_deadline) {
        return Some(info);
    }
    // media-control first: it is the one that still works on
    // macOS 15.4+. A `null` answer from it is authoritative (nothing
    // playing), so nowplaying-cli is only tried when it could not
    // run at all.
    match fallback {
        Some("media-control") => match media_control(deadline) {
            MediaControlOutcome::Info(info) => Some(info),
            MediaControlOutcome::NothingPlaying => None,
            MediaControlOutcome::Failed => {
                if find_in_path("nowplaying-cli").is_some() {
                    nowplaying_cli(deadline)
                } else {
                    None
                }
            }
        },
        Some(_) => nowplaying_cli(deadline),
        None => None,
    }
}

fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if let Ok(c) = std::ffi::CString::new(candidate.as_os_str().as_encoded_bytes())
            && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
        {
            return Some(candidate);
        }
    }
    None
}

/// Run a helper to completion within the deadline, stdout capped.
/// Mirrors the playerctl spawn on Linux, plus a reader thread so a
/// chatty helper (base64 artwork) cannot deadlock on a full pipe.
fn run_helper(
    program: &std::path::Path,
    args: &[&str],
    deadline: std::time::Instant,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if std::time::Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut kept = Vec::with_capacity(64 * 1024);
            let mut buf = [0u8; 8192];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if kept.len() < 256 * 1024 {
                            let take = n.min(256 * 1024 - kept.len());
                            kept.extend_from_slice(&buf[..take]);
                        }
                    }
                }
            }
            kept
        })
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep((deadline - now).min(std::time::Duration::from_millis(2)));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader.and_then(|r| r.join().ok())?;
    if !status?.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output).into_owned())
}

enum MediaControlOutcome {
    Info(MediaInfo),
    NothingPlaying,
    Failed,
}

fn media_control(deadline: std::time::Instant) -> MediaControlOutcome {
    let Some(program) = find_in_path("media-control") else {
        return MediaControlOutcome::Failed;
    };
    // --no-artwork keeps the base64 cover out of the pipe; older
    // builds without the flag fail and we retry plain `get`.
    let output = run_helper(&program, &["get", "--no-artwork"], deadline)
        .or_else(|| run_helper(&program, &["get"], deadline));
    let Some(output) = output else {
        return MediaControlOutcome::Failed;
    };
    let trimmed = output.trim();
    if trimmed == "null" || trimmed.is_empty() {
        return MediaControlOutcome::NothingPlaying;
    }
    let title = json_string(trimmed, "title").unwrap_or_default();
    if title.is_empty() {
        return MediaControlOutcome::NothingPlaying;
    }
    let playing = json_bool(trimmed, "playing");
    MediaControlOutcome::Info(MediaInfo {
        player: json_string(trimmed, "bundleIdentifier")
            .map(|id| player_name_from_bundle_id(&id))
            .unwrap_or_default(),
        status: match playing {
            Some(true) => "Playing".into(),
            Some(false) => "Paused".into(),
            None => String::new(),
        },
        title,
        artist: json_string(trimmed, "artist").unwrap_or_default(),
        album: json_string(trimmed, "album").unwrap_or_default(),
        url: String::new(),
        length_us: json_number(trimmed, "duration")
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64),
    })
}

fn nowplaying_cli(deadline: std::time::Instant) -> Option<MediaInfo> {
    let program = find_in_path("nowplaying-cli")?;
    let output = run_helper(
        &program,
        &[
            "get",
            "title",
            "artist",
            "album",
            "duration",
            "playbackRate",
        ],
        deadline,
    )?;
    let mut lines = output.lines();
    let field = |lines: &mut std::str::Lines<'_>| {
        let v = lines.next().unwrap_or("").trim();
        if v == "null" {
            String::new()
        } else {
            v.to_string()
        }
    };
    let title = field(&mut lines);
    if title.is_empty() {
        return None;
    }
    let artist = field(&mut lines);
    let album = field(&mut lines);
    let duration: Option<f64> = field(&mut lines).parse().ok();
    let rate: Option<f64> = field(&mut lines).parse().ok();
    Some(MediaInfo {
        // nowplaying-cli does not report which app is playing here;
        // name the source like the Linux playerctl fallback does.
        player: "nowplaying-cli".into(),
        status: match rate {
            Some(r) if r > 0.0 => "Playing".into(),
            Some(_) => "Paused".into(),
            None => String::new(),
        },
        title,
        artist,
        album,
        url: String::new(),
        length_us: duration
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64),
    })
}

/// "com.spotify.client" -> "spotify client", fastfetch's fallback
/// when no display name is available.
fn player_name_from_bundle_id(id: &str) -> String {
    let rest = id.strip_prefix("com.").unwrap_or(id);
    media_clean(&rest.replace('.', " "))
}

// Minimal JSON field extraction for media-control's flat object; not
// a general parser. Keys are matched as `"key"` followed by `:`.
fn json_value_start<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut needle = String::with_capacity(key.len() + 2);
    needle.push('"');
    needle.push_str(key);
    needle.push('"');
    let mut from = 0;
    loop {
        let at = json[from..].find(&needle)? + from;
        let rest = json[at + needle.len()..].trim_start();
        if let Some(value) = rest.strip_prefix(':') {
            return Some(value.trim_start());
        }
        from = at + needle.len();
    }
}

fn json_string(json: &str, key: &str) -> Option<String> {
    let value = json_value_start(json, key)?;
    let mut chars = value.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex = |chars: &mut std::str::Chars<'_>| -> Option<u32> {
                        let mut n = 0u32;
                        for _ in 0..4 {
                            n = n * 16 + chars.next()?.to_digit(16)?;
                        }
                        Some(n)
                    };
                    let mut code = hex(&mut chars)?;
                    if (0xD800..0xDC00).contains(&code) {
                        // High surrogate: expect a \uXXXX low half.
                        let mut lookahead = chars.clone();
                        if lookahead.next() == Some('\\')
                            && lookahead.next() == Some('u')
                            && let Some(low) = hex(&mut lookahead)
                            && (0xDC00..0xE000).contains(&low)
                        {
                            chars = lookahead;
                            code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        }
                    }
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

fn json_number(json: &str, key: &str) -> Option<f64> {
    let value = json_value_start(json, key)?;
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

fn json_bool(json: &str, key: &str) -> Option<bool> {
    let value = json_value_start(json, key)?;
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

// --- MediaRemote via hand-built blocks (no ObjC runtime crate) ---

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

#[repr(C)]
struct MrBlock {
    isa: *const libc::c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*mut MrBlock, CfTypeRef),
    descriptor: *const BlockDescriptor,
    ctx: *const MrContext,
}

struct MrState {
    pending: usize,
    title: String,
    artist: String,
    album: String,
    length_us: Option<i64>,
    playback_rate: Option<f64>,
    playing: Option<bool>,
    display_id: String,
    display_name: String,
}

struct MrContext {
    state: std::sync::Mutex<MrState>,
    done: std::sync::Condvar,
}

impl MrContext {
    fn finish(&self, fill: impl FnOnce(&mut MrState)) {
        if let Ok(mut state) = self.state.lock() {
            fill(&mut state);
            state.pending = state.pending.saturating_sub(1);
            if state.pending == 0 {
                self.done.notify_all();
            }
        }
    }
}

unsafe extern "C" fn mr_info_invoke(block: *mut MrBlock, info: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        if info.is_null() {
            return;
        }
        state.title = dict_string(info, c"kMRMediaRemoteNowPlayingInfoTitle").unwrap_or_default();
        state.artist = dict_string(info, c"kMRMediaRemoteNowPlayingInfoArtist").unwrap_or_default();
        state.album = dict_string(info, c"kMRMediaRemoteNowPlayingInfoAlbum").unwrap_or_default();
        state.length_us = dict_f64(info, c"kMRMediaRemoteNowPlayingInfoDuration")
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64);
        state.playback_rate = dict_f64(info, c"kMRMediaRemoteNowPlayingInfoPlaybackRate");
    });
}

unsafe extern "C" fn mr_playing_invoke(block: *mut MrBlock, playing: CfTypeRef) {
    // BOOL arrives in the same register slot as a pointer-sized arg;
    // only its low byte is defined.
    let playing = playing as usize & 0xff != 0;
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| state.playing = Some(playing));
}

unsafe extern "C" fn mr_display_id_invoke(block: *mut MrBlock, display_id: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        state.display_id = cf_to_string(display_id).unwrap_or_default();
    });
}

unsafe extern "C" fn mr_display_name_invoke(block: *mut MrBlock, name: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        state.display_name = cf_to_string(name).unwrap_or_default();
    });
}

struct MediaRemoteApi {
    queue: *mut libc::c_void,
    block_isa: *const libc::c_void,
    get_info: unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock),
    get_playing: unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock),
    get_display_id: Option<unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock)>,
    get_display_name: Option<unsafe extern "C" fn(i32, *mut libc::c_void, *mut MrBlock)>,
}
unsafe impl Send for MediaRemoteApi {}
unsafe impl Sync for MediaRemoteApi {}

fn media_remote_api() -> Option<&'static MediaRemoteApi> {
    static API: OnceLock<Option<MediaRemoteApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let _ = cf_api()?;
        let mr = dlopen_fw(c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote");
        if mr.is_null() {
            return None;
        }
        let system = dlopen_fw(c"/usr/lib/libSystem.B.dylib");
        if system.is_null() {
            return None;
        }
        let get_global_queue: unsafe extern "C" fn(isize, usize) -> *mut libc::c_void =
            dlsym_fn(system, c"dispatch_get_global_queue")?;
        let block_isa = dlsym_ptr(system, c"_NSConcreteStackBlock");
        if block_isa.is_null() {
            return None;
        }
        // DISPATCH_QUEUE_PRIORITY_HIGH; the main queue would need a
        // runloop this CLI never spins.
        let queue = get_global_queue(2, 0);
        if queue.is_null() {
            return None;
        }
        Some(MediaRemoteApi {
            queue,
            block_isa: block_isa.cast_const(),
            get_info: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingInfo")?,
            get_playing: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationIsPlaying")?,
            get_display_id: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationDisplayID"),
            get_display_name: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationDisplayName"),
        })
    })
    .as_ref()
}

fn media_remote(deadline: std::time::Instant) -> Option<MediaInfo> {
    let api = media_remote_api()?;
    let pending =
        2 + usize::from(api.get_display_id.is_some()) + usize::from(api.get_display_name.is_some());
    // Leaked on purpose: on timeout a callback may still fire and
    // write through the captured pointer. One small context per
    // uncached collection (500 ms cache above) in a one-shot CLI.
    let ctx: &'static MrContext = Box::leak(Box::new(MrContext {
        state: std::sync::Mutex::new(MrState {
            pending,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            length_us: None,
            playback_rate: None,
            playing: None,
            display_id: String::new(),
            display_name: String::new(),
        }),
        done: std::sync::Condvar::new(),
    }));
    static DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: size_of::<MrBlock>(),
    };
    let make_block = |invoke: unsafe extern "C" fn(*mut MrBlock, CfTypeRef)| MrBlock {
        isa: api.block_isa,
        flags: 0,
        reserved: 0,
        invoke,
        descriptor: &DESCRIPTOR,
        ctx,
    };
    // MediaRemote copies the blocks before returning (they are
    // invoked asynchronously), so stack literals are fine.
    let mut info_block = make_block(mr_info_invoke);
    let mut playing_block = make_block(mr_playing_invoke);
    let mut id_block = make_block(mr_display_id_invoke);
    let mut name_block = make_block(mr_display_name_invoke);
    unsafe {
        (api.get_info)(api.queue, &mut info_block);
        (api.get_playing)(api.queue, &mut playing_block);
        if let Some(get_display_id) = api.get_display_id {
            get_display_id(api.queue, &mut id_block);
        }
        if let Some(get_display_name) = api.get_display_name {
            get_display_name(0, api.queue, &mut name_block);
        }
    }
    let mut state = ctx.state.lock().ok()?;
    while state.pending > 0 {
        let now = std::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let (guard, _) = ctx.done.wait_timeout(state, deadline - now).ok()?;
        state = guard;
    }
    if state.title.is_empty() && state.display_name.is_empty() && state.display_id.is_empty() {
        // Nothing playing, or macOS 15.4+ gated the answer (empty
        // dictionary, no app): let the fallback try.
        return None;
    }
    let player = if !state.display_name.is_empty() {
        state.display_name.clone()
    } else if !state.display_id.is_empty() {
        player_name_from_bundle_id(&state.display_id)
    } else {
        String::new()
    };
    let status = match state.playing {
        Some(true) => "Playing".into(),
        Some(false) => "Paused".into(),
        None => match state.playback_rate {
            Some(rate) if rate > 0.0 => "Playing".into(),
            Some(_) => "Paused".into(),
            None => String::new(),
        },
    };
    Some(MediaInfo {
        player,
        status,
        title: state.title.clone(),
        artist: state.artist.clone(),
        album: state.album.clone(),
        // MediaRemote's now-playing dictionary has no URL key.
        url: String::new(),
        length_us: state.length_us,
    })
}

fn codec() -> Collected {
    display_only("VideoToolbox".into())
}

fn containers() -> Collected {
    if utils::exists_bytes(b"/.dockerenv") {
        return display_only("Docker".into());
    }
    if utils::is_dir_bytes(b"/var/run/docker.sock")
        || utils::exists_bytes(b"/var/run/docker.sock")
        || utils::exists_bytes(b"/Users") && utils::is_dir_bytes(b"/Applications/Docker.app")
    {
        // Presence of Docker.app is not a running container. Probe the
        // default socket without connecting.
        if utils::exists_bytes(b"/var/run/docker.sock")
            || std::path::Path::new("/var/run/docker.sock").exists()
        {
            return display_only("Docker".into());
        }
    }
    crate::modules::detail::containers::collect()
}

fn list_pids(buf: &mut Vec<i32>) -> usize {
    if buf.len() < 512 {
        buf.resize(512, 0);
    }
    loop {
        let n = unsafe {
            proc_listpids(
                PROC_ALL_PIDS,
                0,
                buf.as_mut_ptr().cast(),
                (buf.len() * size_of::<i32>()) as i32,
            )
        };
        if n <= 0 {
            return 0;
        }
        let need = n as usize / size_of::<i32>();
        if need <= buf.len() {
            return need;
        }
        buf.resize(need + 64, 0);
    }
}

pub(crate) fn top(_budget: usize) -> Collected {
    let mut pids = Vec::new();
    let count = list_pids(&mut pids);
    if count == 0 {
        return None;
    }
    let mut best_pid = 0i32;
    let mut best_rss = 0u64;
    let mut info = MaybeUninit::<ProcTaskInfo>::uninit();
    for &pid in &pids[..count] {
        if pid <= 0 {
            continue;
        }
        let got = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTASKINFO,
                0,
                info.as_mut_ptr().cast(),
                size_of::<ProcTaskInfo>() as i32,
            )
        };
        if got < size_of::<ProcTaskInfo>() as i32 {
            continue;
        }
        let rss = unsafe { info.assume_init_ref().pti_resident_size };
        if rss > best_rss {
            best_rss = rss;
            best_pid = pid;
        }
    }
    if best_pid <= 0 || best_rss == 0 {
        return None;
    }
    let mut path = [0u8; 4096];
    let npath = unsafe { proc_pidpath(best_pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let name = if npath > 0 {
        let s = std::str::from_utf8(&path[..npath as usize]).unwrap_or("process");
        std::path::Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "process".into())
    } else {
        "process".into()
    };
    let formatted = utils::format_bytes(best_rss);
    let display = format!("{name} (PID {best_pid}) — {formatted}");
    with_vars(
        display.clone(),
        &[
            ("name", name),
            ("pid", best_pid.to_string()),
            ("rss", formatted),
            ("rss_bytes", best_rss.to_string()),
            ("top", display),
            ("count", count.to_string()),
        ],
    )
}

fn swap_usage() -> Option<XswUsage> {
    let mut usage = XswUsage {
        xsu_total: 0,
        xsu_avail: 0,
        xsu_used: 0,
        xsu_pagesize: 0,
        xsu_encrypted: 0,
    };
    let mut len = size_of::<XswUsage>();
    let rc = unsafe {
        libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            (&raw mut usage).cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && usage.xsu_total > 0).then_some(usage)
}

#[allow(dead_code)]
fn darwin_swap() -> (u64, u64) {
    match swap_usage() {
        Some(u) => (u.xsu_total, u.xsu_total.saturating_sub(u.xsu_used)),
        None => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        chassis_from_model, json_bool, json_number, json_string, macos_codename, marketing_name,
        player_name_from_bundle_id,
    };

    #[test]
    fn media_control_json_fields() {
        let json = r#"{"bundleIdentifier":"com.spotify.client","playing":true,"title":"Blue \"in\" Green","artist":"Miles Davis","duration":327.5,"album":null}"#;
        assert_eq!(
            json_string(json, "title").as_deref(),
            Some("Blue \"in\" Green")
        );
        assert_eq!(json_string(json, "artist").as_deref(), Some("Miles Davis"));
        assert_eq!(json_string(json, "album"), None);
        assert_eq!(json_bool(json, "playing"), Some(true));
        assert_eq!(json_number(json, "duration"), Some(327.5));
        assert_eq!(
            player_name_from_bundle_id("com.spotify.client"),
            "spotify client"
        );
    }

    #[test]
    fn version_maps_to_codename() {
        assert_eq!(macos_codename("26.6.2"), Some("Tahoe"));
        assert_eq!(macos_codename("15.2"), Some("Sequoia"));
        assert_eq!(macos_codename("10.9"), None);
    }

    #[test]
    fn disk_image_media_names_are_detected() {
        assert!(super::is_disk_image_label("Apple Disk Image Media"));
        assert!(super::is_disk_image_label("Apple disk image Media"));
        assert!(super::is_disk_image_label("Disk Image"));
        assert!(!super::is_disk_image_label("Apple Inc. VirtIO Block Media"));
        assert!(!super::is_disk_image_label("APPLE SSD AP0512Z"));
    }

    #[test]
    fn chassis_and_marketing_from_hw_model() {
        assert_eq!(chassis_from_model("VirtualMac2,1"), "Virtual Machine");
        assert_eq!(chassis_from_model("MacBookPro18,3"), "Laptop");
        assert_eq!(chassis_from_model("Macmini9,1"), "Desktop");
        assert_eq!(chassis_from_model("iMac21,1"), "All in One");
        assert_eq!(marketing_name("VirtualMac2,1"), Some("Apple Virtual Mac"));
        assert_eq!(marketing_name("MacBookPro18,3"), Some("MacBook Pro"));
        assert_eq!(marketing_name("UnknownBoard1,1"), None);
    }

    fn test_ctx<'a>(
        values: &'a crate::utils::FastMap<String, String>,
        folders: &'a [String],
    ) -> crate::modules::CollectContext<'a> {
        crate::modules::CollectContext {
            is_network_enabled: false,
            is_media_enabled: false,
            media_timeout_ms: 250,
            values_override: values,
            weather_ip: "",
            weather_host: "",
            weather_location: "",
            weather_format: "",
            weather_imperial: false,
            publicip_host: "",
            publicip_fallback: "",
            quotes_file: None,
            top_workers: 0,
            network_deadline: std::time::Instant::now(),
            disk_folders: folders,
            disk_show_removable: false,
            disk_show_btrfs_subvolumes: false,
            disk_age_vars: false,
            gpu_hide_integrated: false,
            gpu_hide_discrete: false,
        }
    }

    #[test]
    fn live_collectors_cover_this_mac() {
        let values = crate::utils::FastMap::default();
        let folders: Vec<String> = Vec::new();
        let ctx = test_ctx(&values, &folders);
        let os = super::collect("os", &ctx).expect("os");
        assert!(os.0.contains("macOS"), "os display was {}", os.0);
        assert_eq!(os.1.get("id").map(String::as_str), Some("macos"));
        let init = super::collect("initsystem", &ctx).expect("initsystem");
        assert_eq!(init.0, "launchd");
        for id in [
            "kernel",
            "cpu",
            "memory",
            "uptime",
            "loadavg",
            "host",
            "bootmgr",
            "security",
            "disk",
            "processes",
        ] {
            assert!(
                super::collect(id, &ctx).is_some(),
                "{id} missing on this Mac"
            );
        }
        let disk = super::collect("disk", &ctx).expect("disk");
        assert!(disk.0.contains("/:"), "disk display was {}", disk.0);
        assert!(
            !disk.0.contains("/System/Volumes/"),
            "synthetic APFS volumes leaked into disk: {}",
            disk.0
        );
        assert!(super::collect("btrfs", &ctx).is_none());
        assert!(super::collect("zpool", &ctx).is_none());
        assert!(super::collect("lm", &ctx).is_none());
        let diskio = super::collect("diskio", &ctx).expect("diskio");
        let read_bytes: u64 = diskio.1["read_bytes"].parse().expect("read_bytes");
        assert!(read_bytes > 0, "diskio read_bytes was {read_bytes}");
        for id in ["btrfs", "zpool", "lm"] {
            assert!(
                !crate::modules::available_on_host(id),
                "{id} should be Linux-only"
            );
        }
        for module in crate::modules::ALL_MODULES {
            if module.is_layout {
                continue;
            }
            let _ = super::collect(module.id, &ctx);
        }
    }
}
