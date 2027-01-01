#![allow(clippy::missing_const_for_thread_local)] // nightly clippy flags const thread_local initializers on Android; stable requires them

mod allocator;
mod cache;
mod completion;
mod config;
mod embedded_text;
mod export;
mod inflate;
mod modules;
mod platform;
mod presets;
mod privacy;
mod refresh;
mod template;
mod tui;
mod ui;
mod utils;

#[global_allocator]
static GLOBAL_ALLOC: allocator::BumpAllocator = allocator::BumpAllocator::new();

use cache::CacheManager;
use config::Config;
use modules::{
    ALL_MODULES, CollectContext, ModuleInfo, ModuleOutput, available_on_host, find_module,
    linux_only, unix_only,
};
use presets::PRESETS;
use template::TemplateEngine;
use ui::renderer::Renderer;
use ui::themes::THEMES;

use crate::utils::{FastMap, FastMapExt as _};
use std::env;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

type Collected = Option<(String, FastMap<String, String>)>;

/// Cached data is either the full record or just the display value when no
/// `[format]` template needs the raw variables.
enum Fetched {
    Full(String, FastMap<String, String>),
    Value(String),
}

enum Prefetched {
    Cached(Fetched),
    Running(JoinHandle<(Collected, Duration)>),
    /// Network module resolved by the stale-while-revalidate plan
    /// without collecting (fresh negative marker, or gated): the
    /// inline path must not fall through to a foreground collect.
    Skipped,
}

impl Prefetched {
    fn spawn(timing: bool, collect: impl FnOnce() -> Collected + Send + 'static) -> Option<Self> {
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || {
                let started = timing.then(Instant::now);
                let result = collect();
                (result, started.map_or(Duration::ZERO, |t| t.elapsed()))
            })
            .ok()
            .map(Self::Running)
    }
}

/// Prefetch candidates in spawn-priority order: local collectors by
/// expected duration (packages scans package databases, top and wm
/// scan /proc, users goes through NSS, disk parses mounts, localip
/// dumps netlink, devenv stats PATH, cpucache/physicaldisk/gpu walk
/// sysfs, lm scans hwmon), then the network pair. Spawning is capped
/// by the core budget, so on few cores only the head of this list
/// runs on workers and the rest stays inline; `lm` sits below the
/// heavier collectors because its whole scan costs less than a
/// thread spawn. `powerprofile` is deliberately absent: it is a
/// single sysfs file read, cheaper inline than a thread spawn; its
/// cache TTL still applies on the inline path.
const PREFETCH_IDS: [&str; 13] = [
    "packages",
    "top",
    "wm",
    "users",
    "disk",
    "localip",
    "devenv",
    "cpucache",
    "physicaldisk",
    "gpu",
    "lm",
    "publicip",
    "weather",
];
/// Local (non-network) prefetch candidates: all but the last two.
const LOCAL_PREFETCH: usize = PREFETCH_IDS.len() - 2;

// Same order as PREFETCH_IDS. Match on the ID once rather than walking
// the priority list for every module (including non-candidates).
fn prefetch_index(id: &str) -> Option<usize> {
    Some(match id {
        "packages" => 0,
        "top" => 1,
        "wm" => 2,
        "users" => 3,
        "disk" => 4,
        "localip" => 5,
        "devenv" => 6,
        "cpucache" => 7,
        "physicaldisk" => 8,
        "gpu" => 9,
        "lm" => 10,
        "publicip" => 11,
        "weather" => 12,
        _ => return None,
    })
}

fn prefetch_slots(ids: &[String]) -> [Option<usize>; PREFETCH_IDS.len()] {
    let mut slots = [None; PREFETCH_IDS.len()];
    for (slot, id) in ids.iter().enumerate() {
        if let Some(i) = prefetch_index(id) {
            // Only the first occurrence consumes a prefetch job. Later
            // duplicates must see the cache state after joining it.
            slots[i].get_or_insert(slot);
        }
    }
    slots
}

struct Prefetch {
    pending: [Option<Prefetched>; PREFETCH_IDS.len()],
    /// Worker budget left for an inline `top` scan after charging the
    /// local prefetch threads actually spawned.
    inline_top_workers: usize,
    /// Network modules to refresh in a detached process after the
    /// collection (stale values were shown, or a cold foreground
    /// attempt failed). Bits from `refresh::module_bit`.
    refresh_mask: u8,
    /// Per-prefetch-slot failure handling for network workers: on a
    /// cold foreground failure, write this `#neg` marker and add
    /// this bit to the refresh mask.
    net_on_failure: [Option<(&'static str, u8)>; PREFETCH_IDS.len()],
    /// `--show-errors` reason for a `Skipped` network slot (gated or
    /// fresh negative marker); `None` unless errors are shown.
    skip_reason: [Option<&'static str>; PREFETCH_IDS.len()],
}

/// How the cache is configured for this run. `--no-cache` and
/// `cache = false` must be distinguishable: only the explicit flag
/// earns the long network deadline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CacheMode {
    Enabled,
    NoCacheFlag,
    DisabledByConfig,
}

/// Stale-while-revalidate plan for one network module. The network
/// never blocks a normal run: a cached value of any age is shown
/// immediately and refreshed in the background; only a cold module
/// (no value at all) waits, and only for the short foreground
/// budget; the long budget is reserved for explicit
/// `--network --no-cache` and for the background refresh itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NetworkPlan {
    /// `[values]` override supplies the value.
    Override,
    /// Cached value within its TTL: show, do nothing.
    Fresh,
    /// Show the stale value, refresh in the background.
    StaleRefresh,
    /// Show the stale value; a recent attempt/failure marker
    /// suppresses another background refresh for now.
    StaleNoRefresh,
    /// No value: collect in the foreground with the short budget.
    /// On failure, record the negative marker and refresh in the
    /// background when `refresh_on_failure` (cache enabled).
    ColdForeground { refresh_on_failure: bool },
    /// No value and a fresh negative marker: skip silently.
    SkipNegative,
    /// Explicit `--network --no-cache`: collect with the long
    /// budget, no cache reads or writes, no background.
    LongForeground,
    /// No `--network` and no fresh cached value: do not collect,
    /// do not show stale, generate no traffic.
    Gated,
}

struct NetworkPlanInput {
    network_enabled: bool,
    cache_mode: CacheMode,
    has_override: bool,
    /// Age of the positive record, if any.
    positive_age: Option<u64>,
    /// Age of the `#neg` failure marker, if any.
    negative_age: Option<u64>,
    /// Age of the `#try` attempt marker, if any.
    attempt_age: Option<u64>,
}

/// Positive TTL for network modules, matching `cache_ttl`.
const NETWORK_TTL_SECS: u64 = 3600;
/// A failed refresh suppresses retries for this long.
const NETWORK_NEGATIVE_SECS: u64 = 60;
/// A spawned refresh suppresses duplicate spawns for this long
/// (the flock is the hard guard; this covers a killed refresh).
const NETWORK_ATTEMPT_SECS: u64 = 30;

fn plan_network(input: NetworkPlanInput) -> NetworkPlan {
    if input.has_override {
        return NetworkPlan::Override;
    }
    if !input.network_enabled {
        // Fresh cache is shown even without --network, as before;
        // stale is not, and no traffic is generated either way.
        return match input.positive_age {
            Some(age) if age <= NETWORK_TTL_SECS => NetworkPlan::Fresh,
            _ => NetworkPlan::Gated,
        };
    }
    match input.cache_mode {
        // Explicit --network --no-cache: the user asked to wait.
        CacheMode::NoCacheFlag => NetworkPlan::LongForeground,
        // cache = false: collect with the short budget, but never
        // write cache records or spawn a background refresh.
        CacheMode::DisabledByConfig => NetworkPlan::ColdForeground {
            refresh_on_failure: false,
        },
        CacheMode::Enabled => match input.positive_age {
            Some(age) if age <= NETWORK_TTL_SECS => NetworkPlan::Fresh,
            Some(_) => {
                let suppressed = input
                    .negative_age
                    .is_some_and(|age| age <= NETWORK_NEGATIVE_SECS)
                    || input
                        .attempt_age
                        .is_some_and(|age| age <= NETWORK_ATTEMPT_SECS);
                if suppressed {
                    NetworkPlan::StaleNoRefresh
                } else {
                    NetworkPlan::StaleRefresh
                }
            }
            None => {
                if input
                    .negative_age
                    .is_some_and(|age| age <= NETWORK_NEGATIVE_SECS)
                {
                    NetworkPlan::SkipNegative
                } else {
                    NetworkPlan::ColdForeground {
                        refresh_on_failure: true,
                    }
                }
            }
        },
    }
}

const NETWORK_GATED_REASON: &str =
    "network module skipped: --network is not set and no fresh cached value exists";
const NETWORK_NEGATIVE_REASON: &str =
    "skipped: a recent network fetch failed (negative cache, 60s); a background refresh will retry";

/// Why a module produced no value, for `--show-errors`. Only built
/// when errors are shown; the default run collects no reasons.
fn empty_module_reason(
    mod_id: &str,
    mod_info: Option<&ModuleInfo>,
    network_enabled: bool,
    media_enabled: bool,
) -> std::borrow::Cow<'static, str> {
    use std::borrow::Cow;
    if mod_info.is_none_or(|module| module.id != mod_id) {
        return Cow::Borrowed("unknown module ID (see --list-modules)");
    }
    if matches!(mod_id, "media" | "player") {
        return Cow::Borrowed(if media_enabled {
            "no value: no MPRIS player found (or it did not answer in time)"
        } else {
            "media module skipped: --media is not set"
        });
    }
    if matches!(mod_id, "publicip" | "weather") {
        return Cow::Borrowed(if network_enabled {
            "no value: the fetch failed or timed out within the network deadline"
        } else {
            NETWORK_GATED_REASON
        });
    }
    if platform::known_unavailable(mod_id) {
        return Cow::Borrowed(platform::KNOWN_UNAVAILABLE_REASON);
    }
    // Hints for the common environment-shaped absences; everything
    // else is a device/source the collector could not find or read.
    Cow::Borrowed(match mod_id {
        id if linux_only(id) && !platform::IS_LINUX => platform::LINUX_ONLY_REASON,
        id if unix_only(id) && !platform::IS_UNIX => platform::UNIX_ONLY_REASON,
        "editor" => "no value: neither $VISUAL nor $EDITOR is set",
        "locale" => "no value: no locale in $LC_ALL/$LC_MESSAGES/$LANG",
        "git" => "no value: not inside a git repository (or git is unavailable)",
        "command" | "custom" => "no value: nothing configured under [format] for this module",
        "quote" => "no value: no quotes source available",
        "disk" => {
            "no value: no mount passed the disk filters (see disk_folders / disk_show_removable)"
        }
        "gpu" => {
            "no value: no GPU found, or every GPU was hidden by gpu_hide_integrated/gpu_hide_discrete"
        }
        _ => "no value: device or data source not present or not readable",
    })
}

/// `--show-errors` reason for a module skipped on a fresh
/// negative-cache entry: the actual absence reason first (on
/// FreeBSD, "not available on FreeBSD" for the known-absence
/// list), with the cache note after it. The cache fact alone
/// hid why the module has no value.
fn negative_cache_reason(
    mod_id: &str,
    mod_info: Option<&ModuleInfo>,
    network_enabled: bool,
    media_enabled: bool,
    ttl_secs: u64,
) -> std::borrow::Cow<'static, str> {
    let reason = empty_module_reason(mod_id, mod_info, network_enabled, media_enabled);
    std::borrow::Cow::Owned(format!(
        "{reason} (negative cache, TTL {ttl_secs}s; --no-cache rechecks now)"
    ))
}

/// The `colors` row value: ANSI blocks only when colour output
/// is actually on. JSON, `--no-color`, `NO_COLOR` and
/// `TERM=dumb` get plain blocks, so no escape leaks into data
/// or a terminal that cannot show it.
fn colors_value(no_color: bool) -> &'static str {
    if no_color {
        "████████████████"
    } else {
        "\x1b[30m██\x1b[31m██\x1b[32m██\x1b[33m██\x1b[34m██\x1b[35m██\x1b[36m██\x1b[37m██\x1b[0m"
    }
}

/// Title user name: the environment first (`USER` and friends),
/// then the passwd entry for the real uid, so an empty
/// environment (`env -i`) still titles `root@host`, not
/// `user@host`. Both sources are external text and sanitised.
fn title_user(env_user: Option<&str>, passwd_name: Option<&str>) -> String {
    for candidate in [env_user, passwd_name].into_iter().flatten() {
        let clean = utils::sanitize_external_text(candidate);
        if !clean.is_empty() {
            return clean;
        }
    }
    "user".to_string()
}

/// Short host name: the part before the first dot.
fn short_host(host: &str) -> &str {
    host.split('.').next().unwrap_or(host)
}

/// Fully qualified name for `short` from `/etc/hosts` content: the
/// first dotted alias on a line that also names the short host.
/// Pure, so the lookup is testable without touching the real file.
fn fqdn_from_hosts(short: &str, hosts: &str) -> Option<String> {
    for line in hosts.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut names = line.split_whitespace();
        let _address = names.next()?;
        let names: Vec<&str> = names.collect();
        if names.contains(&short)
            && let Some(fqdn) = names
                .iter()
                .find(|name| name.contains('.') && short_host(name) == short)
        {
            return Some((*fqdn).to_string());
        }
    }
    None
}

/// FQDN for the title: the configured host name as-is when it is
/// already dotted, else an `/etc/hosts` lookup. No DNS/NSS traffic:
/// a fetch tool must not block on name resolution. Falls back to
/// the host name itself when no qualified name is known.
fn resolve_fqdn(host: &str) -> String {
    if host.contains('.') {
        return host.to_string();
    }
    crate::utils::read_to_string("/etc/hosts")
        .and_then(|hosts| fqdn_from_hosts(host, &hosts))
        .unwrap_or_else(|| host.to_string())
}

