//! Chafa-style image logos: pixels rendered as terminal text cells.
//!
//! This is the fallback that works in any truecolor terminal, with
//! no graphics protocol at all. Each cell is sampled on a 2x4
//! subpixel grid (the braille dot layout). A cell whose opaque
//! subpixels form a shape in roughly one colour becomes a braille
//! character in that colour; everything else becomes an upper
//! half-block (`▀`) with the top half as foreground and the bottom
//! half as background, which carries two colours per cell. Fully
//! transparent cells stay spaces, so the terminal background shows
//! through exactly like the ASCII logo.
//!
//! Sampling is area-averaged (each subpixel is the overlap-weighted
//! mean of the source pixels under it, RGB weighted by alpha), not
//! nearest-neighbour: at logo sizes the source is usually much
//! larger than the cell grid and nearest sampling turns thin lines
//! into noise.
//!
//! The result is plain text lines, one per terminal row, each
//! exactly `cols` cells wide. Unlike the graphics protocols there
//! is no escape sequence to hide behind: the renderer interleaves
//! these lines with the table rows, because writing the usual
//! reserving spaces over text cells would erase them.

use std::fmt::Write as _;

use super::sixel::RgbaImage;

/// Subpixels per cell, horizontally and vertically (braille layout).
const SUB_X: usize = 2;
const SUB_Y: usize = 4;
/// Alpha at or above this counts as an opaque braille dot.
const ALPHA_THRESHOLD: f64 = 128.0;
/// Opaque subpixels whose per-channel range stays within this are
/// "one colour" and may use a braille glyph instead of a half-block.
const BRAILLE_COLOR_RANGE: i32 = 48;

/// Braille dot bit for subpixel `(x, y)`, x in 0..2, y in 0..4.
/// Unicode braille numbering is column-major with the bottom row
/// appended: left column dots 1,2,3,7 and right column 4,5,6,8.
const BRAILLE_BITS: [[u32; SUB_Y]; SUB_X] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

#[derive(Debug, Clone, Copy, Default)]
struct Sample {
    /// Alpha-weighted mean colour.
    rgb: [u8; 3],
    /// Mean alpha, 0..=255.
    alpha: f64,
}

impl Sample {
    fn opaque(&self) -> bool {
        self.alpha >= ALPHA_THRESHOLD
    }
}

/// Area-average `image` down (or up) to a `width` x `height`
/// subpixel grid.
fn sample_grid(image: &RgbaImage, width: usize, height: usize) -> Vec<Sample> {
    let (sw, sh) = (image.width as f64, image.height as f64);
    let mut out = Vec::with_capacity(width * height);
    for ty in 0..height {
        let y0 = ty as f64 * sh / height as f64;
        let y1 = (ty + 1) as f64 * sh / height as f64;
        for tx in 0..width {
            let x0 = tx as f64 * sw / width as f64;
            let x1 = (tx + 1) as f64 * sw / width as f64;
            let mut rgb_sum = [0f64; 3];
            let mut alpha_sum = 0f64;
            let mut weight_sum = 0f64;
            let sx_start = x0.floor() as u32;
            let sx_end = (x1.ceil() as u32).min(image.width);
            let sy_start = y0.floor() as u32;
            let sy_end = (y1.ceil() as u32).min(image.height);
            for sy in sy_start..sy_end {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 {
                    continue;
                }
                for sx in sx_start..sx_end {
                    let wx = (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    if wx == 0.0 {
                        continue;
                    }
                    let weight = wx * wy;
                    let i = (sy as usize * image.width as usize + sx as usize) * 4;
                    let a = image.pixels[i + 3] as f64;
                    for ch in 0..3 {
                        rgb_sum[ch] += image.pixels[i + ch] as f64 * a * weight;
                    }
                    alpha_sum += a * weight;
                    weight_sum += weight;
                }
            }
            let alpha = if weight_sum > 0.0 {
                alpha_sum / weight_sum
            } else {
                0.0
            };
            let rgb = if alpha_sum > 0.0 {
                [
                    (rgb_sum[0] / alpha_sum).round().clamp(0.0, 255.0) as u8,
                    (rgb_sum[1] / alpha_sum).round().clamp(0.0, 255.0) as u8,
                    (rgb_sum[2] / alpha_sum).round().clamp(0.0, 255.0) as u8,
                ]
            } else {
                [0, 0, 0]
            };
            out.push(Sample { rgb, alpha });
        }
    }
    out
}

/// Mean of a slice of samples (alpha-weighted colour, mean alpha).
fn mean_sample(samples: &[Sample]) -> Sample {
    let mut rgb_sum = [0f64; 3];
    let mut alpha_sum = 0f64;
    for s in samples {
        for ch in 0..3 {
            rgb_sum[ch] += s.rgb[ch] as f64 * s.alpha;
        }
        alpha_sum += s.alpha;
    }
    let alpha = alpha_sum / samples.len().max(1) as f64;
    let rgb = if alpha_sum > 0.0 {
        [
            (rgb_sum[0] / alpha_sum).round().clamp(0.0, 255.0) as u8,
            (rgb_sum[1] / alpha_sum).round().clamp(0.0, 255.0) as u8,
            (rgb_sum[2] / alpha_sum).round().clamp(0.0, 255.0) as u8,
        ]
    } else {
        [0, 0, 0]
    };
    Sample { rgb, alpha }
}

/// One rendered cell: glyph plus optional truecolor fg/bg.
/// `None` colour means the terminal default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    glyph: char,
    fg: Option<[u8; 3]>,
    bg: Option<[u8; 3]>,
}

