//! The files that count how many inodes and bytes each user, group, and project has.
use super::super::files::{length, mode, Use};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::mend::Part;
use super::volume::Volume;
use super::{Mode, Problem};
use crate::make::quota::{
    counted, pieces, read_file, Found, Limits, Usage, FILES, IMMUTABLE, PIECE,
};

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
                let held = self.disk.held(inode) * self.disk.size;
                for (usage, owner) in usage.iter_mut().zip(owners) {
                    let (inodes, bytes) = usage.entry(owner).or_default();
                    *inodes += 1;
                    *bytes += held;
                }
            }
        }
        Ok(usage)
    }
    /// What the file of users, groups, or projects says of each: the bytes, the limits for
    /// those, the inodes, and the limits for those.
    pub fn quota_records(&mut self, kind: usize, n: usize) -> Result<Vec<(usize, [usize; 6])>> {
        let (found, unread) = self.read_quota(n, FILES[kind].1)?;
        if unread {
            return Err(bad());
        }
        let row = |id: &usize| {
            let r = &found.limits.records[id];
            let wide = |at: usize| long(r, at) | long(r, at + 4) << 32;
            let (inodes, bytes) = counted(r);
            let row = [bytes, wide(40), wide(32), inodes, wide(16), wide(8)];
            (*id, row)
        };
        Ok(found.order.iter().map(row).collect())
    }
    /// Compare the files with what was counted. They keep the limits. Without questions, only
    /// a file that is whole is written, which has other counts or lacks someone.
    pub fn quotas(&mut self) -> Result<()> {
        if (0..3).all(|kind| self.quota_file(kind).is_none()) {
            return Ok(());
        }
        let usage = self.usage()?;
        for (kind, usage) in usage.iter().enumerate() {
            let Some(n) = self.quota_file(kind) else {
                continue;
            };
            let (found, unread) = self.read_quota(n, FILES[kind].1)?;
            let preen = self.mode == Mode::Preen;
            let name = NAMES[kind];
            let state = match (unread, found.damaged) {
                (true, _) => Some("cannot be read in full"),
                (_, true) => Some("is damaged"),
                _ => None,
            };
            let stays = state.map(|state| format!("The {name} quota file {state}"));
            if let Some(what) = stays.as_ref().filter(|_| !preen) {
                let ids = match found.limited() {
                    1 => "1 ID".into(),
                    many => format!("{many} IDs"),
                };
                self.say(&format!(
                    "{what}.  Limits were found for {ids}, and others may be lost."
                ))?;
            }
            let mut wrong = stays.is_some();
            let limits = &found.limits;
            for owner in &found.order {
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
            // Without any record, it is no news that one is missing.
            let some = !found.order.is_empty() || !found.damaged;
            for owner in usage
                .keys()
                .filter(|&n| some && !limits.records.contains_key(n))
            {
                wrong = true;
                self.warn(&format!("[QUOTA WARNING] Missing quota entry ID {owner}"))?;
            }
            if !wrong {
                continue;
            }
            let problem = match stays.filter(|_| preen) {
                Some(what) => Problem::new(format!("{what}, and stays as it is."))
                    .after("")
                    .stop(),
                None if preen => Problem::new(UPDATE[kind]).after("").verb("", ""),
                None => Problem::new("").after("").verb(UPDATE[kind], ""),
            };
            if self.ask(problem)?
                && !self.write_quota(kind, n, &pieces(FILES[kind].1, usage, limits))?
            {
                self.say(&format!("There is no room for the {name} quota file."))?;
                self.tally.errors = true;
            }
        }
        Ok(())
    }
    /// What can be read of a file, and whether the device did not give all of it.
    fn read_quota(&mut self, n: usize, mark: u32) -> Result<(Found, bool)> {
        let inode = self.inode(n)?;
        let size = self.disk.size;
        let mut runs = Vec::new();
        let mut unread = false;
        if mode(&inode) >> 12 == 8 {
            // What comes before a damaged place still counts.
            let walked = self.disk.walk(self.f, n, &inode, &mut runs);
            unread = walked.is_err_and(|e| {
                e.raw_os_error().is_some() || e.kind() == io::ErrorKind::UnexpectedEof
            });
        }
        // Where each run begins in the file, on the volume, and how long it is. They are in
        // the order of the file.
        let runs: Vec<_> = runs
            .iter()
            .filter_map(|run| match run.place {
                Use::Data(first) => Some((first, run.block, run.count)),
                _ => None,
            })
            .collect();
        let per = size / PIECE;
        let places: Vec<_> = runs
            .iter()
            .map(|&(first, _, count)| first * per..(first + count) * per)
            .collect();
        // Pieces that follow each other are often in one block.
        let mut last: Option<(usize, Vec<u8>)> = None;
        let piece = |n: usize| {
            let run = runs
                .partition_point(|run| run.0 <= n / per)
                .checked_sub(1)?;
            let (first, block, count) = runs[run];
            let at = Some(n / per - first).filter(|&at| at < count)? + block;
            if last.as_ref().is_none_or(|(known, _)| *known != at) {
                match self.block(at) {
                    Ok(block) => last = Some((at, block)),
                    Err(_) => {
                        unread = true;
                        return None;
                    }
                }
            }
            let (_, block) = last.as_ref()?;
            Some(block[n % per * PIECE..][..PIECE].to_vec())
        };
        let mut found = read_file(&places, piece, mark);
        let blocks: usize = runs.iter().map(|run| run.2).sum();
        found.damaged |= blocks != length(&inode).div_ceil(size);
        Ok((found, unread))
    }
    /// Give a file of quota other contents. The answer says whether there was room. Where
    /// there is room for both, the old ones stay until the inode leads to the new ones.
    fn write_quota(&mut self, kind: usize, n: usize, pieces: &[Vec<u8>]) -> Result<bool> {
        let size = self.disk.size;
        let bytes = pieces.concat();
        let count = bytes.len().div_ceil(size);
        // Some more lead to them.
        let need = self.needed(count, count / 64 + 8);
        let inode = self.inode(n)?;
        let mut old = Vec::new();
        if mode(&inode) >> 12 == 8 && word(&inode, 26) != 0 {
            for run in self.disk.map(self.f, n, &inode)? {
                old.extend(run.block..run.block + run.count);
            }
        }
        if self.room() + old.len() < need {
            return Ok(false);
        }
        if self.room() < need {
            for at in std::mem::take(&mut old) {
                self.release(at)?;
            }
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
        for at in old {
            self.release(at)?;
        }
        put32(&mut self.disk.sb, FILES[kind].2, n);
        Ok(true)
    }
    /// Make the files of these kinds, whose inodes nothing uses. The answer says whether
    /// there was room.
    pub fn make_quotas(&mut self, new: [Option<usize>; 3]) -> Result<bool> {
        let usage = self.usage()?;
        for (kind, n) in new.into_iter().enumerate() {
            if let Some(n) = n {
                let file = pieces(FILES[kind].1, &usage[kind], &Limits::default());
                if !self.write_quota(kind, n, &file)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// Without questions, a file is written only when all of it is sound, but for the counts and
/// for who is missing.
#[test]
fn a_damaged_file_waits_for_an_answer() {
    use super::tests::{asks, volume_of};
    let options = crate::Format {
        restrict: SPARSE | QUOTA,
        ..Default::default()
    };
    let (mut f, owned, _) = volume_of("quota", options);
    let table = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
    let node = table + 2 * word(&read(&mut f, 1024, 1024).unwrap(), 88);
    let places = read(&mut f, node + 40, 24).unwrap();
    let place = |n: usize| long(&places, n * 4) * 1024;
    let leaf = (2..6)
        .find(|&n| word(&read(&mut f, place(n), 1024).unwrap(), 8) == 1)
        .unwrap();
    let count = |f: &mut File| {
        let inode = read(f, node, 128).unwrap();
        let blocks = (0..6).map(|n| long(&inode, 40 + n * 4) * 1024);
        let leaf = blocks
            .map(|at| read(f, at, 1024).unwrap())
            .nth(leaf)
            .unwrap();
        (counted(&leaf[16..]), leaf[16 + 40])
    };
    let right = count(&mut f).0;
    // A limit, and another number of files.
    write(&mut f, place(leaf) + 16 + 40, &[9]).unwrap();
    write(&mut f, place(leaf) + 16 + 24, &[77]).unwrap();
    let good = read(&mut f, 0, 4 << 20).unwrap();
    let report = super::check(&mut f, asks(Mode::Preen), |_, _| Ok(true)).unwrap();
    assert!(report.halted.is_none() && !report.errors && report.repaired);
    assert_eq!(count(&mut f), (right, 9));
    // A file of someone without a record, who gets one.
    write(&mut f, owned + 2, &[5]).unwrap();
    let report = super::check(&mut f, asks(Mode::Preen), |_, _| Ok(true)).unwrap();
    assert!(report.halted.is_none() && !report.errors && report.repaired);
    assert_eq!(count(&mut f), ((right.0 - 1, right.1 - 2048), 9));
    let all = read(&mut f, node, 128).unwrap();
    let blocks = (0..6).map(|n| long(&all, 40 + n * 4) * 1024);
    let records = blocks
        .map(|at| read(&mut f, at, 1024).unwrap())
        .nth(leaf)
        .unwrap();
    assert_eq!((word(&records, 8), long(&records, 16 + 72)), (2, 5));
    assert_eq!(counted(&records[16 + 72..]), (1, 2048));
    // Nothing leads to the record now, or it is not that of root.
    for (at, wrong) in [(place(1), 0), (place(leaf - 1), 0), (place(leaf) + 16, 7)] {
        write(&mut f, 0, &good).unwrap();
        write(&mut f, at, &[wrong; 1]).unwrap();
        let file = |f: &mut File| {
            let mut all = read(f, node, 128).unwrap();
            (0..6).for_each(|n| all.extend(read(f, place(n), 1024).unwrap()));
            all
        };
        let before = file(&mut f);
        let report = super::check(&mut f, asks(Mode::Preen), |_, _| Ok(true)).unwrap();
        assert!(report.halted == Some(super::Halt::Stopped) && report.errors);
        assert!(file(&mut f) == before);
        let mut said = String::new();
        let report = super::check(&mut f, asks(Mode::Yes), |_, event| {
            if let super::Event::Line(text) = event {
                said += text;
            }
            Ok(true)
        });
        assert!(
            report.unwrap().repaired && said.contains("Limits were found for 1 ID,"),
            "{said}"
        );
        assert!(wrong == 7 || count(&mut f) == (right, 9));
        let report = super::check(&mut f, asks(Mode::Preen), |_, _| Ok(true)).unwrap();
        assert!(!report.repaired && !report.errors);
    }
}
