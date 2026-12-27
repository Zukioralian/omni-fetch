//! OS backends. Linux collectors stay in `modules::*`; macOS is a
//! first-class `target_os` with sysctl/IOKit/POSIX sources.

#[cfg(target_os = "macos")]
pub mod macos;
