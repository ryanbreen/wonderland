//! The text of --help in another language. Each part of it is a message of its own: what an option
//! does, without the option, and each paragraph. So a program that gets a new option loses one line
//! of a translation and not all of it, and options are never translated. A word in capitals that stands
//! for what an option takes, such as FILE, is a message too, so it is the same in the explanation.
//! scripts/translations.py takes the text apart in the same way.
use bu_locale::wcwidth;

/// The columns of a line.
const WIDTH: usize = 79;
const USAGE: &str = "Usage:";

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Where the explanation begins in `  -a, --all   Show everything`, if the line is such a one.
fn explanation(line: &str) -> Option<usize> {
    let start = indent(line);
    let gap = start + line[start..].find("  ")?;
    let text = gap + indent(&line[gap..]);
    (start > 0 && text < line.len()).then_some(text)
}

fn columns(c: char) -> usize {
    wcwidth(c).max(0) as usize
}

pub(crate) fn width(text: &str) -> usize {
    text.chars().map(columns).sum()
}

fn pad(out: &mut String, count: usize) {
    out.extend(std::iter::repeat_n(' ', count));
}

/// `text` with each word in capitals, such as FILE, in the other language.
fn with_words(text: &str, translate: &mut impl FnMut(&str) -> Option<String>) -> String {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let is_name = word.len() > 1 && word.bytes().all(|b| b.is_ascii_uppercase());
        out.push_str(&is_name.then(|| translate(word)).flatten().unwrap_or_else(|| word.into()));
        let next = after.find(is_part).unwrap_or(after.len());
        out.push_str(&after[..next]);
        rest = &after[next..];
    }
    out
}

/// Put `text` into lines after `head`, and begin each of them at `column`. A head that has no two
/// columns left before that stands on a line of its own.
fn wrap(head: &str, column: usize, text: &str, out: &mut String) {
    let head = head.trim_end();
    out.push_str(head);
    let end = width(head);
    if end == 0 || end + 2 <= column {
        pad(out, column - end);
    } else {
        out.push('\n');
        pad(out, column);
    }
    let mut at = column;
    let mut is_first = true;
    for (piece, is_apart) in pieces(text) {
        let width = width(piece);
        let space = usize::from(is_apart && !is_first);
        if !is_first && at + space + width > WIDTH {
            out.push('\n');
            pad(out, column);
            at = column;
        } else {
            pad(out, space);
            at += space;
        }
        out.push_str(piece);
        at += width;
        is_first = false;
    }
    out.push('\n');
}

/// The pieces that a line can end after, and whether a space is before each. Chinese and Japanese have
/// no spaces, and a line can end after any of their characters but before no closing mark.
fn pieces(text: &str) -> impl Iterator<Item = (&str, bool)> {
    const CLOSING: &str = "、。，．；：？！）」』】》〉’”…ー々ぁぃぅぇぉっゃゅょァィゥェォッャュョ,.;:?!)";
    const OPENING: &str = "（「『【《〈‘“(";
    text.split(' ').filter(|word| !word.is_empty()).flat_map(|word| {
        let mut rest = word;
        let mut is_apart = true;
        std::iter::from_fn(move || {
            let mut chars = rest.char_indices().peekable();
            let mut end = rest.len();
            while let Some((_, c)) = chars.next() {
                let Some(&(at, next)) = chars.peek() else { break };
                let is_wide = columns(c) == 2 || columns(next) == 2;
                if is_wide && !CLOSING.contains(next) && !OPENING.contains(c) {
                    end = at;
                    break;
                }
            }
            let (piece, after) = rest.split_at(end);
            rest = after;
            (!piece.is_empty()).then(|| (piece, std::mem::take(&mut is_apart)))
        })
    })
}

