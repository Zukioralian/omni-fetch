//! SVG and HTML export of omni-fetch terminal output.
//!
//! The renderer hands over one rendered buffer; export walks its lines as
//! `&str` slices and translates SGR sequences into `<span>` (HTML) or
//! `<tspan>` (SVG) styling, HTML-escaping text along the way. The style
//! state carries across lines (the renderer may not reset at end of line):
//! an open span/tspan is closed at each line end and reopened on the next
//! line if the style is still active. Non-SGR escapes (OSC hyperlinks,
//! other CSI) are skipped via `crate::utils::skip_ansi`.

pub mod raster;
pub use raster::{RasterFormat, export_raster, export_text};

/// Terminal cell width: 0 for combining/zero-width marks and control
/// characters, 2 for East Asian wide ranges, 1 for everything else.
/// A rough table is enough here; the alternative (a unicode-width
/// table) would dwarf the font. Shared by the SVG width calculation
/// and the raster cell parser so both agree on wide characters.
pub(crate) fn char_width(ch: char) -> usize {
    let cp = ch as u32;
    match cp {
        0x0000..=0x001F | 0x007F..=0x009F => 0,
        0x0300..=0x036F
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200B..=0x200F
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0xFEFF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Tabs need expansion; other controls and U+FFFE/U+FFFF are dropped.
fn needs_xml_filter(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{FFFE}' | '\u{FFFF}')
}

/// Visible cells from `start_col` and whether SVG needs per-character output.
fn svg_metrics(segment: &str, start_col: usize) -> (usize, bool) {
    // Linux uses the original str slice and folds the XML check into the
    // width scan. Keep the separate validation and scan on other targets.
    #[cfg(not(target_os = "linux"))]
    let segment = std::str::from_utf8(segment.as_bytes()).unwrap_or("");
    let mut filter = !cfg!(target_os = "linux") && segment.chars().any(needs_xml_filter);
    // Printable ASCII is one cell per byte and needs no filtering.
    if segment.bytes().all(|b| (0x20..0x7F).contains(&b)) {
        return (segment.len(), false);
    }
    let mut col = start_col;
    for ch in segment.chars() {
        if cfg!(target_os = "linux") {
            filter |= needs_xml_filter(ch);
        }
        if ch == '\t' {
            col += 8 - col % 8;
        } else {
            col += char_width(ch);
        }
    }
    (col - start_col, filter)
}

/// Appends `line` to `out` with ANSI escape sequences removed and
/// `&<>"` HTML-escaped, in one pass over the bytes.
///
/// Kept for its test; the exporters use the styled emitter below.
#[cfg(test)]
fn push_stripped_escaped(out: &mut String, line: &str) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut start = 0usize; // start of the pending verbatim segment

    while i < len {
        // Skip 16 bytes at a time while none of them needs handling.
        #[cfg(target_arch = "x86_64")]
        if i + 16 <= len {
            let mask = unsafe {
                use std::arch::x86_64::*;
                let chunk = _mm_loadu_si128(bytes.as_ptr().add(i) as *const __m128i);
                let mut hits = _mm_cmpeq_epi8(chunk, _mm_set1_epi8(0x1B));
                hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'&' as i8)));
                hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'<' as i8)));
                hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'>' as i8)));
                hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'"' as i8)));
                _mm_movemask_epi8(hits) as u32
            };
            if mask == 0 {
                i += 16;
                continue;
            }
            i += mask.trailing_zeros() as usize;
        }

        match bytes[i] {
            0x1B => {
                out.push_str(&line[start..i]);
                i = crate::utils::skip_ansi(bytes, i);
                start = i;
            }
            b'&' | b'<' | b'>' | b'"' => {
                out.push_str(&line[start..i]);
                out.push_str(match bytes[i] {
                    b'&' => "&amp;",
                    b'<' => "&lt;",
                    b'>' => "&gt;",
                    _ => "&quot;",
                });
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&line[start..]);
}

type Rgb = (u8, u8, u8);

