//! Patches that a mail or a report has moved to the right, or that a message
//! which holds other messages has marked as RFC 934 says.

use crate::headers::normal;

/// The input with each such patch as it was before.
pub(crate) struct Plain {
    pub data: Vec<u8>,
    /// Where the first hunk of a moved patch, or the header that is all of it, is in `data`, and by how many columns it
    /// was moved.
    pub moved: Vec<(usize, usize)>,
}

/// The columns of blank space, or of the letter X, that a line starts with, and its rest.
fn indent(line: &[u8]) -> (usize, &[u8]) {
    let mut columns = 0;
    let end = line.iter().position(|c| {
        match c {
            b' ' | b'X' => columns += 1,
            b'\t' => columns += 8 - columns % 8,
            _ => return true,
        }
        false
    });
    (columns, &line[end.unwrap_or(line.len())..])
}
/// The line without its first `width` columns, as far as they are indentation.
fn outdent(mut line: &[u8], width: usize) -> &[u8] {
    let mut columns = 0;
    while columns < width {
        columns += match line.first() {
            Some(b' ' | b'X') => 1,
            Some(b'\t') => 8 - columns % 8,
            _ => break,
        };
        line = &line[1..];
    }
    line
}
/// RFC 934, section "Encapsulation": a line that starts with "-" gets "- " in front, once
/// for each message around it.
fn unstuffed(mut line: &[u8], levels: usize) -> &[u8] {
    for _ in 0..levels {
        line = line.strip_prefix(b"- ").unwrap_or(line);
    }
    line
}
/// A header line without what is in front of it, and how often it was marked.
fn header(line: &[u8]) -> (usize, &[u8]) {
    let mut line = indent(line).1;
    let mut levels = 0;
    while line.starts_with(b"- -") {
        line = &line[2..];
        levels += 1;
    }
    (levels, line)
}
/// Whether the line is a command of a normal diff, such as 3,5c3.
fn command(line: &[u8]) -> bool {
    let line = line.trim_ascii_end();
    let mut sides = line.split(|c| b"acd".contains(c));
    let mut side = || {
        sides.next().is_some_and(|side| {
            let mut numbers = side.split(|&c| c == b',');
            let number = |n: &[u8]| !n.is_empty() && n.iter().all(u8::is_ascii_digit);
            numbers.next().is_some_and(number)
                && numbers.next().is_none_or(number)
                && numbers.next().is_none()
        })
    };
    side() && side() && sides.next().is_none()
}
/// Whether these are the numbers of the lines that a command of an ed script changes.
fn range(lines: &[u8]) -> bool {
    lines.first().is_some_and(u8::is_ascii_digit) && lines.iter().all(|c| b"0123456789,".contains(c))
}
/// Whether the line is a command of an ed script that adds the lines below it, up to a dot. Only
/// the first one needs a number.
fn adds(line: &[u8], script: bool) -> bool {
    let command = line.strip_suffix(b"\n").and_then(<[u8]>::split_last);
    (script || line[0].is_ascii_digit())
        && command.is_some_and(|(name, lines)| {
            b"aci".contains(name) && lines.iter().all(|c| b"0123456789,".contains(c))
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Unified,
    Context,
    Normal,
    /// Changes that only the header lines of Git tell.
    Header,
}
/// What a patch starts with.
struct Start {
    form: Form,
    /// The lines in front of the first hunk.
    rows: usize,
    width: usize,
    levels: usize,
}
const GIT: [&[u8]; 11] = [
    b"index ",
    b"old mode ",
    b"new mode ",
    b"new file mode ",
    b"deleted file mode ",
    b"similarity index ",
    b"dissimilarity index ",
    b"rename ",
    b"copy ",
    b"GIT binary patch",
    b"Binary files ",
];
/// What starts with the first of these lines, or how many lines no patch starts with.
fn start(lines: &[&[u8]]) -> Result<Start, usize> {
    let mut rows = 0;
    let mut git = false;
    // The lines that can stand in front of the names of the files.
    while let Some(line) = lines.get(rows) {
        let line = header(line).1;
        let first = line.starts_with(b"diff ") || line.starts_with(b"Index: ");
        git |= line.starts_with(b"diff --git ");
        let known = git && GIT.iter().any(|w| line.starts_with(w)) || line.starts_with(b"=====");
        if !first && (rows == 0 || !known) {
            break;
        }
        rows += 1;
    }
    let row = |n: usize| lines.get(rows + n).map_or((0, &b""[..]), |l| header(l));
    let ((levels, first), (marks, second), third) = (row(0), row(1), row(2).1);
    let (form, names) = match () {
        () if first.starts_with(b"--- ")
            && second.starts_with(b"+++ ")
            && third.starts_with(b"@@ -") =>
        {
            (Form::Unified, 2)
        }
        () if first.starts_with(b"*** ")
            && second.starts_with(b"--- ")
            && third.starts_with(b"***************") =>
        {
            (Form::Context, 2)
        }
        () if command(first) && normal(second) => (Form::Normal, 0),
        () if git && rows > 1 => (Form::Header, 0),
        // From a later one of these lines on, the same follows.
        () => return Err(rows.max(1)),
    };
    let hunk = if form == Form::Header { 0 } else { rows + names };
    // The first line of a context diff has no dash to mark, nor has a command of a normal
    // diff. Their "---" has one.
    let levels = match form {
        Form::Normal => lines[hunk..]
            .iter()
            .map(|l| header(l))
            .take_while(|(_, l)| body(form, l))
            .find(|(_, l)| l.trim_ascii_end() == b"---")
            .map_or(0, |(levels, _)| levels),
        Form::Context => marks,
        _ => levels,
    };
    Ok(Start {
        form,
        rows: rows + names,
        width: indent(lines[hunk]).0,
        levels,
    })
}
/// The lines of the old and of the new file in a hunk of a unified diff.
fn counts(line: &[u8]) -> [usize; 2] {
    let mut counts = line.split(|&c| c == b' ').skip(1).map(|range| {
        let range = std::str::from_utf8(range).ok();
        let count = range.and_then(|r| r.trim_end().split_once(',')?.1.parse().ok());
        count.unwrap_or(1)
    });
    [counts.next().unwrap_or(0), counts.next().unwrap_or(0)]
}
/// Whether the line can stand in the hunks of such a diff.
fn body(form: Form, line: &[u8]) -> bool {
    let starts = |words: &[&[u8]]| words.iter().any(|w| line.starts_with(w));
    match form {
        Form::Context => starts(&[
            b"  ", b"+ ", b"- ", b"! ", b"+\n", b"-\n", b"!\n", b" \n", b"\n", b"\\ ", b"***",
            b"--- ",
        ]),
        Form::Normal => normal(line) || starts(&[b"---", b"\\ "]) || command(line),
        Form::Unified | Form::Header => false,
    }
}

/// An ed script that was moved to the right, as it was before. All lines from its first command on are
/// moved as far as this one, or empty. ALONE says that nothing stands above it.
pub(crate) fn script(data: &[u8], alone: bool) -> Option<Plain> {
    let mut place = 0;
    let mut lines = data.split_inclusive(|&c| c == b'\n');
    let (first, width) = loop {
        let line = lines.next()?;
        let (width, rest) = indent(line);
        let deletes = rest.strip_suffix(b"d\n").is_some_and(range);
        if width > 0 && !rest.is_empty() && (deletes || adds(rest, false)) {
            break (line, width);
        }
        if alone && !line.trim_ascii().is_empty() {
            return None;
        }
        place += line.len();
    };
    let mut out = data[..place].to_vec();
    let mut adding = false;
    for line in std::iter::once(first).chain(lines) {
        if indent(line).0 < width && line != b"\n" {
            return None;
        }
        let line = outdent(line, width);
        adding = if adding { line != b".\n" } else { line != b"\n" && adds(line, true) };
        out.extend(line);
    }
    let moved = vec![(place, width)];
    (!adding).then_some(Plain { data: out, moved })
}

/// Undo what was done to the patches in `data`, or `None` if they are as diff wrote them.
/// Only text between patches is searched: the hunks of a patch for a patch hold others, and
/// so does what an ed script adds.
pub(crate) fn plain(data: &[u8]) -> Option<Plain> {
    // Most input has no such line at all.
    let stands = |line: &[u8]| {
        let rest = header(line).1;
        rest.len() < line.len()
            && (rest.starts_with(b"@@ -")
                || rest.starts_with(b"***************")
                || rest.starts_with(b"diff --git ")
                || rest.starts_with(b"---")
                || command(rest))
    };
    let mut lines = data.split_inclusive(|&c| c == b'\n');
    if !lines.any(stands) {
        return None;
    }
    let lines: Vec<&[u8]> = data.split_inclusive(|&c| c == b'\n').collect();
    let mut out = Vec::with_capacity(data.len());
    let mut moved = vec![];
    let mut at = 0;
    let dot = lines.iter().rposition(|line| *line == b".\n");
    let mut script = false;
    while at < lines.len() {
        // An ed script can also start with a deletion.
        script |= lines[at].strip_suffix(b"d\n").is_some_and(range);
        if dot.is_some_and(|dot| at < dot) && adds(lines[at], script) {
            script = true;
            while lines[at] != b".\n" {
                out.extend(lines[at]);
                at += 1;
            }
        }
        let found = match start(&lines[at..]) {
            Ok(found) => found,
            Err(rows) => {
                out.extend(lines[at..at + rows].concat());
                at += rows;
                continue;
            }
        };
        let mut place = out.len();
        for line in &lines[at..at + found.rows] {
            out.extend(header(line).1);
        }
        at += found.rows;
        if found.form != Form::Header {
            place = out.len();
        }
        if found.width > 0 {
            moved.push((place, found.width));
        }
        let bare = |line| unstuffed(outdent(line, found.width), found.levels);
        let mut left = [0usize; 2];
        while let Some(line) = lines.get(at).map(|line| bare(line)) {
            if found.form == Form::Unified {
                if left != [0; 2] {
                    let side = |skip| !matches!(line.first(), Some(&c) if c == skip || c == b'\\');
                    left[0] = left[0].saturating_sub(usize::from(side(b'+')));
                    left[1] = left[1].saturating_sub(usize::from(side(b'-')));
                } else if line.starts_with(b"@@ -") {
                    left = counts(line);
                } else if !line.starts_with(b"\\ ") {
                    break;
                }
            } else if !body(found.form, line)
                || found.form == Form::Context
                    && indent(line).0 == 0
                    && start(&lines[at..]).is_ok()
            {
                break;
            }
            out.extend(line);
            at += 1;
        }
    }
    (out != data).then_some(Plain { data: out, moved })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "--- f\n+++ f\n@@ -1,3 +1,3 @@\n a\n-b\n+c\n \n";
    fn each(text: &str, edit: impl Fn(&str) -> String) -> String {
        text.split_inclusive('\n').map(edit).collect()
    }
    fn read(text: &str) -> Option<(String, Vec<usize>)> {
        let plain = plain(text.as_bytes())?;
        let widths = plain.moved.iter().map(|m| m.1).collect();
        Some((String::from_utf8(plain.data).unwrap(), widths))
    }

    #[test]
    fn a_patch_in_a_patch_stays() {
        assert_eq!(read(PATCH), None);
        // The hunk adds a patch to a series, and has one as its context.
        let inner = each(PATCH, |l| format!(" {l}"));
        let outer = format!("--- s\n+++ s\n@@ -1,7 +1,8 @@\n{inner}+new\n");
        assert_eq!(read(&outer), None);
    }
    #[test]
    fn each_patch_has_an_indentation_of_its_own() {
        let near = each(PATCH, |l| format!("  {l}"));
        let far = each(PATCH, |l| format!("\t{l}"));
        let (text, widths) = read(&format!("why\n{near}{far}  end\n")).unwrap();
        assert_eq!(text, format!("why\n{PATCH}{PATCH}  end\n"));
        assert_eq!(widths, [2, 8]);
    }
    #[test]
    fn marks_go_as_often_as_they_were_made() {
        let stuff = |text: &str| {
            each(text, |l| {
                if l.starts_with('-') { format!("- {l}") } else { l.to_string() }
            })
        };
        let twice = stuff(&stuff(PATCH));
        assert_eq!(read(&twice), Some((PATCH.to_string(), vec![])));
        let normal = "2c2\n< b\n---\n> c\n";
        assert_eq!(read(&stuff(normal)), Some((normal.to_string(), vec![])));
    }
    #[test]
    fn text_that_only_looks_like_a_patch_stays() {
        assert_eq!(read("  3d2 dice\n  --- a\n  +++ b\n\n  2d\n"), None);
    }
    #[test]
    fn what_an_ed_script_adds_stays() {
        let near = each(PATCH, |l| format!("  {l}"));
        assert_eq!(read(&format!("5a\nas in\n{near}.\n1c\n{near}.\n")), None);
        assert_eq!(read(&format!("8,9d\na\n{near}.\n")), None);
        // Without the dot it is no script.
        let (text, _) = read(&format!("5a\n{near}")).unwrap();
        assert_eq!(text, format!("5a\n{PATCH}"));
    }
    #[test]
    fn a_moved_ed_script_is_moved_back() {
        let read = |text: &str, alone| {
            let plain = script(text.as_bytes(), alone)?;
            Some((String::from_utf8(plain.data).unwrap(), plain.moved[0].1))
        };
        let near = "  3c\n  new\n    more\n\n  .\n  1d\n";
        let text = "3c\nnew\n  more\n\n.\n1d\n".to_string();
        assert_eq!(read(near, true), Some((text.clone(), 2)));
        assert_eq!(read(&format!("why\n{near}"), false), Some((format!("why\n{text}"), 2)));
        // A list in a text, a script with text behind it, and one without its dot.
        for (text, alone) in [(&*format!("why\n{near}"), true), ("  2d\nend\n", true), ("  3c\n  new\n", false)] {
            assert_eq!(read(text, alone), None, "{text}");
        }
    }
    #[test]
    fn many_lines_that_start_nothing_take_no_longer_each() {
        let text = "Index: a\n".repeat(200_000) + &"2c2\n< b\n".repeat(200_000);
        assert_eq!(read(&(text + " --- x\n")), None);
    }
}
