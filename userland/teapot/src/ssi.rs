//! ssi: the commands in a page, which put values and the answers of other requests into it.
use crate::{
    conf::{Level, Settings},
    log::{shown, since_epoch},
    relay::Pulled,
    reply::leave_room,
    request::{decode, encode, Escaped},
    serve::Exchange,
};
use bu_bytes::find_byte;
use bu_pcre::{Captures, Options, Regex};
use std::{collections::VecDeque, io, mem::take, rc::Rc};

/// What all pages of one answer share.
#[derive(Default)]
pub struct Shared {
    /// The variables that `set` and `include` have made, with names in small letters.
    vars: Vec<(Vec<u8>, Vec<u8>)>,
    /// The texts of `block`.
    blocks: Vec<(Vec<u8>, Rc<Vec<u8>>)>,
    /// The groups of the last pattern of an `if` that matched.
    groups: Option<(Vec<u8>, Captures)>,
    /// How many requests its pages made.
    count: usize,
}
impl Shared {
    fn set(&mut self, name: &[u8], value: Vec<u8>) {
        match self.vars.iter_mut().find(|(known, _)| known == name) {
            Some((_, old)) => *old = value,
            None => self.vars.push((name.into(), value)),
        }
    }
    fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        let known = self.vars.iter().find(|(known, _)| known == name);
        if let Some((_, value)) = known {
            return Some(value.clone());
        }
        let [digit @ b'0'..=b'9'] = name else {
            return None;
        };
        let (text, groups) = self.groups.as_ref()?;
        let group = groups.get(usize::from(digit - b'0'))?.clone()?;
        Some(text[group].into())
    }
}

const OPEN: &[u8] = b"<!--#";
const CLOSE: &[u8] = b"-->";
/// How long the name of a command, or of a parameter, can be, and how many of these it can have.
const NAME: usize = 32;
const PARAMETERS: usize = 16;
/// How many requests of one page can be under way.
const TOGETHER: usize = 64;
/// How far a page is read ahead of the client.
const AHEAD: usize = 1 << 16;
/// How deep requests can be in each other, and how many one answer can have.
const DEPTH: usize = 50;
const REQUESTS: usize = 1 << 14;
/// How long the text of a block can be.
const BLOCK: usize = 1 << 20;
/// The form of a time without `timefmt`.
pub const FORM: &[u8] = b"%A, %d-%b-%Y %H:%M:%S %Z";
const FAULT: &[u8] = b"[an error occurred while processing the directive]";

