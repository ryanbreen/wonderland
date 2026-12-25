//! Where the numbers of damaged blocks come from: a file, or a test of the device.
use crate::progress::wanted;
use bu_sys::{process::kill, signal::SIGTERM};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Error, Result},
    process::{Command, Stdio},
    sync::mpsc::{channel, RecvTimeoutError},
    thread,
    time::Duration,
};

/// How often to look whether a signal ended the check while badblocks runs.
const LOOK: Duration = Duration::from_millis(100);

/// The number that each line begins with. Other lines say nothing.
fn numbers(text: &[u8]) -> Vec<usize> {
    text.split(|&b| b == b'\n')
        .filter_map(|line| {
            let line = line.trim_ascii_start();
            let end = line.iter().position(|b| !b.is_ascii_digit());
            let digits = &line[..end.unwrap_or(line.len())];
            std::str::from_utf8(digits).ok()?.parse().ok()
        })
        .collect()
}
pub fn listed(path: &OsStr) -> io::Result<Vec<usize>> {
    Ok(numbers(&std::fs::read(path)?))
}
/// Have badblocks(8) test every block of the volume, by reading alone or by
/// writing as well. It shows how far it is unless it should be quiet. The open
/// file is the claim on the device, for a test that writes.
pub fn sought(
    device: &OsStr,
    held: &File,
    size: usize,
    blocks: usize,
    write: bool,
    quiet: bool,
) -> Result<Vec<usize>> {
    let mut test = Command::new("badblocks");
    test.args(["-b", &size.to_string()]);
    if write {
        test.args(["-n", "-X"]).stdin(held.try_clone()?);
    }
    if quiet {
        test.stderr(Stdio::null());
    } else {
        test.arg("-s");
    }
    test.arg("--").arg(device).arg((blocks - 1).to_string());
    let failed = |e: Error| Error::other(format!("badblocks: {}", bu_diag::file_error(&e)));
    let child = test.stdout(Stdio::piped()).spawn().map_err(failed)?;
    let pid = child.id() as i32;
    let (end, ended) = channel();
    thread::spawn(move || {
        let _ = end.send(child.wait_with_output());
    });
    let mut told = false;
    let done = loop {
        match ended.recv_timeout(LOOK) {
            Ok(done) => break done.map_err(failed)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Error::other("badblocks was lost")),
        }
        if !told && wanted().is_err() {
            // It puts back what it tests before it ends.
            told = true;
            let _ = kill(pid, SIGTERM);
        }
    };
    wanted()?;
    if !done.status.success() {
        return Err(Error::other("badblocks did not test all blocks"));
    }
    Ok(numbers(&done.stdout))
}

#[test]
fn a_line_counts_for_the_number_that_it_begins_with() {
    assert_eq!(numbers(b"7000\n 12 13 a\n#x\n\n5"), [7000, 12, 5]);
}
