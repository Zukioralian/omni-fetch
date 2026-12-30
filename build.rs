use std::collections::HashMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

fn sorted_files(dir: &Path) -> Vec<fs::DirEntry> {
    let mut entries: Vec<fs::DirEntry> = match fs::read_dir(dir) {
        Ok(iter) => iter.flatten().collect(),
        Err(_) => Vec::new(),
    };
    entries.sort_by_key(|e| e.file_name());
    entries
}

fn main() {
    // Android runs the Linux kernel with procfs/sysfs, so most Linux
    // collectors work there unchanged. `linux_like` = Linux or Android;
    // plain `target_os = "linux"` stays for things Android really lacks
    // (btrfs, hwmon lm, desktop session plumbing).
    println!("cargo:rustc-check-cfg=cfg(linux_like)");
    println!("cargo:rustc-check-cfg=cfg(darwin_like)");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "linux" || target_os == "android" {
        println!("cargo:rustc-cfg=linux_like");
    }
    // iOS/iPadOS/tvOS share the Darwin kernel, sysctl and (on iOS)
    // IOKit with macOS, so they reuse the macOS backend folder with
    // per-OS overrides inside it. Jailbroken devices only: a stock
    // device gives a terminal binary no way to run at all.
    if matches!(target_os.as_str(), "macos" | "ios" | "tvos") {
        println!("cargo:rustc-cfg=darwin_like");
    }
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");

    // macOS: embed an Info.plist whose CFBundleIdentifier carries the
    // com.apple. prefix. Since macOS 15.4 mediaremoted only serves
    // now-playing data to entitled or com.apple.*-signed clients, and
    // it derives the client's identity from the code signature, so the
    // embedded identifier and the ad-hoc signing identifier in CI
    // (.github/workflows/ci.yml, macos job) must match. This is the
    // same arrangement fastfetch uses. The plist alone is not enough:
    // ld derives the linker-signed identifier from the output file
    // name, so release archives are re-signed with codesign in CI.
    // A from-source build keeps the embedded plist but stays
    // linker-signed as omni_fetch-<hash>, so --media there needs the
    // media-control/nowplaying-cli fallback or a manual re-sign:
    //   codesign --force --sign - --identifier com.apple.omni-fetch omni-fetch
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>CFBundleIdentifier</key>
    <string>com.apple.omni-fetch</string>
    <key>CFBundleName</key>
    <string>omni-fetch</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>English</string>
    <key>NSBluetoothAlwaysUsageDescription</key>
    <string>For detecting Bluetooth devices</string>
  </dict>
</plist>
"#
        );
        let plist_path = Path::new(&out_dir).join("Info.plist");
        fs::write(&plist_path, plist).expect("failed to write Info.plist");
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist_path.display()
        );
    }

    println!("cargo:rerun-if-changed=omni-fetch.schema.json");
    println!("cargo:rerun-if-changed=src/export/font.bin");
    println!("cargo:rerun-if-changed=src/help.txt");
    println!("cargo:rerun-if-changed=src/completion");
    println!("cargo:rerun-if-changed=src/sample_config.toml");
    println!("cargo:rerun-if-changed=src/modules/content/quotes.txt");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let mut entries: Vec<(u8, String, String)> = Vec::new();

    for (kind_id, kind) in [(0u8, "normal"), (1u8, "mini")] {
        let root = Path::new("assets").join(kind);
        for letter in sorted_files(&root) {
            if !letter.path().is_dir() {
                continue;
            }
            for file in sorted_files(&letter.path()) {
                let path = file.path();
                if path.extension().map(|e| e != "txt").unwrap_or(true) {
                    continue;
                }
                let stem = match path.file_stem() {
                    Some(s) => s.to_string_lossy().to_string(),
                    None => continue,
                };
                let content = fs::read_to_string(&path).expect("failed to read logo file");
                entries.push((kind_id, stem, content));
            }
        }
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // Stems live in their own blob so the binary search / fuzzy scan only
    // pages in stem bytes, never the (much larger) art. Identical art
    // (aliases such as `js`/`javascript`) is stored once in the content
    // blob; index rows for aliases point at the same range.
    let mut stems = String::new();
    let mut blob: Vec<u8> = Vec::new();
    let mut seen: HashMap<&str, (u32, u16)> = HashMap::new();
    // Packed index rows, 7 bytes each: content_off u24 LE,
    // content_len u16 LE, stem_len u8, flags u8 (bit0 = mini).
    // Stem offsets are cumulative stem_len sums (the runtime scan
    // tracks them), and line_count / max_width / has_dollar are
    // recomputed from the inflated art, so none of those need
    // storing: 596 rows x 12 B of tuples become 596 x 7 B.
    let mut index: Vec<u8> = Vec::with_capacity(entries.len() * 7);
    for (kind_id, stem, content) in &entries {
        let stem_len = u8::try_from(stem.len()).expect("logo stem exceeds u8 length");
        stems.push_str(stem);

        let (content_off, content_len) = match seen.get(content.as_str()) {
            Some(&range) => range,
            None => {
                // Per-logo deflate: a u16 raw-length prefix (the
                // inflate limit) plus one zlib stream, so the runtime
                // inflates only the logo it shows. ~359 KiB of art
                // becomes ~91 KiB.
                let raw_len = u16::try_from(content.len()).expect("single logo exceeds u16 length");
                let compressed = compress_zlib(content.as_bytes());
                let off = u32::try_from(blob.len()).expect("logo blob exceeds u32 offsets");
                let len = u16::try_from(compressed.len() + 2)
                    .expect("compressed logo exceeds u16 length");
                blob.extend_from_slice(&raw_len.to_le_bytes());
                blob.extend_from_slice(&compressed);
                seen.insert(content.as_str(), (off, len));
                (off, len)
            }
        };

        assert!(content_off < 1 << 24, "logo blob exceeds u24 offsets");
        index.extend_from_slice(&content_off.to_le_bytes()[..3]);
        index.extend_from_slice(&content_len.to_le_bytes());
        index.push(stem_len);
        index.push(*kind_id);
    }

    fs::write(Path::new(&out_dir).join("logos_blob.z"), &blob).expect("failed to write logo blob");
    fs::write(Path::new(&out_dir).join("logos_index.bin"), &index)
        .expect("failed to write logo index");
    // Same treatment for the two other big embedded blobs: the config
    // schema (only read for --print-config-schema) and the raster
    // export font (only read for PNG/JPG/GIF/BMP/PPM export). Neither
    // is inflated on the default path.
    for (src, dst) in [
        ("omni-fetch.schema.json", "schema.z"),
        ("src/export/font.bin", "font.z"),
    ] {
        let data = fs::read(src).expect("failed to read embedded asset");
        fs::write(Path::new(&out_dir).join(dst), compress_zlib(&data))
            .expect("failed to write compressed asset");
    }
    // Help text + shell completion scripts as one deflated blob:
    // ~14.6 KiB of text sharing one vocabulary compress to ~4.6 KiB,
    // inflated only on --help / --completion. Ranges are in
    // embedded_text::{HELP,BASH,ZSH,FISH,POWERSHELL} order.
    {
        let mut raw: Vec<u8> = Vec::new();
        let mut ranges = String::from("pub static TEXT_RANGES: &[(u32, u32)] = &[");
        for src in [
            "src/help.txt",
            "src/completion/bash.txt",
            "src/completion/zsh.txt",
            "src/completion/fish.txt",
            "src/completion/powershell.txt",
            "src/sample_config.toml",
            "src/modules/content/quotes.txt",
        ] {
            let data = fs::read(src).expect("failed to read embedded text");
            let _ = write!(ranges, "({}, {}),", raw.len(), data.len());
            raw.extend_from_slice(&data);
        }
        ranges.push_str("];\n");
        fs::write(Path::new(&out_dir).join("texts.z"), compress_zlib(&raw))
            .expect("failed to write texts blob");
        let code = format!(
            "pub static TEXT_BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/texts.z\"));\n\
             pub static TEXT_RAW_LEN: usize = {};\n{ranges}",
            raw.len()
        );
        fs::write(Path::new(&out_dir).join("texts_generated.rs"), code)
            .expect("failed to write generated text table");
    }
    fs::write(Path::new(&out_dir).join("logos_stems.txt"), &stems)
        .expect("failed to write logo stems");

    let code = String::from(
        "pub static LOGO_BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/logos_blob.z\"));\n\
         pub static LOGO_STEMS: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/logos_stems.txt\"));\n\
         pub static LOGO_INDEX: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/logos_index.bin\"));\n",
    );
    fs::write(Path::new(&out_dir).join("logos_generated.rs"), code)
        .expect("failed to write generated logo table");
}

