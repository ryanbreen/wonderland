//! Text from outside, made fit for a screen: no control character of it reaches the terminal.
use bu_bytes::Charset;
use bu_locale::{units, wcwidth};
use std::ops::Range;

/// A tab goes to the next of these stops.
const STOP: usize = 8;

/// One line as a terminal can show it. Control characters are shown as `^X`, and a byte that is
/// no character as `~X` or `M-X`. What only changes the direction or the shape of its neighbors
/// is left out, because it would reach over the frame of a box.
pub fn visible(line: &[u8]) -> String {
    let mut text = String::new();
    let mut at = 0;
    for (c, bytes) in units(line) {
        let start = text.len();
        show(&mut text, at, c, bytes);
        at += width(&text[start..]);
    }
    text
}

fn show(text: &mut String, at: usize, c: char, bytes: &[u8]) {
    let utf8 = Charset::of_locale() == Charset::Utf8;
    match (c, bytes) {
        ('\t', _) => text.extend(std::iter::repeat_n(' ', STOP - at % STOP)),
        ('\0'..='\x1f', &[b]) => text.extend(['^', char::from(b | 0x40)]),
        ('\x7f', _) => text.push_str("^?"),
        (_, bytes) if !c.is_ascii() && (!utf8 || bytes.len() == 1 || wcwidth(c) < 0) => {
            // The controls from U+0080 on are two bytes, and the second one says which it is.
            let shown = match bytes {
                [0xc2, last] => std::slice::from_ref(last),
                all => all,
            };
            for &b in shown {
                match b {
                    0x80..=0x9f => text.extend(['~', char::from(b - 0x40)]),
                    0xff => text.push_str("~?"),
                    _ => text.extend(['M', '-', char::from(b & 0x7f)]),
                }
            }
        }
        _ if is_unseen(c) => {}
        _ => text.push(c),
    }
}

/// Joiners, marks of the direction, and soft hyphens.
fn is_unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}'
    )
}

/// The lines of a text, each of them fit for the screen. A line feed at the end opens no line.
pub fn lines(text: &[u8]) -> Vec<String> {
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    text.split(|&b| b == b'\n').map(visible).collect()
}

pub fn width(text: &str) -> usize {
    text.chars().map(|c| wcwidth(c).max(0) as usize).sum()
}

/// The parts of a text that a cursor moves over: a character with the marks on it.
pub fn clusters(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut chars = rest.char_indices();
        chars.next()?;
        let end = chars
            .find(|&(_, c)| wcwidth(c) != 0)
            .map_or(rest.len(), |(i, _)| i);
        let (first, after) = rest.split_at(end);
        rest = after;
        Some(first)
    })
}

/// How much of a text fits, in bytes and in columns.
pub fn fitting(text: &str, columns: usize) -> (usize, usize) {
    let (mut bytes, mut used) = (0, 0);
    for part in clusters(text) {
        let wide = width(part);
        if used + wide > columns {
            break;
        }
        bytes += part.len();
        used += wide;
    }
    (bytes, used)
}

pub fn cut(text: &str, columns: usize) -> &str {
    &text[..fitting(text, columns).0]
}

/// Break a line at blanks, so that each part fits. A word that is longer than a line is cut.
/// The blank where a line breaks belongs to neither part.
pub fn wrap(line: &str, columns: usize) -> Vec<String> {
    let parts = breaks(line, columns).into_iter();
    parts.map(|part| line[part].to_owned()).collect()
}

/// The same, as places in the line.
pub fn breaks(line: &str, columns: usize) -> Vec<Range<usize>> {
    let columns = columns.max(1);
    let mut parts = Vec::new();
    let mut start = 0;
    loop {
        let rest = &line[start..];
        let mut part = |end: usize| {
            let end = rest[..end].trim_end_matches(' ').len();
            parts.push(start..start + end);
        };
        let (mut end, _) = fitting(rest, columns);
        if end == rest.len() {
            part(end);
            return parts;
        }
        if end == 0 {
            // A wide character in a window of one column.
            end = clusters(rest).next().map_or(rest.len(), str::len);
        }
        let blank = match rest[end..].starts_with(' ') {
            true => Some(end),
            false => rest[..end].rfind(' '),
        };
        // Blanks at the start indent the first word, and are no place to break the line.
        let blank = blank.filter(|&at| !rest[..at].trim_start_matches(' ').is_empty());
        let next = match blank {
            Some(at) => {
                part(at);
                rest[at..].trim_start_matches(' ')
            }
            None => {
                part(end);
                &rest[end..]
            }
        };
        start = line.len() - next.len();
        if next.is_empty() {
            return parts;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_break_at_blanks_and_long_words_are_cut() {
        assert_eq!(wrap("aaaa aaaa ab cd", 10), ["aaaa aaaa", "ab cd"]);
        assert_eq!(wrap("aaaa aaaaa b", 10), ["aaaa aaaaa", "b"]);
        assert_eq!(
            wrap("ab abcdefghijklm no", 5),
            ["ab", "abcde", "fghij", "klm", "no"]
        );
        assert_eq!(wrap("  abcdefgh", 6), ["  abcd", "efgh"]);
        assert_eq!(wrap("\u{65e5}\u{672c}", 3), ["\u{65e5}", "\u{672c}"]);
        assert_eq!(wrap("\u{65e5}\u{672c}", 1), ["\u{65e5}", "\u{672c}"]);
        assert_eq!(wrap("", 5), [""]);
        assert_eq!(wrap("abcde     ", 5), ["abcde"]);
    }

    #[test]
    fn a_mark_stays_with_its_letter() {
        let text = "e\u{301}x\u{301}\u{302}y";
        assert_eq!(
            clusters(text).collect::<Vec<_>>(),
            ["e\u{301}", "x\u{301}\u{302}", "y"]
        );
        assert_eq!(cut(text, 2), "e\u{301}x\u{301}\u{302}");
    }

    #[test]
    fn nothing_controls_the_terminal() {
        assert_eq!(visible(b"a\x1b[1m\tb\x7f"), "a^[[1m  b^?");
        assert!(visible("\u{9b}1m\u{202e}\u{200d}\u{85}".as_bytes()).is_ascii());
        assert_eq!(lines(b"a\n\nb\n"), ["a", "", "b"]);
    }
}
