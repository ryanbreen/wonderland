//! runcon(1): run a command in another SELinux security context, or show
//! the current one.
//!
//! The kernel takes the context for the next execve(2) through proc(5), and
//! answers questions about its policy in the files of /sys/fs/selinux. A kernel
//! without SELinux, such as Breenix, has neither: showing the context fails
//! with EINVAL there, and a command is refused. Every failure of runcon itself
//! exits with status 125.
#![forbid(unsafe_code)]
use bu_diag::file_error;
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

mod context;
mod kernel;
use context::Context;
pub use kernel::Kernel;

const NAME: &str = "runcon";
const HELP: &str = "Usage: runcon CONTEXT COMMAND [ARG]...
  or:  runcon [-c] [-u USER] [-r ROLE] [-t TYPE] [-l RANGE] COMMAND [ARG]...
Run COMMAND in the SELinux security context CONTEXT, or in the current
context with the parts that -u, -r, -t, and -l name changed. With neither a
context nor a command, show the current context.

  -c, --compute     start from the context that running COMMAND would give
  -u, --user=USER   the user part of the context
  -r, --role=ROLE   the role part
  -t, --type=TYPE   the type part
  -l, --range=RANGE the range part
      --help        show this help and exit
      --version     show the version and exit

Options end at the first operand. The exit status is that of COMMAND, 125 if
runcon fails, 126 if COMMAND cannot be run, and 127 if it is not found.
";
const FAILURE: u8 = 125;
const EINVAL: i32 = 22;

/// What each option changes, in the order in which the parts are set, with
/// what a second one is told.
const PARTS: [(&str, usize, &str); 4] = [
    ("user", context::USER, "users"),
    ("type", context::TYPE, "types"),
    ("role", context::ROLE, "roles"),
    ("range", context::RANGE, "levelranges"),
];

fn usage(err: &mut dyn Write, reason: impl std::fmt::Display) -> u8 {
    let _ = writeln!(err, "{NAME}: {reason}\nTry '{NAME} --help' for more information.");
    FAILURE
}

/// The context to run the command in, or why there is none.
fn wanted(
    whole: Option<&OsStr>,
    compute: bool,
    parts: &[Option<&OsStr>; 4],
    command: &OsStr,
    kernel: &mut dyn Kernel,
) -> Result<Vec<u8>, String> {
    let quoted = |text: &[u8]| bu_quote::locale(OsStr::from_bytes(text));
    let invalid = || file_error(&io::Error::from_raw_os_error(EINVAL));
    let text = match whole {
        Some(text) => text.as_bytes().to_vec(),
        None => {
            let current = kernel.current().map_err(|e| format!("failed to get current context: {}", file_error(&e)))?;
            if compute {
                let file = kernel.file(command).map_err(|e| {
                    format!("failed to get security context of {}: {}", quoted(command.as_bytes()), file_error(&e))
                })?;
                kernel
                    .transition(&current, &file)
                    .map_err(|e| format!("failed to compute a new context: {}", file_error(&e)))?
            } else {
                current
            }
        }
    };
    let mut context = Context::parse(&text)
        .ok_or_else(|| format!("failed to create security context: {}: {}", quoted(&text), invalid()))?;
    for ((name, index, _), value) in PARTS.iter().zip(parts) {
        let Some(value) = value.map(OsStr::as_bytes) else { continue };
        if !context.set(*index, value) {
            return Err(format!("failed to set new {name}: {}: {}", quoted(value), invalid()));
        }
    }
    let text = context.text();
    kernel.check(&text).map_err(|e| format!("invalid context: {}: {}", quoted(&text), file_error(&e)))?;
    kernel.set(&text).map_err(|e| format!("unable to set security context {}: {}", quoted(&text), file_error(&e)))?;
    Ok(text)
}

/// `argv[0]` is the name the command was invoked by, which the refusal names.
pub fn run(argv0: &str, args: &[OsString], kernel: &mut dyn Kernel, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let table = [
        Spec::new("compute", Some('c'), Flag),
        Spec::new("user", Some('u'), Required),
        Spec::new("role", Some('r'), Required),
        Spec::new("type", Some('t'), Required),
        Spec::new("range", Some('l'), Required),
        Spec::new("help", None, Flag),
        Spec::new("version", None, Flag),
    ];
    // The command's own options follow it, so parsing stops at an operand.
    let parsed = match bu_opt::parse_native(&table, args, true, |_| false) {
        Ok(parsed) => parsed,
        Err(reason) => return usage(err, reason.to_string_lossy()),
    };
    let (mut compute, mut parts) = (false, [None; 4]);
    for option in &parsed.options {
        match option.name {
            "help" => {
                let _ = out.write_all(HELP.as_bytes());
                return 0;
            }
            "version" => {
                let _ = writeln!(out, "{}", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")));
                return 0;
            }
            "compute" => compute = true,
            name => {
                for (part, (_, _, many)) in parts.iter_mut().zip(PARTS).filter(|(_, p)| p.0 == name) {
                    if part.is_some() {
                        let _ = writeln!(err, "{NAME}: multiple {many}");
                        return FAILURE;
                    }
                    *part = option.value;
                }
            }
        }
    }
    let mut words = parsed.operands.as_slice();
    // With no operand there is nothing to run: show the current context, also
    // after -c or a part, as the reference does.
    if words.is_empty() {
        return match kernel.current() {
            Ok(context) => {
                let _ = out.write_all(&[&context, b"\n".as_slice()].concat());
                0
            }
            Err(e) => {
                let _ = writeln!(err, "{NAME}: failed to get current context: {}", file_error(&e));
                FAILURE
            }
        };
    }
    let mut whole = None;
    if !compute && parts.iter().all(Option::is_none) {
        whole = Some(words[0]);
        words = &words[1..];
    }
    let Some((command, rest)) = words.split_first() else {
        return usage(err, "no command specified");
    };
    if !kernel.selinux() {
        let _ = writeln!(err, "{NAME}: {argv0} may be used only on a SELinux kernel");
        return FAILURE;
    }
    if let Err(reason) = wanted(whole, compute, &parts, command, kernel) {
        let _ = writeln!(err, "{NAME}: {reason}");
        return FAILURE;
    }
    let _ = out.flush();
    let error = kernel.run(command, rest);
    let _ = writeln!(err, "{NAME}: {}: {}", bu_quote::locale(command), file_error(&error));
    if error.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let argv0 = argv.next().map_or_else(|| NAME.to_owned(), |a| a.to_string_lossy().into_owned());
    let args: Vec<_> = argv.collect();
    let status = run(&argv0, &args, &mut kernel::System, &mut io::stdout().lock(), &mut io::stderr().lock());
    if io::stdout().flush().is_err() {
        return ExitCode::FAILURE;
    }
    status.into()
}

#[cfg(test)]
mod tests;
