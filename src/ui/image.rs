//! Image logos: hand the image file to the terminal, or render it
//! as text when the terminal has no graphics protocol.
//!
//! Four protocols are supported. Kitty and iTerm2 let the terminal
//! decode the image itself; sixel and chafa need pixels, so they
//! use the built-in PNG decoder in [`super::sixel`] and the GIF/APNG
//! decoders in [`super::animation`]:
//!
//! * kitty graphics protocol (kitty, Ghostty, WezTerm): APC `_G`
//!   sequences, PNG transmitted directly (`f=100,t=d`) as base64 in
//!   4096-byte chunks. Direct transmission is used instead of the
//!   file-path form (`t=f`) so the logo also works over SSH and does
//!   not race with the file being moved or deleted after we print.
//! * iTerm2 inline images (iTerm2, WezTerm): OSC 1337 `File=` with
//!   base64 payload; the terminal decodes PNG/JPEG/GIF itself.
//!
//! * sixel (foot, mlterm, contour, WezTerm, xterm with sixel): DCS
//!   sequence from our own PNG decoder + sixel encoder, palette up
//!   to 256 colours, cursor saved/restored around it. GIF/APNG show
//!   their first frame.
//! * chafa (any truecolor terminal): the image rendered as braille
//!   and half-block text cells with truecolor SGR, see
//!   [`super::chafa`]. This is the `auto` fallback when no graphics
//!   protocol is detected, including inside tmux. GIF/APNG show
//!   their first frame.
//!
//! Animated GIF/APNG logos animate on kitty: frames are decoded,
//! composited, uploaded with `a=f`, and the terminal plays them
//! itself (`a=a`), so playback continues after omni-fetch exits.
//! iTerm2 decodes and animates GIF/APNG on its own. Non-tty output
//! gets the ASCII logo.
//!
//! This module is only touched when an image was actually requested
//! (`--image` or the `image` config key); the default run performs no
//! extra environment lookups, `isatty` calls or file reads.

use std::path::{Path, PathBuf};

/// Largest image we will read and base64-encode. A logo bigger than
/// this is a mistake, not a logo; it falls back to ASCII.
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Default image width in terminal cells when neither dimension is set.
const DEFAULT_COLS: usize = 32;
pub const MAX_COLS: usize = 200;
pub const MAX_ROWS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Kitty,
    Iterm2,
    Sixel,
    Chafa,
}

/// What the user asked for (`--image-protocol` / `image_protocol`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProtocolChoice {
    #[default]
    Auto,
    Kitty,
    Iterm2,
    Sixel,
    Chafa,
    /// Explicitly off: always the ASCII logo.
    None,
}

impl ProtocolChoice {
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "kitty" => Some(Self::Kitty),
            "iterm2" | "iterm" => Some(Self::Iterm2),
            "sixel" => Some(Self::Sixel),
            "chafa" | "blocks" | "braille" => Some(Self::Chafa),
            "none" | "off" => Some(Self::None),
            _ => None,
        }
    }
}

/// A prepared image logo: the escape sequence to emit at the logo
/// origin plus the cell rectangle it occupies. After the sequence the
/// cursor is back at the origin (kitty `C=1`; iTerm2 is normalized
/// with a cursor-up), so the renderer lays text out with plain spaces
/// and newlines exactly as it does for the ASCII logo.
#[derive(Debug, Clone)]
pub struct ImageLogo {
    pub escape: String,
    pub cols: usize,
    pub rows: usize,
    /// Chafa text lines, when the logo is rendered as terminal
    /// cells instead of a graphics escape. The renderer interleaves
    /// these with the table rows; `escape` is empty then.
    pub text_lines: Option<Vec<String>>,
}

/// Why an explicitly requested image was not used. Intentional
/// suppression (pipe, JSON/export, `NO_COLOR`, protocol `none`) is
/// `Ok(None)` from [`prepare`], not an error: the ASCII logo is the
/// documented output there and warning would be noise.
#[derive(Debug)]
pub enum ImageError {
    UnsupportedTerminal,
    Unreadable(PathBuf, std::io::Error),
    TooLarge(PathBuf),
    /// Terminal cannot decode this format without our help (e.g. a
    /// JPEG on the kitty protocol, which only takes PNG directly).
    UnsupportedFormat(PathBuf, Protocol),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedTerminal => {
                write!(
                    f,
                    "terminal does not support kitty/iTerm2/sixel/chafa images"
                )
            }
            Self::Unreadable(path, err) => {
                write!(f, "could not read image {}: {err}", path.display())
            }
            Self::TooLarge(path) => write!(
                f,
                "image {} is larger than {} MiB",
                path.display(),
                MAX_IMAGE_BYTES / (1024 * 1024)
            ),
            Self::UnsupportedFormat(path, Protocol::Kitty) => write!(
                f,
                "image {} is not a PNG, GIF or APNG the built-in decoders accept",
                path.display()
            ),
            Self::UnsupportedFormat(path, Protocol::Iterm2) => {
                write!(f, "image {} is not a PNG, JPEG or GIF", path.display())
            }
            Self::UnsupportedFormat(path, Protocol::Sixel) => {
                write!(
                    f,
                    "image {} is not a PNG, GIF or APNG the built-in decoders accept",
                    path.display()
                )
            }
            Self::UnsupportedFormat(path, Protocol::Chafa) => {
                write!(
                    f,
                    "image {} is not a PNG, GIF or APNG the built-in decoders accept",
                    path.display()
                )
            }
        }
    }
}

