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

use std::fmt::{Arguments, Write as _};
use std::path::{Path, PathBuf};

/// Largest image we will read and base64-encode. A logo bigger than
/// this is a mistake, not a logo; it falls back to ASCII.
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Largest pixel count accepted, matching the built-in PNG and
/// GIF decoder caps. A small file can still declare enormous
/// dimensions (a 1,000,000x1,000,000 PNG compresses to almost
/// nothing); handing that to a terminal decoder is the bomb, so
/// the declared size is checked before any protocol sees it.
const MAX_IMAGE_PIXELS: u64 = 16_777_216;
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
    /// Declared dimensions exceed [`MAX_IMAGE_PIXELS`].
    DimensionsTooLarge(PathBuf),
    /// Terminal cannot decode this format without our help (e.g. a
    /// JPEG on the kitty protocol, which only takes PNG directly).
    UnsupportedFormat(PathBuf, Protocol),
    /// Not a PNG, JPEG or GIF at all (empty file, text renamed to
    /// `.png`, truncated header), whatever the protocol.
    InvalidFormat(PathBuf),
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
            Self::DimensionsTooLarge(path) => write!(
                f,
                "image {} dimensions exceed {} pixels",
                path.display(),
                MAX_IMAGE_PIXELS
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
            Self::InvalidFormat(path) => {
                write!(f, "image {} is not a PNG, JPEG or GIF", path.display())
            }
        }
    }
}

/// Detect an image-capable terminal from the environment. `get` is
/// injected so tests do not mutate the process environment.
///
/// Inside tmux the outer terminal is not reliably visible and image
/// escapes need DCS passthrough, so auto-detection declines; an
/// explicit protocol choice still works there with `allow-passthrough on`.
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

/// JPEG pixel size from the first start-of-frame segment, without
/// decoding. The scan stops at the first scan or EOI; a frame
/// header always precedes both in a decodable file.
fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut pos = 2usize;
    loop {
        if data.get(pos) != Some(&0xFF) {
            return None;
        }
        while data.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let marker = *data.get(pos)?;
        pos += 1;
        match marker {
            0x00 | 0xD8 | 0xD9 | 0xDA => return None,
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let len = u16::from_be_bytes(data.get(pos..pos + 2)?.try_into().ok()?) as usize;
        if len < 2 || pos + len > data.len() {
            return None;
        }
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let segment = &data[pos + 2..pos + len];
            if segment.len() < 5 {
                return None;
            }
            let height = u32::from(u16::from_be_bytes(segment[1..3].try_into().ok()?));
            let width = u32::from(u16::from_be_bytes(segment[3..5].try_into().ok()?));
            return (width > 0 && height > 0).then_some((width, height));
        }
        pos += len;
    }
}

/// Declared pixel size for the formats with a readable header.
fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    png_dimensions(data)
        .or_else(|| super::animation::gif_dimensions(data))
        .or_else(|| jpeg_dimensions(data))
}

fn dimensions_over_cap(dimensions: Option<(u32, u32)>) -> bool {
    dimensions
        .is_some_and(|(width, height)| u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS)
}

