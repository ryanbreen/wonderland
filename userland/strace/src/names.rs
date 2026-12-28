//! The signature of each number, for this processor.
use crate::signatures::{Signature, TABLE};
use std::sync::OnceLock;

/// More than the numbers that the kernel has given out.
const COUNT: usize = 512;

fn table() -> &'static [Option<&'static Signature>; COUNT] {
    static KNOWN: OnceLock<[Option<&'static Signature>; COUNT]> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut table = [None; COUNT];
        for signature in TABLE {
            if let Some(number) = bu_calls::number(signature.name) {
                table[number as usize] = Some(signature);
            }
        }
        table
    })
}

pub fn signature(number: u32) -> Option<&'static Signature> {
    table().get(number as usize).copied().flatten()
}
pub fn name(number: u32) -> Option<&'static str> {
    signature(number).map(|signature| signature.name)
}
