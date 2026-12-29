//! Re-export: the runner lives in `crate::modules::command` so it
//! also compiles on Windows, where `detail` is Unix-only.

pub use crate::modules::command::*;
