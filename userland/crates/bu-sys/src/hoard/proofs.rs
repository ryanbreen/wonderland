//! What docs/unsafe-claims.toml calls proved. Kani tries every value of each `any`, within the
//! bounds that a harness assumes: `cargo kani -p bu-sys --harness NAME`. No program has this code.
use super::*;

/// For every layout there is: a small one gets a block as large and as aligned as it asks for.
#[kani::proof]
fn a_size_covers_what_was_asked() {
    let Ok(asked) = Layout::from_size_align(kani::any(), kani::any()) else {
        return;
    };
    if let Some(size) = small(asked) {
        assert!(size < SIZES);
        assert!(layout(size).size() >= asked.size() && layout(size).size() < asked.size() + STEP);
        assert!(layout(size).align() >= asked.align());
    }
}

/// For each rest of a piece and each size: the block is aligned and inside memory that is ours,
/// and the rest goes on the list of exactly its own size.
#[kani::proof]
fn a_block_is_cut_from_a_piece() {
    let steps: usize = kani::any();
    kani::assume(steps <= SIZES);
    let left = steps * STEP;
    // SAFETY: [local] the size is not 0, and `left` is at most the size.
    let rest = unsafe {
        let piece = System.alloc(Layout::from_size_align(FIRST, STEP).unwrap());
        kani::assume(!piece.is_null());
        piece.add(FIRST - left)
    };
    let blocks = Blocks {
        free: [const { Cell::new(ptr::null_mut()) }; SIZES],
        rest: Cell::new(rest),
        left: Cell::new(left),
        all: Cell::new(FIRST),
    };
    let size: usize = kani::any();
    kani::assume(size < SIZES);
    let block = blocks.take(size);
    if block.is_null() {
        return;
    }
    let bytes = layout(size).size();
    assert!(block.align_offset(STEP) == 0);
    // SAFETY: [local] this is the question: Kani fails where a byte is not in a live allocation.
    unsafe {
        block.write(1);
        block.add(bytes - 1).write(1);
    }
    if left < bytes && left > 0 {
        let old = blocks.take(steps - 1);
        assert!(old == rest);
        // SAFETY: [local] the same question for the rest of the last piece.
        unsafe { old.add(left - 1).write(1) };
    }
    kani::cover!(left < bytes && left > 0);
    kani::cover!(left >= bytes);
}
