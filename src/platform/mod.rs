//! OS backends, one folder per OS: `linux/`, `android/`, `macos/`
//! (shared by macOS, iOS, iPadOS and tvOS via `darwin_like`),
//! `windows/`. This module is the single place that selects the
//! backend by `target_os` and exposes the uniform interface the
//! shared code calls: `collect` for module dispatch, the prefetch
//! entry points, and the platform facts used in diagnostics.
//! Adding an OS (the BSDs, illumos, Haiku, Redox) means adding a
//! sibling folder and one selection arm here, not cfg branches
//! across `main` and `modules`.
//!
//! Android reuses the Linux backend (`linux_like` cfg from
//! build.rs) with its own overrides on top; that layering is
//! explicit in `android::collect`.

// Collectors dispatch here only on Android; on other OSes the
// module is compiled for its parser tests.
#[allow(dead_code)]
pub mod android;
#[cfg(target_os = "dragonfly")]
pub mod dragonfly;
#[cfg(target_os = "freebsd")]
pub mod freebsd;
#[cfg(target_os = "haiku")]
pub mod haiku;
#[cfg(target_os = "illumos")]
pub mod illumos;
#[cfg(linux_like)]
pub mod linux;
#[cfg(darwin_like)]
pub mod macos;
#[cfg(target_os = "netbsd")]
pub mod netbsd;
#[cfg(target_os = "openbsd")]
pub mod openbsd;
#[cfg(target_os = "windows")]
pub mod windows;

use crate::modules::CollectContext;
use crate::utils::FastMap;

pub type Collected = Option<(String, FastMap<String, String>)>;

/// Module dispatch for the host OS.
pub fn collect(id: &str, ctx: &CollectContext<'_>) -> Collected {
    #[cfg(darwin_like)]
    {
        macos::collect(id, ctx)
    }
    #[cfg(target_os = "windows")]
    {
        windows::collect(id, ctx)
    }
    #[cfg(target_os = "android")]
    {
        android::collect(id, ctx)
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        linux::collect(id, ctx)
    }
    #[cfg(target_os = "freebsd")]
    {
        freebsd::collect(id, ctx)
    }
    #[cfg(target_os = "netbsd")]
    {
        netbsd::collect(id, ctx)
    }
    #[cfg(target_os = "openbsd")]
    {
        openbsd::collect(id, ctx)
    }
    #[cfg(target_os = "dragonfly")]
    {
        dragonfly::collect(id, ctx)
    }
    #[cfg(target_os = "illumos")]
    {
        illumos::collect(id, ctx)
    }
    #[cfg(target_os = "haiku")]
    {
        haiku::collect(id, ctx)
    }
    #[cfg(not(any(
        linux_like,
        darwin_like,
        target_os = "windows",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    )))]
    {
        let _ = (id, ctx);
        None
    }
}

// ---------------------------------------------------------------------------
// Platform facts for diagnostics and prefetch planning. Constants,
// so callers pay nothing and cfg stays in this file.
// ---------------------------------------------------------------------------

pub const IS_LINUX: bool = cfg!(target_os = "linux");
pub const IS_UNIX: bool = cfg!(unix);
#[allow(dead_code)] // interface completeness for future backends
pub const IS_ANDROID: bool = cfg!(target_os = "android");

/// Reason shown for a Linux-only module on this OS.
pub const LINUX_ONLY_REASON: &str = if cfg!(target_os = "macos") {
    "not available on macOS (Linux only)"
} else if cfg!(target_os = "windows") {
    "not available on Windows (Linux only)"
} else if cfg!(target_os = "android") {
    "not available on Android (Linux only)"
} else if cfg!(target_os = "freebsd") {
    "not available on FreeBSD (Linux only)"
} else if cfg!(target_os = "netbsd") {
    "not available on NetBSD (Linux only)"
} else if cfg!(target_os = "openbsd") {
    "not available on OpenBSD (Linux only)"
} else if cfg!(target_os = "dragonfly") {
    "not available on DragonFly (Linux only)"
} else if cfg!(target_os = "illumos") {
    "not available on illumos (Linux only)"
} else if cfg!(target_os = "haiku") {
    "not available on Haiku (Linux only)"
} else {
    "not available on this OS (Linux only)"
};

/// Reason shown for a Unix-only module on this OS.
pub const UNIX_ONLY_REASON: &str = if cfg!(target_os = "windows") {
    "not available on Windows (Unix only)"
} else {
    "not available on this OS (Unix only)"
};

