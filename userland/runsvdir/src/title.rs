//! The log that ps shows. A process can only change its own arguments by
//! starting its program again, so a helper holds the latest messages there
//! and does that for each new one, and runsvdir itself stays as it is.
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, ExitCode, Stdio},
};

/// The helper's first argument.
pub const FLAG: &str = "--log";
pub const LEAST: usize = 7;
/// Old messages move out of sight, a dot at a time.
const QUIET_MS: i32 = 15 * 60 * 1000;

fn helper(text: &OsStr) -> io::Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg0("runsvdir").arg(FLAG).arg(text);
    Ok(cmd)
}

/// Send standard error, which every runsv inherits, to a new helper.
pub fn start(dir: &Path, text: &OsStr) -> io::Result<()> {
    let (reader, writer) = io::pipe()?;
    helper(text)?
        .current_dir(dir)
        .stdin(reader)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    bu_sys::launch::redirect(&writer, 2)
}

/// The text after `new` came in: the same length, with the oldest gone.
pub fn scroll(text: &[u8], new: &[u8]) -> Vec<u8> {
    let new = new.iter().map(|&b| match b {
        b' '..=b'~' => b,
        _ => b' ',
    });
    let all: Vec<u8> = text.iter().copied().chain(new).collect();
    all[all.len() - text.len()..].to_vec()
}

pub fn hold(text: &OsStr) -> ExitCode {
    let mut bytes = [0; 4096];
    let stdin = io::stdin();
    let new = match bu_sys::terminal::poll_inputs(&[stdin.as_fd()], QUIET_MS) {
        Ok(ready) if ready == [false] => b".".as_slice(),
        // Std would keep what it reads ahead, which the next helper needs.
        _ => match bu_sys::shell::read(0, &mut bytes) {
            Ok(0) => return ExitCode::SUCCESS,
            Ok(n) => &bytes[..n],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => b"",
            Err(_) => return ExitCode::FAILURE,
        },
    };
    let text = OsString::from_vec(scroll(text.as_bytes(), new));
    if let Ok(mut cmd) = helper(&text) {
        let _ = cmd.exec();
    }
    // Keep reading without a new title, so runsvdir never blocks or fails.
    let _ = io::copy(&mut stdin.lock().by_ref(), &mut io::sink());
    ExitCode::FAILURE
}

#[test]
fn the_newest_messages_stay() {
    assert_eq!(scroll(b"log: ....", b"runsv a\n"), b".runsv a ");
    assert_eq!(scroll(b".......", b"a long message"), b"message");
}
