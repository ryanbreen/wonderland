//! Shared option and byte-oriented I/O for ELF inspection commands.
use super::{
    load::{load, Parts},
    screen::Screen,
    Elf,
};
pub use bu_ar::tell;
pub use bu_opt::{unlisted, Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    process::ExitCode,
};
pub type Result<T = ()> = io::Result<T>;
pub fn bad(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
/// The status of a failure that has been reported.
#[derive(Debug)]
struct Reported(u8);
impl std::fmt::Display for Reported {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}
impl std::error::Error for Reported {}
/// What the reference's size exits with for a file of another format.
const UNRECOGNIZED: u8 = 3;
fn reported(status: u8) -> io::Error {
    io::Error::other(Reported(status))
}
fn status(e: &io::Error) -> u8 {
    let reported = e.get_ref().and_then(|e| e.downcast_ref::<Reported>());
    reported.map_or(bu_diag::FAILURE, |e| e.0)
}
/// The parsed options, and the name of the command.
pub struct Args<'a>(pub bu_opt::Parsed<'a>, pub &'a str);
impl<'a> Args<'a> {
    pub fn has(&self, k: &str) -> bool {
        self.0.options.iter().any(|o| o.name == k)
    }
    /// Whether every option is one of these.
    pub fn only(&self, keys: &[&str]) -> bool {
        self.0.options.iter().all(|o| keys.contains(&o.name))
    }
    pub fn get(&self, k: &str) -> Option<&'a [u8]> {
        self.0
            .options
            .iter()
            .rev()
            .find(|o| o.name == k)?
            .value
            .map(OsStrExt::as_bytes)
    }
    pub fn last<'b>(&'b self, keys: &[&str]) -> Option<&'b str> {
        self.0
            .options
            .iter()
            .rev()
            .find(|o| keys.contains(&o.name))
            .map(|o| o.name)
    }
    fn status(&self, reason: &str) -> u8 {
        if self.1 == "size" && reason == crate::FORMAT {
            UNRECOGNIZED
        } else {
            bu_diag::FAILURE
        }
    }
    pub fn files(&self) -> Vec<&'a OsStr> {
        if self.0.operands.is_empty() {
            vec![OsStr::new("a.out")]
        } else {
            self.0.operands.clone()
        }
    }
}
/// Replace @FILE with the words that it holds. A name that cannot be read stays as it is.
pub fn expand(arg: Vec<u8>, depth: u8, out: &mut Vec<Vec<u8>>) -> Result<()> {
    if depth > 16 || out.len() > 65535 {
        return Err(bad("too many response arguments"));
    }
    if let Some(path) = arg.strip_prefix(b"@") {
        if let Ok(bytes) = fs::read(OsStr::from_bytes(path)) {
            let mut word = Vec::new();
            let mut quote = None;
            let mut chars = bytes.into_iter();
            while let Some(c) = chars.next() {
                match c {
                    b'\\' => word.push(chars.next().ok_or_else(|| bad("incomplete escape"))?),
                    _ if quote == Some(c) => quote = None,
                    b'\'' | b'"' if quote.is_none() => quote = Some(c),
                    _ if c.is_ascii_whitespace() && quote.is_none() => {
                        if !word.is_empty() {
                            expand(std::mem::take(&mut word), depth + 1, out)?;
                        }
                    }
                    _ => word.push(c),
                }
            }
            if quote.is_some() {
                return Err(bad("missing closing quote"));
            }
            if !word.is_empty() {
                expand(word, depth + 1, out)?;
            }
            return Ok(());
        }
    }
    out.push(arg);
    Ok(())
}

