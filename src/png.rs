//! Minimal PNG writer (RGB, fixed-Huffman deflate, matches against previous pixel and previous row).
//! Flat UI screenshots compress about 100:1; good enough for `--shot`. No dependencies.

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, bits: u32) {
        self.acc |= (v as u64) << self.n;
        self.n += bits;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// Huffman codes go in most-significant-bit first.
    fn code(&mut self, c: u32, bits: u32) {
        self.put(c.reverse_bits() >> (32 - bits), bits);
    }
    fn sym(&mut self, s: u32) {
        match s {
            0..=143 => self.code(0x30 + s, 8),
            144..=255 => self.code(0x190 + s - 144, 9),
            256..=279 => self.code(s - 256, 7),
            _ => self.code(0xC0 + s - 280, 8),
        }
    }
    fn copy(&mut self, len: usize, dist: usize) {
        const LB: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
        const LE: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
        const DB: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
        let i = LB.iter().rposition(|&b| b as usize <= len).unwrap();
        self.sym(257 + i as u32);
        self.put((len - LB[i] as usize) as u32, LE[i] as u32);
        let j = DB.iter().rposition(|&b| b as usize <= dist).unwrap();
        self.code(j as u32, 5);
        self.put((dist - DB[j] as usize) as u32, (j as u32 / 2).saturating_sub(1));
    }
}

fn crc(data: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for &b in data.iter().flat_map(|d| d.iter()) {
        c ^= b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc(&[kind, data]).to_be_bytes());
}

/// `bgra`: rows of `pitch` bytes, 4 bytes per pixel in B, G, R, A order (alpha is dropped). Width must be < 10900.
pub fn encode(w: usize, h: usize, bgra: &[u8], pitch: usize) -> Vec<u8> {
    let stride = w * 3 + 1;
    let mut raw = Vec::with_capacity(stride * h);
    for y in 0..h {
        raw.push(0);
        for p in bgra[y * pitch..][..w * 4].chunks_exact(4) {
            raw.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    let mut z = Bits { out: vec![0x78, 0x01], acc: 0, n: 0 };
    z.put(0b011, 3); // last block, fixed Huffman codes
    let mut i = 0;
    while i < raw.len() {
        let max = (raw.len() - i).min(258);
        let run = |d: usize| if d > i { 0 } else { (0..max).take_while(|&k| raw[i + k] == raw[i + k - d]).count() };
        let (a, b) = (run(3), run(stride));
        let (len, dist) = if a >= b { (a, 3) } else { (b, stride) };
        if len >= 3 {
            z.copy(len, dist);
            i += len;
        } else {
            z.sym(raw[i] as u32);
            i += 1;
        }
    }
    z.sym(256);
    z.put(0, 7);
    let (mut s1, mut s2) = (1u32, 0u32);
    for part in raw.chunks(5000) {
        for &b in part {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= 65521;
        s2 %= 65521;
    }
    z.out.extend_from_slice(&(s2 << 16 | s1).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z.out);
    chunk(&mut out, b"IEND", &[]);
    out
}
