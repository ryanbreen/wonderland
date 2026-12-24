//! Stable keys only. A last-resort line comparison would hide false ties.
#![forbid(unsafe_code)]
use bu_collate::{general_rank, human_numeric, month, version, Marks};
fn main() {
    let marks = Marks::default();
    let mode = std::env::args().nth(2).unwrap();
    let mut lines = std::io::stdin()
        .lines()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    lines.sort_by(|a, b| match mode.as_str() {
        "-V" => version(a.bytes(), b.bytes()),
        "-h" => human_numeric(a.as_bytes(), b.as_bytes(), false, marks),
        "-g" => general_rank(a.as_bytes(), marks).cmp(&general_rank(b.as_bytes(), marks)),
        "-M" => month(a.as_bytes()).cmp(&month(b.as_bytes())),
        _ => unreachable!(),
    });
    for line in lines {
        println!("{line}");
    }
}
