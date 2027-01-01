//! Sixel logos: a small self-contained PNG decoder plus a sixel encoder.
//!
//! Unlike kitty / iTerm2 (see [`super::image`]), sixel needs actual
//! pixels, so this module carries the decoder the rest of the project
//! avoids. It is std-only, like everything else here: the zlib stream
//! in `IDAT` is inflated by hand (stored, fixed-Huffman and
//! dynamic-Huffman deflate blocks) and the scanlines are unfiltered
//! and expanded to RGBA8.
//!
//! Supported PNG subset (anything else returns `None`, so the caller
//! falls back to the ASCII logo):
//!
//! * color types 0 (gray), 2 (RGB), 3 (palette), 4 (gray+alpha),
//!   6 (RGBA);
//! * bit depths 8 and 16 (16 is reduced to the high byte) for all of
//!   those, plus 1/2/4 for palette and gray (gray samples are scaled
//!   to 0..=255);
//! * `PLTE` and `tRNS` (palette alpha, gray and RGB transparent
//!   sample), all five scanline filters, multiple `IDAT` chunks;
//! * interlaced (Adam7) and non-interlaced images; each Adam7
//!   pass is unfiltered on its own and scattered into place.
//!
//! Deliberate leniency: chunk CRCs and the zlib Adler-32 are not
//! verified. Real-world tiny PNGs (including this repo's own
//! `tests/fixtures/pixel.png`) ship with a wrong Adler-32 and every
//! browser still renders them; structural checks (chunk bounds,
//! exact decompressed length, distance-too-far, ...) are what keep a
//! corrupt file from producing garbage. A missing `IEND` is also
//! tolerated once the image data is complete.
//!
//! Sixel encoding: the image is nearest-neighbour resized to
//! `cols * 10` by `rows * 20` pixels (a nominal 10x20 cell; the
//! caller picks `cols`/`rows` for the aspect it wants, this module
//! does not preserve aspect itself). Pixels with alpha < 128 are
//! skipped (the DCS background mode is "transparent", so untouched
//! pixels keep whatever the terminal already shows). Up to 256
//! distinct opaque colors are emitted exactly; above that a
//! median-cut palette of 256 colors is built and each pixel is
//! mapped to its nearest palette entry (no dithering). Palette
//! components are scaled to the sixel 0..=100 range, as the protocol
//! requires. The whole sequence is wrapped in `ESC 7` / `ESC 8`
//! (DEC save/restore cursor) so the cursor ends where it started,
//! matching the contract the renderer expects from image logos.
//!
//! Safety caps, so a hostile or accidental huge file cannot make a
//! logo decode allocate unbounded memory: at most
//! [`MAX_SOURCE_PIXELS`] source pixels, at most 64 MiB of compressed
//! `IDAT` data, and at most [`MAX_TARGET_PIXELS`] resized pixels.
//! Inflation is additionally capped at the exact scanline byte count
//! implied by `IHDR`, so a zip bomb is rejected as soon as it
//! produces one byte too many.

use crate::inflate::zlib_inflate;
use crate::utils::{FastMap, FastMapExt as _};
use std::fmt::Write as _;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// Nominal terminal cell size the pixel dimensions are derived from.
const CELL_WIDTH_PX: usize = 10;
const CELL_HEIGHT_PX: usize = 20;
/// Largest source image we will decode (16 Mpx = 64 MiB of RGBA).
const MAX_SOURCE_PIXELS: u64 = 16_777_216;
/// Largest resized image we will encode (200x100 cells at 10x20 px).
const MAX_TARGET_PIXELS: usize = 4_194_304;
/// Largest total compressed `IDAT` payload we will accept.
const MAX_IDAT_BYTES: usize = 64 * 1024 * 1024;
/// Sixel palettes hold at most this many colors.
const MAX_PALETTE: usize = 256;
/// Pixels below this alpha are treated as fully transparent.
const ALPHA_THRESHOLD: u8 = 128;

/// A decoded image: RGBA8, row-major, `pixels.len() == width*height*4`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    /// The `[r, g, b, a]` pixel at `(x, y)`, or `None` out of bounds.
    #[allow(dead_code)] // Public library API / test helper.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels.get(i..i + 4).map(|p| [p[0], p[1], p[2], p[3]])
    }
}

/// Does `bytes` start with the PNG signature? (Header sniff only;
/// [`decode_png`] is what validates the rest.)
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(PNG_SIGNATURE)
}

