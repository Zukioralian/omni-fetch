use super::*;

pub(super) type Collected = Option<(String, FastMap<String, String>)>;

// ---------------------------------------------------------------------------
// FFI
// ---------------------------------------------------------------------------

pub(super) type MachPort = u32;
pub(super) type IoObject = u32;
pub(super) type IoIterator = u32;
pub(super) type KernReturn = i32;
pub(super) type CfTypeRef = *const libc::c_void;
pub(super) type CfStringRef = *const libc::c_void;
pub(super) type CfDictRef = *const libc::c_void;
pub(super) type CfMutDictRef = *mut libc::c_void;
pub(super) type CfAllocatorRef = *const libc::c_void;

pub(super) const KERN_SUCCESS: KernReturn = 0;
pub(super) const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
pub(super) const K_CF_NUMBER_SINT64: i32 = 4;
pub(super) const K_CF_NUMBER_DOUBLE: i32 = 13;
pub(super) const PROC_ALL_PIDS: u32 = 1;
pub(super) const PROC_PIDTASKINFO: i32 = 4;

#[repr(C)]
pub(super) struct ProcTaskInfo {
    pub(super) pti_virtual_size: u64,
    pub(super) pti_resident_size: u64,
    pub(super) pti_total_user: u64,
    pub(super) pti_total_system: u64,
    pub(super) pti_threads_user: u64,
    pub(super) pti_threads_system: u64,
    pub(super) pti_policy: i32,
    pub(super) pti_faults: i32,
    pub(super) pti_pageins: i32,
    pub(super) pti_cow_faults: i32,
    pub(super) pti_messages_sent: i32,
    pub(super) pti_messages_received: i32,
    pub(super) pti_syscalls_mach: i32,
    pub(super) pti_syscalls_unix: i32,
    pub(super) pti_csw: i32,
    pub(super) pti_threadnum: i32,
    pub(super) pti_numrunning: i32,
    pub(super) pti_priority: i32,
}

#[repr(C)]
pub(super) struct XswUsage {
    pub(super) xsu_total: u64,
    pub(super) xsu_avail: u64,
    pub(super) xsu_used: u64,
    pub(super) xsu_pagesize: u32,
    pub(super) xsu_encrypted: i32,
}

// libproc is in libSystem. Frameworks are dlopen'd on first use so the
// default table (sysctl/POSIX only) does not pay for IOKit/CF/CG.
unsafe extern "C" {
    pub(super) fn proc_listpids(
        kind: u32,
        typeinfo: u32,
        buffer: *mut libc::c_void,
        buffersize: i32,
    ) -> i32;
    pub(super) fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut libc::c_void,
        buffersize: i32,
    ) -> i32;
    pub(super) fn proc_pidpath(pid: i32, buffer: *mut libc::c_void, buffersize: u32) -> i32;
}

pub(super) struct CfApi {
    pub(super) allocator: CfAllocatorRef,
    pub(super) boolean_true: CfTypeRef,
    pub(super) prefs_any: CfStringRef,
    pub(super) release: unsafe extern "C" fn(CfTypeRef),
    pub(super) str_create:
        unsafe extern "C" fn(CfAllocatorRef, *const libc::c_char, u32) -> CfStringRef,
    pub(super) str_get: unsafe extern "C" fn(CfStringRef, *mut libc::c_char, isize, u32) -> u8,
    pub(super) get_type_id: unsafe extern "C" fn(CfTypeRef) -> usize,
    pub(super) str_type_id: unsafe extern "C" fn() -> usize,
    pub(super) data_type_id: unsafe extern "C" fn() -> usize,
    pub(super) data_bytes: unsafe extern "C" fn(CfTypeRef) -> *const u8,
    pub(super) data_len: unsafe extern "C" fn(CfTypeRef) -> isize,
    pub(super) num_type_id: unsafe extern "C" fn() -> usize,
    pub(super) num_value: unsafe extern "C" fn(CfTypeRef, i32, *mut libc::c_void) -> u8,
    pub(super) bool_type_id: unsafe extern "C" fn() -> usize,
    pub(super) bool_value: unsafe extern "C" fn(CfTypeRef) -> u8,
    pub(super) array_count: unsafe extern "C" fn(CfTypeRef) -> isize,
    pub(super) array_at: unsafe extern "C" fn(CfTypeRef, isize) -> CfTypeRef,
    pub(super) dict_get: unsafe extern "C" fn(CfDictRef, CfTypeRef) -> CfTypeRef,
    pub(super) dict_set: unsafe extern "C" fn(CfMutDictRef, CfTypeRef, CfTypeRef),
    pub(super) prefs_copy: unsafe extern "C" fn(CfStringRef, CfStringRef) -> CfTypeRef,
}
unsafe impl Send for CfApi {}
unsafe impl Sync for CfApi {}

