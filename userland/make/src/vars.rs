//! Variables: their values, origins, and scopes.
use crate::{
    files::FileId,
    text::{is_blank, trim_end, trim_start, Str},
    Make, Place, Res,
};
use std::{cell::OnceCell, ffi::OsStr, os::unix::ffi::OsStrExt, rc::Rc};

/// Where a value came from. A later one wins over an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Default,
    Environment,
    File,
    EnvironmentOverride,
    Command,
    Override,
    Automatic,
}
impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Environment => "environment",
            Self::File => "file",
            Self::EnvironmentOverride => "environment override",
            Self::Command => "command line",
            Self::Override => "override",
            Self::Automatic => "automatic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Unsaid,
    Yes,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `=`
    Recursive,
    /// `:=` and `::=`
    Simple,
    /// `:::=`: expanded at once, and again when it is used.
    Kept,
    /// `?=`
    Conditional,
    /// `+=`
    Append,
    /// `!=`
    Shell,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub value: Str,
    pub recursive: bool,
    pub origin: Origin,
    pub export: Export,
    pub private: bool,
    /// A target's own value that goes behind the one of its surroundings.
    pub append: bool,
    pub place: Option<Place>,
}
impl Var {
    pub fn new(value: impl Into<Str>, recursive: bool, origin: Origin) -> Self {
        Self {
            value: value.into(),
            recursive,
            origin,
            export: Export::Unsaid,
            private: false,
            append: false,
            place: None,
        }
    }
}

/// Variables of one target, or of the targets that a pattern matches.
#[derive(Clone, Debug)]
pub struct Own {
    pub name: Str,
    pub var: Var,
    /// `?=` in a pattern has to wait for the target.
    pub conditional: bool,
}

/// The variables that a target sees in front of the global ones: its own, and then those of the
/// target that it is made for.
#[derive(Debug)]
pub struct Scope {
    pub vars: Vec<(Str, Var)>,
    pub parent: Option<Rc<Scope>>,
}
impl Scope {
    /// Find a name here or further out, where private values do not count.
    pub fn find(&self, name: &[u8]) -> Option<&Var> {
        if let Some((_, var)) = self.vars.iter().find(|(own, _)| **own == *name) {
            return Some(var);
        }
        self.inherited(name)
    }
    fn inherited(&self, name: &[u8]) -> Option<&Var> {
        let mut scope = self.parent.as_deref();
        while let Some(here) = scope {
            let mut own = here.vars.iter();
            if let Some((_, var)) = own.find(|(own, var)| **own == *name && !var.private) {
                return Some(var);
            }
            scope = here.parent.as_deref();
        }
        None
    }
}

/// The automatic variables of a target. The lists wait until something asks for them.
pub struct Automatic {
    pub file: Option<FileId>,
    /// `$@`, `$%`, `$*`, and `$<`.
    pub at: Str,
    pub percent: Str,
    pub star: Str,
    pub less: Str,
    /// `$^`, `$+`, `$?`, and `$|`.
    pub all: OnceCell<Str>,
    pub repeated: OnceCell<Str>,
    pub newer: OnceCell<Str>,
    pub order: OnceCell<Str>,
}
impl Default for Automatic {
    fn default() -> Self {
        let empty: Str = Rc::from(&b""[..]);
        Self {
            file: None,
            at: empty.clone(),
            percent: empty.clone(),
            star: empty.clone(),
            less: empty,
            all: OnceCell::new(),
            repeated: OnceCell::new(),
            newer: OnceCell::new(),
            order: OnceCell::new(),
        }
    }
}

/// Values that go in front of all others while something is expanded.
pub enum Frame {
    /// The arguments of `call`, from `$0` on.
    Call(Vec<Str>),
    /// The names of `foreach` and `let`.
    Loop(Vec<(Str, Str)>),
    Target(Box<Automatic>, Option<Rc<Scope>>),
    /// A target whose own variable is being set.
    Own(Option<Rc<Scope>>),
}

/// The words that can stand in front of an assignment, and what they say.
#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub over: bool,
    /// `export` or `unexport`. The last one counts.
    pub export: Option<Export>,
    pub private: bool,
}

/// An assignment as it stands in the line.
pub struct Assignment<'a> {
    pub modifiers: Modifiers,
    pub name: &'a [u8],
    pub op: Op,
    pub value: &'a [u8],
}

