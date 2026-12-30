#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::BufRead;
use std::process::ExitCode;
pub mod removal;
const HELP: &str = "Usage: rm [OPTION]... FILE...
Remove directory entries. Links are removed without traversing their targets.
  -f --force  Ignore missing files   -d --dir  Allow empty directories
  -i  Ask for each removal   -I  Ask once for recursion or more than three files
  --interactive[=always|once|never]  Choose when to prompt
  -r -R --recursive  Remove trees   -v --verbose  Report removals
  --one-file-system  Stay on the operand device
  --preserve-root[=all]  Protect / and optionally mount points
  --no-preserve-root  Disable root protection
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("interactive", None, Arg::Optional),
    Spec::short_only("always", 'i'),
    Spec::short_only("once", 'I'),
    Spec::new("recursive", Some('r'), Arg::Flag),
    Spec::new("", Some('R'), Arg::Flag),
    Spec::new("dir", Some('d'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("preserve-root", None, Arg::Optional),
    Spec::new("no-preserve-root", None, Arg::Flag),
    Spec::new("one-file-system", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const INTERACTIVE: bu_choice::Choices = &[&["never", "no", "none"], &["once"], &["always", "yes"]];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "rm";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            // The words up to the wrong one may name a file that begins with a dash.
            let (mut right, mut wrong) = (0, args.len());
            while wrong - right > 1 {
                let middle = right + (wrong - right) / 2;
                match bu_opt::getopt_native(OPTIONS, &args[..middle]) {
                    Ok(_) => right = middle,
                    Err(_) => wrong = middle,
                }
            }
            let dashed = args[..wrong].iter().find(|arg| {
                arg.len() > 1
                    && arg.as_bytes()[0] == b'-'
                    && Path::new(arg).symlink_metadata().is_ok()
            });
            if let Some(name) = dashed {
                let short = bu_quote::Style::ShellEscape.quote_bytes(name.as_bytes());
                let hint = format!(
                    "\nTry 'rm ./{}' to remove the file {}.",
                    String::from_utf8_lossy(&short),
                    quote(Path::new(name))
                );
                let mut reason = e;
                reason.push(hint);
                return diag.usage_os(&reason, 1);
            }
            return diag.usage_os(&e, 1);
        }
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut preserve_root = true;
    let mut one_file_system = false;
    let mut all = false;
    let mut recursive = false;
    let mut dir = false;
    let mut verbose = false;
    let mut ask = "default";
    for o in parsed.options {
        match o.name {
            "force" => ask = "force",
            "always" => ask = "always",
            "once" => ask = "once",
            "interactive" => {
                let when = o.value.unwrap_or(OsStr::new("always"));
                ask = match bu_choice::choose("--interactive", when, INTERACTIVE) {
                    Ok("never") if ask == "force" => "force",
                    Ok(when) => when,
                    Err(e) => return diag.usage(e, 1),
                }
            }
            "recursive" | "" => recursive = true,
            "dir" => dir = true,
            "verbose" => verbose = true,
            "one-file-system" => one_file_system = true,
            "preserve-root" => {
                preserve_root = true;
                all = o.value.is_some();
                if let Some(value) = o.value.filter(|&value| value != "all") {
                    let value = quote(Path::new(value));
                    let text = format!("unrecognized --preserve-root argument: {value}");
                    return diag.error(text, 1);
                }
            }
            "no-preserve-root" => {
                if !args
                    .iter()
                    .take_while(|a| *a != "--")
                    .any(|a| a == "--no-preserve-root")
                {
                    return diag.error("you may not abbreviate the --no-preserve-root option", 1);
                }
                preserve_root = false;
                all = false
            }
            _ => {}
        }
    }
    let force = ask == "force";
    if files.is_empty() && !force {
        return diag.usage("missing operand", 1);
    }
    if ask == "once" && (recursive || files.len() > 3) {
        let plural = if files.len() == 1 { "" } else { "s" };
        let how = if recursive { " recursively" } else { "" };
        if !confirm(format!("remove {} argument{plural}{how}", files.len())) {
            return ExitCode::SUCCESS;
        }
    }
    let root = match preserve_root.then(removal::root).transpose() {
        Ok(root) => root,
        Err(e) => return diag.error(failure(Path::new("/"), &e), 1),
    };
    let mut remover = Remover {
        host: Teller {
            diag: Diagnostics(name),
            failed: false,
            verbose,
            reports: Default::default(),
        },
        ask,
        guard: matches!(ask, "default" | "once") && bu_sys::isatty_fd(0),
        recursive,
        dir,
        one_file_system,
        keeps_mounts: all,
        through_links: true,
        root,
    };
    for arg in files {
        let Ok(()) = remover.operand(arg);
    }
    let Teller {
        failed, reports, ..
    } = remover.host;
    reports.finish(
        &diag,
        if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}
use removal::{Problem, Remover};
use std::{
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
};
fn quote(p: &Path) -> String {
    bu_quote::diagnostic(p)
}
fn confirm(question: String) -> bool {
    let mut answer = Vec::new();
    write!(io::stderr().lock(), "rm: {question}? ").is_ok()
        && io::stdin().lock().read_until(b'\n', &mut answer).is_ok()
        && bu_answer::is_yes(&answer)
}
fn failure(path: &Path, e: &io::Error) -> String {
    format!("cannot remove {}: {}", quote(path), bu_diag::file_error(e))
}
/// The user of this program.
struct Teller<'a> {
    diag: Diagnostics<'a>,
    failed: bool,
    verbose: bool,
    reports: bu_diag::Reports,
}
impl removal::Host for Teller<'_> {
    type End = std::convert::Infallible;
    const ASKS: bool = true;
    fn goes_on(&mut self) -> Result<(), Self::End> {
        Ok(())
    }
    fn failed(&mut self, path: &Path, why: &Problem) {
        let q = quote(path);
        let message = match why {
            Problem::System(e) => failure(path, e),
            Problem::Dots => {
                format!("refusing to remove '.' or '..' directory: skipping {q}")
            }
            Problem::Root => {
                let same = match path.as_os_str() == "/" {
                    true => "",
                    false => " (same as '/')",
                };
                let hint = "use --no-preserve-root to override this failsafe";
                format!("it is dangerous to operate recursively on {q}{same}\nrm: {hint}")
            }
            Problem::Device => format!("skipping {q}, since it's on a different device"),
            Problem::Mount => format!(
                "skipping {q}, since it's on a different device\nrm: and --preserve-root=all is in effect"
            ),
            Problem::Cycle => format!("cannot remove {q}: directory cycle"),
            Problem::Declined => return,
        };
        self.diag.error(message, 1);
        self.failed = true;
    }
    fn removed(&mut self, path: &Path, directory: bool) {
        if self.verbose {
            let q = quote(path);
            let kind = if directory { "directory " } else { "" };
            self.reports.line(format_args!("removed {kind}{q}"))
        }
    }
    fn confirms(&mut self, question: String) -> bool {
        confirm(question)
    }
}
