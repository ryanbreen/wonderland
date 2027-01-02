//! GNU cpio manual, Copy-pass Mode: copy a list of files to a directory
//! without an archive between them.
use super::*;
use extract::{clean, Root};
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

fn failed(name: &[u8], action: &str, e: &io::Error) -> io::Error {
    let why = bu_diag::file_error(e);
    let action = format!(": Cannot {action}: ");
    report(&[b"cpio: ", name, action.as_bytes(), why.as_bytes(), b"\n"])
}

pub fn run(o: &Options) -> Result<()> {
    let target = &o.cpio.target;
    if o.parents {
        let folder = bu_walk::far::before_dots(path(target));
        fs::create_dir_all(folder).map_err(|e| failed(target, "mkdir", &e))?;
    }
    let mut root = Root::new(path(target), o).map_err(|e| failed(target, "open", &e))?;
    root.prefix = [target, b"/".as_slice()].concat();
    let mut links = BTreeMap::new();
    let mut failure = None;
    let mut end = Ok(());
    let mut copied = 0;
    for file in &o.files {
        match copy(o, &mut root, &mut links, &file.base, file.name()) {
            Ok(size) => copied += size,
            Err(e) if fatal(&e) => {
                end = Err(e);
                break;
            }
            Err(e) => {
                // A plain error needs the name of the file it is about.
                let e = match reason(&e) {
                    Some(why) => report(&[b"cpio: ", file.name(), b": ", why.as_bytes(), b"\n"]),
                    None => e,
                };
                failure.get_or_insert(e);
            }
        }
    }
    // What is there gets its links and modes, whatever ended the copying.
    let finish = root.finish();
    end?;
    o.blocks(copied);
    failure.map_or(finish, Err)
}

/// The file that a member is made from.
pub struct Original {
    path: PathBuf,
    /// The member is what the path leads to, even if that is a link.
    followed: bool,
}
impl Original {
    /// The path without links. The file itself is resolved only when it is a link to follow.
    pub fn real(&self) -> Result<PathBuf> {
        match (self.path.parent(), self.path.file_name()) {
            (Some(dir), Some(leaf)) if !self.followed => {
                let here = dir.as_os_str().is_empty();
                let dir = if here { Path::new(".") } else { dir };
                Ok(fs::canonicalize(dir)?.join(leaf))
            }
            _ => fs::canonicalize(&self.path),
        }
    }
}

/// Copy one file, and return the size of the data copied.
fn copy(
    o: &Options,
    root: &mut Root,
    links: &mut BTreeMap<Identity, Vec<u8>>,
    base: &Path,
    name: &[u8],
) -> Result<u64> {
    let source = base.join(path(name));
    let found = if o.dereference {
        fs::metadata(&source)
    } else {
        fs::symlink_metadata(&source)
    };
    let m = found.map_err(|e| failed(name, "stat", &e))?;
    let mut e = Entry {
        name: clean(name, 0, true)?,
        mode: m.mode(),
        uid: m.uid(),
        gid: m.gid(),
        mtime: (m.mtime(), m.mtime_nsec()),
        rdev: m.rdev(),
        id: (m.dev(), m.ino()),
        ..Entry::default()
    };
    let start = name.iter().take_while(|&&c| c == b'/').count();
    let shown = [&root.prefix[..], selection::trim_dir(&name[start..])].concat();
    if e.name.is_empty() {
        // The top directory is there already, and keeps its attributes.
        return Ok(0);
    }
    e.validate()?;
    let original = Original {
        path: source.clone(),
        followed: o.dereference,
    };
    let real = o.cpio.link && !matches!(e.kind(), DIR | SYM);
    let real = real.then(|| original.real()).transpose()?;
    root.source = Some(original);
    root.show(&e.name, shown.clone());
    if let Some(real) = real {
        match root.link(o, &e, &real)? {
            Some(true) => {
                if o.verbose {
                    linked(name, &shown);
                }
                done(o, &e, &shown)?;
                return Ok(0);
            }
            Some(false) => return Ok(0),
            None => {}
        }
    }
    let (file, mut opened) = (OnceCell::new(), None);
    let mut data: Box<dyn BufRead> = Box::new(io::empty());
    match e.kind() {
        SYM => e.link = fs::read_link(&source)?.as_os_str().as_bytes().to_vec(),
        FILE => {
            let first = links.get(&e.id).filter(|_| m.nlink() > 1);
            if let Some(first) = first.filter(|name| root.created(name)) {
                e.hard = true;
                e.link = first.clone();
            } else {
                let input = File::open(&source).map_err(|e| failed(name, "open", &e))?;
                let now = input.metadata()?;
                if (now.dev(), now.ino()) != e.id {
                    return Err(bad("source changed before reading"));
                }
                (e.size, e.stored) = (now.len(), now.len());
                let file = file.get_or_init(|| input);
                // A small file takes one read.
                let room = now.len().clamp(1 << 9, 1 << 16) as usize;
                data = Box::new(io::BufReader::with_capacity(room, file));
                opened = Some(file);
            }
        }
        _ => {}
    }
    let added = root.add(o, &e, &mut data);
    if e.kind() == DIR && added.as_ref().is_err_and(told) {
        done(o, &e, &shown)?;
    }
    added?;
    if let Some(file) = opened {
        o.metadata.restore(file, &m)?;
    }
    if root.skipped {
        return Ok(0);
    }
    if e.hard {
        if o.verbose {
            linked(&root.said(&e.link), &shown);
        }
    } else if e.kind() == FILE && m.nlink() > 1 {
        links.insert(e.id, e.name.clone());
    }
    let size = e.stored;
    done(o, &e, &shown)?;
    Ok(size)
}

pub fn linked(from: &[u8], to: &[u8]) {
    let (from, to) = (reporting::named(from), reporting::named(to));
    report(&[b"cpio: ", &from, b" linked to ", &to, b"\n"]);
}

pub fn done(o: &Options, e: &Entry, shown: &[u8]) -> Result<()> {
    if o.verbose {
        display::listing(o, e, 0, shown)?;
    }
    o.dot(false);
    Ok(())
}