/// Read `NAME OP VALUE` behind any modifiers. The value keeps its comment.
pub fn parse_assignment(line: &[u8]) -> Option<Assignment<'_>> {
    let mut modifiers = Modifiers::default();
    let mut rest = trim_start(line);
    loop {
        if let Some((name, op, value)) = parse_plain(rest) {
            return Some(Assignment { modifiers, name, op, value });
        }
        let end = rest.iter().position(|&byte| is_blank(byte)).unwrap_or(rest.len());
        let (word, tail) = rest.split_at(end);
        match word {
            b"override" => modifiers.over = true,
            b"export" => modifiers.export = Some(Export::Yes),
            b"unexport" => modifiers.export = Some(Export::No),
            b"private" => modifiers.private = true,
            _ => return None,
        }
        rest = trim_start(tail);
    }
}

/// The operator that begins here, and its length.
fn operator(text: &[u8]) -> Option<(Op, usize)> {
    [
        (&b"="[..], Op::Recursive),
        (b":=", Op::Simple),
        (b"::=", Op::Simple),
        (b":::=", Op::Kept),
        (b"?=", Op::Conditional),
        (b"+=", Op::Append),
        (b"!=", Op::Shell),
    ]
    .into_iter()
    .find(|(sign, _)| text.starts_with(sign))
    .map(|(sign, op)| (op, sign.len()))
}

pub fn parse_plain(text: &[u8]) -> Option<(&[u8], Op, &[u8])> {
    let mut at = 0;
    loop {
        let byte = *text.get(at)?;
        if byte == b'$' {
            at += crate::text::reference(&text[at..]);
            continue;
        }
        if let Some((op, length)) = operator(&text[at..]) {
            return Some((&text[..at], op, trim_start_blank(&text[at + length..])));
        }
        if is_blank(byte) {
            let next = at + text[at..].iter().take_while(|&&byte| is_blank(byte)).count();
            let (op, length) = operator(&text[next..])?;
            return Some((&text[..at], op, trim_start_blank(&text[next + length..])));
        }
        if matches!(byte, b':' | b'#' | b';') {
            return None;
        }
        at += 1;
    }
}

fn trim_start_blank(text: &[u8]) -> &[u8] {
    &text[text.iter().take_while(|&&byte| is_blank(byte)).count()..]
}

/// The header of a `define` line behind that word: the name and the operator.
pub fn parse_define(text: &[u8]) -> (&[u8], Op, &[u8]) {
    match parse_plain(text) {
        Some((name, op, rest)) => (trim_end(name), op, rest),
        None => {
            // Without an operator, the name is the whole line, blanks and all.
            (trim_end(text), Op::Recursive, b"")
        }
    }
}

impl Make {
    /// What a name stands for now, and whether that has to be expanded.
    pub fn find(&self, name: &[u8]) -> Option<(Str, bool)> {
        let mut inside = false;
        for frame in self.frames.iter().rev() {
            match frame {
                Frame::Call(args) => {
                    if !name.is_empty() && name.iter().all(u8::is_ascii_digit) {
                        let number: Option<usize> =
                            std::str::from_utf8(name).ok().and_then(|text| text.parse().ok());
                        if let Some(arg) = number.and_then(|number| args.get(number)) {
                            return Some((arg.clone(), false));
                        }
                        return None;
                    }
                }
                Frame::Loop(names) => {
                    if let Some((_, value)) = names.iter().rev().find(|(own, _)| **own == *name) {
                        return Some((value.clone(), false));
                    }
                }
                Frame::Target(automatic, scope) => {
                    if let [letter] = name {
                        if let Some(value) = self.automatic(automatic, *letter) {
                            return Some((value, false));
                        }
                    }
                    if let Some(var) = scope.as_ref().and_then(|scope| scope.find(name)) {
                        return Some((var.value.clone(), var.recursive));
                    }
                    inside = true;
                }
                Frame::Own(scope) => {
                    if let Some(var) = scope.as_ref().and_then(|scope| scope.find(name)) {
                        return Some((var.value.clone(), var.recursive));
                    }
                    inside = true;
                }
            }
        }
        if name == b".VARIABLES" {
            return Some((self.names_of_variables().into(), false));
        }
        // A private one of the whole makefile is not there for its targets.
        self.vars.get(name).filter(|var| !(inside && var.private)).map(|var| (var.value.clone(), var.recursive))
    }

