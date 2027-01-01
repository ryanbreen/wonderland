//! The functions that a reference can call.
use bu_messages::{tr, tr_bytes};
use crate::{
    text::{is_blank, is_space, push_word, replace_words, split_directory, trim, trim_end, trim_start, words, Pattern, Set, Str, Words as List},
    vars::Frame,
    Make, Res,
};
use std::borrow::Cow;
use std::{
    cmp::Ordering,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    Abspath,
    Addprefix,
    Addsuffix,
    And,
    Basename,
    Call,
    Dir,
    Error,
    Eval,
    File,
    Filter,
    FilterOut,
    Findstring,
    Firstword,
    Flavor,
    Foreach,
    If,
    Info,
    Intcmp,
    Join,
    Lastword,
    Let,
    Notdir,
    Or,
    Origin,
    Patsubst,
    Realpath,
    Shell,
    Sort,
    Strip,
    Subst,
    Suffix,
    Value,
    Warning,
    Wildcard,
    Word,
    Wordlist,
    Words,
}
use Function::*;

/// The name, the fewest arguments, and the most, where 0 is no limit.
const TABLE: [(&[u8], Function, usize, usize); 38] = [
    (b"abspath", Abspath, 0, 1),
    (b"addprefix", Addprefix, 2, 2),
    (b"addsuffix", Addsuffix, 2, 2),
    (b"and", And, 1, 0),
    (b"basename", Basename, 0, 1),
    (b"call", Call, 1, 0),
    (b"dir", Dir, 0, 1),
    (b"error", Error, 0, 1),
    (b"eval", Eval, 0, 1),
    (b"file", File, 1, 2),
    (b"filter", Filter, 2, 2),
    (b"filter-out", FilterOut, 2, 2),
    (b"findstring", Findstring, 2, 2),
    (b"firstword", Firstword, 0, 1),
    (b"flavor", Flavor, 0, 1),
    (b"foreach", Foreach, 3, 3),
    (b"if", If, 2, 3),
    (b"info", Info, 0, 1),
    (b"intcmp", Intcmp, 2, 5),
    (b"join", Join, 2, 2),
    (b"lastword", Lastword, 0, 1),
    (b"let", Let, 3, 3),
    (b"notdir", Notdir, 0, 1),
    (b"or", Or, 1, 0),
    (b"origin", Origin, 0, 1),
    (b"patsubst", Patsubst, 3, 3),
    (b"realpath", Realpath, 0, 1),
    (b"shell", Shell, 0, 1),
    (b"sort", Sort, 0, 1),
    (b"strip", Strip, 0, 1),
    (b"subst", Subst, 3, 3),
    (b"suffix", Suffix, 0, 1),
    (b"value", Value, 0, 1),
    (b"warning", Warning, 0, 1),
    (b"wildcard", Wildcard, 0, 1),
    (b"word", Word, 2, 2),
    (b"wordlist", Wordlist, 3, 3),
    (b"words", Words, 0, 1),
];

impl Function {
    fn named(name: &[u8]) -> Option<&'static (&'static [u8], Function, usize, usize)> {
        let at = TABLE.binary_search_by(|row| row.0.cmp(name)).ok()?;
        TABLE.get(at)
    }

    /// The function that a reference begins with, and where its arguments begin.
    pub fn at(text: &[u8]) -> Option<(Self, usize)> {
        let end = text.iter().take(11).position(|&byte| !(byte.is_ascii_lowercase() || byte == b'-'))?;
        if !is_space(text[end]) {
            return None;
        }
        let row = Self::named(&text[..end])?;
        let blanks = text[end..].iter().take_while(|&&byte| is_space(byte)).count();
        Some((row.1, end + blanks))
    }

    fn row(self) -> &'static (&'static [u8], Function, usize, usize) {
        &TABLE[self as usize]
    }

    /// Whether the function expands its own arguments, as far as it needs them.
    fn is_lazy(self) -> bool {
        matches!(self, If | Or | And | Foreach | Let | Intcmp)
    }
}

