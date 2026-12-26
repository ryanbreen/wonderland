//! SM3, the hash of the Chinese standard GB/T 32905-2016. Only cksum offers it.

#[derive(Clone)]
pub struct Sm3 {
    state: [u32; 8],
    /// The start of a block that is not whole, and how many bytes were read in all.
    held: [u8; 64],
    count: u64,
}

impl Sm3 {
    pub fn new() -> Self {
        Self {
            state: [
                0x7380_166f,
                0x4914_b2b9,
                0x1724_42d7,
                0xda8a_0600,
                0xa96f_30bc,
                0x1631_38aa,
                0xe38d_ee4d,
                0xb0fb_0e4e,
            ],
            held: [0; 64],
            count: 0,
        }
    }

    /// The compression function, section 5.3 of the standard.
    fn block(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 68];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for j in 0..68 - 16 {
            if let Some(w) = w[j..].first_chunk_mut::<17>() {
                let x = w[0] ^ w[7] ^ w[13].rotate_left(15);
                let x = x ^ x.rotate_left(15) ^ x.rotate_left(23);
                w[16] = x ^ w[3].rotate_left(7) ^ w[10];
            }
        }
        let mut v = self.state;
        for j in (0..16).step_by(4) {
            v = rounds::<true>(j, v, &w);
        }
        for j in (16..64).step_by(4) {
            v = rounds::<false>(j, v, &w);
        }
        for (word, new) in self.state.iter_mut().zip(v) {
            *word ^= new;
        }
    }
}

/// The constant of each round, which moves by one bit from round to round.
const ROUNDS: [u32; 64] = {
    let mut rounds = [0; 64];
    let mut j = 0;
    while j < 64 {
        let constant: u32 = if j < 16 { 0x79cc_4519 } else { 0x7a87_9d8a };
        rounds[j] = constant.rotate_left(j as u32 % 32);
        j += 1;
    }
    rounds
};

/// Four rounds from `j` on. They move the values around once, so that none is copied.
#[inline(always)]
fn rounds<const EARLY: bool>(j: usize, v: [u32; 8], w: &[u32; 68]) -> [u32; 8] {
    let [a, b, c, d, e, f, g, h] = v;
    let w: &[u32; 8] = w[j..].first_chunk().unwrap_or(&[0; 8]);
    let constants: &[u32; 4] = ROUNDS[j..].first_chunk().unwrap_or(&[0; 4]);
    let next = |i: usize, v| round::<EARLY>(constants[i], v, w[i], w[i + 4]);
    let (d, b, h, f) = next(0, [a, b, c, d, e, f, g, h]);
    let (c, a, g, e) = next(1, [d, a, b, c, h, e, f, g]);
    let (b, d, f, h) = next(2, [c, d, a, b, g, h, e, f]);
    let (a, c, e, g) = next(3, [b, c, d, a, f, g, h, e]);
    [a, b, c, d, e, f, g, h]
}

/// A round. Return the new `d`, `b`, `h`, and `f`, which are the next round's `a`, `c`,
/// `e`, and `g`.
#[inline(always)]
fn round<const EARLY: bool>(
    constant: u32,
    [a, b, c, d, e, f, g, h]: [u32; 8],
    w: u32,
    w4: u32,
) -> (u32, u32, u32, u32) {
    let a12 = a.rotate_left(12);
    let ss1 = a12.wrapping_add(e.wrapping_add(constant)).rotate_left(7);
    let (ff, gg) = if EARLY {
        (a ^ b ^ c, e ^ f ^ g)
    } else {
        (a & b | c & (a | b), (f ^ g) & e ^ g)
    };
    // What is ready first is added first.
    let tt1 = ff.wrapping_add(d.wrapping_add(w ^ w4));
    let tt2 = gg.wrapping_add(h.wrapping_add(w)).wrapping_add(ss1);
    (
        tt1.wrapping_add(ss1 ^ a12),
        b.rotate_left(9),
        tt2 ^ tt2.rotate_left(9) ^ tt2.rotate_left(17),
        f.rotate_left(19),
    )
}

impl bu_hash::Digest for Sm3 {
    fn update(&mut self, mut data: &[u8]) {
        let at = (self.count % 64) as usize;
        self.count += data.len() as u64;
        if at > 0 {
            let more = data.len().min(64 - at);
            self.held[at..at + more].copy_from_slice(&data[..more]);
            data = &data[more..];
            if at + more < 64 {
                return;
            }
            let held = self.held;
            self.block(&held);
        }
        let (blocks, rest) = data.as_chunks();
        blocks.iter().for_each(|block| self.block(block));
        self.held[..rest.len()].copy_from_slice(rest);
    }

    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let bits = self.count.wrapping_mul(8).to_be_bytes();
        self.update(&[0x80]);
        while self.count % 64 != 56 {
            self.update(&[0]);
        }
        self.update(&bits);
        self.state
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect()
    }
}
