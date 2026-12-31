//! The scripts of System V's init in /etc/init.d, and the units of systemd where that runs.
use crate::{control, control_with, NAME};
use bu_service::safe;
use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const FOLDER: &str = "/etc/init.d";

/// What a script gets of the environment, each empty if it is not set.
const KEPT: &[&str] = &[
    "LANG",
    "LANGUAGE",
    "LC_CTYPE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_COLLATE",
    "LC_MONETARY",
    "LC_MESSAGES",
    "LC_PAPER",
    "LC_NAME",
    "LC_ADDRESS",
    "LC_TELEPHONE",
    "LC_MEASUREMENT",
    "LC_IDENTIFICATION",
    "LC_ALL",
    "PATH",
    "TERM",
];

/// Files in the folder that are no service.
const OTHERS: &[&str] = &[
    "README",
    "functions",
    "halt",
    "killall",
    "kudzu",
    "linuxconf",
    "rc",
    "rcS",
    "reboot",
    "single",
    "skeleton",
];

fn runs(path: &Path) -> bool {
    const EXECUTE: u32 = 1;
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    bu_sys::check_access(bytes, EXECUTE).is_ok()
}

fn command(program: &Path, folder: &str) -> Command {
    let mut command = Command::new(program);
    command.env_clear().current_dir(folder);
    for name in KEPT {
        command.env(name, std::env::var_os(name).unwrap_or_default());
    }
    command
}

/// The same for a file that has no `#!` line, which only a shell can run.
fn by_shell(script: &Path, folder: &str) -> Command {
    let mut command = command(Path::new("/bin/sh"), folder);
    command.arg(script);
    command
}

fn no_program(e: &io::Error) -> bool {
    const ENOEXEC: i32 = 8;
    e.raw_os_error() == Some(ENOEXEC)
}

/// Becomes the script. It returns only if that fails.
fn become_script(script: &Path, words: &[&str]) -> ExitCode {
    let mut e = command(script, "/").args(words).exec();
    if no_program(&e) {
        e = by_shell(script, "/").args(words).exec();
    }
    let reason = bu_sys::errno::reason(&e);
    bu_sys::eprintln!("{NAME}: {}: {reason}", safe(&script.to_string_lossy()));
    ExitCode::from(126)
}

