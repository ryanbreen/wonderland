use super::*;
use bu_opt::{
    Arg::{Flag, Optional, Required},
    Spec,
};
use std::ffi::OsString;
use std::process::ExitCode;

const OPTIONS: &[Spec] = &[
    Spec::new("help", None, Flag),
    Spec::new("version", None, Flag),
    Spec::new("fatal-warnings", Some('E'), Flag),
    Spec::new("interactive", Some('i'), Flag),
    Spec::short_only("interactive-old", 'e'),
    Spec::new("prefix-builtins", Some('P'), Flag),
    Spec::new("quiet", Some('Q'), Flag),
    Spec::new("silent", None, Flag),
    Spec::new("warn-macro-sequence", None, Optional),
    Spec::new("define", Some('D'), Required),
    Spec::new("undefine", Some('U'), Required),
    Spec::new("include", Some('I'), Required),
    Spec::new("synclines", Some('s'), Flag),
    Spec::new("gnu", Some('g'), Flag),
    Spec::new("trace", Some('t'), Required),
    Spec::new("traditional", Some('G'), Flag),
    Spec::new("hashsize", Some('H'), Required),
    Spec::new("nesting-limit", Some('L'), Required),
    Spec::new("diversions", None, Required),
    Spec::short_value("N", 'N'),
    Spec::short_value("B", 'B'),
    Spec::short_value("S", 'S'),
    Spec::short_value("T", 'T'),
    Spec::new("freeze-state", Some('F'), Required),
    Spec::new("reload-state", Some('R'), Required),
    Spec::new("debug", Some('d'), Optional),
    Spec::new("debugfile", None, Optional),
    Spec::new("arglength", Some('l'), Required),
    Spec::new("error-output", Some('o'), Required),
];
const HELP: &str = "Usage: m4 [OPTION]... [FILE]...
Expand macros in each FILE, or in standard input for - or no FILE.
  -D, --define=NAME[=TEXT]    Define a macro before reading the next file
  -U, --undefine=NAME         Remove a definition
  -I, --include=DIR           Search DIR too for the files that macros name
  -P, --prefix-builtins       Put builtins in the m4_ namespace
  -g, --gnu                   Enable GNU extensions, which is the default
  -G, --traditional           Keep to the traditional builtins
  -Q, --quiet, --silent       Leave out warnings about builtins
  -E, --fatal-warnings        Fail after a warning, or if doubled, end there
  -i, --interactive           Ignore interrupts
  -s, --synclines             Write #line directives
  -L, --nesting-limit=N       End when calls nest deeper than N, 0 for no limit
  -F, --freeze-state=FILE     Save the definitions in FILE at the end
  -R, --reload-state=FILE     Load the definitions that -F saved in FILE
  -t, --trace=NAME            Trace the calls of NAME
  -d, --debug[=FLAGS]         Choose what traces and debug output show
  -l, --arglength=N           Cut the text in traces to N bytes
      --debugfile=FILE        Write debug and trace output to FILE
      --warn-macro-sequence[=REGEXP]
                              Warn about definitions that match REGEXP
      --help                  Show this help
      --version               Show the version