/// 16-color palette for the dark export background (#1e1e2e / #181825):
/// muted normal colors, brighter variants for the bright set.
const PALETTE: [Rgb; 16] = [
    (0x45, 0x47, 0x5a), // black
    (0xe6, 0x45, 0x53), // red
    (0x8f, 0xc9, 0x7a), // green
    (0xe5, 0xc0, 0x7b), // yellow
    (0x61, 0xaf, 0xef), // blue
    (0xc6, 0x78, 0xdd), // magenta
    (0x56, 0xb6, 0xc2), // cyan
    (0xba, 0xc2, 0xde), // white
    (0x58, 0x5b, 0x70), // bright black
    (0xf3, 0x8b, 0xa8), // bright red
    (0xa6, 0xe3, 0xa1), // bright green
    (0xf9, 0xe2, 0xaf), // bright yellow
    (0x89, 0xb4, 0xfa), // bright blue
    (0xf5, 0xc2, 0xe7), // bright magenta
    (0x94, 0xe2, 0xd5), // bright cyan
    (0xcd, 0xd6, 0xf4), // bright white
];

/// xterm 256-color index to RGB: 0-15 palette, 16-231 6x6x6 cube,
/// 232-255 grayscale ramp.
fn color_256(n: u32) -> Rgb {
    match n {
        0..=15 => PALETTE[n as usize],
        16..=231 => {
            const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
            let n = n - 16;
            (
                LEVELS[(n / 36) as usize],
                LEVELS[((n / 6) % 6) as usize],
                LEVELS[(n % 6) as usize],
            )
        }
        _ => {
            let v = (8 + 10 * (n.min(255) - 232)) as u8;
            (v, v, v)
        }
    }
}

/// Current SGR style. `None` fg/bg means the export default
/// (#cdd6f4 on the dark background).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Option<Rgb>,
    bg: Option<Rgb>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
}

impl Style {
    fn is_default(&self) -> bool {
        *self == Style::default()
    }

    /// Applies one SGR parameter list (`ESC [ params m`, already split;
    /// empty parameters arrive as 0).
    fn apply_sgr(&mut self, params: &[u32]) {
        let mut i = 0;
        while i < params.len() {
            match params[i] {
                0 => *self = Style::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                22 => {
                    self.bold = false;
                    self.dim = false;
                }
                23 => self.italic = false,
                24 => self.underline = false,
                30..=37 => self.fg = Some(PALETTE[(params[i] - 30) as usize]),
                38 | 48 => {
                    let is_fg = params[i] == 38;
                    // 38;5;n / 48;5;n or 38;2;r;g;b / 48;2;r;g;b.
                    // Anything truncated or unknown stops the list rather
                    // than misreading the remaining numbers as codes.
                    let color = match params.get(i + 1) {
                        Some(5) => match params.get(i + 2) {
                            Some(&n) => {
                                i += 2;
                                Some(color_256(n))
                            }
                            None => break,
                        },
                        Some(2) => match params.get(i + 2..i + 5) {
                            Some(&[r, g, b]) => {
                                i += 4;
                                Some((r.min(255) as u8, g.min(255) as u8, b.min(255) as u8))
                            }
                            _ => break,
                        },
                        _ => break,
                    };
                    if is_fg {
                        self.fg = color;
                    } else {
                        self.bg = color;
                    }
                }
                39 => self.fg = None,
                40..=47 => self.bg = Some(PALETTE[(params[i] - 40) as usize]),
                49 => self.bg = None,
                90..=97 => self.fg = Some(PALETTE[(params[i] - 90 + 8) as usize]),
                100..=107 => self.bg = Some(PALETTE[(params[i] - 100 + 8) as usize]),
                _ => {} // blink, reverse, ...: not rendered
            }
            i += 1;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fmt {
    Html,
    Svg,
}

/// Stateful styled-line emitter shared by both exporters. Spans/tspans are
/// opened lazily at the first text under a style, so consecutive SGR
/// sequences and SGR at end of line produce no empty tags, and a style
/// left active at end of line reopens on the next line's first text.
struct Styler {
    fmt: Fmt,
    style: Style,
    /// Style of the currently open span/tspan, if any.
    open: Option<Style>,
    /// Visible column within the current line (for SVG background rects).
    col: usize,
    /// Widest line seen so far in visible chars (SVG width, tracked
    /// during the single render pass instead of a prescan).
    max_col: usize,
    /// SVG baseline y of the current line.
    y: usize,
    /// SVG background rects for the current line; they must be emitted
    /// before the line's `<text>` so the text draws on top.
    rects: String,
}

/// Append `#rrggbb` without fmt machinery or an allocation.
fn push_hex_color(out: &mut String, (r, g, b): Rgb) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('#');
    for v in [r, g, b] {
        out.push(HEX[(v >> 4) as usize] as char);
        out.push(HEX[(v & 0xF) as usize] as char);
    }
}

/// Append a decimal usize without fmt machinery.
fn push_usize(out: &mut String, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    // SAFETY-free: buf[i..] is ASCII digits.
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap_or("0"));
}

impl Styler {
    fn new(fmt: Fmt) -> Self {
        Styler {
            fmt,
            style: Style::default(),
            open: None,
            col: 0,
            max_col: 0,
            y: 0,
            rects: String::new(),
        }
    }

