//! Page files: their names, and their contents when compressed.
use bu_roff::Reach;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufReader, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The sections whose names are no number, as man(1) and catman(8) know them.
const LETTERS: &[&[u8]] = &[b"n", b"l"];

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

/// How compressed files start: RFC 1952, bzip2(1), the .xz and lzip format
/// specifications, RFC 8878, and compress(1). Text can start with the letters
/// of bzip2 and lzip, so what follows them counts too: the level and the mark of
/// a block or of the end, and the version.
const STARTS: &[(&str, &[u8])] = &[
    ("gz", b"\x1f\x8b"),
    ("xz", b"\xfd7zXZ\0"),
    ("zst", b"\x28\xb5\x2f\xfd"),
    ("lz", b"LZIP\x01"),
    ("Z", b"\x1f\x9d"),
];

fn compression(data: &[u8]) -> Option<&'static str> {
    if let [b'B', b'Z', b'h', b'1'..=b'9', mark @ ..] = data {
        if mark.starts_with(b"1AY&SY") || mark.starts_with(b"\x17rE8P\x90") {
            return Some("bz2");
        }
    }
    let start = STARTS.iter().find(|(_, start)| data.starts_with(start));
    start.map(|(suffix, _)| *suffix)
}

/// The contents of a page, decompressed if need be. Its name can be that of a
/// link, which says nothing about the file it leads to, so how the file starts
/// decides, and then the file's own suffix: a start of LZMA is no sure sign.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_open(File::open(path)?, path)
}

/// The same for a file that is open already.
pub fn read_open(mut file: File, path: &Path) -> io::Result<Vec<u8>> {
    if file.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    // A pipe has no name of its own.
    let own = path.canonicalize().unwrap_or(path.to_owned());
    let suffix = own.file_name().and_then(|n| uncompressed(n.as_bytes()).1);
    expand(data, suffix)
}

/// Standard input, which may be compressed.
pub fn standard_input() -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    io::stdin().lock().read_to_end(&mut data)?;
    expand(data, None)
}

fn expand(data: Vec<u8>, suffix: Option<&str>) -> io::Result<Vec<u8>> {
    let start = compression(&data);
    match start.or(suffix) {
        // gzip(1) and zlib leave text without their start as it is.
        None => Ok(data),
        Some("gz") if start.is_none() => Ok(data),
        suffix => decompress(&data[..], suffix),
    }
}

/// The most text that a compressed page, or one with the files it includes,
/// may hold. A small file can expand to more than there is memory for.
pub const MOST: usize = 64 << 20;

