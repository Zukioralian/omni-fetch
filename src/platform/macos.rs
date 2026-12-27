//! macOS collectors: sysctl, IOKit, CoreFoundation, POSIX. No extra crates.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use crate::modules::CollectContext;
use crate::utils;
use std::collections::HashMap;
use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

type Collected = Option<(String, HashMap<String, String>)>;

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

fn iokit_props(class: &CStr, keys: &[&CStr]) -> Vec<HashMap<String, String>> {
    iokit_scan(class, keys, false, false)
}

fn iokit_scan(
    class: &CStr,
    keys: &[&CStr],
    whole_only: bool,
    first_only: bool,
) -> Vec<HashMap<String, String>> {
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
        let mut row = HashMap::new();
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
    Some((s, HashMap::new()))
}

fn with_vars(display: String, pairs: &[(&str, String)]) -> Collected {
    if !needs_vars() {
        return display_only(display);
    }
    let mut vars = HashMap::with_capacity(pairs.len() + 2);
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
    let mut vars = HashMap::with_capacity(12);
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

fn cputemp() -> Collected {
    None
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
    None
}

fn brightness() -> Collected {
    None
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
    let mut vars = HashMap::new();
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
            let mut vars = HashMap::new();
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
    use super::{chassis_from_model, macos_codename, marketing_name};

    #[test]
    fn version_maps_to_codename() {
        assert_eq!(macos_codename("26.6.2"), Some("Tahoe"));
        assert_eq!(macos_codename("15.2"), Some("Sequoia"));
        assert_eq!(macos_codename("10.9"), None);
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
