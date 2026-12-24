//! What a compiled locale is written to: a directory, or the archive.
use crate::Compiled;
use locale::archive::{Archive, Builder, Categories};
use locale::find;
use locale::format::{self, CATEGORIES};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The status when a directory was not added to the archive.
const NOT_ADDED: u8 = 255;

/// Write a line to standard error.
pub fn say(text: impl AsRef<[u8]>) {
    let _ = io::stderr().write_all(&[text.as_ref(), b"\n"].concat());
}

/// A name in the same directory for a file that is not complete.
fn draft(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}", std::process::id()));
    path.with_file_name(name)
}

/// Put a file in place at once, so that no reader sees a part of it.
fn replace(path: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let draft = draft(path);
    let result = make(&draft).and_then(|_| fs::rename(&draft, path));
    // The draft also stays when both are names of one file already.
    let _ = fs::remove_file(&draft);
    result
}

fn create(path: &Path, data: &[u8]) -> io::Result<()> {
    replace(path, |draft| File::create_new(draft)?.write_all(data))
}

/// Write the archive. Everyone can read a new one, whatever the umask, and one
/// that was there keeps its owner and mode.
fn create_archive(path: &Path, old: Option<&fs::Metadata>, data: &[u8]) -> io::Result<()> {
    replace(path, |draft| {
        let mut file = File::create_new(draft)?;
        file.write_all(data)?;
        let new = file.metadata()?;
        if let Some(old) = old.filter(|old| (old.uid(), old.gid()) != (new.uid(), new.gid())) {
            fchown(&file, Some(old.uid()), Some(old.gid()))?;
        }
        let mode = old.map_or(0o644, |old| old.mode() & 0o777);
        file.set_permissions(fs::Permissions::from_mode(mode))
    })
}

/// Write the files of a locale to its directory.
pub fn write(dir: &Path, compiled: &Compiled, link: bool) -> io::Result<()> {
    // Without a slash at its end, a link is not followed.
    let dir = dir.components().as_path();
    for dir in [dir, &dir.join("LC_MESSAGES")] {
        match fs::create_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                // The files behind a link are those of another locale.
                if dir.is_symlink() {
                    let link = dir.display();
                    return Err(io::Error::other(format!("{link} is a symbolic link")));
                }
            }
            result => result?,
        }
    }
    let others: Vec<PathBuf> = if link { siblings(dir) } else { Vec::new() };
    for (category, data) in compiled {
        let path = dir.join(category.file());
        let same = others
            .iter()
            .map(|other| other.join(category.file()))
            .find(|other| is_same(other, data));
        let linked =
            same.is_some_and(|other| replace(&path, |draft| fs::hard_link(&other, draft)).is_ok());
        if !linked {
            create(&path, data)?;
        }
    }
    Ok(())
}

/// The other locales in the directory that holds this one.
fn siblings(dir: &Path) -> Vec<PathBuf> {
    let parent = match dir.parent() {
        Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
        Some(parent) => parent,
        None => return Vec::new(),
    };
    let mut names: Vec<PathBuf> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name() != dir.file_name())
        .collect();
    names.sort();
    names
}

fn is_same(path: &Path, data: &[u8]) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == data.len() as u64)
        && fs::read(path).is_ok_and(|other| other == data)
}

fn md5(data: &[u8]) -> [u8; 16] {
    let mut sum = [0; 16];
    if let Some(mut digest) = bu_hash::new("md5", None) {
        digest.update(data);
        sum.copy_from_slice(&digest.finish());
    }
    sum
}

/// The place of a file with its name in quotes, for a diagnostic.
fn problem(before: &str, path: &Path, after: &str, e: &io::Error) {
    say([
        before.as_bytes(),
        path.as_os_str().as_bytes(),
        after.as_bytes(),
        bu_diag::file_error(e).as_bytes(),
    ]
    .concat());
}

fn open(path: &Path, big: bool) -> Result<Archive, ()> {
    let file =
        File::open(path).map_err(|e| problem("cannot open locale archive \"", path, "\": ", &e))?;
    Archive::read(file, big).map_err(|e| say(bu_diag::file_error(&e)))
}

