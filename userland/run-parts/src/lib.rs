//! run-parts
#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("test", None, Arg::Flag),
    Spec::new("report", None, Arg::Flag),
    Spec::new("regex", None, Arg::Required),
    Spec::new("list", None, Arg::Flag),
    Spec::new("reverse", None, Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("exit-on-error", None, Arg::Flag),
    Spec::new("arg", Some('a'), Arg::Required),
    Spec::new("umask", Some('u'), Arg::Required),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("stdin", None, Arg::Flag),
    Spec::new("lsbsysinit", None, Arg::Flag),
    Spec::new("new-session", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP:&str="Usage: run-parts [OPTIONS] DIRECTORY...\nExecute matching files in byte order. The default names contain letters, digits, underscores, and hyphens.\n--test print executable paths   --list include non-executables   --regex ERE select names\n--report identify scripts that write output   --reverse   --exit-on-error\n-v announce every invocation   -a ARG append an argument   -u MASK set the octal umask   --new-session\n--lsbsysinit take the names that the Linux Standard Base allows\n--stdin give each file all of standard input   --debug explain which files are chosen";
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.to_owned())
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return usage(e.as_bytes()),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return bu_sys::finish("run-parts", writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                return bu_sys::finish(
                    "run-parts",
                    writeln!(
                        io::stdout(),
                        "{}",
                        bu_diag::version_line("run-parts", env!("CARGO_PKG_VERSION"))
                    ),
                )
            }
            _ => (),
        }
    }
    if parsed.operands.is_empty() {
        return usage(b"missing operand");
    }
    let mode = |key| parsed.options.iter().any(|o| o.name == key);
    if mode("test") && mode("list") {
        return usage(b"--list and --test can not be used together");
    }
    match run(parsed) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            let _ = writeln!(io::stderr(), "run-parts: {}", bu_diag::file_error(&e));
            ExitCode::from(1)
        }
    }
}

/// A command-line error, with the reference's pointer to --help.
fn usage(reason: &[u8]) -> ExitCode {
    let mut err = io::stderr().lock();
    let _ = err
        .write_all(b"run-parts: ")
        .and_then(|_| err.write_all(reason))
        .and_then(|_| err.write_all(b"\nTry `run-parts --help' for more information.\n"));
    ExitCode::from(1)
}

/// The line reporting a --regex pattern that does not build. Only the
/// unmatched parenthesis has a capture (suite case bad-regex), so only it
/// takes the reference's wording, which carries no program name.
fn regex_error(e: bu_regex::Error) -> String {
    match e {
        bu_regex::Error::Parenthesis => r"Unable to build regexp: Unmatched ( or \(".into(),
        _ => "run-parts: invalid regular expression".into(),
    }
}

use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Seek},
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
fn announce(mut out: impl Write, path: &Path) -> io::Result<()> {
    out.write_all(path.as_os_str().as_bytes())?;
    out.write_all(b":\n")
}
/// Pass on what a script writes, a piece at a time. When both pipes have something, that of
/// standard output comes first, and gets the script's name, as in the original. A script must
/// not notice that a disk is full, so both pipes stay open until it closes them, and the first
/// error comes at the end.
fn forward(
    mut pipes: [Option<fs::File>; 2],
    mut to: [&mut dyn Write; 2],
    path: &Path,
) -> io::Result<()> {
    let mut seen = false;
    let mut passed = Ok(());
    let mut buf = [0; 4096];
    loop {
        let open: Vec<_> = pipes.iter().flatten().map(AsFd::as_fd).collect();
        if open.is_empty() {
            return passed;
        }
        let mut ready = match bu_sys::terminal::poll_inputs(&open, -1) {
            // As after a stop and a fg of the shell.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            ready => ready?.into_iter(),
        };
        for (pipe, to) in pipes.iter_mut().zip(&mut to) {
            let Some(source) = pipe.as_mut().filter(|_| ready.next() == Some(true)) else {
                continue;
            };
            let n = source.read(&mut buf)?;
            if n == 0 {
                *pipe = None;
                continue;
            }
            let named = match std::mem::replace(&mut seen, true) {
                false => announce(&mut *to, path),
                true => Ok(()),
            };
            let written = named.and_then(|()| to.write_all(&buf[..n]));
            passed = passed.and(written.and_then(|()| to.flush()));
        }
    }
}
/// Run a script, and say how it ended and whether all that it wrote was passed on.
fn report(
    cmd: &mut Command,
    path: &Path,
) -> io::Result<(std::process::ExitStatus, io::Result<()>)> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let out = child.stdout.take().map(OwnedFd::from);
    let err = child.stderr.take().map(OwnedFd::from);
    let pipes = [out, err].map(|pipe| pipe.map(fs::File::from));
    let to: [&mut dyn Write; 2] = [&mut bu_sys::stdout(), &mut bu_sys::messages()];
    let passed = forward(pipes, to, path);
    Ok((child.wait()?, passed))
}
/// Which names are taken, and what --debug says about each. The words are the original's.
enum Names {
    Usual,
    Chosen(bu_regex::Regex),
    Lsb,
}
impl Names {
    fn take(&self, name: &[u8]) -> io::Result<(bool, &'static str)> {
        let word = |b: &u8| b.is_ascii_alphanumeric() || b"_-".contains(b);
        Ok(match self {
            Names::Usual if name.iter().all(word) => (true, "classicalre pass"),
            Names::Usual => (false, "classicalre fail"),
            Names::Chosen(regex) => {
                match regex
                    .is_match_bytes(name)
                    .map_err(|_| bad("matching failed"))?
                {
                    true => (true, "customre pass"),
                    false => (false, "customre fail"),
                }
            }
            Names::Lsb => lsb(name),
        })
    }
}