/// What went wrong with one operand, in the reference's words.
pub fn complain(tool: &str, file: &OsStr, e: &io::Error) {
    let text = bu_diag::file_error(e);
    if text.is_empty() {
        return;
    }
    let (head, name, tail) = match e.kind() {
        io::ErrorKind::NotFound => ("'", file, "': No such file"),
        io::ErrorKind::IsADirectory if tool == "readelf" => {
            ("'", file, "' is not an ordinary file")
        }
        io::ErrorKind::IsADirectory => ("Warning: '", file, "' is a directory"),
        _ => ("", file, ""),
    };
    let mut line = format!(
        "{tool}: {}{head}",
        if tool == "readelf" { "Error: " } else { "" }
    )
    .into_bytes();
    line.extend(name.as_bytes());
    if tail.is_empty() {
        line.extend(b": ");
        line.extend(text.bytes());
    }
    line.extend(tail.bytes());
    let _ = tell(&line);
}
/// Open a regular file, or say that it is a directory.
pub fn open(file: &OsStr) -> Result<fs::File> {
    let opened = fs::File::open(file)?;
    if opened.metadata()?.is_dir() {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    Ok(opened)
}
pub fn run(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = OsString>,
    table: &[Spec],
    help: &str,
    f: impl FnOnce(&Args, &mut dyn Write) -> Result,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut words = Vec::new();
    for word in argv.skip(1) {
        if let Err(e) = expand(word.into_vec(), 0, &mut words) {
            bu_sys::eprintln!("{name}: {}", bu_diag::file_error(&e));
            return ExitCode::FAILURE;
        }
    }
    let args: Vec<_> = words.into_iter().map(OsString::from_vec).collect();
    let mut err = bu_sys::messages().lock();
    let a = match bu_opt::getopt_native(table, &args) {
        Ok(p) => Args(p, name),
        Err(e) => {
            let _ = err.write_all(&[name.as_bytes(), b": ", e.as_bytes(), b"\n"].concat());
            return ExitCode::FAILURE;
        }
    };
    drop(err);
    let marks = ["disassembler-color", "visualize-jumps", "unicode"];
    let mut out = Screen {
        out: io::BufWriter::with_capacity(1 << 16, bu_sys::stdout()),
        terminal: io::stdout().is_terminal(),
        colors: a.last(&marks).is_some(),
    };
    let result = if a.has("help") {
        writeln!(out, "{help}")
    } else if a.has("version") {
        writeln!(out, "{}", bu_diag::version_text(name, version))
    } else {
        f(&a, &mut out)
    };
    match result.and_then(|_| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let text = bu_diag::file_error(&e);
            if !text.is_empty() {
                let error = if name == "readelf" { "Error: " } else { "" };
                let _ = tell(format!("{name}: {error}{text}").as_bytes());
            }
            status(&e).into()
        }
    }
}
/// Whether --target says to take any file as plain bytes.
fn raw(a: &Args) -> bool {
    a.1 != "readelf" && a.get("target") == Some(b"binary")
}
/// Check the value of --target. Any known name finds the file's own format, so only an
/// unknown one matters.
pub fn target(a: &Args) -> Result {
    match a.get("target") {
        Some(name) if name != b"default" && !raw(a) && crate::targets::named(name).is_none() => {
            Err(bad("invalid bfd target"))
        }
        _ => Ok(()),
    }
}

pub enum ArchiveReport {
    None,
    Members,
    /// For nm: the archive's name on a line of its own, and its index.
    Map {
        heading: bool,
        index: bool,
    },
    Index,
}