/// Full user name from a GECOS field: the part before the first
/// comma, falling back to the login name when empty.
fn gecos_full_name(gecos: Option<&str>, fallback: &str) -> String {
    gecos
        .map(|gecos| gecos.split(',').next().unwrap_or("").trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

#[cfg(target_os = "linux")]
type SharedProcSnapshot =
    std::sync::Arc<std::sync::OnceLock<Option<modules::detail::top::ProcSnapshot>>>;

#[cfg(target_os = "linux")]
fn proc_snapshot_data(
    snapshot: &SharedProcSnapshot,
) -> Option<&modules::detail::top::ProcSnapshot> {
    snapshot
        .get_or_init(|| modules::detail::top::enumerate(std::path::Path::new("/proc")))
        .as_ref()
}

#[cfg(target_os = "linux")]
fn shared_proc_snapshot(ids: &[String], cfg: &Config) -> Option<SharedProcSnapshot> {
    // Duplicates and commands may intentionally observe different process sets.
    let mut processes = false;
    let mut top = false;
    for id in ids {
        match id.as_str() {
            "processes" if !processes => processes = true,
            "top" if !top => top = true,
            "processes" | "top" | "command" => return None,
            _ => {}
        }
    }
    (processes && top && !cfg.values.contains_key("processes") && !cfg.values.contains_key("top"))
        .then(Default::default)
}

fn prefetch(
    #[cfg(target_os = "linux")] proc_snapshot: Option<&SharedProcSnapshot>,
    ids: &[String],
    cfg: &Config,
    cache: &CacheManager,
    network_enabled: bool,
    cache_mode: CacheMode,
    timing: bool,
) -> Prefetch {
    // Extra threads beyond main that the affinity mask affords. Local
    // prefetch threads and top's internal workers share this budget;
    // network threads block on I/O and are not charged against it.
    // 1 core: budget 0, everything inline and top sequential.
    // 2 cores: budget 1, a single local worker by the priority above
    // (packages first) and top gets no internal workers.
    // >= 3 cores: prefetch threads spawn in priority order and top's
    // internal workers take whatever budget remains.
    let budget = utils::local_worker_budget();
    let mut result = Prefetch {
        pending: [const { None }; PREFETCH_IDS.len()],
        inline_top_workers: budget,
        refresh_mask: 0,
        net_on_failure: [None; PREFETCH_IDS.len()],
        skip_reason: [None; PREFETCH_IDS.len()],
    };
    // A configured command can change what subsequent collectors observe.
    if ids.len() < 2
        || (cfg
            .format
            .get("command")
            .is_some_and(|cmd| !cmd.trim().is_empty())
            && ids.iter().any(|id| id == "command"))
    {
        return result;
    }
    // Only overlap modules that are heavy enough to pay for a thread.
    let heavy_selected = ids
        .iter()
        .filter(|id| {
            matches!(
                id.as_str(),
                "top" | "lm" | "packages" | "wm" | "users" | "disk" | "localip" | "devenv"
            )
        })
        .take(2)
        .count();
    let local_work = ids.len() >= 3 || heavy_selected >= 2;

    // First pass: cache hits resolve without a thread or budget;
    // misses record whether they want a spawn.
    let slots = prefetch_slots(ids);
    let mut want_spawn = [false; PREFETCH_IDS.len()];
    for (i, &id) in PREFETCH_IDS.iter().enumerate() {
        let Some(slot) = slots[i] else { continue };
        if cfg.values.contains_key(id) {
            continue;
        }
        if i >= LOCAL_PREFETCH {
            // Network pair: stale-while-revalidate plan instead of a
            // plain TTL hit/miss. A stale value resolves as Cached
            // (shown immediately) and schedules a background refresh;
            // only a cold module spawns a foreground worker, with the
            // short budget (long only for --network --no-cache).
            let fetched_age = if cfg.format.contains_key(id) {
                cache
                    .get_full_any_age_at(Some(slot), id)
                    .map(|(val, raw, age)| (Fetched::Full(val, raw), age))
            } else {
                cache
                    .get_value_any_age_at(Some(slot), id)
                    .map(|(val, age)| (Fetched::Value(val.to_string()), age))
            };
            let plan = plan_network(NetworkPlanInput {
                network_enabled,
                cache_mode,
                has_override: false,
                positive_age: fetched_age.as_ref().map(|(_, age)| *age),
                negative_age: cache.entry_age_at(None, refresh::negative_marker(id)),
                attempt_age: cache.entry_age_at(None, refresh::attempt_marker(id)),
            });
            match plan {
                NetworkPlan::Fresh | NetworkPlan::StaleNoRefresh => {
                    if let Some((fetched, _)) = fetched_age {
                        result.pending[i] = Some(Prefetched::Cached(fetched));
                    }
                }
                NetworkPlan::StaleRefresh => {
                    if let Some((fetched, _)) = fetched_age {
                        result.pending[i] = Some(Prefetched::Cached(fetched));
                        result.refresh_mask |= refresh::module_bit(id);
                    }
                }
                NetworkPlan::SkipNegative | NetworkPlan::Gated => {
                    result.pending[i] = Some(Prefetched::Skipped);
                    if cfg.show_errors {
                        result.skip_reason[i] = Some(match plan {
                            NetworkPlan::Gated => NETWORK_GATED_REASON,
                            _ => NETWORK_NEGATIVE_REASON,
                        });
                    }
                }
                NetworkPlan::ColdForeground { refresh_on_failure } => {
                    want_spawn[i] = true;
                    if refresh_on_failure {
                        result.net_on_failure[i] =
                            Some((refresh::negative_marker(id), refresh::module_bit(id)));
                    }
                }
                NetworkPlan::LongForeground => want_spawn[i] = true,
                NetworkPlan::Override => {}
            }
            continue;
        }
        let ttl = cache_ttl(id);
        // Non-volatile locals (cpucache without a TTL, gpu and
        // physicaldisk with one) are cached on the inline path;
        // check here too or prefetch would bypass that cache and
        // recollect on every run. Volatile disk/top skip it.
        if id == "lm" || ttl.is_some() || !is_volatile(id) {
            // Decode metadata only when a `[format]` template needs
            // the raw variables; otherwise borrow the value.
            let cached = if cfg.format.contains_key(id) {
                cache
                    .get_at(Some(slot), id, ttl)
                    .map(|(val, raw)| Fetched::Full(val, raw))
            } else {
                cache
                    .get_value_at(Some(slot), id, ttl)
                    .map(|val| Fetched::Value(val.to_string()))
            };
            if let Some(entry) = cached {
                result.pending[i] = Some(Prefetched::Cached(entry));
                continue;
            }
        }
        // A fresh negative entry means the collector recently proved
        // the module unavailable; do not spawn a thread to re-prove it.
        if negative_cache_ttl(id).is_some_and(|ttl| cache.negative_fresh_at(Some(slot), id, ttl)) {
            continue;
        }
        // The original trio (packages/top/lm) spawns whenever there
        // is local work to overlap. The expanded candidates only
        // spawn for large selections: on the 11-module default the
        // main thread runs out of inline work before the workers
        // finish, and spawn+join (~50 us each) costs more than the
        // ~100 us collectors hide. Cache hits above still resolve
        // for every candidate regardless.
        want_spawn[i] = local_work && (matches!(id, "packages" | "top" | "lm") || ids.len() >= 20);
    }

    // Top's internal workers are decided before spawning it: planned
    // local spawns (priority order, capped by budget) are charged
    // first, the remainder is top's. If a spawn then fails, a later
    // candidate takes its budget slot, keeping the total charge.
    // One shared deadline per budget class, so publicip and weather
    // together wait at most the budget, not twice it.
    let fg_deadline = Instant::now()
        + Duration::from_millis(
            cfg.network_foreground_timeout_ms
                .min(cfg.network_timeout_ms),
        );
    let long_deadline = Instant::now() + Duration::from_millis(cfg.network_timeout_ms);
    let net_deadline = if cache_mode == CacheMode::NoCacheFlag {
        long_deadline
    } else {
        fg_deadline
    };
    let planned_local = want_spawn[..LOCAL_PREFETCH]
        .iter()
        .filter(|&&want| want)
        .count()
        .min(budget);
    let top_internal_workers = budget - planned_local;
    let mut spawned_local = 0usize;
    for (i, &id) in PREFETCH_IDS.iter().enumerate() {
        if !want_spawn[i] || (i < LOCAL_PREFETCH && spawned_local >= budget) {
            continue;
        }
        // Only volatile collectors can skip metadata unconditionally on a
        // cache miss. Keep full records for all cacheable workers.
        #[cfg(target_os = "linux")]
        let with_vars = !is_volatile(id) || cfg.privacy || cfg.format.contains_key(id);
        let spawned = match id {
            "packages" => Prefetched::spawn(timing, platform::packages),
            "top" => {
                #[cfg(target_os = "linux")]
                let snapshot = proc_snapshot.cloned();
                Prefetched::spawn(timing, move || {
                    #[cfg(target_os = "linux")]
                    {
                        modules::set_collect_needs_vars(with_vars);
                        if let Some(snapshot) = snapshot.as_ref().and_then(proc_snapshot_data) {
                            return modules::detail::top::collect_shared(
                                snapshot,
                                top_internal_workers,
                            );
                        }
                    }
                    platform::top(top_internal_workers)
                })
            }
            // The heavier local collectors: elsewhere PREFETCH_* is
            // false, the spawn is None and the module collects
            // inline exactly as before.
            "wm" => platform::PREFETCH_WM
                .then(|| Prefetched::spawn(timing, platform::wm))
                .flatten(),
            "users" => platform::PREFETCH_USERS
                .then(|| Prefetched::spawn(timing, platform::users))
                .flatten(),
            "disk" => platform::PREFETCH_DISK
                .then(|| {
                    let folders = cfg.disk_folders.clone();
                    let show_removable = cfg.disk_show_removable;
                    let show_btrfs_subvolumes = cfg.disk_show_btrfs_subvolumes;
                    let age_vars = cfg
                        .format
                        .get("disk")
                        .is_some_and(|fmt| fmt.contains("create_time") || fmt.contains("age_days"));
                    Prefetched::spawn(timing, move || {
                        #[cfg(target_os = "linux")]
                        modules::set_collect_needs_vars(with_vars);
                        platform::disk(&folders, show_removable, show_btrfs_subvolumes, age_vars)
                    })
                })
                .flatten(),
            "localip" => platform::PREFETCH_LOCALIP
                .then(|| Prefetched::spawn(timing, platform::localip))
                .flatten(),
            "devenv" => platform::PREFETCH_DEVENV
                .then(|| Prefetched::spawn(timing, platform::devenv))
                .flatten(),
            "cpucache" => platform::PREFETCH_CPUCACHE
                .then(|| Prefetched::spawn(timing, platform::cpucache))
                .flatten(),
            "physicaldisk" => platform::PREFETCH_PHYSICALDISK
                .then(|| Prefetched::spawn(timing, platform::physicaldisk))
                .flatten(),
            "gpu" => platform::PREFETCH_GPU
                .then(|| {
                    let hide_integrated = cfg.gpu_hide_integrated;
                    let hide_discrete = cfg.gpu_hide_discrete;
                    Prefetched::spawn(timing, move || {
                        platform::gpu(hide_integrated, hide_discrete)
                    })
                })
                .flatten(),
            "lm" => platform::PREFETCH_LM
                .then(|| Prefetched::spawn(timing, platform::lm))
                .flatten(),
            "publicip" => {
                let primary = cfg.publicip_host.clone();
                let fallback = cfg.publicip_fallback.clone();
                Prefetched::spawn(timing, move || {
                    platform::publicip(&primary, &fallback, net_deadline)
                })
            }
            "weather" => {
                let ip = cfg.weather_ip.clone();
                let host = cfg.weather_host.clone();
                let location = cfg.weather_location.clone();
                let format = cfg.weather_format.clone();
                let imperial = cfg.weather_imperial;
                Prefetched::spawn(timing, move || {
                    platform::weather(&ip, &host, &location, &format, imperial, net_deadline)
                })
            }
            _ => None,
        };
        if spawned.is_some() {
            if i < LOCAL_PREFETCH {
                spawned_local += 1;
            }
            result.pending[i] = spawned;
        }
    }
    result.inline_top_workers = budget.saturating_sub(spawned_local);
    result
}

fn is_volatile(id: &str) -> bool {
    matches!(
        id,
        "memory" | "swap" | "disk" | "diskio" | "cpuusage" | "loadavg" | "uptime"
            | "processes" | "top" | "netio" | "battery" | "cputemp" | "brightness"
            | "poweradapter" | "datetime" | "wifi" | "media" | "player" | "command"
            | "terminal" | "shell" | "terminalsize" | "terminalfont" | "terminaltheme" | "editor"
            // Purely env-derived: a cached value from a run under a
            // different LANG/LC_* must never be served (cache_ttl None
            // means no expiry, so volatile is the only safe class).
            | "locale"
            // Working-directory / per-run content: git depends on
            // where the process runs and on the checkout state,
            // quote is random per run by design. Caching either as
            // session-static served the first directory's branch
            // (and the same quote) for the whole boot.
            | "git" | "quote"
            // The binary's own version: an upgrade mid-boot must not
            // keep reporting the old release from the session cache.
            | "version"
    )
}

/// Modules whose *absence* is expensive to re-prove (PCI / ICD directory
/// scans) and changes rarely. Their negative result is cached for this
/// many seconds; a package install invalidates it sooner via the cache's
/// package-db mtime check, and `--no-cache` bypasses it entirely.
fn negative_cache_ttl(id: &str) -> Option<u64> {
    match id {
        // PCI / ICD enumeration for hardware that is not there, and
        // hotpluggable peripherals/display: a device plugged in (or a
        // display session started) appears within a minute. These
        // match the positive TTLs in `cache_ttl` where one exists.
        "gpu" | "gpudriver" | "vulkan" | "opengl" | "opencl" | "display" | "resolution"
        | "bluetooth" | "bluetoothradio" | "camera" | "gamepad" | "mouse" | "keyboard"
        // Absence re-proved every run before: DMI board string, a
        // touchpad that is not there, hwmon sensors, container
        // runtimes, GTK font/wallpaper and the audio server. All can
        // appear (hotplug, session start, daemon start), so the same
        // one-minute bound as the peripherals above.
        | "board" | "touchpad" | "lm" | "font" | "wallpaper" | "audioserver" | "monitor"
        | "sound" | "npu" | "physicaldisk" | "btrfs" | "zpool" | "codec" | "wmtheme"
        // Session/visual absence: proving there is no WM costs a
        // /proc scan, theme/icons/cursor/de re-open their candidate
        // files. A graphical session started meanwhile shows up
        // within a minute, like display/resolution above.
        | "wm" | "de" | "theme" | "icons" | "cursor" => {
            Some(60)
        }
        // Matches the positive TTL, like powerprofile below.
        "containers" => Some(30),
        // Matches the positive TTL; a power-profiles daemon started
        // meanwhile shows up within 30 seconds.
        "powerprofile" => Some(30),
        // No packages found. Deliberately much shorter than the
        // positive 900 s TTL: `collect` also returns None for
        // unreadable databases, a different HOME (user flatpak), a
        // custom pacman DBPath, or managers the cache does not track
        // (flatpak/snap/apk/emerge/eopkg installs change no tracked
        // database), so a long negative entry could hide a working
        // setup for 15 minutes. One minute still avoids re-proving
        // absence on every run.
        "packages" => Some(60),
        // TPM presence changes with firmware settings, i.e. across a
        // reboot, which invalidates the cache anyway; the TTL only
        // bounds staleness if a TPM appears some other way.
        "tpm" => Some(300),
        _ => None,
    }
}

fn cache_ttl(id: &str) -> Option<u64> {
    match id {
        "publicip" | "weather" => Some(3600),
        "packages" => Some(900),
        // Toolchains appear/disappear without touching a tracked
        // package database (rustup, nvm, manual installs).
        "devenv" => Some(300),
        // Session/visual state and hotpluggable hardware: a theme
        // switch, a new monitor, an eGPU, a USB disk or a started
        // audio server must show up within a minute, not at the
        // next reboot. Positive entries used to be eternal for
        // several of these while their negative entries expired
        // in 60 s — the asymmetry hid plugged-in hardware forever.
        "theme" | "icons" | "cursor" | "wallpaper" | "wm" | "de" | "wmtheme" | "font"
        | "display" | "resolution" | "displayserver" | "bluetooth" | "bluetoothradio"
        | "gamepad" | "mouse" | "keyboard" | "camera" | "touchpad" | "monitor" | "sound"
        | "audioserver" | "physicaldisk" | "btrfs" | "zpool" => Some(60),
        // PCI-class hardware and sensor/codec stacks: eGPU and
        // driver changes are rare, and these collectors scan sysfs,
        // so five minutes bounds staleness without re-scanning on
        // every run. LSM mode and the EFI boot entry can also
        // change mid-boot.
        "gpu" | "gpudriver" | "npu" | "vulkan" | "opengl" | "opencl" | "codec" | "lm"
        | "security" | "bootmgr" => Some(300),
        "dns" => Some(30),
        "powerprofile" | "localip" | "netadapter" | "containers" | "users" => Some(30),
        // Everything else is boot-static hardware identity (os,
        // kernel, host, board, bios, chassis, tpm, cpu, cpucache,
        // physicalmemory, initsystem): the cache's boot-epoch check
        // already invalidates it across reboots.
        _ => None,
    }
}

/// Split a module list on commas/ASCII whitespace, from raw bytes so
/// non-UTF-8 CLI values cannot panic the way `env::args()` did.
fn module_ids(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    list.split(|b| *b == b',' || b.is_ascii_whitespace())
        .filter(|id| !id.is_empty())
}

/// Timing lines are buffered and written once: `eprintln!` per line
/// cost ~17 write syscalls per module on the unbuffered stderr,
/// which inflated `--all --timing` by over a millisecond and made
/// the stage totals lie. The buffer lives in a thread-local because
/// flush order is module order on the main thread only.
fn print_time(label: &str, elapsed: Duration) {
    use std::fmt::Write as _;
    TIMING_LINES.with(|lines| {
        let _ = writeln!(
            lines.borrow_mut(),
            "{label:<16} {:>8.3} ms",
            elapsed.as_secs_f64() * 1000.0
        );
    });
}

thread_local! {
    static TIMING_LINES: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn flush_timing() {
    TIMING_LINES.with(|lines| {
        let text = std::mem::take(&mut *lines.borrow_mut());
        if !text.is_empty() {
            eprint!("{text}");
        }
    });
}

fn print_help() {
    // Deflated with the completion scripts (see embedded_text);
    // inflated only here, never on the default path.
    print!("{}", embedded_text::text(embedded_text::HELP));
}

/// One module's resolved outcome, held until every earlier slot has
/// resolved so output, cache writes, unavailable warnings and timing
/// lines are all emitted in the original module order even when a
/// prefetched module finishes after later inline modules.
struct Slot<'a> {
    output: Option<ModuleOutput>,
    cache_set: Option<(&'a str, String, FastMap<String, String>)>,
    cache_negative: Option<&'a str>,
    timing: Option<(&'a str, Duration)>,
    unavailable: Option<&'a str>,
    /// `--show-errors` explanation for an empty module, in module
    /// order like everything else a slot carries.
    error: Option<(&'a str, std::borrow::Cow<'static, str>)>,
}

impl Slot<'_> {
    fn empty() -> Self {
        Self {
            output: None,
            cache_set: None,
            cache_negative: None,
            timing: None,
            unavailable: None,
            error: None,
        }
    }

    fn output(output: ModuleOutput) -> Self {
        Self {
            output: Some(output),
            cache_set: None,
            cache_negative: None,
            timing: None,
            unavailable: None,
            error: None,
        }
    }
}

/// A prefetched module still running while inline modules proceed.
/// Joined when inline work runs out — or earlier if a duplicate of the
/// same ID appears, so the duplicate observes exactly the cache state
/// the old join-in-place loop would have left for it.
struct Deferred<'a> {
    index: usize,
    mod_id: &'a str,
    key_label: String,
    mod_info: Option<&'static ModuleInfo>,
    job: JoinHandle<(Collected, Duration)>,
    volatile: bool,
    timing: bool,
    /// Cold network failure handling: `#neg` marker + refresh bit.
    net_on_failure: Option<(&'static str, u8)>,
}

struct Collection<'a> {
    slots: Vec<Option<Slot<'a>>>,
    next_flush: usize,
    output_items: Vec<ModuleOutput>,
    unavailable: Vec<&'a str>,
    errors: Vec<(&'a str, std::borrow::Cow<'static, str>)>,
    distro_id: String,
}

impl<'a> Collection<'a> {
    fn new(module_count: usize) -> Self {
        Self {
            slots: (0..module_count).map(|_| None).collect(),
            next_flush: 0,
            output_items: Vec::with_capacity(module_count),
            unavailable: Vec::new(),
            errors: Vec::new(),
            distro_id: "linux".to_string(),
        }
    }

    /// Emit the longest resolved prefix of slots, in module order.
    fn flush(&mut self, cache: &mut CacheManager, cache_enabled: bool) {
        while self.next_flush < self.slots.len() {
            let Some(slot) = self.slots[self.next_flush].take() else {
                break;
            };
            self.next_flush += 1;
            if cache_enabled {
                if let Some((id, value, raw)) = slot.cache_set {
                    cache.set(id, value, raw);
                }
                if let Some(id) = slot.cache_negative {
                    cache.set_negative(id);
                }
            }
            if let Some((id, elapsed)) = slot.timing {
                print_time(id, elapsed);
            }
            if let Some(output) = slot.output {
                if output.id == "os"
                    && let Some(id) = output.raw_data.get("id")
                {
                    self.distro_id = id.clone();
                }
                self.output_items.push(output);
            }
            if let Some(id) = slot.unavailable
                && !self.unavailable.contains(&id)
            {
                self.unavailable.push(id);
            }
            if let Some((id, reason)) = slot.error
                && !self.errors.iter().any(|(seen, _)| *seen == id)
            {
                self.errors.push((id, reason));
            }
        }
    }

    fn place(
        &mut self,
        index: usize,
        mut slot: Slot<'a>,
        cache: &mut CacheManager,
        cache_enabled: bool,
    ) {
        // Apply the cache write immediately, even if this slot sits
        // behind a deferred worker and cannot flush yet: a duplicate
        // of this module later in the list must hit the overlay (or
        // the negative entry) exactly as it did when collection was
        // strictly in-order, instead of re-collecting. Output,
        // timing and unavailable still flush in module order; cache
        // writes for one id cannot be reordered by this, because a
        // duplicate of a deferred id joins it before collecting.
        if cache_enabled {
            if let Some((id, value, raw)) = slot.cache_set.take() {
                cache.set(id, value, raw);
            }
            if let Some(id) = slot.cache_negative.take() {
                cache.set_negative(id);
            }
        }
        self.slots[index] = Some(slot);
        self.flush(cache, cache_enabled);
    }

    /// Join one deferred worker and flush whatever prefix that unblocks.
    /// A panicked worker resolves as unavailable instead of taking the
    /// process down (note: release builds use panic=abort, so there a
    /// worker panic still aborts; this covers unwind builds/tests).
    #[allow(clippy::too_many_arguments)]
    fn join_deferred(
        &mut self,
        deferred: &mut Vec<Deferred<'a>>,
        position: usize,
        cache: &mut CacheManager,
        cache_enabled: bool,
        network_enabled: bool,
        media_enabled: bool,
        cfg: &Config,
        template_engine: &TemplateEngine,
        refresh_mask: &mut u8,
    ) {
        let job = deferred.remove(position);
        let (result, elapsed) = job.job.join().unwrap_or((None, Duration::ZERO));
        let failed = result.is_none();
        let mut slot = resolve_slot(
            job.mod_id,
            job.mod_info,
            job.key_label,
            result.map(|(val, raw)| Fetched::Full(val, raw)),
            cache_enabled && !job.volatile,
            job.timing.then_some(elapsed),
            network_enabled,
            media_enabled,
            cfg,
            template_engine,
            None,
        );
        if failed && let Some((marker, bit)) = job.net_on_failure {
            slot.cache_negative = Some(marker);
            *refresh_mask |= bit;
        }
        self.place(job.index, slot, cache, cache_enabled);
    }
}

/// Naming modules with `-m` and asking for `--show-errors` is a
/// diagnostic run: recheck the collector instead of answering from
/// the negative cache. Preset and default runs keep the cache, so
/// their speed does not change.
fn should_bypass_negative_cache(explicit_modules: bool, show_errors: bool) -> bool {
    explicit_modules && show_errors
}

/// Turn a collected (or cache-fetched) result into a slot: formatted
/// output or unavailable marker, plus the cache write and timing line
/// to replay at flush time, in module order.
#[allow(clippy::too_many_arguments)]
fn resolve_slot<'a>(
    mod_id: &'a str,
    mod_info: Option<&'static ModuleInfo>,
    key_label: String,
    collected: Option<Fetched>,
    write_cache: bool,
    timing: Option<Duration>,
    network_enabled: bool,
    media_enabled: bool,
    cfg: &Config,
    template_engine: &TemplateEngine,
    // `--show-errors` reason known at the skip site (negative
    // cache, network gating); `None` derives a generic one.
    reason: Option<std::borrow::Cow<'static, str>>,
) -> Slot<'a> {
    let mut slot = Slot {
        output: None,
        cache_set: None,
        cache_negative: None,
        timing: timing.map(|elapsed| (mod_id, elapsed)),
        unavailable: None,
        error: None,
    };
    if write_cache {
        match collected.as_ref() {
            Some(Fetched::Full(val, raw)) if !val.is_empty() => {
                slot.cache_set = Some((mod_id, val.clone(), raw.clone()));
            }
            None if negative_cache_ttl(mod_id).is_some() => {
                slot.cache_negative = Some(mod_id);
            }
            _ => {}
        }
    }
    if let Some(fetched) = collected {
        let (mut raw_val, mut vars) = match fetched {
            Fetched::Full(val, vars) => (val, vars),
            Fetched::Value(val) => (val, FastMap::new()),
        };
        // Privacy masking happens here, after the cache write above
        // captured the real value: the cache always stores real
        // data (a privacy run cannot poison it with masks), and a
        // cached real value is masked on the way out, before any
        // [format] template, table, JSON or export sees it.
        // [values] overrides are user-authored text and are not
        // masked (documented in CONFIG.md).
        if cfg.privacy && !cfg.values.contains_key(mod_id) {
            privacy::mask_module(mod_id, &mut raw_val, &mut vars);
        }
        let formatted_val = if let Some(fmt) = cfg.format.get(mod_id) {
            template_engine.render(fmt, &vars)
        } else {
            raw_val
        };
        slot.output = Some(ModuleOutput {
            id: mod_info.map(|m| m.id).unwrap_or("custom"),
            key: key_label,
            value: formatted_val,
            raw_data: vars,
        });
    } else {
        // Every selected module that produced nothing joins the
        // compact Unavailable summary in ordinary text output, on
        // every OS and in every selection mode. `--show-errors`
        // replaces the summary with a reason per module.
        slot.unavailable = Some(mod_id);
    }
    if slot.output.is_none() && cfg.show_errors {
        // Every requested-but-empty module gets an explanation,
        // including unknown IDs the unavailable warning never
        // covered. Diagnostics go to stderr only; stdout (table,
        // JSON, export) is untouched.
        slot.error = Some((
            mod_id,
            reason.unwrap_or_else(|| {
                empty_module_reason(mod_id, mod_info, network_enabled, media_enabled)
            }),
        ));
    }
    slot
}