/// Detect an image-capable terminal from the environment. `get` is
/// injected so tests do not mutate the process environment.
///
/// Inside tmux the outer terminal is not reliably visible and image
/// escapes need DCS passthrough, so auto-detection declines; an
/// explicit protocol choice still works there (see [`wrap_tmux`]).
pub fn detect_protocol(get: impl Fn(&str) -> Option<String>) -> Option<Protocol> {
    if get("TMUX").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let term = get("TERM").unwrap_or_default().to_ascii_lowercase();
    let term_program = get("TERM_PROGRAM").unwrap_or_default();
    if get("KITTY_WINDOW_ID").is_some_and(|v| !v.is_empty())
        || term.contains("kitty")
        || get("GHOSTTY_RESOURCES_DIR").is_some_and(|v| !v.is_empty())
        || term.contains("ghostty")
        || term_program.eq_ignore_ascii_case("ghostty")
        // WezTerm speaks both; kitty gives us exact cell sizing and
        // cursor control, so prefer it.
        || term_program.eq_ignore_ascii_case("WezTerm")
    {
        return Some(Protocol::Kitty);
    }
    if term_program.eq_ignore_ascii_case("iTerm.app")
        || get("LC_TERMINAL").is_some_and(|v| v.eq_ignore_ascii_case("iTerm2"))
    {
        return Some(Protocol::Iterm2);
    }
    // Sixel-only terminals: foot and mlterm advertise themselves in
    // TERM; contour and rio likewise. WezTerm is claimed by kitty
    // above (exact cell sizing), xterm is not claimed: most xterm
    // builds in the wild have sixel compiled out or disabled.
    if term.contains("foot")
        || term.contains("mlterm")
        || term.contains("contour")
        || term_program.eq_ignore_ascii_case("contour")
        || term.contains("rio")
    {
        return Some(Protocol::Sixel);
    }
    None
}

fn env_get(name: &str) -> Option<String> {
    let cname = std::ffi::CString::new(name).ok()?;
    crate::utils::env_string(&cname)
}

/// Resolve the requested choice to a concrete protocol.
fn resolve(choice: ProtocolChoice, get: impl Fn(&str) -> Option<String>) -> Option<Protocol> {
    match choice {
        // No graphics protocol detected (plain terminal, tmux):
        // chafa text cells work everywhere truecolor does. Only a
        // dumb terminal gets no image at all.
        ProtocolChoice::Auto => {
            let term = get("TERM").unwrap_or_default().to_ascii_lowercase();
            if term == "dumb" {
                None
            } else {
                Some(detect_protocol(&get).unwrap_or(Protocol::Chafa))
            }
        }
        ProtocolChoice::Kitty => Some(Protocol::Kitty),
        ProtocolChoice::Iterm2 => Some(Protocol::Iterm2),
        ProtocolChoice::Sixel => Some(Protocol::Sixel),
        ProtocolChoice::Chafa => Some(Protocol::Chafa),
        ProtocolChoice::None => None,
    }
}

