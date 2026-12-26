#![forbid(unsafe_code)]
mod convert;
mod file;
mod info;
#[cfg(test)]
mod tests;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use convert::{Break, Encoding, High, How, PAGES};
use file::Session;
use info::Columns;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("allow-chown", None, Arg::Flag),
    Spec::new("no-allow-chown", None, Arg::Flag),
    Spec::short_only("7bit", '7'),
    Spec::new("keep-bom", Some('b'), Arg::Flag),
    Spec::new("convmode", Some('c'), Arg::Required),
    Spec::new("add-eol", Some('e'), Arg::Flag),
    Spec::new("no-add-eol", None, Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("info", Some('i'), Arg::Optional),
    Spec::new("keepdate", Some('k'), Arg::Flag),
    Spec::new("license", Some('L'), Arg::Flag),
    Spec::new("newline", Some('l'), Arg::Flag),
    Spec::new("add-bom", Some('m'), Arg::Flag),
    Spec::new("newfile", Some('n'), Arg::Flag),
    Spec::new("to-stdout", Some('O'), Arg::Flag),
    Spec::new("oldfile", Some('o'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("remove-bom", Some('r'), Arg::Flag),
    Spec::new("safe", Some('s'), Arg::Flag),
    Spec::new("keep-utf16", Some('u'), Arg::Flag),
    Spec::new("assume-utf16le", None, Arg::Flag),
    Spec::new("assume-utf16be", None, Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("follow-symlink", Some('F'), Arg::Flag),
    Spec::new("replace-symlink", Some('R'), Arg::Flag),
    Spec::new("skip-symlink", Some('S'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    Skip,
    Follow,
    Replace,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd)]
enum Level {
    Quiet,
    Normal,
    Verbose,
}

#[derive(Clone, Copy)]
struct Mode {
    how: How,
    level: Level,
    links: Links,
    keep_date: bool,
    to_stdout: bool,
    allow_chown: bool,
    info: Option<Columns>,
}

struct Job<'a> {
    from: &'a Path,
    /// The new file, or none for a file converted in place.
    to: Option<&'a Path>,
    mode: Mode,
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args("dos2unix", env!("CARGO_PKG_VERSION"), argv)
}

fn help(name: &str) -> String {
    let (from, to) = match name {
        "unix2dos" => ("LF", "CRLF"),
        "mac2unix" => ("CR", "LF"),
        "unix2mac" => ("LF", "CR"),
        _ => ("CRLF", "LF"),
    };
    format!(
        "Usage: {name} [OPTION]... [FILE]... [-n INPUT OUTPUT]...
Convert the line breaks of files in place from {from} to {to}, or act as a filter.

      --allow-chown      convert although the owner of the file changes
      --no-allow-chown   leave a file whose owner would change (default)
  -ascii                 convert line breaks only (default)
  -iso                   convert between code page 437 and ISO-8859-1 as well
  -1252, -437, -850, -860, -863, -865
                         the same with this code page
  -7                     turn each byte from 128 on into a space
  -b, --keep-bom         keep a byte order mark
  -c, --convmode MODE    ascii, 7bit, iso, or mac (line breaks of CR)
  -e, --add-eol          end the last line with a line break
      --no-add-eol       leave the last line as it is (default)
  -f, --force            convert binary files too
  -i, --info[=FLAGS]     print the line breaks, mark, and kind of each file:
                         any of d, u, m, b, t, e, c, h, p, and 0
  -k, --keepdate         keep the times of the file
  -l, --newline          write two line breaks for each one converted
  -m, --add-bom          add a byte order mark
  -n, --newfile          read and write files in pairs
  -O, --to-stdout        write to standard output
  -o, --oldfile          convert in place (default)
  -q, --quiet            print no messages
  -r, --remove-bom       remove a byte order mark
  -s, --safe             skip binary files (default)
  -u, --keep-utf16       write UTF-16 as UTF-16
  -ul, --assume-utf16le  read a file without a mark as UTF-16LE
  -ub, --assume-utf16be  read a file without a mark as UTF-16BE
  -v, --verbose          count the line breaks converted
  -F, --follow-symlink   convert the file that a symbolic link names
  -R, --replace-symlink  replace a symbolic link by the converted file
  -S, --skip-symlink     leave symbolic links alone (default)
  -L, --license          print the license
  -h, --help             print this help
  -V, --version          print the version
"
    )
}

/// The options of several letters after one dash, which are no groups.
fn word(arg: &OsStr) -> Option<&'static str> {
    Some(match arg.to_str()? {
        "-ascii" => "ascii",
        "-iso" => "iso",
        "-ul" => "assume-utf16le",
        "-ub" => "assume-utf16be",
        _ => return None,
    })
}

fn page(name: &str) -> Option<High> {
    let at = PAGES.iter().position(|known| *known == name)?;
    Some(High::Page(at))
}

pub fn run_with_args(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut argv = argv;
    let called = argv.next().unwrap_or_default();
    let args = argv.collect::<Vec<_>>();
    let to_dos = name == "unix2dos";
    // Each program has a second name, with which it starts as with `-c mac`.
    let mac = if to_dos { "unix2mac" } else { "mac2unix" };
    let is_mac = Path::new(&called).file_name() == Some(OsStr::new(mac));
    let name = if is_mac { mac } else { name };
    let d = Diagnostics(name);
    let (from, to) = match (to_dos, is_mac) {
        (true, false) => (Break::Unix, Break::Dos),
        (true, true) => (Break::Unix, Break::Mac),
        (false, false) => (Break::Dos, Break::Unix),
        (false, true) => (Break::Mac, Break::Unix),
    };
    let mut mode = Mode {
        how: How {
            from,
            to,
            force: false,
            keep_mark: to_dos,
            add_mark: false,
            double: false,
            add_eol: false,
            keep_wide: false,
            assume: None,
            high: High::Keep,
        },
        level: Level::Normal,
        links: Links::Skip,
        keep_date: false,
        to_stdout: false,
        allow_chown: false,
        info: None,
    };
    let mut pair = false;
    // Snapshot the flags for each conversion, but validate all pairs before writing.
    let mut jobs = Vec::new();
    let mut pending: Option<&Path> = None;
    let mut literal = false;
    let no_target = |from: &Path| {
        let mut reason = OsString::from("target of file ");
        reason.push(from);
        reason.push(" not specified in new-file mode");
        let reason = bu_diag::option_value(&reason).to_string();
        d.error(reason, 1)
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if literal || !arg.as_encoded_bytes().starts_with(b"-") {
            let path = Path::new(arg);
            if let Some(from) = pending.take() {
                let to = Some(path);
                jobs.push(Job { from, to, mode });
            } else if pair {
                pending = Some(path);
            } else {
                let to = None;
                jobs.push(Job {
                    from: path,
                    to,
                    mode,
                });
            }
            continue;
        }
        if arg == "-" {
            return d.usage(
                "invalid option '-': standard input is read when no file is named",
                1,
            );
        }
        let mut options = Vec::new();
        let digits = arg.to_str().and_then(|arg| page(&arg[1..]));
        if let Some(page) = digits {
            mode.how.high = page;
        } else if let Some(word) = word(arg) {
            options.push((word, None));
        } else if arg == "-c" || arg == "--convmode" {
            let Some(value) = rest.next() else {
                return d.error(
                    format_args!("option '{}' requires an argument", arg.display()),
                    1,
                );
            };
            options.push(("convmode", Some(value.as_os_str())));
        } else {
            match bu_opt::parse(OPT, std::slice::from_ref(arg), false) {
                Ok(parsed) => options.extend(parsed.options.iter().map(|o| (o.name, o.value))),
                Err(e) => return d.usage(e, 1),
            }
        }
        for (option, value) in options {
            if let (Some(from), "oldfile" | "newfile") = (pending, option) {
                return no_target(from);
            }
            let option = match (option, value) {
                ("convmode", Some(value)) => match value.to_ascii_lowercase().to_str() {
                    Some("ascii") => "ascii",
                    Some("7bit") => "7bit",
                    Some("iso") => "iso",
                    Some("mac") => "mac",
                    _ => {
                        let value = bu_diag::option_value(value);
                        return d
                            .error(format_args!("invalid {value} conversion mode specified"), 1);
                    }
                },
                (option, _) => option,
            };
            match option {
                "allow-chown" => mode.allow_chown = true,
                "no-allow-chown" => mode.allow_chown = false,
                "ascii" => mode.how.high = High::Keep,
                "7bit" => mode.how.high = High::Space,
                // A system without a code page of its own has page 0, and 437 stands in.
                "iso" => {
                    mode.how.high = page("437").unwrap_or(High::Keep);
                    if mode.level >= Level::Normal {
                        d.error("active code page: 0", 0);
                    }
                }
                "mac" if to_dos => mode.how.to = Break::Mac,
                "mac" => mode.how.from = Break::Mac,
                "keep-bom" => mode.how.keep_mark = true,
                "remove-bom" => {
                    mode.how.keep_mark = false;
                    mode.how.add_mark = false;
                }
                "add-bom" => mode.how.add_mark = true,
                "add-eol" => mode.how.add_eol = true,
                "no-add-eol" => mode.how.add_eol = false,
                "force" => mode.how.force = true,
                "safe" => mode.how.force = false,
                "help" => return d.report_help(&help(name), 0),
                "license" => return d.report_help("MIT OR Apache-2.0\n", 0),
                "version" => return d.report_version(version, 0),
                "info" => {
                    let columns = mode.info.get_or_insert_default();
                    let flags = value.unwrap_or_default();
                    if let Err(flag) = columns.add(flags.as_encoded_bytes()) {
                        let flag = flag.escape_ascii();
                        return d.error(
                            format_args!("wrong flag '{flag}' for option -i or --info"),
                            1,
                        );
                    }
                }
                "keepdate" => mode.keep_date = true,
                "newline" => mode.how.double = true,
                "newfile" => pair = true,
                "oldfile" => pair = false,
                "to-stdout" => {
                    mode.to_stdout = true;
                    pair = false;
                }
                "quiet" => mode.level = Level::Quiet,
                "verbose" => mode.level = Level::Verbose,
                "keep-utf16" => mode.how.keep_wide = true,
                "assume-utf16le" => mode.how.assume = Some(Encoding::Utf16Le),
                "assume-utf16be" => mode.how.assume = Some(Encoding::Utf16Be),
                "follow-symlink" => mode.links = Links::Follow,
                "replace-symlink" => mode.links = Links::Replace,
                "skip-symlink" => mode.links = Links::Skip,
                _ => unreachable!(),
            }
        }
    }
    if let Some(from) = pending {
        return no_target(from);
    }
    if pair && jobs.is_empty() {
        return d.error("no file specified in new-file mode", 1);
    }
    let mut session = Session::new(name);
    if jobs.is_empty() {
        return session.filter(&mode).into();
    }
    for job in &jobs {
        session.run(job);
    }
    session.status().into()
}
