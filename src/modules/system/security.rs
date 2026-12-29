use crate::utils::{FastMap, FastMapExt as _};
use std::path::Path;

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    if Path::new("/sys/fs/selinux").exists() {
        Some(("SELinux".into(), FastMap::new()))
    } else if Path::new("/sys/kernel/security/apparmor").exists() {
        Some(("AppArmor".into(), FastMap::new()))
    } else {
        Some(("None".into(), FastMap::new()))
    }
}