const BLANK: Cell = Cell {
    glyph: ' ',
    fg: None,
    bg: None,
};

/// Decide one cell from its 2x4 subpixels (`cell[x][y]`).
fn render_cell(cell: &[[Sample; SUB_Y]; SUB_X]) -> Cell {
    let flat: Vec<Sample> = cell.iter().flat_map(|col| col.iter().copied()).collect();
    let opaque: Vec<Sample> = flat.iter().copied().filter(Sample::opaque).collect();
    if opaque.is_empty() {
        return BLANK;
    }

    // Braille when the opaque dots form a partial shape (some dots
    // transparent) in roughly one colour: the glyph then carries
    // real shape information a half-block would smear away.
    if opaque.len() < SUB_X * SUB_Y {
        let mut lo = [255i32; 3];
        let mut hi = [0i32; 3];
        for s in &opaque {
            for ch in 0..3 {
                lo[ch] = lo[ch].min(s.rgb[ch] as i32);
                hi[ch] = hi[ch].max(s.rgb[ch] as i32);
            }
        }
        if (0..3).all(|ch| hi[ch] - lo[ch] <= BRAILLE_COLOR_RANGE) {
            let mut bits = 0u32;
            for (x, col) in cell.iter().enumerate() {
                for (y, sample) in col.iter().enumerate() {
                    if sample.opaque() {
                        bits |= BRAILLE_BITS[x][y];
                    }
                }
            }
            let glyph = char::from_u32(0x2800 + bits).unwrap_or(' ');
            return Cell {
                glyph,
                fg: Some(mean_sample(&opaque).rgb),
                bg: None,
            };
        }
    }

    // Half-block: top two subpixel rows against the bottom two.
    let top: Vec<Sample> = cell
        .iter()
        .flat_map(|col| col[..2].iter().copied())
        .collect();
    let bottom: Vec<Sample> = cell
        .iter()
        .flat_map(|col| col[2..].iter().copied())
        .collect();
    let top = mean_sample(&top);
    let bottom = mean_sample(&bottom);
    match (top.opaque(), bottom.opaque()) {
        (true, true) => Cell {
            glyph: '▀',
            fg: Some(top.rgb),
            bg: Some(bottom.rgb),
        },
        (true, false) => Cell {
            glyph: '▀',
            fg: Some(top.rgb),
            bg: None,
        },
        (false, true) => Cell {
            glyph: '▄',
            fg: Some(bottom.rgb),
            bg: None,
        },
        (false, false) => BLANK,
    }
}