See the manual page for the debug flags and the remaining options.
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args = argv.skip(1).collect::<Vec<_>>();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            let _ = writeln!(io::stderr(), "m4: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

fn cannot_open(name: &[u8], e: &io::Error) -> Result<u8> {
    let why = bu_diag::file_error(e);
    io::stderr().write_all(&[b"m4: cannot open ", name, b": ", why.as_bytes(), b"\n"].concat())?;
    Ok(1)
}

fn run(mut args: &[OsString]) -> Result<u8> {
    // Read through the next operand only. Preserve the position of options
    // that change the macro environment between input files.
    let mut actions = Vec::new();
    let (mut prefix, mut traditional, mut files) = (false, false, false);
    while !args.is_empty() {
        let parsed = match bu_opt::parse_native(OPTIONS, args, true, |_| false) {
            Ok(v) => v,
            Err(msg) => {
                io::stderr().write_all(
                    &[
                        b"m4: ",
                        msg.as_bytes(),
                        b"\nTry `m4 --help' for more information.\n",
                    ]
                    .concat(),
                )?;
                return Ok(1);
            }
        };
        let consumed = args.len() - parsed.operands.len();
        let end = consumed != 0
            && args[consumed - 1] == "--"
            && !parsed.options.last().is_some_and(|o| {
                o.value
                    .is_some_and(|v| std::ptr::eq(v, args[consumed - 1].as_os_str()))
            });
        for opt in parsed.options {
            match opt.name {
                "help" => {
                    bu_diag::stdout(|out| out.write_all(HELP.as_bytes()))?;
                    return Ok(0);
                }
                "version" => {
                    bu_diag::print_version("m4", env!("CARGO_PKG_VERSION"))?;
                    return Ok(0);
                }
                "prefix-builtins" => prefix = true,
                "gnu" => traditional = false,
                "traditional" => traditional = true,
                _ => actions.push((opt.name, opt.value.map(OsStr::as_bytes))),
            }
        }
        args = &args[consumed..];
        if args.is_empty() {
            break;
        }
        files = true;
        let count = if end { args.len() } else { 1 };
        for path in &args[..count] {
            actions.push(("file", Some(path.as_bytes())))
        }
        args = &args[count..];
    }
    if !files {
        actions.push(("file", Some(b"-")))
    }
    let mut m = Processor::new(
        io::BufWriter::new(bu_diag::FilterOutput),
        prefix,
        traditional,
    );
    let (mut frozen, mut reload) = (None, None);
    for &(name, value) in &actions {
        let val = value.unwrap_or_default();
        // Like the reference, take what is not a number as 0.
        let num = || usize::try_from(leading_int(val.trim_ascii_start()).0).unwrap_or(0);
        let note = |text: &str| writeln!(io::stderr(), "m4: warning: {text}");
        match name {
            "freeze-state" => frozen = Some(val),
            "reload-state" => reload = Some(val),
            "warn-macro-sequence" => {
                let pat = value.unwrap_or(br"\$\({[^}]*}\|[0-9][0-9]+\)");
                m.sequence = if pat.is_empty() {
                    None
                } else {
                    Some(strings::compile(pat).map_err(io::Error::other)?)
                };
            }
            "quiet" | "silent" => m.quiet = true,
            "fatal-warnings" => m.fatal = m.fatal.saturating_add(1),
            "include" => m.dirs.push(OsStr::from_bytes(val).into()),
            "nesting-limit" => {
                m.limit = num();
                if m.limit == 0 {
                    m.limit = usize::MAX
                }
            }
            "arglength" => m.arglen = num(),
            "debug" => {
                if matches!(val.first(), Some(b'+' | b'-')) || !m.set_flags(val) {
                    let line = [b"m4: bad debug flags: `", val, b"'\n"].concat();
                    io::stderr().write_all(&line)?;
                }
            }
            "error-output" => m.set_debug(val)?,
            "hashsize" => {
                m.defs
                    .try_reserve(num().min(1 << 20))
                    .map_err(io::Error::other)?;
            }
            "interactive" | "interactive-old" => {
                if name == "interactive-old" {
                    note("`m4 -e' is deprecated, use `-i' instead")?;
                }
                use bu_sys::signal::{sigaction, Sigaction, SIGINT};
                sigaction(SIGINT, Some(&Sigaction::ignore()), None)?;
            }
            "diversions" => note("`m4 --diversions' is deprecated")?,
            "N" => note("`m4 -N' is deprecated")?,
            "B" | "S" | "T" => note(&format!("`m4 -{name}' may be removed in a future release"))?,
            _ => (),
        }
    }
    if !traditional {
        if let Some(paths) = std::env::var_os("M4PATH") {
            m.dirs.extend(std::env::split_paths(&paths))
        }
    }
    if let Some(name) = reload {
        let data = match m.file(name) {
            Ok((_, data)) => data,
            Err(e) => return cannot_open(name, &e),
        };
        if let Err(err) = m.load(name, &data) {
            writeln!(io::stderr(), "m4:{}", bu_diag::file_error(&err))?;
            return Ok(if err.kind() == io::ErrorKind::Unsupported {
                63
            } else {
                1
            });
        }
    }
    for (name, value) in actions {
        if m.exit {
            break;
        }
        let val = value.unwrap_or_default();
        match name {
            "define" => {
                let mut parts = val.splitn(2, |&b| b == b'=');
                m.define(
                    parts.next().unwrap(),
                    Definition::Text(parts.next().unwrap_or_default().into()),
                    false,
                )
            }
            "undefine" => {
                m.defs.remove(val);
            }
            "trace" => {
                m.trace.insert(val.to_vec());
            }
            "debugfile" if value == Some(b"") => m.debug = Box::new(io::sink()),
            "debugfile" => m.set_debug(val)?,
            "synclines" => m.sync = true,
            "file" => {
                let result = if val == b"-" {
                    match bu_sys::stdin() {
                        Ok(input) => m.stream(b"stdin", input),
                        Err(_) => {
                            m.unreadable_stdin()?;
                            continue;
                        }
                    }
                } else {
                    match m.open(val) {
                        Ok((name, reader)) => m.stream(&name, reader),
                        Err(e) => {
                            m.file_error(val, e)?;
                            continue;
                        }
                    }
                };
                if let Err(err) = result {
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        return Ok(1);
                    }
                    if bu_diag::is_write_error(&err) {
                        return Err(err);
                    }
                    m.diagnostic(bu_diag::file_error(&err).as_bytes())?;
                    m.exit = true;
                }
            }
            _ => (),
        }
    }
    while !m.exit && !m.wrap.is_empty() {
        m.wrapped()?;
    }
    if let Some(path) = frozen {
        let mut file = match std::fs::File::create(OsStr::from_bytes(path)) {
            Ok(file) => io::BufWriter::new(file),
            Err(e) => {
                m.out.flush()?;
                return cannot_open(&[b"`", path, b"'"].concat(), &e);
            }
        };
        m.freeze(&mut file)?;
        file.flush()?;
    } else {
        // A macro or an error that stops m4 leaves diverted text behind.
        if !m.exit {
            m.dest = 0;
            m.drain()?;
        }
    }
    m.out.flush()?;
    Ok(m.status)
}
