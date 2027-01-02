//! Formats: text with `#{...}` in it, and what each variable stands for.
use crate::{
    cell::Colour,
    model::{now, Server, Target},
    options, text,
};
use bu_regex::{Options as Syntax, Regex};
use std::rc::Rc;

/// What a format is about.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub target: Target,
    pub client: Option<u32>,
    /// Values that only this command has.
    pub extra: Rc<Vec<(String, String)>>,
    pub mouse: Option<crate::mouse::Event>,
    /// 1 for a session, 2 for a window, and 3 for a pane in a list of such.
    pub kind: u8,
    pub depth: u8,
    /// The text of an option in it has times as well.
    pub timed: bool,
    /// Shell commands in the format do not run.
    pub quiet: bool,
    /// The format is from a user who may only look, and knows no more than such a user may.
    pub guest: bool,
    /// The format is the text of commands. What it has itself is read, and its values are only values there.
    pub commands: bool,
}

impl Context {
    pub fn of(target: Target) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }
    pub fn with(&self, name: &str, value: impl Into<String>) -> Self {
        let mut extra = (*self.extra).clone();
        extra.retain(|(known, _)| known != name);
        extra.push((name.to_owned(), value.into()));
        Self {
            extra: Rc::new(extra),
            ..self.clone()
        }
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.extra
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| &value[..])
    }
}

const DEEP: u8 = 30;

pub fn is_true(value: &str) -> bool {
    !value.is_empty() && value != "0"
}
fn truth(value: bool) -> String {
    if value { "1" } else { "0" }.to_owned()
}

/// Where one of `ends` comes in a format, outside what is nested in it.
fn end(text: &str, ends: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut at, mut depth) = (0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'#' if bytes.get(at + 1) == Some(&b'{') => {
                depth += 1;
                at += 2;
                continue;
            }
            b'#' if matches!(bytes.get(at + 1), Some(b',' | b'#' | b'}' | b':')) => {
                at += 2;
                continue;
            }
            byte if depth == 0 && ends.as_bytes().contains(&byte) => return Some(at),
            b'}' => depth -= 1,
            _ => {}
        }
        at += 1;
    }
    None
}

/// The parts before and after the first comma.
fn halves(text: &str) -> Option<(&str, &str)> {
    end(text, ",").map(|at| (&text[..at], &text[at + 1..]))
}

struct Modifier<'a, T = &'a str> {
    name: &'a str,
    args: Vec<T>,
}