struct Command<'a> {
    name: &'a [u8],
    parameters: Vec<(&'a [u8], &'a [u8])>,
}
/// What the text behind the beginning of a command is.
enum Read<'a> {
    /// All of it has to be here first.
    Part,
    /// The command, and where the page goes on.
    Whole(Command<'a>, usize),
    /// What is wrong with it, and where.
    Wrong(String, usize),
}
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}
/// Read a command. `most` is the size of the longest value.
fn read(text: &[u8], most: usize) -> Read<'_> {
    let skip = |from: usize| from + text[from..].iter().take_while(|b| is_space(**b)).count();
    // A name, up to a byte that ends one, and where that is.
    let name = |from: usize| {
        let is_name = |byte: &u8| !is_space(*byte) && !b"-=".contains(byte);
        // One that begins with such a byte has it.
        let first = usize::from(from < text.len());
        let rest = &text[from + first..];
        from + first + rest.iter().take_while(|byte| is_name(byte)).count()
    };
    let start = skip(0);
    let mut at = start + usize::from(start < text.len());
    at += text[at..]
        .iter()
        .take_while(|byte| !is_space(**byte) && **byte != b'-')
        .count();
    let word = &text[start..at];
    let said = || shown(word);
    if word.len() > NAME {
        let word = shown(&word[..=NAME]);
        let text = format!("the \"{word}...\" SSI command is too long");
        return Read::Wrong(text, start + NAME);
    }
    let mut parameters: Vec<(&[u8], &[u8])> = Vec::new();
    loop {
        at = skip(at);
        let Some(&byte) = text.get(at) else {
            return Read::Part;
        };
        if byte == b'-' {
            for expected in [b'-', b'>'] {
                at += 1;
                match text.get(at) {
                    None => return Read::Part,
                    Some(byte) if *byte == expected => (),
                    Some(byte) => {
                        let byte = shown(&[*byte]);
                        let text =
                            format!("unexpected \"{byte}\" symbol in \"{}\" SSI command", said());
                        return Read::Wrong(text, at);
                    }
                }
            }
            let name = word;
            return Read::Whole(Command { name, parameters }, at + 1);
        }
        if parameters.len() == PARAMETERS {
            let text = format!("too many SSI command parameters: \"{}\"", said());
            return Read::Wrong(text, at);
        }
        let end = name(at);
        let key = &text[at..end];
        if key.len() > NAME {
            let key = shown(&key[..=NAME]);
            let text = format!(
                "too long \"{key}...\" parameter in \"{}\" SSI command",
                said()
            );
            return Read::Wrong(text, at + NAME);
        }
        at = skip(end);
        let of = || format!("\"{}\" parameter in \"{}\" SSI command", shown(key), said());
        match text.get(at) {
            None => return Read::Part,
            Some(b'=') => at = skip(at + 1),
            Some(byte) => {
                let byte = shown(&[*byte]);
                let text = format!("unexpected \"{byte}\" symbol after {}", of());
                return Read::Wrong(text, at);
            }
        }
        let quote = match text.get(at) {
            None => return Read::Part,
            Some(byte @ (b'"' | b'\'')) => *byte,
            Some(byte) => {
                let byte = shown(&[*byte]);
                let text = format!("unexpected \"{byte}\" symbol before value of {}", of());
                return Read::Wrong(text, at);
            }
        };
        let from = at + 1;
        at = from;
        loop {
            if at - from > most {
                let value = shown(&text[from..at]);
                let text = format!("too long \"{value}...\" value of {}", of());
                return Read::Wrong(text, at);
            }
            match text.get(at) {
                None => return Read::Part,
                Some(b'\\') => at += 1 + usize::from(at + 1 < text.len()),
                Some(byte) if *byte == quote => break,
                Some(_) => at += 1,
            }
        }
        let value = &text[from..at];
        at += 1;
        match text.get(at) {
            None => return Read::Part,
            Some(byte) if is_space(*byte) || *byte == b'-' => (),
            Some(byte) => {
                let (byte, value) = (shown(&[*byte]), shown(value));
                let text = format!(
                    "unexpected \"{byte}\" symbol after \"{value}\" value of {}",
                    of()
                );
                return Read::Wrong(text, at);
            }
        }
        parameters.push((key, value));
    }
}

/// Append a value up to its first variable, and give what is behind the dollar of that. A
/// backslash takes from quotes, from a backslash, and from a dollar what they mean. One at the
/// very end, as in the pattern /a\/, is nothing.
fn part<'a>(raw: &'a [u8], has_variables: bool, out: &mut Vec<u8>) -> Option<&'a [u8]> {
    let mut rest = raw;
    loop {
        let is_own = |byte: &u8| *byte == b'\\' || has_variables && *byte == b'$';
        let end = rest.iter().position(is_own).unwrap_or(rest.len());
        out.extend(&rest[..end]);
        rest = match &rest[end..] {
            [] | [b'\\'] => return None,
            [b'$', rest @ ..] => return Some(rest),
            [_, next @ (b'"' | b'\'' | b'\\' | b'$'), rest @ ..] => {
                out.push(*next);
                rest
            }
            [slash, rest @ ..] => {
                out.push(*slash);
                rest
            }
        };
    }
}
/// A value without variables.
fn plain(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    part(raw, false, &mut out);
    out
}
/// The name of a variable, whose letters are small ones.
fn named(raw: &[u8]) -> Vec<u8> {
    let mut name = plain(raw);
    name.make_ascii_lowercase();
    name
}
/// A value with its variables filled in. The error is for one that is none.
fn fill(raw: &[u8], mut get: impl FnMut(&[u8]) -> Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let (mut out, mut rest) = (Vec::with_capacity(raw.len()), raw);
    while let Some(behind) = part(rest, true, &mut out) {
        let inside = behind.strip_prefix(b"{");
        let text = inside.unwrap_or(behind);
        let is_name = |byte: &&u8| byte.is_ascii_alphanumeric() || **byte == b'_';
        let end = match text {
            [b'0'..=b'9', ..] if inside.is_none() => 1,
            text => text.iter().take_while(is_name).count(),
        };
        let name = &text[..end];
        rest = &text[end..];
        if name.is_empty() {
            let raw = shown(&plain(raw));
            return Err(format!("invalid variable name in \"{raw}\""));
        }
        if inside.is_some() {
            let [b'}', behind @ ..] = rest else {
                let name = shown(name);
                return Err(format!(
                    "the closing bracket in \"{name}\" variable is missing"
                ));
            };
            rest = behind;
        }
        let value = get(&name.to_ascii_lowercase()).unwrap_or_default();
        match out.is_empty() {
            true => out = value,
            false => out.extend(value),
        }
    }
    Ok(out)
}

