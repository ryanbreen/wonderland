//! FIPS 180-4 §§5–6. SHA-224 and SHA-384 use distinct initial states
//! with the SHA-256 and SHA-512 compression functions respectively.
mod sha1;
mod sha2;
mod sha256;
mod sha512;

pub(super) const IV256: [u32; 8] = sha256::H_INIT;
pub(super) const IV512: [u64; 8] = sha512::H_INIT;

#[derive(Clone, Copy)]
enum State {
    One([u32; 5]),
    Narrow([u32; 8]),
    Wide([u64; 8]),
}

#[derive(Clone)]
pub(super) struct Sha {
    state: State,
    bytes: u128,
    block: [u8; 128],
    output: usize,
}

impl Drop for Sha {
    fn drop(&mut self) {
        bu_sys::wipe(self.block.as_chunks_mut::<16>().0);
        match &mut self.state {
            State::One(h) => bu_sys::wipe(h),
            State::Narrow(h) => bu_sys::wipe(h),
            State::Wide(h) => bu_sys::wipe(h),
        }
        bu_sys::wipe(std::slice::from_mut(&mut self.bytes));
    }
}

impl Sha {
    pub(super) fn new(bits: usize) -> Self {
        let state = match bits {
            160 => State::One([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0]),
            224 => State::Narrow([
                0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31, 0x68581511, 0x64f98fa7,
                0xbefa4fa4,
            ]),
            256 => State::Narrow(sha256::H_INIT),
            384 => State::Wide([
                0xcbbb9d5dc1059ed8,
                0x629a292a367cd507,
                0x9159015a3070dd17,
                0x152fecd8f70e5939,
                0x67332667ffc00b31,
                0x8eb44a8768581511,
                0xdb0c2e0d64f98fa7,
                0x47b5481dbefa4fa4,
            ]),
            512 => State::Wide(IV512),
            _ => unreachable!(),
        };
        Self {
            state,
            bytes: 0,
            block: [0; 128],
            output: bits / 8,
        }
    }

    /// SHA-512/224 or SHA-512/256. Section 5.3.6 derives its initial state by hashing the
    /// name with SHA-512 from a modified state.
    pub(super) fn truncated(bits: usize) -> Self {
        let mut seed = Box::new(Self::new(512));
        seed.state = State::Wide(IV512.map(|word| word ^ 0xa5a5a5a5a5a5a5a5));
        crate::Digest::update(&mut *seed, format!("SHA-512/{bits}").as_bytes());
        let iv = crate::Digest::finish(seed);
        let mut sha = Self::new(512);
        sha.state = State::Wide(std::array::from_fn(|i| {
            u64::from_be_bytes(iv[8 * i..][..8].try_into().unwrap())
        }));
        sha.output = bits / 8;
        sha
    }

    fn width(&self) -> usize {
        if matches!(self.state, State::Wide(_)) {
            128
        } else {
            64
        }
    }

    /// The words of the state as bytes.
    fn words(&self) -> Vec<u8> {
        match &self.state {
            State::One(h) => h.iter().copied().flat_map(u32::to_be_bytes).collect(),
            State::Narrow(h) => h.iter().copied().flat_map(u32::to_be_bytes).collect(),
            State::Wide(h) => h.iter().copied().flat_map(u64::to_be_bytes).collect(),
        }
    }

    /// Run the whole blocks of `blocks`.
    fn compress(state: &mut State, blocks: &[u8]) {
        match state {
            State::One(h) => sha1::compress(h, blocks),
            State::Narrow(h) => sha256::compress(h, blocks),
            State::Wide(h) => sha512::compress(h, blocks),
        }
    }
}

impl crate::Digest for Sha {
    fn update(&mut self, mut data: &[u8]) {
        let width = self.width();
        let used = self.bytes as usize % width;
        self.bytes += data.len() as u128;
        if used > 0 {
            let n = data.len().min(width - used);
            self.block[used..used + n].copy_from_slice(&data[..n]);
            if used + n < width {
                return;
            }
            Self::compress(&mut self.state, &self.block[..width]);
            data = &data[n..];
        }
        let (blocks, rest) = data.split_at(data.len() / width * width);
        Self::compress(&mut self.state, blocks);
        self.block[..rest.len()].copy_from_slice(rest);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let width = self.width();
        let suffix = width / 8;
        let used = self.bytes as usize % width;
        self.block[used] = 0x80;
        self.block[used + 1..width].fill(0);
        if used >= width - suffix {
            Self::compress(&mut self.state, &self.block[..width]);
            self.block[..width - suffix].fill(0);
        }
        let bits = (self.bytes * 8).to_be_bytes();
        self.block[width - suffix..width].copy_from_slice(&bits[16 - suffix..]);
        Self::compress(&mut self.state, &self.block[..width]);
        let mut out = self.words();
        out.truncate(self.output);
        out
    }
    fn twin(&self) -> Option<Box<dyn crate::Digest>> {
        Some(Box::new(self.clone()))
    }
}

