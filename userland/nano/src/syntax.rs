//! Syntaxes of a nanorc file: which files they are for, and their colors.
//! nanorc(5) gives the commands; the color numbers are those the pinned
//! nano 8.4 sent for each name under TERM=xterm-256color.
use super::*;
use bu_regex::Regex;
use std::{ops::Range, rc::Rc};
use view::Style;

#[derive(Clone)]
pub(super) struct Syntax {
    pub name: Vec<u8>,
    pub files: Vec<Rc<Regex>>,
    headers: Vec<Rc<Regex>>,
    pub comment: Option<Vec<u8>>,
    pub tab: Option<Vec<u8>>,
    pub formatter: Option<Vec<u8>>,
    pub linter: Option<Vec<u8>>,
    pub rules: Vec<Rule>,
}
#[derive(Clone)]
pub(super) struct Rule {
    style: Style,
    start: Rc<Regex>,
    /// What ends a colored region that can go over lines.
    end: Option<Rc<Regex>>,
}
pub(super) fn regex(pattern: &[u8], icase: bool) -> Result<Regex, bu_regex::Error> {
    Regex::new_bytes(
        pattern,
        bu_regex::Options {
            icase,
            newline: true,
            ..Default::default()
        },
    )
}
/// What is wrong with a line of a nanorc file.
pub(super) type Told<T> = Result<T, Vec<u8>>;
fn rule_regex(pattern: &[u8], icase: bool) -> Told<Rc<Regex>> {
    regex(pattern, icase).map(Rc::new).map_err(|e| {
        let why = format!("\": {e}");
        [b"Bad regex \"", pattern, why.as_bytes()].concat()
    })
}
fn quoted_regex(rest: &[u8], icase: bool) -> Told<(Rc<Regex>, &[u8])> {
    let bad = "Regex strings must begin and end with a \" character";
    let (text, more) = quoted(rest).ok_or(bad)?;
    Ok((rule_regex(text, icase)?, more))
}
/// The regexes of a line, each in double quotes.
pub(super) fn regexes(rest: &[u8], icase: bool) -> Told<Vec<Rc<Regex>>> {
    let mut all = vec![];
    let mut rest = rest.trim_ascii();
    while !rest.is_empty() {
        let (regex, more) = quoted_regex(rest, icase)?;
        all.push(regex);
        rest = more;
    }
    Ok(all)
}
/// A quoted text ends at a quote with a blank, or nothing, after it.
fn quoted(rest: &[u8]) -> Option<(&[u8], &[u8])> {
    let body = rest.strip_prefix(b"\"")?;
    let end = (0..body.len())
        .find(|&i| body[i] == b'"' && body.get(i + 1).is_none_or(|c| c.is_ascii_whitespace()))?;
    Some((&body[..end], body[end + 1..].trim_ascii_start()))
}
fn depth() -> u16 {
    env::var("TERM")
        .ok()
        .and_then(|t| bu_screen::entry(&t))
        .map_or(8, |e| e.colors)
}
/// Red, green, and blue digits of the 6x6x6 cube, and the grays.
fn palette(rgb: [u8; 3]) -> u8 {
    const GRAY: [u8; 14] = [
        233, 234, 235, 236, 237, 238, 239, 241, 243, 245, 247, 250, 253, 255,
    ];
    let [r, g, b] = rgb;
    if r == g && g == b && (1..15).contains(&r) {
        return GRAY[usize::from(r) - 1];
    }
    let level = |c: u8| match c {
        0..=3 => 0,
        4..=7 => 1,
        8 | 9 => 2,
        10 | 11 => 3,
        12 | 13 => 4,
        _ => 5,
    };
    16 + 36 * level(r) + 6 * level(g) + level(b)
}
/// The number of a color, and whether it is a light one. `None` within is
/// the default color.
fn named(name: &str) -> Option<(Option<u8>, bool)> {
    const BASE: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    const MORE: [(&str, u8); 26] = [
        ("pink", 204),
        ("purple", 163),
        ("mauve", 134),
        ("lagoon", 38),
        ("mint", 48),
        ("lime", 148),
        ("peach", 215),
        ("orange", 208),
        ("latte", 137),
        ("rosy", 175),
        ("beet", 127),
        ("plum", 98),
        ("sea", 32),
        ("sky", 111),
        ("slate", 66),
        ("teal", 35),
        ("sage", 107),
        ("brown", 100),
        ("ocher", 142),
        ("sand", 186),
        ("tawny", 136),
        ("brick", 166),
        ("crimson", 161),
        ("grey", 8),
        ("gray", 8),
        ("normal", 0),
    ];
    let base = |n: &str| BASE.iter().position(|b| *b == n).map(|i| i as u8);
    if let Some(n) = base(name) {
        return Some((Some(n), false));
    }
    if name == "normal" {
        return Some((None, false));
    }
    if name == "grey" || name == "gray" {
        return Some((Some(0), true));
    }
    // "bright" is an older word for "light".
    if let Some(n) = name
        .strip_prefix("light")
        .or_else(|| name.strip_prefix("bright"))
    {
        return base(n).map(|n| (Some(n), true));
    }
    let deep = depth() >= 256;
    let index = match name.strip_prefix('#') {
        Some(hex) if hex.len() == 3 => {
            let mut rgb = [0; 3];
            for (to, c) in rgb.iter_mut().zip(hex.chars()) {
                *to = c.to_digit(16)? as u8
            }
            palette(rgb)
        }
        Some(_) => return None,
        None => MORE.iter().find(|(n, _)| *n == name)?.1,
    };
    // A terminal with few colors shows these in its default ones.
    Some((deep.then_some(index), false))
}
/// The same as `color`, or what is wrong with the text.
pub(super) fn checked_color(text: &[u8]) -> Told<Style> {
    color(text).ok_or_else(|| {
        let bad = text
            .split(|&c| c == b',')
            .find(|w| std::str::from_utf8(w).map_or(true, |w| named(w).is_none()));
        [b"Color \"", bad.unwrap_or(text), b"\" not understood"].concat()
    })
}
/// `[bold,][italic,][color][,background]`
pub(super) fn color(text: &[u8]) -> Option<Style> {
    let mut style = Style::PLAIN;
    let mut text = std::str::from_utf8(text).ok()?;
    while let Some((word, rest)) = text.split_once(',') {
        match word {
            "bold" => style.bold = true,
            "italic" => style.italic = true,
            _ => break,
        }
        text = rest;
    }
    let deep = depth() > 8;
    let (fg, bg) = text.split_once(',').unwrap_or((text, ""));
    if fg == "bold" || fg == "italic" {
        style.bold |= fg == "bold";
        style.italic |= fg == "italic";
        return Some(style);
    }
    if fg.is_empty() && bg.is_empty() {
        return None;
    }
    if !fg.is_empty() {
        let (n, light) = named(fg)?;
        // The old word made the text bold instead of light.
        let bright = fg.starts_with("bright");
        style.bold |= light && (bright || !deep);
        style.fg = n.map(|n| if light && deep && !bright { n + 8 } else { n });
    }
    if !bg.is_empty() {
        let (n, light) = named(bg)?;
        style.bg = n.map(|n| if light && deep { n + 8 } else { n });
    }
    Some(style)
}
impl Syntax {
    pub fn new(name: Vec<u8>, files: Vec<Rc<Regex>>) -> Self {
        Self {
            name,
            files,
            headers: vec![],
            comment: None,
            tab: None,
            formatter: None,
            linter: None,
            rules: vec![],
        }
    }
    /// Add a line of the nanorc file to this syntax.
    pub fn rule(&mut self, line: &[u8]) -> Told<()> {
        let at = line
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(line.len());
        let (command, rest) = line.split_at(at);
        let rest = rest.trim_ascii();
        let quote = |text: &str| {
            let name = String::from_utf8_lossy(command);
            text.replace("NAME", &name).into_bytes()
        };
        let missing = || quote("Missing argument after 'NAME'");
        let no_regex = || quote("Missing regex string after 'NAME' command");
        match command {
            b"color" | b"icolor" => {
                let icase = command == b"icolor";
                if rest.is_empty() {
                    return Err("Missing color name".into());
                }
                let at = rest.iter().position(u8::is_ascii_whitespace);
                let at = at.ok_or_else(no_regex)?;
                let style = checked_color(&rest[..at])?;
                let mut rest = rest[at..].trim_ascii_start();
                while !rest.is_empty() {
                    if let Some(r) = rest.strip_prefix(b"start=") {
                        let (start, more) = quoted_regex(r, icase)?;
                        let end = more.strip_prefix(b"end=");
                        let end = end.ok_or("\"start=\" requires a corresponding \"end=\"")?;
                        let (end, more) = quoted_regex(end, icase)?;
                        self.rules.push(Rule {
                            style,
                            start,
                            end: Some(end),
                        });
                        rest = more;
                    } else {
                        let (start, more) = quoted_regex(rest, icase)?;
                        self.rules.push(Rule {
                            style,
                            start,
                            end: None,
                        });
                        rest = more;
                    }
                }
            }
            b"header" | b"magic" if rest.is_empty() => return Err(no_regex()),
            b"header" => self.headers.extend(regexes(rest, false)?),
            // Without a database of file types, this never matches.
            b"magic" => {
                regexes(rest, false)?;
            }
            b"comment" | b"tabgives" | b"formatter" | b"linter" if rest.is_empty() => {
                return Err(missing())
            }
            b"comment" | b"tabgives" => {
                let bad = || quote("Argument of 'NAME' lacks closing \"");
                let (text, _) = quoted(rest).ok_or_else(bad)?;
                let text = Some(text.to_vec());
                if command == b"comment" {
                    self.comment = text
                } else {
                    self.tab = text
                }
            }
            b"formatter" => self.formatter = Some(rest.to_vec()),
            b"linter" => self.linter = Some(rest.to_vec()),
            _ => return Err([b"Command \"", command, b"\" not understood"].concat()),
        }
        Ok(())
    }
}
fn any(all: &[Rc<Regex>], text: &[u8]) -> bool {
    all.iter().any(|r| r.is_match_bytes(text).unwrap_or(false))
}
/// The syntax for a file: the one that was asked for, or else the last one
/// whose regexes match the file's name, or its first line.
pub(super) fn choose(o: &Config, path: &Path, data: &[u8]) -> Option<usize> {
    if let Some(name) = &o.syntax {
        return o.syntaxes.iter().position(|s| s.name == *name);
    }
    let full = env::current_dir().map_or_else(|_| path.to_owned(), |d| d.join(path));
    let real = fs::canonicalize(&full).unwrap_or(full);
    let first = data.split(|&c| c == 10).next().unwrap_or_default();
    let find = |f: &dyn Fn(&Syntax) -> bool| o.syntaxes.iter().rposition(f);
    find(&|s| !path.as_os_str().is_empty() && any(&s.files, real.as_os_str().as_bytes()))
        .or_else(|| find(&|s| any(&s.headers, first)))
        .or_else(|| find(&|s| s.name == b"default"))
}
/// The colored ranges of the text up to `end`, in the order to paint them.
pub(super) fn paint(s: &Syntax, lines: Range<usize>, lay: &view::Lay) -> Spans {
    let mut spans = Spans::new();
    for rule in &s.rules {
        match &rule.end {
            None => {
                for i in lines.clone() {
                    let line = lay.line(i);
                    let base = lay.range(i).start;
                    let mut from = 0;
                    while let Ok(Some(r)) = rule.start.find_at_bytes(line, from) {
                        if r.is_empty() {
                            if r.end >= line.len() {
                                break;
                            }
                            from = rule.start.after(line, &r);
                            continue;
                        }
                        spans.push((base + r.start..base + r.end, rule.style));
                        from = r.end;
                    }
                }
            }
            Some(end) => {
                // A region that opens above the window needs the lines there.
                let (mut i, mut from) = (0, 0);
                while i < lines.end {
                    let line = lay.line(i);
                    let Ok(Some(open)) = rule.start.find_at_bytes(line, from) else {
                        i += 1;
                        from = 0;
                        continue;
                    };
                    let start = lay.range(i).start + open.start;
                    let (mut at, mut search) = (i, open.end);
                    let close = loop {
                        if at == lay.lines() {
                            break None;
                        }
                        if let Ok(Some(r)) = end.find_at_bytes(lay.line(at), search) {
                            break Some((at, r.end));
                        }
                        at += 1;
                        search = 0;
                    };
                    let Some((to, col)) = close else {
                        // Nothing ends it, so it is not a region.
                        break;
                    };
                    let stop = lay.range(to).start + col;
                    if to >= lines.start && stop > start {
                        spans.push((start..stop, rule.style));
                    }
                    (i, from) = (to, col);
                    if stop == start {
                        from += 1;
                        if from > lay.line(i).len() {
                            i += 1;
                            from = 0
                        }
                    }
                }
            }
        }
    }
    spans
}
pub(super) type Spans = Vec<(Range<usize>, Style)>;
/// The names of the syntaxes, the last one first, in lines.
pub(super) fn list(all: &[Syntax]) -> Vec<u8> {
    let mut out = b"Available syntaxes:\n".to_vec();
    let mut width = 0;
    for s in all.iter().rev() {
        if width > 45 {
            out.push(10);
            width = 0
        }
        out.push(b' ');
        out.extend(&s.name);
        width += s.name.len();
    }
    out.push(10);
    out
}
