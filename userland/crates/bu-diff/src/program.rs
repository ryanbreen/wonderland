//! The changes that another comparison program lists in the normal format.
use std::{
    ffi::OsStr,
    io,
    ops::Range,
    process::{Command, Stdio},
};

pub type Edit = (Range<usize>, Range<usize>);

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// The program did not run, or did not succeed.
    Failed(String),
    /// The first line that is not part of a listing.
    Said(Vec<u8>),
}

/// Run `program` and read the changes it lists. `lines` counts the lines of
/// the two files. A listing that does not fit them is refused.
pub fn consult<'a>(
    program: &OsStr,
    args: impl IntoIterator<Item = &'a OsStr>,
    input: Stdio,
    lines: [usize; 2],
) -> Result<Vec<Edit>, Refusal> {
    let failed = |what: &str| {
        let name = program.to_string_lossy();
        Refusal::Failed(format!("subsidiary program '{name}' {what}"))
    };
    let run = Command::new(program)
        .args(args)
        .stdin(input)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| {
            failed(match e.kind() {
                io::ErrorKind::NotFound => "not found",
                _ => "could not be invoked",
            })
        })?;
    match run.status.code() {
        Some(0 | 1) => {}
        Some(code) => return Err(failed(&format!("failed (exit status {code})"))),
        None => return Err(failed("failed")),
    }
    let edits = listing(&run.stdout).map_err(|line| Refusal::Said(line.to_vec()))?;
    let mut last = [0; 2];
    for (old, new) in &edits {
        if old.start < last[0] || new.start < last[1] || old.end > lines[0] || new.end > lines[1] {
            return Err(failed("listed changes that do not fit the files"));
        }
        last = [old.end, new.end];
    }
    Ok(edits)
}

fn listing(text: &[u8]) -> Result<Vec<Edit>, &[u8]> {
    let mut edits = Vec::new();
    for line in text.split_inclusive(|&b| b == b'\n') {
        if matches!(
            line,
            [b'<' | b'>', b' ' | b'\t', ..] | b"---\n" | [b'\\', b' ', ..]
        ) {
            continue;
        }
        edits.push(command(line).ok_or(line)?);
    }
    Ok(edits)
}

/// A line such as "3,4c5", "3a4", or "3,4d2".
fn command(line: &[u8]) -> Option<Edit> {
    let line = std::str::from_utf8(line).ok()?.trim_end();
    let at = line.find(['a', 'c', 'd'])?;
    let range = |text: &str, empty: bool| -> Option<Range<usize>> {
        let (first, last) = text.split_once(',').unwrap_or((text, text));
        let (first, last): (usize, usize) = (first.parse().ok()?, last.parse().ok()?);
        if empty {
            return (first == last).then_some(first..first);
        }
        (first > 0 && first <= last).then(|| first - 1..last)
    };
    let kind = &line[at..=at];
    Some((
        range(&line[..at], kind == "a")?,
        range(&line[at + 1..], kind == "d")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_normal_format() {
        let text =
            b"1c1,2\n< a\n---\n> b\n> c\n\\ No newline at end of file\n4a6\n> \n7,8d8\n< x\n< y\n";
        assert_eq!(
            listing(text),
            Ok(vec![(0..1, 0..2), (4..4, 5..6), (6..8, 8..8)])
        );
        for wrong in ["hi\n", "0c1\n", "2,1c1\n", "1,2a3\n", "c\n", "1c\n"] {
            assert_eq!(listing(wrong.as_bytes()), Err(wrong.as_bytes()));
        }
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let ask = |script: &str| {
            consult(
                OsStr::new("sh"),
                ["-c", script].map(OsStr::new),
                Stdio::null(),
                [2, 2],
            )
        };
        assert_eq!(ask("echo 2c2; exit 1"), Ok(vec![(1..2, 1..2)]));
        for (script, reason) in [
            ("exit 7", "subsidiary program 'sh' failed (exit status 7)"),
            ("kill -9 $$", "subsidiary program 'sh' failed"),
        ] {
            assert_eq!(ask(script), Err(Refusal::Failed(reason.into())));
        }
        assert_eq!(
            ask("echo 1c1; echo hello"),
            Err(Refusal::Said(b"hello\n".to_vec()))
        );
        for listed in ["3c1", "1c3", "2c2; echo 1c1"] {
            assert!(matches!(
                ask(&format!("echo {listed}; exit 1")),
                Err(Refusal::Failed(_))
            ));
        }
    }
}
