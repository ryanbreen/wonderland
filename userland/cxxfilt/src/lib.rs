#![forbid(unsafe_code)]
use bu_demangle::{Options, Style};
use bu_elf::cli;
use bu_opt::{
    Arg::{Flag, Required},
    Spec,
};
use std::{
    ffi::OsString,
    io::{self, BufRead, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::ExitCode,
};

const TABLE: &[Spec] = &[
    Spec::new("strip-underscore", Some('_'), Flag),
    Spec::new("no-strip-underscore", Some('n'), Flag),
    Spec::new("no-params", Some('p'), Flag),
    Spec::new("types", Some('t'), Flag),
    Spec::new("no-verbose", Some('i'), Flag),
    Spec::new("no-recurse-limit", Some('r'), Flag),
    Spec::new("no-recursion-limit", None, Flag),
    Spec::new("recurse-limit", Some('R'), Flag),
    Spec::new("recursion-limit", None, Flag),
    Spec::new("format", Some('s'), Required),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", Some('h'), Flag),
];
const HELP: &str = "Usage: c++filt [-_nptirR] [-s none|auto|gnu-v3|rust] [NAME ...]
Decode the names of C++ and Rust, or filter standard input when no names are supplied.
An operand @FILE is replaced with the words in FILE.
  -_  drop a leading underscore before decoding
  -n  use the name as given
  -p  omit parameter types
  -t  decode type names too
  -i  abbreviate standard types
  -r  allow deeper nesting
  -R  use the usual depth limit";

fn filter(mut input: impl BufRead, out: &mut impl Write, opts: &Options) -> io::Result<()> {
    let mut word = vec![];
    loop {
        // Whoever waits for these names sees them before the next ones are read.
        out.flush()?;
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        let mut rest = chunk;
        while !rest.is_empty() {
            let end = rest
                .iter()
                .position(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'.' | b'$'));
            let (name, more) = rest.split_at(end.unwrap_or(rest.len()));
            word.extend(name);
            rest = more;
            if let Some((&byte, more)) = rest.split_first() {
                rest = more;
                if !word.is_empty() {
                    out.write_all(&opts.decode(&word))?;
                    word.clear()
                }
                out.write_all(&[byte])?;
            }
        }
        let count = chunk.len();
        input.consume(count);
    }
    out.write_all(&opts.decode(&word))
}

fn run(name: &str, args: &[OsString], out: &mut impl Write) -> io::Result<ExitCode> {
    let parsed = match bu_opt::getopt_native(TABLE, args) {
        Ok(value) => value,
        Err(e) => {
            bu_sys::messages()
                .lock()
                .write_all(&[name.as_bytes(), b": ", e.as_bytes(), b"\n"].concat())?;
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut options = Options::default();
    for opt in parsed.options {
        match opt.name {
            "strip-underscore" => options.strip = true,
            "no-strip-underscore" => options.strip = false,
            "no-params" => options.params = false,
            "types" => options.types = true,
            "no-verbose" => options.verbose = false,
            "no-recurse-limit" | "no-recursion-limit" => options.extended = true,
            "recurse-limit" | "recursion-limit" => options.extended = false,
            "format" => {
                let style = opt.value.unwrap_or_default().as_bytes();
                let Some(style) = Style::named(style) else {
                    bu_sys::messages().lock().write_all(
                        &[
                            name.as_bytes(),
                            b": unknown demangling style \x60",
                            style,
                            b"'\n",
                        ]
                        .concat(),
                    )?;
                    return Ok(ExitCode::FAILURE);
                };
                options.style = style
            }
            "version" => {
                writeln!(
                    out,
                    "{}",
                    bu_diag::version_text(name, env!("CARGO_PKG_VERSION"))
                )?;
                return Ok(ExitCode::SUCCESS);
            }
            "help" => {
                writeln!(out, "{HELP}")?;
                return Ok(ExitCode::SUCCESS);
            }
            _ => unreachable!(),
        }
    }
    if parsed.operands.is_empty() {
        filter(io::stdin().lock(), out, &options)?
    }
    for word in parsed.operands {
        out.write_all(&options.decode(word.as_bytes()))?;
        writeln!(out)?
    }
    Ok(ExitCode::SUCCESS)
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let name = match argv
        .next()
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_name())
    {
        Some(n) if n == "c++filt" => "c++filt",
        _ => "cxxfilt",
    };
    let mut out = io::BufWriter::with_capacity(1 << 16, bu_sys::stdout());
    let mut words = vec![];
    let expanded = argv.try_for_each(|word| cli::expand(word.into_vec(), 0, &mut words));
    let words: Vec<_> = words.into_iter().map(OsString::from_vec).collect();
    match expanded
        .and_then(|()| run(name, &words, &mut out))
        .and_then(|status| out.flush().map(|_| status))
    {
        Ok(status) => status,
        Err(e) => {
            bu_sys::eprintln!("{name}: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}
