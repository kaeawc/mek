//! A QR code (ISO/IEC 18004) of bytes, for an authenticator app to scan the `otpauth://` link: byte mode,
//! error correction level M, the smallest version that holds the text, and a mask with a low penalty. The account pages draw its modules; mek keeps nothing of it.
//!
//! Written after Project Nayuki's QR Code generator (MIT), cut to what mek needs. No crate: the QR crates
//! bring image or SVG writers mek doesn't use.
//!
//! The text's length is checked against [`MOST`] before any arithmetic; every other size is the code's own.

/// Error correction codewords in each block at level M, by version.
const ECC_PER_BLOCK: [u8; 41] = [
    0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    28, 28, 28, 28, 28, 28, 28,
];

/// Error correction blocks at level M, by version.
const BLOCKS: [u8; 41] = [
    0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40,
    43, 45, 47, 49,
];

/// Level M's two format bits.
const LEVEL_M: u32 = 0;

/// What is too long for a QR code at level M.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the text is over the {0} bytes a QR code holds at level M")]
pub struct TooLong(pub usize);

/// The most bytes a code holds: version 40 at level M.
pub const MOST: usize = 2331;

/// A QR code: `size` × `size` modules, dark or light, without the quiet zone around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    version: u8,
    size: usize,
    mask: u8,
    modules: Vec<bool>,
    /// Function patterns, which masks and data skip.
    function: Vec<bool>,
}

impl Qr {
    /// Its version, 1 to 40.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Modules on a side.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The mask it is drawn with, 0 to 7.
    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Whether the module at column `x`, row `y` is dark.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.modules[y * self.size + x]
    }

    /// Rows of `0` and `1`, top to bottom: what the account pages draw.
    pub fn rows(&self) -> Vec<String> {
        (0..self.size).map(|y| (0..self.size).map(|x| if self.dark(x, y) { '1' } else { '0' }).collect()).collect()
    }
}

/// Modules a version has for data and error correction, after its function patterns.
fn raw_modules(version: usize) -> usize {
    let v = version;
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let align = v / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n
}

/// Data codewords a version holds at level M.
fn data_codewords(version: usize) -> usize {
    raw_modules(version) / 8 - usize::from(ECC_PER_BLOCK[version]) * usize::from(BLOCKS[version])
}

/// Bits of the byte count in byte mode.
fn count_bits(version: usize) -> usize {
    if version <= 9 { 8 } else { 16 }
}

/// Encodes `text` as the smallest version at level M, with the best mask.
pub fn encode(text: &[u8]) -> Result<Qr, TooLong> {
    encode_with(text, None)
}

/// [`encode`], with the mask given rather than chosen.
pub fn encode_with(text: &[u8], mask: Option<u8>) -> Result<Qr, TooLong> {
    if text.len() > MOST {
        return Err(TooLong(MOST));
    }
    let version = (1..=40).find(|&v| 4 + count_bits(v) + text.len() * 8 <= data_codewords(v) * 8).ok_or(TooLong(MOST))?;
    let capacity = data_codewords(version) * 8;
    let mut bits = Bits::default();
    bits.push(0b0100, 4);
    bits.push(u32::try_from(text.len()).map_err(|_| TooLong(MOST))?, count_bits(version));
    for &b in text {
        bits.push(u32::from(b), 8);
    }
    bits.push(0, (capacity - bits.0.len()).min(4));
    bits.push(0, (8 - bits.0.len() % 8) % 8);
    let mut pad = [0xEC_u32, 0x11].into_iter().cycle();
    while bits.0.len() < capacity {
        bits.push(pad.next().unwrap_or(0xEC), 8);
    }
    let data: Vec<u8> = bits.0.chunks(8).map(|c| c.iter().fold(0_u8, |acc, &b| (acc << 1) | u8::from(b))).collect();
    let codewords = with_ecc(&data, version);

    let size = version * 4 + 17;
    let mut qr = Qr {
        version: u8::try_from(version).unwrap_or(40),
        size,
        mask: 0,
        modules: vec![false; size * size],
        function: vec![false; size * size],
    };
    qr.draw_function_patterns();
    qr.draw_codewords(&codewords);
    let mask = match mask {
        Some(m) => m % 8,
        None => (0..8_u8)
            .min_by_key(|&m| {
                qr.apply_mask(m);
                qr.draw_format(m);
                let p = qr.penalty();
                qr.apply_mask(m);
                p
            })
            .unwrap_or(0),
    };
    qr.mask = mask;
    qr.apply_mask(mask);
    qr.draw_format(mask);
    Ok(qr)
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn push(&mut self, value: u32, len: usize) {
        for i in (0..len).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
    }
}