pub(super) struct IokitApi {
    pub(super) matching: unsafe extern "C" fn(*const libc::c_char) -> CfMutDictRef,
    pub(super) get_matching:
        unsafe extern "C" fn(MachPort, CfDictRef, *mut IoIterator) -> KernReturn,
    pub(super) iter_next: unsafe extern "C" fn(IoIterator) -> IoObject,
    pub(super) obj_release: unsafe extern "C" fn(IoObject) -> KernReturn,
    pub(super) obj_class: unsafe extern "C" fn(IoObject, *mut libc::c_char) -> KernReturn,
    pub(super) entry_prop:
        unsafe extern "C" fn(IoObject, CfStringRef, CfAllocatorRef, u32) -> CfTypeRef,
    pub(super) ps_info: Option<unsafe extern "C" fn() -> CfTypeRef>,
    pub(super) ps_list: Option<unsafe extern "C" fn(CfTypeRef) -> CfTypeRef>,
    pub(super) ps_desc: Option<unsafe extern "C" fn(CfTypeRef, CfTypeRef) -> CfDictRef>,
    pub(super) ps_adapter: Option<unsafe extern "C" fn() -> CfDictRef>,
    // Optional: only cputemp/diskio/brightness need these, and a missing
    // symbol must not take down the collectors above.
    pub(super) get_matching_service: Option<unsafe extern "C" fn(MachPort, CfDictRef) -> IoObject>,
    pub(super) service_open:
        Option<unsafe extern "C" fn(IoObject, u32, u32, *mut u32) -> KernReturn>,
    pub(super) service_close: Option<unsafe extern "C" fn(u32) -> KernReturn>,
    pub(super) connect_call_struct: Option<
        unsafe extern "C" fn(
            u32,
            u32,
            *const libc::c_void,
            usize,
            *mut libc::c_void,
            *mut usize,
        ) -> KernReturn,
    >,
    pub(super) child_entry:
        Option<unsafe extern "C" fn(IoObject, *const libc::c_char, *mut IoObject) -> KernReturn>,
    pub(super) entry_name: Option<unsafe extern "C" fn(IoObject, *mut libc::c_char) -> KernReturn>,
    pub(super) search_prop: Option<
        unsafe extern "C" fn(
            IoObject,
            *const libc::c_char,
            CfStringRef,
            CfAllocatorRef,
            u32,
        ) -> CfTypeRef,
    >,
    pub(super) display_float_param:
        Option<unsafe extern "C" fn(IoObject, u32, CfStringRef, *mut f32) -> KernReturn>,
}

pub(super) struct CgApi {
    pub(super) active: unsafe extern "C" fn(u32, *mut u32, *mut u32) -> i32,
    pub(super) wide: unsafe extern "C" fn(u32) -> usize,
    pub(super) high: unsafe extern "C" fn(u32) -> usize,
    pub(super) copy_mode: unsafe extern "C" fn(u32) -> *mut libc::c_void,
    pub(super) mode_hz: unsafe extern "C" fn(*mut libc::c_void) -> f64,
    pub(super) mode_release: unsafe extern "C" fn(*mut libc::c_void),
    // Logical (points) and framebuffer (pixels) mode sizes. Optional
    // so a missing symbol degrades to the points-only display.
    pub(super) mode_width: Option<unsafe extern "C" fn(*mut libc::c_void) -> usize>,
    pub(super) mode_height: Option<unsafe extern "C" fn(*mut libc::c_void) -> usize>,
    pub(super) mode_pixel_width: Option<unsafe extern "C" fn(*mut libc::c_void) -> usize>,
    pub(super) mode_pixel_height: Option<unsafe extern "C" fn(*mut libc::c_void) -> usize>,
}

