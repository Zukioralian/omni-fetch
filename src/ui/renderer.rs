//! Rendering output: side-by-side or top logo, borders, colors, JSON export.
//!
//! Rendering is one pass straight into the caller's output buffer: logo
//! lines stream from the embedded blob (layout metadata is precomputed in
//! the logo index) and info rows are written in place, so there are no
//! intermediate `info_buf`/`logo_buf` copies or span/width vectors.

use std::borrow::Cow;

use crate::config::Config;
use crate::modules::ModuleOutput;
use crate::ui::logos::{self, Logo};
use crate::ui::themes::{
    FALLBACK_LOGO_FULL, FALLBACK_LOGO_MINI, Gradient, Theme, default_logo_color, find_gradient,
    find_theme, parse_color_spec,
};

pub struct Renderer<'a> {
    pub border: bool,
    pub border_title_align: &'a str,
    pub logo_mode: &'a str, // "auto", "mini", "none", "top", or a distro id
    pub logo_top: bool,
    pub nerd_only: bool,
    pub no_color: bool,
    pub theme: Option<&'static Theme>,
    pub gradient: Option<&'static Gradient>,
    pub key_style: Cow<'static, str>,
    pub title_style: Cow<'static, str>,
    /// `[style] separator` / `key_width` / `key_padding_left`.
    /// Defaults (`": "`, 0, 0) reproduce the historical output
    /// byte-for-byte.
    pub separator: &'a str,
    pub key_width: usize,
    pub key_padding_left: usize,
    /// `[style] separator_color` as an ANSI style; empty when unset
    /// or color is off, so the default row bytes do not change.
    pub separator_style: Cow<'static, str>,
    /// Per-part title styles (`[style] title_user_color` /
    /// `title_at_color` / `title_host_color`); `None` parts fall
    /// back to `title_style`. All `None` keeps the historical
    /// single-style title rendering byte-for-byte.
    pub title_part_styles: [Option<Cow<'static, str>>; 3],
    /// Prepared image logo replacing the ASCII logo. `None` unless an
    /// image was requested *and* the terminal can show it (see
    /// `ui::image`); the default run never touches this beyond the
    /// `is_some` checks in `write_table`.
    pub image: Option<crate::ui::image::ImageLogo>,
    /// Custom ASCII art from `--logo-file` / `logo_file`, loaded by
    /// `main`. Replaces the distro logo as-is: no oversized downgrade
    /// to a mini variant (the user picked this art), though a side
    /// logo that leaves no room for the text on a narrow terminal is
    /// still dropped. `None` on the default path.
    pub custom_logo: Option<Logo>,
    /// ASCII logo padding from `logo_padding_*` (see `Config`).
    /// Defaults (0 / 3 / 0 / `None`) reproduce the historical layout
    /// byte for byte. Image logos ignore these: their column is the
    /// image itself, sized in cells by `image_cols`/`image_rows`.
    pub logo_padding_left: usize,
    pub logo_padding_right: usize,
    pub logo_padding_top: usize,
    pub logo_padding_bottom: Option<usize>,
    /// `[style] disable_linewrap`: clip long lines at the terminal's
    /// right edge instead of letting the terminal wrap them.
    pub disable_linewrap: bool,
    /// Terminal width in cells when stdout is a terminal, `None` for
    /// pipes, files, JSON and export. `main` fills this with a single
    /// `TIOCGWINSZ` ioctl, and only when a logo may be shown or
    /// linewrap clipping was requested; `None` disables both the
    /// narrow-terminal logo downgrade and the DECAWM escapes. The
    /// oversized-logo downgrade (see `MAX_LOGO_LINES`) applies
    /// either way.
    pub terminal_width: Option<usize>,
}

/// Minimum text-column width a side logo must leave behind. A side
/// logo (plus its padding) is kept only while the terminal is at
/// least `left + logo + right + MIN_TEXT_WIDTH` cells wide; below
/// that the mini logo is tried, and below the mini threshold the
/// logo is dropped entirely. With a typical ~38-cell logo and the
/// default padding that keeps the full logo down to ~81 cells and
/// the mini logo down to ~60.
pub const MIN_TEXT_WIDTH: usize = 40;

/// Largest normal logo shown as-is. A handful of embedded logos are
/// outliers (Void is 36 lines × 82 cells, OpenBSD 43 × 100, against a
/// median of 18 × 39 over all 479 normal logos): beside the default
/// 14-row table they dominate the output and push the text column far
/// right even on a wide terminal, where the narrow-terminal downgrade
/// below never fires. A normal logo taller than this many lines or
/// wider than this many cells is replaced by the same distro's mini
/// variant when one exists, on any output (terminal, pipe, export);
/// without a mini variant the art is kept rather than swapped for a
/// generic logo. At these caps 13 of 479 logos downgrade (11 have a
/// mini); common tall logos (Ubuntu 30 × 55, Fedora 30 × 60, NixOS
/// 30 × 65) stay full-size.
pub const MAX_LOGO_LINES: usize = 32;
pub const MAX_LOGO_WIDTH: usize = 65;

/// True when a logo is an oversized outlier (see [`MAX_LOGO_LINES`]).
pub fn logo_oversized(line_count: usize, max_width: usize) -> bool {
    line_count > MAX_LOGO_LINES || max_width > MAX_LOGO_WIDTH
}

/// Which logo variant fits a terminal of a known width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrowLogo {
    /// The requested logo fits.
    Requested,
    /// Only the mini variant fits.
    Mini,
    /// Neither fits: render the table without a logo.
    None,
}

/// Cells a logo variant needs: padding plus art, and beside the
/// table also the minimum text column. Above the table only the art
/// itself must fit.
pub fn logo_needed_width(
    padding_left: usize,
    logo_width: usize,
    padding_right: usize,
    top: bool,
) -> usize {
    padding_left
        + logo_width
        + if top {
            0
        } else {
            padding_right + MIN_TEXT_WIDTH
        }
}

/// Pure narrow-terminal choice, split from logo loading so the
/// thresholds are testable without a terminal. `needed_mini` is
/// `None` when the requested logo already is the mini variant.
pub fn narrow_logo_choice(
    terminal_width: usize,
    needed_requested: usize,
    needed_mini: Option<usize>,
) -> NarrowLogo {
    if terminal_width >= needed_requested {
        NarrowLogo::Requested
    } else if needed_mini.is_some_and(|needed| terminal_width >= needed) {
        NarrowLogo::Mini
    } else {
        NarrowLogo::None
    }
}

/// Terminal width in cells, or `None` when stdout is not a terminal
/// (one `TIOCGWINSZ` ioctl; it doubles as the tty check, so no
/// separate `isatty` call is needed).
pub fn terminal_width() -> Option<usize> {
    #[cfg(unix)]
    {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
        (ok && ws.ws_col > 0).then_some(ws.ws_col as usize)
    }
    #[cfg(windows)]
    {
        crate::platform::console_window_size().map(|(cols, _)| cols)
    }
}

#[inline(always)]
fn lerp_ch(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round() as u8
}

fn sample_gradient(stops: &[(u8, u8, u8)], t: f32) -> (u8, u8, u8) {
    if stops.is_empty() {
        return (255, 255, 255);
    }
    if stops.len() == 1 || t <= 0.0 {
        return stops[0];
    }
    if t >= 1.0 {
        return *stops.last().unwrap();
    }

    let n = stops.len() - 1;
    let scaled = t * n as f32;
    let idx = scaled.floor() as usize;
    let frac = scaled - idx as f32;
    let c1 = stops[idx];
    let c2 = stops[(idx + 1).min(n)];

    (
        lerp_ch(c1.0, c2.0, frac),
        lerp_ch(c1.1, c2.1, frac),
        lerp_ch(c1.2, c2.2, frac),
    )
}

/// Zero-width and East-Asian-wide ranges, sorted and merged so one binary
/// search replaces the old chain of range checks. Widths are exactly the
/// ones the original `char_cell_width` returned.
const WIDTH_RANGES: &[(u32, u32, u8)] = &[
    (0x0300, 0x036F, 0), // combining marks
    (0x1100, 0x115F, 2),
    (0x1AB0, 0x1AFF, 0),
    (0x1DC0, 0x1DFF, 0),
    (0x200B, 0x200F, 0),
    (0x2028, 0x202E, 0),
    (0x2060, 0x206F, 0),
    (0x2329, 0x232A, 2),
    (0x2E80, 0x303E, 2),
    (0x3040, 0xA4CF, 2),
    (0xAC00, 0xD7A3, 2),
    (0xF900, 0xFAFF, 2),
    (0xFE00, 0xFE0F, 0),
    (0xFE10, 0xFE19, 2),
    (0xFE30, 0xFE6F, 2),
    (0xFF01, 0xFF60, 2),
    (0xFFE0, 0xFFE6, 2),
    (0x1F300, 0x1F64F, 2),
    (0x1F680, 0x1F6FF, 2),
    (0x1F900, 0x1F9FF, 2),
    (0x20000, 0x2FA1F, 2),
    (0xE0100, 0xE01EF, 0),
];

