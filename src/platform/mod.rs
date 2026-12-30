//! OS backends. Linux collectors stay in `modules::*`; macOS and
//! Windows are first-class `target_os` backends. Android reuses the
//! Linux collectors (`linux_like` cfg from build.rs) plus the small
//! property/Termux layer in `android`.

// Collectors dispatch here only on Android; on other OSes the
// module is compiled for its parser tests.
#[allow(dead_code)]
pub mod android;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;
