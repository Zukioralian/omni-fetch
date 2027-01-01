//!  PNG encoder: RGB8, per-row filter choice, zlib stream from a
//! fixed-Huffman deflate compressor with hash-chain LZ77 matching.

use super::Image;

pub fn encode(img: &Image) -> Vec<u8> {
    let raw = filtered(img);
    let mut out = Vec::with_capacity(raw.len() / 4 + 1024);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(img.w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = Crc32::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finish().to_be_bytes());
}

struct Crc32 {
    table: [u32; 256],
    state: u32,
}

impl Crc32 {
    fn new() -> Self {
        let mut table = [0u32; 256];
        for (i, entry) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *entry = c;
        }
        Crc32 {
            table,
            state: 0xFFFF_FFFF,
        }
    }
    fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.state =
                self.table[((self.state ^ u32::from(b)) & 0xFF) as usize] ^ (self.state >> 8);
        }
    }
    fn finish(&self) -> u32 {
        self.state ^ 0xFFFF_FFFF
    }
}

/// Picks the filter (None/Sub/Up/Average/Paeth) with the smallest sum
/// of absolute signed residuals for each row, the usual heuristic.
fn filtered(img: &Image) -> Vec<u8> {
    let stride = img.w * 3;
    let mut out = Vec::with_capacity((stride + 1) * img.h);
    let mut best = vec![0u8; stride];
    let mut cand = vec![0u8; stride];
    for y in 0..img.h {
        let row = &img.px[y * stride..(y + 1) * stride];
        let prev: &[u8] = if y == 0 {
            &[]
        } else {
            &img.px[(y - 1) * stride..y * stride]
        };
        let mut best_kind = 0u8;
        let mut best_score = u64::MAX;
        for kind in 0..5u8 {
            let mut score = 0u64;
            for i in 0..stride {
                let a = if i >= 3 { row[i - 3] } else { 0 };
                let b = if prev.is_empty() { 0 } else { prev[i] };
                let c = if prev.is_empty() || i < 3 {
                    0
                } else {
                    prev[i - 3]
                };
                let pred = match kind {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    _ => paeth(a, b, c),
                };
                let v = row[i].wrapping_sub(pred);
                cand[i] = v;
                score += u64::from((v as i8).unsigned_abs());
            }
            if score < best_score {
                best_score = score;
                best_kind = kind;
                best.copy_from_slice(&cand);
            }
        }
        out.push(best_kind);
        out.extend_from_slice(&best);
    }
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (i32::from(a), i32::from(b), i32::from(c));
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

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x9C];
    out.extend_from_slice(&deflate(data));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += u32::from(x);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    bits: u32,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        BitWriter {
            out: Vec::with_capacity(cap),
            acc: 0,
            bits: 0,
        }
    }
    /// Writes `len` low bits of `value`, LSB first (deflate order for
    /// everything except Huffman codes).
    fn bits(&mut self, value: u32, len: u32) {
        self.acc |= value << self.bits;
        self.bits += len;
        while self.bits >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.bits -= 8;
        }
    }
    /// Writes a Huffman code, which deflate stores MSB first.
    fn code(&mut self, code: u32, len: u32) {
        self.bits(code.reverse_bits() >> (32 - len), len);
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// Canonical Huffman codes from code lengths.
fn canonical(lengths: &[u8]) -> Vec<(u32, u32)> {
    let mut bl_count = [0u32; 16];
    for &l in lengths {
        if l > 0 {
            bl_count[l as usize] += 1;
        }
    }
    let mut next = [0u32; 16];
    let mut code = 0u32;
    for bits in 1..16 {
        code = (code + bl_count[bits - 1]) << 1;
        next[bits] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                (0, 0)
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                (c, u32::from(l))
            }
        })
        .collect()
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

