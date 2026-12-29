//! Animated image logos: minimal GIF and APNG decoders.
//!
//! The kitty graphics protocol can animate an image itself once the
//! frames are uploaded (see [`super::image`]), but it only accepts
//! PNG or raw pixels, so GIF/APNG frames are decoded and composited
//! here first. No new dependencies: GIF LZW and APNG chunk walking
//! are implemented directly, and APNG frame data is handed to the
//! existing PNG decoder in [`super::sixel`] by wrapping it in a
//! synthetic single-frame PNG.
//!
//! Both decoders composite every frame onto the full canvas
//! (disposal and blending included), so each returned frame is a
//! complete RGBA image ready to transmit. Safety caps keep a
//! hostile or accidental file from allocating unbounded memory:
//! at most [`MAX_FRAMES`] frames, a canvas of at most
//! [`MAX_CANVAS_PIXELS`] pixels, and at most [`MAX_TOTAL_PIXELS`]
//! composited pixels across all frames. Anything outside the
//! supported subset returns `None` and the caller falls back to a
//! static first frame or the ASCII logo.

use super::sixel::RgbaImage;

pub const MAX_FRAMES: usize = 240;
const MAX_CANVAS_PIXELS: u64 = 16_777_216;
const MAX_TOTAL_PIXELS: u64 = 33_554_432;

#[derive(Debug, Clone)]
pub struct Frame {
    pub image: RgbaImage,
    /// How long this frame stays up, milliseconds.
    pub delay_ms: u32,
}

#[derive(Debug, Clone)]
pub struct AnimatedImage {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    /// Total plays; 0 means loop forever (GIF NETSCAPE / APNG
    /// `num_plays` semantics).
    pub loop_count: u32,
}

pub fn is_gif(data: &[u8]) -> bool {
    data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")
}

/// Canvas size from the GIF logical screen descriptor.
pub fn gif_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if !is_gif(data) || data.len() < 10 {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([data[6], data[7]]));
    let height = u32::from(u16::from_le_bytes([data[8], data[9]]));
    (width > 0 && height > 0).then_some((width, height))
}

/// Does this PNG carry an `acTL` chunk before the first `IDAT`
/// (i.e. is it an APNG)? Header sniff only.
pub fn is_apng(data: &[u8]) -> bool {
    if !super::sixel::is_png(data) {
        return false;
    }
    let mut pos = 8;
    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &data[pos + 4..pos + 8];
        match kind {
            b"acTL" => return true,
            b"IDAT" | b"IEND" => return false,
            _ => {}
        }
        pos += 8 + len + 4;
    }
    false
}

/// Decode a GIF or APNG into composited frames. `None` for static
/// images (a one-frame GIF still decodes, as one frame), corrupt
/// data, or anything over the safety caps.
pub fn decode_animation(data: &[u8]) -> Option<AnimatedImage> {
    decode_limited(data, MAX_FRAMES)
}

/// Decode only the first composited frame (static fallback for
/// sixel/chafa, and for animations over the caps).
pub fn decode_first_frame(data: &[u8]) -> Option<RgbaImage> {
    decode_limited(data, 1)?
        .frames
        .into_iter()
        .next()
        .map(|f| f.image)
}

fn decode_limited(data: &[u8], max_frames: usize) -> Option<AnimatedImage> {
    if is_gif(data) {
        decode_gif(data, max_frames)
    } else if is_apng(data) {
        decode_apng(data, max_frames)
    } else {
        None
    }
}

fn check_canvas(width: u32, height: u32) -> Option<usize> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 || pixels > MAX_CANVAS_PIXELS {
        return None;
    }
    usize::try_from(pixels).ok()
}

