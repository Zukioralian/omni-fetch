use super::*;

// that needs build/packaging changes outside this file. Until then
// the in-process path covers macOS < 15.4 (and com.apple.*-signed
// builds), and on newer systems an installed `media-control`
// (ungive/media-control, works on all versions via an entitled
// helper) or `nowplaying-cli` is used when present, mirroring the
// playerctl fallback on Linux. nowplaying-cli itself reads through
// MediaRemote, so it is subject to the same 15.4 gate.
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub(super) struct MediaInfo {
    pub(super) player: String,
    pub(super) status: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) album: String,
    pub(super) url: String,
    pub(super) length_us: Option<i64>,
}

pub(super) fn media_clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

pub(super) fn media(timeout_ms: u64) -> Collected {
    let info = collect_media_cached(timeout_ms)?;
    if media_clean(&info.title).is_empty() {
        return None;
    }
    // Display and vars mirror Linux content::media::format_media.
    let title = media_clean(&info.title);
    let artist = media_clean(&info.artist);
    let album = media_clean(&info.album);
    let status = media_clean(&info.status);
    let player = media_clean(&info.player);
    let url = media_clean(&info.url);
    let display = match (artist.is_empty(), album.is_empty()) {
        (false, false) => format!("{artist} - {title} ({album})"),
        (false, true) => format!("{artist} - {title}"),
        (true, false) => format!("{title} ({album})"),
        (true, true) => title.clone(),
    };
    let mut pairs: Vec<(&str, String)> = vec![("title", title)];
    if !artist.is_empty() {
        pairs.push(("artist", artist));
    }
    if !album.is_empty() {
        pairs.push(("album", album));
    }
    if !status.is_empty() {
        pairs.push(("status", status));
    }
    if !player.is_empty() {
        pairs.push(("player", player));
    }
    if !url.is_empty() {
        pairs.push(("url", url));
    }
    if let Some(length) = info.length_us.filter(|l| *l > 0) {
        pairs.push(("length_us", length.to_string()));
    }
    with_vars(display, &pairs)
}

pub(super) fn player(timeout_ms: u64) -> Collected {
    let info = collect_media_cached(timeout_ms)?;
    // Display and vars mirror Linux content::media::format_player.
    let player = media_clean(&info.player);
    if player.is_empty() {
        return None;
    }
    let status = media_clean(&info.status);
    let display = if status.is_empty() {
        player.clone()
    } else {
        format!("{player} ({status})")
    };
    let mut pairs: Vec<(&str, String)> = vec![("player", player)];
    if !status.is_empty() {
        pairs.push(("status", status));
    }
    with_vars(display, &pairs)
}

/// One collection serves both `media` and `player` in a run, cached
/// for 500 ms like the Linux collector.
pub(super) fn collect_media_cached(timeout_ms: u64) -> Option<MediaInfo> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type MediaCache = Mutex<Option<(Instant, Option<MediaInfo>)>>;
    static CACHE: OnceLock<MediaCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, info)) = &*guard
        && at.elapsed() < Duration::from_millis(500)
    {
        return info.clone();
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let info = collect_media_uncached(deadline);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), info.clone()));
    }
    info
}

pub(super) fn collect_media_uncached(deadline: std::time::Instant) -> Option<MediaInfo> {
    // Split the budget like Linux (D-Bus first, playerctl gets the
    // rest): MediaRemote normally answers in milliseconds or with an
    // empty dictionary on macOS 15.4+, so half is plenty, and the
    // external fallback keeps the other half. With no fallback
    // installed MediaRemote gets the whole budget.
    let fallback = ["media-control", "nowplaying-cli"]
        .into_iter()
        .find(|name| find_in_path(name).is_some());
    let mr_deadline = if fallback.is_some() {
        let half = deadline.saturating_duration_since(std::time::Instant::now()) / 2;
        std::time::Instant::now() + half
    } else {
        deadline
    };
    if let Some(info) = media_remote(mr_deadline) {
        return Some(info);
    }
    // media-control first: it is the one that still works on
    // macOS 15.4+. A `null` answer from it is authoritative (nothing
    // playing), so nowplaying-cli is only tried when it could not
    // run at all.
    match fallback {
        Some("media-control") => match media_control(deadline) {
            MediaControlOutcome::Info(info) => Some(info),
            MediaControlOutcome::NothingPlaying => None,
            MediaControlOutcome::Failed => {
                if find_in_path("nowplaying-cli").is_some() {
                    nowplaying_cli(deadline)
                } else {
                    None
                }
            }
        },
        Some(_) => nowplaying_cli(deadline),
        None => None,
    }
}