/// Whether `id` is a known absence on this OS (see
/// `modules::android_unavailable` / `modules::ios_unavailable`);
/// always false where no such list exists. Keeps preset runs
/// (`--all`) from warning about every known absence.
pub fn known_unavailable(id: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        crate::modules::android_unavailable(id)
    }
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        crate::modules::ios_unavailable(id)
    }
    #[cfg(target_os = "freebsd")]
    {
        crate::modules::freebsd_unavailable(id)
    }
    #[cfg(target_os = "netbsd")]
    {
        crate::modules::netbsd_unavailable(id)
    }
    #[cfg(target_os = "openbsd")]
    {
        crate::modules::openbsd_unavailable(id)
    }
    #[cfg(target_os = "dragonfly")]
    {
        crate::modules::dragonfly_unavailable(id)
    }
    #[cfg(target_os = "illumos")]
    {
        crate::modules::illumos_unavailable(id)
    }
    #[cfg(target_os = "haiku")]
    {
        crate::modules::haiku_unavailable(id)
    }
    #[cfg(not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "tvos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    )))]
    {
        let _ = id;
        false
    }
}

/// Reason shown for a known absence on this OS.
pub const KNOWN_UNAVAILABLE_REASON: &str = if cfg!(target_os = "android") {
    "not available on Android: no readable data source for an unprivileged app"
} else if cfg!(any(target_os = "ios", target_os = "tvos")) {
    "not available on iOS/tvOS: no readable data source on this device"
} else if cfg!(target_os = "freebsd") {
    "not available on FreeBSD: no readable data source"
} else if cfg!(target_os = "netbsd") {
    "not available on NetBSD: no readable data source"
} else if cfg!(target_os = "openbsd") {
    "not available on OpenBSD: no readable data source"
} else if cfg!(target_os = "dragonfly") {
    "not available on DragonFly: no readable data source"
} else if cfg!(target_os = "illumos") {
    "not available on illumos: no readable data source"
} else if cfg!(target_os = "haiku") {
    "not available on Haiku: no readable data source"
} else {
    "not available on this OS"
};

/// The title `user_id` variable: the real uid on Unix, `0` on
/// Windows (no uid concept there).
pub fn user_id() -> String {
    #[cfg(unix)]
    {
        unsafe { libc::getuid() }.to_string()
    }
    #[cfg(windows)]
    {
        "0".to_string()
    }
}

// ---------------------------------------------------------------------------
// Prefetch entry points. `PREFETCH_*` says whether spawning a worker
// for the module pays on this OS; where it is false the caller
// collects inline exactly as before the interface existed.
// ---------------------------------------------------------------------------

pub const PREFETCH_WM: bool = cfg!(target_os = "linux");
pub const PREFETCH_USERS: bool = cfg!(linux_like);
pub const PREFETCH_DISK: bool = cfg!(linux_like);
pub const PREFETCH_LOCALIP: bool = cfg!(linux_like);
pub const PREFETCH_DEVENV: bool = cfg!(linux_like);
pub const PREFETCH_CPUCACHE: bool = cfg!(linux_like);
pub const PREFETCH_PHYSICALDISK: bool = cfg!(all(linux_like, not(target_os = "android")));
pub const PREFETCH_GPU: bool = cfg!(linux_like);
pub const PREFETCH_LM: bool = cfg!(target_os = "linux");

pub fn packages() -> Collected {
    #[cfg(darwin_like)]
    {
        macos::packages()
    }
    #[cfg(target_os = "windows")]
    {
        windows::packages()
    }
    #[cfg(target_os = "android")]
    {
        android::packages()
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::system::packages::collect()
    }
    #[cfg(target_os = "freebsd")]
    {
        freebsd::packages()
    }
    #[cfg(target_os = "netbsd")]
    {
        netbsd::packages()
    }
    #[cfg(target_os = "openbsd")]
    {
        openbsd::packages()
    }
    #[cfg(target_os = "dragonfly")]
    {
        dragonfly::packages()
    }
    #[cfg(target_os = "illumos")]
    {
        illumos::packages()
    }
    #[cfg(target_os = "haiku")]
    {
        haiku::packages()
    }
    #[cfg(not(any(
        linux_like,
        darwin_like,
        target_os = "windows",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    )))]
    {
        None
    }
}