/// Decode a PNG into RGBA8. `None` for anything outside the subset
/// described in the module docs.
pub fn decode_png(png: &[u8]) -> Option<RgbaImage> {
    if !is_png(png) {
        return None;
    }
    let mut ihdr: Option<Ihdr> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_idat = false;

    let mut pos = PNG_SIGNATURE.len();
    let mut first = true;
    while pos + 8 <= png.len() {
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = png[pos + 4..pos + 8].try_into().ok()?;
        let data_start = pos + 8;
        // Chunk data plus its 4 CRC bytes (CRC itself not verified,
        // see module docs) must fit in the file.
        let data_end = data_start.checked_add(len)?;
        if data_end.checked_add(4)? > png.len() {
            return None;
        }
        let data = &png[data_start..data_end];
        if first && &kind != b"IHDR" {
            return None;
        }
        first = false;
        match &kind {
            b"IHDR" => {
                if ihdr.is_some() {
                    return None;
                }
                ihdr = Some(Ihdr::parse(data)?);
            }
            b"PLTE" => {
                if palette.is_some() || data.is_empty() || data.len() % 3 != 0 {
                    return None;
                }
                let entries = data.len() / 3;
                if entries > MAX_PALETTE {
                    return None;
                }
                palette = Some(data.as_chunks::<3>().0.to_vec());
            }
            b"tRNS" => {
                if trns.is_some() {
                    return None;
                }
                trns = Some(data.to_vec());
            }
            b"IDAT" => {
                seen_idat = true;
                if idat.len().checked_add(data.len())? > MAX_IDAT_BYTES {
                    return None;
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => break,
            _ => {
                // Unknown critical chunk (uppercase first letter):
                // the spec says the image cannot be rendered safely.
                if kind[0].is_ascii_uppercase() {
                    return None;
                }
            }
        }
        pos = data_end + 4;
    }

    let ihdr = ihdr?;
    if !seen_idat {
        return None;
    }
    if ihdr.color_type == 3 {
        let entries = palette.as_ref()?.len();
        if entries > 1usize << ihdr.bit_depth {
            return None;
        }
    }

    let passes = ihdr.passes();
    let mut expected = 0usize;
    for &(_, _, _, _, pass_width, pass_height) in &passes {
        expected =
            expected.checked_add((ihdr.row_bytes(pass_width)? + 1).checked_mul(pass_height)?)?;
    }
    let raw = zlib_inflate(&idat, expected)?;
    if raw.len() != expected {
        return None;
    }
    // Each pass filters against its own previous row, never
    // against the pass before it.
    let mut pixels = vec![0u8; ihdr.width as usize * ihdr.height as usize * 4];
    let mut offset = 0usize;
    for &(x0, y0, xs, ys, pass_width, pass_height) in &passes {
        let row_bytes = ihdr.row_bytes(pass_width)?;
        let span = (row_bytes + 1) * pass_height;
        let rows = unfilter(
            &raw[offset..offset + span],
            row_bytes,
            ihdr.filter_bpp(),
            pass_height,
        )?;
        expand(
            &ihdr,
            &rows,
            palette.as_deref(),
            trns.as_deref(),
            (x0, y0, xs, ys, pass_width, pass_height),
            &mut pixels,
        )?;
        offset += span;
    }
    Some(RgbaImage {
        width: ihdr.width,
        height: ihdr.height,
        pixels,
    })
}

/// Decode `png` and return the sixel escape sequence occupying
/// `cols` x `rows` terminal cells, cursor restored afterwards.
/// `None` if the PNG is outside the supported subset or the size is
/// zero / over the target cap.
pub fn sixel_escape(png: &[u8], cols: usize, rows: usize) -> Option<String> {
    encode_sixel(&decode_png(png)?, cols, rows)
}

/// Encode an already-decoded image as sixel, resized (nearest
/// neighbour) to `cols * 10` by `rows * 20` pixels and wrapped in
/// `ESC 7` / `ESC 8`. `None` for a zero or over-cap size, or an
/// image whose pixel buffer does not match its dimensions.
pub fn encode_sixel(image: &RgbaImage, cols: usize, rows: usize) -> Option<String> {
    if cols == 0 || rows == 0 || image.width == 0 || image.height == 0 {
        return None;
    }
    if image.pixels.len() != image.width as usize * image.height as usize * 4 {
        return None;
    }
    let tw = cols.checked_mul(CELL_WIDTH_PX)?;
    let th = rows.checked_mul(CELL_HEIGHT_PX)?;
    if tw.checked_mul(th)? > MAX_TARGET_PIXELS {
        return None;
    }

    // Nearest-neighbour sample (pixel-centre mapping) of the source.
    let sample = |tx: usize, ty: usize| -> [u8; 4] {
        let sx = ((2 * tx as u64 + 1) * image.width as u64 / (2 * tw as u64)) as usize;
        let sy = ((2 * ty as u64 + 1) * image.height as u64 / (2 * th as u64)) as usize;
        let i = (sy * image.width as usize + sx) * 4;
        [
            image.pixels[i],
            image.pixels[i + 1],
            image.pixels[i + 2],
            image.pixels[i + 3],
        ]
    };

    // Collect the opaque colors of the resized image, in scan order.
    let mut opaque: Vec<[u8; 3]> = Vec::new();
    for ty in 0..th {
        for tx in 0..tw {
            let p = sample(tx, ty);
            if p[3] >= ALPHA_THRESHOLD {
                opaque.push([p[0], p[1], p[2]]);
            }
        }
    }
    let palette = build_palette(opaque);

    // Map every resized pixel to a palette index (u16::MAX =
    // transparent). The cache keeps the nearest-color search in the
    // quantized case proportional to distinct colors, not pixels.
    let mut cache: FastMap<[u8; 3], u16> = FastMap::new();
    let mut grid: Vec<u16> = vec![u16::MAX; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let p = sample(tx, ty);
            if p[3] >= ALPHA_THRESHOLD {
                let rgb = [p[0], p[1], p[2]];
                let idx = *cache
                    .entry(rgb)
                    .or_insert_with(|| nearest_palette_index(&palette, rgb));
                grid[ty * tw + tx] = idx;
            }
        }
    }

    let mut out = String::new();
    // Save cursor, DCS with transparent background mode (P2=1),
    // raster attributes (aspect 1:1, width, height).
    let _ = write!(out, "\x1b7\x1bP0;1;0q\"1;1;{tw};{th}");
    for (i, c) in palette.iter().enumerate() {
        let _ = write!(
            out,
            "#{i};2;{};{};{}",
            scale100(c[0]),
            scale100(c[1]),
            scale100(c[2])
        );
    }

    let bands = th.div_ceil(6);
    // Trailing fully-transparent bands draw nothing; omit them.
    let last_band = (0..bands)
        .rev()
        .find(|&b| {
            let y0 = b * 6;
            let y1 = (y0 + 6).min(th);
            grid[y0 * tw..y1 * tw].iter().any(|&v| v != u16::MAX)
        })
        .map(|b| b + 1)
        .unwrap_or(0);
    for band in 0..last_band {
        if band > 0 {
            out.push('-'); // next sixel band
        }
        let y0 = band * 6;
        let rows_in_band = (th - y0).min(6);
        let mut first_color = true;
        for color in 0..palette.len() {
            // Column bitmasks for this color in this band.
            let mut columns = vec![0u8; tw];
            let mut any = false;
            for dy in 0..rows_in_band {
                let row = &grid[(y0 + dy) * tw..(y0 + dy + 1) * tw];
                for (x, &v) in row.iter().enumerate() {
                    if v as usize == color {
                        columns[x] |= 1 << dy;
                        any = true;
                    }
                }
            }
            if !any {
                continue;
            }
            if !first_color {
                out.push('$'); // back to band start for the next color
            }
            first_color = false;
            let _ = write!(out, "#{color}");
            // Trailing empty columns need no bytes.
            let last = columns.iter().rposition(|&c| c != 0).unwrap_or(0);
            push_sixel_run(&mut out, &columns[..=last]);
        }
    }
    out.push_str("\x1b\\\x1b8"); // ST, restore cursor
    Some(out)
}

/// Sixel palette components are 0..=100, not 0..=255.
fn scale100(v: u8) -> u32 {
    (v as u32 * 100 + 127) / 255
}

/// Append one color's column masks as sixel chars (`?` + bits),
/// run-length encoding runs of 4 or more as `!n<char>`.
fn push_sixel_run(out: &mut String, columns: &[u8]) {
    let mut i = 0;
    while i < columns.len() {
        let mut j = i + 1;
        while j < columns.len() && columns[j] == columns[i] {
            j += 1;
        }
        let run = j - i;
        let ch = (0x3F + columns[i]) as char;
        if run >= 4 {
            let _ = write!(out, "!{run}{ch}");
        } else {
            for _ in 0..run {
                out.push(ch);
            }
        }
        i = j;
    }
}

/// Exact palette (first-seen order, so output is deterministic) when
/// the image uses at most 256 opaque colors; median-cut otherwise.
fn build_palette(opaque: Vec<[u8; 3]>) -> Vec<[u8; 3]> {
    let mut seen: FastMap<[u8; 3], ()> = FastMap::new();
    let mut exact: Vec<[u8; 3]> = Vec::new();
    for c in &opaque {
        if seen.insert(*c, ()).is_none() {
            exact.push(*c);
            if exact.len() > MAX_PALETTE {
                break;
            }
        }
    }
    if exact.len() <= MAX_PALETTE {
        return exact;
    }
    median_cut(opaque, MAX_PALETTE)
}

/// Median-cut quantization: repeatedly split the color box with the
/// widest channel range at its median until `target` boxes exist,
/// then average each box. Deterministic (stable sorts, fixed
/// tie-breaking).
fn median_cut(colors: Vec<[u8; 3]>, target: usize) -> Vec<[u8; 3]> {
    let mut boxes: Vec<Vec<[u8; 3]>> = vec![colors];
    while boxes.len() < target {
        // Pick the splittable box with the largest channel range
        // (ties: the one holding more pixels).
        let mut best: Option<(usize, usize, u8)> = None; // (box, channel, range)
        for (i, b) in boxes.iter().enumerate() {
            if b.len() < 2 {
                continue;
            }
            let (channel, range) = widest_channel(b);
            if range == 0 {
                continue;
            }
            let better = match best {
                None => true,
                Some((bi, _, br)) => range > br || (range == br && b.len() > boxes[bi].len()),
            };
            if better {
                best = Some((i, channel, range));
            }
        }
        let Some((bi, channel, _)) = best else {
            break;
        };
        let mut b = boxes.swap_remove(bi);
        b.sort_by_key(|c| c[channel]);
        let mid = b.len() / 2;
        let upper = b.split_off(mid);
        boxes.push(b);
        boxes.push(upper);
    }
    boxes
        .iter()
        .map(|b| {
            let mut sum = [0u64; 3];
            for c in b {
                for ch in 0..3 {
                    sum[ch] += c[ch] as u64;
                }
            }
            let n = b.len() as u64;
            [
                ((sum[0] + n / 2) / n) as u8,
                ((sum[1] + n / 2) / n) as u8,
                ((sum[2] + n / 2) / n) as u8,
            ]
        })
        .collect()
}

fn widest_channel(colors: &[[u8; 3]]) -> (usize, u8) {
    let mut lo = [255u8; 3];
    let mut hi = [0u8; 3];
    for c in colors {
        for ch in 0..3 {
            lo[ch] = lo[ch].min(c[ch]);
            hi[ch] = hi[ch].max(c[ch]);
        }
    }
    let mut channel = 0;
    for ch in 1..3 {
        if hi[ch] - lo[ch] > hi[channel] - lo[channel] {
            channel = ch;
        }
    }
    (channel, hi[channel] - lo[channel])
}

fn nearest_palette_index(palette: &[[u8; 3]], rgb: [u8; 3]) -> u16 {
    let mut best = 0usize;
    let mut best_dist = i32::MAX;
    for (i, c) in palette.iter().enumerate() {
        let d = (0..3)
            .map(|ch| {
                let diff = rgb[ch] as i32 - c[ch] as i32;
                diff * diff
            })
            .sum::<i32>();
        if d < best_dist {
            best_dist = d;
            best = i;
            if d == 0 {
                break;
            }
        }
    }
    best as u16
}

// ---------------------------------------------------------------- PNG

struct Ihdr {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    interlace: bool,
}

/// Adam7 pass origins and steps: (x start, y start, x step, y step).
const ADAM7_PASSES: [(usize, usize, usize, usize); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

/// Pixels one Adam7 pass carries along an axis of `full` pixels.
/// A pass whose start lies past the edge carries none and has no
/// scanlines in the stream at all.
fn pass_len(full: usize, start: usize, step: usize) -> usize {
    full.saturating_sub(start).div_ceil(step)
}

impl Ihdr {
    fn parse(data: &[u8]) -> Option<Self> {
        if data.len() != 13 {
            return None;
        }
        let width = u32::from_be_bytes(data[0..4].try_into().ok()?);
        let height = u32::from_be_bytes(data[4..8].try_into().ok()?);
        let (bit_depth, color_type) = (data[8], data[9]);
        let (compression, filter, interlace) = (data[10], data[11], data[12]);
        if width == 0 || height == 0 {
            return None;
        }
        if width as u64 * height as u64 > MAX_SOURCE_PIXELS {
            return None;
        }
        if compression != 0 || filter != 0 || interlace > 1 {
            return None;
        }
        let depth_ok = match color_type {
            0 | 3 => {
                matches!(bit_depth, 1 | 2 | 4 | 8 | 16) && (color_type == 0 || bit_depth != 16)
            }
            2 | 4 | 6 => matches!(bit_depth, 8 | 16),
            _ => false,
        };
        if !depth_ok {
            return None;
        }
        Some(Self {
            width,
            height,
            bit_depth,
            color_type,
            interlace: interlace == 1,
        })
    }

    fn channels(&self) -> usize {
        match self.color_type {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            _ => 4, // 6
        }
    }

    fn bits_per_pixel(&self) -> usize {
        self.channels() * self.bit_depth as usize
    }

    /// Bytes per scanline of `width` pixels, excluding the
    /// filter-type byte. Adam7 passes are narrower than the
    /// image, so the width is a parameter.
    fn row_bytes(&self, width: usize) -> Option<usize> {
        width
            .checked_mul(self.bits_per_pixel())?
            .checked_add(7)
            .map(|bits| bits / 8)
    }

    /// Scanline passes as (x start, y start, x step, y step,
    /// pass width, pass height). A non-interlaced image is one
    /// full-size pass; empty Adam7 passes are dropped.
    fn passes(&self) -> Vec<(usize, usize, usize, usize, usize, usize)> {
        let (w, h) = (self.width as usize, self.height as usize);
        if !self.interlace {
            return vec![(0, 0, 1, 1, w, h)];
        }
        ADAM7_PASSES
            .iter()
            .filter_map(|&(x0, y0, xs, ys)| {
                let (pw, ph) = (pass_len(w, x0, xs), pass_len(h, y0, ys));
                (pw > 0 && ph > 0).then_some((x0, y0, xs, ys, pw, ph))
            })
            .collect()
    }

    /// Bytes per pixel for filtering purposes (rounded up, min 1).
    fn filter_bpp(&self) -> usize {
        self.bits_per_pixel().div_ceil(8).max(1)
    }
}

/// Undo the per-scanline filters. `raw` is `height` rows of
/// `1 + row_bytes`; the result is `height * row_bytes` plain bytes.
fn unfilter(raw: &[u8], row_bytes: usize, bpp: usize, height: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; row_bytes * height];
    for y in 0..height {
        let filter = raw[y * (row_bytes + 1)];
        let src = &raw[y * (row_bytes + 1) + 1..(y + 1) * (row_bytes + 1)];
        let (done, rest) = out.split_at_mut(y * row_bytes);
        let cur = &mut rest[..row_bytes];
        let prev: &[u8] = if y == 0 {
            &[]
        } else {
            &done[(y - 1) * row_bytes..]
        };
        let up = |i: usize| if prev.is_empty() { 0 } else { prev[i] };
        match filter {
            0 => cur.copy_from_slice(src),
            1 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { cur[i - bpp] } else { 0 };
                    cur[i] = src[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..row_bytes {
                    cur[i] = src[i].wrapping_add(up(i));
                }
            }
            3 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { cur[i - bpp] as u16 } else { 0 };
                    cur[i] = src[i].wrapping_add(((left + up(i) as u16) / 2) as u8);
                }
            }
            4 => {
                for i in 0..row_bytes {
                    let a = if i >= bpp { cur[i - bpp] } else { 0 };
                    let b = up(i);
                    let c = if i >= bpp { up(i - bpp) } else { 0 };
                    cur[i] = src[i].wrapping_add(paeth(a, b, c));
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

/// Expand one pass of unfiltered scanlines to RGBA8 in the full
/// image buffer, applying `PLTE` / `tRNS`. The pass tuple is
/// (x start, y start, x step, y step, pass width, pass height);
/// a non-interlaced image is a single full-size pass.
fn expand(
    ihdr: &Ihdr,
    rows: &[u8],
    palette: Option<&[[u8; 3]]>,
    trns: Option<&[u8]>,
    pass: (usize, usize, usize, usize, usize, usize),
    out: &mut [u8],
) -> Option<()> {
    let (x0, y0, xs, ys, w, h) = pass;
    let row_bytes = ihdr.row_bytes(w)?;
    let depth = ihdr.bit_depth;

    // Transparent sample(s) from tRNS, at native bit depth. For
    // palette images tRNS is instead a per-index alpha table.
    let trns_gray: Option<u16> = match (ihdr.color_type, trns) {
        (0, Some(t)) => {
            if t.len() != 2 {
                return None;
            }
            Some(u16::from_be_bytes([t[0], t[1]]))
        }
        _ => None,
    };
    let trns_rgb: Option<[u16; 3]> = match (ihdr.color_type, trns) {
        (2, Some(t)) => {
            if t.len() != 6 {
                return None;
            }
            Some([
                u16::from_be_bytes([t[0], t[1]]),
                u16::from_be_bytes([t[2], t[3]]),
                u16::from_be_bytes([t[4], t[5]]),
            ])
        }
        _ => None,
    };
    if ihdr.color_type == 3
        && let (Some(t), Some(p)) = (trns, palette)
        && t.len() > p.len()
    {
        return None;
    }

    // One sample at native depth, and its 8-bit reduction (high byte
    // for 16-bit; exact scaling for sub-byte gray).
    let sample16 = |row: &[u8], index: usize| -> u16 {
        match depth {
            16 => u16::from_be_bytes([row[index * 2], row[index * 2 + 1]]),
            8 => row[index] as u16,
            _ => {
                // Sub-byte samples are packed most-significant first.
                let bit = index * depth as usize;
                let byte = row[bit / 8];
                let shift = 8 - depth as usize - (bit % 8);
                ((byte >> shift) & ((1u16 << depth) - 1) as u8) as u16
            }
        }
    };
    let sample8 = |row: &[u8], index: usize| -> u8 {
        match depth {
            16 => row[index * 2],
            8 => row[index],
            _ => {
                let v = sample16(row, index) as u32;
                let max = (1u32 << depth) - 1;
                (v * 255 / max) as u8
            }
        }
    };

    let channels = ihdr.channels();
    for y in 0..h {
        let row = &rows[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..w {
            let base = x * channels;
            let rgba: [u8; 4] = match ihdr.color_type {
                0 => {
                    let g = sample8(row, base);
                    let a = if trns_gray == Some(sample16(row, base)) {
                        0
                    } else {
                        255
                    };
                    [g, g, g, a]
                }
                2 => {
                    let a = if trns_rgb
                        == Some([
                            sample16(row, base),
                            sample16(row, base + 1),
                            sample16(row, base + 2),
                        ]) {
                        0
                    } else {
                        255
                    };
                    [
                        sample8(row, base),
                        sample8(row, base + 1),
                        sample8(row, base + 2),
                        a,
                    ]
                }
                3 => {
                    let idx = sample16(row, base) as usize;
                    let c = palette?.get(idx)?;
                    let a = trns.and_then(|t| t.get(idx)).copied().unwrap_or(255);
                    [c[0], c[1], c[2], a]
                }
                4 => {
                    let g = sample8(row, base);
                    [g, g, g, sample8(row, base + 1)]
                }
                _ => [
                    // 6, RGBA
                    sample8(row, base),
                    sample8(row, base + 1),
                    sample8(row, base + 2),
                    sample8(row, base + 3),
                ],
            };
            let at = ((y0 + y * ys) * ihdr.width as usize + x0 + x * xs) * 4;
            out[at..at + 4].copy_from_slice(&rgba);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repo's 1x1 fixture: gray+alpha, white at alpha 127, and
    /// (like many tiny PNGs in the wild) a wrong Adler-32, which is
    /// why the decoder does not verify it.
    const PIXEL_PNG: &[u8] = include_bytes!("../../tests/fixtures/pixel.png");

    // ---- minimal PNG writer for tests (stored zlib blocks) ----

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        let mut crc_data = kind.to_vec();
        crc_data.extend_from_slice(data);
        png.extend_from_slice(&crc32(&crc_data).to_be_bytes());
    }

    fn stored_zlib(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        let mut chunks = data.chunks(65535).peekable();
        if data.is_empty() {
            out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
        }
        while let Some(block) = chunks.next() {
            out.push(u8::from(chunks.peek().is_none())); // BFINAL, BTYPE=00
            out.extend_from_slice(&(block.len() as u16).to_le_bytes());
            out.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
            out.extend_from_slice(block);
        }
        out.extend_from_slice(&adler32(data).to_be_bytes());
        out
    }

    /// Build a PNG from raw scanlines (filter byte included per row).
    fn make_png(
        width: u32,
        height: u32,
        bit_depth: u8,
        color_type: u8,
        extra: &[(&[u8; 4], &[u8])],
        scanlines: &[u8],
    ) -> Vec<u8> {
        make_png_idat(
            width,
            height,
            bit_depth,
            color_type,
            0,
            extra,
            &stored_zlib(scanlines),
        )
    }

    fn make_png_idat(
        width: u32,
        height: u32,
        bit_depth: u8,
        color_type: u8,
        interlace: u8,
        extra: &[(&[u8; 4], &[u8])],
        idat: &[u8],
    ) -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[bit_depth, color_type, 0, 0, interlace]);
        chunk(&mut png, b"IHDR", &ihdr);
        for (kind, data) in extra {
            chunk(&mut png, kind, data);
        }
        chunk(&mut png, b"IDAT", idat);
        chunk(&mut png, b"IEND", &[]);
        png
    }

    /// Count palette definitions (`#<n>;2;...`) in an escape
    /// sequence. A plain `matches(";2;")` would also count component
    /// values of 2, so parse the index properly.
    fn palette_defs(esc: &str) -> usize {
        let bytes = esc.as_bytes();
        let mut count = 0;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'#' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if esc[j..].starts_with(";2;") {
                    count += 1;
                }
                i = j;
            } else {
                i += 1;
            }
        }
        count
    }

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    // ---- decoder ----

    #[test]
    fn fixture_pixel_decodes_and_is_transparent() {
        assert!(is_png(PIXEL_PNG));
        let img = decode_png(PIXEL_PNG).expect("fixture must decode");
        assert_eq!((img.width, img.height), (1, 1));
        assert_eq!(img.pixel(0, 0), Some([255, 255, 255, 127]));
        // Alpha 127 < 128: skipped, so no palette is defined at all.
        let esc = sixel_escape(PIXEL_PNG, 4, 2).expect("escape");
        assert!(esc.starts_with("\x1b7\x1bP0;1;0q\"1;1;40;40"), "{esc:?}");
        assert!(esc.ends_with("\x1b\\\x1b8"), "{esc:?}");
        assert!(!esc.contains(";2;"), "no colors expected: {esc:?}");
    }

    #[test]
    fn rgb_2x2_exact_pixels_and_palette() {
        // Row 0: red, green. Row 1: blue, white. Filter 0 both rows.
        let scanlines = [
            0, 255, 0, 0, 0, 255, 0, //
            0, 0, 0, 255, 255, 255, 255,
        ];
        let png = make_png(2, 2, 8, 2, &[], &scanlines);
        let img = decode_png(&png).unwrap();
        assert_eq!(img.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(img.pixel(1, 0), Some([0, 255, 0, 255]));
        assert_eq!(img.pixel(0, 1), Some([0, 0, 255, 255]));
        assert_eq!(img.pixel(1, 1), Some([255, 255, 255, 255]));

        let esc = sixel_escape(&png, 1, 1).unwrap();
        assert!(esc.starts_with("\x1b7\x1bP0;1;0q\"1;1;10;20"), "{esc:?}");
        assert!(esc.ends_with("\x1b\\\x1b8"), "{esc:?}");
        // Four exact colors, first-seen order, scaled to 0..=100.
        for def in [
            "#0;2;100;0;0",
            "#1;2;0;100;0",
            "#2;2;0;0;100",
            "#3;2;100;100;100",
        ] {
            assert!(esc.contains(def), "missing {def} in {esc:?}");
        }
        assert_eq!(esc.matches(";2;").count(), 4);
    }

    #[test]
    fn all_five_filters_round_trip() {
        // 3x5 RGB; encode each row with a different filter, decode
        // must reproduce the original pixels.
        let (w, h, bpp) = (3usize, 5usize, 3usize);
        let rows: Vec<Vec<u8>> = (0..h)
            .map(|y| (0..w * bpp).map(|i| (y * 37 + i * 11 + 5) as u8).collect())
            .collect();
        let mut scanlines = Vec::new();
        for y in 0..h {
            let filter = y as u8; // 0,1,2,3,4
            scanlines.push(filter);
            for i in 0..w * bpp {
                let left = if i >= bpp { rows[y][i - bpp] } else { 0 };
                let up = if y > 0 { rows[y - 1][i] } else { 0 };
                let up_left = if y > 0 && i >= bpp {
                    rows[y - 1][i - bpp]
                } else {
                    0
                };
                let predictor = match filter {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => ((left as u16 + up as u16) / 2) as u8,
                    _ => paeth(left, up, up_left),
                };
                scanlines.push(rows[y][i].wrapping_sub(predictor));
            }
        }
        let png = make_png(w as u32, h as u32, 8, 2, &[], &scanlines);
        let img = decode_png(&png).unwrap();
        for (y, row) in rows.iter().enumerate().take(h) {
            for x in 0..w {
                let i = x * bpp;
                assert_eq!(
                    img.pixel(x as u32, y as u32),
                    Some([row[i], row[i + 1], row[i + 2], 255]),
                    "pixel {x},{y}"
                );
            }
        }
    }

    #[test]
    fn palette_2bit_with_trns_alpha() {
        // 4 pixels, indices 0,1,2,3 packed into one byte 0b00_01_10_11.
        let plte: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30];
        let trns: &[u8] = &[0, 128, 255]; // index 3 defaults to 255
        let png = make_png(
            4,
            1,
            2,
            3,
            &[(b"PLTE", plte), (b"tRNS", trns)],
            &[0, 0b00_01_10_11],
        );
        let img = decode_png(&png).unwrap();
        assert_eq!(img.pixel(0, 0), Some([255, 0, 0, 0]));
        assert_eq!(img.pixel(1, 0), Some([0, 255, 0, 128]));
        assert_eq!(img.pixel(2, 0), Some([0, 0, 255, 255]));
        assert_eq!(img.pixel(3, 0), Some([10, 20, 30, 255]));
    }

    #[test]
    fn gray_1bit_scaling_and_16bit_high_byte() {
        // 8 pixels: 10110010 -> 255/0 pattern.
        let png = make_png(8, 1, 1, 0, &[], &[0, 0b1011_0010]);
        let img = decode_png(&png).unwrap();
        assert_eq!(img.pixel(0, 0), Some([255, 255, 255, 255]));
        assert_eq!(img.pixel(1, 0), Some([0, 0, 0, 255]));
        assert_eq!(img.pixel(2, 0), Some([255, 255, 255, 255]));

        // RGBA16: high bytes win, alpha 0x80FF -> 128 (opaque here).
        let scanlines = [0, 0x12, 0x34, 0xAB, 0xCD, 0x00, 0xFF, 0x80, 0xFF];
        let png = make_png(1, 1, 16, 6, &[], &scanlines);
        let img = decode_png(&png).unwrap();
        assert_eq!(img.pixel(0, 0), Some([0x12, 0xAB, 0x00, 0x80]));

        // Gray16 with tRNS matching the full 16-bit sample.
        let trns: &[u8] = &[0x12, 0x34];
        let png = make_png(
            2,
            1,
            16,
            0,
            &[(b"tRNS", trns)],
            &[0, 0x12, 0x34, 0x12, 0x35],
        );
        let img = decode_png(&png).unwrap();
        assert_eq!(img.pixel(0, 0), Some([0x12, 0x12, 0x12, 0]));
        assert_eq!(img.pixel(1, 0), Some([0x12, 0x12, 0x12, 255]));
    }

    #[test]
    fn fixed_huffman_inflate() {
        // zlib stream produced with Z_FIXED over a known plaintext.
        let stream = hex_bytes("780163f8cfc0c0f01f8c20040136002f0f0bf5");
        let out = zlib_inflate(&stream, 1024).unwrap();
        let plain: Vec<u8> = [0u8, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0].repeat(4);
        assert_eq!(out, plain);
    }

    #[test]
    fn dynamic_huffman_inflate() {
        // zlib level-9 stream (dynamic Huffman block) over 800 bytes
        // of skewed-alphabet data; checked by length, prefix and an
        // FNV-1a hash of the known plaintext.
        let stream = hex_bytes(
            "78da2d928981c32010036bd5bee0fe0bb8113927b631fbe9613a94d111b9a94eeded8dda0ab17362bc57d12596fc53a75f4859d97932839fc467a8676737a3bc2216f56dd33d472575b4783387077571a54365afc20dc0215d45cdaa8e6a0c4c0023d583cb59871d865630444e18a2c547b843f644444feb23ff1260200404822b1a8aa0a10ead2acf32896b4d211dacf861c81f24a68736e67a06aa9078d324c800589903d2696a7f10cc87e2fb68c48661d2e5200344278bb7673f2c75d082adfe0a39137d500aa50d650e3cbca000fa55ba61350802959889b38109dadea966e10ee46fec2997d22c9e598b37e02b11b06ca14b1908f68908a238480bd793fa18bb76b99f0826544f1172ac839381566d148ab5165693816997e0d856db50e3f99b1689a69e95efc474bb63bd3bfe0d7c4ad968d85a84cfac1f7d594906acf959e59f3da4221ff93e23e7fc4e9e2fca307f6d4cdb41bda355b6dd1af8d1f74123490643c66cfc9f82f4796ebb0c903f564735e5",
        );
        let out = zlib_inflate(&stream, 800).unwrap();
        assert_eq!(out.len(), 800);
        assert!(out.starts_with(b"febacbebbcgcaecagiegbdgdbabcghbfaecadbed"));
        let hash = out
            .iter()
            .fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619));
        assert_eq!(hash, 493843126);
        // One byte over the limit is a hard failure (zip-bomb guard).
        assert!(zlib_inflate(&stream, 799).is_none());
    }

    #[test]
    fn adam7_interlaced_decodes_like_plain() {
        // Odd size, so several passes are narrower than the image
        // and some rows land in late passes only.
        let (w, h) = (13usize, 11usize);
        let pixel = |x: usize, y: usize| [(x * 19) as u8, (y * 23) as u8, (x + y * 7) as u8];
        let mut plain = Vec::new();
        for y in 0..h {
            plain.push(0);
            for x in 0..w {
                plain.extend_from_slice(&pixel(x, y));
            }
        }
        let mut interlaced = Vec::new();
        for &(x0, y0, xs, ys) in &ADAM7_PASSES {
            for py in 0..pass_len(h, y0, ys) {
                interlaced.push(0);
                for px in 0..pass_len(w, x0, xs) {
                    interlaced.extend_from_slice(&pixel(x0 + px * xs, y0 + py * ys));
                }
            }
        }
        let plain_png = make_png(w as u32, h as u32, 8, 2, &[], &plain);
        let adam7_png = make_png_idat(w as u32, h as u32, 8, 2, 1, &[], &stored_zlib(&interlaced));
        let plain_img = decode_png(&plain_png).expect("plain decodes");
        let adam7_img = decode_png(&adam7_png).expect("adam7 decodes");
        assert_eq!(adam7_img.pixels, plain_img.pixels);
        assert_eq!(adam7_img.pixel(12, 10), Some([228, 230, 82, 255]));
        // An interlace byte past 1 is not a PNG method at all.
        let bad = make_png_idat(1, 1, 8, 2, 2, &[], &stored_zlib(&[0, 1, 2, 3]));
        assert!(decode_png(&bad).is_none());
    }

    #[test]
    fn rejects_unsupported_and_corrupt() {
        assert!(!is_png(b"GIF89a......"));
        assert!(decode_png(b"not a png at all").is_none());
        assert!(sixel_escape(PIXEL_PNG, 0, 1).is_none());
        assert!(sixel_escape(PIXEL_PNG, 1, 0).is_none());

        // Truncated inside IDAT.
        let png = make_png(
            2,
            2,
            8,
            2,
            &[],
            &[0, 1, 2, 3, 4, 5, 6, 0, 7, 8, 9, 10, 11, 12],
        );
        assert!(decode_png(&png[..png.len() - 20]).is_none());

        // Scanlines shorter than IHDR promises.
        let png = make_png(4, 4, 8, 2, &[], &[0, 1, 2, 3]);
        assert!(decode_png(&png).is_none());

        // Palette index beyond PLTE.
        let png = make_png(1, 1, 8, 3, &[(b"PLTE", &[255, 0, 0])], &[0, 7]);
        assert!(decode_png(&png).is_none());

        // Unknown critical chunk.
        let png = make_png(1, 1, 8, 2, &[(b"ABCD", &[1])], &[0, 1, 2, 3]);
        assert!(decode_png(&png).is_none());
    }

    // ---- encoder ----

    #[test]
    fn quantization_caps_palette_at_256() {
        // 64x64 gradient: 4096 distinct colors, resized up so the
        // encoder really sees more than 256 of them.
        let mut pixels = Vec::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                pixels.extend_from_slice(&[(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 4) as u8, 255]);
            }
        }
        let img = RgbaImage {
            width: 64,
            height: 64,
            pixels,
        };
        let esc = encode_sixel(&img, 10, 10).unwrap();
        let defs = palette_defs(&esc);
        assert!(defs <= 256, "palette has {defs} colors");
        assert!(defs > 200, "median-cut should use the palette, got {defs}");
        assert!(esc.starts_with("\x1b7\x1bP0;1;0q\"1;1;100;200"));
        assert!(esc.ends_with("\x1b\\\x1b8"));
    }

    #[test]
    fn transparent_pixels_emit_no_color() {
        // Left half opaque red, right half red-but-transparent: only
        // one palette color, and its band data covers half the width.
        let mut pixels = Vec::new();
        for _y in 0..4 {
            for x in 0..4 {
                let a = if x < 2 { 255 } else { 0 };
                pixels.extend_from_slice(&[255, 0, 0, a]);
            }
        }
        let img = RgbaImage {
            width: 4,
            height: 4,
            pixels,
        };
        let esc = encode_sixel(&img, 1, 1).unwrap(); // 10x20 px
        assert_eq!(esc.matches(";2;").count(), 1, "{esc:?}");
        assert!(esc.contains("#0;2;100;0;0"), "{esc:?}");
        // Full-height columns are '~' (all 6 bits); the opaque half
        // is 5 of 10 columns, run-length encoded, then the band
        // separator — no trailing '?' padding for the clear half.
        assert!(esc.contains("#0!5~"), "{esc:?}");
        assert!(!esc.contains('?'), "{esc:?}");
    }

    #[test]
    fn resize_nearest_picks_expected_source_pixels() {
        // 2x1 black|white at 1x1 cells (10x20): left 5 columns
        // black, right 5 white, in both bands (20 rows = 4 bands,
        // last one 2 rows tall -> bits 0..1 -> 'B').
        let img = RgbaImage {
            width: 2,
            height: 1,
            pixels: vec![0, 0, 0, 255, 255, 255, 255, 255],
        };
        let esc = encode_sixel(&img, 1, 1).unwrap();
        assert!(esc.contains("#0;2;0;0;0#1;2;100;100;100"), "{esc:?}");
        assert!(esc.contains("#0!5~$#1!5?!5~"), "{esc:?}");
        assert!(esc.contains("#0!5B$#1!5?!5B"), "{esc:?}");
        assert_eq!(esc.matches('-').count(), 3, "4 bands: {esc:?}");
    }
}
