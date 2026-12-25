//! Where the numbers of damaged blocks come from: a file, or a test of the device.
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Error, Result},
    process::{Command, Stdio},
};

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
    let done = test
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|e| Error::other(format!("badblocks: {}", bu_diag::file_error(&e))))?;
    if !done.status.success() {
        return Err(Error::other("badblocks did not test all blocks"));
    }
    Ok(numbers(&done.stdout))
}

#[test]
fn a_line_counts_for_the_number_that_it_begins_with() {
    assert_eq!(numbers(b"7000\n 12 13 a\n#x\n\n5"), [7000, 12, 5]);
}
