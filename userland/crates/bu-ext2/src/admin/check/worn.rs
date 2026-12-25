//! The list of the blocks that the device has damaged, which the first inode
//! keeps so that no file gets them.
use super::super::files::{has_extents, Run, Use};
use super::super::*;
use super::mend::Part;
use super::volume::Volume;
use super::{Event, Halt};
use std::collections::{BTreeMap, BTreeSet};

/// Blocks that cannot be read or written, for the list that the volume keeps.
pub struct Damaged<'a> {
    /// Those that are listed already stay.
    pub more: bool,
    /// Finds them. It is given the size of a block, and how many there are.
    #[allow(clippy::type_complexity)]
    pub find: Box<dyn FnMut(usize, usize) -> Result<Vec<usize>> + 'a>,
}
/// A list that takes the place of the old one when all is known that is in use.
#[derive(Clone)]
pub(super) struct Listed {
    pub blocks: Vec<usize>,
    /// The blocks that led to those of the old list.
    old: Vec<Part>,
}

impl Volume<'_> {
    /// Find out which blocks are damaged. The volume gets the list in the first
    /// pass.
    pub fn look_for_damaged(&mut self, damaged: &mut Damaged) -> Result<()> {
        let inode = self.inode(1)?;
        let sound = word(&inode, 0) == 0 && word(&inode, 26) == 0 && !has_extents(&inode);
        let old = if damaged.more {
            // It is read once, so that nothing can be missing from what is kept.
            let runs = self.disk.map(self.f, 1, &inode).ok();
            let Some(runs) = runs.filter(|_| sound) else {
                // What is on it would go back to the free blocks.
                self.say("The list of damaged blocks cannot be read, so nothing is added to it.")?;
                self.tally.errors = true;
                return Err(Error::other(Halt::Refused));
            };
            let part = |run: Run| Part {
                first: match run.place {
                    Use::Data(first) => Some(first),
                    _ => None,
                },
                block: run.block,
                count: run.count,
                unwritten: run.unwritten,
                leads: None,
            };
            runs.into_iter().map(part).collect()
        } else if sound {
            self.lead(1, &inode).unwrap_or_default()
        } else {
            Vec::new()
        };
        let (data, old): (Vec<_>, Vec<_>) = old.into_iter().partition(|part| part.first.is_some());
        let before: BTreeSet<usize> = data
            .iter()
            .flat_map(|part| part.block..part.block + part.count)
            .collect();
        (self.tell)(&self.label, Event::Search)?;
        let mut found = (damaged.find)(self.disk.size, self.disk.blocks)?;
        if damaged.more {
            found.extend(&before);
        }
        let mut seen = BTreeSet::new();
        found.retain(|&block| seen.insert(block));
        let mut needed = BTreeMap::new();
        let mut blocks = Vec::new();
        // The list has 32 bits for the number of a block.
        let end = self.disk.blocks.min(1 << 32);
        for block in found {
            if !(self.disk.first..end).contains(&block) {
                self.say(&format!("Bad block {block} out of range; ignored."))?;
                continue;
            }
            let g = (block - self.disk.first) / self.disk.per;
            if !needed.contains_key(&g) {
                needed.insert(g, self.own(g));
            }
            if needed[&g].iter().any(|range| range.contains(&block)) {
                self.say(&format!(
                    "Block {block} is damaged, and the filesystem needs it, so it is not listed."
                ))?;
                continue;
            }
            blocks.push(block);
        }
        blocks.sort_unstable();
        self.named("Updating bad block inode.")?;
        for &block in &blocks {
            if !before.contains(&block) {
                self.adjust(block, true)?;
            }
        }
        for &block in &before {
            if blocks.binary_search(&block).is_err() {
                self.adjust(block, false)?;
            }
        }
        self.tally.modified = true;
        self.listed = Some(Listed { blocks, old });
        Ok(())
    }
    /// Claim what will be listed before any file can.
    pub fn claim_damaged(&mut self) {
        let Some(listed) = &self.listed else {
            return;
        };
        for &block in &listed.blocks {
            self.blocks.claim(block, 1, |_| {});
        }
        for part in &listed.old {
            self.blocks.claim(part.block, part.count, |_| {});
        }
        self.census.bad = listed.blocks.len();
    }
    /// Have the first inode lead to the blocks, and to nothing else.
    pub fn list_damaged(&mut self) -> Result<()> {
        let Some(Listed { blocks, old }) = self.listed.take() else {
            return Ok(());
        };
        let mut inode = self.inode(1)?;
        inode[..128].fill(0);
        for at in [8, 12, 16] {
            put32(&mut inode, at, self.time);
        }
        let size = blocks.len() * self.disk.size;
        put32(&mut inode, 4, size & 0xffff_ffff);
        put32(&mut inode, 108, size >> 32);
        self.stage_inode(1, inode)?;
        let part = |(i, &block)| Part {
            first: Some(i),
            block,
            count: 1,
            unwritten: false,
            leads: None,
        };
        let data: Vec<_> = blocks.iter().enumerate().map(part).collect();
        let pool = old
            .into_iter()
            .filter(|part| !self.twice.has(part.block))
            .collect();
        self.near = self.disk.first;
        // The counts change along with the bitmaps, which are as they were.
        let taken = self.taken.len();
        self.counted = true;
        let left = self.remake(1, &data, pool, true);
        let left = left.and_then(|left| left.into_iter().try_for_each(|at| self.release(at)));
        self.counted = false;
        self.doubtful |= self.taken.len() > taken;
        left
    }
}

#[test]
fn a_list_that_cannot_be_read_gets_no_additions() {
    use super::{check, tests, Mode, Request};
    let (mut f, _, _) = tests::volume("worn");
    let node = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
    // Block 3500 is on the list, and what leads to the rest of it is damaged.
    write(&mut f, node + 40, &3500u32.to_le_bytes()).unwrap();
    write(&mut f, node + 88, &99999u32.to_le_bytes()).unwrap();
    let before = read(&mut f, 0, 4 << 20).unwrap();
    let list = |f: &mut File, more| {
        let find = Box::new(|_, _| Ok(vec![3600]));
        let request = Request {
            damaged: Some(Damaged { more, find }),
            ..tests::asks(Mode::Yes)
        };
        check(f, request, |_, _| Ok(true)).unwrap()
    };
    assert!(list(&mut f, true).halted == Some(Halt::Refused));
    assert!(read(&mut f, 0, 4 << 20).unwrap() == before);
    // A new list takes the place of the old one, and another is added to that.
    let report = list(&mut f, false);
    assert!(report.halted.is_none() && report.census.bad == 1);
    write(&mut f, node + 44, &3601u32.to_le_bytes()).unwrap();
    assert_eq!(list(&mut f, true).census.bad, 2);
}
