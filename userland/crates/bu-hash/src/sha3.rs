//! FIPS 202 §§3–6. Lanes use index x + 5*y and little-endian byte order.
pub(super) struct Sha3 {
    lanes: [u64; 25],
    rate: usize,
    used: usize,
}

impl Sha3 {
    pub(super) fn new(output: usize) -> Self {
        Self {
            lanes: [0; 25],
            rate: 200 - 2 * output,
            used: 0,
        }
    }
    fn xor(&mut self, offset: usize, byte: u8) {
        self.lanes[offset / 8] ^= (byte as u64) << (8 * (offset % 8));
    }
}

impl crate::Digest for Sha3 {
    fn update(&mut self, mut data: &[u8]) {
        while let Some((&byte, rest)) = data.split_first() {
            if self.used == 0 {
                let blocks = data.chunks_exact(self.rate);
                let after = blocks.remainder();
                if after.len() < data.len() {
                    for block in blocks {
                        let words = block.as_chunks::<8>().0;
                        for (lane, word) in self.lanes.iter_mut().zip(words) {
                            *lane ^= u64::from_le_bytes(*word);
                        }
                        permute(&mut self.lanes);
                    }
                    data = after;
                    continue;
                }
            }
            // Whole words where one starts, and single bytes elsewhere.
            if let (0, Some((word, rest))) = (self.used % 8, data.split_first_chunk()) {
                self.lanes[self.used / 8] ^= u64::from_le_bytes(*word);
                self.used += 8;
                data = rest;
            } else {
                self.xor(self.used, byte);
                self.used += 1;
                data = rest;
            }
            if self.used == self.rate {
                permute(&mut self.lanes);
                self.used = 0;
            }
        }
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        // Domain bits 01 and pad10*1 can share the last byte.
        self.xor(self.used, 0x06);
        self.xor(self.rate - 1, 0x80);
        permute(&mut self.lanes);
        // Each fixed SHA-3 digest fits in one squeeze.
        self.lanes
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .take((200 - self.rate) / 2)
            .collect()
    }
}

/// SHAKE128 and SHAKE256 (FIPS 202 section 6.2), which give any number of bytes.
pub struct Shake {
    state: Sha3,
    /// Whether the input has ended.
    ended: bool,
    /// The bits that tell the functions apart, and the first one of the padding.
    mark: u8,
}
/// A number in as few bytes as it needs, and how many those are (SP 800-185 section 2.3.1).
fn counted(number: usize) -> (Vec<u8>, u8) {
    let raw = (number as u64).to_be_bytes();
    let zeros = raw.iter().take_while(|b| **b == 0).count().min(7);
    (raw[zeros..].to_vec(), 8 - zeros as u8)
}
impl Shake {
    /// `bits` is 128 or 256.
    pub fn new(bits: usize) -> Self {
        Self {
            state: Sha3::new(bits / 8),
            ended: false,
            mark: 0x1f,
        }
    }
    /// cSHAKE128 and cSHAKE256 (SP 800-185 section 3): the name of a function, and what its caller
    /// adds. One of the two has to be there.
    pub fn named(bits: usize, name: &[u8], custom: &[u8]) -> Self {
        let mut own = Self::new(bits);
        own.mark = 0x04;
        own.block(&[name, custom]);
        own
    }
    /// Texts with their lengths, filled with zeros up to whole blocks (bytepad of encode_string).
    fn block(&mut self, texts: &[&[u8]]) {
        let rate = self.state.rate;
        let mut raw = vec![1, rate as u8];
        for text in texts {
            let (digits, size) = counted(8 * text.len());
            raw.push(size);
            raw.extend(digits);
            raw.extend_from_slice(text);
        }
        raw.resize(raw.len().next_multiple_of(rate), 0);
        self.update(&raw);
    }
    /// KMAC128 and KMAC256 (section 4), to which the message and then `end` follow.
    pub fn keyed(bits: usize, key: &[u8], custom: &[u8]) -> Self {
        let mut own = Self::named(bits, b"KMAC", custom);
        own.block(&[key]);
        own
    }
    /// The end of the message for a code of so many bytes, or 0 for one of any length.
    pub fn end(&mut self, size: usize) {
        let (mut digits, count) = counted(8 * size);
        digits.push(count);
        self.update(&digits);
    }
    /// The bytes that follow this input.
    pub fn of(bits: usize, input: &[u8]) -> Self {
        let mut own = Self::new(bits);
        own.update(input);
        own
    }
    /// Feed the next bytes, which has to happen before the first are read.
    pub fn update(&mut self, data: &[u8]) {
        assert!(!self.ended, "the input of SHAKE has ended");
        crate::Digest::update(&mut self.state, data);
    }
    /// Read the next bytes.
    pub fn read(&mut self, out: &mut [u8]) {
        let state = &mut self.state;
        if !self.ended {
            state.xor(state.used, self.mark);
            state.xor(state.rate - 1, 0x80);
            state.used = state.rate;
            self.ended = true;
        }
        for byte in out {
            if state.used == state.rate {
                permute(&mut state.lanes);
                state.used = 0;
            }
            *byte = (state.lanes[state.used / 8] >> (8 * (state.used % 8))) as u8;
            state.used += 1;
        }
    }
}