pub fn objects(
    a: &Args,
    w: &mut dyn Write,
    (parts, report): (Parts, ArchiveReport),
    mut show: impl FnMut(&Elf, &[u8], Option<(&[u8], bu_ar::Header)>, &mut dyn Write) -> Result,
) -> Result {
    files(a, |file| {
        let input = open(file)?;
        target(a)?;
        if raw(a) {
            let mut bytes = Vec::new();
            { input }.read_to_end(&mut bytes)?;
            // There is no word about an empty file, but the exit status tells.
            if bytes.is_empty() {
                return Err(bad(""));
            }
            let machine = a.get("architecture").and_then(crate::targets::machine);
            let wide = a.has("disassemble-all") && machine.is_some_and(|m| m.1);
            return show(&Elf::raw(&bytes, wide), file.as_bytes(), None, w);
        }
        match bu_ar::Archive::detect(input, Path::new(file))? {
            bu_ar::Input::Object(f) => {
                let bytes = load(f, parts)?;
                match read(a, &bytes) {
                    Ok(elf) => show(&elf, file.as_bytes(), None, w),
                    Err(msg) => {
                        w.flush()?;
                        Err(unreadable(a, Some(bytes.len()), msg))
                    }
                }
            }
            bu_ar::Input::Archive(mut archive) => {
                let path = file.as_bytes();
                match report {
                    ArchiveReport::None => (),
                    ArchiveReport::Members => {
                        write!(w, "In archive ")?;
                        w.write_all(path)?;
                        writeln!(w, ":")?;
                    }
                    ArchiveReport::Map { heading, index } => {
                        if heading {
                            w.write_all(&[b"\n", path, b":\n"].concat())?;
                        }
                        if index {
                            archive.print_map(None, w)?
                        }
                    }
                    ArchiveReport::Index => {
                        archive.print_map(Some(path), w)?;
                        if a.0
                            .options
                            .iter()
                            .all(|o| matches!(o.name, "archive-index" | "wide"))
                        {
                            return Ok(());
                        }
                    }
                }
                let mut failed = None;
                archive.visit(|name, bytes, header| match read(a, bytes) {
                    Ok(elf) => show(&elf, name, Some((file.as_bytes(), header)), w),
                    Err(msg) => {
                        if a.1 != "nm" {
                            failed = Some(a.status(msg));
                        }
                        if a.1 == "readelf" {
                            w.write_all(b"\nFile: ")?;
                            w.write_all(&[file.as_bytes(), b"(", name, b")\n"].concat())?;
                        }
                        w.flush()?;
                        let e = unreadable(a, None, msg);
                        complain(a.1, OsStr::from_bytes(name), &e);
                        Ok(())
                    }
                })?;
                failed.map_or(Ok(()), |status| Err(reported(status)))
            }
        }
    })
}
fn read<'a>(a: &Args, bytes: &'a [u8]) -> std::result::Result<Elf<'a>, &'static str> {
    if a.1 == "readelf" {
        Elf::parse(bytes)
    } else {
        Elf::object(bytes)
    }
}
/// Why a file is not an object, in the reference's words. An error without a text has
/// been reported. Only a file of its own has a size here.
fn unreadable(a: &Args, size: Option<usize>, msg: &'static str) -> io::Error {
    if a.1 != "readelf" || msg != crate::FORMAT {
        return bad(msg);
    }
    match size {
        Some(..8) => bad("Failed to read file's magic number"),
        Some(..52) => bad("Failed to read file header"),
        _ => {
            bu_sys::eprintln!(
                "readelf: Error: Not an ELF file - it has the wrong magic bytes at the start"
            );
            bad("")
        }
    }
}
fn files(a: &Args, mut visit: impl FnMut(&OsStr) -> Result) -> Result {
    let mut failed = None;
    let mut failures = 0u8;
    for file in a.files() {
        if let Err(e) = visit(file) {
            complain(a.1, file, &e);
            let code = match bu_diag::file_error(&e) {
                text if text.is_empty() => status(&e),
                text => a.status(&text),
            };
            failures = failures.saturating_add(1);
            // nm exits with the number of files that failed, and the others as the
            // last failure does.
            failed = Some(if a.1 == "nm" { failures } else { code });
        }
    }
    failed.map_or(Ok(()), |status| Err(reported(status)))
}
pub fn field(w: &mut dyn Write, s: &[u8], width: usize) -> Result {
    w.write_all(s)?;
    let mut left = width.saturating_sub(s.len());
    while left > 0 {
        let n = left.min(16);
        w.write_all(&[b' '; 16][..n])?;
        left -= n
    }
    Ok(())
}
pub fn dump(w: &mut dyn Write, data: &[u8], base: u64, readelf: bool) -> Result {
    for (i, row) in data.chunks(16).enumerate() {
        let addr = base.wrapping_add(i as u64 * 16);
        if readelf {
            write!(w, "  0x{addr:08x} ")?
        } else {
            write!(w, " {addr:04x} ")?
        }
        for n in 0..16 {
            if let Some(b) = row.get(n) {
                write!(w, "{b:02x}")?
            } else {
                write!(w, "  ")?
            }
            if n % 4 == 3 {
                write!(w, " ")?
            }
        }
        if !readelf {
            write!(w, " ")?
        }
        for &b in row {
            w.write_all(&[if (32..127).contains(&b) { b } else { b'.' }])?
        }
        if !readelf {
            field(w, b"", 16 - row.len())?
        }
        writeln!(w)?;
    }
    Ok(())
}
