//! Raster export (PNG, JPEG, GIF, BMP, PPM) and plain-text export.
//!
//! The rendered table (text plus SGR colours) is drawn into an RGB
//! buffer with a built-in 8x17 bitmap font, then encoded by hand:
//! no image crate, no new dependency. The font glyphs in `font.bin`
//! were rasterised from DejaVu Sans Mono by `tools/gen_export_font.py`
//! (Bitstream Vera / DejaVu licence, attribution in docs/en/export.md).
//! Box-drawing, block and braille characters are drawn procedurally,
//! so logo art built from them stays sharp at any cell size.

use super::{Rgb, Style, char_width};
use std::collections::HashMap;

/// Glyph ranges in `font.bin`, in order. Must match `RANGES` and
/// `SINGLES` in `tools/gen_export_font.py`.
const RANGES: &[(u32, u32)] = &[
    (0x0020, 0x007F),
    (0x00A0, 0x0100),
    (0x0100, 0x0180),
    (0x0370, 0x03D0),
    (0x0400, 0x0460),
    (0x2010, 0x2060),
    (0x20A0, 0x20C0),
    (0x2100, 0x2140),
    (0x2190, 0x2200),
    (0x25A0, 0x2600),
];
const SINGLES: &[u32] = &[
    0x2605, 0x2606, 0x2600, 0x2601, 0x2602, 0x2603, 0x260E, 0x2610, 0x2611, 0x2615, 0x2622, 0x2623,
    0x262E, 0x262F, 0x263A, 0x263B, 0x2640, 0x2642, 0x2660, 0x2663, 0x2665, 0x2666, 0x266A, 0x266B,
    0x267B, 0x2699, 0x26A0, 0x26A1, 0x26D4, 0x2705, 0x2708, 0x2709, 0x2713, 0x2714, 0x2717, 0x2718,
    0x2728, 0x274C, 0x274E, 0x2753, 0x2757, 0x2764, 0x2B50, 0x2B55,
];
/// The bitmap font, embedded deflated by `build.rs` (32 KiB -> ~8 KiB)
/// and inflated on first raster export, never on the default path.
fn font() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        crate::inflate::zlib_inflate(include_bytes!(concat!(env!("OUT_DIR"), "/font.z")), 1 << 20)
            .expect("embedded export font inflates")
    })
}
const GLYPH_W: usize = 8;
const GLYPH_H: usize = 17;
const GLYPH_BYTES: usize = GLYPH_H * 2; // 2 bits per pixel, 4 px per byte

const CELL_W: usize = 12;
const CELL_H: usize = 24;
const PAD: usize = 24;
const BG: Rgb = (0x18, 0x18, 0x25);
const FG: Rgb = (0xCD, 0xD6, 0xF4);

/// Raster size caps. A screenshot is a few hundred cells across;
/// past these bounds the export is an error, never a silently
/// truncated image or a multi-gigabyte allocation. The pixel cap
/// bounds the RGB buffer (and every encoder's working set) even
/// when both dimensions are individually under their caps.
pub(crate) const MAX_RASTER_COLS: usize = 8192;
pub(crate) const MAX_RASTER_ROWS: usize = 8192;
const MAX_RASTER_PIXELS: usize = 33_554_432; // 32 Mpx
/// Cumulative cell-width budget while parsing, so a crafted input
/// cannot allocate unbounded cells before the pixel check runs.
const MAX_RASTER_CELLS: usize = MAX_RASTER_PIXELS / (CELL_W * CELL_H);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RasterFormat {
    Png,
    Jpeg,
    Gif,
    Bmp,
    Ppm,
}

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    style: Style,
    width: usize,
}

