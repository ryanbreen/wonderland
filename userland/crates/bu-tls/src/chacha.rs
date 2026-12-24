//! ChaCha20 stream cipher (RFC 8439 section 2.3 and 2.4).
//!
//! The cipher uses only 32-bit additions, rotations, and XORs, so its timing
//! does not depend on the key or the data.
//!

const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// The same word of several blocks, which a processor can work on at once.
const LANES: usize = 4;
type Lanes = [u32; LANES];
type State = [Lanes; 16];

#[inline(always)]
fn each(a: Lanes, b: Lanes, f: impl Fn(u32, u32) -> u32) -> Lanes {
    std::array::from_fn(|i| f(a[i], b[i]))
}

#[inline(always)]
fn quarter_round(state: &mut State, a: usize, b: usize, c: usize, d: usize) {
    for (left, right) in [(16, 12), (8, 7)] {
        state[a] = each(state[a], state[b], u32::wrapping_add);
        state[d] = each(state[d], state[a], |d, a| (d ^ a).rotate_left(left));
        state[c] = each(state[c], state[d], u32::wrapping_add);
        state[b] = each(state[b], state[c], |b, c| (b ^ c).rotate_left(right));
    }
}

/// The state for the blocks from `counter` on.
fn initial_state(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> State {
    let word = |bytes: &[u8]| [u32::from_le_bytes(bytes.try_into().unwrap()); LANES];
    let mut state = [[0; LANES]; 16];
    for (slot, constant) in state.iter_mut().zip(CONSTANTS) {
        *slot = [constant; LANES];
    }
    for (slot, chunk) in state[4..12].iter_mut().zip(key.chunks_exact(4)) {
        *slot = word(chunk);
    }
    state[12] = std::array::from_fn(|i| counter.wrapping_add(i as u32));
    for (slot, chunk) in state[13..].iter_mut().zip(nonce.chunks_exact(4)) {
        *slot = word(chunk);
    }
    state
}

fn block_words(input: &State) -> State {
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
        *out = each(*out, *original, u32::wrapping_add);
    }
    state
}
/// The bytes of one of the blocks.
fn block_bytes(words: &State, lane: usize) -> [u8; 64] {
    let mut out = [0; 64];
    for (chunk, word) in out.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&word[lane].to_le_bytes());
    }
    out
}

/// The ChaCha20 block function: one 64-byte keystream block.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    block_bytes(&block_words(&initial_state(key, counter, nonce)), 0)
}

/// XOR `data` with the keystream that starts at block `counter`.
/// Encryption and decryption are the same operation.
pub fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut state = initial_state(key, counter, nonce);
    for chunk in data.chunks_mut(64 * LANES) {
        let words = block_words(&state);
        for (lane, part) in chunk.chunks_mut(64).enumerate() {
            for (byte, own) in part.iter_mut().zip(block_bytes(&words, lane)) {
                *byte ^= own;
            }
        }
        state[12] = state[12].map(|n| n.wrapping_add(LANES as u32));
    }
}