    /// The variable itself, for what is asked about it. Automatic values and arguments have none.
    pub fn find_var(&self, name: &[u8]) -> Option<Var> {
        let mut inside = false;
        for frame in self.frames.iter().rev() {
            match frame {
                Frame::Target(automatic, scope) => {
                    if let [letter] = name {
                        if let Some(value) = self.automatic(automatic, *letter) {
                            return Some(Var::new(value, false, Origin::Automatic));
                        }
                    }
                    if let Some(var) = scope.as_ref().and_then(|scope| scope.find(name)) {
                        return Some(var.clone());
                    }
                    inside = true;
                }
                Frame::Own(scope) => {
                    if let Some(var) = scope.as_ref().and_then(|scope| scope.find(name)) {
                        return Some(var.clone());
                    }
                    inside = true;
                }
                Frame::Loop(names) => {
                    if let Some((_, value)) = names.iter().rev().find(|(own, _)| **own == *name) {
                        return Some(Var::new(value.clone(), false, Origin::Automatic));
                    }
                }
                Frame::Call(args) => {
                    if !name.is_empty() && name.iter().all(u8::is_ascii_digit) {
                        let number: Option<usize> =
                            std::str::from_utf8(name).ok().and_then(|text| text.parse().ok());
                        let arg = number.and_then(|number| args.get(number))?;
                        return Some(Var::new(arg.clone(), false, Origin::Automatic));
                    }
                }
            }
        }
        if name == b".VARIABLES" {
            return Some(Var::new(&b""[..], false, Origin::Default));
        }
        self.vars.get(name).filter(|var| !(inside && var.private)).cloned()
    }

    fn names_of_variables(&self) -> Vec<u8> {
        let mut names: Vec<&Str> = self.vars.keys().collect();
        names.sort_unstable();
        let (mut out, mut first) = (Vec::new(), true);
        names.iter().for_each(|name| crate::text::push_word(&mut out, &mut first, name));
        out
    }

    /// Set a global variable by its operator.
    pub fn assign(&mut self, name: &[u8], op: Op, raw: &[u8], origin: Origin) -> Res<()> {
        let old = self.vars.get(name).map(|var| (var.value.clone(), var.recursive, var.origin));
        let Some((mut value, recursive)) = self.evaluate(op, raw, old.as_ref().map(|(value, recursive, _)| (value, *recursive)))? else {
            return Ok(());
        };
        if let (Op::Append, Some((old, ..))) = (op, &old) {
            if value[..] == old[..] {
                return Ok(());
            }
            // Options go in front of the variables.
            if let Some(at) = crate::functions::find(old, b" -- $(MAKEOVERRIDES)").filter(|_| name == b"MAKEFLAGS") {
                let new = &value[old.len()..];
                value = [&old[..at], if at == 0 { crate::text::trim(new) } else { new }, &old[at..]].concat();
            }
        }
        if let Some((_, _, old)) = old {
            if old == Origin::Environment && self.options.environment_wins && origin == Origin::File {
                if let Some(var) = self.vars.get_mut(name) {
                    var.origin = Origin::EnvironmentOverride;
                }
                return Ok(());
            }
            if old > origin {
                return Ok(());
            }
        }
        self.set(name, value.into(), recursive, origin)
    }

    /// The new value for an operator, or nothing if `?=` leaves the old one.
    pub fn evaluate(&mut self, op: Op, raw: &[u8], old: Option<(&Str, bool)>) -> Res<Option<(Vec<u8>, bool)>> {
        Ok(Some(match op {
            Op::Recursive => (raw.to_vec(), true),
            Op::Simple => (self.expand(raw)?, false),
            Op::Kept => (doubled(&self.expand(raw)?), true),
            Op::Conditional if old.is_some() => return Ok(None),
            Op::Conditional => (raw.to_vec(), true),
            Op::Append => match old {
                None => (raw.to_vec(), true),
                Some((old, recursive)) => {
                    let new = if recursive { raw.to_vec() } else { self.expand(raw)? };
                    (if new.is_empty() { old.to_vec() } else { joined(old, &new) }, recursive)
                }
            },
            Op::Shell => {
                let command = self.expand(raw)?;
                let mut out = self.shell_output(&command)?;
                if out.last() == Some(&b'\n') {
                    out.pop();
                }
                for byte in &mut out {
                    if *byte == b'\n' {
                        *byte = b' ';
                    }
                }
                (out, true)
            }
        }))
    }