/// The text of a block, in place of an answer that fails.
pub struct Stub {
    pub text: Rc<Vec<u8>>,
    /// Those of the page that has the block. The answer can come from a place without commands.
    pub settings: Rc<Settings>,
}

/// How far an `if` is.
#[derive(Clone, Copy, PartialEq)]
enum If {
    /// There is none.
    Out,
    /// None of its conditions held so far.
    Not,
    /// One of them did.
    Did,
    /// It has had its `else`.
    Else,
}
/// What comes out of a page, one behind the other.
enum Item {
    Bytes(Vec<u8>),
    /// The answer of the first request that is under way.
    Answer,
    /// That answer, which becomes a variable.
    Value(Vec<u8>, Vec<u8>),
}
/// The page of one answer.
pub struct Page {
    /// What came of it, and is not settled.
    input: Vec<u8>,
    has_all: bool,
    /// Whether what comes up to the end of a command belongs to one that is wrong.
    is_wrong: bool,
    /// The block that is under way: its name, and its text so far, unless that was too long.
    block: Option<(Vec<u8>, Option<Vec<u8>>)>,
    stage: If,
    /// Whether what comes now is for the client.
    shows: bool,
    /// Whether an answer has to be here first.
    waits: bool,
    out: VecDeque<Item>,
    fault: Vec<u8>,
    form: Vec<u8>,
    settings: Rc<Settings>,
}
impl Page {
    pub fn new(settings: Rc<Settings>) -> Self {
        Self {
            input: Vec::new(),
            has_all: false,
            is_wrong: false,
            block: None,
            stage: If::Out,
            shows: true,
            waits: false,
            out: VecDeque::new(),
            fault: FAULT.into(),
            form: FORM.into(),
            settings,
        }
    }
    /// Whether it has room for more of the page.
    pub fn wants_more(&self) -> bool {
        let size = |item: &Item| match item {
            Item::Bytes(bytes) => bytes.len(),
            _ => 0,
        };
        !self.has_all
            && !self.waits
            && self.out.iter().map(size).sum::<usize>() < AHEAD
            && self.input.len() < self.most().saturating_add(OPEN.len())
    }
    /// The size of the longest command.
    fn most(&self) -> usize {
        let longest = self.settings.ssi_value_length.saturating_add(4 * NAME);
        AHEAD.max(PARAMETERS.saturating_mul(longest))
    }
    pub fn is_over(&self) -> bool {
        self.has_all && self.input.is_empty() && self.out.is_empty()
    }
    /// Take the next part of the page.
    pub fn take(&mut self, x: &mut Exchange, part: Vec<u8>, is_last: bool) {
        match self.input.is_empty() {
            true => self.input = part,
            false => self.input.extend(part),
        }
        self.has_all |= is_last;
        self.go(x);
    }
    fn put(&mut self, x: &Exchange, bytes: &[u8]) {
        if let Some((name, mut text)) = self.block.take() {
            if let Some(kept) = &mut text {
                if kept.len() + bytes.len() <= BLOCK {
                    kept.extend(bytes);
                } else {
                    let name = shown(&name);
                    log(x, &format!("the text of the \"{name}\" block is too long"));
                    self.show_fault(x);
                    text = None;
                }
            }
            self.block = Some((name, text));
            return;
        }
        if !self.shows || bytes.is_empty() {
            return;
        }
        match self.out.back_mut() {
            Some(Item::Bytes(last)) => last.extend(bytes),
            _ => self.out.push_back(Item::Bytes(bytes.into())),
        }
    }
    /// Do what the commands say that are here.
    fn go(&mut self, x: &mut Exchange) {
        let mut input = take(&mut self.input);
        let mut at = 0;
        // Most of a page is text, which stays where it is.
        if !self.waits && !self.is_wrong && self.shows && self.block.is_none() {
            let (start, _) = beginning(&input);
            if start != 0 {
                let rest = input.split_off(start);
                self.out.push_back(Item::Bytes(input));
                input = rest;
            }
        }
        while !self.waits && at < input.len() && x.included() < TOGETHER {
            let rest = &input[at..];
            if self.is_wrong {
                let end = rest.windows(CLOSE.len()).position(|part| part == CLOSE);
                let Some(end) = end else {
                    at = match self.has_all {
                        true => input.len(),
                        false => at + rest.len().saturating_sub(CLOSE.len() - 1),
                    };
                    break;
                };
                at += end + CLOSE.len();
                self.is_wrong = false;
                self.show_fault(x);
                continue;
            }
            let (start, is_whole) = beginning(rest);

            self.put(x, &rest[..start]);
            at += start;
            if !is_whole {
                // Only what comes next can tell.
                if self.has_all {
                    self.put(x, &rest[start..]);
                    at = input.len();
                }
                break;
            }
            let rest = &rest[start + OPEN.len()..];
            match read(rest, self.settings.ssi_value_length) {
                Read::Part if self.has_all => at = input.len(),
                Read::Part if rest.len() >= self.most() => {
                    log(x, "a SSI command is too long");
                    self.is_wrong = true;
                }
                Read::Part => break,
                // Within a block, all but its end is text.
                Read::Whole(command, _) if self.block.is_some() && command.name != b"endblock" => {
                    self.put(x, OPEN);
                    at += OPEN.len();
                }
                Read::Wrong(..) if self.block.is_some() => {
                    self.put(x, OPEN);
                    at += OPEN.len();
                }
                Read::Wrong(text, end) => {
                    at += OPEN.len() + end;
                    log(x, &text);
                    self.is_wrong = true;
                }
                Read::Whole(command, end) => {
                    at += OPEN.len() + end;
                    if let Err(text) = self.run(x, &command) {
                        log(x, &text);
                        self.show_fault(x);
                    }
                }
            }
        }
        self.input = match at {
            0 => input,
            at => input[at..].into(),
        };
    }