/// HMAC (RFC 2104) with one key, of messages that are as long as the hash. PBKDF2 (RFC 8018 section
/// 5.2) makes millions of them, and each takes two blocks here.
pub struct Repeated {
    /// After the first block of each of the two hashes, which comes from the key.
    inner: Sha,
    outer: Sha,
}
impl Repeated {
    /// For SHA-1 (160 bits) or SHA-2, and a key of at most one block.
    pub fn new(bits: usize, key: &[u8]) -> Self {
        let keyed = |pad: u8| {
            let mut own = Sha::new(bits);
            let width = own.width();
            assert!(key.len() <= width, "the key is longer than a block");
            let mut block = [pad; 128];
            block.iter_mut().zip(key).for_each(|(own, byte)| *own ^= byte);
            Sha::compress(&mut own.state, &block[..width]);
            bu_sys::wipe(&mut block);
            own
        };
        Self {
            inner: keyed(0x36),
            outer: keyed(0x5c),
        }
    }
    /// The next HMAC takes the place of the last one, which has the length of the hash.
    pub fn next(&mut self, last: &mut [u8]) {
        for own in [&mut self.inner, &mut self.outer] {
            let width = own.width();
            let size = own.output;
            own.block[..size].copy_from_slice(last);
            own.block[size] = 0x80;
            own.block[size + 1..width - 2].fill(0);
            let bits = 8 * (width + size) as u16;
            own.block[width - 2..width].copy_from_slice(&bits.to_be_bytes());
            let mut state = own.state;
            Sha::compress(&mut state, &own.block[..width]);
            match &mut state {
                State::One(h) => write(last, h, u32::to_be_bytes),
                State::Narrow(h) => write(last, h, u32::to_be_bytes),
                State::Wide(h) => write(last, h, u64::to_be_bytes),
            }
        }
    }
}
/// SHA-2 of many texts that all begin with the same block, which it takes only once.
pub struct After(Sha);
impl After {
    pub fn new(bits: usize, block: &[u8]) -> Self {
        let mut own = Sha::new(bits);
        assert_eq!(block.len(), own.width(), "the text is one block");
        Sha::compress(&mut own.state, block);
        Self(own)
    }
    /// The hash of the block and then these parts, as far as there is room for it.
    pub fn of(&self, parts: &[&[u8]], out: &mut [u8]) {
        let width = self.0.width();
        let mut state = self.0.state;
        let mut block = [0; 128];
        let (mut used, mut bytes) = (0, width);
        for mut part in parts.iter().copied() {
            bytes += part.len();
            while !part.is_empty() {
                let (now, rest) = part.split_at(part.len().min(width - used));
                block[used..used + now.len()].copy_from_slice(now);
                used += now.len();
                part = rest;
                if used == width {
                    Sha::compress(&mut state, &block[..width]);
                    used = 0;
                }
            }
        }
        block[used] = 0x80;
        block[used + 1..].fill(0);
        if used >= width - width / 8 {
            Sha::compress(&mut state, &block[..width]);
            block.fill(0);
        }
        block[width - 8..width].copy_from_slice(&(8 * bytes as u64).to_be_bytes());
        Sha::compress(&mut state, &block[..width]);
        match &mut state {
            State::One(h) => write(out, h, u32::to_be_bytes),
            State::Narrow(h) => write(out, h, u32::to_be_bytes),
            State::Wide(h) => write(out, h, u64::to_be_bytes),
        }
        bu_sys::wipe(block.as_chunks_mut::<16>().0);
    }
}
/// The words as bytes, as far as there is room, and nothing left of them.
fn write<T: Copy + Default, const N: usize>(to: &mut [u8], words: &mut [T], bytes: fn(T) -> [u8; N]) {
    for (to, word) in to.chunks_mut(N).zip(&*words) {
        to.copy_from_slice(&bytes(*word)[..to.len()]);
    }
    bu_sys::wipe(words);
}
#[test]
fn one_hmac_after_the_other() {
    for bits in [160, 224, 256, 384, 512] {
        let length = Some(bits).filter(|bits| *bits != 160);
        let name = if bits == 160 { "sha1" } else { "sha2" };
        let hash = |parts: [&[u8]; 2]| {
            let mut own = crate::new(name, length).unwrap();
            parts.iter().for_each(|part| own.update(part));
            own.finish()
        };
        let width = if bits > 256 { 128 } else { 64 };
        for key in [&b""[..], b"key", &[0xaa; 64]] {
            let pad = |with: u8| -> Vec<u8> {
                let own = key.iter().chain(std::iter::repeat(&0)).take(width);
                own.map(|byte| byte ^ with).collect()
            };
            let mut own = Repeated::new(bits, key);
            let mut last = vec![7; bits / 8];
            for _ in 0..3 {
                let want = hash([&pad(0x5c), &hash([&pad(0x36), &last])]);
                own.next(&mut last);
                assert_eq!(last, want, "{bits}");
            }
        }
    }
}