/// Emit None at each row end, including the single empty row for empty input.
/// Only raster output needs SGR state and size limits; both paths consume
/// the same escapes and advance the same terminal columns.
fn walk_cells<const RASTER: bool>(
    rendered: &str,
    mut emit: impl FnMut(Option<Cell>),
) -> Result<(), String> {
    let mut style = Style::default();
    let mut total_cells = 0usize;
    for (row, line) in rendered.lines().enumerate() {
        if RASTER && row >= MAX_RASTER_ROWS {
            return Err(format!(
                "raster export is limited to {MAX_RASTER_ROWS} rows"
            ));
        }
        let mut row_col = 0usize;
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == 0x1B {
                let end = crate::utils::skip_ansi(bytes, i);
                if RASTER && bytes.get(i + 1) == Some(&b'[') && bytes[end - 1] == b'm' {
                    let params = &bytes[i + 2..end - 1];
                    if params.iter().all(|&b| b.is_ascii_digit() || b == b';') {
                        let mut list = [0u32; 32];
                        let mut n = 0;
                        let mut value = 0u32;
                        for &b in params.iter().chain(std::iter::once(&b';')) {
                            if b == b';' {
                                if n < list.len() {
                                    list[n] = value;
                                    n += 1;
                                }
                                value = 0;
                            } else {
                                value = (value * 10 + u32::from(b - b'0')).min(9999);
                            }
                        }
                        style.apply_sgr(&list[..n]);
                    }
                }
                i = end;
                continue;
            }
            let ch = line[i..].chars().next().unwrap();
            i += ch.len_utf8();
            let width = if ch == '\t' {
                8 - row_col % 8
            } else {
                char_width(ch)
            };
            if width == 0 {
                continue;
            }
            row_col += width;
            if RASTER {
                total_cells += width;
                if row_col > MAX_RASTER_COLS || total_cells > MAX_RASTER_CELLS {
                    return Err(raster_too_large());
                }
            }
            if ch == '\t' {
                for _ in 0..width {
                    emit(Some(Cell {
                        ch: ' ',
                        style,
                        width: 1,
                    }));
                }
            } else {
                emit(Some(Cell { ch, style, width }));
            }
        }
        emit(None);
    }
    if rendered.is_empty() {
        emit(None);
    }
    Ok(())
}

fn parse_cells(rendered: &str) -> Result<Vec<Vec<Cell>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    walk_cells::<true>(rendered, |cell| match cell {
        Some(cell) => row.push(cell),
        None => rows.push(std::mem::take(&mut row)),
    })?;
    Ok(rows)
}

fn raster_too_large() -> String {
    format!(
        "raster export is limited to {MAX_RASTER_COLS} columns, {MAX_RASTER_ROWS} rows and {} Mpx",
        MAX_RASTER_PIXELS / (1024 * 1024)
    )
}

/// Defer spaces (including wide-character padding) until the next visible
/// character, so trailing layout padding never enters the output buffer.
pub fn export_text(rendered: &str) -> String {
    let mut out = String::with_capacity(rendered.len());
    let mut spaces = 0;
    walk_cells::<false>(rendered, |cell| match cell {
        Some(cell) if cell.ch == ' ' => spaces += 1,
        Some(cell) => {
            out.extend(std::iter::repeat_n(' ', spaces));
            out.push(cell.ch);
            spaces = cell.width - 1;
        }
        None => {
            spaces = 0;
            out.push('\n');
        }
    })
    .expect("uncapped parse cannot fail");
    out
}

struct Image {
    w: usize,
    h: usize,
    px: Vec<u8>, // RGB, row-major
}

impl Image {
    fn set(&mut self, x: usize, y: usize, (r, g, b): Rgb) {
        if x < self.w && y < self.h {
            let o = (y * self.w + x) * 3;
            self.px[o] = r;
            self.px[o + 1] = g;
            self.px[o + 2] = b;
        }
    }
    fn get(&self, x: usize, y: usize) -> Rgb {
        let x = x.min(self.w - 1);
        let y = y.min(self.h - 1);
        let o = (y * self.w + x) * 3;
        (self.px[o], self.px[o + 1], self.px[o + 2])
    }
}

/// Glyph index in `font.bin`, or `None` outside the embedded ranges.
fn glyph_index(ch: char) -> Option<usize> {
    let cp = ch as u32;
    let mut base = 0usize;
    for &(lo, hi) in RANGES {
        if (lo..hi).contains(&cp) {
            return Some(base + (cp - lo) as usize);
        }
        base += (hi - lo) as usize;
    }
    SINGLES.iter().position(|&s| s == cp).map(|i| base + i)
}

/// Alpha level 0..=3 of one glyph pixel. Characters outside the font
/// get a hollow box, the usual missing-glyph sign.
fn glyph_pixel(bitmap: Option<&[u8]>, x: usize, y: usize) -> u8 {
    if x >= GLYPH_W || y >= GLYPH_H {
        return 0;
    }
    match bitmap {
        Some(bitmap) => {
            let byte = bitmap[y * 2 + x / 4];
            (byte >> (6 - 2 * (x % 4))) & 3
        }
        None => {
            let border = x == 0 || x == GLYPH_W - 1 || y == 1 || y == GLYPH_H - 2;
            if border { 3 } else { 0 }
        }
    }
}