/// The help in the language of `translate`, which answers with nothing for a message that it does not
/// have. That part stays as it is.
pub fn translated(help: &str, mut translate: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(help.len() * 2);
    let mut lines = help.split_inclusive('\n').peekable();
    let mut usage = None;
    while let Some(whole) = lines.next() {
        let line = whole.trim_end_matches('\n');
        if let Some(rest) = line.strip_prefix(USAGE) {
            let word = translate(USAGE).unwrap_or_else(|| USAGE.into());
            usage = Some(width(&word));
            out.extend([&word, &*with_words(rest, &mut translate), "\n"]);
            continue;
        }
        let start = indent(line);
        if let Some(width) = usage.filter(|_| start > USAGE.len()) {
            // Another form of the command, under the first one.
            pad(&mut out, start - USAGE.len() + width);
            out.extend([&*with_words(&line[start..], &mut translate), "\n"]);
            continue;
        }
        usage = None;
        let column = explanation(line);
        if start == line.len() || column.is_none() && line[start..].starts_with('-') {
            out.push_str(&with_words(whole, &mut translate));
            continue;
        }
        let text_at = column.unwrap_or(start);
        let mut text = line[text_at..].trim_end().to_owned();
        let mut all = whole.to_owned();
        let goes_on = |next: &&str| {
            let next = next.trim_end_matches('\n');
            let at = indent(next);
            let is_words = !next[at..].starts_with('-');
            let is_below = match column {
                Some(_) => at >= text_at || at > start && is_words,
                None => at == start && is_words,
            };
            is_below && at < next.len() && explanation(next).is_none() && !next.starts_with(USAGE)
        };
        while let Some(next) = lines.next_if(goes_on) {
            text.push(' ');
            text.push_str(next.trim());
            all.push_str(next);
        }
        match translate(&text) {
            Some(text) => wrap(&with_words(&line[..text_at], &mut translate), text_at, &text, &mut out),
            None => out.push_str(&all),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELP: &str = "Usage: list [OPTION]... [FILE]...
       list --all
Show files. The default is the folder
that you are in.

  -a, --all       Show all of them, also those with a name
                  that begins with a period
  -l              Show details
  --help, --version
  -x
      Do nothing at all, and
      say so

With -a, more is shown.
";

    #[test]
    fn each_part_is_a_message() {
        let mut found = Vec::new();
        let same = translated(HELP, |text| {
            found.push(text.to_owned());
            None
        });
        assert_eq!(same, HELP);
        assert_eq!(
            found,
            [
                "Usage:",
                "OPTION",
                "FILE",
                "Show files. The default is the folder that you are in.",
                "Show all of them, also those with a name that begins with a period",
                "Show details",
                "Do nothing at all, and say so",
                "With -a, more is shown.",
            ]
        );
    }

    #[test]
    fn what_an_option_takes_has_one_name() {
        let help = "Usage: list [OPTION]... [FILE]...\n  -f FILE  Read FILE\n  --to=FILE  Write FILE\n  -n, --FILE  Ask\n";
        let german = translated(help, |text| {
            Some(match text {
                "FILE" => "DATEI".into(),
                "Read FILE" => "DATEI lesen".into(),
                "Write FILE" => "DATEI schreiben".into(),
                "Ask" => "Fragen".into(),
                _ => return None,
            })
        });
        assert_eq!(
            german,
            "Usage: list [OPTION]... [DATEI]...\n  -f DATEI\n           DATEI lesen\n  --to=DATEI\n             \
             DATEI schreiben\n  -n, --FILE  Fragen\n"
        );
    }

    #[test]
    fn a_translation_keeps_the_columns() {
        let japanese = translated(HELP, |text| {
            Some(match text {
                "Usage:" => "使用法:".into(),
                "Show details" => "詳細を表示する。".repeat(6),
                "With -a, more is shown." => "x".repeat(90) + " y",
                _ => return None,
            })
        });
        let lines: Vec<_> = japanese.lines().collect();
        assert_eq!(lines[0], "使用法: list [OPTION]... [FILE]...");
        assert_eq!(lines[1], "        list --all");
        // Each line has at most 79 columns, and none begins with a period.
        assert_eq!(lines[7], format!("  -l              {}詳細を表示す", "詳細を表示する。".repeat(3)));
        assert_eq!(lines[8], format!("                  る。{}", "詳細を表示する。".repeat(2)));
        assert_eq!(lines[lines.len() - 1], "y");
        assert!(japanese.contains("\n  --help, --version\n  -x\n      Do nothing"));
    }
}
