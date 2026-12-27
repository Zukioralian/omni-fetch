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
                let s = std::str::from_utf8(&table[start..formatted_end + i])
                    .ok()?
                    .trim();
                if s.is_empty()
                    || s.eq_ignore_ascii_case("None")
                    || s.eq_ignore_ascii_case("To Be Filled By O.E.M.")
                    || s.eq_ignore_ascii_case("Default string")
                    || s.eq_ignore_ascii_case("System Product Name")
                    || s.eq_ignore_ascii_case("System Serial Number")
                    || s.eq_ignore_ascii_case("System Version")
                    || s.eq_ignore_ascii_case("System manufacturer")
                {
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

fn chassis_name(code: u8) -> &'static str {
    match code {
        3 => "Desktop",
        4 => "Low Profile Desktop",
        5 => "Pizza Box",
        6 => "Mini Tower",
        7 => "Tower",
        8 => "Portable",
        9 => "Laptop",
        10 => "Notebook",
        11 => "Hand Held",
        14 => "Sub Notebook",
        16 | 17 => "Lunch Box",
        30 => "Tablet",
        31 => "Convertible",
        32 => "Detachable",
        33 => "IoT Gateway",
        34 => "Embedded PC",
        35 => "Mini PC",
        36 => "Stick PC",
        1 | 2 => "Other",
        _ => "Desktop",
    }
}

fn memory_type(code: u8) -> &'static str {
    match code {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x22 => "DDR5",
        0x1E => "LPDDR3",
        0x1F => "LPDDR4",
        0x23 => "LPDDR5",
        _ => "DRAM",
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
            let table = &buf[8..];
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
                let formatted = &table[i..i + len];
                match ty {
                    0 if len >= 9 => {
                        info.bios_vendor = smbios_string(table, i + len, formatted[4]);
                        info.bios_version = smbios_string(table, i + len, formatted[5]);
                        info.bios_date = smbios_string(table, i + len, formatted[8]);
                    }
                    1 if len >= 8 => {
                        info.sys_vendor = smbios_string(table, i + len, formatted[4]);
                        info.sys_product = smbios_string(table, i + len, formatted[5]);
                        info.sys_version = smbios_string(table, i + len, formatted[6]);
                        info.sys_serial = smbios_string(table, i + len, formatted[7]);
                    }
                    2 if len >= 8 => {
                        info.board_vendor = smbios_string(table, i + len, formatted[4]);
                        info.board_product = smbios_string(table, i + len, formatted[5]);
                        info.board_version = smbios_string(table, i + len, formatted[6]);
                    }
                    3 if len >= 6 => {
                        info.chassis = Some(chassis_name(formatted[5] & 0x7F).to_string());
                    }
                    17 if len >= 0x12 => {
                        let size_raw = u16::from_le_bytes([formatted[0x0C], formatted[0x0D]]);
                        let mut bytes = if size_raw == 0xFFFF || size_raw == 0 {
                            0
                        } else if size_raw & 0x8000 != 0 {
                            (size_raw as u64 & 0x7FFF) * 1024
                        } else {
                            size_raw as u64 * 1024 * 1024
                        };
                        if bytes == 0 && len >= 0x20 {
                            let ext = u32::from_le_bytes([
                                formatted[0x1C],
                                formatted[0x1D],
                                formatted[0x1E],
                                formatted[0x1F],
                            ]);
                            bytes = ext as u64 * 1024 * 1024;
                        }
                        if bytes > 0 {
                            let speed = if len >= 0x16 {
                                u16::from_le_bytes([formatted[0x15], formatted[0x16]]) as u32
                            } else {
                                0
                            };
                            let kind = if len > 0x12 {
                                memory_type(formatted[0x12]).to_string()
                            } else {
                                "DRAM".into()
                            };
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
