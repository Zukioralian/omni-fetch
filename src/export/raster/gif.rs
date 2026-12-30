//! GIF89a encoder: median-cut palette of at most 256 colours and
//! LZW-compressed indices. One still frame, no transparency.

use super::{Image, u16_dimension};
use crate::utils::{FastMap, FastMapExt as _};

pub fn encode(img: &Image) -> Result<Vec<u8>, String> {
    let width = u16_dimension(img.w, "GIF")?;
    let height = u16_dimension(img.h, "GIF")?;
    let palette = median_cut(img);
    let mut cache: FastMap<[u8; 3], u8> = FastMap::new();
    let indices: Vec<u8> = img
        .px
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            let key = [p[0], p[1], p[2]];
            *cache.entry(key).or_insert_with(|| nearest(&palette, key))
        })
        .collect();

    let mut out = Vec::with_capacity(indices.len() / 2 + 1024);
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&[0xF7, 0, 0]); // 256-entry global palette
    for i in 0..256 {
        let c = palette.get(i).copied().unwrap_or([0, 0, 0]);
        out.extend_from_slice(&c);
    }
    out.push(0x2C); // image descriptor
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0);
    out.push(8); // LZW minimum code size
    let compressed = lzw(&indices);
    for chunk in compressed.chunks(255) {
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out.push(0);
    out.push(0x3B);
    Ok(out)
}

fn nearest(palette: &[[u8; 3]], color: [u8; 3]) -> u8 {
    let mut best = 0usize;
    let mut best_d = u32::MAX;
    for (i, p) in palette.iter().enumerate() {
        // Weighted distance: green counts most to the eye.
        let d = 3 * sq(p[0], color[0]) + 4 * sq(p[1], color[1]) + 2 * sq(p[2], color[2]);
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    best as u8
}

fn sq(a: u8, b: u8) -> u32 {
    let d = i32::from(a) - i32::from(b);
    (d * d) as u32
}

/// Median cut over a colour histogram. Text screenshots have few
/// distinct colours, so the exact palette usually fits untouched.
fn median_cut(img: &Image) -> Vec<[u8; 3]> {
    let mut hist: FastMap<[u8; 3], u32> = FastMap::new();
    for p in img.px.as_chunks::<3>().0 {
        *hist.entry([p[0], p[1], p[2]]).or_insert(0) += 1;
    }
    let colors: Vec<([u8; 3], u32)> = hist.into_iter().collect();
    if colors.len() <= 256 {
        return colors.into_iter().map(|(c, _)| c).collect();
    }
    let mut boxes: Vec<Vec<([u8; 3], u32)>> = vec![colors];
    while boxes.len() < 256 {
        // Split the box with the widest channel range.
        let mut split_at = None;
        let mut widest = 0u8;
        for (i, b) in boxes.iter().enumerate() {
            if b.len() < 2 {
                continue;
            }
            for ch in 0..3 {
                let lo = b.iter().map(|(c, _)| c[ch]).min().unwrap_or(0);
                let hi = b.iter().map(|(c, _)| c[ch]).max().unwrap_or(0);
                if hi - lo > widest {
                    widest = hi - lo;
                    split_at = Some((i, ch));
                }
            }
        }
        let Some((idx, ch)) = split_at else { break };
        let mut b = boxes.swap_remove(idx);
        b.sort_by_key(|(c, _)| c[ch]);
        let total: u64 = b.iter().map(|(_, n)| u64::from(*n)).sum();
        let mut acc = 0u64;
        let mut mid = b.len() / 2;
        for (i, (_, n)) in b.iter().enumerate() {
            acc += u64::from(*n);
            if acc * 2 >= total {
                mid = (i + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let right = b.split_off(mid);
        boxes.push(b);
        boxes.push(right);
    }
    boxes
        .iter()
        .map(|b| {
            let total: u64 = b.iter().map(|(_, n)| u64::from(*n)).sum();
            let mut avg = [0u8; 3];
            for ch in 0..3 {
                let sum: u64 = b
                    .iter()
                    .map(|(c, n)| u64::from(c[ch]) * u64::from(*n))
                    .sum();
                avg[ch] = (sum / total.max(1)) as u8;
            }
            avg
        })
        .collect()
}

fn lzw(indices: &[u8]) -> Vec<u8> {
    const CLEAR: u16 = 256;
    const EOI: u16 = 257;
    let mut out = Vec::with_capacity(indices.len() / 2);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let emit = |out: &mut Vec<u8>, acc: &mut u32, bits: &mut u32, code: u16, size: u32| {
        *acc |= u32::from(code) << *bits;
        *bits += size;
        while *bits >= 8 {
            out.push(*acc as u8);
            *acc >>= 8;
            *bits -= 8;
        }
    };

    let mut table: FastMap<(u16, u8), u16> = FastMap::new();
    let mut next: u16 = 258;
    let mut size: u32 = 9;
    emit(&mut out, &mut acc, &mut bits, CLEAR, size);
    let mut prefix: Option<u16> = None;
    for &idx in indices {
        match prefix {
            None => prefix = Some(u16::from(idx)),
            Some(p) => {
                if let Some(&code) = table.get(&(p, idx)) {
                    prefix = Some(code);
                } else {
                    emit(&mut out, &mut acc, &mut bits, p, size);
                    if next < 4096 {
                        table.insert((p, idx), next);
                        next += 1;
                        // The decoder adds an entry one step behind;
                        // widen when the next code no longer fits.
                        if next > (1 << size) && size < 12 {
                            size += 1;
                        }
                    } else {
                        emit(&mut out, &mut acc, &mut bits, CLEAR, size);
                        table.clear();
                        next = 258;
                        size = 9;
                    }
                    prefix = Some(u16::from(idx));
                }
            }
        }
    }
    if let Some(p) = prefix {
        emit(&mut out, &mut acc, &mut bits, p, size);
    }
    emit(&mut out, &mut acc, &mut bits, EOI, size);
    if bits > 0 {
        out.push(acc as u8);
    }
    out
}
