// mode_t/time_t are narrower on 32-bit Android; the casts below
// are no-ops on 64-bit targets.
#![allow(clippy::unnecessary_cast)]

use crate::utils::{FastMap, FastMapExt as _};
use std::fs;
use std::fs::File;
use std::io::Read;

// Verify the candidate starts in `mask` (bit j = start `base + j`)
// against the full needle, counting non-overlapping matches. `*next`
// is the first start not covered by this mask; a match reaching or
// crossing it moves `*next` to the match end and stops the drain, so
// the caller rescans from there and no candidate is lost or counted
// twice. Matches ending inside the mask clear the candidates they
// overlap. Requires `*next - base <= 64` so `end - base` fits the mask
// shift whenever `end < *next`.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn drain_mask<const N: usize>(
    bytes: &[u8],
    needle: &[u8; N],
    base: usize,
    mut mask: u64,
    next: &mut usize,
    count: &mut usize,
) {
    while mask != 0 {
        let i = base + mask.trailing_zeros() as usize;
        mask &= mask - 1;
        if bytes[i..].starts_with(needle) {
            *count += 1;
            let end = i + N;
            if end >= *next {
                *next = end;
                break;
            }
            mask &= u64::MAX << (end - base);
        }
    }
}

// Fast path for markers whose two anchors are the same byte ("ll" in
// "installed"). One 32-byte compare yields both lanes: `mask & (mask >> 1)`
// selects starts where byte i and i+1 are the anchor, so we load each chunk
// once instead of once per anchor.
//
// The compare loops are inline asm unrolled by four chunks (124 starts):
// a single-chunk loop is bound by the load -> compare -> movemask latency
// chain (~10 cycles per 32 starts), and the intrinsics version measured
// 113 us over an 885 KiB dpkg status versus 49 us for asm x2. Scratch
// registers are named explicitly with clobber declarations: discarded
// `out(ymm_reg) _` operands may share a register with each other or with
// the key operand, which silently corrupts the mask.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scan_same_adjacent_avx2<const N: usize>(
    bytes: &[u8],
    needle: &[u8; N],
    anchor: usize,
    count: &mut usize,
) -> usize {
    use core::arch::x86_64::*;
    let starts = bytes.len().saturating_sub(N - 1);
    let mut next = 0usize;
    let key = _mm256_set1_epi8(needle[anchor] as i8);
    // Four chunks at +0/+31/+62/+93 (each covers 31 starts). The loads
    // stay in bounds while `next + 124 <= starts`: the last load ends at
    // next + anchor + 125 and anchor <= N - 2 for an adjacent pair.
    while next + 124 <= starts {
        let base = next;
        let (m0, m1, m2, m3): (u32, u32, u32, u32);
        unsafe {
            core::arch::asm!(
                "vmovdqu ymm0, [{p}]",
                "vmovdqu ymm1, [{p} + 31]",
                "vmovdqu ymm2, [{p} + 62]",
                "vmovdqu ymm3, [{p} + 93]",
                "vpcmpeqb ymm0, ymm0, {k}",
                "vpcmpeqb ymm1, ymm1, {k}",
                "vpcmpeqb ymm2, ymm2, {k}",
                "vpcmpeqb ymm3, ymm3, {k}",
                "vpmovmskb {m0:e}, ymm0",
                "vpmovmskb {m1:e}, ymm1",
                "vpmovmskb {m2:e}, ymm2",
                "vpmovmskb {m3:e}, ymm3",
                p = in(reg) bytes.as_ptr().add(base + anchor),
                k = in(ymm_reg) key,
                out("ymm0") _, out("ymm1") _, out("ymm2") _, out("ymm3") _,
                m0 = lateout(reg) m0, m1 = lateout(reg) m1,
                m2 = lateout(reg) m2, m3 = lateout(reg) m3,
                options(pure, readonly, nostack)
            );
        }
        // Drain in order; a match crossing a chunk bound moves `next`
        // past it, the remaining masks are dropped and the outer loop
        // rescans from the match end.
        next = base + 31;
        drain_mask(
            bytes,
            needle,
            base,
            (m0 & (m0 >> 1) & 0x7FFF_FFFF) as u64,
            &mut next,
            count,
        );
        if next == base + 31 {
            next = base + 62;
            drain_mask(
                bytes,
                needle,
                base + 31,
                (m1 & (m1 >> 1) & 0x7FFF_FFFF) as u64,
                &mut next,
                count,
            );
        }
        if next == base + 62 {
            next = base + 93;
            drain_mask(
                bytes,
                needle,
                base + 62,
                (m2 & (m2 >> 1) & 0x7FFF_FFFF) as u64,
                &mut next,
                count,
            );
        }
        if next == base + 93 {
            next = base + 124;
            drain_mask(
                bytes,
                needle,
                base + 93,
                (m3 & (m3 >> 1) & 0x7FFF_FFFF) as u64,
                &mut next,
                count,
            );
        }
        if next >= starts {
            return next;
        }
    }
    while next + anchor + 32 <= bytes.len() && next < starts {
        let base = next;
        let mask: u32;
        unsafe {
            core::arch::asm!(
                "vmovdqu ymm0, [{p}]",
                "vpcmpeqb ymm0, ymm0, {k}",
                "vpmovmskb {mask:e}, ymm0",
                p = in(reg) bytes.as_ptr().add(base + anchor),
                k = in(ymm_reg) key,
                out("ymm0") _,
                mask = lateout(reg) mask,
                options(pure, readonly, nostack)
            );
        }
        let mut hits = mask & (mask >> 1);
        let limit = (starts - base).min(31);
        if limit < 31 {
            hits &= (1u32 << limit) - 1;
        }
        next = base + 31;
        drain_mask(bytes, needle, base, hits as u64, &mut next, count);
    }
    while next < starts {
        if bytes[next..].starts_with(needle) {
            *count += 1;
            next += N;
        } else {
            next += 1;
        }
    }
    next
}

#[cfg(target_arch = "x86_64")]
fn scan_same_adjacent<const N: usize>(
    bytes: &[u8],
    needle: &[u8; N],
    anchor: usize,
    count: &mut usize,
    avx2: bool,
) -> usize {
    if avx2 {
        return unsafe { scan_same_adjacent_avx2(bytes, needle, anchor, count) };
    }
    use core::arch::x86_64::*;

    let starts = bytes.len().saturating_sub(N - 1);
    let mut next = 0usize;
    #[cfg(target_feature = "avx2")]
    let key = unsafe { _mm256_set1_epi8(needle[anchor] as i8) };
    #[cfg(not(target_feature = "avx2"))]
    let key = unsafe { _mm_set1_epi8(needle[anchor] as i8) };

    while next + anchor + 32 <= bytes.len() && next < starts {
        let base = next;
        let p = unsafe { bytes.as_ptr().add(base + anchor) };
        #[cfg(target_feature = "avx2")]
        let mask = unsafe {
            let c = _mm256_loadu_si256(p as *const __m256i);
            _mm256_movemask_epi8(_mm256_cmpeq_epi8(c, key)) as u32
        };
        #[cfg(not(target_feature = "avx2"))]
        let mask = unsafe {
            let c0 = _mm_loadu_si128(p as *const __m128i);
            let c1 = _mm_loadu_si128(p.add(16) as *const __m128i);
            (_mm_movemask_epi8(_mm_cmpeq_epi8(c0, key)) as u32)
                | ((_mm_movemask_epi8(_mm_cmpeq_epi8(c1, key)) as u32) << 16)
        };
        // Bit 31 has no following byte in this chunk, so it is naturally
        // dropped; the next iteration starts at +31 and covers it.
        let mut hits = mask & (mask >> 1);
        let limit = (starts - base).min(31);
        if limit < 31 {
            hits &= (1u32 << limit) - 1;
        }
        next = base + 31;
        while hits != 0 {
            let i = base + hits.trailing_zeros() as usize;
            hits &= hits - 1;
            if bytes[i..].starts_with(needle) {
                *count += 1;
                let end = i + N;
                if end > next {
                    next = end;
                    break;
                }
                hits &= u32::MAX << (end - base);
            }
        }
    }

    while next < starts {
        if bytes[next..].starts_with(needle) {
            *count += 1;
            next += N;
        } else {
            next += 1;
        }
    }
    next
}

// Return the next start position to examine, including when a match consumes
// part of the suffix that must otherwise carry over to the next read.
//
// Inline asm unrolled by four chunks (128 starts), for the same latency
// reason as `scan_same_adjacent_avx2`: over an 885 KiB dpkg status the
// single-chunk intrinsics loop measured 92 us, asm x2 42 us, asm x4
// 37 us (anchors [18, 19]; intrinsics unrolled x2 still took 59 us, the
// compiler rematerializes broadcasts and register moves the asm avoids).
// AVX-512BW asm (64 starts, kmov) measured 54-60 us on the same file, so
// it is not used: this CPU double-pumps 512-bit ops and the mask
// round-trip through k registers costs more than the wider compare saves.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scan_avx2<const N: usize>(
    bytes: &[u8],
    needle: &[u8; N],
    anchors: [usize; 2],
    count: &mut usize,
) -> usize {
    use core::arch::x86_64::*;
    let [a, b] = anchors;
    let starts = bytes.len().saturating_sub(N - 1);
    let mut next = 0usize;
    let key_a = _mm256_set1_epi8(needle[a] as i8);
    let key_b = _mm256_set1_epi8(needle[b] as i8);
    while starts - next >= 128 {
        let base = next;
        let (m0, m1, m2, m3): (u32, u32, u32, u32);
        unsafe {
            core::arch::asm!(
                "vmovdqu ymm0, [{pa}]",
                "vmovdqu ymm1, [{pb}]",
                "vmovdqu ymm2, [{pa} + 32]",
                "vmovdqu ymm3, [{pb} + 32]",
                "vmovdqu ymm4, [{pa} + 64]",
                "vmovdqu ymm5, [{pb} + 64]",
                "vmovdqu ymm6, [{pa} + 96]",
                "vmovdqu ymm7, [{pb} + 96]",
                "vpcmpeqb ymm0, ymm0, {ka}",
                "vpcmpeqb ymm1, ymm1, {kb}",
                "vpcmpeqb ymm2, ymm2, {ka}",
                "vpcmpeqb ymm3, ymm3, {kb}",
                "vpcmpeqb ymm4, ymm4, {ka}",
                "vpcmpeqb ymm5, ymm5, {kb}",
                "vpcmpeqb ymm6, ymm6, {ka}",
                "vpcmpeqb ymm7, ymm7, {kb}",
                "vpand ymm0, ymm0, ymm1",
                "vpand ymm2, ymm2, ymm3",
                "vpand ymm4, ymm4, ymm5",
                "vpand ymm6, ymm6, ymm7",
                "vpmovmskb {m0:e}, ymm0",
                "vpmovmskb {m1:e}, ymm2",
                "vpmovmskb {m2:e}, ymm4",
                "vpmovmskb {m3:e}, ymm6",
                pa = in(reg) bytes.as_ptr().add(base + a),
                pb = in(reg) bytes.as_ptr().add(base + b),
                ka = in(ymm_reg) key_a,
                kb = in(ymm_reg) key_b,
                out("ymm0") _, out("ymm1") _, out("ymm2") _, out("ymm3") _,
                out("ymm4") _, out("ymm5") _, out("ymm6") _, out("ymm7") _,
                m0 = lateout(reg) m0, m1 = lateout(reg) m1,
                m2 = lateout(reg) m2, m3 = lateout(reg) m3,
                options(pure, readonly, nostack)
            );
        }
        // Two 64-start halves drained in order (see the same-adjacent
        // scan for the crossing-match rule).
        next = base + 64;
        drain_mask(
            bytes,
            needle,
            base,
            (m0 as u64) | ((m1 as u64) << 32),
            &mut next,
            count,
        );
        if next == base + 64 {
            next = base + 128;
            drain_mask(
                bytes,
                needle,
                base + 64,
                (m2 as u64) | ((m3 as u64) << 32),
                &mut next,
                count,
            );
        }
        if next >= starts {
            return next;
        }
    }
    while starts - next >= 32 {
        let base = next;
        let mask: u32;
        unsafe {
            core::arch::asm!(
                "vmovdqu ymm0, [{pa}]",
                "vmovdqu ymm1, [{pb}]",
                "vpcmpeqb ymm0, ymm0, {ka}",
                "vpcmpeqb ymm1, ymm1, {kb}",
                "vpand ymm0, ymm0, ymm1",
                "vpmovmskb {mask:e}, ymm0",
                pa = in(reg) bytes.as_ptr().add(base + a),
                pb = in(reg) bytes.as_ptr().add(base + b),
                ka = in(ymm_reg) key_a,
                kb = in(ymm_reg) key_b,
                out("ymm0") _, out("ymm1") _,
                mask = lateout(reg) mask,
                options(pure, readonly, nostack)
            );
        }
        next = base + 32;
        drain_mask(bytes, needle, base, mask as u64, &mut next, count);
        if next >= starts {
            return next;
        }
    }
    while next < starts {
        if bytes[next..].starts_with(needle) {
            *count += 1;
            next += N;
        } else {
            next += 1;
        }
    }
    next
}

