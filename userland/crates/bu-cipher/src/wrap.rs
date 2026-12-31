//! A key within another one: AES Key Wrap (RFC 3394), the wrap of Triple DES (RFC 3217 section 3),
//! and the one for a password (RFC 3211 section 2.3).
use super::{
    aes::Aes,
    ct_eq, hash,
    modes::{Block, Mode, Run, Suite},
    random,
};
use std::io;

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

const TRIPLE: Suite = Suite::Blocks(Block::Des3(24), Mode::Cbc);
const SECOND: [u8; 8] = [0x4a, 0xdd, 0xa2, 0x2c, 0x79, 0xe8, 0x21, 5];
fn triple(with: &[u8], iv: &[u8], encrypt: bool, data: &mut [u8]) -> Option<()> {
    Run::new(TRIPLE, with, iv, encrypt).map(|mut own| own.run(data))
}
/// A key of Triple DES within another one, each of 24 bytes, in 40 bytes. None for one of another
/// size.
pub fn wrap_triple(with: &[u8], key: &[u8]) -> io::Result<Option<Vec<u8>>> {
    Ok(wrap_triple_from(with, key, &random::<8>()?))
}
fn wrap_triple_from(with: &[u8], key: &[u8], iv: &[u8; 8]) -> Option<Vec<u8>> {
    if key.len() != 24 {
        return None;
    }
    let mut own = Vec::with_capacity(40);
    own.extend(iv);
    // The lowest bit of each byte makes the number of its bits odd.
    own.extend(
        key.iter()
            .map(|b| b & 254 | (b >> 1).count_ones() as u8 & 1 ^ 1),
    );
    let sum = hash(160, &own[8..]);
    own.extend(&sum[..8]);
    triple(with, iv, true, &mut own[8..])?;
    own.reverse();
    triple(with, &SECOND, true, &mut own)?;
    Some(own)
}
/// The key again. None if it is not one, or was wrapped with another one.
pub fn unwrap_triple(with: &[u8], wrapped: &[u8]) -> Option<Vec<u8>> {
    if wrapped.len() != 40 {
        return None;
    }
    let mut own = wrapped.to_vec();
    triple(with, &SECOND, false, &mut own)?;
    own.reverse();
    let (iv, rest) = own.split_at_mut(8);
    triple(with, iv, false, rest)?;
    let (key, sum) = rest.split_at(24);
    let fits = ct_eq(&hash(160, key)[..8], sum);
    let out = fits.then(|| key.to_vec());
    bu_sys::wipe(&mut own);
    out
}

/// A key of 3 to 255 bytes under one that a password gives, for a cipher in CBC mode. None for one
/// of another size, and for another cipher.
pub fn wrap_twice(suite: Suite, with: &[u8], iv: &[u8], key: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let block = suite.block();
    let size = (key.len() + 4).next_multiple_of(block).max(2 * block);
    let more = random::<64>()?;
    let fill = size - 4 - key.len();
    let Some(fill) = more.get(..fill) else {
        return Ok(None);
    };
    Ok(wrap_twice_from(suite, with, iv, key, fill))
}
fn wrap_twice_from(
    suite: Suite,
    with: &[u8],
    iv: &[u8],
    key: &[u8],
    fill: &[u8],
) -> Option<Vec<u8>> {
    if !matches!(suite, Suite::Blocks(_, Mode::Cbc)) || !(3..256).contains(&key.len()) {
        return None;
    }
    let mut own = Vec::with_capacity(4 + key.len() + fill.len());
    own.push(key.len() as u8);
    own.extend(key[..3].iter().map(|b| !b));
    own.extend(key);
    own.extend(fill);
    let mut run = Run::new(suite, with, iv, true)?;
    run.run(&mut own);
    // The second time goes on from the last block of the first one.
    run.run(&mut own);
    Some(own)
}
/// The key again. None if it is not one, or if the password is wrong. One wrong password of 16
/// million gives a key all the same.
pub fn unwrap_twice(suite: Suite, with: &[u8], iv: &[u8], wrapped: &[u8]) -> Option<Vec<u8>> {
    let block = suite.block();
    let whole = wrapped.len() >= 2 * block && wrapped.len() % block == 0 && wrapped.len() < 512;
    if !matches!(suite, Suite::Blocks(_, Mode::Cbc)) || !whole {
        return None;
    }
    let mut own = wrapped.to_vec();
    let end = own.len() - block;
    let before = wrapped[end - block..end].to_vec();
    Run::new(suite, with, &before, false)?.run(&mut own[end..]);
    let last = own[end..].to_vec();
    Run::new(suite, with, &last, false)?.run(&mut own[..end]);
    Run::new(suite, with, iv, false)?.run(&mut own);
    let size = usize::from(own[0]);
    let key = own.get(4..4 + size).filter(|_| size >= 3);
    let same = |key: &&[u8]| {
        let turned: Vec<u8> = key[..3].iter().map(|b| !b).collect();
        ct_eq(&own[1..4], &turned)
    };
    let out = key.filter(same).map(<[u8]>::to_vec);
    bu_sys::wipe(&mut own);
    out
}

/// RFC 3217 section 3.4, and RFC 3211 section 3.
#[test]
fn older_vectors() {
    let bytes = super::bytes;
    let key = bytes("2923bf85e06dd6ae529149f1f1bae9eab3a7da3d860d3e98");
    let with = bytes("255e0d1c07b646dfb3134cc843ba8aa71f025b7c0838251f");
    let iv = bytes("5dd4cbfc96f5453b");
    let mut own = wrap_triple_from(&with, &key, iv[..].try_into().unwrap()).unwrap();
    let want = "690107618ef092b3b48ca1796b234ae9fa33ebb4159604037db5d6a84eb3aac2768c632775a467d4";
    assert_eq!(own, bytes(want));
    assert_eq!(unwrap_triple(&with, &own), Some(key));
    own[11] ^= 1;
    assert!(unwrap_triple(&with, &own).is_none() && unwrap_triple(&with, &own[8..]).is_none());

    // Three times the same key of DES is Triple DES of one key.
    for (with, iv, key, fill, want) in [
        (
            "d1daa78615f287e6d1daa78615f287e6d1daa78615f287e6",
            "efe598ef21b33d6d",
            "8c627c897323a2f8",
            "c436f541",
            "b81b2565ee373ca6dedca26a178b0c10",
        ),
        (
            "6a8970bf68c92caea84a8df28510858607126380cc47ab2d",
            "baf1ca7931213c4e",
            "8c637d887223a2f965b566eb014b0fa5d52300a3f7ea40fffc577203c71baf3b",
            "fa060a45",
            "c03c514abdb9e2c5aac038572b5e24553876b377aafb82eca5a9d73f8ab143d9ec74e6cad7db260c",
        ),
    ] {
        let [with, iv, key, fill, want] = [with, iv, key, fill, want].map(bytes);
        let mut own = wrap_twice_from(TRIPLE, &with, &iv, &key, &fill).unwrap();
        assert_eq!(own, want);
        assert_eq!(unwrap_twice(TRIPLE, &with, &iv, &own), Some(key));
        own[1] ^= 1;
        assert!(unwrap_twice(TRIPLE, &with, &iv, &own).is_none());
        assert!(unwrap_twice(TRIPLE, &with, &iv, &own[8..own.len() - 1]).is_none());
    }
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
