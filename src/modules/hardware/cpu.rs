use crate::utils::{FastMap, FastMapExt as _};

/// Reads CPU brand string directly via x86 CPUID instruction in pure inline assembly (~50 ns, 0 syscalls).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn get_cpu_model_cpuid() -> Option<String> {
    let (eax, ..) = crate::utils::cpuid(0x80000000, 0);
    if eax < 0x80000004 {
        return None;
    }

    let mut brand = [0u8; 48];
    for (i, chunk) in brand.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        let (a, b, c, d) = crate::utils::cpuid(0x80000002 + i as u32, 0);
        for (bytes, register) in chunk.as_chunks_mut::<4>().0.iter_mut().zip([a, b, c, d]) {
            bytes.copy_from_slice(&register.to_le_bytes());
        }
    }

    let s = std::str::from_utf8(&brand).ok()?.trim_matches('\0');
    let s = crate::utils::sanitize_external_text(s);
    (!s.is_empty()).then_some(s)
}

#[cfg(not(target_arch = "x86_64"))]
fn get_cpu_model_cpuid() -> Option<String> {
    None
}


/// Human name for an ARM `CPU implementer`/`CPU part` pair from
/// /proc/cpuinfo. Most arm64 kernels print no `model name` at all,
/// so without this the module was simply unavailable on ARM64.
/// Unknown parts fall back to the implementer name plus the part
/// code, which is still more useful than nothing.
fn arm_part_name(implementer: u64, part: u64) -> Option<String> {
    let known = match (implementer, part) {
        (0x41, 0xd03) => "ARM Cortex-A53",
        (0x41, 0xd04) => "ARM Cortex-A35",
        (0x41, 0xd05) => "ARM Cortex-A55",
        (0x41, 0xd07) => "ARM Cortex-A57",
        (0x41, 0xd08) => "ARM Cortex-A72",
        (0x41, 0xd09) => "ARM Cortex-A73",
        (0x41, 0xd0a) => "ARM Cortex-A75",
        (0x41, 0xd0b) => "ARM Cortex-A76",
        (0x41, 0xd0c) => "ARM Neoverse-N1",
        (0x41, 0xd0d) => "ARM Cortex-A77",
        (0x41, 0xd40) => "ARM Neoverse-V1",
        (0x41, 0xd41) => "ARM Cortex-A78",
        (0x41, 0xd44) => "ARM Cortex-X1",
        (0x41, 0xd46) => "ARM Cortex-A510",
        (0x41, 0xd47) => "ARM Cortex-A710",
        (0x41, 0xd48) => "ARM Cortex-X2",
        (0x41, 0xd49) => "ARM Neoverse-N2",
        (0x41, 0xd4d) => "ARM Cortex-A715",
        (0x41, 0xd4e) => "ARM Cortex-X3",
        (0x51, 0x800..=0x805) => "Qualcomm Kryo",
        (0x51, 0xc00) => "Qualcomm Falkor",
        (0x51, 0xc01) => "Qualcomm Saphira",
        _ => {
            let vendor = match implementer {
                0x41 => "ARM",
                0x42 => "Broadcom",
                0x43 => "Cavium",
                0x4e => "NVIDIA",
                0x50 => "APM",
                0x51 => "Qualcomm",
                0x53 => "Samsung",
                0x56 => "Marvell",
                0x61 => "Apple",
                0x66 => "Faraday",
                0x69 => "Intel",
                0xc0 => "Ampere",
                _ => return None,
            };
            return Some(format!("{vendor} (part 0x{part:03x})"));
        }
    };
    Some(known.to_string())
}

fn parse_hex_field(line: &[u8]) -> Option<u64> {
    let pos = line.iter().position(|&b| b == b':')?;
    let value = std::str::from_utf8(&line[pos + 1..]).ok()?.trim();
    u64::from_str_radix(value.strip_prefix("0x").unwrap_or(value), 16).ok()
}

struct CpuInfo {
    model: Option<String>,
    mhz: Option<f64>,
    physical_cores: usize,
}

fn parse_cpuinfo(content: &str) -> CpuInfo {
    parse_cpuinfo_bytes(content.as_bytes())
}