/// The data split into blocks, each with its Reed-Solomon codewords, interleaved.
fn with_ecc(data: &[u8], version: usize) -> Vec<u8> {
    let blocks = usize::from(BLOCKS[version]);
    let ecc_len = usize::from(ECC_PER_BLOCK[version]);
    let raw = raw_modules(version) / 8;
    let short = blocks - raw % blocks;
    let short_len = raw / blocks;
    let divisor = rs_divisor(ecc_len);
    let mut split = Vec::with_capacity(blocks);
    let mut at = 0;
    for i in 0..blocks {
        let len = short_len - ecc_len + usize::from(i >= short);
        let mut block = data[at..at + len].to_vec();
        at += len;
        let ecc = rs_remainder(&block, &divisor);
        if i < short {
            block.push(0);
        }
        block.extend(ecc);
        split.push(block);
    }
    let mut out = Vec::with_capacity(raw);
    for i in 0..=short_len {
        for (j, block) in split.iter().enumerate() {
            // The short blocks' placeholder byte isn't sent.
            if i != short_len - ecc_len || j >= short {
                out.push(block[i]);
            }
        }
    }
    out
}

/// GF(256) with the polynomial 0x11D.
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u8 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ (if z >> 7 == 1 { 0x1D } else { 0 });
        if (y >> i) & 1 == 1 {
            z ^= x;
        }
    }
    z
}

fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0_u8; degree];
    result[degree - 1] = 1;
    let mut root: u8 = 1;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0_u8; divisor.len()];
    for &b in data {
        let factor = b ^ result[0];
        result.remove(0);
        result.push(0);
        for (r, &d) in result.iter_mut().zip(divisor) {
            *r ^= gf_mul(d, factor);
        }
    }
    result
}