/// `--list-archive`.
pub fn list(path: &Path, verbose: bool, big: bool) -> u8 {
    let Ok(archive) = open(path, big) else {
        return 1;
    };
    let result = bu_diag::stdout(|out| {
        for (name, entry) in &archive.locales {
            if !verbose {
                out.write_all(name)?;
                out.write_all(b"\n")?;
                continue;
            }
            for (n, category) in CATEGORIES.iter().enumerate() {
                let (at, size) = entry.place(n);
                let shared = entry.shared(n);
                let sum = md5(&archive.data(shared.unwrap_or((at, size)))?);
                let mark = if shared.is_some() { '+' } else { ' ' };
                let names = archive.names(shared.unwrap_or((at, size)));
                write!(out, "{size:6} {at:7x} {names:3}{mark} ")?;
                for byte in sum {
                    write!(out, "{byte:02x}")?;
                }
                out.write_all(
                    &[b" ", &name[..], b"/", category.file().as_bytes(), b"\n"].concat(),
                )?;
            }
        }
        Ok(())
    });
    match result {
        Ok(()) => 0,
        Err(e) => {
            say(format!("localedef: {}", bu_diag::write_error(&e)));
            1
        }
    }
}

/// What an archive holds while it is changed.
struct Change {
    /// The names, each with the number of its locale.
    names: BTreeMap<Vec<u8>, usize>,
    builder: Builder,
}

/// Change the archive with one writer at a time. A new file takes the place
/// of the old one, which programs that run may still use.
fn change(
    path: &Path,
    must_exist: bool,
    big: bool,
    edit: impl FnOnce(&mut Change) -> io::Result<bool>,
) -> u8 {
    // A link to the archive stays, and the file behind it is replaced.
    let real = fs::canonicalize(path);
    let path = real.as_deref().unwrap_or(path);
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let lock = match File::open(dir) {
        Ok(lock) => lock,
        Err(e) => {
            problem("cannot create temporary file: ", path, ": ", &e);
            return 1;
        }
    };
    if let Err(e) = bu_sys::lock_exclusive(lock.as_fd()) {
        problem("cannot lock locale archive \"", path, "\": ", &e);
        return 1;
    }
    let mut change = Change {
        names: BTreeMap::new(),
        builder: Builder::new(md5, big),
    };
    let old = path.symlink_metadata().ok();
    if old.is_some() || must_exist {
        let Ok(archive) = open(path, big) else {
            return 1;
        };
        let mut numbers = BTreeMap::new();
        for (name, entry) in &archive.locales {
            let number = match numbers.get(&entry.places()) {
                Some(&number) => number,
                None => match change.builder.copy(&archive, entry) {
                    Ok(number) => number,
                    Err(e) => {
                        problem("cannot read locale archive \"", path, "\": ", &e);
                        return 1;
                    }
                },
            };
            numbers.insert(entry.places(), number);
            change.names.insert(name.clone(), number);
        }
    }
    let result = edit(&mut change).and_then(|changed| {
        if changed {
            for (name, number) in &change.names {
                change.builder.name(name, *number);
            }
            create_archive(path, old.as_ref(), &change.builder.finish()?)?;
        }
        Ok(())
    });
    match result {
        Ok(()) => 0,
        Err(e) => {
            problem("cannot write locale archive \"", path, "\": ", &e);
            1
        }
    }
}

/// The names that a locale gets: as given, with its character set when the
/// name has none, and the aliases of both.
fn names(output: &[u8], codeset: &[u8], aliases: Option<&OsStr>) -> Vec<Vec<u8>> {
    let first = find::normalized(OsStr::from_bytes(output));
    let first = first.as_bytes().to_vec();
    let mut names = vec![first.clone()];
    if !first.contains(&b'.') {
        let at = first.iter().position(|&b| b == b'@').unwrap_or(first.len());
        let (start, modifier) = first.split_at(at);
        let codeset = find::normalized_codeset(codeset);
        names.push([start, b".", &codeset, modifier].concat());
    }
    let text = aliases
        .and_then(|file| fs::read(file).ok())
        .unwrap_or_default();
    for (alias, value) in find::aliases(&text) {
        let value = find::normalized(OsStr::from_bytes(value));
        if names[..names.len().min(2)]
            .iter()
            .any(|n| n == value.as_bytes())
        {
            names.push(alias.to_vec());
        }
    }
    names
}