impl Make {
    /// Call a function whose arguments begin at `start`. This says how much of the text it took.
    pub fn expand_function(&mut self, function: Function, text: &[u8], start: usize, open: u8, out: &mut Vec<u8>) -> Res<usize> {
        let (name, _, fewest, most) = *function.row();
        let close = if open == b'(' { b')' } else { b'}' };
        let mut args: Vec<&[u8]> = Vec::with_capacity(4);
        let (mut depth, mut from, mut end) = (0, start, None);
        for (at, &byte) in text.iter().enumerate().skip(start) {
            if byte == open {
                depth += 1;
            } else if byte == close {
                if depth == 0 {
                    args.push(&text[from..at]);
                    end = Some(at);
                    break;
                }
                depth -= 1;
            } else if byte == b',' && depth == 0 && args.len() + 1 != most {
                args.push(&text[from..at]);
                from = at + 1;
            }
        }
        let Some(end) = end else {
            return Err(self.fail_bytes(tr_bytes!("unterminated call to function '%s': missing '%c'", name, [close])));
        };
        if function.is_lazy() {
            self.check_count(function, args.len(), fewest)?;
            self.call_lazy(function, &args, out)?;
        } else {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                values.push(self.expand(arg)?);
            }
            self.check_count(function, values.len(), fewest)?;
            self.call_function(function, values, out)?;
        }
        Ok(end + 1)
    }

    fn check_count(&mut self, function: Function, count: usize, fewest: usize) -> Res<()> {
        if count >= fewest {
            return Ok(());
        }
        let name = String::from_utf8_lossy(function.row().0);
        Err(self.fail(&tr!("insufficient number of arguments (%u) to function '%s'", count, name)))
    }

    fn call_lazy(&mut self, function: Function, args: &[&[u8]], out: &mut Vec<u8>) -> Res<()> {
        match function {
            If => {
                let condition = self.expand(trim(args[0]))?;
                match args.get(if condition.is_empty() { 2 } else { 1 }) {
                    Some(branch) => self.expand_into(branch, out),
                    None => Ok(()),
                }
            }
            Or => {
                for arg in args {
                    let value = self.expand(trim(arg))?;
                    if !value.is_empty() {
                        out.extend_from_slice(&value);
                        break;
                    }
                }
                Ok(())
            }
            And => {
                let mut value = Vec::new();
                for arg in args {
                    value = self.expand(trim(arg))?;
                    if value.is_empty() {
                        return Ok(());
                    }
                }
                out.extend_from_slice(&value);
                Ok(())
            }
            Intcmp => self.intcmp(args, out),
            Foreach => {
                let name: Str = trim(&self.expand(args[0])?).into();
                let list = self.expand(args[1])?;
                let mut first = true;
                self.frames.push(Frame::Loop(vec![(name, Str::from(&b""[..]))]));
                let at = self.frames.len() - 1;
                for word in words(&list) {
                    if let Some(Frame::Loop(names)) = self.frames.get_mut(at) {
                        names[0].1 = word.into();
                    }
                    push_word(out, &mut first, b"");
                    self.expand_into(args[2], out)?;
                }
                self.frames.pop();
                Ok(())
            }
            Let => {
                let names = self.expand(args[0])?;
                let list = self.expand(args[1])?;
                let mut rest = trim_start(&list);
                let mut frame: Vec<(Str, Str)> = Vec::new();
                let mut names = words(&names).peekable();
                while let Some(name) = names.next() {
                    let value = if names.peek().is_none() {
                        rest
                    } else {
                        let (word, tail) = crate::text::split_word(rest);
                        rest = tail;
                        word
                    };
                    frame.push((name.into(), value.into()));
                }
                self.frames.push(Frame::Loop(frame));
                self.expand_into(args[2], out)?;
                self.frames.pop();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn intcmp(&mut self, args: &[&[u8]], out: &mut Vec<u8>) -> Res<()> {
        let mut texts = Vec::with_capacity(2);
        for arg in &args[..2] {
            texts.push(self.expand(arg)?);
        }
        let mut numbers = Vec::with_capacity(2);
        for text in &texts {
            let Some(number) = Number::read(trim(text)) else {
                let what = match numbers.is_empty() {
                    true => tr!("non-numeric first argument to 'intcmp' function"),
                    false => tr!("non-numeric second argument to 'intcmp' function"),
                };
                return Err(self.fail_bytes(shown(&what, trim(text))));
            };
            numbers.push(number);
        }
        let order = numbers[0].cmp(&numbers[1]);
        if args.len() == 2 {
            if order == Ordering::Equal {
                numbers[0].write(out);
            }
            return Ok(());
        }
        let branch = match order {
            Ordering::Less => args.get(2),
            Ordering::Equal => args.get(3),
            Ordering::Greater => args.get(4).or(args.get(3)),
        };
        match branch {
            Some(branch) => self.expand_into(branch, out),
            None => Ok(()),
        }
    }

    fn call_function(&mut self, function: Function, mut args: Vec<Vec<u8>>, out: &mut Vec<u8>) -> Res<()> {
        let mut first = true;
        match function {
            Subst => substitute(&args[0], &args[1], &args[2], out),
            Patsubst => replace_words(&args[2], &Pattern::new(&args[0]), &Pattern::new(&args[1]), out),
            Strip => words(&args[0]).for_each(|word| push_word(out, &mut first, word)),
            Findstring => {
                if find(&args[1], &args[0]).is_some() {
                    out.extend_from_slice(&args[0]);
                }
            }
            Filter | FilterOut => filter(&args[0], &args[1], function == Filter, out),
            Sort => {
                let mut list: Vec<&[u8]> = words(&args[0]).collect();
                list.sort_unstable();
                list.dedup();
                list.iter().for_each(|word| push_word(out, &mut first, word));
            }
            Word => {
                let number = self.count(&args[0], || tr!("invalid first argument to 'word' function"))?;
                if number <= 0 {
                    return Err(self.fail(&tr!("first argument to 'word' function must be greater than 0")));
                }
                let place = usize::try_from(number - 1).unwrap_or(usize::MAX);
                out.extend_from_slice(words(&args[1]).nth(place).unwrap_or(b""));
            }
            Wordlist => {
                let first = || tr!("invalid first argument to 'wordlist' function");
                let second = || tr!("invalid second argument to 'wordlist' function");
                let from = self.count(&args[0], first)?;
                if from < 1 {
                    return Err(self.fail_bytes(shown(&first(), from.to_string().as_bytes())));
                }
                let to = self.count(&args[1], second)?;
                if to < 0 {
                    return Err(self.fail_bytes(shown(&second(), to.to_string().as_bytes())));
                }
                if to >= from {
                    let skipped = usize::try_from(from - 1).unwrap_or(usize::MAX);
                    let taken = usize::try_from(to - from).unwrap_or(usize::MAX).saturating_add(1);
                    let mut list = List(&args[2]);
                    if skipped > 0 && list.nth(skipped - 1).is_none() {
                        return Ok(());
                    }
                    // The words stay as far apart as they are in the list.
                    let rest = trim_start(list.0);
                    let mut last = List(rest);
                    let _ = last.nth(taken - 1);
                    out.extend_from_slice(trim_end(&rest[..rest.len() - last.0.len()]));
                }
            }
            Words => out.extend_from_slice(words(&args[0]).count().to_string().as_bytes()),
            Firstword => out.extend_from_slice(words(&args[0]).next().unwrap_or(b"")),
            Lastword => out.extend_from_slice(words(&args[0]).last().unwrap_or(b"")),
            Dir => {
                for word in words(&args[0]) {
                    let directory = split_directory(word).0;
                    push_word(out, &mut first, if directory.is_empty() { b"./" } else { directory });
                }
            }
            Notdir => words(&args[0]).for_each(|word| push_word(out, &mut first, split_directory(word).1)),
            Suffix => {
                for word in words(&args[0]) {
                    if let Some(dot) = suffix_at(word) {
                        push_word(out, &mut first, &word[dot..]);
                    }
                }
            }
            Basename => {
                for word in words(&args[0]) {
                    push_word(out, &mut first, &word[..suffix_at(word).unwrap_or(word.len())]);
                }
            }
            Addsuffix | Addprefix => {
                for word in words(&args[1]) {
                    let (head, tail) = if function == Addprefix { (&args[0][..], word) } else { (word, &args[0][..]) };
                    push_word(out, &mut first, head);
                    out.extend_from_slice(tail);
                }
            }
            Join => {
                let (mut heads, mut tails) = (words(&args[0]), words(&args[1]));
                loop {
                    let (head, tail) = (heads.next(), tails.next());
                    if head.is_none() && tail.is_none() {
                        break;
                    }
                    push_word(out, &mut first, head.unwrap_or(b""));
                    out.extend_from_slice(tail.unwrap_or(b""));
                }
            }
            Wildcard => self.wildcard(&args[0], out),
            Abspath => {
                for word in words(&args[0]) {
                    push_word(out, &mut first, &self.absolute(word));
                }
            }
            Realpath => {
                for word in words(&args[0]) {
                    if let Ok(path) = std::fs::canonicalize(Path::new(OsStr::from_bytes(word))) {
                        push_word(out, &mut first, &path.into_os_string().into_vec());
                    }
                }
            }
            Function::Origin => {
                let origin = match self.find_var(&args[0]) {
                    Some(var) => var.origin.name(),
                    None => "undefined",
                };
                out.extend_from_slice(origin.as_bytes());
            }
            Flavor => out.extend_from_slice(match self.find_var(&args[0]) {
                None => b"undefined",
                Some(var) if var.recursive => b"recursive",
                Some(_) => b"simple",
            }),
            Value => {
                if let Some((value, _)) = self.find(&args[0]) {
                    out.extend_from_slice(&value);
                }
            }
            Info => {
                args[0].push(b'\n');
                self.out.write(&args[0]);
            }
            Warning => self.say_here(&args[0]),
            Error => {
                self.say_here(&fatal(&args[0]));
                return Err(crate::Stop(2));
            }
            Eval => {
                let text = args.swap_remove(0);
                self.eval(text)?;
            }
            Shell => {
                let mut output = self.shell_output(&args[0])?;
                let kept = output.iter().rposition(|&byte| byte != b'\n').map_or(0, |last| last + 1);
                output.truncate(kept);
                let mut rest = &output[..];
                while let Some(end) = bu_bytes::find_byte(rest, b'\n') {
                    out.extend_from_slice(rest[..end].strip_suffix(b"\r").unwrap_or(&rest[..end]));
                    out.push(b' ');
                    rest = &rest[end + 1..];
                }
                out.extend_from_slice(rest.strip_suffix(b"\r").unwrap_or(rest));
            }
            File => self.use_file(&args, out)?,
            Call => self.call(args, out)?,
            If | Or | And | Foreach | Let | Intcmp => {}
        }
        Ok(())
    }

    fn call(&mut self, mut args: Vec<Vec<u8>>, out: &mut Vec<u8>) -> Res<()> {
        let name = trim(&args[0]).to_vec();
        if name.is_empty() {
            return Ok(());
        }
        if let Some(&(_, function, fewest, most)) = Function::named(&name) {
            args.remove(0);
            if most > 0 && args.len() > most {
                let rest = args.split_off(most - 1);
                args.push(rest.join(&b','));
            }
            if args.is_empty() {
                args.push(Vec::new());
            }
            self.check_count(function, args.len(), fewest)?;
            if function.is_lazy() {
                // The arguments are expanded, and must not be so again.
                let quoted: Vec<Vec<u8>> = args.iter().map(|arg| crate::vars::doubled(arg)).collect();
                let quoted: Vec<&[u8]> = quoted.iter().map(Vec::as_slice).collect();
                return self.call_lazy(function, &quoted, out);
            }
            return self.call_function(function, args, out);
        }
        let Some((value, recursive)) = self.find(&name) else {
            self.warn_undefined(&name);
            return Ok(());
        };
        if !recursive {
            out.extend_from_slice(&value);
            return Ok(());
        }
        args[0] = name;
        let name = args[0].clone();
        self.depth += 1;
        self.frames.push(Frame::Call(args.into_iter().map(Str::from).collect()));
        let done = self.expand_variable(&name, &value, true, out);
        self.frames.pop();
        self.depth -= 1;
        done
    }

    /// A number that says how many words, or which. `what` says what is wrong with another text.
    fn count(&mut self, text: &[u8], what: impl FnOnce() -> Cow<'static, str>) -> Res<i64> {
        let text = trim(text);
        let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+")).unwrap_or(text);
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return Err(self.fail_bytes(shown(&what(), text)));
        }
        match std::str::from_utf8(text).ok().and_then(|text| text.parse().ok()) {
            Some(number) => Ok(number),
            None => Err(self.fail_bytes(tr_bytes!("%s: '%s' out of range", what().as_bytes(), text))),
        }
    }

    fn use_file(&mut self, args: &[Vec<u8>], out: &mut Vec<u8>) -> Res<()> {
        let request = trim(&args[0]);
        let (name, reads, appends) = if let Some(name) = request.strip_prefix(b">>") {
            (name, false, true)
        } else if let Some(name) = request.strip_prefix(b">") {
            (name, false, false)
        } else if let Some(name) = request.strip_prefix(b"<") {
            (name, true, false)
        } else {
            return Err(self.fail_bytes(tr_bytes!("file: invalid file operation: %s", request)));
        };
        let name = trim_start(name);
        if name.is_empty() {
            return Err(self.fail(&tr!("file: missing filename")));
        }
        if reads && args.len() > 1 {
            return Err(self.fail(&tr!("file: too many arguments")));
        }
        let path = Path::new(OsStr::from_bytes(name));
        let unopened = |error: &std::io::Error| tr_bytes!("open: %s: %s", name, reason_of(error).as_bytes());
        if reads {
            let mut file = match File::open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(self.fail_bytes(unopened(&error))),
            };
            if let Err(error) = file.read_to_end(out) {
                return Err(self.fail_bytes(tr_bytes!("read: %s: %s", name, reason_of(&error).as_bytes())));
            }
            if out.last() == Some(&b'\n') {
                out.pop();
            }
            return Ok(());
        }
        let opened = OpenOptions::new().write(true).create(true).append(appends).truncate(!appends).open(path);
        let mut file = match opened {
            Ok(file) => file,
            Err(error) => return Err(self.fail_bytes(unopened(&error))),
        };
        if let Some(text) = args.get(1) {
            let mut text = text.clone();
            if text.last() != Some(&b'\n') {
                text.push(b'\n');
            }
            if let Err(error) = file.write_all(&text) {
                return Err(self.fail_bytes(tr_bytes!("write: %s: %s", name, reason_of(&error).as_bytes())));
            }
        }
        self.tree.forget();
        Ok(())
    }

    /// A name from the root, without `.`, `..`, and doubled slashes. Links stay as they are.
    pub fn absolute(&self, name: &[u8]) -> Vec<u8> {
        let mut path: Vec<u8> = if name.starts_with(b"/") { Vec::new() } else { self.directory.clone() };
        for part in name.split(|&byte| byte == b'/') {
            match part {
                b"" | b"." => {}
                b".." => {
                    let kept = bu_bytes::find_last_byte(&path, b'/').unwrap_or(0);
                    path.truncate(kept);
                }
                part => {
                    if path.last() != Some(&b'/') {
                        path.push(b'/');
                    }
                    path.extend_from_slice(part);
                }
            }
        }
        if path.is_empty() {
            path.push(b'/');
        }
        path
    }
}

