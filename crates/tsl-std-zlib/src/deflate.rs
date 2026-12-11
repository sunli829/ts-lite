//! Pure-Rust RFC 1950 (zlib), RFC 1951 (DEFLATE), RFC 1952 (gzip),
//! IEEE CRC-32, and Adler-32.

use ts_lite::HostError;

// ======================== CRC-32 & Adler-32 ========================

pub fn crc32(data: &[u8], init: u32) -> u32 {
    let mut crc = !init;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

// ======================== RFC 1951 Tables ========================

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

// ======================== INFLATE (RFC 1951) ========================

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    bits: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            bits: 0,
        }
    }

    fn ensure(&mut self, n: u32) -> Result<(), HostError> {
        while self.bits < n {
            if self.pos >= self.data.len() {
                return Err(HostError::msg("unexpected end of file"));
            }
            self.buf |= (self.data[self.pos] as u64) << self.bits;
            self.pos += 1;
            self.bits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u32) -> Result<u32, HostError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bits % 8;
        self.buf >>= drop;
        self.bits -= drop;
    }

    fn read_u16_le(&mut self) -> Result<u16, HostError> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_bytes(&mut self, n: usize, out: &mut Vec<u8>) -> Result<(), HostError> {
        self.align_byte();
        // Drain any buffered whole bytes first.
        let mut rem = n;
        while rem > 0 && self.bits >= 8 {
            out.push((self.buf & 0xff) as u8);
            self.buf >>= 8;
            self.bits -= 8;
            rem -= 1;
        }
        if self.pos + rem > self.data.len() {
            return Err(HostError::msg("unexpected end of file"));
        }
        out.extend_from_slice(&self.data[self.pos..self.pos + rem]);
        self.pos += rem;
        Ok(())
    }

    fn bytes_consumed(&self) -> usize {
        self.pos - (self.bits as usize / 8)
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, HostError> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err(HostError::msg("invalid Huffman code length"));
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total += counts[bits];
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize] as usize;
                symbols[idx] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, HostError> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(HostError::msg("invalid Huffman code"))
    }
}

fn fixed_tables() -> (HuffTable, HuffTable) {
    let mut lit_len = [0u8; 288];
    for b in &mut lit_len[0..144] {
        *b = 8;
    }
    for b in &mut lit_len[144..256] {
        *b = 9;
    }
    for b in &mut lit_len[256..280] {
        *b = 7;
    }
    for b in &mut lit_len[280..288] {
        *b = 8;
    }
    let dist = [5u8; 32];
    (
        HuffTable::from_lengths(&lit_len).unwrap(),
        HuffTable::from_lengths(&dist).unwrap(),
    )
}

fn inflate_raw_with_consumed(data: &[u8]) -> Result<(Vec<u8>, usize), HostError> {
    let mut br = BitReader::new(data);
    let mut out = Vec::new();
    let (fixed_lit, fixed_dist) = fixed_tables();

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = br.read_u16_le()?;
                let nlen = br.read_u16_le()?;
                if len != !nlen {
                    return Err(HostError::msg("invalid stored block lengths"));
                }
                br.read_bytes(len as usize, &mut out)?;
            }
            1 => {
                decode_huffman_block(&mut br, &fixed_lit, &fixed_dist, &mut out)?;
            }
            2 => {
                let hlit = br.read_bits(5)? as usize + 257;
                let hdist = br.read_bits(5)? as usize + 1;
                let hclen = br.read_bits(4)? as usize + 4;
                let mut cl_lens = [0u8; 19];
                for i in 0..hclen {
                    cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                }
                let cl_table = HuffTable::from_lengths(&cl_lens)?;
                let mut lengths = Vec::with_capacity(hlit + hdist);
                while lengths.len() < hlit + hdist {
                    let sym = cl_table.decode(&mut br)?;
                    match sym {
                        0..=15 => lengths.push(sym as u8),
                        16 => {
                            let prev = *lengths
                                .last()
                                .ok_or_else(|| HostError::msg("invalid repeat code"))?;
                            let repeat = br.read_bits(2)? as usize + 3;
                            lengths.resize(lengths.len() + repeat, prev);
                        }
                        17 => {
                            let repeat = br.read_bits(3)? as usize + 3;
                            lengths.resize(lengths.len() + repeat, 0);
                        }
                        18 => {
                            let repeat = br.read_bits(7)? as usize + 11;
                            lengths.resize(lengths.len() + repeat, 0);
                        }
                        _ => return Err(HostError::msg("invalid code length symbol")),
                    }
                }
                if lengths.len() != hlit + hdist {
                    return Err(HostError::msg("code length table overflow"));
                }
                let lit_table = HuffTable::from_lengths(&lengths[..hlit])?;
                let dist_table = HuffTable::from_lengths(&lengths[hlit..])?;
                decode_huffman_block(&mut br, &lit_table, &dist_table, &mut out)?;
            }
            _ => return Err(HostError::msg("invalid block type")),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok((out, br.bytes_consumed()))
}

