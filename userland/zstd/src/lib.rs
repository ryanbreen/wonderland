//! zstd(1), zstdmt(1), unzstd(1), and zstdcat(1). The suites record what
//! zstd 1.5.7 prints. zstd reports under that name for all four commands.
#![forbid(unsafe_code)]
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};

mod behind;
mod bench;
mod convert;
pub mod filter;
mod options;
mod report;
mod train;
use bu_zstd::Dictionary;
use options::{refuse, Format, Mode, Options, Output, Refusal, BRIEF};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run("zstd", env!("CARGO_PKG_VERSION"), argv)
}
pub fn run(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let ready = Options::parse(name, version, argv);
    match ready.and_then(|o| o.map_or(Ok(0), |o| start(name, version, o))) {
        Ok(status) => status.into(),
        Err(e) => {
            let _ = io::stderr().write_all(&e.message);
            if e.usage {
                bu_sys::eprintln!("Usage: {name}{BRIEF}Try '{name} --help' for more information.");
            }
            e.status.into()
        }
    }
}

/// `zstd` from a pipe, for tar, with what ZSTD_CLEVEL and ZSTD_NBTHREADS set. An exit
/// status says that zstd refused them, and has said so.
pub fn compress(input: impl Read, output: impl Write) -> Result<io::Result<()>, u8> {
    let argv = ["zstd"].map(OsString::from);
    match Options::parse("zstd", "", argv.into_iter()) {
        Ok(Some(o)) => Ok(convert::Run::new(&o, None)
            .convert(input, bu_zstd::Plain(output), None, None)
            .map(|_| ())),
        Ok(None) => Err(0),
        Err(e) => {
            let _ = io::stderr().write_all(&e.message);
            Err(e.status)
        }
    }
}

fn start(name: &str, version: &str, mut o: Options) -> Result<u8, Refusal> {
    let mut linked = 0;
    let named = o.files.len();
    let mut files = Vec::new();
    for file in o.files.clone() {
        let link = fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink());
        if link && !o.force && o.mode != Mode::List {
            linked += 1;
            warn(&o, &file, " \n");
        } else if o.recursive && file != "-" && fs::metadata(&file).is_ok_and(|m| m.is_dir()) {
            expand(&o, &file, &mut files)
                .map_err(|e| refuse(1, format!("{name}: {}\n", bu_diag::file_error(&e))))?;
        } else {
            files.push(file);
        }
    }
    if let Some(t) = o.train.take() {
        o.files = files;
        return train::run(&o, &t);
    }
    if files.is_empty() {
        if linked != 0 && linked == named {
            return Ok(1);
        }
        if o.display >= 1 {
            bu_sys::eprintln!(
                "please provide correct input file(s) or non-empty directories -- ignored "
            );
        }
        return Ok(0);
    }
    if let Some(b) = o.bench {
        if o.format != Format::Zstd {
            return Err(refuse(
                1,
                "benchmark mode is only compatible with zstd format \n",
            ));
        }
        let dictionary = dictionary(&o)?.map(|(d, _)| d);
        o.files = files;
        return bench::run(version, &mut o, b, dictionary.as_ref());
    }
    if o.mode == Mode::List {
        if o.display >= 3 {
            bu_sys::eprintln!("{}", bu_diag::version_line(name, version));
        }
        if files.iter().any(|f| f == "-") {
            let mut text =
                "zstd: --list does not support reading from standard input \n".to_owned();
            if !o.named {
                text += "No files given \n";
            }
            return Err(refuse(1, text));
        }
        let files: Vec<&OsStr> = files.iter().map(|f| &**f).collect();
        return report::list(&files, o.display >= 3)
            .map_err(|e| refuse(1, format!("zstd: {}\n", bu_diag::file_error(&e))));
    }
    if files == ["-"] && matches!(o.output, Output::Beside) {
        o.output = Output::Stdout;
    }
    if o.mode == Mode::Test || matches!(o.output, Output::Stdout) {
        o.remove = false;
    }
    let dictionary = dictionary(&o)?;
    o.files.extend_from_slice(&files);
    if o.display >= 3 {
        bu_sys::eprintln!("{}", bu_diag::version_line(name, version));
    }
    let mut run = convert::Run::new(&o, dictionary);
    if let Some(path) = &o.trace {
        run.trace(path, version, &files)?;
    }
    Ok(run.all(&files))
}

/// Where a file will be made that is not there yet: a link can lead to it.
fn landing(name: &Path) -> PathBuf {
    let mut path = name.to_path_buf();
    // Links that change meanwhile could form a circle.
    for _ in 0..40 {
        let Ok(target) = fs::read_link(&path) else {
            break;
        };
        path = path.parent().map(|dir| dir.join(&target)).unwrap_or(target);
    }
    path
}

fn warn(o: &Options, file: &OsStr, end: &str) {
    if o.display >= 2 {
        let text = [
            b"Warning : ",
            file.as_bytes(),
            b" is a symbolic link, ignoring",
            end.as_bytes(),
        ];
        let _ = io::stderr().write_all(&text.concat());
    }
}

/// Add the files under a directory, in the order of their names.
fn expand(o: &Options, dir: &OsStr, files: &mut Vec<OsString>) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path().into_os_string();
        let kind = entry.file_type()?;
        if kind.is_symlink() && !o.force {
            warn(o, &path, "\n");
        } else if kind.is_dir() {
            expand(o, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// The dictionary, and the metadata of the file that it was read from. The
/// name can lead to another file later.
fn dictionary(o: &Options) -> Result<Option<(Dictionary, fs::Metadata)>, Refusal> {
    let Some(path) = o.dictionary.as_ref().or(o.patch_from.as_ref()) else {
        return Ok(None);
    };
    let read = || {
        let mut file = fs::File::open(path)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok((data, file.metadata()?))
    };
    let (data, meta) = read().map_err(|e: io::Error| {
        let reason = format!(": {} \n", bu_diag::file_error(&e));
        let head = b"zstd: error 31 : Stat failed on dictionary file ";
        refuse(31, [head, path.as_bytes(), reason.as_bytes()].concat())
    })?;
    if o.patch_from.is_some() {
        return Ok(Some((Dictionary::plain(data), meta)));
    }
    let bad = |_| {
        let text = b": damaged dictionary\n";
        refuse(1, [b"zstd: ", path.as_bytes(), text].concat())
    };
    let dictionary = Dictionary::new(data).map_err(bad)?;
    Ok(Some((dictionary, meta)))
}
