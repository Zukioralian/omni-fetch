use crate::utils::{FastMap, FastMapExt as _};

// Haiku libroot exports strftime; the libc crate does not bind it.
#[cfg(target_os = "haiku")]
unsafe extern "C" {
    fn strftime(
        buf: *mut libc::c_char,
        max: libc::size_t,
        format: *const libc::c_char,
        tm: *const libc::tm,
    ) -> libc::size_t;
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let tm = libc::localtime(&t);
        if tm.is_null() {
            return None;
        }
        let mut buf = [0u8; 128];
        let fmt = b"%Y-%m-%d %H:%M:%S\0";
        #[cfg(not(target_os = "haiku"))]
        let len = libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            fmt.as_ptr() as *const libc::c_char,
            tm,
        );
        #[cfg(target_os = "haiku")]
        let len = strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            fmt.as_ptr() as *const libc::c_char,
            tm,
        );
        if len == 0 {
            return None;
        }
        let s = String::from_utf8_lossy(&buf[..len]).to_string();
        let mut vars = FastMap::with_capacity(1);
        vars.insert("datetime".into(), s.clone());
        Some((s, vars))
    }
}