/// Escape control characters in a notice before display. A
/// diagnostic can carry text from the config file, and a raw
/// carriage return, newline or tab in the Warnings row breaks
/// the table layout (a raw ESC would reach the terminal). The
/// escaped form stays readable: `\r`, `\n`, `\t`, `\u{1b}`.
fn escape_notice_controls(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Compact rows for ordinary text/export output: one Unavailable
/// row for every selected module that produced nothing, and one
/// Warnings row for non-fatal diagnostics collected during the run.
/// JSON gets neither row; `--show-errors` gets detailed stderr
/// instead. IDs are sorted and deduplicated so `--all` stays one
/// predictable line instead of a wall of warnings.
fn summary_rows(
    unavailable: &[&str],
    dropped: &[String],
    notices: &[String],
    russian: bool,
) -> Vec<ModuleOutput> {
    let mut ids: Vec<&str> = unavailable.to_vec();
    ids.extend(dropped.iter().map(String::as_str));
    ids.sort_unstable();
    ids.dedup();
    let mut rows = Vec::new();
    if !ids.is_empty() {
        rows.push(ModuleOutput {
            id: "unavailable",
            key: if russian {
                "Недоступно"
            } else {
                "Unavailable"
            }
            .to_string(),
            value: ids.join(", "),
            raw_data: FastMap::new(),
        });
    }
    if !notices.is_empty() {
        rows.push(ModuleOutput {
            id: "warnings",
            key: if russian {
                "Предупреждения"
            } else {
                "Warnings"
            }
            .to_string(),
            value: notices
                .iter()
                .map(|notice| escape_notice_controls(notice))
                .collect::<Vec<_>>()
                .join("; "),
            raw_data: FastMap::new(),
        });
    }
    rows
}

/// Add the flag-gated network modules to a preset/config
/// selection (`--network --all` and friends). They belong with
/// the other network rows, after `netio` when the selection has
/// it, not appended past the trailing `break`/`colors` layout
/// rows where they fall off the end of the table. An explicit
/// `-m` list is taken exactly as named and gains nothing.
fn add_network_modules(modules: &mut Vec<String>, network_enabled: bool, preset_or_config: bool) {
    if !network_enabled || !preset_or_config {
        return;
    }
    let mut at = modules
        .iter()
        .position(|id| id == "netio")
        .map_or(modules.len(), |pos| pos + 1);
    for id in ["publicip", "weather"] {
        if modules.iter().any(|module| module == id) {
            continue;
        }
        modules.insert(at, id.to_string());
        at += 1;
    }
}

/// Module selection priority: `-m` > preset modules (CLI `-p`,
/// `--all`/`--fast`, or config `preset`/`fast`, already resolved by
/// the caller) > config `modules`. A settings-only user preset
/// resolves to no module list, so the config list stands. Returns
/// the module IDs and whether the selection was explicit (for
/// unavailable warnings).
fn select_modules(
    modules_arg: Option<Vec<String>>,
    preset_modules: Option<Vec<String>>,
    preset_explicit: bool,
    git_enabled: bool,
    cfg: &mut Config,
) -> (Vec<String>, bool) {
    if let Some(mods) = modules_arg {
        return (mods, true);
    }
    if let Some(mut mods) = preset_modules {
        // `--git` appends to a preset/`--all`/`--fast` selection just
        // as it does to the config list; only an explicit `-m` list
        // above is taken exactly as named.
        if git_enabled && !mods.iter().any(|id| id == "git") {
            mods.push("git".to_string());
        }
        return (mods, preset_explicit);
    }
    if git_enabled && !cfg.modules.iter().any(|id| id == "git") {
        cfg.modules.push("git".to_string());
    }
    let explicit = cfg.modules_explicit || preset_explicit;
    (std::mem::take(&mut cfg.modules), explicit)
}

/// Built-in preset module list by name (`all` / `minimal` for the
/// `--all` / `--fast` aliases, which always mean the built-ins even
/// when a user file shadows the name).
fn builtin_preset_modules(name: &str) -> Option<Vec<String>> {
    presets::find_preset(name).map(|preset| preset.module_ids().map(str::to_string).collect())
}

/// Config diagnostics as run notices. `--show-errors` gets every
/// diagnostic in detail, with its `path:line` location; ordinary
/// output keeps the compact one-line summary (location stripped, so
/// a screenshot does not carry the config path) pointing at
/// `--check-config`.
fn config_notices(
    diagnostics: &[String],
    cfg_path: Option<&std::path::Path>,
    detailed: bool,
) -> Vec<String> {
    if detailed {
        return diagnostics
            .iter()
            .map(|diagnostic| {
                escape_notice_controls(&format!("invalid configuration: {diagnostic}"))
            })
            .collect();
    }
    let Some(first) = diagnostics.first() else {
        return Vec::new();
    };
    let first = match cfg_path {
        Some(path) => first
            .strip_prefix(&format!("{}:", path.display()))
            .map(|rest| {
                // Drop the `line: ` part too.
                rest.split_once(": ").map_or(rest, |(_, message)| message)
            })
            .unwrap_or(first),
        None => first,
    };
    let first = escape_notice_controls(first);
    let more = diagnostics.len() - 1;
    vec![if more > 0 {
        format!("invalid configuration: {first} (and {more} more); run --check-config for details")
    } else {
        format!("invalid configuration: {first}; run --check-config for details")
    }]
}

/// Long options that take no value. `--config-schema` is the hidden
/// alias of `--print-config-schema`.
const BOOL_LONG_FLAGS: &[&str] = &[
    "--help",
    "--version",
    "--list-modules",
    "--list-presets",
    "--list-logos",
    "--list-themes",
    "--gen-config-force",
    "--logo-mini",
    "--logo-top",
    "--border",
    "--nerd",
    "--nerd-only",
    "--json",
    "--no-color",
    "--privacy",
    "--no-privacy",
    "--timing",
    "--no-cache",
    "--show-errors",
    "--fast",
    "--all",
    "--check-config",
    "--print-config-schema",
    "--config-schema",
    "--network",
    "--media",
    "--git",
];
/// Long options that require a value (`--flag value` or `--flag=value`).
const VALUE_LONG_FLAGS: &[&str] = &[
    "--completion",
    "--logo",
    "--logo-file",
    "--image",
    "--image-cols",
    "--image-rows",
    "--image-protocol",
    "--border-title",
    "--key-language",
    "--export",
    "--theme",
    "--gradient",
    "--preset",
    "--modules",
    "--exclude",
    "--quotes-file",
    "--config",
];

fn cli_error(message: String) -> String {
    format!("omni-fetch: {message} (see --help)")
}

/// Validate the values whose legal set is known at parse time, so a
/// typo is an error instead of a silently ignored flag. The supplied
/// value is never echoed: it may be a path or other private text.
fn validate_cli_value(flag: &str, value: &std::ffi::OsStr) -> Result<(), String> {
    if value.is_empty() {
        return Err(cli_error(format!("{flag} requires a non-empty value")));
    }
    let text = value.to_string_lossy();
    let invalid = match flag {
        "--completion" => (!matches!(
            text.to_ascii_lowercase().as_str(),
            "bash" | "zsh" | "fish" | "powershell" | "pwsh"
        ))
        .then_some("must be bash, zsh, fish, or powershell"),
        "--border-title" => (!matches!(
            text.to_ascii_lowercase().as_str(),
            "left" | "center" | "right"
        ))
        .then_some("must be left, center, or right"),
        "--theme" => crate::ui::themes::find_theme(&text)
            .is_none()
            .then_some("unknown theme (see --list-themes)"),
        "--gradient" => crate::ui::themes::find_gradient(&text)
            .is_none()
            .then_some("unknown gradient"),
        // A path is a logo file (loaded and checked after the
        // config, so privacy scrubbing applies to the error); a
        // bare name must resolve to a real logo or a keyword, not
        // silently draw the generic art.
        "--logo" => (!matches!(
            text.to_ascii_lowercase().as_str(),
            "auto" | "none" | "mini" | "top"
        ) && !text.contains('/')
            && !text.contains('\\')
            && !text.ends_with(".txt")
            && !crate::ui::logos::logo_exists(&text))
        .then_some("unknown logo (see --list-logos)"),
        "--modules" | "--exclude" => module_ids(text.as_bytes())
            .next()
            .is_none()
            .then_some("requires a list of module IDs"),
        _ => None,
    };
    match invalid {
        // A reason with its own pointer (`--list-themes`) does not
        // get the generic `(see --help)` on top of it.
        Some(why) if why.contains("(see ") => Err(format!("omni-fetch: {flag}: {why}")),
        Some(why) => Err(cli_error(format!("{flag}: {why}"))),
        None => Ok(()),
    }
}

/// Normalize argv into the plain `--flag value` token stream the main
/// loop consumes, rejecting anything it would otherwise silently
/// ignore: unknown options, missing values, `--flag=value` on a
/// boolean flag, and positional arguments (there are none). Short
/// boolean flags may bundle (`-ja`); a short value flag takes the
/// rest of its token (`-mos`, `-m=os`) or the next argument. A
/// separate value may not start with `-` (use `--flag=-value` for a
/// value that does), so `--theme --json` reports the missing theme
/// instead of swallowing the next flag. `--gen-config` keeps its
/// optional target: a following non-flag argument (or `-`, or the
/// force flag, as historically) is its target.
fn normalize_cli_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Vec<std::ffi::OsString>, String> {
    use std::ffi::OsString;
    let mut input = args.into_iter().peekable();
    let mut out: Vec<OsString> = Vec::new();
    let mut gen_config_seen = false;
    // Flag names only, never values: a value that happens to
    // read `--json` must not count as the flag.
    let mut seen_flags: Vec<String> = Vec::new();
    // Take the value for `flag`: the `=value` part when present,
    // otherwise the next argument, which must exist and not look
    // like another option.
    macro_rules! take_value {
        ($flag:expr, $inline:expr) => {{
            let flag: &str = $flag;
            let value = match $inline {
                Some(value) => OsString::from(value),
                None => match input.next() {
                    Some(value)
                        if !(value.len() > 1
                            && value.to_string_lossy().starts_with('-')) =>
                    {
                        value
                    }
                    _ => {
                        return Err(cli_error(format!(
                            "{flag} requires a value (use {flag}=<value> for a value starting with '-')"
                        )));
                    }
                },
            };
            validate_cli_value(flag, &value)?;
            seen_flags.push(flag.to_string());
            out.push(OsString::from(flag));
            out.push(value);
        }};
    }
    while let Some(arg) = input.next() {
        let text = arg.to_string_lossy().into_owned();
        // `--gen-config` is a standalone mode: only its optional
        // target and `--gen-config-force` may accompany it, in any
        // order. Anything else would be silently ignored by the
        // generator, so reject the combination instead.
        if gen_config_seen && text != "--gen-config-force" {
            return Err(cli_error(
                "--gen-config cannot be combined with other options".to_string(),
            ));
        }
        if text == "--" {
            return Err(cli_error(
                "unexpected positional argument (omni-fetch takes no positional arguments)"
                    .to_string(),
            ));
        }
        if let Some(long) = text.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (format!("--{name}"), Some(value.to_string())),
                None => (text.clone(), None),
            };
            if BOOL_LONG_FLAGS.contains(&name.as_str()) {
                if inline.is_some() {
                    return Err(cli_error(format!("{name} does not take a value")));
                }
                seen_flags.push(name.clone());
                out.push(OsString::from(name));
            } else if VALUE_LONG_FLAGS.contains(&name.as_str()) {
                take_value!(&name.clone(), inline);
            } else if name == "--gen-config" {
                if out.iter().any(|seen| seen != "--gen-config-force") {
                    return Err(cli_error(
                        "--gen-config cannot be combined with other options".to_string(),
                    ));
                }
                gen_config_seen = true;
                out.push(OsString::from("--gen-config"));
                if let Some(target) = inline {
                    if target.is_empty() {
                        return Err(cli_error(
                            "--gen-config requires a non-empty path".to_string(),
                        ));
                    }
                    out.push(OsString::from(target));
                } else if let Some(next) = input.peek() {
                    let next = next.to_string_lossy();
                    if next == "-" || !next.starts_with('-') {
                        out.push(input.next().expect("peeked argument"));
                    }
                }
            } else {
                return Err(cli_error(format!("unknown option '{name}'")));
            }
            continue;
        }
        if text.len() > 1 && text.starts_with('-') {
            // Short flags, possibly bundled. Bytes, not chars: a
            // non-ASCII token is an unknown option, not a panic.
            let bytes = text.as_bytes();
            let mut i = 1;
            while i < bytes.len() {
                let short = bytes[i] as char;
                let (flag, takes_value) = match short {
                    'h' => ("--help", false),
                    'V' => ("--version", false),
                    'j' => ("--json", false),
                    'T' => ("--timing", false),
                    'f' => ("--fast", false),
                    'a' => ("--all", false),
                    'l' => ("--logo", true),
                    'i' => ("--image", true),
                    't' => ("--theme", true),
                    'p' => ("--preset", true),
                    'm' => ("--modules", true),
                    'c' => ("--config", true),
                    _ => {
                        return Err(cli_error(format!("unknown option '-{short}'")));
                    }
                };
                if takes_value {
                    let rest = &text[i + 1..];
                    let inline = if rest.is_empty() {
                        None
                    } else {
                        Some(rest.strip_prefix('=').unwrap_or(rest).to_string())
                    };
                    take_value!(flag, inline);
                    i = bytes.len();
                } else {
                    seen_flags.push(flag.to_string());
                    out.push(std::ffi::OsString::from(flag));
                    i += 1;
                }
            }
            continue;
        }
        return Err(cli_error(
            "unexpected positional argument (omni-fetch takes no positional arguments)".to_string(),
        ));
    }
    // The force flag only modifies the generator; on its own it
    // would be silently ignored by a normal run.
    if !gen_config_seen && out.iter().any(|seen| seen == "--gen-config-force") {
        return Err(cli_error(
            "--gen-config-force requires --gen-config".to_string(),
        ));
    }
    // JSON output has no border and is not an export file: an
    // explicit --border/--border-title/--export next to --json
    // would be silently ignored, so reject the combination.
    // Layout keys in the config stay legal with --json; they
    // describe the text output the config also serves.
    if seen_flags.iter().any(|seen| seen == "--json") {
        for flag in ["--border", "--border-title", "--export"] {
            if seen_flags.iter().any(|seen| seen == flag) {
                return Err(cli_error(format!(
                    "--json cannot be combined with {flag}"
                )));
            }
        }
    }
    Ok(out)
}

