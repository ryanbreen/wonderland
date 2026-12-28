//! GNU cpio manual, Copy-pass Mode: copy a list of files to a directory
//! without an archive between them.
use super::*;
use extract::{clean, Root};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;

fn failed(name: &[u8], action: &str, e: &io::Error) -> io::Error {
    let why = bu_diag::file_error(e);
    let action = format!(": Cannot {action}: ");
    report(&[b"cpio: ", name, action.as_bytes(), why.as_bytes(), b"\n"])
}

pub fn run(o: &Options) -> Result<()> {
    let target = &o.cpio.target;
    if o.parents {
        fs::create_dir_all(path(target)).map_err(|e| failed(target, "mkdir", &e))?;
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
    // Only the file itself is resolved when it is a link to follow.
    let real = match (source.parent(), source.file_name()) {
        (Some(dir), Some(leaf)) if !o.dereference => {
            let dir = if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            };
            fs::canonicalize(dir)?.join(leaf)
        }
        _ => fs::canonicalize(&source)?,
    };
    root.source = Some(real.clone());
    root.show(&e.name, shown.clone());
    if o.cpio.link && !matches!(e.kind(), DIR | SYM) {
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
    let mut data: Box<dyn BufRead> = Box::new(io::empty());
    let mut file = None;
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
                data = Box::new(io::BufReader::with_capacity(1 << 16, input.try_clone()?));
                file = Some(input);
            }
        }
        _ => {}
    }
    let added = root.add(o, &e, &mut data);
    if e.kind() == DIR && added.as_ref().is_err_and(told) {
        done(o, &e, &shown)?;
    }
    added?;
    if let Some(file) = &file {
        o.metadata.restore(file, &m)?;
    }
    if root.skipped {
        return Ok(0);
    }
    if e.hard {
        if o.verbose {
            linked(&root.said(&e.link), &shown);
        }
    } else if e.kind() == FILE {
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