/// Nearest-neighbour resize (pixel-centre mapping, like sixel).
pub fn resize_nearest(image: &RgbaImage, width: u32, height: u32) -> Option<RgbaImage> {
    if width == 0 || height == 0 || image.width == 0 || image.height == 0 {
        return None;
    }
    if image.pixels.len() != image.width as usize * image.height as usize * 4 {
        return None;
    }
    if width == image.width && height == image.height {
        return Some(image.clone());
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for ty in 0..height {
        let sy =
            ((2 * u64::from(ty) + 1) * u64::from(image.height) / (2 * u64::from(height))) as usize;
        for tx in 0..width {
            let sx = ((2 * u64::from(tx) + 1) * u64::from(image.width) / (2 * u64::from(width)))
                as usize;
            let i = (sy * image.width as usize + sx) * 4;
            pixels.extend_from_slice(&image.pixels[i..i + 4]);
        }
    }
    Some(RgbaImage {
        width,
        height,
        pixels,
    })
}

// ------------------------------------------------------------------ GIF

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let slice = self.data.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(slice)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16le(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }

    /// One data sub-block; `None` at the block terminator.
    fn sub_block(&mut self) -> Option<Option<&'a [u8]>> {
        let len = self.byte()? as usize;
        if len == 0 {
            return Some(None);
        }
        Some(Some(self.take(len)?))
    }

    fn skip_sub_blocks(&mut self) -> Option<()> {
        while self.sub_block()?.is_some() {}
        Some(())
    }
}

fn read_color_table(cursor: &mut Cursor<'_>, size_code: u8) -> Option<Vec<[u8; 3]>> {
    let entries = 1usize << (size_code + 1);
    let bytes = cursor.take(entries * 3)?;
    Some(bytes.as_chunks::<3>().0.to_vec())
}