/// Bilinear sample of glyph alpha (0.0..=1.0) at fractional glyph
/// coordinates, so the 8x17 bitmap scales cleanly to a 12x24 cell.
fn glyph_alpha(bitmap: Option<&[u8]>, gx: f32, gy: f32) -> f32 {
    let x0 = gx.floor();
    let y0 = gy.floor();
    let fx = gx - x0;
    let fy = gy - y0;
    let at = |x: f32, y: f32| -> f32 {
        if x < 0.0 || y < 0.0 {
            0.0
        } else {
            f32::from(glyph_pixel(bitmap, x as usize, y as usize)) / 3.0
        }
    };
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Procedural alpha for box-drawing, block and braille characters.
/// `u`/`v` are 0.0..=1.0 across the cell. Returns `None` for
/// characters the bitmap font should draw.
fn procedural_alpha(ch: char, u: f32, v: f32) -> Option<f32> {
    let cp = ch as u32;
    match cp {
        // Braille: 2x4 dot grid, bit order per Unicode.
        0x2800..=0x28FF => {
            let bits = cp - 0x2800;
            let col = if u < 0.5 { 0 } else { 1 };
            let row = ((v * 4.0) as usize).min(3);
            let bit = [0, 1, 2, 6][row] + col * 3;
            // Dot centres sit inside each sub-cell; a radius test
            // keeps the dots round instead of square.
            let cu = (col as f32 + 0.5) / 2.0;
            let cv = (row as f32 + 0.5) / 4.0;
            let d = ((u - cu) * 2.0).powi(2) + ((v - cv) * 4.0).powi(2);
            Some(if bits >> bit & 1 == 1 && d < 0.55 {
                1.0
            } else {
                0.0
            })
        }
        // Block elements.
        0x2580..=0x259F => Some(block_alpha(cp, u, v)),
        // Box drawing: light/heavy/double all draw as one line of
        // the matching thickness class; rounded corners as corners.
        0x2500..=0x257F => Some(box_alpha(ch, u, v)),
        _ => None,
    }
}

fn block_alpha(cp: u32, u: f32, v: f32) -> f32 {
    // Shades first: they are alpha levels, not shapes.
    match cp {
        0x2591 => return 0.25,
        0x2592 => return 0.5,
        0x2593 => return 0.75,
        _ => {}
    }
    let on = match cp {
        0x2580 => v < 0.5,                                        // upper half
        0x2581..=0x2588 => v >= 1.0 - (cp - 0x2580) as f32 / 8.0, // lower eighths
        0x2589..=0x258F => u < (0x2590 - cp) as f32 / 8.0,        // left eighths
        0x2590 => u >= 0.5,                                       // right half
        0x2594 => v < 0.125,                                      // upper eighth
        0x2595 => u >= 0.875,                                     // right eighth
        // Quadrants: bitmask of TL, TR, BL, BR.
        0x2596..=0x259F => {
            let mask = [
                0b0100, 0b1000, 0b0001, 0b1101, 0b0110, 0b1110, 0b0111, 0b1011, 0b1001, 0b1111,
            ][(cp - 0x2596) as usize];
            let bit = match (u < 0.5, v < 0.5) {
                (true, true) => 0b0001,
                (false, true) => 0b0010,
                (true, false) => 0b0100,
                (false, false) => 0b1000,
            };
            mask & bit != 0
        }
        _ => false,
    };
    if on { 1.0 } else { 0.0 }
}

fn box_alpha(ch: char, u: f32, v: f32) -> f32 {
    // (north, east, south, west) arms. Diagonals and dashed variants
    // collapse to their solid neighbours.
    let arms: (bool, bool, bool, bool) = match ch {
        '─' | '━' | '╌' | '╍' | '┄' | '┅' | '┈' | '┉' | '═' => {
            (false, true, false, true)
        }
        '│' | '┃' | '╎' | '╏' | '┆' | '┇' | '┊' | '┋' | '║' => {
            (true, false, true, false)
        }
        '┌' | '┏' | '╭' | '╔' | '┍' | '┎' => (false, true, true, false),
        '┐' | '┓' | '╮' | '╗' | '┑' | '┒' => (false, false, true, true),
        '└' | '┗' | '╰' | '╚' | '┕' | '┖' => (true, true, false, false),
        '┘' | '┛' | '╯' | '╝' | '┙' | '┚' => (true, false, false, true),
        '├' | '┣' | '╠' | '┝' | '┞' | '┟' | '┠' | '┡' | '┢' => {
            (true, true, true, false)
        }
        '┤' | '┫' | '╣' | '┥' | '┦' | '┧' | '┨' | '┩' | '┪' => {
            (true, false, true, true)
        }
        '┬' | '┳' | '╦' | '┭' | '┮' | '┯' | '┰' | '┱' | '┲' => {
            (false, true, true, true)
        }
        '┴' | '┻' | '╩' | '┵' | '┶' | '┷' | '┸' | '┹' | '┺' => {
            (true, true, false, true)
        }
        '┼' | '╋' | '╬' | '┽' | '┾' | '┿' | '╀' | '╁' | '╂' | '╃' | '╄' | '╅' | '╆' | '╇' | '╈'
        | '╉' | '╊' => (true, true, true, true),
        '╴' | '╸' => (false, false, false, true),
        '╵' | '╹' => (true, false, false, false),
        '╶' | '╺' => (false, true, false, false),
        '╷' | '╻' => (false, false, true, false),
        '╱' => return if (u + v - 1.0).abs() < 0.09 { 1.0 } else { 0.0 },
        '╲' => return if (u - v).abs() < 0.09 { 1.0 } else { 0.0 },
        '╳' => {
            return if (u + v - 1.0).abs() < 0.09 || (u - v).abs() < 0.09 {
                1.0
            } else {
                0.0
            };
        }
        _ => (false, true, false, true),
    };
    let heavy = matches!(
        ch,
        '━' | '┃' | '┏' | '┓' | '┗' | '┛' | '┣' | '┫' | '┳' | '┻' | '╋'
    );
    let half = if heavy { 0.14 } else { 0.07 }; // half thickness, cell units
    let (n, e, s, w) = arms;
    let vert = (u - 0.5).abs() < half && ((n && v <= 0.5) || (s && v >= 0.5));
    let horiz = (v - 0.5).abs() < half * (CELL_W as f32 / CELL_H as f32)
        && ((w && u <= 0.5) || (e && u >= 0.5));
    if vert || horiz { 1.0 } else { 0.0 }
}

fn blend(fg: Rgb, bg: Rgb, alpha: f32) -> Rgb {
    let mix = |f: u8, b: u8| (f32::from(f) * alpha + f32::from(b) * (1.0 - alpha)).round() as u8;
    (mix(fg.0, bg.0), mix(fg.1, bg.1), mix(fg.2, bg.2))
}

// At most 256 double-width f32 masks (576 KiB of samples) per export.
const GLYPH_MASK_CACHE_LIMIT: usize = 256;

fn glyph_mask(cell: &Cell) -> Vec<f32> {
    let pixel_width = CELL_W * cell.width;
    let bitmap = glyph_index(cell.ch).map(|idx| &font()[idx * GLYPH_BYTES..][..GLYPH_BYTES]);
    let mut mask = Vec::with_capacity(pixel_width * CELL_H);
    for dy in 0..CELL_H {
        let v = (dy as f32 + 0.5) / CELL_H as f32;
        let gy = (dy as f32 + 0.5) * GLYPH_H as f32 / CELL_H as f32 - 0.5;
        for dx in 0..pixel_width {
            let u = (dx as f32 + 0.5) / pixel_width as f32;
            let alpha = if cell.style.underline && dy >= CELL_H - 3 {
                1.0
            } else if let Some(a) = procedural_alpha(cell.ch, u, v) {
                a
            } else {
                let mut gx = (dx as f32 + 0.5) * GLYPH_W as f32 / pixel_width as f32 - 0.5;
                if cell.style.italic {
                    gx -= (CELL_H - dy) as f32 * 0.03;
                }
                let mut a = glyph_alpha(bitmap, gx, gy);
                if cell.style.bold {
                    a = a.max(glyph_alpha(bitmap, gx - 0.7, gy));
                }
                a
            };
            mask.push(alpha.clamp(0.0, 1.0));
        }
    }
    mask
}

fn render(rendered: &str) -> Result<Image, String> {
    let rows = parse_cells(rendered)?;
    let cols = rows
        .iter()
        .map(|r| r.iter().map(|c| c.width).sum::<usize>())
        .max()
        .unwrap_or(0)
        .max(1);
    let w = PAD * 2 + cols * CELL_W;
    let h = PAD * 2 + rows.len() * CELL_H;
    if w.checked_mul(h)
        .is_none_or(|pixels| pixels > MAX_RASTER_PIXELS)
    {
        return Err(raster_too_large());
    }
    let mut img = Image {
        w,
        h,
        px: vec![0; w * h * 3],
    };
    for pixel in img.px.as_chunks_mut::<3>().0 {
        pixel.copy_from_slice(&[BG.0, BG.1, BG.2]);
    }
    let mut masks = HashMap::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let mut col = 0usize;
        let y0 = PAD + row_idx * CELL_H;
        for cell in row {
            let x0 = PAD + col * CELL_W;
            col += cell.width;
            let style = cell.style;
            let bg = style.bg.unwrap_or(BG);
            let cell_px_w = CELL_W * cell.width;
            if cell.ch == ' ' && !style.underline {
                if bg != BG {
                    for dy in 0..CELL_H {
                        let start = ((y0 + dy) * w + x0) * 3;
                        for pixel in img.px[start..start + cell_px_w * 3].as_chunks_mut::<3>().0 {
                            pixel.copy_from_slice(&[bg.0, bg.1, bg.2]);
                        }
                    }
                }
                continue;
            }
            let mut fg = style.fg.unwrap_or(FG);
            if style.dim {
                fg = blend(fg, bg, 0.6);
            }
            // Colours and dim affect only compositing, not glyph coverage.
            let key = (
                cell.ch,
                cell.width,
                style.bold,
                style.italic,
                style.underline,
            );
            if masks.len() == GLYPH_MASK_CACHE_LIMIT && !masks.contains_key(&key) {
                masks.clear();
            }
            let mask = masks.entry(key).or_insert_with(|| glyph_mask(cell));
            for (dy, row_mask) in mask.chunks_exact(cell_px_w).enumerate() {
                for (dx, &alpha) in row_mask.iter().enumerate() {
                    let rgb = if alpha == 0.0 {
                        if bg == BG {
                            continue;
                        }
                        bg
                    } else if alpha == 1.0 {
                        fg
                    } else {
                        blend(fg, bg, alpha)
                    };
                    img.set(x0 + dx, y0 + dy, rgb);
                }
            }
        }
    }
    Ok(img)
}