// ---------------------------------------------------------------------
// Deflate compressor (build-time only, no dependencies): LZ77 with hash
// chains and lazy matching, then fixed- or dynamic-Huffman encoding,
// whichever is smaller. Embedded assets are compressed per item (each
// logo separately) so the runtime inflates only what it shows.

#[derive(Clone, Copy)]
enum Token {
    Lit(u8),
    Match(u16, u16), // length, distance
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

fn length_symbol(len: usize) -> usize {
    LENGTH_BASE.iter().rposition(|&b| b <= len).unwrap_or(0)
}
fn dist_symbol(dist: usize) -> usize {
    DIST_BASE.iter().rposition(|&b| b <= dist).unwrap_or(0)
}

fn tokenize(data: &[u8]) -> Vec<Token> {
    const HASH_BITS: u32 = 15;
    let hash = |i: usize| -> usize {
        let v = u32::from(data[i]) << 16 | u32::from(data[i + 1]) << 8 | u32::from(data[i + 2]);
        ((v.wrapping_mul(0x9E37_79B1)) >> (32 - HASH_BITS)) as usize
    };
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut prev = vec![usize::MAX; data.len()];
    let insert = |head: &mut Vec<usize>, prev: &mut Vec<usize>, j: usize| {
        if j + 3 <= data.len() {
            let h = hash(j);
            prev[j] = head[h];
            head[h] = j;
        }
    };
    let longest = |head: &[usize], prev: &[usize], i: usize| -> (usize, usize) {
        let (mut best_len, mut best_dist) = (0usize, 0usize);
        if i + 3 > data.len() {
            return (0, 0);
        }
        let max = (data.len() - i).min(258);
        let mut cand = head[hash(i)];
        let mut tries = 0;
        while cand != usize::MAX && i - cand <= 32768 && tries < 128 {
            // Cheap reject: a longer match must match at best_len.
            if best_len == 0 || (best_len < max && data[cand + best_len] == data[i + best_len]) {
                let mut len = 0;
                while len < max && data[cand + len] == data[i + len] {
                    len += 1;
                }
                if len >= 3 && len > best_len {
                    best_len = len;
                    best_dist = i - cand;
                    if len >= max || len >= 128 {
                        break;
                    }
                }
            }
            cand = prev[cand];
            tries += 1;
        }
        (best_len, best_dist)
    };

    let mut tokens = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let (len, dist) = longest(&head, &prev, i);
        if len >= 3 {
            // Lazy matching: one literal now can buy a longer match next.
            if len < 258 && i + 1 < data.len() {
                insert(&mut head, &mut prev, i);
                let (next_len, _) = longest(&head, &prev, i + 1);
                if next_len > len + 1 {
                    tokens.push(Token::Lit(data[i]));
                    i += 1;
                    continue;
                }
                // i already inserted; index the rest of the match.
                for j in i + 1..i + len {
                    insert(&mut head, &mut prev, j);
                }
            } else {
                for j in i..i + len {
                    insert(&mut head, &mut prev, j);
                }
            }
            tokens.push(Token::Match(len as u16, dist as u16));
            i += len;
        } else {
            tokens.push(Token::Lit(data[i]));
            insert(&mut head, &mut prev, i);
            i += 1;
        }
    }
    tokens
}