/// Structural PNG check for explicit `--image`, matching what the
/// built-in decoder accepts: one IHDR first with a valid bit
/// depth / colour type pair, a PLTE before IDAT
/// for palette images, consecutive IDAT chunks, IEND exactly at
/// the end, and IDAT that inflates to exactly the scanline bytes
/// the header declares. The inflate is capped at that expected
/// size, so a zlib bomb in a small image fails instead of
/// expanding. Chunk CRCs are not verified, matching the built-in
/// decoder's leniency. Callers check the pixel cap first, which
/// bounds the expected size.
fn png_structure_ok(data: &[u8]) -> bool {
    if !is_png(data) {
        return false;
    }
    let mut pos = 8usize;
    let mut first = true;
    let mut ihdr: Option<(u32, u32, u8, u8, bool)> = None;
    let mut seen_plte = false;
    let mut seen_trns = false;
    let mut idat: Vec<u8> = Vec::new();
    let mut idat_done = false;
    loop {
        let Some(header) = data.get(pos..pos + 8) else {
            return false;
        };
        let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let kind = &header[4..8];
        if !kind.iter().all(u8::is_ascii_alphabetic) {
            return false;
        }
        let Some(end) = pos
            .checked_add(8)
            .and_then(|p| p.checked_add(len))
            .and_then(|p| p.checked_add(4))
        else {
            return false;
        };
        if end > data.len() {
            return false;
        }
        let chunk = &data[pos + 8..pos + 8 + len];
        if first && (kind != b"IHDR" || len != 13) {
            return false;
        }
        first = false;
        match kind {
            b"IHDR" => {
                if ihdr.is_some() || len != 13 {
                    return false;
                }
                let width = u32::from_be_bytes(chunk[0..4].try_into().unwrap());
                let height = u32::from_be_bytes(chunk[4..8].try_into().unwrap());
                let (bit_depth, color_type) = (chunk[8], chunk[9]);
                let depth_ok = match color_type {
                    0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
                    3 => matches!(bit_depth, 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(bit_depth, 8 | 16),
                    _ => false,
                };
                // Compression and filter methods are defined as
                // 0. Interlace is 0 (none) or 1 (Adam7); the
                // built-in decoder handles both, and kitty and
                // iTerm2 decode the file in the terminal anyway.
                if width == 0
                    || height == 0
                    || !depth_ok
                    || chunk[10] != 0
                    || chunk[11] != 0
                    || chunk[12] > 1
                {
                    return false;
                }
                ihdr = Some((width, height, bit_depth, color_type, chunk[12] == 1));
            }
            b"PLTE" => {
                let Some((_, _, bit_depth, color_type, _)) = ihdr else {
                    return false;
                };
                if seen_plte
                    || !idat.is_empty()
                    || len == 0
                    || len % 3 != 0
                    || matches!(color_type, 0 | 4)
                    || (color_type == 3 && len / 3 > 1usize << bit_depth)
                {
                    return false;
                }
                seen_plte = true;
            }
            b"tRNS" => {
                if seen_trns || !idat.is_empty() {
                    return false;
                }
                seen_trns = true;
            }
            b"IDAT" => {
                if idat_done {
                    return false;
                }
                idat.extend_from_slice(chunk);
            }
            b"IEND" => {
                if len != 0 || end != data.len() || idat.is_empty() {
                    return false;
                }
                let Some((width, height, bit_depth, color_type, interlace)) = ihdr else {
                    return false;
                };
                if color_type == 3 && !seen_plte {
                    return false;
                }
                let channels = match color_type {
                    0 | 3 => 1usize,
                    2 => 3,
                    4 => 2,
                    _ => 4,
                };
                // Scanline layout: one full-size pass, or the
                // seven Adam7 passes at their own widths. Empty
                // passes contribute no rows.
                let passes: &[(usize, usize, usize, usize)] = if interlace {
                    &[
                        (0, 0, 8, 8),
                        (4, 0, 8, 8),
                        (0, 4, 4, 8),
                        (2, 0, 4, 4),
                        (0, 2, 2, 4),
                        (1, 0, 2, 2),
                        (0, 1, 1, 2),
                    ]
                } else {
                    &[(0, 0, 1, 1)]
                };
                let mut layout: Vec<(usize, usize)> = Vec::new();
                let mut expected = 0usize;
                for &(x0, y0, xs, ys) in passes {
                    let pass_width = (width as usize).saturating_sub(x0).div_ceil(xs);
                    let pass_height = (height as usize).saturating_sub(y0).div_ceil(ys);
                    if pass_width == 0 || pass_height == 0 {
                        continue;
                    }
                    let row_bytes = (pass_width * channels * bit_depth as usize).div_ceil(8);
                    let Some(span) = (row_bytes + 1).checked_mul(pass_height) else {
                        return false;
                    };
                    let Some(total) = expected.checked_add(span) else {
                        return false;
                    };
                    expected = total;
                    layout.push((row_bytes, pass_height));
                }
                let Some(raw) = crate::inflate::zlib_inflate(&idat, expected) else {
                    return false;
                };
                if raw.len() != expected {
                    return false;
                }
                let mut offset = 0usize;
                for (row_bytes, pass_height) in layout {
                    let span = (row_bytes + 1) * pass_height;
                    if !raw[offset..offset + span]
                        .chunks_exact(row_bytes + 1)
                        .all(|row| row[0] <= 4)
                    {
                        return false;
                    }
                    offset += span;
                }
                return true;
            }
            _ => {
                if !idat.is_empty() {
                    idat_done = true;
                }
                // Unknown critical chunk: the image cannot be
                // rendered safely, as in the built-in decoder.
                if kind[0].is_ascii_uppercase() {
                    return false;
                }
            }
        }
        pos = end;
    }
}

/// Structural JPEG check for explicit `--image`: SOI, well-formed
/// marker segments that fit the file, a start-of-frame with
/// non-zero dimensions, at least one scan, and EOI ending the
/// entropy data. `FF D8 FF` followed by garbage fails, as does a
/// file cut before EOI. Entropy bytes are walked, not decoded:
/// `FF 00` is a stuffed byte, `FF D0..D7` restart markers, any
/// other marker ends the scan (progressive JPEGs scan again).
fn jpeg_structure_ok(data: &[u8]) -> bool {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return false;
    }
    let mut pos = 2usize;
    let mut seen_sof = false;
    let mut seen_scan = false;
    loop {
        // Markers are FF-prefixed; padding FFs may repeat.
        if data.get(pos) != Some(&0xFF) {
            return false;
        }
        while data.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let Some(&marker) = data.get(pos) else {
            return false;
        };
        pos += 1;
        match marker {
            // Stuffed byte or a second SOI outside entropy data.
            0x00 | 0xD8 => return false,
            0xD9 => return seen_sof && seen_scan,
            // Standalone markers carry no length (TEM, RSTn).
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let Some(len_bytes) = data.get(pos..pos + 2) else {
            return false;
        };
        let len = u16::from_be_bytes(len_bytes.try_into().unwrap()) as usize;
        if len < 2 || pos + len > data.len() {
            return false;
        }
        let segment = &data[pos + 2..pos + len];
        // Start of frame (all SOFn except DHT/JPG/DAC): precision,
        // height, width.
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if segment.len() < 5 {
                return false;
            }
            let height = u16::from_be_bytes(segment[1..3].try_into().unwrap());
            let width = u16::from_be_bytes(segment[3..5].try_into().unwrap());
            if width == 0 || height == 0 {
                return false;
            }
            seen_sof = true;
        }
        pos += len;
        if marker == 0xDA {
            // Start of scan: entropy data until the next real marker.
            if !seen_sof {
                return false;
            }
            seen_scan = true;
            loop {
                let Some(&byte) = data.get(pos) else {
                    return false;
                };
                if byte != 0xFF {
                    pos += 1;
                    continue;
                }
                match data.get(pos + 1) {
                    Some(0x00) => pos += 2,
                    Some(0xD0..=0xD7) => pos += 2,
                    Some(0xFF) => pos += 1,
                    Some(_) => break,
                    None => return false,
                }
            }
        }
    }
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

#[allow(dead_code)] // Public library API.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    base64_encode_into(data, &mut out);
    out
}

