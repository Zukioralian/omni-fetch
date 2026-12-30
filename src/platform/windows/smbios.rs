//! SMBIOS via GetSystemFirmwareTable.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::ptr;
use std::sync::OnceLock;

pub(super) struct Smbios {
    pub bios_vendor: Option<String>,
    pub bios_version: Option<String>,
    pub bios_date: Option<String>,
    pub sys_vendor: Option<String>,
    pub sys_product: Option<String>,
    pub sys_version: Option<String>,
    pub sys_serial: Option<String>,
    pub board_vendor: Option<String>,
    pub board_product: Option<String>,
    pub board_version: Option<String>,
    pub chassis: Option<String>,
    pub memory: Vec<MemStick>,
}

pub(super) struct MemStick {
    pub size: u64,
    pub speed: u32,
    pub kind: String,
    pub vendor: String,
}

fn smbios_string(table: &[u8], formatted_end: usize, index: u8) -> Option<String> {
    if index == 0 || formatted_end >= table.len() {
        return None;
    }
    let mut n = 1u8;
    let mut start = formatted_end;
    let bytes = &table[formatted_end..];
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0 {
            if n == index {
                // SMBIOS strings are nominally ASCII; a vendor
                // byte outside UTF-8 should not void the whole
                // string, so decode lossily and trim.
                let raw = String::from_utf8_lossy(&table[start..formatted_end + i]);
                let s = raw.trim();
                if is_placeholder(s) {
                    return None;
                }
                return Some(s.to_owned());
            }
            n = n.saturating_add(1);
            start = formatted_end + i + 1;
            if i + 1 < bytes.len() && bytes[i + 1] == 0 {
                break;
            }
        }
        i += 1;
    }
    None
}

/// Firmware placeholder strings that carry no information.
/// Showing "To Be Filled By O.E.M." as the host name was the
/// visible symptom; the rest are the usual suspects.
fn is_placeholder(s: &str) -> bool {
    s.is_empty()
        || [
            "None",
            "Unknown",
            "Not Specified",
            "Not Applicable",
            "N/A",
            "To Be Filled By O.E.M.",
            "Default string",
            "System Product Name",
            "System Serial Number",
            "System Version",
            "System manufacturer",
            "0123456789",
            "MB-1234567890",
        ]
        .iter()
        .any(|p| s.eq_ignore_ascii_case(p))
}

fn chassis_name(code: u8) -> Option<&'static str> {
    // SMBIOS type 3 chassis type. Unknown/other codes return
    // None: the old default called every unrecognised chassis
    // (and every laptop missing the record) a Desktop.
    Some(match code {
        3 => "Desktop",
        4 => "Low Profile Desktop",
        5 => "Pizza Box",
        6 => "Mini Tower",
        7 => "Tower",
        8 => "Portable",
        9 => "Laptop",
        10 => "Notebook",
        11 => "Hand Held",
        12 => "Docking Station",
        13 => "All in One",
        14 => "Sub Notebook",
        15 => "Space-saving",
        16 => "Lunch Box",
        17 => "Main Server Chassis",
        18 => "Expansion Chassis",
        19 => "SubChassis",
        20 => "Bus Expansion Chassis",
        21 => "Peripheral Chassis",
        22 => "RAID Chassis",
        23 => "Rack Mount Chassis",
        24 => "Sealed-case PC",
        25 => "Multi-system",
        26 => "CompactPCI",
        27 => "AdvancedTCA",
        28 => "Blade",
        29 => "Blade Enclosure",
        30 => "Tablet",
        31 => "Convertible",
        32 => "Detachable",
        33 => "IoT Gateway",
        34 => "Embedded PC",
        35 => "Mini PC",
        36 => "Stick PC",
        _ => return None,
    })
}

fn memory_type(code: u8) -> &'static str {
    // SMBIOS type 17 memory type. LPDDR3 is 0x1D and LPDDR4
    // 0x1E; the old table was shifted by one and called LPDDR4
    // sticks LPDDR3 (and the logical-non-volatile code LPDDR4).
    match code {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        0x24 => "HBM3",
        _ => "DRAM",
    }
}

/// Type 17 size field: 0 means an empty slot, 0xFFFF means the
/// real size is the extended-size DWORD (in MiB), the high bit
/// means the value is in KiB, otherwise it is in MiB. Reading
/// the extended field for an empty slot invented memory.
fn memory_size_bytes(size_raw: u16, extended_mib: u32) -> u64 {
    match size_raw {
        0 => 0,
        0xFFFF => extended_mib as u64 * 1024 * 1024,
        raw if raw & 0x8000 != 0 => (raw as u64 & 0x7FFF) * 1024,
        raw => raw as u64 * 1024 * 1024,
    }
}