/// One pass over raw bytes, dispatching on the first byte instead of
/// splitting every line on ':' (the flags line alone is ~1 KiB per CPU).
fn parse_cpuinfo_bytes(content: &[u8]) -> CpuInfo {
    let mut model = None;
    let mut hardware = None;
    let mut mhz = None;
    let mut seen: Vec<(u32, u32)> = Vec::new();
    let mut physical_id = 0;
    let mut implementer: Option<u64> = None;
    let mut arm_parts: Vec<(u64, u64)> = Vec::new();

    for line in content.split(|&b| b == b'\n') {
        let Some(&first) = line.first() else { continue };
        match first {
            b'm' if model.is_none() && line.starts_with(b"model name") => {
                if let Some(pos) = line.iter().position(|&b| b == b':')
                    && let Ok(value) = std::str::from_utf8(&line[pos + 1..])
                {
                    let value = crate::utils::sanitize_external_text(value);
                    if !value.is_empty() {
                        model = Some(value);
                    }
                }
            }
            b'H' if hardware.is_none() && line.starts_with(b"Hardware") => {
                if let Some(pos) = line.iter().position(|&b| b == b':')
                    && let Ok(value) = std::str::from_utf8(&line[pos + 1..])
                {
                    let value = crate::utils::sanitize_external_text(value);
                    if !value.is_empty() {
                        hardware = Some(value);
                    }
                }
            }
            b'C' if line.starts_with(b"CPU implementer") => {
                implementer = parse_hex_field(line);
            }
            b'C' if line.starts_with(b"CPU part") => {
                if let (Some(imp), Some(part)) = (implementer, parse_hex_field(line))
                    && !arm_parts.contains(&(imp, part))
                {
                    arm_parts.push((imp, part));
                }
            }
            b'c' if line.starts_with(b"cpu MHz") => {
                if mhz.is_none()
                    && let Some(pos) = line.iter().position(|&b| b == b':')
                    && let Ok(value) = std::str::from_utf8(&line[pos + 1..])
                {
                    mhz = value
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite() && (50.0..=12000.0).contains(v));
                }
            }
            b'c' if line.starts_with(b"core id") => {
                if let Some(pos) = line.iter().position(|&b| b == b':')
                    && let Some(core_id) = crate::utils::parse_u64_bytes(&line[pos + 1..])
                {
                    let pair = (physical_id, core_id as u32);
                    if !seen.contains(&pair) {
                        seen.push(pair);
                    }
                }
            }
            b'p' if line.starts_with(b"physical id") => {
                if let Some(pos) = line.iter().position(|&b| b == b':') {
                    physical_id = crate::utils::parse_u64_bytes(&line[pos + 1..])
                        .map(|v| v as u32)
                        .unwrap_or(0);
                }
            }
            _ => {}
        }
    }

    // ARM64 fallback chain: distinct core types (big.LITTLE shows
    // both clusters), then the SoC `Hardware` string.
    let model = model.or_else(|| {
        let names: Vec<String> = arm_parts
            .iter()
            .filter_map(|&(imp, part)| arm_part_name(imp, part))
            .collect();
        if names.is_empty() {
            hardware
        } else {
            Some(names.join(" + "))
        }
    });

    CpuInfo {
        model,
        mhz,
        physical_cores: seen.len(),
    }
}

/// Read /proc/cpuinfo into a stack buffer when it fits (the common case);
/// heap fallback for many-core machines.
fn read_cpuinfo() -> Option<CpuInfo> {
    let mut buf = std::mem::MaybeUninit::<[u8; 16384]>::uninit();
    match crate::utils::read_small_file_uninit(c"/proc/cpuinfo", &mut buf) {
        Some(bytes) if bytes.len() < 16384 => Some(parse_cpuinfo_bytes(bytes)),
        _ => crate::utils::read_to_string("/proc/cpuinfo").map(|c| parse_cpuinfo(&c)),
    }
}

/// Read a cpufreq kHz value from a stack-built path: integer parse
/// first (bit-identical f64 result), float strings still accepted.
fn read_khz(path: &[u8]) -> Option<f64> {
    let mut buf = [0u8; 64];
    let n = crate::utils::read_file_bytes(path, &mut buf)?;
    let bytes = &buf[..n];
    let end = crate::utils::find_byte(bytes, b'\n').unwrap_or(bytes.len());
    let line = &bytes[..end];
    let start = line
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(line.len());
    let stop = line
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    let trimmed = &line[start..stop];
    crate::utils::parse_u64_exact(trimmed)
        .map(|v| v as f64)
        .or_else(|| std::str::from_utf8(trimmed).ok()?.parse::<f64>().ok())
        .filter(|khz| khz.is_finite() && (50_000.0..=12_000_000.0).contains(khz))
}