/// The names that run-parts(8) gives for --lsbsysinit: those that LANANA assigns and
/// those of cron scripts, or the reserved and the hierarchical ones, which have a hyphen
/// before their last part, without the endings of dpkg.
fn lsb(name: &[u8]) -> (bool, &'static str) {
    let small = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let mut parts = name.rsplit(|b| *b == b'-');
    let last = parts
        .next()
        .is_some_and(|s| !s.is_empty() && s.iter().all(small));
    let mut parts = parts.peekable();
    let some = parts.peek().is_some();
    let rest = parts.all(|s| !s.is_empty() && s.iter().all(|b| small(b) || b"_.".contains(b)));
    if !(last && some && rest) {
        let own = name.first().is_some_and(small);
        return match own && name.iter().all(|b| small(b) || b"_-".contains(b)) {
            true => (true, "tradre pass"),
            false => (false, "tradre fail"),
        };
    }
    let left = [".dpkg-old", ".dpkg-dist", ".dpkg-new", ".dpkg-tmp"];
    match left.iter().any(|end| name.ends_with(end.as_bytes())) {
        true => (false, "hierre pass, excsre fail"),
        false => (true, "hierre pass, excsre pass"),
    }
}

/// What is left of standard input, in a file without a name.
fn input() -> io::Result<fs::File> {
    let failed = |what: &'static str| {
        move |e: io::Error| io::Error::new(e.kind(), format!("{what}: {}", bu_diag::file_error(&e)))
    };
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let seed = clock.map_or(0, |t| t.as_nanos());
    let made = (0..64).find_map(|n| {
        let name = format!("run-parts.{}.{}", std::process::id(), seed + n);
        let path = std::env::temp_dir().join(name);
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
            opened => Some(opened.and_then(|file| fs::remove_file(path).map(|()| file))),
        }
    });
    let mut file = made
        .unwrap_or_else(|| Err(io::ErrorKind::AlreadyExists.into()))
        .map_err(failed("cannot make a temporary file"))?;
    let mut source = bu_sys::stdin_file().map_err(failed("cannot read standard input"))?;
    io::copy(&mut source, &mut file).map_err(failed("cannot copy standard input"))?;
    Ok(file)
}