pub(super) fn parse_smbios() -> Option<&'static Smbios> {
    static CACHE: OnceLock<Option<Smbios>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let size = unsafe { GetSystemFirmwareTable(RSMB, 0, ptr::null_mut(), 0) };
            if size == 0 || size > 4 * 1024 * 1024 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr(), size) };
            if got == 0 || got as usize > buf.len() {
                return None;
            }
            buf.truncate(got as usize);
            if buf.len() < 8 {
                return None;
            }
            // RawSMBIOSData: calling method, major, minor, DMI
            // revision, then the table length as a DWORD. Trust
            // it over the buffer size so trailing bytes are not
            // parsed as structures.
            let declared = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
            let table_len = declared.min(buf.len() - 8);
            let table = &buf[8..8 + table_len];
            let mut info = Smbios {
                bios_vendor: None,
                bios_version: None,
                bios_date: None,
                sys_vendor: None,
                sys_product: None,
                sys_version: None,
                sys_serial: None,
                board_vendor: None,
                board_product: None,
                board_version: None,
                chassis: None,
                memory: Vec::new(),
            };
            let mut i = 0usize;
            while i + 4 <= table.len() {
                let ty = table[i];
                let len = table[i + 1] as usize;
                if len < 4 || i + len > table.len() {
                    break;
                }
                if ty == 127 {
                    break; // end-of-table
                }
                let formatted = &table[i..i + len];
                match ty {
                    0 if len >= 9 => {
                        if info.bios_vendor.is_none() {
                            info.bios_vendor = smbios_string(table, i + len, formatted[4]);
                        }
                        if info.bios_version.is_none() {
                            info.bios_version = smbios_string(table, i + len, formatted[5]);
                        }
                        if info.bios_date.is_none() {
                            info.bios_date = smbios_string(table, i + len, formatted[8]);
                        }
                    }
                    1 if len >= 8 => {
                        if info.sys_vendor.is_none() {
                            info.sys_vendor = smbios_string(table, i + len, formatted[4]);
                        }
                        if info.sys_product.is_none() {
                            info.sys_product = smbios_string(table, i + len, formatted[5]);
                        }
                        if info.sys_version.is_none() {
                            info.sys_version = smbios_string(table, i + len, formatted[6]);
                        }
                        if info.sys_serial.is_none() {
                            info.sys_serial = smbios_string(table, i + len, formatted[7]);
                        }
                    }
                    2 if len >= 8 => {
                        if info.board_vendor.is_none() {
                            info.board_vendor = smbios_string(table, i + len, formatted[4]);
                        }
                        if info.board_product.is_none() {
                            info.board_product = smbios_string(table, i + len, formatted[5]);
                        }
                        if info.board_version.is_none() {
                            info.board_version = smbios_string(table, i + len, formatted[6]);
                        }
                    }
                    3 if len >= 6 => {
                        if info.chassis.is_none() {
                            info.chassis = chassis_name(formatted[5] & 0x7F).map(str::to_string);
                        }
                    }
                    17 if len >= 0x12 => {
                        let size_raw = u16::from_le_bytes([formatted[0x0C], formatted[0x0D]]);
                        let extended = if len >= 0x20 {
                            u32::from_le_bytes([
                                formatted[0x1C],
                                formatted[0x1D],
                                formatted[0x1E],
                                formatted[0x1F],
                            ])
                        } else {
                            0
                        };
                        let bytes = memory_size_bytes(size_raw, extended);
                        if bytes > 0 {
                            // Speed WORD at 0x15, configured speed
                            // WORD at 0x20 (SMBIOS 3.x). The old
                            // guard `len >= 0x16` still indexed
                            // byte 0x16, panicking on a 0x16-long
                            // structure. Configured speed is the
                            // running clock; prefer it.
                            let word = |off: usize| -> u32 {
                                if len > off + 1 {
                                    u16::from_le_bytes([formatted[off], formatted[off + 1]]) as u32
                                } else {
                                    0
                                }
                            };
                            let configured = word(0x20);
                            let speed = if configured > 0 {
                                configured
                            } else {
                                word(0x15)
                            };
                            let kind = memory_type(formatted[0x12]).to_string();
                            let vendor = smbios_string(
                                table,
                                i + len,
                                formatted.get(0x17).copied().unwrap_or(0),
                            )
                            .unwrap_or_default();
                            info.memory.push(MemStick {
                                size: bytes,
                                speed,
                                kind,
                                vendor,
                            });
                        }
                    }
                    _ => {}
                }
                let mut j = i + len;
                while j + 1 < table.len() {
                    if table[j] == 0 && table[j + 1] == 0 {
                        i = j + 2;
                        break;
                    }
                    j += 1;
                }
                if j + 1 >= table.len() {
                    break;
                }
            }
            Some(info)
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::{chassis_name, is_placeholder, memory_size_bytes, memory_type};

    #[test]
    fn chassis_codes_map_and_unknown_is_none() {
        assert_eq!(chassis_name(3), Some("Desktop"));
        assert_eq!(chassis_name(9), Some("Laptop"));
        assert_eq!(chassis_name(13), Some("All in One"));
        assert_eq!(chassis_name(23), Some("Rack Mount Chassis"));
        assert_eq!(chassis_name(1), None); // Other
        assert_eq!(chassis_name(2), None); // Unknown
        assert_eq!(chassis_name(0), None);
    }

    #[test]
    fn memory_type_codes_are_not_shifted() {
        assert_eq!(memory_type(0x1A), "DDR4");
        assert_eq!(memory_type(0x1D), "LPDDR3");
        assert_eq!(memory_type(0x1E), "LPDDR4");
        assert_eq!(memory_type(0x22), "DDR5");
        assert_eq!(memory_type(0x23), "LPDDR5");
        assert_eq!(memory_type(0x1F), "DRAM");
    }

    #[test]
    fn memory_size_field_semantics() {
        assert_eq!(memory_size_bytes(0, 16384), 0); // empty slot
        assert_eq!(memory_size_bytes(0xFFFF, 32768), 32768 * 1024 * 1024);
        assert_eq!(memory_size_bytes(8192, 0), 8192 * 1024 * 1024);
        assert_eq!(memory_size_bytes(0x8000 | 512, 0), 512 * 1024);
    }

    #[test]
    fn placeholders_are_rejected() {
        assert!(is_placeholder("To Be Filled By O.E.M."));
        assert!(is_placeholder("Not Specified"));
        assert!(is_placeholder(""));
        assert!(!is_placeholder("Micro-Star International"));
    }
}