pub(super) unsafe fn dlopen_fw(path: &CStr) -> *mut libc::c_void {
    libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL)
}

pub(super) unsafe fn dlsym_ptr(h: *mut libc::c_void, name: &CStr) -> *mut libc::c_void {
    libc::dlsym(h, name.as_ptr())
}

pub(super) unsafe fn dlsym_fn<T: Copy>(h: *mut libc::c_void, name: &CStr) -> Option<T> {
    let p = dlsym_ptr(h, name);
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}

pub(super) unsafe fn dlsym_data<T: Copy>(h: *mut libc::c_void, name: &CStr) -> Option<T> {
    let p = dlsym_ptr(h, name);
    if p.is_null() {
        None
    } else {
        Some(ptr::read(p as *const T))
    }
}

pub(super) fn cf_api() -> Option<&'static CfApi> {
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

pub(super) static IOKIT_READY: AtomicBool = AtomicBool::new(false);

pub(super) fn iokit_api() -> Option<&'static IokitApi> {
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
            ps_adapter: dlsym_fn(h, c"IOPSCopyExternalPowerAdapterDetails"),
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

pub(super) fn cg_api() -> Option<&'static CgApi> {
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
            mode_width: dlsym_fn(h, c"CGDisplayModeGetWidth"),
            mode_height: dlsym_fn(h, c"CGDisplayModeGetHeight"),
            mode_pixel_width: dlsym_fn(h, c"CGDisplayModeGetPixelWidth"),
            mode_pixel_height: dlsym_fn(h, c"CGDisplayModeGetPixelHeight"),
        })
    })
    .as_ref()
}

#[inline]
pub(super) fn kcf_allocator() -> CfAllocatorRef {
    cf_api().map(|a| a.allocator).unwrap_or(ptr::null())
}

