//! Mistakes as text: where each is, the line, and marks below it.
use crate::ast::{Span, Trouble};
use crate::parse::Source;
use std::fmt::Write as _;

fn line_of(source: &Source, line: u32) -> String {
    let text = &source.text[..];
    // The end of a file is shown with its last line.
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    let mut lines = text.split(|b| *b == b'\n');
    let count = lines.clone().count();
    let found = lines.nth((line.saturating_sub(1) as usize).min(count - 1)).unwrap_or(&[]);
    String::from_utf8_lossy(found).into_owned()
}

/// `^` below the place, and `~` below a second one that it is about. Tabs stay as they are, so
/// that the marks stand where the text does.
fn marks(text: &str, at: Span, also: Option<Span>) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let also = also.filter(|a| a.source == at.source);
    let end = at.last.max(also.map_or(0, |a| a.last)).max(1);
    for n in 1..=end {
        let within = |s: Span| s.first <= n && n <= s.last;
        out.push(match chars.get(n as usize - 1) {
            _ if within(at) => '^',
            _ if also.is_some_and(within) => '~',
            Some('\t') => '\t',
            _ => ' ',
        });
    }
    out
}

/// The lines of all files, for a report that shows many of them.
pub struct Lines<'a>(Vec<(&'a str, Vec<&'a [u8]>)>);

impl<'a> Lines<'a> {
    pub fn of(sources: &'a [Source]) -> Self {
        Self(sources.iter().map(|s| (&s.name[..], s.text.split(|b| *b == b'\n').collect())).collect())
    }
    /// A line with the place that is meant in it.
    pub fn show(&self, at: Span) -> String {
        let Some((name, lines)) = self.0.get(usize::from(at.source)) else { return String::new() };
        let text = (at.line as usize).checked_sub(1).and_then(|n| lines.get(n)).copied().unwrap_or_default();
        format!("{name}:{}:{}-{}: {}\n", at.line, at.first, at.last, String::from_utf8_lossy(text))
    }
}

/// A mistake as it is shown. What stands before `Error` says who found it.
pub fn trouble(sources: &[Source], trouble: &Trouble) -> String {
    let at = trouble.at;
    let mut out = String::new();
    if trouble.what.starts_with("netlink: ") {
        return format!("{}\n", trouble.what);
    }
    let Some(source) = sources.get(usize::from(at.source)).filter(|_| at.line != 0) else {
        let _ = writeln!(out, "internal:0:0-0: Error: {}\n", trouble.what);
        return out;
    };
    let mut from = source.from;
    while let Some(span) = from {
        let Some(parent) = sources.get(usize::from(span.source)) else { break };
        let _ = writeln!(out, "In file included from {}:{}:{}-{}:", parent.name, span.line, span.first, span.last);
        from = parent.from;
    }
    if !source.is_command {
        let _ = write!(out, "{}:{}:{}-{}: ", source.name, at.line, at.first, at.last);
    }
    let text = line_of(source, at.line);
    let _ = writeln!(out, "Error: {}\n{text}\n{}", trouble.what, marks(&text, at, trouble.also));
    out
}