#[test]
fn texts_with_one_beginning() {
    let text = [7; 300];
    for (bits, width) in [(256, 64), (512, 128)] {
        let own = After::new(bits, &text[..width]);
        for size in 0..300 {
            let mut out = vec![0; bits / 8 - 5];
            let (first, rest) = text[..size].split_at(size / 3);
            own.of(&[first, rest], &mut out);
            let mut plain = crate::new("sha2", Some(bits)).unwrap();
            plain.update(&text[..width]);
            plain.update(&text[..size]);
            assert_eq!(out, plain.finish()[..bits / 8 - 5], "{size}");
        }
    }
}

/// All ones if a is less than b, both of which are far below 2^63.
fn below(a: usize, b: usize) -> u64 {
    std::hint::black_box(((a as u64).wrapping_sub(b as u64) >> 63).wrapping_neg())
}
/// The hash of `prefix`, of SHA-1 (160 bits), SHA-256, or SHA-384, and then of only
/// the first `size` bytes of `data`. The time depends on how much there is of the
/// two, and not on `size`.
pub fn hidden(bits: usize, prefix: &[&[u8]], data: &[u8], size: usize) -> Vec<u8> {
    let mut own = Sha::new(bits);
    for part in prefix {
        crate::Digest::update(&mut own, part);
    }
    let (width, suffix) = (own.width(), own.width() / 8);
    let used = own.bytes as usize % width;
    let text = [&own.block[..used], data].concat();
    let end = used + size;
    // The block that ends with the length (section 5.1).
    let last = (end + suffix) >> width.trailing_zeros();
    let length = ((own.bytes + size as u128) * 8).to_be_bytes();
    let mut out = vec![0; own.output];
    for at in 0..(text.len() + suffix) / width + 1 {
        let is_last = !(below(at, last) | below(last, at)) as u8;
        let mut block = [0; 128];
        for (i, byte) in block[..width].iter_mut().enumerate() {
            let place = at * width + i;
            let inside = below(place, end) as u8;
            let mark = !inside & below(place, end + 1) as u8;
            *byte = text.get(place).unwrap_or(&0) & inside | 0x80 & mark;
            if i >= width - suffix {
                *byte |= length[16 - (width - i)] & is_last;
            }
        }
        Sha::compress(&mut own.state, &block[..width]);
        for (byte, own) in out.iter_mut().zip(own.words()) {
            *byte |= own & is_last;
        }
    }
    out
}
#[test]
fn a_hidden_end() {
    let data: Vec<u8> = (0..=255).collect();
    let name = |bits| if bits == 160 { "sha1" } else { "sha2" };
    for bits in [160, 256, 384] {
        for prefix in [0, 1, 63, 64, 77, 128] {
            for size in (0..=256).step_by(5).chain([111, 112, 256]) {
                let length = Some(bits).filter(|bits| *bits != 160);
                let mut plain = crate::new(name(bits), length).unwrap();
                plain.update(&data[..prefix]);
                plain.update(&data[..size]);
                let (first, rest) = data[..prefix].split_at(prefix / 2);
                let own = hidden(bits, &[first, rest], &data, size);
                assert_eq!(own, plain.finish(), "{bits} {prefix} {size}");
            }
        }
    }
}

/// The ways that need a certain processor, the one that `compress` takes on this one, and the plain
/// code all give the same states.
#[cfg(test)]
fn all_ways<S: Copy + PartialEq + std::fmt::Debug>(
    special: [fn(&mut S, &[u8]) -> bool; 2],
    compress: fn(&mut S, &[u8]),
    portable: fn(&mut S, &[u8]),
    initial: S,
    width: usize,
) {
    let mut x = 1u32;
    let random: Vec<u8> = std::iter::repeat_with(|| {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        (x >> 24) as u8
    })
    .take(36 * width)
    .collect();
    for text in [random, vec![0; 36 * width], vec![0xff; 36 * width]] {
        // None, some, one group of eight, and several, with more after them or not.
        for blocks in 0..=35 {
            // At every distance from a line of the cache, one after another.
            let text = &text[7 * blocks % 64..][..width * blocks];
            let mut right = initial;
            portable(&mut right, text);
            let mut state = initial;
            compress(&mut state, text);
            assert_eq!(state, right, "{blocks} blocks");
            for (way, run) in special.iter().enumerate() {
                let mut state = initial;
                if run(&mut state, text) {
                    assert_eq!(state, right, "way {way}, {blocks} blocks");
                } else {
                    assert_eq!(
                        state, initial,
                        "way {way} did nothing, and changed the state"
                    );
                }
            }
        }
    }
}
