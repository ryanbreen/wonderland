//! The signature of each number, for this processor.
use crate::signatures::{Signature, TABLE};
use std::sync::OnceLock;

/// The errors that the kernel keeps to itself. A program sees one only where a call lets it out.
pub const KERNEL_ERRORS: [(&str, i64); 13] = [
    ("ENOIOCTLCMD", 515),
    ("EPROBE_DEFER", 517),
    ("EOPENSTALE", 518),
    ("EBADHANDLE", 521),
    ("ENOTSYNC", 522),
    ("EBADCOOKIE", 523),
    ("ENOTSUPP", 524),
    ("ETOOSMALL", 525),
    ("ESERVERFAULT", 526),
    ("EBADTYPE", 527),
    ("EJUKEBOX", 528),
    ("EIOCBQUEUED", 529),
    ("ERECALLCONFLICT", 530),
];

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