fn decode_huffman_block(
    br: &mut BitReader<'_>,
    lit_table: &HuffTable,
    dist_table: &HuffTable,
    out: &mut Vec<u8>,
) -> Result<(), HostError> {
    loop {
        let sym = lit_table.decode(br)?;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let li = (sym - 257) as usize;
            if li >= LEN_BASE.len() {
                return Err(HostError::msg("invalid length code"));
            }
            let length = LEN_BASE[li] as usize + br.read_bits(LEN_EXTRA[li] as u32)? as usize;
            let di = dist_table.decode(br)? as usize;
            if di >= DIST_BASE.len() {
                return Err(HostError::msg("invalid distance code"));
            }
            let dist = DIST_BASE[di] as usize + br.read_bits(DIST_EXTRA[di] as u32)? as usize;
            if dist == 0 || dist > out.len() {
                return Err(HostError::msg("invalid distance too far back"));
            }
            let start = out.len() - dist;
            for i in 0..length {
                let b = out[start + (i % dist)];
                out.push(b);
            }
        }
    }
}

pub fn inflate_raw(data: &[u8]) -> Result<Vec<u8>, HostError> {
    Ok(inflate_raw_with_consumed(data)?.0)
}

// ======================== DEFLATE (RFC 1951) ========================

struct BitWriter {
    out: Vec<u8>,
    buf: u64,
    bits: u32,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            buf: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u32, n: u32) {
        self.buf |= (val as u64) << self.bits;
        self.bits += n;
        while self.bits >= 8 {
            self.out.push((self.buf & 0xff) as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
    }

    fn write_huff(&mut self, code: u16, n: u32) {
        // Huffman codes are transmitted MSB-first in RFC 1951.
        let mut rev = 0u32;
        for i in 0..n {
            if (code >> (n - 1 - i)) & 1 != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits(rev, n);
    }

    fn write_fixed_lit(&mut self, sym: u16) {
        match sym {
            0..=143 => self.write_huff(0x30 + sym, 8),
            144..=255 => self.write_huff(0x190 + (sym - 144), 9),
            256..=279 => self.write_huff(sym - 256, 7),
            280..=287 => self.write_huff(0xc0 + (sym - 280), 8),
            _ => unreachable!(),
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push((self.buf & 0xff) as u8);
        }
        self.out
    }
}

fn encode_length(len: usize) -> (u16, u32, u32) {
    for i in (0..LEN_BASE.len()).rev() {
        let base = LEN_BASE[i] as usize;
        if len >= base {
            return (257 + i as u16, (len - base) as u32, LEN_EXTRA[i] as u32);
        }
    }
    unreachable!()
}

fn encode_dist(dist: usize) -> (u16, u32, u32) {
    for i in (0..DIST_BASE.len()).rev() {
        let base = DIST_BASE[i] as usize;
        if dist >= base {
            return (i as u16, (dist - base) as u32, DIST_EXTRA[i] as u32);
        }
    }
    unreachable!()
}

fn deflate_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 5 * (data.len() / 65535 + 1));
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        return out;
    }
    let chunks: Vec<&[u8]> = data.chunks(65535).collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let bfinal = if idx + 1 == chunks.len() { 1u8 } else { 0u8 };
        out.push(bfinal);
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