    /// Whether `style` needs an open tag in this format. In SVG a
    /// background alone needs no `<tspan>` (the rect carries it); in HTML
    /// the span carries the background too.
    fn needs_tag(&self, style: Style) -> bool {
        match self.fmt {
            Fmt::Html => !style.is_default(),
            Fmt::Svg => {
                style.fg.is_some() || style.bold || style.dim || style.italic || style.underline
            }
        }
    }

    fn close_tag(&mut self, out: &mut String) {
        if self.open.take().is_some() {
            out.push_str(match self.fmt {
                Fmt::Html => "</span>",
                Fmt::Svg => "</tspan>",
            });
        }
    }

    fn open_tag(&self, out: &mut String, style: Style) {
        match self.fmt {
            Fmt::Html => {
                out.push_str("<span style=\"");
                let mut sep = "";
                if let Some(rgb) = style.fg {
                    out.push_str(sep);
                    out.push_str("color:");
                    push_hex_color(out, rgb);
                    sep = ";";
                }
                if let Some(rgb) = style.bg {
                    out.push_str(sep);
                    out.push_str("background:");
                    push_hex_color(out, rgb);
                    sep = ";";
                }
                for (on, prop) in [
                    (style.bold, "font-weight:bold"),
                    (style.italic, "font-style:italic"),
                    (style.underline, "text-decoration:underline"),
                    (style.dim, "opacity:0.6"),
                ] {
                    if on {
                        out.push_str(sep);
                        out.push_str(prop);
                        sep = ";";
                    }
                }
                let _ = sep;
                out.push_str("\">");
            }
            Fmt::Svg => {
                out.push_str("<tspan");
                if let Some(rgb) = style.fg {
                    out.push_str(" fill=\"");
                    push_hex_color(out, rgb);
                    out.push('"');
                }
                if style.bold {
                    out.push_str(" font-weight=\"bold\"");
                }
                if style.italic {
                    out.push_str(" font-style=\"italic\"");
                }
                if style.underline {
                    out.push_str(" text-decoration=\"underline\"");
                }
                if style.dim {
                    out.push_str(" opacity=\"0.6\"");
                }
                out.push('>');
            }
        }
    }

    /// HTML does not use terminal columns or SVG's XML filtering.
    fn segment(&mut self, out: &mut String, piece: &str) {
        let (chars, filter) = match self.fmt {
            Fmt::Html => (0, false),
            Fmt::Svg => svg_metrics(piece, self.col),
        };
        self.text(out, piece, chars, filter);
    }

