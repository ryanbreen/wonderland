use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;

pub const MAX_OUTPUT: usize = 1024 * 1024;

pub struct Goldens {
    pub tree: Option<Vec<u8>>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub status: String,
}

impl Goldens {
    /// What the reference wrote for a case, and how it ended: `N` or `signal:N`.
    pub fn load(suite: &Path, case: &str) -> Result<Self, String> {
        let read = |kind: &str| {
            let path = suite.join("golden").join(format!("{case}.{kind}"));
            let bytes = read_output(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok::<_, String>((path, bytes))
        };
        let text = |kind: &str| {
            let (path, bytes) = read(kind)?;
            expand_versions(suite, bytes).map_err(|e| format!("{}: {e}", path.display()))
        };
        let (out, err) = (text("out")?, text("err")?);
        let (path, line) = read("status")?;
        let status = std::str::from_utf8(&line)
            .ok()
            .and_then(|line| line.strip_suffix('\n'))
            .filter(|status| ends(status))
            .ok_or_else(|| format!("{}: not a status, or signal:N, and a newline", path.display()))?;
        Ok(Self { tree: None, out, err, status: status.into() })
    }

    pub fn for_case(suite: &Path, case: &crate::Case) -> Result<Self, String> {
        let mut golden = Self::load(suite, &case.id)?;
        if !case.tree.is_empty() {
            let path = suite.join("golden").join(format!("{}.tree", case.id));
            golden.tree = Some(read_output(&path).map_err(|e| format!("{}: {e}", path.display()))?);
        }
        Ok(golden)
    }

    pub fn compare_tree(&self, case: &crate::Case, root: &Path) -> Result<Option<String>, String> {
        if let Some(expected) = &self.tree {
            let actual = case
                .record_tree(root)
                .map_err(|e| format!("output tree: {e}"))?;
            return Ok((*expected != actual).then(|| diff("tree", expected, &actual)));
        }
        Ok(None)
    }
}

/// Whether this says how a program can end.
fn ends(status: &str) -> bool {
    let (digits, least) = match status.strip_prefix("signal:") {
        Some(digits) => (digits, 1),
        None => (status, 0),
    };
    // One spelling for each number, since statuses are compared as text.
    digits
        .parse::<u8>()
        .is_ok_and(|number| number >= least && number.to_string() == digits)
}

fn read_output(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_OUTPUT {
        return Err(io::Error::other(format!("more than {MAX_OUTPUT} bytes")));
    }
    Ok(bytes)
}

/// Say where a run differs from its golden, in the first of its two outputs and its status
/// that does.
pub fn first_difference(
    expected_out: &[u8],
    actual_out: &[u8],
    expected_err: &[u8],
    actual_err: &[u8],
    expected_status: &str,
    actual_status: &str,
) -> Option<String> {
    for (stream, want, got) in [
        ("out", expected_out, actual_out),
        ("err", expected_err, actual_err),
    ] {
        if want != got {
            return Some(diff(stream, want, got));
        }
    }
    let line = |status: &str| format!("{status}\n").into_bytes();
    (expected_status != actual_status)
        .then(|| diff("status", &line(expected_status), &line(actual_status)))
}

/// How many equal lines to show on each side of the ones that differ.
const CONTEXT: usize = 2;

/// Two different outputs as one hunk of `diff -u` (POSIX diff, "Diff -u Output Format"),
/// from the first line that differs to the last. Of bytes that are no text, where they
/// first differ, and what is there.
fn diff(stream: &str, want: &[u8], got: &[u8]) -> String {
    let (Ok(want_text), Ok(got_text)) = (std::str::from_utf8(want), std::str::from_utf8(got)) else {
        return diff_bytes(stream, want, got);
    };
    let want: Vec<&str> = want_text.split_inclusive('\n').collect();
    let got: Vec<&str> = got_text.split_inclusive('\n').collect();
    let same = |(a, b): &(&&str, &&str)| a == b;
    let before = want.iter().zip(&got).take_while(same).count();
    let after = want[before..].iter().rev().zip(got[before..].iter().rev()).take_while(same).count();
    let first = before.saturating_sub(CONTEXT);
    let shown = after.min(CONTEXT);
    let ends = [want.len() - after, got.len() - after];
    let range = |end: usize| match end + shown - first {
        1 => format!("{}", first + 1),
        // An empty range names the line before it.
        0 => format!("{first},0"),
        count => format!("{},{count}", first + 1),
    };
    let mut out = format!(
        "--- expected.{stream}\n+++ actual.{stream}\n@@ -{} +{} @@\n",
        range(ends[0]),
        range(ends[1])
    );
    let parts = [
        (' ', &want[first..before]),
        ('-', &want[before..ends[0]]),
        ('+', &got[before..ends[1]]),
        (' ', &want[ends[0]..ends[0] + shown]),
    ];
    for (mark, lines) in parts {
        for line in lines {
            out.push(mark);
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    out
}

fn diff_bytes(stream: &str, want: &[u8], got: &[u8]) -> String {
    const SHOWN: usize = 16;
    let at = want.iter().zip(got).take_while(|(a, b)| a == b).count();
    let bytes = |side: &[u8]| {
        let rest = &side[at..];
        let mut text = String::new();
        for byte in rest.iter().take(SHOWN) {
            let _ = write!(text, " {byte:02x}");
        }
        text.push_str(if rest.len() > SHOWN { " ..." } else { " and the end" });
        text
    };
    format!(
        "expected.{stream} and actual.{stream} differ at offset {at}\n-{}\n+{}\n",
        bytes(want),
        bytes(got)
    )
}

/// Put `{prog}` where a program names itself in its diagnostics, so that they are the same
/// wherever it lies. It does so as `binary` or as the last part of that. The same word in
/// another place, as in a quoted operand, is not the program's own name and stays.
pub fn normalize_stderr(bytes: &[u8], binary: &Path) -> Vec<u8> {
    let whole = binary.as_os_str().as_encoded_bytes();
    let last = binary.file_name().map_or(whole, |name| name.as_encoded_bytes());
    let mut out = Vec::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        let mut from = 0;
        for name in own_names(line, [whole, last]) {
            out.extend_from_slice(&line[from..name.start]);
            out.extend_from_slice(PROGRAM);
            from = name.end;
        }
        out.extend_from_slice(&line[from..]);
    }
    // Some usage lines suggest more than --help, by the path only and once in an output.
    for option in [&b" --usage'"[..], b" --quoting-style=help'"] {
        let hint = [b"'", whole, option].concat();
        if let Some(at) = find(&out, &hint) {
            out.splice(at + 1..at + 1 + whole.len(), PROGRAM.iter().copied());
        }
    }
    out
}

const PROGRAM: &[u8] = b"{prog}";

/// Where a program names itself in a line of its diagnostics.
fn own_names(line: &[u8], names: [&[u8]; 2]) -> Vec<Range<usize>> {
    const KERNEL: &[u8] = b" may be used only on a SELinux kernel";
    // A name that has `before` and `after` around it, the first of which is at `at`.
    let named = |at: usize, before: &[u8], after: &[u8]| {
        let start = at + before.len();
        let text = line[at..].strip_prefix(before)?;
        let is_here = |name: &&[u8]| text.strip_prefix(*name).is_some_and(|rest| rest.starts_with(after));
        let name = names.into_iter().find(is_here)?;
        Some(start..start + name.len())
    };
    let mut found = Vec::new();
    let mut speaker = named(0, b"", b":");
    if speaker.is_none() {
        found.extend(named(0, b"Try '", b" --help'"));
    }
    loop {
        if let Some(name) = speaker {
            let at = name.end;
            let alone = |name: &Range<usize>| matches!(&line[name.end + KERNEL.len()..], b"" | b"\n");
            let second = named(at, b": Try '", b" --help'")
                .or_else(|| named(at, b": missing operand after '", b"'"))
                .or_else(|| named(at, b": ", KERNEL).filter(alone));
            found.push(name);
            found.extend(second);
        }
        // The answer to a question ends no line, so the next message comes after it.
        let from = found.last().map_or(0, |name| name.end);
        speaker = (from..line.len()).find_map(|at| named(at, b"? ", b": "));
        if speaker.is_none() {
            return found;
        }
    }
}

fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    text.windows(part.len()).position(|window| window == part)
}

/// Replace each `{version:PACKAGE}` with the version in that package's manifest.
/// Packages sit beside the one that holds the suite, two levels up.
pub fn expand_versions(suite: &Path, text: Vec<u8>) -> Result<Vec<u8>, String> {
    const OPEN: &[u8] = b"{version:";
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_slice();
    while let Some(at) = rest.windows(OPEN.len()).position(|w| w == OPEN) {
        out.extend_from_slice(&rest[..at]);
        let tail = &rest[at + OPEN.len()..];
        let name = tail
            .split(|&b| b == b'}')
            .next()
            .filter(|name| name.len() < tail.len())
            .and_then(|name| std::str::from_utf8(name).ok())
            .filter(|name| crate::package_name(name))
            .ok_or("golden names an invalid package in {version:}")?;
        out.extend_from_slice(package_version(suite, name)?.as_bytes());
        rest = &tail[name.len() + 1..];
    }
    out.extend_from_slice(rest);
    Ok(out)
}

fn package_version(suite: &Path, name: &str) -> Result<String, String> {
    let path = suite.join("../..").join(name).join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .map(Into::into)
        .ok_or_else(|| format!("{}: no package version", path.display()))
}

#[test]
fn diagnostic_names() {
    for path in ["/usr/bin/cmp", "/build/cmp"] {
        let raw = format!("cmp: missing operand after '{path}'\n{path}: Try '{path} --help'\nTry 'cmp --help'\ncmp: 'cmp' is a file\n");
        assert_eq!(
            normalize_stderr(raw.as_bytes(), Path::new(path)),
            b"{prog}: missing operand after '{prog}'\n{prog}: Try '{prog} --help'\nTry '{prog} --help'\n{prog}: 'cmp' is a file\n"
        );
    }
    let raw = b"/usr/bin/rm: descend into 'd'? /usr/bin/rm: remove 'd/a'? rm: cannot remove 'd'\n";
    assert_eq!(
        normalize_stderr(raw, Path::new("/usr/bin/rm")),
        b"{prog}: descend into 'd'? {prog}: remove 'd/a'? {prog}: cannot remove 'd'\n"
    );
    let raw = b"runcon: /usr/bin/runcon may be used only on a SELinux kernel\nruncon: /x may be used\n";
    assert_eq!(
        normalize_stderr(raw, Path::new("/usr/bin/runcon")),
        b"{prog}: {prog} may be used only on a SELinux kernel\n{prog}: /x may be used\n"
    );
}
