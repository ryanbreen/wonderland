//! Programs beside ours that do a part of the work for them: each at one fixed path that only
//! root can change, because commands with more rights than their user start them too.
use crate::accounts::session::Secret;
use std::{
    ffi::OsStr,
    fs, io,
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Whether nobody but root can put something else in the place of a file.
fn is_roots(path: &Path) -> bool {
    path.ancestors().all(|path| fs::metadata(path).is_ok_and(|own| own.uid() == 0 && own.mode() & 0o022 == 0))
}
/// The program of a fixed path, which can be a link. The error says that there is none, or that
/// others than root can change it.
pub fn find(path: &str) -> io::Result<PathBuf> {
    let path = Path::new(path);
    let whole = fs::canonicalize(path)?;
    let folder = fs::canonicalize(path.parent().unwrap_or(path))?;
    let is_program = fs::metadata(&whole)?.is_file() && fs::metadata(&whole)?.mode() & 0o111 != 0;
    match is_program && is_roots(&folder) && is_roots(&whole) {
        // By this path, no link leads elsewhere later. A program that goes by its name keeps that.
        true => Ok(folder.join(path.file_name().unwrap_or_default())),
        false => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

/// What a program said.
pub struct Answer {
    /// Its exit status, 128 and the number of a signal that ended it, or none if the caller
    /// ignores SIGCHLD.
    pub status: Option<i32>,
    pub output: Secret,
}
/// Run a program that `find` found, with `variables` as its whole environment. The request is
/// at most a page long, and the answer at most `most` bytes.
pub fn ask(
    program: &Path,
    arguments: &[&OsStr],
    variables: &[(&str, &OsStr)],
    request: &[u8],
    most: usize,
) -> io::Result<Answer> {
    // The request is in the pipe before the program starts. So one that ends early sends no
    // SIGPIPE, and the write cannot wait.
    if request.len() > 4096 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (input, mut from) = io::pipe()?;
    from.write_all(request)?;
    drop(from);
    let mut command = Command::new(program);
    command.args(arguments).env_clear().envs(variables.iter().copied()).current_dir("/");
    let mut child = command.stdin(input).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    // A buffer that grows would leave copies of a secret.
    let mut output = Secret(Vec::with_capacity(most.min(4096) + 1));
    let heard = match child.stdout.take() {
        Some(from) => from.take(most as u64 + 1).read_to_end(&mut output.0),
        None => Ok(0),
    };
    let status = match child.wait() {
        Ok(status) => status.code().or(status.signal().map(|signal| 128 + signal)),
        Err(_) => None,
    };
    if heard? > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Answer { status, output })
}

/// The system's own getent(1), which has the modules of every source.
const GETENT: &str = "/usr/bin/getent";
/// What tells our own getent that another program of ours asks. It could only ask itself for a
/// source that is not ours, and so it gives this status instead.
pub const ASKED: &str = "WONDERLAND_GETENT";
pub const NOT_OURS: u8 = 125;

/// What resolv.conf(5) and resolver(3) have in the environment.
const RESOLVER: [&str; 2] = ["LOCALDOMAIN", "RES_OPTIONS"];

/// What the system's own getent(1) says, or nothing if it does not have it. The first word of
/// the question is the name of a table. One about hosts comes with what the caller's environment
/// says about their names. The error for a system without a getent of its own is
/// NotFound.
pub fn getent(options: &[&[u8]], question: &[&[u8]], most: usize) -> io::Result<Option<Vec<u8>>> {
    let gone = || io::Error::from(io::ErrorKind::NotFound);
    let program = find(if cfg!(test) { "/no-getent" } else { GETENT }).map_err(|_| gone())?;
    let end: &[&[u8]] = &[b"--"];
    let words = options.iter().chain(end).chain(question);
    let words: Vec<_> = words.map(|word| OsStr::from_bytes(word)).collect();
    let is_host = question.first().is_some_and(|table| table.starts_with(b"ahosts") || *table == b"hosts");
    let rules = RESOLVER.iter().filter(|_| is_host).filter_map(|name| Some((*name, std::env::var_os(name)?)));
    let rules: Vec<_> = rules.collect();
    let mut variables = vec![("LC_ALL", OsStr::new("C")), (ASKED, OsStr::new("1"))];
    variables.extend(rules.iter().map(|(name, value)| (*name, &value[..])));
    let mut said = ask(&program, &words, &variables, b"", most)?;
    match said.status {
        Some(0) => Ok(Some(std::mem::take(&mut said.output.0))),
        // Without a status, what came is an answer if its last line is whole.
        None if said.output.0.ends_with(b"\n") => Ok(Some(std::mem::take(&mut said.output.0))),
        Some(2) => Ok(None),
        Some(status) if status == i32::from(NOT_OURS) => Err(gone()),
        _ => Err(io::Error::other(format!("{GETENT} failed"))),
    }
}

#[cfg(all(test, unix, not(target_os = "breenix")))]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_that_only_root_can_change() {
        assert_eq!(find("/bin/cat").unwrap().file_name().unwrap(), "cat");
        let own = std::env::temp_dir().join(format!("bu-helper-{}", std::process::id()));
        fs::copy("/bin/cat", &own).unwrap();
        assert!(find(own.to_str().unwrap()).is_err());
        fs::remove_file(own).unwrap();
        for none in ["/bin", "/etc/passwd", "/bin/no-such-program"] {
            assert!(find(none).is_err(), "{none}");
        }
    }
    #[test]
    fn a_request_and_its_answer() {
        let ask = |text: &str, request: &[u8]| {
            ask(Path::new("/bin/sh"), &["-c".as_ref(), text.as_ref()], &[("A", "b".as_ref())], request, 9)
        };
        let told = ask("cat; echo $A$HOME; pwd; exit 3", b"what").unwrap();
        assert_eq!((told.status, &told.output.0[..]), (Some(3), &b"whatb\n/\n"[..]));
        assert!(ask("echo 0123456789", b"").is_err());
        assert_eq!(ask("kill -9 $$", &[b'a'; 4096]).unwrap().status, Some(137));
        assert!(ask("true", &[b'a'; 4097]).is_err());
    }
}