/// GIF LZW: variable-width codes, LSB-first, dictionary reset on the
/// clear code. Returns exactly `expected` palette indices.
fn gif_lzw(min_code_size: u8, data: &[u8], expected: usize) -> Option<Vec<u8>> {
    if !(2..=8).contains(&min_code_size) {
        return None;
    }
    let clear = 1u16 << min_code_size;
    let eoi = clear + 1;
    // Dictionary as (prefix code, suffix byte, entry length).
    let mut dict: Vec<(u16, u8, usize)> = Vec::with_capacity(4096);
    let reset = |dict: &mut Vec<(u16, u8, usize)>| {
        dict.clear();
        for i in 0..clear {
            dict.push((u16::MAX, i as u8, 1));
        }
        dict.push((u16::MAX, 0, 0)); // clear
        dict.push((u16::MAX, 0, 0)); // eoi
    };
    reset(&mut dict);

    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut bit_pos = 0usize;
    let mut code_size = u32::from(min_code_size) + 1;
    let mut prev: Option<u16> = None;
    let mut stack: Vec<u8> = Vec::new();

    let read_code = |bit_pos: &mut usize, code_size: u32| -> Option<u16> {
        let mut value = 0u32;
        for i in 0..code_size {
            let byte = *data.get((*bit_pos + i as usize) / 8)?;
            let bit = (byte >> ((*bit_pos + i as usize) % 8)) & 1;
            value |= u32::from(bit) << i;
        }
        *bit_pos += code_size as usize;
        u16::try_from(value).ok()
    };

    // First byte of a dictionary entry (walk the prefix chain).
    let first_byte = |dict: &[(u16, u8, usize)], mut code: u16| -> Option<u8> {
        loop {
            let (prefix, suffix, _) = *dict.get(code as usize)?;
            if prefix == u16::MAX {
                return Some(suffix);
            }
            code = prefix;
        }
    };

    while out.len() < expected {
        let code = read_code(&mut bit_pos, code_size)?;
        if code == clear {
            reset(&mut dict);
            code_size = u32::from(min_code_size) + 1;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let entry_first = if (code as usize) < dict.len() {
            first_byte(&dict, code)?
        } else if code as usize == dict.len() {
            // KwKwK: the entry being defined right now.
            first_byte(&dict, prev?)?
        } else {
            return None;
        };
        // Emit the entry (reversed through the stack).
        stack.clear();
        if code as usize == dict.len() {
            stack.push(entry_first);
            let mut c = prev?;
            loop {
                let (prefix, suffix, _) = *dict.get(c as usize)?;
                stack.push(suffix);
                if prefix == u16::MAX {
                    break;
                }
                c = prefix;
            }
        } else {
            let mut c = code;
            loop {
                let (prefix, suffix, _) = *dict.get(c as usize)?;
                stack.push(suffix);
                if prefix == u16::MAX {
                    break;
                }
                c = prefix;
            }
        }
        if out.len() + stack.len() > expected {
            return None;
        }
        out.extend(stack.iter().rev());
        if let Some(p) = prev
            && dict.len() < 4096
        {
            let len = dict[p as usize].2 + 1;
            dict.push((p, entry_first, len));
            if dict.len() == (1usize << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(code);
    }
    (out.len() == expected).then_some(out)
}

fn decode_gif(data: &[u8], max_frames: usize) -> Option<AnimatedImage> {
    let mut cursor = Cursor { data, pos: 0 };
    cursor.take(6)?; // header, already sniffed
    let width = u32::from(cursor.u16le()?);
    let height = u32::from(cursor.u16le()?);
    let canvas_pixels = check_canvas(width, height)?;
    let packed = cursor.byte()?;
    cursor.byte()?; // background colour index
    cursor.byte()?; // aspect ratio
    let global_table = if packed & 0x80 != 0 {
        Some(read_color_table(&mut cursor, packed & 0x07)?)
    } else {
        None
    };

    let mut canvas = vec![0u8; canvas_pixels * 4];
    let mut frames: Vec<Frame> = Vec::new();
    let mut loop_count = 1u32; // no NETSCAPE block: play once
    // Graphic control extension state for the next image.
    let mut delay_ms = 100u32;
    let mut transparent: Option<u8> = None;
    let mut disposal = 0u8;

    loop {
        match cursor.byte()? {
            0x3B => break, // trailer
            0x21 => {
                // Extension.
                let label = cursor.byte()?;
                match label {
                    0xF9 => {
                        // Graphic control: fixed 4-byte block.
                        if cursor.byte()? != 4 {
                            return None;
                        }
                        let gce = cursor.take(4)?;
                        disposal = (gce[0] >> 2) & 0x07;
                        let delay_cs = u16::from_le_bytes([gce[1], gce[2]]);
                        // Browsers clamp 0-1cs to 100ms; a logo that
                        // strobes at 100fps helps nobody.
                        delay_ms = if delay_cs <= 1 {
                            100
                        } else {
                            (u32::from(delay_cs) * 10).min(60_000)
                        };
                        transparent = if gce[0] & 1 != 0 { Some(gce[3]) } else { None };
                        if cursor.byte()? != 0 {
                            return None;
                        }
                    }
                    0xFF => {
                        // Application extension; NETSCAPE2.0 carries
                        // the loop count.
                        let app = cursor.sub_block()??;
                        let is_netscape = app == b"NETSCAPE2.0";
                        let mut first = true;
                        while let Some(block) = cursor.sub_block()? {
                            if is_netscape && first && block.len() == 3 && block[0] == 1 {
                                loop_count = u32::from(u16::from_le_bytes([block[1], block[2]]));
                            }
                            first = false;
                        }
                    }
                    _ => cursor.skip_sub_blocks()?,
                }
            }
            0x2C => {
                // Image descriptor.
                let x = u32::from(cursor.u16le()?);
                let y = u32::from(cursor.u16le()?);
                let w = u32::from(cursor.u16le()?);
                let h = u32::from(cursor.u16le()?);
                let ipacked = cursor.byte()?;
                if w == 0 || h == 0 || x + w > width || y + h > height {
                    return None;
                }
                let table = if ipacked & 0x80 != 0 {
                    read_color_table(&mut cursor, ipacked & 0x07)?
                } else {
                    global_table.clone()?
                };
                let interlaced = ipacked & 0x40 != 0;
                let min_code_size = cursor.byte()?;
                let mut compressed = Vec::new();
                while let Some(block) = cursor.sub_block()? {
                    compressed.extend_from_slice(block);
                }
                let indices = gif_lzw(min_code_size, &compressed, (w * h) as usize)?;

                let snapshot = if disposal == 3 {
                    Some(canvas.clone())
                } else {
                    None
                };
                // Row order: interlaced GIFs store rows in four
                // passes (0,8,.. 4,12,.. 2,6,.. 1,3,..).
                let row_order: Vec<u32> = if interlaced {
                    let mut rows = Vec::with_capacity(h as usize);
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        let mut r = start;
                        while r < h {
                            rows.push(r);
                            r += step;
                        }
                    }
                    rows
                } else {
                    (0..h).collect()
                };
                for (stored_row, &row) in row_order.iter().enumerate() {
                    for col in 0..w {
                        let index = indices[stored_row * w as usize + col as usize];
                        if Some(index) == transparent {
                            continue;
                        }
                        let color = *table.get(index as usize)?;
                        let i = ((y + row) as usize * width as usize + (x + col) as usize) * 4;
                        canvas[i..i + 3].copy_from_slice(&color);
                        canvas[i + 3] = 255;
                    }
                }
                frames.push(Frame {
                    image: RgbaImage {
                        width,
                        height,
                        pixels: canvas.clone(),
                    },
                    delay_ms,
                });
                if frames.len() >= max_frames {
                    break;
                }
                if (frames.len() as u64) * (canvas_pixels as u64) > MAX_TOTAL_PIXELS {
                    return None;
                }
                // Disposal, applied before the next frame.
                match disposal {
                    2 => {
                        for row in y..y + h {
                            let start = (row as usize * width as usize + x as usize) * 4;
                            canvas[start..start + w as usize * 4].fill(0);
                        }
                    }
                    3 => {
                        if let Some(snapshot) = snapshot {
                            canvas = snapshot;
                        }
                    }
                    _ => {}
                }
                delay_ms = 100;
                transparent = None;
                disposal = 0;
            }
            _ => return None,
        }
    }
    if frames.is_empty() {
        return None;
    }
    Some(AnimatedImage {
        width,
        height,
        frames,
        loop_count,
    })
}

// ----------------------------------------------------------------- APNG

struct ApngFrameMeta {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    delay_ms: u32,
    dispose: u8,
    blend: u8,
}

/// Wrap one APNG frame's compressed data in a synthetic PNG the
/// existing decoder accepts (CRCs are not verified there).
fn synthetic_png(
    ihdr: &[u8],
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
    frame: &ApngFrameMeta,
    compressed: &[u8],
) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0, 0, 0, 0]); // CRC, unverified
    }
    let mut out = Vec::with_capacity(compressed.len() + 128);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = ihdr.to_vec();
    ihdr[0..4].copy_from_slice(&frame.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&frame.height.to_be_bytes());
    chunk(&mut out, b"IHDR", &ihdr);
    if let Some(palette) = palette {
        chunk(&mut out, b"PLTE", palette);
    }
    if let Some(trns) = trns {
        chunk(&mut out, b"tRNS", trns);
    }
    chunk(&mut out, b"IDAT", compressed);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Source-over alpha blend of one pixel.