/// Length-limited Huffman code lengths via package-merge.
fn huffman_lengths(freqs: &[u32], max_len: u8) -> Vec<u8> {
    let n = freqs.len();
    let mut lengths = vec![0u8; n];
    let used: Vec<usize> = (0..n).filter(|&i| freqs[i] > 0).collect();
    if used.is_empty() {
        return lengths;
    }
    if used.len() == 1 {
        lengths[used[0]] = 1;
        return lengths;
    }
    // Package-merge: items are (weight, symbol counts as bitmask-free
    // Vec of symbols); sizes here are tiny (<=288 symbols, depth <=15).
    #[derive(Clone)]
    struct Item {
        weight: u64,
        symbols: Vec<u16>,
    }
    let mut leaves: Vec<Item> = used
        .iter()
        .map(|&i| Item {
            weight: u64::from(freqs[i]),
            symbols: vec![i as u16],
        })
        .collect();
    leaves.sort_by_key(|it| it.weight);
    let mut list = leaves.clone();
    for _ in 1..max_len {
        let mut packaged: Vec<Item> = Vec::new();
        let mut k = 0;
        while k + 1 < list.len() {
            let mut symbols = list[k].symbols.clone();
            symbols.extend_from_slice(&list[k + 1].symbols);
            packaged.push(Item {
                weight: list[k].weight + list[k + 1].weight,
                symbols,
            });
            k += 2;
        }
        // Merge packaged items back with the leaves, by weight.
        let mut merged = Vec::with_capacity(leaves.len() + packaged.len());
        let (mut a, mut b) = (0, 0);
        while a < leaves.len() || b < packaged.len() {
            if b >= packaged.len() || (a < leaves.len() && leaves[a].weight <= packaged[b].weight) {
                merged.push(leaves[a].clone());
                a += 1;
            } else {
                merged.push(packaged[b].clone());
                b += 1;
            }
        }
        list = merged;
    }
    // The first 2*used-2 items give each symbol's code length by count.
    for item in list.iter().take(2 * used.len() - 2) {
        for &sym in &item.symbols {
            lengths[sym as usize] += 1;
        }
    }
    lengths
}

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

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    bits: u32,
}
impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            acc: 0,
            bits: 0,
        }
    }
    fn bits(&mut self, value: u32, len: u32) {
        self.acc |= value << self.bits;
        self.bits += len;
        while self.bits >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.bits -= 8;
        }
    }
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

