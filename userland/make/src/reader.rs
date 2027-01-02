//! Reads makefiles: conditionals, variables, directives, and rules.
use bu_messages::{text, tr, Message};
use crate::text::seen;
use crate::{
    files::{Added, Dep, FileId, Line, Recipe, Rule, RuleDep},
    text::{
        before, collapse, find_outside, is_blank, is_space, slashes_before, split_directory, split_word, trim, trim_end, trim_start, without_comment, without_dot,
        words, Pattern, Str,
    },
    tree::{path, with_home},
    vars::{parse_assignment, parse_define, Assignment, Export, Frame, Modifiers, Op, Origin},
    Make, Place, Res,
};
use std::{borrow::Cow, rc::Rc};

/// A makefile that was read, or that has to be made first.
#[derive(Debug, Clone)]
pub struct Makefile {
    pub file: FileId,
    /// `-include`: nobody minds if it is not there.
    pub optional: bool,
    pub place: Option<Place>,
    /// Why it could not be read.
    pub trouble: Option<Message>,
}

/// An `ifeq` or its kind that has no `endif` yet.
struct Condition {
    /// Whether the lines count now.
    active: bool,
    /// Whether one of its branches did already, or none may.
    done: bool,
    seen_else: bool,
}

/// How the targets of a rule stand to one another.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Single,
    Double,
}

/// A rule whose recipe may go on.
struct Open {
    targets: Vec<Vec<u8>>,
    kind: Kind,
    grouped: bool,
    /// The pattern between the two colons.
    fixed: Option<Vec<u8>>,
    deps: Vec<u8>,
    lines: Vec<Line>,
    place: Option<Place>,
}

/// The lines of one makefile, or of one `eval`.
struct Lines<'a> {
    text: &'a [u8],
    at: usize,
    number: u32,
}
impl<'a> Lines<'a> {
    /// The next line of the file, with its number.
    fn physical(&mut self) -> Option<(&'a [u8], u32)> {
        let rest = self.text.get(self.at..).filter(|rest| !rest.is_empty())?;
        let end = bu_bytes::find_byte(rest, b'\n').unwrap_or(rest.len());
        self.at += end + 1;
        self.number += 1;
        Some((&rest[..end], self.number - 1))
    }
    /// The next line with those that a backslash at the end joins to it.
    fn logical(&mut self) -> Option<(&'a [u8], u32)> {
        let start = self.at;
        let (mut line, number) = self.physical()?;
        while slashes_before(line, line.len()) % 2 == 1 {
            let Some((more, _)) = self.physical() else {
                // At the end of the file an empty line joins. Without a line end, as in an eval, the
                // backslash is one like others.
                line = &self.text[start..];
                break;
            };
            line = &self.text[start..start + line.len() + 1 + more.len()];
        }
        Some((line, number))
    }
}

/// A line of a recipe. The file can end behind its backslash, and the shell still finds a line end there.
fn recipe(text: &[u8]) -> Str {
    if slashes_before(text, text.len()) % 2 == 1 {
        return [text, b"\n"].concat().into();
    }
    text.into()
}

/// The words that begin a line of their own.
fn is_word(line: &[u8], word: &[u8]) -> bool {
    line.strip_prefix(word).is_some_and(|rest| rest.first().is_none_or(|&byte| is_blank(byte)))
}

fn is_endef(line: &[u8]) -> bool {
    is_word(line, b"endef") || line.starts_with(b"endef#")
}

/// Whether a line of a part that is left out begins a definition of several lines.
fn begins_define(line: &[u8]) -> bool {
    let mut rest = line;
    for word in [&b"override"[..], b"private", b"export", b"unexport"].iter().cycle().take(12) {
        if is_word(rest, word) {
            rest = trim_start(&rest[word.len()..]);
        }
    }
    is_word(rest, b"define") && parse_assignment(line).is_none()
}

