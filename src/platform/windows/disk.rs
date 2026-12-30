//! Logical volumes and physical disks. Skips optical/pseudo volumes.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use crate::modules::CollectContext;
use crate::utils;
use std::ptr;

fn skip_drive(root: &str, show_removable: bool) -> bool {
    let w = wide(root);
    let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
    match kind {
        DRIVE_FIXED => false,
        DRIVE_REMOVABLE | DRIVE_REMOTE => !show_removable,
        DRIVE_CDROM | DRIVE_RAMDISK => true,
        _ => true,
    }
}

pub(super) fn disk(ctx: &CollectContext<'_>) -> Collected {
    if !ctx.disk_folders.is_empty() {
        let mut parts = Vec::new();
        for folder in ctx.disk_folders {
            if let Some(row) = disk_at(folder) {
                parts.push(row);
            }
        }
        if parts.is_empty() {
            return None;
        }
        return display_only(parts.join(", "));
    }
    let mut buf = [0u16; 256];
    let n = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
    if n == 0 {
        return None;
    }
    let mut parts = Vec::new();
    let mut start = 0usize;
    let slice = &buf[..n as usize];
    for (i, &c) in slice.iter().enumerate() {
        if c == 0 {
            if i > start {
                let root = from_wide(&slice[start..=i]);
                if !root.is_empty()
                    && !skip_drive(&root, ctx.disk_show_removable)
                    && let Some(row) = disk_at(&root)
                {
                    parts.push(row);
                }
            }
            start = i + 1;
        }
    }
    if parts.is_empty() {
        None
    } else {
        display_only(parts.join(", "))
    }
}

fn disk_at(root: &str) -> Option<String> {
    let w = wide(root);
    let mut avail = 0u64;
    let mut total = 0u64;
    let mut free = 0u64;
    if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } == 0
        || total == 0
    {
        return None;
    }
    let used = total.saturating_sub(free);
    let pct = ((used as u128 * 100) / total as u128) as u64;
    let mount = mount_label(root);
    Some(format!(
        "{mount} {} / {} ({}%)",
        utils::format_bytes(used),
        utils::format_bytes(total),
        pct
    ))
}

pub(super) fn physicaldisk() -> Collected {
    // Physical drives \\.\PhysicalDriveN; skip CD-ROM via IOCTL bus type.
    let mut parts = Vec::new();
    for n in 0..16u32 {
        let path = format!(r"\\.\PhysicalDrive{n}");
        let w = wide(&path);
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                0,
                FILE_SHARE_READ,
                ptr::null_mut(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE {
            continue;
        }
        let mut q = StoragePropertyQuery {
            property_id: StorageDeviceProperty,
            query_type: PropertyStandardQuery,
            additional: [0],
        };
        let mut out = [0u8; 1024];
        let mut ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw mut q).cast(),
                size_of::<StoragePropertyQuery>() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut ret,
                ptr::null_mut(),
            )
        };
        let mut name = format!("PhysicalDrive{n}");
        let mut skip = false;
        if ok != 0 && (ret as usize) >= size_of::<StorageDeviceDescriptor>() {
            let desc =
                unsafe { ptr::read_unaligned(out.as_ptr() as *const StorageDeviceDescriptor) };
            // BusTypeAtapi=2, Ata=3, Scsi=1, Nvme=17, Usb=7, Sd=12, Mmc=13, FileBackedVirtual=15, Spaces=16, Virtual=21
            if matches!(desc.bus_type, 15 | 21) {
                skip = true;
            }
            let product = offset_str(&out, desc.product_offset);
            let vendor = offset_str(&out, desc.vendor_offset);
            let mut label = String::new();
            if let Some(v) = vendor {
                label.push_str(v.trim());
            }
            if let Some(p) = product {
                if !label.is_empty() {
                    label.push(' ');
                }
                label.push_str(p.trim());
            }
            if !label.is_empty() {
                let lower = label.to_ascii_lowercase();
                if lower.contains("virtual") || lower.contains("cdrom") || lower.contains("iso") {
                    skip = true;
                }
                name = label.split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
        let mut len = DiskLength { length: 0 };
        let mut ret = 0u32;
        let size_ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_DISK_GET_LENGTH_INFO,
                ptr::null(),
                0,
                (&raw mut len).cast(),
                size_of::<DiskLength>() as u32,
                &mut ret,
                ptr::null_mut(),
            )
        };
        unsafe {
            let _ = CloseHandle(h);
        }
        if skip || size_ok == 0 || len.length <= 0 {
            continue;
        }
        parts.push(format!(
            "{} ({})",
            name,
            utils::format_bytes(len.length as u64)
        ));
    }
    if parts.is_empty() {
        None
    } else {
        let display = parts.join(", ");
        with_vars(display.clone(), &[("name", display)])
    }
}