pub(super) fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if let Ok(c) = std::ffi::CString::new(candidate.as_os_str().as_encoded_bytes())
            && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
        {
            return Some(candidate);
        }
    }
    None
}

/// Run a helper to completion within the deadline, stdout capped.
/// Mirrors the playerctl spawn on Linux, plus a reader thread so a
/// chatty helper (base64 artwork) cannot deadlock on a full pipe.
pub(super) fn run_helper(
    program: &std::path::Path,
    args: &[&str],
    deadline: std::time::Instant,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if std::time::Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut kept = Vec::with_capacity(64 * 1024);
            let mut buf = [0u8; 8192];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if kept.len() < 256 * 1024 {
                            let take = n.min(256 * 1024 - kept.len());
                            kept.extend_from_slice(&buf[..take]);
                        }
                    }
                }
            }
            kept
        })
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep((deadline - now).min(std::time::Duration::from_millis(2)));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader.and_then(|r| r.join().ok())?;
    if !status?.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output).into_owned())
}

pub(super) enum MediaControlOutcome {
    Info(MediaInfo),
    NothingPlaying,
    Failed,
}

pub(super) fn media_control(deadline: std::time::Instant) -> MediaControlOutcome {
    let Some(program) = find_in_path("media-control") else {
        return MediaControlOutcome::Failed;
    };
    // --no-artwork keeps the base64 cover out of the pipe; older
    // builds without the flag fail and we retry plain `get`.
    let output = run_helper(&program, &["get", "--no-artwork"], deadline)
        .or_else(|| run_helper(&program, &["get"], deadline));
    let Some(output) = output else {
        return MediaControlOutcome::Failed;
    };
    let trimmed = output.trim();
    if trimmed == "null" || trimmed.is_empty() {
        return MediaControlOutcome::NothingPlaying;
    }
    let title = json_string(trimmed, "title").unwrap_or_default();
    if title.is_empty() {
        return MediaControlOutcome::NothingPlaying;
    }
    let playing = json_bool(trimmed, "playing");
    MediaControlOutcome::Info(MediaInfo {
        player: json_string(trimmed, "bundleIdentifier")
            .map(|id| player_name_from_bundle_id(&id))
            .unwrap_or_default(),
        status: match playing {
            Some(true) => "Playing".into(),
            Some(false) => "Paused".into(),
            None => String::new(),
        },
        title,
        artist: json_string(trimmed, "artist").unwrap_or_default(),
        album: json_string(trimmed, "album").unwrap_or_default(),
        url: String::new(),
        length_us: json_number(trimmed, "duration")
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64),
    })
}

pub(super) fn nowplaying_cli(deadline: std::time::Instant) -> Option<MediaInfo> {
    let program = find_in_path("nowplaying-cli")?;
    let output = run_helper(
        &program,
        &[
            "get",
            "title",
            "artist",
            "album",
            "duration",
            "playbackRate",
        ],
        deadline,
    )?;
    let mut lines = output.lines();
    let field = |lines: &mut std::str::Lines<'_>| {
        let v = lines.next().unwrap_or("").trim();
        if v == "null" {
            String::new()
        } else {
            v.to_string()
        }
    };
    let title = field(&mut lines);
    if title.is_empty() {
        return None;
    }
    let artist = field(&mut lines);
    let album = field(&mut lines);
    let duration: Option<f64> = field(&mut lines).parse().ok();
    let rate: Option<f64> = field(&mut lines).parse().ok();
    Some(MediaInfo {
        // nowplaying-cli does not report which app is playing here;
        // name the source like the Linux playerctl fallback does.
        player: "nowplaying-cli".into(),
        status: match rate {
            Some(r) if r > 0.0 => "Playing".into(),
            Some(_) => "Paused".into(),
            None => String::new(),
        },
        title,
        artist,
        album,
        url: String::new(),
        length_us: duration
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64),
    })
}

/// "com.spotify.client" -> "spotify client", fastfetch's fallback
/// when no display name is available.
pub(super) fn player_name_from_bundle_id(id: &str) -> String {
    let rest = id.strip_prefix("com.").unwrap_or(id);
    media_clean(&rest.replace('.', " "))
}

// Minimal JSON field extraction for media-control's flat object; not
// a general parser. Keys are matched as `"key"` followed by `:`.
pub(super) fn json_value_start<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut needle = String::with_capacity(key.len() + 2);
    needle.push('"');
    needle.push_str(key);
    needle.push('"');
    let mut from = 0;
    loop {
        let at = json[from..].find(&needle)? + from;
        let rest = json[at + needle.len()..].trim_start();
        if let Some(value) = rest.strip_prefix(':') {
            return Some(value.trim_start());
        }
        from = at + needle.len();
    }
}