impl Qr {
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        self.modules[i] = dark;
        self.function[i] = true;
    }

    fn draw_function_patterns(&mut self) {
        let size = self.size;
        for i in 0..size {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        self.draw_finder(3, 3);
        self.draw_finder(size - 4, 3);
        self.draw_finder(3, size - 4);
        let positions = self.alignment_positions();
        let n = positions.len();
        for (i, &x) in positions.iter().enumerate() {
            for (j, &y) in positions.iter().enumerate() {
                let corner = (i == 0 && (j == 0 || j + 1 == n)) || (i + 1 == n && j == 0);
                if !corner {
                    self.draw_alignment(x, y);
                }
            }
        }
        // Reserve the format areas; their bits come with the mask.
        self.draw_format(0);
        self.draw_version();
    }

    fn draw_finder(&mut self, cx: usize, cy: usize) {
        for dy in -4_i32..=4 {
            for dx in -4_i32..=4 {
                let dist = dx.abs().max(dy.abs());
                let (Some(x), Some(y)) = (cx.checked_add_signed(dx as isize), cy.checked_add_signed(dy as isize)) else { continue };
                if x < self.size && y < self.size {
                    self.set(x, y, dist != 2 && dist != 4);
                }
            }
        }
    }

    fn draw_alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2_i32..=2 {
            for dx in -2_i32..=2 {
                let x = cx.saturating_add_signed(dx as isize);
                let y = cy.saturating_add_signed(dy as isize);
                self.set(x, y, dx.abs().max(dy.abs()) != 1);
            }
        }
    }

    fn alignment_positions(&self) -> Vec<usize> {
        let v = usize::from(self.version);
        if v == 1 {
            return Vec::new();
        }
        let count = v / 7 + 2;
        let step = (v * 8 + count * 3 + 5) / (count * 4 - 4) * 2;
        let mut result = vec![6];
        let mut pos = self.size - 7;
        let mut rest = Vec::with_capacity(count - 1);
        for _ in 0..count - 1 {
            rest.push(pos);
            pos = pos.saturating_sub(step);
        }
        rest.reverse();
        result.extend(rest);
        result
    }

    fn draw_format(&mut self, mask: u8) {
        let data = (LEVEL_M << 3) | u32::from(mask);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let bit = |i: usize| (bits >> i) & 1 == 1;
        for i in 0..=5 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        let size = self.size;
        for i in 0..8 {
            self.set(size - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, size - 15 + i, bit(i));
        }
        self.set(8, size - 8, true);
    }

    fn draw_version(&mut self) {
        let v = u32::from(self.version);
        if v < 7 {
            return;
        }
        let mut rem = v;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = (v << 12) | rem;
        for i in 0..18 {
            let dark = (bits >> i) & 1 == 1;
            let a = self.size - 11 + i % 3;
            let b = i / 3;
            self.set(a, b, dark);
            self.set(b, a, dark);
        }
    }

    fn draw_codewords(&mut self, codewords: &[u8]) {
        let size = self.size;
        let mut i = 0;
        let mut right = size - 1;
        loop {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = right - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    let at = y * size + x;
                    if !self.function[at] && i < codewords.len() * 8 {
                        self.modules[at] = (codewords[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }
                }
            }
            if right < 2 {
                break;
            }
            right -= 2;
        }
    }

    /// Flips the data modules the mask names: twice is no change.
    fn apply_mask(&mut self, mask: u8) {
        for y in 0..self.size {
            for x in 0..self.size {
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                let at = y * self.size + x;
                if flip && !self.function[at] {
                    self.modules[at] ^= true;
                }
            }
        }
    }

    /// The standard's penalty: runs, 2×2 blocks, finder-like patterns, and the balance of dark modules. The
    /// finder-like rule counts only the pattern at one module a unit, not scaled runs, so the mask can
    /// differ from another encoder's; any mask reads.
    fn penalty(&self) -> usize {
        let size = self.size;
        let mut score = 0;
        let line = |get: &dyn Fn(usize) -> bool| -> usize {
            let mut s = 0;
            let mut run = 1;
            for i in 1..size {
                if get(i) == get(i - 1) {
                    run += 1;
                } else {
                    if run >= 5 {
                        s += run - 2;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                s += run - 2;
            }
            // 1:1:3:1:1 with four light modules on a side, light beyond the edge.
            let at = |i: isize| usize::try_from(i).is_ok_and(|i| i < size && get(i));
            for i in -4..isize::try_from(size).unwrap_or(isize::MAX) {
                // Dark, light, three dark, light, dark.
                let core = [at(i), !at(i + 1), at(i + 2), at(i + 3), at(i + 4), !at(i + 5), at(i + 6)];
                if core.iter().all(|&b| b) {
                    let before = (1..=4).all(|k| !at(i - k));
                    let after = (7..=10).all(|k| !at(i + k));
                    if before || after {
                        s += 40;
                    }
                }
            }
            s
        };
        for y in 0..size {
            score += line(&|x| self.dark(x, y));
        }
        for x in 0..size {
            score += line(&|y| self.dark(x, y));
        }
        for y in 0..size - 1 {
            for x in 0..size - 1 {
                let c = self.dark(x, y);
                if c == self.dark(x + 1, y) && c == self.dark(x, y + 1) && c == self.dark(x + 1, y + 1) {
                    score += 3;
                }
            }
        }
        let dark = self.modules.iter().filter(|&&d| d).count();
        let total = size * size;
        let k = (dark * 20).abs_diff(total * 10).div_ceil(total).saturating_sub(1);
        score + k * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_version_that_holds_the_text() {
        assert_eq!(encode(b"").expect("empty").version, 1);
        assert_eq!(encode(&[b'a'; 14]).expect("v1 holds 14").version, 1);
        assert_eq!(encode(&[b'a'; 15]).expect("v2").version, 2);
        assert_eq!(encode(&[b'a'; 213]).expect("v10 holds 213").version, 10);
        assert_eq!(encode(&[b'a'; MOST]).expect("v40").version, 40);
        assert_eq!(encode(&[b'a'; MOST + 1]), Err(TooLong(MOST)));
    }

    #[test]
    fn data_codewords_match_the_standard() {
        // ISO/IEC 18004 table 7, level M.
        for (v, n) in [(1, 16), (2, 28), (5, 86), (7, 124), (10, 216), (20, 669), (40, 2334)] {
            assert_eq!(data_codewords(v), n, "version {v}");
        }
    }

    #[test]
    fn finders_and_timing_are_where_a_reader_looks() {
        let q = encode(b"otpauth://totp/mek:ada%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=mek").expect("encoded");
        for (cx, cy) in [(3, 3), (q.size - 4, 3), (3, q.size - 4)] {
            assert!(q.dark(cx, cy), "a finder's center");
            assert!(!q.dark(cx + 2, cy), "its light ring");
            assert!(q.dark(cx + 3, cy), "its dark ring");
        }
        assert!((8..q.size - 8).all(|i| q.dark(i, 6) == (i % 2 == 0)), "timing row");
        assert!(q.dark(8, q.size - 8), "the dark module");
        assert_eq!(q.rows().len(), q.size);
    }

    #[test]
    fn known_codes_match_the_reference_encoder() {
        // Project Nayuki's qrcodegen 1.8 (Python): `QrCode.encode_segments([QrSegment.make_bytes(text)],
        // QrCode.Ecc.MEDIUM, 1, 40, mask, False)`, rows of `get_module(x, y)`.
        let x300 = "x".repeat(300);
        for (text, mask, want) in
            [(&b"mek"[..], 2, include_str!("qr/mek-mask2.txt")), (x300.as_bytes(), 0, include_str!("qr/x300-mask0.txt"))]
        {
            let got = encode_with(text, Some(mask)).expect("encoded");
            assert_eq!(got.rows().join("\n"), want.trim_end(), "{} bytes, mask {mask}", text.len());
        }
        assert_eq!(encode_with(x300.as_bytes(), Some(0)).expect("encoded").version, 13, "version information and many blocks");
    }

    #[test]
    fn reed_solomon_matches_the_standards_example() {
        // ISO/IEC 18004 annex I: "01234567" at version 1-M.
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        let ecc = rs_remainder(&data, &rs_divisor(10));
        assert_eq!(ecc, [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    /// Property tests (tear-pbt). A failure prints a `PBT_REPLAY=tpbt2_...` line that replays it.
    mod props {
        use super::super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn any_text_encodes_with_its_format_twice_alike() {
            property(gens::bytes_len(0..=300), |_cx, text: Vec<u8>| {
                let q = encode(&text).expect("encoded");
                prop_assert_eq!(q.size, usize::from(q.version) * 4 + 17);
                let first: Vec<bool> = (0..=5).map(|i| q.dark(8, i)).collect();
                let second: Vec<bool> = (0..=5).map(|i| q.dark(q.size - 1 - i, 8)).collect();
                prop_assert_eq!(first, second);
            })
            .check();
        }
    }
}
