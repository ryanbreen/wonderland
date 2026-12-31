//! Find the file systems of partitions that are gone.
use crate::{
    disk::Disk,
    place::{Free, Span},
    talk::{Answer, Result, Stop, Talk},
    unit::Unit,
};
use bu_part::{Part, Table};
use bu_sys::{handlers::caught, signal::SIGINT};
use std::time::Instant;

pub struct Found {
    pub system: &'static str,
    pub span: Span,
    pub logical: bool,
}

/// The bytes that are looked at in one step.
const STEP: u64 = 1 << 20;

/// The mark of a file system is in the blocks of 512 bytes that end this far behind its start.
const REACH: u64 = (64 << 10) + 512;

/// Where a file system can start, in bytes before these 512 bytes, by what they have.
fn before(block: &[u8]) -> Vec<u64> {
    let has = |at: usize, mark: &[u8]| block[at..].starts_with(mark);
    let mut found = Vec::new();
    // The number of the group is that of a copy of the superblock.
    if has(56, &[0x53, 0xef]) && has(90, &[0, 0]) {
        found.push(1024);
    }
    if has(510, &[85, 170]) && matches!(block[0], 0xe9 | 0xeb) || has(0, b"XFSB") {
        found.push(0);
    }
    if has(502, b"SWAPSPACE2") {
        found.extend([4096, 8192, 16384, 32768, 65536].map(|page| page - 512));
    }
    if has(64, b"_BHRfS_M") || has(0, b"BREENFSS") {
        found.push(65536);
    }
    if has(0, &[0x10, 0x20, 0xf5, 0xf2]) {
        found.push(1024);
    }
    found
}

/// Look for a file system that starts in one of these sectors and is in no partition, until the
/// user wants one.
pub fn search(
    disk: &Disk,
    talk: &mut Talk,
    table: &Table,
    [from, to]: Free,
    unit: Unit,
) -> Result<Option<Found>> {
    let sector = disk.shape.sector;
    let step = STEP / sector;
    let started = Instant::now();
    let (mut shown, keys) = (0, caught(SIGINT));
    // Of what the user has seen, and what the partitions have, nothing is offered.
    let mut taken: Vec<Free> = table
        .parts()
        .filter(|(i, p)| table.part(i - 1) != Part::Extended && !table.stands_for_all(i - 1, p))
        .map(|(_, p)| [p.start as u64, p.last() as u64])
        .collect();
    let outer = table.extended().map(|(_, p)| [p.start as u64, p.last() as u64]);
    let mut at = from;
    let end = to + REACH.div_ceil(sector);
    while at < end {
        if caught(SIGINT) != keys {
            return Ok(None);
        }
        let seconds = started.elapsed().as_secs();
        if seconds > shown {
            shown = seconds;
            let done = (at - from) * 100 / (end - from).max(1);
            let left = seconds * (100 - done) / done.max(1);
            talk.show_progress(&format!(
                "searching for file systems... {done}%\t(time left {:02}:{:02})",
                left / 60,
                left % 60
            ))?;
        }
        let bytes = disk.bytes(at, step.min(end - at))?;
        for (i, block) in bytes.chunks_exact(512).enumerate() {
            if block.iter().all(|b| *b == 0) {
                continue;
            }
            for back in before(block) {
                let Some(start) = (at * sector + i as u64 * 512).checked_sub(back) else {
                    continue;
                };
                let first = start / sector;
                if start % sector != 0 || !(from..=to).contains(&first) || !is_free(&taken, [first, first]) {
                    continue;
                }
                let Some((system, last)) = disk.system_at(first) else {
                    continue;
                };
                let span = [first, last];
                if !is_free(&taken, span) {
                    continue;
                }
                let logical = outer.is_some_and(|[a, b]| a < first && last <= b);
                let part = if logical { "logical" } else { "primary" };
                let [a, b] = [disk.shape.show(first, unit), disk.shape.show(last, unit)];
                let text = format!("Information: A {system} {part} partition was found at {a} -> {b}.  Do you want to add it to the partition table?");
                match talk.ask(&text, &[Answer::Yes, Answer::No, Answer::Cancel])? {
                    Answer::Yes => return Ok(Some(Found { system, span, logical })),
                    Answer::No => taken.push(span),
                    _ => return Err(Stop::Failed),
                }
            }
        }
        at += step;
    }
    Ok(None)
}

fn is_free(taken: &[Free], [from, to]: Free) -> bool {
    !taken.iter().any(|[a, b]| *a <= to && from <= *b)
}