/// One complete graphics output, optionally written inside a tmux DCS.
/// Only protocol ESC bytes need doubling; base64 never contains ESC.
struct GraphicsEscape {
    out: String,
    tmux: bool,
}

impl GraphicsEscape {
    fn new(capacity: usize, tmux: bool) -> Self {
        let mut out = String::with_capacity(capacity + if tmux { 9 } else { 0 });
        if tmux {
            out.push_str("\x1bPtmux;");
        }
        Self { out, tmux }
    }

    fn esc(&mut self, suffix: &str) {
        if self.tmux {
            self.out.push('\x1b');
        }
        self.out.push('\x1b');
        self.out.push_str(suffix);
    }

    fn finish(mut self) -> String {
        if self.tmux {
            self.out.push_str("\x1b\\");
        }
        self.out
    }
}

const KITTY_CHUNK_BYTES: usize = 3072;

/// Capacity for one transmission, including the first control header
/// and space for each continuation's (possibly doubled) APC and ST.
fn kitty_capacity(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4 + bytes.div_ceil(KITTY_CHUNK_BYTES).saturating_sub(1) * 11 + 112
}

/// Append one kitty graphics transmission: `control` is the
/// comma-separated control data without the chunking `m` key, which
/// is appended here. Payload is base64 in chunks of at most 4096
/// chars (3072 input bytes, a multiple of 3, so only the final
/// chunk can carry padding), `m=1` on all but the last chunk.
fn kitty_transmit(out: &mut GraphicsEscape, control: Arguments<'_>, data: &[u8]) {
    // Emit the first header even for an empty payload.
    out.esc("_G");
    let _ = write!(out.out, "{control},");
    let mut remaining = data;
    while remaining.len() > KITTY_CHUNK_BYTES {
        let (chunk, rest) = remaining.split_at(KITTY_CHUNK_BYTES);
        out.out.push_str("m=1;");
        base64_encode_into(chunk, &mut out.out);
        out.esc("\\");
        out.esc("_G");
        remaining = rest;
    }
    out.out.push_str("m=0;");
    base64_encode_into(remaining, &mut out.out);
    out.esc("\\");
}

