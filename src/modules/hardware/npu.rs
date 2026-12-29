use crate::utils::{FastMap, FastMapExt as _};

/// NPU / accel devices from `/sys/class/accel` (DRM accel subsystem):
/// AMD XDNA (`amdxdna`), Intel AI Boost (`intel_vpu`/`ivpu`), Qualcomm
/// Cloud AI (`qaic`), Habana (`habanalabs`), Apple ANE on Asahi
/// (DeviceTree compatible `apple,t*-ane`). One directory scan; per
/// device only `device/uevent` and `device/vbnv` are read, plus the
/// first core/frequency sysfs candidate that exists. No subprocess,
/// no device-node open, so an absent accel class costs one failed
/// open and nothing else.
fn friendly_name(driver: &[u8], of_compatible: &[u8], of_name: &[u8]) -> String {
    if is_apple_ane(of_compatible) {
        return "Apple Neural Engine".to_string();
    }
    match driver {
        b"amdxdna" => "AMD XDNA NPU".to_string(),
        b"intel_vpu" | b"ivpu" => "Intel AI Boost NPU".to_string(),
        b"qaic" => "Qualcomm Cloud AI".to_string(),
        b"habanalabs" => "Habana Gaudi".to_string(),
        _ if !of_compatible.is_empty() => String::from_utf8_lossy(of_compatible).into_owned(),
        _ if !of_name.is_empty() => String::from_utf8_lossy(of_name).into_owned(),
        _ => String::from_utf8_lossy(driver).into_owned(),
    }
}

fn is_apple_ane(compatible: &[u8]) -> bool {
    // apple,t<digits>-ane
    compatible.starts_with(b"apple,t")
        && compatible.ends_with(b"-ane")
        && compatible.len() > 11
        && compatible[7..compatible.len() - 4]
            .iter()
            .all(|b| b.is_ascii_digit())
}

/// Value of `KEY=` in a uevent blob, without allocating.
fn uevent_value<'a>(uevent: &'a [u8], key: &[u8]) -> &'a [u8] {
    for line in uevent.split(|&b| b == b'\n') {
        if let Some(rest) = line.strip_prefix(key)
            && let Some(value) = rest.strip_prefix(b"=")
        {
            return value;
        }
    }
    b""
}

fn read_trimmed_at(dirfd: i32, name: &[u8], suffix: &[u8], buf: &mut [u8]) -> usize {
    match crate::utils::read_file_at(dirfd, name, suffix, buf) {
        Some(n) => {
            let mut end = n;
            while end > 0 && buf[end - 1].is_ascii_whitespace() {
                end -= 1;
            }
            let mut start = 0;
            while start < end && buf[start].is_ascii_whitespace() {
                start += 1;
            }
            if start > 0 {
                buf.copy_within(start..end, 0);
            }
            end - start
        }
        None => 0,
    }
}

fn read_u64_at(dirfd: i32, name: &[u8], suffix: &[u8]) -> u64 {
    let mut buf = [0u8; 32];
    let n = read_trimmed_at(dirfd, name, suffix, &mut buf);
    if n == 0 {
        return 0;
    }
    crate::utils::parse_u64_bytes(&buf[..n]).unwrap_or(0)
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut devices: Vec<String> = Vec::new();
    let mut first_driver = String::new();
    let mut first_cores = 0u64;
    let mut first_freq = 0u64;

    crate::utils::scan_dir_while(c"/sys/class/accel", |name, dirfd| {
        // accel<N> nodes only.
        if !name.starts_with(b"accel")
            || name.len() == 5
            || !name[5..].iter().all(|b| b.is_ascii_digit())
        {
            return true;
        }
        let mut uevent_buf = [0u8; 1024];
        let uevent_len =
            crate::utils::read_file_at(dirfd, name, b"/device/uevent", &mut uevent_buf)
                .unwrap_or(0);
        let uevent = &uevent_buf[..uevent_len];
        let driver = uevent_value(uevent, b"DRIVER");
        let of_name = uevent_value(uevent, b"OF_NAME");
        let of_compatible = uevent_value(uevent, b"OF_COMPATIBLE_0");

        // Vendor marketing string wins when present (e.g. "NPU Strix Halo").
        let mut vbnv_buf = [0u8; 128];
        let vbnv_len = read_trimmed_at(dirfd, name, b"/device/vbnv", &mut vbnv_buf);
        let mut label = if vbnv_len > 0 {
            String::from_utf8_lossy(&vbnv_buf[..vbnv_len]).into_owned()
        } else {
            friendly_name(driver, of_compatible, of_name)
        };
        if label.is_empty() {
            return true;
        }

        // No unified sysfs ABI: try the names vendor/fork kernels use.
        let mut cores = 0u64;
        for suffix in [
            b"/device/num_cores".as_slice(),
            b"/device/num-cores",
            b"/device/cores",
            b"/device/core_count",
            b"/device/column_count",
        ] {
            cores = read_u64_at(dirfd, name, suffix);
            if cores > 0 {
                break;
            }
        }
        let mut freq = 0u64;
        for suffix in [
            b"/device/max_freq_mhz".as_slice(),
            b"/device/frequency_mhz",
            b"/device/clock_mhz",
        ] {
            freq = read_u64_at(dirfd, name, suffix);
            if freq > 0 {
                break;
            }
        }

        if cores > 0 {
            use std::fmt::Write as _;
            let _ = write!(label, " ({cores} cores)");
        }
        if !devices.contains(&label) {
            if devices.is_empty() {
                first_driver = String::from_utf8_lossy(driver).into_owned();
                first_cores = cores;
                first_freq = freq;
            }
            devices.push(label);
        }
        true
    });

    if devices.is_empty() {
        return None;
    }
    let display = devices.join(", ");
    let mut vars = FastMap::with_capacity(4);
    vars.insert("name".into(), display.clone());
    if !first_driver.is_empty() {
        vars.insert("driver".into(), first_driver);
    }
    if first_cores > 0 {
        vars.insert("cores".into(), first_cores.to_string());
    }
    if first_freq > 0 {
        vars.insert("frequency".into(), first_freq.to_string());
    }
    Some((display, vars))
}

#[cfg(test)]
mod tests {
    use super::{friendly_name, is_apple_ane, uevent_value};

    #[test]
    fn uevent_and_names() {
        let uevent = b"DRIVER=amdxdna\nOF_NAME=npu\nOF_COMPATIBLE_0=amd,xdna\n";
        assert_eq!(uevent_value(uevent, b"DRIVER"), b"amdxdna");
        assert_eq!(uevent_value(uevent, b"MISSING"), b"");
        assert_eq!(friendly_name(b"amdxdna", b"", b""), "AMD XDNA NPU");
        assert_eq!(friendly_name(b"ivpu", b"", b""), "Intel AI Boost NPU");
        assert_eq!(
            friendly_name(b"apple-ane", b"apple,t8103-ane", b""),
            "Apple Neural Engine"
        );
        assert!(is_apple_ane(b"apple,t6000-ane"));
        assert!(!is_apple_ane(b"apple,t-ane"));
        assert!(!is_apple_ane(b"amd,xdna"));
    }
}
