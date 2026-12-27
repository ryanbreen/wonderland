#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    env, fs,
    io::{self, Read, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: dircolors [OPTION]... [FILE]
Convert color rules to a shell assignment. Read - from standard input.
  -b, --sh, --bourne-shell   Write an assignment and export it
  -c, --csh, --c-shell       Write a setenv command
  -p, --print-database       Show the built-in terminal and file rules
  --print-ls-colors          Display each selected rule in its color
  --help, --version          Show usage or release information
";
const TABLE: &[Spec] = &[
    Spec::new("sh", Some('b'), Arg::Flag),
    Spec::new("bourne-shell", None, Arg::Flag),
    Spec::new("csh", Some('c'), Arg::Flag),
    Spec::new("c-shell", None, Arg::Flag),
    Spec::new("print-database", Some('p'), Arg::Flag),
    Spec::new("print-ls-colors", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// The terminals, kinds of files, and endings of the original, as its output lists them, and
/// the terminals of Breenix.
const DATABASE: &str = include_str!("database");
fn key(s: &str) -> Option<String> {
    Some(
        match s.to_ascii_uppercase().as_str() {
            "NORMAL" | "NORM" => "no",
            "FILE" => "fi",
            "RESET" => "rs",
            "DIR" => "di",
            "LINK" | "SYMLINK" | "LNK" => "ln",
            "FIFO" | "PIPE" => "pi",
            "SOCK" => "so",
            "DOOR" => "do",
            "BLK" | "BLOCK" => "bd",
            "CHR" | "CHAR" => "cd",
            "ORPHAN" => "or",
            "MISSING" => "mi",
            "SETUID" => "su",
            "SETGID" => "sg",
            "CAPABILITY" => "ca",
            "STICKY_OTHER_WRITABLE" => "tw",
            "OTHER_WRITABLE" => "ow",
            "STICKY" => "st",
            "EXEC" => "ex",
            "MULTIHARDLINK" => "mh",
            "LEFT" | "LEFTCODE" => "lc",
            "RIGHT" | "RIGHTCODE" => "rc",
            "END" | "ENDCODE" => "ec",
            _ => return None,
        }
        .into(),
    )
}

type Rule = (Vec<u8>, Vec<u8>);
/// The rules of a table, and a line about each of its lines that is none.
fn rules(input: &[u8], source: &std::ffi::OsStr) -> (Vec<Rule>, Vec<Vec<u8>>) {
    use std::os::unix::ffi::OsStrExt;
    let mut entries = Vec::new();
    let mut wrong = Vec::new();
    let mut active = true;
    let mut in_terms = false;
    // Whether a line about terminals has come.
    let mut chosen = false;
    for (idx, line) in input.split(|&b| b == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        let mut parts = line.splitn(2, u8::is_ascii_whitespace);
        let word = parts.next().unwrap_or_default();
        // A comment can start anywhere after the first word.
        let value = parts
            .next()
            .and_then(|rest| rest.split(|&b| b == b'#').next())
            .map(<[u8]>::trim_ascii)
            .filter(|value| !value.is_empty());
        let place = || format!("{}:{}: ", source.as_bytes().escape_ascii(), idx + 1);
        let Some(value) = value else {
            wrong.push((place() + "invalid line;  missing second token").into());
            continue;
        };
        let upper = word.to_ascii_uppercase();
        if matches!(upper.as_slice(), b"TERM" | b"COLORTERM") {
            let terminal = env::var_os(OsStr::from_bytes(&upper)).unwrap_or_default();
            active = (in_terms && active) || bu_walk::matches(OsStr::from_bytes(value), &terminal);
            (in_terms, chosen) = (true, true);
            continue;
        }
        in_terms = false;
        if !active {
            continue;
        }
        let name = match word.first() {
            Some(b'.') => [b"*".as_slice(), word].concat(),
            Some(b'*') => word.to_vec(),
            _ => match std::str::from_utf8(word).ok().and_then(key) {
                Some(k) => k.into_bytes(),
                None => {
                    // The original takes these three, and does nothing for them. Above the
                    // first terminal it says nothing about any word.
                    let idle: [&[u8]; 3] = [b"COLOR", b"OPTIONS", b"EIGHTBIT"];
                    if chosen && !idle.contains(&&*upper) {
                        let what = place() + "unrecognized keyword ";
                        wrong.push([what.as_bytes(), word].concat());
                    }
                    continue;
                }
            },
        };
        entries.push((name, value.to_vec()));
    }
    (entries, wrong)
}

use std::ffi::OsStr;
fn escape(out: &mut Vec<u8>, input: &[u8]) {
    for &b in input {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
            continue;
        }
        if matches!(b, b':' | b'=') {
            out.push(b'\\');
        }
        out.push(b);
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("dircolors");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args = argv
        .skip(1)
        .map(|arg| if arg == "--c" { "--csh".into() } else { arg })
        .collect::<Vec<_>>();
    let parsed = match bu_opt::getopt_long(TABLE, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    let mut csh = None;
    let mut database = false;
    let mut display = false;
    for opt in parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "print-database" => database = true,
            "print-ls-colors" => display = true,
            n => csh = Some(matches!(n, "csh" | "c-shell")),
        }
    }
    if (database || display) && csh.is_some() || database && display {
        return diag.usage(
            "options to print and generate shell output are mutually exclusive",
            1,
        );
    }
    if let Some(extra) = parsed.operands.get(usize::from(!database)) {
        let extra = bu_quote::locale(extra);
        let reason = if database {
            "\nfile operands cannot be combined with --print-database (-p)"
        } else {
            ""
        };
        return diag.usage(format!("extra operand {extra}{reason}"), 1);
    }
    if database {
        return diag.help(DATABASE, 0);
    }
    let csh = csh.or_else(|| {
        env::var_os("SHELL").filter(|s| !s.is_empty()).map(|s| {
            matches!(
                s.as_encoded_bytes().rsplit(|&b| b == b'/').next(),
                Some(b"csh" | b"tcsh")
            )
        })
    });
    if csh.is_none() && !display {
        return diag.error(
            "no SHELL environment variable, and no shell type option given",
            1,
        );
    }
    let source = parsed.operands.first().copied().unwrap_or_default();
    let input = match parsed.operands.first() {
        None => DATABASE.as_bytes().to_vec(),
        Some(path) => {
            let mut s = Vec::new();
            let name = bu_diag::input_name(path);
            // An open failure names the file; a failed read says so first.
            let result = if *path == "-" {
                Ok(Box::new(io::stdin()) as Box<dyn Read>)
            } else {
                fs::File::open(path).map(|f| Box::new(f) as Box<dyn Read>)
            };
            let mut input = match result {
                Ok(input) => input,
                Err(e) => {
                    return diag.error(format_args!("{name}: {}", bu_diag::file_error(&e)), 1)
                }
            };
            if let Err(e) = input.read_to_end(&mut s) {
                return diag.error(
                    format_args!("{name}: read error: {}", bu_diag::file_error(&e)),
                    1,
                );
            }
            s
        }
    };
    let (entries, wrong) = rules(&input, source);
    if !wrong.is_empty() {
        let lines = wrong
            .iter()
            .flat_map(|line| [b"dircolors: ", &**line, b"\n"]);
        let _ = io::stderr().write_all(&lines.collect::<Vec<_>>().concat());
        return ExitCode::FAILURE;
    }
    if display {
        return diag.finish(
            bu_diag::stdout(|out| {
                for (k, v) in entries {
                    out.write_all(
                        &[b"\x1b[".as_slice(), &v, b"m", &k, b"\t", &v, b"\x1b[0m\n"].concat(),
                    )?
                }
                Ok(())
            }),
            0,
        );
    }
    let mut spec = Vec::new();
    for (k, v) in entries {
        escape(&mut spec, &k);
        spec.push(b'=');
        escape(&mut spec, &v);
        spec.push(b':');
    }
    diag.finish(
        bu_diag::stdout(|out| {
            out.write_all(if csh == Some(true) {
                b"setenv LS_COLORS '"
            } else {
                b"LS_COLORS='"
            })?;
            out.write_all(&spec)?;
            out.write_all(if csh == Some(true) {
                b"'\n"
            } else {
                b"';\nexport LS_COLORS\n"
            })
        }),
        0,
    )
}