fn blend_over(dst: &mut [u8], src: [u8; 4]) {
    let sa = f64::from(src[3]) / 255.0;
    let da = f64::from(dst[3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        dst.fill(0);
        return;
    }
    for ch in 0..3 {
        let value = (f64::from(src[ch]) * sa + f64::from(dst[ch]) * da * (1.0 - sa)) / out_a;
        dst[ch] = value.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[allow(unused_assignments)] // final frame disposal may never be read
fn decode_apng(data: &[u8], max_frames: usize) -> Option<AnimatedImage> {
    let mut pos = 8usize;
    let mut ihdr: Option<&[u8]> = None;
    let mut palette: Option<&[u8]> = None;
    let mut trns: Option<&[u8]> = None;
    let mut num_frames: Option<u32> = None;
    let mut loop_count = 0u32;
    let mut canvas: Vec<u8> = Vec::new();
    let mut canvas_size = (0u32, 0u32);
    let mut frames: Vec<Frame> = Vec::new();
    let mut current: Option<(ApngFrameMeta, Vec<u8>)> = None;
    let mut seen_idat = false;
    let mut default_is_frame = false;
    let mut last_sequence: Option<u32> = None;

    // Composite one finished frame onto the canvas and record it.
    macro_rules! finish_frame {
        () => {
            if let Some((meta, compressed)) = current.take() {
                if compressed.is_empty() {
                    return None;
                }
                let png = synthetic_png(ihdr?, palette, trns, &meta, &compressed);
                let sub = super::sixel::decode_png(&png)?;
                if sub.width != meta.width || sub.height != meta.height {
                    return None;
                }
                let snapshot = if meta.dispose == 2 {
                    Some(canvas.clone())
                } else {
                    None
                };
                for row in 0..meta.height {
                    for col in 0..meta.width {
                        let si = (row as usize * meta.width as usize + col as usize) * 4;
                        let src = [
                            sub.pixels[si],
                            sub.pixels[si + 1],
                            sub.pixels[si + 2],
                            sub.pixels[si + 3],
                        ];
                        let di = ((meta.y + row) as usize * canvas_size.0 as usize
                            + (meta.x + col) as usize)
                            * 4;
                        if meta.blend == 1 {
                            blend_over(&mut canvas[di..di + 4], src);
                        } else {
                            canvas[di..di + 4].copy_from_slice(&src);
                        }
                    }
                }
                frames.push(Frame {
                    image: RgbaImage {
                        width: canvas_size.0,
                        height: canvas_size.1,
                        pixels: canvas.clone(),
                    },
                    delay_ms: meta.delay_ms,
                });
                match meta.dispose {
                    1 => {
                        for row in meta.y..meta.y + meta.height {
                            let start =
                                (row as usize * canvas_size.0 as usize + meta.x as usize) * 4;
                            canvas[start..start + meta.width as usize * 4].fill(0);
                        }
                    }
                    2 => {
                        if let Some(snapshot) = snapshot {
                            canvas = snapshot;
                        }
                    }
                    _ => {}
                }
            }
        };
    }

    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().ok()?;
        let start = pos + 8;
        let end = start.checked_add(len)?;
        if end.checked_add(4)? > data.len() {
            return None;
        }
        let chunk = &data[start..end];
        match &kind {
            b"IHDR" => {
                if ihdr.is_some() || chunk.len() != 13 {
                    return None;
                }
                let width = u32::from_be_bytes(chunk[0..4].try_into().ok()?);
                let height = u32::from_be_bytes(chunk[4..8].try_into().ok()?);
                let pixels = check_canvas(width, height)?;
                canvas = vec![0u8; pixels * 4];
                canvas_size = (width, height);
                ihdr = Some(chunk);
            }
            b"PLTE" => palette = Some(chunk),
            b"tRNS" => trns = Some(chunk),
            b"acTL" => {
                if chunk.len() != 8 || seen_idat {
                    return None;
                }
                num_frames = Some(u32::from_be_bytes(chunk[0..4].try_into().ok()?));
                loop_count = u32::from_be_bytes(chunk[4..8].try_into().ok()?);
                if num_frames == Some(0) || num_frames.unwrap() as usize > MAX_FRAMES {
                    // Over the frame cap: only a first-frame request
                    // may proceed.
                    if max_frames > 1 {
                        return None;
                    }
                }
            }
            b"fcTL" => {
                if chunk.len() != 26 {
                    return None;
                }
                let sequence = u32::from_be_bytes(chunk[0..4].try_into().ok()?);
                if last_sequence.is_some_and(|last| sequence <= last) {
                    return None;
                }
                last_sequence = Some(sequence);
                finish_frame!();
                if frames.len() >= max_frames {
                    break;
                }
                let meta = ApngFrameMeta {
                    width: u32::from_be_bytes(chunk[4..8].try_into().ok()?),
                    height: u32::from_be_bytes(chunk[8..12].try_into().ok()?),
                    x: u32::from_be_bytes(chunk[12..16].try_into().ok()?),
                    y: u32::from_be_bytes(chunk[16..20].try_into().ok()?),
                    delay_ms: {
                        let num = u32::from(u16::from_be_bytes([chunk[20], chunk[21]]));
                        let den = u32::from(u16::from_be_bytes([chunk[22], chunk[23]]));
                        let den = if den == 0 { 100 } else { den };
                        if num == 0 {
                            40
                        } else {
                            (num * 1000 / den).clamp(1, 60_000)
                        }
                    },
                    dispose: chunk[24],
                    blend: chunk[25],
                };
                if meta.width == 0
                    || meta.height == 0
                    || meta.x + meta.width > canvas_size.0
                    || meta.y + meta.height > canvas_size.1
                    || meta.dispose > 2
                    || meta.blend > 1
                {
                    return None;
                }
                if !seen_idat {
                    default_is_frame = true;
                }
                current = Some((meta, Vec::new()));
            }
            b"IDAT" => {
                seen_idat = true;
                if default_is_frame {
                    current.as_mut()?.1.extend_from_slice(chunk);
                }
                // Otherwise the default image is a poster frame,
                // not part of the animation.
            }
            b"fdAT" => {
                if chunk.len() < 4 {
                    return None;
                }
                let sequence = u32::from_be_bytes(chunk[0..4].try_into().ok()?);
                if last_sequence.is_some_and(|last| sequence <= last) {
                    return None;
                }
                last_sequence = Some(sequence);
                current.as_mut()?.1.extend_from_slice(&chunk[4..]);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = end + 4;
        if frames.len() >= max_frames && current.is_none() {
            break;
        }
    }
    if frames.len() < max_frames {
        finish_frame!();
    }
    if frames.is_empty() || num_frames.is_none() {
        return None;
    }
    if max_frames > 1 && num_frames.unwrap() as usize != frames.len() {
        return None;
    }
    if (frames.len() as u64) * u64::from(canvas_size.0) * u64::from(canvas_size.1)
        > MAX_TOTAL_PIXELS
    {
        return None;
    }
    Some(AnimatedImage {
        width: canvas_size.0,
        height: canvas_size.1,
        frames,
        loop_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] = include_bytes!("../../tests/fixtures/anim.gif");
    const APNG: &[u8] = include_bytes!("../../tests/fixtures/anim.png");

    #[test]
    fn gif_two_frames_loop_and_delays() {
        assert!(is_gif(GIF));
        assert_eq!(gif_dimensions(GIF), Some((4, 2)));
        let anim = decode_animation(GIF).expect("gif");
        assert_eq!(anim.frames.len(), 2);
        assert_eq!(anim.loop_count, 0); // NETSCAPE loop forever
        assert_eq!(anim.frames[0].delay_ms, 100);
        assert_eq!(anim.frames[1].delay_ms, 200);
        // Frame 1 solid red, frame 2 solid blue (fixture colours).
        assert_eq!(anim.frames[0].image.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(anim.frames[1].image.pixel(3, 1), Some([0, 0, 255, 255]));
        let first = decode_first_frame(GIF).expect("first");
        assert_eq!(first.pixel(0, 0), Some([255, 0, 0, 255]));
    }

    #[test]
    fn apng_two_frames() {
        assert!(is_apng(APNG));
        let anim = decode_animation(APNG).expect("apng");
        assert_eq!(anim.frames.len(), 2);
        assert_eq!(anim.loop_count, 0);
        assert_eq!(anim.frames[0].image.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(anim.frames[1].image.pixel(0, 0), Some([0, 0, 255, 255]));
        assert!(anim.frames[0].delay_ms > 0);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_animation(b"GIF89a").is_none());
        assert!(decode_animation(b"not an image").is_none());
        assert!(!is_apng(b"not a png"));
        assert_eq!(gif_dimensions(b"GIF89a"), None);
    }

    #[test]
    fn resize_nearest_keeps_corners() {
        let img = RgbaImage {
            width: 2,
            height: 1,
            pixels: vec![255, 0, 0, 255, 0, 0, 255, 255],
        };
        let small = resize_nearest(&img, 1, 1).unwrap();
        assert_eq!(small.pixels.len(), 4);
        assert!(resize_nearest(&img, 0, 1).is_none());
    }
}