/// Add a compiled locale to the archive.
pub fn add(
    path: &Path,
    output: &[u8],
    codeset: &[u8],
    compiled: Compiled,
    replace: bool,
    big: bool,
    aliases: Option<&OsStr>,
) -> u8 {
    let mut categories = Categories::default();
    for (slot, (_, data)) in categories.iter_mut().zip(compiled) {
        *slot = data;
    }
    change(path, false, big, |change| {
        insert(
            change,
            &categories,
            &names(output, codeset, aliases),
            replace,
        )
    })
}

fn insert(
    change: &mut Change,
    categories: &Categories,
    names: &[Vec<u8>],
    replace: bool,
) -> io::Result<bool> {
    // The name itself decides whether the locale is there.
    if change.names.contains_key(&names[0]) && !replace {
        return Ok(false);
    }
    let number = change.builder.locale(categories)?;
    for (n, name) in names.iter().enumerate() {
        if n == 0 || replace || !change.names.contains_key(name) {
            change.names.insert(name.clone(), number);
        }
    }
    Ok(true)
}

/// `--delete-from-archive`.
pub fn delete(path: &Path, names: &[&OsStr], big: bool) -> u8 {
    change(path, true, big, |change| {
        let mut changed = false;
        for name in names {
            if change.names.remove(name.as_bytes()).is_some() {
                changed = true;
            } else {
                say([b"locale \"", name.as_bytes(), b"\" not in archive"].concat());
            }
        }
        Ok(changed)
    })
}

/// `--add-to-archive`.
pub fn add_directories(
    path: &Path,
    dirs: &[&OsStr],
    replace: bool,
    quiet: bool,
    big: bool,
    aliases: Option<&OsStr>,
) -> u8 {
    let mut failed = false;
    let status = change(path, false, big, |change| {
        let mut changed = false;
        for dir in dirs {
            if !quiet {
                bu_diag::stdout(|out| {
                    out.write_all(&[b"Adding ", dir.as_bytes(), b"\n"].concat())
                })?;
            }
            let Some(categories) = directory(Path::new(dir)) else {
                failed |= Path::new(dir).exists();
                continue;
            };
            let name = Path::new(dir).file_name().unwrap_or_default().as_bytes();
            let codeset = format::File::parse(CATEGORIES[0], categories[0].clone())
                .map(|file| find::codeset(&file, CATEGORIES[0]).to_vec())
                .unwrap_or_default();
            let names = names(name, &codeset, aliases);
            if !replace && change.names.contains_key(&names[0]) {
                say([b"locale '", &names[0][..], b"' already exists"].concat());
                failed = true;
                continue;
            }
            changed |= insert(change, &categories, &names, replace)?;
        }
        Ok(changed)
    });
    if status == 0 && failed {
        return NOT_ADDED;
    }
    status
}

