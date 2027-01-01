//! Shared zlib inflate (stored, fixed- and dynamic-Huffman deflate
//! blocks), used by the PNG decoder and by the embedded compressed
//! assets (logos, config schema, export font) that `build.rs`
//! deflates per item so only the one shown logo is inflated.

// ------------------------------------------------------------- inflate

/// LSB-first bit reader over a deflate stream.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bitbuf: u32,
    bitcnt: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bitbuf: 0,
            bitcnt: 0,
        }
    }

    fn bits(&mut self, need: u32) -> Option<u32> {
        while self.bitcnt < need {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            self.bitbuf |= (byte as u32) << self.bitcnt;
            self.bitcnt += 8;
        }
        let value = self.bitbuf & ((1u32 << need) - 1);
        self.bitbuf >>= need;
        self.bitcnt -= need;
        Some(value)
    }

    fn align_to_byte(&mut self) {
        let drop = self.bitcnt % 8;
        self.bitbuf >>= drop;
        self.bitcnt -= drop;
    }

    /// Read whole bytes (stored blocks); the reader must be aligned.
    fn read_bytes(&mut self, out: &mut Vec<u8>, count: usize, limit: usize) -> Option<()> {
        if out.len().checked_add(count)? > limit {
            return None;
        }
        for _ in 0..count {
            out.push(self.bits(8)? as u8);
        }
        Some(())
    }
}

/// Canonical Huffman decoder (the `puff.c` counting algorithm).
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    /// Build from per-symbol code lengths. Over-subscribed codes are
    /// rejected; incomplete codes are accepted only in the cases
    /// zlib itself emits (zero symbols, or a single symbol) — any
    /// bit pattern outside the code then fails to decode.
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return None;
            }
            counts[len as usize] += 1;
        }
        if counts[0] as usize == lengths.len() {
            return Some(Self {
                counts,
                symbols: Vec::new(),
            });
        }
        // Check the code is not over-subscribed.
        let mut left: i32 = 1;
        for count in counts.iter().skip(1) {
            left <<= 1;
            left -= *count as i32;
            if left < 0 {
                return None;
            }
        }
        let total = lengths.len() - counts[0] as usize;
        if left > 0 && total != 1 {
            return None; // incomplete code
        }
        // Symbols sorted by (length, symbol), as canonical decoding
        // expects.
        let mut offsets = [0usize; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len] as usize;
        }
        let mut symbols = vec![0u16; total];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize]] = symbol as u16;
                offsets[len as usize] += 1;
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader) -> Option<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=15 {
            code |= reader.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return self.symbols.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Inflate a zlib stream, producing at most `limit` bytes. The
/// Adler-32 trailer is not verified (see module docs).
pub(crate) fn zlib_inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    if data.len() < 2 {
        return None;
    }
    let (cmf, flg) = (data[0] as u32, data[1] as u32);
    if cmf & 0x0F != 8 || (cmf * 256 + flg) % 31 != 0 {
        return None; // not deflate, or bad header check
    }
    if flg & 0x20 != 0 {
        return None; // preset dictionary: not in PNG, unsupported
    }
    let mut reader = BitReader::new(&data[2..]);
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(1 << 20));
    loop {
        let bfinal = reader.bits(1)?;
        match reader.bits(2)? {
            0 => {
                reader.align_to_byte();
                let len = reader.bits(16)? as usize;
                let nlen = reader.bits(16)? as usize;
                if len != (!nlen & 0xFFFF) {
                    return None;
                }
                reader.read_bytes(&mut out, len, limit)?;
            }
            1 => {
                let (lit, dist) = fixed_tables();
                inflate_block(&mut reader, &mut out, limit, &lit, &dist)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_block(&mut reader, &mut out, limit, &lit, &dist)?;
            }
            _ => return None, // reserved block type
        }
        if bfinal == 1 {
            return Some(out);
        }
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit_lengths = [0u8; 288];
    lit_lengths[0..144].fill(8);
    lit_lengths[144..256].fill(9);
    lit_lengths[256..280].fill(7);
    lit_lengths[280..288].fill(8);
    // These tables are valid by construction.
    let lit = Huffman::new(&lit_lengths).expect("fixed literal table");
    // 32 five-bit codes; symbols 30 and 31 exist in the code space
    // but are invalid distances and rejected when used.
    let dist = Huffman::new(&[5u8; 32]).expect("fixed distance table");
    (lit, dist)
}

fn dynamic_tables(reader: &mut BitReader) -> Option<(Huffman, Huffman)> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return None;
    }
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut cl_lengths = [0u8; 19];
    for &slot in ORDER.iter().take(hclen) {
        cl_lengths[slot] = reader.bits(3)? as u8;
    }
    let cl = Huffman::new(&cl_lengths)?;

    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        match cl.decode(reader)? {
            sym @ 0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                // Repeat the previous length 3..=6 times.
                if i == 0 {
                    return None;
                }
                let prev = lengths[i - 1];
                let repeat = 3 + reader.bits(2)? as usize;
                if i + repeat > total {
                    return None;
                }
                lengths[i..i + repeat].fill(prev);
                i += repeat;
            }
            17 => {
                let repeat = 3 + reader.bits(3)? as usize;
                if i + repeat > total {
                    return None;
                }
                i += repeat; // already zero
            }
            18 => {
                let repeat = 11 + reader.bits(7)? as usize;
                if i + repeat > total {
                    return None;
                }
                i += repeat;
            }
            _ => return None,
        }
    }
    if lengths[256] == 0 {
        return None; // no end-of-block code: the block could never end
    }
    let lit = Huffman::new(&lengths[..hlit])?;
    let dist = Huffman::new(&lengths[hlit..])?;
    Some((lit, dist))
}

