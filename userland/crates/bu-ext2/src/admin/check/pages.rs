//! Blocks of entries that are damaged. One is written again from the entries that
//! can still be read in it. From the kernel.org ext4 documentation.
use super::super::files::is_inline;
use super::super::layout::*;
use super::super::*;
use super::folders::{entry, SEALED, TAIL, TAIL_KIND};
use super::maps::{KIND, ODD, USED};
use super::volume::Volume;
use super::{visible, Problem};

/// An entry that was read out of a damaged block.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub n: usize,
    pub kind: u8,
    pub name: Vec<u8>,
    at: usize,
    /// It may be what is left of an entry that was removed.
    old: bool,
    /// What an entry has behind its name, where that is encrypted and capitals are the same as
    /// small letters.
    rest: Vec<u8>,
}
impl Kept {
    fn room(&self) -> usize {
        (8 + self.name.len()).next_multiple_of(4) + self.rest.len()
    }
}
/// The name of an entry by the room that it has: what lies there before the zeros
/// at its end. This helps where the length of the name is damaged.
pub(super) fn name_by_room(b: &[u8], at: usize) -> Option<&[u8]> {
    let length = word(b.get(at..at + 8)?, 4);
    if !(12..=264).contains(&length) || length % 4 != 0 || at + length > b.len() {
        return None;
    }
    let room = &b[at + 8..at + length];
    let len = room.iter().rposition(|&c| c != 0)? + 1;
    (len + 4 > room.len() && len < 256 && is_name(&room[..len])).then(|| &room[..len])
}
fn is_name(name: &[u8]) -> bool {
    !name.is_empty() && !name.iter().any(|c| matches!(c, 0 | b'/'))
}