    /// Emits one already-escaped text piece of `chars` visible cells,
    /// opening/closing tags as the current style requires.
    fn text(&mut self, out: &mut String, piece: &str, chars: usize, filter: bool) {
        if piece.is_empty() {
            return;
        }
        let want = if self.needs_tag(self.style) {
            Some(self.style)
        } else {
            None
        };
        if self.open != want {
            self.close_tag(out);
            if let Some(style) = want {
                self.open_tag(out, style);
                self.open = Some(style);
            }
        }
        // SVG has no text background: draw a rect behind the run.
        // 14px monospace advance is 0.6em = 8.4px; text starts at x=20.
        if self.fmt == Fmt::Svg
            && let Some((r, g, b)) = self.style.bg
        {
            use std::fmt::Write;
            let _ = writeln!(
                self.rects,
                "<rect x=\"{:.1}\" y=\"{}\" width=\"{:.1}\" height=\"16\" fill=\"#{r:02x}{g:02x}{b:02x}\"/>",
                20.0 + self.col as f64 * 8.4,
                self.y.saturating_sub(12),
                chars as f64 * 8.4,
            );
        }
        if filter {
            // Drop XML-invalid control characters; expand tabs to
            // spaces so the rendered text matches the column math
            // (SVG text has no tab stops of its own here).
            let mut col = self.col;
            for ch in piece.chars() {
                if ch == '\t' {
                    let spaces = 8 - col % 8;
                    for _ in 0..spaces {
                        out.push(' ');
                    }
                    col += spaces;
                } else if !needs_xml_filter(ch) {
                    out.push(ch);
                    col += char_width(ch);
                }
            }
        } else {
            out.push_str(piece);
        }
        self.col += chars;
    }

    /// Closes any open tag at end of line; the style itself persists.
    fn end_line(&mut self, out: &mut String) {
        self.close_tag(out);
        self.max_col = self.max_col.max(self.col);
        self.col = 0;
    }

    /// Renders one line (without the newline) into `out`.
    fn line(&mut self, out: &mut String, line: &str) {
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;
        let mut start = 0usize; // start of the pending verbatim segment

        while i < len {
            // Skip 16 bytes at a time while none needs handling
            // (same scan as push_stripped_escaped).
            #[cfg(target_arch = "x86_64")]
            if i + 16 <= len {
                let mask = unsafe {
                    use std::arch::x86_64::*;
                    let chunk = _mm_loadu_si128(bytes.as_ptr().add(i) as *const __m128i);
                    let mut hits = _mm_cmpeq_epi8(chunk, _mm_set1_epi8(0x1B));
                    hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'&' as i8)));
                    hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'<' as i8)));
                    hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'>' as i8)));
                    hits = _mm_or_si128(hits, _mm_cmpeq_epi8(chunk, _mm_set1_epi8(b'"' as i8)));
                    _mm_movemask_epi8(hits) as u32
                };
                if mask == 0 {
                    i += 16;
                    continue;
                }
                i += mask.trailing_zeros() as usize;
            }
            match bytes[i] {
                0x1B => {
                    self.segment(out, &line[start..i]);
                    i = self.escape(bytes, i);
                    start = i;
                }
                b'&' | b'<' | b'>' | b'"' => {
                    self.segment(out, &line[start..i]);
                    let entity = match bytes[i] {
                        b'&' => "&amp;",
                        b'<' => "&lt;",
                        b'>' => "&gt;",
                        _ => "&quot;",
                    };
                    // An escaped entity still occupies just one SVG cell.
                    self.text(out, entity, usize::from(self.fmt == Fmt::Svg), false);
                    i += 1;
                    start = i;
                }
                _ => i += 1,
            }
        }
        self.segment(out, &line[start..]);
        self.end_line(out);
    }

    /// Handles the escape sequence at `bytes[i] == ESC`, applying it if it
    /// is SGR and skipping it otherwise. Returns the index just past it.
    fn escape(&mut self, bytes: &[u8], i: usize) -> usize {
        // CSI: ESC [ parameter bytes (0x30-0x3F) intermediate bytes
        // (0x20-0x2F) final byte (0x40-0x7E). SGR is final 'm' with only
        // digits and ';' as parameters; anything else (OSC, other CSI,
        // colon sub-parameters, private markers) goes through skip_ansi.
        if bytes.get(i + 1) == Some(&b'[') {
            let mut j = i + 2;
            while j < bytes.len() && (0x30..=0x3F).contains(&bytes[j]) {
                j += 1;
            }
            let params = &bytes[i + 2..j];
            if bytes.get(j) == Some(&b'm')
                && params.iter().all(|&b| b.is_ascii_digit() || b == b';')
            {
                // Split on ';'; empty parameter means 0 (so ESC[m resets).
                let mut list = [0u32; 32];
                let mut n = 0;
                let mut value: u32 = 0;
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
                self.style.apply_sgr(&list[..n]);
                return j + 1;
            }
        }
        crate::utils::skip_ansi(bytes, i)
    }
}