pub fn char_cell_width(c: char) -> usize {
    let cp = c as u32;
    if (0x20..=0x7E).contains(&cp) {
        return 1;
    }
    if cp < 0x20 || (0x7F..0xA0).contains(&cp) {
        return 0;
    }
    if cp < 0x0300 {
        return 1;
    }
    match WIDTH_RANGES.binary_search_by(|&(lo, hi, _)| {
        if cp < lo {
            std::cmp::Ordering::Greater
        } else if cp > hi {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(idx) => WIDTH_RANGES[idx].2 as usize,
        Err(_) => 1,
    }
}

/// True when `bytes[i..i + 32]` are all printable ASCII (0x20..=0x7E).
/// Caller must have detected AVX2 and checked the length.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn printable_ascii_32(bytes: &[u8], i: usize) -> bool {
    use core::arch::x86_64::*;
    let lo = _mm256_set1_epi8(0x1F);
    let hi = _mm256_set1_epi8(0x7F);
    let mask: u32;
    // SAFETY: see the caller contract above. Scratch registers are
    // named explicitly so they cannot alias the key operands.
    unsafe {
        core::arch::asm!(
            "vmovdqu ymm0, [{p}]",
            "vpcmpgtb ymm1, ymm0, {lo}",
            "vpcmpgtb ymm2, {hi}, ymm0",
            "vpand ymm1, ymm1, ymm2",
            "vpmovmskb {mask:e}, ymm1",
            p = in(reg) bytes.as_ptr().add(i),
            lo = in(ymm_reg) lo,
            hi = in(ymm_reg) hi,
            out("ymm0") _, out("ymm1") _, out("ymm2") _,
            mask = lateout(reg) mask,
            options(pure, readonly, nostack)
        );
    }
    mask == u32::MAX
}

pub fn string_cell_width(s: &str) -> usize {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut width = 0;

    // AVX2 inline asm checks 32 printable-ASCII bytes per iteration
    // instead of SSE2's 16. Measured on printable runs: 96 B 5.8 -> 5.3
    // ns, 256 B 13.8 -> 9.6 ns, but 64 B loses (4.3 -> 4.8 ns) once
    // feature detection is included, so only long strings take this
    // path and detection runs once per call, not per chunk.
    #[cfg(target_arch = "x86_64")]
    let avx2 = len >= 96 && is_x86_feature_detected!("avx2");

    while i < len {
        #[cfg(target_arch = "x86_64")]
        if avx2 && i + 32 <= len {
            let all_printable_ascii = unsafe { printable_ascii_32(bytes, i) };
            if all_printable_ascii {
                width += 32;
                i += 32;
                continue;
            }
        }
        #[cfg(target_arch = "x86_64")]
        if i + 16 <= len {
            let all_printable_ascii = unsafe {
                use std::arch::x86_64::*;
                let chunk = _mm_loadu_si128(bytes.as_ptr().add(i) as *const __m128i);
                let lo = _mm_set1_epi8(0x1F);
                let hi = _mm_set1_epi8(0x7F);
                let gt_lo = _mm_cmpgt_epi8(chunk, lo);
                let lt_hi = _mm_cmpgt_epi8(hi, chunk);
                let mask = _mm_movemask_epi8(_mm_and_si128(gt_lo, lt_hi));
                mask == 0xFFFF
            };
            if all_printable_ascii {
                width += 16;
                i += 16;
                continue;
            }
        }
        if bytes[i] == 0x1B {
            i = crate::utils::skip_ansi(bytes, i);
            continue;
        }

        let b = bytes[i];
        if b < 0x80 {
            if (0x20..=0x7E).contains(&b) {
                width += 1;
            }
            i += 1;
        } else {
            let rem = &s[i..];
            if let Some(ch) = rem.chars().next() {
                width += char_cell_width(ch);
                i += ch.len_utf8();
            } else {
                i += 1;
            }
        }
    }

    width
}

#[inline]
fn push_spaces(out: &mut String, mut n: usize) {
    const SPACES: &str = "                                                                                                                                ";
    while n > 0 {
        let chunk = n.min(SPACES.len());
        out.push_str(&SPACES[..chunk]);
        n -= chunk;
    }
}

#[inline]
/// Append the colour reset after a logo line that actually
/// emitted colour (the segment from `line_start` holds an ESC),
/// unless it already ends with one (`$0` in the art, or the
/// trailing reset `push_colorized` adds): one reset per coloured
/// line, never a duplicate, and none after plain art whose raw
/// escapes were stripped at load.
fn push_logo_reset(out: &mut String, reset: &str, line_start: usize) {
    if !reset.is_empty() && out[line_start..].contains('\x1b') && !out.ends_with(reset) {
        out.push_str(reset);
    }
}

fn push_dashes(out: &mut String, mut n: usize) {
    // 32 box-drawing dashes (3 bytes each), pushed in chunks instead of
    // one `push(char)` per cell.
    const DASHES: &str = "────────────────────────────────";
    while n > 0 {
        let chunk = n.min(32);
        out.push_str(&DASHES[..chunk * 3]);
        n -= chunk;
    }
}

// Only the layout branches that actually emit graphics can request a split.
// The offset includes any clipping prefix already written to the buffer.
enum ImageEscape<'a> {
    Inline,
    Split(&'a mut Option<usize>),
}

impl ImageEscape<'_> {
    fn write(self, out: &mut String, escape: &str) {
        match self {
            Self::Inline => out.push_str(escape),
            Self::Split(offset) => *offset = Some(out.len()),
        }
    }
}