fn emit_tokens(w: &mut BitWriter, tokens: &[Token], lit: &[(u32, u32)], dist: &[(u32, u32)]) {
    for token in tokens {
        match *token {
            Token::Lit(b) => {
                let (code, len) = lit[b as usize];
                w.code(code, len);
            }
            Token::Match(len, d) => {
                let (len, d) = (len as usize, d as usize);
                let sym = length_symbol(len);
                let (code, clen) = lit[257 + sym];
                w.code(code, clen);
                if LENGTH_EXTRA[sym] > 0 {
                    w.bits((len - LENGTH_BASE[sym]) as u32, LENGTH_EXTRA[sym]);
                }
                let dsym = dist_symbol(d);
                let (code, clen) = dist[dsym];
                w.code(code, clen);
                if DIST_EXTRA[dsym] > 0 {
                    w.bits((d - DIST_BASE[dsym]) as u32, DIST_EXTRA[dsym]);
                }
            }
        }
    }
    let (code, len) = lit[256];
    w.code(code, len);
}

fn deflate_fixed(tokens: &[Token]) -> Vec<u8> {
    let mut lit_lengths = [8u8; 288];
    lit_lengths[144..256].fill(9);
    lit_lengths[256..280].fill(7);
    let lit = canonical(&lit_lengths);
    let dist = canonical(&[5u8; 30]);
    let mut w = BitWriter::new(1024);
    w.bits(1, 1);
    w.bits(1, 2);
    emit_tokens(&mut w, tokens, &lit, &dist);
    w.finish()
}