/// The modifiers of a variable, and the rest.
fn modifiers(text: &str) -> (Vec<Modifier<'_>>, &str) {
    let mut all = Vec::new();
    let mut rest = text;
    loop {
        let Some(first) = rest.chars().next() else {
            return (Vec::new(), text);
        };
        if first == ':' {
            return (all, &rest[1..]);
        }
        if first == ';' {
            rest = &rest[1..];
            continue;
        }
        let two = rest
            .get(..2)
            .filter(|two| matches!(*two, "||" | "&&" | "!=" | "==" | "<=" | ">="));
        let ends = |at: usize| matches!(rest.as_bytes().get(at), Some(b';' | b':'));
        if let Some(name) = two.filter(|_| ends(2)) {
            all.push(Modifier {
                name,
                args: Vec::new(),
            });
            rest = &rest[2..];
            continue;
        }
        if !first.is_ascii() || !"labcdnwtqETSWPLN<>mCsep=".contains(first) {
            return (Vec::new(), text);
        }
        let name = &rest[..1];
        if ends(1) {
            all.push(Modifier {
                name,
                args: Vec::new(),
            });
            rest = &rest[1..];
            continue;
        }
        if !"mCNSst=peq".contains(first) {
            return (Vec::new(), text);
        }
        let Some(mark) = rest[1..].chars().next() else {
            return (Vec::new(), text);
        };
        if mark == '-' || mark.is_ascii_alphanumeric() {
            // One argument without a mark before it.
            let Some(end) = end(&rest[1..], ":;") else {
                return (Vec::new(), text);
            };
            all.push(Modifier {
                name,
                args: vec![&rest[1..=end]],
            });
            rest = &rest[1 + end..];
            continue;
        }
        if !mark.is_ascii_punctuation() || mark == '#' {
            return (Vec::new(), text);
        }
        let mut args = Vec::new();
        let mark = mark.to_string();
        let mut left = &rest[2..];
        loop {
            let Some(at) = end(left, &format!("{mark};:")) else {
                return (Vec::new(), text);
            };
            args.push(&left[..at]);
            let more = left[at..].starts_with(&mark[..]);
            left = &left[at..];
            if !more {
                break;
            }
            left = &left[1..];
            if left.starts_with([';', ':']) {
                break;
            }
        }
        all.push(Modifier { name, args });
        rest = left;
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match (c, rest.peek()) {
            ('#', Some('{')) => {
                depth += 1;
                out.push('#');
            }
            ('#', Some(&next @ (',' | '#' | '}' | ':'))) if depth == 0 => {
                out.push(next);
                rest.next();
            }
            ('}', _) => {
                depth -= 1;
                out.push('}');
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn regex(pattern: &str, ignore_case: bool) -> Option<Regex> {
    Regex::new_bytes(
        &text::to_bytes(pattern),
        Syntax {
            extended: true,
            icase: ignore_case,
            ..Syntax::default()
        },
    )
    .ok()
}

pub fn glob(pattern: &str, value: &str, ignore_case: bool) -> bool {
    let fold = |text: &str| {
        text::to_bytes(&if ignore_case {
            text.to_lowercase()
        } else {
            text.to_owned()
        })
    };
    bu_glob::Pattern::plain(&fold(pattern), bu_glob::Charset::Utf8).matches(&fold(value))
}

/// Put another text for each match, with `\1` for its groups.
fn substitute(pattern: &str, by: &str, value: &str, ignore_case: bool) -> String {
    let Some(regex) = regex(pattern, ignore_case) else {
        return value.to_owned();
    };
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    if bytes.is_empty() {
        return String::new();
    }
    let (mut at, mut last) = (0, 0);
    while at <= bytes.len() {
        let Ok(Some(found)) = regex.captures_at_bytes(bytes, at) else {
            break;
        };
        let Some(whole) = found.first().cloned().flatten() else {
            break;
        };
        out.extend_from_slice(&bytes[at..whole.start]);
        // Nothing right at the start, or right after the match before it, is no match. An anchor is meant to be one.
        let mut letters = if whole.is_empty() && whole.start == last && !pattern.starts_with('^') {
            ""
        } else {
            by
        }
        .bytes();
        last = whole.end;
        while let Some(byte) = letters.next() {
            match (byte, letters.clone().next()) {
                (b'\\', Some(digit @ b'0'..=b'9')) => {
                    letters.next();
                    if let Some(Some(group)) = found.get(usize::from(digit - b'0')) {
                        out.extend_from_slice(&bytes[group.clone()]);
                    }
                }
                _ => out.push(byte),
            }
        }
        at = whole.end;
        if whole.is_empty() {
            at = regex.after(bytes, &whole);
            out.extend_from_slice(bytes.get(whole.end..at).unwrap_or_default());
        }
        // An anchor holds only at the start.
        if pattern.starts_with('^') {
            break;
        }
    }
    out.extend_from_slice(bytes.get(at..).unwrap_or_default());
    String::from_utf8_lossy(&out).into_owned()
}

/// No number has more digits, and nothing is filled up to more columns.
const WIDEST: usize = 10_000;

fn shell_quoted(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        // A shell drops an end of a line with a backslash before it, and takes one without for the end of a command.
        if c == '\n' {
            out.push_str("'\n'");
            continue;
        }
        if "|&;<>()$`\\\"'*?[# =%".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The value of a text that was quoted for a shell.
pub fn unquoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("'\n'") {
            out.push('\n');
            rest = after;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match rest.chars().next().filter(|_| c == '\\') {
            Some(next) => {
                out.push(next);
                rest = &rest[next.len_utf8()..];
            }
            None => out.push(c),
        }
    }
    out
}

/// A number as C's strtod(3) and a conversion take it.
fn number(text: &str, whole: bool) -> Option<f64> {
    let value: f64 = if text.is_empty() {
        0.0
    } else {
        text.trim_start().parse().ok()?
    };
    Some(if whole { value.trunc() } else { value })
}

fn compute(operator: &str, a: f64, b: f64, whole: bool) -> Option<Result<f64, bool>> {
    Some(
        match operator {
            "+" => Ok(a + b),
            "-" => Ok(a - b),
            "*" => Ok(a * b),
            "/" => Ok(a / b),
            "%" | "m" => Ok(a % b),
            "==" => Err((a - b).abs() < 1e-9),
            "!=" => Err((a - b).abs() >= 1e-9),
            "<" => Err(a < b),
            ">" => Err(a > b),
            "<=" => Err(a <= b),
            ">=" => Err(a >= b),
            _ => return None,
        }
        .map(|value| if whole { value.trunc() } else { value }),
    )
}

impl Server {
    /// A format with the times of strftime(3) in it.
    pub fn expand_time(&self, context: &Context, text: &str) -> String {
        self.expand(
            &Context {
                timed: true,
                ..context.clone()
            },
            text,
        )
    }

    /// What `display-message -v` says about how a format becomes a text.
    fn told(&self, context: &Context, line: impl FnOnce() -> String) {
        let Ok(mut told) = self.told.try_borrow_mut() else {
            return;
        };
        if let Some(told) = &mut *told {
            told.push(format!(
                "# {}{}",
                " ".repeat(usize::from(context.depth).saturating_sub(1)),
                line()
            ));
        }
    }

    pub fn time(&self, seconds: i64, format: &str) -> String {
        let made = bu_time::Timestamp::new(seconds, 0)
            .and_then(|time| self.zone.strftime(time, format.as_bytes(), &self.names));
        made.map_or(String::new(), |bytes| {
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }

    pub fn expand(&self, context: &Context, text: &str) -> String {
        let context = Context {
            depth: context.depth + 1,
            ..context.clone()
        };
        if context.depth > DEEP + 1 || text.is_empty() {
            return String::new();
        }
        self.told(&context, || format!("expanding format: {text}"));
        let mut text = std::borrow::Cow::Borrowed(text);
        if context.timed && text.contains('%') {
            text = self.time(now(), &text).into();
            self.told(&context, || format!("after time expanded: {text}"));
        }
        let out = self.expand_all(&context, &text);
        self.told(&context, || format!("result is: {out}"));
        out
    }

    fn expand_all(&self, context: &Context, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('#') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let marks = rest.len() - rest.trim_start_matches('#').len();
            let after = &rest[marks..];
            if after.starts_with('[') {
                self.told(context, || format!("found #*{marks}["));
                out.push_str(&rest[..=marks]);
                rest = &after[1..];
                continue;
            }
            for _ in 0..marks / 2 {
                self.told(context, || "found ##".to_owned());
                out.push('#');
            }
            rest = after;
            if marks % 2 == 0 {
                continue;
            }
            let Some(c) = rest.chars().next() else {
                out.push('#');
                break;
            };
            rest = &rest[c.len_utf8()..];
            match c {
                '{' => {
                    let Some(end) = end(rest, "}") else {
                        return out;
                    };
                    let inside = &rest[..end];
                    self.told(context, || format!("found #{{}}: {inside}"));
                    let value = if context.commands {
                        self.replace_in_commands(context, inside)
                    } else {
                        self.replace(context, inside)
                    };
                    let Some(value) = value else {
                        self.told(context, || format!("failed {inside}"));
                        return out;
                    };
                    self.told(context, || format!("replaced '{inside}' with '{value}'"));
                    out.push_str(&value);
                    rest = &rest[end + 1..];
                }
                '(' => {
                    let mut depth = 1;
                    let end = rest.find(|c| {
                        depth += match c {
                            '(' => 1,
                            ')' => -1,
                            _ => 0,
                        };
                        depth == 0
                    });
                    let Some(end) = end else { return out };
                    self.told(context, || format!("found #(): {}", &rest[..end]));
                    let command = self.expand(
                        &Context {
                            commands: false,
                            ..context.clone()
                        },
                        &rest[..end],
                    );
                    if !context.quiet {
                        let output = self.shown_output(context, &command);
                        self.told(context, || format!("#() result: {output}"));
                        out.push_str(&if context.commands {
                            text::as_value(&output)
                        } else {
                            output
                        });
                    }
                    rest = &rest[end + 1..];
                }
                ',' | '}' => {
                    self.told(context, || format!("found #{c}"));
                    out.push(c);
                }
                _ => match alias(c) {
                    Some(name) => {
                        self.told(context, || format!("found #{c}: {name}"));
                        let value = self.find(context, name);
                        self.tell_found(context, name, value.as_deref());
                        let value = value.unwrap_or_default();
                        self.told(context, || format!("replaced '{name}' with '{value}'"));
                        out.push_str(&if context.commands {
                            text::as_value(&value)
                        } else {
                            value
                        });
                    }
                    None => {
                        out.push('#');
                        out.push(c);
                    }
                },
            }
        }
        out.push_str(rest);
        out
    }

    /// The same in the text of commands. The branches of a condition, the text for each part of a list, and options
    /// can be commands. All else is a value, and stays one.
    fn replace_in_commands(&self, context: &Context, inside: &str) -> Option<String> {
        let (all, rest) = modifiers(inside);
        let is_list = all
            .iter()
            .any(|modifier| matches!(modifier.name, "S" | "W" | "P" | "L"));
        let name = options::index(rest).0;
        let has_own = is_list
            || rest.starts_with(['?', '@'])
            || rest.contains("#{")
            || options::find(name).is_some()
            || all.iter().any(|modifier| modifier.name == "l");
        if has_own
            && all
                .iter()
                .all(|modifier| matches!(modifier.name, "S" | "W" | "P" | "L" | "E" | "T" | "l"))
        {
            return self.replace(context, inside);
        }
        let value = self.replace(
            &Context {
                commands: false,
                ..context.clone()
            },
            inside,
        )?;
        if !all
            .iter()
            .any(|modifier| modifier.name == "q" && modifier.args.is_empty())
        {
            return Some(text::as_value(&value));
        }
        // The backslashes are for a shell. Those outside single quotes go when the command is read, as all do.
        let mut out = String::new();
        let mut rest = value.chars();
        while let Some(c) = rest.next() {
            match rest.clone().next().filter(|_| c == '\\') {
                Some(next) => {
                    out.push(c);
                    out.push_str(&text::as_value(next.encode_utf8(&mut [0; 4])));
                    rest.next();
                }
                None => out.push_str(&text::as_value(c.encode_utf8(&mut [0; 4]))),
            }
        }
        Some(out)
    }

    fn tell_found(&self, context: &Context, name: &str, value: Option<&str>) {
        self.told(context, || match value {
            Some(value) => format!("format '{name}' found: {value}"),
            None => format!("format '{name}' not found"),
        });
    }

    /// What stands between the braces. Without a part that it needs, the text ends there.
    fn replace(&self, context: &Context, inside: &str) -> Option<String> {
        let (all, rest) = modifiers(inside);
        let expand = |text: &str| self.expand(context, text);
        let told = |line: &dyn Fn() -> String| self.told(context, line);
        let all: Vec<Modifier<String>> = all
            .into_iter()
            .map(|Modifier { name, args }| Modifier {
                name,
                args: args.into_iter().map(expand).collect(),
            })
            .collect();
        for (at, modifier) in all.iter().enumerate() {
            told(&|| format!("modifier {at} is {}", modifier.name));
            for (n, arg) in modifier.args.iter().enumerate() {
                told(&|| format!("modifier {at} argument {n}: {arg}"));
            }
        }
        let has = |name: &str| all.iter().any(|modifier| modifier.name == name);
        let get = |name: &str| all.iter().find(|modifier| modifier.name == name);
        let flags = |name: &str| {
            get(name)
                .and_then(|modifier| modifier.args.first())
                .map_or("", |flags| &flags[..])
        };
        if has("l") {
            let text = unescape(rest);
            told(&|| format!("literal string is '{rest}'"));
            return Some(text);
        }
        if has("a") {
            let code = expand(rest)
                .parse()
                .ok()
                .filter(|code| (32..127).contains(code));
            return Some(code.map_or(String::new(), |code: u8| char::from(code).to_string()));
        }
        if has("c") {
            return Some(
                Colour::parse(&expand(rest))
                    .and_then(Colour::value)
                    .map_or(String::new(), |value| format!("{value:06x}")),
            );
        }
        let both = |name: &str, text: &str| {
            let Some((a, b)) = halves(text) else {
                told(&|| format!("compare {name} syntax error: {text}"));
                return None;
            };
            let (a, b) = (expand(a), expand(b));
            for (side, text) in [("left", &a), ("right", &b)] {
                told(&|| format!("compare {name} {side} is: {text}"));
            }
            Some((a, b))
        };
        let mut is_there = true;
        let mut value = if let Some(kind) = ["S", "W", "P", "L"].into_iter().find(|&kind| has(kind))
        {
            self.each(context, kind, rest)
        } else if has("N") {
            let name = expand(rest);
            truth(if flags("N").contains('s') {
                self.session_named(&name).is_some()
            } else {
                let session = context.target.session.and_then(|id| self.sessions.get(&id));
                session.is_some_and(|session| {
                    session.windows.values().any(|link| {
                        self.windows
                            .get(&link.window)
                            .is_some_and(|window| window.name == name)
                    })
                })
            })
        } else if has("C") {
            let text = expand(rest);
            if let Some(pane) = context.target.pane {
                told(&|| format!("search '{text}' pane %{pane}"));
            }
            self.search_pane(context, &text, flags("C")).to_string()
        } else if let Some(operator) = ["==", "!=", "<=", ">=", "<", ">", "||", "&&"]
            .into_iter()
            .find(|&name| has(name))
        {
            let (a, b) = both(operator, rest)?;
            truth(match operator {
                "==" => a == b,
                "!=" => a != b,
                "<=" => a <= b,
                ">=" => a >= b,
                "<" => a < b,
                ">" => a > b,
                "||" => is_true(&a) || is_true(&b),
                _ => is_true(&a) && is_true(&b),
            })
        } else if has("m") {
            let (pattern, value) = both("m", rest)?;
            let (ignore, regular) = (flags("m").contains('i'), flags("m").contains('r'));
            truth(if regular {
                regex(&pattern, ignore).is_some_and(|regex| {
                    regex
                        .is_match_bytes(&text::to_bytes(&value))
                        .unwrap_or(false)
                })
            } else {
                glob(&pattern, &value, ignore)
            })
        } else if let Some(modifier) = get("e") {
            let operator = flags("e");
            let whole = !modifier
                .args
                .get(1)
                .is_some_and(|flags| flags.contains('f'));
            let digits = modifier
                .args
                .get(2)
                .and_then(|n| n.parse().ok())
                .unwrap_or(if whole { 0 } else { 2 })
                .min(WIDEST);
            if compute(operator, 1.0, 1.0, whole).is_none() {
                told(&|| format!("expression has no valid operator: '{operator}'"));
                return Some(String::new());
            }
            let Some((a, b)) = halves(rest).map(|(a, b)| (expand(a), expand(b))) else {
                told(&|| "expression syntax error".to_owned());
                return Some(String::new());
            };
            let mut sides = [0.0; 2];
            for ((side, text), value) in [("left", &a), ("right", &b)].into_iter().zip(&mut sides) {
                let Some(number) = number(text, whole) else {
                    told(&|| format!("expression {side} side is invalid: {text}"));
                    return Some(String::new());
                };
                *value = number;
            }
            told(&|| format!("expression left side is: {:.digits$}", sides[0]));
            told(&|| format!("expression right side is: {:.digits$}", sides[1]));
            let result = match compute(operator, sides[0], sides[1], whole)? {
                Ok(value) if value.is_infinite() || value.is_nan() => {
                    return Some(format!("{:.digits$}", 9223372036854775808f64))
                }
                Ok(value) => format!("{value:.digits$}"),
                Err(holds) if digits == 0 => truth(holds),
                Err(holds) => format!("{:.digits$}", f64::from(u8::from(holds))),
            };
            told(&|| format!("expression result is {result}"));
            result
        } else if let Some(question) = rest.strip_prefix('?') {
            let Some((condition, choices)) = halves(question) else {
                told(&|| format!("condition syntax error: {question}"));
                return None;
            };
            told(&|| format!("condition is: {condition}"));
            let holds = match self.find(context, condition) {
                Some(value) => {
                    told(&|| format!("condition '{condition}' found: {value}"));
                    is_true(&value)
                }
                None => {
                    let value = expand(condition);
                    if value == condition {
                        told(&|| format!("condition '{condition}' not found; assuming false"));
                    }
                    value != condition && is_true(&value)
                }
            };
            let Some((yes, no)) = halves(choices) else {
                told(&|| format!("condition '{condition}' syntax error: {choices}"));
                return None;
            };
            told(&|| format!("condition '{condition}' is {holds}"));
            expand(if holds { yes } else { no })
        } else if rest.contains("#{") {
            told(&|| format!("expanding inner format '{rest}'"));
            expand(rest)
        } else {
            let found = self.find(context, rest);
            is_there = found.is_some();
            let value = found.unwrap_or_default();
            let value = match get("t") {
                Some(modifier) => self.time_as(&value, &modifier.args, context),
                None => value,
            };
            let value = if has("b") {
                value
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            } else {
                value
            };
            let value = if has("d") {
                match value.rsplit_once('/') {
                    Some(("", _)) => "/".to_owned(),
                    Some((dir, _)) => dir.to_owned(),
                    None if value.is_empty() => String::new(),
                    None => ".".to_owned(),
                }
            } else {
                value
            };
            let value = match (has("q"), flags("q")) {
                (true, "") => shell_quoted(&value),
                (true, flags) if flags.contains(['h', 'e']) => value.replace('#', "##"),
                _ => value,
            };
            self.tell_found(context, rest, is_there.then_some(&value));
            value
        };
        if !is_there {
        } else if has("T") || has("E") && context.timed {
            value = self.expand_time(context, &value);
        } else if has("E") {
            value = expand(&value);
        }
        for modifier in all.iter().filter(|modifier| modifier.name == "s") {
            let [pattern, by, rest @ ..] = &modifier.args[..] else {
                continue;
            };
            let (pattern, by) = (expand(pattern), expand(by));
            value = substitute(
                &pattern,
                &by,
                &value,
                rest.first().is_some_and(|flags| flags.contains('i')),
            );
            told(&|| format!("substitute '{pattern}' to '{by}': {value}"));
        }
        if let Some(modifier) = get("=") {
            let limit: isize = modifier
                .args
                .first()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let mark = modifier.args.get(1).cloned().unwrap_or_default();
            let most = limit.unsigned_abs();
            let short = match limit {
                0 => value.clone(),
                1.. => text::styled_start(&value, most),
                _ => text::styled_end(&value, most),
            };
            value = if short == value {
                short
            } else if limit > 0 {
                short + &mark
            } else {
                mark + &short
            };
            if limit != 0 {
                told(&|| format!("applied length limit {limit}: {value}"));
            }
        }
        if let Some(modifier) = get("p") {
            let width: isize = modifier
                .args
                .first()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let spaces = " ".repeat(
                width
                    .unsigned_abs()
                    .min(WIDEST)
                    .saturating_sub(text::width(&value)),
            );
            value = if width > 0 {
                value + &spaces
            } else {
                spaces + &value
            };
            if width != 0 {
                told(&|| format!("applied padding width {width}: {value}"));
            }
        }
        if has("n") {
            value = value.len().to_string();
            told(&|| format!("replacing with length: {value}"));
        }
        if has("w") {
            value = text::styled_width(&value).to_string();
            told(&|| format!("replacing with width: {value}"));
        }
        Some(value)
    }

    /// A time as text.
    fn time_as(&self, value: &str, args: &[String], context: &Context) -> String {
        let Some(time) = value.parse().ok().filter(|&time: &i64| time != 0) else {
            return String::new();
        };
        match args {
            [flag, ..] if flag.contains('p') => self.pretty(time),
            [flag, format, ..] if flag.contains('f') => {
                self.time(time, &self.expand(context, format))
            }
            _ => self.time(time, "%a %b %e %H:%M:%S %Y"),
        }
    }

    fn pretty(&self, time: i64) -> String {
        let now = now();
        let age = now - time;
        let same = |format: &str| self.time(now, format) == self.time(time, format);
        let format = if age < 24 * 3600 {
            "%H:%M"
        } else if same("%Y%m") || age < 28 * 24 * 3600 {
            "%a%d"
        } else if same("%Y") || age < 365 * 24 * 3600 {
            "%d%b"
        } else {
            "%h%y"
        };
        self.time(time, format)
    }

    /// A format for each session, window, pane, or client.
    fn each(&self, context: &Context, kind: &str, text: &str) -> String {
        let target = context.target;
        let (all, current) = halves(text).unwrap_or((text, text));
        let mut out = String::new();
        match kind {
            "S" => {
                for id in self.sorted_sessions() {
                    self.told(context, || format!("session loop: ${id}"));
                    out.push_str(&self.expand(
                        &Context {
                            target: self.target_of(id),
                            kind: 1,
                            ..context.clone()
                        },
                        text,
                    ));
                }
            }
            "W" => {
                let Some(session) = target.session.and_then(|id| self.sessions.get(&id)) else {
                    return out;
                };
                for (&index, link) in &session.windows {
                    self.told(context, || format!("window loop: {index} @{}", link.window));
                    let pane = self.windows.get(&link.window).map(|window| window.active);
                    let target = Target {
                        session: Some(session.id),
                        index: Some(index),
                        window: Some(link.window),
                        pane,
                    };
                    let text = if index == session.current {
                        current
                    } else {
                        all
                    };
                    out.push_str(&self.expand(
                        &Context {
                            target,
                            kind: 2,
                            ..context.clone()
                        },
                        text,
                    ));
                }
            }
            "P" => {
                let Some(window) = target.window.and_then(|id| self.windows.get(&id)) else {
                    return out;
                };
                for &pane in &window.panes {
                    self.told(context, || format!("pane loop: %{pane}"));
                    let text = if pane == window.active { current } else { all };
                    out.push_str(&self.expand(
                        &Context {
                            target: Target {
                                pane: Some(pane),
                                ..target
                            },
                            kind: 3,
                            ..context.clone()
                        },
                        text,
                    ));
                }
            }
            _ => {
                for (&client, own) in &self.clients {
                    self.told(context, || format!("client loop: {}", own.name));
                    out.push_str(&self.expand(
                        &Context {
                            client: Some(client),
                            ..context.clone()
                        },
                        text,
                    ));
                }
            }
        }
        out
    }

    /// The sessions in the order of their names.
    pub fn sorted_sessions(&self) -> Vec<u32> {
        let mut all: Vec<_> = self
            .sessions
            .values()
            .map(|session| (&session.name, session.id))
            .collect();
        all.sort();
        all.into_iter().map(|(_, id)| id).collect()
    }

    /// The first line of the screen with a text, counted from 1.
    pub fn search_pane(&self, context: &Context, pattern: &str, flags: &str) -> usize {
        let Some(pane) = context
            .target
            .pane
            .filter(|_| !context.guest)
            .and_then(|id| self.panes.get(&id))
        else {
            return 0;
        };
        let ignore = flags.contains('i');
        let regular = flags.contains('r').then(|| regex(pattern, ignore));
        let loose = format!("*{pattern}*");
        (0..pane.size().1)
            .find(|&y| {
                let line = pane.row_text(pane.history.lines.len() + y);
                match &regular {
                    Some(regex) => regex.as_ref().is_some_and(|regex| {
                        regex.is_match_bytes(line.as_bytes()).unwrap_or(false)
                    }),
                    None => glob(&loose, &line, ignore),
                }
            })
            .map_or(0, |y| y + 1)
    }

    /// The value of a variable, an option, or a variable of the environment.
    fn find(&self, context: &Context, name: &str) -> Option<String> {
        if name.is_empty() || context.guest && !crate::run::is_open(name) {
            return None;
        }
        if name.starts_with('@') || options::find(name).is_some() {
            let (name, _) = options::index(name);
            let kind = options::find(name).map(|spec| spec.kind);
            if let Some(value) = self.option(context.target.into(), name) {
                return Some(match value {
                    options::Value::Number(n) => n.to_string(),
                    value => value.show(kind, true),
                });
            }
        }
        if let (base, Some(index)) = options::index(name) {
            let array = self.array(context.target.into(), base);
            if let Some((_, value)) = array.into_iter().find(|&(at, _)| at == index) {
                return Some(value);
            }
        }
        if let Some(value) = context.get(name) {
            return Some(value.to_owned());
        }
        let environment = || {
            let session = context.target.session.and_then(|id| self.sessions.get(&id));
            session
                .and_then(|session| session.environment.get(name))
                .or_else(|| self.environment.get(name))
                .map(str::to_owned)
        };
        self.variable(context, name).or_else(environment)
    }

    pub fn variable(&self, context: &Context, name: &str) -> Option<String> {
        let target = context.target;
        let client = || context.client.and_then(|id| self.clients.get(&id));
        let flag = |on: bool| Some(truth(on));
        Some(match name {
            "version" => "3.5a".to_owned(),
            "pid" => std::process::id().to_string(),
            "uid" => self.user.0.to_string(),
            "user" => self.user.1.clone(),
            "host" => self.host.clone(),
            "host_short" => self.host.split('.').next().unwrap_or_default().to_owned(),
            "socket_path" => self.socket.to_string_lossy().into_owned(),
            "start_time" => self.start.to_string(),
            "server_sessions" => self.sessions.len().to_string(),
            "next_session_id" => format!("${}", self.next[0]),
            "config_files" => self.config_files.join(","),
            "session_format" => return flag(context.kind == 1),
            "window_format" => return flag(context.kind == 2),
            "pane_format" => return flag(context.kind == 3 || context.kind == 0),
            "buffer_mode_format" => crate::choose::BUFFER_FORMAT.to_owned(),
            "client_mode_format" => crate::choose::CLIENT_FORMAT.to_owned(),
            "tree_mode_format" => crate::choose::TREE_FORMAT.to_owned(),
            "pane_marked_set" => return flag(self.marked().is_some()),
            _ if name.starts_with("client_") => return self.client_variable(client()?, name),
            _ if name.starts_with("session_")
                || matches!(name, "active_window_index" | "last_window_index") =>
            {
                return self.session_variable(target.session?, name)
            }
            _ if name.starts_with("window_") => return self.window_variable(context, name),
            _ if name.starts_with("mouse_")
                && context.mouse.is_some()
                && !name.ends_with("_flag") =>
            {
                return self.mouse_variable(context, name)
            }
            _ => return self.pane_variable(context, target.pane?, name),
        })
    }

    fn client_variable(&self, client: &crate::client::Client, name: &str) -> Option<String> {
        let session = |id: Option<u32>| {
            id.and_then(|id| self.sessions.get(&id))
                .map(|session| session.name.clone())
                .unwrap_or_default()
        };
        Some(match name {
            "client_activity" => client.activity.to_string(),
            "client_cell_height" | "client_cell_width" if client.control.is_some() => return None,
            "client_cell_height" => client.cell.1.to_string(),
            "client_cell_width" => client.cell.0.to_string(),
            "client_control_mode" => truth(client.control.is_some()),
            "client_created" => client.created.to_string(),
            "client_discarded" => "0".to_owned(),
            "client_flags" => client.flag_names(),
            "client_height" if client.session.is_some() && client.control.is_none() => {
                client.height.to_string()
            }
            "client_key_table" => client.table.clone(),
            "client_last_session" => session(client.last_session),
            "client_name" => client.name.clone(),
            "client_pid" => client.pid.to_string(),
            "client_prefix" => truth(client.table == "prefix"),
            "client_readonly" => truth(client.read_only),
            "client_session" => session(client.session),
            "client_termfeatures" => client.terminal.features(),
            "client_termname" => client.term.clone(),
            "client_termtype" => client.terminal.kind.clone(),
            "client_tty" => client.tty.clone(),
            "client_uid" => client.uid.to_string(),
            "client_user" => client.user.clone(),
            "client_utf8" => truth(client.utf8),
            "client_width" if client.session.is_some() => client.width.to_string(),
            "client_written" => client.peer.written.to_string(),
            _ => return None,
        })
    }

    fn names_of<'a>(clients: impl Iterator<Item = &'a crate::client::Client>) -> String {
        clients
            .map(|client| client.name.clone())
            .collect::<Vec<_>>()
            .join(",")
    }

    fn session_variable(&self, id: u32, name: &str) -> Option<String> {
        let session = self.sessions.get(&id)?;
        let group = || {
            if session.group.is_some() {
                self.group_of(id)
            } else {
                Vec::new()
            }
        };
        let of_group = || {
            self.clients
                .values()
                .filter(|client| client.session.is_some_and(|id| group().contains(&id)))
        };
        Some(match name {
            "session_name" => session.name.clone(),
            "session_id" => format!("${id}"),
            "session_windows" => session.windows.len().to_string(),
            "session_created" => session.created.to_string(),
            "session_activity" => session.activity.to_string(),
            "session_last_attached" => session.last_attached.to_string(),
            "session_path" => session.path.clone(),
            "session_attached" => self.attached(id).count().to_string(),
            "session_attached_list" => Self::names_of(self.attached(id)),
            "session_many_attached" => truth(self.attached(id).count() > 1),
            "session_alerts" => {
                let alerts = session.windows.iter().map(|(index, link)| {
                    let flags = [(link.activity, '#'), (link.bell, '!'), (link.silence, '~')];
                    (
                        index,
                        flags
                            .iter()
                            .filter(|(on, _)| *on)
                            .map(|&(_, flag)| flag)
                            .collect::<String>(),
                    )
                });
                alerts
                    .filter(|(_, flags)| !flags.is_empty())
                    .map(|(index, flags)| format!("{index}{flags}"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            "session_stack" => {
                let before = session
                    .last
                    .iter()
                    .rev()
                    .filter(|index| session.windows.contains_key(index));
                std::iter::once(&session.current)
                    .chain(before)
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            }
            "session_group_size" | "session_group_attached" | "session_group_many_attached"
                if session.group.is_none() =>
            {
                String::new()
            }
            "session_grouped" => truth(session.group.is_some()),
            "session_group" => session.group.clone().unwrap_or_default(),
            "session_group_size" => group().len().to_string(),
            "session_group_list" => {
                let mut names: Vec<_> = group()
                    .iter()
                    .filter_map(|id| self.sessions.get(id))
                    .map(|session| session.name.clone())
                    .collect();
                names.sort();
                names.join(",")
            }
            "session_group_attached" => of_group().count().to_string(),
            "session_group_attached_list" => Self::names_of(of_group()),
            "session_group_many_attached" => truth(of_group().count() > 1),
            "session_marked" => truth(
                self.marked()
                    .is_some_and(|marked| marked.session == Some(id)),
            ),
            "active_window_index" => session.current.to_string(),
            "last_window_index" => session.windows.keys().next_back()?.to_string(),
            _ => return None,
        })
    }

    pub fn window_flags(&self, target: Target) -> Option<String> {
        let session = self.sessions.get(&target.session?)?;
        let link = session.windows.get(&target.index?)?;
        let window = self.windows.get(&link.window)?;
        let mut flags = String::new();
        let mut set = |on: bool, flag: char| {
            if on {
                flags.push(flag)
            }
        };
        set(link.activity, '#');
        set(link.bell, '!');
        set(link.silence, '~');
        set(target.index == Some(session.current), '*');
        set(
            target.index == session.last_index() && target.index != Some(session.current),
            '-',
        );
        set(
            self.marked().is_some_and(|marked| {
                (marked.session, marked.window) == (target.session, Some(window.id))
            }),
            'M',
        );
        set(window.zoomed(), 'Z');
        Some(flags)
    }

    fn window_variable(&self, context: &Context, name: &str) -> Option<String> {
        let target = context.target;
        let window = self.windows.get(&target.window?)?;
        let session = target.session.and_then(|id| self.sessions.get(&id));
        let link = session.and_then(|session| session.windows.get(&target.index?));
        let at = |number: Option<&u32>| truth(number.is_some() && number == target.index.as_ref());
        let sessions = |only_current: bool| {
            let mut all: Vec<u32> = self
                .links_of(window.id)
                .into_iter()
                .filter(|(id, index)| {
                    !only_current
                        || self
                            .sessions
                            .get(id)
                            .is_some_and(|session| session.current == *index)
                })
                .map(|(id, _)| id)
                .collect();
            all.dedup();
            all
        };
        let list = |all: Vec<u32>| {
            all.iter()
                .filter_map(|id| self.sessions.get(id))
                .map(|session| session.name.clone())
                .collect::<Vec<_>>()
                .join(",")
        };
        let viewers = || {
            self.clients.values().filter(|client| {
                client.session.is_some_and(|id| {
                    self.sessions.get(&id).and_then(|session| session.window()) == Some(window.id)
                })
            })
        };
        Some(match name {
            "window_id" => format!("@{}", window.id),
            "window_index" => target.index?.to_string(),
            "window_name" => window.name.clone(),
            "window_width" => window.w.to_string(),
            "window_height" => window.h.to_string(),
            "window_panes" => window.panes.len().to_string(),
            "window_active" => {
                truth(session.is_some_and(|session| Some(session.current) == target.index))
            }
            "window_flags" => self.window_flags(target)?.replace('#', "##"),
            "window_raw_flags" => self.window_flags(target)?,
            "window_layout" => window.full_layout().text(),
            "window_visible_layout" => window.layout.text(),
            "window_zoomed_flag" => truth(window.zoomed()),
            "window_activity" => window.activity.to_string(),
            "window_activity_flag" => truth(link?.activity),
            "window_bell_flag" => truth(link?.bell),
            "window_silence_flag" => truth(link?.silence),
            "window_last_flag" => {
                truth(session?.last_index() == target.index && session?.current != target.index?)
            }
            "window_start_flag" => at(session?.windows.keys().next()),
            "window_end_flag" => at(session?.windows.keys().next_back()),
            "window_stack_index" => {
                let session = session?;
                let before = session
                    .last
                    .iter()
                    .rev()
                    .filter(|index| session.windows.contains_key(index));
                std::iter::once(&session.current)
                    .chain(before)
                    .position(|&index| Some(index) == target.index)
                    .unwrap_or(0)
                    .to_string()
            }
            "window_marked_flag" => truth(self.marked().is_some_and(|marked| {
                (marked.session, marked.index) == (target.session, target.index)
            })),
            "window_linked" => truth(self.places_of(window.id) > 1),
            "window_linked_sessions" => self.links_of(window.id).len().to_string(),
            "window_linked_sessions_list" => list(sessions(false)),
            "window_active_sessions" => sessions(true).len().to_string(),
            "window_active_sessions_list" => list(sessions(true)),
            "window_active_clients" => viewers().count().to_string(),
            "window_active_clients_list" => Self::names_of(viewers()),
            "window_cell_width" => window.cell.0.to_string(),
            "window_cell_height" => window.cell.1.to_string(),
            "window_bigger" => truth(self.view(context.client?).is_some_and(|view| view.bigger)),
            "window_offset_x" => self
                .view(context.client?)
                .filter(|view| view.bigger)
                .map(|view| view.x.to_string())
                .unwrap_or_default(),
            "window_offset_y" => self
                .view(context.client?)
                .filter(|view| view.bigger)
                .map(|view| view.y.to_string())
                .unwrap_or_default(),
            _ => return None,
        })
    }

    fn pane_variable(&self, context: &Context, id: u32, name: &str) -> Option<String> {
        let pane = self.panes.get(&id)?;
        let window = self.windows.get(&pane.window)?;
        let vt = &pane.vt;
        let (w, h) = pane.size();
        let place = self.place_of_pane(id);
        let mouse = vt.mouse_mode();
        let edge = |on: bool| Some(truth(on));
        let colours = || {
            let style = |name: &str| {
                crate::cell::style(&self.expand(
                    &Context {
                        quiet: true,
                        ..context.clone()
                    },
                    self.text(place, name),
                ))
                .look
            };
            let (base, active) = (style("window-style"), style("window-active-style"));
            if window.active == id {
                crate::cell::over(active, &base)
            } else {
                base
            }
        };
        Some(match name {
            "pane_id" => format!("%{id}"),
            "pane_index" => self.pane_number(id).to_string(),
            "pane_width" => w.to_string(),
            "pane_height" => h.to_string(),
            "pane_left" => pane.x.to_string(),
            "pane_right" => (pane.x + w - 1).to_string(),
            "pane_top" => pane.y.to_string(),
            "pane_bottom" => (pane.y + h - 1).to_string(),
            "pane_at_left" => return edge(pane.x == 0),
            "pane_at_right" => return edge(pane.x + w == window.w),
            "pane_at_top" => {
                return edge(
                    pane.y == usize::from(self.names(window.id) == crate::layout::Names::Top),
                )
            }
            "pane_at_bottom" => {
                return edge(
                    pane.y + h
                        == window.h
                            - usize::from(self.names(window.id) == crate::layout::Names::Bottom),
                )
            }
            "pane_active" => return edge(window.active == id),
            "pane_last" => return edge(window.last_pane() == Some(id)),
            "pane_title" => pane.title.clone(),
            "pane_path" => pane.reported_path.clone(),
            "pane_pid" => pane.pid.to_string(),
            "pane_tty" => pane.tty.clone(),
            "pane_dead" => return edge(pane.is_dead()),
            "pane_dead_status" => match pane.ended {
                Some(End::Status(status)) if pane.is_dead() => status.to_string(),
                _ => String::new(),
            },
            "pane_dead_signal" => match pane.ended {
                Some(End::Signal(signal)) if pane.is_dead() => signal.to_string(),
                _ => String::new(),
            },
            "pane_dead_time" => {
                if pane.is_dead() {
                    pane.dead_since.to_string()
                } else {
                    String::new()
                }
            }
            "pane_in_mode" => pane.modes.len().to_string(),
            "pane_mode" => pane.mode()?.name().to_owned(),
            "pane_input_off" => return edge(pane.input_off),
            "pane_pipe" => return edge(pane.pipe.is_some()),
            "pane_marked" => {
                return edge(self.marked().is_some_and(|marked| marked.pane == Some(id)))
            }
            "pane_synchronized" => return edge(self.flag(place, "synchronize-panes")),
            "pane_unseen_changes" => return edge(pane.unseen),
            "pane_search_string" => pane
                .search
                .as_ref()
                .map(|(text, _)| text.clone())
                .unwrap_or_default(),
            "pane_start_command" => match &pane.command[..] {
                [] => String::new(),
                [one] => text::quoted(one),
                all => all
                    .iter()
                    .map(|word| text::quoted(word))
                    .collect::<Vec<_>>()
                    .join(" "),
            },
            "pane_start_path" => pane.path.clone(),
            "pane_current_command" => self
                .current_command(id)
                .unwrap_or_else(|| self.first_command(id)),
            "pane_current_path" => self.current_path(id)?,
            "pane_fg" => match vt.own_colors()[0] {
                Some(color) => Colour::from(libvt::Ink::Fixed(color)),
                None => colours().fg,
            }
            .to_string(),
            "pane_bg" => match vt.own_colors()[1] {
                Some(color) => Colour::from(libvt::Ink::Fixed(color)),
                None => colours().bg,
            }
            .to_string(),
            "pane_key_mode" => match vt.key_mode() {
                0 => "VT10x",
                1 => "Ext 1",
                _ => "Ext 2",
            }
            .to_owned(),
            "pane_tabs" => vt
                .tab_stops()
                .filter(|&x| x > 0)
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(","),
            "alternate_on" => return edge(vt.alternate_screen()),
            "alternate_saved_x" | "alternate_saved_y" => {
                if !vt.alternate_screen() {
                    return Some(u32::MAX.to_string());
                }
                let (x, y) = vt.main().cursor;
                if name.ends_with('x') { x } else { y }.to_string()
            }
            "cursor_x" => (vt.cursor().0 + usize::from(vt.row_is_full())).to_string(),
            "cursor_y" => vt.cursor().1.to_string(),
            "cursor_character" => {
                let (x, y) = vt.cursor();
                text::seen(vt.cell(x, y).display_char()).to_string()
            }
            "cursor_flag" => return edge(vt.cursor_visible()),
            "insert_flag" => return edge(vt.insert_mode()),
            "keypad_cursor_flag" => return edge(vt.application_cursor_keys()),
            "keypad_flag" => return edge(vt.keypad_mode()),
            "origin_flag" => return edge(vt.origin_mode()),
            "wrap_flag" => return edge(vt.autowrap()),
            "mouse_any_flag" => return edge(mouse != 0),
            "mouse_standard_flag" => return edge(mouse == 1000),
            "mouse_button_flag" => return edge(mouse == 1002),
            "mouse_all_flag" => return edge(mouse == 1003),
            "mouse_sgr_flag" => return edge(vt.decimal_mouse()),
            "mouse_utf8_flag" => return edge(false),
            "scroll_region_upper" => vt.scroll_rows().0.to_string(),
            "scroll_region_lower" => vt.scroll_rows().1.to_string(),
            "history_size" => pane.history.lines.len().to_string(),
            "history_limit" => pane.history.limit.to_string(),
            "history_bytes" => (pane.history.bytes() + 40 * h).to_string(),
            "history_all_bytes" => format!(
                "{},{},0,0,0,0",
                pane.history.lines.len() + h,
                pane.history.bytes() + 40 * h
            ),
            _ => return pane.mode()?.variable(self, pane, name),
        })
    }

    /// The place that `select-pane -m` marked, if it is still there.
    pub fn marked(&self) -> Option<Target> {
        let marked = self.marked?;
        let link = self
            .sessions
            .get(&marked.session?)?
            .windows
            .get(&marked.index?)?;
        let pane = self.panes.get(&marked.pane?)?;
        (pane.window == link.window).then_some(marked)
    }
}

use crate::model::End;

fn alias(c: char) -> Option<&'static str> {
    Some(match c {
        'D' => "pane_id",
        'F' => "window_flags",
        'H' => "host",
        'I' => "window_index",
        'P' => "pane_index",
        'S' => "session_name",
        'T' => "pane_title",
        'W' => "window_name",
        'h' => "host_short",
        _ => return None,
    })
}