/// Render `image` as `rows` text lines of `cols` cells each, with
/// truecolor SGR sequences. `None` for a zero size or a pixel
/// buffer that does not match the dimensions.
pub fn encode_chafa(image: &RgbaImage, cols: usize, rows: usize) -> Option<Vec<String>> {
    if cols == 0 || rows == 0 || image.width == 0 || image.height == 0 {
        return None;
    }
    if image.pixels.len() != image.width as usize * image.height as usize * 4 {
        return None;
    }
    let grid = sample_grid(image, cols * SUB_X, rows * SUB_Y);
    let at = |x: usize, y: usize| grid[y * cols * SUB_X + x];

    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut line = String::with_capacity(cols * 24);
        // Colour state, so runs of one colour emit one SGR sequence.
        let mut cur_fg: Option<Option<[u8; 3]>> = None;
        let mut cur_bg: Option<Option<[u8; 3]>> = None;
        for col in 0..cols {
            let mut cell = [[Sample::default(); SUB_Y]; SUB_X];
            for (x, column) in cell.iter_mut().enumerate() {
                for (y, sample) in column.iter_mut().enumerate() {
                    *sample = at(col * SUB_X + x, row * SUB_Y + y);
                }
            }
            let cell = render_cell(&cell);
            if cur_fg != Some(cell.fg) {
                match cell.fg {
                    Some([r, g, b]) => {
                        let _ = write!(line, "\x1b[38;2;{r};{g};{b}m");
                    }
                    None => line.push_str("\x1b[39m"),
                }
                cur_fg = Some(cell.fg);
            }
            if cur_bg != Some(cell.bg) {
                match cell.bg {
                    Some([r, g, b]) => {
                        let _ = write!(line, "\x1b[48;2;{r};{g};{b}m");
                    }
                    None => line.push_str("\x1b[49m"),
                }
                cur_bg = Some(cell.bg);
            }
            line.push(cell.glyph);
        }
        line.push_str("\x1b[0m");
        lines.push(line);
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixels: &[[u8; 4]]) -> RgbaImage {
        RgbaImage {
            width,
            height,
            pixels: pixels.iter().flat_map(|p| p.iter().copied()).collect(),
        }
    }

    /// Visible glyphs of a rendered line, SGR stripped.
    fn glyphs(line: &str) -> String {
        let mut out = String::new();
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                for ch in chars.by_ref() {
                    if ch == 'm' {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn halfblock_two_colours_one_cell() {
        // 1x2: red over blue, one cell. Both halves opaque and the
        // colours differ, so no braille: upper half-block, fg red,
        // bg blue.
        let img = image(1, 2, &[[255, 0, 0, 255], [0, 0, 255, 255]]);
        let lines = encode_chafa(&img, 1, 1).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(glyphs(&lines[0]), "▀");
        assert!(lines[0].contains("\x1b[38;2;255;0;0m"), "{:?}", lines[0]);
        assert!(lines[0].contains("\x1b[48;2;0;0;255m"), "{:?}", lines[0]);
        assert!(lines[0].ends_with("\x1b[0m"));
    }

    #[test]
    fn braille_shape_one_colour() {
        // 2x4 white diagonal on transparency: braille dots 1, 5, 6, 8
        // (bits 0x01 | 0x10 | 0x20 | 0x80 = 0xB1).
        let w = [255, 255, 255, 255];
        let t = [0, 0, 0, 0];
        let img = image(2, 4, &[w, t, t, w, t, w, t, w]);
        let lines = encode_chafa(&img, 1, 1).unwrap();
        assert_eq!(glyphs(&lines[0]), "\u{28b1}");
        assert!(
            lines[0].contains("\x1b[38;2;255;255;255m"),
            "{:?}",
            lines[0]
        );
        assert!(lines[0].contains("\x1b[49m"), "{:?}", lines[0]);
    }

    #[test]
    fn transparent_and_solid_cells() {
        let img = image(2, 1, &[[0, 0, 0, 0], [0, 255, 0, 255]]);
        let lines = encode_chafa(&img, 2, 1).unwrap();
        assert_eq!(glyphs(&lines[0]), " ▀");
        assert!(lines[0].contains("\x1b[38;2;0;255;0m"), "{:?}", lines[0]);
    }

    #[test]
    fn grid_size_and_colour_runs() {
        // Solid colour: one fg sequence for the whole line, every
        // line exactly `cols` glyphs.
        let img = image(8, 8, &[[10, 20, 30, 255]; 64]);
        let lines = encode_chafa(&img, 4, 2).unwrap();
        assert_eq!(lines.len(), 2);
        for line in &lines {
            assert_eq!(glyphs(line), "▀▀▀▀");
            assert_eq!(line.matches("\x1b[38;2;").count(), 1, "{line:?}");
        }
        assert!(encode_chafa(&img, 0, 2).is_none());
        assert!(encode_chafa(&img, 4, 0).is_none());
    }

    #[test]
    fn area_average_not_nearest() {
        // Half black, half white at 4x1 into one cell: the top and
        // bottom halves both average to mid gray, so fg == bg gray
        // instead of a nearest-sampled black or white.
        let img = image(
            4,
            1,
            &[
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [255, 255, 255, 255],
                [255, 255, 255, 255],
            ],
        );
        let lines = encode_chafa(&img, 1, 1).unwrap();
        assert!(
            lines[0].contains("\x1b[38;2;128;128;128m"),
            "{:?}",
            lines[0]
        );
    }
}