/// The first two samples that NIST has for KMAC128, and the fourth, which is for KMAC256.
#[test]
fn keyed_shake() {
    let key: Vec<u8> = (0x40..0x60).collect();
    let code = |bits, custom: &[u8], size: usize| {
        let mut own = Shake::keyed(bits, &key, custom);
        own.update(&[0, 1]);
        own.update(&[2, 3]);
        own.end(size);
        let mut out = vec![0; size];
        own.read(&mut out);
        out.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let custom = b"My Tagged Application";
    assert_eq!(
        code(128, b"", 32),
        "e5780b0d3ea6f7d3a429c5706aa43a00fadbd7d49628839e3187243f456ee14e"
    );
    assert_eq!(
        code(128, custom, 32),
        "3b1fba963cd8b0b59e8c1a6d71888b7143651af8ba0a7070c0979e2811324aa5"
    );
    assert_eq!(
        code(256, custom, 64),
        "20c570c31346f703c9ac36c61c03cb64c3970d0cfc787e9b79599d273a68d2f7f69d4cc3de9d104a351689f27cf6f5951f0103f33f4f24871024d9c27773a8dd"
    );
}

#[test]
fn shake_of_fips_202() {
    // No input at all, as openssl dgst(1ssl) has it.
    let read = |bits, size: usize| {
        let mut out = vec![0; size];
        let (first, rest) = out.split_at_mut(3);
        let mut own = Shake::new(bits);
        own.read(first);
        own.read(rest);
        out
    };
    let text = |raw: &[u8]| raw.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        text(&read(128, 32)),
        "7f9c2ba4e88f827d616045507605853ed73b8093f6efbc88eb1a6eacfa66ef26"
    );
    assert_eq!(
        text(&read(256, 32)),
        "46b9dd2b0ba88d13233b3feb743eeb243fcd52ea62b81b82b50c27646ed5762f"
    );
    // Past the 168 bytes of a block.
    let long = read(128, 200);
    let mut own = Shake::new(128);
    let mut bytes = [0];
    for want in long {
        own.read(&mut bytes);
        assert_eq!(bytes[0], want);
    }
}

fn permute(a: &mut [u64; 25]) {
    const RHO: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56,
        14,
    ];
    const RC: [u64; 24] = [
        0x0000000000000001,
        0x0000000000008082,
        0x800000000000808a,
        0x8000000080008000,
        0x000000000000808b,
        0x0000000080000001,
        0x8000000080008081,
        0x8000000000008009,
        0x000000000000008a,
        0x0000000000000088,
        0x0000000080008009,
        0x000000008000000a,
        0x000000008000808b,
        0x800000000000008b,
        0x8000000000008089,
        0x8000000000008003,
        0x8000000000008002,
        0x8000000000000080,
        0x000000000000800a,
        0x800000008000000a,
        0x8000000080008081,
        0x8000000000008080,
        0x0000000080000001,
        0x8000000080008008,
    ];
    for rc in RC {
        let parity: [u64; 5] =
            std::array::from_fn(|x| a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20]);
        let mut b = [0; 25];
        for x in 0..5 {
            let theta = parity[(x + 4) % 5] ^ parity[(x + 1) % 5].rotate_left(1);
            for y in 0..5 {
                let i = x + 5 * y;
                b[y + 5 * ((2 * x + 3 * y) % 5)] = (a[i] ^ theta).rotate_left(RHO[i]);
            }
        }
        for (row, src) in a.chunks_exact_mut(5).zip(b.chunks_exact(5)) {
            for x in 0..5 {
                row[x] = src[x] ^ (!src[(x + 1) % 5] & src[(x + 2) % 5]);
            }
        }
        a[0] ^= rc;
    }
}
