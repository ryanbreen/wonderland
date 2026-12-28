//! The files that count how many inodes and bytes each user, group, and project has.
use super::super::files::{is_directory, mode};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::mend::Part;
use super::volume::Volume;
use super::{Mode, Problem};
use crate::make::quota::{counted, pieces, read_file, Limits, Usage, FILES, IMMUTABLE};

const NAMES: [&str; 3] = ["user", "group", "project"];
const UPDATE: [&str; 3] = [
    "Update quota info for quota type 0",
    "Update quota info for quota type 1",
    "Update quota info for quota type 2",
];

impl Volume<'_> {
    /// Whether the superblock names files that can be those of quota. One of something
    /// else that takes the place of one would be lost.
    pub fn check_quota_files(&mut self) -> Result<()> {
        self.strange = [false; 3];
        let on = self.disk.restrict() & QUOTA != 0;
        for kind in 0..3 {
            let n = long(&self.disk.sb, FILES[kind].2);
            if n == 0 {
                continue;
            }
            // Without the feature nothing is looked for there, but a later check by
            // another program could still clear the inode.
            let right = if !on {
                n == FILES[kind].0 && kind < 2
            } else if kind < 2 {
                n == FILES[kind].0
            } else {
                (self.first_inode()..=self.inodes()).contains(&n) && self.is_quota_file(n)?
            };
            if right {
                continue;
            }
            let text = format!("Invalid {} quota inode {n}.", NAMES[kind]);
            if self.ask(Problem::new(text))? {
                put32(&mut self.disk.sb, FILES[kind].2, 0);
            } else {
                self.strange[kind] = true;
            }
        }
        Ok(())
    }
    /// A file that no program can change and that nothing names, or one that begins as
    /// it should.
    fn is_quota_file(&mut self, n: usize) -> Result<bool> {
        let inode = self.inode(n)?;
        if mode(&inode) >> 12 != 8 || word(&inode, 26) != 1 {
            return Ok(false);
        }
        if long(&inode, 32) & IMMUTABLE != 0 && self.names()?[n] == 0 {
            return Ok(true);
        }
        let places = self.data_blocks(&inode, n).unwrap_or_default();
        let Some(&first) = places.first() else {
            return Ok(false);
        };
        Ok(long(&self.block(first)?, 0) == FILES[2].1 as usize)
    }
    /// What all users, groups, and projects have.
    fn usage(&mut self) -> Result<[Usage; 3]> {
        let mut usage = [Usage::new(), Usage::new(), Usage::new()];
        let bytes = self.disk.inode_bytes();
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let used = match group.expected {
                Some(_) => self.disk.ipg.saturating_sub(group.unused),
                None => self.disk.ipg,
            };
            let blocks = (used * bytes).div_ceil(self.disk.size);
            let table = self.run(group.table, blocks)?;
            for (i, inode) in table.chunks_exact(bytes).take(used).enumerate() {
                let n = g * self.disk.ipg + i + 1;
                let own = n != 2 && n < self.first_inode() || self.is_kept(n);
                if own || word(inode, 26) == 0 || kind(inode) == 0 {
                    continue;
                }
                // The number of the project is among the fields past the first 128 bytes.
                let project = bytes >= 160 && word(inode, 128) >= 32;
                let owners = [
                    word(inode, 2) | word(inode, 120) << 16,
                    word(inode, 24) | word(inode, 122) << 16,
                    if project { long(inode, 156) } else { 0 },
                ];
                let held = self.held(inode) * self.disk.size;
                for (usage, owner) in usage.iter_mut().zip(owners) {
                    let (inodes, bytes) = usage.entry(owner).or_default();
                    *inodes += 1;
                    *bytes += held;
                }
            }
        }
        Ok(usage)
    }
    /// Compare the files with what was counted. They keep the limits.
    pub fn quotas(&mut self) -> Result<()> {
        if (0..3).all(|kind| self.quota_file(kind).is_none()) {
            return Ok(());
        }
        let usage = self.usage()?;
        for (kind, usage) in usage.iter().enumerate() {
            let Some(n) = self.quota_file(kind) else {
                continue;
            };
            let found = self.read_quota(n, FILES[kind].1);
            let mut wrong = found.is_none();
            let limits = match found {
                None => {
                    self.say(&format!("The {} quota file is damaged.", NAMES[kind]))?;
                    Limits::default()
                }
                Some((order, limits)) => {
                    for owner in &order {
                        let said = counted(&limits.records[owner]);
                        let found = usage.get(owner).copied().unwrap_or_default();
                        if said != found {
                            wrong = true;
                            self.warn(&format!(
                                "[QUOTA WARNING] Usage inconsistent for ID {owner}:actual ({}, {}) != expected ({}, {})",
                                found.1, found.0, said.1, said.0
                            ))?;
                        }
                    }
                    for owner in usage.keys().filter(|&n| !limits.records.contains_key(n)) {
                        wrong = true;
                        self.warn(&format!("[QUOTA WARNING] Missing quota entry ID {owner}"))?;
                    }
                    limits
                }
            };
            if !wrong {
                continue;
            }
            let problem = if self.mode == Mode::Preen {
                Problem::new(UPDATE[kind]).after("").verb("", "")
            } else {
                Problem::new("").after("").verb(UPDATE[kind], "")
            };
            if self.ask(problem)? {
                self.write_quota(kind, n, &pieces(FILES[kind].1, usage, &limits))?;
            }
        }
        Ok(())
    }
    fn read_quota(&mut self, n: usize, mark: u32) -> Option<(Vec<usize>, Limits)> {
        let inode = self.inode(n).ok()?;
        if mode(&inode) >> 12 != 8 || is_directory(&inode) {
            return None;
        }
        // One with a hole is damaged too.
        let blocks = long(&inode, 4).div_ceil(self.disk.size);
        let places = self.data_blocks(&inode, n).ok()?;
        if places.len() != blocks {
            return None;
        }
        let mut file = Vec::new();
        for at in places {
            file.extend(self.block(at).ok()?);
        }
        read_file(&file, mark)
    }
    /// Give a file of quota other contents, in other blocks.
    fn write_quota(&mut self, kind: usize, n: usize, pieces: &[Vec<u8>]) -> Result<()> {
        let size = self.disk.size;
        let old = self.inode(n)?;
        if mode(&old) >> 12 == 8 && word(&old, 26) != 0 {
            for run in self.disk.map(self.f, n, &old)? {
                for at in run.block..run.block + run.count {
                    self.release(at)?;
                }
            }
        }
        let bytes = pieces.concat();
        let count = bytes.len().div_ceil(size);
        // Some more lead to them.
        if self.room() < count + count / 64 + 8 {
            return Err(Error::other(format!(
                "there is no room for the {} quota file of {count} blocks",
                NAMES[kind]
            )));
        }
        let data = self.largest(count)?;
        let places = data
            .iter()
            .flat_map(|part: &Part| part.block..part.block + part.count);
        for (at, part) in places.zip(bytes.chunks(size)) {
            let mut block = part.to_vec();
            block.resize(size, 0);
            self.stage(at, block);
        }
        let mut inode = self.new_inode(0o100600, 1, bytes.len());
        let flags = long(&inode, 32) | IMMUTABLE;
        put32(&mut inode, 32, flags);
        self.stage_inode(n, inode)?;
        self.remake(n, &data, Vec::new(), true)?;
        put32(&mut self.disk.sb, FILES[kind].2, n);
        Ok(())
    }
    /// Make the files of these kinds, whose inodes nothing uses.
    pub fn make_quotas(&mut self, new: [Option<usize>; 3]) -> Result<()> {
        let usage = self.usage()?;
        for (kind, n) in new.into_iter().enumerate() {
            if let Some(n) = n {
                let file = pieces(FILES[kind].1, &usage[kind], &Limits::default());
                self.write_quota(kind, n, &file)?;
            }
        }
        Ok(())
    }
}
