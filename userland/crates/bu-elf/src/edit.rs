//! The three ELF editors validate the entire new image before publishing.
use crate::{targets, Elf, Layout, Section};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    fs,
    io::{Error, IsTerminal, Read, Result, Write},
    ops::Range,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    process::ExitCode,
    sync::atomic::{AtomicU32, Ordering},
};
mod args;
mod class;
mod compression;
mod header;
mod parts;
mod rewrite;
mod segments;
mod symbols;
use args::{glob, Args};
use rewrite::{pair, Edited, Mode};
fn bad(s: &str) -> Error {
    Error::new(std::io::ErrorKind::InvalidData, s.to_owned())
}
fn number(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).map_err(|_| bad("invalid number"))?;
    let (value, radix) = if let Some(hex) = s.strip_prefix("0x") {
        (hex, 16)
    } else if s.starts_with('0') {
        (s, 8)
    } else {
        (s, 10)
    };
    u64::from_str_radix(value, radix).map_err(|_| bad("invalid number"))
}
fn path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

fn publish(
    target: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
    dates: Option<&fs::Metadata>,
    in_place: Option<&fs::Metadata>,
    linked: bool,
) -> Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let resolved;
    let dest = if target.is_symlink() {
        resolved = target.canonicalize()?;
        &resolved
    } else {
        target
    };
    if dest.exists() && !dest.is_file() {
        return Err(bad("output is not a regular file"));
    }
    let old = dest.metadata().ok();
    let serial = COUNT.fetch_add(1, Ordering::Relaxed);
    let temp = dest.with_file_name(format!(".elf-edit-{}-{serial}", std::process::id()));
    // A new file has the mode that the umask allows, and a linked one can run. While it
    // is written, the replacement of an existing file is private.
    let mode = match (&old, linked) {
        (Some(_), _) => 0o600,
        (_, true) => 0o777,
        _ => 0o666,
    };
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .open(&temp)?;
    let result = (|| {
        write(&mut file)?;

        if let Some(meta) = dates {
            file.set_times(
                fs::FileTimes::new()
                    .set_modified(meta.modified()?)
                    .set_accessed(meta.accessed()?),
            )?
        }
        let staged = file.metadata()?;
        let mut mode = staged.mode() & 0o777;
        if let Some(old) = &old {
            // Whoever can read a linked file can run it.
            let run = if linked { old.mode() >> 2 & 0o111 } else { 0 };
            mode = old.mode() & 0o777 | run
        }
        if let Some(meta) = in_place {
            if (staged.uid(), staged.gid()) != (meta.uid(), meta.gid()) {
                fchown(&file, Some(meta.uid()), Some(meta.gid()))?;
            }
            // Restore special bits only after writes and ownership changes.
            mode = meta.mode() & 0o7777;
        }
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        if in_place.is_some() && file.metadata()?.mode() & 0o7777 != mode {
            return Err(bad("could not preserve mode"));
        }
        bu_ar::settle(file, &temp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// The error for a number that 32 bits do not hold, and that nothing may cut.
fn too_large(args: &Args, dest: &[u8], what: &[u8], n: u64) -> Error {
    args.report(&[dest, b": ", what, format!(" {n:x} too large").as_bytes()].concat())
}

/// Whether a file is one that can run: an executable or a shared object.
fn runs(file: &[u8]) -> bool {
    let kind = |l: Layout| l.half(file, 16);
    file.len() > 18 && matches!(Layout::of(file).map(kind), Some(2 | 3))
}

/// Whether two paths lead to one file, which need not exist yet.
fn same(a: &Path, b: &Path) -> bool {
    if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
        return (a.dev(), a.ino()) == (b.dev(), b.ino());
    }
    let place = |p: &Path| {
        let dir = match p.parent() {
            Some(d) if d != Path::new("") => d,
            _ => Path::new("."),
        };
        Some((dir.canonicalize().ok()?, p.file_name()?.to_owned()))
    };
    a == b || place(a).is_some_and(|at| place(b) == Some(at))
}

/// Write a section to a file of its own. A device or a pipe takes the bytes directly.
fn dump(target: &Path, data: &[u8]) -> Result<()> {
    if target.metadata().is_ok_and(|m| !m.is_file()) {
        return fs::write(target, data);
    }
    publish(target, |f| f.write_all(data), None, None, false)
}

/// Edit one object. `label` and `dest` are the names for messages.
fn convert(cmd: &str, args: &Args, data: &[u8], label: &[u8], dest: &[u8]) -> Result<Edited> {
    let unknown = |file: &[u8]| args.report(&[file, b": invalid bfd target"].concat());
    let input = args.get("input-target");
    let output = args.get("output-target");
    let known = |t: &[u8]| t == b"binary" || targets::named(t).is_some();
    if input.is_some_and(|t| !known(t)) {
        return Err(unknown(label));
    }
    if output.is_some_and(|t| !known(t)) {
        return Err(unknown(dest));
    }
    if data.is_empty() {
        return Err(args.report(&[b"error: the input file '", label, b"' is empty"].concat()));
    }
    let announce = |own: &[u8]| {
        let mut line = Vec::new();
        for (word, file, format) in [
            (b"copy from `".as_slice(), label, own),
            (b" to `", dest, output.unwrap_or(own)),
        ] {
            line.extend([word, file, b"' [", format, b"]"].concat());
        }
        let mut line = bu_quote::shown(&line, std::io::stdout().is_terminal()).into_owned();
        line.push(b'\n');
        bu_sys::stdout().write_all(&line)
    };
    if args.raw() {
        if args.has("verbose") {
            announce(b"binary")?;
        }
        return Ok(rewrite::from_binary(data, label, args, cmd == "strip", dest)?.into());
    }
    let elf = Elf::object(data).map_err(bad)?;
    if elf.sections.is_empty() {
        let text = b"' has no sections";
        return Err(args.report(&[b"error: the input file '", label, text].concat()));
    }
    let own = targets::of(&elf).name.as_bytes();
    if input.is_some_and(|t| t != own && !targets::generic(t, elf.layout)) {
        return Err(bad(crate::FORMAT));
    }
    if let Some(to) = output.and_then(targets::named) {
        if elf.layout.little != to.layout.little {
            let text = b"unable to change endianness of '";
            return Err(args.report(&[&text[..], label, b"'"].concat()));
        }
        let machine = targets::converted(&elf, to);
        let machine = machine.ok_or_else(|| bad("cannot convert between machines"))?;
        // The code, the tables, and the addresses of a linked file are those of its own format.
        let other = to.layout != elf.layout || machine != elf.machine && elf.machine != 0;
        if other && (elf.kind != 1 || !elf.programs.is_empty()) {
            return Err(bad(
                "cannot give a linked file the format of another class or machine",
            ));
        }
    }
    if args.has("binary-architecture") {
        args.report(
            &[
                b"Input file `",
                label,
                b"' ignores binary architecture parameter.",
            ]
            .concat(),
        );
    }
    if args.has("verbose") {
        announce(own)?;
    }
    let notes = |s: &crate::Section| s.name.starts_with(b".gnu.build.attributes");
    if cmd == "objcopy" && args.has("merge-notes") && !elf.sections.iter().any(notes) {
        args.report(&[label, b": Could not find any mergeable note sections"].concat());
    }
    let bytes = rewrite::transform(&elf, args, cmd == "strip", dest)?;
    for item in args.values("dump-section") {
        let (section, out) = pair(item)?;
        let sec = match elf.section(section) {
            Some(s) if s.kind != 8 => s,
            Some(_) => {
                let text = b"]: can't dump section - it has no contents";
                args.report(&[label, b"[", section, text].concat());
                continue;
            }
            None => {
                let text = b": can't dump section '";
                args.report(&[label, text, section, b"' - it does not exist"].concat());
                continue;
            }
        };
        dump(path(out), sec.data)?;
    }
    Ok(bytes)
}

/// Edit one file. The answer is false when a message has already said what went wrong.
fn process(cmd: &str, args: &Args, input: &[u8], dest: &[u8]) -> Result<bool> {
    // Reject FIFOs before opening them, then bind ownership to the actual input.
    let kind = fs::metadata(path(input))?;
    if kind.is_dir() {
        return Err(std::io::ErrorKind::IsADirectory.into());
    }
    if !kind.is_file() {
        return Err(bad("input is not a regular file"));
    }
    let mut source = fs::File::open(path(input))?;
    let meta = source.metadata()?;
    if !meta.is_file() {
        return Err(bad("input is not a regular file"));
    }
    for item in args.values("dump-section") {
        let out = path(pair(item)?.1);
        if same(out, path(input)) || same(out, path(dest)) {
            return Err(bad("dump path is also an object operand"));
        }
    }
    let preserve = args.has("preserve-dates");
    let dates = preserve.then_some(&meta);
    let in_place = (dest == input).then_some(&meta);
    if cmd != "elfedit" && !args.raw() {
        match bu_ar::Archive::detect(source, path(input))? {
            bu_ar::Input::Archive(_) if args.flat() => {
                // Raw binary has no place for the members' names.
                return Err(args.report(&[dest, b": invalid operation"].concat()));
            }
            bu_ar::Input::Archive(archive) => {
                publish(
                    path(dest),
                    |file| {
                        archive.rewrite(file, args.deterministic, preserve, |name, bytes| {
                            let label = [input, b"(", name, b")"].concat();
                            if Elf::object(bytes).is_err() {
                                // A member that is not an object is copied as it is.
                                let text = b": Unable to recognise the format of file: ";
                                let format = crate::FORMAT.as_bytes();
                                args.report(&[&label, &text[..], format].concat());
                                return Ok(bytes.to_vec());
                            }
                            convert(cmd, args, bytes, &label, dest)?.onto(bytes.to_vec())
                        })
                    },
                    dates,
                    in_place,
                    false,
                )?;
                return Ok(true);
            }
            bu_ar::Input::Object(file) => source = file,
        }
    }
    let mut data = Vec::new();
    source.read_to_end(&mut data)?;
    let result = if cmd == "elfedit" {
        header::update(&data, args, input)?
    } else {
        convert(cmd, args, &data, input, dest)?.onto(data)?
    };
    publish(
        path(dest),
        |f| f.write_all(&result),
        dates,
        in_place,
        !args.flat() && runs(&result),
    )?;
    Ok(true)
}

fn help(cmd: &str) -> &'static str {
    match cmd {
        "strip" => include_str!("edit/strip.txt"),
        "objcopy" => include_str!("edit/objcopy.txt"),
        _ => {
            "Usage: elfedit --output-FIELD VALUE FILE...\nSet type, mach, osabi, or abiversion. Restrict matches with --input-FIELD.\n"
        }
    }
}

fn execute(cmd: &str, version: &str, argv: impl Iterator<Item = OsString>) -> Result<()> {
    let args = Args::parse(cmd, argv)?;
    if args.has("help") {
        return bu_sys::stdout().write_all(help(cmd).as_bytes());
    }
    if args.has("version") {
        return bu_diag::print_version(cmd, version);
    }
    if args.has("info") {
        return bu_sys::stdout().write_all(targets::info().as_bytes());
    }
    let files = &args.files;
    if files.is_empty() {
        return Err(bad("missing input file"));
    }
    if (cmd == "objcopy" && files.len() > 2) || (args.has("output") && files.len() > 1) {
        return Err(bad("too many input files"));
    }
    let (inputs, dest) = if cmd == "objcopy" {
        (&files[..1], files.get(1).map(Vec::as_slice))
    } else {
        (&files[..], args.get("output"))
    };
    let mut failure = false;
    for input in inputs {
        if let Err(e) = process(cmd, &args, input, dest.unwrap_or(input)) {
            crate::cli::complain(cmd, OsStr::from_bytes(input), &e);
            failure = true;
        }
    }
    if failure {
        return Err(bad(""));
    }
    Ok(())
}

pub fn run(cmd: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match execute(cmd, version, argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let text = bu_diag::file_error(&e);
            if !text.is_empty() {
                let _ = bu_ar::tell(format!("{cmd}: {text}").as_bytes());
            }
            ExitCode::FAILURE
        }
    }
}

#[test]
fn inplace_strip_preserves_identity_and_dates() {
    let dir = std::env::temp_dir().join(format!("elf-strip-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let target = dir.join("asset.o");
    let import = Args::parse(
        "objcopy",
        ["-Ibinary", "-Oelf64-x86-64"]
            .into_iter()
            .map(OsString::from),
    )
    .unwrap();
    fs::write(
        &target,
        rewrite::from_binary(b"data", b"asset", &import, false, b"").unwrap(),
    )
    .unwrap();
    let file = fs::File::open(&target).unwrap();
    file.set_modified(std::time::UNIX_EPOCH).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o6755))
        .unwrap();
    let old = file.metadata().unwrap();
    let name = target.as_os_str().as_bytes();
    let options = Args::parse("strip", [OsString::from("-p")].into_iter()).unwrap();
    assert!(process("strip", &options, name, name).unwrap());
    let new = target.metadata().unwrap();
    fs::remove_file(&target).unwrap();
    fs::remove_dir(dir).unwrap();
    assert_eq!(
        (new.uid(), new.gid(), new.mode(), new.mtime()),
        (old.uid(), old.gid(), old.mode(), old.mtime())
    );
}
