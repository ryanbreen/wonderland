//! Page files: their names, and their contents when compressed.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufReader, Read},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The suffixes of compressed pages, in the order they are tried.
pub const COMPRESSED: &[&str] = &["gz", "bz2", "xz", "zst", "lz", "lzma", "Z"];

/// Split a name's compression suffix from it.
pub fn uncompressed(name: &[u8]) -> (&[u8], Option<&'static str>) {
    for &suffix in COMPRESSED {
        if let Some(stem) = name
            .strip_suffix(suffix.as_bytes())
            .and_then(|s| s.strip_suffix(b"."))
            .filter(|s| !s.is_empty())
        {
            return (stem, Some(suffix));
        }
    }
    (name, None)
}

/// `NAME.EXT` without its compression suffix.
pub fn split_name(name: &[u8]) -> Option<(&[u8], &[u8])> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    let (stem, ext) = (&name[..dot], &name[dot + 1..]);
    (!stem.is_empty() && !ext.is_empty()).then_some((stem, ext))
}

/// The contents of a page, decompressed as its suffix says.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if file.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let suffix = path
        .file_name()
        .and_then(|name| uncompressed(name.as_bytes()).1);
    decompress(file, suffix)
}

pub fn decompress(input: impl Read, suffix: Option<&str>) -> io::Result<Vec<u8>> {
    let mut input = BufReader::new(input);
    let mut out = Vec::new();
    match suffix {
        None => {
            input.read_to_end(&mut out)?;
        }
        Some("gz") => {
            bu_flate::decode(
                &mut input,
                &mut out,
                bu_flate::Format::Gzip,
                &mut Default::default(),
            )?;
        }
        Some("bz2") => {
            bu_bzip2::decode(input, &mut out, &mut Default::default()).map_err(|e| match e {
                bu_bzip2::DecodeError::Io(e) => e,
                _ => io::Error::new(io::ErrorKind::InvalidData, "corrupt bzip2 data"),
            })?;
        }
        Some("Z") => {
            bu_lzw::decode(&mut input, &mut out, |_| Ok(()))?;
        }
        Some("zst") => bu_zstd::decode(input, &mut out)?,
        Some(format) => {
            let format = match format {
                "lz" => bu_xz::Format::Lzip,
                "lzma" => bu_xz::Format::Lzma,
                _ => bu_xz::Format::Xz,
            };
            let options = bu_xz::Options {
                format,
                ..Default::default()
            };
            bu_xz::decode(input, &mut out, options, &mut Default::default())?;
        }
    }
    Ok(out)
}

/// The file at `path`, or the same name with a compression suffix.
pub fn find(path: &Path) -> io::Result<PathBuf> {
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_dir() => return Ok(path.to_owned()),
        Ok(_) => return Err(io::ErrorKind::NotFound.into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => (),
    }
    for suffix in COMPRESSED {
        let mut name = OsString::from(path);
        name.push(".");
        name.push(suffix);
        if std::fs::metadata(&name).is_ok_and(|m| !m.is_dir()) {
            return Ok(name.into());
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

fn comment(line: &[u8]) -> bool {
    line.starts_with(b".\\\"") || line.starts_with(b"'\\\"")
}

/// The target of a page that includes another before anything else: its first
/// request, after any comments, is `.so`. For the index, as in the reference,
/// such a page is another name for its target.
pub fn alias(text: &[u8]) -> Option<&[u8]> {
    leading(text).map(|(name, _)| name)
}

/// The target of a page that has nothing else, so that showing the target
/// leaves nothing out.
pub fn link(text: &[u8]) -> Option<&[u8]> {
    let empty = |line: &[u8]| comment(line) || matches!(line.trim_ascii(), b"" | b"." | b"'");
    leading(text)
        .filter(|(_, rest)| rest.split(|&b| b == b'\n').all(empty))
        .map(|(name, _)| name)
}

/// The name in a first request of `.so`, and the lines after it.
fn leading(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut rest = text;
    let line = loop {
        let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        let line = &rest[..end];
        rest = rest.get(end + 1..).unwrap_or_default();
        if !comment(line) {
            break line;
        }
        if rest.is_empty() {
            return None;
        }
    };
    let name = line.strip_prefix(b".so")?;
    let name = name.first().is_some_and(u8::is_ascii_whitespace).then(|| {
        name.trim_ascii()
            .split(u8::is_ascii_whitespace)
            .next()
            .unwrap_or_default()
    })?;
    (!name.is_empty()).then_some((name, rest))
}

/// Refuse a file that a page names when it is not a regular one: reading a
/// terminal, a pipe, or a device such as /dev/zero may never end.
pub fn regular(path: &Path) -> io::Result<()> {
    if std::fs::metadata(path)?.is_file() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "not a regular file",
    ))
}

/// The hierarchy a page file belongs to: the directory above its section.
pub fn hierarchy(file: &Path) -> PathBuf {
    let directory = file.parent().unwrap_or(Path::new(""));
    let in_section = directory
        .file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"man"));
    match directory.parent() {
        Some(parent) if in_section => parent.to_owned(),
        _ => directory.to_owned(),
    }
}

/// Follow a chain of pages that only include another, each named from the
/// top of the hierarchy, or else by a page beside it. The error is the name
/// that could not be found.
pub fn resolve(file: &Path, root: &Path) -> io::Result<Result<(PathBuf, Vec<u8>), OsString>> {
    follow(file, read(file)?, root, alias)
}

/// `resolve` for a file whose contents are `text`, with `leads` telling which
/// page a page leads to.
pub fn follow(
    file: &Path,
    mut text: Vec<u8>,
    root: &Path,
    leads: fn(&[u8]) -> Option<&[u8]>,
) -> io::Result<Result<(PathBuf, Vec<u8>), OsString>> {
    let mut path = file.to_owned();
    // groff_man(7) pages chain once or twice; a longer chain is a loop.
    for _ in 0..10 {
        let Some(name) = leads(&text) else {
            return Ok(Ok((path, text)));
        };
        let name = OsStr::from_bytes(name);
        let beside = || {
            let directory = path.parent().unwrap_or(Path::new(""));
            Some(directory.join(name)).filter(|_| !name.as_bytes().contains(&b'/'))
        };
        let next = find(&root.join(name)).ok();
        match next.or_else(|| find(&beside()?).ok()) {
            Some(next) if regular(&next).is_ok() => path = next,
            _ => return Ok(Err(name.to_owned())),
        }
        text = read(&path)?;
    }
    Ok(Err(OsString::from_vec(file.as_os_str().as_bytes().into())))
}
