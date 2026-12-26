//! What toe lists: the entries of the databases, and what a source builds on.
use super::*;
use binary::LARGEST;
use std::io::Read;
use tools::{message, path, Options};

pub(super) fn toe(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    if o.has(b'u') || o.has(b'U') {
        return dependencies(o, out);
    }
    let mut dirs: Vec<PathBuf> = o.files.iter().map(PathBuf::from).collect();
    if dirs.is_empty() {
        dirs = databases();
        if !o.has(b'a') {
            dirs.truncate(1);
        }
    }
    let mut all: Vec<(usize, Entry)> = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        // A place that is no directory, or that cannot be read, has nothing.
        let Ok(subs) = fs::read_dir(dir) else {
            continue;
        };
        if o.has(b'h') {
            out.write_all(b"#\n#")?;
            path(out, dir)?;
            out.write_all(b":\n#\n")?;
        }
        for sub in subs {
            let Ok(items) = fs::read_dir(sub?.path()) else {
                continue;
            };
            for item in items {
                let item = item?;
                let Some(data) = held(&item.path()) else {
                    continue;
                };
                let Ok(e) = Entry::decode(&data) else {
                    out.flush()?;
                    let name = item.file_name();
                    bu_sys::eprintln!("toe: couldn't open terminfo file {}.", name.display());
                    continue;
                };
                // The other names of a terminal have files too.
                if item.file_name().as_bytes() != e.id() {
                    continue;
                }
                if o.has(b's') {
                    all.push((i, e));
                } else {
                    row(&e, out)?;
                }
            }
        }
    }
    if !o.has(b's') {
        return Ok(());
    }
    let many = dirs.len() > 1;
    for (i, dir) in dirs.iter().enumerate().filter(|_| many) {
        write!(out, "{}> ", "--".repeat(i + 1))?;
        path(out, dir)?;
        writeln!(out)?;
    }
    all.sort_by(|(i, a), (j, b)| (a.id(), i).cmp(&(b.id(), j)));
    for same in all.chunk_by(|(_, a), (_, b)| a.id() == b.id()) {
        if many {
            // A place that has the entry is marked with a star, or with a plus
            // sign if the one before it that has the entry has the same one.
            let mut marks = b"--".repeat(dirs.len());
            for (n, (i, e)) in same.iter().enumerate() {
                let again = n > 0 && same[n - 1].1 == *e;
                marks[2 * i] = if again { b'+' } else { b'*' };
            }
            out.write_all(&[&marks, b":\t".as_slice()].concat())?;
        }
        row(&same[0].1, out)?;
    }
    Ok(())
}

/// What a regular file holds, up to one byte more than an entry may have.
fn held(path: &Path) -> Option<Vec<u8>> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(LARGEST as u64 + 1).read_to_end(&mut data).ok()?;
    Some(data)
}

fn row(e: &Entry, out: &mut dyn Write) -> io::Result<()> {
    let id = e.id();
    let mut names = e.names.rsplitn(2, |&c| c == b'|');
    let last = names.next().unwrap_or_default();
    let text: &[u8] = if names.next().is_some() {
        last
    } else {
        b"(No description)"
    };
    let space = &b"          "[id.len().min(10)..];
    out.write_all(&[id, space, b"\t", text, b"\n"].concat())
}

/// The descriptions that each one of a source uses (-u), or those that use it
/// (-U), in the order of the source.
fn dependencies(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let source = o.files.first().ok_or_else(bad)?;
    let missing = |_| message(&[b"can't open ", source.as_bytes()], true, false);
    let data = fs::read(source).map_err(missing)?;
    let entries = scan::read(&data, source.as_bytes(), o, false)?.entries;
    for e in &entries {
        let others: Vec<&[u8]> = if o.has(b'u') {
            e.uses.iter().map(Vec::as_slice).collect()
        } else {
            let uses_it = |d: &&Entry| d.uses.iter().any(|u| e.aliases().any(|a| a == u));
            entries.iter().filter(uses_it).map(Entry::id).collect()
        };
        if !others.is_empty() {
            out.write_all(&[e.id(), b": ", &others.join(&b' '), b"\n"].concat())?;
        }
    }
    Ok(())
}

/// The reference prints this for two such places, given by their whole paths.
#[test]
fn marks_say_which_places_have_an_entry() {
    let root = env::temp_dir().join(format!("bu-toe-{}", std::process::id()));
    let place = |name: &str, entries: &[(&str, &str)]| {
        let dir = root.join(name).join("s");
        fs::create_dir_all(&dir).unwrap();
        for (names, flag) in entries {
            let mut e = Entry {
                names: names.as_bytes().to_vec(),
                ..Entry::default()
            };
            e.caps.insert(flag.as_bytes().to_vec(), Value::Flag);
            let file = OsStr::from_bytes(e.id());
            fs::write(dir.join(file), e.encode().unwrap()).unwrap();
        }
        root.join(name).into_os_string()
    };
    let same = ("same|Same in both", "am");
    let a = place("a", &[same, ("second|Second entry", "am")]);
    let b = place("b", &[same, ("second|Another entry", "am"), ("solo", "am")]);
    let o = Options::read("toe", ["-s".into(), a, b].into_iter()).unwrap();
    let mut out = Vec::new();
    toe(&o, &mut out).unwrap();
    fs::remove_dir_all(&root).unwrap();
    let text = String::from_utf8(out).unwrap();
    let rows = "*-+-:\tsame      \tSame in both\n\
                *-*-:\tsecond    \tSecond entry\n\
                --*-:\tsolo      \t(No description)\n";
    assert!(text.ends_with(&format!("/b\n{rows}")), "{text}");
}

#[test]
fn only_the_start_of_a_regular_file_is_read() {
    let root = env::temp_dir().join(format!("bu-toe-held-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let (large, device) = (root.join("large"), root.join("device"));
    fs::write(&large, vec![0; 2 * LARGEST]).unwrap();
    std::os::unix::fs::symlink("/dev/null", &device).unwrap();
    let sizes = [&large, &device].map(|p| held(p).map(|data| data.len()));
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(sizes, [Some(LARGEST + 1), None]);
}