fn scan<const N: usize>(
    bytes: &[u8],
    needle: &[u8; N],
    _anchors: [usize; 2],
    count: &mut usize,
    avx2: bool,
) -> usize {
    #[cfg(not(target_arch = "x86_64"))]
    let _ = avx2;
    #[cfg(target_arch = "x86_64")]
    {
        let [a, b] = _anchors;
        if b == a + 1 && needle[a] == needle[b] {
            return scan_same_adjacent(bytes, needle, a, count, avx2);
        }
        if avx2 {
            return unsafe { scan_avx2(bytes, needle, _anchors, count) };
        }
    }

    let starts = bytes.len().saturating_sub(N - 1);
    let mut next = 0;

    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::_mm_set1_epi8;
        // SSE2 is baseline on x86-64. Check 32 starts with two adjacent
        // 16-lane checks; the last complete marker bounds both loads.
        let [a, b] = _anchors;
        let (key_a, key_b) = unsafe {
            (
                _mm_set1_epi8(needle[a] as i8),
                _mm_set1_epi8(needle[b] as i8),
            )
        };
        while starts - next >= 32 {
            // Scratch registers are named explicitly: discarded
            // `out(...) _` operands may be allocated the same register
            // as each other, which would corrupt the combined mask.
            let (low, high): (u32, u32);
            unsafe {
                core::arch::asm!(
                    "movdqu xmm0, [{ptr_a}]",
                    "movdqu xmm1, [{ptr_b}]",
                    "pcmpeqb xmm0, {key_a}",
                    "pcmpeqb xmm1, {key_b}",
                    "pand xmm0, xmm1",
                    "pmovmskb {low:e}, xmm0",
                    "movdqu xmm0, [{ptr_a} + 16]",
                    "movdqu xmm1, [{ptr_b} + 16]",
                    "pcmpeqb xmm0, {key_a}",
                    "pcmpeqb xmm1, {key_b}",
                    "pand xmm0, xmm1",
                    "pmovmskb {high:e}, xmm0",
                    ptr_a = in(reg) bytes.as_ptr().add(next + a),
                    ptr_b = in(reg) bytes.as_ptr().add(next + b),
                    key_a = in(xmm_reg) key_a,
                    key_b = in(xmm_reg) key_b,
                    out("xmm0") _, out("xmm1") _,
                    low = lateout(reg) low,
                    high = lateout(reg) high,
                    options(pure, readonly, nostack)
                );
            }
            let mut mask = low | (high << 16);
            let base = next;
            next += 32;
            while mask != 0 {
                let i = base + mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if bytes[i..].starts_with(needle) {
                    *count += 1;
                    let end = i + N;
                    if end >= next {
                        next = end;
                        break;
                    }
                    mask &= u32::MAX << (end - base);
                }
            }
            if next >= starts {
                return next;
            }
        }
    }

    while next < starts {
        if bytes[next..].starts_with(needle) {
            *count += 1;
            next += N;
        } else {
            next += 1;
        }
    }
    next
}

fn count_records<const N: usize>(
    mut reader: impl Read,
    needle: &[u8; N],
    anchors: [usize; 2],
) -> usize {
    // Detect AVX2 once per file instead of once per 64 KiB chunk.
    #[cfg(target_arch = "x86_64")]
    let avx2 = is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;
    const BUF_LEN: usize = 64 * 1024;
    // A pathological database file must not scan forever; real
    // dpkg/apk status files are single-digit MiB.
    const MAX_SCAN_BYTES: u64 = 128 * 1024 * 1024;
    let mut raw = std::mem::MaybeUninit::<[u8; BUF_LEN]>::uninit();
    let buf = unsafe { std::slice::from_raw_parts_mut(raw.as_mut_ptr() as *mut u8, BUF_LEN) };
    // Seed a virtual newline so line-anchored needles also match a
    // record at the very start of the file (first dpkg/apk/opkg
    // entry), not only after a preceding record.
    let mut carry = if needle.len() > 1 && needle.first() == Some(&b'\n') {
        buf[0] = b'\n';
        1
    } else {
        0
    };
    let mut count = 0;
    let mut scanned = 0u64;
    loop {
        match reader.read(&mut buf[carry..]) {
            Ok(0) => break,
            Ok(n) => {
                scanned += n as u64;
                if scanned > MAX_SCAN_BYTES {
                    return 0;
                }
                let valid = carry + n;
                let consumed = scan(&buf[..valid], needle, anchors, &mut count, avx2);
                carry = valid - consumed;
                buf.copy_within(consumed..valid, 0);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    count
}

/// Open a package database file without ever blocking on a FIFO
/// and only when it is a regular file.
fn open_regular(path: &[u8]) -> Option<File> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(std::ffi::OsStr::from_bytes(path))
        .ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

fn count_records_path<const N: usize>(path: &str, needle: &[u8; N], anchors: [usize; 2]) -> usize {
    open_regular(path.as_bytes())
        .map(|f| count_records(f, needle, anchors))
        .unwrap_or(0)
}

/// Count subdirectories of an open directory fd via getdents64
/// `d_type` (DT_UNKNOWN falls back to fstatat without following
/// links, matching `DirEntry::file_type().is_dir()`).
fn count_dirs_fd(dirfd: i32) -> usize {
    let mut count = 0usize;
    crate::utils::scan_dir_fd_typed_while(dirfd, |name, fd, d_type| {
        if crate::utils::entry_is_dir(fd, name, d_type) {
            count += 1;
        }
        true
    });
    count
}

fn count_dirs(path: &[u8]) -> usize {
    match crate::utils::open_dir_bytes(path) {
        Some(fd) => {
            let count = count_dirs_fd(fd);
            crate::utils::close_fd(fd);
            count
        }
        None => 0,
    }
}

/// Flatpak counting with a dirfd chain (base -> app|runtime -> id ->
/// arch -> branch) instead of PathBuf joins at every level. Counting
/// semantics are unchanged: an id counts once when some arch/branch
/// has an `active` entry; `.Locale`/`.Debug`/`.Sources`/`.Docs`
/// ids are skipped, as are non-directories at the id and arch levels.
fn count_flatpak_dir(base_fd: i32, seen: &mut Vec<Vec<u8>>) -> usize {
    let mut total = 0;
    for kind in [b"app".as_slice(), b"runtime"] {
        crate::utils::scan_dir_at_typed(base_fd, kind, |entry, kind_fd, d_type| {
            if entry.ends_with(b".Locale")
                || entry.ends_with(b".Debug")
                || entry.ends_with(b".Sources")
                || entry.ends_with(b".Docs")
            {
                return;
            }
            if !crate::utils::entry_is_dir(kind_fd, entry, d_type) {
                return;
            }
            // Same app installed in both system and user scopes
            // counts once.
            if seen.iter().any(|id| id == entry) {
                return;
            }
            // Fast path: the overwhelmingly common layout is
            // <id>/<host-arch>/<stable|master|beta>/active. One
            // faccessat replaces opening and scanning the arch and
            // branch directories; a miss falls through to the full
            // walk below, so semantics are unchanged.
            #[cfg(target_arch = "x86_64")]
            const ARCH: &[u8] = b"x86_64";
            #[cfg(target_arch = "aarch64")]
            const ARCH: &[u8] = b"aarch64";
            #[cfg(target_arch = "arm")]
            const ARCH: &[u8] = b"arm";
            #[cfg(target_arch = "x86")]
            const ARCH: &[u8] = b"i386";
            #[cfg(not(any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86"
            )))]
            const ARCH: &[u8] = b"";
            if !ARCH.is_empty() {
                for branch in [b"stable".as_slice(), b"master", b"beta"] {
                    let mut rel = [0u8; 512];
                    let rel_len = entry.len() + 1 + ARCH.len() + 1 + branch.len() + 7;
                    let exists = if rel_len < rel.len() {
                        let mut at = 0;
                        for part in [entry, b"/".as_slice(), ARCH, b"/", branch, b"/active"] {
                            rel[at..at + part.len()].copy_from_slice(part);
                            at += part.len();
                        }
                        crate::utils::exists_at(kind_fd, &rel[..rel_len], b"")
                    } else {
                        let mut v = Vec::with_capacity(rel_len);
                        for part in [entry, b"/".as_slice(), ARCH, b"/", branch, b"/active"] {
                            v.extend_from_slice(part);
                        }
                        crate::utils::exists_at(kind_fd, &v, b"")
                    };
                    if exists {
                        seen.push(entry.to_vec());
                        total += 1;
                        return;
                    }
                }
            }
            let mut found = false;
            crate::utils::scan_dir_at_typed_while(kind_fd, entry, |arch, entry_fd, arch_type| {
                if !crate::utils::entry_is_dir(entry_fd, arch, arch_type) {
                    return true;
                }
                crate::utils::scan_dir_at_while(entry_fd, arch, |branch, arch_fd| {
                    // branch/active existence (follows links, as
                    // Path::exists did); branch itself is not
                    // type-checked, as before.
                    let mut rel = [0u8; 512];
                    let rel_len = branch.len() + 7;
                    let exists = if rel_len < rel.len() {
                        rel[..branch.len()].copy_from_slice(branch);
                        rel[branch.len()..rel_len].copy_from_slice(b"/active");
                        crate::utils::exists_at(arch_fd, &rel[..rel_len], b"")
                    } else {
                        let mut v = branch.to_vec();
                        v.extend_from_slice(b"/active");
                        crate::utils::exists_at(arch_fd, &v, b"")
                    };
                    if exists {
                        found = true;
                        return false;
                    }
                    true
                });
                !found
            });
            if found {
                seen.push(entry.to_vec());
                total += 1;
            }
        });
    }
    total
}

fn count_flatpak_at(base: &[u8], seen: &mut Vec<Vec<u8>>) -> usize {
    match crate::utils::open_dir_bytes(base) {
        Some(fd) => {
            let count = count_flatpak_dir(fd, seen);
            crate::utils::close_fd(fd);
            count
        }
        None => 0,
    }
}

/// Byte scan for `DBPath` in pacman.conf content. Mirrors the old
/// line-based parse: trimmed lines, `#` comments skipped, first
/// `DBPath = <value>` with a non-empty value wins.
fn pacman_db_path_from_conf(conf: &[u8]) -> Option<Vec<u8>> {
    for raw_line in conf.split(|&b| b == b'\n') {
        let line = trim_ascii(raw_line);
        if line.starts_with(b"#") {
            continue;
        }
        if let Some(rest) = line.strip_prefix(b"DBPath")
            && let Some(eq) = rest.iter().position(|&b| b == b'=')
        {
            let val = trim_ascii(&rest[eq + 1..]);
            if !val.is_empty() {
                // PathBuf::from(val).join("local")
                let mut path = val.to_vec();
                if !path.ends_with(b"/") {
                    path.push(b'/');
                }
                path.extend_from_slice(b"local");
                return Some(path);
            }
        }
    }
    None
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let stop = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &bytes[start..stop]
}

fn pacman_db_path() -> Vec<u8> {
    // Stack buffer first; heap fallback only for oversized configs.
    // Invalid UTF-8 keeps the old read_to_string failure semantics
    // (fall through to the default path).
    let mut buf = [0u8; 8192];
    let parsed = match crate::utils::read_file_bytes(b"/etc/pacman.conf", &mut buf) {
        Some(n) if n < buf.len() => {
            if std::str::from_utf8(&buf[..n]).is_ok() {
                pacman_db_path_from_conf(&buf[..n])
            } else {
                None
            }
        }
        Some(_) => crate::utils::read_to_string("/etc/pacman.conf")
            .and_then(|conf| pacman_db_path_from_conf(conf.as_bytes())),
        None => None,
    };
    parsed.unwrap_or_else(|| b"/var/lib/pacman/local".to_vec())
}

fn append_count(display: &mut String, total: &mut usize, count: usize, manager: &str) {
    use std::fmt::Write;

    *total = total.saturating_add(count);
    if !display.is_empty() {
        display.push_str(", ");
    }
    write!(display, "{count} ({manager})").unwrap();
}

// ---------------------------------------------------------------------------
// Additional package managers (methods follow fastfetch's packages_linux.c;
// cargo/pipx are not in fastfetch and use their own on-disk databases).
// Every absent manager costs a single failed open/scan: no subprocesses, no
// extra stat calls beyond the directory scan itself.
// ---------------------------------------------------------------------------

fn join_path(base: &[u8], suffix: &[u8]) -> Vec<u8> {
    let mut path = Vec::with_capacity(base.len() + suffix.len() + 1);
    path.extend_from_slice(base);
    if !path.is_empty() && !path.ends_with(b"/") && !suffix.starts_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(suffix);
    path
}

fn home_dir() -> Option<&'static [u8]> {
    crate::utils::env_bytes(c"HOME").filter(|home| !home.is_empty())
}

fn env_nonempty(name: &std::ffi::CStr) -> Option<&'static [u8]> {
    crate::utils::env_bytes(name).filter(|value| !value.is_empty())
}

/// Path-valued environment variables are only honoured when
/// absolute: a relative value would resolve inside the current
/// directory, letting an untrusted checkout supply package data.
fn env_absolute(name: &std::ffi::CStr) -> Option<&'static [u8]> {
    crate::utils::env_bytes(name).filter(|value| value.first() == Some(&b'/'))
}

/// Read a whole (small) database/manifest file, refusing anything over
/// `max` bytes so a pathological file cannot stall the module.
fn read_path_vec(path: &[u8], max: usize) -> Option<Vec<u8>> {
    let file = open_regular(path)?;
    let mut buf = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > max { None } else { Some(buf) }
}

/// fastfetch `getNumElements` semantics: dot entries are skipped, symlinks
/// are followed (only for DT_LNK/DT_UNKNOWN; the common DT_DIR/DT_REG path
/// needs no stat at all).
fn entry_matches(dirfd: i32, name: &[u8], d_type: u8, want_dir: bool) -> bool {
    match d_type {
        libc::DT_DIR => want_dir,
        libc::DT_REG => !want_dir,
        libc::DT_LNK | libc::DT_UNKNOWN => {
            let mut path = [0u8; 512];
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let rc = if name.len() < path.len() {
                path[..name.len()].copy_from_slice(name);
                unsafe { libc::fstatat(dirfd, path.as_ptr() as *const libc::c_char, &mut st, 0) }
            } else {
                match std::ffi::CString::new(name) {
                    Ok(c) => unsafe { libc::fstatat(dirfd, c.as_ptr(), &mut st, 0) },
                    Err(_) => return false,
                }
            };
            if rc != 0 {
                return false;
            }
            let kind = st.st_mode as u32 & libc::S_IFMT as u32;
            kind == if want_dir {
                libc::S_IFDIR as u32
            } else {
                libc::S_IFREG as u32
            }
        }
        _ => false,
    }
}

fn count_entries_fd(dirfd: i32, want_dir: bool) -> usize {
    let mut count = 0usize;
    crate::utils::scan_dir_fd_typed_while(dirfd, |name, fd, d_type| {
        if !name.starts_with(b".") && entry_matches(fd, name, d_type, want_dir) {
            count += 1;
        }
        true
    });
    count
}

/// `None` when the directory cannot be opened (manager absent), so callers
/// with fallback locations can tell "missing" from "installed but empty".
fn count_entries_opt(path: &[u8], want_dir: bool) -> Option<usize> {
    let fd = crate::utils::open_dir_bytes(path)?;
    let count = count_entries_fd(fd, want_dir);
    crate::utils::close_fd(fd);
    Some(count)
}

fn count_pkg_dirs(path: &[u8]) -> usize {
    count_entries_opt(path, true).unwrap_or(0)
}

fn count_pkg_files(path: &[u8]) -> usize {
    count_entries_opt(path, false).unwrap_or(0)
}

