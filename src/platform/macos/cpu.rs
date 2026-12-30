use super::*;

// ---------------------------------------------------------------------------
// Hardware
// ---------------------------------------------------------------------------

pub(super) fn cpu() -> Collected {
    // machdep.cpu.brand_string exists on macOS only; on iOS/tvOS
    // hw.machine is the device identifier, not a chip name, so the
    // honest label is the family, not an invented A-series model.
    let model = cpu_brand()
        .map(|s| s.to_string())
        .or_else(|| {
            if cfg!(target_os = "macos") {
                sysctl_str(c"hw.machine")
            } else {
                None
            }
        })
        .unwrap_or_else(|| "Apple Silicon".into());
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

pub(super) fn cpucache() -> Collected {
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
pub(super) struct SmcKeyInfo {
    pub(super) data_size: u32,
    pub(super) data_type: u32,
    pub(super) data_attributes: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SmcKeyData {
    pub(super) key: u32,
    pub(super) vers: [u8; 6],
    pub(super) p_limit: [u8; 16],
    pub(super) key_info: SmcKeyInfo,
    pub(super) result: u8,
    pub(super) status: u8,
    pub(super) data8: u8,
    pub(super) data32: u32,
    pub(super) bytes: [u8; 32],
}

impl SmcKeyData {
    pub(super) fn zeroed() -> Self {
        // SAFETY: plain-old-data struct, all-zero is a valid value.
        unsafe { std::mem::zeroed() }
    }
}

// Layout must match the kernel's SMCKeyData_t (80 bytes); the fields
// used here sit at offsets 0 (key), 28 (key_info), 42 (data8) and
// 48 (bytes) in both definitions.
const _: () = assert!(size_of::<SmcKeyData>() == 80);

pub(super) const SMC_CMD_READ_BYTES: u8 = 5;
pub(super) const SMC_CMD_READ_KEY_INFO: u8 = 9;
pub(super) const SMC_KERNEL_INDEX: u32 = 2;

pub(super) fn mach_task_self() -> Option<u32> {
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
pub(super) fn smc_open() -> Option<u32> {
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

pub(super) fn smc_call(conn: u32, input: &SmcKeyData) -> Option<SmcKeyData> {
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

pub(super) fn smc_read_value(conn: u32, key: &[u8; 4]) -> Option<f64> {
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

pub(super) fn smc_average(conn: u32, keys: &[&[u8; 4]]) -> Option<f64> {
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
pub(super) const SMC_CPU_X64: &[&[u8; 4]] = &[b"TC0D", b"TC0E", b"TC0F", b"TC0P"];
pub(super) const SMC_CPU_M1: &[&[u8; 4]] = &[
    b"Tp09", b"Tp0T", b"Tp01", b"Tp05", b"Tp0D", b"Tp0H", b"Tp0L", b"Tp0P", b"Tp0X", b"Tp0b",
];
pub(super) const SMC_CPU_M2: &[&[u8; 4]] = &[
    b"Tp1h", b"Tp1t", b"Tp1p", b"Tp1l", b"Tp01", b"Tp05", b"Tp09", b"Tp0D", b"Tp0X", b"Tp0b",
    b"Tp0f", b"Tp0j",
];
pub(super) const SMC_CPU_M3: &[&[u8; 4]] = &[
    b"Te05", b"Te0L", b"Te0P", b"Te0S", b"Tf04", b"Tf09", b"Tf0A", b"Tf0B", b"Tf0D", b"Tf0E",
    b"Tf44", b"Tf49", b"Tf4A", b"Tf4B", b"Tf4D", b"Tf4E",
];
pub(super) const SMC_CPU_M4: &[&[u8; 4]] = &[
    b"Te05", b"Te0S", b"Te09", b"Te0H", b"Tp01", b"Tp05", b"Tp09", b"Tp0D", b"Tp0V", b"Tp0Y",
    b"Tp0b", b"Tp0e",
];
pub(super) const SMC_CPU_M5: &[&[u8; 4]] = &[
    b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0G", b"Tp0K", b"Tp0O", b"Tp0R", b"Tp0U", b"Tp0X",
    b"Tp0a", b"Tp0d", b"Tp0g", b"Tp0j", b"Tp0m", b"Tp0p", b"Tp0u", b"Tp0y",
];
pub(super) const SMC_CPU_M6: &[&[u8; 4]] = &[
    b"Tp07", b"Tp09", b"Tp0j", b"Tp0g", b"Tp0I", b"Tp0E", b"Tp0L", b"Tp0G", b"Tp0d", b"Tp05",
    b"Tp0m", b"Tp0b", b"Te07", b"Te08", b"Te09",
];
pub(super) const SMC_CPU_M_SERIES: &[&[&[u8; 4]]] = &[
    SMC_CPU_M1, SMC_CPU_M2, SMC_CPU_M3, SMC_CPU_M4, SMC_CPU_M5, SMC_CPU_M6,
];

pub(super) fn cpu_temp_celsius() -> Option<f64> {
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

pub(super) fn cputemp() -> Collected {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GpuKind {
    Integrated,
    Discrete,
    Unknown,
}

/// Classify a Mac GPU by its IOKit product name: Intel/Apple parts
/// are integrated, AMD/NVIDIA parts in Intel Macs are discrete
/// (including eGPUs). Anything else stays unknown and is only
/// hidden when both kinds are hidden.
pub(super) fn gpu_kind(name: &str) -> GpuKind {
    let name = name.to_ascii_lowercase();
    if name.contains("intel") || name.contains("apple") {
        GpuKind::Integrated
    } else if name.contains("amd")
        || name.contains("radeon")
        || name.contains("nvidia")
        || name.contains("geforce")
        || name.contains("ati ")
    {
        GpuKind::Discrete
    } else {
        GpuKind::Unknown
    }
}

pub(super) fn gpu_hidden(kind: GpuKind, hide_igpu: bool, hide_dgpu: bool) -> bool {
    match kind {
        GpuKind::Integrated => hide_igpu,
        GpuKind::Discrete => hide_dgpu,
        GpuKind::Unknown => hide_igpu && hide_dgpu,
    }
}

pub(super) fn gpu(hide_igpu: bool, hide_dgpu: bool) -> Collected {
    if hide_igpu && hide_dgpu {
        return None;
    }
    // Apple Silicon: the GPU is integrated in the SoC and named by
    // its brand. Skip IOKit on the default path so dyld never maps
    // the framework.
    let mut names = if is_apple_silicon() {
        if hide_igpu {
            return None;
        }
        cpu_brand()
            .filter(|brand| brand.starts_with("Apple"))
            .map(|brand| vec![format!("{brand} GPU")])
            // iOS/tvOS: no brand string; the AGXAccelerator registry
            // entry is the GPU source fastfetch reads there (MIT).
            .unwrap_or_else(|| iokit_names(c"AGXAccelerator"))
    } else {
        let mut names = iokit_names(c"IOAccelerator");
        if names.is_empty() {
            names = iokit_names(c"AGXAccelerator");
        }
        names
    };
    // No "<CPU brand> GPU" fallback on Intel: that invented a GPU
    // named after the processor when IOKit had nothing to say.
    names.retain(|name| !gpu_hidden(gpu_kind(name), hide_igpu, hide_dgpu));
    names.dedup();
    if names.is_empty() {
        return None;
    }
    let display = names.join(", ");
    let kind = match names.first().map(|n| gpu_kind(n)) {
        Some(GpuKind::Integrated) => "Integrated",
        Some(GpuKind::Discrete) => "Discrete",
        _ => "",
    };
    with_vars(display.clone(), &[("name", display), ("type", kind.into())])
}

pub(super) fn gpudriver() -> Collected {
    display_only(
        match (cfg!(target_os = "macos"), is_apple_silicon()) {
            (true, true) => "macOS GPU Driver (Metal)",
            (true, false) => "macOS GPU Driver",
            (false, _) => "Apple GPU Driver (Metal)",
        }
        .into(),
    )
}

pub(super) fn vulkan() -> Collected {
    if utils::exists_bytes(b"/usr/local/lib/libMoltenVK.dylib")
        || utils::exists_bytes(b"/opt/homebrew/lib/libMoltenVK.dylib")
    {
        display_only("MoltenVK".into())
    } else {
        None
    }
}

pub(super) fn opengl() -> Collected {
    if utils::is_dir_bytes(b"/System/Library/Frameworks/OpenGL.framework") {
        display_only("Apple OpenGL".into())
    } else {
        None
    }
}

pub(super) fn opencl() -> Collected {
    if utils::is_dir_bytes(b"/System/Library/Frameworks/OpenCL.framework") {
        display_only("Apple OpenCL".into())
    } else {
        None
    }
}