pub fn export_html(rendered: &str) -> String {
    let mut html = String::with_capacity(rendered.len() * 2 + 256);
    html.push_str("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<title>omni-fetch</title>\n");
    html.push_str("<style>\n");
    html.push_str(
        "body { background: #1e1e2e; color: #cdd6f4; font-family: monospace; padding: 2rem; }\n",
    );
    html.push_str("pre { line-height: 1.4; }\n");
    html.push_str("</style>\n</head>\n<body>\n<pre>\n");

    let mut styler = Styler::new(Fmt::Html);
    for line in rendered.lines() {
        styler.line(&mut html, line);
        html.push('\n');
    }

    html.push_str("</pre>\n</body>\n</html>\n");
    html
}

pub fn export_svg(rendered: &str) -> String {
    // Render the body first, tracking the widest line and the line
    // count as we go; the header (which needs both) is prepended
    // after. One pass instead of two prescans over the input.
    let mut styler = Styler::new(Fmt::Svg);
    let mut body = String::with_capacity(rendered.len() * 2 + 256);
    let mut content = String::with_capacity(256);
    let mut y = 30usize;
    let mut lines = 0usize;
    for line in rendered.lines() {
        styler.y = y;
        styler.rects.clear();
        content.clear();
        styler.line(&mut content, line);
        // Background rects first so the text draws on top of them.
        body.push_str(&styler.rects);
        body.push_str("<text x=\"20\" y=\"");
        push_usize(&mut body, y);
        body.push_str("\" class=\"txt\">");
        body.push_str(&content);
        body.push_str("</text>\n");
        y += 20;
        lines += 1;
    }
    // 20px padding each side plus 8.4px per character (14px monospace).
    let width = 40usize.saturating_add(styler.max_col.saturating_mul(84).div_ceil(10));
    let height = lines.saturating_mul(20).saturating_add(40);
    let mut svg = String::with_capacity(body.len() + 512);
    svg.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"");
    push_usize(&mut svg, width);
    svg.push_str("\" height=\"");
    push_usize(&mut svg, height);
    svg.push_str("\">\n");
    svg.push_str("<rect width=\"100%\" height=\"100%\" fill=\"#181825\" rx=\"10\"/>\n");
    svg.push_str("<style>\n.txt { font-family: 'JetBrains Mono', 'Fira Code', monospace; font-size: 14px; fill: #cdd6f4; white-space: pre; }\n</style>\n");
    svg.push_str(&body);
    svg.push_str("</svg>\n");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fused_strip_and_escape() {
        let mut out = String::new();
        push_stripped_escaped(&mut out, "\x1b[31m<a> & \"b\"\x1b[0m");
        assert_eq!(out, "&lt;a&gt; &amp; &quot;b&quot;");
        // OSC terminated by ST: the byte after ST is kept.
        let mut out = String::new();
        push_stripped_escaped(&mut out, "\x1b]8;;http://x\x1b\\\x07link");
        assert_eq!(out, "\x07link");
        // ESC before a multibyte character is not a two-byte escape:
        // the character must survive intact (and not panic on a
        // non-char-boundary slice).
        let mut out = String::new();
        push_stripped_escaped(&mut out, "a\x1bé<");
        assert_eq!(out, "aé&lt;");
        // OSC terminated by BEL, CSI, and a long plain run (SSE path).
        let mut out = String::new();
        push_stripped_escaped(
            &mut out,
            "0123456789abcdef\x1b]0;title\x07ghij\x1b[1;36mklmnop",
        );
        assert_eq!(out, "0123456789abcdefghijklmnop");
    }

    #[test]
    fn export_shapes() {
        let html = export_html("a<b\n\x1b[31mc\x1b[0m\n");
        assert!(
            html.contains("<pre>\na&lt;b\n<span style=\"color:#e64553\">c</span>\n</pre>"),
            "{html}"
        );
        let svg = export_svg("one\ntwo\n");
        // Width from the longest line: 40 + ceil(3 * 8.4) = 66.
        assert!(svg.contains("width=\"66\""), "{svg}");
        assert!(svg.contains("height=\"80\""), "{svg}");
        assert!(
            svg.contains("y=\"30\"") && svg.contains("y=\"50\""),
            "{svg}"
        );
    }

    #[test]
    fn truecolor() {
        let html = export_html("\x1b[38;2;10;20;30mX\x1b[0mY\n");
        assert!(
            html.contains("<span style=\"color:#0a141e\">X</span>Y"),
            "{html}"
        );
        let svg = export_svg("\x1b[38;2;255;128;0mX\x1b[0m\n");
        assert!(svg.contains("<tspan fill=\"#ff8000\">X</tspan>"), "{svg}");
    }

    #[test]
    fn color_256() {
        // Cube color, grayscale ramp, and a palette index.
        let html = export_html("\x1b[38;5;196mA\x1b[38;5;244mB\x1b[38;5;9mC\x1b[0m\n");
        assert!(html.contains("color:#ff0000\">A</span>"), "{html}");
        assert!(html.contains("color:#808080\">B</span>"), "{html}");
        assert!(html.contains("color:#f38ba8\">C</span>"), "{html}");
    }

    #[test]
    fn bold_and_reset() {
        let html = export_html("\x1b[1;31mA\x1b[0mB\n");
        assert!(
            html.contains("<span style=\"color:#e64553;font-weight:bold\">A</span>B"),
            "{html}"
        );
        // ESC[m is a reset too; 22 clears bold but keeps the color.
        let html = export_html("\x1b[1;32mA\x1b[22mB\x1b[mC\n");
        assert!(
            html.contains("font-weight:bold\">A</span><span style=\"color:#8fc97a\">B</span>C"),
            "{html}"
        );
        let svg = export_svg("\x1b[1mA\x1b[0mB\n");
        assert!(
            svg.contains("<tspan font-weight=\"bold\">A</tspan>B"),
            "{svg}"
        );
    }

    #[test]
    fn dim_italic_underline() {
        let html = export_html("\x1b[2;3;4mA\x1b[23;24mB\x1b[0m\n");
        assert!(
            html.contains("font-style:italic;text-decoration:underline;opacity:0.6\">A</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span style=\"opacity:0.6\">B</span>"),
            "{html}"
        );
    }

    #[test]
    fn background() {
        let html = export_html("\x1b[42mA\x1b[48;2;1;2;3mB\x1b[49mC\n");
        assert!(
            html.contains("<span style=\"background:#8fc97a\">A</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span style=\"background:#010203\">B</span>C"),
            "{html}"
        );
        // SVG: a rect behind the run, positioned by visible column;
        // no tspan needed for background alone.
        let svg = export_svg("ab\x1b[42mcd\x1b[0mef\n");
        assert!(
            svg.contains(
                "<rect x=\"36.8\" y=\"18\" width=\"16.8\" height=\"16\" fill=\"#8fc97a\"/>"
            ),
            "{svg}"
        );
        assert!(
            svg.contains(">abcd</text>") || svg.contains("abcd"),
            "{svg}"
        );
        assert!(!svg.contains("<tspan"), "{svg}");
    }

    #[test]
    fn bright_and_default_colors() {
        let html = export_html("\x1b[91;103mA\x1b[39;49mB\n");
        assert!(
            html.contains("<span style=\"color:#f38ba8;background:#f9e2af\">A</span>B"),
            "{html}"
        );
    }

    #[test]
    fn style_carries_across_lines() {
        // No reset at end of line: close there, reopen on the next line.
        let html = export_html("\x1b[32mfoo\nbar\x1b[0m\nbaz\n");
        assert!(
            html.contains(
                "<span style=\"color:#8fc97a\">foo</span>\n\
                 <span style=\"color:#8fc97a\">bar</span>\nbaz"
            ),
            "{html}"
        );
        let svg = export_svg("\x1b[1;34mfoo\nbar\x1b[0m\n");
        assert!(
            svg.contains("<tspan fill=\"#61afef\" font-weight=\"bold\">foo</tspan>"),
            "{svg}"
        );
        assert!(
            svg.contains("<tspan fill=\"#61afef\" font-weight=\"bold\">bar</tspan>"),
            "{svg}"
        );
    }

    #[test]
    fn osc_and_other_csi_skipped() {
        let html =
            export_html("\x1b]8;;http://example.com\x07link\x1b]8;;\x07 \x1b[?25lhi\x1b[2K\n");
        assert!(html.contains("<pre>\nlink hi\n</pre>"), "{html}");
        assert!(!html.contains("example.com"), "{html}");
        // SGR inside a hyperlink still applies to the link text.
        let html = export_html("\x1b]8;;http://x\x1b\\\x1b[36mlink\x1b[0m\x1b]8;;\x1b\\\n");
        assert!(
            html.contains("<span style=\"color:#56b6c2\">link</span>"),
            "{html}"
        );
    }

    #[test]
    fn svg_width_counts_visible_chars() {
        // Multibyte characters count once, ANSI sequences not at all:
        // longest visible line is 4 chars -> 40 + ceil(4 * 8.4) = 74.
        let svg = export_svg("ééé\n\x1b[31mabcd\x1b[0m\n");
        assert!(svg.contains("width=\"74\""), "{svg}");
    }

    #[test]
    fn svg_tab_stops_across_entities_and_styles() {
        let input = "中e\u{301}&\x1b[42m\t\tX\x1b[0m\u{fffe}\u{ffff}<\u{85}Z";
        let svg = export_svg(input);
        // The entity ends at column 4. Tabs advance to 8 then 16, X to 17.
        assert!(
            svg.contains(">中e\u{301}&amp;            X&lt;Z</text>"),
            "{svg}"
        );
        assert!(
            svg.contains("<rect x=\"53.6\" y=\"18\" width=\"109.2\""),
            "{svg}"
        );
        let html = export_html(input);
        assert!(
            html.contains("\t\tX</span>\u{fffe}\u{ffff}&lt;\u{85}Z"),
            "{html}"
        );
    }

    #[test]
    fn svg_drops_control_chars_and_counts_wide() {
        // XML-invalid controls are dropped, not emitted raw; tab
        // expands to the next multiple-of-8 stop.
        let svg = export_svg("a\x07b\x00c\x1fd\te\n");
        assert!(!svg.contains('\x07') && !svg.contains('\x00'), "{svg:?}");
        assert!(svg.contains("abcd    e"), "{svg}");
        // Wide characters count 2 cells, combining marks 0:
        // "中文" is 4 cells, "e\u{301}" is 1 -> width 40+ceil(4*8.4)=74.
        let svg = export_svg("\u{4e2d}\u{6587}\ne\u{301}\n");
        assert!(svg.contains("width=\"74\""), "{svg}");
        // Background rect follows the wide run: x = 20 + 4*8.4.
        let svg = export_svg("\u{4e2d}\u{6587}\x1b[41mX\x1b[0m\n");
        assert!(svg.contains("x=\"53.6\""), "{svg}");
    }
}
