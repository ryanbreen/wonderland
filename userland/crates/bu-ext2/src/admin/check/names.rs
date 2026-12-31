//! Names that a directory gives more than once.
use super::super::*;
use super::folders::entry;
use super::volume::Volume;
use super::{visible, Mode, Problem};
use std::collections::BTreeSet;

/// The names in a block of entries, and where they are.
fn names(b: &[u8]) -> Vec<(&[u8], usize)> {
    let (mut names, mut at) = (Vec::new(), 0);
    while let Some((n, length, len)) = entry(b, at) {
        let name = &b[at + 8..at + 8 + len];
        if n != 0 && !matches!(name, b"." | b"..") {
            names.push((name, at));
        }
        at += length;
    }
    names
}
/// The first name in a block of entries that was there before.
pub(super) fn repeated(b: &[u8]) -> Option<Vec<u8>> {
    let mut names = names(b);
    names.sort_unstable();
    let twice = names.windows(2).filter(|pair| pair[0].0 == pair[1].0);
    twice
        .min_by_key(|pair| pair[1].1)
        .map(|pair| pair[1].0.to_vec())
}
/// A name like another one, for an entry of the same length, that is not taken.
fn free_name(name: &[u8], taken: &BTreeSet<Vec<u8>>) -> Option<Vec<u8>> {
    let room = ((8 + name.len()).next_multiple_of(4) - 8).min(255);
    let digits = name.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    let base = match name[..name.len() - digits].split_last() {
        Some((b'~', base)) if digits > 0 => base,
        _ => name,
    };
    (0..)
        .map(|i| format!("~{i}"))
        .take_while(|end| end.len() <= room)
        .map(|end| [&base[..base.len().min(room - end.len())], end.as_bytes()].concat())
        .find(|name| !taken.contains(name))
}

impl Volume<'_> {
    /// Remember a directory that has a name twice in one block.
    pub fn compare_names(&mut self, n: usize, b: &[u8]) -> Result<()> {
        if self.again.contains(&n) {
            return Ok(());
        }
        let Some(name) = repeated(b) else {
            return Ok(());
        };
        self.again.insert(n);
        let (name, path) = (visible(&name), self.path(n));
        self.told(&format!(
            "Duplicate entry '{name}' found.\n\tMarking {path} ({n}) to be rebuilt.\n"
        ))
    }
    /// Give each entry of such a directory a name of its own.
    pub fn names_pass(&mut self) -> Result<()> {
        let again = std::mem::take(&mut self.again);
        let pack = self.pack && !self.looks();
        let bare = if pack {
            Vec::new()
        } else {
            self.without_index()?
        };
        if (pack || !bare.is_empty() || !again.is_empty()) && self.mode != Mode::Preen {
            self.say("Pass 3A: Optimizing directories")?;
        }
        for n in again {
            self.tell_apart(n)?;
        }
        if pack {
            self.pack_folders()?;
        }
        for n in bare {
            self.tell_apart(n)?;
            self.pack_folder(n)?;
        }
        if self.convert && !self.looks() {
            self.convert_files()?;
        }
        Ok(())
    }
    pub fn tell_apart(&mut self, n: usize) -> Result<()> {
        let inode = self.inode(n)?;
        let seed = self.seed(n, &inode);
        let mut found = Vec::new();
        let blocks = self.blocks_of(n, &inode).unwrap_or_default();
        for (i, &block) in blocks.iter().enumerate() {
            let b = self.block(block)?;
            found.extend(
                names(&b)
                    .into_iter()
                    .map(|(name, at)| (name.to_vec(), i, at)),
            );
        }
        // The last entry of a name keeps it.
        found.sort_unstable_by(|a, b| (&a.0, b.1, b.2).cmp(&(&b.0, a.1, a.2)));
        let mut taken: BTreeSet<_> = found.iter().map(|(name, ..)| name.clone()).collect();
        let mut indexed = long(&inode, 32) & 0x1000 != 0;
        for i in 1..found.len() {
            let (name, page, at) = &found[i];
            if found[i - 1].0 != *name {
                continue;
            }
            let path = self.path(n);
            if self.policies.get(n).is_some() {
                // No other name can be made without the key. The file goes to lost+found.
                let text = format!(
                    "Duplicate filename entry '{}' in {path} ({n}) found.",
                    visible(name)
                );
                if self.ask(Problem::new(text).clear().stop())? {
                    let mut b = self.block(blocks[*page])?;
                    put32(&mut b, *at, 0);
                    self.stage_page(blocks[*page], b, seed)?;
                    self.redo = true;
                }
                continue;
            }
            let text = format!(
                "Entry '{}' in {path} ({n}) has a non-unique filename.",
                visible(name)
            );
            let Some(new) = free_name(name, &taken) else {
                self.leave(Problem::new(text).line().verb("Rename", "RENAMED").stop())?;
                continue;
            };
            let text = format!("{text}\nRename to {}", visible(&new));
            let problem = Problem::new(text).after("").verb("", "RENAMED").stop();
            if !self.ask(problem)? {
                continue;
            }
            if indexed {
                // An index would not lead to the new name.
                self.edit_inode(n, |inode| {
                    let flags = long(inode, 32) & !0x1000;
                    put32(inode, 32, flags);
                })?;
                self.flatten(n)?;
                indexed = false;
            }
            let mut b = self.block(blocks[*page])?;
            b[at + 6] = new.len() as u8;
            b[at + 8..at + 8 + new.len()].copy_from_slice(&new);
            self.stage_page(blocks[*page], b, seed)?;
            taken.insert(new);
        }
        Ok(())
    }
}

#[test]
fn a_repeated_name_gets_another() {
    let taken = |names: &[&[u8]]| names.iter().map(|n| n.to_vec()).collect::<BTreeSet<_>>();
    let new = |name: &[u8], names: &[&[u8]]| free_name(name, &taken(names)).unwrap();
    // What the original gives.
    assert_eq!(new(b"Qa", &[]), b"Qa~0");
    assert_eq!(new(b"Qabc", &[]), b"Qa~0");
    assert_eq!(new(b"xyz", &[b"xy~0", b"xy~1"]), b"xy~2");
    assert_eq!(new(b"mno~0", &[b"mno~0"]), b"mno~1");
    let ten: Vec<_> = (0..10).map(|i| format!("xy~{i}").into_bytes()).collect();
    let ten: Vec<_> = ten.iter().map(|name| &name[..]).collect();
    assert_eq!(new(b"xyz", &ten), b"x~10");
    let long = [b'a'; 255];
    assert_eq!(new(&long, &[]), [&long[..253], b"~0"].concat());
}
