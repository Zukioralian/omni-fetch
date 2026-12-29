use crate::utils::FastMap;
#[cfg(target_os = "linux")]
use crate::utils::FastMapExt as _;

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    #[cfg(target_os = "linux")]
    {
        // Ultra fast: read procs from libc sysinfo in 1 syscall (~0.5 us) without scanning /proc
        unsafe {
            let mut info: std::mem::MaybeUninit<libc::sysinfo> = std::mem::MaybeUninit::uninit();
            if crate::utils::raw_sys::sys_sysinfo(info.as_mut_ptr()) == 0 {
                let procs = info.assume_init().procs as u64;
                let mut buf = [0u8; 16];
                let s = crate::utils::u64_to_ascii(procs, &mut buf).to_string();
                let mut vars = FastMap::with_capacity(2);
                vars.insert("count".into(), s.clone());
                vars.insert("threads".into(), s.clone());
                Some((s, vars))
            } else {
                None
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
