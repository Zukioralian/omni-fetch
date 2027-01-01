//!  Baseline JPEG encoder: 4:4:4 (no chroma subsampling, coloured
//! text stays sharp), quality 92, Huffman tables built from the
//! image's own symbol frequencies with package-merge length limiting.

use super::{Image, u16_dimension};

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const LUM_Q: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHR_Q: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

fn scaled_quant(base: &[u16; 64], quality: u32) -> [u16; 64] {
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    let mut out = [0u16; 64];
    for i in 0..64 {
        out[i] = ((u32::from(base[i]) * scale + 50) / 100).clamp(1, 255) as u16;
    }
    out
}

/// One quantized block per component, in raster order of blocks.
struct Blocks {
    /// [Y, Cb, Cr] coefficients in zigzag order.
    comps: [Vec<[i16; 64]>; 3],
}

#[allow(clippy::needless_range_loop)]
fn collect(img: &Image, quant: &[[u16; 64]; 2]) -> Blocks {
    let bw = img.w.div_ceil(8);
    let bh = img.h.div_ceil(8);
    let mut comps: [Vec<[i16; 64]>; 3] = Default::default();
    for c in &mut comps {
        c.reserve(bw * bh);
    }
    // cos table for the separable DCT.
    let mut cos = [[0f32; 8]; 8];
    for u in 0..8 {
        for x in 0..8 {
            cos[u][x] = ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    for by in 0..bh {
        for bx in 0..bw {
            let mut planes = [[0f32; 64]; 3];
            for dy in 0..8 {
                for dx in 0..8 {
                    let (r, g, b) = img.get(bx * 8 + dx, by * 8 + dy);
                    let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
                    let i = dy * 8 + dx;
                    planes[0][i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    planes[1][i] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    planes[2][i] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                }
            }
            for (ci, plane) in planes.iter().enumerate() {
                let q = &quant[usize::from(ci > 0)];
                // Rows, then columns.
                let mut tmp = [0f32; 64];
                for y in 0..8 {
                    for u in 0..8 {
                        let mut sum = 0.0;
                        for x in 0..8 {
                            sum += plane[y * 8 + x] * cos[u][x];
                        }
                        tmp[y * 8 + u] = sum;
                    }
                }
                let mut coef = [0i16; 64];
                for v in 0..8 {
                    let cv = if v == 0 {
                        std::f32::consts::FRAC_1_SQRT_2
                    } else {
                        1.0
                    };
                    for u in 0..8 {
                        let cu = if u == 0 {
                            std::f32::consts::FRAC_1_SQRT_2
                        } else {
                            1.0
                        };
                        let mut sum = 0.0;
                        for y in 0..8 {
                            sum += tmp[y * 8 + u] * cos[v][y];
                        }
                        let f = sum * cu * cv / 4.0;
                        coef[v * 8 + u] = (f / f32::from(q[v * 8 + u])).round() as i16;
                    }
                }
                let mut zig = [0i16; 64];
                for (i, &src) in ZIGZAG.iter().enumerate() {
                    zig[i] = coef[src];
                }
                comps[ci].push(zig);
            }
        }
    }
    Blocks { comps }
}

/// Symbol stream for one block: (huffman symbol, extra bits value,
/// extra bit count, is_dc). DC first, then AC run/size pairs.
fn block_symbols(block: &[i16; 64], pred_dc: i16, out: &mut Vec<(u8, u16, u32, bool)>) -> i16 {
    let diff = block[0] - pred_dc;
    let cat = category(diff);
    out.push((cat, encode_bits(diff, cat), u32::from(cat), true));
    let mut run = 0u8;
    for &coef in &block[1..] {
        if coef == 0 {
            run += 1;
            continue;
        }
        while run > 15 {
            out.push((0xF0, 0, 0, false)); // ZRL
            run -= 16;
        }
        let cat = category(coef);
        out.push((
            (run << 4) | cat,
            encode_bits(coef, cat),
            u32::from(cat),
            false,
        ));
        run = 0;
    }
    if run > 0 {
        out.push((0x00, 0, 0, false)); // EOB
    }
    block[0]
}

fn category(v: i16) -> u8 {
    let a = v.unsigned_abs();
    (16 - a.leading_zeros()) as u8
}

fn encode_bits(v: i16, cat: u8) -> u16 {
    if v >= 0 {
        v as u16
    } else {
        // Negative values are stored as v - 1 in `cat` bits.
        (v - 1) as u16 & ((1u16 << cat) - 1)
    }
}

/// Length-limited Huffman code lengths via package-merge.
fn huffman_lengths(freq: &[u64], max_len: usize) -> Vec<u8> {
    let n = freq.len();
    let mut lengths = vec![0u8; n];
    // Items: (weight, symbols in the package).
    let leaves: Vec<(u64, Vec<usize>)> = freq
        .iter()
        .enumerate()
        .filter(|&(_, &f)| f > 0)
        .map(|(i, &f)| (f, vec![i]))
        .collect();
    if leaves.len() < 2 {
        for (i, &f) in freq.iter().enumerate() {
            if f > 0 {
                lengths[i] = 1;
            }
        }
        return lengths;
    }
    let mut list = leaves.clone();
    list.sort_by_key(|(w, _)| *w);
    for _ in 1..max_len {
        // Package pairs of the current list, then merge with leaves.
        let mut packaged: Vec<(u64, Vec<usize>)> = Vec::new();
        let mut i = 0;
        while i + 1 < list.len() {
            let mut syms = list[i].1.clone();
            syms.extend_from_slice(&list[i + 1].1);
            packaged.push((list[i].0 + list[i + 1].0, syms));
            i += 2;
        }
        let mut merged = leaves.clone();
        merged.extend(packaged);
        merged.sort_by_key(|(w, _)| *w);
        list = merged;
    }
    // The first 2*(symbols-1) items of the final list give lengths:
    // each appearance of a symbol adds one bit.
    let take = 2 * (leaves.len() - 1);
    for (_, syms) in list.iter().take(take) {
        for &s in syms {
            lengths[s] += 1;
        }
    }
    lengths
}

struct HuffTable {
    /// (code, length) per symbol.
    codes: Vec<(u32, u32)>,
    /// DHT payload: 16 counts, then symbols by (length, symbol).
    dht: Vec<u8>,
}

fn build_table(freq: &[u64]) -> HuffTable {
    // A dummy symbol with frequency 1 joins the length calculation
    // and is then dropped. It takes the all-ones codeword, which
    // JPEG reserves and libjpeg rejects in a real symbol. The dummy
    // has the highest index and the joint-longest length, so it
    // sorts last and the gap it leaves is at the end of the code
    // space.
    let mut ext: Vec<u64> = freq.to_vec();
    ext.push(1);
    let lengths = huffman_lengths(&ext, 16);
    let dummy = freq.len();
    let mut order: Vec<usize> = (0..=dummy).filter(|&i| lengths[i] > 0).collect();
    order.sort_by_key(|&i| (lengths[i], i));
    let mut codes = vec![(0u32, 0u32); freq.len()];
    let mut code = 0u32;
    let mut prev_len = 0u8;
    let mut counts = [0u8; 16];
    let mut symbols = Vec::new();
    for &sym in &order {
        let len = lengths[sym];
        code <<= len - prev_len;
        if sym != dummy {
            codes[sym] = (code, u32::from(len));
            counts[(len - 1) as usize] += 1;
            symbols.push(sym as u8);
        }
        code += 1;
        prev_len = len;
    }
    let mut dht = counts.to_vec();
    dht.extend(symbols);
    HuffTable { codes, dht }
}

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    bits: u32,
}

impl BitWriter {
    fn write(&mut self, value: u32, len: u32) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | (value & ((1u32 << len) - 1));
        self.bits += len;
        while self.bits >= 8 {
            let byte = (self.acc >> (self.bits - 8)) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
            self.bits -= 8;
            self.acc &= (1u32 << self.bits) - 1;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write((1u32 << pad) - 1, pad);
        }
        self.out
    }
}

fn marker(out: &mut Vec<u8>, code: u8, payload: &[u8]) {
    out.extend_from_slice(&[0xFF, code]);
    let len = u16::try_from(payload.len() + 2).expect("JPEG marker payload fits u16");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
}

#[allow(clippy::needless_range_loop)]
pub fn encode(img: &Image) -> Result<Vec<u8>, String> {
    let width = u16_dimension(img.w, "JPEG")?;
    let height = u16_dimension(img.h, "JPEG")?;
    let quant = [scaled_quant(&LUM_Q, 92), scaled_quant(&CHR_Q, 92)];
    let blocks = collect(img, &quant);
    let n_blocks = blocks.comps[0].len();

    // One symbol stream for the whole scan (interleaved Y, Cb, Cr
    // per block position, 4:4:4), frequencies counted on the way.
    let mut symbols: Vec<(u8, u16, u32, bool)> = Vec::new();
    let mut dc_freq = [0u64; 12];
    let mut ac_freq = [0u64; 256];
    let mut pred = [0i16; 3];
    for b in 0..n_blocks {
        for ci in 0..3 {
            let before = symbols.len();
            pred[ci] = block_symbols(&blocks.comps[ci][b], pred[ci], &mut symbols);
            for &(sym, _, _, is_dc) in &symbols[before..] {
                if is_dc {
                    dc_freq[sym as usize] += 1;
                } else {
                    ac_freq[sym as usize] += 1;
                }
            }
        }
    }
    let dc_table = build_table(&dc_freq);
    let ac_table = build_table(&ac_freq);

    let mut out = Vec::with_capacity(symbols.len() + 1024);
    out.extend_from_slice(&[0xFF, 0xD8]); // SOI
    marker(&mut out, 0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"); // APP0
    for (id, q) in quant.iter().enumerate() {
        let mut payload = vec![id as u8];
        payload.extend(ZIGZAG.iter().map(|&src| q[src] as u8));
        marker(&mut out, 0xDB, &payload); // DQT
    }
    let mut sof = vec![8u8];
    sof.extend_from_slice(&height.to_be_bytes());
    sof.extend_from_slice(&width.to_be_bytes());
    sof.push(3);
    sof.extend_from_slice(&[1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    marker(&mut out, 0xC0, &sof); // SOF0
    let mut dht = vec![0x00];
    dht.extend_from_slice(&dc_table.dht);
    marker(&mut out, 0xC4, &dht);
    let mut dht = vec![0x10];
    dht.extend_from_slice(&ac_table.dht);
    marker(&mut out, 0xC4, &dht);
    marker(&mut out, 0xDA, &[3, 1, 0x00, 2, 0x00, 3, 0x00, 0, 63, 0]); // SOS

    let mut w = BitWriter {
        out: Vec::new(),
        acc: 0,
        bits: 0,
    };
    for &(sym, extra, extra_bits, is_dc) in &symbols {
        let table = if is_dc { &dc_table } else { &ac_table };
        let (code, len) = table.codes[sym as usize];
        w.write(code, len);
        w.write(u32::from(extra), extra_bits);
    }
    out.extend_from_slice(&w.finish());
    out.extend_from_slice(&[0xFF, 0xD9]); // EOI
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: usize, h: usize, px: Vec<u8>) -> Image {
        Image { w, h, px }
    }

    #[test]
    fn category_counts_magnitude_bits() {
        assert_eq!(category(0), 0);
        assert_eq!(category(1), 1);
        assert_eq!(category(-1), 1);
        assert_eq!(category(2), 2);
        assert_eq!(category(-3), 2);
        assert_eq!(category(255), 8);
        assert_eq!(category(-256), 9);
        assert_eq!(category(2047), 11);
    }

    #[test]
    fn encode_bits_stores_negatives_as_ones_complement() {
        assert_eq!(encode_bits(5, 3), 5);
        assert_eq!(encode_bits(0, 0), 0);
        assert_eq!(encode_bits(-1, 1), 0);
        assert_eq!(encode_bits(-2, 2), 1);
        assert_eq!(encode_bits(-3, 2), 0);
        assert_eq!(encode_bits(-255, 8), 0);
    }

    #[test]
    fn scaled_quant_follows_quality() {
        let q50 = scaled_quant(&LUM_Q, 50);
        assert_eq!(q50, LUM_Q);
        let q100 = scaled_quant(&LUM_Q, 100);
        assert!(q100.iter().all(|&v| v == 1));
        let q1 = scaled_quant(&LUM_Q, 1);
        assert!(q1.iter().all(|&v| v == 255));
        let q92 = scaled_quant(&LUM_Q, 92);
        assert!(q92.iter().zip(&LUM_Q).all(|(a, b)| a <= b));
        assert!(q92.iter().all(|&v| (1..=255).contains(&v)));
    }

    #[test]
    fn huffman_lengths_are_length_limited() {
        // One symbol: length 1. No symbols: all zero.
        assert_eq!(huffman_lengths(&[0, 5, 0], 16), vec![0, 1, 0]);
        assert_eq!(huffman_lengths(&[0, 0], 16), vec![0, 0]);
        // Skewed frequencies: lengths within the cap, Kraft sum <= 1.
        let freq: Vec<u64> = (0..256).map(|i| 1u64 << (i % 17)).collect();
        let lengths = huffman_lengths(&freq, 16);
        assert!(lengths.iter().all(|&l| l <= 16));
        let kraft: f64 = lengths
            .iter()
            .filter(|&&l| l > 0)
            .map(|&l| 2f64.powi(-i32::from(l)))
            .sum();
        assert!(kraft <= 1.0 + 1e-9, "kraft {kraft}");
        // The most frequent symbol gets a shortest code.
        let min_len = lengths.iter().copied().filter(|&l| l > 0).min().unwrap();
        assert_eq!(lengths[16], min_len);
    }

    #[test]
    fn encode_writes_markers_and_dimensions() {
        // Odd size exercises block padding.
        let px: Vec<u8> = (0..17 * 9 * 3).map(|i| (i % 256) as u8).collect();
        let jpg = encode(&img(17, 9, px)).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]); // SOI
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]); // EOI
        assert!(jpg.windows(5).any(|w| w == b"JFIF\0"));
        // SOF0 carries height then width.
        let sof = jpg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        assert_eq!(
            u16::from_be_bytes(jpg[sof + 5..sof + 7].try_into().unwrap()),
            9
        );
        assert_eq!(
            u16::from_be_bytes(jpg[sof + 7..sof + 9].try_into().unwrap()),
            17
        );
        // DQT, DHT and SOS markers are present.
        for marker in [0xDB, 0xC4, 0xDA] {
            assert!(
                jpg.windows(2).any(|w| w == [0xFF, marker]),
                "marker {marker:#x}"
            );
        }
    }

    #[test]
    fn encode_single_pixel_and_solid_image() {
        let jpg = encode(&img(1, 1, vec![200, 30, 30])).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        let jpg = encode(&img(64, 64, vec![128; 64 * 64 * 3])).unwrap();
        assert!(jpg.len() < 2048, "solid image stays small: {}", jpg.len());
    }

    #[test]
    fn encode_rejects_oversized_dimensions() {
        let err = encode(&img(65_536, 1, vec![0; 65_536 * 3])).unwrap_err();
        assert!(err.contains("JPEG"), "{err}");
        assert!(err.contains("65535"), "{err}");
    }
}
