#![forbid(unsafe_code)]
use bu_bytes::{ByteString, Charset};
mod execute;
mod replace;
mod script;
mod streams;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};
use streams::{Input, Output, SideFiles};

const HELP: &str = "Usage: sed [OPTION]... SCRIPT [FILE]...
Apply editing commands to successive records. Read standard input for - or no FILE.
  -n, --quiet, --silent      print only when requested by the script
  -e, --expression=SCRIPT    append commands (omit the positional SCRIPT)
  -f, --file=PATH            append commands read from PATH
  -E, -r, --regexp-extended  use extended regular expressions
  -i[SUFFIX], --in-place[=SUFFIX]  replace each file and optionally save a backup
                             (* in SUFFIX expands to the file name)
      --follow-symlinks      edit the target of a symbolic link
  -s, --separate             restart numbering and ranges at each file
  -z, --null-data, --zero-terminated
                             split at NUL instead of newline
  -u, --unbuffered           minimize read-ahead and flush each output
  -l, --line-length=N        wrap l output at N columns (0 disables)
  -b, --binary               use native byte streams
      --posix                restrict the script to standard commands
      --sandbox              reject script file access and shell commands
      --debug                show commands and pattern space while editing
      --help                 display this summary
      --version              display the program version
";
const OPTIONS: &[Spec] = &[
    Spec::new("quiet", Some('n'), Arg::Flag),
    Spec::new("silent", None, Arg::Flag),
    Spec::new("expression", Some('e'), Arg::Required),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("regexp-extended", Some('E'), Arg::Flag),
    Spec::new("", Some('r'), Arg::Flag),
    Spec::new("in-place", Some('i'), Arg::Optional),
    Spec::new("follow-symlinks", None, Arg::Flag),
    Spec::new("sandbox", None, Arg::Flag),
    Spec::new("separate", Some('s'), Arg::Flag),
    Spec::new("null-data", Some('z'), Arg::Flag),
    Spec::new("zero-terminated", None, Arg::Flag),
    Spec::new("unbuffered", Some('u'), Arg::Flag),
    Spec::new("line-length", Some('l'), Arg::Required),
    Spec::new("binary", Some('b'), Arg::Flag),
    Spec::new("posix", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
/// How a part of the script is taken. An option counts for the parts after it.
#[derive(Default, Clone, Copy)]
struct Mode {
    extended: bool,
    posix: bool,
}
/// A part of the script: how long it is, and the file it comes from.
struct Source {
    len: usize,
    path: Option<ByteString>,
    mode: Mode,
}
#[derive(Default)]
struct Config {
    quiet: bool,
    sandbox: bool,
    edit: Option<ByteString>,
    follow: bool,
    separate: bool,
    sep: u8,
    unbuffered: bool,
    width: usize,
    posix: bool,
    debug: bool,
    charset: Charset,
}
fn process(config: &Config, program: &script::Program, files: &[ByteString]) -> io::Result<u8> {
    let mut side = SideFiles::prepare(program, config)?;
    let mut status = 0;
    bu_diag::stdout(|stdout| {
        if config.debug {
            writeln!(stdout, "SED PROGRAM:")?;
            for cmd in &program.code {
                writeln!(stdout, "  {}", cmd.display)?
            }
        }
        let mut out = Output::stdout(stdout, config);
        let mut failed = false;
        for (index, group) in files
            .chunks(if config.separate { 1 } else { files.len() })
            .enumerate()
        {
            let mut input = Input::new(group, config);
            let mut quit = None;
            if let Some(suffix) = &config.edit {
                streams::editable(group[0].as_os_str().as_ref())?;
                if input.last()? && input.failed {
                    failed = true;
                    continue;
                }
                let path = streams::target(&group[0], config.follow)?;
                streams::edit(&path, suffix, index, |file| {
                    quit = execute::run(
                        config,
                        program,
                        &mut input,
                        &mut Output::new(file, config),
                        &mut side,
                        Some(&mut out.dest),
                    )?;
                    Ok(())
                })?;
            } else {
                quit = execute::run(config, program, &mut input, &mut out, &mut side, None)?;
            }
            failed |= input.failed;
            if let Some(code) = quit {
                input.finish()?;
                status = code;
                break;
            }
        }
        if failed {
            status = 2
        }
        Ok(())
    })?;
    Ok(status)
}

fn file_error(prefix: &[u8], file: &[u8], e: &io::Error) -> io::Result<()> {
    let mut err = io::stderr().lock();
    err.write_all(b"sed: ")?;
    err.write_all(prefix)?;
    err.write_all(file)?;
    writeln!(err, ": {}", bu_diag::file_error(e))
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("sed");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 4);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    let mut config = Config {
        sep: b'\n',
        width: 70,
        charset: Charset::of_locale(),
        ..Default::default()
    };
    let mut scripts: Vec<ByteString> = Vec::new();
    let mut sources = Vec::new();
    let mut mode = Mode::default();
    let join = |scripts: &[ByteString]| {
        let parts: Vec<_> = scripts.iter().map(|s| s.as_slice()).collect();
        parts.join(&b'\n')
    };
    let refuse = |(status, message): (u8, Vec<u8>)| {
        let _ = io::stderr().write_all(&[b"sed: ".as_slice(), &message, b"\n"].concat());
        ExitCode::from(status)
    };
    for option in parsed.options {
        let value = ByteString::from(option.value.unwrap_or_default());
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "quiet" | "silent" => config.quiet = true,
            "expression" => {
                sources.push(Source {
                    len: value.len(),
                    path: None,
                    mode,
                });
                scripts.push(value)
            }
            "file" => {
                let mut script = ByteString::default();
                let path = if value.as_slice() == b"/dev/stdin" {
                    std::ffi::OsStr::new("-")
                } else {
                    value.as_os_str()
                };
                if let Err(e) = bu_io::input(path).and_then(|mut f| f.read_to_end(&mut script)) {
                    // What is wrong before this file comes first.
                    let before = script::compile(&join(&scripts), &config, &sources).err();
                    let wrong = |message: &[u8]| {
                        !message.ends_with(b"unmatched `{'") && !message.starts_with(b"can't find")
                    };
                    if let Some(error) = before.filter(|e| wrong(&e.1)) {
                        return refuse(error);
                    }
                    let _ = file_error(b"couldn't open file ", &value, &e);
                    return 4.into();
                }
                sources.push(Source {
                    len: script.len(),
                    path: Some(value),
                    mode,
                });
                scripts.push(script)
            }
            "regexp-extended" | "" => mode.extended = true,
            "in-place" => {
                config.edit = Some(value);
                config.separate = true
            }
            "follow-symlinks" => config.follow = true,
            "separate" => config.separate = true,
            "null-data" | "zero-terminated" => config.sep = 0,
            "unbuffered" => config.unbuffered = true,
            "line-length" => {
                config.width = std::str::from_utf8(&value)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            }
            "posix" => {
                config.posix = true;
                mode.posix = true
            }
            // It holds for every script, wherever it stands.
            "sandbox" => config.sandbox = true,
            "debug" => config.debug = true,
            "binary" => {}
            _ => unreachable!(),
        }
    }
    let mut files: Vec<_> = parsed
        .operands
        .iter()
        .map(|&s| ByteString::from(s))
        .collect();
    if scripts.is_empty() {
        if files.is_empty() {
            return diag.usage("missing script", 1);
        }
        sources.push(Source {
            len: files[0].len(),
            path: None,
            mode,
        });
        scripts.push(files.remove(0));
    }
    let source = join(&scripts);
    config.quiet |= source.starts_with(b"#n");
    let program = match script::compile(&source, &config, &sources) {
        Ok(p) => p,
        Err(error) => return refuse(error),
    };
    if files.is_empty() {
        if config.edit.is_some() {
            return diag.error("no input files", 4);
        }
        files.push(ByteString(b"-".to_vec()));
    }
    let result = process(&config, &program, &files);
    if let Some(reason) = result.as_ref().err().and_then(bu_diag::write_reason) {
        let action = match bu_sys::stdout_ready() {
            Ok(()) => "flush",
            Err(_) => "close",
        };
        return diag.error(format!("couldn't {action} stdout: {reason}"), 4);
    }
    match result {
        Ok(code) => code.into(),
        Err(e) if streams::is_failure(&e) => {
            let failure = e
                .get_ref()
                .unwrap()
                .downcast_ref::<streams::FileFailure>()
                .unwrap();
            let _ = io::stderr().write_all(&[b"sed: ".as_slice(), &failure.0, b"\n"].concat());
            failure.1.into()
        }
        Err(e) => diag.error(
            &e,
            if e.kind() == io::ErrorKind::InvalidInput {
                1
            } else {
                4
            },
        ),
    }
}