pub(super) unsafe fn CFRelease(cf: CfTypeRef) {
    if let Some(api) = cf_api() {
        (api.release)(cf);
    }
}
pub(super) unsafe fn CFStringCreateWithCString(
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
pub(super) unsafe fn CFGetTypeID(cf: CfTypeRef) -> usize {
    cf_api().map(|a| (a.get_type_id)(cf)).unwrap_or(0)
}
pub(super) unsafe fn CFStringGetTypeID() -> usize {
    cf_api().map(|a| (a.str_type_id)()).unwrap_or(0)
}
pub(super) unsafe fn CFDataGetTypeID() -> usize {
    cf_api().map(|a| (a.data_type_id)()).unwrap_or(0)
}
pub(super) unsafe fn CFDataGetBytePtr(the_data: CfTypeRef) -> *const u8 {
    cf_api()
        .map(|a| (a.data_bytes)(the_data))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn CFDataGetLength(the_data: CfTypeRef) -> isize {
    cf_api().map(|a| (a.data_len)(the_data)).unwrap_or(0)
}
pub(super) unsafe fn CFNumberGetTypeID() -> usize {
    cf_api().map(|a| (a.num_type_id)()).unwrap_or(0)
}
pub(super) unsafe fn CFNumberGetValue(
    number: CfTypeRef,
    the_type: i32,
    value_ptr: *mut libc::c_void,
) -> u8 {
    cf_api()
        .map(|a| (a.num_value)(number, the_type, value_ptr))
        .unwrap_or(0)
}
pub(super) unsafe fn CFBooleanGetTypeID() -> usize {
    cf_api().map(|a| (a.bool_type_id)()).unwrap_or(0)
}
pub(super) unsafe fn CFBooleanGetValue(boolean: CfTypeRef) -> u8 {
    cf_api().map(|a| (a.bool_value)(boolean)).unwrap_or(0)
}
pub(super) unsafe fn CFArrayGetCount(the_array: CfTypeRef) -> isize {
    cf_api().map(|a| (a.array_count)(the_array)).unwrap_or(0)
}
pub(super) unsafe fn CFArrayGetValueAtIndex(the_array: CfTypeRef, idx: isize) -> CfTypeRef {
    cf_api()
        .map(|a| (a.array_at)(the_array, idx))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn CFDictionaryGetValue(the_dict: CfDictRef, key: CfTypeRef) -> CfTypeRef {
    cf_api()
        .map(|a| (a.dict_get)(the_dict, key))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn CFPreferencesCopyAppValue(
    key: CfStringRef,
    application_id: CfStringRef,
) -> CfTypeRef {
    cf_api()
        .map(|a| (a.prefs_copy)(key, application_id))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn IOServiceMatching(name: *const libc::c_char) -> CfMutDictRef {
    iokit_api()
        .map(|a| (a.matching)(name))
        .unwrap_or(ptr::null_mut())
}
pub(super) unsafe fn IOServiceGetMatchingServices(
    main_port: MachPort,
    matching: CfDictRef,
    existing: *mut IoIterator,
) -> KernReturn {
    iokit_api()
        .map(|a| (a.get_matching)(main_port, matching, existing))
        .unwrap_or(-1)
}
pub(super) unsafe fn IOIteratorNext(iterator: IoIterator) -> IoObject {
    iokit_api().map(|a| (a.iter_next)(iterator)).unwrap_or(0)
}
pub(super) unsafe fn IOObjectRelease(object: IoObject) -> KernReturn {
    iokit_api().map(|a| (a.obj_release)(object)).unwrap_or(-1)
}
pub(super) unsafe fn IOObjectGetClass(
    object: IoObject,
    class_name: *mut libc::c_char,
) -> KernReturn {
    iokit_api()
        .map(|a| (a.obj_class)(object, class_name))
        .unwrap_or(-1)
}
pub(super) unsafe fn IORegistryEntryGetName(
    entry: IoObject,
    name: *mut libc::c_char,
) -> KernReturn {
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
pub(super) fn is_disk_image_label(label: &str) -> bool {
    label.to_ascii_lowercase().contains("disk image")
}
pub(super) unsafe fn IORegistryEntryCreateCFProperty(
    entry: IoObject,
    key: CfStringRef,
    allocator: CfAllocatorRef,
    options: u32,
) -> CfTypeRef {
    iokit_api()
        .map(|a| (a.entry_prop)(entry, key, allocator, options))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn IOPSCopyPowerSourcesInfo() -> CfTypeRef {
    iokit_api()
        .and_then(|a| a.ps_info)
        .map(|f| f())
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn IOPSCopyPowerSourcesList(blob: CfTypeRef) -> CfTypeRef {
    iokit_api()
        .and_then(|a| a.ps_list)
        .map(|f| f(blob))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn IOPSGetPowerSourceDescription(blob: CfTypeRef, ps: CfTypeRef) -> CfDictRef {
    iokit_api()
        .and_then(|a| a.ps_desc)
        .map(|f| f(blob, ps))
        .unwrap_or(ptr::null())
}
pub(super) unsafe fn IOPSCopyExternalPowerAdapterDetails() -> CfDictRef {
    iokit_api()
        .and_then(|a| a.ps_adapter)
        .map(|f| f())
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

/// Active CSR (SIP) configuration from the kernel, via the libSystem
/// `csr_get_active_config` wrapper around the csrctl syscall. There
/// is no `kern.sip` sysctl, and `kern.secure_kernel` says nothing
/// about SIP, so neither can stand in for this. `None` when the
/// symbol or the call fails: the caller must not guess a state.
pub(super) fn csr_active_config() -> Option<u32> {
    static FN: OnceLock<Option<unsafe extern "C" fn(*mut u32) -> i32>> = OnceLock::new();
    let f = FN.get_or_init(|| unsafe {
        let h = dlopen_fw(c"/usr/lib/libSystem.B.dylib");
        if h.is_null() {
            None
        } else {
            dlsym_fn(h, c"csr_get_active_config")
        }
    });
    let mut config = 0u32;
    match f {
        Some(f) if unsafe { f(&mut config) } == 0 => Some(config),
        _ => None,
    }
}

/// SIP state for a CSR config bitmask (`sys/csr.h`). Zero means every
/// protection is on. `csrutil disable` sets CSR_DISABLE_FLAGS
/// (untrusted kexts, unrestricted FS, task_for_pid, kernel debugger,
/// Apple internal, unrestricted dtrace, unrestricted NVRAM); the
/// internal and kernel-debugger bits are not required to call SIP
/// disabled, since a config without them still lifts every
/// user-facing protection. Anything in
/// between is a partial/custom configuration, which `csrutil status`
/// reports as unknown rather than enabled.
pub(super) fn sip_label(config: u32) -> &'static str {
    const CSR_DISABLE_FLAGS: u32 = 0x01 | 0x02 | 0x04 | 0x20 | 0x40;
    if config == 0 {
        "SIP"
    } else if config & CSR_DISABLE_FLAGS == CSR_DISABLE_FLAGS {
        "SIP disabled"
    } else {
        "SIP partially disabled"
    }
}

pub(super) fn hw_model() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    // macOS hw.model is the product identifier (Mac14,2); on
    // iOS/tvOS hw.model is the board id (D83AP) and the product
    // identifier (iPhone16,2, AppleTV14,1) lives in hw.machine,
    // the split fastfetch's Apple host detection uses (MIT).
    #[cfg(target_os = "macos")]
    let key = c"hw.model";
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let key = c"hw.machine";
    CACHE.get_or_init(|| sysctl_str(key)).as_deref()
}

pub(super) fn cpu_brand() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| sysctl_str(c"machdep.cpu.brand_string"))
        .as_deref()
}

pub(super) fn is_apple_silicon() -> bool {
    cfg!(target_arch = "aarch64") || sysctl_i32(c"hw.optional.arm64").is_some_and(|v| v != 0)
}

// ---------------------------------------------------------------------------
// IOKit / CoreFoundation
// ---------------------------------------------------------------------------

pub(super) struct CfRet(pub(super) CfTypeRef);
impl Drop for CfRet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

pub(super) fn cfstr(s: &CStr) -> Option<CfStringRef> {
    let p = unsafe {
        CFStringCreateWithCString(kcf_allocator(), s.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    };
    (!p.is_null()).then_some(p)
}

pub(super) fn cf_to_string(cf: CfTypeRef) -> Option<String> {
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

pub(super) fn dict_string(dict: CfDictRef, key: &CStr) -> Option<String> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k) };
    unsafe { CFRelease(k) };
    cf_to_string(v)
}

pub(super) fn dict_bool(dict: CfDictRef, key: &CStr) -> Option<bool> {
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

pub(super) fn dict_i64(dict: CfDictRef, key: &CStr) -> Option<i64> {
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

pub(super) fn dict_f64(dict: CfDictRef, key: &CStr) -> Option<f64> {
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

pub(super) fn iokit_props(class: &CStr, keys: &[&CStr]) -> Vec<FastMap<String, String>> {
    iokit_scan(class, keys, false, false)
}

pub(super) fn iokit_scan(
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
        // Registry name: some facts live only there (a disk image's
        // media is "Apple Disk Image Media" while its Product
        // property is often absent).
        let mut name_buf = [0u8; 128];
        if unsafe { IORegistryEntryGetName(obj, name_buf.as_mut_ptr().cast()) } == KERN_SUCCESS
            && let Some(n) = name_buf.iter().position(|&b| b == 0)
            && let Ok(name) = std::str::from_utf8(&name_buf[..n])
            && !name.is_empty()
        {
            row.insert("Registry Name".into(), name.to_string());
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
        // A row carrying only Class/Registry Name does not satisfy a
        // first_only scan: the first matching object often lacks the
        // requested property while a later one has it, and stopping
        // there made iokit_first report "absent" for present values.
        let has_key = keys
            .iter()
            .any(|k| k.to_str().is_ok_and(|name| row.contains_key(name)));
        if has_key || (!first_only && !row.is_empty()) {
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

pub(super) fn iokit_first(class: &CStr, key: &CStr) -> Option<String> {
    iokit_scan(class, &[key], false, true)
        .into_iter()
        .find_map(|mut row| row.remove(key.to_str().ok()?))
}

pub(super) fn iokit_names(class: &CStr) -> Vec<String> {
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

/// Product family for a hw.model identifier. Apple silicon Macs
/// share the generic Mac<generation>,<variant> scheme across
/// laptops, desktops and all-in-ones, so the family is only known
/// for exact identifiers; a prefix guess would call most MacBooks
/// desktops. Unknown identifiers return `None` and callers fall
/// back to the raw identifier / other evidence instead of inventing
/// a family.
pub fn marketing_name(model: &str) -> Option<&'static str> {
    Some(match model {
        "VirtualMac2,1" | "VirtualMac2,2" => "Apple Virtual Mac",
        // MacBook Air (M2/M3/M4/M5)
        "Mac14,2" | "Mac14,15" | "Mac15,12" | "Mac15,13" | "Mac16,12" | "Mac16,13" | "Mac17,3"
        | "Mac17,4" => "MacBook Air",
        // MacBook Neo
        "Mac17,5" => "MacBook Neo",
        // MacBook Pro (M2/M3/M4/M5 generations)
        "Mac14,5" | "Mac14,6" | "Mac14,7" | "Mac14,9" | "Mac14,10" | "Mac15,3" | "Mac15,6"
        | "Mac15,7" | "Mac15,8" | "Mac15,9" | "Mac15,10" | "Mac15,11" | "Mac16,1" | "Mac16,5"
        | "Mac16,6" | "Mac16,7" | "Mac16,8" | "Mac17,1" | "Mac17,2" | "Mac17,6" | "Mac17,7"
        | "Mac17,8" | "Mac17,9" => "MacBook Pro",
        // Mac mini (M2/M4), Mac Studio (M1/M2/M3/M4), Mac Pro (M2)
        "Mac14,3" | "Mac14,12" | "Mac16,10" | "Mac16,11" => "Mac mini",
        "Mac13,1" | "Mac13,2" | "Mac14,13" | "Mac14,14" | "Mac15,14" | "Mac16,9" => "Mac Studio",
        "Mac14,8" => "Mac Pro",
        // iMac (M3/M4)
        "Mac15,4" | "Mac15,5" | "Mac16,2" | "Mac16,3" => "iMac",
        m if m.starts_with("MacBookPro") => "MacBook Pro",
        m if m.starts_with("MacBookAir") => "MacBook Air",
        m if m.starts_with("MacBook") => "MacBook",
        m if m.starts_with("Macmini") => "Mac mini",
        m if m.starts_with("MacPro") => "Mac Pro",
        m if m.starts_with("iMac") => "iMac",
        m if m.starts_with("iPhone") => "iPhone",
        m if m.starts_with("iPad") => "iPad",
        m if m.starts_with("iPod") => "iPod touch",
        m if m.starts_with("AppleTV") => "Apple TV",
        _ => return None,
    })
}

pub fn chassis_from_model(model: &str) -> Option<&'static str> {
    if model.starts_with("VirtualMac") {
        return Some("Virtual Machine");
    }
    match marketing_name(model)? {
        "MacBook Air" | "MacBook Neo" | "MacBook Pro" | "MacBook" => Some("Laptop"),
        "iMac" => Some("All in One"),
        "Mac mini" | "Mac Studio" | "Mac Pro" => Some("Desktop"),
        "iPhone" | "iPod touch" => Some("Handset"),
        "iPad" => Some("Tablet"),
        "Apple TV" => Some("TV"),
        _ => None,
    }
}

pub(super) fn count_dir_children(path: &CStr) -> usize {
    let mut n = 0usize;
    utils::scan_dir_typed(path, |name, dirfd, d_type| {
        if name != b"." && name != b".." && utils::entry_is_dir(dirfd, name, d_type) {
            n += 1;
        }
    });
    n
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
