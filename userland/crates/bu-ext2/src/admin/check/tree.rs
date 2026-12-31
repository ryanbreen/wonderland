//! The third and the fourth pass: every directory can be reached from the root,
//! and every inode has as many links as it says. What has no name gets one in
//! /lost+found.
use super::super::files::{is_inline, Use};
use super::super::layout::*;
use super::super::*;
use super::inline::APART;
use super::inodes::kind;
use super::maps::{HOLLOW, KIND, USED};
use super::mend::Part;
use super::volume::{Folder, Volume};
use super::{Halt, Problem};
use std::collections::BTreeSet;

/// A directory with more links than this says that it has one.
const MOST_LINKS: usize = 65000;

impl Volume<'_> {
    pub fn tree_pass(&mut self) -> Result<()> {
        self.pass(3)?;
        // Without a root in a repair, the check does not come this far.
        let root = self.nodes.state(2);
        if root & KIND != 2 {
            if root == 0 {
                self.leave(
                    Problem::new("Root inode not allocated.").verb("Allocate", "ALLOCATED"),
                )?;
                self.say("Cannot proceed without a root inode.")?;
            } else {
                self.say("Root inode is not a directory; aborting.")?;
            }
            return Err(Error::other(Halt::Aborted));
        }
        self.counted = true;
        // All names are read by now, and nothing else can come to light.
        self.doubtful = false;
        self.reached = self.folders.iter().map(|d| d.node == 2).collect();
        for i in 0..self.folders.len() {
            self.step(i, self.folders.len())?;
            let n = self.folders[i].node;
            self.connect_folder(i)?;
            let Folder { above, parent, .. } = self.folders[i];
            if above == parent || parent == 0 && !self.looks() {
                continue;
            }
            let (path, old, new) = if parent == 0 {
                (
                    "...".into(),
                    self.place_of(above),
                    "<The NULL inode>".into(),
                )
            } else {
                (
                    self.path_down(n),
                    self.place_of(above),
                    self.place_of(parent),
                )
            };
            let text =
                format!("'..' in {path} ({n}) is {old} ({above}), should be {new} ({parent}).");
            if self.ask(Problem::new(text).line().stop())? {
                self.move_up(i, parent)?;
            }
        }
        if self.lost.is_none() && !self.looks() {
            self.make_lost_found()?;
        }
        self.step(self.folders.len(), self.folders.len())
    }
    fn place_of(&mut self, n: usize) -> String {
        match n {
            0 => "<The NULL inode>".into(),
            _ if n > self.inodes() => "???".into(),
            _ if self.folder(n).is_none() => format!("<{n}>"),
            _ => self.path_down(n),
        }
    }
    /// The path of a directory by the entries that lead to it.
    pub fn path_down(&mut self, dir: usize) -> String {
        let mut path = String::new();
        let mut n = dir;
        for _ in 0..=self.folders.len() {
            if n == 2 {
                return if path.is_empty() { "/".into() } else { path };
            }
            let parent = self.folder(n).map_or(0, |i| self.folders[i].parent);
            let name = match self.name_in(parent, n) {
                Some(Some(name)) if parent != 0 => super::visible(&name),
                _ => break,
            };
            path = format!("/{name}{path}");
            n = parent;
        }
        "...".into()
    }
    /// Give a directory that cannot be reached from the root a name.
    fn connect_folder(&mut self, i: usize) -> Result<()> {
        let mut seen = BTreeSet::new();
        let mut at = i;
        while !self.reached[at] {
            self.reached[at] = true;
            seen.insert(at);
            let up = self.folder(self.folders[at].parent);
            if let Some(up) = up.filter(|up| !seen.contains(up)) {
                at = up;
                continue;
            }
            if up.is_some() {
                // In a circle, the one that says it belongs elsewhere is cut loose.
                let mut next = at;
                loop {
                    let Folder { above, parent, .. } = self.folders[next];
                    if above != parent {
                        at = next;
                        break;
                    }
                    let Some(up) = self.folder(parent).filter(|&up| up != at) else {
                        break;
                    };
                    next = up;
                }
            }
            let parent = self.folders[at].parent;
            let (n, above) = (self.folders[at].node, self.folders[at].above);
            let was = match above {
                0 => "/".into(),
                _ => self.place_of(above),
            };
            let text = format!("Unconnected directory inode {n} (was in {was})");
            let problem = Problem::new(text).line().connect().stop();
            if self.ask(problem)? {
                if up.is_some() {
                    // Directories in a circle have names already. This one loses its
                    // own, as the one above it does not belong there.
                    if let Some(Some(name)) = self.name_in(parent, n) {
                        self.unname(parent, &name)?;
                        self.nodes.unlink(n);
                    }
                }
                if let Some(lost) = self.name_lost(n)? {
                    self.folders[at].parent = lost;
                    self.move_up(at, lost)?;
                }
            }
            break;
        }
        Ok(())
    }
    /// Have the ".." of a directory name another one, and move the link over.
    fn move_up(&mut self, i: usize, parent: usize) -> Result<()> {
        let Folder { node, above, .. } = self.folders[i];
        let inode = self.inode(node)?;
        let at = if is_inline(&inode) {
            APART + node
        } else {
            let runs = self.disk.map(self.f, node, &inode)?;
            let first = runs.iter().find(|run| run.place == Use::Data(0));
            first.ok_or_else(bad)?.block
        };
        let mut block = self.block(at)?;
        let up = word(&block, 4);
        if up + 12 > block.len() || block[up + 6] != 2 || block[up + 8..up + 10] != *b".." {
            return Err(bad());
        }
        put32(&mut block, up, parent);
        if self.disk.incompat() & FILETYPE != 0 {
            block[up + 7] = 2;
        }
        let seed = self.seed(node, &inode);
        self.stage_page(at, block, seed)?;
        if self.folder(above).is_some() {
            self.nodes.unlink(above);
            self.relink(above, -1)?;
        } else if (1..=self.inodes()).contains(&above) {
            // It led to a file, which never counted it. The original counts it out
            // there too, and so asks about that file.
            self.nodes.unlink(above);
            let said = self.nodes.said(above).saturating_sub(1);
            self.nodes.say(above, said);
        }
        self.nodes.link(parent);
        if above != 0 {
            self.relink(parent, 1)?;
        }
        self.folders[i].above = parent;
        Ok(())
    }
    /// Change how many links an inode says it has.
    fn relink(&mut self, n: usize, by: isize) -> Result<()> {
        let said = self.nodes.said(n).saturating_add_signed(by).min(65535);
        self.nodes.say(n, said);
        self.edit_inode(n, |inode| put(inode, 26, said))
    }
    /// Name an inode in /lost+found after its number, and give that directory.
    fn name_lost(&mut self, n: usize) -> Result<Option<usize>> {
        let lost = match self.lost {
            Some(lost) => lost,
            None => match self.make_lost_found()? {
                Some(lost) => lost,
                None => return Ok(None),
            },
        };
        let kind = self.nodes.state(n) & KIND;
        // The original gives a second file the same name when one is taken.
        if self.given.is_none() {
            let mut names = BTreeSet::new();
            self.scan(lost, |entry| {
                names.insert(entry.name.clone());
                None::<()>
            });
            self.given = Some(names);
        }
        let given = self.given.get_or_insert_default();
        let mut name = format!("#{n}").into_bytes();
        for i in 0.. {
            if given.insert(name.clone()) {
                break;
            }
            name = format!("#{n}~{i}").into_bytes();
        }
        if !self.add_entry(lost, &name, n, kind)? {
            self.leave(
                Problem::new("There is no room in /lost+found.")
                    .line()
                    .expand()
                    .stop(),
            )?;
            return Ok(None);
        }
        self.nodes.link(n);
        self.relink(n, 1)?;
        Ok(Some(lost))
    }
    pub fn data_blocks(&mut self, inode: &[u8], n: usize) -> Result<Vec<usize>> {
        let mut blocks = Vec::new();
        if is_inline(inode) && kind(inode) == 2 {
            blocks.push(APART + n);
        }
        for run in self.disk.map(self.f, n, inode)? {
            if let Use::Data(_) = run.place {
                blocks.extend(run.block..run.block + run.count);
            }
        }
        Ok(blocks)
    }
    /// Add an entry to a directory, which can grow by a block for it.
    pub fn add_entry(&mut self, dir: usize, name: &[u8], n: usize, kind: u8) -> Result<bool> {
        self.add_entries(dir, &[(name, n, kind)])
    }
    /// Add entries to a directory: a name, an inode, and its type each.
    pub fn add_entries(&mut self, dir: usize, names: &[(&[u8], usize, u8)]) -> Result<bool> {
        let mut inode = self.inode(dir)?;
        let flags = long(&inode, 32);
        if flags & 0x1000 != 0 {
            // An index would not lead to the new entry.
            put32(&mut inode, 32, flags & !0x1000);
            self.stage_inode(dir, inode.clone())?;
            self.flatten(dir)?;
        }
        let seed = self.seed(dir, &inode);
        let inline = is_inline(&inode);
        let tail = if self.disk.has_sums() && !inline {
            12
        } else {
            0
        };
        let mut left = names;
        for at in self.data_blocks(&inode, dir)? {
            if left.is_empty() {
                break;
            }
            let mut b = self.block(at)?;
            let end = b.len() - tail;
            let more = self.fill_page(&mut b[..end], left);
            if more > 0 {
                self.stage_page(at, b, seed)?;
                left = &left[more..];
            }
        }
        if left.is_empty() {
            return Ok(true);
        }
        if inline {
            let b = self.inline_page(dir)?;
            self.expand(dir, &b)?;
            return self.add_entries(dir, left);
        }
        while !left.is_empty() {
            let mut b = vec![0; self.disk.size];
            let end = b.len() - tail;
            put(&mut b, 4, end & 0xffff);
            let more = self.fill_page(&mut b[..end], left);
            if tail > 0 {
                put32(&mut b, end + 4, 0xde00_000c);
            }
            let Some(at) = self.grow(dir)?.filter(|_| more > 0) else {
                return Ok(false);
            };
            self.stage_page(at, b, seed)?;
            left = &left[more..];
        }
        Ok(true)
    }
    /// Give a directory one more block, which has no entries.
    pub fn add_page(&mut self, dir: usize) -> Result<()> {
        let mut inode = self.inode(dir)?;
        let flags = long(&inode, 32);
        if flags & 0x1000 != 0 {
            // An index would not lead to the new block.
            put32(&mut inode, 32, flags & !0x1000);
            self.stage_inode(dir, inode.clone())?;
            self.flatten(dir)?;
        }
        let seed = self.seed(dir, &inode);
        let mut b = vec![0; self.disk.size];
        let end = b.len() - if self.disk.has_sums() { 12 } else { 0 };
        put(&mut b, 4, end & 0xffff);
        if end < b.len() {
            put32(&mut b, end + 4, 0xde00_000c);
        }
        let Some(at) = self.grow(dir)? else {
            return Err(Error::other("No free space in the directory "));
        };
        self.stage_page(at, b, seed)?;
        Ok(())
    }
    /// Put as many of these entries into a block of a directory as it has room for behind each
    /// other. The answer is how many.
    pub fn fill_page(&self, b: &mut [u8], names: &[(&[u8], usize, u8)]) -> usize {
        let typed = self.disk.incompat() & FILETYPE != 0;
        let (end, mut i, mut done) = (b.len(), 0, 0);
        while let Some(&(name, n, kind)) = names.get(done).filter(|_| i + 8 <= end) {
            let need = (8 + name.len()).next_multiple_of(4);
            let length = match word(b, i + 4) {
                0 | 65535 if self.disk.size == 65536 => 65536,
                length => length,
            };
            if length < 8 || i + length > end {
                break;
            }
            // The entry for the directory above may lead nowhere until it is known.
            let above = b[i + 6] == 2 && b[i + 8..].starts_with(b"..");
            let own = if long(b, i) == 0 && !above {
                0
            } else {
                (8 + usize::from(b[i + 6])).next_multiple_of(4)
            };
            if length < own + need {
                i += length;
                continue;
            }
            if own > 0 {
                put(b, i + 4, own);
            }
            entry(
                &mut b[i + own..i + length],
                n,
                name,
                if typed { kind } else { 0 },
            );
            // The next one can have the rest of this room.
            i += own;
            done += 1;
        }
        done
    }
    /// Take a name out of a directory.
    pub fn unname(&mut self, dir: usize, name: &[u8]) -> Result<()> {
        let inode = self.inode(dir)?;
        let seed = self.seed(dir, &inode);
        for at in self.data_blocks(&inode, dir)? {
            let mut b = self.block(at)?;
            let mut i = 0;
            while let Some((n, length, len)) = super::folders::entry(&b, i) {
                if n != 0 && b[i + 8..i + 8 + len] == *name {
                    put32(&mut b, i, 0);
                    self.stage_page(at, b, seed)?;
                    return Ok(());
                }
                i += length;
            }
        }
        Ok(())
    }
    /// Give a directory one more block.
    fn grow(&mut self, dir: usize) -> Result<Option<usize>> {
        let inode = self.inode(dir)?;
        let (mut data, mut pool, mut count) = (Vec::new(), Vec::new(), 0);
        for part in self.lead(dir, &inode)? {
            match part.first {
                // Behind a hole, the number of blocks is not the place of the next.
                Some(first) if first != count => return Ok(None),
                Some(_) => {
                    count += part.count;
                    data.push(part);
                }
                None => pool.push(part),
            }
        }
        // One for the entries, and the most that can lead to it.
        if self.room() < self.needed(0, 5) {
            return Ok(None);
        }
        self.near = self.disk.span((dir - 1) / self.disk.ipg).start;
        let ratio = self.disk.ratio;
        let at = match data.last() {
            // The cluster of the last block has room for this one.
            Some(last) if count % ratio != 0 => last.block + last.count,
            _ => self.fresh(1)?.start,
        };
        data.push(Part {
            first: Some(count),
            block: at,
            count: 1,
            unwritten: false,
            leads: None,
        });
        for left in self.remake(dir, &data, pool, true)? {
            self.release(left)?;
        }
        let size = (count + 1) * self.disk.size;
        self.edit_inode(dir, |inode| {
            put32(inode, 4, size & 0xffff_ffff);
            put32(inode, 108, size >> 32);
        })?;
        Ok(Some(at))
    }
    /// Make the directory /lost+found, which files without a name go to.
    fn make_lost_found(&mut self) -> Result<Option<usize>> {
        if let Some(n) = self.scan(2, |e| (e.name == b"lost+found").then_some(e.inode)) {
            if let Some(n) = n {
                if self.nodes.state(n) & KIND == 2 {
                    // It has another name as well.
                    self.lost = Some(n);
                    return Ok(self.lost);
                }
                let text = format!("/lost+found is not a directory (ino={n})");
                let problem = Problem::new(text).line().verb("Unlink", "UNLINKED");
                if !self.ask(problem.stop())? {
                    return Ok(None);
                }
                // It gets another name below, like all that has none.
                self.unname(2, b"lost+found")?;
                self.nodes.unlink(n);
            }
        }
        if !self.ask(Problem::new("/lost+found not found.").create())? {
            return Ok(None);
        }
        let room = Problem::new("There is no room for /lost+found.")
            .line()
            .expand()
            .stop();
        let free = (self.first_inode()..=self.inodes())
            .find(|&n| self.nodes.state(n) & USED == 0 && !self.is_kept(n));
        let Some(n) = free.filter(|_| self.room() > self.needed(0, 5)) else {
            self.leave(room)?;
            return Ok(None);
        };
        self.near = self.disk.first;
        let at = self.fresh(1)?.start;
        if !self.add_entry(2, b"lost+found", n, 2)? {
            self.release(at)?;
            self.leave(room)?;
            return Ok(None);
        }
        self.take_inode(n, true)?;
        let inode = self.new_folder(at, 0o700);
        self.empty_folder(n, at, 2, &inode)?;
        self.stage_inode(n, inode)?;
        self.nodes.set(n, USED | 2);
        self.nodes.say(n, 2);
        self.nodes.link(n);
        self.nodes.link(n);
        self.nodes.link(2);
        self.relink(2, 1)?;
        self.lost = Some(n);
        Ok(Some(n))
    }

    /// The inode of a directory with one block.
    pub fn new_folder(&self, at: usize, permissions: usize) -> Vec<u8> {
        let mut inode = self.new_inode(0o40000 | permissions, 2, self.disk.size);
        if self.disk.incompat() & EXTENTS != 0 {
            for (at, value) in [(42, 1), (56, 1), (58, at >> 32)] {
                put(&mut inode, at, value);
            }
            put32(&mut inode, 60, at & 0xffff_ffff);
        } else {
            put32(&mut inode, 40, at);
        }
        self.hold(&mut inode, self.disk.ratio);
        inode
    }
    /// Stage the block of a directory that holds nothing.
    pub fn empty_folder(&mut self, n: usize, at: usize, above: usize, inode: &[u8]) -> Result<()> {
        let kind = if self.disk.incompat() & FILETYPE != 0 {
            2
        } else {
            0
        };
        let seed = self.seed(n, inode);
        let mut b = vec![0; self.disk.size];
        let mut end = b.len();
        if self.disk.has_sums() {
            end -= 12;
            put32(&mut b, end + 4, 0xde00_000c);
        }
        entry(&mut b[..12], n, b".", kind);
        entry(&mut b[12..end], above, b"..", kind);
        self.stage_page(at, b, seed)
    }

    pub fn links_pass(&mut self) -> Result<()> {
        self.pass(4)?;
        // Repeated names may have changed since.
        self.given = None;

        for g in 0..self.count() {
            self.step(g, self.count())?;
            for i in 0..self.nodes.known(g) {
                let n = g * self.disk.ipg + i + 1;
                let state = self.nodes.state(n);
                if state & USED == 0 || n < self.first_inode() && n != 2 || self.is_kept(n) {
                    continue;
                }
                if self.nodes.found(n) == 0 {
                    if state & HOLLOW != 0 {
                        let text = format!("Unattached zero-length inode {n}.");
                        if self.ask(Problem::new(text).clear())? {
                            let time = self.time;
                            self.edit_inode(n, |inode| {
                                put(inode, 26, 0);
                                put32(inode, 20, time);
                            })?;
                            self.nodes.set(n, 0);
                            self.free_inode(n, false)?;
                            continue;
                        }
                    }
                    let text = format!("Unattached inode {n}");
                    if !self.ask(Problem::new(text).line().connect().stop())?
                        || self.name_lost(n)?.is_none()
                    {
                        continue;
                    }
                }
                let (said, found) = (self.nodes.said(n), self.nodes.found(n));
                self.count_users(n)?;
                if state & KIND != 2 {
                    self.census.links += found.saturating_sub(1);
                }
                // More links than fit are not counted.
                let many = state & KIND == 2 && self.disk.restrict() & MANY_FOLDERS != 0;
                if said == found || many && said == 1 && found > MOST_LINKS {
                    continue;
                }
                let right = match found {
                    _ if many && found > MOST_LINKS => 1,
                    0..=65535 => found,
                    _ => {
                        let text = format!("Inode {n} has {found} links, more than it can count.");
                        self.leave(Problem::new(text).line().stop())?;
                        continue;
                    }
                };
                let text = format!("Inode {n} ref count is {said}, should be {right}.");
                if self.ask(Problem::new(text))? {
                    self.edit_inode(n, |inode| put(inode, 26, right))?;
                }
            }
        }
        self.step(self.count(), self.count())
    }
}
/// Write an entry that takes all of the room it is given.
fn entry(b: &mut [u8], n: usize, name: &[u8], kind: u8) {
    let length = b.len();
    b.fill(0);
    put32(b, 0, n);
    put(b, 4, length & 0xffff);
    b[6] = name.len() as u8;
    b[7] = kind;
    b[8..8 + name.len()].copy_from_slice(name);
}
