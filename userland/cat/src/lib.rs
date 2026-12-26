#![forbid(unsafe_code)]
mod show;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = "Usage: cat [OPTION]... [FILE]...
Join files in order. A dash reads standard input.
  -n --number  Number lines   -b --number-nonblank  Skip blank lines in numbering
  -s --squeeze-blank  Collapse runs of empty lines
  -v --show-nonprinting  Render control bytes   -u  Accept unbuffered mode
  -E --show-ends  Mark line ends   -T --show-tabs  Render tabs
  -e combines -vE, -t combines -vT, -A --show-all combines -vET
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("show-all", Some('A'), Arg::Flag),
    Spec::new("number-nonblank", Some('b'), Arg::Flag),
    Spec::new("", Some('e'), Arg::Flag),
    Spec::new("show-ends", Some('E'), Arg::Flag),
    Spec::new("number", Some('n'), Arg::Flag),
    Spec::new("squeeze-blank", Some('s'), Arg::Flag),
    Spec::short_only("tabs", 't'),
    Spec::new("show-tabs", Some('T'), Arg::Flag),
    Spec::short_only("unbuffered", 'u'),
    Spec::new("show-nonprinting", Some('v'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "cat";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let has = |s| parsed.options.iter().any(|o| o.name == s);
    let nonblank = has("number-nonblank");
    let number = nonblank || has("number");
    let squeeze = has("squeeze-blank");
    let all = has("show-all");
    let visible = all || has("") || has("tabs") || has("show-nonprinting");
    let ends = all || has("") || has("show-ends");
    let tabs = all || has("tabs") || has("show-tabs");
    let changes = number || squeeze || visible || ends || tabs;
    let mut shown = changes.then(|| {
        Shown::new(Show {
            number,
            nonblank,
            squeeze,
            visible,
            ends,
            tabs,
        })
    });
    let mut failed = false;
    let mut files = files;
    if files.is_empty() {
        files.push(OsStr::new("-"))
    }
    if let Err(e) = bu_sys::stdout_ready() {
        return diag.error(
            format_args!("standard output: {}", bu_diag::file_error(&e)),
            1,
        );
    }
    let mut closed_input = false;
    // Refuse to feed an append redirection from another name for the same file.
    let output = identity(io::stdout());
    let result = bu_diag::stdout(|out| {
        let mut buf = vec![0; BUFFER];
        for path in files {
            let mut input: Box<dyn Read> = if path == "-" {
                if output.is_some() && identity(io::stdin()) == output {
                    diag.error("-: input file is output file", 1);
                    failed = true;
                    continue;
                }
                match bu_io::stdin() {
                    Ok(input) => Box::new(input),
                    Err(e) => {
                        diag.error(format_args!("-: {}", bu_diag::file_error(&e)), 1);
                        closed_input = true;
                        continue;
                    }
                }
            } else {
                match File::open(path) {
                    Ok(f)
                        if output.is_some()
                            && identity(&f) == output
                            && f.metadata()?.len() != 0 =>
                    {
                        diag.error(
                            format!("{}: input file is output file", bu_diag::input_name(path)),
                            1,
                        );
                        failed = true;
                        continue;
                    }
                    Ok(f) => {
                        out.flush()?;
                        // Linux copies from file to file by itself. What it cannot do, and
                        // each error, comes up again below, where the file goes on.
                        if cfg!(target_os = "linux")
                            && !changes
                            && output.is_some()
                            && identity(&f).is_some()
                        {
                            let to = io::stdout();
                            while matches!(copy_part(&f, to.as_fd()), Ok(1..)) {}
                        }
                        Box::new(f)
                    }
                    Err(e) => {
                        diag.error(
                            format!("{}: {}", bu_diag::input_name(path), bu_diag::file_error(&e)),
                            1,
                        );
                        failed = true;
                        continue;
                    }
                }
            };
            loop {
                out.flush()?;
                let n = match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => {
                        diag.error(
                            format!("{}: {}", bu_diag::input_name(path), bu_diag::file_error(&e)),
                            1,
                        );
                        failed = true;
                        break;
                    }
                };
                match &mut shown {
                    Some(shown) => shown.show(&buf[..n], out)?,
                    None => out.write_all(&buf[..n])?,
                }
            }
        }
        shown.map_or(Ok(()), |mut shown| shown.end(out))
    });
    if closed_input {
        diag.error("closing standard input: Bad file descriptor", 1);
        failed = true;
    }
    diag.finish(result, failed.into())
}
use bu_sys::storage::copy_part;
use show::{Show, Shown};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
};
/// How much is read at a time.
const BUFFER: usize = 1 << 18;
fn identity(fd: impl std::os::fd::AsFd) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = File::from(fd.as_fd().try_clone_to_owned().ok()?)
        .metadata()
        .ok()?;
    m.is_file().then_some((m.dev(), m.ino()))
}