#[allow(clippy::needless_range_loop)]
fn deflate(data: &[u8]) -> Vec<u8> {
    // Fixed Huffman tables (RFC 1951 section 3.2.6).
    let mut lit_lengths = [8u8; 288];
    lit_lengths[144..256].fill(9);
    lit_lengths[256..280].fill(7);
    let lit = canonical(&lit_lengths);
    let dist = canonical(&[5u8; 30]);

    let mut w = BitWriter::new(data.len() / 3 + 64);
    w.bits(1, 1); // BFINAL
    w.bits(1, 2); // BTYPE = fixed Huffman

    // Hash chains over 3-byte sequences.
    const HASH_BITS: u32 = 15;
    const WINDOW: usize = 32768;
    let hash = |i: usize| -> usize {
        let v = u32::from(data[i]) << 16 | u32::from(data[i + 1]) << 8 | u32::from(data[i + 2]);
        ((v.wrapping_mul(0x9E37_79B1)) >> (32 - HASH_BITS)) as usize
    };
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    // Each slot records its absolute owner as well as that owner's predecessor.
    // The owner check rejects a link from a newer position that reused the slot
    // for a different hash chain; the backwards check below also breaks cycles.
    let mut prev = vec![(usize::MAX, usize::MAX); data.len().min(WINDOW)];

    let mut i = 0;
    while i < data.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if i + 3 <= data.len() {
            let h = hash(i);
            let mut cand = head[h];
            let mut newer = i;
            let mut tries = 0;
            while cand < newer && i - cand <= WINDOW && tries < 64 {
                let max = (data.len() - i).min(258);
                let mut len = 0;
                while len < max && data[cand + len] == data[i + len] {
                    len += 1;
                }
                if len >= 3 && len > best_len {
                    best_len = len;
                    best_dist = i - cand;
                    if len >= max {
                        break;
                    }
                }
                newer = cand;
                let link = prev[cand % WINDOW];
                if link.0 != cand {
                    break;
                }
                cand = link.1;
                tries += 1;
            }
            // Search first: i shares its slot with the legal match at i - WINDOW.
            prev[i % WINDOW] = (i, head[h]);
            head[h] = i;
        }
        if best_len >= 3 {
            let sym = LENGTH_BASE
                .iter()
                .rposition(|&b| b <= best_len)
                .unwrap_or(0);
            let (code, len) = lit[257 + sym];
            w.code(code, len);
            if LENGTH_EXTRA[sym] > 0 {
                w.bits((best_len - LENGTH_BASE[sym]) as u32, LENGTH_EXTRA[sym]);
            }
            let dsym = DIST_BASE.iter().rposition(|&b| b <= best_dist).unwrap_or(0);
            let (code, len) = dist[dsym];
            w.code(code, len);
            if DIST_EXTRA[dsym] > 0 {
                w.bits((best_dist - DIST_BASE[dsym]) as u32, DIST_EXTRA[dsym]);
            }
            // The start is already indexed. Insert the remaining hashable
            // positions in order so later matches can start inside this one.
            for j in i + 1..(i + best_len).min(data.len().saturating_sub(2)) {
                let h = hash(j);
                prev[j % WINDOW] = (j, head[h]);
                head[h] = j;
            }
            i += best_len;
        } else {
            let (code, len) = lit[data[i] as usize];
            w.code(code, len);
            i += 1;
        }
    }
    let (code, len) = lit[256];
    w.code(code, len);
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: usize, h: usize, px: Vec<u8>) -> Image {
        Image { w, h, px }
    }

    #[test]
    fn crc32_matches_known_vectors() {
        let mut crc = Crc32::new();
        assert_eq!(crc.finish(), 0);
        crc.update(b"123456789");
        assert_eq!(crc.finish(), 0xCBF4_3926);
        // Split updates give the same result as one update.
        let mut split = Crc32::new();
        split.update(b"1234");
        split.update(b"56789");
        assert_eq!(split.finish(), 0xCBF4_3926);
    }

    #[test]
    fn adler32_matches_known_vectors() {
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        // Longer than one 5552-byte chunk.
        assert_eq!(adler32(&vec![0xFF; 20_000]), adler32(&vec![0xFF; 20_000]));
        assert_ne!(adler32(&vec![0xFF; 20_000]), adler32(&vec![0xFE; 20_000]));
    }

    #[test]
    fn paeth_picks_nearest_predictor() {
        assert_eq!(paeth(10, 20, 5), 20);
        assert_eq!(paeth(100, 50, 60), 100);
        assert_eq!(paeth(0, 0, 0), 0);
        assert_eq!(paeth(255, 255, 0), 255);
        assert_eq!(paeth(30, 90, 80), 30);
    }

    #[test]
    fn zlib_roundtrips_through_inflate() {
        for data in [
            Vec::new(),
            b"a".to_vec(),
            b"hello hello hello hello".to_vec(),
            (0..5000u32).map(|i| (i % 251) as u8).collect(),
            vec![7u8; 100_000],
        ] {
            let packed = zlib(&data);
            assert_eq!(&packed[..2], &[0x78, 0x9C]);
            assert_eq!(
                crate::inflate::zlib_inflate(&packed, data.len()),
                Some(data)
            );
        }
    }

    #[test]
    fn encode_writes_ihdr_and_iend() {
        let png = encode(&img(2, 1, vec![255, 0, 0, 0, 255, 0]));
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 2);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 1);
        assert_eq!(&png[24..29], &[8, 2, 0, 0, 0]);
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
        // The IDAT payload inflates to one filtered row: filter byte
        // plus six pixel bytes.
        let idat_at = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let len = u32::from_be_bytes(png[idat_at - 4..idat_at].try_into().unwrap()) as usize;
        let raw = crate::inflate::zlib_inflate(&png[idat_at + 4..idat_at + 4 + len], 64).unwrap();
        assert_eq!(raw.len(), 7);
        assert!(raw[0] <= 4);
    }

    #[test]
    fn filtered_rows_have_valid_filter_bytes() {
        let px: Vec<u8> = (0..3 * 4 * 3).map(|i| (i * 37 % 256) as u8).collect();
        let out = filtered(&img(4, 3, px));
        assert_eq!(out.len(), 3 * (1 + 12));
        for row in out.as_chunks::<13>().0 {
            assert!(row[0] <= 4);
        }
        // A solid row filters to all zeros after the first pixel.
        let out = filtered(&img(3, 1, vec![9; 9]));
        assert_eq!(&out[1..], &[9, 9, 9, 0, 0, 0, 0, 0, 0]);
    }
}