pub fn top(workers: usize) -> Collected {
    #[cfg(darwin_like)]
    {
        macos::top(workers)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = workers;
        windows::top()
    }
    // Android /proc is hidepid-scoped to the app's own UID, so a
    // scan there ranks only Termux's own processes and presents
    // the winner as the system top. No honest system-wide top
    // exists for an unprivileged app; the row stays empty (and
    // quiet in --all via known_unavailable).
    #[cfg(target_os = "android")]
    {
        let _ = workers;
        None
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::detail::top::collect_with_budget(workers)
    }
    #[cfg(not(any(
        linux_like,
        darwin_like,
        target_os = "windows",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    )))]
    {
        let _ = workers;
        None
    }
    #[cfg(any(
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "haiku"
    ))]
    {
        let _ = workers;
        None
    }
}

pub fn wm() -> Collected {
    #[cfg(target_os = "linux")]
    {
        crate::modules::visual::wm::collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn users() -> Collected {
    #[cfg(linux_like)]
    {
        crate::modules::system::users::collect()
    }
    #[cfg(not(linux_like))]
    {
        None
    }
}

pub fn disk(
    folders: &[String],
    show_removable: bool,
    show_btrfs_subvolumes: bool,
    age_vars: bool,
) -> Collected {
    #[cfg(target_os = "android")]
    {
        let _ = (show_removable, show_btrfs_subvolumes);
        android::disk_with_options(folders, age_vars)
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::hardware::disk::collect_with_options(
            crate::modules::hardware::disk::DiskOptions {
                folders,
                show_removable,
                show_btrfs_subvolumes,
                age_vars,
            },
        )
    }
    #[cfg(not(linux_like))]
    {
        let _ = (folders, show_removable, show_btrfs_subvolumes, age_vars);
        None
    }
}

pub fn localip() -> Collected {
    #[cfg(linux_like)]
    {
        crate::modules::network::localip::collect()
    }
    #[cfg(not(linux_like))]
    {
        None
    }
}

pub fn devenv() -> Collected {
    #[cfg(linux_like)]
    {
        crate::modules::content::devenv::collect()
    }
    #[cfg(not(linux_like))]
    {
        None
    }
}

pub fn cpucache() -> Collected {
    #[cfg(target_os = "android")]
    {
        android::cpucache()
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::hardware::cpucache::collect()
    }
    #[cfg(not(linux_like))]
    {
        None
    }
}

pub fn physicaldisk() -> Collected {
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::hardware::physicaldisk::collect()
    }
    #[cfg(any(not(linux_like), target_os = "android"))]
    {
        // No readable block-device model source on Android; the
        // inline dispatcher returns None there too.
        None
    }
}

pub fn gpu(hide_integrated: bool, hide_discrete: bool) -> Collected {
    #[cfg(target_os = "android")]
    {
        android::gpu_with_options(hide_integrated, hide_discrete)
    }
    #[cfg(all(linux_like, not(target_os = "android")))]
    {
        crate::modules::hardware::gpu::collect_with_options(hide_integrated, hide_discrete)
    }
    #[cfg(not(linux_like))]
    {
        let _ = (hide_integrated, hide_discrete);
        None
    }
}

pub fn lm() -> Collected {
    #[cfg(target_os = "linux")]
    {
        crate::modules::detail::lm::collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn publicip(primary: &str, fallback: &str, deadline: std::time::Instant) -> Collected {
    #[cfg(unix)]
    {
        crate::modules::network::publicip::collect_with_deadline(primary, fallback, deadline)
    }
    #[cfg(windows)]
    {
        windows::publicip(primary, fallback, deadline)
    }
}

pub fn weather(
    ip: &str,
    host: &str,
    location: &str,
    format: &str,
    imperial: bool,
    deadline: std::time::Instant,
) -> Collected {
    #[cfg(unix)]
    {
        crate::modules::network::weather::collect_with_deadline(
            ip, host, location, format, imperial, deadline,
        )
    }
    #[cfg(windows)]
    {
        windows::weather(ip, host, location, format, imperial, deadline)
    }
}

/// Console window size in cells, where the OS backend knows it
/// (Windows console API; Unix reads the tty size elsewhere).
pub fn console_window_size() -> Option<(usize, usize)> {
    #[cfg(target_os = "windows")]
    {
        windows::console_window_size()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}