/// Pure topology decision, split out for tests. `smt_threads` and
/// `core_logical` are CPUID leaf 0xB level EBX values (logical
/// processors per core / per package), `online` is the system-wide
/// online CPU count. Returns physical cores only when the package
/// domain provably covers every online CPU (single socket, nothing
/// offline) and the part is not hybrid: on hybrid Intel the SMT level
/// describes only the P-cores, so core_logical / smt_threads would
/// undercount physical cores, and on multi-socket systems leaf 0xB
/// describes one package while cpuinfo counts all of them. Any doubt
/// returns None and the caller falls back to /proc/cpuinfo.
fn topology_physical_cores(
    smt_threads: u64,
    core_logical: u64,
    online: u64,
    hybrid: bool,
) -> Option<usize> {
    if hybrid || smt_threads == 0 || core_logical == 0 {
        return None;
    }
    if online != core_logical || !core_logical.is_multiple_of(smt_threads) {
        return None;
    }
    let physical = core_logical / smt_threads;
    if physical == 0 || physical > core_logical {
        return None;
    }
    usize::try_from(physical).ok()
}

/// Physical core count from CPUID extended topology (leaf 0xB), with
/// conservative gates; see `topology_physical_cores`.
#[cfg(target_arch = "x86_64")]
fn cpuid_physical_cores() -> Option<usize> {
    let (max_leaf, ..) = crate::utils::cpuid(0, 0);
    if max_leaf < 0xB {
        return None;
    }
    // Hybrid detection: leaf 7 subleaf 0, EDX bit 15.
    let hybrid = max_leaf >= 7 && crate::utils::cpuid(7, 0).3 & (1 << 15) != 0;
    let (_, smt_ebx, smt_ecx, _) = crate::utils::cpuid(0xB, 0);
    let (_, core_ebx, core_ecx, _) = crate::utils::cpuid(0xB, 1);
    // Level types: 1 = SMT, 2 = Core. Anything else is not the layout
    // this math assumes.
    if (smt_ecx >> 8) & 0xFF != 1 || (core_ecx >> 8) & 0xFF != 2 {
        return None;
    }
    let online = u64::try_from(unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }).ok()?;
    topology_physical_cores(
        u64::from(smt_ebx & 0xFFFF),
        u64::from(core_ebx & 0xFFFF),
        online,
        hybrid,
    )
}