/// Write an export file, creating missing parent directories.
/// When a parent component already exists as a plain file,
/// `create_dir_all` reports that as "File exists" on NetBSD,
/// which reads like the export target itself is in the way.
/// Name the blocking component instead.
fn write_export_file(target: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        for ancestor in parent.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            match std::fs::metadata(ancestor) {
                Ok(meta) if !meta.is_dir() => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotADirectory,
                        format!("{} is not a directory", ancestor.display()),
                    ));
                }
                Ok(_) => break,
                Err(_) => continue,
            }
        }
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(target, content)
}

fn main() {
    // args_os + byte comparison: `env::args()` panics on non-UTF-8
    // arguments. Flag names match on bytes; values convert lossily
    // where a String is required and stay OsString for paths.
    let mut args = env::args_os();
    let _ = args.next(); // program name
    let first_arg = args.next();
    // Detached network refresh (spawned by a normal --network run):
    // handled before any other parsing, never renders, never spawns
    // another refresh.
    if first_arg
        .as_ref()
        .is_some_and(|arg| arg == std::ffi::OsStr::new(refresh::REFRESH_FLAG))
    {
        let rest: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        std::process::exit(refresh::run(&rest));
    }
    let args = match normalize_cli_args(first_arg.into_iter().chain(args)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let mut args = args.into_iter();

    let mut custom_config: Option<PathBuf> = None;
    let mut custom_logo: Option<String> = None;
    let mut logo_file_arg: Option<PathBuf> = None;
    let mut logo_mini = false;
    let mut logo_top = false;
    let mut border = false;
    let mut border_title_align: Option<String> = None;
    let mut nerd = false;
    let mut nerd_only = false;
    let mut key_language_arg: Option<config::KeyLanguage> = None;
    let mut json_mode = false;
    let mut no_color = false;
    let mut timing = false;
    let mut no_cache = false;
    let mut show_errors = false;
    let mut theme_arg: Option<String> = None;
    let mut gradient_arg: Option<String> = None;
    let mut fast_mode = false;
    let mut all_mode = false;
    let mut preset_arg: Option<String> = None;
    let mut modules_arg: Option<Vec<String>> = None;
    let mut excluded = Vec::new();
    let mut check_config = false;
    let mut network_enabled = false;
    let mut media_enabled = false;
    let mut git_enabled = false;
    let mut quotes_file: Option<PathBuf> = None;
    let mut image_arg: Option<PathBuf> = None;
    let mut image_cols_arg: Option<usize> = None;
    let mut image_rows_arg: Option<usize> = None;
    let mut image_protocol_arg: Option<crate::ui::image::ProtocolChoice> = None;
    let mut export_target: Option<PathBuf> = None;
    let mut gen_config_force = false;
    let mut privacy_arg: Option<bool> = None;

    while let Some(arg_os) = args.next() {
        let arg = arg_os.to_string_lossy();
        match arg.as_bytes() {
            b"-h" | b"--help" => {
                print_help();
                return;
            }
            b"-V" | b"--version" => {
                println!("omni-fetch {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            b"--list-modules" => {
                // push_str assembly: writeln! formatting per module
                // cost several microseconds over the spawn floor.
                let mut out = String::with_capacity(ALL_MODULES.len() * 68);
                for m in ALL_MODULES {
                    out.push_str(m.id);
                    for _ in m.id.len()..16 {
                        out.push(' ');
                    }
                    out.push_str(" [");
                    out.push_str(m.category.name());
                    out.push_str("] - ");
                    out.push_str(m.description);
                    if !platform::IS_LINUX && linux_only(m.id) {
                        out.push_str(" [Linux only]");
                    } else if !platform::IS_UNIX && unix_only(m.id) {
                        out.push_str(" [Unix only]");
                    }
                    out.push('\n');
                }
                print!("{out}");
                return;
            }
            b"--list-presets" => {
                use std::fmt::Write as _;
                // The one place besides an explicit `-p` that looks
                // at the user presets directory.
                let user = presets::list_user_presets(&presets::user_preset_dirs());
                let width = PRESETS
                    .iter()
                    .map(|p| p.name.len())
                    .chain(user.iter().map(|p| p.name.len()))
                    .max()
                    .unwrap_or(14)
                    .max(14);
                let mut out = String::with_capacity(1024);
                let _ = writeln!(
                    out,
                    "{:<width$} {:<8} {:<18} Description",
                    "Preset", "Modules", "Source"
                );
                let _ = writeln!(out, "{:-<width$} {:-<8} {:-<18} {:-<30}", "", "", "", "");
                for p in PRESETS {
                    let shadowed = user.iter().any(|u| u.name.eq_ignore_ascii_case(p.name));
                    let source = if shadowed {
                        "built-in (shadowed)"
                    } else {
                        "built-in"
                    };
                    let _ = writeln!(
                        out,
                        "{:<width$} {:<8} {:<18} {}",
                        p.name,
                        p.module_count(),
                        source,
                        p.description
                    );
                }
                for p in &user {
                    let count = p
                        .module_count
                        .map(|count| count.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let description = match (&p.error, &p.description) {
                        (Some(error), _) => format!("invalid: {error}"),
                        (None, Some(description)) => description.clone(),
                        (None, None) => p.path.display().to_string(),
                    };
                    let _ = writeln!(
                        out,
                        "{:<width$} {:<8} {:<18} {}",
                        p.name, count, "user", description
                    );
                }
                print!("{out}");
                return;
            }
            b"--list-logos" => {
                let mut out = String::with_capacity(5632);
                for (stem, mini) in crate::ui::logos::list_logos() {
                    out.push_str(stem);
                    out.push_str(if mini { " (mini)\n" } else { "\n" });
                }
                print!("{out}");
                return;
            }
            b"--list-themes" => {
                let mut out = String::with_capacity(THEMES.len() * 16);
                for t in THEMES {
                    out.push_str(t.name);
                    out.push('\n');
                }
                print!("{out}");
                return;
            }
            b"--completion" => {
                // normalize_cli_args guarantees a valid shell value.
                let sh = args
                    .next()
                    .expect("completion value")
                    .to_string_lossy()
                    .into_owned();
                print!("{}", completion::generate_completion(&sh));
                return;
            }
            b"--gen-config-force" => gen_config_force = true,
            b"--gen-config" => {
                // The optional next argument is the target; the force
                // flag may appear before or after it (normalize_cli_args
                // rejects any other combination). The target stays an
                // OsString so non-UTF-8 paths write where pointed.
                let mut target = PathBuf::from("~/.config/omni-fetch/config.toml");
                let mut force = gen_config_force;
                for arg in args.by_ref() {
                    if arg == "--gen-config-force" {
                        force = true;
                    } else {
                        target = PathBuf::from(arg);
                    }
                }
                std::process::exit(tui::run_generator(&target, force));
            }
            b"--logo" => {
                custom_logo = Some(
                    args.next()
                        .expect("logo value")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            b"--logo-file" => {
                let Some(val) = args
                    .next()
                    .filter(|a| !a.to_string_lossy().starts_with('-'))
                else {
                    eprintln!("omni-fetch: --logo-file requires a path");
                    std::process::exit(2);
                };
                logo_file_arg = Some(PathBuf::from(val));
            }
            b"--logo-mini" => logo_mini = true,
            b"--logo-top" => logo_top = true,
            b"-i" | b"--image" => {
                let Some(val) = args
                    .next()
                    .filter(|a| !a.to_string_lossy().starts_with('-'))
                else {
                    eprintln!("omni-fetch: --image requires a path");
                    std::process::exit(2);
                };
                image_arg = Some(PathBuf::from(val));
            }
            b"--image-cols" | b"--image-rows" => {
                let is_cols = arg.as_bytes() == b"--image-cols";
                let (flag, max) = if is_cols {
                    ("--image-cols", crate::ui::image::MAX_COLS)
                } else {
                    ("--image-rows", crate::ui::image::MAX_ROWS)
                };
                let size = args
                    .next()
                    .and_then(|val| val.to_str().and_then(|s| s.parse::<usize>().ok()))
                    .filter(|n| (1..=max).contains(n));
                let Some(size) = size else {
                    eprintln!("omni-fetch: {flag} requires an integer in 1..={max}");
                    std::process::exit(2);
                };
                if is_cols {
                    image_cols_arg = Some(size);
                } else {
                    image_rows_arg = Some(size);
                }
            }
            b"--image-protocol" => {
                let choice = args
                    .next()
                    .and_then(|val| val.to_str().map(str::to_owned))
                    .and_then(|s| crate::ui::image::ProtocolChoice::parse(&s));
                let Some(choice) = choice else {
                    eprintln!(
                        "omni-fetch: --image-protocol must be auto, kitty, iterm2, sixel, chafa, or none"
                    );
                    std::process::exit(2);
                };
                image_protocol_arg = Some(choice);
            }
            b"--border" => border = true,
            b"--border-title" => {
                border_title_align = Some(
                    args.next()
                        .expect("border-title value")
                        .to_string_lossy()
                        .to_ascii_lowercase(),
                );
            }
            b"--nerd" => nerd = true,
            b"--nerd-only" => nerd_only = true,
            b"--key-language" => {
                let language = args
                    .next()
                    .and_then(|val| val.to_str().map(str::to_owned))
                    .and_then(|text| config::KeyLanguage::parse(&text));
                let Some(language) = language else {
                    eprintln!("omni-fetch: --key-language must be en, ru, or auto");
                    std::process::exit(2);
                };
                key_language_arg = Some(language);
            }
            b"-j" | b"--json" => json_mode = true,
            b"--export" => {
                export_target = Some(PathBuf::from(args.next().expect("export value")));
            }
            b"--no-color" => no_color = true,
            b"--privacy" => privacy_arg = Some(true),
            b"--no-privacy" => privacy_arg = Some(false),
            b"-T" | b"--timing" => timing = true,
            b"--no-cache" => no_cache = true,
            b"--show-errors" => show_errors = true,
            b"--theme" => {
                theme_arg = Some(
                    args.next()
                        .expect("theme value")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            b"--gradient" => {
                gradient_arg = Some(
                    args.next()
                        .expect("gradient value")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            b"-f" | b"--fast" => fast_mode = true,
            b"-a" | b"--all" => all_mode = true,
            b"--preset" => {
                preset_arg = Some(
                    args.next()
                        .expect("preset value")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            b"--modules" => {
                let val = args.next().expect("modules value");
                let val = val.to_string_lossy();
                modules_arg = Some(
                    module_ids(val.as_bytes())
                        .map(|id| String::from_utf8_lossy(id).to_ascii_lowercase())
                        .collect(),
                );
            }
            b"--exclude" => {
                let Some(list) = args
                    .next()
                    .filter(|a| !a.to_string_lossy().starts_with('-'))
                else {
                    eprintln!("omni-fetch: --exclude requires a list of module IDs");
                    std::process::exit(2);
                };
                let list = list.to_string_lossy();
                let mut ids = module_ids(list.as_bytes()).peekable();
                if ids.peek().is_none() {
                    eprintln!("omni-fetch: --exclude requires a list of module IDs");
                    std::process::exit(2);
                }
                for id in ids {
                    let id = String::from_utf8_lossy(id);
                    let Some(module) = find_module(&id) else {
                        eprintln!("omni-fetch: --exclude: unknown module ID (see --list-modules)");
                        std::process::exit(2);
                    };
                    excluded.push(module.id);
                }
            }
            b"--check-config" => check_config = true,
            b"--print-config-schema" | b"--config-schema" => {
                print!("{}", config::config_schema());
                return;
            }
            b"--network" => network_enabled = true,
            b"--media" => media_enabled = true,
            b"--git" => git_enabled = true,
            b"--quotes-file" => {
                quotes_file = Some(PathBuf::from(args.next().expect("quotes-file value")));
            }
            b"-c" | b"--config" => {
                let Some(val) = args
                    .next()
                    .filter(|a| !a.to_string_lossy().starts_with('-'))
                else {
                    eprintln!("omni-fetch: --config requires a path");
                    std::process::exit(2);
                };
                custom_config = Some(PathBuf::from(val));
            }
            // normalize_cli_args rejects unknown options and
            // positionals before this loop, so nothing else can
            // arrive here; fail loudly rather than silently if the
            // two ever drift apart.
            _ => {
                eprintln!("omni-fetch: unknown option (see --help)");
                std::process::exit(2);
            }
        }
    }

    if check_config {
        let outcome = config::check_config(custom_config.as_deref());
        let scrub = |text: &str| {
            if privacy_arg == Some(true) {
                privacy::scrub_diagnostic(text)
            } else {
                text.to_string()
            }
        };
        // Always name the file that was actually checked (or say
        // honestly that defaults apply), whatever the outcome;
        // warnings/errors and exit codes are unchanged.
        match &outcome.config_path {
            Some(path) => println!("Config file: {}", scrub(&path.display().to_string())),
            None => println!("Config file: none (no config file found; built-in defaults)"),
        }
        for warning in &outcome.warnings {
            eprintln!("{}", scrub(warning));
        }
        if outcome.errors.is_empty() {
            if let Some(message) = outcome.message {
                println!("{message}");
            }
        } else {
            for error in &outcome.errors {
                eprintln!("{}", scrub(error));
            }
            std::process::exit(1);
        }
        return;
    }

    let clock = || timing.then(Instant::now);
    let started = clock();
    // Non-fatal diagnostics for this run. Ordinary text/export
    // output shows them as one Warnings row; JSON omits them and
    // `--show-errors` prints them in detail on stderr.
    let mut notices: Vec<String> = Vec::new();

    // Load config. An explicit --config that cannot be read is an error;
    // invalid values inside a readable config warn once and fall back.
    let (mut cfg, cfg_path) = match Config::load(custom_config.as_deref()) {
        Ok(loaded) => loaded,
        Err(message) => {
            if privacy_arg == Some(true) {
                eprintln!("{}", privacy::scrub_diagnostic(&message));
            } else {
                eprintln!("{message}");
            }
            std::process::exit(2);
        }
    };
    // Config diagnostic notices are built after preset resolution
    // and CLI overrides below, when `show_errors`/`privacy` are
    // final: detailed under --show-errors, one compact line else.
    // Image logo: CLI beats config, like every other override. The
    // file itself is only touched at render time, and only for a
    // colour tty table (see below).
    let image_from_cli = image_arg.is_some();
    if image_cols_arg.is_some() {
        cfg.image_cols = image_cols_arg;
    }
    if image_rows_arg.is_some() {
        cfg.image_rows = image_rows_arg;
    }
    if let Some(choice) = image_protocol_arg {
        cfg.image_protocol = choice;
    }

    // Resolve the requested preset, if any. Only an explicit
    // request touches the user presets directory: `-p` (whose file
    // settings apply even alongside `-m`, which then only overrides
    // the module list) or `preset =` in the config. `--all` /
    // `--fast` always mean the built-ins, so they stay an escape
    // hatch when a user file shadows `all` / `minimal`. Priority:
    // CLI `-p` > `--all` > `--fast` > config `preset` > config
    // `fast` > config `modules`.
    let mut preset_modules: Option<Vec<String>> = None;
    let mut preset_explicit = false;
    let mut preset_files: Vec<PathBuf> = Vec::new();
    if let Some(name) = preset_arg.as_deref() {
        match presets::apply_preset(&mut cfg, name) {
            Ok(applied) => {
                preset_modules = applied.modules;
                preset_files = applied.files;
                preset_explicit = true;
            }
            Err(presets::PresetError::NotFound(name)) => {
                let message = format!(
                    "omni-fetch: unknown preset `{name}` \
                     (no built-in and no user preset file; see --list-presets)"
                );
                if privacy_arg.unwrap_or(cfg.privacy) {
                    eprintln!("{}", privacy::scrub_diagnostic(&message));
                } else {
                    eprintln!("{message}");
                }
                std::process::exit(2);
            }
            Err(presets::PresetError::Invalid(message)) => {
                if privacy_arg.unwrap_or(cfg.privacy) {
                    eprintln!("{}", privacy::scrub_diagnostic(&message));
                } else {
                    eprintln!("{message}");
                }
                std::process::exit(2);
            }
        }
    } else if all_mode {
        preset_modules = builtin_preset_modules("all");
        preset_explicit = true;
    } else if fast_mode {
        preset_modules = builtin_preset_modules("minimal");
        preset_explicit = true;
    } else if modules_arg.is_none() {
        if let Some(name) = cfg.preset.clone() {
            // Config-sourced preset: soft failure, like other config
            // problems — warn and fall back to the config module list.
            match presets::apply_preset(&mut cfg, &name) {
                Ok(applied) => {
                    preset_modules = applied.modules;
                    preset_files = applied.files;
                    preset_explicit = true;
                }
                Err(presets::PresetError::NotFound(name)) => {
                    notices.push(format!(
                        "unknown preset `{name}` in config; ignoring it (see --list-presets)"
                    ));
                }
                Err(presets::PresetError::Invalid(message)) => {
                    notices.push(format!("{message}; ignoring the preset"));
                }
            }
        } else if cfg.fast {
            preset_modules = builtin_preset_modules("minimal");
            preset_explicit = true;
        }
    }

    // Apply CLI overrides (after any preset overlay, so flags win)
    // A logo file named on the command line (`--logo-file`, or
    // `--logo <path>`) is validated hard below; one from the config
    // or a preset keeps the soft warn-and-fallback at render time.
    let custom_logo_is_path = custom_logo
        .as_deref()
        .is_some_and(|logo| logo.contains('/') || logo.contains('\\') || logo.ends_with(".txt"));
    let logo_file_flag = if logo_file_arg.is_some() {
        "--logo-file"
    } else {
        "--logo"
    };
    let logo_file_explicit = logo_file_arg.is_some() || custom_logo_is_path;
    let mut cli_custom_logo: Option<crate::ui::logos::Logo> = None;
    if let Some(l) = custom_logo {
        // Keywords are matched exactly downstream; distro IDs are
        // normalised by the logo loader itself.
        cfg.logo = if matches!(
            l.to_ascii_lowercase().as_str(),
            "auto" | "none" | "mini" | "top"
        ) {
            l.to_ascii_lowercase()
        } else {
            l
        };
    }
    if logo_mini {
        cfg.logo = "mini".to_string();
    }
    // `--logo-file` (or `--logo <path>` with a slash / .txt suffix)
    // beats the config file and a `logo = none`/`mini` from it: the
    // user named the art for this run.
    let logo_is_path =
        cfg.logo.contains('/') || cfg.logo.contains('\\') || cfg.logo.ends_with(".txt");
    let logo_file_from_cli = logo_file_arg.is_some() || logo_is_path;
    if let Some(path) = logo_file_arg {
        cfg.logo_file = Some(path.to_string_lossy().into_owned());
    } else if logo_is_path {
        cfg.logo_file = Some(cfg.logo.clone());
        cfg.logo = "auto".to_string();
    }
    if logo_file_from_cli && matches!(cfg.logo.as_str(), "none" | "mini") {
        cfg.logo = "auto".to_string();
    }
    if border {
        cfg.border = true;
    }
    if let Some(al) = border_title_align {
        cfg.border_title_align = al;
    }
    if no_color {
        cfg.color = false;
    }
    if let Some(privacy) = privacy_arg {
        cfg.privacy = privacy;
    }

    // Explicit `--logo-file` / `--logo <path>` / `--image` /
    // `--quotes-file` files are
    // checked now, before collecting anything, and a bad one is an
    // error (exit 2, like an unknown `--logo` name) in every output
    // mode. Rendering alone cannot be trusted with this: a pipe,
    // JSON or an export skips or suppresses the image, and a bad
    // logo file only became a notice row, so a typo'd path used to
    // exit 0 with an empty stderr. Config-sourced files keep the
    // soft fallback at render time.
    let fail_explicit_file = |flag: &str, message: String| -> ! {
        let message = format!("omni-fetch: {flag}: {message}");
        if cfg.privacy {
            eprintln!("{}", privacy::scrub_diagnostic(&message));
        } else {
            eprintln!("{message}");
        }
        std::process::exit(2);
    };
    if logo_file_explicit && let Some(path) = cfg.logo_file.as_deref() {
        match crate::ui::logos::load_logo_file(std::path::Path::new(path)) {
            Ok(logo) => cli_custom_logo = Some(logo),
            Err(err) => fail_explicit_file(logo_file_flag, err),
        }
    }
    if let Some(path) = image_arg.as_deref()
        && let Err(err) = crate::ui::image::validate_image_file(path, cfg.image_protocol)
    {
        fail_explicit_file("--image", err.to_string());
    }
    if let Some(path) = quotes_file.as_deref()
        && let Err(err) = crate::modules::content::quote::validate_quotes_file(path)
    {
        fail_explicit_file("--quotes-file", err);
    }

    // Size rendering ([units]) is process-wide: modules and the
    // template engine format through utils::format_bytes. Set it
    // once, after preset overlay and CLI overrides, before cache
    // lookups and prefetch workers collect anything. The cache
    // fingerprint covers the config and preset files, so changing
    // [units] invalidates cached formatted values.
    crate::utils::set_size_units(crate::utils::SizeUnits {
        si: cfg.units_si,
        ndigits: cfg.units_ndigits,
        space_before_unit: cfg.units_space_before_unit,
    });
    if show_errors {
        // CLI wins over `show_errors = false` in the config.
        cfg.show_errors = true;
    }
    if let Some(language) = key_language_arg {
        cfg.key_language = language;
    }
    notices.extend(config_notices(
        &cfg.diagnostics,
        cfg_path.as_deref(),
        cfg.show_errors,
    ));

    // Select module set: -m > resolved preset > config modules.
    let use_config_or_preset = modules_arg.is_none();
    let explicit_modules = modules_arg.is_some();
    let bypass_negative_cache = should_bypass_negative_cache(explicit_modules, cfg.show_errors);
    let (mut modules_to_run, _explicit_selection) = select_modules(
        modules_arg,
        preset_modules,
        preset_explicit,
        git_enabled,
        &mut cfg,
    );
    add_network_modules(&mut modules_to_run, network_enabled, use_config_or_preset);
    if media_enabled && use_config_or_preset {
        for id in ["media", "player"] {
            if !modules_to_run.iter().any(|module| module == id) {
                modules_to_run.push(id.to_string());
            }
        }
    }
    if !excluded.is_empty() {
        modules_to_run.retain(|id| !excluded.iter().any(|skip| id.eq_ignore_ascii_case(skip)));
    }
    // Linux-only / Unix-only collectors have no source on this OS.
    // Drop them before prefetch/cache so `--all` does not print an
    // empty row, a JSON field, or a generic "device not present" error.
    let dropped_unavailable: Vec<String> = modules_to_run
        .iter()
        .filter(|id| !available_on_host(id) && !cfg.values.contains_key(id.as_str()))
        .cloned()
        .collect();
    if !dropped_unavailable.is_empty() {
        modules_to_run.retain(|id| available_on_host(id) || cfg.values.contains_key(id.as_str()));
        if cfg.show_errors {
            for id in &dropped_unavailable {
                let line = format!(
                    "omni-fetch: module '{id}': {}",
                    empty_module_reason(id, find_module(id), network_enabled, media_enabled)
                );
                if cfg.privacy {
                    eprintln!("{}", privacy::scrub_diagnostic(&line));
                } else {
                    eprintln!("{line}");
                }
            }
        }
    }
    let cache_mode = if no_cache {
        CacheMode::NoCacheFlag
    } else if !cfg.cache {
        CacheMode::DisabledByConfig
    } else {
        CacheMode::Enabled
    };
    let cache_enabled = cache_mode == CacheMode::Enabled
        && modules_to_run
            .iter()
            .any(|id| !is_volatile(id) && !cfg.values.contains_key(id.as_str()));
    let cache_started = clock();
    // No metadata is decoded at load; lookups decode it lazily only
    // for modules with a `[format]` template (and `os`), so there is
    // no meta-id set to build here, cache enabled or not.
    let config_files: Vec<_> = if cache_enabled {
        cfg_path
            .iter()
            .chain(&preset_files)
            .map(PathBuf::as_path)
            .collect()
    } else {
        Vec::new()
    };
    let mut cache = CacheManager::new_for_modules_with_files(
        cache_enabled,
        &config_files,
        Some(&modules_to_run),
    );
    let collection_started = clock();

    #[cfg(target_os = "linux")]
    let proc_snapshot = shared_proc_snapshot(&modules_to_run, &cfg);

    let Prefetch {
        mut pending,
        inline_top_workers,
        refresh_mask: prefetch_refresh_mask,
        net_on_failure,
        skip_reason: prefetch_skip_reason,
    } = prefetch(
        #[cfg(target_os = "linux")]
        proc_snapshot.as_ref(),
        &modules_to_run,
        &cfg,
        &cache,
        network_enabled,
        cache_mode,
        timing,
    );
    let mut refresh_mask = prefetch_refresh_mask;
    let template_engine = TemplateEngine::new(cfg.bar_width, &cfg.bar_fill, &cfg.bar_empty)
        .with_bar_options(cfg.bar_yellow_at, cfg.bar_red_at, cfg.bar_mono, cfg.privacy);

    let ctx = CollectContext {
        is_network_enabled: network_enabled,
        is_media_enabled: media_enabled,
        media_timeout_ms: cfg.media_timeout_ms,
        values_override: &cfg.values,
        weather_ip: &cfg.weather_ip,
        weather_host: &cfg.weather_host,
        weather_location: &cfg.weather_location,
        weather_format: &cfg.weather_format,
        weather_imperial: cfg.weather_imperial,
        publicip_host: &cfg.publicip_host,
        publicip_fallback: &cfg.publicip_fallback,
        quotes_file: quotes_file.as_deref().and_then(|p| p.to_str()),
        top_workers: inline_top_workers,
        network_deadline: Instant::now()
            + Duration::from_millis(if cache_mode == CacheMode::NoCacheFlag {
                cfg.network_timeout_ms
            } else {
                cfg.network_foreground_timeout_ms
                    .min(cfg.network_timeout_ms)
            }),
        disk_folders: &cfg.disk_folders,
        disk_show_removable: cfg.disk_show_removable,
        disk_show_btrfs_subvolumes: cfg.disk_show_btrfs_subvolumes,
        // The OS-age variables cost one statx; only a template that
        // actually references them pays for it.
        disk_age_vars: cfg
            .format
            .get("disk")
            .is_some_and(|fmt| fmt.contains("create_time") || fmt.contains("age_days")),
        gpu_hide_integrated: cfg.gpu_hide_integrated,
        gpu_hide_discrete: cfg.gpu_hide_discrete,
    };

    let mut input_devices: Option<Option<String>> = None;

    // Key label language, resolved once. JSON keeps the historical
    // (English / [keys] / nerd) names byte for byte: it is a data
    // format, not a display, so `key_language` never reaches it.
    let key_labels_ru = !json_mode && cfg.key_language.is_ru();

    // Defer-join: a Running prefetch slot is parked in `deferred` and
    // inline modules keep collecting; deferred workers are joined, in
    // original order, once inline work runs out (or when a duplicate
    // of their ID shows up). Slots flush in module order, so output,
    // cache writes, unavailable and timings keep their old ordering.
    let mut collection = Collection::new(modules_to_run.len());
    let mut deferred: Vec<Deferred> = Vec::new();

    for (index, mod_id) in modules_to_run.iter().enumerate() {
        let mod_id = mod_id.as_str();
        let start_time = clock();
        let mod_info = find_module(mod_id);

        // Duplicate of a still-running prefetch: join it now so this
        // occurrence sees the same cache state as the old in-place
        // join left (fresh cache hit for packages/lm/network, fresh
        // re-collect for volatile top or with cache disabled).
        if let Some(position) = deferred.iter().position(|job| job.mod_id == mod_id) {
            // Join in order up to and including the duplicate's first
            // occurrence: joining it alone would leave its cache write
            // stuck behind an earlier deferred slot at flush time.
            for _ in 0..=position {
                collection.join_deferred(
                    &mut deferred,
                    0,
                    &mut cache,
                    cache_enabled,
                    network_enabled,
                    media_enabled,
                    &cfg,
                    &template_engine,
                    &mut refresh_mask,
                );
            }
        }

        // [keys] wins over the translation; nerd icons are kept.
        let key_label = if let Some(k) = cfg.keys.get(mod_id) {
            k.clone()
        } else if nerd_only {
            mod_info.map(|m| m.nerd_icon).unwrap_or("").to_string()
        } else if nerd {
            if let Some(m) = mod_info {
                format!(
                    "{} {}",
                    m.nerd_icon,
                    modules::key_labels::default_key(m, key_labels_ru)
                )
            } else {
                mod_id.to_string()
            }
        } else {
            mod_info
                .map(|m| modules::key_labels::default_key(m, key_labels_ru))
                .unwrap_or(mod_id)
                .to_string()
        };

        // Handle layout modules
        if mod_id == "break" {
            collection.place(
                index,
                Slot::output(ModuleOutput {
                    id: "break",
                    key: String::new(),
                    value: String::new(),
                    raw_data: FastMap::new(),
                }),
                &mut cache,
                cache_enabled,
            );
            continue;
        } else if mod_id == "separator" {
            collection.place(
                index,
                Slot::output(ModuleOutput {
                    id: "separator",
                    key: String::new(),
                    value: "─".repeat(24),
                    raw_data: FastMap::new(),
                }),
                &mut cache,
                cache_enabled,
            );
            continue;
        } else if mod_id == "colors" {
            let color_blocks = colors_value(
                json_mode
                    || !cfg.color
                    || utils::env_present(c"NO_COLOR")
                    || utils::env_trimmed_str(c"TERM") == Some("dumb"),
            );
            collection.place(
                index,
                Slot::output(ModuleOutput {
                    id: "colors",
                    key: key_label,
                    value: color_blocks.to_string(),
                    raw_data: FastMap::new(),
                }),
                &mut cache,
                cache_enabled,
            );
            continue;
        } else if mod_id == "title" {
            let env_user = utils::env_trimmed_str(c"USER")
                .or_else(|| utils::env_trimmed_str(c"USERNAME"))
                .or_else(|| utils::env_trimmed_str(c"LOGNAME"));
            let user = title_user(
                env_user,
                env_user
                    .is_none()
                    .then(|| utils::passwd_entry().name.as_deref())
                    .flatten(),
            );
            let host = utils::uname_nodename()
                .map(str::to_owned)
                .or_else(|| utils::read_first_line("/etc/hostname"))
                .unwrap_or_else(|| "localhost".to_string());
            let fmt = cfg.format.get("title");
            // The FQDN lookup (/etc/hosts) runs only when actually
            // requested: by `title_fqdn`, or by a template naming
            // the variable. The passwd snapshot above is shared
            // with users/shell and only paid when the environment
            // names no user.
            let fqdn = if cfg.title_fqdn || fmt.is_some_and(|fmt| fmt.contains("fqdn")) {
                resolve_fqdn(&host)
            } else {
                host.clone()
            };
            let host_display = if cfg.title_fqdn { &fqdn } else { &host };
            // Vars exist for [format] templates and privacy masking;
            // the plain default title needs none of them.
            let mut vars = FastMap::new();
            if fmt.is_some() || cfg.privacy {
                vars.insert("user".to_string(), user.clone());
                vars.insert("username".to_string(), user.clone());
                vars.insert("short".to_string(), user.clone());
                vars.insert("host".to_string(), host_display.clone());
                vars.insert("hostname".to_string(), host_display.clone());
                vars.insert("short_host".to_string(), short_host(&host).to_string());
                vars.insert("fqdn".to_string(), fqdn.clone());
            }
            if fmt.is_some() {
                vars.insert("user_id".to_string(), platform::user_id());
                if fmt.is_some_and(|fmt| fmt.contains("full_user_name")) {
                    vars.insert(
                        "full_user_name".to_string(),
                        gecos_full_name(utils::passwd_entry().gecos.as_deref(), &user),
                    );
                }
            }
            if cfg.privacy {
                let mut masked = format!("{user}@{host}");
                privacy::mask_module("title", &mut masked, &mut vars);
            }
            let title_text = if let Some(fmt) = fmt {
                template_engine.render(fmt, &vars)
            } else if cfg.privacy {
                format!("{}@{}", privacy::MASK, privacy::MASK)
            } else {
                format!("{}@{}", user, host_display)
            };
            collection.place(
                index,
                Slot::output(ModuleOutput {
                    id: "title",
                    key: String::new(),
                    value: title_text,
                    raw_data: vars,
                }),
                &mut cache,
                cache_enabled,
            );
            continue;
        } else if mod_id == "custom" || mod_id == "command" {
            let spec = if mod_id == "custom" {
                cfg.format
                    .get(mod_id)
                    .or_else(|| cfg.values.get(mod_id))
                    .cloned()
                    .unwrap_or_default()
            } else {
                cfg.format.get(mod_id).cloned().unwrap_or_default()
            };
            if spec.trim().is_empty() {
                let mut slot = Slot::empty();
                // Unconfigured custom/command placeholders are part
                // of --all, not missing hardware. Only naming one
                // with -m earns a place in the summary.
                if explicit_modules {
                    slot.unavailable = Some(mod_id);
                }
                if cfg.show_errors {
                    slot.error = Some((
                        mod_id,
                        empty_module_reason(mod_id, mod_info, network_enabled, media_enabled),
                    ));
                }
                collection.place(index, slot, &mut cache, cache_enabled);
                continue;
            }
            let mut vars = FastMap::new();
            let value = if mod_id == "custom" {
                template_engine.render(&spec, &vars)
            } else {
                crate::modules::command::run_command(
                    &spec,
                    Duration::from_millis(cfg.command_timeout_ms),
                )
                .unwrap_or_default()
            };
            if value.trim().is_empty() {
                // Configured, but produced nothing (whitespace-only
                // output, non-zero exit with no stdout, timeout):
                // no empty `Command:` row, same empty slot as an
                // unconfigured placeholder.
                let mut slot = Slot::empty();
                if explicit_modules {
                    slot.unavailable = Some(mod_id);
                }
                if cfg.show_errors {
                    slot.error = Some((
                        mod_id,
                        std::borrow::Cow::Borrowed(if mod_id == "command" {
                            "no value: command produced no output"
                        } else {
                            "no value: custom text is empty"
                        }),
                    ));
                }
                slot.timing = start_time.map(|st| (mod_id, st.elapsed()));
                collection.place(index, slot, &mut cache, cache_enabled);
                continue;
            }
            vars.insert("val".to_string(), value.clone());
            vars.insert("value".to_string(), value.clone());
            let mut slot = Slot::output(ModuleOutput {
                id: if mod_id == "custom" {
                    "custom"
                } else {
                    "command"
                },
                key: key_label,
                value,
                raw_data: vars,
            });
            slot.timing = start_time.map(|st| (mod_id, st.elapsed()));
            collection.place(index, slot, &mut cache, cache_enabled);
            continue;
        }

        // Check cache first (volatile metrics are always fresh; slow ones use the
        // session cache, with the TTLs from AGENTS.md for network and packages).
        let volatile = is_volatile(mod_id);
        let needs_vars = mod_id == "os" || cfg.format.contains_key(mod_id);
        // Volatile modules are never cached, so the default table can
        // skip template variables. Cacheable collectors still fill them
        // on a miss: the cache stores metadata for later `[format]` /
        // privacy runs. Privacy also needs vars to scrub secrets.
        // With the cache off, non-volatile vars would be collected
        // only to be thrown away (no template, no cache store).
        let collect_vars = needs_vars || (!volatile && cache_enabled) || cfg.privacy;
        let prefetch_idx = prefetch_index(mod_id);
        let job = prefetch_idx.and_then(|i| pending[i].take());
        let (collected, worker_time, cache_miss, net_failure, reason) = match job {
            Some(Prefetched::Cached(fetched)) => {
                (Some(fetched), Some(Duration::ZERO), false, None, None)
            }
            Some(Prefetched::Skipped) => (
                None,
                Some(Duration::ZERO),
                false,
                None,
                prefetch_idx
                    .and_then(|i| prefetch_skip_reason[i])
                    .map(std::borrow::Cow::Borrowed),
            ),
            Some(Prefetched::Running(job)) => {
                deferred.push(Deferred {
                    index,
                    mod_id,
                    key_label,
                    mod_info,
                    job,
                    volatile,
                    timing,
                    net_on_failure: prefetch_idx.and_then(|i| net_on_failure[i]),
                });
                continue;
            }
            None if volatile => {
                modules::set_collect_needs_vars(collect_vars);
                let mut collect = || {
                    modules::collect_module_data_with_input_devices(
                        mod_id,
                        &ctx,
                        &mut input_devices,
                    )
                };
                #[cfg(target_os = "linux")]
                let shared = matches!(mod_id, "processes" | "top")
                    .then(|| proc_snapshot.as_ref().and_then(proc_snapshot_data))
                    .flatten();
                #[cfg(target_os = "linux")]
                let collected = match shared {
                    Some(snapshot) if mod_id == "processes" => {
                        modules::system::processes::from_count(snapshot.numeric_entries)
                    }
                    Some(snapshot) => {
                        modules::detail::top::collect_shared(snapshot, ctx.top_workers)
                    }
                    None => collect(),
                };
                #[cfg(not(target_os = "linux"))]
                let collected = collect();
                let result = collected.map(|(val, raw)| Fetched::Full(val, raw));
                modules::set_collect_needs_vars(true);
                (result, None, false, None, None)
            }
            // Network module without a prefetch job (single-module
            // run, `command` present, duplicate, spawn failure):
            // the same stale-while-revalidate plan, inline.
            None if matches!(mod_id, "publicip" | "weather")
                && !cfg.values.contains_key(mod_id) =>
            {
                let fetched_age = if needs_vars {
                    cache
                        .get_full_any_age_at(Some(index), mod_id)
                        .map(|(val, raw, age)| (Fetched::Full(val, raw), age))
                } else {
                    cache
                        .get_value_any_age_at(Some(index), mod_id)
                        .map(|(val, age)| (Fetched::Value(val.to_string()), age))
                };
                let plan = plan_network(NetworkPlanInput {
                    network_enabled,
                    cache_mode,
                    has_override: false,
                    positive_age: fetched_age.as_ref().map(|(_, age)| *age),
                    negative_age: cache.entry_age_at(None, refresh::negative_marker(mod_id)),
                    attempt_age: cache.entry_age_at(None, refresh::attempt_marker(mod_id)),
                });
                match plan {
                    NetworkPlan::Fresh | NetworkPlan::StaleNoRefresh => (
                        fetched_age.map(|(fetched, _)| fetched),
                        None,
                        false,
                        None,
                        None,
                    ),
                    NetworkPlan::StaleRefresh => {
                        refresh_mask |= refresh::module_bit(mod_id);
                        (
                            fetched_age.map(|(fetched, _)| fetched),
                            None,
                            false,
                            None,
                            None,
                        )
                    }
                    NetworkPlan::SkipNegative | NetworkPlan::Gated => {
                        let reason = cfg.show_errors.then_some({
                            std::borrow::Cow::Borrowed(match plan {
                                NetworkPlan::Gated => NETWORK_GATED_REASON,
                                _ => NETWORK_NEGATIVE_REASON,
                            })
                        });
                        (None, None, false, None, reason)
                    }
                    NetworkPlan::ColdForeground { refresh_on_failure } => {
                        modules::set_collect_needs_vars(collect_vars);
                        let result = modules::collect_module_data_with_input_devices(
                            mod_id,
                            &ctx,
                            &mut input_devices,
                        )
                        .map(|(val, raw)| Fetched::Full(val, raw));
                        modules::set_collect_needs_vars(true);
                        let failure = refresh_on_failure.then(|| {
                            (
                                refresh::negative_marker(mod_id),
                                refresh::module_bit(mod_id),
                            )
                        });
                        (result, None, true, failure, None)
                    }
                    NetworkPlan::LongForeground => {
                        modules::set_collect_needs_vars(collect_vars);
                        let result = modules::collect_module_data_with_input_devices(
                            mod_id,
                            &ctx,
                            &mut input_devices,
                        )
                        .map(|(val, raw)| Fetched::Full(val, raw));
                        modules::set_collect_needs_vars(true);
                        (result, None, false, None, None)
                    }
                    NetworkPlan::Override => unreachable!(),
                }
            }
            None => {
                // Only clone the metadata map when a template (or the `os`
                // module's distro id) actually needs it.
                let cached = if needs_vars {
                    let ttl = cache_ttl(mod_id);
                    #[cfg(target_os = "linux")]
                    let full = if mod_id == "os" && !cfg.privacy && !cfg.format.contains_key(mod_id)
                    {
                        cache.get_os_for_logo(Some(index), ttl)
                    } else {
                        cache.get_at(Some(index), mod_id, ttl)
                    };
                    #[cfg(not(target_os = "linux"))]
                    let full = cache.get_at(Some(index), mod_id, ttl);
                    full.map(|(val, raw)| Fetched::Full(val, raw))
                } else {
                    cache
                        .get_value_at(Some(index), mod_id, cache_ttl(mod_id))
                        .map(|val| Fetched::Value(val.to_string()))
                };
                match cached {
                    Some(entry) => (Some(entry), None, false, None, None),
                    None if !bypass_negative_cache
                        && negative_cache_ttl(mod_id).is_some_and(|ttl| {
                            cache.negative_fresh_at(Some(index), mod_id, ttl)
                        }) =>
                    {
                        let reason = cfg.show_errors.then(|| {
                            negative_cache_reason(
                                mod_id,
                                mod_info,
                                network_enabled,
                                media_enabled,
                                negative_cache_ttl(mod_id).unwrap_or(0),
                            )
                        });
                        (None, None, false, None, reason)
                    }
                    None => {
                        modules::set_collect_needs_vars(collect_vars);
                        let result = modules::collect_module_data_with_input_devices(
                            mod_id,
                            &ctx,
                            &mut input_devices,
                        )
                        .map(|(val, raw)| Fetched::Full(val, raw));
                        modules::set_collect_needs_vars(true);
                        (result, None, true, None, None)
                    }
                }
            }
        };
        let elapsed = start_time.map(|st| worker_time.unwrap_or_else(|| st.elapsed()));
        let mut slot = resolve_slot(
            mod_id,
            mod_info,
            key_label,
            collected,
            cache_enabled && cache_miss,
            elapsed,
            network_enabled,
            media_enabled,
            &cfg,
            &template_engine,
            reason,
        );
        if slot.output.is_none()
            && let Some((marker, bit)) = net_failure
        {
            slot.cache_negative = Some(marker);
            refresh_mask |= bit;
        }
        collection.place(index, slot, &mut cache, cache_enabled);
    }

    // Inline work is done: join deferred workers in original order.
    while !deferred.is_empty() {
        collection.join_deferred(
            &mut deferred,
            0,
            &mut cache,
            cache_enabled,
            network_enabled,
            media_enabled,
            &cfg,
            &template_engine,
            &mut refresh_mask,
        );
    }
    let Collection {
        mut output_items,
        unavailable,
        errors,
        distro_id,
        ..
    } = collection;

    let collection_finished = clock();
    if timing {
        flush_timing();
    }
    // Stale-while-revalidate: claim per-module refresh locks, stamp
    // the attempt markers, save, then spawn the detached refresh.
    // All workers have joined by now, so the fork is safe; the
    // refresh runs parallel to rendering and outlives this process.
    let mut claimed_mask = 0u8;
    let mut lock_fds: Vec<i32> = Vec::new();
    if refresh_mask != 0 && cache_enabled {
        for id in ["publicip", "weather"] {
            if refresh_mask & refresh::module_bit(id) != 0
                && let Some(fd) = cache::claim_refresh_lock(id)
            {
                claimed_mask |= refresh::module_bit(id);
                lock_fds.push(fd);
                cache.set_negative(refresh::attempt_marker(id));
            }
        }
    }
    cache.save();
    if claimed_mask != 0 {
        refresh::spawn_detached(
            claimed_mask,
            cfg_path.as_deref(),
            &preset_files,
            cfg.network_timeout_ms,
            &lock_fds,
        );
        for fd in lock_fds {
            unsafe { libc::close(fd) };
        }
    }
    let cache_saved = clock();

    let render_started = clock();
    let mut renderer = Renderer::new(&cfg, theme_arg.as_deref(), gradient_arg.as_deref());
    renderer.logo_top = logo_top;
    // Custom ASCII logo: read once, only when configured. An
    // explicit CLI file was already loaded (and validated) above;
    // a config-sourced bad file warns and falls back to the distro
    // art instead of failing the run. `logo = none` from the config
    // still hides it (a CLI `--logo-file` already reset that
    // above); an image logo, when prepared below, takes the same
    // slot and wins on a colour tty.
    if cli_custom_logo.is_some() {
        renderer.custom_logo = cli_custom_logo;
    } else {
        let reads_custom_logo = cfg.show_errors
            || if cfg!(target_os = "linux") {
                !json_mode || export_target.is_some()
            } else {
                !json_mode && export_target.is_none()
            };
        if reads_custom_logo
            && cfg.logo != "none"
            && let Some(path) = cfg.logo_file.as_deref()
        {
            match crate::ui::logos::load_logo_file(std::path::Path::new(path)) {
                Ok(logo) => renderer.custom_logo = Some(logo),
                Err(err) => notices.push(format!("{err}; using the distro logo")),
            }
        }
    }
    renderer.nerd_only = nerd_only;

    // Terminal width for the narrow-terminal logo downgrade and
    // `disable_linewrap` clipping: one TIOCGWINSZ ioctl, and only
    // when the plain table may show an ASCII logo or clipping was
    // requested. JSON, export, `logo = none` and a border-suppressed
    // side logo never pay for it; a pipe answers ENOTTY and skips the
    // narrow-terminal downgrade (oversized logos still downgrade).
    let top_logo = logo_top || cfg.logo == "top";
    let ascii_logo_may_show = (cfg.logo != "none" || image_from_cli) && (!cfg.border || top_logo);
    if export_target.is_none() && !json_mode && (cfg.disable_linewrap || ascii_logo_may_show) {
        renderer.terminal_width = ui::renderer::terminal_width();
    }

    // Image logo, only for the plain table on a colour tty: JSON and
    // export never see image escapes, and neither do pipes or
    // NO_COLOR runs. The layout rules mirror the ASCII logo (a side
    // logo is suppressed by the border, `logo = none` hides a config
    // image; an explicit `--image` overrides `logo = none`). When no
    // image is configured this whole block is one `is_none` check:
    // no env lookups, no isatty, no file reads on the default path.
    let image_path = image_arg
        .as_deref()
        .or_else(|| cfg.image.as_deref().map(std::path::Path::new));
    if let Some(path) = image_path {
        let top = logo_top || cfg.logo == "top";
        let layout_shows_logo = (!cfg.border || top) && (cfg.logo != "none" || image_from_cli);
        if export_target.is_none() && !json_mode && layout_shows_logo {
            match crate::ui::image::prepare(
                path,
                cfg.image_cols,
                cfg.image_rows,
                cfg.image_protocol,
                crate::ui::image::stdout_is_tty(),
                renderer.no_color,
            ) {
                Ok(image) => renderer.image = image,
                Err(err) => {
                    notices.push(format!("{err}; using the ASCII logo"));
                }
            }
        }
    }

    if cfg.show_errors {
        // Detailed diagnostics are the point of this flag: one
        // reason per empty module, plus every non-fatal notice.
        for (id, reason) in &errors {
            let line = format!("omni-fetch: module '{id}': {reason}");
            if cfg.privacy {
                eprintln!("{}", privacy::scrub_diagnostic(&line));
            } else {
                eprintln!("{line}");
            }
        }
        for notice in &notices {
            if cfg.privacy {
                eprintln!("omni-fetch: warning: {}", privacy::scrub_diagnostic(notice));
            } else {
                eprintln!("omni-fetch: warning: {notice}");
            }
        }
    } else if !json_mode {
        // Ordinary text and export output carry the compact
        // summary rows. JSON keeps its contract and a clean stderr.
        let notices = if cfg.privacy {
            notices
                .iter()
                .map(|notice| privacy::scrub_diagnostic(notice))
                .collect::<Vec<_>>()
        } else {
            notices
        };
        output_items.extend(summary_rows(
            &unavailable,
            &dropped_unavailable,
            &notices,
            key_labels_ru,
        ));
    }

    if let Some(target) = export_target {
        // Colour export: the renderer emits SGR and export/mod.rs
        // translates it to span/tspan styles. Image logos are already
        // excluded above, so no image escape can reach the export.
        let mut rendered = String::with_capacity(output_items.len() * 96 + 2048);
        renderer.write_table(&mut rendered, &distro_id, &output_items);
        // Format by extension, case-insensitive; a bare format name
        // (`--export png`) writes to stdout instead of a file. An
        // unknown extension is an error, not a silent SVG: writing
        // SVG bytes into `shot.json` helps nobody.
        let target_name = target.to_string_lossy().to_ascii_lowercase();
        let ext = target_name
            .rsplit('.')
            .next()
            .filter(|e| !e.contains('/') && !e.contains('\\'))
            .unwrap_or("");
        let bare = !target_name.contains('.') && !target_name.contains('/');
        let content: Vec<u8> = match ext {
            "svg" => export::export_svg(&rendered).into_bytes(),
            "html" | "htm" => export::export_html(&rendered).into_bytes(),
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "ppm" => {
                let format = match ext {
                    "png" => export::RasterFormat::Png,
                    "jpg" | "jpeg" => export::RasterFormat::Jpeg,
                    "gif" => export::RasterFormat::Gif,
                    "bmp" => export::RasterFormat::Bmp,
                    _ => export::RasterFormat::Ppm,
                };
                match export::export_raster(&rendered, format) {
                    Ok(content) => content,
                    Err(message) => {
                        eprintln!("omni-fetch: --export: {message}");
                        std::process::exit(2);
                    }
                }
            }
            "txt" | "text" => export::export_text(&rendered).into_bytes(),
            _ => {
                let message = format!(
                    "omni-fetch: --export: unknown format for {}; use .svg, .html, .png, .jpg, .gif, .bmp, .ppm or .txt",
                    target.display()
                );
                if cfg.privacy {
                    eprintln!("{}", privacy::scrub_diagnostic(&message));
                } else {
                    eprintln!("{message}");
                }
                std::process::exit(2);
            }
        };

        // Like --gen-config, create the parent directories of a
        // file target instead of failing on a missing folder.
        let write_result = if bare {
            Ok(())
        } else {
            write_export_file(&target, &content)
        };
        if bare {
            use std::io::Write as _;
            let _ = std::io::stdout().write_all(&content);
        } else if let Err(e) = write_result {
            let message = format!("Failed to write export to {}: {}", target.display(), e);
            if cfg.privacy {
                eprintln!("{}", privacy::scrub_diagnostic(&message));
            } else {
                eprintln!("{message}");
            }
            std::process::exit(1);
        } else {
            if cfg.privacy {
                println!(
                    "Exported output to {}",
                    privacy::scrub_diagnostic(&target.display().to_string())
                );
            } else {
                println!("Exported output to {}", target.display());
            }
        }
    } else if json_mode {
        renderer.print_json(&output_items);
    } else {
        renderer.print_table(&distro_id, &output_items);
    }

    if let (
        Some(started),
        Some(cache_started),
        Some(collection_started),
        Some(collection_finished),
        Some(cache_saved),
        Some(render_started),
    ) = (
        started,
        cache_started,
        collection_started,
        collection_finished,
        cache_saved,
        render_started,
    ) {
        let finished = Instant::now();
        print_time(
            "<cache>",
            (collection_started - cache_started) + (cache_saved - collection_finished),
        );
        print_time("<collection>", collection_finished - collection_started);
        print_time("<render>", finished - render_started);
        print_time("<total>", finished - started);
        flush_timing();
    }
    if allocator::STATS_ENABLED {
        let (allocs, high_water, fallbacks, fallback_bytes) = allocator::stats(&GLOBAL_ALLOC);
        eprintln!(
            "alloc-stats: allocs={allocs} arena_high_water={high_water} fallbacks={fallbacks} fallback_bytes={fallback_bytes}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        Config::parse(text)
    }

    #[test]
    fn export_write_creates_parents_and_names_blockers() {
        let dir =
            std::env::temp_dir().join(format!("omni-fetch-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Missing parents are created.
        let nested = dir.join("a/b/out.txt");
        write_export_file(&nested, b"hi").unwrap();
        assert_eq!(std::fs::read(&nested).unwrap(), b"hi");
        // A plain file where a directory is needed is named in
        // the error, not reported as a bare "File exists".
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let err = write_export_file(&blocker.join("out.txt"), b"hi").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
        assert!(err.to_string().contains("is not a directory"), "err: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_pair_excludes_overrides_commands_and_repeat_observations() {
        let pair = ["processes", "top"].map(String::from);
        let cfg = config("");
        assert!(shared_proc_snapshot(&pair, &cfg).is_some());
        for extra in ["processes", "top", "command"] {
            let mut ids = pair.to_vec();
            ids.insert(1, extra.into());
            assert!(shared_proc_snapshot(&ids, &cfg).is_none());
        }
        assert!(shared_proc_snapshot(&pair, &config("[values]\ntop = \"fixed\"\n")).is_none());
    }

    #[test]
    fn prefetch_uses_first_cache_slot_in_selection_order() {
        let ids = ["os", "weather", "disk", "weather", "disk", "packages"].map(String::from);
        let slots = prefetch_slots(&ids);
        for (i, id) in PREFETCH_IDS.iter().enumerate() {
            assert_eq!(prefetch_index(id), Some(i));
            assert_eq!(slots[i], ids.iter().position(|selected| selected == id));
        }
        assert_eq!(prefetch_index("os"), None);
    }

    #[test]
    fn disabled_cache_does_not_prepare_a_cache_write() {
        let engine = TemplateEngine::default();
        let slot = resolve_slot(
            "host",
            find_module("host"),
            "Host".into(),
            Some(Fetched::Full("laptop".into(), FastMap::new())),
            false,
            None,
            false,
            false,
            &config(""),
            &engine,
            None,
        );
        assert!(slot.cache_set.is_none());
    }

    #[test]
    fn resolved_preset_modules_beat_config_modules() {
        // Resolution priority (CLI `-p` > `--all` > `--fast` > config
        // `preset` > config `fast`) happens before selection; here
        // the resolved list must beat config `modules`, and `-m`
        // must beat both.
        let mut cfg = config("preset = minimal\nmodules = [os]\n");
        let (mods, explicit) =
            select_modules(None, builtin_preset_modules("all"), true, false, &mut cfg);
        assert!(explicit);
        assert!(mods.len() > 50, "--all must beat config preset: {mods:?}");

        let mut cfg = config("preset = detailed\n");
        let (mods, _) = select_modules(
            None,
            builtin_preset_modules("minimal"),
            true,
            false,
            &mut cfg,
        );
        assert_eq!(
            mods,
            ["title", "separator", "os", "kernel", "uptime", "memory"]
        );

        let mut cfg = config("preset = minimal\nmodules = [os]\n");
        let (mods, _) = select_modules(
            Some(vec!["disk".into()]),
            builtin_preset_modules("pfetch"),
            true,
            false,
            &mut cfg,
        );
        assert_eq!(mods, ["disk"]);
    }

    #[test]
    fn settings_only_preset_and_config_modules_order() {
        // A settings-only user preset resolves to no module list:
        // the config list stands, still marked explicit.
        let mut cfg = config("modules = [os, disk]\n");
        let (mods, explicit) = select_modules(None, None, true, false, &mut cfg);
        assert_eq!(mods, ["os", "disk"]);
        assert!(explicit);

        // No preset at all: config modules, explicitness as parsed.
        let mut cfg = config("modules = [os, disk]\n");
        let (mods, explicit) = select_modules(None, None, false, false, &mut cfg);
        assert_eq!(mods, ["os", "disk"]);
        assert!(explicit);

        // An unknown config preset resolves to nothing (warned about
        // by the caller) and falls back to the config module list.
        let mut cfg = config("preset = imaginary\nmodules = [os]\n");
        let (mods, _) = select_modules(None, None, false, false, &mut cfg);
        assert_eq!(mods, ["os"]);
    }

    #[test]
    fn every_module_is_volatile_ttl_or_boot_static() {
        // Boot-static identity is the only class allowed an eternal
        // (no-TTL) cache entry. Anything session-, directory- or
        // hotplug-dependent must be volatile or carry a TTL, or the
        // first value of the boot is served until reboot.
        const BOOT_STATIC: &[&str] = &[
            "os",
            "kernel",
            "initsystem",
            "host",
            "board",
            "bios",
            "tpm",
            "chassis",
            "cpu",
            "cpucache",
            "physicalmemory",
            // Layout/custom placeholders never collect.
            "title",
            "separator",
            "break",
            "colors",
            "custom",
        ];
        for module in crate::modules::ALL_MODULES {
            let id = module.id;
            assert!(
                is_volatile(id) || cache_ttl(id).is_some() || BOOT_STATIC.contains(&id),
                "{id} would be cached forever"
            );
            assert!(
                !(is_volatile(id) && cache_ttl(id).is_some()),
                "{id} is both volatile and TTL-cached"
            );
        }
        // The historical eternal-cache bugs, named explicitly.
        for id in ["git", "quote", "version"] {
            assert!(is_volatile(id), "{id} must never be cached");
        }
        for id in [
            "battery",
            "display",
            "dns",
            "localip",
            "netadapter",
            "wifi",
            "monitor",
            "sound",
            "touchpad",
            "gpu",
            "physicaldisk",
            "font",
            "wmtheme",
        ] {
            assert!(
                is_volatile(id) || cache_ttl(id).is_some_and(|ttl| ttl <= 300),
                "{id} needs a short TTL or volatile"
            );
        }
    }

    #[test]
    fn locale_is_never_cached() {
        // Locale is purely env-derived (LC_ALL/LC_MESSAGES/LANG); a
        // cached value from a run under a different environment must
        // never be served. cache_ttl() == None means "no expiry", so
        // volatile is the only correct classification.
        assert!(is_volatile("locale"));
    }

    #[test]
    fn network_plan_stale_while_revalidate() {
        let plan = |network: bool,
                    mode: CacheMode,
                    positive: Option<u64>,
                    negative: Option<u64>,
                    attempt: Option<u64>| {
            plan_network(NetworkPlanInput {
                network_enabled: network,
                cache_mode: mode,
                has_override: false,
                positive_age: positive,
                negative_age: negative,
                attempt_age: attempt,
            })
        };
        use CacheMode::*;
        use NetworkPlan::*;
        // Fresh cache: shown with or without --network, no refresh.
        assert_eq!(plan(true, Enabled, Some(3600), None, None), Fresh);
        assert_eq!(plan(false, Enabled, Some(10), None, None), Fresh);
        // Stale: shown + background refresh; markers suppress it.
        assert_eq!(plan(true, Enabled, Some(3601), None, None), StaleRefresh);
        assert_eq!(
            plan(true, Enabled, Some(99999), Some(61), Some(31)),
            StaleRefresh
        );
        assert_eq!(
            plan(true, Enabled, Some(99999), Some(60), None),
            StaleNoRefresh
        );
        assert_eq!(
            plan(true, Enabled, Some(99999), None, Some(30)),
            StaleNoRefresh
        );
        // Stale without --network: gated, no traffic.
        assert_eq!(plan(false, Enabled, Some(99999), None, None), Gated);
        assert_eq!(plan(false, Enabled, None, None, None), Gated);
        // Cold: short foreground; fresh negative marker skips.
        assert_eq!(
            plan(true, Enabled, None, None, None),
            ColdForeground {
                refresh_on_failure: true
            }
        );
        assert_eq!(plan(true, Enabled, None, Some(60), None), SkipNegative);
        assert_eq!(
            plan(true, Enabled, None, Some(61), None),
            ColdForeground {
                refresh_on_failure: true
            }
        );
        // Explicit --network --no-cache waits with the long budget,
        // even if a stale value exists.
        assert_eq!(plan(true, NoCacheFlag, None, None, None), LongForeground);
        assert_eq!(
            plan(true, NoCacheFlag, Some(99999), None, None),
            LongForeground
        );
        // cache = false: short foreground, no background, no markers.
        assert_eq!(
            plan(true, DisabledByConfig, None, None, None),
            ColdForeground {
                refresh_on_failure: false
            }
        );
        assert_eq!(
            plan(true, DisabledByConfig, Some(99999), None, None),
            ColdForeground {
                refresh_on_failure: false
            }
        );
        // [values] override wins over everything.
        assert_eq!(
            plan_network(NetworkPlanInput {
                network_enabled: false,
                cache_mode: Enabled,
                has_override: true,
                positive_age: None,
                negative_age: None,
                attempt_age: None,
            }),
            Override
        );
    }

    #[test]
    fn privacy_masks_output_but_cache_keeps_real_values() {
        let cfg = config("privacy = true\n[format]\nhost = \"{name} S/N {serial}\"\n");
        let engine = TemplateEngine::default().with_bar_options(60, 85, false, true);
        let vars: FastMap<String, String> = [
            ("name".to_string(), "Latitude".to_string()),
            ("serial".to_string(), "ABC123XYZ".to_string()),
        ]
        .into_iter()
        .collect();
        let slot = resolve_slot(
            "host",
            find_module("host"),
            "Host".into(),
            Some(Fetched::Full("Latitude".into(), vars)),
            true,
            None,
            false,
            false,
            &cfg,
            &engine,
            None,
        );
        let output = slot.output.expect("host output");
        assert_eq!(output.value, "Latitude S/N ***");
        assert_eq!(output.raw_data["serial"], "***");
        // The cache write captured the real value/vars: a later
        // non-privacy run must see the serial, not the mask.
        let (_, cached_value, cached_vars) = slot.cache_set.expect("cache write");
        assert_eq!(cached_value, "Latitude");
        assert_eq!(cached_vars["serial"], "ABC123XYZ");

        // Table, JSON and HTML/SVG export all see only the mask.
        let cfg = config("logo = none\ncolor = false\nprivacy = true\n");
        let renderer = Renderer::new(&cfg, None, None);
        let items = vec![output];
        let mut table = String::new();
        renderer.write_table(&mut table, "ubuntu", &items);
        let mut json = String::new();
        renderer.write_json(&mut json, &items);
        for rendered in [
            export::export_html(&table),
            export::export_svg(&table),
            table,
            json,
        ] {
            assert!(rendered.contains("***"), "{rendered}");
            assert!(!rendered.contains("ABC123XYZ"), "{rendered}");
        }

        // [values] overrides are user-authored and stay unmasked.
        let cfg = config("privacy = true\n[values]\npublicip = \"203.0.113.7\"\n");
        let slot = resolve_slot(
            "publicip",
            find_module("publicip"),
            "Public IP".into(),
            Some(Fetched::Full(
                "203.0.113.7".into(),
                [("ip".to_string(), "203.0.113.7".to_string())]
                    .into_iter()
                    .collect(),
            )),
            false,
            None,
            true,
            false,
            &cfg,
            &engine,
            None,
        );
        assert_eq!(slot.output.expect("output").value, "203.0.113.7");
    }

    #[test]
    fn network_timeouts_parse_and_validate() {
        let cfg = config("[network]\ntimeout_ms = 2000\nforeground_timeout_ms = 300\n");
        assert_eq!(cfg.network_timeout_ms, 2000);
        assert_eq!(cfg.network_foreground_timeout_ms, 300);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);

        let cfg = config("[network]\ntimeout_ms = 5\n");
        assert_eq!(cfg.network_timeout_ms, 1500, "out of range keeps default");
        assert!(!cfg.diagnostics.is_empty());

        let cfg = config("[network]\ntimeout_ms = \"2000\"\n");
        assert_eq!(cfg.network_timeout_ms, 1500, "quoted keeps default");
        assert!(!cfg.diagnostics.is_empty());

        let cfg = config("");
        assert_eq!(cfg.network_timeout_ms, 1500);
        assert_eq!(cfg.network_foreground_timeout_ms, 150);
    }

    #[test]
    fn units_parse_and_validate() {
        let cfg = config("[units]\nbinary_prefix = si\nndigits = 1\nspace_before_unit = false\n");
        assert!(cfg.units_si);
        assert_eq!(cfg.units_ndigits, Some(1));
        assert!(!cfg.units_space_before_unit);
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);

        let cfg = config("");
        assert!(!cfg.units_si);
        assert_eq!(cfg.units_ndigits, None, "unset keeps built-in precision");
        assert!(cfg.units_space_before_unit);

        let cfg = config("[units]\nbinary_prefix = jedec\n");
        assert!(!cfg.units_si, "invalid value keeps default");
        assert!(!cfg.diagnostics.is_empty());

        let cfg = config("[units]\nndigits = 9\n");
        assert_eq!(cfg.units_ndigits, None, "out of range keeps unset");
        assert!(!cfg.diagnostics.is_empty());

        let cfg = config("[units]\nndigits = \"2\"\n");
        assert_eq!(cfg.units_ndigits, None, "quoted keeps unset");
        assert!(!cfg.diagnostics.is_empty());

        let cfg = config("[units]\ntypo = 1\n");
        assert!(
            !cfg.diagnostics.is_empty(),
            "unknown [units] key is an error"
        );
    }

    #[test]
    fn show_errors_reasons_cover_unknown_gated_and_hints() {
        assert!(empty_module_reason("nosuch", None, false, false).contains("unknown module"));
        assert_eq!(
            empty_module_reason("weather", find_module("weather"), false, false),
            NETWORK_GATED_REASON
        );
        assert!(
            empty_module_reason("weather", find_module("weather"), true, false)
                .contains("timed out")
        );
        assert!(
            empty_module_reason("editor", find_module("editor"), false, false).contains("$EDITOR")
        );
        assert!(
            empty_module_reason("battery", find_module("battery"), false, false)
                .contains("not present")
        );
        if !platform::IS_LINUX {
            assert!(
                empty_module_reason("btrfs", find_module("btrfs"), false, false)
                    .contains("Linux only"),
                "{}",
                empty_module_reason("btrfs", find_module("btrfs"), false, false)
            );
        }
        if platform::IS_LINUX {
            assert!(
                empty_module_reason("btrfs", find_module("btrfs"), false, false)
                    .contains("not present")
            );
        }
        if !platform::IS_UNIX {
            assert!(
                empty_module_reason("loadavg", find_module("loadavg"), false, false)
                    .contains("Unix only"),
                "{}",
                empty_module_reason("loadavg", find_module("loadavg"), false, false)
            );
        }
        // No doubled spaces from string continuations.
        for id in ["gpu", "disk", "battery"] {
            assert!(!empty_module_reason(id, find_module(id), false, false).contains("  "));
        }
        assert!(!NETWORK_NEGATIVE_REASON.contains("  "));
    }

    #[test]
    fn unavailable_summary_is_one_sorted_row() {
        // Every selection mode feeds the same summary: --all,
        // default/preset/config lists and explicit -m alike. The
        // row is sorted, deduplicated, and dropped platform-only
        // modules join it instead of warning on stderr.
        let rows = summary_rows(
            &["dns", "battery", "editor", "dns", "git", "devenv"],
            &["btrfs".to_string(), "battery".to_string()],
            &["invalid configuration: x".to_string()],
            false,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "Unavailable");
        assert_eq!(rows[0].value, "battery, btrfs, devenv, dns, editor, git");
        assert_eq!(rows[1].key, "Warnings");
        assert_eq!(rows[1].value, "invalid configuration: x");
        assert!(summary_rows(&[], &[], &[], false).is_empty());
        let rows = summary_rows(&["battery"], &[], &[], true);
        assert_eq!(rows[0].key, "Недоступно");
    }

    #[test]
    fn explicit_show_errors_bypasses_negative_cache() {
        // `-m display --show-errors` rechecks the collector and
        // reports the real reason, not a cache skip.
        assert!(should_bypass_negative_cache(true, true));
        // Naming modules without diagnostics keeps the cache.
        assert!(!should_bypass_negative_cache(true, false));
        // `--all --show-errors` and default runs keep it too.
        assert!(!should_bypass_negative_cache(false, true));
        assert!(!should_bypass_negative_cache(false, false));
    }

    #[test]
    fn negative_cache_reason_leads_with_absence_reason() {
        // `--all --show-errors` on a repeat run: the reason is why
        // the module is absent, the cache note only follows it.
        let info = find_module("gpu");
        let reason = negative_cache_reason("gpu", info, false, false, 60);
        assert!(reason.starts_with("no value: no GPU found"), "{reason}");
        assert!(reason.contains("negative cache, TTL 60s"), "{reason}");
    }

    #[test]
    fn resolve_slot_only_explains_when_show_errors() {
        let engine = TemplateEngine::new(16, "#", " ");
        let resolve = |cfg: &Config| {
            resolve_slot(
                "battery",
                find_module("battery"),
                "Battery".into(),
                None,
                true,
                None,
                false,
                false,
                cfg,
                &engine,
                None,
            )
        };
        let slot = resolve(&config(""));
        assert!(slot.error.is_none());
        assert_eq!(slot.unavailable, Some("battery"));
        let slot = resolve(&config("show_errors = true\n"));
        let (id, reason) = slot.error.expect("explained");
        assert_eq!(id, "battery");
        assert!(reason.contains("not present"), "{reason}");
        // A skip-site reason wins over the generic one.
        let slot = resolve_slot(
            "gpu",
            find_module("gpu"),
            "GPU".into(),
            None,
            false,
            None,
            false,
            false,
            &config("show_errors = true\n"),
            &engine,
            Some("skipped: negative cache".into()),
        );
        assert_eq!(slot.error.unwrap().1, "skipped: negative cache");
    }

    #[test]
    fn colors_value_plain_without_colour() {
        assert!(!colors_value(true).contains('\x1b'));
        assert_eq!(colors_value(true).chars().count(), 16);
        assert!(colors_value(false).contains("\x1b[30m"));
    }

    #[test]
    fn title_user_falls_back_to_passwd() {
        assert_eq!(title_user(Some("ryan"), Some("root")), "ryan");
        assert_eq!(title_user(None, Some("root")), "root");
        assert_eq!(title_user(Some("  "), Some("root")), "root");
        assert_eq!(title_user(None, None), "user");
    }

    #[test]
    fn title_host_and_gecos_helpers() {
        assert_eq!(short_host("box.example.com"), "box");
        assert_eq!(short_host("box"), "box");
        let hosts =
            "127.0.0.1 localhost\n192.168.1.5 box.example.com box # home\n::1 ip6-localhost\n";
        assert_eq!(
            fqdn_from_hosts("box", hosts).as_deref(),
            Some("box.example.com")
        );
        assert_eq!(fqdn_from_hosts("localhost", hosts), None);
        assert_eq!(fqdn_from_hosts("other", hosts), None);
        assert_eq!(
            gecos_full_name(Some("Ryan Lotkh,,,,"), "ryan"),
            "Ryan Lotkh"
        );
        assert_eq!(gecos_full_name(Some(""), "ryan"), "ryan");
        assert_eq!(gecos_full_name(None, "ryan"), "ryan");
    }

    #[test]
    fn device_and_title_config_keys_parse() {
        let cfg = config(
            "show_errors = true\ndisk_folders = [\"/\", \"/home/\", \"/\"]\ndisk_show_removable = false\ndisk_show_btrfs_subvolumes = true\ngpu_hide_integrated = true\ntitle_fqdn = true\n[style]\ntitle_user_color = red\ntitle_at_color = \"#112233\"\n",
        );
        assert!(cfg.diagnostics.is_empty(), "{:?}", cfg.diagnostics);
        assert!(cfg.show_errors);
        assert_eq!(cfg.disk_folders, ["/", "/home"]);
        assert!(!cfg.disk_show_removable);
        assert!(cfg.disk_show_btrfs_subvolumes);
        assert!(cfg.gpu_hide_integrated);
        assert!(!cfg.gpu_hide_discrete);
        assert!(cfg.title_fqdn);
        assert_eq!(cfg.title_user_color.as_deref(), Some("red"));
        assert_eq!(cfg.title_at_color.as_deref(), Some("#112233"));
        assert_eq!(cfg.title_host_color, None);

        // Defaults are the historical behaviour.
        let cfg = config("");
        assert!(!cfg.show_errors && cfg.disk_folders.is_empty());
        assert!(cfg.disk_show_removable && !cfg.disk_show_btrfs_subvolumes);
        assert!(!cfg.gpu_hide_integrated && !cfg.gpu_hide_discrete && !cfg.title_fqdn);

        // Invalid values are diagnosed, not silently accepted.
        let cfg = config("disk_folders = [\"relative\"]\ntitle_fqdn = yes\n");
        assert_eq!(cfg.diagnostics.len(), 2, "{:?}", cfg.diagnostics);
        assert!(cfg.disk_folders.is_empty());
    }

    #[test]
    fn cli_normalization_table() {
        let norm = |args: &[&str]| {
            normalize_cli_args(args.iter().map(std::ffi::OsString::from)).map(|tokens| {
                tokens
                    .iter()
                    .map(|t| t.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
        };
        // Accepted forms: separate, =value, bundled shorts, attached
        // short values, dash values via =, gen-config target/force.
        for (args, expected) in [
            (vec!["--json"], vec!["--json"]),
            (vec!["-ja"], vec!["--json", "--all"]),
            (vec!["--theme=nord"], vec!["--theme", "nord"]),
            (vec!["-t", "nord"], vec!["--theme", "nord"]),
            (vec!["-tnord"], vec!["--theme", "nord"]),
            (vec!["-t=nord"], vec!["--theme", "nord"]),
            (vec!["-jm", "os,cpu"], vec!["--json", "--modules", "os,cpu"]),
            (vec!["--logo=arch"], vec!["--logo", "arch"]),
            (vec!["--logo", "none"], vec!["--logo", "none"]),
            (
                vec!["--logo", "art/logo.txt"],
                vec!["--logo", "art/logo.txt"],
            ),
            (vec!["--export=out.svg"], vec!["--export", "out.svg"]),
            (vec!["--config-schema"], vec!["--config-schema"]),
            (
                vec!["--gen-config", "x.toml", "--gen-config-force"],
                vec!["--gen-config", "x.toml", "--gen-config-force"],
            ),
            (
                vec!["--gen-config-force", "--gen-config"],
                vec!["--gen-config-force", "--gen-config"],
            ),
            (vec!["--gen-config", "-"], vec!["--gen-config", "-"]),
            (vec!["--completion", "fish"], vec!["--completion", "fish"]),
        ] {
            assert_eq!(norm(&args).unwrap(), expected, "{args:?}");
        }
        // Rejected forms: unknown, missing/swallowed values, boolean
        // with a value, positionals, invalid enumerated values.
        for (args, needle) in [
            (vec!["--bogus"], "unknown option '--bogus'"),
            (vec!["--bogus=secret"], "unknown option '--bogus'"),
            (vec!["-x"], "unknown option '-x'"),
            (vec!["-jx"], "unknown option '-x'"),
            (vec!["--theme"], "--theme requires a value"),
            (vec!["--theme", "--json"], "--theme requires a value"),
            (vec!["-t"], "--theme requires a value"),
            (vec!["--logo"], "--logo requires a value"),
            (vec!["--export"], "--export requires a value"),
            (vec!["--preset"], "--preset requires a value"),
            (vec!["--modules"], "--modules requires a value"),
            (vec!["--quotes-file"], "--quotes-file requires a value"),
            (vec!["--completion"], "--completion requires a value"),
            (vec!["--json=true"], "--json does not take a value"),
            (vec!["positional"], "unexpected positional"),
            (vec!["--", "--json"], "unexpected positional"),
            (vec!["-"], "unexpected positional"),
            (vec!["--theme="], "non-empty"),
            (vec!["--theme", "nope"], "unknown theme"),
            (vec!["--logo", "nope"], "unknown logo"),
            (vec!["--logo=-odd"], "unknown logo"),
            (vec!["--gradient", "nope"], "unknown gradient"),
            (vec!["--border-title", "middle"], "left, center, or right"),
            (vec!["--completion", "tcsh"], "bash, zsh, fish"),
            (vec!["--modules", ",,"], "list of module IDs"),
            (vec!["--exclude", ""], "non-empty"),
            (vec!["--gen-config", "--json"], "cannot be combined"),
            (vec!["--json", "--gen-config"], "cannot be combined"),
            (vec!["--json", "--border"], "cannot be combined"),
            (vec!["--border", "-j"], "cannot be combined"),
            (
                vec!["--json", "--border-title", "left"],
                "cannot be combined",
            ),
            (
                vec!["--json", "--export", "out.png"],
                "cannot be combined",
            ),
            (
                vec!["--export", "out.png", "--json"],
                "cannot be combined",
            ),
            (vec!["--gen-config-force"], "requires --gen-config"),
            (
                vec!["--json", "--gen-config-force"],
                "requires --gen-config",
            ),
        ] {
            let error = norm(&args).expect_err(&format!("{args:?} must fail"));
            assert!(error.contains(needle), "{args:?}: {error}");
            assert!(!error.contains("secret"), "value echoed: {error}");
        }
        // One hint only: --list-themes, not that plus --help.
        let error = norm(&["--theme", "nope"]).unwrap_err();
        assert_eq!(
            error,
            "omni-fetch: --theme: unknown theme (see --list-themes)"
        );
    }

    #[test]
    fn git_module_joins_preset_selection() {
        // --git with a preset (or --all/--fast, which resolve to
        // preset lists) appends git instead of being dropped.
        let mut cfg = config("");
        let (mods, _) = select_modules(
            None,
            builtin_preset_modules("minimal"),
            true,
            true,
            &mut cfg,
        );
        assert_eq!(mods.last().map(String::as_str), Some("git"), "{mods:?}");
        // Already present: no duplicate.
        let mut cfg = config("");
        let (mods, _) = select_modules(
            None,
            Some(vec!["os".into(), "git".into()]),
            true,
            true,
            &mut cfg,
        );
        assert_eq!(mods, ["os", "git"]);
        // Explicit -m stays exactly as named.
        let mut cfg = config("");
        let (mods, _) = select_modules(Some(vec!["os".into()]), None, false, true, &mut cfg);
        assert_eq!(mods, ["os"]);
    }

    #[test]
    fn network_modules_join_all_preset() {
        let mut cfg = config("");
        let (mut mods, _) =
            select_modules(None, builtin_preset_modules("all"), true, false, &mut cfg);
        assert!(!mods.iter().any(|id| id == "publicip"));
        add_network_modules(&mut mods, true, true);
        let pos = |id: &str| mods.iter().position(|m| m == id).unwrap();
        assert_eq!(pos("publicip"), pos("netio") + 1, "{mods:?}");
        assert_eq!(pos("weather"), pos("publicip") + 1, "{mods:?}");
        assert!(pos("weather") < pos("colors"), "{mods:?}");
        // No duplicates on a second call, nothing without the flag,
        // and an explicit -m selection gains nothing.
        add_network_modules(&mut mods, true, true);
        assert_eq!(mods.iter().filter(|id| *id == "publicip").count(), 1);
        let mut explicit = vec!["os".to_string()];
        add_network_modules(&mut explicit, true, false);
        assert_eq!(explicit, ["os"]);
        let mut plain = vec!["os".to_string()];
        add_network_modules(&mut plain, false, true);
        assert_eq!(plain, ["os"]);
    }

    #[test]
    fn config_notices_detailed_vs_compact() {
        let diagnostics = vec![
            "/home/u/.config/omni-fetch/config.toml:2: `color` must be a boolean (true or false)"
                .to_string(),
            "/home/u/.config/omni-fetch/config.toml:5: unknown theme `nope`".to_string(),
        ];
        let path = std::path::Path::new("/home/u/.config/omni-fetch/config.toml");
        let detailed = config_notices(&diagnostics, Some(path), true);
        assert_eq!(detailed.len(), 2);
        assert!(detailed[0].contains("config.toml:2:"), "{detailed:?}");
        assert!(detailed[1].contains("unknown theme"), "{detailed:?}");
        let compact = config_notices(&diagnostics, Some(path), false);
        assert_eq!(compact.len(), 1);
        assert!(!compact[0].contains("/home/u"), "{compact:?}");
        assert!(compact[0].contains("(and 1 more)"), "{compact:?}");
        assert!(config_notices(&[], Some(path), true).is_empty());
        // Control characters from the config file are escaped,
        // never printed raw into the Warnings row or stderr.
        let diagnostics = vec!["bad\rvalue\nnext\ttab\x1b[31m".to_string()];
        for notices in [
            config_notices(&diagnostics, None, true),
            config_notices(&diagnostics, None, false),
        ] {
            assert_eq!(notices.len(), 1);
            assert!(
                !notices[0].chars().any(char::is_control),
                "{notices:?}"
            );
            assert!(notices[0].contains("\\r"), "{notices:?}");
            assert!(notices[0].contains("\\n"), "{notices:?}");
            assert!(notices[0].contains("\\t"), "{notices:?}");
            assert!(notices[0].contains("\\u{1b}"), "{notices:?}");
        }
        let rows = summary_rows(&[], &[], &["a\rb\nc\td".to_string()], false);
        assert_eq!(rows[0].value, "a\\rb\\nc\\td");
    }
    #[test]
    fn module_ids_split_on_commas_and_whitespace() {
        let ids: Vec<&[u8]> = module_ids(b"os,cpu memory\tdisk,,gpu ").collect();
        assert_eq!(
            ids,
            vec![b"os".as_slice(), b"cpu", b"memory", b"disk", b"gpu"]
        );
        assert_eq!(module_ids(b"").count(), 0);
        assert_eq!(module_ids(b",,,   ").count(), 0);
        assert_eq!(module_ids(b"os").count(), 1);
        // Non-UTF-8 bytes pass through untouched.
        assert_eq!(module_ids(b"\xff\xfe,os").count(), 2);
    }

    #[test]
    fn validate_cli_value_enumerations_are_case_insensitive() {
        use std::ffi::OsStr;
        for (flag, value) in [
            ("--completion", "BASH"),
            ("--completion", "pwsh"),
            ("--border-title", "Center"),
            ("--theme", "NORD"),
            ("--gradient", "Rainbow"),
            ("--logo", "AUTO"),
            ("--logo", "some/path.txt"),
            ("--modules", "os,cpu"),
            ("--config", "anything.toml"),
        ] {
            assert!(
                validate_cli_value(flag, OsStr::new(value)).is_ok(),
                "{flag} {value}"
            );
        }
        for (flag, value) in [
            ("--completion", "tcsh"),
            ("--border-title", "middle"),
            ("--theme", "nope"),
            ("--gradient", "nope"),
            ("--modules", ",,"),
            ("--exclude", "  "),
            ("--theme", ""),
        ] {
            let err = validate_cli_value(flag, OsStr::new(value)).unwrap_err();
            assert!(err.starts_with("omni-fetch: "), "{err}");
            assert!(!err.contains("nope"), "value echoed: {err}");
        }
    }

    #[test]
    fn network_modules_insert_after_netio_once() {
        let mut mods = vec!["os".to_string(), "netio".to_string(), "disk".to_string()];
        add_network_modules(&mut mods, true, true);
        assert_eq!(mods, vec!["os", "netio", "publicip", "weather", "disk"]);
        // Second call adds nothing twice.
        add_network_modules(&mut mods, true, true);
        assert_eq!(mods.len(), 5);
        // Disabled network or non-preset selection: untouched.
        let mut mods = vec!["os".to_string()];
        add_network_modules(&mut mods, false, true);
        add_network_modules(&mut mods, true, false);
        assert_eq!(mods, vec!["os"]);
        // No netio anchor: appended at the end.
        let mut mods = vec!["os".to_string(), "weather".to_string()];
        add_network_modules(&mut mods, true, true);
        assert_eq!(mods, vec!["os", "weather", "publicip"]);
    }

    #[test]
    fn builtin_presets_resolve_and_reject_unknown() {
        let all = builtin_preset_modules("all").unwrap();
        assert!(all.len() > 50);
        assert!(all.iter().any(|id| id == "os"));
        let minimal = builtin_preset_modules("minimal").unwrap();
        assert!(!minimal.is_empty());
        assert!(minimal.len() < all.len());
        assert!(builtin_preset_modules("no-such-preset").is_none());
    }
}