/// Cumulative bytes read/written across physical drives, via
/// `IOCTL_DISK_PERFORMANCE` (fastfetch's Windows diskio method).
/// Counters run since boot, like `/proc/diskstats` on Linux.
/// `FILE_READ_ATTRIBUTES` is enough for the IOCTL and needs no
/// elevation, unlike `GENERIC_READ` on a physical drive.
pub(super) fn diskio() -> Collected {
    #[repr(C)]
    struct DiskPerformance {
        bytes_read: i64,
        bytes_written: i64,
        read_time: i64,
        write_time: i64,
        idle_time: i64,
        read_count: u32,
        write_count: u32,
        queue_depth: u32,
        split_count: u32,
        query_time: i64,
        storage_device_number: u32,
        storage_manager_name: [u16; 8],
    }

    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    let mut answered = 0u32;
    for n in 0..32u32 {
        let path = format!(r"\\.\PhysicalDrive{n}");
        let w = wide(&path);
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ,
                ptr::null_mut(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE {
            continue;
        }
        // Skip file-backed/virtual disks: their IO is already counted
        // on the physical disk underneath (Linux diskio likewise only
        // sums physical whole disks). Unknown bus type still counts.
        let mut q = StoragePropertyQuery {
            property_id: StorageDeviceProperty,
            query_type: PropertyStandardQuery,
            additional: [0],
        };
        let mut out = [0u8; 1024];
        let mut ret = 0u32;
        let desc_ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw mut q).cast(),
                size_of::<StoragePropertyQuery>() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut ret,
                ptr::null_mut(),
            )
        };
        let virtual_disk = desc_ok != 0
            && (ret as usize) >= size_of::<StorageDeviceDescriptor>()
            && matches!(
                unsafe { ptr::read_unaligned(out.as_ptr() as *const StorageDeviceDescriptor) }
                    .bus_type,
                15 | 21 // FileBackedVirtual | Virtual
            );
        if !virtual_disk {
            let mut perf = DiskPerformance {
                bytes_read: 0,
                bytes_written: 0,
                read_time: 0,
                write_time: 0,
                idle_time: 0,
                read_count: 0,
                write_count: 0,
                queue_depth: 0,
                split_count: 0,
                query_time: 0,
                storage_device_number: 0,
                storage_manager_name: [0; 8],
            };
            let mut ret = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    h,
                    IOCTL_DISK_PERFORMANCE,
                    ptr::null(),
                    0,
                    (&raw mut perf).cast(),
                    size_of::<DiskPerformance>() as u32,
                    &mut ret,
                    ptr::null_mut(),
                )
            };
            if ok != 0 && ret >= 16 {
                answered += 1;
                read_bytes = read_bytes.saturating_add(perf.bytes_read.max(0) as u64);
                write_bytes = write_bytes.saturating_add(perf.bytes_written.max(0) as u64);
            }
        }
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    if answered == 0 {
        return None;
    }
    let read_fmt = utils::format_bytes(read_bytes);
    let write_fmt = utils::format_bytes(write_bytes);
    let display = format!("R: {read_fmt} / W: {write_fmt}");
    with_vars(
        display,
        &[
            ("read", read_fmt),
            ("write", write_fmt),
            ("total", utils::format_bytes(read_bytes + write_bytes)),
            ("read_bytes", read_bytes.to_string()),
            ("write_bytes", write_bytes.to_string()),
        ],
    )
}

fn offset_str(buf: &[u8], off: u32) -> Option<&str> {
    if off == 0 || off as usize >= buf.len() {
        return None;
    }
    let rest = &buf[off as usize..];
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok()
}

/// Row label for a volume root or a configured folder, colon
/// included. A drive root already ends in a colon (`C:\` ->
/// `C:`); appending the separator colon unconditionally gave
/// `C::`. A folder path gets the separator colon after the
/// whole path (`E:\\Games:`), as a Linux mount point does.
fn mount_label(root: &str) -> String {
    let trimmed = root.trim_end_matches('\\');
    let trimmed = if trimmed.is_empty() { root } else { trimmed };
    if trimmed.ends_with(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:")
    }
}

#[cfg(test)]
mod tests {
    use super::mount_label;

    #[test]
    fn mount_label_keeps_one_drive_colon() {
        assert_eq!(mount_label("C:\\"), "C:");
        assert_eq!(mount_label("D:"), "D:");
        assert_eq!(mount_label("E:\\Games\\"), "E:\\Games:");
        assert_eq!(mount_label("\\\\server\\share\\"), "\\\\server\\share:");
    }
}