/// Text up to `MOST`.
struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0.len() + data.len() > MOST {
            return Err(io::Error::other("The text is over 64 MiB"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn decompress(input: impl Read, suffix: Option<&str>) -> io::Result<Vec<u8>> {
    let mut input = BufReader::new(input);
    let mut out = Bounded(Vec::new());
    match suffix {
        None => {
            io::copy(&mut input, &mut out)?;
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
    Ok(out.0)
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

/// The page `NAME.EXT` in a hierarchy: in the directory of its section, such
/// as man3pm or man3, and with an extension that EXT begins.
pub fn in_section(root: &Path, name: &OsStr) -> io::Result<PathBuf> {
    let name = uncompressed(name.as_bytes()).0;
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let (_, ext) = split_name(name).ok_or_else(missing)?;
    for section in [ext, &ext[..1]] {
        let directory = root.join(OsStr::from_bytes(&[b"man", section].concat()));
        if let Ok(file) = find(&directory.join(OsStr::from_bytes(name))) {
            return Ok(file);
        }
        let longer = |file: &OsString| {
            let rest = uncompressed(file.as_bytes()).0.strip_prefix(name);
            rest.is_some_and(|rest| !rest.contains(&b'.'))
        };
        let names = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten();
        if let Some(file) = names.map(|e| e.file_name()).filter(longer).min() {
            return Ok(directory.join(file));
        }
    }
    Err(missing())
}

fn comment(line: &[u8]) -> bool {
    line.starts_with(b".\\\"") || line.starts_with(b"'\\\"")
}

/// The target of a page whose first request, after any comments, is `.so`. As
/// in the reference, such a page is another name for its target, whatever
/// follows the request. One with an absolute name is not.
pub fn alias(text: &[u8]) -> Option<&[u8]> {
    let line = text.split(|&b| b == b'\n').find(|line| !comment(line))?;
    let name = line.strip_prefix(b".so")?;
    let name = name.first().is_some_and(u8::is_ascii_whitespace).then(|| {
        name.trim_ascii()
            .split(u8::is_ascii_whitespace)
            .next()
            .unwrap_or_default()
    })?;
    (!name.is_empty() && !name.starts_with(b"/")).then_some(name)
}

/// What a page may read, which can be a stranger's: the files in the hierarchies in `roots`,
/// and those in its own, which is another one when `file` is a link, as those of a package
/// manager are. A page never makes a hierarchy of a folder that holds much else, while those
/// in `roots` are the user's choice. A page from standard input, which is `-`, has none.
pub fn reach(file: &Path, roots: &[PathBuf]) -> Reach {
    let file = Some(file).filter(|file| file.as_os_str() != "-");
    let own = file.and_then(|file| Some(hierarchy(&file.canonicalize().ok()?)));
    let own = own.filter(|folder| !is_common(folder));
    let roots = roots.iter().filter(|root| !root.as_os_str().is_empty());
    Reach::below(roots.cloned().chain(own).collect())
}

/// The hierarchy a page file belongs to: the directory above its section, such as man1,
/// man3p, or mann, or else its own directory.
pub fn hierarchy(file: &Path) -> PathBuf {
    let directory = file.parent().unwrap_or(Path::new(""));
    let name = directory.file_name().unwrap_or_default().as_bytes();
    let section = name.strip_prefix(b"man").unwrap_or_default();
    let in_section = LETTERS.contains(&section)
        || section.first().is_some_and(u8::is_ascii_digit)
            && section.iter().all(u8::is_ascii_alphanumeric);
    match directory.parent() {
        Some(parent) if in_section && !is_common(parent) => parent.to_owned(),
        _ => directory.to_owned(),
    }
}

/// Whether a folder holds much more than pages: the top one, a home folder, or one for
/// temporary files.
fn is_common(folder: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    let here = match folder.as_os_str().is_empty() {
        true => Path::new("."),
        false => folder,
    };
    let Some(folder) = real(here) else {
        return false;
    };
    let Some(above) = folder.parent() else {
        return true;
    };
    let is = |path: &Path| real(path).is_some_and(|path| path == folder);
    let homes = ["/home", "/Users"].map(Path::new);
    ["/tmp", "/var/tmp", "/root"]
        .map(Path::new)
        .into_iter()
        .any(is)
        || is(&std::env::temp_dir())
        || std::env::var_os("HOME").is_some_and(|home| is(Path::new(&home)))
        || homes
            .into_iter()
            .any(|homes| real(homes).is_some_and(|homes| homes == above))
}

/// Follow a chain of aliases, each named from the top of the hierarchy, or
/// else from the directory of the page. The error is the name that could not
/// be found.
pub fn resolve(file: &Path, root: &Path) -> io::Result<Result<(PathBuf, Vec<u8>), OsString>> {
    follow(file, read(file)?, root)
}

/// `resolve` for a file whose contents are `text`.
pub fn follow(
    file: &Path,
    mut text: Vec<u8>,
    root: &Path,
) -> io::Result<Result<(PathBuf, Vec<u8>), OsString>> {
    let mut path = file.to_owned();
    let mut allowed = None;
    // groff_man(7) pages chain once or twice; a longer chain is a loop.
    for _ in 0..10 {
        let Some(name) = alias(&text) else {
            return Ok(Ok((path, text)));
        };
        let reach = allowed.get_or_insert_with(|| reach(file, &[root.to_owned()]));
        let name = OsStr::from_bytes(name);
        let beside = || {
            // A name such as man1/ls.1 is only one from the top.
            let bytes = name.as_bytes();
            let near = !bytes.contains(&b'/') || bytes.starts_with(b".");
            let directory = path.parent().unwrap_or(Path::new(""));
            near.then(|| directory.join(name))
        };
        let next = find(&root.join(name)).ok();
        let next = next.or_else(|| find(&beside()?).ok());
        let opened = next.and_then(|next| Some((reach.open(&next).ok()?, next)));
        let Some((open, next)) = opened else {
            return Ok(Err(name.to_owned()));
        };
        // Without the dots of ../man3/x.3 in it.
        let dots = name.as_bytes().starts_with(b".");
        path = next.canonicalize().ok().filter(|_| dots).unwrap_or(next);
        text = read_open(open, &path)?;
    }
    Ok(Err(OsString::from_vec(file.as_os_str().as_bytes().into())))
}