pub fn deflate_raw(data: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        // Fixed Huffman empty block: BFINAL=1, BTYPE=01, EOB(256)=0000000 ->
        // 0x03, 0x00
        return vec![0x03, 0x00];
    }
    const HASH_BITS: usize = 14;
    const HASH_SIZE: usize = 1 << HASH_BITS;
    const WINDOW: usize = 32768;
    const MAX_CHAIN: usize = 32;

    let mut head = vec![u32::MAX; HASH_SIZE];
    let mut prev = vec![u32::MAX; data.len()];

    let hash3 = |i: usize| -> usize {
        let v = ((data[i] as usize) << 10) ^ ((data[i + 1] as usize) << 5) ^ (data[i + 2] as usize);
        v & (HASH_SIZE - 1)
    };

    let mut bw = BitWriter::new();
    bw.write_bits(1, 1); // BFINAL = 1
    bw.write_bits(1, 2); // BTYPE = 01 (fixed Huffman)

    let mut i = 0;
    while i < data.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if i + 3 <= data.len() {
            let h = hash3(i);
            let mut cur = head[h];
            prev[i] = cur;
            head[h] = i as u32;

            let max_len = (data.len() - i).min(258);
            let mut steps = 0;
            while cur != u32::MAX && steps < MAX_CHAIN {
                let pos = cur as usize;
                let dist = i - pos;
                if dist > WINDOW {
                    break;
                }
                if data[pos] == data[i] && data[pos + best_len] == data[i + best_len] {
                    let mut mlen = 0;
                    while mlen < max_len && data[pos + mlen] == data[i + mlen] {
                        mlen += 1;
                    }
                    if mlen >= 3 && mlen > best_len {
                        best_len = mlen;
                        best_dist = dist;
                        if best_len == max_len {
                            break;
                        }
                    }
                }
                cur = prev[pos];
                steps += 1;
            }
        }

        if best_len >= 3 {
            let (lsym, lextra, lbits) = encode_length(best_len);
            bw.write_fixed_lit(lsym);
            if lbits > 0 {
                bw.write_bits(lextra, lbits);
            }
            let (dsym, dextra, dbits) = encode_dist(best_dist);
            bw.write_huff(dsym, 5);
            if dbits > 0 {
                bw.write_bits(dextra, dbits);
            }
            // Insert intermediate positions into hash table.
            for (k, slot) in prev.iter_mut().enumerate().take(i + best_len).skip(i + 1) {
                if k + 3 <= data.len() {
                    let h = hash3(k);
                    *slot = head[h];
                    head[h] = k as u32;
                }
            }
            i += best_len;
        } else {
            bw.write_fixed_lit(data[i] as u16);
            i += 1;
        }
    }
    bw.write_fixed_lit(256); // End of block
    let compressed = bw.finish();
    let stored = deflate_stored(data);
    if stored.len() < compressed.len() {
        stored
    } else {
        compressed
    }
}

// ======================== ZLIB (RFC 1950) & GZIP (RFC 1952)
// ========================

pub fn deflate(data: &[u8]) -> Vec<u8> {
    let raw = deflate_raw(data);
    let mut out = Vec::with_capacity(2 + raw.len() + 4);
    out.push(0x78);
    out.push(0x9c);
    out.extend_from_slice(&raw);
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

pub fn inflate(data: &[u8]) -> Result<Vec<u8>, HostError> {
    if data.len() < 6 {
        return Err(HostError::msg("invalid zlib stream (too short)"));
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0f) != 8 || !(((cmf as u16) << 8) | flg as u16).is_multiple_of(31) {
        return Err(HostError::msg("incorrect header check"));
    }
    let mut start = 2;
    if (flg & 0x20) != 0 {
        start += 4; // FDICT
    }
    if start > data.len() {
        return Err(HostError::msg("invalid zlib header"));
    }
    let (out, consumed) = inflate_raw_with_consumed(&data[start..])?;
    let trailer_pos = start + consumed;
    if trailer_pos + 4 > data.len() {
        return Err(HostError::msg("unexpected end of zlib stream"));
    }
    let want = u32::from_be_bytes([
        data[trailer_pos],
        data[trailer_pos + 1],
        data[trailer_pos + 2],
        data[trailer_pos + 3],
    ]);
    if adler32(&out) != want {
        return Err(HostError::msg("incorrect data check (adler32 mismatch)"));
    }
    Ok(out)
}

pub fn gzip(data: &[u8]) -> Vec<u8> {
    let raw = deflate_raw(data);
    let mut out = Vec::with_capacity(10 + raw.len() + 8);
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff]);
    out.extend_from_slice(&raw);
    out.extend_from_slice(&crc32(data, 0).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

pub fn gunzip(data: &[u8]) -> Result<Vec<u8>, HostError> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 0x08 {
        return Err(HostError::msg("incorrect header check (not gzip)"));
    }
    let flg = data[3];
    let mut pos = 10;
    if (flg & 0x04) != 0 {
        if pos + 2 > data.len() {
            return Err(HostError::msg("truncated gzip FEXTRA"));
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    if (flg & 0x08) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if (flg & 0x10) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if (flg & 0x02) != 0 {
        pos += 2;
    }
    if pos >= data.len() {
        return Err(HostError::msg("truncated gzip header"));
    }
    let (out, consumed) = inflate_raw_with_consumed(&data[pos..])?;
    let trailer = pos + consumed;
    if trailer + 8 > data.len() {
        return Err(HostError::msg("unexpected end of gzip stream"));
    }
    let want_crc = u32::from_le_bytes([
        data[trailer],
        data[trailer + 1],
        data[trailer + 2],
        data[trailer + 3],
    ]);
    let want_len = u32::from_le_bytes([
        data[trailer + 4],
        data[trailer + 5],
        data[trailer + 6],
        data[trailer + 7],
    ]);
    if crc32(&out, 0) != want_crc {
        return Err(HostError::msg("incorrect data check (crc32 mismatch)"));
    }
    if (out.len() as u32) != want_len {
        return Err(HostError::msg("incorrect length check"));
    }
    Ok(out)
}

pub fn unzip(data: &[u8]) -> Result<Vec<u8>, HostError> {
    if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
        gunzip(data)
    } else {
        inflate(data)
    }
}
