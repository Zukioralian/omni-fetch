use super::*;

pub(super) fn disk(ctx: &CollectContext<'_>) -> Collected {
    crate::modules::hardware::disk::collect_with_options(
        crate::modules::hardware::disk::DiskOptions {
            folders: ctx.disk_folders,
            show_removable: ctx.disk_show_removable,
            show_btrfs_subvolumes: ctx.disk_show_btrfs_subvolumes,
            age_vars: ctx.disk_age_vars,
        },
    )
}

/// Display name for a whole IOMedia: the Product/Model property
/// when published, else the registry name with its " Media" suffix
/// stripped ("APPLE SSD AP0512Z Media" -> "APPLE SSD AP0512Z"),
/// else the BSD name. Generic registry names carry no model info.
pub(super) fn physical_disk_name(product: &str, registry: &str, bsd: &str) -> String {
    let product = product.trim();
    if !product.is_empty() {
        return product.to_string();
    }
    let registry = registry.trim();
    let stripped = registry.strip_suffix(" Media").unwrap_or(registry).trim();
    if !stripped.is_empty()
        && stripped != "IOMedia"
        && !stripped.starts_with("Container ")
        && !(stripped.starts_with("disk") && stripped[4..].chars().all(|c| c.is_ascii_digit()))
    {
        return stripped.to_string();
    }
    if bsd.is_empty() {
        "Disk".into()
    } else {
        bsd.to_string()
    }
}

pub(super) fn physicaldisk() -> Collected {
    let rows = iokit_scan(
        c"IOMedia",
        &[c"BSD Name", c"Size", c"Whole", c"Product", c"Model"],
        true,
        false,
    );
    let mut parts = Vec::new();
    let mut seen_bsd: Vec<String> = Vec::new();
    for row in rows {
        if !row.get("Whole").is_some_and(|w| w == "true" || w == "1") {
            continue;
        }
        let class = row.get("Class").map(String::as_str).unwrap_or("");
        if class.contains("APFS")
            || class.contains("CDMedia")
            || class.contains("DVDMedia")
            || class.contains("Optical")
        {
            continue;
        }
        let product = row
            .get("Product")
            .or_else(|| row.get("Model"))
            .map(String::as_str)
            .unwrap_or("");
        let registry = row.get("Registry Name").map(String::as_str).unwrap_or("");
        // Disk images are synthesized from the real block device.
        // Product is often absent for them, so the registry name is
        // checked too (same signal diskio uses).
        if is_disk_image_label(product) || is_disk_image_label(registry) {
            continue;
        }
        // Removable media are still physical disks (external SSDs);
        // they are included like on Linux/Windows.
        let bsd = row.get("BSD Name").map(String::as_str).unwrap_or("");
        if !bsd.is_empty() {
            if seen_bsd.iter().any(|seen| seen == bsd) {
                continue;
            }
            seen_bsd.push(bsd.to_string());
        }
        let name = physical_disk_name(product, registry, bsd);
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
        with_vars(
            display.clone(),
            &[("disks", display.clone()), ("name", display)],
        )
    }
}

pub(super) fn physicalmemory() -> Collected {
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

pub(super) fn diskio() -> Collected {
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