/// `~/...` expansion, matching `--gen-config` and friends.
fn expand_home(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if (text == "~" || text.starts_with("~/") || text.starts_with("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let mut expanded = PathBuf::from(home);
        if text.len() > 2 {
            expanded.push(&text[2..]);
        }
        return expanded;
    }
    path.to_path_buf()
}

/// PNG pixel size from the IHDR chunk (no decoding: width/height are
/// big-endian u32s at fixed offsets). Used only to derive a missing
/// cell dimension so the logo is not stretched.
fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || &data[..8] != SIGNATURE || &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(data[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn is_png(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n")
}

fn is_iterm2_decodable(data: &[u8]) -> bool {
    is_png(data)
        || data.starts_with(&[0xFF, 0xD8, 0xFF]) // JPEG
        || data.starts_with(b"GIF87a")
        || data.starts_with(b"GIF89a")
}

/// Fill in a missing dimension from the PNG aspect ratio, assuming a
/// terminal cell is about twice as tall as it is wide. Explicit
/// dimensions always win; results are clamped to sane cell counts.
fn resolve_size(
    cols: Option<usize>,
    rows: Option<usize>,
    pixels: Option<(u32, u32)>,
) -> (usize, usize) {
    let cols = cols.map(|c| c.clamp(1, MAX_COLS));
    let rows = rows.map(|r| r.clamp(1, MAX_ROWS));
    let (cols, rows) = match (cols, rows, pixels) {
        (Some(c), Some(r), _) => (c, r),
        (Some(c), None, Some((w, h))) => {
            // rows = cols * (h/w) / 2 (cell aspect), rounded.
            let r = (c as u64 * u64::from(h) * 2 + u64::from(w)) / (u64::from(w) * 4);
            (c, usize::try_from(r).unwrap_or(1))
        }
        (None, Some(r), Some((w, h))) => {
            let c = (r as u64 * u64::from(w) * 4 + u64::from(h)) / (u64::from(h) * 2);
            (usize::try_from(c).unwrap_or(1), r)
        }
        (Some(c), None, None) => (c, c / 2),
        (None, Some(r), None) => (r * 2, r),
        (None, None, Some(_)) => {
            let (c, r) = resolve_size(Some(DEFAULT_COLS), None, pixels);
            (c, r)
        }
        (None, None, None) => (DEFAULT_COLS, DEFAULT_COLS / 2),
    };
    (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Append the base64 encoding of `data` to `out`. Padding is emitted
/// for a trailing partial 3-byte group, so callers encoding a stream
/// in pieces must split on 3-byte boundaries (kitty chunks do: 3072).
fn base64_encode_into(data: &[u8], out: &mut String) {
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
}

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    base64_encode_into(data, &mut out);
    out
}

/// Append one kitty graphics transmission: `control` is the
/// comma-separated control data without the chunking `m` key, which
/// is appended here. Payload is base64 in chunks of at most 4096
/// chars (3072 input bytes, a multiple of 3, so only the final
/// chunk can carry padding), `m=1` on all but the last chunk.
fn kitty_transmit(out: &mut String, control: &str, data: &[u8]) {
    use std::fmt::Write as _;
    let mut chunks = data.chunks(3072).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        if first {
            let _ = write!(out, "\x1b_G{control},m={more};");
            first = false;
        } else {
            let _ = write!(out, "\x1b_Gm={more};");
        }
        base64_encode_into(chunk, out);
        out.push_str("\x1b\\");
    }
    if first {
        // Empty payload: still emit one well-formed sequence.
        let _ = write!(out, "\x1b_G{control},m=0;\x1b\\");
    }
}

/// kitty graphics protocol, direct PNG transmission.
/// `a=T` transmit+display, `f=100` PNG, `t=d` direct, `c`/`r` cell
/// size, `C=1` do not move the cursor, `q=2` suppress the terminal's
/// OK/error reply (it would otherwise land in the shell prompt).
pub fn kitty_escape(png: &[u8], cols: usize, rows: usize) -> String {
    let payload_len = png.len().div_ceil(3) * 4;
    let mut out = String::with_capacity(payload_len + payload_len / 4096 * 16 + 48);
    kitty_transmit(
        &mut out,
        &format!("a=T,f=100,t=d,c={cols},r={rows},C=1,q=2"),
        png,
    );
    out
}

/// kitty graphics protocol, raw RGBA transmission (`f=32`), for
/// decoded GIF/APNG frames and single-frame fallbacks.
pub fn kitty_rgba_escape(image: &super::sixel::RgbaImage, cols: usize, rows: usize) -> String {
    let payload_len = image.pixels.len().div_ceil(3) * 4;
    let mut out = String::with_capacity(payload_len + payload_len / 4096 * 16 + 64);
    kitty_transmit(
        &mut out,
        &format!(
            "a=T,f=32,t=d,s={},v={},c={cols},r={rows},C=1,q=2",
            image.width, image.height
        ),
        &image.pixels,
    );
    out
}

/// Total composited pixels uploaded for one animation. Frames are
/// downscaled to fit, so a long or large GIF still animates instead
/// of falling back to a static frame.
const MAX_ANIMATION_PIXELS: u64 = 8_388_608;

/// Frame pixel size for an animation shown in `cols` x `rows` cells:
/// fit the nominal 10x20 cell box without upscaling, then halve
/// until all frames fit the upload budget.
fn animation_frame_size(
    width: u32,
    height: u32,
    cols: usize,
    rows: usize,
    frames: usize,
) -> (u32, u32) {
    let box_w = (cols * 10) as u32;
    let box_h = (rows * 20) as u32;
    let (mut w, mut h) = (width, height);
    if w > box_w || h > box_h {
        // Scale to fit, preserving aspect (integer, at least 1px).
        if u64::from(w) * u64::from(box_h) > u64::from(h) * u64::from(box_w) {
            h = (u64::from(h) * u64::from(box_w) / u64::from(w)).max(1) as u32;
            w = box_w;
        } else {
            w = (u64::from(w) * u64::from(box_h) / u64::from(h)).max(1) as u32;
            h = box_h;
        }
    }
    while u64::from(w) * u64::from(h) * frames.max(1) as u64 > MAX_ANIMATION_PIXELS
        && (w > 1 || h > 1)
    {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    (w, h)
}

/// Animated kitty logo: root frame transmitted and displayed
/// (`a=T` with an image id), remaining frames uploaded with `a=f`
/// and their gaps (`z`), the root gap set with `a=a,r=1`, then
/// terminal-driven playback started with `a=a,s=3`. The terminal
/// keeps animating after omni-fetch exits. `loop_count` follows
/// GIF/APNG semantics: 0 loops forever, otherwise that many plays
/// (kitty `v` is plays + 1, with `v=1` meaning forever).
pub fn kitty_animation_escape(
    anim: &super::animation::AnimatedImage,
    cols: usize,
    rows: usize,
    image_id: u32,
) -> Option<String> {
    use std::fmt::Write as _;
    if anim.frames.len() < 2 || image_id == 0 {
        return None;
    }
    let (fw, fh) = animation_frame_size(anim.width, anim.height, cols, rows, anim.frames.len());
    let resized: Vec<super::sixel::RgbaImage> = anim
        .frames
        .iter()
        .map(|frame| super::animation::resize_nearest(&frame.image, fw, fh))
        .collect::<Option<Vec<_>>>()?;
    let payload_len: usize = resized
        .iter()
        .map(|frame| frame.pixels.len().div_ceil(3) * 4)
        .sum();
    let mut out = String::with_capacity(payload_len + payload_len / 4096 * 16 + 256);
    kitty_transmit(
        &mut out,
        &format!("a=T,i={image_id},f=32,t=d,s={fw},v={fh},c={cols},r={rows},C=1,q=2"),
        &resized[0].pixels,
    );
    for (frame, image) in anim.frames.iter().zip(&resized).skip(1) {
        kitty_transmit(
            &mut out,
            &format!(
                "a=f,i={image_id},f=32,t=d,s={fw},v={fh},z={},X=1,q=2",
                frame.delay_ms
            ),
            &image.pixels,
        );
    }
    // Root frame gap, then start looping playback.
    let _ = write!(
        out,
        "\x1b_Ga=a,i={image_id},r=1,z={},q=2\x1b\\",
        anim.frames[0].delay_ms
    );
    let loops = if anim.loop_count == 0 {
        1
    } else {
        anim.loop_count.saturating_add(1)
    };
    let _ = write!(out, "\x1b_Ga=a,i={image_id},s=3,v={loops},q=2\x1b\\");
    Some(out)
}

/// A fresh kitty image id, so an animated logo does not replace an
/// image an earlier run left in the same terminal.
fn fresh_image_id() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let id = (nanos ^ u64::from(std::process::id()) << 32) as u32 & 0x7fff_ffff;
    if id == 0 { 1 } else { id }
}

/// iTerm2 inline image: OSC 1337. `width`/`height` are in cells;
/// `preserveAspectRatio=1` keeps the image unstretched inside the
/// rectangle. iTerm2 leaves the cursor below the image, so move back
/// up to the origin row and column 0 to normalize with kitty.
pub fn iterm2_escape(data: &[u8], cols: usize, rows: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(data.len() * 4 / 3 + 96);
    let _ = write!(
        out,
        "\x1b]1337;File=inline=1;width={cols};height={rows};preserveAspectRatio=1:"
    );
    out.push_str(&base64_encode(data));
    out.push('\x07');
    if rows > 1 {
        let _ = write!(out, "\x1b[{}A", rows - 1);
    }
    out.push('\r');
    out
}

/// Wrap an escape sequence in tmux DCS passthrough (`ESC` doubled),
/// for explicit-protocol use inside tmux with `allow-passthrough on`.
fn wrap_tmux(escape: &str) -> String {
    let mut out = String::with_capacity(escape.len() + 16);
    out.push_str("\x1bPtmux;");
    for ch in escape.chars() {
        if ch == '\x1b' {
            out.push('\x1b');
        }
        out.push(ch);
    }
    out.push_str("\x1b\\");
    out
}

/// Prepare an image logo, or decide to fall back to ASCII.
///
/// `tty` and `no_color` are passed in (rather than probed here) so
/// the caller controls when syscalls happen and tests stay pure.
/// Returns `Ok(None)` for intentional suppression, `Err(..)` for a
/// requested image that cannot be shown (caller warns, then falls
/// back to the ASCII logo).
pub fn prepare(
    path: &Path,
    cols: Option<usize>,
    rows: Option<usize>,
    choice: ProtocolChoice,
    tty: bool,
    no_color: bool,
) -> Result<Option<ImageLogo>, ImageError> {
    prepare_with_env(path, cols, rows, choice, tty, no_color, env_get)
}

fn prepare_with_env(
    path: &Path,
    cols: Option<usize>,
    rows: Option<usize>,
    choice: ProtocolChoice,
    tty: bool,
    no_color: bool,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Option<ImageLogo>, ImageError> {
    // Never emit image escapes into a pipe, a file, JSON/export
    // (the caller does not even call us there) or a NO_COLOR run.
    if !tty || no_color || choice == ProtocolChoice::None {
        return Ok(None);
    }
    let in_tmux = get("TMUX").is_some_and(|v| !v.is_empty());
    let Some(protocol) = resolve(choice, &get) else {
        return Err(ImageError::UnsupportedTerminal);
    };
    let path = expand_home(path);
    // Regular files only, capped while reading: a FIFO would hang
    // the open, and a growing file must not outrun the size check.
    let data = match crate::utils::read_regular_file_capped(&path, MAX_IMAGE_BYTES) {
        Ok(data) => data,
        Err(crate::utils::CappedReadError::TooLarge) => {
            return Err(ImageError::TooLarge(path));
        }
        Err(crate::utils::CappedReadError::NotRegular) => {
            return Err(ImageError::Unreadable(
                path,
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"),
            ));
        }
        Err(crate::utils::CappedReadError::Io(err)) => {
            return Err(ImageError::Unreadable(path, err));
        }
    };
    let animated_format = super::animation::is_gif(&data) || super::animation::is_apng(&data);
    let decodable = match protocol {
        Protocol::Kitty | Protocol::Sixel | Protocol::Chafa => {
            is_png(&data) || super::animation::is_gif(&data)
        }
        Protocol::Iterm2 => is_iterm2_decodable(&data),
    };
    if !decodable {
        return Err(ImageError::UnsupportedFormat(path, protocol));
    }
    let dimensions = png_dimensions(&data).or_else(|| super::animation::gif_dimensions(&data));
    let (cols, rows) = resolve_size(cols, rows, dimensions);
    let mut text_lines = None;
    let escape = match protocol {
        Protocol::Kitty => {
            if animated_format {
                // GIF/APNG: decode and let the terminal animate.
                // Over the decoder caps, the first frame still shows.
                match super::animation::decode_animation(&data) {
                    Some(anim) if anim.frames.len() > 1 => {
                        match kitty_animation_escape(&anim, cols, rows, fresh_image_id()) {
                            Some(escape) => escape,
                            None => return Err(ImageError::UnsupportedFormat(path, protocol)),
                        }
                    }
                    Some(anim) => kitty_rgba_escape(&anim.frames[0].image, cols, rows),
                    None => match super::animation::decode_first_frame(&data) {
                        Some(frame) => kitty_rgba_escape(&frame, cols, rows),
                        None => return Err(ImageError::UnsupportedFormat(path, protocol)),
                    },
                }
            } else {
                kitty_escape(&data, cols, rows)
            }
        }
        Protocol::Iterm2 => iterm2_escape(&data, cols, rows),
        Protocol::Sixel => {
            let escape = if animated_format {
                super::animation::decode_first_frame(&data)
                    .and_then(|frame| super::sixel::encode_sixel(&frame, cols, rows))
            } else {
                super::sixel::sixel_escape(&data, cols, rows)
            };
            match escape {
                Some(escape) => escape,
                None => return Err(ImageError::UnsupportedFormat(path, protocol)),
            }
        }
        Protocol::Chafa => {
            let image = if animated_format {
                super::animation::decode_first_frame(&data)
            } else {
                super::sixel::decode_png(&data)
            };
            match image.and_then(|image| super::chafa::encode_chafa(&image, cols, rows)) {
                Some(lines) => {
                    text_lines = Some(lines);
                    String::new()
                }
                None => return Err(ImageError::UnsupportedFormat(path, protocol)),
            }
        }
    };
    // Auto-detection declines inside tmux (chafa needs no
    // passthrough), so this only wraps an explicitly chosen
    // graphics protocol.
    let escape = if in_tmux && protocol != Protocol::Chafa {
        wrap_tmux(&escape)
    } else {
        escape
    };
    Ok(Some(ImageLogo {
        escape,
        cols,
        rows,
        text_lines,
    }))
}

/// Is stdout a terminal? Only called when an image was requested.
pub fn stdout_is_tty() -> bool {
    unsafe { libc::isatty(1) == 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::FastMap;

    /// A real 1x1 transparent PNG.
    const PNG_1X1: &[u8] = include_bytes!("../../tests/fixtures/pixel.png");

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: FastMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(PNG_1X1), {
            // Cross-checked against the well-known 1x1 PNG encoding.
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII="
        });
    }

    #[test]
    fn kitty_escape_bytes() {
        let esc = kitty_escape(PNG_1X1, 32, 16);
        assert!(
            esc.starts_with("\x1b_Ga=T,f=100,t=d,c=32,r=16,C=1,q=2,m=0;"),
            "{esc:?}"
        );
        assert!(esc.ends_with("\x1b\\"), "{esc:?}");
        assert!(esc.contains(&base64_encode(PNG_1X1)));
        assert_eq!(esc.matches("\x1b_G").count(), 1);
    }

    #[test]
    fn kitty_escape_chunks_at_4096() {
        // 6000 bytes -> 8000 base64 chars -> chunks of 4096 + 3904.
        let data = vec![0xABu8; 6000];
        let esc = kitty_escape(&data, 10, 5);
        let parts: Vec<&str> = esc.split("\x1b\\").filter(|p| !p.is_empty()).collect();
        assert_eq!(parts.len(), 2, "{esc:.80}");
        assert!(parts[0].starts_with("\x1b_Ga=T,f=100,t=d,c=10,r=5,C=1,q=2,m=1;"));
        assert_eq!(parts[0].split(';').nth(1).unwrap().len(), 4096);
        assert!(parts[1].starts_with("\x1b_Gm=0;"));
        assert_eq!(parts[1].split(';').nth(1).unwrap().len(), 8000 - 4096);
    }

    /// The pre-optimization kitty_escape: full base64 string first,
    /// then copied out in 4096-char chunks. Kept as the reference the
    /// direct-encoding implementation must match byte for byte.
    fn kitty_escape_reference(png: &[u8], cols: usize, rows: usize) -> String {
        use std::fmt::Write as _;
        let payload = base64_encode(png);
        let mut out = String::with_capacity(payload.len() + payload.len() / 4096 * 16 + 48);
        let mut chunks = payload.as_bytes().chunks(4096).peekable();
        let mut first = true;
        while let Some(chunk) = chunks.next() {
            let more = u8::from(chunks.peek().is_some());
            if first {
                let _ = write!(
                    out,
                    "\x1b_Ga=T,f=100,t=d,c={cols},r={rows},C=1,q=2,m={more};"
                );
                first = false;
            } else {
                let _ = write!(out, "\x1b_Gm={more};");
            }
            out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
            out.push_str("\x1b\\");
        }
        if first {
            let _ = write!(
                out,
                "\x1b_Ga=T,f=100,t=d,c={cols},r={rows},C=1,q=2,m=0;\x1b\\"
            );
        }
        out
    }

    #[test]
    fn kitty_escape_matches_full_base64_reference() {
        // Empty, padding remainders, and both sides of the 3072-byte
        // (4096-char) chunk boundary, incl. an exact two-chunk payload.
        for len in [0, 1, 2, 3, 3071, 3072, 3073, 6144, 6000] {
            // Varied bytes, not a constant fill, so any reordering or
            // off-by-one in the direct encoder shows up.
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(
                kitty_escape(&data, 10, 5),
                kitty_escape_reference(&data, 10, 5),
                "len {len}"
            );
        }
    }

    #[test]
    fn iterm2_escape_bytes() {
        let esc = iterm2_escape(PNG_1X1, 32, 16);
        assert!(
            esc.starts_with("\x1b]1337;File=inline=1;width=32;height=16;preserveAspectRatio=1:"),
            "{esc:?}"
        );
        assert!(esc.contains(&base64_encode(PNG_1X1)));
        // BEL terminator, cursor normalized back to the origin row.
        assert!(esc.ends_with("\x07\x1b[15A\r"), "{esc:?}");
        let one_row = iterm2_escape(PNG_1X1, 32, 1);
        assert!(one_row.ends_with("\x07\r"), "{one_row:?}");
    }

    #[test]
    fn detect_from_env() {
        assert_eq!(
            detect_protocol(env(&[("KITTY_WINDOW_ID", "1")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_protocol(env(&[("TERM", "xterm-kitty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_protocol(env(&[("GHOSTTY_RESOURCES_DIR", "/usr/share/ghostty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_protocol(env(&[("TERM", "xterm-ghostty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_protocol(env(&[("TERM_PROGRAM", "WezTerm")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_protocol(env(&[("TERM_PROGRAM", "iTerm.app")])),
            Some(Protocol::Iterm2)
        );
        assert_eq!(
            detect_protocol(env(&[("LC_TERMINAL", "iTerm2")])),
            Some(Protocol::Iterm2)
        );
        // Plain terminals: ASCII fallback. Sixel terminals detect.
        assert_eq!(detect_protocol(env(&[("TERM", "xterm-256color")])), None);
        assert_eq!(
            detect_protocol(env(&[("TERM", "foot")])),
            Some(Protocol::Sixel)
        );
        assert_eq!(
            detect_protocol(env(&[("TERM", "mlterm-256color")])),
            Some(Protocol::Sixel)
        );
        assert_eq!(detect_protocol(env(&[])), None);
        // tmux hides the outer terminal: auto declines even in kitty.
        assert_eq!(
            detect_protocol(env(&[
                ("TMUX", "/tmp/tmux-1000/default,1,0"),
                ("KITTY_WINDOW_ID", "1")
            ])),
            None
        );
    }

    #[test]
    fn png_dimensions_and_sizing() {
        assert_eq!(png_dimensions(PNG_1X1), Some((1, 1)));
        assert_eq!(png_dimensions(b"not a png"), None);
        // Square image, default width: half as many rows (cell aspect).
        assert_eq!(resolve_size(None, None, Some((100, 100))), (32, 16));
        // Wide 4:1 image at 40 cols -> 5 rows.
        assert_eq!(resolve_size(Some(40), None, Some((400, 100))), (40, 5));
        // Tall image, rows given -> cols derived.
        assert_eq!(resolve_size(None, Some(20), Some((100, 400))), (10, 20));
        // Explicit both wins; unknown aspect uses 2:1 cells.
        assert_eq!(resolve_size(Some(10), Some(3), Some((100, 100))), (10, 3));
        assert_eq!(resolve_size(None, None, None), (32, 16));
        // Clamps.
        assert_eq!(
            resolve_size(Some(9999), Some(9999), None),
            (MAX_COLS, MAX_ROWS)
        );
        assert_eq!(resolve_size(Some(0), Some(0), None), (1, 1));
    }

    fn temp_png() -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("omni-fetch-image-test-{}.png", std::process::id()));
        std::fs::write(&path, PNG_1X1).unwrap();
        path
    }

    #[test]
    fn prepare_fallbacks() {
        let png = temp_png();
        let kitty = env(&[("TERM", "xterm-kitty")]);
        // Non-tty (pipe/file) and NO_COLOR: silent ASCII fallback,
        // the file is not even consulted.
        assert!(
            prepare_with_env(&png, None, None, ProtocolChoice::Auto, false, false, &kitty)
                .unwrap()
                .is_none()
        );
        assert!(
            prepare_with_env(&png, None, None, ProtocolChoice::Auto, true, true, &kitty)
                .unwrap()
                .is_none()
        );
        assert!(
            prepare_with_env(&png, None, None, ProtocolChoice::None, true, false, &kitty)
                .unwrap()
                .is_none()
        );
        // Plain terminal: auto falls back to chafa text cells.
        let plain = env(&[("TERM", "xterm-256color")]);
        let logo = prepare_with_env(
            &png,
            Some(4),
            Some(2),
            ProtocolChoice::Auto,
            true,
            false,
            &plain,
        )
        .unwrap()
        .expect("chafa image");
        assert!(logo.escape.is_empty());
        assert_eq!(logo.text_lines.as_ref().map(Vec::len), Some(2));
        // Inside tmux auto also lands on chafa (no passthrough).
        let tmux_plain = env(&[("TMUX", "/tmp/tmux,1,0"), ("TERM", "tmux-256color")]);
        let logo = prepare_with_env(
            &png,
            Some(4),
            Some(2),
            ProtocolChoice::Auto,
            true,
            false,
            &tmux_plain,
        )
        .unwrap()
        .expect("chafa image in tmux");
        assert!(logo.text_lines.is_some());
        // A dumb terminal is the one unsupported case left.
        let dumb = env(&[("TERM", "dumb")]);
        assert!(matches!(
            prepare_with_env(&png, None, None, ProtocolChoice::Auto, true, false, &dumb),
            Err(ImageError::UnsupportedTerminal)
        ));
        // Missing file.
        assert!(matches!(
            prepare_with_env(
                Path::new("/nonexistent/omni-fetch-logo.png"),
                None,
                None,
                ProtocolChoice::Auto,
                true,
                false,
                &kitty
            ),
            Err(ImageError::Unreadable(..))
        ));
        // Happy path, auto-detected kitty.
        let logo = prepare_with_env(&png, None, None, ProtocolChoice::Auto, true, false, &kitty)
            .unwrap()
            .expect("image");
        assert_eq!((logo.cols, logo.rows), (32, 16));
        assert!(logo.escape.starts_with("\x1b_G"));
        // Explicit protocol overrides detection (and tmux wrapping).
        let tmux = env(&[("TMUX", "/tmp/tmux,1,0"), ("TERM", "tmux-256color")]);
        let logo = prepare_with_env(
            &png,
            Some(8),
            Some(4),
            ProtocolChoice::Kitty,
            true,
            false,
            &tmux,
        )
        .unwrap()
        .expect("image");
        assert!(
            logo.escape.starts_with("\x1bPtmux;\x1b\x1b_G"),
            "{:?}",
            logo.escape
        );
        assert!(logo.escape.ends_with("\x1b\\"));
        std::fs::remove_file(&png).ok();
    }

    #[test]
    fn prepare_rejects_non_png_for_kitty() {
        let path =
            std::env::temp_dir().join(format!("omni-fetch-image-test-{}.jpg", std::process::id()));
        std::fs::write(&path, [0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap();
        let kitty = env(&[("TERM", "xterm-kitty")]);
        assert!(matches!(
            prepare_with_env(&path, None, None, ProtocolChoice::Auto, true, false, &kitty),
            Err(ImageError::UnsupportedFormat(_, Protocol::Kitty))
        ));
        // The same JPEG is fine for iTerm2, which decodes it itself.
        let logo = prepare_with_env(
            &path,
            None,
            None,
            ProtocolChoice::Iterm2,
            true,
            false,
            &kitty,
        )
        .unwrap()
        .expect("image");
        assert!(logo.escape.starts_with("\x1b]1337;"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn kitty_animation_escape_frames_and_control() {
        let anim = super::super::animation::decode_animation(include_bytes!(
            "../../tests/fixtures/anim.gif"
        ))
        .expect("gif");
        let esc = kitty_animation_escape(&anim, 4, 2, 42).expect("escape");
        // Root frame displayed with the image id, second frame
        // uploaded with its gap, root gap set, playback started
        // looping forever (GIF loop count 0 -> kitty v=1).
        assert!(
            esc.contains("\x1b_Ga=T,i=42,f=32,t=d,s=4,v=2,c=4,r=2,C=1,q=2,m=0;"),
            "{esc:?}"
        );
        assert!(
            esc.contains("\x1b_Ga=f,i=42,f=32,t=d,s=4,v=2,z=200,X=1,q=2,m=0;"),
            "{esc:?}"
        );
        assert!(
            esc.contains("\x1b_Ga=a,i=42,r=1,z=100,q=2\x1b\\"),
            "{esc:?}"
        );
        assert!(esc.ends_with("\x1b_Ga=a,i=42,s=3,v=1,q=2\x1b\\"), "{esc:?}");
        // Single-frame and zero-id animations are rejected.
        let mut one = anim.clone();
        one.frames.truncate(1);
        assert!(kitty_animation_escape(&one, 4, 2, 42).is_none());
        assert!(kitty_animation_escape(&anim, 4, 2, 0).is_none());
    }

    #[test]
    fn prepare_animated_gif_and_apng() {
        let kitty = env(&[("TERM", "xterm-kitty")]);
        for (name, bytes) in [
            (
                "anim.gif",
                include_bytes!("../../tests/fixtures/anim.gif").as_slice(),
            ),
            (
                "anim.png",
                include_bytes!("../../tests/fixtures/anim.png").as_slice(),
            ),
        ] {
            let path = std::env::temp_dir().join(format!(
                "omni-fetch-image-test-{}-{name}",
                std::process::id()
            ));
            std::fs::write(&path, bytes).unwrap();
            // Kitty: terminal-driven animation.
            let logo = prepare_with_env(
                &path,
                Some(4),
                Some(2),
                ProtocolChoice::Kitty,
                true,
                false,
                &kitty,
            )
            .unwrap()
            .expect("animated image");
            assert!(logo.escape.contains("a=f,i="), "{name}: {:?}", logo.escape);
            assert!(logo.escape.contains("a=a,i="), "{name}");
            assert!(logo.escape.contains(",s=3,"), "{name}");
            // Sixel and chafa: static first frame.
            let logo = prepare_with_env(
                &path,
                Some(4),
                Some(2),
                ProtocolChoice::Sixel,
                true,
                false,
                &kitty,
            )
            .unwrap()
            .expect("sixel first frame");
            assert!(logo.escape.starts_with("\x1b7\x1bP"), "{name}");
            let logo = prepare_with_env(
                &path,
                Some(4),
                Some(2),
                ProtocolChoice::Chafa,
                true,
                false,
                &kitty,
            )
            .unwrap()
            .expect("chafa first frame");
            let lines = logo.text_lines.expect("chafa lines");
            assert_eq!(lines.len(), 2, "{name}");
            assert!(
                lines[0].contains("\x1b[38;2;255;0;0m"),
                "{name}: {:?}",
                lines[0]
            );
            std::fs::remove_file(&path).ok();
        }
    }
}
