//! man(1), manpath(5), apropos(1), and whatis(1). Only uncompressed pages are
//! read; -f and -k use the index that apropos and whatis search.
#![forbid(unsafe_code)]
mod pager;

use bu_diag::{Diagnostics, FAILURE};
use bu_man::{command, page};
use bu_opt::{Arg, Spec};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: man [OPTION]... [SECTION] PAGE...
Read a page, for example man 5 passwd. Search directories in MANPATH order.
  -a, --all       show each matching page
  -f, --whatis    look up exact names in the index
  -k, --apropos   search names and descriptions by regular expression
  -h, --help      show this guide
  -V, --version   identify this build
Set PAGER to a command and arguments for terminal output.
";
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("whatis", Some('f'), Arg::Flag),
    Spec::new("apropos", Some('k'), Arg::Flag),
    Spec::new("troff", Some('t'), Arg::Flag),
    Spec::new("html", Some('H'), Arg::Optional),
    Spec::new("gxditview", Some('X'), Arg::Optional),
    Spec::new("ditroff", Some('Z'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// mdoc(7) pages open with .Dd, and man(7) pages with .TH. The macro sets share
/// no names, so an mdoc page formatted as man(7) loses most of its text.
fn is_mdoc(page: &[u8]) -> bool {
    page.split(|&b| b == b'\n')
        .filter_map(|line| line.strip_prefix(b"."))
        .find_map(|line| {
            let mut words = line.split(u8::is_ascii_whitespace);
            match words.find(|word| !word.is_empty())? {
                b"TH" | b"SH" => Some(false),
                b"Dd" | b"Dt" | b"Sh" => Some(true),
                _ => None,
            }
        })
        .unwrap_or(false)
}

/// The rest of a `.so` request. roff(7) also takes `'` for the dot, and blanks
/// before and after the name.
fn so_request(line: &[u8]) -> Option<&[u8]> {
    let line = line.strip_prefix(b".").or(line.strip_prefix(b"'"))?;
    let rest = line.trim_ascii_start().strip_prefix(b"so")?;
    (rest.is_empty() || rest[0].is_ascii_whitespace()).then_some(rest)
}

/// Put the pages that `.so` names in place of it. A page that is another name
/// for one, such as umask(1) for builtin(1), holds nothing else.
fn include(root: &Path, file: &Path, page: Vec<u8>) -> Result<Vec<u8>, &'static str> {
    let mut found = false;
    let lines: Vec<_> = page
        .split(|&b| b == b'\n')
        .map(|line| match so_request(line) {
            Some(rest) => {
                found = true;
                [b".so", rest].concat()
            }
            None => line.to_vec(),
        })
        .collect();
    if !found {
        return Ok(page);
    }
    let expander = bu_man::soelim::Expander {
        command: "man",
        root: root.to_owned(),
    };
    let mut out = Vec::new();
    match expander.expand(file.as_os_str(), &lines.join(&b'\n'), &mut out) {
        Ok(()) => Ok(out),
        Err(bu_man::soelim::TooDeep) => Err("too many nested .so requests"),
    }
}

/// Whether a page that is only another name leads to a page. The reference
/// passes over one that does not, as if it were missing.
fn resolves(root: &Path, file: &Path, page: &[u8]) -> io::Result<bool> {
    if page::alias(page).is_none() {
        return Ok(true);
    }
    let Err(name) = page::resolve(file, root)? else {
        return Ok(true);
    };
    let name = name.as_bytes();
    let message = if name == file.as_os_str().as_bytes() {
        [name, b" is self referencing"].concat()
    } else {
        [b"can't resolve ", name].concat()
    };
    command::report("man", &message);
    Ok(false)
}

/// The text of a page, or why there is none to show.
fn format(
    root: &Path,
    file: &Path,
    page: Vec<u8>,
    width: usize,
    ascii: bool,
) -> Result<Vec<u8>, &'static str> {
    let page = include(root, file, page)?;
    if is_mdoc(&page) {
        return Err(
            "this page uses the mdoc(7) macros, which Wonderland's man cannot \
             format; the system's own man, such as /usr/bin/man, can",
        );
    }
    let text = bu_roff::render(&page, width, ascii);
    if text.trim_ascii().is_empty() {
        return Err("this page has no text to show");
    }
    Ok(text)
}

// man(1) exit status and section search order for the numbered sections.
const NO_MATCH: u8 = 16;
const SECTIONS: &[&str] = &["1", "8", "2", "3", "5", "4", "9", "6", "7"];