    /// Say that a command is wrong, where the page does not show, too.
    fn show_fault(&mut self, x: &Exchange) {
        if !self.settings.ssi_silent_errors {
            let shows = std::mem::replace(&mut self.shows, true);
            let fault = self.fault.clone();
            self.put(x, &fault);
            self.shows = shows;
        }
    }

    /// Do what a command says. The error says why not.
    fn run(&mut self, x: &mut Exchange, command: &Command) -> Result<(), String> {
        let is_if = matches!(command.name, b"elif" | b"else" | b"endif");
        if !self.shows && !is_if {
            return Ok(());
        }
        let (known, needed): (&[&[u8]], &[&[u8]]) = match command.name {
            b"include" => (&[b"virtual", b"file", b"wait", b"set", b"stub"], &[]),
            b"echo" => (&[b"var", b"default", b"encoding"], &[b"var"]),
            b"config" => (&[b"errmsg", b"timefmt"], &[]),
            b"set" => (&[b"var", b"value"], &[b"var", b"value"]),
            b"if" | b"elif" => (&[b"expr"], &[b"expr"]),
            b"block" => (&[b"name"], &[b"name"]),
            b"else" | b"endif" | b"endblock" => (&[], &[]),
            name => return Err(format!("invalid SSI command: \"{}\"", shown(name))),
        };
        let name = || shown(command.name);
        for (number, (key, _)) in command.parameters.iter().enumerate() {
            let mut before = command.parameters[..number].iter();
            let is_known = known.contains(key);
            if is_known && !before.any(|(own, _)| own == key) {
                continue;
            }
            let (key, name) = (shown(key), name());
            return Err(match is_known {
                true => format!("duplicate \"{key}\" parameter in \"{name}\" SSI command"),
                false => format!("invalid parameter name: \"{key}\" in \"{name}\" SSI command"),
            });
        }
        let get = |key: &[u8]| {
            let mut all = command.parameters.iter();
            all.find(|(known, _)| *known == key).map(|(_, raw)| *raw)
        };
        if let Some(key) = needed.iter().find(|key| get(key).is_none()) {
            let (key, name) = (shown(key), name());
            return Err(format!(
                "mandatory \"{key}\" parameter is absent in \"{name}\" SSI command"
            ));
        }
        let given = |key: &[u8]| get(key).unwrap_or_default();
        match command.name {
            b"include" => self.include(x, get)?,
            b"echo" => {
                let encoding = get(b"encoding").map(plain);
                let encoding = encoding.as_deref().unwrap_or(b"entity");
                if ![&b"none"[..], b"url", b"entity"].contains(&encoding) {
                    // Such a value counts as none, and shows as it is safe.
                    let encoding = shown(encoding);
                    let text = format!("unknown encoding \"{encoding}\" in the \"echo\" command");
                    log(x, &text);
                }
                let name = named(given(b"var"));
                let value = self.value(x, &name).unwrap_or_else(|| {
                    let default = get(b"default").map(plain);
                    default.unwrap_or_else(|| b"(none)".into())
                });
                let shown = match encoding {
                    b"none" => value,
                    b"url" => value.iter().flat_map(|byte| in_address(*byte)).collect(),
                    _ => entities(&value),
                };
                self.put(x, &shown);
            }
            b"config" => {
                if let Some(raw) = get(b"errmsg") {
                    self.fault = plain(raw);
                }
                if let Some(raw) = get(b"timefmt") {
                    self.form = plain(raw);
                }
            }
            b"set" => {
                let value = self.fill(x, given(b"value"))?;
                let name = named(given(b"var"));
                x.pages().set(&name, value);
            }
            b"if" => {
                if self.stage != If::Out {
                    return Err("the \"if\" command inside the \"if\" command".into());
                }
                self.shows = self.holds(x, given(b"expr"))?;
                self.stage = if self.shows { If::Did } else { If::Not };
            }
            b"block" => {
                let name = plain(given(b"name"));
                self.block = Some((name, Some(Vec::new())));
            }
            b"endblock" => {
                if let Some((name, Some(text))) = self.block.take() {
                    let blocks = &mut x.pages().blocks;
                    if !blocks.iter().any(|(known, _)| *known == name) {
                        blocks.push((name, Rc::new(text)));
                    }
                }
            }
            _ => match (command.name, self.stage) {
                (_, If::Out) | (b"else" | b"elif", If::Else) => {
                    return Err(format!("invalid context of SSI command: \"{}\"", name()));
                }
                (b"endif", _) => (self.stage, self.shows) = (If::Out, true),
                (b"else", stage) => (self.stage, self.shows) = (If::Else, stage == If::Not),
                (_, If::Not) => {
                    self.shows = self.holds(x, given(b"expr"))?;
                    self.stage = if self.shows { If::Did } else { If::Not };
                }
                _ => self.shows = false,
            },
        }
        Ok(())
    }
    /// The value of a variable: one of the pages, or one of the request.
    fn value(&self, x: &mut Exchange, name: &[u8]) -> Option<Vec<u8>> {
        if let Some(value) = x.pages().get(name) {
            return Some(value);
        }
        match name {
            b"date_local" => Some(x.time_as(&self.form, true)),
            b"date_gmt" => Some(x.time_as(&self.form, false)),
            name => {
                let var = x.config.names.known(name)?;
                x.value(&var)
            }
        }
    }
    fn fill(&self, x: &mut Exchange, raw: &[u8]) -> Result<Vec<u8>, String> {
        fill(raw, |name| self.value(x, name))
    }
    /// Whether an expression holds. It is a text, which holds unless it is empty, or two of them
    /// with = or != between, where the second can be a pattern between slashes.
    fn holds(&self, x: &mut Exchange, raw: &[u8]) -> Result<bool, String> {
        let is_text = |byte: &u8| byte.is_ascii_alphanumeric() || b"_${}\"'".contains(byte);
        let end = raw.iter().take_while(|byte| is_text(byte)).count();
        let (left, rest) = raw.split_at(end);
        let left = self.fill(x, &left.to_ascii_lowercase())?;
        let blank = |text: &'_ [u8]| text.iter().take_while(|byte| **byte == b' ').count();
        let rest = &rest[blank(rest)..];
        let (is_equal, rest) = match rest {
            [] => return Ok(!left.is_empty()),
            [b'=', rest @ ..] => (true, rest),
            [b'!', b'=', rest @ ..] => (false, rest),
            _ => return Err(format!("invalid expression in \"{}\"", shown(raw))),
        };
        let right = &rest[blank(rest)..];
        let [b'/', inside @ ..] = right else {
            return Ok((left == self.fill(x, right)?) == is_equal);
        };
        let text = match inside {
            [] => return Ok((left == b"/") == is_equal),
            [text @ .., b'/'] => self.fill(x, text)?,
            _ => return Err(format!("invalid expression in \"{}\"", shown(raw))),
        };
        let options = Options {
            charset: bu_bytes::Charset::Bytes,
            icase: false,
            whole: false,
        };
        let regex = Regex::with_options(&text, options)
            .map_err(|error| format!("pcre2_compile() failed: {error} in \"{}\"", shown(&text)))?;
        // A pattern that runs into the matcher's limit does not match.
        let Some(groups) = regex.captures_bytes(&left).ok().flatten() else {
            return Ok(!is_equal);
        };
        if is_equal {
            let pages = x.pages();
            for (group, name) in regex.named_groups() {
                let span = groups.get(*group).cloned().flatten();
                let value = span.map_or(&b""[..], |span| &left[span]);
                pages.set(&name.to_ascii_lowercase().into_bytes(), value.into());
            }
            pages.groups = Some((left, groups));
        }
        Ok(is_equal)
    }
    fn include<'a>(
        &mut self,
        x: &mut Exchange,
        get: impl Fn(&[u8]) -> Option<&'a [u8]>,
    ) -> Result<(), String> {
        let raw = match (get(b"virtual"), get(b"file")) {
            (Some(raw), None) | (None, Some(raw)) => raw,
            (None, None) => return Err("no parameter in \"include\" SSI command".into()),
            (Some(one), Some(other)) => {
                return Err(format!(
                    "inclusion may be either virtual=\"{}\" or file=\"{}\"",
                    shown(one),
                    shown(other)
                ));
            }
        };
        let (set, stub) = (get(b"set").map(plain), get(b"stub").map(plain));
        if set.is_some() && stub.is_some() {
            let text = "\"set\" and \"stub\" cannot be used together in \"include\" SSI command";
            return Err(text.into());
        }
        let waits = match get(b"wait").map(plain).as_deref() {
            None | Some(b"no") => false,
            Some(b"yes") => true,
            Some(word) => {
                let word = shown(word);
                return Err(format!(
                    "invalid value \"{word}\" in the \"wait\" parameter"
                ));
            }
        };
        let mut uri = self.fill(x, raw)?;
        if !uri.starts_with(b"/") {
            // It is beside the page.
            let slash = x.path.iter().rposition(|byte| *byte == b'/');
            let folder = &x.path[..slash.map_or(0, |slash| slash + 1)];
            uri = [folder, &uri].concat();
        }
        let mut parts = uri.splitn(2, |byte| *byte == b'?');
        let path = decode(parts.next().unwrap_or_default());
        let args = parts.next().map(<[u8]>::to_vec);
        let climbs = path.split(|byte| *byte == b'/').any(|name| name == b"..");
        if climbs || path.contains(&0) {
            return Err(format!("unsafe URI \"{}\" was detected", shown(&uri)));
        }
        let stub = match stub {
            None => None,
            Some(name) => {
                let known = x.pages().blocks.iter().find(|(known, _)| *known == name);
                let Some((_, text)) = known else {
                    let name = shown(&name);
                    return Err(format!("\"stub\"=\"{name}\" for \"include\" not found"));
                };
                Some(Stub {
                    text: Rc::clone(text),
                    settings: Rc::clone(&self.settings),
                })
            }
        };
        let count = &mut x.pages().count;
        *count += 1;
        if *count > REQUESTS {
            return Err(format!("more than {REQUESTS} requests for one page"));
        }
        if x.depth > DEPTH {
            let path = shown(&x.path);
            return Err(format!("subrequests cycle while processing \"{path}\""));
        }
        x.include(&path, args, stub);
        self.waits = waits || set.is_some();
        self.out.push_back(match set {
            None => Item::Answer,
            Some(name) => {
                let name = name.to_ascii_lowercase();
                // It is there even if nothing comes for it.
                if x.pages().get(&name).is_none() {
                    x.pages().set(&name, Vec::new());
                }
                Item::Value(name, Vec::new())
            }
        });
        Ok(())
    }

    /// Append at most so many bytes of what is here for the client.
    pub fn give(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        // What is ahead of an answer goes out together with it, if that is a file or the like.
        if x.has_new() {
            return Ok(Pulled::Dry);
        }
        let start = out.len();
        while out.len() - start < most {
            let room = most - (out.len() - start);
            let (pulled, status) = match self.out.front_mut() {
                None if self.input.is_empty() => break,
                None => {
                    // What waited for an answer goes on.
                    let before = self.input.len();
                    self.go(x);
                    if self.out.is_empty() && self.input.len() == before {
                        break;
                    }
                    continue;
                }
                Some(Item::Bytes(bytes)) => {
                    if bytes.len() <= room {
                        match out.is_empty() {
                            true => std::mem::swap(out, bytes),
                            false => out.append(bytes),
                        }
                        if let Some(Item::Bytes(bytes)) = self.out.pop_front() {
                            leave_room(bytes);
                        }
                    } else {
                        out.extend(bytes.drain(..room));
                    }
                    continue;
                }
                Some(Item::Answer) => x.read_included(out, room)?,
                Some(Item::Value(_, value)) => {
                    let result = x.read_included(value, 1 << 16)?;
                    if value.len() > self.settings.subrequest_output_buffer_size {
                        let text = format!("too big subrequest response: {}", value.len());
                        log(x, &text);
                        return Ok(Pulled::Broken);
                    }
                    result
                }
            };
            match pulled {
                Pulled::Some => (),
                Pulled::Dry => break,
                // One that breaks off is no fault of the others.
                Pulled::End | Pulled::Broken => {
                    let is_whole = matches!(pulled, Pulled::End);
                    if let Some(Item::Value(name, value)) = self.out.pop_front() {
                        if is_whole && (200..300).contains(&status) {
                            x.pages().set(&name, value);
                        }
                    }
                    // The one that the page waits for is the last one.
                    self.waits &= self.out.iter().any(|item| !matches!(item, Item::Bytes(_)));
                }
            }
        }
        Ok(match out.len() > start {
            true => Pulled::Some,
            false if self.is_over() => Pulled::End,
            false => Pulled::Dry,
        })
    }
}