fn deflate_dynamic(tokens: &[Token]) -> Vec<u8> {
    let mut lit_freq = [0u32; 288];
    let mut dist_freq = [0u32; 30];
    lit_freq[256] = 1;
    for token in tokens {
        match *token {
            Token::Lit(b) => lit_freq[b as usize] += 1,
            Token::Match(len, d) => {
                lit_freq[257 + length_symbol(len as usize)] += 1;
                dist_freq[dist_symbol(d as usize)] += 1;
            }
        }
    }
    // A distance code with no symbols still needs one 1-bit code.
    if dist_freq.iter().all(|&f| f == 0) {
        dist_freq[0] = 1;
    }
    let lit_lengths = huffman_lengths(&lit_freq, 15);
    let dist_lengths = huffman_lengths(&dist_freq, 15);
    let hlit = (257..=288)
        .rev()
        .find(|&n| {
            lit_lengths[..n].iter().any(|&l| l != 0) && (n == 257 || lit_lengths[n - 1] != 0)
        })
        .unwrap_or(257);
    let hdist = (1..=30)
        .rev()
        .find(|&n| n == 1 || dist_lengths[n - 1] != 0)
        .unwrap_or(1);

    // Run-length encode the code lengths (symbols 0..=18).
    let all: Vec<u8> = lit_lengths[..hlit]
        .iter()
        .chain(&dist_lengths[..hdist])
        .copied()
        .collect();
    let mut rle: Vec<(u8, u32, u32)> = Vec::new(); // symbol, extra value, extra bits
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut run = 1;
        while i + run < all.len() && all[i + run] == v {
            run += 1;
        }
        i += run;
        if v == 0 {
            while run >= 11 {
                let take = run.min(138);
                rle.push((18, (take - 11) as u32, 7));
                run -= take;
            }
            if run >= 3 {
                rle.push((17, (run - 3) as u32, 3));
                run = 0;
            }
            for _ in 0..run {
                rle.push((0, 0, 0));
            }
        } else {
            rle.push((v, 0, 0));
            run -= 1;
            while run >= 3 {
                let take = run.min(6);
                rle.push((16, (take - 3) as u32, 2));
                run -= take;
            }
            for _ in 0..run {
                rle.push((v, 0, 0));
            }
        }
    }
    let mut cl_freq = [0u32; 19];
    for &(sym, _, _) in &rle {
        cl_freq[sym as usize] += 1;
    }
    let cl_lengths = huffman_lengths(&cl_freq, 7);
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hclen = (4..=19)
        .rev()
        .find(|&n| n == 4 || cl_lengths[ORDER[n - 1]] != 0)
        .unwrap_or(4);

    let lit = canonical(&lit_lengths);
    let dist = canonical(&dist_lengths);
    let cl = canonical(&cl_lengths);
    let mut w = BitWriter::new(1024);
    w.bits(1, 1);
    w.bits(2, 2);
    w.bits((hlit - 257) as u32, 5);
    w.bits((hdist - 1) as u32, 5);
    w.bits((hclen - 4) as u32, 4);
    for &slot in ORDER.iter().take(hclen) {
        w.bits(u32::from(cl_lengths[slot]), 3);
    }
    for &(sym, extra, extra_bits) in &rle {
        let (code, len) = cl[sym as usize];
        w.code(code, len);
        if extra_bits > 0 {
            w.bits(extra, extra_bits);
        }
    }
    emit_tokens(&mut w, tokens, &lit, &dist);
    w.finish()
}

/// One zlib stream for `data`.
fn compress_zlib(data: &[u8]) -> Vec<u8> {
    let tokens = tokenize(data);
    let fixed = deflate_fixed(&tokens);
    let dynamic = deflate_dynamic(&tokens);
    let body = if dynamic.len() < fixed.len() {
        dynamic
    } else {
        fixed
    };
    let mut out = Vec::with_capacity(body.len() + 6);
    out.extend_from_slice(&[0x78, 0xDA]);
    out.extend_from_slice(&body);
    // Adler-32 trailer.
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}