/// A message that ends make.
pub fn fatal(text: &[u8]) -> Vec<u8> {
    [b"*** ", text, tr!(".  Stop.").as_bytes()].concat()
}

/// A message about a value.
fn shown(what: &str, value: &[u8]) -> Vec<u8> {
    match value.is_empty() {
        true => tr_bytes!("%s: empty value", what.as_bytes()),
        false => [what.as_bytes(), b": '", value, b"'"].concat(),
    }
}

/// The words of the system for an error.
pub fn reason_of(error: &std::io::Error) -> String {
    bu_messages::system(&bu_sys::errno::reason(error)).into_owned()
}

fn suffix_at(word: &[u8]) -> Option<usize> {
    let start = split_directory(word).0.len();
    bu_bytes::find_last_byte(&word[start..], b'.').map(|dot| start + dot)
}

pub fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    let Some((&first, tail)) = part.split_first() else { return Some(0) };
    let mut from = 0;
    while let Some(at) = bu_bytes::find_byte(text.get(from..)?, first) {
        let at = from + at;
        if text[at + 1..].starts_with(tail) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

fn substitute(from: &[u8], to: &[u8], text: &[u8], out: &mut Vec<u8>) {
    if from.is_empty() {
        out.extend_from_slice(text);
        out.extend_from_slice(to);
        return;
    }
    let mut rest = text;
    while let Some(at) = find(rest, from) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    out.extend_from_slice(rest);
}

fn filter(patterns: &[u8], text: &[u8], keep: bool, out: &mut Vec<u8>) {
    let mut plain: Set<Vec<u8>> = Set::default();
    let mut wild = Vec::new();
    for word in words(patterns) {
        let pattern = Pattern::new(word);
        if pattern.is_plain() {
            plain.insert(pattern.before);
        } else {
            wild.push(pattern);
        }
    }
    let mut first = true;
    for word in words(text) {
        let found = plain.contains(word) || wild.iter().any(|pattern| pattern.matches(word));
        if found == keep {
            push_word(out, &mut first, word);
        }
    }
}

/// A whole number of any length: whether it is below 0, and its digits without zeros in front.
#[derive(PartialEq, Eq)]
struct Number<'a>(bool, &'a [u8]);
impl<'a> Number<'a> {
    fn read(text: &'a [u8]) -> Option<Self> {
        let below = text.starts_with(b"-");
        let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+")).unwrap_or(text);
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let zeros = digits.iter().take_while(|&&digit| digit == b'0').count();
        let digits = &digits[zeros..];
        Some(Self(below && !digits.is_empty(), digits))
    }
    fn write(&self, out: &mut Vec<u8>) {
        if self.0 {
            out.push(b'-');
        }
        out.extend_from_slice(if self.1.is_empty() { b"0" } else { self.1 });
    }
}
impl Ord for Number<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        let size = |number: &Self| (number.1.len(), number.1.to_vec());
        match (self.0, other.0) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            // Two numbers below 0 compare as the original compares them: by their digits alone.
            _ => size(self).cmp(&size(other)),
        }
    }
}
impl PartialOrd for Number<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The names that a pattern of the file system stands for, in the order of their bytes.
impl Make {
    fn wildcard(&mut self, patterns: &[u8], out: &mut Vec<u8>) {
        let mut first = true;
        for word in words(patterns) {
            if let Some(found) = self.tree.glob_members(word) {
                // GNU make names the archive alone where the member was a pattern.
                let all = crate::archive::parts(word).is_some_and(|(_, member)| crate::tree::is_pattern(member));
                for (library, member) in found {
                    let name = if all { library } else { [&library[..], b"(", &member, b")"].concat() };
                    push_word(out, &mut first, &name);
                }
                continue;
            }
            for name in self.tree.glob(word) {
                push_word(out, &mut first, &name);
            }
        }
    }
}

/// Whether a command line has nothing but blanks.
pub fn is_blank_line(line: &[u8]) -> bool {
    line.iter().all(|&byte| is_blank(byte) || byte == b'\n')
}

const _: () = {
    // `row` finds a function by its place.
    let mut at = 0;
    while at < TABLE.len() {
        assert!(TABLE[at].1 as usize == at);
        at += 1;
    }
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_in_order() {
        assert!(TABLE.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn numbers_of_any_length_compare() {
        let read = |text: &'static str| Number::read(text.as_bytes()).unwrap();
        assert!(read("-5") > read("-4") && read("-5") < read("4"));
        assert!(read("0012") == read("12"));
        assert!(read("99999999999999999999999") > read("9"));
        assert!(read("-0") == read("0"));
        assert!(Number::read(b"1x").is_none());
    }
}