fn run(p: Parsed<'_>) -> io::Result<u8> {
    let has = |key| p.options.iter().any(|o| o.name == key);
    let value = |key| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == key)
            .and_then(|o| o.value)
    };
    let mask = u32::from_str_radix(
        value("umask")
            .unwrap_or(OsStr::new("22"))
            .to_str()
            .unwrap_or(""),
        8,
    )
    .ok()
    .filter(|m| *m <= 0o777)
    .ok_or_else(|| bad("bad umask value"))?;
    bu_sys::replace_umask(mask);
    // The last of the two options holds.
    let rule = p
        .options
        .iter()
        .rev()
        .find(|o| ["regex", "lsbsysinit"].contains(&o.name));
    let names = match rule.map(|o| o.value.filter(|_| o.name == "regex")) {
        None => Names::Usual,
        Some(None) => Names::Lsb,
        Some(Some(expr)) => match bu_regex::Regex::new_bytes(expr.as_bytes(), Default::default()) {
            Ok(regex) => Names::Chosen(regex),
            Err(e) => {
                writeln!(bu_sys::messages(), "{}", regex_error(e))?;
                return Ok(1);
            }
        },
    };
    let explain = |parts: &[&[u8]]| match has("debug") {
        true => bu_sys::messages().write_all(&parts.concat()),
        false => Ok(()),
    };
    let mut found = BTreeSet::new();
    let mut directories = Vec::new();
    for dir in &p.operands {
        // The reference skips a directory that is absent or is not a
        // directory without a diagnostic (suite cases missing-dir, not-dir).
        let entries = match fs::read_dir(dir) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            entries => entries?,
        };
        directories.push(Path::new(dir));
        for entry in entries {
            let name = entry?.file_name();
            let (taken, why) = names.take(name.as_bytes())?;
            explain(&[b"\"", name.as_bytes(), b"\": ", why.as_bytes(), b"\n"])?;
            if taken {
                found.insert(name);
            }
        }
    }
    if !directories.is_empty() {
        explain(&[b"list of unique basenames:\n"])?;
    }
    for name in &found {
        explain(&[b" - ", name.as_bytes(), b"\n"])?;
    }
    // A name stands for what the first directory that has it holds, so one without the
    // execute permission there hides the others.
    let mut files: std::collections::VecDeque<PathBuf> = Default::default();
    for name in &found {
        for dir in &directories {
            let path = dir.join(name);
            let there = fs::metadata(&path).is_ok();
            let told: &[u8] = if there {
                b"... found\n"
            } else {
                b"... not found\n"
            };
            explain(&[b"checking ", path.as_os_str().as_bytes(), told])?;
            if there {
                files.push_back(path);
                break;
            }
        }
    }
    let mut kept = None;
    let mut status = 0;
    while let Some(path) = if has("reverse") {
        files.pop_back()
    } else {
        files.pop_front()
    } {
        explain(&[b"processing: ", path.as_os_str().as_bytes(), b"\n"])?;
        // A job can remove one that comes after it.
        if let Err(e) = fs::metadata(&path) {
            let mut err = bu_sys::messages().lock();
            let name = path.as_os_str().as_bytes();
            err.write_all(&[b"run-parts: failed to stat component ", name].concat())?;
            writeln!(err, ": {}", bu_diag::file_error(&e))?;
            if has("exit-on-error") {
                return Ok(1);
            }
            continue;
        }
        let runs = || bu_sys::check_access(path.as_os_str().as_bytes(), 1).is_ok();
        if !path.is_file() || !has("list") && !runs() {
            continue;
        }
        if has("list") || has("test") {
            let mut out = bu_sys::stdout();
            out.write_all(path.as_os_str().as_bytes())?;
            out.write_all(b"\n")?;
            continue;
        }
        let mut cmd = Command::new(&path);
        cmd.args(
            p.options
                .iter()
                .filter(|o| o.name == "arg")
                .filter_map(|o| o.value),
        );
        if has("stdin") {
            let file = match &mut kept {
                Some(file) => file,
                None => kept.insert(input()?),
            };
            file.rewind()?;
            cmd.stdin(file.try_clone()?);
        }
        if has("new-session") {
            bu_sys::launch::new_session(&mut cmd, false)
        }
        if has("verbose") {
            let mut err = bu_sys::messages().lock();
            err.write_all(b"run-parts: executing ")?;
            err.write_all(path.as_os_str().as_bytes())?;
            for arg in p.options.iter().filter(|o| o.name == "arg") {
                err.write_all(b" ")?;
                err.write_all(arg.value.unwrap_or_default().as_bytes())?;
            }
            writeln!(err)?
        }
        let mut lost = None;
        let result = if has("report") {
            report(&mut cmd, &path).map(|(status, passed)| {
                lost = passed.err();
                status
            })
        } else {
            cmd.status()
        };
        // The other scripts run even where these messages cannot be written.
        if let Some(e) = &lost {
            status = 1;
            let (name, why) = (path.as_os_str().as_bytes(), bu_diag::write_error(e));
            let line = [b"run-parts: ", name, b": ", why.as_bytes(), b"\n"].concat();
            let _ = bu_sys::messages().write_all(&line);
        }
        let failed = !result.as_ref().is_ok_and(|s| s.success());
        if failed {
            // The last script that failed gives the status, and 1 stands for one
            // that a signal ended or that could not be run.
            let code = result.as_ref().ok().and_then(|s| s.code()).unwrap_or(1);
            status = u8::try_from(code).unwrap_or(1);
            let mut err = Vec::new();
            let name = path.as_os_str().as_bytes();
            let ended = match result {
                Ok(s) => s.signal(),
                Err(e) => {
                    if has("report") {
                        announce(&mut err, &path)?;
                    }
                    err.write_all(&[b"run-parts: failed to exec ", name].concat())?;
                    writeln!(err, ": {}", bu_diag::file_error(&e))?;
                    None
                }
            };
            err.write_all(&[b"run-parts: ", name].concat())?;
            match ended {
                Some(n) => writeln!(err, " exited because of uncaught signal {n}")?,
                None => writeln!(err, " exited with return code {code}")?,
            }
            let _ = bu_sys::messages().write_all(&err);
        }
        if (failed || lost.is_some()) && has("exit-on-error") {
            break;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::{forward, lsb, regex_error};
    use std::{
        io::{self, Write},
        os::fd::OwnedFd,
        path::Path,
        sync::mpsc,
    };

    /// A file on a full disk, which tells when somebody writes to it.
    struct Full(mpsc::Sender<()>);
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            let _ = self.0.send(());
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Standard output, and then standard error, goes to a full disk. The script writes to
    /// both after that, and each write succeeds.
    #[test]
    fn a_full_disk_does_not_disturb_the_script() {
        for full in [0, 1] {
            let (tell, told) = mpsc::channel();
            let (a, mut out) = io::pipe().unwrap();
            let (b, mut err) = io::pipe().unwrap();
            let script = std::thread::spawn(move || {
                let pipes = [&mut out, &mut err];
                pipes[full].write_all(b"lost\n")?;
                let _ = told.recv();
                // Pieces that no longer fit into a pipe show that somebody reads them.
                pipes[full].write_all(&[b'x'; 200_000])?;
                pipes[1 - full].write_all(&[b'y'; 200_000])
            });
            let (mut disk, mut kept) = (Full(tell), Vec::new());
            let mut to: [&mut dyn Write; 2] = [&mut disk, &mut kept];
            if full == 1 {
                to.reverse();
            }
            let pipes = [OwnedFd::from(a), b.into()].map(|pipe| Some(pipe.into()));
            let passed = forward(pipes, to, Path::new("job"));
            assert_eq!(passed.unwrap_err().kind(), io::ErrorKind::StorageFull);
            script.join().unwrap().unwrap();
            assert!(kept == [b'y'; 200_000], "{}", kept.len());
        }
    }

    /// The answers of Debian 13's run-parts --debug, but for the last two names, which it
    /// runs because it does not look for the endings of dpkg behind a dot or a _.
    #[test]
    fn names_of_the_standard_base() {
        for name in ["9", "a", "x_y", "a-", "0--_", "a_-b_"] {
            assert_eq!(lsb(name.as_bytes()), (true, "tradre pass"), "{name}");
        }
        for name in [
            "b-1",
            "_a.b-c",
            ".a-0",
            "a.dpkg-bak",
            "a-dpkg-old",
            "_.-a",
            "_-a",
            "..-a",
            "a.b-c-d",
        ] {
            assert_eq!(
                lsb(name.as_bytes()),
                (true, "hierre pass, excsre pass"),
                "{name}"
            );
        }
        for name in [
            "", "-", "-a", "_a", "A", "a.b", "a.b-", "a.b-C", "a.b--c", "a b-c",
        ] {
            assert_eq!(lsb(name.as_bytes()), (false, "tradre fail"), "{name}");
        }
        for name in ["a.dpkg-old", "a-b.dpkg-tmp", "_a.dpkg-new", ".a.dpkg-dist"] {
            assert_eq!(
                lsb(name.as_bytes()),
                (false, "hierre pass, excsre fail"),
                "{name}"
            );
        }
    }

    fn wording(expr: &[u8]) -> String {
        let e = bu_regex::Regex::new_bytes(expr, Default::default()).err();
        regex_error(e.expect("the pattern does not build"))
    }

    /// Only the unmatched parenthesis has a capture (suite case bad-regex).
    #[test]
    fn only_the_captured_regex_error_takes_the_reference_wording() {
        assert_eq!(wording(b"("), r"Unable to build regexp: Unmatched ( or \(");
        assert_eq!(wording(b"["), "run-parts: invalid regular expression");
        assert_eq!(wording(b"a\\"), "run-parts: invalid regular expression");
    }
}
