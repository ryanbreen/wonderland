#![forbid(unsafe_code)]
mod charmap;
mod collate;
mod ctype;
mod fields;
mod iso;
mod lexer;
mod report;
mod source;
mod store;
mod table;

use bu_locale::charset::{self, Charset};
use bu_nls::format::{Category, CATEGORIES};
use bu_opt::{Arg, Parsed, Spec};
use charmap::{Charmap, Repertoire};
use report::Report;
use source::{Context, Fatal, Source};
use std::cell::RefCell;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const OPTIONS: &[Spec] = &[
    Spec::new("inputfile", Some('i'), Arg::Required),
    Spec::new("charmap", Some('f'), Arg::Required),
    Spec::new("repertoire-map", Some('u'), Arg::Required),
    Spec::new("alias-file", Some('A'), Arg::Required),
    Spec::new("force", Some('c'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("prefix", None, Arg::Required),
    Spec::new("warnings", None, Arg::Required),
    Spec::new("no-warnings", None, Arg::Required),
    Spec::new("posix", None, Arg::Flag),
    Spec::new("quiet", None, Arg::Flag),
    Spec::new("big-endian", None, Arg::Flag),
    Spec::new("little-endian", None, Arg::Flag),
    Spec::new("no-hard-links", None, Arg::Flag),
    Spec::new("no-archive", None, Arg::Flag),
    Spec::new("replace", None, Arg::Flag),
    Spec::new("add-to-archive", None, Arg::Flag),
    Spec::new("delete-from-archive", None, Arg::Flag),
    Spec::new("list-archive", None, Arg::Flag),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const USAGE: &str = "Usage: localedef [OPTION ...] NAME
       localedef [OPTION ...] --add-to-archive | --delete-from-archive NAME ...
       localedef [OPTION ...] --list-archive [FILE]
";
const HELP: &str = "Usage: localedef [OPTION ...] NAME
       localedef [OPTION ...] --add-to-archive | --delete-from-archive NAME ...
       localedef [OPTION ...] --list-archive [FILE]
Compile a locale. NAME is a directory when it has a slash, and else a locale
to add to the archive of the system.
  -i, --inputfile=FILE       locale source (default standard input)
  -f, --charmap=MAP          character map (default ANSI_X3.4-1968)
  -u, --repertoire-map=FILE  code points of symbolic names
  -A, --alias-file=FILE      other names for the locale in the archive
  -c, --force                write the locale even if the source has errors
  -v, --verbose              say more
      --posix                the same as --verbose
      --quiet                do not write warnings, or errors without a line
      --warnings=LIST, --no-warnings=LIST  want or drop ascii and intcurrsym
      --big-endian, --little-endian        choose the order of bytes
      --no-archive           write a directory of the system, not the archive
      --no-hard-links        do not link files that are the same
      --prefix=DIR           the root of the system to write
      --add-to-archive       add compiled directories
      --delete-from-archive  remove locales
      --list-archive         write the names, and all files with --verbose
      --replace              replace a locale that is in the archive
  -?, --help                 describe the options
      --usage                show the synopsis
  -V, --version              print the release
Sources, character maps, and repertoire maps are in the directories locales,
charmaps, and repertoiremaps of I18NPATH and of /usr/share/i18n.
";

/// The status when no locale was written.
const FAILED: u8 = 4;

/// The files of a locale.
type Compiled = Vec<(Category, Vec<u8>)>;

struct Options<'a> {
    parsed: &'a Parsed<'a>,
    big: bool,
    ascii: bool,
    currencies: bool,
}

impl<'a> Options<'a> {
    fn new(parsed: &'a Parsed<'a>) -> Self {
        let mut options = Self {
            parsed,
            big: cfg!(target_endian = "big"),
            ascii: true,
            currencies: true,
        };
        for option in &parsed.options {
            match option.name {
                "big-endian" => options.big = true,
                "little-endian" => options.big = false,
                "warnings" | "no-warnings" => {
                    let on = option.name == "warnings";
                    let list = option.value.unwrap_or_default().as_bytes();
                    for name in list.split(|&b| b == b',') {
                        match name {
                            b"ascii" => options.ascii = on,
                            b"intcurrsym" => options.currencies = on,
                            // Any other name is ignored, as in the reference.
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        options
    }
    fn has(&self, name: &str) -> bool {
        self.parsed.options.iter().any(|o| o.name == name)
    }
    fn value(&self, name: &str) -> Option<&'a OsStr> {
        self.parsed.options.iter().rfind(|o| o.name == name)?.value
    }
    /// The directory of the locales of the system.
    fn root(&self) -> PathBuf {
        match self.value("prefix") {
            Some(prefix) => {
                let mut path = OsString::from(prefix);
                path.push(bu_nls::find::SYSTEM);
                path.into()
            }
            None => bu_nls::find::SYSTEM.into(),
        }
    }
}

/// Read a character map or a repertoire map, which may be compressed. A suffix
/// that the name lacked is not in the path.
fn map(name: &[u8], kind: &str) -> io::Result<(PathBuf, Vec<u8>)> {
    let packed = [name, b".gz"].concat();
    let (path, data) = match source::find(name, kind) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let (path, data) = source::find(&packed, kind).or(Err(e))?;
            (path.with_extension(""), data)
        }
        result => result?,
    };
    if !data.starts_with(b"\x1f\x8b") {
        return Ok((path, data));
    }
    let mut out = Vec::new();
    let mut work = bu_flate::Work::limited(source::MAX_BYTES);
    bu_flate::decode(&mut &data[..], &mut out, bu_flate::Format::Gzip, &mut work)?;
    Ok((path, out))
}

fn charmap(name: &[u8], report: &Report) -> Charmap {
    let e = match map(name, "charmaps") {
        Ok((path, data)) => {
            return Charmap::parse(&path, &data, report);
        }
        Err(e) => e,
    };
    let known = std::str::from_utf8(name).ok().and_then(Charset::parse);
    if let Some(charset) = known.filter(|set| charset::fits_locale(set.name())) {
        return Charmap::builtin(charset);
    }
    report.error(
        [
            b"character map file `",
            name,
            b"' not found: ",
            bu_diag::file_error(&e).as_bytes(),
        ]
        .concat(),
    );
    Charmap::builtin(Charset::Ascii)
}

/// Compile a source for a character map.
fn compile(options: &Options<'_>, report: &Report) -> Result<(Vec<u8>, Compiled), Fatal> {
    let name = options
        .value("charmap")
        .map_or(&b"ANSI_X3.4-1968"[..], OsStr::as_bytes);
    let charmap = charmap(name, report);
    if options.ascii && !charmap.is_ascii_compatible() {
        report.warning(
            [
                b"character map `",
                &charmap.name[..],
                b"' is not ASCII compatible, locale not ISO C compliant [--no-warnings=ascii]",
            ]
            .concat(),
        );
    }
    // The reference says nothing of a repertoire map that is not there.
    let repertoire = options
        .value("repertoire-map")
        .and_then(|name| map(name.as_bytes(), "repertoiremaps").ok())
        .map(|(path, data)| Repertoire::parse(path.as_os_str().as_bytes(), &data, report))
        .unwrap_or_default();
    let context = Context {
        charmap: &charmap,
        repertoire: &repertoire,
        report,
        translits: RefCell::default(),
    };
    let (file, data) = match options.value("inputfile") {
        Some(file) if file != "-" => context.open(file.as_bytes())?,
        _ => {
            let input = bu_io::stdin().and_then(source::read);
            let data = input.map_err(|e| {
                report.fatal(format!(
                    "cannot read standard input: {}",
                    bu_diag::file_error(&e)
                ));
                Fatal
            })?;
            (b"<stdin>".to_vec(), data)
        }
    };
    let mut source = Source::read(&context, &file, &data)?;
    let mut compiled = Vec::new();
    for (at, category) in CATEGORIES.into_iter().enumerate() {
        if !source.defined[at] {
            report.warning(format!(
                "No definition for {} category found",
                category.name
            ));
        }
        let data = match category.name {
            "LC_CTYPE" => {
                source.ctype.complete(&context);
                source.ctype.encode(&context, category, options.big)
            }
            "LC_COLLATE" => {
                source.collate.complete(report);
                source.collate.encode(&context, category, options.big)
            }
            _ if source.defined[at] => {
                source.fields[at].encode(&context, category, options.currencies, options.big)
            }
            // What the C locale says stands for a category that is not there.
            _ => {
                let quiet = Report::silent();
                let context = context.with(&quiet);
                source.fields[at].encode(&context, category, false, options.big)
            }
        };
        compiled.push((category, data));
    }
    Ok((charmap.name, compiled))
}

fn execute(parsed: &Parsed<'_>) -> u8 {
    let options = Options::new(parsed);
    let archive = options.root().join(bu_nls::archive::NAME);
    if options.has("list-archive") {
        let file = match parsed.operands.first() {
            Some(name) => Path::new(name),
            // A system without an archive has no names to list.
            None if !archive.exists() => return 0,
            None => &archive,
        };
        return store::list(file, options.has("verbose"), options.big);
    }
    if options.has("delete-from-archive") {
        return store::delete(&archive, &parsed.operands, options.big);
    }
    if options.has("add-to-archive") {
        return store::add_directories(
            &archive,
            &parsed.operands,
            options.has("replace"),
            options.has("quiet"),
            options.big,
            options.value("alias-file"),
        );
    }
    let [output] = parsed.operands[..] else {
        store::say(b"Try `localedef --help' or `localedef --usage' for more information.");
        return FAILED;
    };
    let report = Report {
        quiet: options.has("quiet"),
        verbose: options.has("verbose") || options.has("posix"),
        ..Report::default()
    };
    let Ok((codeset, compiled)) = compile(&options, &report) else {
        return FAILED;
    };
    if report.errors.get() != 0 && !options.has("force") {
        report.fatal("no output file produced because errors were issued");
        return FAILED;
    }
    let status = u8::from(report.errors.get() + report.warnings.get() != 0);
    let is_path = output.as_bytes().contains(&b'/');
    if is_path || options.has("no-archive") {
        let dir = if is_path {
            PathBuf::from(output)
        } else {
            options.root().join(bu_nls::find::normalized(output))
        };
        if let Err(e) = store::write(&dir, &compiled, !options.has("no-hard-links")) {
            report.fatal(
                [
                    b"cannot write output files to `",
                    dir.as_os_str().as_bytes(),
                    b"': ",
                    bu_diag::file_error(&e).as_bytes(),
                ]
                .concat(),
            );
            return FAILED;
        }
        return status;
    }
    let added = store::add(
        &archive,
        output.as_bytes(),
        &codeset,
        compiled,
        options.has("replace"),
        options.big,
        options.value("alias-file"),
    );
    if added == 0 {
        status
    } else {
        added
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("localedef");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, FAILED);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return locale::option_error("localedef", &e, FAILED),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "usage" => return diag.help(USAGE, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    execute(&parsed).into()
}