/// kitty graphics protocol, direct PNG transmission.
/// `a=T` transmit+display, `f=100` PNG, `t=d` direct, `c`/`r` cell
/// size, `C=1` do not move the cursor, `q=2` suppress the terminal's
/// OK/error reply (it would otherwise land in the shell prompt).
#[allow(dead_code)] // Public library API.
pub fn kitty_escape(png: &[u8], cols: usize, rows: usize) -> String {
    kitty_png(png, cols, rows, false)
}

fn kitty_png(png: &[u8], cols: usize, rows: usize, tmux: bool) -> String {
    let mut out = GraphicsEscape::new(kitty_capacity(png.len()), tmux);
    kitty_transmit(
        &mut out,
        format_args!("a=T,f=100,t=d,c={cols},r={rows},C=1,q=2"),
        png,
    );
    out.finish()
}

/// kitty graphics protocol, raw RGBA transmission (`f=32`), for
/// decoded GIF/APNG frames and single-frame fallbacks.
#[allow(dead_code)] // Public library API.
pub fn kitty_rgba_escape(image: &super::sixel::RgbaImage, cols: usize, rows: usize) -> String {
    kitty_rgba(image, cols, rows, false)
}

fn kitty_rgba(image: &super::sixel::RgbaImage, cols: usize, rows: usize, tmux: bool) -> String {
    let mut out = GraphicsEscape::new(kitty_capacity(image.pixels.len()), tmux);
    kitty_transmit(
        &mut out,
        format_args!(
            "a=T,f=32,t=d,s={},v={},c={cols},r={rows},C=1,q=2",
            image.width, image.height
        ),
        &image.pixels,
    );
    out.finish()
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
#[allow(dead_code)] // Public library API.
pub fn kitty_animation_escape(
    anim: &super::animation::AnimatedImage,
    cols: usize,
    rows: usize,
    image_id: u32,
) -> Option<String> {
    kitty_animation(anim, cols, rows, image_id, false)
}

fn kitty_animation(
    anim: &super::animation::AnimatedImage,
    cols: usize,
    rows: usize,
    image_id: u32,
    tmux: bool,
) -> Option<String> {
    let count = anim.frames.len();
    if count < 2 || image_id == 0 {
        return None;
    }
    let (fw, fh) = animation_frame_size(anim.width, anim.height, cols, rows, count);
    if fw == 0 || fh == 0 {
        return None;
    }
    let frame_bytes = fw as usize * fh as usize * 4;
    let mut out = GraphicsEscape::new(kitty_capacity(frame_bytes) * count + 96, tmux);
    for (index, frame) in anim.frames.iter().enumerate() {
        let image = &frame.image;
        let resized;
        let pixels = if (image.width, image.height) == (fw, fh) {
            if image.pixels.len() != frame_bytes {
                return None;
            }
            &image.pixels
        } else {
            resized = super::animation::resize_nearest(image, fw, fh)?;
            &resized.pixels
        };
        if index == 0 {
            kitty_transmit(
                &mut out,
                format_args!("a=T,i={image_id},f=32,t=d,s={fw},v={fh},c={cols},r={rows},C=1,q=2"),
                pixels,
            );
        } else {
            kitty_transmit(
                &mut out,
                format_args!(
                    "a=f,i={image_id},f=32,t=d,s={fw},v={fh},z={},X=1,q=2",
                    frame.delay_ms
                ),
                pixels,
            );
        }
    }
    // Root frame gap, then start looping playback.
    out.esc("_G");
    let _ = write!(
        out.out,
        "a=a,i={image_id},r=1,z={},q=2",
        anim.frames[0].delay_ms
    );
    out.esc("\\");
    let loops = if anim.loop_count == 0 {
        1
    } else {
        anim.loop_count.saturating_add(1)
    };
    out.esc("_G");
    let _ = write!(out.out, "a=a,i={image_id},s=3,v={loops},q=2");
    out.esc("\\");
    Some(out.finish())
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
#[allow(dead_code)] // Public library API.
pub fn iterm2_escape(data: &[u8], cols: usize, rows: usize) -> String {
    iterm2(data, cols, rows, false)
}

fn iterm2(data: &[u8], cols: usize, rows: usize, tmux: bool) -> String {
    let mut out = GraphicsEscape::new(data.len().div_ceil(3) * 4 + 128, tmux);
    out.esc("]");
    let _ = write!(
        out.out,
        "1337;File=inline=1;width={cols};height={rows};preserveAspectRatio=1:"
    );
    base64_encode_into(data, &mut out.out);
    out.out.push('\x07');
    if rows > 1 {
        out.esc("[");
        let _ = write!(out.out, "{}A", rows - 1);
    }
    out.out.push('\r');
    out.finish()
}

/// Wrap an escape sequence in tmux DCS passthrough (`ESC` doubled),
/// for explicit-protocol use inside tmux with `allow-passthrough on`.
fn wrap_tmux(escape: &str) -> String {
    // Sixel's encoder returns an already assembled escape. Copy the
    // ESC-free spans as slices, not character by character.
    let mut spans = escape.split('\x1b');
    let mut out = GraphicsEscape::new(escape.len() + 4, true);
    out.out.push_str(spans.next().unwrap_or_default());
    for span in spans {
        out.esc(span);
    }
    out.finish()
}

/// Check an explicitly requested (`--image`) file before the run:
/// readable, regular, within the size cap, and really a PNG, JPEG
/// or GIF (structure checked, so an empty file, text renamed to
/// `.png`, header-plus-garbage and truncated files fail). An
/// explicit protocol narrows the formats the
/// same way [`prepare`] does. This runs regardless of tty/JSON/
/// export, where `prepare` itself is skipped or suppressed: a typo
/// in an explicit path is an error, not a silent ASCII fallback.
/// A config-sourced image keeps the soft fallback and never comes
/// through here.
pub fn validate_image_file(path: &Path, choice: ProtocolChoice) -> Result<(), ImageError> {
    let path = expand_home(path);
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
    // Beyond the magic bytes: a PNG needs its full chunk structure
    // through IEND, a GIF a decodable first frame, a JPEG its
    // marker segments, a frame, a scan and EOI. Header-plus-garbage
    // and truncated files are errors, not silent fallbacks.
    // The PNG check inflates IDAT capped at the declared size, so
    // the pixel cap goes first for PNG. Other formats keep the
    // format check first, so garbage stays InvalidFormat.
    if is_png(&data) && dimensions_over_cap(png_dimensions(&data)) {
        return Err(ImageError::DimensionsTooLarge(path));
    }
    let format_ok = if is_png(&data) {
        png_structure_ok(&data)
    } else if super::animation::is_gif(&data) {
        super::animation::decode_first_frame(&data).is_some()
    } else {
        jpeg_structure_ok(&data)
    };
    if !format_ok {
        return Err(ImageError::InvalidFormat(path));
    }
    if dimensions_over_cap(image_dimensions(&data)) {
        return Err(ImageError::DimensionsTooLarge(path));
    }
    let protocol = match choice {
        ProtocolChoice::Kitty => Some(Protocol::Kitty),
        ProtocolChoice::Sixel => Some(Protocol::Sixel),
        ProtocolChoice::Chafa => Some(Protocol::Chafa),
        ProtocolChoice::Auto | ProtocolChoice::Iterm2 | ProtocolChoice::None => None,
    };
    if let Some(protocol) = protocol
        && !is_png(&data)
        && !super::animation::is_gif(&data)
    {
        return Err(ImageError::UnsupportedFormat(path, protocol));
    }
    Ok(())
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
    if dimensions_over_cap(image_dimensions(&data)) {
        return Err(ImageError::DimensionsTooLarge(path));
    }
    let dimensions = png_dimensions(&data).or_else(|| super::animation::gif_dimensions(&data));
    let (cols, rows) = resolve_size(cols, rows, dimensions);
    let mut text_lines = None;
    // Auto-detection declines inside tmux (chafa needs no passthrough).
    let escape = match protocol {
        Protocol::Kitty => {
            if animated_format {
                // GIF/APNG: decode and let the terminal animate.
                // Over the decoder caps, the first frame still shows.
                match super::animation::decode_animation(&data) {
                    Some(anim) if anim.frames.len() > 1 => {
                        match kitty_animation(&anim, cols, rows, fresh_image_id(), in_tmux) {
                            Some(escape) => escape,
                            None => return Err(ImageError::UnsupportedFormat(path, protocol)),
                        }
                    }
                    Some(anim) => kitty_rgba(&anim.frames[0].image, cols, rows, in_tmux),
                    None => match super::animation::decode_first_frame(&data) {
                        Some(frame) => kitty_rgba(&frame, cols, rows, in_tmux),
                        None => return Err(ImageError::UnsupportedFormat(path, protocol)),
                    },
                }
            } else {
                kitty_png(&data, cols, rows, in_tmux)
            }
        }
        Protocol::Iterm2 => iterm2(&data, cols, rows, in_tmux),
        Protocol::Sixel => {
            let escape = if animated_format {
                super::animation::decode_first_frame(&data)
                    .and_then(|frame| super::sixel::encode_sixel(&frame, cols, rows))
            } else {
                super::sixel::sixel_escape(&data, cols, rows)
            };
            match escape {
                Some(escape) if in_tmux => wrap_tmux(&escape),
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

    /// A structurally complete 1x1 JPEG: SOI, JFIF APP0, SOF0,
    /// SOS, entropy bytes with a stuffed FF, EOI.
    const JPEG_1X1: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF,
        0xC0, 0, 17, 8, 0, 1, 0, 1, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xFF, 0xDA, 0, 12, 3, 1,
        0, 2, 0x11, 3, 0x11, 0, 0x3F, 0, 0x00, 0xFF, 0x00, 0x7F, 0xFF, 0xD9,
    ];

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

    fn tmux_reference(escape: &str) -> String {
        format!("\x1bPtmux;{}\x1b\\", escape.replace('\x1b', "\x1b\x1b"))
    }

    #[test]
    fn kitty_escape_matches_full_base64_reference() {
        // Empty, padding remainders, and both sides of the 3072-byte
        // (4096-char) chunk boundary, incl. an exact two-chunk payload.
        for len in [0, 1, 2, 3, 3071, 3072, 3073, 6144, 6000] {
            // Varied bytes, not a constant fill, so any reordering or
            // off-by-one in the direct encoder shows up.
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            let expected = kitty_escape_reference(&data, 10, 5);
            assert_eq!(kitty_escape(&data, 10, 5), expected, "len {len}");
            assert_eq!(
                kitty_png(&data, 10, 5, true),
                tmux_reference(&expected),
                "tmux len {len}"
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
        assert_eq!(iterm2(PNG_1X1, 32, 1, true), tmux_reference(&one_row));
        assert_eq!(iterm2(PNG_1X1, 32, 16, true), tmux_reference(&esc));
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
        std::fs::write(&path, JPEG_1X1).unwrap();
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
    fn validate_image_file_rejects_missing_empty_and_fake() {
        // Explicit `--image` is checked even where `prepare` would
        // be suppressed (pipe, JSON, export).
        assert!(matches!(
            validate_image_file(
                Path::new("/nonexistent/omni-fetch-logo.png"),
                ProtocolChoice::Auto
            ),
            Err(ImageError::Unreadable(..))
        ));
        let dir = std::env::temp_dir().join(format!("omni-fetch-validate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(matches!(
            validate_image_file(&empty, ProtocolChoice::Auto),
            Err(ImageError::InvalidFormat(_))
        ));
        let fake = dir.join("fake.png");
        std::fs::write(&fake, b"not a png").unwrap();
        assert!(matches!(
            validate_image_file(&fake, ProtocolChoice::Auto),
            Err(ImageError::InvalidFormat(_))
        ));
        // A JPEG is a real image for auto/iTerm2, but not for an
        // explicit kitty/sixel/chafa protocol.
        let jpeg = dir.join("photo.jpg");
        std::fs::write(&jpeg, JPEG_1X1).unwrap();
        assert!(validate_image_file(&jpeg, ProtocolChoice::Auto).is_ok());
        assert!(validate_image_file(&jpeg, ProtocolChoice::Iterm2).is_ok());
        assert!(matches!(
            validate_image_file(&jpeg, ProtocolChoice::Kitty),
            Err(ImageError::UnsupportedFormat(_, Protocol::Kitty))
        ));
        let png = dir.join("pixel.png");
        std::fs::write(&png, PNG_1X1).unwrap();
        assert!(validate_image_file(&png, ProtocolChoice::Auto).is_ok());
        // Magic bytes plus garbage, and truncated files, fail too:
        // the header alone used to pass all of these.
        for (name, bytes) in [
            ("garbage.gif", b"GIF89a...garbage".as_slice()),
            ("garbage.jpg", b"\xFF\xD8\xFF...garbage".as_slice()),
            ("cut.jpg", &JPEG_1X1[..JPEG_1X1.len() - 4]),
            ("cut.png", &PNG_1X1[..PNG_1X1.len() - 10]),
            ("header.png", &PNG_1X1[..33]),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(
                matches!(
                    validate_image_file(&path, ProtocolChoice::Auto),
                    Err(ImageError::InvalidFormat(_))
                ),
                "{name} must be rejected"
            );
        }
        // Declared dimensions past the pixel cap are rejected
        // whatever the protocol: a 1,000,000x1,000,000 PNG header
        // on a 1x1 file, and a 65535x65535 JPEG frame.
        let mut bomb = PNG_1X1.to_vec();
        bomb[16..20].copy_from_slice(&1_000_000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&1_000_000u32.to_be_bytes());
        let bomb_path = dir.join("bomb.png");
        std::fs::write(&bomb_path, &bomb).unwrap();
        for choice in [
            ProtocolChoice::Auto,
            ProtocolChoice::Chafa,
            ProtocolChoice::Kitty,
            ProtocolChoice::Iterm2,
        ] {
            assert!(
                matches!(
                    validate_image_file(&bomb_path, choice),
                    Err(ImageError::DimensionsTooLarge(_))
                ),
                "{choice:?} must reject the PNG bomb"
            );
        }
        assert!(matches!(
            prepare_with_env(
                &bomb_path,
                None,
                None,
                ProtocolChoice::Chafa,
                true,
                false,
                env(&[])
            ),
            Err(ImageError::DimensionsTooLarge(_))
        ));
        let mut jpeg_bomb = JPEG_1X1.to_vec();
        let sof = jpeg_bomb
            .windows(2)
            .position(|pair| pair == [0xFF, 0xC0])
            .expect("SOF0 marker");
        jpeg_bomb[sof + 5..sof + 7].copy_from_slice(&65535u16.to_be_bytes());
        jpeg_bomb[sof + 7..sof + 9].copy_from_slice(&65535u16.to_be_bytes());
        let jpeg_bomb_path = dir.join("bomb.jpg");
        std::fs::write(&jpeg_bomb_path, &jpeg_bomb).unwrap();
        assert!(matches!(
            validate_image_file(&jpeg_bomb_path, ProtocolChoice::Auto),
            Err(ImageError::DimensionsTooLarge(_))
        ));
        // A real GIF passes through the first-frame decode.
        let gif = dir.join("anim.gif");
        std::fs::write(&gif, include_bytes!("../../tests/fixtures/anim.gif")).unwrap();
        assert!(validate_image_file(&gif, ProtocolChoice::Auto).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_image_file_rejects_png_anomalies() {
        // Structural anomalies the built-in decoder refuses must
        // fail the explicit check too, not fall back silently.
        let dir = std::env::temp_dir().join(format!("omni-fetch-png-anom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut dup_ihdr = PNG_1X1[..33].to_vec();
        dup_ihdr.extend_from_slice(&PNG_1X1[8..]);
        let mut no_plte = PNG_1X1.to_vec();
        no_plte[25] = 3; // palette colour type, no PLTE chunk
        let mut bad_depth = PNG_1X1.to_vec();
        bad_depth[24] = 3; // not a PNG bit depth
        let mut bad_interlace = PNG_1X1.to_vec();
        bad_interlace[28] = 2; // not a PNG interlace method
        // IDAT inflating far past the declared 1x1 scanlines.
        let mut bomb = PNG_1X1[..33].to_vec();
        let mut zlib = vec![0x78, 0x01, 0x01];
        zlib.extend_from_slice(&1000u16.to_le_bytes());
        zlib.extend_from_slice(&(!1000u16).to_le_bytes());
        zlib.extend_from_slice(&[0u8; 1000]);
        zlib.extend_from_slice(&[0, 0, 0, 0]);
        bomb.extend_from_slice(&(zlib.len() as u32).to_be_bytes());
        bomb.extend_from_slice(b"IDAT");
        bomb.extend_from_slice(&zlib);
        bomb.extend_from_slice(&[0, 0, 0, 0]);
        bomb.extend_from_slice(&PNG_1X1[PNG_1X1.len() - 12..]);
        for (name, bytes) in [
            ("dup_ihdr.png", dup_ihdr),
            ("no_plte.png", no_plte),
            ("bad_depth.png", bad_depth),
            ("bad_interlace.png", bad_interlace),
            ("zlib_bomb.png", bomb),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            assert!(
                matches!(
                    validate_image_file(&path, ProtocolChoice::Auto),
                    Err(ImageError::InvalidFormat(_))
                ),
                "{name} must be rejected"
            );
        }
        // A valid Adam7 file passes for every protocol: the
        // built-in decoder handles the passes, and kitty and
        // iTerm2 hand the file to the terminal. At 1x1 only the
        // first pass carries a pixel, so the scanlines match the
        // plain fixture.
        let mut interlaced = PNG_1X1.to_vec();
        interlaced[28] = 1;
        let path = dir.join("interlaced.png");
        std::fs::write(&path, &interlaced).unwrap();
        for choice in [
            ProtocolChoice::Auto,
            ProtocolChoice::Kitty,
            ProtocolChoice::Iterm2,
            ProtocolChoice::Sixel,
            ProtocolChoice::Chafa,
        ] {
            assert!(
                validate_image_file(&path, choice).is_ok(),
                "{choice:?} must accept Adam7"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(
            kitty_animation(&anim, 4, 2, 42, true).unwrap(),
            tmux_reference(&esc)
        );
        // Borrowing unchanged pixels must still reject malformed later frames.
        let mut malformed = anim.clone();
        malformed.frames[1].image.pixels.pop();
        assert!(kitty_animation_escape(&malformed, 4, 2, 42).is_none());
        // Single-frame and zero-id animations are rejected.
        let mut one = anim.clone();
        one.frames.truncate(1);
        assert!(kitty_animation_escape(&one, 4, 2, 42).is_none());
        assert!(kitty_animation_escape(&anim, 4, 2, 0).is_none());
    }

    #[test]
    fn kitty_animation_resizes_and_chunks_each_frame() {
        use super::super::animation::{AnimatedImage, Frame};
        use super::super::sixel::RgbaImage;

        let mut anim = AnimatedImage {
            width: 80,
            height: 40,
            frames: Vec::new(),
            loop_count: 3,
        };
        for delay_ms in [10, 20] {
            let pixels = (0..40)
                .flat_map(|y| (0..80).flat_map(move |x| [x, y, delay_ms as u8, 255]))
                .collect();
            anim.frames.push(Frame {
                image: RgbaImage {
                    width: 80,
                    height: 40,
                    pixels,
                },
                delay_ms,
            });
        }

        let escape = kitty_animation_escape(&anim, 4, 2, 7).unwrap();
        let mut packets = escape.split_terminator("\x1b\\");
        for (delay, control) in [
            (10, "\x1b_Ga=T,i=7,f=32,t=d,s=40,v=20,c=4,r=2,C=1,q=2,m=1;"),
            (20, "\x1b_Ga=f,i=7,f=32,t=d,s=40,v=20,z=20,X=1,q=2,m=1;"),
        ] {
            // Half-size nearest-neighbour selects odd source coordinates.
            let pixels: Vec<u8> = (1..40)
                .step_by(2)
                .flat_map(|y| (1..80).step_by(2).flat_map(move |x| [x, y, delay, 255]))
                .collect();
            let payload = base64_encode(&pixels);
            assert_eq!(
                packets.next().unwrap(),
                format!("{control}{}", &payload[..4096])
            );
            assert_eq!(
                packets.next().unwrap(),
                format!("\x1b_Gm=0;{}", &payload[4096..])
            );
        }
        assert_eq!(packets.next(), Some("\x1b_Ga=a,i=7,r=1,z=10,q=2"));
        assert_eq!(packets.next(), Some("\x1b_Ga=a,i=7,s=3,v=4,q=2"));
        assert_eq!(packets.next(), None);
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