pub(super) fn json_string(json: &str, key: &str) -> Option<String> {
    let value = json_value_start(json, key)?;
    let mut chars = value.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex = |chars: &mut std::str::Chars<'_>| -> Option<u32> {
                        let mut n = 0u32;
                        for _ in 0..4 {
                            n = n * 16 + chars.next()?.to_digit(16)?;
                        }
                        Some(n)
                    };
                    let mut code = hex(&mut chars)?;
                    if (0xD800..0xDC00).contains(&code) {
                        // High surrogate: expect a \uXXXX low half.
                        let mut lookahead = chars.clone();
                        if lookahead.next() == Some('\\')
                            && lookahead.next() == Some('u')
                            && let Some(low) = hex(&mut lookahead)
                            && (0xDC00..0xE000).contains(&low)
                        {
                            chars = lookahead;
                            code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        }
                    }
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

pub(super) fn json_number(json: &str, key: &str) -> Option<f64> {
    let value = json_value_start(json, key)?;
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

pub(super) fn json_bool(json: &str, key: &str) -> Option<bool> {
    let value = json_value_start(json, key)?;
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

// --- MediaRemote via hand-built blocks (no ObjC runtime crate) ---

#[repr(C)]
pub(super) struct BlockDescriptor {
    pub(super) reserved: usize,
    pub(super) size: usize,
}

#[repr(C)]
pub(super) struct MrBlock {
    pub(super) isa: *const libc::c_void,
    pub(super) flags: i32,
    pub(super) reserved: i32,
    pub(super) invoke: unsafe extern "C" fn(*mut MrBlock, CfTypeRef),
    pub(super) descriptor: *const BlockDescriptor,
    pub(super) ctx: *const MrContext,
}

pub(super) struct MrState {
    pub(super) pending: usize,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) album: String,
    pub(super) length_us: Option<i64>,
    pub(super) playback_rate: Option<f64>,
    pub(super) playing: Option<bool>,
    pub(super) display_id: String,
    pub(super) display_name: String,
}

pub(super) struct MrContext {
    pub(super) state: std::sync::Mutex<MrState>,
    pub(super) done: std::sync::Condvar,
}

impl MrContext {
    pub(super) fn finish(&self, fill: impl FnOnce(&mut MrState)) {
        if let Ok(mut state) = self.state.lock() {
            fill(&mut state);
            state.pending = state.pending.saturating_sub(1);
            if state.pending == 0 {
                self.done.notify_all();
            }
        }
    }
}

pub(super) unsafe extern "C" fn mr_info_invoke(block: *mut MrBlock, info: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        if info.is_null() {
            return;
        }
        state.title = dict_string(info, c"kMRMediaRemoteNowPlayingInfoTitle").unwrap_or_default();
        state.artist = dict_string(info, c"kMRMediaRemoteNowPlayingInfoArtist").unwrap_or_default();
        state.album = dict_string(info, c"kMRMediaRemoteNowPlayingInfoAlbum").unwrap_or_default();
        state.length_us = dict_f64(info, c"kMRMediaRemoteNowPlayingInfoDuration")
            .filter(|d| *d > 0.0)
            .map(|d| (d * 1_000_000.0) as i64);
        state.playback_rate = dict_f64(info, c"kMRMediaRemoteNowPlayingInfoPlaybackRate");
    });
}

pub(super) unsafe extern "C" fn mr_playing_invoke(block: *mut MrBlock, playing: CfTypeRef) {
    // BOOL arrives in the same register slot as a pointer-sized arg;
    // only its low byte is defined.
    let playing = playing as usize & 0xff != 0;
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| state.playing = Some(playing));
}

pub(super) unsafe extern "C" fn mr_display_id_invoke(block: *mut MrBlock, display_id: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        state.display_id = cf_to_string(display_id).unwrap_or_default();
    });
}

pub(super) unsafe extern "C" fn mr_display_name_invoke(block: *mut MrBlock, name: CfTypeRef) {
    let ctx = unsafe { &*(*block).ctx };
    ctx.finish(|state| {
        state.display_name = cf_to_string(name).unwrap_or_default();
    });
}

pub(super) struct MediaRemoteApi {
    pub(super) queue: *mut libc::c_void,
    pub(super) block_isa: *const libc::c_void,
    pub(super) get_info: unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock),
    pub(super) get_playing: unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock),
    pub(super) get_display_id: Option<unsafe extern "C" fn(*mut libc::c_void, *mut MrBlock)>,
    pub(super) get_display_name: Option<unsafe extern "C" fn(i32, *mut libc::c_void, *mut MrBlock)>,
}
unsafe impl Send for MediaRemoteApi {}
unsafe impl Sync for MediaRemoteApi {}

