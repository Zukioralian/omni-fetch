use crate::utils::{FastMap, FastMapExt as _};

fn format_temp(raw_millic: f64) -> Option<(String, FastMap<String, String>)> {
    let c_f = raw_millic / 1000.0;
    if !(-50.0..=150.0).contains(&c_f) {
        return None;
    }
    let c = c_f.round() as i64;
    let f = ((c as f64 * 9.0 / 5.0) + 32.0).round() as i64;
    let display = format!("{}°C", c);
    let mut vars = FastMap::with_capacity(8);
    vars.insert("temp".into(), display.clone());
    vars.insert("t".into(), display.clone());
    vars.insert("celsius".into(), c.to_string());
    vars.insert("c".into(), c.to_string());
    vars.insert("fahrenheit".into(), f.to_string());
    vars.insert("f".into(), f.to_string());
    let color = if c < 60 {
        "\x1b[32m"
    } else if c <= 80 {
        "\x1b[33m"
    } else {
        "\x1b[31m"
    };
    vars.insert("color".into(), color.to_string());
    vars.insert("reset".into(), "\x1b[0m".to_string());
    Some((display, vars))
}

fn read_valid_temp_at(dirfd: i32, name: &[u8], suffix: &[u8]) -> Option<f64> {
    let mut buf = [0u8; 64];
    let n = crate::utils::read_line_at(dirfd, name, suffix, &mut buf)?;
    // Integer millidegrees first (bit-identical f64 result), float
    // strings still accepted via the fallback, as before.
    let raw: f64 = crate::utils::parse_i64_exact(&buf[..n])
        .map(|v| v as f64)
        .or_else(|| std::str::from_utf8(&buf[..n]).ok()?.parse().ok())?;
    let c = raw / 1000.0;
    if (-50.0..=150.0).contains(&c) && raw != 0.0 {
        Some(raw)
    } else {
        None
    }
}

/// Priority of one hwmon temperature input as "the CPU
/// temperature" (lower wins), or `None` when it is not a CPU
/// sensor. Labels win over driver names: a motherboard sensor
/// labelled `CPU Temp` / `Tdie` is the CPU even when the driver is
/// a generic Super-I/O chip, and coretemp's package input beats
/// its per-core inputs. `acpitz` is a last resort (often the only
/// sensor in VMs and some laptops, but not CPU-specific).
fn temp_priority(sensor: &str, label: Option<&str>, index: u32) -> Option<u8> {
    if let Some(label) = label {
        let label = label.trim().to_ascii_lowercase();
        if label.contains("package") {
            return Some(0);
        }
        if label.contains("tdie") || label.contains("tctl") {
            return Some(1);
        }
        if label == "cpu" || label.starts_with("cpu ") || label.contains("cpu temp") {
            return Some(2);
        }
        if label.contains("core") {
            return Some(4);
        }
    }
    let known = [
        "coretemp",
        "k10temp",
        "fam15h_power",
        "zenpower",
        "cpu_thermal",
    ]
    .iter()
    .any(|k| sensor.eq_ignore_ascii_case(k))
        || (sensor.len() >= 3 && sensor[..3].eq_ignore_ascii_case("cpu"));
    if known {
        return Some(if index == 1 { 1 } else { 3 });
    }
    if sensor.eq_ignore_ascii_case("acpitz") && index == 1 {
        return Some(6);
    }
    None
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    // 1. hwmon, label-aware (shared snapshot with lm).
    let hwmon_dirfd = crate::utils::hwmon_dirfd();
    let mut best: Option<(u8, f64)> = None;
    let mut line = [0u8; 128];
    for hwmon in crate::utils::hwmons() {
        let Some(sensor) = hwmon.sensor_name() else {
            continue;
        };
        for index in 1..=8u32 {
            let mut suffix = [0u8; 16];
            let label_suffix = format!("/temp{index}_label");
            let label = crate::utils::read_line_at(
                hwmon_dirfd,
                hwmon.name.as_bytes(),
                label_suffix.as_bytes(),
                &mut line,
            )
            .map(|n| String::from_utf8_lossy(&line[..n]).into_owned());
            let Some(priority) = temp_priority(sensor, label.as_deref(), index) else {
                continue;
            };
            if best.is_some_and(|(best_priority, _)| priority >= best_priority) {
                continue;
            }
            let input_suffix = format!("/temp{index}_input");
            suffix[..input_suffix.len()].copy_from_slice(input_suffix.as_bytes());
            if let Some(raw) = read_valid_temp_at(
                hwmon_dirfd,
                hwmon.name.as_bytes(),
                &suffix[..input_suffix.len()],
            ) {
                best = Some((priority, raw));
                if priority == 0 {
                    break;
                }
            }
        }
        if best.is_some_and(|(priority, _)| priority == 0) {
            break;
        }
    }
    if let Some((priority, raw)) = best
        && priority <= 4
    {
        return format_temp(raw);
    }

    // 2. thermal_zone: cpu*, soc*, x86_pkg_temp.
    let mut result = None;
    crate::utils::scan_dir_while(c"/sys/class/thermal", |name, dirfd| {
        let Some(n) = crate::utils::read_line_at(dirfd, name, b"/type", &mut line) else {
            return true;
        };
        let tz = &line[..n];
        let known = (tz.len() >= 3
            && (tz[..3].eq_ignore_ascii_case(b"cpu") || tz[..3].eq_ignore_ascii_case(b"soc")))
            || tz.eq_ignore_ascii_case(b"x86_pkg_temp");
        if known
            && let Some(raw) = read_valid_temp_at(dirfd, name, b"/temp")
            && let Some(res) = format_temp(raw)
        {
            result = Some(res);
            return false;
        }
        true
    });
    if result.is_some() {
        return result;
    }

    // 3. acpitz-grade hwmon fallback collected above.
    if let Some((_, raw)) = best {
        return format_temp(raw);
    }

    // 4. platform cputemp.* fallback. The cputemp platform driver is
    // PowerPC-only (drivers/hwmon/cputemp.c), so on x86_64 this scan
    // of /sys/devices/platform can never match; skip it there.
    #[cfg(all(linux_like, not(target_arch = "x86_64")))]
    crate::utils::scan_dir_while(c"/sys/devices/platform", |name, dirfd| {
        if name.starts_with(b"cputemp.")
            && let Some(raw) = read_valid_temp_at(dirfd, name, b"/temp1_input")
            && let Some(res) = format_temp(raw)
        {
            result = Some(res);
            return false;
        }
        true
    });

    result
}

#[cfg(test)]
mod tests {
    use super::{format_temp, temp_priority};

    #[test]
    fn label_beats_driver_name() {
        assert_eq!(temp_priority("coretemp", Some("Package id 0"), 1), Some(0));
        assert_eq!(temp_priority("coretemp", Some("Core 0"), 2), Some(4));
        assert_eq!(temp_priority("k10temp", Some("Tdie"), 2), Some(1));
        assert_eq!(temp_priority("nct6775", Some("CPU Temp"), 1), Some(2));
        assert_eq!(temp_priority("nct6775", Some("SYSTIN"), 1), None);
        assert_eq!(temp_priority("coretemp", None, 1), Some(1));
        assert_eq!(temp_priority("acpitz", None, 1), Some(6));
        assert_eq!(temp_priority("nvme", Some("Composite"), 1), None);
        assert_eq!(temp_priority("amdgpu", Some("edge"), 1), None);
    }

    #[test]
    fn format_temp_range() {
        assert_eq!(format_temp(55000.0).unwrap().0, "55°C");
        assert!(format_temp(200000.0).is_none());
        assert!(format_temp(f64::NAN).is_none());
    }
}