/// Encode `rendered` as a raster image. Oversized output and
/// dimensions a format cannot represent (GIF/JPEG store u16
/// dimensions) are errors, never silently truncated headers.
pub fn export_raster(rendered: &str, format: RasterFormat) -> Result<Vec<u8>, String> {
    let img = render(rendered)?;
    match format {
        RasterFormat::Png => Ok(png::encode(&img)),
        RasterFormat::Jpeg => jpeg::encode(&img),
        RasterFormat::Gif => gif::encode(&img),
        RasterFormat::Bmp => bmp(&img),
        RasterFormat::Ppm => Ok(ppm(&img)),
    }
}

/// u16 dimension for GIF/JPEG headers, or an error naming the
/// format instead of a wrapped-around size.
fn u16_dimension(value: usize, format: &str) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| {
        format!("{format} export is limited to 65535 pixels per dimension (got {value})")
    })
}

fn bmp(img: &Image) -> Result<Vec<u8>, String> {
    let row_bytes = (img.w * 3).div_ceil(4) * 4;
    let data_len = row_bytes * img.h;
    let file_len = u32::try_from(54 + data_len)
        .map_err(|_| "BMP export exceeds the 4 GiB format limit".to_string())?;
    let width = i32::try_from(img.w)
        .map_err(|_| "BMP export width exceeds the format limit".to_string())?;
    let height = i32::try_from(img.h)
        .map_err(|_| "BMP export height exceeds the format limit".to_string())?;
    let mut out = Vec::with_capacity(54 + data_len);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_len.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // compression = BI_RGB
    out.extend_from_slice(&(file_len - 54).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    for y in (0..img.h).rev() {
        let start = out.len();
        for x in 0..img.w {
            let (r, g, b) = img.get(x, y);
            out.extend_from_slice(&[b, g, r]);
        }
        out.resize(start + row_bytes, 0);
    }
    Ok(out)
}

fn ppm(img: &Image) -> Vec<u8> {
    let mut out = format!("P6\n{} {}\n255\n", img.w, img.h).into_bytes();
    out.extend_from_slice(&img.px);
    out
}

mod gif;
mod jpeg;
mod png;

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\x1b[36mOS\x1b[0m: Void \u{2588}\u{2591} \u{2500}\u{253c}\n\x1b[1;31mCPU\x1b[0m: \u{0410}\u{041c}\u{0414} \u{2801}\u{28ff}\n";

    #[test]
    fn formats_have_the_right_magic() {
        let png = export_raster(SAMPLE, RasterFormat::Png).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
        let jpg = export_raster(SAMPLE, RasterFormat::Jpeg).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
        let gif = export_raster(SAMPLE, RasterFormat::Gif).unwrap();
        assert_eq!(&gif[..6], b"GIF89a");
        assert_eq!(*gif.last().unwrap(), 0x3B);
        let bmp = export_raster(SAMPLE, RasterFormat::Bmp).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
            bmp.len()
        );
        let ppm = export_raster(SAMPLE, RasterFormat::Ppm).unwrap();
        assert!(ppm.starts_with(b"P6\n"));
    }

    #[test]
    fn text_export_strips_escapes() {
        assert_eq!(
            export_text(SAMPLE),
            "OS: Void \u{2588}\u{2591} \u{2500}\u{253c}\nCPU: \u{0410}\u{041c}\u{0414} \u{2801}\u{28ff}\n"
        );
    }

    #[test]
    fn text_keeps_empty_lines_tab_stops_and_internal_padding() {
        assert_eq!(export_text(""), "\n");
        assert_eq!(export_text("\n\r\nA\n\n"), "\n\nA\n\n");
        assert_eq!(
            export_text("中\x1b[1m\tX\u{301} \x1b[0m\t\n\t中Y中  "),
            "中       X\n        中 Y中\n"
        );
        assert_eq!(
            export_text("\x1b]8;;url\x07link\x1b]8;;\x1b\\\x1b[2K!\x1b["),
            "link!\n"
        );
    }

    #[test]
    fn raster_spaces_keep_background_underline_and_column_positions() {
        let img = render("  \x1b[48;2;1;2;3m \x1b[4m \x1b[0m█").unwrap();
        assert_eq!(img.get(PAD + CELL_W, PAD), BG);
        assert_eq!(img.get(PAD + 2 * CELL_W, PAD), (1, 2, 3));
        assert_eq!(img.get(PAD + 3 * CELL_W, PAD + CELL_H - 1), FG);
        assert_eq!(img.get(PAD + 4 * CELL_W, PAD), FG);
    }

    #[test]
    fn font_covers_ascii_and_cyrillic() {
        assert!(glyph_index('A').is_some());
        assert!(glyph_index('\u{0416}').is_some());
        assert!(glyph_index('\u{4e2d}').is_none());
        assert_eq!(font().len(), 939 * GLYPH_BYTES);
    }

    #[test]
    fn raster_dimensions_are_capped_not_truncated() {
        // One crafted long line / many lines: explicit error.
        let long_line = "x".repeat(MAX_RASTER_COLS + 1);
        let error = export_raster(&long_line, RasterFormat::Png).unwrap_err();
        assert!(error.contains("limited"), "{error}");
        let many_lines = "x\n".repeat(MAX_RASTER_ROWS + 1);
        assert!(export_raster(&many_lines, RasterFormat::Png).is_err());
        // Tab expansion counts towards the column cap.
        let tabs = "\t".repeat(MAX_RASTER_COLS / 8 + 1);
        assert!(export_raster(&tabs, RasterFormat::Png).is_err());
        // GIF/JPEG u16 headers: a dimension past 65535 is an error,
        // never a wrapped size. Checked at the encoder so the test
        // needs no giant image buffer.
        let wide = Image {
            w: 65_536,
            h: 1,
            px: vec![0; 3],
        };
        assert!(gif::encode(&wide).unwrap_err().contains("65535"));
        assert!(jpeg::encode(&wide).unwrap_err().contains("65535"));
        let tall = Image {
            w: 1,
            h: 65_536,
            px: vec![0; 3],
        };
        assert!(gif::encode(&tall).is_err());
        assert!(jpeg::encode(&tall).is_err());
        // A wide-but-legal line still encodes as PNG.
        let ok = "x".repeat(500);
        assert!(export_raster(&ok, RasterFormat::Png).is_ok());
    }
}