impl<'a> Renderer<'a> {
    pub fn new(cfg: &'a Config, theme_arg: Option<&str>, gradient_arg: Option<&str>) -> Self {
        let theme = theme_arg.or(cfg.theme.as_deref()).and_then(find_theme);

        let gradient = gradient_arg.and_then(find_gradient);

        let no_color = !cfg.color
            || crate::utils::env_present(c"NO_COLOR")
            || crate::utils::env_trimmed_str(c"TERM") == Some("dumb");

        // [style] colors: explicit key_color/title_color win over the
        // theme, the theme wins over the built-in default. Invalid specs
        // fall back (the config checker reports them). Theme/default
        // styles are borrowed statics; only custom or bold-combined
        // styles allocate.
        let custom_key = cfg.key_color.as_deref().and_then(parse_color_spec);
        let key_style: Cow<'static, str> = if no_color {
            Cow::Borrowed("")
        } else if let Some(color) = custom_key {
            if cfg.bold_key {
                Cow::Owned(format!("\x1b[1m{color}"))
            } else {
                Cow::Owned(color)
            }
        } else if let Some(theme) = theme {
            if cfg.bold_key {
                Cow::Owned(format!("\x1b[1m{}", theme.key_color))
            } else {
                Cow::Borrowed(theme.key_color)
            }
        } else if cfg.bold_key {
            Cow::Borrowed("\x1b[1;36m")
        } else {
            Cow::Borrowed("\x1b[36m")
        };
        let title_style: Cow<'static, str> = if no_color {
            Cow::Borrowed("")
        } else if let Some(color) = cfg.title_color.as_deref().and_then(parse_color_spec) {
            Cow::Owned(color)
        } else if let Some(theme) = theme {
            Cow::Borrowed(theme.title_color)
        } else {
            Cow::Borrowed("")
        };
        // Part colours beat `title_color`, which beats the theme:
        // an unset part simply inherits `title_style` at render.
        let part_style = |spec: &Option<String>| -> Option<Cow<'static, str>> {
            if no_color {
                None
            } else {
                spec.as_deref().and_then(parse_color_spec).map(Cow::Owned)
            }
        };
        let title_part_styles = [
            part_style(&cfg.title_user_color),
            part_style(&cfg.title_at_color),
            part_style(&cfg.title_host_color),
        ];

        Self {
            border: cfg.border,
            border_title_align: &cfg.border_title_align,
            logo_mode: &cfg.logo,
            logo_top: false,
            nerd_only: false,
            no_color,
            theme,
            gradient,
            key_style,
            title_style,
            separator: &cfg.separator,
            key_width: cfg.key_width,
            key_padding_left: cfg.key_padding_left,
            separator_style: if no_color {
                Cow::Borrowed("")
            } else if let Some(color) = cfg.separator_color.as_deref().and_then(parse_color_spec) {
                Cow::Owned(color)
            } else {
                Cow::Borrowed("")
            },
            title_part_styles,
            image: None,
            custom_logo: None,
            logo_padding_left: cfg.logo_padding_left,
            logo_padding_right: cfg.logo_padding_right,
            logo_padding_top: cfg.logo_padding_top,
            logo_padding_bottom: cfg.logo_padding_bottom,
            disable_linewrap: cfg.disable_linewrap,
            terminal_width: None,
        }
    }

    /// Turns colour off after construction. Export no longer uses
    /// this (it translates SGR to span/tspan styles); kept for tests
    /// that pin the no-colour rendering.
    #[cfg(test)]
    pub fn disable_color(&mut self) {
        // An image escape must never reach HTML/SVG export either.
        self.image = None;
        self.no_color = true;
        self.key_style = Cow::Borrowed("");
        self.title_style = Cow::Borrowed("");
        self.separator_style = Cow::Borrowed("");
        self.title_part_styles = [None, None, None];
    }

    /// Renders the table into `out`, one line per `\n`, in a single pass.
    pub fn write_table(&self, out: &mut String, distro_id: &str, items: &[ModuleOutput]) {
        self.render_table(out, distro_id, items, ImageEscape::Inline);
    }

    fn render_table(
        &self,
        out: &mut String,
        distro_id: &str,
        items: &[ModuleOutput],
        image_escape: ImageEscape<'_>,
    ) {
        // There is no wrapping of our own to disable: long lines are
        // emitted whole and the terminal wraps them, which breaks the
        // side-by-side alignment on the continuation lines.
        // `disable_linewrap` asks the terminal to clip instead
        // (DECAWM off, restored right after the table). Only on a
        // real terminal: pipes, JSON and export never see the escapes.
        let clip = self.disable_linewrap && self.terminal_width.is_some();
        if clip {
            out.push_str("\x1b[?7l");
        }
        self.write_table_inner(out, distro_id, items, image_escape);
        if clip {
            out.push_str("\x1b[?7h");
        }
    }

    fn write_table_inner(
        &self,
        out: &mut String,
        distro_id: &str,
        items: &[ModuleOutput],
        image_escape: ImageEscape<'_>,
    ) {
        let (key_style, reset) = self.key_style();

        // A prepared image takes the logo's place wherever the logo
        // would go. `main` only prepares one when the layout shows a
        // logo (or `--image` explicitly overrode `logo = none`), the
        // output is a colour tty and it is not JSON/export; every
        // other run falls through to the ASCII logo below.
        let image = self.image.as_ref();

        if self.logo_mode == "none" && !self.border && image.is_none() {
            for item in items {
                self.append_row(out, item, key_style, reset);
                out.push('\n');
            }
            return;
        }

        let top_logo = self.logo_top || self.logo_mode == "top";

        if self.border {
            // A top logo goes above the frame; a side logo is still
            // suppressed by the border (documented in CONFIG.md).
            if top_logo && (self.logo_mode != "none" || image.is_some()) {
                match image {
                    Some(image) => Self::write_top_image(out, image, image_escape),
                    None => {
                        if let Some((logo, color)) = self.resolve_logo(distro_id, true) {
                            self.write_top_logo(out, &logo, color, reset);
                        }
                    }
                }
            }
            self.write_border(out, items, key_style, reset);
            return;
        }

        if let Some(image) = image {
            if top_logo {
                Self::write_top_image(out, image, image_escape);
                for item in items {
                    self.append_row(out, item, key_style, reset);
                    out.push('\n');
                }
            } else if let Some(lines) = &image.text_lines {
                // Chafa: the logo is text cells, so interleave its
                // lines with the rows instead of reserving the
                // column with spaces (which would erase them).
                let max_lines = image.rows.max(items.len());
                for line_idx in 0..max_lines {
                    match lines.get(line_idx) {
                        Some(line) => out.push_str(line),
                        None => push_spaces(out, image.cols),
                    }
                    if let Some(item) = items.get(line_idx) {
                        push_spaces(out, 3);
                        self.append_row(out, item, key_style, reset);
                    }
                    out.push('\n');
                }
            } else {
                // Side-by-side: the escape leaves the cursor at the
                // image origin; spaces reserve the image column on
                // every line, including lines past the image height,
                // exactly like an exhausted ASCII logo. Lines past
                // the last row still advance past the image.
                image_escape.write(out, &image.escape);
                let max_lines = image.rows.max(items.len());
                for line_idx in 0..max_lines {
                    if let Some(item) = items.get(line_idx) {
                        push_spaces(out, image.cols + 3);
                        self.append_row(out, item, key_style, reset);
                    }
                    out.push('\n');
                }
            }
            return;
        }

        let Some((logo, color)) = self.resolve_logo(distro_id, top_logo) else {
            // Narrow terminal: neither the requested nor the mini
            // logo leaves room for the text, so the table stands
            // alone (padding included in the verdict, hence also
            // dropped with the logo).
            for item in items {
                self.append_row(out, item, key_style, reset);
                out.push('\n');
            }
            return;
        };

        if top_logo {
            self.write_top_logo(out, &logo, color, reset);
            for item in items {
                self.append_row(out, item, key_style, reset);
                out.push('\n');
            }
            return;
        }

        // Side-by-side: the logo's max width is known from the index (or
        // computed once for a custom logo), each line's own width comes
        // back from the colourising write, so rows interleave directly.
        // `logo_padding_top` shifts the art down against the rows,
        // `logo_padding_bottom` extends the logo column past the art;
        // both default to the historical layout.
        let max_logo_width = logo.max_width;
        let padding_bottom = self.logo_padding_bottom.unwrap_or(0);
        let logo_span = self.logo_padding_top + logo.line_count + padding_bottom;
        let max_lines = logo_span.max(items.len());
        let mut logo_lines = logo.lines();
        let mut rows = items.iter();
        for line_idx in 0..max_lines {
            let in_logo = line_idx >= self.logo_padding_top
                && line_idx < self.logo_padding_top + logo.line_count;
            let raw = if in_logo { logo_lines.next() } else { None };
            let item = rows.next();
            if max_logo_width > 0 {
                push_spaces(out, self.logo_padding_left);
                let line_start = out.len();
                let width = match raw {
                    Some(raw) => {
                        let art_idx = line_idx - self.logo_padding_top;
                        self.write_logo_line(
                            out,
                            raw,
                            art_idx,
                            logo.line_count,
                            color,
                            logo.has_dollar,
                        )
                    }
                    None => 0,
                };
                push_logo_reset(out, reset, line_start);
                push_spaces(
                    out,
                    max_logo_width.saturating_sub(width) + self.logo_padding_right,
                );
                if let Some(item) = item {
                    self.append_row(out, item, key_style, reset);
                }
            } else if let Some(item) = item {
                self.append_row(out, item, key_style, reset);
            }
            out.push('\n');
        }
    }

    fn id_for_logo<'b>(&'b self, distro_id: &'b str) -> &'b str {
        if matches!(self.logo_mode, "auto" | "mini" | "top") {
            distro_id
        } else {
            self.logo_mode
        }
    }

    fn load_logo_variant(&self, distro_id: &str, mini: bool) -> (Logo, &'static str) {
        let id_for_logo = self.id_for_logo(distro_id);
        let logo = logos::load_logo(id_for_logo, mini).unwrap_or_else(|| {
            Logo::from_static_text(if mini {
                FALLBACK_LOGO_MINI
            } else {
                FALLBACK_LOGO_FULL
            })
        });
        let color = self.theme.map_or_else(
            || default_logo_color(id_for_logo),
            |theme| theme.accent_color,
        );
        (logo, color)
    }

    /// The same distro's real mini logo, if one exists. Unlike
    /// `load_logo_variant` this never substitutes the generic
    /// fallback art: an oversized logo without a mini variant keeps
    /// its own art instead of turning into a different distro.
    fn load_real_mini(&self, distro_id: &str) -> Option<Logo> {
        logos::load_logo_exact(self.id_for_logo(distro_id), true)
    }

    /// The logo to render, after the oversized and narrow-terminal
    /// downgrades. An oversized normal logo (see [`MAX_LOGO_LINES`],
    /// e.g. Void at 36 × 82) becomes the same distro's mini variant
    /// on any output, wide terminal and pipe included; without a
    /// mini variant it is kept as-is. Without a known terminal
    /// width (pipe, JSON, export, tests) nothing else changes. On a
    /// terminal too narrow for the result, the mini variant of the
    /// same distro is tried; if that does not fit either, `None`
    /// drops the logo. An explicitly requested distro ID downgrades
    /// the same way; `logo = mini` can only drop, never upgrade.
    fn resolve_logo(&self, distro_id: &str, top: bool) -> Option<(Logo, &'static str)> {
        if let Some(logo) = &self.custom_logo {
            let color = self.theme.map_or("\x1b[36m", |theme| theme.accent_color);
            if !top
                && let Some(term_width) = self.terminal_width
                && term_width
                    < logo_needed_width(
                        self.logo_padding_left,
                        logo.max_width,
                        self.logo_padding_right,
                        false,
                    )
            {
                return None;
            }
            return Some((logo.clone(), color));
        }
        let mini = self.logo_mode == "mini";
        let (mut logo, color) = self.load_logo_variant(distro_id, mini);
        let mut is_mini = mini;
        if !mini
            && logo_oversized(logo.line_count, logo.max_width)
            && let Some(mini_logo) = self.load_real_mini(distro_id)
            && mini_logo.line_count < logo.line_count
            && mini_logo.max_width < logo.max_width
        {
            logo = mini_logo;
            is_mini = true;
        }
        let Some(term_width) = self.terminal_width else {
            return Some((logo, color));
        };
        let needed = |width: usize| {
            logo_needed_width(self.logo_padding_left, width, self.logo_padding_right, top)
        };
        if term_width >= needed(logo.max_width) {
            return Some((logo, color));
        }
        if is_mini {
            return None;
        }
        let (mini_logo, mini_color) = self.load_logo_variant(distro_id, true);
        match narrow_logo_choice(
            term_width,
            needed(logo.max_width),
            Some(needed(mini_logo.max_width)),
        ) {
            NarrowLogo::Mini => Some((mini_logo, mini_color)),
            // Requested was already ruled out above.
            NarrowLogo::Requested | NarrowLogo::None => None,
        }
    }

    /// Image above the table: the escape leaves the cursor at the
    /// image origin, so `rows` newlines move below the image and one
    /// more leaves the blank separator line the ASCII top logo has.
    fn write_top_image(
        out: &mut String,
        image: &crate::ui::image::ImageLogo,
        image_escape: ImageEscape<'_>,
    ) {
        if let Some(lines) = &image.text_lines {
            for line in lines {
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
            return;
        }
        image_escape.write(out, &image.escape);
        for _ in 0..=image.rows {
            out.push('\n');
        }
    }

    fn write_top_logo(&self, out: &mut String, logo: &Logo, color: &str, reset: &str) {
        for _ in 0..self.logo_padding_top {
            out.push('\n');
        }
        for (line_idx, raw) in logo.lines().enumerate() {
            push_spaces(out, self.logo_padding_left);
            let line_start = out.len();
            self.write_logo_line(out, raw, line_idx, logo.line_count, color, logo.has_dollar);
            push_logo_reset(out, reset, line_start);
            out.push('\n');
        }
        // `logo_padding_right` is the side-layout gap and has no top
        // counterpart (trailing spaces would be invisible). Bottom
        // padding is exact when set; unset keeps the historical one
        // blank separator line under a non-empty logo.
        let blanks = self
            .logo_padding_bottom
            .unwrap_or(usize::from(logo.line_count > 0));
        for _ in 0..blanks {
            out.push('\n');
        }
    }

    /// Writes one logo line (stripped / gradient / colourised) and returns
    /// its visible width, `$<digit>` placeholders excluded.
    fn write_logo_line(
        &self,
        out: &mut String,
        raw: &str,
        line_idx: usize,
        num_lines: usize,
        default_color: &str,
        has_dollar: bool,
    ) -> usize {
        if self.no_color {
            logos::push_stripped(out, raw)
        } else if let Some(grad) = self.gradient {
            if has_dollar && raw.contains('$') {
                logos::push_colorized(out, raw, "")
            } else {
                use std::fmt::Write as _;
                let t = if num_lines <= 1 {
                    0.0
                } else {
                    line_idx as f32 / (num_lines - 1) as f32
                };
                let (r, g, b) = sample_gradient(grad.colors, t);
                let _ = write!(out, "\x1b[38;2;{};{};{}m", r, g, b);
                out.push_str(raw);
                logos::visible_width(raw)
            }
        } else {
            logos::push_colorized(out, raw, default_color)
        }
    }

    /// A key label of `""` or exactly `" "` (from `[keys]`, or a
    /// layout module's empty label) hides the key, the separator
    /// and the left padding: only the value is rendered.
    fn key_hidden(item: &ModuleOutput) -> bool {
        item.key.is_empty() || item.key == " "
    }

    /// Visible width of a row from its raw key/value, without scanning the
    /// styled row (key/title styles and resets contribute nothing). ANSI
    /// embedded in the value itself (colours module, template colours)
    /// is still skipped by `string_cell_width`.
    fn row_width(&self, item: &ModuleOutput) -> usize {
        let key_width = if Self::key_hidden(item) {
            0
        } else if self.nerd_only {
            // Icons keep their historical single trailing space;
            // separator/key_width do not apply to them.
            self.key_padding_left + string_cell_width(&item.key) + 1
        } else {
            self.key_padding_left
                + string_cell_width(&item.key).max(self.key_width)
                + string_cell_width(self.separator)
        };
        key_width + string_cell_width(&item.value)
    }

    /// Split a value into lines of at most `budget` visible cells
    /// for the border frame. Words stay whole when they fit; a
    /// single word longer than the budget is cut by cells. ANSI
    /// sequences travel with the character after them and cost no
    /// width, including a space right after a sequence. Runs of
    /// spaces keep their length inside a line; at a wrap one space
    /// is the break itself and any further spaces start the next
    /// line. Only rows that exceed the frame cap come through
    /// here, so ordinary values keep their exact spacing.
    fn wrap_value(value: &str, budget: usize) -> Vec<String> {
        let budget = budget.max(1);
        // Units: one visible character plus any ANSI before it.
        // The flag marks a space even when ANSI precedes it.
        let bytes = value.as_bytes();
        type Unit = (String, usize, bool);
        let mut units: Vec<Unit> = Vec::new();
        let mut pending = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == 0x1B {
                let end = crate::utils::skip_ansi(bytes, i);
                pending.push_str(&value[i..end]);
                i = end;
                continue;
            }
            let ch_len = value[i..].chars().next().map_or(1, char::len_utf8);
            let ch = value[i..i + ch_len].chars().next().unwrap_or(' ');
            let mut text = std::mem::take(&mut pending);
            text.push(ch);
            units.push((text, char_cell_width(ch), ch == ' '));
            i += ch_len;
        }
        if !pending.is_empty() {
            match units.last_mut() {
                Some(last) => last.0.push_str(&pending),
                None => units.push((pending, 0, false)),
            }
        }
        // Tokens alternate between space runs and words, so a run
        // of spaces is one token with its full width.
        let mut tokens: Vec<(bool, Vec<Unit>)> = Vec::new();
        for unit in units {
            match tokens.last_mut() {
                Some((is_space, group)) if *is_space == unit.2 => group.push(unit),
                _ => tokens.push((unit.2, vec![unit])),
            }
        }
        let token_width = |group: &[Unit]| -> usize { group.iter().map(|u| u.1).sum() };

        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        let mut line_width = 0usize;
        // Append a token that may be longer than a whole line,
        // cutting it by cells. The last chunk stays current.
        macro_rules! append_cut {
            ($group:expr) => {
                for (text, width, _) in $group {
                    if line_width + width > budget && line_width > 0 {
                        lines.push(std::mem::take(&mut line));
                        line_width = 0;
                    }
                    line.push_str(&text);
                    line_width += width;
                }
            };
        }
        let mut iter = tokens.into_iter().peekable();
        while let Some((is_space, group)) = iter.next() {
            let width = token_width(&group);
            if !is_space {
                if line_width > 0 && line_width + width > budget {
                    lines.push(std::mem::take(&mut line));
                    line_width = 0;
                }
                append_cut!(group);
                continue;
            }
            let next_word = match iter.peek() {
                Some((false, word)) => Some(token_width(word)),
                _ => None,
            };
            match next_word {
                // Trailing spaces are part of the value: keep them,
                // wrapping the run itself when it does not fit.
                None => append_cut!(group),
                Some(word_width)
                    if line_width == 0 || line_width + width + word_width <= budget =>
                {
                    append_cut!(group);
                }
                Some(_) => {
                    // Break at this run: one space is consumed by
                    // the wrap, the rest (and any ANSI riding on
                    // the consumed space) start the next line.
                    lines.push(std::mem::take(&mut line));
                    line_width = 0;
                    let mut rest = group.into_iter();
                    if let Some((text, _, _)) = rest.next() {
                        let ansi: String = text.chars().take_while(|&c| c != ' ').collect();
                        line.push_str(&ansi);
                    }
                    append_cut!(rest.collect::<Vec<_>>());
                }
            }
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        lines
    }

    /// One frame row: left edge, one space, the content, padding
    /// to `max_width`, right edge. `overhead` is the cells the
    /// frame itself takes around the content: 4 normally (both
    /// edges and a space inside each), 2 on a terminal under five
    /// cells wide (edges only), and 0 under three cells, where no
    /// frame plus content fits and the wrapped rows stand alone.
    /// A style left open by the content (a background colour in
    /// the value, say) is reset before the padding, so it cannot
    /// paint the frame edge; the border colour alone only sets
    /// the foreground.
    fn border_line(
        &self,
        out: &mut String,
        border_color: &str,
        reset: &str,
        max_width: usize,
        overhead: usize,
        content_width: usize,
        fill: impl FnOnce(&mut String),
    ) {
        if overhead > 0 {
            out.push_str(border_color);
            out.push('│');
            out.push_str(reset);
        }
        if overhead > 2 {
            out.push(' ');
        }
        let content_start = out.len();
        fill(out);
        if out[content_start..].contains('\x1b') {
            out.push_str("\x1b[0m");
        }
        if overhead > 2 {
            out.push(' ');
        }
        push_spaces(out, max_width.saturating_sub(content_width));
        if overhead > 0 {
            out.push_str(border_color);
            out.push('│');
            out.push_str(reset);
        }
        out.push('\n');
    }

    fn write_border(&self, out: &mut String, items: &[ModuleOutput], key_style: &str, reset: &str) {
        // Row widths on the stack (recomputed per row only past 96 rows);
        // the frame needs the max before the first row can be written.
        let mut widths = [0usize; 96];
        let cached = items.len() <= widths.len();
        let mut max_width = 0usize;
        for (i, item) in items.iter().enumerate() {
            let width = self.row_width(item);
            if cached {
                widths[i] = width;
            }
            max_width = max_width.max(width);
        }
        // The frame never stretches past the terminal, and past
        // 120 cells in a pipe or export: a long row (the
        // Unavailable list under --all) wraps inside the frame
        // instead of dragging every edge out with it. There is no
        // minimum frame width: on a terminal narrower than the
        // usual 16-cell frame the content budget shrinks with it,
        // the title is clipped to fit, and under five cells the
        // frame drops its inner spaces, then its edges, rather
        // than exceed the terminal.
        let overhead = match self.terminal_width {
            Some(width) if width < 3 => 0,
            Some(width) if width < 5 => 2,
            _ => 4,
        };
        let cap = match self.terminal_width {
            Some(width) => width - overhead,
            None => 116,
        };
        let max_width = if items.is_empty() { 40 } else { max_width }
            .max(30)
            .min(cap);

        let border_color = if self.no_color {
            ""
        } else if let Some(th) = self.theme {
            th.border_color
        } else {
            "\x1b[38;2;147;153;178m"
        };

        if overhead > 0 {
            // The title field is `max_width` cells wide; on a
            // narrow terminal the title itself is clipped to it
            // instead of holding the frame at 16 cells.
            let title_text = " omni-fetch ";
            let title_text = &title_text[..title_text.len().min(max_width)];
            let pad_total = max_width - title_text.len();
            let (left_pad, right_pad) = match self.border_title_align {
                "center" => (pad_total / 2, pad_total - pad_total / 2),
                "right" => (pad_total, 0),
                _ => (0, pad_total),
            };

            out.push_str(border_color);
            out.push('╭');
            if overhead > 2 {
                out.push('─');
            }
            push_dashes(out, left_pad);
            out.push_str(title_text);
            push_dashes(out, right_pad);
            if overhead > 2 {
                out.push('─');
            }
            out.push('╮');
            out.push_str(reset);
            out.push('\n');
        }

        for (i, item) in items.iter().enumerate() {
            let width = if cached {
                widths[i]
            } else {
                self.row_width(item)
            };
            if width <= max_width {
                self.border_line(
                    out,
                    border_color,
                    reset,
                    max_width,
                    overhead,
                    width,
                    |out| {
                        self.append_row(out, item, key_style, reset);
                    },
                );
                continue;
            }
            // Wrapped row: the first line carries the key, the
            // rest align under the value. When the key area alone
            // leaves no usable budget (a long custom key, a wide
            // configured key column, a narrow terminal), the key
            // gets its own lines, wrapped itself if it is wider
            // than the frame, and the value follows at full width.
            // No line may pass the right edge.
            let key_area = width - string_cell_width(&item.value);
            if key_area + 8 <= max_width {
                let budget = max_width - key_area;
                for (line_idx, chunk) in Self::wrap_value(&item.value, budget)
                    .into_iter()
                    .enumerate()
                {
                    let chunk_width = string_cell_width(&chunk);
                    self.border_line(
                        out,
                        border_color,
                        reset,
                        max_width,
                        overhead,
                        key_area + chunk_width,
                        |out| {
                            if line_idx == 0 {
                                let first = ModuleOutput {
                                    id: item.id,
                                    key: item.key.clone(),
                                    value: chunk,
                                    raw_data: Default::default(),
                                };
                                self.append_row(out, &first, key_style, reset);
                            } else {
                                push_spaces(out, key_area);
                                out.push_str(&chunk);
                            }
                        },
                    );
                }
                continue;
            }
            if key_area <= max_width {
                self.border_line(
                    out,
                    border_color,
                    reset,
                    max_width,
                    overhead,
                    key_area,
                    |out| {
                        let key_only = ModuleOutput {
                            id: item.id,
                            key: item.key.clone(),
                            value: String::new(),
                            raw_data: Default::default(),
                        };
                        self.append_row(out, &key_only, key_style, reset);
                    },
                );
            } else {
                let key_chunks = Self::wrap_value(&item.key, max_width);
                let last = key_chunks.len() - 1;
                for (line_idx, chunk) in key_chunks.into_iter().enumerate() {
                    let chunk_width = string_cell_width(&chunk);
                    let separator = if line_idx == last && !self.nerd_only {
                        self.separator
                    } else {
                        ""
                    };
                    let separator_width = string_cell_width(separator);
                    let separator = if chunk_width + separator_width <= max_width {
                        separator
                    } else {
                        ""
                    };
                    let content_width = chunk_width + string_cell_width(separator);
                    self.border_line(
                        out,
                        border_color,
                        reset,
                        max_width,
                        overhead,
                        content_width,
                        |out| {
                            out.push_str(key_style);
                            out.push_str(&chunk);
                            out.push_str(reset);
                            if !separator.is_empty() {
                                if self.separator_style.is_empty() {
                                    out.push_str(separator);
                                } else {
                                    out.push_str(&self.separator_style);
                                    out.push_str(separator);
                                    out.push_str(reset);
                                }
                            }
                        },
                    );
                }
            }
            for chunk in Self::wrap_value(&item.value, max_width) {
                let chunk_width = string_cell_width(&chunk);
                self.border_line(
                    out,
                    border_color,
                    reset,
                    max_width,
                    overhead,
                    chunk_width,
                    |out| {
                        out.push_str(&chunk);
                    },
                );
            }
        }

        if overhead > 0 {
            out.push_str(border_color);
            out.push('╰');
            push_dashes(out, max_width + overhead - 2);
            out.push('╯');
            out.push_str(reset);
            out.push('\n');
        }
    }

    fn key_style(&self) -> (&str, &str) {
        if self.no_color {
            ("", "")
        } else {
            (&self.key_style, "\x1b[0m")
        }
    }

    fn append_row(&self, buf: &mut String, item: &ModuleOutput, key_style: &str, reset: &str) {
        if !Self::key_hidden(item) {
            push_spaces(buf, self.key_padding_left);
            if self.nerd_only {
                buf.push_str(&item.key);
                buf.push(' ');
            } else {
                buf.push_str(key_style);
                buf.push_str(&item.key);
                buf.push_str(reset);
                if self.key_width > 0 {
                    let width = string_cell_width(&item.key);
                    if width < self.key_width {
                        push_spaces(buf, self.key_width - width);
                    }
                }
                if self.separator_style.is_empty() {
                    buf.push_str(self.separator);
                } else {
                    buf.push_str(&self.separator_style);
                    buf.push_str(self.separator);
                    buf.push_str(reset);
                }
            }
        }
        if item.id == "title"
            && self.title_part_styles.iter().any(Option::is_some)
            && item.value.contains('@')
        {
            // Colour user / @ / host separately. The value itself
            // stays plain (JSON/export never see these escapes);
            // splitting at the first `@` keeps working whatever
            // produced the title text. A title without `@` (custom
            // template) falls through to the single-style path.
            let (user, rest) = item.value.split_once('@').unwrap();
            let parts = [user, "@", rest];
            for (part, style) in parts.iter().zip(&self.title_part_styles) {
                let style = style.as_deref().unwrap_or(&self.title_style);
                if style.is_empty() {
                    buf.push_str(part);
                } else {
                    buf.push_str(style);
                    buf.push_str(part);
                    buf.push_str(reset);
                }
            }
        } else if item.id == "title" && !self.title_style.is_empty() {
            buf.push_str(&self.title_style);
            buf.push_str(&item.value);
            buf.push_str(reset);
        } else {
            buf.push_str(&item.value);
        }
    }

    // A failed or stalled write must also stop any remaining table segments.
    fn write_stdout(raw: &[u8]) -> bool {
        #[cfg(unix)]
        {
            let mut written = 0;
            while written < raw.len() {
                let n = unsafe {
                    crate::utils::raw_sys::sys_write(
                        1,
                        raw.as_ptr().add(written),
                        raw.len() - written,
                    )
                };
                if n < 0 {
                    if n == -(libc::EINTR as isize) {
                        continue;
                    }
                    return false;
                }
                if n == 0 {
                    return false;
                }
                written += n as usize;
            }
        }
        #[cfg(windows)]
        {
            use std::io::Write;
            let _ = std::io::stdout().lock().write_all(raw);
        }
        true
    }

    pub fn print_table(&self, distro_id: &str, items: &[ModuleOutput]) {
        self.print_table_to(distro_id, items, Self::write_stdout);
    }

    fn print_table_to(
        &self,
        distro_id: &str,
        items: &[ModuleOutput],
        mut write: impl FnMut(&[u8]) -> bool,
    ) {
        let mut buf = String::with_capacity(items.len() * 96 + 2048);
        if let Some(image) = self.image.as_ref().filter(|_| cfg!(target_os = "linux")) {
            let mut split = None;
            self.render_table(&mut buf, distro_id, items, ImageEscape::Split(&mut split));
            if let Some(offset) = split {
                let (prefix, suffix) = buf.as_bytes().split_at(offset);
                if write(prefix) && write(image.escape.as_bytes()) {
                    write(suffix);
                }
                return;
            }
        } else {
            self.write_table(&mut buf, distro_id, items);
        }
        write(buf.as_bytes());
    }

    pub fn print_json(&self, items: &[ModuleOutput]) {
        let mut buf = String::with_capacity(items.len() * 96 + 4);
        self.write_json(&mut buf, items);
        Self::write_stdout(buf.as_bytes());
    }

    /// JSON keeps its own structure (`name`/`data`): `[style]`
    /// separator/width/padding do not apply, and a hidden key stays
    /// as written (`""` / `" "`) in `name`.
    pub fn write_json(&self, buf: &mut String, items: &[ModuleOutput]) {
        fn quoted(buf: &mut String, text: &str) {
            // Byte scan with segment copies: only ASCII bytes can need
            // escaping, and they are always char boundaries.
            const HEX: &[u8; 16] = b"0123456789abcdef";
            buf.push('"');
            // Fast path: nothing to escape (the common case) copies
            // in one go; the compiler vectorizes this prescan.
            if text.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') {
                buf.push_str(text);
                buf.push('"');
                return;
            }
            let bytes = text.as_bytes();
            let mut start = 0usize;
            for (i, &b) in bytes.iter().enumerate() {
                let esc: &str = match b {
                    b'"' => "\\\"",
                    b'\\' => "\\\\",
                    b'\n' => "\\n",
                    b'\r' => "\\r",
                    b'\t' => "\\t",
                    0x00..=0x1F => {
                        buf.push_str(&text[start..i]);
                        buf.push_str("\\u00");
                        buf.push(HEX[(b >> 4) as usize] as char);
                        buf.push(HEX[(b & 0xF) as usize] as char);
                        start = i + 1;
                        continue;
                    }
                    _ => continue,
                };
                buf.push_str(&text[start..i]);
                buf.push_str(esc);
                start = i + 1;
            }
            buf.push_str(&text[start..]);
            buf.push('"');
        }

        buf.push_str("[\n");
        for (i, item) in items.iter().enumerate() {
            if i != 0 {
                buf.push_str(",\n");
            }
            buf.push_str("  {\"name\": ");
            quoted(buf, &item.key);
            buf.push_str(", \"data\": ");
            quoted(buf, &item.value);
            buf.push('}');
        }
        buf.push_str("\n]\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::{FastMap, FastMapExt as _};

    fn render(config: &str) -> String {
        let cfg = Config::parse(config);
        let renderer = Renderer::new(&cfg, None, None);
        let items = vec![
            ModuleOutput {
                id: "title",
                key: String::new(),
                value: "user@host".into(),
                raw_data: FastMap::new(),
            },
            ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: "TestOS".into(),
                raw_data: FastMap::new(),
            },
        ];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        out
    }

    #[test]
    fn style_colors_and_bold_key_apply() {
        let out = render(
            "logo = none\n[style]\ntheme = dracula\nkey_color = \"#89b4fa\"\ntitle_color = \"#ff0000\"\nbold_key = false\n",
        );
        assert!(
            out.contains("\x1b[38;2;255;0;0muser@host\x1b[0m"),
            "{out:?}"
        );
        assert!(out.contains("\x1b[38;2;137;180;250mOS\x1b[0m"), "{out:?}");
        assert!(
            !out.contains("\x1b[1m"),
            "bold_key=false must not emit bold: {out:?}"
        );
    }

    #[test]
    fn theme_colors_apply_and_bold_key_defaults_on() {
        let out = render("logo = none\n[style]\ntheme = dracula\n");
        // dracula title_color / key_color, bold because bold_key defaults true.
        assert!(
            out.contains("\x1b[38;2;255;121;198muser@host\x1b[0m"),
            "{out:?}"
        );
        assert!(
            out.contains("\x1b[1m\x1b[38;2;189;147;249mOS\x1b[0m"),
            "{out:?}"
        );
    }

    #[test]
    fn no_color_disables_style() {
        let out = render(
            "logo = none\ncolor = false\n[style]\nkey_color = \"#89b4fa\"\ntitle_color = red\n",
        );
        assert!(!out.contains('\x1b'), "{out:?}");
        assert!(out.contains("user@host\nOS: TestOS"), "{out:?}");
    }

    #[test]
    fn named_colors_and_default_key_style() {
        let out = render("logo = none\n[style]\nkey_color = bright_cyan\nbold_key = false\n");
        assert!(out.contains("\x1b[96mOS\x1b[0m"), "{out:?}");
        let default = render("logo = none\n");
        assert!(default.contains("\x1b[1;36mOS\x1b[0m"), "{default:?}");
        assert!(default.contains("user@host\n"), "{default:?}");
    }

    #[test]
    fn top_logo_renders_above_border() {
        let out = render("logo = top\nborder = true\ncolor = false\n");
        let border_at = out.find('╭').expect("border present");
        assert!(border_at > 0, "logo lines must precede the frame: {out:?}");
        assert!(out[..border_at].contains('\n'), "{out:?}");
        let side = render("logo = auto\nborder = true\ncolor = false\n");
        assert!(
            side.starts_with('╭'),
            "side logo stays suppressed: {side:?}"
        );
    }

    #[test]
    fn custom_logo_line_ends_with_one_reset() {
        // $0 in the art, the colouriser's trailing reset and the
        // renderer's own reset must collapse to a single reset,
        // with and without an explicit $0.
        let cfg = Config::parse("");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.custom_logo = Some(Logo::from_static_text("$1abc$0\n$2def"));
        let items = vec![ModuleOutput {
            id: "os",
            key: "OS".into(),
            value: "TestOS".into(),
            raw_data: FastMap::new(),
        }];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        assert!(out.contains("\x1b[31mabc\x1b[0m"), "{out:?}");
        assert!(out.contains("\x1b[32mdef\x1b[0m"), "{out:?}");
        assert!(!out.contains("\x1b[0m\x1b[0m"), "{out:?}");
        // Plain art with only literal $ signs emits no colour, so
        // no reset tail either.
        renderer.custom_logo = Some(Logo::from_static_text("$99 lone $ $$ INJ"));
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        assert!(out.contains("$99 lone $ $$ INJ"), "{out:?}");
        assert!(!out.contains("INJ\x1b[0m"), "{out:?}");
    }

    #[test]
    fn dollar_logo_alignment_uses_visible_width() {
        // alt_atomic art is full of $N placeholders: the info column must
        // start after the *visible* logo width, not the raw char count.
        let out = render("logo = alt_atomic\ncolor = false\n");
        let logo = crate::ui::logos::load_logo("alt_atomic", false).expect("logo");
        let line = out
            .lines()
            .find(|l| l.contains("OS: TestOS"))
            .expect("os row");
        let prefix = &line[..line.find("OS:").unwrap()];
        assert_eq!(prefix.chars().count(), logo.max_width + 3, "{line:?}");
        assert!(
            logo.max_width < 60,
            "placeholder-inflated width would be ~78"
        );
    }

    #[test]
    fn border_width_ignores_ansi_in_values() {
        let cfg = Config::parse("logo = none\nborder = true\ncolor = false\n");
        let renderer = Renderer::new(&cfg, None, None);
        let items = vec![
            ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: "TestOS".into(),
                raw_data: FastMap::new(),
            },
            ModuleOutput {
                id: "colors",
                key: "Colors".into(),
                value: "\x1b[30m██\x1b[31m██\x1b[0m".into(),
                raw_data: FastMap::new(),
            },
        ];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        let widths: Vec<usize> = out.lines().map(string_cell_width).collect();
        // Every edge and row of the frame has the same width.
        assert!(widths.iter().all(|&w| w == widths[0]), "{out:?} {widths:?}");
    }

    #[test]
    fn border_wraps_long_rows_instead_of_stretching() {
        // The Unavailable list under --all is one long row; the
        // frame caps at 120 cells in a pipe and wraps the value.
        let cfg = Config::parse("logo = none\nborder = true\ncolor = false\n");
        let renderer = Renderer::new(&cfg, None, None);
        let ids: Vec<String> = (0..60).map(|i| format!("module{i}")).collect();
        let items = vec![
            ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: "TestOS".into(),
                raw_data: FastMap::new(),
            },
            ModuleOutput {
                id: "unavailable",
                key: "Недоступно".into(),
                value: ids.join(", "),
                raw_data: FastMap::new(),
            },
        ];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        let widths: Vec<usize> = out.lines().map(string_cell_width).collect();
        assert!(widths.iter().all(|&w| w == 120), "{out:?} {widths:?}");
        assert!(out.lines().count() > 5, "{out:?}");
        for id in &ids {
            assert!(out.contains(id.as_str()), "{id} lost in {out:?}");
        }
        // Continuation lines align under the value.
        let cont = out
            .lines()
            .find(|l| l.contains("module30"))
            .expect("continuation line");
        assert!(cont.starts_with("│             module"), "{cont:?}");
    }

    #[test]
    fn wrap_value_keeps_ansi_spaces_and_space_runs() {
        // A space right after an ANSI sequence is still a break
        // opportunity, not part of the following word.
        assert_eq!(
            Renderer::wrap_value("\x1b[41m aaaa bbbb", 5),
            ["\x1b[41m aaaa", "bbbb"]
        );
        // A run of spaces keeps its length inside a line.
        assert_eq!(Renderer::wrap_value("aa   bb cc", 8), ["aa   bb", "cc"]);
        // At a wrap one space is the break, the rest of the run
        // starts the next line instead of vanishing.
        assert_eq!(Renderer::wrap_value("aa   bb", 5), ["aa", "  bb"]);
        // Trailing spaces survive too.
        assert_eq!(Renderer::wrap_value("aa   ", 8), ["aa   "]);
    }

    #[test]
    fn border_long_key_wraps_inside_the_frame() {
        // A custom key wider than the frame used to push the
        // right edge out: the budget clamped to 1 and the key
        // itself never wrapped.
        let cfg = Config::parse("logo = none\nborder = true\ncolor = false\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = Some(40);
        let items = vec![ModuleOutput {
            id: "os",
            key: "verylongcustomkey".repeat(4),
            value: "some value that also wraps around".into(),
            raw_data: FastMap::new(),
        }];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        let widths: Vec<usize> = out.lines().map(string_cell_width).collect();
        assert!(widths.iter().all(|&w| w == widths[0]), "{out:?} {widths:?}");
        assert!(out.contains("verylongcustomkey"), "{out:?}");
        assert!(out.contains("wraps around"), "{out:?}");
    }

    #[test]
    fn border_fits_narrow_terminals() {
        // The frame used to hold a 16-cell minimum (12 content
        // cells plus edges and spaces, and the full title), so a
        // 12- or 15-column terminal got 16-cell lines. Every line
        // now stays inside the terminal at any width, the title
        // clips, and a long key still wraps inside the frame.
        let cfg = Config::parse("logo = none\nborder = true\ncolor = false\n");
        for terminal_width in [1, 2, 3, 4, 5, 12, 15, 16, 17, 20, 37, 60, 80, 120] {
            let mut renderer = Renderer::new(&cfg, None, None);
            renderer.terminal_width = Some(terminal_width);
            let items = vec![ModuleOutput {
                id: "custom",
                key: "Custom".into(),
                value: "SAFE".into(),
                raw_data: FastMap::new(),
            }];
            let mut out = String::new();
            renderer.write_table(&mut out, "ubuntu", &items);
            for line in out.lines() {
                assert!(
                    string_cell_width(line) <= terminal_width,
                    "width {terminal_width}: {line:?} in {out:?}"
                );
            }
            assert!(out.contains("SAFE") || terminal_width < 8, "{out:?}");
        }
        // Exact frames at the reported widths.
        for (terminal_width, top) in [(12, "╭─ omni-fe─╮"), (15, "╭─ omni-fetch─╮")]
        {
            let mut renderer = Renderer::new(&cfg, None, None);
            renderer.terminal_width = Some(terminal_width);
            let items = vec![ModuleOutput {
                id: "custom",
                key: "Custom".into(),
                value: "SAFE".into(),
                raw_data: FastMap::new(),
            }];
            let mut out = String::new();
            renderer.write_table(&mut out, "ubuntu", &items);
            assert_eq!(out.lines().next(), Some(top), "{out:?}");
            assert!(
                out.lines()
                    .all(|line| string_cell_width(line) == terminal_width),
                "{out:?}"
            );
        }
        // A 500-cell key at 12 columns wraps inside the frame and
        // loses nothing.
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = Some(12);
        let items = vec![ModuleOutput {
            id: "custom",
            key: "k".repeat(500),
            value: "SAFE".into(),
            raw_data: FastMap::new(),
        }];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        assert!(
            out.lines().all(|line| string_cell_width(line) == 12),
            "{out:?}"
        );
        assert_eq!(out.matches('k').count(), 500, "{out:?}");
        assert!(out.contains("SAFE"), "{out:?}");
    }

    #[test]
    fn border_resets_value_style_before_the_right_edge() {
        // A background colour left open by a wrapped value must
        // not paint the padding or the frame edge.
        let cfg = Config::parse("logo = none\nborder = true\ncolor = true\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = Some(40);
        let items = vec![ModuleOutput {
            id: "os",
            key: "OS".into(),
            value: format!("\x1b[41m{}", "word ".repeat(20)),
            raw_data: FastMap::new(),
        }];
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        for line in out.lines().filter(|l| l.contains("word")) {
            let edge_at = line.rfind('│').expect("right edge present");
            let reset_at = line[..edge_at].rfind("\x1b[0m").expect("reset present");
            assert!(reset_at < edge_at, "{line:?}");
            assert!(
                !line[reset_at..edge_at].contains("\x1b[41m"),
                "background reopened after reset: {line:?}"
            );
        }
    }

    fn render_with_image(config: &str, cols: usize, rows: usize, item_count: usize) -> String {
        let cfg = Config::parse(config);
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: "<IMG>".to_string(),
            cols,
            rows,
            text_lines: None,
        });
        let items: Vec<ModuleOutput> = (0..item_count)
            .map(|i| ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: format!("v{i}"),
                raw_data: FastMap::new(),
            })
            .collect();
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        out
    }

    #[test]
    fn image_side_layout_shorter_and_longer_than_rows() {
        // More rows than the image: every line keeps the image column.
        let out = render_with_image("color = false\n", 10, 2, 3);
        assert_eq!(
            out, "<IMG>             OS: v0\n             OS: v1\n             OS: v2\n",
            "{out:?}"
        );
        // Taller image than the table: trailing lines are bare
        // newlines advancing past the image, no trailing spaces.
        let out = render_with_image("color = false\n", 10, 4, 2);
        assert_eq!(
            out, "<IMG>             OS: v0\n             OS: v1\n\n\n",
            "{out:?}"
        );
        assert_eq!(out.matches('\n').count(), 4);
    }

    #[test]
    fn image_top_and_border_layout() {
        let out = render_with_image("logo = top\ncolor = false\n", 10, 3, 1);
        assert_eq!(out, "<IMG>\n\n\n\nOS: v0\n", "{out:?}");
        // Above the frame when top, suppressed beside the frame.
        let out = render_with_image("logo = top\nborder = true\ncolor = false\n", 10, 2, 1);
        assert!(out.starts_with("<IMG>\n\n\n╭"), "{out:?}");
        let out = render_with_image("border = true\ncolor = false\n", 10, 2, 1);
        assert!(!out.contains("<IMG>"), "{out:?}");
        assert!(out.starts_with('╭'), "{out:?}");
        // Export path: disable_color drops the image entirely.
        let cfg = Config::parse("color = false\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: "<IMG>".into(),
            cols: 10,
            rows: 2,
            text_lines: None,
        });
        renderer.disable_color();
        assert!(renderer.image.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn split_image_output_matches_buffer_with_and_without_clipping() {
        let cfg = Config::parse("color = false\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = Some(80);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: "\x1b_Gpayload\x1b\\".into(),
            cols: 10,
            rows: 2,
            text_lines: None,
        });
        let items = [ModuleOutput {
            id: "os",
            key: "OS".into(),
            value: "TestOS".into(),
            raw_data: FastMap::new(),
        }];
        for clip in [false, true] {
            renderer.disable_linewrap = clip;
            for (top, border) in [(false, false), (true, false), (true, true), (false, true)] {
                renderer.logo_top = top;
                renderer.border = border;
                let mut expected = String::new();
                renderer.write_table(&mut expected, "ubuntu", &items);
                let escape = renderer.image.as_ref().unwrap().escape.as_bytes();
                let mut actual = Vec::new();
                let mut borrowed = false;
                renderer.print_table_to("ubuntu", &items, |bytes| {
                    borrowed |= bytes.as_ptr() == escape.as_ptr();
                    actual.extend_from_slice(bytes);
                    true
                });
                assert_eq!(borrowed, top || !border);
                assert_eq!(actual, expected.as_bytes());
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn split_image_stops_after_failed_write() {
        let cfg = Config::parse("logo = top\n[style]\ndisable_linewrap = true\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = Some(80);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: "<IMG>".into(),
            cols: 10,
            rows: 2,
            text_lines: None,
        });
        for fail_at in ["\x1b[?7l", "<IMG>"] {
            let mut failed = false;
            renderer.print_table_to("ubuntu", &[], |bytes| {
                assert!(!failed, "wrote more bytes after failing at {fail_at:?}");
                failed = bytes == fail_at.as_bytes();
                !failed
            });
            assert!(failed);
        }
    }

    #[test]
    fn chafa_text_lines_interleave_with_rows() {
        let cfg = Config::parse("color = false\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: String::new(),
            cols: 2,
            rows: 2,
            text_lines: Some(vec!["AB".to_string(), "CD".to_string()]),
        });
        let items: Vec<ModuleOutput> = (0..3)
            .map(|i| ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: format!("v{i}"),
                raw_data: FastMap::new(),
            })
            .collect();
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items);
        assert_eq!(out, "AB   OS: v0\nCD   OS: v1\n     OS: v2\n", "{out:?}");
        // Top layout prints the lines, then a blank separator.
        let cfg = Config::parse("logo = top\ncolor = false\n");
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.image = Some(crate::ui::image::ImageLogo {
            escape: String::new(),
            cols: 2,
            rows: 2,
            text_lines: Some(vec!["AB".to_string(), "CD".to_string()]),
        });
        let mut out = String::new();
        renderer.write_table(&mut out, "ubuntu", &items[..1]);
        assert_eq!(out, "AB\nCD\n\nOS: v0\n", "{out:?}");
    }

    fn render_cfg(config: &str, terminal_width: Option<usize>) -> String {
        render_cfg_distro(config, terminal_width, "ubuntu")
    }

    fn render_cfg_distro(config: &str, terminal_width: Option<usize>, distro: &str) -> String {
        let cfg = Config::parse(config);
        let mut renderer = Renderer::new(&cfg, None, None);
        renderer.terminal_width = terminal_width;
        let items = vec![
            ModuleOutput {
                id: "title",
                key: String::new(),
                value: "user@host".into(),
                raw_data: FastMap::new(),
            },
            ModuleOutput {
                id: "os",
                key: "OS".into(),
                value: "TestOS".into(),
                raw_data: FastMap::new(),
            },
        ];
        let mut out = String::new();
        renderer.write_table(&mut out, distro, &items);
        out
    }

    #[test]
    fn logo_padding_defaults_match_historical_layout() {
        // Explicit historical values render identically to no config.
        let plain = render_cfg("color = false\n", None);
        let explicit = render_cfg(
            "color = false\nlogo_padding_left = 0\nlogo_padding_right = 3\nlogo_padding_top = 0\n",
            None,
        );
        assert_eq!(plain, explicit);
        let top_plain = render_cfg("logo = top\ncolor = false\n", None);
        let top_explicit = render_cfg(
            "logo = top\ncolor = false\nlogo_padding_left = 0\nlogo_padding_top = 0\n",
            None,
        );
        assert_eq!(top_plain, top_explicit);
    }

    #[test]
    fn logo_padding_side_layout() {
        let logo = crate::ui::logos::load_logo("ubuntu", false).expect("logo");
        // Left shifts art and text column; right widens the gap.
        let out = render_cfg(
            "color = false\nlogo_padding_left = 2\nlogo_padding_right = 5\n",
            None,
        );
        let line = out
            .lines()
            .find(|l| l.contains("OS: TestOS"))
            .expect("os row");
        assert_eq!(
            line.find("OS:").unwrap(),
            2 + logo.max_width + 5,
            "{line:?}"
        );
        assert!(out.lines().all(|l| l.starts_with("  ")), "{out:?}");
        // Right = 0 puts the text right after the logo column.
        let out = render_cfg("color = false\nlogo_padding_right = 0\n", None);
        let line = out
            .lines()
            .find(|l| l.contains("OS: TestOS"))
            .expect("os row");
        assert_eq!(line.find("OS:").unwrap(), logo.max_width, "{line:?}");
        // Top padding shifts the art down against the rows: the first
        // row faces a blank logo column.
        let out = render_cfg("color = false\nlogo_padding_top = 1\n", None);
        let first = out.lines().next().expect("first line");
        assert_eq!(
            first.find("user@host").unwrap(),
            logo.max_width + 3,
            "{first:?}"
        );
        assert!(first[..logo.max_width].trim().is_empty(), "{first:?}");
        // Bottom padding extends the column past the art and the rows.
        let out = render_cfg("color = false\nlogo_padding_bottom = 2\n", None);
        assert_eq!(out.lines().count(), logo.line_count + 2, "{out:?}");
    }

    #[test]
    fn logo_padding_top_layout() {
        let out = render_cfg(
            "logo = top\ncolor = false\nlogo_padding_left = 3\nlogo_padding_top = 2\nlogo_padding_bottom = 0\n",
            None,
        );
        assert!(out.starts_with("\n\n   "), "{out:?}");
        // Bottom = 0 removes the historical blank separator.
        assert!(out.contains("\nuser@host\n"), "{out:?}");
        assert!(!out.contains("\n\nuser@host"), "{out:?}");
        // Bottom = 3 is exact; rows themselves are not indented.
        let out = render_cfg("logo = top\ncolor = false\nlogo_padding_bottom = 3\n", None);
        assert!(out.contains("\n\n\n\nuser@host\nOS: TestOS\n"), "{out:?}");
        // Default top layout keeps exactly one blank separator and
        // shows the distro logo (not a logo literally named "top").
        let out = render_cfg("logo = top\ncolor = false\n", None);
        assert!(out.contains("\n\nuser@host\n"), "{out:?}");
        assert!(!out.contains("\n\n\nuser@host"), "{out:?}");
    }

    #[test]
    fn narrow_terminal_choice_thresholds() {
        // Side: left 0 + logo 38 + right 3 + text 40 = 81.
        assert_eq!(logo_needed_width(0, 38, 3, false), 81);
        // Top: only the art must fit.
        assert_eq!(logo_needed_width(2, 38, 3, true), 40);
        assert_eq!(narrow_logo_choice(81, 81, Some(60)), NarrowLogo::Requested);
        assert_eq!(narrow_logo_choice(80, 81, Some(60)), NarrowLogo::Mini);
        assert_eq!(narrow_logo_choice(60, 81, Some(60)), NarrowLogo::Mini);
        assert_eq!(narrow_logo_choice(59, 81, Some(60)), NarrowLogo::None);
        assert_eq!(narrow_logo_choice(59, 81, None), NarrowLogo::None);
    }

    #[test]
    fn narrow_terminal_downgrades_then_drops_logo() {
        let full = crate::ui::logos::load_logo("ubuntu", false).expect("full logo");
        let mini = crate::ui::logos::load_logo("ubuntu", true).expect("mini logo");
        let needed_full = logo_needed_width(0, full.max_width, 3, false);
        let needed_mini = logo_needed_width(0, mini.max_width, 3, false);
        assert!(needed_mini < needed_full, "mini must be narrower");
        // Wide enough and unknown width (pipe): requested logo.
        let wide = render_cfg("color = false\n", Some(needed_full));
        assert_eq!(wide, render_cfg("color = false\n", None));
        // Between thresholds: mini art, text column after mini width.
        let mid = render_cfg("color = false\n", Some(needed_mini));
        let line = mid
            .lines()
            .find(|l| l.contains("OS: TestOS"))
            .expect("os row");
        assert_eq!(line.find("OS:").unwrap(), mini.max_width + 3, "{line:?}");
        // Below the mini threshold: table alone, no padding column.
        let narrow = render_cfg("color = false\n", Some(needed_mini - 1));
        assert_eq!(narrow, "user@host\nOS: TestOS\n");
        // Explicit mini drops instead of upgrading; top logo drops too.
        let narrow_mini = render_cfg("logo = mini\ncolor = false\n", Some(needed_mini - 1));
        assert_eq!(narrow_mini, "user@host\nOS: TestOS\n");
        // Top layout downgrades to the mini art, then drops it.
        let mid_top = render_cfg("logo = top\ncolor = false\n", Some(full.max_width - 1));
        assert!(mid_top.contains("user@host\nOS: TestOS\n"), "{mid_top:?}");
        assert_ne!(mid_top, render_cfg("logo = top\ncolor = false\n", None));
        let narrow_top = render_cfg("logo = top\ncolor = false\n", Some(mini.max_width - 1));
        assert_eq!(narrow_top, "user@host\nOS: TestOS\n");
    }

    #[test]
    fn oversized_logo_downgrades_to_mini_even_when_wide() {
        // Thresholds are inclusive: at the cap is fine, past it is not.
        assert!(!logo_oversized(MAX_LOGO_LINES, MAX_LOGO_WIDTH));
        assert!(logo_oversized(MAX_LOGO_LINES + 1, 10));
        assert!(logo_oversized(10, MAX_LOGO_WIDTH + 1));

        // Void normal is 36 lines x 82 cells; its mini is 13 x 25.
        let full = crate::ui::logos::load_logo("void", false).expect("void logo");
        let mini = crate::ui::logos::load_logo("void", true).expect("void mini");
        assert!(logo_oversized(full.line_count, full.max_width));
        assert!(!logo_oversized(mini.line_count, mini.max_width));

        // Pipe (no terminal width) and a wide terminal alike render
        // the mini art: text column after the mini width, output as
        // tall as the mini logo instead of the full one.
        for term in [None, Some(200)] {
            let out = render_cfg("logo = void\ncolor = false\n", term);
            assert_eq!(out.lines().count(), mini.line_count, "{out:?}");
            let line = out
                .lines()
                .find(|l| l.contains("OS: TestOS"))
                .expect("os row");
            assert_eq!(line.find("OS:").unwrap(), mini.max_width + 3, "{line:?}");
        }
        // Top layout downgrades too.
        let top = render_cfg_distro("logo = top\ncolor = false\n", None, "void");
        assert_eq!(top.lines().count(), mini.line_count + 1 + 2, "{top:?}");

        // Below the mini threshold the downgraded logo drops entirely
        // instead of falling back to the full art.
        let needed_mini = logo_needed_width(0, mini.max_width, 3, false);
        let narrow = render_cfg("logo = void\ncolor = false\n", Some(needed_mini - 1));
        assert_eq!(narrow, "user@host\nOS: TestOS\n");

        // A merely tall logo under the caps stays full-size (Ubuntu
        // 30 x 55), and an oversized logo without a mini variant
        // keeps its own art (wii_linux 16 x 67, no mini embedded).
        let ubuntu = crate::ui::logos::load_logo("ubuntu", false).expect("ubuntu logo");
        assert!(!logo_oversized(ubuntu.line_count, ubuntu.max_width));
        let out = render_cfg("color = false\n", None);
        assert_eq!(out.lines().count(), ubuntu.line_count, "{out:?}");
        // Fuzzy mini lookup would find `linux`; exact must not.
        assert!(crate::ui::logos::load_logo("wii_linux", true).is_some());
        assert!(crate::ui::logos::load_logo_exact("wii_linux", true).is_none());
        let wii = crate::ui::logos::load_logo("wii_linux", false).expect("wii logo");
        assert!(logo_oversized(wii.line_count, wii.max_width));
        let out = render_cfg("logo = wii_linux\ncolor = false\n", None);
        assert_eq!(out.lines().count(), wii.line_count, "{out:?}");
    }

    #[test]
    fn disable_linewrap_only_on_terminal() {
        let cfg = "logo = none\ncolor = false\n[style]\ndisable_linewrap = true\n";
        let tty = render_cfg(cfg, Some(80));
        assert_eq!(tty, "\x1b[?7luser@host\nOS: TestOS\n\x1b[?7h");
        // Pipe/export (no terminal width): no escapes, historical bytes.
        let pipe = render_cfg(cfg, None);
        assert_eq!(pipe, "user@host\nOS: TestOS\n");
        // Off by default even on a terminal.
        let plain = render_cfg("logo = none\ncolor = false\n", Some(80));
        assert_eq!(plain, "user@host\nOS: TestOS\n");
    }

    #[test]
    fn separator_key_width_padding_and_hidden_key() {
        // Defaults are the historical bytes.
        assert_eq!(
            render("logo = none\ncolor = false\n"),
            "user@host\nOS: TestOS\n"
        );
        let out = render(
            "logo = none\ncolor = false\n[style]\nseparator = \" -> \"\nkey_width = 6\nkey_padding_left = 2\n",
        );
        assert_eq!(out, "user@host\n  OS     -> TestOS\n", "{out:?}");
        // key_width never truncates a longer key; empty separator works.
        let out = render("logo = none\ncolor = false\n[style]\nseparator = \"\"\nkey_width = 1\n");
        assert_eq!(out, "user@host\nOSTestOS\n", "{out:?}");
        // A key of "" or " " hides key, separator and padding.
        for hidden in ["", " "] {
            let cfg = Config::parse(
                "logo = none\ncolor = false\n[style]\nseparator = \" -> \"\nkey_padding_left = 3\n",
            );
            let renderer = Renderer::new(&cfg, None, None);
            let items = vec![ModuleOutput {
                id: "os",
                key: hidden.into(),
                value: "TestOS".into(),
                raw_data: FastMap::new(),
            }];
            let mut out = String::new();
            renderer.write_table(&mut out, "ubuntu", &items);
            assert_eq!(out, "TestOS\n", "hidden={hidden:?}");
            // JSON keeps its own structure: name as written, no separator.
            let mut json = String::new();
            renderer.write_json(&mut json, &items);
            assert!(json.contains(&format!("\"name\": \"{hidden}\"")), "{json}");
            assert!(!json.contains("->"), "{json}");
        }
        // separator_color colors only the separator; color=false
        // (and NO_COLOR, via the same no_color path) disables it.
        let out =
            render("logo = none\n[style]\nseparator = \" -> \"\nseparator_color = \"#ff0000\"\n");
        assert!(out.contains("\x1b[38;2;255;0;0m -> \x1b[0m"), "{out:?}");
        let out = render("logo = none\ncolor = false\n[style]\nseparator_color = red\n");
        assert!(!out.contains('\x1b'), "{out:?}");
        assert_eq!(out, "user@host\nOS: TestOS\n");
        // Border width accounts for separator/width/padding.
        let out = render(
            "logo = none\nborder = true\ncolor = false\n[style]\nseparator = \" -> \"\nkey_width = 6\nkey_padding_left = 2\n",
        );
        let widths: Vec<usize> = out.lines().map(string_cell_width).collect();
        assert!(
            widths[..3].iter().all(|&w| w == widths[0]),
            "{out:?} {widths:?}"
        );
    }

    #[test]
    fn cell_widths_and_osc_skip() {
        assert_eq!(char_cell_width('a'), 1);
        assert_eq!(char_cell_width('\u{301}'), 0);
        assert_eq!(char_cell_width('漢'), 2);
        assert_eq!(char_cell_width('█'), 1);
        assert_eq!(char_cell_width('\u{e000}'), 1);
        assert_eq!(char_cell_width('\u{1f600}'), 2);
        assert_eq!(char_cell_width('\u{fe0f}'), 0);
        assert_eq!(string_cell_width("\x1b]8;;http://x\x1b\\ab"), 2);
        assert_eq!(string_cell_width("\x1b[31mab\x1b[0m"), 2);
    }

    #[test]
    fn title_part_colors_beat_title_color_and_theme() {
        // user part explicit, @/host inherit title_color.
        let out = render(
            "logo = none\n[style]\ntheme = dracula\ntitle_color = \"#ff0000\"\ntitle_user_color = \"#00ff00\"\n",
        );
        assert!(
            out.contains("\x1b[38;2;0;255;0muser\x1b[0m\x1b[38;2;255;0;0m@\x1b[0m\x1b[38;2;255;0;0mhost\x1b[0m"),
            "{out:?}"
        );
        // No title_color: unset parts inherit the theme colour.
        let out = render("logo = none\n[style]\ntheme = dracula\ntitle_at_color = blue\n");
        assert!(out.contains("\x1b[38;2;255;121;198muser\x1b[0m"), "{out:?}");
        assert!(out.contains("\x1b[34m@\x1b[0m"), "{out:?}");
        // No part colours at all: historical single-style bytes.
        let out = render("logo = none\n[style]\ntitle_color = \"#ff0000\"\n");
        assert!(
            out.contains("\x1b[38;2;255;0;0muser@host\x1b[0m"),
            "{out:?}"
        );
        // Colour off: no escapes even with part colours set.
        let out = render(
            "logo = none\ncolor = false\n[style]\ntitle_user_color = red\ntitle_host_color = blue\n",
        );
        assert!(!out.contains('\x1b'), "{out:?}");
        assert!(out.contains("user@host\n"), "{out:?}");
    }
}