/// Whether what a script printed has the word `usage:`, and whether it printed anything.
fn listen(mut from: impl Read) -> io::Result<(bool, bool)> {
    const WORD: &[u8] = b"usage:";
    let mut buffer = [0; 8192];
    let (mut usage, mut any) = (false, false);
    // The end of the last piece is kept, as the word may lie over the border.
    let mut kept = 0;
    loop {
        let count = match from.read(&mut buffer[kept..]) {
            Ok(0) => return Ok((usage, any)),
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let filled = kept + count;
        any |= buffer[kept..filled].iter().any(|&b| b != b'\n');
        let mut places = buffer[..filled].windows(WORD.len());
        usage |= places.any(|place| place.eq_ignore_ascii_case(WORD));
        let start = filled.saturating_sub(WORD.len() - 1);
        buffer.copy_within(start..filled, 0);
        kept = filled - start;
    }
}

/// What a script says when it is asked for its state: `+`, `-`, or `?` if it does not know that.
fn state(script: &Path) -> char {
    let ask = |mut command: Command| -> io::Result<char> {
        let (from, to) = io::pipe()?;
        command.arg("status").stdout(to.try_clone()?).stderr(to);
        let mut child = command.spawn()?;
        drop(command);
        let (usage, any) = listen(from)?;
        let good = child.wait()?.success();
        Ok(match (usage, good && any) {
            (true, _) => '?',
            (_, true) => '+',
            _ => '-',
        })
    };
    let done = match ask(command(script, FOLDER)) {
        Err(e) if no_program(&e) => ask(by_shell(script, FOLDER)),
        done => done,
    };
    done.unwrap_or('-')
}

pub fn all() -> ExitCode {
    let Ok(folder) = std::fs::read_dir(FOLDER) else {
        return ExitCode::SUCCESS;
    };
    let names = folder.flatten().map(|entry| entry.file_name());
    let mut names: Vec<_> = names
        .filter(|name| {
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && !name.ends_with(".dpkg-old")
                && !name.ends_with(".dpkg-dist")
                && !OTHERS.contains(&&*name)
        })
        .collect();
    names.sort();
    for name in names {
        let script = Path::new(FOLDER).join(&name);
        if script.is_dir() || !runs(&script) {
            continue;
        }
        let line = |mark| format!(" [ {mark} ]  {}", safe(&name.to_string_lossy()));
        match state(&script) {
            '?' => bu_sys::eprintln!("{}", line('?')),
            mark => bu_sys::println!("{}", line(mark)),
        }
    }
    ExitCode::SUCCESS
}

/// Whether systemd runs the services here: sd_booted(3).
fn systemd() -> bool {
    let folder = std::fs::symlink_metadata("/run/systemd/system");
    folder.is_ok_and(|data| data.is_dir())
}

/// Whether a word is the name of a file in the folder, and no way to one elsewhere.
fn is_name(word: &str) -> bool {
    !word.is_empty() && !word.contains('/') && word != "." && word != ".."
}

pub fn run(name: &str, words: &[&str]) -> ExitCode {
    if !is_name(name) {
        bu_sys::eprintln!("{}: unrecognized service", safe(name));
        return ExitCode::FAILURE;
    }
    let verb = words.first().copied().unwrap_or_default();
    let restarts = words == ["--full-restart"];
    if systemd() {
        match verb {
            _ if restarts => return control("restart", name),
            "start" | "stop" | "status" | "restart" | "try-restart" => return control(verb, name),
            "reload" | "force-reload" if systemctl::can_reload(name) => {
                // As the original, it does not wait for a reload in a system that is not well,
                // where a job may never end.
                let waits = verb == "force-reload" || systemctl::all_well();
                let more = if waits { &[][..] } else { &["--no-block"] };
                return control_with("reload", more, name);
            }
            "force-reload" => return control("restart", name),
            // A unit that cannot reload may have a script that does.
            _ => {}
        }
    }
    let script = PathBuf::from(format!("{FOLDER}/{name}"));
    if !runs(&script) {
        bu_sys::eprintln!("{}: unrecognized service", safe(name));
        return ExitCode::FAILURE;
    }
    if !restarts {
        // A command of nothing is none.
        let words = if verb.is_empty() { &[][..] } else { words };
        return become_script(&script, words);
    }
    let mut stop = command(&script, "/");
    let mut done = stop.arg("stop").status();
    if done.as_ref().is_err_and(no_program) {
        done = by_shell(&script, "/").arg("stop").status();
    }
    // One that did not run needs no stop, so how that went does not matter.
    if let Err(e) = done {
        let reason = bu_sys::errno::reason(&e);
        bu_sys::eprintln!("{NAME}: {}: {reason}", safe(&script.to_string_lossy()));
        return ExitCode::from(126);
    }
    become_script(&script, &["start"])
}

#[test]
fn a_service_is_a_file_in_the_folder() {
    for (word, good) in [
        ("web", true),
        ("..web", true),
        ("", false),
        (".", false),
        ("..", false),
        ("../../srv/x", false),
        ("/srv/x", false),
        ("sub/x", false),
    ] {
        assert_eq!(is_name(word), good, "{word}");
    }
}

#[test]
fn the_word_is_found_over_the_border_of_two_pieces() {
    struct Pieces(Vec<Vec<u8>>);
    impl Read for Pieces {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            let piece = self.0.pop().unwrap_or_default();
            to[..piece.len()].copy_from_slice(&piece);
            Ok(piece.len())
        }
    }
    let read = |pieces: &[&[u8]]| {
        listen(Pieces(pieces.iter().rev().map(|p| p.to_vec()).collect())).unwrap()
    };
    assert_eq!(read(&[b"x Us", b"a", b"GE: y"]), (true, true));
    assert_eq!(read(&[&[b'a'; 8192], b"usage"]), (false, true));
    assert_eq!(read(&[b"\n", b"\n"]), (false, false));
}
