//! SM3, the hash of GB/T 32905, from draft-sca-cfrg-sm3-02 sections 4 and 5.
use crate::Digest;
use bu_sys::Settled;

#[derive(Clone)]
pub(super) struct Sm3 {
    state: [u32; 8],
    block: [u8; 64],
    bytes: u64,
}
impl Sm3 {
    pub(super) fn new() -> Self {
        Self {
            state: [
                0x7380166f, 0x4914b2b9, 0x172442d7, 0xda8a0600, 0xa96f30bc, 0x163138aa, 0xe38dee4d,
                0xb0fb0e4e,
            ],
            block: [0; 64],
            bytes: 0,
        }
    }
}
impl Digest for Sm3 {
    fn update(&mut self, mut data: &[u8]) {
        let used = self.bytes as usize % 64;
        self.bytes = self.bytes.wrapping_add(data.len() as u64);
        if used > 0 {
            let n = data.len().min(64 - used);
            self.block[used..used + n].copy_from_slice(&data[..n]);
            if used + n < 64 {
                return;
            }
            compress(&mut self.state, &self.block);
            data = &data[n..];
        }
        let (blocks, rest) = data.as_chunks();
        for block in blocks {
            compress(&mut self.state, block);
        }
        self.block[..rest.len()].copy_from_slice(rest);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let bits = self.bytes.wrapping_mul(8).to_be_bytes();
        let used = self.bytes as usize % 64;
        let zeros = (119 - used) % 64;
        self.update(&[&[0x80], &[0; 64][..zeros], &bits].concat());
        self.state.into_iter().flat_map(u32::to_be_bytes).collect()
    }
    fn twin(&self) -> Option<Box<dyn Digest>> {
        Some(Box::new(self.clone()))
    }
}

/// The constant of each round, turned as far as it is there.
const TURNED: [u32; 64] = {
    let mut own = [0; 64];
    let mut j = 0;
    while j < 64 {
        let constant: u32 = if j < 16 { 0x79cc4519 } else { 0x7a879d8a };
        own[j] = constant.rotate_left(j as u32 % 32);
        j += 1;
    }
    own
};

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 68];
    for (own, bytes) in w.iter_mut().zip(block.as_chunks().0) {
        *own = u32::from_be_bytes(*bytes);
    }
    for j in 16..68 {
        let x = w[j - 16] ^ w[j - 9] ^ w[j - 3].rotate_left(15);
        let x = x ^ x.rotate_left(15) ^ x.rotate_left(23);
        w[j] = x ^ w[j - 13].rotate_left(7) ^ w[j - 6];
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    // Four rounds give each register back its place.
    macro_rules! round {
        ($ff:expr, $gg:expr, $j:expr,
         $a:ident $b:ident $c:ident $d:ident $e:ident $f:ident $g:ident $h:ident) => {
            let turned = $a.rotate_left(12);
            // What is known longest is added first, so that the rest waits for less.
            let early = turned.wrapping_add(TURNED[$j]).settled();
            let first = early.wrapping_add($e).rotate_left(7).settled();
            $d = $d
                .wrapping_add(w[$j] ^ w[$j + 4])
                .settled()
                .wrapping_add($ff($a, $b, $c))
                .settled()
                .wrapping_add(first ^ turned);
            let two = $h
                .wrapping_add(w[$j])
                .settled()
                .wrapping_add($gg($e, $f, $g))
                .settled()
                .wrapping_add(first);
            // Both turns at once, and not each with what it is for.
            let (one, other) = (two.rotate_left(9).settled(), two.rotate_left(17).settled());
            $h = two ^ one ^ other;
            $b = $b.rotate_left(9);
            $f = $f.rotate_left(19);
        };
    }
    macro_rules! rounds {
        ($from:literal $to:literal, $ff:expr, $gg:expr) => {
            for j in ($from..$to).step_by(4) {
                round!($ff, $gg, j, a b c d e f g h);
                round!($ff, $gg, j + 1, d a b c h e f g);
                round!($ff, $gg, j + 2, c d a b g h e f);
                round!($ff, $gg, j + 3, b c d a f g h e);
            }
        };
    }
    let odd = |x: u32, y: u32, z: u32| x ^ y ^ z;
    let most = |x: u32, y: u32, z: u32| (x & y) | ((x | y) & z);
    let either = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
    rounds!(0 16, odd, odd);
    rounds!(16 64, most, either);
    for (own, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *own ^= value;
    }
}