/// Whether `<dirfd>/<name><suffix>` is a regular file (links followed).
fn file_exists_at(dirfd: i32, name: &[u8], suffix: &[u8]) -> bool {
    let total = name.len() + suffix.len();
    let mut path = [0u8; 512];
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = if total < path.len() {
        path[..name.len()].copy_from_slice(name);
        path[name.len()..total].copy_from_slice(suffix);
        unsafe { libc::fstatat(dirfd, path.as_ptr() as *const libc::c_char, &mut st, 0) }
    } else {
        let mut v = name.to_vec();
        v.extend_from_slice(suffix);
        match std::ffi::CString::new(v) {
            Ok(c) => unsafe { libc::fstatat(dirfd, c.as_ptr(), &mut st, 0) },
            Err(_) => return false,
        }
    };
    rc == 0 && st.st_mode as u32 & libc::S_IFMT as u32 == libc::S_IFREG as u32
}

// --- Minimal JSON scanning (object key counts / element spans only) -------

fn json_skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// Returns (content_start, content_end, next_index) for a string at `i`.
fn json_string_span(bytes: &[u8], i: usize) -> Option<(usize, usize, usize)> {
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() {
        match bytes[j] {
            b'"' => return Some((i + 1, j, j + 1)),
            b'\\' => j += 2,
            0x00..=0x1f => return None,
            _ => j += 1,
        }
    }
    None
}

fn json_skip_value(bytes: &[u8], i: usize, depth: usize) -> Option<usize> {
    if depth > 128 {
        return None;
    }
    let i = json_skip_ws(bytes, i);
    match *bytes.get(i)? {
        b'"' => json_string_span(bytes, i).map(|(_, _, next)| next),
        b'{' => json_object_entries(bytes, i, depth).map(|(_, next)| next),
        b'[' => json_array_elements(bytes, i, depth).map(|(_, next)| next),
        _ => {
            let mut j = i;
            while j < bytes.len()
                && !matches!(bytes[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                j += 1;
            }
            if j == i { None } else { Some(j) }
        }
    }
}

/// Entries of the object at `i`: ((key_start, key_end), (value_start,
/// value_end)) pairs plus the index just past `}`.
#[allow(clippy::type_complexity)]
fn json_object_entries(
    bytes: &[u8],
    i: usize,
    depth: usize,
) -> Option<(Vec<((usize, usize), (usize, usize))>, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    let mut entries = Vec::new();
    let mut j = json_skip_ws(bytes, i + 1);
    if bytes.get(j) == Some(&b'}') {
        return Some((entries, j + 1));
    }
    loop {
        let (ks, ke, after_key) = json_string_span(bytes, j)?;
        j = json_skip_ws(bytes, after_key);
        if bytes.get(j) != Some(&b':') {
            return None;
        }
        let value_start = json_skip_ws(bytes, j + 1);
        let value_end = json_skip_value(bytes, value_start, depth + 1)?;
        entries.push(((ks, ke), (value_start, value_end)));
        j = json_skip_ws(bytes, value_end);
        match bytes.get(j) {
            Some(b',') => j = json_skip_ws(bytes, j + 1),
            Some(b'}') => return Some((entries, j + 1)),
            _ => return None,
        }
    }
}

fn json_array_elements(
    bytes: &[u8],
    i: usize,
    depth: usize,
) -> Option<(Vec<(usize, usize)>, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    let mut elements = Vec::new();
    let mut j = json_skip_ws(bytes, i + 1);
    if bytes.get(j) == Some(&b']') {
        return Some((elements, j + 1));
    }
    loop {
        let start = j;
        let end = json_skip_value(bytes, start, depth + 1)?;
        elements.push((start, end));
        j = json_skip_ws(bytes, end);
        match bytes.get(j) {
            Some(b',') => j = json_skip_ws(bytes, j + 1),
            Some(b']') => return Some((elements, j + 1)),
            _ => return None,
        }
    }
}

fn json_key_eq(bytes: &[u8], span: (usize, usize), key: &[u8]) -> bool {
    let raw = &bytes[span.0..span.1];
    if !raw.contains(&b'\\') {
        return raw == key;
    }
    // Rare escaped key: decode the simple escapes (and \u00XX) to compare.
    let mut decoded = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 1 < raw.len() {
            match raw[i + 1] {
                b'n' => decoded.push(b'\n'),
                b't' => decoded.push(b'\t'),
                b'r' => decoded.push(b'\r'),
                b'b' => decoded.push(0x08),
                b'f' => decoded.push(0x0c),
                b'u' if i + 5 < raw.len() => {
                    let hex = std::str::from_utf8(&raw[i + 2..i + 6]).ok();
                    match hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
                        Some(cp) if cp < 0x80 => decoded.push(cp as u8),
                        _ => return false,
                    }
                    i += 4;
                }
                other => decoded.push(other),
            }
            i += 2;
        } else {
            decoded.push(raw[i]);
            i += 1;
        }
    }
    decoded == key
}

/// Value span of `key` in the top-level object, if the document is one.
fn json_top_object_value(bytes: &[u8], key: &[u8]) -> Option<(usize, usize)> {
    let start = json_skip_ws(bytes, 0);
    let (entries, _) = json_object_entries(bytes, start, 0)?;
    entries
        .into_iter()
        .find(|(span, _)| json_key_eq(bytes, *span, key))
        .map(|(_, value)| value)
}

/// Number of keys in the top-level JSON object (install_release state).
fn json_top_object_key_count(bytes: &[u8]) -> Option<usize> {
    let start = json_skip_ws(bytes, 0);
    let (entries, end) = json_object_entries(bytes, start, 0)?;
    if json_skip_ws(bytes, end) != bytes.len() {
        return None;
    }
    Some(entries.len())
}

/// cargo `.crates2.json`: keys of the `installs` object.
fn count_cargo_crates2(bytes: &[u8]) -> Option<usize> {
    let (start, _) = json_top_object_value(bytes, b"installs")?;
    let (entries, _) = json_object_entries(bytes, start, 0)?;
    Some(entries.len())
}