#[cfg(not(target_arch = "x86_64"))]
fn cpuid_physical_cores() -> Option<usize> {
    None
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut cpuinfo_cache: Option<CpuInfo> = None;
    let model = get_cpu_model_cpuid().or_else(|| {
        let info = read_cpuinfo()?;
        let model = info.model.clone();
        cpuinfo_cache = Some(info);
        model
    })?;

    // Thread count is the online CPU count, not this process's
    // affinity mask: `taskset -c 0 omni-fetch` used to report a
    // 1-thread machine. Affinity is only the fallback when sysconf
    // cannot answer.
    let online = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    let cores = if online > 0 {
        online as usize
    } else {
        crate::utils::affinity_cores().max(1)
    };
    let mut cores_buf = [0u8; 24];
    let cores_s = crate::utils::u64_to_ascii(cores as u64, &mut cores_buf);
    let mut display = String::with_capacity(model.len() + 2 + cores_s.len() + 9);
    display.push_str(&model);
    display.push_str(" (");
    display.push_str(cores_s);
    display.push_str(" threads)");
    if !crate::modules::collect_needs_vars() {
        return Some((display, FastMap::new()));
    }
    let mut vars = FastMap::with_capacity(12);
    vars.insert("name".into(), model.clone());
    vars.insert("n".into(), model);
    vars.insert("cores".into(), cores_s.to_owned());
    vars.insert("c".into(), cores_s.to_owned());
    vars.insert("lcores".into(), cores_s.to_owned());

    // Frequency: sysfs first (kHz), then /proc/cpuinfo (MHz).
    let mut mhz: Option<f64> = None;
    let cpufreq_present = { crate::utils::is_dir_bytes(b"/sys/devices/system/cpu/cpu0/cpufreq") };
    for cpu in 0..if cpufreq_present { cores.max(1) } else { 0 } {
        // Stack-built path instead of format! + read_first_line.
        let mut path = [0u8; 96];
        let prefix = b"/sys/devices/system/cpu/cpu";
        let suffix = b"/cpufreq/scaling_cur_freq";
        path[..prefix.len()].copy_from_slice(prefix);
        let mut num_buf = [0u8; 24];
        let num = crate::utils::u64_to_ascii(cpu as u64, &mut num_buf);
        path[prefix.len()..prefix.len() + num.len()].copy_from_slice(num.as_bytes());
        let total = prefix.len() + num.len() + suffix.len();
        path[prefix.len() + num.len()..total].copy_from_slice(suffix);
        if let Some(khz) = read_khz(&path[..total])
            && khz > 0.0
        {
            mhz = Some(khz / 1000.0);
            break;
        }
    }
    if mhz.is_none() && cpufreq_present {
        for path in [
            b"/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq".as_slice(),
            b"/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
            b"/sys/devices/system/cpu/cpu0/cpufreq/base_frequency",
        ] {
            if let Some(khz) = read_khz(path)
                && khz > 0.0
            {
                mhz = Some(khz / 1000.0);
                break;
            }
        }
    }
    if mhz.is_none() {
        if cpuinfo_cache.is_none() {
            cpuinfo_cache = read_cpuinfo();
        }
        mhz = cpuinfo_cache.as_ref().and_then(|info| info.mhz);
    }
    if let Some(mhz_val) = mhz {
        let freq = format!("{:.0} MHz", mhz_val);
        vars.insert("f".into(), freq.clone());
        vars.insert("freq".into(), freq);
        vars.insert("mhz".into(), format!("{:.0}", mhz_val));
        let gflops = cores as f64 * (mhz_val / 1000.0) * 16.0;
        vars.insert("gflops".into(), format!("{:.1}", gflops));
    }

    // Physical cores: cpuinfo if it was already read (model/MHz
    // fallback), else CPUID topology when its conservative gates
    // pass, else cpuinfo. On this AMD VM cpufreq is absent, so
    // cpuinfo is read for MHz anyway and pcores/layout are unchanged;
    // on cpufreq machines the topology path skips the cpuinfo read.
    let mut physical = match &cpuinfo_cache {
        Some(info) => info.physical_cores,
        None => cpuid_physical_cores()
            .unwrap_or_else(|| read_cpuinfo().map(|info| info.physical_cores).unwrap_or(0)),
    };
    if physical == 0 {
        // No topology data (typical ARM64): assume one thread per
        // core instead of inventing SMT by halving the count.
        physical = cores;
    }
    physical = physical.min(cores).max(1);
    vars.insert("pcores".into(), physical.to_string());
    vars.insert("layout".into(), format!("{}c/{}t", physical, cores));

    #[cfg(target_arch = "x86_64")]
    {
        let (eax, _, ecx1, _) = crate::utils::cpuid(1, 0);
        let base_family = (eax >> 8) & 0xf;
        let family = base_family
            + if base_family == 0xf {
                (eax >> 20) & 0xff
            } else {
                0
            };
        let model_num = ((eax >> 4) & 0xf)
            + if matches!(base_family, 0x6 | 0xf) {
                ((eax >> 16) & 0xf) << 4
            } else {
                0
            };
        let uarch = match family {
            6 => match model_num {
                0x1e | 0x1f | 0x2e => "Nehalem",
                0x25 | 0x2c | 0x2f => "Westmere",
                0x2a | 0x2d => "Sandy Bridge",
                0x3a | 0x3e => "Ivy Bridge",
                0x3c | 0x3f | 0x45 | 0x46 => "Haswell",
                0x3d | 0x47 | 0x4f | 0x56 => "Broadwell",
                0x4e | 0x5e => "Skylake",
                0x55 => "Skylake-SP",
                0x8e | 0x9e => "Kaby/Coffee Lake",
                0xa5 | 0xa6 => "Comet Lake",
                0x8c | 0x8d => "Ice Lake",
                0x97 | 0x9a => "Alder Lake",
                0xb7 | 0xba | 0xbf => "Raptor Lake",
                0xaa | 0xac => "Meteor Lake",
                _ => "Intel Core",
            },
            0x17 => "AMD Zen 1/2",
            0x19 => "AMD Zen 3/4",
            0x1a => "AMD Zen 5",
            _ => "x86-64",
        };
        vars.insert("microarch".into(), uarch.to_string());
        vars.insert("uarch".into(), uarch.to_string());
        let (max_leaf, ..) = crate::utils::cpuid(0, 0);
        let ebx7 = if max_leaf >= 7 {
            crate::utils::cpuid(7, 0).1
        } else {
            0
        };
        let mut flags: Vec<&str> = vec!["SSE2"];
        if ecx1 & (1 << 20) != 0 {
            flags.push("SSE4.2");
        }
        if ecx1 & (1 << 28) != 0 {
            flags.push("AVX");
        }
        if ebx7 & (1 << 5) != 0 {
            flags.push("AVX2");
        }
        if ebx7 & (1 << 16) != 0 {
            flags.push("AVX-512");
        }
        vars.insert("simd".into(), flags.join(", "));
    }

    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::{parse_cpuinfo, topology_physical_cores};

    #[test]
    fn parses_cpuinfo_fields_in_one_pass() {
        let info = parse_cpuinfo(
            "model name : Example CPU\ncpu MHz : 2400.5\nphysical id : 0\ncore id : 0\nphysical id : 0\ncore id : 1\nphysical id : 1\ncore id : 0\n",
        );

        assert_eq!(info.model.as_deref(), Some("Example CPU"));
        assert_eq!(info.mhz, Some(2400.5));
        assert_eq!(info.physical_cores, 3);
    }

    #[test]
    fn arm64_model_from_implementer_and_part() {
        // Typical arm64 cpuinfo: no model name at all.
        let info = parse_cpuinfo(
            "processor\t: 0\nCPU implementer\t: 0x41\nCPU part\t: 0xd03\n\
             processor\t: 1\nCPU implementer\t: 0x41\nCPU part\t: 0xd03\n",
        );
        assert_eq!(info.model.as_deref(), Some("ARM Cortex-A53"));
        // big.LITTLE: both clusters, deduplicated.
        let info = parse_cpuinfo(
            "CPU implementer : 0x41\nCPU part : 0xd41\n\
             CPU implementer : 0x41\nCPU part : 0xd05\n\
             CPU implementer : 0x41\nCPU part : 0xd41\n",
        );
        assert_eq!(
            info.model.as_deref(),
            Some("ARM Cortex-A78 + ARM Cortex-A55")
        );
        // Unknown part still names the vendor; Hardware is the
        // last fallback; an explicit model name wins over both.
        let info = parse_cpuinfo("CPU implementer : 0x41\nCPU part : 0xfff\n");
        assert_eq!(info.model.as_deref(), Some("ARM (part 0xfff)"));
        let info = parse_cpuinfo("Hardware : BCM2835\n");
        assert_eq!(info.model.as_deref(), Some("BCM2835"));
        let info = parse_cpuinfo(
            "model name : Example\nCPU implementer : 0x41\nCPU part : 0xd03\n",
        );
        assert_eq!(info.model.as_deref(), Some("Example"));
        // Empty/escape-laden model names do not win.
        let info = parse_cpuinfo(
            "model name : \x1b[31m\nmodel name : Real CPU\n",
        );
        assert_eq!(info.model.as_deref(), Some("Real CPU"));
    }

    #[test]
    fn topology_gates_reject_hybrid_multisocket_and_offline() {
        // This VM: SMT level 1 thread/core, core level 4 logical, 4 online.
        assert_eq!(topology_physical_cores(1, 4, 4, false), Some(4));
        // Typical desktop SMT2, single socket.
        assert_eq!(topology_physical_cores(2, 16, 16, false), Some(8));
        // Hybrid Intel: division would undercount, must fall back.
        assert_eq!(topology_physical_cores(2, 24, 24, true), None);
        // Multi-socket: package domain smaller than online count.
        assert_eq!(topology_physical_cores(2, 16, 32, false), None);
        // Some CPUs offline: online smaller than package domain.
        assert_eq!(topology_physical_cores(2, 16, 12, false), None);
        // Degenerate values.
        assert_eq!(topology_physical_cores(0, 16, 16, false), None);
        assert_eq!(topology_physical_cores(3, 16, 16, false), None);
    }
}