impl Make {
    /// Read a makefile by its name. What says that it is not there.
    pub fn read_makefile(&mut self, name: &[u8]) -> Result<Res<()>, std::io::Error> {
        let name = without_dot(name);
        let bytes = std::fs::read(path(name))?;
        // The list can be long, so its bytes are in one buffer all the time, and copied once.
        let mut list = std::mem::take(&mut self.list);
        let known: &[u8] = self.vars.get(&b"MAKEFILE_LIST"[..]).map_or(b"", |var| &var.value);
        if list != known {
            list.clear();
            list.extend_from_slice(known);
        }
        if !list.is_empty() {
            list.push(b' ');
        }
        list.extend_from_slice(name);
        let done = self.set(b"MAKEFILE_LIST", list.as_slice().into(), false, Origin::File);
        self.list = list;
        if let Err(stop) = done {
            return Ok(Err(stop));
        }
        let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let text: Cow<'_, [u8]> = if crate::functions::find(text, b"\r\n").is_some() {
            let mut plain = Vec::with_capacity(text.len());
            for line in text.split_inclusive(|&byte| byte == b'\n') {
                match line.strip_suffix(b"\r\n") {
                    Some(line) => {
                        plain.extend_from_slice(line);
                        plain.push(b'\n');
                    }
                    None => plain.extend_from_slice(line),
                }
            }
            plain.into()
        } else {
            text.into()
        };
        let place = self.place.take();
        let done = self.parse(name.into(), &text, 1, false);
        if done.is_ok() {
            self.place = place;
        }
        Ok(done)
    }

    /// Read what a function made as part of the makefile.
    pub fn eval(&mut self, text: Vec<u8>) -> Res<()> {
        let place = self.place.clone();
        let (file, line) = match &place {
            Some(place) => (place.file.clone(), place.line),
            None => (Str::from(&b""[..]), 0),
        };
        let outer = self.value_place.take();
        self.parse(file, &text, line, true)?;
        (self.place, self.value_place) = (place, outer);
        Ok(())
    }

    fn parse(&mut self, name: Str, text: &[u8], first: u32, inner: bool) -> Res<()> {
        let mut lines = Lines { text, at: 0, number: first };
        let mut conditions: Vec<Condition> = Vec::new();
        let mut open: Option<Open> = None;
        let mut skips_define = false;
        while let Some((raw, number)) = lines.logical() {
            let ignoring = conditions.last().is_some_and(|condition| !condition.active);
            if skips_define {
                skips_define = !is_endef(trim_start(raw));
                continue;
            }
            let mut tabbed = false;
            if raw.first() == Some(&self.prefix_byte) {
                if ignoring && open.is_some() {
                    continue;
                }
                if let Some(open) = &mut open {
                    // In what a function made, each recipe counts from the line of the function.
                    // GNU make counts the lines of a recipe from its first one, and not those of the file.
                    let from = if inner { first } else { open.lines.first().map_or(number, |line| line.number) };
                    let number = from + u32::try_from(open.lines.len()).unwrap_or(0);
                    open.lines.push(Line { text: recipe(&raw[1..]), number });
                    continue;
                }
                tabbed = true;
            }
            // What a function made has the line of the function in messages.
            self.place = Some(Place { file: name.clone(), line: if inner { first } else { number } });
            let body = if tabbed { &raw[1..] } else { raw };
            let line: Cow<'_, [u8]> = if bu_bytes::find_byte(body, b'\n').is_some() { collapse(body, self.posix).into() } else { body.into() };
            let line = trim_start(&line);
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            if self.condition(line, &mut conditions)? {
                continue;
            }
            if ignoring {
                // An "else" in the value is a part of it.
                skips_define = begins_define(line);
                continue;
            }
            if let Some(assignment) = parse_assignment(line) {
                self.close(&mut open)?;
                self.assign_line(&assignment)?;
                continue;
            }
            if self.directive(line, &mut lines, &mut open)? {
                continue;
            }
            self.close(&mut open)?;
            if tabbed {
                return Err(self.fail(tr!("recipe commences before first target")));
            }
            open = self.rule_line(body, if inner { first } else { number })?;
        }
        if !conditions.is_empty() {
            let line = if inner { first } else { lines.number };
            self.place = Some(Place { file: name, line });
            return Err(self.fail(tr!("missing 'endif'")));
        }
        self.close(&mut open)
    }

    /// Whether the line is part of a conditional, which it then takes effect on.
    fn condition(&mut self, line: &[u8], conditions: &mut Vec<Condition>) -> Res<bool> {
        let end = line.iter().position(|&byte| is_blank(byte) || byte == b'#').unwrap_or(line.len());
        let (word, rest) = line.split_at(end);
        let rest = trim_start(rest);
        let extra = |rest: &[u8]| !trim(&without_comment(rest)).is_empty();
        match word {
            b"endif" => {
                if extra(rest) {
                    self.say_here(&tr!("extraneous text after '%s' directive", "endif"));
                }
                if conditions.pop().is_none() {
                    return Err(self.fail(tr!("extraneous '%s'", "endif")));
                }
            }
            b"else" => {
                let ignored = conditions.len() > 1 && !conditions[conditions.len() - 2].active;
                let Some(condition) = conditions.last_mut() else {
                    return Err(self.fail(tr!("extraneous '%s'", "else")));
                };
                if condition.seen_else {
                    return Err(self.fail(tr!("only one 'else' per conditional")));
                }
                let end = rest.iter().position(|&byte| is_blank(byte)).unwrap_or(rest.len());
                if matches!(&rest[..end], b"ifeq" | b"ifneq" | b"ifdef" | b"ifndef") {
                    if condition.done || ignored {
                        condition.active = false;
                    } else {
                        let holds = self.test(&rest[..end], &rest[end..])?;
                        if let Some(condition) = conditions.last_mut() {
                            condition.active = holds;
                            condition.done = holds;
                        }
                    }
                } else {
                    condition.seen_else = true;
                    condition.active = !condition.done;
                    condition.done = true;
                    if extra(rest) {
                        self.say_here(&tr!("extraneous text after '%s' directive", "else"));
                    }
                }
            }
            b"ifeq" | b"ifneq" | b"ifdef" | b"ifndef" => {
                if conditions.last().is_some_and(|condition| !condition.active) {
                    conditions.push(Condition { active: false, done: true, seen_else: false });
                } else {
                    let holds = self.test(word, rest)?;
                    conditions.push(Condition { active: holds, done: holds, seen_else: false });
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn test(&mut self, word: &[u8], rest: &[u8]) -> Res<bool> {
        let invalid = || tr!("invalid syntax in conditional");
        let rest = without_comment(rest);
        let rest = trim(&rest);
        if matches!(word, b"ifdef" | b"ifndef") {
            let name = self.expand(rest)?;
            let name = trim(&name);
            if name.iter().any(|&byte| is_space(byte)) {
                return Err(self.fail(invalid()));
            }
            let has_value = self.find(name).is_some_and(|(value, _)| !value.is_empty());
            return Ok(has_value == (word == b"ifdef"));
        }
        let (first, second, tail) = match rest.first() {
            Some(b'(') => {
                // The comma and the last parenthesis stand outside of all others.
                let mut depth = 0i32;
                let (mut comma, mut end) = (None, None);
                for (at, &byte) in rest.iter().enumerate().skip(1) {
                    match byte {
                        b'(' => depth += 1,
                        b')' if depth == 0 && comma.is_some() => {
                            end = Some(at);
                            break;
                        }
                        b')' => depth -= 1,
                        b',' if depth <= 0 && comma.is_none() => (comma, depth) = (Some(at), 0),
                        _ => {}
                    }
                }
                let (Some(comma), Some(end)) = (comma, end) else { return Err(self.fail(invalid())) };
                (trim_end(&rest[1..comma]), trim_start(&rest[comma + 1..end]), &rest[end + 1..])
            }
            Some(&quote @ (b'"' | b'\'')) => {
                let Some(end) = bu_bytes::find_byte(&rest[1..], quote) else { return Err(self.fail(invalid())) };
                let first = &rest[1..=end];
                let more = trim_start(&rest[end + 2..]);
                let Some(&quote @ (b'"' | b'\'')) = more.first() else { return Err(self.fail(invalid())) };
                let Some(end) = bu_bytes::find_byte(&more[1..], quote) else { return Err(self.fail(invalid())) };
                (first, &more[1..=end], &more[end + 2..])
            }
            _ => return Err(self.fail(invalid())),
        };
        let first = self.expand(first)?;
        let second = self.expand(second)?;
        if !trim(tail).is_empty() {
            self.say_here(&tr!("extraneous text after '%s' directive", seen(word)));
        }
        Ok((first == second) == (word == b"ifeq"))
    }

    fn assign_line(&mut self, assignment: &Assignment<'_>) -> Res<()> {
        let name = self.expand(assignment.name)?;
        let name = trim(&name);
        if name.is_empty() {
            return Err(self.fail(tr!("empty variable name")));
        }
        let value = without_comment(assignment.value);
        self.assign_global(name, assignment.op, &value, assignment.modifiers)
    }

    fn assign_global(&mut self, name: &[u8], op: Op, value: &[u8], modifiers: Modifiers) -> Res<()> {
        let origin = if modifiers.over { Origin::Override } else { Origin::File };
        self.assign(name, op, value, origin)?;
        if modifiers.export.is_some() || modifiers.private {
            if let Some(var) = self.vars.get_mut(name) {
                var.private = modifiers.private;
                var.export = modifiers.export.unwrap_or(var.export);
            }
            self.environment = None;
        }
        Ok(())
    }

    /// Whether the line is a directive. Its effects are then done.
    fn directive(&mut self, line: &[u8], lines: &mut Lines<'_>, open: &mut Option<Open>) -> Res<bool> {
        let mut modifiers = Modifiers::default();
        let mut rest = line;
        loop {
            let end = rest.iter().position(|&byte| is_blank(byte)).unwrap_or(rest.len());
            let (word, tail) = rest.split_at(end);
            let tail = trim_start(tail);
            match word {
                b"override" => modifiers.over = true,
                b"private" => modifiers.private = true,
                b"export" => modifiers.export = Some(Export::Yes),
                b"unexport" => modifiers.export = Some(Export::No),
                b"define" => {
                    self.close(open)?;
                    self.define(tail, lines, modifiers)?;
                    return Ok(true);
                }
                b"undefine" => {
                    self.close(open)?;
                    let name = self.expand(&without_comment(tail))?;
                    let name = trim(&name);
                    if name.is_empty() {
                        return Err(self.fail(tr!("empty variable name")));
                    }
                    let origin = if modifiers.over { Origin::Override } else { Origin::File };
                    if self.vars.get(name).is_some_and(|var| var.origin <= origin) {
                        self.vars.remove(name);
                        self.environment = None;
                    }
                    return Ok(true);
                }
                _ => break,
            }
            if tail.is_empty() {
                break;
            }
            rest = tail;
        }
        let end = line.iter().position(|&byte| is_blank(byte)).unwrap_or(line.len());
        let (word, tail) = line.split_at(end);
        match word {
            b"export" | b"unexport" => {
                self.close(open)?;
                let export = if word == b"export" { Export::Yes } else { Export::No };
                let names = self.expand(&without_comment(tail))?;
                if trim(&names).is_empty() {
                    self.export_all = word == b"export";
                }
                for name in words(&names) {
                    if !self.vars.contains_key(name) {
                        // From now on it is there, with nothing in it.
                        self.set(name, Str::from(&b""[..]), false, Origin::File)?;
                    }
                    if let Some(var) = self.vars.get_mut(name) {
                        var.export = export;
                    }
                }
                self.environment = None;
            }
            b"include" | b"-include" | b"sinclude" => {
                self.close(open)?;
                let names = self.expand(&without_comment(tail))?;
                self.include(&names, word != b"include")?;
            }
            b"load" | b"-load" => {
                self.close(open)?;
                let names = self.expand(&without_comment(tail))?;
                if word == b"load" && !trim(&names).is_empty() {
                    return Err(self.fail(tr!("The 'load' operation is not supported on this platform")));
                }
            }
            b"vpath" => {
                self.close(open)?;
                let text = self.expand(&without_comment(tail))?;
                self.vpath(&text);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn define(&mut self, header: &[u8], lines: &mut Lines<'_>, modifiers: Modifiers) -> Res<()> {
        let header = without_comment(header);
        let (name, op, extra) = parse_define(&header);
        let name = self.expand(name)?;
        let name = trim(&name).to_vec();
        if name.is_empty() {
            return Err(self.fail(tr!("empty variable name")));
        }
        if !trim(extra).is_empty() {
            self.say_here(&tr!("extraneous text after '%s' directive", "define"));
        }
        let started = self.place.clone();
        let mut value: Vec<u8> = Vec::new();
        let mut first = true;
        let mut depth = 1;
        let last = loop {
            let Some((raw, number)) = lines.logical() else {
                self.place = started;
                return Err(self.fail(tr!("missing 'endef', unterminated 'define'")));
            };
            let line: Cow<'_, [u8]> = if bu_bytes::find_byte(raw, b'\n').is_some() { collapse(raw, self.posix).into() } else { raw.into() };
            if raw.first() != Some(&self.prefix_byte) {
                let inner = trim_start(&line);
                if is_word(inner, b"define") {
                    depth += 1;
                } else if is_endef(inner) {
                    depth -= 1;
                    if depth == 0 {
                        if !trim(&without_comment(&inner[5..])).is_empty() {
                            self.place = started.as_ref().map(|place| Place { file: place.file.clone(), line: number });
                            self.say_here(&tr!("extraneous text after '%s' directive", "endef"));
                        }
                        break number;
                    }
                }
            }
            if !std::mem::take(&mut first) {
                value.push(b'\n');
            }
            value.extend_from_slice(&line);
        };
        // What goes wrong in the value now is at the last line, and the variable is at the first.
        self.place = started.as_ref().map(|place| Place { file: place.file.clone(), line: last });
        self.assign_global(&name, op, &value, modifiers)?;
        if let Some(var) = self.vars.get_mut(&name[..]).filter(|var| var.place == self.place) {
            var.place.clone_from(&started);
        }
        self.place = started;
        Ok(())
    }

    /// `vpath PATTERN DIRECTORIES`, `vpath PATTERN`, or `vpath`.
    fn vpath(&mut self, text: &[u8]) {
        let (pattern, rest) = split_word(text);
        if pattern.is_empty() {
            self.vpaths.clear();
            return;
        }
        let directories = search_path(rest);
        if directories.is_empty() {
            self.vpaths.retain(|(text, ..)| **text != *pattern);
        } else {
            self.vpaths.push((pattern.into(), Pattern::new(pattern), directories));
        }
    }

    fn include(&mut self, names: &[u8], optional: bool) -> Res<()> {
        for word in self::names(names) {
            let mut found = Vec::new();
            self.names_of(&word, &mut found);
            for name in found {
                self.include_one(&name, optional)?;
            }
        }
        Ok(())
    }

    fn include_one(&mut self, name: &[u8], optional: bool) -> Res<()> {
        let name = without_dot(name);
        self.debug(0, 'v', || {
            let optional = if optional { tr!(" (don't care)") } else { Message::default() };
            tr!("Reading makefile '%s'", seen(name)) + tr!(" (search path)") + optional + tr!(" (no ~ expansion)") + "..."
        });
        // A makefile that includes itself ends here and not on the stack.
        let turn = self.makefiles.len();
        self.depth += 8;
        if self.depth > crate::expand::DEEPEST {
            return Err(self.fail(tr!("makefiles include one another too deeply")));
        }
        let mut result = self.read_makefile(name);
        let mut read = name.to_vec();
        if !name.starts_with(b"/") && result.as_ref().is_err_and(is_missing) {
            for directory in self.include_directories.clone() {
                let other = [&directory[..], name].join(&b'/');
                let again = self.read_makefile(&other);
                if !again.as_ref().is_err_and(is_missing) {
                    result = again;
                    read = other;
                    break;
                }
            }
        }
        self.depth -= 8;
        let trouble = match result {
            Ok(done) => {
                done?;
                None
            }
            Err(error) if is_missing(&error) => Some(crate::functions::reason_of(&error)),
            Err(error) => {
                let reason = crate::functions::reason_of(&error);
                (self.place, self.value_place) = (None, None);
                return Err(self.fail(text!("%s: %s", seen(&read), reason)));
            }
        };
        let file = self.file(without_dot(&read));
        (self.files[file].flags.mentioned, self.files[file].flags.explicit) = (true, true);
        self.makefiles.insert(turn.min(self.makefiles.len()), Makefile { file, optional, place: self.place.clone(), trouble });
        Ok(())
    }

    /// A line that is a rule, or a variable of a target.
    fn rule_line(&mut self, raw: &[u8], number: u32) -> Res<Option<Open>> {
        let place = self.place.clone();
        let stop = find_outside(raw, |at, byte| (byte == b';' || byte == b'#') && slashes_before(raw, at) % 2 == 0);
        let whole = collapse(raw, self.posix);
        let whole = without_comment(&whole);
        let colon = find_outside(&whole, |at, byte| (byte == b':' || byte == b';') && slashes_before(&whole, at) % 2 == 0);
        if let Some(colon) = colon.filter(|&colon| whole[colon] == b':') {
            let length = if whole[colon + 1..].starts_with(b":") { 2 } else { 1 };
            // As the name of a prerequisite, `a\=b` is the file `a=b`.
            let right = &whole[colon + length..];
            let quoted = find_outside(right, |_, byte| byte == b'=').is_some_and(|at| slashes_before(right, at) % 2 == 1);
            if let Some(assignment) = parse_assignment(right).filter(|_| !quoted) {
                let any = self.target_variable(&whole[..colon], &assignment)?;
                let nothing = Open { targets: Vec::new(), kind: Kind::Single, grouped: false, fixed: None, deps: Vec::new(), lines: Vec::new(), place };
                return Ok((!any).then_some(nothing));
            }
        }
        let mut lines = Vec::new();
        let head = match stop {
            Some(at) => {
                if raw[at] == b';' {
                    lines.push(Line { text: recipe(&raw[at + 1..]), number });
                }
                collapse(&raw[..=at], self.posix)
            }
            None => collapse(raw, self.posix),
        };
        let head = if lines.is_empty() { once_more(&before(&head, b"#")) } else { before(&head, b"#;").into_owned() };
        let head = with_equals(head);
        let mut text = self.expand(&head)?;
        if lines.is_empty() {
            let (head, recipe) = divided(&text, b';');
            lines.extend(recipe.map(|text| Line { text: text.into(), number }));
            text = head;
        }
        if trim(&text).is_empty() {
            // Behind a macro that leaves nothing, a semicolon does no harm.
            if !lines.is_empty() && trim(&head).is_empty() {
                return Err(self.fail(tr!("missing rule before recipe")));
            }
            return Ok(None);
        }
        let Some(colon) = find_unquoted(&text, b':') else {
            let spaces = raw.starts_with(b"        ") && self.prefix_byte == b'\t';
            return Err(self.fail(&match spaces {
                true => tr!("missing separator (did you mean TAB instead of 8 spaces?)"),
                false => tr!("missing separator"),
            }));
        };
        let mut left = &text[..colon];
        let mut right = &text[colon + 1..];
        let kind = match right.strip_prefix(b":") {
            Some(rest) => {
                right = rest;
                Kind::Double
            }
            None => Kind::Single,
        };
        let grouped = left.last() == Some(&b'&');
        if grouped {
            left = &left[..left.len() - 1];
        }
        let mut targets = Vec::new();
        for word in self::targets(left) {
            self.names_of(&word, &mut targets);
        }
        self.posix |= targets.iter().any(|target| target == b".POSIX");
        if targets.is_empty() {
            // Its recipe is for nothing, too.
            return Ok(Some(Open { targets, kind, grouped, fixed: None, deps: Vec::new(), lines, place }));
        }
        let mut fixed = None;
        if let Some(colon) = find_unquoted(right, b':') {
            let text = &right[..colon];
            let mut patterns = self::targets(text);
            let Some(mut pattern) = patterns.next() else { return Err(self.fail(tr!("missing target pattern"))) };
            let mut more = patterns.next().is_some();
            if bu_bytes::find_byte(text, b'\n').is_some() {
                // The end of a line inside of a value does not part two patterns.
                let mut parts = text.split(|&byte| is_blank(byte)).filter(|part| !part.is_empty());
                pattern = parts.next().unwrap_or_default().to_vec().into();
                more = parts.next().is_some();
            }
            if more {
                return Err(self.fail(tr!("multiple target patterns")));
            }
            if Pattern::new(&pattern).is_plain() {
                return Err(self.fail(tr!("target pattern contains no '%%'")));
            }
            fixed = Some(without_dot(&pattern).to_vec());
            right = &right[colon + 1..];
        }
        let deps = trim(right).to_vec();
        Ok(Some(Open { targets, kind, grouped, fixed, deps, lines, place }))
    }

    /// The names that a word of a rule stands for.
    fn names_of(&mut self, word: &[u8], out: &mut Vec<Vec<u8>>) {
        if let Some(found) = self.tree.glob_members(word).filter(|found| !found.is_empty()) {
            out.extend(found.into_iter().map(|(library, member)| [without_dot(&library), b"(", &member, b")"].concat()));
            return;
        }
        // The file system reads the backslashes of a name with such a sign, if the file is there.
        if word.iter().any(|byte| b"*?[".contains(byte)) || word.first() == Some(&b'~') {
            let found = self.tree.glob(word);
            if !found.is_empty() {
                out.extend(found.into_iter().map(|name| without_dot(&name).to_vec()));
                return;
            }
        }
        let word = if word.first() == Some(&b'~') { with_home(word) } else { word.to_vec() };
        out.push(without_dot(&word).to_vec());
    }

    /// Set a variable for targets. The line has lost its comment already. The answer is whether there are any.
    fn target_variable(&mut self, targets: &[u8], assignment: &Assignment<'_>) -> Res<bool> {
        let name = self.expand(assignment.name)?;
        let name = trim(&name);
        if name.is_empty() {
            return Err(self.fail(tr!("empty variable name")));
        }
        let targets = self.expand(targets)?;
        let mut names = Vec::new();
        for word in self::targets(&targets) {
            self.names_of(&word, &mut names);
        }
        let any = !names.is_empty();
        for target in names {
            let pattern = Pattern::new(&target);
            if pattern.is_plain() {
                let file = self.file(&pattern.before);
                let mut own = std::mem::take(&mut self.files[file].own);
                // What is expanded now sees the variables that the target has so far.
                let scope = self.scope_of(&own);
                self.frames.push(Frame::Own(scope));
                let done = self.assign_own(&mut own, name, assignment.op, assignment.value, assignment.modifiers);
                self.frames.pop();
                self.files[file].own = own;
                self.files[file].flags.mentioned = true;
                done?;
            } else {
                let mut own = Vec::new();
                self.assign_own(&mut own, name, assignment.op, assignment.value, assignment.modifiers)?;
                self.pattern_vars.push((pattern, own));
            }
        }
        Ok(any)
    }

    /// Enter the rule whose recipe has ended.
    fn close(&mut self, open: &mut Option<Open>) -> Res<()> {
        let Some(open) = open.take().filter(|open| !open.targets.is_empty()) else { return Ok(()) };
        let place = std::mem::replace(&mut self.place, open.place.clone());
        self.enter_rule(open)?;
        self.place = place;
        Ok(())
    }

    fn enter_rule(&mut self, mut open: Open) -> Res<()> {
        let recipe = (!open.lines.is_empty()).then(|| {
            let file = open.place.as_ref().map(|place| place.file.clone()).filter(|file| !file.is_empty());
            Rc::new(Recipe { file, lines: open.lines.clone(), prefix: self.prefix_byte })
        });
        if open.grouped && recipe.is_none() {
            return Err(self.fail(tr!("grouped targets must provide a recipe")));
        }
        let later = self.second && bu_bytes::find_byte(&open.deps, b'$').is_some();
        let patterns = open.targets.iter().filter(|target| !Pattern::new(target).is_plain()).count();
        if patterns > 0 {
            if open.fixed.is_some() {
                return Err(self.fail(tr!("mixed implicit and static pattern rules")));
            }
            if patterns < open.targets.len() && !Pattern::new(&open.targets[0]).is_plain() {
                return Err(self.fail(tr!("mixed implicit and normal rules")));
            }
        }
        if patterns > 0 && patterns < open.targets.len() {
            // Behind a file, a pattern is left out with a word that it should not be there.
            for _ in 0..patterns {
                self.say_here(&tr!("*** mixed implicit and normal rules: deprecated syntax"));
            }
            open.targets.retain(|target| Pattern::new(target).is_plain());
        } else if patterns > 0 {
            let deps = if later { Vec::new() } else { self.rule_deps(&open.deps) };
            let rule = Rule {
                targets: open.targets.iter().map(|target| (Str::from(&target[..]), Pattern::new(target))).collect(),
                deps,
                later: later.then(|| Str::from(&open.deps[..])),
                recipe,
                terminal: open.kind == Kind::Double,
                busy: false,
            };
            self.add_rule(rule, true);
            return Ok(());
        }
        if self.running && !open.deps.is_empty() {
            return Err(self.fail(tr!("prerequisites cannot be defined in recipes")));
        }
        let fixed = open.fixed.as_deref().map(Pattern::new);
        // Without a stem, all targets have the same prerequisites.
        let shared = if later || fixed.is_some() { None } else { Some(self.deps_of(&open.deps)) };
        let mut group: Vec<FileId> = Vec::new();
        let mut goals = true;
        for target in &open.targets {
            let name = Pattern::new(target).before;
            let mut fits = true;
            let stem: Option<Str> = fixed.as_ref().map(|pattern| match pattern.stem(&name) {
                Some(stem) => stem.into(),
                None => {
                    // It gets the recipe all the same, but no prerequisites.
                    self.say_here(&tr!("target '%s' doesn't match the target pattern", seen(&name)));
                    fits = false;
                    name.as_slice().into()
                }
            });
            let file = self.file(&name);
            self.special(&name, &open.deps, recipe.is_some());
            let added = match (&shared, &stem) {
                (Some(deps), _) => Added::Deps(deps.clone()),
                _ if !fits => Added::Deps(Vec::new()),
                (None, stem) if later => Added::Later { text: Str::from(&open.deps[..]), stem: stem.clone(), place: open.place.clone() },
                (None, Some(stem)) => {
                    self.vague = true;
                    let deps = self.deps_with(&open.deps, Some(stem));
                    self.vague = false;
                    Added::Deps(deps)
                }
                (None, None) => Added::Deps(Vec::new()),
            };
            let target = &self.files[file];
            let double = open.kind == Kind::Double;
            if target.flags.target && (if double { target.double.is_empty() } else { !target.double.is_empty() }) {
                return Err(self.fail(tr!("target file '%s' has both : and :: entries", seen(&name))));
            }
            self.files[file].flags.target = true;
            let file = if double { self.file_of_double(file) } else { file };
            if let Some(recipe) = &recipe {
                if let Some(old) = self.files[file].recipe.replace(recipe.clone()) {
                    self.warn_twice(&name, &old, recipe);
                }
                if stem.is_some() {
                    self.files[file].stem = stem;
                }
            }
            let items = &mut self.files[file].items;
            // The prerequisites of the rule with the recipe come first.
            let place = if recipe.is_some() { 0 } else { items.len() };
            items.insert(place, added);
            group.push(file);
            if goals {
                self.default_goal(&name)?;
                // Behind a name with this sign, as an explicit target can have it, none is the goal.
                goals = !name.contains(&b'%');
            }
        }
        if open.grouped {
            for &file in group.iter().rev() {
                if std::mem::replace(&mut self.files[file].flags.grouped, true) {
                    let text = tr!("warning: overriding group membership for target '%s'", seen(&self.files[file].name));
                    let place = recipe.as_ref().map(|recipe| recipe.place(recipe.first_line()));
                    self.say_at(place.as_ref(), &text);
                    // The group that it leaves still needs what it needs, but does not make it.
                    self.files[file].peers.clear();
                }
                self.files[file].peers.extend(group.iter().rev().filter(|&&other| other != file));
            }
        }
        Ok(())
    }

    fn warn_twice(&mut self, name: &[u8], old: &Rc<Recipe>, new: &Rc<Recipe>) {
        if Rc::ptr_eq(old, new) {
            self.say_here(&tr!("target '%s' given more than once in the same rule", seen(name)));
            return;
        }
        let here = self.place.take();
        self.place = Some(new.place(new.first_line()));
        self.say_here(&tr!("warning: overriding recipe for target '%s'", seen(name)));
        self.place = Some(old.place(old.first_line()));
        self.say_here(&tr!("warning: ignoring old recipe for target '%s'", seen(name)));
        self.place = here;
    }

    /// The first target that can be a goal is the one that make begins with.
    fn default_goal(&mut self, name: &[u8]) -> Res<()> {
        if self.no_goal || self.running || name.contains(&b'%') || (name.starts_with(b".") && !name.contains(&b'/')) {
            return Ok(());
        }
        if self.vars.get(&b".DEFAULT_GOAL"[..]).is_some_and(|var| !var.value.is_empty()) {
            return Ok(());
        }
        self.set(b".DEFAULT_GOAL", name.into(), false, Origin::File)
    }

    /// Special targets that work from their line on.
    fn special(&mut self, name: &[u8], deps: &[u8], recipe: bool) {
        match name {
            b".POSIX" => {
                self.posix = true;
                // The values that POSIX names, where the makefile has not said another.
                let values: [(&str, &[u8]); 6] = [
                    ("ARFLAGS", b"-rvU"),
                    ("CC", b"c99"),
                    ("CFLAGS", b"-O1"),
                    ("FC", b"fort77"),
                    ("FFLAGS", b"-O1"),
                    ("SCCSGETFLAGS", b"-s"),
                ];
                for (name, value) in values {
                    if self.vars.get(name.as_bytes()).is_none_or(|var| var.origin == Origin::Default) {
                        self.set_default(name, value, false, Origin::Default);
                    }
                }
                if self.vars.get(&b".SHELLFLAGS"[..]).is_some_and(|var| var.origin == Origin::Default) {
                    self.set_default(".SHELLFLAGS", b"-ec", false, Origin::Default);
                }
            }
            b".SECONDEXPANSION" => self.second = true,
            b".DEFAULT" if !recipe => {
                let file = self.file(name);
                self.files[file].recipe = None;
            }
            b".ONESHELL" => self.one_shell = true,
            b".WAIT" => {
                if !deps.is_empty() {
                    self.say_here(&tr!(".WAIT should not have prerequisites"));
                }
                if recipe {
                    self.say_here(&tr!(".WAIT should not have commands"));
                }
            }
            b".SUFFIXES" if deps.is_empty() => {
                let file = self.file(name);
                self.files[file].items.clear();
                self.builtin_suffixes = false;
            }
            _ => {}
        }
    }

    /// The prerequisites that a text names.
    pub fn deps_of(&mut self, text: &[u8]) -> Vec<Dep> {
        self.deps_with(text, None)
    }

    /// The same with a stem in the place of the `%` of each word. Backslashes stay in a word that has none.
    fn deps_with(&mut self, text: &[u8], stem: Option<&[u8]>) -> Vec<Dep> {
        let mut deps = Vec::new();
        let (mut order, mut wait) = (false, false);
        let mut names = Vec::new();
        for word in archive_words(text) {
            let word = match word {
                Word::Bar => {
                    order = true;
                    continue;
                }
                Word::Name(word) if word == b".WAIT" => {
                    wait = true;
                    continue;
                }
                Word::Name(word) => match stem {
                    Some(stem) if !Pattern::new(&word).is_plain() => fill_name(&word, stem),
                    _ => word,
                },
            };
            names.clear();
            self.names_of(&word, &mut names);
            for name in &names {
                let file = self.file(name);
                self.files[file].flags.mentioned = true;
                self.files[file].flags.explicit |= !self.vague;
                self.files[file].flags.read |= !self.running;
                deps.push(Dep { file, order, wait: std::mem::take(&mut wait), newer: false, hidden: false, joined: false });
            }
        }
        deps
    }

    /// The prerequisites of a pattern rule, with their `%`.
    pub fn rule_deps(&mut self, text: &[u8]) -> Vec<RuleDep> {
        let mut deps = Vec::new();
        let (mut order, mut wait) = (false, false);
        for word in archive_words(text) {
            match word {
                Word::Bar => order = true,
                Word::Name(word) if word == b".WAIT" => wait = true,
                Word::Name(word) => {
                    // A name without a `%` can be a pattern of the file system.
                    let mut names = Vec::new();
                    if Pattern::new(&word).is_plain() {
                        self.names_of(&word, &mut names);
                    } else {
                        names.push(without_dot(&word).to_vec());
                    }
                    for name in names {
                        let plain = Pattern::new(&word).is_plain();
                        deps.push(RuleDep { text: name.into(), order, wait: std::mem::take(&mut wait), plain });
                    }
                }
            }
        }
        deps
    }

    /// Add a pattern rule. It takes the place of an earlier one that has no other target and the
    /// same prerequisites. Without `over`, that one stays.
    pub fn add_rule(&mut self, rule: Rule, over: bool) {
        let places = rule.targets.iter().filter_map(|target| self.rule_places.get(&target.0)).flatten();
        let same = places.copied().filter(|&at| {
            let old = &self.rules[at];
            old.targets.len() == 1 && old.deps == rule.deps && old.later == rule.later
        });
        if let Some(at) = same.min() {
            if !over {
                return;
            }
            // The numbers of the others stay as they are.
            self.rules[at].targets.clear();
        }
        let at = self.rules.len();
        for target in &rule.targets {
            self.rule_places.entry(target.0.clone()).or_default().push(at);
        }
        self.rules.push(rule);
    }
}

pub fn is_missing(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
}

/// The directories of a search path, between colons or blanks, without the slashes at their ends.
pub fn search_path(text: &[u8]) -> Vec<Str> {
    text.split(|&byte| byte == b':' || is_space(byte))
        .filter(|name| !name.is_empty())
        .map(|name| {
            let kept = name.iter().rposition(|&byte| byte != b'/').map_or(1, |last| last + 1);
            Str::from(&name[..kept])
        })
        .collect()
}

/// Halve the backslashes in front of each `;` of a line that has no recipe, as if that were read, but
/// keep one that quotes it. The value of a variable can still begin a recipe, and a name cannot.
fn once_more(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    while let Some(at) = find_outside(&text[from..], |_, byte| byte == b';') {
        let at = from + at;
        let slashes = slashes_before(&text[from..at], at - from);
        out.extend_from_slice(&text[from..at - slashes]);
        out.resize(out.len() + (slashes / 2 | 1), b'\\');
        out.push(b';');
        from = at + 1;
    }
    out.extend_from_slice(&text[from..]);
    out
}

/// Halve the backslashes in front of each `=` among the prerequisites of a line, up to one that none quotes.
fn with_equals(text: Vec<u8>) -> Vec<u8> {
    let colon = find_outside(&text, |at, byte| byte == b':' && slashes_before(&text, at) % 2 == 0);
    let Some(mut from) = colon.filter(|_| crate::functions::find(&text, b"\\=").is_some()) else { return text };
    let mut out = text[..from].to_vec();
    while let Some(at) = find_outside(&text[from..], |_, byte| byte == b'=') {
        let at = from + at;
        let slashes = slashes_before(&text[from..at], at - from);
        out.extend_from_slice(&text[from..at - slashes]);
        out.resize(out.len() + slashes / 2, b'\\');
        out.push(b'=');
        from = at + 1;
        if slashes % 2 == 0 {
            break;
        }
    }
    out.extend_from_slice(&text[from..]);
    out
}

/// What stands before the first such sign that no backslash quotes, and what follows it.
fn divided(text: &[u8], sign: u8) -> (Vec<u8>, Option<&[u8]>) {
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    while let Some(at) = bu_bytes::find_byte(&text[from..], sign) {
        let at = from + at;
        let slashes = slashes_before(&text[from..at], at - from);
        out.extend_from_slice(&text[from..at - slashes]);
        out.resize(out.len() + slashes / 2, b'\\');
        if slashes % 2 == 0 {
            return (out, Some(&text[at + 1..]));
        }
        out.push(sign);
        from = at + 1;
    }
    out.extend_from_slice(&text[from..]);
    (out, None)
}

/// The first place of a character that no backslash quotes.
pub fn find_unquoted(text: &[u8], wanted: u8) -> Option<usize> {
    let mut from = 0;
    loop {
        let at = from + bu_bytes::find_byte(&text[from..], wanted)?;
        if slashes_before(text, at) % 2 == 0 {
            return Some(at);
        }
        from = at + 1;
    }
}

/// A word of a rule. What was quoted in it is only a part of its name.
#[derive(Debug, PartialEq)]
pub enum Word {
    Name(Vec<u8>),
    /// What follows is there before the target is made, and its age does not count.
    Bar,
}

/// The names between blanks. Backslashes can quote a blank, and there one another.
pub fn names(text: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    quoted_words(text, |_, _| false, false)
}

/// The targets of a rule, which end before a `:`.
pub fn targets(text: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    quoted_words(text, |next, _| next == b':', true)
}

/// The prerequisites of a rule. The first `|` that is not quoted is a word of its own.
pub fn needs(text: &[u8]) -> impl Iterator<Item = Word> + '_ {
    let bar = find_unquoted(text, b'|');
    let (before, after) = text.split_at(bar.unwrap_or(text.len()));
    // Two backslashes in front of a `:` that ends nothing are two.
    let first = quoted_words(before, |next, slashes| next == b'|' || (next == b':' && slashes % 2 == 1), bar.is_some());
    let second = quoted_words(after.get(1..).unwrap_or_default(), |next, slashes| next == b':' && slashes % 2 == 1, false);
    first.map(Word::Name).chain(bar.map(|_| Word::Bar)).chain(second.map(Word::Name))
}

/// Words in which backslashes quote a blank, what `quotes` takes, and there one another. `ends` tells
/// that they do so at the end of the text too, because a sign stood there.
fn quoted_words<'a>(text: &'a [u8], quotes: impl Fn(u8, usize) -> bool + 'a, ends: bool) -> impl Iterator<Item = Vec<u8>> + 'a {
    let mut rest = text;
    std::iter::from_fn(move || {
        rest = trim_start(rest);
        if rest.is_empty() {
            return None;
        }
        let mut word = Vec::new();
        let mut at = 0;
        while let Some(&byte) = rest.get(at) {
            match byte {
                b'\\' => {
                    let slashes = rest[at..].iter().take_while(|&&byte| byte == b'\\').count();
                    at += slashes;
                    let quoted = rest.get(at).map_or(ends, |&next| is_blank(next) || quotes(next, slashes));
                    word.resize(word.len() + if quoted { slashes / 2 } else { slashes }, b'\\');
                    if quoted && slashes % 2 == 1 {
                        word.extend(rest.get(at));
                        at += 1;
                    }
                }
                byte if is_space(byte) => break,
                byte => {
                    word.push(byte);
                    at += 1;
                }
            }
        }
        rest = rest.get(at..).unwrap_or_default();
        Some(word)
    })
}

/// Put a stem in the place of the first `%` of each part between blanks.
pub fn fill_first(text: &[u8], stem: &[u8]) -> Vec<u8> {
    let mut filled = Vec::with_capacity(text.len());
    let mut open = true;
    for &byte in text {
        if byte == b'%' && std::mem::take(&mut open) {
            filled.extend_from_slice(stem);
        } else {
            open |= is_blank(byte);
            filled.push(byte);
        }
    }
    filled
}

/// The prerequisites, where `lib(a b)` stands for `lib(a)` and `lib(b)`.
fn archive_words(text: &[u8]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut library: Option<Vec<u8>> = None;
    for word in needs(text) {
        let Word::Name(word) = word else {
            out.push(word);
            continue;
        };
        if let Some(name) = &library {
            let last = word.ends_with(b")");
            let member = if last { &word[..word.len() - 1] } else { &word[..] };
            if !member.is_empty() {
                out.push(Word::Name([&name[..], b"(", member, b")"].concat()));
            }
            if last {
                library = None;
            }
            continue;
        }
        let open = bu_bytes::find_byte(&word, b'(').filter(|&open| open > 0 && !word.ends_with(b")"));
        match open {
            Some(open) if crate::functions::find(text, b")").is_some() => {
                let member = &word[open + 1..];
                if !member.is_empty() {
                    out.push(Word::Name([&word[..=open], member, b")"].concat()));
                }
                library = Some(word[..open].to_vec());
            }
            _ => out.push(Word::Name(word)),
        }
    }
    out
}

/// Put a stem in the place of the `%` of a prerequisite. Only the first one counts.
pub fn fill_name(name: &[u8], stem: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + stem.len());
    Pattern::new(name).fill(stem, &mut out);
    out
}

/// The same where the stem lost its directory, which goes in front of the whole name.
pub fn fill_behind(name: &[u8], directory: &[u8], stem: &[u8]) -> Vec<u8> {
    let pattern = Pattern::new(name);
    let mut out = Vec::with_capacity(name.len() + stem.len() + directory.len());
    if !pattern.is_plain() && !name.starts_with(b"/") {
        out.extend_from_slice(directory);
    }
    pattern.fill(stem, &mut out);
    out
}

/// The directory of a target, where the pattern has none.
pub fn directory_for<'a>(pattern: &[u8], target: &'a [u8]) -> (&'a [u8], &'a [u8]) {
    if pattern.contains(&b'/') || pattern.starts_with(b"(") {
        return (b"", target);
    }
    split_directory(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(words: impl IntoIterator<Item = Word>) -> String {
        let text = |word| match word {
            Word::Name(name) => String::from_utf8(name).unwrap(),
            Word::Bar => "BAR".to_string(),
        };
        words.into_iter().map(text).collect::<Vec<_>>().join(",")
    }

    #[test]
    fn members_of_an_archive_share_its_name() {
        assert_eq!(shown(archive_words(b"x lib(a.o b.o) l(c) | y")), "x,lib(a.o),lib(b.o),l(c),BAR,y");
    }

    #[test]
    fn what_is_quoted_is_only_a_part_of_a_name() {
        assert_eq!(shown(needs(b" a\\ b c\\:d e\\f")), "a b,c:d,e\\f");
        assert_eq!(shown(needs(b"a\\\\ b\\\\\\ c\\#\\|d|e f\\\\")), "a\\,b\\ c\\#|d,BAR,e,f\\\\");
        assert_eq!(shown(needs(b"\\| a | | \\|")), "|,a,BAR,|,\\|");
        assert!(self::targets(b"a|b f\\\\").eq([&b"a|b"[..], b"f\\"]));
        assert!(names(b"a\\ b c\\:").eq([&b"a b"[..], b"c\\:"]));
        assert_eq!(divided(&once_more(b"a\\;b \\\\\\;"), b';'), (b"a;b ;".to_vec(), None));
        assert_eq!(divided(b"a\\\\; b", b';'), (b"a\\".to_vec(), Some(&b" b"[..])));
    }
}