fn log(x: &Exchange, text: &str) {
    let text = format!("{text} while sending response to client");
    x.log(Level::Error, &text);
}
/// Where a command begins, or can begin in the last bytes, and whether all of its beginning is here.
///
/// The second byte tells, since few pages have it anywhere else, and all have many of the first.
fn beginning(text: &[u8]) -> (usize, bool) {
    let mut from = 1;
    while let Some(next) = text.get(from..).and_then(|rest| find_byte(rest, OPEN[1])) {
        let start = from + next - 1;
        let part = &text[start..text.len().min(start + OPEN.len())];
        if OPEN.starts_with(part) {
            return (start, part.len() == OPEN.len());
        }
        from += next + 1;
    }
    let is_cut = text.last() == Some(&OPEN[0]);
    (text.len() - usize::from(is_cut), false)
}
/// A byte as it is in an address.
fn in_address(byte: u8) -> Vec<u8> {
    match byte {
        b'\'' => b"%27".into(),
        b'?' => vec![byte],
        byte => encode(&[byte], Escaped::Path),
    }
}
fn entities(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &byte in value {
        match byte {
            b'&' => out.extend(b"&amp;"),
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            b'"' => out.extend(b"&quot;"),
            byte => out.push(byte),
        }
    }
    out
}

impl Exchange {
    /// What the pages of the answer share.
    fn pages(&mut self) -> &mut Shared {
        self.pages.get_or_insert_default()
    }
    /// The time in a form of strftime(3), of the server or of Greenwich.
    pub fn time_as(&self, form: &[u8], is_local: bool) -> Vec<u8> {
        self.clock
            .shape(since_epoch().as_secs() as i64, form, is_local)
    }
}