    /// Set a global variable, and do what a special one stands for.
    pub fn set(&mut self, name: &[u8], value: Str, recursive: bool, origin: Origin) -> Res<()> {
        let place = self.place.clone();
        match self.vars.get_mut(name) {
            Some(var) => {
                var.value = value;
                var.recursive = recursive;
                var.origin = origin;
                var.place = place;
            }
            None => {
                let var = Var { place, ..Var::new(value, recursive, origin) };
                self.vars.insert(name.into(), var);
            }
        }
        self.environment = None;
        match name {
            b"MAKEFLAGS" if !self.starting => self.take_makeflags()?,
            b"MAKEOVERRIDES" if !self.starting => self.show_makeflags(),
            b"HOME" => {
                // `~` stands for it from now on.
                let value = self.expand_name(name)?;
                std::env::set_var("HOME", OsStr::from_bytes(&value));
            }
            b".RECIPEPREFIX" => {
                let value = self.expand_name(name)?;
                self.prefix_byte = value.first().copied().unwrap_or(b'\t');
            }
            _ => {}
        }
        Ok(())
    }

    /// Set one that nothing in the makefile gave.
    pub fn set_default(&mut self, name: &str, value: &[u8], recursive: bool, origin: Origin) {
        self.vars.insert(name.as_bytes().into(), Var::new(value, recursive, origin));
    }

    /// The expanded value of a variable, or nothing if it has none.
    pub fn expand_name(&mut self, name: &[u8]) -> Res<Vec<u8>> {
        match self.find(name) {
            Some((value, true)) => {
                let mut out = Vec::new();
                self.expand_variable(name, &value, false, &mut out)?;
                Ok(out)
            }
            Some((value, false)) => Ok(value.to_vec()),
            None => Ok(Vec::new()),
        }
    }

    /// Where a variable got its value, if a makefile gave it.
    pub fn place_of(&self, name: &[u8]) -> Option<Place> {
        for frame in self.frames.iter().rev() {
            if let Frame::Target(_, Some(scope)) = frame {
                if let Some(var) = scope.find(name) {
                    return var.place.clone();
                }
            }
        }
        self.vars.get(name).and_then(|var| var.place.clone())
    }

    /// Add to the variables that a target or a pattern has of its own.
    pub fn assign_own(&mut self, own: &mut Vec<Own>, name: &[u8], op: Op, raw: &[u8], modifiers: Modifiers) -> Res<()> {
        let origin = if modifiers.over { Origin::Override } else { Origin::File };
        let at = own.iter().position(|own| *own.name == *name);
        let global = self.vars.get(name);
        let mut var = if let Some(at) = at {
            let old = own[at].var.clone();
            let new = self.evaluate(op, raw, Some((&old.value, old.recursive)))?;
            match new {
                Some((value, recursive)) if old.origin <= origin => {
                    let append = old.append && op == Op::Append;
                    Var { value: value.into(), recursive, origin, append, ..old }
                }
                _ => old,
            }
        } else if let Some(global) = global.filter(|var| {
            !modifiers.over && matches!(var.origin, Origin::Command | Origin::EnvironmentOverride)
        }) {
            global.clone()
        } else {
            let (value, recursive) = match op {
                Op::Append => (raw.to_vec(), true),
                _ => self.evaluate(op, raw, None)?.unwrap_or_default(),
            };
            Var { append: op == Op::Append, ..Var::new(value, recursive, origin) }
        };
        var.place = self.place.clone();
        var.export = modifiers.export.unwrap_or(var.export);
        var.private |= modifiers.private;
        let conditional = op == Op::Conditional && at.is_none();
        match at {
            Some(at) => own[at].var = var,
            None => own.push(Own { name: name.into(), var, conditional }),
        }
        Ok(())
    }

    /// The scope of a target that is made for another one.
    pub fn scope_for(&mut self, name: &[u8], own: &[Own], parent: Option<Rc<Scope>>) -> Option<Rc<Scope>> {
        let mut matching: Vec<(usize, usize)> = Vec::new();
        for (at, (pattern, _)) in self.pattern_vars.iter().enumerate() {
            // Here the `%` stands for something, always.
            if let Some(stem) = pattern.stem(name).filter(|stem| !stem.is_empty()) {
                matching.push((stem.len(), at));
            }
        }
        let hidden = parent.as_ref().is_some_and(|parent| parent.vars.iter().any(|(_, var)| var.private));
        if matching.is_empty() && own.is_empty() && !hidden {
            return parent;
        }
        // The shorter the stem, the closer the match, and the later its values.
        matching.sort_by_key(|&(stem, _)| std::cmp::Reverse(stem));
        let mut scope = Scope { vars: Vec::new(), parent };
        self.enter_all(&mut scope, matching.iter().flat_map(|&(_, at)| &self.pattern_vars[at].1));
        self.enter_all(&mut scope, own.iter());
        Some(Rc::new(scope))
    }