fn paths() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for mut root in env::split_paths(&env::var_os("MANPATH").unwrap_or_default()) {
        if root.as_os_str().is_empty() {
            root = PathBuf::from("/usr/share/man");
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// Look the queries up as whatis(1) or apropos(1) does, in mandb(8)'s index or
/// the one the image was built with.
fn search(roots: &[PathBuf], queries: &[&OsStr], keyword: bool) -> io::Result<u8> {
    let config = match bu_man::config::Config::load(None) {
        Ok(config) => config,
        Err(line) => {
            let line = String::from_utf8_lossy(&line.0).into_owned();
            return Err(io::Error::other(format!(
                "bad line in the configuration: {line}"
            )));
        }
    };
    let options = bu_man::search::Options {
        summaries: keyword,
        ..Default::default()
    };
    bu_man::search::run("man", &config, roots, queries, &options)
}

fn pages(roots: &[PathBuf], mut names: &[&OsStr], all: bool) -> io::Result<u8> {
    let section = if names.len() > 1
        && names[0].as_bytes().first().is_some_and(u8::is_ascii_digit)
        && names[0].as_bytes().iter().all(u8::is_ascii_alphanumeric)
    {
        let s = names[0].to_str().unwrap();
        names = &names[1..];
        Some(s)
    } else {
        None
    };
    let tty = io::stdout().is_terminal();
    // man(1) MANWIDTH, then terminal width. The section capture reserves
    // the final column to avoid wrapping at the edge of the terminal.
    let width = env::var("MANWIDTH")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|&n| n > 0)
        .or_else(|| {
            tty.then(|| bu_sys::terminal_columns(io::stdout().as_fd()))
                .flatten()
                .filter(|&n| n > 0)
        })
        .unwrap_or(80)
        .saturating_sub(1);
    let ascii = env::var_os("TERM").is_some_and(|v| v == "breenix");
    let sections = if section.is_some() {
        section.as_slice()
    } else {
        SECTIONS
    };
    let mut result = 0;
    for name in names {
        let mut found = false;
        'lookup: for root in roots {
            for &s in sections {
                if name.as_bytes().contains(&b'/') {
                    break 'lookup;
                }
                let mut file = OsString::from(name);
                file.push(".");
                file.push(s);
                let file = root.join(format!("man{s}")).join(file);
                let page = match fs::read(&file) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    other => other?,
                };
                if !resolves(root, &file, &page)? {
                    continue;
                }
                found = true;
                match format(root, &file, page, width.into(), ascii) {
                    Err(reason) => {
                        Diagnostics("man").plain_operand(&file, reason);
                        result = FAILURE;
                    }
                    Ok(data) if tty => pager::display(&data)?,
                    Ok(data) => io::stdout().write_all(&data)?,
                }
                if !all {
                    break 'lookup;
                }
            }
        }
        if !found {
            let mut err = io::stderr().lock();
            err.write_all(b"No manual entry for ")?;
            err.write_all(name.as_bytes())?;
            if let Some(s) = section {
                write!(err, " in section {s}")?;
            }
            writeln!(err)?;
            // As in the reference, a page that could not be formatted counts
            // for more than one that is missing.
            if result != FAILURE {
                result = NO_MATCH;
            }
        }
    }
    Ok(result)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("man");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut all = false;
    let mut index = None;
    for option in parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "all" => all = true,
            "whatis" | "apropos" => {
                let keyword = option.name == "apropos";
                if index.replace(keyword).is_some_and(|prev| prev != keyword) {
                    return diag.usage("-f and -k cannot be combined", 1);
                }
            }
            device => {
                let short = match device {
                    "troff" => 't',
                    "html" => 'H',
                    "gxditview" => 'X',
                    "ditroff" => 'Z',
                    _ => unreachable!(),
                };
                return diag.error(
                    format_args!("-{short}: unsupported output device (terminal output only)"),
                    1,
                );
            }
        }
    }
    if parsed.operands.is_empty() {
        return diag.usage("specify a page or search term", 1);
    }
    let result = match index {
        Some(keyword) => search(&paths(), &parsed.operands, keyword),
        None => pages(&paths(), &parsed.operands, all),
    };
    match result {
        Ok(code) => code.into(),
        // The reader, such as head(1), has enough.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => FAILURE.into(),
        Err(e) => diag.error(e, 1),
    }
}