pub(super) fn media_remote_api() -> Option<&'static MediaRemoteApi> {
    static API: OnceLock<Option<MediaRemoteApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let _ = cf_api()?;
        let mr = dlopen_fw(c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote");
        if mr.is_null() {
            return None;
        }
        let system = dlopen_fw(c"/usr/lib/libSystem.B.dylib");
        if system.is_null() {
            return None;
        }
        let get_global_queue: unsafe extern "C" fn(isize, usize) -> *mut libc::c_void =
            dlsym_fn(system, c"dispatch_get_global_queue")?;
        let block_isa = dlsym_ptr(system, c"_NSConcreteStackBlock");
        if block_isa.is_null() {
            return None;
        }
        // DISPATCH_QUEUE_PRIORITY_HIGH; the main queue would need a
        // runloop this CLI never spins.
        let queue = get_global_queue(2, 0);
        if queue.is_null() {
            return None;
        }
        Some(MediaRemoteApi {
            queue,
            block_isa: block_isa.cast_const(),
            get_info: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingInfo")?,
            get_playing: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationIsPlaying")?,
            get_display_id: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationDisplayID"),
            get_display_name: dlsym_fn(mr, c"MRMediaRemoteGetNowPlayingApplicationDisplayName"),
        })
    })
    .as_ref()
}

pub(super) fn media_remote(deadline: std::time::Instant) -> Option<MediaInfo> {
    let api = media_remote_api()?;
    let pending =
        2 + usize::from(api.get_display_id.is_some()) + usize::from(api.get_display_name.is_some());
    // Leaked on purpose: on timeout a callback may still fire and
    // write through the captured pointer. One small context per
    // uncached collection (500 ms cache above) in a one-shot CLI.
    let ctx: &'static MrContext = Box::leak(Box::new(MrContext {
        state: std::sync::Mutex::new(MrState {
            pending,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            length_us: None,
            playback_rate: None,
            playing: None,
            display_id: String::new(),
            display_name: String::new(),
        }),
        done: std::sync::Condvar::new(),
    }));
    static DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: size_of::<MrBlock>(),
    };
    let make_block = |invoke: unsafe extern "C" fn(*mut MrBlock, CfTypeRef)| MrBlock {
        isa: api.block_isa,
        flags: 0,
        reserved: 0,
        invoke,
        descriptor: &DESCRIPTOR,
        ctx,
    };
    // MediaRemote copies the blocks before returning (they are
    // invoked asynchronously), so stack literals are fine.
    let mut info_block = make_block(mr_info_invoke);
    let mut playing_block = make_block(mr_playing_invoke);
    let mut id_block = make_block(mr_display_id_invoke);
    let mut name_block = make_block(mr_display_name_invoke);
    unsafe {
        (api.get_info)(api.queue, &mut info_block);
        (api.get_playing)(api.queue, &mut playing_block);
        if let Some(get_display_id) = api.get_display_id {
            get_display_id(api.queue, &mut id_block);
        }
        if let Some(get_display_name) = api.get_display_name {
            get_display_name(0, api.queue, &mut name_block);
        }
    }
    let mut state = ctx.state.lock().ok()?;
    while state.pending > 0 {
        let now = std::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let (guard, _) = ctx.done.wait_timeout(state, deadline - now).ok()?;
        state = guard;
    }
    if state.title.is_empty() && state.display_name.is_empty() && state.display_id.is_empty() {
        // Nothing playing, or macOS 15.4+ gated the answer (empty
        // dictionary, no app): let the fallback try.
        return None;
    }
    let player = if !state.display_name.is_empty() {
        state.display_name.clone()
    } else if !state.display_id.is_empty() {
        player_name_from_bundle_id(&state.display_id)
    } else {
        String::new()
    };
    let status = match state.playing {
        Some(true) => "Playing".into(),
        Some(false) => "Paused".into(),
        None => match state.playback_rate {
            Some(rate) if rate > 0.0 => "Playing".into(),
            Some(_) => "Paused".into(),
            None => String::new(),
        },
    };
    Some(MediaInfo {
        player,
        status,
        title: state.title.clone(),
        artist: state.artist.clone(),
        album: state.album.clone(),
        // MediaRemote's now-playing dictionary has no URL key.
        url: String::new(),
        length_us: state.length_us,
    })
}