    /// The scope of a target while the makefile is read: its own variables, but not those of patterns.
    pub fn scope_of(&self, own: &[Own]) -> Option<Rc<Scope>> {
        if own.is_empty() {
            return None;
        }
        let mut scope = Scope { vars: Vec::new(), parent: None };
        self.enter_all(&mut scope, own.iter());
        Some(Rc::new(scope))
    }

    /// Enter the variables of a target, or those of the patterns that it matches. They are put
    /// together among themselves first, and then with what is there around them.
    fn enter_all<'a>(&self, scope: &mut Scope, all: impl Iterator<Item = &'a Own>) {
        let mut set: Vec<(&Str, Var)> = Vec::new();
        for own in all {
            if let Some((_, old)) = set.iter_mut().find(|(name, _)| **name == own.name) {
                if own.conditional || (own.var.append && own.var.value.is_empty()) {
                    continue;
                }
                if let Some(mut var) = over(old, own.var.clone()) {
                    var.append &= old.append;
                    *old = var;
                }
            } else if !own.conditional || self.around(scope, &own.name).is_none() {
                set.push((&own.name, own.var.clone()));
            }
        }
        for (name, var) in set {
            let new = match self.around(scope, name) {
                Some(outer) => over(outer, var).map(|var| Var { append: false, ..var }),
                None => Some(var),
            };
            let Some(new) = new else { continue };
            match scope.vars.iter_mut().find(|(other, _)| other == name) {
                Some((_, old)) => *old = new,
                None => scope.vars.push((name.clone(), new)),
            }
        }
    }

    /// The variable of this name that a target has already, or that it sees around it.
    fn around<'a>(&'a self, scope: &'a Scope, name: &[u8]) -> Option<&'a Var> {
        let own = scope.vars.iter().find(|(other, _)| **other == *name).map(|(_, var)| var);
        own.or_else(|| scope.inherited(name)).or_else(|| self.vars.get(name).filter(|var| !var.private))
    }
}

/// A value that comes behind an earlier one, or nothing if that one stays.
fn over(old: &Var, mut var: Var) -> Option<Var> {
    if var.append {
        // One text of both, where the part that was expanded already keeps its dollar signs.
        let quoted = |var: &Var| if var.recursive { var.value.to_vec() } else { doubled(&var.value) };
        let recursive = old.recursive || var.recursive;
        let value = if recursive { joined(&quoted(old), &quoted(&var)) } else { joined(&old.value, &var.value) };
        var.value = value.into();
        var.recursive = recursive;
    }
    if var.export == Export::Unsaid {
        var.export = old.export;
    }
    let stays = var.origin < old.origin && matches!(old.origin, Origin::Command | Origin::EnvironmentOverride);
    (!stays).then_some(var)
}

/// Two texts of `+=` with a space between them.
fn joined(old: &[u8], new: &[u8]) -> Vec<u8> {
    if old.is_empty() {
        return new.to_vec();
    }
    [old, new].join(&b' ')
}

/// Quote each dollar sign with another one.
pub fn doubled(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        out.push(byte);
        if byte == b'$' {
            out.push(byte);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assignment_is_told_from_a_rule() {
        for (line, name, op, value) in [
            (&b"a = b"[..], &b"a"[..], Op::Recursive, &b"b"[..]),
            (b"t =u=v", b"t", Op::Recursive, b"u=v"),
            (b"$(x y):=1 ", b"$(x y)", Op::Simple, b"1 "),
            (b"override export a:::=$$", b"a", Op::Kept, b"$$"),
            (b"export = 5", b"export", Op::Recursive, b"5"),
            (b"private unexport a = 6", b"a", Op::Recursive, b"6"),
            (b"unexport := 7", b"unexport", Op::Simple, b"7"),
        ] {
            let found = parse_assignment(line).unwrap();
            assert_eq!((found.name, found.op, found.value), (name, op, value));
        }
        for line in [&b"a: b = c"[..], b"a b = c", b"a # = b", b"a;b=c", b"export a", b"unexport a : = b"] {
            assert!(parse_assignment(line).is_none(), "{}", String::from_utf8_lossy(line));
        }
    }
}