fn inflate_block(
    reader: &mut BitReader,
    out: &mut Vec<u8>,
    limit: usize,
    lit: &Huffman,
    dist: &Huffman,
) -> Option<()> {
    loop {
        match lit.decode(reader)? {
            sym @ 0..=255 => {
                if out.len() >= limit {
                    return None;
                }
                out.push(sym as u8);
            }
            256 => return Some(()),
            sym @ 257..=285 => {
                let li = (sym - 257) as usize;
                let length = LENGTH_BASE[li] as usize + reader.bits(LENGTH_EXTRA[li])? as usize;
                let dsym = dist.decode(reader)? as usize;
                if dsym >= 30 {
                    return None;
                }
                let distance = DIST_BASE[dsym] as usize + reader.bits(DIST_EXTRA[dsym])? as usize;
                if distance > out.len() || out.len() + length > limit {
                    return None;
                }
                // Byte-by-byte: matches may overlap their own output.
                let start = out.len() - distance;
                for k in 0..length {
                    let byte = out[start + k];
                    out.push(byte);
                }
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::zlib_inflate;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn empty_stream() {
        assert_eq!(zlib_inflate(&unhex("789c030000000001"), 16), Some(vec![]));
        assert_eq!(zlib_inflate(&unhex("789c030000000001"), 0), Some(vec![]));
    }

    #[test]
    fn stored_block() {
        let data = unhex("7801011400ebff73746f72656420626c6f636b207061796c6f6164523e07c7");
        assert_eq!(
            zlib_inflate(&data, 1024).as_deref(),
            Some(b"stored block payload".as_slice())
        );
    }

    #[test]
    fn fixed_huffman_block() {
        let data = unhex("78014b4c4a4ec48d00b20c0b7d");
        assert_eq!(
            zlib_inflate(&data, 1024).as_deref(),
            Some(b"abcabcabcabcabcabcabcabcabcabc".as_slice())
        );
    }

    #[test]
    fn dynamic_huffman_block() {
        let data = unhex(
            "78da6360646266616563e7e0e4e2e6e1e5e31710141216111513979094929691\
             95935750545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1\
             b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e89\
             8d8b4f484c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e292d2bafa8acaaaea9\
             adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec\
             3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddf\
             b173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b\
             57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0\
             f1d3e72f5fbf7dfff1f3d7ef3f7ffffd6718f5ffa8ff47b0ff01e4c9fe10",
        );
        let expected: Vec<u8> = (0..4).flat_map(|_| 0u8..=255).collect();
        assert_eq!(zlib_inflate(&data, 4096), Some(expected));
    }

    #[test]
    fn overlapping_match_repeats() {
        let data = unhex("78da63601805a360140c77000003e80001");
        assert_eq!(zlib_inflate(&data, 1000), Some(vec![0u8; 1000]));
        // One byte under the limit is a hard failure, not a truncation.
        assert_eq!(zlib_inflate(&data, 999), None);
    }

    #[test]
    fn limit_is_enforced() {
        let data = unhex("789ccb48cdc9c957c84090003a2e067d");
        assert_eq!(
            zlib_inflate(&data, 17).as_deref(),
            Some(b"hello hello hello".as_slice())
        );
        assert_eq!(zlib_inflate(&data, 16), None);
        assert_eq!(zlib_inflate(&data, 0), None);
    }

    #[test]
    fn rejects_bad_headers() {
        assert_eq!(zlib_inflate(&[], 16), None);
        assert_eq!(zlib_inflate(&[0x78], 16), None);
        // Header check bits wrong.
        assert_eq!(zlib_inflate(&[0x78, 0x9d, 3, 0], 16), None);
        // Compression method is not deflate.
        assert_eq!(zlib_inflate(&[0x79, 0x18, 3, 0], 16), None);
        // Preset dictionary flag set (0x78bb passes the check bits).
        assert_eq!(zlib_inflate(&[0x78, 0xbb, 3, 0], 16), None);
    }

    #[test]
    fn rejects_truncated_and_reserved() {
        let data = unhex("789ccb48cdc9c957c84090003a2e067d");
        for cut in 2..data.len() - 4 {
            assert_eq!(zlib_inflate(&data[..cut], 1024), None, "cut {cut}");
        }
        // BFINAL=1, BTYPE=3 (reserved): first deflate byte 0b111.
        assert_eq!(zlib_inflate(&[0x78, 0x9c, 0b111], 16), None);
    }

    #[test]
    fn rejects_stored_length_mismatch() {
        // Stored block, LEN=1 but NLEN is not the complement.
        let data = [0x78, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, b'x'];
        assert_eq!(zlib_inflate(&data, 16), None);
        // Stored block claiming more than the limit.
        let data = unhex("7801011400ebff73746f72656420626c6f636b207061796c6f6164523e07c7");
        assert_eq!(zlib_inflate(&data, 19), None);
    }

    #[test]
    fn adler_trailer_is_not_verified() {
        // Documented behaviour: a wrong Adler-32 still inflates.
        let mut data = unhex("789ccb48cdc9c957c84090003a2e067d");
        let last = data.len() - 1;
        data[last] ^= 0xFF;
        assert_eq!(
            zlib_inflate(&data, 1024).as_deref(),
            Some(b"hello hello hello".as_slice())
        );
    }
}