/// The files of a compiled directory, if all are there and valid.
fn directory(dir: &Path) -> Option<Categories> {
    if let Err(e) = fs::metadata(dir) {
        say([
            b"stat of \"",
            dir.as_os_str().as_bytes(),
            b"\" failed: ",
            bu_diag::file_error(&e).as_bytes(),
            b": ignored",
        ]
        .concat());
        return None;
    }
    let mut categories = Categories::default();
    for (slot, category) in categories.iter_mut().zip(CATEGORIES) {
        let path = dir.join(category.file());
        let data = match fs::read(&path) {
            Ok(data) => data,
            Err(e) => {
                problem("cannot open \"", &path, "\": ", &e);
                return None;
            }
        };
        if format::File::parse(category, data.clone()).is_err() {
            say([
                b"\"",
                path.as_os_str().as_bytes(),
                b"\" is no compiled locale file",
            ]
            .concat());
            return None;
        }
        *slot = data;
    }
    Some(categories)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// An archive is changed by one command after another, and the locales
    /// that a command does not name stay as they were.
    #[test]
    fn archive_keeps_what_a_change_does_not_name() {
        let dir = std::env::temp_dir().join(format!("localedef-store-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(locale::archive::NAME);
        let aliases = dir.join("aliases");
        fs::write(&aliases, "# names\nsecond  bb_BB.utf8\nother cc_CC\n").unwrap();
        let big = cfg!(target_endian = "big");
        let put = |name: &str, text: &str, replace| {
            let compiled = CATEGORIES
                .map(|category| {
                    let mut file = format::Builder::new(category, cfg!(target_endian = "big"));
                    file.string(text.as_bytes());
                    (category, file.finish())
                })
                .into();
            let aliases = Some(aliases.as_os_str());
            add(
                &path,
                name.as_bytes(),
                b"UTF-8",
                compiled,
                replace,
                big,
                aliases,
            )
        };
        let text = |name: &str| {
            let archive = Archive::open(&path).unwrap();
            let entry = archive.locales.get(name.as_bytes())?;
            let data = archive.data(entry.place(3)).unwrap();
            let file = format::File::parse(CATEGORIES[3], data).unwrap();
            Some(String::from_utf8(file.string(0).to_vec()).unwrap())
        };
        assert_eq!(put("aa_AA", "one", false), 0);
        assert_eq!(put("bb_BB.UTF-8", "two", false), 0);
        assert_eq!(put("aa_AA", "not written", false), 0);
        for (name, value) in [
            ("aa_AA", Some("one")),
            ("aa_AA.utf8", Some("one")),
            ("bb_BB.utf8", Some("two")),
            ("second", Some("two")),
            ("bb_BB", None),
            ("other", None),
        ] {
            assert_eq!(text(name).as_deref(), value, "{name}");
        }
        assert_eq!(put("aa_AA", "three", true), 0);
        assert_eq!(
            delete(&path, &["bb_BB.utf8".as_ref(), "none".as_ref()], big),
            0
        );
        assert_eq!(text("aa_AA.utf8").as_deref(), Some("three"));
        assert_eq!(text("bb_BB.utf8"), None);
        assert_eq!(text("second").as_deref(), Some("two"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// An archive in the other order of bytes can be read and changed with the
    /// option for it, and one that was there keeps its mode and the link to it.
    #[test]
    fn archive_keeps_its_order_and_mode() {
        let dir = std::env::temp_dir().join(format!("localedef-order-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let (path, link) = (dir.join("archive"), dir.join("link"));
        symlink(&path, &link).unwrap();
        let big = cfg!(target_endian = "little");
        let put = |path: &Path, name: &str, big| {
            let compiled = CATEGORIES
                .map(|category| (category, format::Builder::new(category, big).finish()))
                .into();
            add(path, name.as_bytes(), b"UTF-8", compiled, false, big, None)
        };
        let mode = || path.metadata().unwrap().mode() & 0o777;
        assert_eq!(put(&path, "aa_AA.UTF-8", big), 0);
        assert_eq!(mode(), 0o644);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o604)).unwrap();
        assert_eq!(put(&link, "bb_BB.UTF-8", big), 0);
        assert_eq!(put(&path, "cc_CC.UTF-8", !big), 1);
        assert_eq!(mode(), 0o604);
        assert!(link.is_symlink());
        assert_eq!(delete(&path, &["aa_AA.utf8".as_ref()], big), 0);
        let archive = open(&path, big).unwrap();
        assert!(archive.locales.keys().eq([b"bb_BB.utf8"]));
        assert!(open(&path, !big).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The files behind a link belong to another locale.
    #[test]
    fn links_to_directories_are_refused() {
        let dir = std::env::temp_dir().join(format!("localedef-links-{}", std::process::id()));
        let messages = CATEGORIES[5];
        let put =
            |name: &str, text: &[u8]| write(&dir.join(name), &vec![(messages, text.into())], true);
        fs::create_dir_all(dir.join("two")).unwrap();
        put("one", b"one").unwrap();
        symlink("one", dir.join("three")).unwrap();
        symlink("../one/LC_MESSAGES", dir.join("two/LC_MESSAGES")).unwrap();
        for name in ["two", "three", "three/", "three/."] {
            assert!(put(name, b"other").is_err(), "{name}");
        }
        assert_eq!(
            fs::read(dir.join("one").join(messages.file())).unwrap(),
            b"one"
        );
        put("one", b"new").unwrap();
        assert_eq!(
            fs::read(dir.join("one").join(messages.file())).unwrap(),
            b"new"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
