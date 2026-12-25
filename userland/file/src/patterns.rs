//! Pattern files: find them, read them, and do what -C, -c, and -l ask.
use bu_magic::patterns::{self, Patterns};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::Path,
};

type File = (Vec<u8>, Vec<u8>);

fn unusable() -> io::Error {
    io::Error::other("could not find any valid magic files!")
}

/// The patterns of each path. A path without any is passed over, and it is an
/// error to have none. `report` also names the first path.
pub fn load(paths: &OsStr, report: bool) -> io::Result<Vec<Patterns>> {
    let mut sets = Vec::new();
    // Warnings start with the last line that was read before them.
    let mut before = ("unknown".to_owned(), 0);
    for (index, path) in paths.as_bytes().split(|&b| b == b':').enumerate() {
        if path.is_empty() {
            continue;
        }
        let shown = String::from_utf8_lossy(path).into_owned();
        if index > 0 || report {
            let (file, line) = &before;
            bu_sys::eprintln!("{file}, {line}: Warning: using regular magic file `{shown}'");
        }
        let Ok(files) = read(OsStr::from_bytes(path)) else {
            before = (shown, 0);
            continue;
        };
        if let Some((name, text)) = files.last() {
            let lines = text.iter().filter(|&&b| b == b'\n').count();
            before = (String::from_utf8_lossy(name).into_owned(), lines + 1);
        }
        let (set, result) = Patterns::parse(files, &mut |warning| bu_sys::eprintln!("{warning}"));
        result.map_err(|_| unusable())?;
        sets.push(set);
    }
    if sets.is_empty() {
        return Err(unusable());
    }
    Ok(sets)
}

/// The files of a path: itself, what a directory holds, or what -C wrote for it.
fn read(path: &OsStr) -> io::Result<Vec<File>> {
    let named = |path: &Path| {
        let bytes = fs::read(path)?;
        if patterns::is_foreign_database(&bytes) {
            let shown = path.display();
            return Err(io::Error::other(format!(
                "{shown} was compiled by another program, and only its text can be read"
            )));
        }
        Ok((path.as_os_str().as_bytes().to_vec(), bytes))
    };
    match fs::read_dir(path) {
        Ok(entries) => {
            let paths = entries.map(|entry| Ok(entry?.path()));
            let mut paths = paths.collect::<io::Result<Vec<_>>>()?;
            paths.retain(|path| path.is_file());
            paths.sort();
            paths.iter().map(|path| named(path)).collect()
        }
        Err(_) => {
            let file = match named(Path::new(path)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    named(Path::new(&compiled(path.as_bytes())))?
                }
                file => file?,
            };
            Ok(vec![file])
        }
    }
}

fn compiled(name: &[u8]) -> OsString {
    let name = name.strip_suffix(b".mgc").unwrap_or(name);
    OsStringExt::from_vec([name, b".mgc"].concat())
}

/// Check the patterns of each path, and write them. Nothing is written before it
/// is clear that no source and no other result is lost.
fn compile(paths: &OsStr) -> io::Result<()> {
    let identity = |name: &OsStr| fs::metadata(name).map(|file| (file.dev(), file.ino()));
    let mut sources = Vec::new();
    let mut results: Vec<(OsString, Vec<u8>)> = Vec::new();
    for path in paths.as_bytes().split(|&b| b == b':') {
        let files = read(OsStr::from_bytes(path)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => unusable(),
            _ => e,
        })?;
        for (name, _) in &files {
            sources.push(identity(OsStr::from_bytes(name))?);
        }
        let bytes = patterns::compile(&files);
        let (_, result) = Patterns::parse(files, &mut |warning| bu_sys::eprintln!("{warning}"));
        result.map_err(|_| unusable())?;
        let name = Path::new(OsStr::from_bytes(path)).file_name();
        let name = compiled(name.unwrap_or_default().as_bytes());
        if results.iter().any(|(other, _)| *other == name) {
            return Err(io::Error::other(format!(
                "two of the files would be compiled to {}",
                bu_diag::option_value(&name)
            )));
        }
        results.push((name, bytes));
    }
    for (name, _) in &results {
        if identity(name).is_ok_and(|file| sources.contains(&file)) {
            return Err(io::Error::other(format!(
                "{} is one of the pattern files, so nothing can be compiled to it",
                bu_diag::option_value(name)
            )));
        }
    }
    let mut results = results.iter();
    results.try_for_each(|(name, bytes)| fs::write(name, bytes))
}

pub fn act(action: &str, paths: Option<&OsStr>, out: &mut dyn Write) -> io::Result<()> {
    let Some(paths) = paths else {
        return match action {
            "list" => {
                writeln!(out, "Formats, in the order they are tried:")?;
                let mut formats = bu_magic::FORMATS.iter();
                formats.try_for_each(|(name, kind)| writeln!(out, "{name} [{kind}]"))
            }
            "compile" => Err(io::Error::other(
                "the formats are built in, so -C needs a file of patterns from -m",
            )),
            _ => heading(),
        };
    };
    match action {
        "compile" => compile(paths)?,
        "list" => {
            let sets = load(paths, true)?;
            for (index, set) in sets.iter().enumerate() {
                set.list(index, out)?;
            }
            // The names that patterns use are a set too, and none of them is tried.
            Patterns::default().list(sets.len(), out)?;
        }
        _ => {
            let sets = load(paths, true)?;
            heading()?;
            for set in sets {
                set.check(&mut bu_sys::messages().lock())?;
            }
        }
    }
    Ok(())
}

fn heading() -> io::Result<()> {
    writeln!(
        bu_sys::messages(),
        "cont\toffset\ttype\topcode\tmask\tvalue\tdesc"
    )
}
