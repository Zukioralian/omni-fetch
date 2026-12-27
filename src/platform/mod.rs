//! OS backends. Linux collectors stay in `modules::*`; macOS and
//! Windows are first-class `target_os` backends.

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;