impl Volume<'_> {
    /// Whether an entry with this inode, type, and name can be true. The names may be
    /// encrypted.
    fn is_likely(&self, n: usize, kind: u8, name: &[u8], sealed: bool) -> bool {
        let sound = is_name(name) || sealed && name.len() >= SEALED;
        if n == 0 || n > self.inodes() || !sound || self.is_kept(n) {
            return false;
        }
        let state = self.nodes.state(n);
        let typed = self.disk.incompat() & FILETYPE != 0;
        (n >= self.first_inode() || n == 2)
            && state & USED != 0
            && (kind == state & KIND || state & ODD != 0 || !typed && kind == 0)
    }
    /// Whether an entry that can be true begins there.
    fn likely_at(&self, b: &[u8], at: usize, sealed: bool) -> bool {
        entry(b, at).is_some_and(|(n, _, len)| {
            let name = &b[at + 8..at + 8 + len];
            self.is_likely(n, b[at + 7], name, sealed)
        })
    }
    /// The entries that can be read in a block that is damaged.
    fn entries_in(&mut self, dir: usize, b: &[u8], first: bool) -> Result<Vec<Kept>> {
        let mut found: Vec<Kept> = Vec::new();
        let sealed = self.policies.get(dir).is_some();
        let hashed = sealed && long(&self.inode(dir)?, 32) & FOLDS_CASE != 0;
        let (mut at, mut lost) = (0, false);
        while at + 8 < b.len() {
            let (n, kind) = (long(b, at), b[at + 7]);
            let len = usize::from(b[at + 6]);
            let name = b.get(at + 8..at + 8 + len).unwrap_or_default();
            let near = (8 + len).next_multiple_of(4);
            let (name, next) = match entry(b, at) {
                // The entry for the directory itself is always the shortest.
                Some(_) if first && at == 0 && name == b"." => (name, 12),
                Some((_, length, _)) if !lost => (name, at + length),
                Some((_, length, _)) if self.is_likely(n, kind, name, sealed) => {
                    (name, at + length)
                }
                _ => match name_by_room(b, at) {
                    // Either the length of the entry is wrong, or that of its name:
                    // then another entry follows it.
                    Some(name)
                        if self.is_likely(n, kind, name, sealed)
                            && self.likely_at(b, at + word(b, at + 4), sealed) =>
                    {
                        (name, at + word(b, at + 4))
                    }
                    _ if self.is_likely(n, kind, name, sealed) => (name, at + near),
                    Some(name) if self.is_likely(n, kind, name, sealed) => {
                        (name, at + word(b, at + 4))
                    }
                    _ => {
                        (at, lost) = (at + 4, true);
                        continue;
                    }
                },
            };
            if n != 0 && !name.is_empty() {
                let rest = match b.get(at + near..at + near + 8) {
                    Some(rest) if hashed && near + 8 <= next.saturating_sub(at) => rest.to_vec(),
                    _ => Vec::new(),
                };
                found.push(Kept {
                    n,
                    kind,
                    name: name.to_vec(),
                    at,
                    old: lost,
                    rest,
                });
            }
            // Behind one with a damaged length can be what is left of others.
            lost = entry(b, at).is_none() && next == at + near;
            at = next;
        }
        for i in (0..found.len())
            .rev()
            .filter(|&i| found[i].old)
            .collect::<Vec<_>>()
        {
            let n = found[i].n;
            let again = found.iter().filter(|other| other.n == n).count() > 1;
            if self.nodes.said(n) < 2 && (again || self.names()?[n] != 0) {
                found.remove(i);
            }
        }
        Ok(found)
    }
    /// Ask about the first two entries of a directory, which must be those for
    /// itself and for the one above it. The answer says whether they were right, and
    /// whether to repair them.
    pub fn dots(&mut self, n: usize, b: &[u8]) -> Result<(bool, bool)> {
        let (mut right, mut fix) = (true, true);
        let mut at = 0;
        for (which, name) in [("First", &b"."[..]), ("Second", b"..")] {
            let there = entry(b, at).map(|(n, length, len)| (n, length, &b[at + 8..at + 8 + len]));
            let shown = String::from_utf8_lossy(name);
            let problem = match there {
                Some((other, length, found)) if found == name && other != 0 => {
                    let long = at == 0 && length > 12;
                    at += length;
                    if !long {
                        continue;
                    }
                    at = 12;
                    let path = self.path(n);
                    let text = format!("Directory entry for '.' in {path} ({n}) is big.");
                    Problem::new(text).line().verb("Split", "SPLIT")
                }
                Some((other, length, found)) if other != 0 => {
                    let mut text = format!(
                        "{which} entry '{}' (inode={other}) in directory inode {n}",
                        visible(found)
                    );
                    if at == 0 {
                        text += &format!(" ({})", self.path(n));
                    }
                    at += length;
                    Problem::new(format!("{text} should be '{shown}'")).line()
                }
                _ => {
                    at = 12;
                    let text = format!("Missing '{shown}' in directory inode {n}.");
                    Problem::new(text).line()
                }
            };
            right = false;
            fix &= self.must(problem.stop())?;
        }
        Ok((right, fix))
    }
    /// Write a block of a directory again, from what can be read in it. What has no
    /// room there goes elsewhere in the directory.
    pub fn rewrite(&mut self, n: usize, first: bool, b: &[u8]) -> Result<Vec<u8>> {
        let mut entries = self.entries_in(n, b, first)?;
        let typed = self.disk.incompat() & FILETYPE != 0;
        if first {
            // An entry for the directory itself is there under any name, and one for
            // the directory above it, which has an entry for this one.
            let own = entries
                .iter()
                .position(|e| e.name == b"." || e.at == 0 && e.n == n);
            if let Some(own) = own {
                entries.remove(own);
            }
            let mut up = entries.iter().position(|e| e.name == b"..");
            if up.is_none() {
                let second = entries.iter().position(|e| e.at == 12);
                up = second.filter(|&i| {
                    let above = entries[i].n;
                    self.nodes.state(above) & KIND == 2
                        && matches!(self.name_in(above, n), Some(Some(_)))
                });
            }
            let above = up.map_or(0, |up| entries.remove(up).n);
            for (n, name) in [(above, &b".."[..]), (n, b".")] {
                entries.insert(
                    0,
                    Kept {
                        n,
                        kind: if typed { 2 } else { 0 },
                        name: name.to_vec(),
                        at: 0,
                        old: false,
                        rest: Vec::new(),
                    },
                );
            }
        }
        // The entries of a directory can lie in its inode.
        let inline = is_inline(&self.inode(n)?);
        let sums = self.disk.has_sums() && !inline;
        let mut new = vec![0; if inline { b.len() } else { self.disk.size }];
        let tail = if sums { TAIL } else { 0 };
        let end = new.len() - tail;
        if tail > 0 {
            put32(&mut new, end + 4, TAIL_KIND);
        }
        let (mut at, mut last) = (0, 0);
        for entry in entries {
            let room = entry.room();
            if at + room > end {
                self.homeless.push((n, entry));
                continue;
            }
            put32(&mut new, at, entry.n);
            put(&mut new, at + 4, room);
            new[at + 6] = entry.name.len() as u8;
            new[at + 7] = entry.kind;
            new[at + 8..at + 8 + entry.name.len()].copy_from_slice(&entry.name);
            new[at + room - entry.rest.len()..at + room].copy_from_slice(&entry.rest);
            last = at;
            at += room;
        }
        put(&mut new, last + 4, end - last & 0xffff);
        Ok(new)
    }
}

#[test]
fn a_name_is_as_long_as_its_room() {
    let entry = |length: usize, name: &[u8]| {
        let mut b = vec![0; 40];
        put(&mut b, 4, length);
        b[8..8 + name.len()].copy_from_slice(name);
        b
    };
    assert_eq!(name_by_room(&entry(16, b"abcde"), 0), Some(&b"abcde"[..]));
    assert_eq!(
        name_by_room(&entry(16, b"abcdefgh"), 0),
        Some(&b"abcdefgh"[..])
    );
    // Too short for the room, or no name at all.
    assert_eq!(name_by_room(&entry(20, b"abcde"), 0), None);
    assert_eq!(name_by_room(&entry(16, b"ab/de"), 0), None);
    assert_eq!(name_by_room(&entry(44, b"abcde"), 0), None);
}
