//! The changes that another comparison program lists in the normal format.
use bu_sys::ScratchFile;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    ops::Range,
    os::unix::ffi::OsStrExt,
    process::{Command, ExitStatus, Stdio},
};

pub type Edit = (Range<usize>, Range<usize>);

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// The program did not run, or did not succeed.
    Failed(String),
    /// The first line that is not part of a listing.
    Said(Vec<u8>),
}

/// Whether opening the name again reads the same bytes again. A pipe gives them
/// once, and what /dev/fd names can go on where the last reader stopped.
fn rereadable(name: &OsStr) -> bool {
    !name.as_bytes().starts_with(b"/dev/") && std::fs::metadata(name).is_ok_and(|m| m.is_file())
}

/// Run `program`, for the command `command`, on two operands whose contents were
/// read already. An operand of '-' is the program's standard input. The program
/// gets a copy of what cannot be read twice.
pub fn compare_with(
    command: &str,
    program: &OsStr,
    options: &[&OsStr],
    operands: [(&OsStr, &[u8]); 2],
) -> io::Result<Result<Vec<Edit>, Refusal>> {
    let copy = |n: usize| {
        let name = format!("{command}.{}.{n}", std::process::id());
        let (guard, mut file) = ScratchFile::create(std::env::temp_dir().join(name))?;
        file.write_all(operands[n].1)?;
        Ok::<_, io::Error>(guard)
    };
    let mut input = Stdio::inherit();
    let mut copies = [None, None];
    for (n, (name, _)) in operands.iter().enumerate() {
        if *name != "-" {
            copies[n] = (!rereadable(name)).then(|| copy(n)).transpose()?;
        } else if n == 0 || operands[0].0 != "-" {
            input = File::open(copy(n)?.path())?.into();
        }
    }
    let names = [0, 1].map(|n| {
        let copy = copies[n].as_ref();
        copy.map_or(operands[n].0, |copy| copy.path().as_os_str())
    });
    let args = options
        .iter()
        .copied()
        .chain([OsStr::new("--")])
        .chain(names);
    let lines = operands.map(|(_, text)| text.split_inclusive(|&b| b == b'\n').count());
    Ok(
        consult(program, args, input, lines).map_err(|refusal| match refusal {
            // The caller knows the operand, and not the name of its copy.
            Refusal::Said(mut line) => {
                for (name, (operand, _)) in names.into_iter().zip(operands) {
                    line = replace(&line, name.as_bytes(), operand.as_bytes());
                }
                Refusal::Said(line)
            }
            failed => failed,
        }),
    )
}

fn said(program: &OsStr, what: &str) -> String {
    format!("subsidiary program '{}' {what}", program.to_string_lossy())
}

/// What is wrong with a run of `program`, which may end with a status up to `most`.
pub fn failure(program: &OsStr, run: io::Result<ExitStatus>, most: i32) -> Option<String> {
    let what = match run.map(|status| status.code()) {
        Ok(Some(code)) if code <= most => return None,
        // A shell ends with these where it cannot run a program.
        Ok(Some(127)) => "not found",
        Ok(Some(126)) => "could not be invoked",
        Ok(Some(code)) => &format!("failed (exit status {code})"),
        Ok(None) => "failed",
        Err(e) if e.kind() == io::ErrorKind::NotFound => "not found",
        Err(_) => "could not be invoked",
    };
    Some(said(program, what))
}

/// Put `to` in the first place that has `from`.
fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    match text.windows(from.len()).position(|part| part == from) {
        Some(at) => [&text[..at], to, &text[at + from.len()..]].concat(),
        None => text.to_vec(),
    }
}

/// Run `program` and read the changes it lists. `lines` counts the lines of
/// the two files. A listing that does not fit them is refused.
fn consult<'a>(
    program: &OsStr,
    args: impl IntoIterator<Item = &'a OsStr>,
    input: Stdio,
    lines: [usize; 2],
) -> Result<Vec<Edit>, Refusal> {
    let mut text = Vec::new();
    let run = Command::new(program)
        .args(args)
        .stdin(input)
        .stderr(Stdio::inherit())
        .output()
        .map(|run| {
            text = run.stdout;
            run.status
        });
    if let Some(reason) = failure(program, run, 1) {
        return Err(Refusal::Failed(reason));
    }
    let edits = listing(&text).map_err(|line| Refusal::Said(line.to_vec()))?;
    let mut last = [0; 2];
    for (old, new) in &edits {
        if old.start < last[0] || new.start < last[1] || old.end > lines[0] || new.end > lines[1] {
            return Err(Refusal::Failed(said(
                program,
                "listed changes that do not fit the files",
            )));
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
