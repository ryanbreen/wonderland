//! GNU tar 1.35 §4.2.6, Comparing Archive Members with the File System.
//! A difference returns 1. A damaged archive or missing operand returns 2.
use super::*;
use extract::Accounts;
use std::{
    fs::File,
};

#[derive(Default)]
struct Comparison {
    users: Accounts,
    groups: Accounts,
    differs: bool,
    /// A file that could not be read, which has been reported.
    failure: Option<io::Error>,
}

impl Comparison {
    fn difference(&mut self, name: &[u8], reason: &str) -> Result<()> {
        self.differs = true;
        let mut out = Stdout::text(true);
        out.write_all(&reporting::tar_name(name))?;
        writeln!(out, ": {reason}")
    }

    /// Report a file that cannot be read, and leave the rest of its member out.
    fn unread(&mut self, name: &[u8], action: &str, err: io::Error) -> Result<()> {
        let reason = format!("Cannot {action}: {}", bu_diag::file_error(&err));
        self.failure = Some(extract::refused(true, name, &reason));
        Ok(())
    }

    fn member(&mut self, o: &Options, base: &Path, e: &Entry, body: &mut impl Read) -> Result<()> {
        let mut name = e.name.as_slice();
        if o.verbose {
            let mut out = o.messages();
            if o.verify {
                out.write_all(b"Verify ")?;
            }
            let mut shown = name.to_vec();
            if o.display.transformed {
                o.preview_name(&mut shown, 0)?;
            }
            drop(out);
            display::describe(o, e, e.header_block, &shown, false)?;
        }
        let local = |s: &[u8], kind| -> Result<_> {
            let name = o.rewrite(s.to_vec(), kind)?;
            let name = if o.absolute {
                extract::rooted(&name, o.strip)?
            } else {
                extract::clean(&name[o.unrooted(&name, kind != 0)?..], o.strip, false)?
            };
            Ok(base.join(path(&name)))
        };
        let p = local(name, 0)?;
        let target = if e.hard {
            Some(local(&e.link, 2)?)
        } else {
            None
        };
        let mut renamed = o.rewrite(name.to_vec(), 0)?;
        if o.strip != 0 {
            renamed = extract::clean(&renamed, o.strip, false)?;
        }
        name = &renamed;
        name = &name[o.unrooted(name, false)?..];
        name = if e.kind() == DIR && name.len() > 1 {
            name.strip_suffix(b"/").unwrap_or(name)
        } else {
            name
        };
        let m = match o.source_metadata(&p) {
            Ok(m) => m,
            Err(err) => {
                let action = if e.kind() == SYM { "readlink" } else { "stat" };
                if err.kind() != io::ErrorKind::NotFound {
                    return self.unread(name, action, err);
                }
                self.differs = true;
                let mut err = io::stderr().lock();
                err.write_all(b"tar: ")?;
                err.write_all(&reporting::tar_name(name))?;
                return writeln!(err, ": Warning: Cannot {action}: No such file or directory");
            }
        };
        if e.letter == Some(b'M') {
            return self.difference(name, "Continued from another volume; not compared");
        }
        if let Some(letter) = e.letter.filter(|&letter| letter != b'7') {
            self.failure = Some(extract::policy::unknown(name, letter, "diffed"));
        }
        if let Some(target) = target {
            let target = o.source_metadata(&target);
            if !target.is_ok_and(|t| (t.st_dev, t.st_ino) == (m.st_dev, m.st_ino)) {
                self.differs = true;
                let mut out = Stdout::text(true);
                let line = [name, b": Not linked to ", &e.link].concat();
                out.write_all(&bu_quote::shown(&line, out.is_terminal()))?;
                out.write_all(b"\n")?;
            }
            return Ok(());
        }
        if m.st_mode & TYPE != e.kind() {
            return self.difference(name, "File type differs");
        }
        if e.kind() == SYM {
            if far::read_link(&p)?.as_os_str().as_bytes() != o.rewrite(e.link.clone(), 1)? {
                self.difference(name, "Symlink differs")?;
            }
            return Ok(());
        }
        if m.st_mode & 0o7777 != e.mode & 0o7777 {
            self.difference(name, "Mode differs")?;
        }
        if e.kind() == DIR {
            return Ok(());
        }
        if matches!(e.kind(), CHAR | BLOCK) && m.st_rdev != e.rdev {
            self.difference(name, "Device number differs")?;
        }
        if e.kind() != FILE {
            return Ok(());
        }
        let (uid, gid) = if o.numeric {
            (Ok(e.uid), Ok(e.gid))
        } else {
            (
                self.users.resolve(Table::Users, e.owners()[0], e.uid),
                self.groups.resolve(Table::Groups, e.owners()[1], e.gid),
            )
        };
        for (now, then, text) in [(m.st_uid, uid, "Uid differs"), (m.st_gid, gid, "Gid differs")] {
            match then {
                Ok(then) if then == now || then == extract::NOBODY => {}
                Ok(_) => self.difference(name, text)?,
                Err(why) => self.difference(name, &why.to_string())?,
            }
        }
        if m.st_mtime != e.mtime.0 || (e.precise_time && m.st_mtime_nsec != e.mtime.1) {
            self.difference(name, "Mod time differs")?;
        }
        if m.st_size as u64 != e.size {
            self.difference(name, "Size differs")?;
            return Ok(());
        }
        match far::at(&p, |entry| entry.open_read(true, false)) {
            Err(err) => self.unread(name, "open", err)?,
            Ok(mut file) => {
                if !equal(&mut file, body, e)? {
                    self.difference(name, "Contents differ")?;
                }
            }
        }
        Ok(())
    }
}

