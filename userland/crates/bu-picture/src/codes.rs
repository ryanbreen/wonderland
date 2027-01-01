//! Codes of the lengths that suit how often each symbol comes, for JPEG and WebP.
use std::{cmp::Reverse, collections::BinaryHeap};

/// The lengths of a Huffman code, with 0 for a symbol that never comes. None is longer than MOST
/// bits, which must have room for all symbols.
pub fn lengths(counts: &[u32], most: u8) -> Vec<u8> {
    let mut out = vec![0; counts.len()];
    // With each try the rare symbols count as less rare, until no code is too long.
    for floor in 0.. {
        // The higher symbol comes first, so that it gets the longest code among equals.
        let mut heap = BinaryHeap::new();
        let mut parents: Vec<usize> = Vec::new();
        let mut leaves = Vec::new();
        for (symbol, count) in counts.iter().enumerate().rev() {
            if *count > 0 {
                let weight = u64::from(*count).max((1u64 << floor) - 1);
                heap.push(Reverse((weight, leaves.len())));
                leaves.push(symbol);
                parents.push(0);
            }
        }
        if leaves.len() == 1 {
            out[leaves[0]] = 1;
            return out;
        }
        while let Some(Reverse((one, first))) = heap.pop() {
            let Some(Reverse((other, second))) = heap.pop() else {
                break;
            };
            let node = parents.len();
            parents.push(node);
            (parents[first], parents[second]) = (node, node);
            heap.push(Reverse((one + other, node)));
        }
        // A parent stands behind its children.
        let mut depths = vec![0u8; parents.len()];
        for node in (0..parents.len().saturating_sub(1)).rev() {
            depths[node] = depths[parents[node]].saturating_add(1);
        }
        if depths[..leaves.len()].iter().all(|depth| *depth <= most) {
            for (symbol, depth) in leaves.iter().zip(&depths) {
                out[*symbol] = *depth;
            }
            break;
        }
    }
    out
}

/// The symbols that have a code, in the order of their codes.
pub fn places(lengths: &[u8]) -> Vec<usize> {
    let mut places: Vec<usize> = (0..lengths.len()).filter(|at| lengths[*at] > 0).collect();
    places.sort_by_key(|at| lengths[*at]);
    places
}