/// However a page is cut up, its commands are the same.
#[test]
fn commands_of_a_page() {
    let say = |text: &str| match read(text.as_bytes(), 9) {
        Read::Part => "part".into(),
        Read::Whole(command, end) => {
            let said =
                |(key, raw): &(&[u8], &[u8])| format!(" {}[{}]", shown(key), shown(&plain(raw)));
            let all: String = command.parameters.iter().map(said).collect();
            format!("{}{all} {}", shown(command.name), &text[end..])
        }
        Read::Wrong(why, at) => format!("{why} at {}", &text[at..]),
    };
    let whole = " echo\n var = \"a\\\"b\" x='\"' -->rest";
    assert_eq!(say(whole), "echo var[a\\x22b] x[\\x22] rest");
    for end in 0..whole.len() - 4 {
        assert_eq!(say(&whole[..end]), "part", "{end}");
    }
    let unexpected = |what: &str| format!("unexpected {what}");
    for (text, wanted) in [
        (
            "-->x",
            unexpected("\">\" symbol in \"-\" SSI command at >x"),
        ),
        (
            "e x-->",
            unexpected("\"-\" symbol after \"x\" parameter in \"e\" SSI command at -->"),
        ),
        (
            "e x=y-->",
            unexpected("\"y\" symbol before value of \"x\" parameter in \"e\" SSI command at y-->"),
        ),
        (
            "e x=\"y\"z-->",
            unexpected(
                "\"z\" symbol after \"y\" value of \"x\" parameter in \"e\" SSI command at z-->",
            ),
        ),
        (
            "e x=\"123456789\" --->",
            unexpected("\"-\" symbol in \"e\" SSI command at ->"),
        ),
    ] {
        assert_eq!(say(text), wanted, "{text}");
    }
    assert!(say("e x=\"1234567890\" -->").starts_with("too long \"1234567890...\" value"));
}
#[test]
fn values_with_variables() {
    let fill = |text: &str| {
        let get = |name: &[u8]| (name != b"no").then(|| [b"<", name, b">"].concat());
        fill(text.as_bytes(), get).map(|value| String::from_utf8(value).unwrap())
    };
    assert_eq!(fill("a$B-${c}d$12$no.").unwrap(), "a<b>-<c>d<1>2.");
    assert_eq!(fill(r#"\$a \\$a \"\'\d\"#).unwrap(), r#"$a \<a> "'\d"#);
    assert_eq!(
        fill("a $ b").unwrap_err(),
        "invalid variable name in \"a $ b\""
    );
    let text = "the closing bracket in \"a\" variable is missing";
    assert_eq!(fill("${a").unwrap_err(), text);
}
