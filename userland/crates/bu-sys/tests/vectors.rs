//! The functions that use vector instructions, over data that end where their allocation ends.
//! Miri runs this too, for x86-64, and stops at a load or a store outside of what it may touch.
//! The answers themselves are compared with published ones by the packages that use these.
use bu_sys::{aes, chacha, cpu, sha};

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|at| (at * 7 + 1) as u8).collect()
}

/// One call for all blocks, and one for each.
#[test]
fn many_blocks_hash_as_one_after_another() {
    let data = bytes(5 * 128).into_boxed_slice();
    let mut states = [[2; 8]; 2];
    sha::sha256(&mut states[0], &[0x5a82_7999; 64], &data);
    for block in data.chunks(64) {
        sha::sha256(&mut states[1], &[0x5a82_7999; 64], &block.to_vec().into_boxed_slice());
    }
    assert_eq!(states[0], states[1]);
}

/// The same for the ones whose instructions Miri does not know.
#[cfg(not(miri))]
#[test]
fn the_other_hashes_too() {
    let data = bytes(5 * 128).into_boxed_slice();
    let (mut one, mut two) = ([[1; 5]; 2], [[3; 8]; 2]);
    sha::sha1(&mut one[0], &[1, 2, 3, 4], &data);
    sha::sha512(&mut two[0], &[0x428a_2f98_d728_ae22; 80], &data);
    for block in data.chunks(64) {
        sha::sha1(&mut one[1], &[1, 2, 3, 4], &block.to_vec().into_boxed_slice());
    }
    for block in data.chunks(128) {
        sha::sha512(&mut two[1], &[0x428a_2f98_d728_ae22; 80], &block.to_vec().into_boxed_slice());
    }
    assert_eq!((one[0], two[0]), (one[1], two[1]));
}

#[test]
fn what_is_sealed_opens() {
    let Some(keys) = aes::Keys::new((0..11).map(|round| [round * 3; 16]).collect()) else {
        return; // This processor lacks the instructions.
    };
    let powers = [1, 2, 3, 4, 5, 6, 7, u128::MAX];
    for len in [0, 1, 15, 16, 17, 127, 128, 129, 200, 256, 271] {
        let plain = bytes(len);
        let mut data = plain.clone().into_boxed_slice();
        let tag = keys.seal(&powers, &[9; 12], &plain[..len / 3], &mut data);
        assert_eq!(tag, keys.open(&powers, &[9; 12], &plain[..len / 3], &mut data));
        assert_eq!(*data, *plain);
        keys.counter(&[7; 12], u32::MAX, &mut data);
        keys.counter(&[7; 12], u32::MAX, &mut data);
        assert_eq!(*data, *plain);
    }
}

#[test]
fn a_stream_added_twice_is_gone() {
    for count in 0..4 {
        let mut data = vec![[1; 256]; count].into_boxed_slice();
        let mut heard = 0;
        for order in [chacha::Order::Before, chacha::Order::After] {
            assert!(chacha::groups(&[5; 16], &mut data, order, |part| heard += part.len()));
        }
        assert!(data.iter().all(|group| *group == [1; 256]));
        assert_eq!(heard, 2 * 16 * count);
    }
}

#[test]
fn a_fold_leaves_less_than_a_block() {
    for len in 0..150 {
        let data = bytes(len).into_boxed_slice();
        if let Some((_, rest)) = cpu::fold::<0xc96c_5795_d787_0f42>(u64::MAX, &data) {
            assert!(rest.len() < 16);
        }
        if let Some((_, rest)) = cpu::fold_high::<0x04c1_1db7>(u32::MAX, &data) {
            assert!(rest.len() < 16);
        }
    }
}
