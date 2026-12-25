//! Member ordering and metadata per ar(1). An ordinary member keeps its
//! original file range until the new archive has been published.
use super::format::{self, Attributes, Member, Source, FIXED};
use super::{line, Error, Options, Result};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The member with the linker's arguments.
pub(super) const DEPS: &[u8] = b"__.LIBDEP";

fn relative(path: &Path, archive: &Path) -> Result<Vec<u8>> {
    let parent = archive.parent().unwrap_or(Path::new(""));
    if parent.as_os_str().is_empty() || path.is_absolute() {
        return Ok(path.as_os_str().as_bytes().to_vec());
    }
    let parent = parent.canonicalize()?;
    let target = path.canonicalize()?;
    let common = parent
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut result = PathBuf::new();
    for _ in parent.components().skip(common) {
        result.push("..");
    }
    result.extend(target.components().skip(common));
    Ok(result.as_os_str().as_bytes().to_vec())
}

impl Options {
    fn insert_at(&self, members: &[Member]) -> usize {
        if let Some((after, name)) = &self.position {
            if let Some(i) = self.find(members, name.as_bytes()) {
                return i + usize::from(*after);
            }
        }
        members.len()
    }

    /// `date` is the file's own, whatever date the member is to carry.
    fn add(&self, members: &mut Vec<Member>, m: Member, date: i64, operand: &[u8]) -> Result<()> {
        if self.op == b'r' {
            // Only original members have an offset in this archive. With an
            // encoder, an operand also replaces an earlier one: the last wins.
            if let Some(i) = members.iter().position(|old| {
                (old.offset != 0 || self.encoder.is_some())
                    && self.key(&old.name) == self.key(&m.name)
            }) {
                if self.update && date <= members[i].attrs.date {
                    members[i].offset = 0;
                    return Ok(());
                }
                self.action(b'r', operand)?;
                if self.position.is_none() {
                    members[i] = m;
                    return Ok(());
                }
                members.remove(i);
            } else {
                members.try_reserve(1)?;
                self.action(b'a', operand)?;
            }
            members.insert(self.insert_at(members), m);
        } else {
            members.try_reserve(1)?;
            self.action(b'a', operand)?;
            members.push(m);
        }
        Ok(())
    }

    fn add_file(&self, members: &mut Vec<Member>, path: &Path) -> Result<()> {
        let raw = path.as_os_str().as_bytes();
        let mut f = File::open(path).map_err(|e| Error::file(path, e))?;
        let meta = f.metadata()?;
        if !meta.is_file() {
            return Err(Error::at(raw, "not a regular file"));
        }
        let name = if self.thin {
            let mut magic = [0; 8];
            if meta.len() >= 8 {
                f.read_exact(&mut magic)?;
                if magic == *format::THIN {
                    // A thin archive added to another contributes references,
                    // rebased once. Do not recursively open nested archives.
                    let (_, nested) = format::read(&mut f, path)?;
                    for mut item in nested {
                        let Source::File(source) = &item.source else {
                            return Err("expected a thin member".into());
                        };
                        item.name = relative(source, &self.archive)?;
                        item.offset = 0;
                        let date = item.attrs.date;
                        self.add(members, item, date, raw)?;
                    }
                    return Ok(());
                }
            }
            relative(path, &self.archive)?
        } else {
            self.key(raw).to_vec()
        };
        let new = self.member(path, name, &meta);
        self.add(members, new, meta.mtime(), raw)
    }

    /// A new member for the file at `path`.
    pub(super) fn member(&self, path: &Path, name: Vec<u8>, meta: &fs::Metadata) -> Member {
        let attrs = if self.actual {
            Attributes {
                date: meta.mtime(),
                uid: meta.uid(),
                gid: meta.gid(),
                mode: meta.mode(),
            }
        } else {
            FIXED
        };
        Member {
            name,
            attrs,
            size: meta.len(),
            source: Source::File(path.into()),
            offset: 0,
        }
    }

    /// Add the record of the linker's arguments, with a NUL at its end.
    fn add_deps(&self, members: &mut Vec<Member>, deps: &[u8]) -> Result<()> {
        if self.thin {
            return Err("library dependencies need a regular archive".into());
        }
        let data = [deps, b"\0"].concat();
        let new = Member {
            name: DEPS.to_vec(),
            attrs: FIXED,
            size: data.len() as u64,
            source: Source::Inline(data),
            offset: 0,
        };
        self.add(members, new, 0, DEPS)
    }

    pub(super) fn edit(&self, members: &mut Vec<Member>) -> Result<()> {
        if !self.paths && !self.thin {
            for m in members.iter_mut() {
                let name = self.key(&m.name);
                if name.len() != m.name.len() {
                    m.name = name.to_vec();
                }
            }
        }
        for input in &self.inputs {
            let raw = input.as_bytes();
            match self.op {
                b'r' | b'q' => match &self.deps {
                    Some(deps) if raw == DEPS => self.add_deps(members, deps)?,
                    _ => self.add_file(members, Path::new(input))?,
                },
                b'd' | b'm' => {
                    if let Some(i) = self.find(members, raw) {
                        let m = members.remove(i);
                        self.action(self.op, &m.name)?;
                        if self.op == b'm' {
                            members.insert(self.insert_at(members), m);
                        }
                    } else if self.op == b'm' {
                        let archive = self.archive.as_os_str().as_bytes();
                        let text = [b"no entry ", raw, b" in archive ", archive, b"!"].concat();
                        return Err(Error(text, super::FAILURE));
                    } else if self.verbose {
                        line(&[b"No member named `", raw, b"'"].concat())?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