/// cargo `.crates.toml`: `"name version (source)" = ["bin", ...]` lines.
fn count_crates_toml(bytes: &[u8]) -> usize {
    let mut count = 0;
    for line in bytes.split(|&b| b == b'\n') {
        let line = trim_ascii(line);
        if !line.starts_with(b"\"") {
            continue;
        }
        // Find the closing quote (crate keys contain no escaped quotes in
        // practice, but honour backslash escapes anyway).
        let mut i = 1;
        while i < line.len() && line[i] != b'"' {
            if line[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        if i >= line.len() {
            continue;
        }
        let rest = trim_ascii(&line[i + 1..]);
        if rest.starts_with(b"=") {
            count += 1;
        }
    }
    count
}

/// A nix profile element counts unless it carries `"active": false`.
fn json_element_active(bytes: &[u8], span: (usize, usize)) -> bool {
    if bytes.get(span.0) != Some(&b'{') {
        return true;
    }
    match json_object_entries(bytes, span.0, 0) {
        Some((entries, _)) => !entries.iter().any(|(key, value)| {
            json_key_eq(bytes, *key, b"active") && trim_ascii(&bytes[value.0..value.1]) == b"false"
        }),
        None => true,
    }
}

/// nix profile `manifest.json`: `elements` is an object (v1/v2, keyed by
/// name) or an array (v3). Counts explicitly installed top-level elements,
/// unlike fastfetch's `nix-store --query --requisites` closure count.
fn count_nix_manifest_json(bytes: &[u8]) -> Option<usize> {
    let (start, _) = json_top_object_value(bytes, b"elements")?;
    match bytes.get(start) {
        Some(b'[') => {
            let (elements, _) = json_array_elements(bytes, start, 0)?;
            Some(
                elements
                    .into_iter()
                    .filter(|span| json_element_active(bytes, *span))
                    .count(),
            )
        }
        Some(b'{') => {
            let (entries, _) = json_object_entries(bytes, start, 0)?;
            Some(
                entries
                    .into_iter()
                    .filter(|(_, value)| json_element_active(bytes, *value))
                    .count(),
            )
        }
        _ => None,
    }
}

// --- Nix/Guix store hashes -------------------------------------------------

/// Nix base32 alphabet (no e/o/t/u), used by both /nix/store and /gnu/store.
fn is_store_hash(bytes: &[u8]) -> bool {
    bytes.len() == 32
        && bytes.iter().all(|&b| {
            b.is_ascii_digit() || matches!(b, b'a'..=b'd' | b'f'..=b'n' | b'p'..=b's' | b'v'..=b'z')
        })
}

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() - needle.len() {
        return None;
    }
    let first = needle[0];
    let mut i = from;
    while i <= haystack.len() - needle.len() {
        {
            let offset = haystack[i..=haystack.len() - needle.len()]
                .iter()
                .position(|&b| b == first)?;
            i += offset;
            if haystack[i..].starts_with(needle) {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

fn extract_store_hashes(bytes: &[u8], prefix: &[u8], out: &mut Vec<[u8; 32]>) {
    let mut from = 0;
    while let Some(pos) = find_subslice(bytes, prefix, from) {
        let start = pos + prefix.len();
        if start + 32 <= bytes.len() && is_store_hash(&bytes[start..start + 32]) {
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&bytes[start..start + 32]);
            out.push(hash);
            from = start + 32;
        } else {
            from = pos + 1;
        }
    }
}

fn count_unique_hashes(mut hashes: Vec<[u8; 32]>) -> usize {
    hashes.sort_unstable();
    hashes.dedup();
    hashes.len()
}

/// Guix profile manifest: unique /gnu/store hashes (explicitly installed
/// packages plus propagated inputs), exactly like fastfetch. The file
/// counter streams instead; this is the same logic over a slice.
#[cfg(test)]
fn count_guix_manifest_bytes(bytes: &[u8]) -> usize {
    let mut hashes = Vec::new();
    extract_store_hashes(bytes, b"/gnu/store/", &mut hashes);
    count_unique_hashes(hashes)
}

/// Old-style nix profile `manifest.nix`: one `outPath = "/nix/store/..."`
/// per installed element. Falls back to unique store hashes for manifests
/// that are plain lists of store paths.
fn count_nix_manifest_nix(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut from = 0;
    while let Some(pos) = find_subslice(bytes, b"outPath", from) {
        from = pos + 7;
        let before_ok =
            pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
        let mut i = pos + 7;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if !before_ok || bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) == Some(&b'"')
            && bytes[i + 1..].starts_with(b"/nix/store/")
            && i + 12 + 32 <= bytes.len()
            && is_store_hash(&bytes[i + 12..i + 12 + 32])
        {
            count += 1;
        }
    }
    if count > 0 {
        return count;
    }
    let mut hashes = Vec::new();
    extract_store_hashes(bytes, b"/nix/store/", &mut hashes);
    count_unique_hashes(hashes)
}

/// AppImage magic: ELF header with "AI" + type 1/2 at offset 8 (the
/// EI_ABIVERSION/EI_PAD bytes), per the AppImage spec; the file name
/// extension must not be relied on.
fn is_appimage_magic(header: &[u8]) -> bool {
    header.len() >= 11
        && header[..4] == *b"\x7fELF"
        && header[8] == b'A'
        && header[9] == b'I'
        && matches!(header[10], 1 | 2)
}

// --- Minimal read-only SQLite reader ---------------------------------------
//
// Just enough of the file format to count rows in one table without linking
// libsqlite3 or spawning a process: table/index B-trees (the latter covers
// WITHOUT ROWID tables such as rpmdb's), record serial types, overflow
// pages, and a WAL overlay (committed frames only, checksums verified) so a
// not-yet-checkpointed rpmdb still counts correctly. The database file is
// mmap'ed, never copied. Any structural surprise yields `None` and the
// manager is simply not reported rather than guessed.

#[derive(Clone, Copy, Debug, PartialEq)]
enum SqlValue<'a> {
    Null,
    Int(i64),
    Real,
    Text(&'a [u8]),
    Blob(&'a [u8]),
}

impl SqlValue<'_> {
    fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            SqlValue::Text(bytes) | SqlValue::Blob(bytes) => Some(bytes),
            _ => None,
        }
    }

    fn as_int(&self) -> Option<i64> {
        match self {
            SqlValue::Int(value) => Some(*value),
            _ => None,
        }
    }
}

fn sqlite_varint(bytes: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    for i in 0..9 {
        let byte = *bytes.get(start + i)?;
        if i == 8 {
            value = (value << 8) | u64::from(byte);
            return Some((value, start + 9));
        }
        value = (value << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some((value, start + i + 1));
        }
    }
    None
}

/// Hard limits for the SQLite reader: a crafted database (the soar
/// DB lives under $HOME) must not make the module allocate or scan
/// without bound. Real package databases are orders of magnitude
/// below every cap here.
const SQLITE_MAX_DB_BYTES: usize = 512 * 1024 * 1024;
const SQLITE_MAX_WAL_BYTES: usize = 256 * 1024 * 1024;
const SQLITE_MAX_PAYLOAD: usize = 16 * 1024 * 1024;
const SQLITE_MAX_COLUMNS: usize = 1024;
const SQLITE_MAX_ROWS: usize = 2_000_000;
const SQLITE_MAX_PAGES_VISITED: usize = 300_000;
const SQLITE_MAX_DEPTH: usize = 64;

fn sqlite_value(payload: &[u8], offset: usize, serial: u64) -> Option<(SqlValue<'_>, usize)> {
    let (value, len) = match serial {
        0 => (SqlValue::Null, 0),
        1..=6 => {
            let len = [1usize, 2, 3, 4, 6, 8][serial as usize - 1];
            let raw = payload.get(offset..offset + len)?;
            let mut int = if raw[0] & 0x80 != 0 { -1i64 } else { 0 };
            for &byte in raw {
                int = (int << 8) | i64::from(byte);
            }
            (SqlValue::Int(int), len)
        }
        7 => (SqlValue::Real, 8),
        8 => (SqlValue::Int(0), 0),
        9 => (SqlValue::Int(1), 0),
        10 | 11 => return None,
        n if n % 2 == 0 => {
            let len = usize::try_from((n - 12) / 2).ok()?;
            let end = offset.checked_add(len)?;
            (SqlValue::Blob(payload.get(offset..end)?), len)
        }
        n => {
            let len = usize::try_from((n - 13) / 2).ok()?;
            let end = offset.checked_add(len)?;
            (SqlValue::Text(payload.get(offset..end)?), len)
        }
    };
    let end = offset.checked_add(len)?;
    if end > payload.len() {
        return None;
    }
    Some((value, end))
}

fn sqlite_record(
    payload: &[u8],
    callback: &mut dyn FnMut(&[SqlValue<'_>]) -> bool,
) -> Option<bool> {
    if payload.len() > SQLITE_MAX_PAYLOAD {
        return None;
    }
    let (header_len, mut pos) = sqlite_varint(payload, 0)?;
    let header_len = usize::try_from(header_len).ok()?;
    if header_len > payload.len() || header_len < pos {
        return None;
    }
    let mut offset = header_len;

    // Each serial takes at least one header byte. Bound the varint reader
    // to the header so a truncated serial cannot consume the first value.
    // Values land in a stack array for ordinary column counts: the
    // per-row Vec pair this replaces cost two allocations per package
    // on every non-Linux port.
    let header = &payload[..header_len];
    let capacity = (header_len - pos).min(SQLITE_MAX_COLUMNS);
    let mut inline = [SqlValue::Null; 32];
    let mut wide;
    let values = if capacity <= inline.len() {
        &mut inline[..]
    } else {
        wide = vec![SqlValue::Null; capacity];
        &mut wide[..]
    };
    let mut count = 0;
    while pos < header_len {
        let slot = values.get_mut(count)?;
        let (serial, next) = sqlite_varint(header, pos)?;
        (*slot, offset) = sqlite_value(payload, offset, serial)?;
        pos = next;
        count += 1;
    }
    // Even an unused trailing column must be valid before exposing the row.
    Some(callback(&values[..count]))
}

/// WAL checksum step (SQLite file format spec): `data` length is a multiple
/// of 8; word endianness is selected by the WAL magic's low bit.
fn sqlite_wal_checksum(data: &[u8], (mut s0, mut s1): (u32, u32), big_endian: bool) -> (u32, u32) {
    let word = |chunk: &[u8]| -> u32 {
        let bytes: [u8; 4] = chunk.try_into().unwrap();
        if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    for pair in data.as_chunks::<8>().0 {
        s0 = s0.wrapping_add(word(&pair[0..4])).wrapping_add(s1);
        s1 = s1.wrapping_add(word(&pair[4..8])).wrapping_add(s0);
    }
    (s0, s1)
}

struct SqliteDb<'a> {
    main: &'a [u8],
    wal: Option<&'a [u8]>,
    page_size: usize,
    usable: usize,
    /// Page number -> offset of the page image inside the WAL.
    wal_pages: FastMap<u32, usize>,
}

struct VisitState {
    rows: usize,
    deadline: std::time::Instant,
}

impl VisitState {
    fn row(&mut self) -> Option<()> {
        self.rows += 1;
        if self.rows > SQLITE_MAX_ROWS {
            return None;
        }
        if self.rows % 4096 == 0 && std::time::Instant::now() >= self.deadline {
            return None;
        }
        Some(())
    }
}

impl<'a> SqliteDb<'a> {
    fn new(main: &'a [u8], wal: Option<&'a [u8]>) -> Option<Self> {
        if main.len() < 100 || &main[..16] != b"SQLite format 3\0" {
            return None;
        }
        let page_size = match u16::from_be_bytes([main[16], main[17]]) {
            1 => 65536usize,
            n => n as usize,
        };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return None;
        }
        if main.len() < page_size {
            return None;
        }
        let reserved = main[20] as usize;
        if reserved >= page_size {
            return None;
        }
        let mut db = SqliteDb {
            main,
            wal: None,
            page_size,
            usable: page_size - reserved,
            wal_pages: FastMap::new(),
        };
        if let Some(wal) = wal {
            db.apply_wal(wal);
        }
        // Text encoding (bytes 56..60 of page 1): only UTF-8 (1)
        // is decoded; a UTF-16 database would silently miscount,
        // so refuse it. Read it from the effective page 1: a
        // database that has never been checkpointed keeps an
        // unfinished header (encoding 0) in the main file, with
        // the real page 1 only in the WAL.
        let page1 = db.page(1)?;
        if u32::from_be_bytes(page1[56..60].try_into().unwrap()) != 1 {
            return None;
        }
        Some(db)
    }

    /// Collect committed WAL frames as a page overlay. Frames after the
    /// last commit frame, or past a salt/checksum mismatch (torn write),
    /// are ignored, matching SQLite recovery.
    fn apply_wal(&mut self, wal: &'a [u8]) {
        if wal.len() < 32 {
            return;
        }
        let magic = u32::from_be_bytes(wal[0..4].try_into().unwrap());
        if magic != 0x377f_0682 && magic != 0x377f_0683 {
            return;
        }
        let big_endian = magic & 1 == 1;
        if u32::from_be_bytes(wal[8..12].try_into().unwrap()) as usize != self.page_size {
            return;
        }
        let header_checksum = sqlite_wal_checksum(&wal[..24], (0, 0), big_endian);
        if header_checksum.0 != u32::from_be_bytes(wal[24..28].try_into().unwrap())
            || header_checksum.1 != u32::from_be_bytes(wal[28..32].try_into().unwrap())
        {
            return;
        }
        let salt = &wal[16..24];
        let frame_len = 24 + self.page_size;
        let mut checksum = header_checksum;
        let mut pending: Vec<(u32, usize)> = Vec::new();
        let mut commit_db_pages = 0u32;
        let mut offset = 32;
        while offset + frame_len <= wal.len() {
            let frame = &wal[offset..offset + frame_len];
            if &frame[8..16] != salt {
                break;
            }
            let next = sqlite_wal_checksum(&frame[..8], checksum, big_endian);
            let next = sqlite_wal_checksum(&frame[24..], next, big_endian);
            if next.0 != u32::from_be_bytes(frame[16..20].try_into().unwrap())
                || next.1 != u32::from_be_bytes(frame[20..24].try_into().unwrap())
            {
                break;
            }
            checksum = next;
            let pgno = u32::from_be_bytes(frame[0..4].try_into().unwrap());
            if pgno == 0 {
                break;
            }
            if pending.len() >= SQLITE_MAX_PAGES_VISITED {
                break;
            }
            pending.push((pgno, offset + 24));
            let db_pages = u32::from_be_bytes(frame[4..8].try_into().unwrap());
            if db_pages != 0 {
                // Commit frame: everything pending becomes visible.
                commit_db_pages = db_pages;
                for (page, at) in pending.drain(..) {
                    self.wal_pages.insert(page, at);
                }
            }
            offset += frame_len;
        }
        // Pages past the committed database size were truncated
        // away; do not resurrect them from the WAL.
        if commit_db_pages > 0 {
            self.wal_pages.retain(|page, _| *page <= commit_db_pages);
        }
        if !self.wal_pages.is_empty() {
            self.wal = Some(wal);
        }
    }

    fn page(&self, pgno: u32) -> Option<&'a [u8]> {
        if pgno == 0 {
            return None;
        }
        if let (Some(wal), Some(&offset)) = (self.wal, self.wal_pages.get(&pgno)) {
            return wal.get(offset..offset + self.page_size);
        }
        let start = (pgno as usize - 1).checked_mul(self.page_size)?;
        self.main.get(start..start + self.page_size)
    }

    /// Reassemble a cell payload, following the overflow chain if present.
    fn cell_payload(
        &self,
        page: &'a [u8],
        pos: usize,
        payload_len: usize,
        index_btree: bool,
    ) -> Option<std::borrow::Cow<'a, [u8]>> {
        if payload_len > SQLITE_MAX_PAYLOAD {
            return None;
        }
        let usable = self.usable;
        let threshold = if index_btree {
            ((usable - 12) * 64 / 255).checked_sub(23)?
        } else {
            usable.checked_sub(35)?
        };
        if payload_len <= threshold {
            return page
                .get(pos..pos.checked_add(payload_len)?)
                .map(std::borrow::Cow::Borrowed);
        }
        let min_local = ((usable - 12) * 32 / 255).checked_sub(23)?;
        let spill = min_local + (payload_len - min_local) % (usable - 4);
        let local = if spill <= threshold { spill } else { min_local };
        let mut payload = page.get(pos..pos.checked_add(local)?)?.to_vec();
        let mut overflow = u32::from_be_bytes(
            page.get(pos + local..pos.checked_add(local + 4)?)?
                .try_into()
                .ok()?,
        );
        // Each overflow page contributes usable-4 bytes; cap the chain so a
        // corrupt cycle cannot loop forever.
        let max_pages = payload_len / (usable - 4) + 2;
        for _ in 0..max_pages {
            if payload.len() >= payload_len {
                break;
            }
            let page = self.page(overflow)?;
            overflow = u32::from_be_bytes(page.get(..4)?.try_into().ok()?);
            let take = (payload_len - payload.len()).min(usable - 4);
            payload.extend_from_slice(page.get(4..4 + take)?);
        }
        if payload.len() != payload_len {
            return None;
        }
        Some(std::borrow::Cow::Owned(payload))
    }

    /// Visit every row of the B-tree rooted at `root`. The callback returns
    /// false to stop early. `None` means the database structure was not
    /// understood; callers must not report a partial count.
    fn for_each_row(
        &self,
        root: u32,
        callback: &mut dyn FnMut(&[SqlValue<'_>]) -> bool,
    ) -> Option<()> {
        if root == 0 {
            return None;
        }
        // Page/row/time budgets guard against corrupt cyclic
        // B-trees and crafted databases that would otherwise scan
        // for minutes: exceeding any of them yields no count at
        // all rather than a partial one.
        let mut budget = (self.main.len() / self.page_size + self.wal_pages.len() + 2)
            .min(SQLITE_MAX_PAGES_VISITED);
        let mut state = VisitState {
            rows: 0,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(2),
        };
        self.visit_page(root, &mut budget, 0, &mut state, callback)?;
        Some(())
    }

    /// Row count of the B-tree rooted at `root` without reading a
    /// single record: leaf pages contribute their cell count,
    /// interior index cells are rows themselves. A package row
    /// carries a multi-kilobyte description on overflow pages;
    /// reassembling and parsing every record just to count them
    /// was most of the module's time on pkg's local.sqlite.
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly", test))]
    fn count_rows(&self, root: u32) -> Option<usize> {
        if root == 0 {
            return None;
        }
        let mut budget = (self.main.len() / self.page_size + self.wal_pages.len() + 2)
            .min(SQLITE_MAX_PAGES_VISITED);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        self.count_page(root, &mut budget, 0, deadline)
    }

    #[cfg(any(target_os = "freebsd", target_os = "dragonfly", test))]
    fn count_page(
        &self,
        pgno: u32,
        budget: &mut usize,
        depth: usize,
        deadline: std::time::Instant,
    ) -> Option<usize> {
        if depth > SQLITE_MAX_DEPTH {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        if *budget % 4096 == 0 && std::time::Instant::now() >= deadline {
            return None;
        }
        let page = self.page(pgno)?;
        let header = if pgno == 1 { 100 } else { 0 };
        let page_type = *page.get(header)?;
        let header_len = match page_type {
            0x02 | 0x05 => 12,
            0x0a | 0x0d => 8,
            _ => return None,
        };
        let cell_count =
            u16::from_be_bytes(page.get(header + 3..header + 5)?.try_into().ok()?) as usize;
        if header + header_len + cell_count * 2 > self.usable {
            return None;
        }
        // Leaf table/index pages: every cell is a row.
        if header_len == 8 {
            return Some(cell_count);
        }
        // Interior index cells hold rows too; interior table
        // cells are only child pointers.
        let mut total = if page_type == 0x02 { cell_count } else { 0 };
        for i in 0..cell_count {
            let at = header + header_len + i * 2;
            let cell = u16::from_be_bytes(page.get(at..at + 2)?.try_into().ok()?) as usize;
            let child = u32::from_be_bytes(page.get(cell..cell + 4)?.try_into().ok()?);
            total = total.checked_add(self.count_page(child, budget, depth + 1, deadline)?)?;
            if total > SQLITE_MAX_ROWS {
                return None;
            }
        }
        let rightmost = u32::from_be_bytes(page.get(header + 8..header + 12)?.try_into().ok()?);
        total = total.checked_add(self.count_page(rightmost, budget, depth + 1, deadline)?)?;
        (total <= SQLITE_MAX_ROWS).then_some(total)
    }

    /// Returns Ok(false) when the callback asked to stop.
    fn visit_page(
        &self,
        pgno: u32,
        budget: &mut usize,
        depth: usize,
        state: &mut VisitState,
        callback: &mut dyn FnMut(&[SqlValue<'_>]) -> bool,
    ) -> Option<bool> {
        if depth > SQLITE_MAX_DEPTH {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        if *budget % 4096 == 0 && std::time::Instant::now() >= state.deadline {
            return None;
        }
        let page = self.page(pgno)?;
        let header = if pgno == 1 { 100 } else { 0 };
        let page_type = *page.get(header)?;
        let header_len = match page_type {
            0x02 | 0x05 => 12,
            0x0a | 0x0d => 8,
            _ => return None,
        };
        let cell_count =
            u16::from_be_bytes(page.get(header + 3..header + 5)?.try_into().ok()?) as usize;
        if header + header_len + cell_count * 2 > self.usable {
            return None;
        }
        let rightmost = if header_len == 12 {
            Some(u32::from_be_bytes(
                page.get(header + 8..header + 12)?.try_into().ok()?,
            ))
        } else {
            None
        };

        // Cell pointers are read in place; collecting them first
        // cost an allocation per page.
        for i in 0..cell_count {
            let at = header + header_len + i * 2;
            let cell = u16::from_be_bytes(page.get(at..at + 2)?.try_into().ok()?) as usize;
            match page_type {
                // Interior table page: child pointer + rowid key, no row.
                0x05 => {
                    let child = u32::from_be_bytes(page.get(cell..cell + 4)?.try_into().ok()?);
                    if !self.visit_page(child, budget, depth + 1, state, callback)? {
                        return Some(false);
                    }
                }
                // Leaf table page: payload length, rowid, payload.
                0x0d => {
                    let (payload_len, pos) = sqlite_varint(page, cell)?;
                    let (_, pos) = sqlite_varint(page, pos)?;
                    let payload = self.cell_payload(page, pos, payload_len as usize, false)?;
                    state.row()?;
                    if !sqlite_record(&payload, callback)? {
                        return Some(false);
                    }
                }
                // Interior index page (WITHOUT ROWID tables): the cell
                // itself holds a full row, plus a child pointer.
                0x02 => {
                    let child = u32::from_be_bytes(page.get(cell..cell + 4)?.try_into().ok()?);
                    let (payload_len, pos) = sqlite_varint(page, cell + 4)?;
                    let payload = self.cell_payload(page, pos, payload_len as usize, true)?;
                    state.row()?;
                    if !sqlite_record(&payload, callback)? {
                        return Some(false);
                    }
                    if !self.visit_page(child, budget, depth + 1, state, callback)? {
                        return Some(false);
                    }
                }
                // Leaf index page: payload length, payload.
                0x0a => {
                    let (payload_len, pos) = sqlite_varint(page, cell)?;
                    let payload = self.cell_payload(page, pos, payload_len as usize, true)?;
                    state.row()?;
                    if !sqlite_record(&payload, callback)? {
                        return Some(false);
                    }
                }
                _ => unreachable!(),
            }
        }
        if let Some(child) = rightmost {
            return self.visit_page(child, budget, depth + 1, state, callback);
        }
        Some(true)
    }

    /// Root page and CREATE statement of table `name` from sqlite_schema.
    fn table(&self, name: &str) -> Option<(u32, Vec<u8>)> {
        let mut found = None;
        self.for_each_row(1, &mut |row| {
            let is_table = row
                .first()
                .and_then(SqlValue::as_bytes)
                .is_some_and(|kind| kind.eq_ignore_ascii_case(b"table"));
            let matches = row
                .get(1)
                .and_then(SqlValue::as_bytes)
                .is_some_and(|table| table.eq_ignore_ascii_case(name.as_bytes()));
            if is_table && matches {
                if let Some(root) = row.get(3).and_then(SqlValue::as_int) {
                    let sql = row
                        .get(4)
                        .and_then(SqlValue::as_bytes)
                        .unwrap_or_default()
                        .to_vec();
                    found = u32::try_from(root).ok().map(|root| (root, sql));
                }
                return false;
            }
            true
        })?;
        found
    }
}

/// Ordinal of `column` in a CREATE TABLE statement, so row layouts are not
/// hard-coded. Table constraints (PRIMARY KEY (...), etc.) are skipped.
fn sqlite_column_index(sql: &[u8], column: &str) -> Option<usize> {
    let open = sql.iter().position(|&b| b == b'(')?;
    // Split the parenthesised body on top-level commas, honouring quotes.
    let mut parts: Vec<&[u8]> = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = open + 1;
    let mut i = open;
    while i < sql.len() {
        let byte = sql[i];
        match quote {
            Some(q) => {
                if byte == q {
                    quote = None;
                }
            }
            None => match byte {
                b'\'' | b'"' | b'`' => quote = Some(byte),
                b'[' => quote = Some(b']'),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        parts.push(&sql[start..i]);
                        break;
                    }
                }
                b',' if depth == 1 => {
                    parts.push(&sql[start..i]);
                    start = i + 1;
                }
                _ => {}
            },
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    let mut ordinal = 0usize;
    for part in parts {
        let part = trim_ascii(part);
        if part.is_empty() {
            continue;
        }
        // First token, optionally quoted.
        let name: &[u8] = if matches!(part[0], b'"' | b'`' | b'[') {
            let close = if part[0] == b'[' { b']' } else { part[0] };
            {
                let end = part[1..].iter().position(|&b| b == close)?;
                &part[1..1 + end]
            }
        } else {
            let end = part
                .iter()
                .position(|b| b.is_ascii_whitespace() || *b == b'(')
                .unwrap_or(part.len());
            &part[..end]
        };
        if [
            b"primary".as_slice(),
            b"unique",
            b"check",
            b"foreign",
            b"constraint",
        ]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            continue;
        }
        if name.eq_ignore_ascii_case(column.as_bytes()) {
            return Some(ordinal);
        }
        ordinal += 1;
    }
    None
}

struct MappedFile {
    ptr: *mut libc::c_void,
    len: usize,
}

impl MappedFile {
    fn open_capped(path: &[u8], cap: usize) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        use std::os::unix::io::AsRawFd as _;
        // O_NONBLOCK + regular-file check: a FIFO or device where
        // the database should be must not hang or mmap weirdly,
        // and the size cap bounds a crafted sparse file.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(std::ffi::OsStr::from_bytes(path))
            .ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        let len = usize::try_from(metadata.len()).ok()?;
        if len == 0 || len > cap {
            return None;
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return None;
        }
        // Only B-tree pages are touched, scattered through the
        // file; readahead would fault in overflow pages nobody
        // reads. MADV_RANDOM is 1 on Linux, FreeBSD and macOS.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
        unsafe {
            libc::madvise(ptr, len, 1);
        }
        Some(MappedFile { ptr, len })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr, self.len);
        }
    }
}

/// Open a SQLite database (plus its `-wal` sidecar when present) and run
/// `f` against it. One open for the database; the WAL open only happens
/// when the database itself exists.
fn with_sqlite_db<T>(path: &[u8], f: impl FnOnce(&SqliteDb<'_>) -> Option<T>) -> Option<T> {
    let main = MappedFile::open_capped(path, SQLITE_MAX_DB_BYTES)?;
    let wal_path = {
        let mut wal_path = path.to_vec();
        wal_path.extend_from_slice(b"-wal");
        wal_path
    };
    let wal = MappedFile::open_capped(&wal_path, SQLITE_MAX_WAL_BYTES);
    let db = SqliteDb::new(main.as_slice(), wal.as_ref().map(MappedFile::as_slice))?;
    f(&db)
}

/// rpm/rum: rows of the `Name` table minus the virtual `gpg-pubkey`
/// entries, i.e. fastfetch's `SELECT count(*) FROM Name WHERE key !=
/// 'gpg-pubkey'`.
fn count_rpm_table(db: &SqliteDb<'_>) -> Option<usize> {
    let (root, sql) = db.table("Name")?;
    let key_column = sqlite_column_index(&sql, "key").unwrap_or(0);
    let mut count = 0usize;
    db.for_each_row(root, &mut |row| {
        if row
            .get(key_column)
            .and_then(SqlValue::as_bytes)
            .is_some_and(|key| key != b"gpg-pubkey")
        {
            count += 1;
        }
        true
    })?;
    Some(count)
}

fn count_rpm_db(path: &[u8]) -> Option<usize> {
    with_sqlite_db(path, count_rpm_table)
}

/// All rows of table `table` in an already parsed database.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly", test))]
fn count_sqlite_rows(db: &SqliteDb<'_>, table: &str) -> Option<usize> {
    let (root, _) = db.table(table)?;
    db.count_rows(root)
}

/// Rows of table `table` in the SQLite database at `path`, WAL
/// sidecar included. Used by the FreeBSD and DragonFly backends for pkg's
/// `local.sqlite`, whose `packages` table holds one row per
/// installed package.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
pub(crate) fn count_sqlite_table_rows(path: &[u8], table: &str) -> Option<usize> {
    with_sqlite_db(path, |db| count_sqlite_rows(db, table))
}

/// moss (AerynOS): selections of the newest state.
fn count_moss() -> usize {
    with_sqlite_db(b"/.moss/db/state", |db| {
        let (state_root, state_sql) = db.table("state")?;
        let id_column = sqlite_column_index(&state_sql, "id").unwrap_or(0);
        let mut newest: Option<i64> = None;
        db.for_each_row(state_root, &mut |row| {
            if let Some(id) = row.get(id_column).and_then(SqlValue::as_int) {
                newest = Some(newest.map_or(id, |current: i64| current.max(id)));
            }
            true
        })?;
        let newest = newest?;
        let (root, sql) = db.table("state_selections")?;
        let state_column = sqlite_column_index(&sql, "state_id").unwrap_or(0);
        let mut count = 0usize;
        db.for_each_row(root, &mut |row| {
            if row.get(state_column).and_then(SqlValue::as_int) == Some(newest) {
                count += 1;
            }
            true
        })?;
        Some(count)
    })
    .unwrap_or(0)
}

/// soar: distinct installed (pkg_id, pkg_name) pairs.
fn count_soar(home: &[u8]) -> usize {
    let path = join_path(home, b".local/share/soar/db/soar.db");
    with_sqlite_db(&path, |db| {
        let (root, sql) = db.table("packages")?;
        let id_column = sqlite_column_index(&sql, "pkg_id")?;
        let name_column = sqlite_column_index(&sql, "pkg_name")?;
        let installed_column = sqlite_column_index(&sql, "is_installed")?;
        let mut seen = crate::utils::FastSet::default();
        db.for_each_row(root, &mut |row| {
            let installed = match row.get(installed_column) {
                Some(SqlValue::Int(value)) => *value != 0,
                Some(SqlValue::Text(text)) => text.eq_ignore_ascii_case(b"true") || text == b"1",
                _ => false,
            };
            if installed {
                let mut key = Vec::new();
                for column in [id_column, name_column] {
                    match row.get(column) {
                        Some(SqlValue::Int(value)) => {
                            key.push(b'i');
                            key.extend_from_slice(&value.to_le_bytes());
                        }
                        Some(value) => {
                            key.push(b't');
                            key.extend_from_slice(value.as_bytes().unwrap_or_default());
                        }
                        None => key.push(b'n'),
                    }
                    key.push(0);
                }
                seen.insert(key);
            }
            true
        })?;
        Some(seen.len())
    })
    .unwrap_or(0)
}

// --- Directory/manifest based managers -------------------------------------

/// paludis: `environment.bz2` files under /var/db/paludis/repositories;
/// a directory containing one is a package and is not descended into
/// (fastfetch's countFilesRecursive).
fn count_paludis_dir(dirfd: i32, depth: usize) -> usize {
    if file_exists_at(dirfd, b"environment.bz2", b"") {
        return 1;
    }
    if depth >= 16 {
        return 0;
    }
    let mut count = 0usize;
    crate::utils::scan_dir_fd_typed_while(dirfd, |name, fd, d_type| {
        // Real subdirectories only, like fastfetch's DT_DIR check;
        // entry_is_dir adds the DT_UNKNOWN fallback without following links.
        if !name.starts_with(b".")
            && crate::utils::entry_is_dir(fd, name, d_type)
            && let Some(child) = crate::utils::open_dir_at(fd, name)
        {
            count += count_paludis_dir(child, depth + 1);
            crate::utils::close_fd(child);
        }
        true
    });
    count
}

fn count_paludis() -> usize {
    match crate::utils::open_dir_bytes(b"/var/db/paludis/repositories") {
        Some(fd) => {
            let count = count_paludis_dir(fd, 0);
            crate::utils::close_fd(fd);
            count
        }
        None => 0,
    }
}

/// AM/AppMan: package directories under `base` that contain a `remove`
/// script.
fn count_am_packages(base: &[u8]) -> usize {
    let Some(fd) = crate::utils::open_dir_bytes(base) else {
        return 0;
    };
    let mut count = 0usize;
    crate::utils::scan_dir_fd_typed_while(fd, |name, dirfd, d_type| {
        if !name.starts_with(b".")
            && crate::utils::entry_is_dir(dirfd, name, d_type)
            && file_exists_at(dirfd, name, b"/remove")
        {
            count += 1;
        }
        true
    });
    crate::utils::close_fd(fd);
    count
}

fn count_am_system() -> usize {
    // fastfetch only counts /opt packages when AM itself is installed.
    if crate::utils::is_file_bytes(b"/opt/am/APP-MANAGER") {
        count_am_packages(b"/opt")
    } else {
        0
    }
}

fn count_appman(home: &[u8]) -> usize {
    let config = match crate::utils::xdg_dir_bytes(c"XDG_CONFIG_HOME") {
        Some(xdg) => join_path(xdg, b"appman/appman-config"),
        None => join_path(home, b".config/appman/appman-config"),
    };
    let Some(content) = read_path_vec(&config, 4096) else {
        return 0;
    };
    let packages_path = trim_ascii(content.split(|&b| b == b'\n').next().unwrap_or(&[]));
    if packages_path.first() != Some(&b'/') {
        0
    } else {
        count_am_packages(packages_path)
    }
}

fn count_appimages(home: &[u8]) -> usize {
    let mut count = 0usize;
    for subdir in [b"AppImages".as_slice(), b"Applications"] {
        let dir = join_path(home, subdir);
        crate::utils::scan_dir_bytes_typed_while(&dir, |name, dirfd, d_type| {
            // Only regular files and symlinks can be AppImages; opening a
            // FIFO would block, hence O_NONBLOCK as a second guard for
            // DT_UNKNOWN entries.
            if name.starts_with(b".")
                || !matches!(d_type, libc::DT_REG | libc::DT_LNK | libc::DT_UNKNOWN)
            {
                return true;
            }
            let mut path = [0u8; 512];
            if name.len() >= path.len() {
                return true;
            }
            path[..name.len()].copy_from_slice(name);
            let fd = unsafe {
                libc::openat(
                    dirfd,
                    path.as_ptr() as *const libc::c_char,
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if fd >= 0 {
                let mut header = [0u8; 11];
                let read = unsafe {
                    libc::read(fd, header.as_mut_ptr() as *mut libc::c_void, header.len())
                };
                unsafe { libc::close(fd) };
                if read == header.len() as isize && is_appimage_magic(&header) {
                    count += 1;
                }
            }
            true
        });
    }
    count
}

fn count_brew_prefix(prefix: &[u8]) -> Option<usize> {
    let fd = crate::utils::open_dir_bytes(prefix)?;
    let mut count = 0usize;
    for subdir in [b"Cellar".as_slice(), b"Caskroom"] {
        if let Some(child) = crate::utils::open_dir_at(fd, subdir) {
            count += count_entries_fd(child, true);
            crate::utils::close_fd(child);
        }
    }
    crate::utils::close_fd(fd);
    Some(count)
}

fn count_brew() -> usize {
    if let Some(prefix) = env_absolute(c"HOMEBREW_PREFIX")
        && let Some(count) = count_brew_prefix(prefix)
    {
        return count;
    }
    count_brew_prefix(b"/home/linuxbrew/.linuxbrew").unwrap_or(0)
}

fn count_cargo(home: &[u8]) -> usize {
    let base = match env_absolute(c"CARGO_HOME") {
        Some(cargo_home) => cargo_home.to_vec(),
        None => join_path(home, b".cargo"),
    };
    if let Some(content) = read_path_vec(&join_path(&base, b".crates2.json"), 16 << 20)
        && let Some(count) = count_cargo_crates2(&content)
    {
        return count;
    }
    match read_path_vec(&join_path(&base, b".crates.toml"), 16 << 20) {
        Some(content) => count_crates_toml(&content),
        None => 0,
    }
}

fn count_pipx(home: &[u8]) -> usize {
    // pipx keeps one venv per installed application under $PIPX_HOME/venvs.
    if let Some(pipx_home) = env_absolute(c"PIPX_HOME") {
        return count_pkg_dirs(&join_path(pipx_home, b"venvs"));
    }
    let data_home = match crate::utils::xdg_dir_bytes(c"XDG_DATA_HOME") {
        Some(xdg) => join_path(xdg, b"pipx/venvs"),
        None => join_path(home, b".local/share/pipx/venvs"),
    };
    if let Some(count) = count_entries_opt(&data_home, true) {
        return count;
    }
    // Pre-XDG pipx default.
    count_pkg_dirs(&join_path(home, b".local/pipx/venvs"))
}

fn count_install_release(home: &[u8]) -> usize {
    let path = join_path(home, b".config/install_release/state.json");
    read_path_vec(&path, 16 << 20)
        .and_then(|content| json_top_object_key_count(&content))
        .unwrap_or(0)
}

/// Stream a guix manifest, collecting unique store hashes. A 42-byte tail
/// carry keeps a `/gnu/store/<hash>` split across reads intact; duplicates
/// from the overlap are removed by the final dedup.
fn count_guix_manifest_file(path: &[u8]) -> usize {
    let Some(mut file) = open_regular(path) else {
        return 0;
    };
    let mut hashes = Vec::new();
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut scanned = 0u64;
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                scanned += n as u64;
                if scanned > 64 * 1024 * 1024 || hashes.len() > 200_000 {
                    return 0;
                }
                let mut window = std::mem::take(&mut carry);
                window.extend_from_slice(&chunk[..n]);
                extract_store_hashes(&window, b"/gnu/store/", &mut hashes);
                let keep = window.len().min(42);
                carry = window[window.len() - keep..].to_vec();
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    count_unique_hashes(hashes)
}

fn count_guix(home: Option<&[u8]>) -> usize {
    // One gate open instead of three manifest opens on non-guix systems.
    let Some(store) = crate::utils::open_dir_bytes(b"/gnu/store") else {
        return 0;
    };
    crate::utils::close_fd(store);
    let mut count = count_guix_manifest_file(b"/run/current-system/profile/manifest");
    if let Some(home) = home {
        count += count_guix_manifest_file(&join_path(home, b".guix-profile/manifest"));
        count += count_guix_manifest_file(&join_path(home, b".guix-home/profile/manifest"));
    }
    count
}

/// Fallback for a nix profile without a manifest (e.g. a bare system
/// toplevel): distinct store paths providing binaries or desktop files.
/// This undercounts library-only packages, so it is only used when no
/// manifest exists at all.
fn count_nix_profile_links(profile: &[u8]) -> usize {
    use std::os::unix::ffi::OsStrExt as _;
    let mut hashes = Vec::new();
    for subdir in [
        b"bin".as_slice(),
        b"sw/bin",
        b"share/applications",
        b"sw/share/applications",
    ] {
        let dir = join_path(profile, subdir);
        crate::utils::scan_dir_bytes_while(&dir, |name, _| {
            if !name.starts_with(b".") {
                let entry = join_path(&dir, name);
                if let Ok(target) = fs::read_link(std::ffi::OsStr::from_bytes(&entry)) {
                    extract_store_hashes(
                        target.as_os_str().as_encoded_bytes(),
                        b"/nix/store/",
                        &mut hashes,
                    );
                }
            }
            true
        });
    }
    count_unique_hashes(hashes)
}

fn count_nix_profile(profile: &[u8]) -> usize {
    for (file, json) in [
        (b"manifest.json".as_slice(), true),
        (b"manifest.nix".as_slice(), false),
        (b"sw/manifest.json".as_slice(), true),
        (b"sw/manifest.nix".as_slice(), false),
    ] {
        if let Some(content) = read_path_vec(&join_path(profile, file), 32 << 20) {
            let parsed = if json {
                count_nix_manifest_json(&content)
            } else {
                Some(count_nix_manifest_nix(&content))
            };
            if let Some(count) = parsed {
                return count;
            }
        }
    }
    count_nix_profile_links(profile)
}

/// Nix without `nix-store --query --requisites` (which fastfetch runs as a
/// subprocess and caches): sum the explicitly installed elements of each
/// distinct profile — default, system, user (~/.nix-profile, XDG state
/// profile, /etc/profiles/per-user/$USER) — deduplicated by realpath so a
/// profile reachable through several symlinks counts once. The number is
/// therefore "packages installed into profiles", not fastfetch's full
/// requisites closure.
fn count_nix(home: Option<&[u8]>) -> usize {
    use std::os::unix::ffi::OsStrExt as _;
    // One gate open instead of five realpaths on non-nix systems.
    let Some(store) = crate::utils::open_dir_bytes(b"/nix/store") else {
        return 0;
    };
    crate::utils::close_fd(store);

    let mut candidates: Vec<Vec<u8>> = vec![
        b"/nix/var/nix/profiles/default".to_vec(),
        b"/run/current-system".to_vec(),
    ];
    if let Some(home) = home {
        candidates.push(join_path(home, b".nix-profile"));
        match crate::utils::xdg_dir_bytes(c"XDG_STATE_HOME") {
            Some(xdg) => candidates.push(join_path(xdg, b"nix/profile")),
            None => candidates.push(join_path(home, b".local/state/nix/profile")),
        }
    }
    if let Some(user) = env_nonempty(c"USER")
        && !user.contains(&b'/')
        && user != b".."
        && user != b"."
    {
        candidates.push(join_path(b"/etc/profiles/per-user", user));
    }

    let mut seen: Vec<std::path::PathBuf> = Vec::new();
    let mut count = 0usize;
    for candidate in candidates {
        let Ok(resolved) = fs::canonicalize(std::ffi::OsStr::from_bytes(&candidate)) else {
            continue;
        };
        if seen.contains(&resolved) {
            continue;
        }
        seen.push(resolved.clone());
        count += count_nix_profile(resolved.as_os_str().as_encoded_bytes());
    }
    count
}

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    let mut display = String::new();
    let mut total = 0usize;
    // xbps (Void Linux)
    crate::utils::scan_dir_while(c"/var/db/xbps", |name, dirfd| {
        if name.starts_with(b"pkgdb-") && name.ends_with(b".plist") {
            let mut path = [0u8; 256];
            if name.len() < path.len() {
                path[..name.len()].copy_from_slice(name);
                let fd = unsafe {
                    libc::openat(
                        dirfd,
                        path.as_ptr() as *const libc::c_char,
                        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK,
                    )
                };
                if fd >= 0 {
                    use std::os::unix::io::FromRawFd as _;
                    let f = unsafe { File::from_raw_fd(fd) };
                    // Anchor on the rare "ll" in "installed": anchoring on the
                    // leading "in" also matches every `<string>` opening tag,
                    // which floods the verifier with false positives.
                    let cnt = count_records(f, b"<string>installed</string>", [13, 14]);
                    if cnt > 0 {
                        append_count(&mut display, &mut total, cnt, "xbps");
                    }
                }
            }
            return false;
        }
        true
    });

    // pacman: package directories carry a `desc` file; stray
    // directories in the local DB are not packages.
    let pacman_cnt = {
        let path = pacman_db_path();
        match crate::utils::open_dir_bytes(&path) {
            Some(fd) => {
                let mut count = 0usize;
                crate::utils::scan_dir_fd_typed_while(fd, |name, dirfd, d_type| {
                    if crate::utils::entry_is_dir(dirfd, name, d_type)
                        && file_exists_at(dirfd, name, b"/desc")
                    {
                        count += 1;
                    }
                    true
                });
                crate::utils::close_fd(fd);
                count
            }
            None => 0,
        }
    };
    if pacman_cnt > 0 {
        append_count(&mut display, &mut total, pacman_cnt, "pacman");
    }

    // dpkg. Anchors on the "k " of "ok installed", not the leading
    // "\nS": on a real status file "\nS" also opens every Source:,
    // Section: and Size: field (2462 candidates for 800 packages),
    // while "k " occurs 1114 times, so the verifier runs half as often.
    let dpkg_cnt = count_records_path(
        "/var/lib/dpkg/status",
        b"\nStatus: install ok installed",
        [18, 19],
    );
    if dpkg_cnt > 0 {
        append_count(&mut display, &mut total, dpkg_cnt, "dpkg");
    }

    let mut flatpak_seen: Vec<Vec<u8>> = Vec::new();
    let mut flatpak_cnt = count_flatpak_at(b"/var/lib/flatpak", &mut flatpak_seen);
    // HOME via getenv bytes; invalid UTF-8 skips the user dir, as
    // env::var did. The dirfd chain avoids PathBuf joins.
    if let Some(home) = crate::utils::env_bytes(c"HOME")
        && !home.is_empty()
        && std::str::from_utf8(home).is_ok()
        && let Some(home_fd) = crate::utils::open_dir_bytes(home)
    {
        if let Some(fd) = crate::utils::open_dir_at(home_fd, b".local/share/flatpak") {
            flatpak_cnt += count_flatpak_dir(fd, &mut flatpak_seen);
            crate::utils::close_fd(fd);
        }
        crate::utils::close_fd(home_fd);
    }
    if flatpak_cnt > 0 {
        append_count(&mut display, &mut total, flatpak_cnt, "flatpak");
    }
    // snap
    let snap_dir: Option<&[u8]> = if crate::utils::is_dir_bytes(b"/snap") {
        Some(b"/snap")
    } else if crate::utils::is_dir_bytes(b"/var/lib/snapd/snap") {
        Some(b"/var/lib/snapd/snap")
    } else {
        None
    };
    if let Some(dir) = snap_dir {
        let mut cnt = 0usize;
        crate::utils::scan_dir_bytes_typed_while(dir, |name, dirfd, d_type| {
            if name != b"bin" && crate::utils::entry_is_dir(dirfd, name, d_type) {
                cnt += 1;
            }
            true
        });
        if cnt > 0 {
            append_count(&mut display, &mut total, cnt, "snap");
        }
    }

    // apk (Alpine)
    let apk_cnt = count_records_path("/lib/apk/db/installed", b"\nP:", [0, 1]);
    if apk_cnt > 0 {
        append_count(&mut display, &mut total, apk_cnt, "apk");
    }

    // emerge (Gentoo)
    {
        let mut cnt = 0usize;
        crate::utils::scan_dir_typed(c"/var/db/pkg", |name, dirfd, d_type| {
            if crate::utils::entry_is_dir(dirfd, name, d_type)
                && let Some(cat_fd) = crate::utils::open_dir_at(dirfd, name)
            {
                cnt += count_dirs_fd(cat_fd);
                crate::utils::close_fd(cat_fd);
            }
        });
        if cnt > 0 {
            append_count(&mut display, &mut total, cnt, "emerge");
        }
    }

    // eopkg (Solus)
    let eopkg_cnt = count_dirs(b"/var/lib/eopkg/package");
    if eopkg_cnt > 0 {
        append_count(&mut display, &mut total, eopkg_cnt, "eopkg");
    }

    // rpm (Fedora/openSUSE/...): minimal rpmdb.sqlite parse, no librpm and
    // no subprocess. Legacy Berkeley DB rpmdb has no cheap honest count and
    // is left unreported. /usr/lib/sysimage/rpm is the Fedora sysimage
    // location, tried only when the classic path yields nothing.
    let rpm_cnt = count_rpm_db(b"/var/lib/rpm/rpmdb.sqlite")
        .filter(|&count| count > 0)
        .or_else(|| count_rpm_db(b"/usr/lib/sysimage/rpm/rpmdb.sqlite"))
        .unwrap_or(0);
    if rpm_cnt > 0 {
        append_count(&mut display, &mut total, rpm_cnt, "rpm");
    }

    // rum (RakuOS): same rpmdb layout in its own location.
    if let Some(rum_cnt) = count_rpm_db(b"/var/lib/rakuos/rum-rpmdb/rpmdb.sqlite")
        && rum_cnt > 0
    {
        append_count(&mut display, &mut total, rum_cnt, "rum");
    }

    // crux: package records in /var/lib/pkg/db are blank-line separated.
    let crux_cnt = count_records_path("/var/lib/pkg/db", b"\n\n", [0, 1]);
    if crux_cnt > 0 {
        append_count(&mut display, &mut total, crux_cnt, "crux");
    }

    // kiss
    let kiss_cnt = count_pkg_dirs(b"/var/db/kiss/installed");
    if kiss_cnt > 0 {
        append_count(&mut display, &mut total, kiss_cnt, "kiss");
    }

    // pkgtool (Slackware)
    let pkgtool_cnt = count_pkg_files(b"/var/log/packages");
    if pkgtool_cnt > 0 {
        append_count(&mut display, &mut total, pkgtool_cnt, "pkgtool");
    }

    // porg
    let porg_cnt = count_pkg_files(b"/var/log/porg");
    if porg_cnt > 0 {
        append_count(&mut display, &mut total, porg_cnt, "porg");
    }

    // opkg (OpenWrt)
    let opkg_cnt = count_records_path("/usr/lib/opkg/status", b"\nPackage:", [1, 2]);
    if opkg_cnt > 0 {
        append_count(&mut display, &mut total, opkg_cnt, "opkg");
    }

    // sorcery (Source Mage)
    let sorcery_cnt = count_records_path("/var/state/sorcery/packages", b":installed:", [0, 1]);
    if sorcery_cnt > 0 {
        append_count(&mut display, &mut total, sorcery_cnt, "sorcery");
    }

    // cards (NuTyX)
    let cards_cnt = count_pkg_dirs(b"/var/lib/pkg/DB");
    if cards_cnt > 0 {
        append_count(&mut display, &mut total, cards_cnt, "cards");
    }

    // paludis (Exherbo)
    let paludis_cnt = count_paludis();
    if paludis_cnt > 0 {
        append_count(&mut display, &mut total, paludis_cnt, "paludis");
    }

    // pisi (Pardus/PisiLinux)
    let pisi_cnt = count_pkg_dirs(b"/var/lib/pisi/package");
    if pisi_cnt > 0 {
        append_count(&mut display, &mut total, pisi_cnt, "pisi");
    }

    // pkgsrc
    let pkgsrc_cnt = match env_absolute(c"PKG_DBDIR") {
        Some(dbdir) => count_pkg_dirs(dbdir),
        None => count_pkg_dirs(b"/usr/pkg/pkgdb"),
    };
    if pkgsrc_cnt > 0 {
        append_count(&mut display, &mut total, pkgsrc_cnt, "pkgsrc");
    }

    // linglong (deepin)
    let linglong_cnt = count_pkg_dirs(b"/var/lib/linglong/layers");
    if linglong_cnt > 0 {
        append_count(&mut display, &mut total, linglong_cnt, "linglong");
    }

    // pacstall
    let pacstall_cnt = count_pkg_files(b"/var/lib/pacstall/metadata");
    if pacstall_cnt > 0 {
        append_count(&mut display, &mut total, pacstall_cnt, "pacstall");
    }

    // tce (Tiny Core)
    let tce_cnt = count_pkg_files(b"/usr/local/tce.installed");
    if tce_cnt > 0 {
        append_count(&mut display, &mut total, tce_cnt, "tce");
    }

    // lpkg (Loc-OS): one package per line.
    let lpkg_cnt = count_records_path(
        "/opt/Loc-OS-LPKG/installed-lpkg/Listinstalled-lpkg.list",
        b"\n",
        [0, 0],
    );
    if lpkg_cnt > 0 {
        append_count(&mut display, &mut total, lpkg_cnt, "lpkg");
    }

    // lpkgbuild (Loc-OS)
    let lpkgbuild_cnt = count_pkg_files(b"/opt/Loc-OS-LPKG/lpkgbuild/remove");
    if lpkgbuild_cnt > 0 {
        append_count(&mut display, &mut total, lpkgbuild_cnt, "lpkgbuild");
    }

    // moss (AerynOS)
    let moss_cnt = count_moss();
    if moss_cnt > 0 {
        append_count(&mut display, &mut total, moss_cnt, "moss");
    }

    let home = home_dir();

    // nix / guix (profile manifests, no subprocess)
    let nix_cnt = count_nix(home);
    if nix_cnt > 0 {
        append_count(&mut display, &mut total, nix_cnt, "nix");
    }
    let guix_cnt = count_guix(home);
    if guix_cnt > 0 {
        append_count(&mut display, &mut total, guix_cnt, "guix");
    }

    // brew (Linuxbrew Cellar + Caskroom)
    let brew_cnt = count_brew();
    if brew_cnt > 0 {
        append_count(&mut display, &mut total, brew_cnt, "brew");
    }

    // am (system) / appman (user)
    let am_cnt = count_am_system();
    if am_cnt > 0 {
        append_count(&mut display, &mut total, am_cnt, "am");
    }

    if let Some(home) = home {
        let cargo_cnt = count_cargo(home);
        if cargo_cnt > 0 {
            append_count(&mut display, &mut total, cargo_cnt, "cargo");
        }

        let pipx_cnt = count_pipx(home);
        if pipx_cnt > 0 {
            append_count(&mut display, &mut total, pipx_cnt, "pipx");
        }

        let appman_cnt = count_appman(home);
        if appman_cnt > 0 {
            append_count(&mut display, &mut total, appman_cnt, "appman");
        }

        let appimage_cnt = count_appimages(home);
        if appimage_cnt > 0 {
            append_count(&mut display, &mut total, appimage_cnt, "appimage");
        }

        let soar_cnt = count_soar(home);
        if soar_cnt > 0 {
            append_count(&mut display, &mut total, soar_cnt, "soar");
        }

        let install_release_cnt = count_install_release(home);
        if install_release_cnt > 0 {
            append_count(
                &mut display,
                &mut total,
                install_release_cnt,
                "install-release",
            );
        }
    }

    if display.is_empty() {
        None
    } else {
        let mut vars = FastMap::with_capacity(2);
        vars.insert("count".into(), display.clone());
        vars.insert("total".into(), total.to_string());
        Some((display, vars))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    struct ShortReads<'a>(&'a [u8], usize);

    impl Read for ShortReads<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = buf.len().min(self.1);
            self.0.read(&mut buf[..len])
        }
    }

    #[test]
    fn counts_adjacent_markers_across_vector_and_read_boundaries() {
        let marker = b"<key>pkgver</key>";
        let mut input = vec![b'v'; 64 * 1024 - 5];
        input.extend_from_slice(marker);
        input.extend_from_slice(marker);
        input.extend_from_slice(&marker[..marker.len() - 1]);
        for size in [1, 7, 16, 31, 64 * 1024] {
            assert_eq!(
                count_records(ShortReads(&input, size), marker, [7, 8]),
                2,
                "read size {size}"
            );
        }
        assert_eq!(
            count_records(
                &b"\nPackage:first\nPackage:second\nPackag"[..],
                b"\nPackage:",
                [0, 1]
            ),
            2
        );
    }

    #[test]
    fn rejects_anchor_only_candidates_and_checks_every_vector_lane() {
        fn check<const N: usize>(marker: &[u8; N], anchors: [usize; 2]) {
            // Past the widest unrolled block (128 starts) so every
            // chunk position and drain boundary is exercised.
            for offset in 0..160 {
                let mut input = vec![b'!'; offset + N + 32];
                for (i, &anchor) in anchors.iter().enumerate() {
                    input[offset + anchor] = marker[anchor];
                    assert_eq!(
                        count_records(input.as_slice(), marker, anchors),
                        0,
                        "lane {offset}, anchors {}",
                        i + 1
                    );
                }
                input[offset..offset + N].copy_from_slice(marker);
                assert_eq!(
                    count_records(input.as_slice(), marker, anchors),
                    1,
                    "lane {offset}"
                );
                input.truncate(offset + N);
                assert_eq!(
                    count_records(input.as_slice(), marker, anchors),
                    1,
                    "EOF at {offset}"
                );
            }
        }
        check(b"<key>pkgver</key>", [7, 8]);
        check(b"\nPackage:", [0, 1]);
        check(b"<string>installed</string>", [13, 14]);
        check(b"\nStatus: install ok installed", [18, 19]);
    }

    #[test]
    fn counts_same_byte_anchor_across_read_boundaries() {
        let marker = b"<string>installed</string>";
        let mut input = vec![b'.'; 64 * 1024 - 7];
        input.extend_from_slice(marker);
        input.extend_from_slice(marker);
        input.extend_from_slice(&marker[..marker.len() - 1]);
        for size in [1, 7, 16, 31, 64 * 1024] {
            assert_eq!(
                count_records(ShortReads(&input, size), marker, [13, 14]),
                2,
                "read size {size}"
            );
        }
    }

    #[test]
    fn pacman_conf_byte_scan_matches_line_parse() {
        assert_eq!(
            pacman_db_path_from_conf(b"#DBPath = /nope\n[options]\nDBPath = /var/lib/pacman/\n"),
            Some(b"/var/lib/pacman/local".to_vec())
        );
        assert_eq!(
            pacman_db_path_from_conf(b"  DBPath=/custom/db  \nDBPath = /later\n"),
            Some(b"/custom/db/local".to_vec())
        );
        assert_eq!(pacman_db_path_from_conf(b"DBPath = \n"), None);
        assert_eq!(pacman_db_path_from_conf(b"RootDir = /\n"), None);
    }

    #[test]
    fn flatpak_and_count_dirs_preserve_counting_semantics() {
        let base = std::env::temp_dir().join(format!("omni-fetch-pkg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mk = |rel: &str| {
            let dir = base.join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        // Counted: app + runtime with an active branch.
        std::fs::write(mk("app/org.example.App/x86_64/stable").join("active"), "").unwrap();
        std::fs::write(
            mk("runtime/org.freedesktop.Platform/x86_64/23.08").join("active"),
            "",
        )
        .unwrap();
        // Skipped: .Locale id, id without active, plain file id.
        std::fs::write(
            mk("app/org.example.App.Locale/x86_64/stable").join("active"),
            "",
        )
        .unwrap();
        mk("app/com.example.NoActive/x86_64/stable");
        std::fs::write(base.join("app/plain-file"), "").unwrap();
        // Symlink to a counted app must not count again (no link follow
        // in the directory checks, as with DirEntry::file_type).
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("app/org.example.App"), base.join("app/link"))
            .unwrap();

        let mut seen = Vec::new();
        assert_eq!(
            count_flatpak_at(base.as_os_str().as_encoded_bytes(), &mut seen),
            2
        );
        // Second scope with the same ids counts nothing new.
        assert_eq!(
            count_flatpak_at(base.as_os_str().as_encoded_bytes(), &mut seen),
            0
        );
        // app/ holds 4 real dirs (App, Locale, NoActive) + runtime sibling;
        // count_dirs on app: App, App.Locale, NoActive = 3, symlink excluded.
        assert_eq!(
            count_dirs(base.join("app").as_os_str().as_encoded_bytes()),
            3
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn record_needles_for_new_managers() {
        // lpkg: one package per line.
        assert_eq!(count_records(&b"a\nb\nc\n"[..], b"\n", [0, 0]), 3);
        // crux: blank-line separated records.
        assert_eq!(
            count_records(&b"name\na\n\nname\nb\n\n"[..], b"\n\n", [0, 1]),
            2
        );
        // opkg / sorcery markers.
        assert_eq!(
            count_records(
                &b"Package: a\nDescription: Package: x\nPackage: b\n"[..],
                b"\nPackage:",
                [1, 2]
            ),
            2
        );
        assert_eq!(
            count_records(
                &b"a:installed:1\nb:installed:1\n"[..],
                b":installed:",
                [0, 1]
            ),
            2
        );
    }

    #[test]
    fn guix_manifest_dedups_store_hashes() {
        let hash_a = "0123456789abcdfghijklmnpqrsvwxyz";
        // Reversing the alphabet keeps every character in the alphabet.
        let hash_b: String = hash_a.chars().rev().collect();
        let manifest = format!(
            "(manifest (entries (list (manifest-entry (name \"a\") \
             (output \"out\") (item \"/gnu/store/{hash_a}-a-1.0\")) \
             (manifest-entry (name \"b\") (item \"/gnu/store/{hash_b}-b-2.0\")) \
             (manifest-entry (name \"a-lib\") (item \"/gnu/store/{hash_a}-a-1.0-lib\")) \
             (manifest-entry (name \"junk\") (item \"/gnu/store/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee-x\")))))"
        );
        assert_eq!(count_guix_manifest_bytes(manifest.as_bytes()), 2);
        assert_eq!(count_guix_manifest_bytes(b"no store paths here"), 0);
        assert!(is_store_hash(hash_a.as_bytes()));
        assert!(!is_store_hash(b"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"));
    }

    #[test]
    fn nix_manifest_json_counts_active_elements() {
        // v3: array of elements, one inactive.
        let v3 = br#"{"version":3,"elements":[
            {"active":true,"attrPath":"hello","storePaths":["/nix/store/x-hello"]},
            {"active":false,"attrPath":"old","storePaths":["/nix/store/y-old"]},
            {"attrPath":"git","storePaths":["/nix/store/z-git"]}]}"#;
        assert_eq!(count_nix_manifest_json(v3), Some(2));
        // v2: object keyed by name.
        let v2 = br#"{"version":2,"elements":{
            "hello":{"active":true,"storePaths":["/nix/store/x"]},
            "git":{"storePaths":["/nix/store/y"]}}}"#;
        assert_eq!(count_nix_manifest_json(v2), Some(2));
        assert_eq!(count_nix_manifest_json(br#"{"version":3}"#), None);
        assert_eq!(count_nix_manifest_json(b"not json"), None);
    }

    #[test]
    fn nix_manifest_nix_counts_out_paths() {
        let hash = "0123456789abcdfghijklmnpqrsvwxyz";
        let manifest = format!(
            "[ {{ meta = {{ }}; name = \"hello-1.0\"; \
             outPath = \"/nix/store/{hash}-hello-1.0\"; outputs = [ \"out\" ]; }} \
             {{ name = \"git-2.0\"; outPath=\"/nix/store/{hash}-git-2.0\"; }} ]"
        );
        // Same hash twice still counts two elements: outPath entries, not
        // unique hashes.
        assert_eq!(count_nix_manifest_nix(manifest.as_bytes()), 2);
        // Plain list of store paths falls back to unique hashes.
        let list = format!("[ \"/nix/store/{hash}-a\" \"/nix/store/{hash}-a\" ]");
        assert_eq!(count_nix_manifest_nix(list.as_bytes()), 1);
    }

    #[test]
    fn json_and_cargo_parsers_count_keys() {
        assert_eq!(
            json_top_object_key_count(br#"{"a":{"x":1},"b":[1,{"y":"}"}],"c":"d"}"#),
            Some(3)
        );
        assert_eq!(json_top_object_key_count(br#"{}"#), Some(0));
        assert_eq!(json_top_object_key_count(br#"{"a":1} trailing"#), None);
        assert_eq!(
            count_cargo_crates2(
                br#"{"installs":{"ripgrep 14.0 (registry+https://x)":{"bins":["rg"]},
                "fd-find 10.0 (registry+https://x)":{"bins":["fd"]}},"v":1}"#
            ),
            Some(2)
        );
        assert_eq!(
            count_crates_toml(
                b"[v1]\n\"ripgrep 14.0 (registry+https://x)\" = [\"rg\"]\n\
                  \"fd-find 10.0 (registry+https://x)\" = [\"fd\"]\n"
            ),
            2
        );
    }

    #[test]
    fn appimage_magic_requires_elf_ai_marker() {
        let mut header = [0u8; 16];
        header[..4].copy_from_slice(b"\x7fELF");
        header[8] = b'A';
        header[9] = b'I';
        header[10] = 2;
        assert!(is_appimage_magic(&header));
        header[10] = 1;
        assert!(is_appimage_magic(&header));
        header[10] = 0;
        assert!(!is_appimage_magic(&header));
        header[10] = 2;
        header[9] = b'X';
        assert!(!is_appimage_magic(&header));
        assert!(!is_appimage_magic(&header[..10]));
    }

    #[test]
    fn sqlite_column_index_skips_constraints() {
        let sql = b"CREATE TABLE packages (pkg_id TEXT, \"pkg_name\" TEXT, \
                    is_installed INTEGER, PRIMARY KEY (pkg_id, pkg_name))";
        assert_eq!(sqlite_column_index(sql, "pkg_id"), Some(0));
        assert_eq!(sqlite_column_index(sql, "pkg_name"), Some(1));
        assert_eq!(sqlite_column_index(sql, "is_installed"), Some(2));
        assert_eq!(sqlite_column_index(sql, "missing"), None);
        let sql = b"CREATE TABLE t (a VARCHAR(10), b DECIMAL(10,2), c TEXT)";
        assert_eq!(sqlite_column_index(sql, "c"), Some(2));
    }

    // --- Synthetic SQLite databases -------------------------------------

    const TEST_PAGE: usize = 512;

    fn test_varint(mut value: u64) -> Vec<u8> {
        let mut bytes = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value > 0 {
            bytes.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        bytes.reverse();
        bytes
    }

    enum TestVal<'a> {
        Text(&'a [u8]),
        Int(i64),
    }

    fn test_record(values: &[TestVal<'_>]) -> Vec<u8> {
        let mut serials = Vec::new();
        let mut body = Vec::new();
        for value in values {
            match value {
                TestVal::Text(text) => {
                    serials.extend(test_varint(13 + 2 * text.len() as u64));
                    body.extend_from_slice(text);
                }
                TestVal::Int(int) => {
                    serials.push(1); // 1-byte signed
                    body.push(*int as u8);
                }
            }
        }
        let header_len = serials.len() + 1;
        assert!(header_len < 128);
        let mut record = vec![header_len as u8];
        record.extend(serials);
        record.extend(body);
        record
    }

    fn test_page(page_type: u8, cells: &[Vec<u8>], rightmost: Option<u32>, first: bool) -> Vec<u8> {
        let mut page = vec![0u8; TEST_PAGE];
        let header = if first { 100 } else { 0 };
        let header_len = if matches!(page_type, 0x02 | 0x05) {
            12
        } else {
            8
        };
        page[header] = page_type;
        page[header + 3..header + 5].copy_from_slice(&(cells.len() as u16).to_be_bytes());
        if let Some(rightmost) = rightmost {
            page[header + 8..header + 12].copy_from_slice(&rightmost.to_be_bytes());
        }
        let mut content_start = TEST_PAGE;
        for (i, cell) in cells.iter().enumerate() {
            content_start -= cell.len();
            page[content_start..content_start + cell.len()].copy_from_slice(cell);
            let at = header + header_len + i * 2;
            page[at..at + 2].copy_from_slice(&(content_start as u16).to_be_bytes());
        }
        page[header + 5..header + 7].copy_from_slice(&(content_start as u16).to_be_bytes());
        page
    }

    fn test_index_cell(record: Vec<u8>) -> Vec<u8> {
        let mut cell = test_varint(record.len() as u64);
        cell.extend(record);
        cell
    }

    fn name_record(key: &[u8], hnum: i64) -> Vec<u8> {
        test_index_cell(test_record(&[
            TestVal::Text(key),
            TestVal::Int(hnum),
            TestVal::Int(0),
        ]))
    }

    /// Database whose `Name` table (root page 2) is the given page image,
    /// plus any extra pages after it.
    fn test_rpm_db(name_page: Vec<u8>, extra_pages: &[Vec<u8>]) -> Vec<u8> {
        let sql = b"CREATE TABLE Name (key TEXT PRIMARY KEY, hnum INTEGER NOT NULL, idx INTEGER NOT NULL) WITHOUT ROWID";
        let schema_record = test_record(&[
            TestVal::Text(b"table"),
            TestVal::Text(b"Name"),
            TestVal::Text(b"Name"),
            TestVal::Int(2),
            TestVal::Text(sql),
        ]);
        let mut schema_cell = test_varint(schema_record.len() as u64);
        schema_cell.extend(test_varint(1)); // rowid
        schema_cell.extend(schema_record);
        let mut db = test_page(0x0d, &[schema_cell], None, true);
        db[..16].copy_from_slice(b"SQLite format 3\0");
        db[16..18].copy_from_slice(&(TEST_PAGE as u16).to_be_bytes());
        db[28..32].copy_from_slice(&((2 + extra_pages.len()) as u32).to_be_bytes());
        db[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8 encoding
        db.extend(name_page);
        for page in extra_pages {
            db.extend(page);
        }
        db
    }

    #[test]
    fn rpm_sqlite_counts_name_rows_minus_gpg_pubkey() {
        // Leaf index B-tree (WITHOUT ROWID), duplicate name counts twice.
        let leaf = test_page(
            0x0a,
            &[
                name_record(b"bash", 1),
                name_record(b"bash", 2),
                name_record(b"gpg-pubkey", 3),
                name_record(b"coreutils", 4),
            ],
            None,
            false,
        );
        let db = test_rpm_db(leaf, &[]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_rpm_table(&parsed), Some(3));

        // Interior index page: its own cell is a row too, children and the
        // rightmost pointer hold the rest.
        let mut interior_cell = 3u32.to_be_bytes().to_vec();
        interior_cell.extend(name_record(b"middle", 1));
        let interior = test_page(0x02, &[interior_cell], Some(4), false);
        let left = test_page(0x0a, &[name_record(b"aaa", 1)], None, false);
        let right = test_page(
            0x0a,
            &[name_record(b"zzz", 1), name_record(b"gpg-pubkey", 2)],
            None,
            false,
        );
        let db = test_rpm_db(interior, &[left, right]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_rpm_table(&parsed), Some(3));

        // Garbage is rejected, not guessed.
        assert!(SqliteDb::new(b"not a database at all", None).is_none());
    }

    /// Database whose rowid table `packages` (root page 2, the
    /// FreeBSD pkg layout) is the given page image, plus extra
    /// pages after it.
    fn test_pkg_db(packages_page: Vec<u8>, extra_pages: &[Vec<u8>]) -> Vec<u8> {
        let sql = b"CREATE TABLE packages (id INTEGER PRIMARY KEY, origin TEXT, \
                    name TEXT, version TEXT)";
        let schema_record = test_record(&[
            TestVal::Text(b"table"),
            TestVal::Text(b"packages"),
            TestVal::Text(b"packages"),
            TestVal::Int(2),
            TestVal::Text(sql),
        ]);
        let mut schema_cell = test_varint(schema_record.len() as u64);
        schema_cell.extend(test_varint(1)); // rowid
        schema_cell.extend(schema_record);
        let mut db = test_page(0x0d, &[schema_cell], None, true);
        db[..16].copy_from_slice(b"SQLite format 3\0");
        db[16..18].copy_from_slice(&(TEST_PAGE as u16).to_be_bytes());
        db[28..32].copy_from_slice(&((2 + extra_pages.len()) as u32).to_be_bytes());
        db[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8 encoding
        db.extend(packages_page);
        for page in extra_pages {
            db.extend(page);
        }
        db
    }

    fn package_record(rowid: u64, name: &[u8]) -> Vec<u8> {
        // id is the rowid alias, so its record value is NULL; the
        // synthetic record carries a small int instead, which the
        // row counter does not inspect.
        let record = test_record(&[
            TestVal::Int(rowid as i64),
            TestVal::Text(b"ports-mgmt/pkg"),
            TestVal::Text(name),
            TestVal::Text(b"2.9.2"),
        ]);
        let mut cell = test_varint(record.len() as u64);
        cell.extend(test_varint(rowid));
        cell.extend(record);
        cell
    }

    #[test]
    fn sqlite_counts_pkg_packages_rows() {
        // Leaf table B-tree.
        let leaf = test_page(
            0x0d,
            &[
                package_record(1, b"pkg"),
                package_record(2, b"FreeBSD-runtime"),
                package_record(3, b"FreeBSD-clibs"),
            ],
            None,
            false,
        );
        let db = test_pkg_db(leaf, &[]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_sqlite_rows(&parsed, "packages"), Some(3));
        // A missing table is unavailable, not zero.
        assert_eq!(count_sqlite_rows(&parsed, "deps"), None);

        // Interior table page: cells are child pointers with
        // rowid keys and hold no row themselves.
        let mut interior_cell = 3u32.to_be_bytes().to_vec();
        interior_cell.extend(test_varint(2));
        let interior = test_page(0x05, &[interior_cell], Some(4), false);
        let left = test_page(
            0x0d,
            &[package_record(1, b"pkg"), package_record(2, b"bash")],
            None,
            false,
        );
        let right = test_page(0x0d, &[package_record(3, b"vim")], None, false);
        let db = test_pkg_db(interior, &[left, right]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_sqlite_rows(&parsed, "packages"), Some(3));
    }

    #[test]
    #[ignore = "manual bench: OMNI_PKG_BENCH_DB=/path/local.sqlite"]
    fn bench_count_sqlite_rows() {
        let path = std::env::var("OMNI_PKG_BENCH_DB").expect("bench db path");
        let bytes = std::fs::read(&path).expect("read bench db");
        let parsed = SqliteDb::new(&bytes, None).unwrap();
        assert_eq!(count_sqlite_rows(&parsed, "packages"), Some(500));
        let mut times = Vec::new();
        for _ in 0..300 {
            let started = std::time::Instant::now();
            let parsed = SqliteDb::new(&bytes, None).unwrap();
            assert_eq!(count_sqlite_rows(&parsed, "packages"), Some(500));
            times.push(started.elapsed());
        }
        times.sort_unstable();
        eprintln!(
            "count_sqlite_rows median {:?} min {:?}",
            times[times.len() / 2],
            times[0]
        );
        let mut times = Vec::new();
        for _ in 0..300 {
            let started = std::time::Instant::now();
            let rows = with_sqlite_db(path.as_bytes(), |db| count_sqlite_rows(db, "packages"));
            assert_eq!(rows, Some(500));
            times.push(started.elapsed());
        }
        times.sort_unstable();
        eprintln!(
            "with_sqlite_db+count median {:?} min {:?}",
            times[times.len() / 2],
            times[0]
        );
    }

    #[test]
    fn sqlite_wal_page1_supplies_text_encoding() {
        // A database that has never been checkpointed keeps an
        // unfinished header in the main file (encoding 0); the
        // real page 1, encoding included, is only in the WAL.
        let leaf = test_page(0x0d, &[package_record(1, b"pkg")], None, false);
        let mut db = test_pkg_db(leaf, &[]);
        let page1 = db[..TEST_PAGE].to_vec();
        db[56..60].copy_from_slice(&0u32.to_be_bytes());
        assert!(SqliteDb::new(&db, None).is_none());

        let mut wal = vec![0u8; 32];
        wal[0..4].copy_from_slice(&0x377f_0682u32.to_be_bytes());
        wal[4..8].copy_from_slice(&3_007_000u32.to_be_bytes());
        wal[8..12].copy_from_slice(&(TEST_PAGE as u32).to_be_bytes());
        wal[16..20].copy_from_slice(&7u32.to_be_bytes());
        wal[20..24].copy_from_slice(&9u32.to_be_bytes());
        let mut checksum = sqlite_wal_checksum(&wal[..24], (0, 0), false);
        wal[24..28].copy_from_slice(&checksum.0.to_be_bytes());
        wal[28..32].copy_from_slice(&checksum.1.to_be_bytes());
        let mut frame = Vec::new();
        frame.extend(1u32.to_be_bytes()); // page 1
        frame.extend(2u32.to_be_bytes()); // commit, 2 pages total
        frame.extend(7u32.to_be_bytes());
        frame.extend(9u32.to_be_bytes());
        checksum = sqlite_wal_checksum(&frame[..8], checksum, false);
        checksum = sqlite_wal_checksum(&page1, checksum, false);
        frame.extend(checksum.0.to_be_bytes());
        frame.extend(checksum.1.to_be_bytes());
        frame.extend(page1);
        wal.extend(frame);

        let parsed = SqliteDb::new(&db, Some(&wal)).unwrap();
        assert_eq!(count_sqlite_rows(&parsed, "packages"), Some(1));
    }

    #[test]
    fn rpm_sqlite_rejects_malformed_columns_after_key() {
        // The key is readable, but the final integer is missing its byte.
        let truncated = test_index_cell(vec![4, 15, 9, 1, b'x']);
        let leaf = test_page(0x0a, &[name_record(b"bash", 1), truncated], None, false);
        let db = test_rpm_db(leaf, &[]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_rpm_table(&parsed), None);

        // Reading past the header would turn the last serial into type 9.
        assert!(sqlite_record(&[3, 15, 0x80, 9], &mut |_| true).is_none());
    }

    #[test]
    fn rpm_sqlite_wal_overlay_uses_committed_frames_only() {
        let leaf = test_page(0x0a, &[name_record(b"bash", 1)], None, false);
        let db = test_rpm_db(leaf, &[]);

        let wal_page = |keys: &[&[u8]]| {
            let cells: Vec<Vec<u8>> = keys.iter().map(|key| name_record(key, 1)).collect();
            test_page(0x0a, &cells, None, false)
        };
        let mut wal = vec![0u8; 32];
        wal[0..4].copy_from_slice(&0x377f_0682u32.to_be_bytes());
        wal[4..8].copy_from_slice(&3_007_000u32.to_be_bytes());
        wal[8..12].copy_from_slice(&(TEST_PAGE as u32).to_be_bytes());
        wal[16..20].copy_from_slice(&7u32.to_be_bytes());
        wal[20..24].copy_from_slice(&9u32.to_be_bytes());
        let mut checksum = sqlite_wal_checksum(&wal[..24], (0, 0), false);
        wal[24..28].copy_from_slice(&checksum.0.to_be_bytes());
        wal[28..32].copy_from_slice(&checksum.1.to_be_bytes());

        let mut add_frame = |wal: &mut Vec<u8>, page: Vec<u8>, commit: bool| {
            let mut frame = Vec::new();
            frame.extend(2u32.to_be_bytes()); // page 2
            frame.extend(if commit { 2u32 } else { 0 }.to_be_bytes());
            frame.extend(7u32.to_be_bytes());
            frame.extend(9u32.to_be_bytes());
            checksum = sqlite_wal_checksum(&frame[..8], checksum, false);
            checksum = sqlite_wal_checksum(&page, checksum, false);
            frame.extend(checksum.0.to_be_bytes());
            frame.extend(checksum.1.to_be_bytes());
            frame.extend(page);
            wal.extend(frame);
        };
        // Committed frame replaces page 2 with two packages...
        add_frame(&mut wal, wal_page(&[b"bash", b"vim"]), true);
        // ...an uncommitted frame after it must be ignored.
        add_frame(&mut wal, wal_page(&[b"only"]), false);

        let parsed = SqliteDb::new(&db, Some(&wal)).unwrap();
        assert_eq!(count_rpm_table(&parsed), Some(2));
        // Without the WAL the main file still shows one package.
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_rpm_table(&parsed), Some(1));
    }

    #[test]
    fn sqlite_crafted_databases_hit_limits_not_hangs() {
        // UTF-16 encoding is refused instead of miscounted.
        let leaf = test_page(0x0a, &[name_record(b"bash", 1)], None, false);
        let mut db = test_rpm_db(leaf, &[]);
        db[56..60].copy_from_slice(&2u32.to_be_bytes());
        assert!(SqliteDb::new(&db, None).is_none());

        // A record header claiming more columns than the cap.
        let mut payload = Vec::new();
        payload.extend(test_varint(3000));
        payload.resize(3000, 0);
        assert!(sqlite_record(&payload, &mut |_| true).is_none());
        // Serial type claiming an absurd blob length.
        let mut payload = vec![9u8];
        payload.extend(test_varint(u64::MAX - 1));
        assert!(sqlite_record(&payload, &mut |_| true).is_none());

        // Self-referential interior page: depth/budget caps stop it.
        let mut cell = 2u32.to_be_bytes().to_vec();
        cell.extend(name_record(b"loop", 1));
        let interior = test_page(0x02, &[cell], Some(2), false);
        let db = test_rpm_db(interior, &[]);
        let parsed = SqliteDb::new(&db, None).unwrap();
        assert_eq!(count_rpm_table(&parsed), None);
    }
}
