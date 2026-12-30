//! A key within another one: AES Key Wrap (RFC 3394).
use super::{aes::Aes, ct_eq};

const START: [u8; 8] = [0xa6; 8];

/// The key, whose size is a multiple of 8 bytes and at least 16, with 8 bytes more.
pub fn wrap(with: &Aes, key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + 8);
    out.extend(START);
    out.extend(key);
    let count = key.len() / 8;
    let mut block = [0; 16];
    block[..8].copy_from_slice(&START);
    for t in 0..6 * count {
        let at = 8 * (t % count + 1);
        block[8..].copy_from_slice(&out[at..at + 8]);
        with.encrypt_block(&mut block);
        exclusive(&mut block, t + 1);
        out[at..at + 8].copy_from_slice(&block[8..]);
    }
    out[..8].copy_from_slice(&block[..8]);
    bu_sys::wipe(&mut block);
    out
}
/// The key again. None if it is not one, or was wrapped with another one.
pub fn unwrap(with: &Aes, wrapped: &[u8]) -> Option<Vec<u8>> {
    if wrapped.len() < 24 || wrapped.len() % 8 != 0 {
        return None;
    }
    let mut out = wrapped[8..].to_vec();
    let count = out.len() / 8;
    let mut block = [0; 16];
    block[..8].copy_from_slice(&wrapped[..8]);
    for t in (0..6 * count).rev() {
        let at = 8 * (t % count);
        block[8..].copy_from_slice(&out[at..at + 8]);
        exclusive(&mut block, t + 1);
        with.decrypt_blocks(std::slice::from_mut(&mut block));
        out[at..at + 8].copy_from_slice(&block[8..]);
    }
    let fits = ct_eq(&block[..8], &START);
    bu_sys::wipe(&mut block);
    if !fits {
        bu_sys::wipe(&mut out);
    }
    fits.then_some(out)
}
fn exclusive(block: &mut [u8; 16], step: usize) {
    let step = (step as u64).to_be_bytes();
    block
        .iter_mut()
        .zip(step)
        .for_each(|(own, other)| *own ^= other);
}

/// RFC 3394 sections 4.1, 4.3, and 4.6.
#[test]
fn published_vectors() {
    let bytes = super::bytes;
    let whole = bytes("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
    let data = bytes("00112233445566778899aabbccddeeff000102030405060708090a0b0c0d0e0f");
    for (size, own, want) in [
        (16, 16, "1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5"),
        (32, 16, "64e8c3f9ce0f5ba263e9777905818a2a93c8191e7d6e8ae7"),
        (
            32,
            32,
            "28c9f404c4b810f4cbccb35cfb87f8263f5786e2d80ed326cbc7f0e71a99f43bfb988b9b7a02dd21",
        ),
    ] {
        let aes = Aes::new(&whole[..size]);
        let mut wrapped = wrap(&aes, &data[..own]);
        assert_eq!(wrapped, bytes(want));
        assert_eq!(unwrap(&aes, &wrapped).unwrap(), data[..own]);
        wrapped[9] ^= 1;
        assert!(unwrap(&aes, &wrapped).is_none());
        assert!(unwrap(&aes, &wrapped[..own]).is_none());
    }
}
