//! Toolhelp32 process snapshot shared by processes/top/shell/terminal.

#![allow(non_snake_case, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]

use super::ffi::*;
use std::mem::size_of;
use std::path::Path;
use std::sync::OnceLock;

pub(super) struct ProcRow {
    pub pid: u32,
    pub parent: u32,
    pub threads: u32,
    pub exe: String,
}

pub(super) fn process_rows() -> &'static [ProcRow] {
    static CACHE: OnceLock<Vec<ProcRow>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == INVALID_HANDLE {
            return Vec::new();
        }
        let mut entry = ProcessEntry32W {
            size: size_of::<ProcessEntry32W>() as u32,
            usage: 0,
            pid: 0,
            default_heap: 0,
            module_id: 0,
            threads: 0,
            parent_pid: 0,
            pri_class_base: 0,
            flags: 0,
            exe: [0; MAX_PATH],
        };
        let mut rows = Vec::new();
        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                rows.push(ProcRow {
                    pid: entry.pid,
                    parent: entry.parent_pid,
                    threads: entry.threads,
                    exe: from_wide(&entry.exe),
                });
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
        rows
    })
}

pub(super) fn exe_stem(name: &str) -> &str {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
}

pub(super) fn parent_chain() -> Vec<&'static ProcRow> {
    let rows = process_rows();
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut chain = Vec::new();
    let mut pid = self_pid;
    for _ in 0..16 {
        let Some(row) = rows.iter().find(|r| r.pid == pid) else {
            break;
        };
        chain.push(row);
        if row.parent == 0 || row.parent == pid {
            break;
        }
        pid = row.parent;
    }
    chain
}

pub(super) fn working_set(pid: u32) -> Option<u64> {
    type FnGet = unsafe extern "system" fn(Handle, *mut ProcessMemoryCounters, u32) -> i32;
    static API: OnceLock<Option<FnGet>> = OnceLock::new();
    let get = (*API.get_or_init(|| {
        let h = load_lib("psapi.dll")?;
        proc_addr(h, b"GetProcessMemoryInfo\0")
    }))?;
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED, 0, pid) };
    if proc.is_null() {
        return None;
    }
    let mut counters = ProcessMemoryCounters {
        size: size_of::<ProcessMemoryCounters>() as u32,
        page_faults: 0,
        peak_working: 0,
        working: 0,
        quota_peak_paged: 0,
        quota_paged: 0,
        quota_peak_nonpaged: 0,
        quota_nonpaged: 0,
        pagefile: 0,
        peak_pagefile: 0,
    };
    let ok = unsafe { get(proc, &mut counters, counters.size) };
    unsafe {
        let _ = CloseHandle(proc);
    }
    (ok != 0).then_some(counters.working as u64)
}