/// Whether two parts of one length differ. The C library that the programs for Linux
/// have compares them byte by byte, which took a third of the time of a comparison.
fn differ(a: &[u8], b: &[u8]) -> bool {
    let (a, b) = (a.chunks_exact(16), b.chunks_exact(16));
    a.remainder() != b.remainder()
        || a.zip(b)
            .any(|(a, b)| u128::from_ne_bytes(a.try_into().unwrap()) != u128::from_ne_bytes(b.try_into().unwrap()))
}

// Compare the logical file, including implicit zeroes. A mismatch can
// stop immediately because the caller drains the bounded member reader.
fn equal(file: &mut File, body: &mut impl Read, e: &Entry) -> Result<bool> {
    // Local scratch budget of sixteen POSIX tar blocks per stream.
    let mut disk = [0; 16 * 512];
    let mut archived = [0; 16 * 512];
    let mut compare = |mut n: u64, hole: bool| -> Result<bool> {
        while n > 0 {
            let chunk = n.min(disk.len() as u64) as usize;
            file.read_exact(&mut disk[..chunk])?;
            if hole {
                if disk[..chunk].iter().any(|&b| b != 0) {
                    return Ok(false);
                }
            } else {
                body.read_exact(&mut archived[..chunk])?;
                if differ(&disk[..chunk], &archived[..chunk]) {
                    return Ok(false);
                }
            }
            n -= chunk as u64;
        }
        Ok(true)
    };
    let Some(map) = &e.spans else {
        return compare(e.size, false);
    };
    let mut pos = 0;
    for &(offset, length) in map {
        if !compare(offset - pos, true)? || !compare(length, false)? {
            return Ok(false);
        }
        pos = offset + length;
    }
    compare(e.size - pos, true)
}

// GNU tar §9.8. Rewind the same descriptor after flushing because a
// checkpoint command could have replaced the archive path.
pub(crate) fn verify(o: &Options, file: &mut File) -> Result<ExitCode> {
    use std::io::Seek;
    file.sync_all()?;
    file.rewind()?;
    // Verification continues the checkpoint sequence, but its reads
    // must not contribute to the final write total, even on error.
    let written = o.progress.bytes.get();
    let result = read_archive(o, file, None);
    o.progress.bytes.set(written);
    result
}

pub(crate) fn run(o: &Options, r: &mut Input<impl Read>) -> Result<ExitCode> {
    let mut comparison = Comparison::default();
    let mut selection = Selection::new(o);
    let mut global = Pax::default();
    let mut failure = None;
    while !selection.complete() {
        let Some(e) = next(r, &mut global, &mut failure, o)? else {
            break;
        };
        e.validate()?;
        let mut body = r.take(e.stored);
        if o.verify {
            // Verify earlier archive members too, including those not among
            // the operands of the current append or update.
            let dir = o
                .files
                .iter()
                .find(|f| {
                    e.name == f.name()
                        || e.name
                            .strip_prefix(f.name())
                            .is_some_and(|rest| rest.starts_with(b"/"))
                })
                .map_or(o.dir.as_path(), |f| f.base.as_path());
            comparison.member(o, dir, &e, &mut body)?;
        } else if let Some(dir) = selection.select(&e)? {
            comparison.member(o, dir, &e, &mut body)?;
        }
        let left = body.limit();
        skip(r, left + pad(e.stored, 512))?;
    }
    if let Some(error) = failure {
        return Err(error);
    }
    // The names that are not in the archive are reported too.
    let found = if o.verify { Ok(()) } else { selection.finish() };
    if let Some(error) = comparison.failure {
        return Err(error);
    }
    found?;
    Ok(ExitCode::from(u8::from(comparison.differs)))
}
