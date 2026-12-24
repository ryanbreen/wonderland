//! ChaCha20 stream cipher (RFC 8439 section 2.3 and 2.4).
//!
//! The cipher uses only 32-bit additions, rotations, and XORs, so its timing
//! does not depend on the key or the data.

const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

#[inline(always)]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

fn initial_state(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u32; 16] {
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
    let mut state = [0u32; 16];
    state[..4].copy_from_slice(&CONSTANTS);
    for (slot, chunk) in state[4..12].iter_mut().zip(key.chunks_exact(4)) {
        *slot = word(chunk);
    }
    state[12] = counter;
    for (slot, chunk) in state[13..].iter_mut().zip(nonce.chunks_exact(4)) {
        *slot = word(chunk);
    }
    state
}

fn block_words(input: &[u32; 16]) -> [u32; 16] {
    let mut state = *input;
    for _ in 0..10 {
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }
    for (out, original) in state.iter_mut().zip(input) {
        *out = out.wrapping_add(*original);
    }
    state
}

/// The ChaCha20 block function: one 64-byte keystream block.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let words = block_words(&initial_state(key, counter, nonce));
    let mut out = [0u8; 64];
    for (chunk, word) in out.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// XOR `data` with the keystream that starts at block `counter`.
/// Encryption and decryption are the same operation.
pub fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut state = initial_state(key, counter, nonce);
    let (groups, mut rest) = data.as_chunks_mut::<256>();
    if bu_sys::chacha::groups(&state, groups) {
        state[12] = state[12].wrapping_add(4 * groups.len() as u32);
    } else {
        rest = data;
    }
    for chunk in rest.chunks_mut(64) {
        let words = block_words(&state);
        for (bytes, word) in chunk.chunks_mut(4).zip(words) {
            for (byte, key_byte) in bytes.iter_mut().zip(word.to_le_bytes()) {
                *byte ^= key_byte;
            }
        }
        state[12] = state[12].wrapping_add(1);
    }
}

/// RFC 8439 sections 2.3.2 and 2.4.2, and the last word of the counter's way round.
#[test]
fn examples_of_rfc_8439() {
    use crate::fixture::bytes;
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let block = chacha20_block(
        &key,
        1,
        &bytes("000000090000004a00000000").try_into().unwrap(),
    );
    let want = concat!(
        "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e",
        "d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e"
    );
    assert_eq!(block[..], bytes(want));
    let nonce = bytes("000000000000004a00000000").try_into().unwrap();
    let text = b"Ladies and Gentlemen of the class of '99: If I could offer you \
        only one tip for the future, sunscreen would be it.";
    let mut data = text.to_vec();
    chacha20_xor(&key, 1, &nonce, &mut data);
    let want = concat!(
        "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0b",
        "f91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d8",
        "07ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab7793736",
        "5af90bbf74a35be6b40b8eedf2785e42874d"
    );
    assert_eq!(data, bytes(want));
    // Any part of the stream is made of single blocks.
    for size in [0, 1, 63, 64, 65, 255, 256, 257, 700, 1030] {
        let mut data = vec![0; size];
        chacha20_xor(&key, u32::MAX - 2, &nonce, &mut data);
        let count = |i: usize| (u32::MAX - 2).wrapping_add(i as u32);
        let single = (0..17).flat_map(|i| chacha20_block(&key, count(i), &nonce));
        assert_eq!(data, single.take(size).collect::<Vec<_>>());
    }
}
