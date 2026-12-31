//! The commands of Vim9 script: Vim's reference manual, vim9.txt, vim9-declaration and on.
use super::{
    code::{Expr, Goal, Part, Says, Step, Target, Try, What},
    compile::{dotted, returns, Compiler, Found, Home, Taken},
    expressions::{marked, Typed},
    scopes::{Entry, Hold},
    text::{is_blank, is_word, starts_word, word_length},
    types::{Fit, Type},
};
use crate::{
    script::{ends_there, marker_of},
    settings::takes_function,
    value::Value,
    Result,
};
use std::rc::Rc;

fn shown(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

/// The commands that only the script language has, and how short their names can be.
const WORDS: &[(&str, usize)] = &[
    ("var", 3),
    ("final", 5),
    ("const", 5),
    ("let", 3),
    ("if", 2),
    ("elseif", 5),
    ("else", 2),
    ("endif", 2),
    ("while", 3),
    ("endwhile", 4),
    ("for", 3),
    ("endfor", 5),
    ("break", 4),
    ("continue", 3),
    ("try", 3),
    ("catch", 3),
    ("finally", 5),
    ("endtry", 4),
    ("throw", 2),
    ("return", 4),
    ("def", 3),
    ("enddef", 4),
    ("echo", 2),
    ("echon", 5),
    ("echomsg", 5),
    ("echoerr", 5),
    ("echoconsole", 5),
    ("echowindow", 5),
    ("execute", 3),
    ("eval", 2),
    ("call", 3),
    ("defer", 4),
    ("unlet", 3),
    ("lockvar", 5),
    ("unlockvar", 4),
    ("class", 5),
    ("endclass", 8),
    ("abstract", 8),
    ("interface", 9),
    ("endinterface", 12),
    ("enum", 4),
    ("endenum", 7),
    ("type", 4),
    ("import", 3),
    ("export", 3),
    ("function", 2),
    ("endfunction", 4),
    ("static", 6),
    ("public", 6),
    ("this", 4),
    ("vim9cmd", 4),
    ("legacy", 3),
    ("finish", 4),
    ("vim9script", 5),
];
/// The whole name of a command that starts with a word.
pub(super) fn command_named(word: &[u8]) -> Option<&'static str> {
    let fits =
        |(name, least): &&(&str, usize)| word.len() >= *least && name.as_bytes().starts_with(word);
    WORDS.iter().find(fits).map(|(name, _)| *name)
}

/// The signs that change what a variable has.
fn sign_of(s: &[u8]) -> Option<&'static str> {
    let signs = ["..=", "+=", "-=", "*=", "/=", "%=", "="];
    let sign = signs
        .into_iter()
        .find(|sign| s.starts_with(sign.as_bytes()))?;
    let more = s.get(sign.len());
    (sign != "=" || !matches!(more, Some(b'=' | b'~'))).then_some(sign)
}

/// What kind of command starts at a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Start {
    Word(&'static str),
    /// A value gets another one.
    Assign,
    Expression,
    /// The names in brackets get the items of a list.
    Spread,
    Block,
    Steps(u8),
    Command,
}

impl Compiler<'_> {
    /// Go to the next command, over blanks, comments, and bars. False at the end of the text.
    pub(super) fn next_command(&mut self) -> bool {
        loop {
            self.space();
            match self.rest() {
                [] => return false,
                [b'#', ..] if self.is_over() => return false,
                [b'|', ..] => self.go(1),
                _ => return true,
            }
        }
    }
    /// What the command is that starts here.
    pub(super) fn start(&mut self) -> Result<Start> {
        let rest = self.rest();
        match rest {
            [b'{', more @ ..] => {
                let over = more.trim_ascii_start();
                return Ok(match over {
                    [] | [b'#' | b'|', ..] => Start::Block,
                    _ => Start::Expression,
                });
            }
            [b'[', ..] => {
                let at = self.at;
                let closed = self.over_brackets();
                self.blanks();
                let assigns = closed && sign_of(self.rest()).is_some();
                self.at = at;
                return Ok(if assigns {
                    Start::Spread
                } else {
                    Start::Expression
                });
            }
            [a @ (b'+' | b'-'), b, c, ..] if a == b && (c.is_ascii_alphabetic() || *c == b'_') => {
                return Ok(Start::Steps(*a));
            }
            [b'(' | b'\'' | b'"', ..] | [b'$', b'\'' | b'"', ..] => return Ok(Start::Expression),
            [b'&' | b'$' | b'@', next, ..] if *next != b'&' && !is_blank(next) => {
                let at = self.at;
                let name = match rest {
                    [b'@', ..] => 2,
                    [_, b'g' | b'l', b':', more @ ..] => 3 + word_length(more),
                    [_, more @ ..] => 1 + word_length(more),
                    [] => 0,
                };
                let dollar = rest[0] == b'$';
                self.go(name);
                self.blanks();
                let assigns = sign_of(self.rest()).is_some();
                let alone = matches!(self.rest(), [] | [b'#' | b'|', ..]);
                self.at = at;
                return match assigns {
                    true => Ok(Start::Assign),
                    false if alone || rest_is_call(self.rest(), name) => Ok(Start::Expression),
                    false if dollar && self.loose() => {
                        self.fail_here("E1050: Colon required before a range: ")
                    }
                    false if dollar && !self.skips => self.fail_here("E476: Invalid command: "),
                    false => Ok(Start::Command),
                };
            }
            [b'0', b'z' | b'Z', ..] => return Ok(Start::Expression),
            [b'0'..=b'9', ..] => {
                if self.modifiers(rest).is_some() {
                    return Ok(Start::Command);
                }
                let count = rest
                    .iter()
                    .take_while(|b| is_word(b) || **b == b'.')
                    .count();
                return match rest[count..].starts_with(b"->") {
                    true => Ok(Start::Expression),
                    false => self.fail_here("E1050: Colon required before a range: "),
                };
            }
            [b'.' | b'%' | b',' | b'\\' | b'/' | b'?' | b'-' | b'+', ..] | [b'$', ..] => {
                return self.fail_here("E1050: Colon required before a range: ");
            }
            _ => {}
        }
        let count = self.name_length();
        if count == 0 {
            return Ok(Start::Command);
        }
        let (name, after) = rest.split_at(count);
        let (name, after) = (name.to_vec(), after.to_vec());
        let blank = after.first().is_some_and(is_blank);
        let next = after.trim_ascii_start();
        let dotted = matches!(&after[..], [b'.', b, ..] if is_word(b));
        let known =
            command_named(&name).filter(|_| !dotted && !matches!(after.first(), Some(b'#' | b':')));
        if matches!(&name[..], b"va" | b"cons") && !next.is_empty() && !self.skips {
            let shown = self.shown(self.at);
            return self.fail(format!("E1065: Command cannot be shortened: {shown}"));
        }
        let assigns = blank && sign_of(next).is_some();
        let block = matches!(known, Some("if" | "elseif" | "while" | "return" | "for"));
        match after.first() {
            Some(b'(') if !block => return Ok(Start::Expression),
            Some(b'[') => return self.path_or(count, Start::Expression),
            Some(b'-') if after.starts_with(b"->") => return Ok(Start::Expression),
            Some(b'.') if after.get(1).is_some_and(is_word) => {
                if let Ok(Start::Assign) = self.path_or(count, Start::Expression) {
                    return Ok(Start::Assign);
                }
                let there = name == b"this" || name == b"super" || self.is_there(&name);
                let command = !name.contains(&b':') && crate::script::full_name(self.rest()) != b"";
                if there || !command || self.skips || command_named(&name).is_some() {
                    return self.path_or(count, Start::Expression);
                }
            }
            _ => {}
        }
        let is_there = self.is_there(&name);
        if is_there && self.goes_on_with_call(count) {
            return Ok(Start::Expression);
        }
        if let Some(word) = known {
            // A variable can have the name of a command.
            if !assigns || !self.is_there(&name) {
                return Ok(Start::Word(word));
            }
        }
        if assigns {
            let scoped = name.get(1) == Some(&b':') || name.contains(&b'#');
            if scoped || self.is_there(&name) || self.skips {
                return Ok(Start::Assign);
            }
            let command = more_command(&name);
            if !command {
                let shown = shown(&name);
                return self.fail(format!("E1089: Unknown variable: {shown}"));
            }
            return Ok(Start::Command);
        }
        if is_there && !self.skips && next.starts_with(b"=") {
            // It looks as if the name gets a value.
            let shown = shown(if self.loose() { &after } else { next });
            return self.fail(format!(
                "E1004: White space required before and after '=' at \"{shown}\""
            ));
        }
        if matches!(sign_of(&after), Some(sign) if self.is_there(&name) || sign != "=")
            && self.is_there(&name)
        {
            let sign = sign_of(&after).unwrap_or("=");
            let mut at = self.at;
            at.col += count;
            self.blanks_around(at, sign)?;
        }
        if after.is_empty() || matches!(next, [] | [b'#' | b'|', ..]) {
            if name.get(1) == Some(&b':') || self.is_there(&name) && !more_command(&name) {
                return Ok(Start::Expression);
            }
        }
        Ok(Start::Command)
    }
    /// Whether -> comes after a name and blanks, or on the next line.
    fn goes_on_with_call(&mut self, name: usize) -> bool {
        let at = self.at;
        self.go(name);
        let ahead = self.ahead();
        self.at = at;
        self.text_at(ahead).starts_with(b"->")
    }
    /// Whether a path of members and items that starts here gets a value, or is another thing.
    fn path_or(&mut self, name: usize, other: Start) -> Result<Start> {
        let at = self.at;
        self.go(name);
        loop {
            match self.rest() {
                [b'[', ..] => {
                    if !self.over_brackets() {
                        break;
                    }
                }
                [b'.', b, ..] if is_word(b) => {
                    self.go(1);
                    let count = word_length(self.rest());
                    self.go(count);
                }
                _ => break,
            }
        }
        let blank = self.blanks() > 0;
        let sign = sign_of(self.rest());
        let here = self.at;
        let compares = sign.is_none() && self.starts(b"=") && !self.skips;
        self.at = at;
        if compares {
            let shown = self.shown(here);
            return self.fail(format!(
                "E1004: White space required before and after '=' at \"{shown}\""
            ));
        }
        match sign {
            Some(sign) => {
                if !blank {
                    self.blanks_around(here, sign)?;
                }
                Ok(Start::Assign)
            }
            None => Ok(other),
        }
    }
    /// Whether a name stands for something of the script or the function.
    pub(super) fn is_there(&mut self, name: &[u8]) -> bool {
        let locals =
            |making: &super::compile::Making| making.locals.iter().any(|local| local.name == name);
        name == b"this"
            || self.makings.iter().any(locals)
            || self.scope.find(name).is_some()
            || self
                .class
                .as_ref()
                .is_some_and(|class| class.shared(name).is_some())
            || !self.scope.new && self.editor.has_variable(&[b"s:", name].concat())
    }

    /// Read the commands up to one of the words in `ends`, and stay there.
    pub(super) fn commands(&mut self, ends: &[&str]) -> Result<Vec<Step>> {
        self.depth += 1;
        if self.depth > 100 {
            self.depth -= 1;
            return Err(crate::commands::TOO_NESTED);
        }
        let result = self.blocked(|compiler| compiler.commands_here(ends));
        self.depth -= 1;
        result
    }
    fn commands_here(&mut self, ends: &[&str]) -> Result<Vec<Step>> {
        let mut steps: Vec<Step> = Vec::new();
        let first = self.now;
        loop {
            if !self.next_command() {
                return self.no_end(ends);
            }
            self.now = self.at.row;
            if self.starts(b"#{") {
                return self.fail("E1170: Cannot use #{ to start a comment");
            }
            if self.starts(b"}") {
                if ends.contains(&"}") {
                    return Ok(steps);
                }
                return self.fail_here("E1025: Using } outside of a block scope: ");
            }
            let count = word_length(self.rest());
            let word = command_named(&self.rest()[..count]);
            let plain = !matches!(self.rest().get(count), Some(b'(' | b'.' | b'[' | b':'));
            if let Some(word) = word.filter(|_| plain) {
                if ends.contains(&word) {
                    return Ok(steps);
                }
                if word == "enddef" && !ends.is_empty() {
                    // The block that is still open is what is wrong.
                    self.now = first;
                }
                self.misplaced(word, ends)?;
            }
            if let Some(last) = steps.last() {
                let name = match &last.what {
                    What::Return(_) => ":return",
                    What::Throw(_) => ":throw",
                    _ => "",
                };
                if !name.is_empty() {
                    return self.fail(format!("E1095: Unreachable code after {name}"));
                }
            }
            self.command(&mut steps)?;
            crate::value::still_wanted()?;
        }
    }
    /// Fail for the end of a block that is not open.
    pub(super) fn misplaced(&mut self, word: &str, ends: &[&str]) -> Result<()> {
        let open = ends.first().copied().filter(|_| !self.loose());
        let text = match word {
            "enddef" => match open {
                Some("elseif" | "endif") => "E171: Missing :endif",
                Some("endwhile") => "E170: Missing :endwhile",
                Some("endfor") => "E170: Missing :endfor",
                Some("catch" | "endtry") => "E600: Missing :endtry",
                Some("}") => "E1026: Missing }",
                _ => "E193: :enddef not inside a function",
            },
            "endif" => "E580: :endif without :if",
            "else" => "E581: :else without :if",
            "elseif" => "E582: :elseif without :if",
            "endwhile" if self.loose() && ends.contains(&"endfor") => {
                "E733: Using :endwhile with :for"
            }
            "endfor" if self.loose() && ends.contains(&"endwhile") => {
                "E732: Using :endfor with :while"
            }
            "endwhile" => "E588: :endwhile without :while",
            "endfor" => "E588: :endfor without :for",
            "catch" => "E603: :catch without :try",
            "finally" => "E606: :finally without :try",
            "endtry" => "E602: :endtry without :try",
            _ => return Ok(()),
        };
        self.fail(text)
    }
    /// The error of a block without its end.
    pub(super) fn no_end<T>(&mut self, ends: &[&str]) -> Result<T> {
        self.fail(match ends.first() {
            Some(&("elseif" | "else" | "endif")) => "E171: Missing :endif",
            Some(&"endwhile") => "E170: Missing :endwhile",
            Some(&"endfor") => "E170: Missing :endfor",
            Some(&("catch" | "finally" | "endtry")) => "E600: Missing :endtry",
            Some(&"enddef") => "E1057: Missing :enddef",
            _ => "E1026: Missing }",
        })
    }
    /// Fail unless a command ends here.
    pub(super) fn ends(&mut self) -> Result<()> {
        self.blanks();
        if self.is_over() {
            if self.starts(b"#{") && !self.starts(b"#{{{") {
                return self.fail("E1170: Cannot use #{ to start a comment");
            }
            return Ok(());
        }
        match self.rest() {
            [b'|', next, ..] if *next != b'|' => Ok(()),
            [b'|'] => Ok(()),
            _ => self.fail_here("E488: Trailing characters: "),
        }
    }

    /// Read one command, and put what runs for it behind the others.
    pub(super) fn command(&mut self, steps: &mut Vec<Step>) -> Result<()> {
        let before = std::mem::take(&mut self.tall);
        let result = self.command_here(steps);
        self.tall = before;
        result
    }
    fn command_here(&mut self, steps: &mut Vec<Step>) -> Result<()> {
        let row = self.row_of(self.at.row);
        let start = self.at;
        let mut push = |what| steps.push(Step { row, what });
        // With a colon in front it is no expression.
        if self.starts(b":") {
            while self.reads(b":") {
                self.blanks();
            }
            let count = word_length(self.rest());
            let known = command_named(&self.rest()[..count]);
            if known.is_none() {
                push(self.plain_command(self.at)?);
                return Ok(());
            }
        }
        match self.start()? {
            Start::Word(word) => {
                let count = word_length(self.rest());
                self.go(count);
                if let Some(what) = self.known_word(word, start)? {
                    push(what);
                }
                Ok(())
            }
            Start::Expression => {
                let what = self.effect(false)?;
                push(what);
                self.ends()
            }
            Start::Assign => {
                let what = self.assignment()?;
                push(what);
                self.ends()
            }
            Start::Spread => {
                let what = self.spread(None)?;
                push(what);
                self.ends()
            }
            Start::Steps(sign) => {
                self.go(2);
                let (goal, kind) = self.goal()?;
                if !kind.is_open() && !matches!(kind, Type::Number) {
                    return self.fail(format!(
                        "E1012: Type mismatch; expected number but got {}",
                        kind.name()
                    ));
                }
                push(What::Change(goal, sign, Expr::Value(Value::Number(1))));
                self.ends()
            }
            Start::Block => {
                self.go(1);
                let inner = self.commands(&["}"])?;
                self.go(1);
                push(What::Block(inner));
                self.ends()
            }
            Start::Command => {
                let what = self.plain_command(start)?;
                push(what);
                Ok(())
            }
        }
    }
    /// An expression as a command. Measured: a name alone and a text alone are none.
    fn effect(&mut self, called: bool) -> Result<What> {
        let at = self.at;
        let value = self.expression()?;
        let text = self.text_at(at);
        let count = self.at.col.saturating_sub(at.col).min(text.len());
        let own = text[..count].trim_ascii_end();
        let alone = match own {
            [b'\'' | b'"', ..] => matches!(value.code, Expr::Value(Value::Text(_))),
            own => own.iter().all(|b| is_word(b) || b":#&$@".contains(b)),
        };
        if alone && self.at.row == at.row && !called && !self.skips {
            if let (true, Expr::Named(name)) = (self.loose(), &value.code) {
                if self.editor.variable(name).is_none() {
                    return Ok(What::Do(value.code));
                }
            }
            let shown = self.shown(at);
            if let Expr::Function(_) = value.code {
                return self.unknown_command(&shown);
            }
            return self.fail(format!("E1207: Expression without an effect: {shown}"));
        }
        Ok(What::Do(value.code))
    }
    fn unknown_command<T>(&mut self, shown: &str) -> Result<T> {
        match self.loose() {
            true => self.fail(format!("E492: Not an editor command: {shown}")),
            false => self.fail(format!("E476: Invalid command: {shown}")),
        }
    }

    /// What gets a value, and the type that it has.
    pub(super) fn goal(&mut self) -> Result<(Goal, Type)> {
        let count = self.name_length();
        let at = self.at;
        let name = self.rest()[..count].to_vec();
        let alone = !matches!(self.rest().get(count), Some(b'[' | b'.' | b'-' | b'('));
        if alone && !name.is_empty() && !self.skips {
            return self.named_goal(&name);
        }
        (self.field_class, self.shared_class) = (None, None);
        let plain = name.first().is_some_and(u8::is_ascii_alphabetic)
            && name.get(1) != Some(&b':')
            && !name.contains(&b'#');
        if plain && !self.loose() && !self.skips && !self.is_there(&name) {
            let there = matches!(&name[..], b"super") || self.found(&name)?.is_some();
            if !there && !matches!(self.rest().get(count), Some(b'(' | b'-')) {
                return self.fail(format!("E1089: Unknown variable: {}", shown(&name)));
            }
        }
        let Typed { code, kind, .. } = self.path()?;
        if self.skips {
            let goal = Goal {
                target: Target::Nowhere,
                check: None,
            };
            return Ok((goal, Type::Any));
        }
        let mut kind = kind;
        let target = match code {
            Expr::Local(at) => Target::Local(at),
            Expr::Cell(at) => Target::Cell(at),
            Expr::Outer(at) => Target::Outer(at),
            Expr::Shared(slot) => {
                let own = self.shared_class.as_ref();
                let own = own.and_then(|(class, name)| class.shared(name));
                if let Some(own) = own.filter(|own| Rc::ptr_eq(&own.slot, &slot)) {
                    kind = own.kind;
                }
                self.writes_shared(&slot)?;
                Target::Shared(slot)
            }
            Expr::Named(name) => Target::Named(name),
            Expr::Older(name) => Target::Older(name),
            Expr::Item(parts) => {
                if let (false, Type::Text) = (self.loose(), &self.holder_kind) {
                    return self.fail("E1141: Indexable type required");
                }
                Target::Item(parts)
            }
            Expr::Items(parts) => Target::Items(parts),
            Expr::Member(of, name) => Target::Member(of, name),
            Expr::Field(of, place, name) => {
                self.writes_field(place, &name)?;
                Target::Field(of, place)
            }
            Expr::NamedField(of, name) => Target::NamedField(of, name),
            _ => {
                let shown = self.shown(at);
                return self.fail(format!("E15: Invalid expression: \"{shown}\""));
            }
        };
        Ok((
            Goal {
                target,
                check: None,
            },
            kind,
        ))
    }

    /// Fail if a variable of an object cannot be written here.
    fn writes_field(&mut self, place: usize, name: &[u8]) -> Result<()> {
        let Some(class) = self.field_class.take() else {
            return Ok(());
        };
        let Some((_, field)) = class.field(name).filter(|(at, _)| *at == place) else {
            return Ok(());
        };
        let (own, whose) = (shown(name), shown(&class.name));
        let inside = self.inside(&class);
        let makes = self.maker;
        if class.is_enum() && !inside {
            return self.fail(format!(
                "E1423: Enum value \"{whose}.{own}\" cannot be modified"
            ));
        }
        if field.access == super::classes::Access::Own && !inside {
            return self.fail(format!(
                "E1333: Cannot access protected variable \"{own}\" in class \"{whose}\""
            ));
        }
        if field.access != super::classes::Access::Public && !inside {
            return self.fail(format!(
                "E1335: Variable \"{own}\" in class \"{whose}\" is not writable"
            ));
        }
        if field.fixed && !(inside && makes) {
            return self.fail(format!(
                "E1409: Cannot change read-only variable \"{own}\" in class \"{whose}\""
            ));
        }
        Ok(())
    }
    /// The same for one of a class or a script.
    fn writes_shared(&mut self, slot: &super::code::Slot) -> Result<()> {
        let kept = self.kept_there.take();
        if let Some((_, name)) = kept.filter(|(kept, _)| Rc::ptr_eq(kept, slot)) {
            let name = shown(&name);
            return self.fail(format!("E46: Cannot change read-only variable \"{name}\""));
        }
        let Some((class, name)) = self.shared_class.take() else {
            return Ok(());
        };
        let Some(own) = class
            .shared(&name)
            .filter(|own| Rc::ptr_eq(&own.slot, slot))
        else {
            if class.is_enum() {
                let (name, whose) = (shown(&name), shown(&class.name));
                return self.fail(format!(
                    "E1423: Enum value \"{whose}.{name}\" cannot be modified"
                ));
            }
            return Ok(());
        };
        let inside = self.inside(&class);
        let (name, whose) = (shown(&name), shown(&class.name));
        if own.access != super::classes::Access::Public && !inside {
            return self.fail(format!(
                "E1335: Variable \"{name}\" in class \"{whose}\" is not writable"
            ));
        }
        if own.fixed {
            return self.fail(format!(
                "E1409: Cannot change read-only variable \"{name}\" in class \"{whose}\""
            ));
        }
        Ok(())
    }
    /// A variable by its name alone.
    fn named_goal(&mut self, name: &[u8]) -> Result<(Goal, Type)> {
        self.go(name.len());
        let goal = |target| Goal {
            target,
            check: None,
        };
        let said = shown(name);
        if matches!(name, [b'&' | b'@' | b'$', ..]) {
            return Ok((goal(Target::Older(name.to_vec())), Type::Any));
        }
        if matches!(name, b"true" | b"false" | b"null" | b"this" | b"super")
            || name.starts_with(b"null_")
        {
            return self.fail(format!("E1034: Cannot use reserved name {said}"));
        }
        if matches!(name, [b's', b':', ..]) && self.scope.new {
            return self.fail(format!("E1268: Cannot use s: in Vim9 script: {said}"));
        }
        for level in (0..self.makings.len()).rev() {
            let local = self.makings[level]
                .locals
                .iter()
                .rfind(|local| local.name == name);
            let Some(local) = local.cloned() else {
                continue;
            };
            match local.hold {
                Hold::Free => {}
                _ if local.argument => {
                    return self.fail(format!("E1090: Cannot assign to argument {said}"))
                }
                _ => return self.fail(format!("E1018: Cannot assign to a constant: {said}")),
            }
            let Some(Found::Variable(code, kind)) = self.found(name)? else {
                continue;
            };
            let target = match code {
                Expr::Cell(at) => Target::Cell(at),
                Expr::Outer(at) => Target::Outer(at),
                Expr::Local(at) => Target::Local(at),
                _ => Target::Nowhere,
            };
            return Ok((goal(target), kind.plain()));
        }
        match self.found(name)? {
            Some(Found::Entry(Entry::Var(var))) => {
                if var.hold.get() != Hold::Free {
                    return self.fail(format!("E46: Cannot change read-only variable \"{said}\""));
                }
                let kind = var.kind.borrow().clone().plain();
                Ok((goal(Target::Shared(var.slot.clone())), kind))
            }
            Some(Found::Variable(Expr::Shared(slot), kind)) => {
                self.writes_shared(&slot)?;
                Ok((goal(Target::Shared(slot)), kind.plain()))
            }
            Some(Found::Variable(Expr::Named(whole), _)) => {
                Ok((goal(Target::Named(whole)), Type::Any))
            }
            Some(Found::Entry(Entry::Class(class, _))) => {
                let (error, what) = match class.shape.get() {
                    super::classes::Shape::Enum => ("E1421", "Enum"),
                    super::classes::Shape::Interface => ("E1405", "Class"),
                    _ => ("E1405", "Class"),
                };
                let whose = shown(&class.name);
                self.fail(format!(
                    "{error}: {what} \"{whose}\" cannot be used as a value"
                ))
            }
            Some(Found::Entry(Entry::Alias(..))) => self.fail(format!(
                "E1403: Type alias \"{said}\" cannot be used as a value"
            )),
            Some(Found::Entry(Entry::Function(_))) => self.fail(format!(
                "E705: Variable name conflicts with existing function: {said}"
            )),
            Some(Found::Entry(Entry::Import(_))) => {
                self.fail(format!("E1236: Cannot use {said} itself, it is imported"))
            }
            _ => {
                let kind = match name {
                    [b'v', b':', own @ ..]
                        if !self.loose()
                            && self.editor.variable(name).is_none()
                            && !self.editor.is_own_variable(own) =>
                    {
                        return self.fail(format!("E1001: Variable not found: {said}"));
                    }
                    [b'v', b':', own @ ..] => super::builtins::type_of_variable(own),
                    _ => Type::Any,
                };
                if name.get(1) != Some(&b':') && !name.contains(&b'#') {
                    return self.fail(format!("E1089: Unknown variable: {said}"));
                }
                Ok((goal(Target::Named(name.to_vec())), kind.plain()))
            }
        }
    }
    /// name = value, and the same with += and the like.
    fn assignment(&mut self) -> Result<What> {
        let start = self.at;
        let (goal, kind) = match self.rest() {
            [b'&', ..] => {
                let value = self.option_goal().map_err(|error| match error {
                    crate::script::NO_OPTION if self.loose() => "E355: Unknown option:",
                    error => error,
                })?;
                self.at = start;
                let count = self.older_length();
                self.go(count);
                value
            }
            [b'$' | b'@', ..] => {
                let count = self.older_length();
                let name = self.rest()[..count].to_vec();
                self.go(count);
                let environment = name.first() == Some(&b'$');
                let goal = Goal {
                    target: Target::Older(name),
                    check: None,
                };
                // Measured: a script gives an environment variable the text of any value.
                match environment && self.loose() {
                    true => (goal, Type::Any),
                    false => (goal, Type::Text),
                }
            }
            _ => self.goal()?,
        };
        self.blanks();
        let at = self.at;
        let Some(sign) = sign_of(self.rest()) else {
            return self.fail_here("E488: Trailing characters: ");
        };
        self.blanks_around(at, sign)?;
        self.go(sign.len());
        if sign == "=" && self.starts(b"<<") {
            let value = self.heredoc()?;
            return self.gives(goal, &kind, value);
        }
        self.operand()?;
        let value = self.expression()?;
        if self.skips {
            return Ok(What::Nothing);
        }
        self.changes(goal, &kind, sign, value)
    }
    fn older_length(&self) -> usize {
        match self.rest() {
            [b'@', ..] => 2,
            [_, b'g' | b'l', b':', more @ ..] => 3 + word_length(more),
            [_, more @ ..] => 1 + word_length(more),
            [] => 0,
        }
    }
    fn option_goal(&mut self) -> Result<(Goal, Type)> {
        let count = self.older_length();
        let whole = self.rest()[..count].to_vec();
        let mut value = self.path()?;
        let name = whole.strip_prefix(b"&").unwrap_or_default();
        let name = name.strip_prefix(b"g:").unwrap_or(name);
        // Vim's reference manual, option-value-function.
        if takes_function(name.strip_prefix(b"l:").unwrap_or(name)) {
            value.kind = Type::Any;
        }
        let goal = Goal {
            target: Target::Older(whole),
            check: None,
        };
        Ok((goal, value.kind))
    }
    fn gives(&mut self, mut goal: Goal, kind: &Type, value: Typed) -> Result<What> {
        let value = self.wanted(value, kind, 0)?;
        let value = match (value, &goal.target) {
            // The check is made once, where the value goes.
            (Expr::Check(value, kind, 0), Target::Shared(_)) if self.loose() => {
                goal.check = Some(kind);
                *value
            }
            (value, Target::Local(_) | Target::Cell(_) | Target::Outer(_) | Target::Shared(_)) => {
                marked(value, kind)
            }
            (value, _) => value,
        };
        Ok(What::Set(goal, value))
    }
    fn changes(
        &mut self,
        mut goal: Goal,
        kind: &Type,
        sign: &'static str,
        value: Typed,
    ) -> Result<What> {
        if let Type::Void = value.kind {
            return self.fail("E1031: Cannot use void value");
        }
        match sign {
            "=" => self.gives(goal, kind, value),
            "..=" => {
                if !kind.is_open() && !matches!(kind, Type::Text) {
                    if self.loose() {
                        return self.fail(super::expressions::mismatch(kind, &Type::Text, 0));
                    }
                    return self.fail("E1019: Can only concatenate to string");
                }
                self.can_be_text(&value)?;
                Ok(What::Append(goal, value.code))
            }
            _ => {
                let sign = sign.as_bytes()[0];
                let number = matches!((kind, &value.kind), (Type::Number, Type::Number));
                if let (true, b'+', Target::Local(at), false) =
                    (number, sign, &goal.target, self.loose())
                {
                    return Ok(What::Count(*at, value.code));
                }
                if !self.loose() && !kind.is_open() {
                    // The same as for the sign alone, and what comes out has to fit.
                    match (kind, &value.kind) {
                        (Type::List(_), Type::List(_)) if sign == b'+' => {
                            if let Fit::No = kind.takes(&value.kind) {
                                return self.fail(super::expressions::mismatch(
                                    kind,
                                    &value.kind,
                                    0,
                                ));
                            }
                        }
                        (Type::Blob, Type::Blob) | (Type::Dict(_), Type::Dict(_))
                            if sign == b'+' => {}
                        (Type::Number | Type::Float, Type::Number | Type::Float | Type::Any) => {}
                        (_, Type::Any | Type::Unknown) => {}
                        (Type::Text, Type::Number) if matches!(sign, b'+' | b'-') => {
                            return self.fail(super::expressions::mismatch(kind, &value.kind, 0));
                        }
                        (Type::Number | Type::Float, other) => {
                            return self.fail(super::expressions::mismatch(
                                &Type::Number,
                                other,
                                0,
                            ));
                        }
                        _ => {
                            let error = match sign {
                                b'+' => "E1051: Wrong argument type for +".into(),
                                b'%' => "E1035: % requires number arguments".into(),
                                sign => format!(
                                    "E1036: {} requires number or float arguments",
                                    char::from(sign)
                                ),
                            };
                            return self.fail(error);
                        }
                    }
                }
                if !kind.is_open() {
                    goal.check = Some(Rc::new(kind.clone()));
                }
                Ok(What::Change(goal, sign, value.code))
            }
        }
    }
    /// [a, b; c] = list, where the names are new with `hold`.
    pub(super) fn spread(&mut self, hold: Option<Hold>) -> Result<What> {
        self.go(1);
        self.space();
        let mut goals = Vec::new();
        let mut names: Vec<(usize, Vec<u8>, Option<Type>, super::code::Place)> = Vec::new();
        let mut rest = false;
        // Measured: a function has one message for all that is wrong in the brackets.
        let all_wrong = hold.is_some() && !self.loose();
        const INVALID: &str = "E1080: Invalid assignment";
        if hold.is_some() && self.starts(b"]") {
            if all_wrong {
                return self.fail(INVALID);
            }
            return self.fail_here("E475: Invalid argument: ");
        }
        while !self.reads(b"]") {
            if rest {
                return self.fail(match all_wrong {
                    true => INVALID,
                    false => "E452: Double ; in list of variables",
                });
            }
            if self.reads(b";") {
                rest = true;
                self.space();
            }
            if self.rest().is_empty() {
                return self.fail_here("E475: Invalid argument: ");
            }
            let place = self.at;
            let count = word_length(self.rest());
            if self.word() == b"_" {
                self.go(1);
                goals.push((
                    Goal {
                        target: Target::Nowhere,
                        check: None,
                    },
                    Type::Any,
                ));
            } else if hold.is_some() {
                if count == 0 {
                    return self.fail_here("E475: Invalid argument: ");
                }
                let whole = self.rest()[..self.name_length()].to_vec();
                self.is_no_scope(&whole)?;
                let name = self.rest()[..count].to_vec();
                self.go(count);
                let mut kind = None;
                if self.reads(b":") {
                    self.blank_after(":")?;
                    self.blanks();
                    kind = Some(self.kind()?);
                }
                self.can_be_name(&name)?;
                self.is_new_name(&name)?;
                if names.iter().any(|(_, other, ..)| *other == name) {
                    let name = shown(&name);
                    return self.fail(match self.loose() {
                        true => format!("E1041: Redefining script item: \"{name}\""),
                        false => format!("E1017: Variable already declared: {name}"),
                    });
                }
                names.push((goals.len(), name, kind, place));
                goals.push((
                    Goal {
                        target: Target::Nowhere,
                        check: None,
                    },
                    Type::Any,
                ));
            } else {
                let goal = match self.rest() {
                    [b'&' | b'$' | b'@', ..] => {
                        let count = self.older_length();
                        let name = self.rest()[..count].to_vec();
                        self.go(count);
                        (
                            Goal {
                                target: Target::Older(name),
                                check: None,
                            },
                            Type::Any,
                        )
                    }
                    _ => self.goal()?,
                };
                goals.push(goal);
            }
            self.space();
            if self.reads(b",") {
                self.blank_after(",")?;
                self.space();
            } else if !matches!(self.rest(), [b']' | b';', ..]) {
                if all_wrong {
                    return self.fail(INVALID);
                }
                return self.fail_here("E475: Invalid argument: ");
            }
        }
        self.blanks();
        let at = self.at;
        let sign = match sign_of(self.rest()) {
            Some("=") => "=",
            Some(sign) if hold.is_none() && sign != "..=" => sign,
            Some("..=") => return self.fail_here("E488: Trailing characters: "),
            _ => return self.fail_here("E475: Invalid argument: "),
        };
        self.blanks_around(at, sign)?;
        self.go(sign.len());
        self.operand()?;
        let value = self.expression()?;
        if self.skips {
            return Ok(What::Nothing);
        }
        if sign != "=" {
            return self.spread_changes(goals, rest, sign.as_bytes()[0], value);
        }
        if !self.loose() && !matches!(value.kind, Type::List(_) | Type::Any | Type::Unknown) {
            return self.fail(super::expressions::mismatch(
                &Type::list(Type::Any),
                &value.kind,
                0,
            ));
        }
        if let Expr::List(items, _) = &value.code {
            let least = goals.len() - usize::from(rest);
            if !self.loose() && (items.len() < least || items.len() > least && !rest) {
                let count = items.len();
                return self.fail(format!("E1093: Expected {least} items but got {count}"));
            }
        }
        let item = match &value.kind {
            Type::List(item) if !self.loose() => (**item).clone(),
            _ => Type::Any,
        };
        if self.loose() {
            // The values are there at once, and so are their types.
            return self.spread_now(goals, names, rest, value, hold.unwrap_or_default());
        }
        for (at, name, kind, place) in names {
            let last = rest && at + 1 == goals.len();
            let item = if last {
                Type::list(item.clone())
            } else {
                item.clone()
            };
            let kind = kind.unwrap_or(match item {
                Type::Unknown => Type::Any,
                kind => kind,
            });
            let home = self.declare(&name, kind.clone(), hold.unwrap_or_default(), place);
            goals[at] = (
                Goal {
                    target: match home {
                        Home::Slot(at) => Target::Local(at),
                        Home::Cell(at) => Target::Cell(at),
                    },
                    check: None,
                },
                kind,
            );
        }
        let count = goals.len();
        for (at, (_, kind)) in goals.iter().enumerate() {
            let last = rest && at + 1 == count;
            if !last && !item.is_open() && kind.takes(&item) == Fit::No {
                let (want, have) = (kind.name(), item.name());
                let place = at + 1;
                return self.fail(format!(
                    "E1163: Variable {place}: type mismatch, expected {want} but got {have}"
                ));
            }
        }
        let goals = goals.into_iter().map(|(mut goal, kind)| {
            // A list or a dictionary gets to know there what its items are.
            let holds = matches!(kind, Type::List(_) | Type::Dict(_));
            if holds || kind.takes(&item) != Fit::Yes || item.is_open() && !kind.is_open() {
                goal.check = Some(Rc::new(kind));
            }
            goal
        });
        Ok(What::Spread(goals.collect(), rest, value.code, count))
    }

    /// [a, b] += list: each target changes with its item.
    fn spread_changes(
        &mut self,
        goals: Vec<(Goal, Type)>,
        rest: bool,
        sign: u8,
        value: Typed,
    ) -> Result<What> {
        let count = goals.len();
        let items: Vec<super::code::Slot> = (0..count)
            .map(|_| Rc::new(Value::Number(0).into()))
            .collect();
        let apart = items.iter().map(|item| Goal {
            target: Target::Shared(item.clone()),
            check: None,
        });
        let mut steps = vec![Step {
            row: 0,
            what: What::Spread(apart.collect(), rest, value.code, count),
        }];
        for (at, ((mut goal, kind), item)) in goals.into_iter().zip(items).enumerate() {
            let what = match rest && at + 1 == count {
                true => What::Set(goal, Expr::Shared(item)),
                false => {
                    if !kind.is_open() {
                        goal.check = Some(Rc::new(kind));
                    }
                    What::Change(goal, sign, Expr::Shared(item))
                }
            };
            steps.push(Step { row: 0, what });
        }
        Ok(What::Block(steps))
    }

    /// The text of the lines after a command, up to a marker.
    pub(super) fn heredoc(&mut self) -> Result<Typed> {
        self.go(2);
        let row = self.at.row;
        let head = self.rest();
        let head = match head.windows(2).position(|part| part == b" #") {
            Some(at) => &head[..at],
            None => head,
        };
        let (marker, evaluates, trims) = marker_of(head)?;
        let mut lines = Vec::new();
        let mut at = row + 1;
        loop {
            let Some((_, line)) = self.lines.get(at).filter(|_| at <= self.last_row) else {
                return self.fail(format!("E990: Missing end marker '{}'", shown(&marker)));
            };
            if ends_there(line, &marker, trims) {
                break;
            }
            lines.push((at, line.clone()));
            at += 1;
        }
        let blank = |b: &&u8| is_blank(b);
        let first = lines
            .iter()
            .find(|(_, line)| !line.is_empty())
            .filter(|_| trims);
        let first = first.map_or(Vec::new(), |(_, line)| {
            line[..line.iter().take_while(blank).count()].to_vec()
        });
        let mut items = Vec::new();
        for (row, line) in lines {
            let same = line.iter().zip(&first).take_while(|(a, b)| a == b).count();
            items.push(match evaluates {
                true => self.filled_line(row, same)?,
                false => Expr::Value(Value::Text(line[same..].to_vec())),
            });
        }
        self.at.row = at;
        self.at.col = self.line().len();
        let item = Rc::new(Type::Text);
        Ok(Typed::new(
            Expr::List(items, Some(item)),
            Type::list(Type::Text),
        ))
    }
    /// A line of such a text whose expressions in braces have values.
    fn filled_line(&mut self, row: usize, col: usize) -> Result<Expr> {
        let back = self.at;
        self.at = super::code::Place { row, col };
        let mut parts = Vec::new();
        let mut plain = Vec::new();
        loop {
            match self.rest() {
                [] => break,
                [b @ (b'{' | b'}'), next, ..] if b == next => {
                    plain.push(*b);
                    self.go(2);
                }
                [b'}', ..] => {
                    let shown = shown(self.line());
                    return self.fail(format!(
                        "E1278: Stray '}}' without a matching '{{': {shown}"
                    ));
                }
                [b'{', ..] => {
                    self.go(1);
                    self.blanks();
                    let value = self.expression()?;
                    self.blanks();
                    if !self.reads(b"}") {
                        return self.fail_here("E1279: Missing '}': ");
                    }
                    if !plain.is_empty() {
                        parts.push(Expr::Value(Value::Text(std::mem::take(&mut plain))));
                    }
                    parts.push(Expr::Text(value.boxed()));
                }
                [b, ..] => {
                    plain.push(*b);
                    self.go(1);
                }
            }
        }
        if !plain.is_empty() || parts.is_empty() {
            parts.push(Expr::Value(Value::Text(plain)));
        }
        self.at = back;
        Ok(Expr::Join(parts))
    }
    /// Fail if a variable cannot have a name at all.
    pub(super) fn can_be_name(&mut self, name: &[u8]) -> Result<()> {
        let reserved = matches!(name, b"true" | b"false" | b"null" | b"this" | b"super");
        if reserved || name.starts_with(b"null_") {
            return self.fail(format!("E1034: Cannot use reserved name {}", shown(name)));
        }
        Ok(())
    }
    /// Fail for what :var cannot declare, because it is no variable of a script or a function.
    fn is_no_scope(&mut self, name: &[u8]) -> Result<()> {
        let error = match name {
            [b'&', ..] => "E1052: Cannot declare an option: ",
            [b'$', ..] => "E1016: Cannot declare an environment variable: ",
            [b'@', ..] => "E1066: Cannot declare a register: ",
            [b'g', b':', ..] => "E1016: Cannot declare a global variable: ",
            [b'b', b':', ..] => "E1016: Cannot declare a buffer variable: ",
            [b'w', b':', ..] => "E1016: Cannot declare a window variable: ",
            [b't', b':', ..] => "E1016: Cannot declare a tab variable: ",
            [b'v', b':', ..] => "E1016: Cannot declare a v: variable: ",
            [b's', b':', ..] => "E1268: Cannot use s: in Vim9 script: ",
            [_, b':', ..] => "E1101: Cannot declare a script variable in a function: ",
            _ => return Ok(()),
        };
        self.fail(format!("{error}{}", shown(name)))
    }
    /// Whether a name is one of the script's items, or that of a function for all, which
    /// would stand in its way.
    pub(super) fn is_taken(&self, name: &[u8]) -> bool {
        self.scope.names.borrow().contains_key(name)
            || self.scope.new && self.editor.functions.contains_key(name)
    }
    /// Fail if a name is one of something else already.
    fn is_new_name(&mut self, name: &[u8]) -> Result<()> {
        if self.loose() {
            let there = self.scope.names.borrow().get(name).cloned();
            let error = match there {
                None if !self.is_taken(name) => return Ok(()),
                Some(Entry::Import(_)) => "E1213: Redefining imported item",
                _ => "E1041: Redefining script item:",
            };
            return self.fail(format!("{error} \"{}\"", shown(name)));
        }
        self.is_new(name)
    }
    /// :var, :final, and :const.
    pub(super) fn variable(&mut self, word: &str) -> Result<What> {
        let hold = match word {
            "var" => Hold::Free,
            "final" => Hold::Name,
            _ => Hold::Value,
        };
        if self.reads(b"!") {
            return self.fail("E477: No ! allowed");
        }
        self.blanks();
        if self.starts(b"[") {
            let what = self.spread(Some(hold))?;
            return Ok(what);
        }
        let place = self.at;
        if matches!(self.rest(), [b'&' | b'$' | b'@', b, ..] if !is_blank(b)) {
            let name = self.rest()[..self.older_length().min(self.rest().len())].to_vec();
            return self.is_no_scope(&name).map(|()| What::Nothing);
        }
        let whole = self.name_length();
        let count = word_length(self.rest());
        let name = self.rest()[..whole.max(count)].to_vec();
        if name.is_empty() {
            if self.is_over() {
                return self.fail("E471: Argument required");
            }
            return self.fail_here("E475: Invalid argument: ");
        }
        if name.contains(&b'#') {
            return self.fail("E1263: Cannot use name with # in Vim9 script, use export instead");
        }
        self.is_no_scope(&name)?;
        if name[0].is_ascii_digit() {
            return self.fail_here("E488: Trailing characters: ");
        }
        self.go(count);
        self.can_be_name(&name)?;
        let mut kind = None;
        if self.rest().first().is_some_and(is_blank)
            && self.rest().trim_ascii_start().starts_with(b":")
        {
            self.blanks();
            return self.fail_here("E1059: No white space allowed before colon: ");
        }
        if self.reads(b":") {
            self.blank_after(":")?;
            self.blanks();
            if self.loose() {
                self.one_kind()?;
            }
            kind = Some(self.kind()?);
            if let Some(Type::Void) = kind {
                return self.fail("E1330: Invalid type used in variable declaration: void");
            }
        }
        if name == b"_" && !self.skips {
            return self.fail("E1181: Cannot use an underscore here");
        }
        self.is_new_name(&name)?;
        if let Some(Type::Function(_)) = kind {
            if !name[0].is_ascii_uppercase() && name[0] != b'_' && !self.skips {
                return self.fail(format!(
                    "E704: Funcref variable name must start with a capital: {}",
                    shown(&name)
                ));
            }
        }
        let ahead = self.ahead();
        let next = self.text_at(ahead);
        let there = sign_of(next).is_some() && ahead.row == self.at.row || next.starts_with(b"= ");
        if ahead.row == self.at.row && kind.is_none() && !self.skips {
            match sign_of(next) {
                Some("=") => {}
                Some(_) => {
                    let name = shown(&name);
                    return self.fail(format!(
                        "E1020: Cannot use an operator on a new variable: {name}"
                    ));
                }
                None if next.starts_with(b"==") => {
                    let next = shown(next);
                    return self.fail(format!(
                        "E1004: White space required before and after '=' at \"{next}\""
                    ));
                }
                None => {}
            }
        }
        if !there {
            self.ends()?;
            if hold != Hold::Free {
                return self.fail(match hold {
                    Hold::Name => "E1125: Final requires a value",
                    _ => "E1021: Const requires a value",
                });
            }
            let Some(kind) = kind else {
                return self.fail("E1022: Type or initialization required");
            };
            let first = kind.first();
            return self.declares(&name, kind, hold, place, None, first);
        }
        self.at = ahead;
        self.blanks_around(ahead, "=").or_else(|error| {
            match self.text_at(ahead).starts_with(b"=<<") {
                true => Ok(()),
                false => Err(error),
            }
        })?;
        self.go(1);
        let value = if self.starts(b"<<") {
            self.heredoc()?
        } else {
            self.operand()?;
            if self.rest().is_empty() {
                return self.fail("E15: Invalid expression: \"\"");
            }
            self.expression()?
        };
        if self.skips {
            return Ok(What::Nothing);
        }
        if self.loose() {
            return self.declare_now(&name, kind, hold, value);
        }
        if let Type::Void = value.kind {
            return self.fail("E1031: Cannot use void value");
        }
        let is_function = matches!(value.kind, Type::Function(_));
        let (kind, code) = match kind {
            Some(kind) => {
                let code = marked(self.wanted(value, &kind, 0)?, &kind);
                (kind, code)
            }
            None => {
                let kind = match value.whole() {
                    Type::Unknown => Type::Any,
                    Type::Class(Some(class)) => {
                        return self.fail(format!(
                            "E1405: Class \"{}\" cannot be used as a value",
                            shown(&class.name)
                        ));
                    }
                    kind => kind,
                };
                let code = marked(value.code, &kind);
                (kind, code)
            }
        };
        self.no_alias(&kind)?;
        let is_function = is_function || matches!(kind, Type::Function(_));
        if is_function && !name[0].is_ascii_uppercase() && name[0] != b'_' {
            return self.fail(format!(
                "E704: Funcref variable name must start with a capital: {}",
                shown(&name)
            ));
        }
        self.declares(&name, kind, hold, place, Some(code), Value::Number(0))
    }
    /// A new variable of a function, with its first value.
    fn declares(
        &mut self,
        name: &[u8],
        kind: Type,
        hold: Hold,
        place: super::code::Place,
        value: Option<Expr>,
        first: Value,
    ) -> Result<What> {
        if self.skips {
            return Ok(What::Nothing);
        }
        if self.loose() {
            let var = super::scopes::Var::new(Rc::new(first.into()), kind, hold);
            self.scope.add(name, Entry::Var(var));
            return Ok(What::Nothing);
        }
        let again = |kind: &Type| match kind {
            // Each time that it runs it is another list.
            Type::List(item) => Expr::List(Vec::new(), Some(item.clone())),
            Type::Dict(item) => Expr::Dict(Vec::new(), Some(item.clone())),
            _ => Expr::Value(kind.first()),
        };
        let code = value.unwrap_or_else(|| again(&kind));
        let code = match hold {
            // The value itself stays as it is too.
            Hold::Value if kind.can_hold() || matches!(kind, Type::Blob) => {
                Expr::Kept(Box::new(code))
            }
            _ => code,
        };
        let home = self.declare(name, kind, hold, place);
        Ok(match home {
            Home::Slot(at) => What::Set(
                Goal {
                    target: Target::Local(at),
                    check: None,
                },
                code,
            ),
            Home::Cell(at) => What::Declare(at, code),
        })
    }

    /// The values after a command such as :echo.
    fn values(&mut self) -> Result<Vec<Expr>> {
        let mut all = Vec::new();
        loop {
            self.blanks();
            if self.is_over()
                || matches!(self.rest(), [b'|', next, ..] if *next != b'|')
                || self.rest() == b"|"
            {
                return Ok(all);
            }
            let at = self.at;
            let value = match self.expression() {
                Ok(value) => value,
                Err(error) => {
                    if self.loose() && self.saying && !all.is_empty() {
                        // What comes before it is there already.
                        self.say_now(&all)?;
                    }
                    return Err(error);
                }
            };
            if let Type::Void = value.kind {
                self.at = at;
                return self.fail_here("E1186: Expression does not result in a value: ");
            }
            all.push(value.code);
        }
    }
    /// A condition of :if and the like.
    pub(super) fn condition(&mut self) -> Result<Expr> {
        if self
            .rest()
            .first()
            .is_some_and(|b| !is_blank(b) && *b != b'(' && *b != b'!')
        {
            return self.fail_here("E1143: Empty expression: ");
        }
        self.blanks();
        let mut value = self.expression()?;
        match (&value.code, self.skips) {
            (_, true) => {}
            (Expr::Value(Value::Text(text)), _) => {
                let text = shown(text);
                return self.fail(format!("E1135: Using a String as a Bool: \"{text}\""));
            }
            (Expr::Value(Value::Number(n)), _) if !self.loose() && !matches!(n, 0 | 1) => {
                let error = format!("E1023: Using a Number as a Bool: {n}");
                return self.fail(error);
            }
            (Expr::Value(Value::Float(_)), _) if !self.loose() => {
                return self.fail("E805: Using a Float as a Number");
            }
            (Expr::Value(one), _) if one.is_null() && matches!(value.kind, Type::Null) => {
                value = Typed::new(Expr::Value(Value::from_truth(false)), Type::Bool);
            }
            _ => {}
        }
        let code = self.truth(value)?;
        self.ends()?;
        Ok(code)
    }
    /// Go over the commands of a part that never runs.
    fn skipped(&mut self, ends: &[&str]) -> Result<Vec<Step>> {
        self.over(ends)?;
        Ok(Vec::new())
    }
    /// Find the command that ends a block, or a part of it, without a look at what is in it.
    pub(super) fn over(&mut self, ends: &[&str]) -> Result<&'static str> {
        let mut open: Vec<&'static str> = Vec::new();
        loop {
            if !self.next_command() {
                return self.no_end(ends);
            }
            while self.reads(b":") {
                self.blanks();
            }
            let rest = self.rest();
            let count = word_length(rest);
            let word = command_named(&rest[..count]);
            let plain = !matches!(rest.get(count), Some(b'(' | b'.' | b'[' | b':'))
                && sign_of(rest[count..].trim_ascii_start()).is_none();
            if let Some(word) = word.filter(|_| plain) {
                if open.is_empty() && ends.contains(&word) {
                    return Ok(word);
                }
                match word {
                    "if" => open.push("endif"),
                    "while" => open.push("endwhile"),
                    "for" => open.push("endfor"),
                    "try" => open.push("endtry"),
                    "class" => open.push("endclass"),
                    "interface" => open.push("endinterface"),
                    "enum" => open.push("endenum"),
                    "def"
                        if !open.iter().any(|open| *open == "endinterface")
                            && !rest.starts_with(b"abstract")
                            && rest.contains(&b'(') =>
                    {
                        open.push("enddef")
                    }
                    "function" if rest.contains(&b'(') => open.push("endfunction"),
                    word if open.last() == Some(&word) => {
                        open.pop();
                    }
                    _ => {}
                }
            }
            self.over_command();
        }
    }
    /// Go behind a command: to a bar outside of a text, or to the end of the line. The text of
    /// lines after it belongs to it.
    pub(super) fn over_command(&mut self) {
        let line = self.line().to_vec();
        let mut at = self.at.col;
        let heredoc = line[at..].windows(4).position(|part| part == b" =<<");
        if let Some(from) = heredoc {
            if let Ok((marker, _, trims)) = marker_of(&line[at + from + 4..]) {
                let mut row = self.at.row + 1;
                while let Some((_, line)) = self.lines.get(row).filter(|_| row <= self.last_row) {
                    row += 1;
                    if ends_there(line, &marker, trims) {
                        break;
                    }
                }
                self.at = super::code::Place { row, col: 0 };
                if row > self.last_row {
                    self.at = super::code::Place {
                        row: self.last_row,
                        col: usize::MAX,
                    };
                }
                return;
            }
        }
        while at < line.len() {
            match line[at] {
                b'\'' | b'"' => at += super::text::text_length(&line[at..]).max(1) - 1,
                b'#' if at > 0 && is_blank(&line[at - 1]) => break,
                b'|' if line.get(at + 1) == Some(&b'|') => at += 1,
                b'|' if at > 0 && line[at - 1] != b'\\' => {
                    self.at.col = at;
                    return;
                }
                _ => {}
            }
            at += 1;
        }
        self.at.col = line.len();
    }

    /// The names of :for, and the types that they have.
    pub(super) fn loop_names(&mut self) -> Result<(Vec<Taken>, bool, bool)> {
        let mut names = Vec::new();
        let mut rest = false;
        self.blanks();
        let many = self.reads(b"[");
        if many {
            self.space();
        }
        loop {
            if many && self.reads(b"]") {
                break;
            }
            if many && self.reads(b";") {
                rest = true;
                self.space();
            }
            let place = self.at;
            let mut count = word_length(self.rest());
            if count == 0 {
                return self.fail("E690: Missing \"in\" after :for");
            }
            if matches!(self.rest(), [b'g' | b'b' | b'w' | b't', b':', b, ..] if is_word(b)) {
                count = self.name_length();
            }
            let name = self.rest()[..count].to_vec();
            self.go(count);
            let mut kind = None;
            if self.reads(b":") {
                self.blank_after(":")?;
                self.blanks();
                kind = Some(self.kind()?);
            }
            names.push(Taken {
                name,
                kind,
                usual: None,
                place,
            });
            if !many {
                break;
            }
            self.space();
            if self.reads(b",") {
                self.blank_after(",")?;
                self.space();
            } else if !matches!(self.rest(), [b']' | b';', ..]) {
                return self.fail_here("E475: Invalid argument: ");
            }
        }
        self.blanks();
        if !starts_word(self.rest(), b"in") {
            return self.fail("E690: Missing \"in\" after :for");
        }
        self.go(2);
        self.blanks();
        Ok((names, many, rest))
    }

    /// A command by its whole name, whose name was read.
    fn known_word(
        &mut self,
        word: &'static str,
        start: super::code::Place,
    ) -> Result<Option<What>> {
        let mut rest = None;
        let what = match word {
            "var" | "final" | "const" => self.variable(word)?,
            "let" => return self.fail("E1126: Cannot use :let in Vim9 script"),
            "if" => return self.if_block().map(Some),
            "while" => return self.while_block().map(Some),
            "for" => return self.for_block().map(Some),
            "try" => return self.try_block().map(Some),
            "break" | "continue" => {
                if self.makings.last().is_some_and(|making| making.loops == 0) {
                    return self.fail(match word {
                        "break" => "E587: :break without :while or :for",
                        _ => "E586: :continue without :while or :for",
                    });
                }
                if word == "break" {
                    What::Break
                } else {
                    What::Continue
                }
            }
            "throw" => {
                self.blanks();
                if self.is_over() {
                    return self.fail(match self.loose() {
                        true => "E471: Argument required: throw",
                        false => "E1143: Empty expression: ",
                    });
                }
                let value = self.expression()?;
                What::Throw(value.code)
            }
            "return" => self.return_value()?,
            "echo" | "echon" | "echomsg" | "echoerr" | "echoconsole" | "echowindow" => {
                let says = match word {
                    "echo" => Says::Echo,
                    "echon" => Says::On,
                    "echomsg" => Says::Message,
                    "echoerr" => Says::Error,
                    "echoconsole" => Says::Console,
                    _ => Says::Window,
                };
                self.saying = says == Says::Echo;
                let values = self.values();
                self.saying = false;
                What::Say(says, values?)
            }
            "execute" => What::Execute(self.values()?),
            "eval" => {
                self.blanks();
                self.effect(false)?
            }
            "call" => {
                self.blanks();
                match (self.rest().first(), self.loose()) {
                    (None, true) => return self.fail("E471: Argument required: call"),
                    (Some(b'0'..=b'9'), true) => {
                        return self.fail("E129: Function name required");
                    }
                    (Some(b'0'..=b'9'), false) => {
                        return self.fail_here("E1050: Colon required before a range: ");
                    }
                    _ => {}
                }
                self.effect(true)?
            }
            "defer" => {
                self.blanks();
                self.deferred()?
            }
            "unlet" => self.unlet()?,
            "lockvar" | "unlockvar" => {
                self.at = start;
                return self.lock(word == "lockvar").map(Some);
            }
            "def" => {
                if self.loose() {
                    return self.def_now().map(|()| None);
                }
                self.inner_def()?
            }
            "function" if !self.loose() && crate::functions::defines(self.rest()) => {
                self.inner_older()?
            }
            "vim9script" if !self.loose() => {
                return self.fail("E1038: \"vim9script\" can only be used in a script");
            }
            "legacy" => {
                self.blanks();
                if self.is_over() {
                    return self.fail("E1234: legacy must be followed by a command");
                }
                let text = self.rest().to_vec();
                let flow = command_named(&text[..word_length(&text)]);
                if let (
                    false,
                    Some(
                        "if" | "elseif" | "else" | "endif" | "while" | "endwhile" | "for"
                        | "endfor" | "try" | "catch" | "finally" | "endtry" | "break" | "continue",
                    ),
                ) = (self.loose(), flow)
                {
                    let text = shown(&text);
                    return self.fail(format!(
                        "E1189: Cannot use :legacy with this command: {text}"
                    ));
                }
                self.at.col = self.line().len();
                What::Older(text)
            }
            "vim9cmd" => {
                self.blanks();
                if self.is_over() {
                    return self.fail("E1164: vim9cmd must be followed by a command");
                }
                let mut steps = Vec::new();
                self.command(&mut steps)?;
                rest = Some(What::Block(steps));
                What::Nothing
            }
            "class" | "abstract" | "interface" | "enum" | "type" | "import" | "export" => {
                return match (word, self.loose()) {
                    ("import", false) => self.fail("E1094: Import can only be used in a script"),
                    ("export", false) => self.fail("E1042: Export can only be used in vim9script"),
                    ("class" | "abstract", false) => {
                        self.fail("E1429: Class can only be used in a script")
                    }
                    ("interface", false) => {
                        self.fail("E1342: Interface can only be defined in Vim9 script")
                    }
                    ("enum", false) => self.fail("E1435: Enum can only be used in a script"),
                    ("type", false) => self.fail("E1399: Type can only be used in a script"),
                    _ => {
                        self.at = start;
                        self.plain_command(start).map(Some)
                    }
                };
            }
            _ => {
                self.at = start;
                return self.plain_command(start).map(Some);
            }
        };
        if let Some(what) = rest {
            return Ok(Some(what));
        }
        self.ends()?;
        Ok(Some(what))
    }
    fn if_block(&mut self) -> Result<What> {
        let mut parts = Vec::new();
        let condition = self.condition()?;
        let known = |code: &Expr| match code {
            Expr::Value(value) => value.truth().ok(),
            _ => None,
        };
        let mut done = false;
        let mut now = known(&condition);
        let ends: &[&str] = &["elseif", "else", "endif"];
        let body = match now {
            Some(false) => self.skipped(ends)?,
            _ => self.commands(ends)?,
        };
        done |= now == Some(true);
        parts.push((Some(condition), body));
        let mut last = false;
        loop {
            self.now = self.at.row;
            let count = word_length(self.rest());
            let word = command_named(self.word_here());
            self.go(count);
            match word {
                Some("endif") => {
                    self.ends()?;
                    return Ok(What::If(parts));
                }
                Some("else") => {
                    if last {
                        return self.fail("E583: Multiple :else");
                    }
                    last = true;
                    self.ends()?;
                    let body = if done {
                        self.skipped(ends)?
                    } else {
                        self.commands(ends)?
                    };
                    parts.push((None, body));
                }
                _ => {
                    if last {
                        return self.fail("E584: :elseif after :else");
                    }
                    let skips = self.skips;
                    self.skips |= done;
                    let condition = self.condition();
                    self.skips = skips;
                    let condition = condition?;
                    now = known(&condition).filter(|_| !done);
                    let body = match done || now == Some(false) {
                        true => self.skipped(ends)?,
                        false => self.commands(ends)?,
                    };
                    if !done {
                        parts.push((Some(condition), body));
                    }
                    done |= now == Some(true);
                }
            }
        }
    }
    fn word_here(&self) -> &[u8] {
        let rest = self.rest();
        &rest[..word_length(rest)]
    }
    fn looped(&mut self, ends: &[&str]) -> Result<Vec<Step>> {
        if let Some(making) = self.makings.last_mut() {
            making.loops += 1;
            if making.loops > 10 {
                return self.fail("E1306: Loop nesting too deep");
            }
        }
        let body = self.commands(ends);
        if let Some(making) = self.makings.last_mut() {
            making.loops -= 1;
        }
        let body = body?;
        self.now = self.at.row;
        let count = word_length(self.rest());
        self.go(count);
        self.ends()?;
        Ok(body)
    }
    fn while_block(&mut self) -> Result<What> {
        let condition = self.condition()?;
        let body = self.looped(&["endwhile"])?;
        Ok(What::While(condition, body))
    }
    fn for_block(&mut self) -> Result<What> {
        let (names, many, rest) = self.loop_names()?;
        let value = self.expression()?;
        self.ends()?;
        let item = match &value.kind {
            Type::List(item) => (**item).clone(),
            Type::Text => Type::Text,
            Type::Blob => Type::Number,
            Type::Any | Type::Unknown => Type::Any,
            _ if self.skips => Type::Any,
            kind => {
                let kind = kind.name();
                return self.fail(format!("E1177: For loop on {kind} not supported"));
            }
        };
        let item = match item {
            Type::Unknown => Type::Any,
            item => item,
        };
        self.blocked(|compiler| {
            let mut goals = Vec::new();
            for (at, one) in names.iter().enumerate() {
                if one.name == b"_" {
                    goals.push(Goal {
                        target: Target::Nowhere,
                        check: None,
                    });
                    continue;
                }
                if one.name.get(1) == Some(&b':') {
                    goals.push(Goal {
                        target: Target::Named(one.name.clone()),
                        check: None,
                    });
                    continue;
                }
                compiler.can_be_name(&one.name)?;
                compiler.is_new_name(&one.name)?;
                let have = match (many, &item) {
                    (false, item) => item.clone(),
                    (true, Type::List(item)) if rest && at + 1 == names.len() => {
                        Type::List(item.clone())
                    }
                    (true, Type::List(item)) => (**item).clone(),
                    (true, Type::Any) => Type::Any,
                    (true, item) => {
                        let item = item.name();
                        return compiler.fail(format!(
                            "E1012: Type mismatch; expected list<any> but got {item}"
                        ));
                    }
                };
                let have = if let Type::Unknown = have {
                    Type::Any
                } else {
                    have
                };
                let kind = one.kind.clone().unwrap_or_else(|| have.clone());
                let check = match kind.takes(&have) {
                    Fit::No => return compiler.fail(super::expressions::mismatch(&kind, &have, 0)),
                    Fit::Yes => None,
                    Fit::Later => Some(Rc::new(kind.clone())),
                };
                // Only the loop itself gives it another value.
                let home = compiler.declare(&one.name, kind, Hold::Name, one.place);
                goals.push(Goal {
                    target: match home {
                        Home::Slot(at) => Target::Local(at),
                        Home::Cell(at) => Target::Cell(at),
                    },
                    check,
                });
            }
            let body = compiler.looped(&["endfor"])?;
            Ok(What::For(goals, many, value.code, body, usize::from(rest)))
        })
    }
    fn try_block(&mut self) -> Result<What> {
        self.ends()?;
        let ends: &[&str] = &["catch", "finally", "endtry"];
        let mut all = Try {
            body: self.commands(ends)?,
            catches: Vec::new(),
            last: None,
        };
        let mut always = false;
        loop {
            self.now = self.at.row;
            let row = self.row_of(self.now);
            let word = command_named(self.word_here());
            let count = word_length(self.rest());
            self.go(count);
            match word {
                Some("endtry") => {
                    if all.catches.is_empty() && all.last.is_none() {
                        return self.fail("E1032: Missing :catch or :finally");
                    }
                    self.ends()?;
                    return Ok(What::Try(Box::new(all)));
                }
                Some("finally") => {
                    if all.last.is_some() {
                        return self.fail("E607: Multiple :finally");
                    }
                    self.ends()?;
                    all.last = Some(self.commands(ends)?);
                }
                _ => {
                    if all.last.is_some() {
                        return self.fail("E604: :catch after :finally");
                    }
                    if always {
                        return self.fail("E1033: Catch unreachable after catch-all");
                    }
                    let pattern = self.catch_pattern()?;
                    always = pattern.is_none();
                    self.ends()?;
                    let body = self.commands(ends)?;
                    all.catches.push((row, pattern, body));
                }
            }
        }
    }
    /// The pattern of a :catch, if it has one.
    pub(super) fn catch_pattern(&mut self) -> Result<Option<Vec<u8>>> {
        self.blanks();
        if self.is_over() || self.starts(b"|") {
            return Ok(None);
        }
        let delimiter = self.rest()[0];
        let rest = &self.rest()[1..];
        let end = crate::pattern::end(rest, delimiter, true);
        if end >= rest.len() {
            return self.fail_here(match self.loose() {
                true => "E654: Missing delimiter after search pattern: ",
                false => "E1067: Separator mismatch: ",
            });
        }
        let pattern = rest[..end].to_vec();
        self.go(end + 2);
        Ok(Some(pattern).filter(|pattern| !pattern.is_empty()))
    }
    fn return_value(&mut self) -> Result<What> {
        self.blanks();
        let returns = self
            .makings
            .last()
            .and_then(|making| making.returns.clone());
        if self.is_over()
            || matches!(self.rest(), [b'|', next, ..] if *next != b'|')
            || self.rest() == b"|"
        {
            if returns
                .as_ref()
                .is_some_and(|kind| !matches!(kind, Type::Void | Type::Unknown))
                && !self.maker
            {
                return self.fail("E1003: Missing return value");
            }
            return Ok(What::Return(None));
        }
        let value = self.expression()?;
        if self.skips {
            return Ok(What::Nothing);
        }
        if self.maker && self.makings.len() == 1 {
            return self.fail("E1365: Cannot use a return type with the \"new\" method");
        }
        match returns {
            Some(Type::Void) => {
                self.fail("E1096: Returning a value in a function without a return type")
            }
            Some(kind) => {
                let code = self.wanted(value, &kind, 0)?;
                Ok(What::Return(Some(code)))
            }
            None => {
                if let Some(making) = self.makings.last_mut() {
                    making.found = making.found.common(&value.whole());
                }
                Ok(What::Return(Some(value.code)))
            }
        }
    }
    fn deferred(&mut self) -> Result<What> {
        if self.is_over() {
            return self.fail(match self.loose() {
                true => "E471: Argument required",
                false => "E107: Missing parentheses: ",
            });
        }
        if self.loose() {
            return self.fail("E193: defer not inside a function");
        }
        let at = self.at;
        let value = self.expression()?;
        Ok(match value.code {
            Expr::Call(def, given) => What::Defer(Expr::Function(def), given),
            Expr::Builtin(name, _, given) => {
                let callee = self
                    .editor
                    .callee(&[Value::Text(name.into())], false, self.out)?;
                What::Defer(Expr::Value(callee), given)
            }
            Expr::Length(one) => {
                let callee =
                    self.editor
                        .callee(&[Value::Text(b"len".to_vec())], false, self.out)?;
                What::Defer(Expr::Value(callee), vec![*one])
            }
            Expr::CallNamed(name, given) => What::Defer(Expr::Value(Value::Text(name)), given),
            Expr::CallValue(callee, given) => What::Defer(*callee, given),
            Expr::Method(object, at, given) => What::Defer(Expr::Bound(object, at), given),
            _ => {
                let shown = self.shown(at);
                return self.fail(format!("E107: Missing parentheses: {shown}"));
            }
        })
    }
    fn unlet(&mut self) -> Result<What> {
        let force = self.reads(b"!");
        let mut all = Vec::new();
        loop {
            self.blanks();
            if self.is_over() || self.starts(b"|") {
                break;
            }
            let count = self.name_length();
            let name = self.rest()[..count].to_vec();
            let alone = !matches!(self.rest().get(count), Some(b'[' | b'.'));
            if self.starts(b"$") {
                let count = 1 + word_length(&self.rest()[1..]);
                if count == 1 && !self.skips {
                    return self.fail_here("E475: Invalid argument: ");
                }
                let name = self.rest()[..count].to_vec();
                self.go(count);
                all.push((Target::Older(name), force));
                if !(self.is_over() || matches!(self.rest(), [b' ' | b'\t' | b'|', ..])) {
                    return self.fail_here("E488: Trailing characters: ");
                }
                continue;
            }
            if alone && !self.skips {
                let scoped = matches!(name.get(1), Some(b':'));
                if !scoped || name.starts_with(b"s:") {
                    let there = self.found(&name)?.is_some();
                    if there {
                        return self.fail(format!("E1081: Cannot unlet {}", shown(&name)));
                    }
                    if name.is_empty() {
                        return self.fail_here("E488: Trailing characters: ");
                    }
                    if force {
                        self.go(count);
                        continue;
                    }
                    return self.fail(format!("E1081: Cannot unlet {}", shown(&name)));
                }
                self.go(count);
                all.push((Target::Named(name), force));
                continue;
            }
            let (goal, _) = self.goal()?;
            all.push((goal.target, force));
        }
        if all.is_empty() && !self.skips && !force {
            return self.fail("E471: Argument required");
        }
        Ok(What::Unlet(all))
    }
    fn lock(&mut self, on: bool) -> Result<What> {
        let word: &[u8] = if on { b"lockvar" } else { b"unlockvar" };
        let locks = self.all_locks(on);
        locks.map_err(|error| self.editor.caught_error(error, word))
    }
    fn all_locks(&mut self, on: bool) -> Result<What> {
        let depth = self.locks();
        let mut all = Vec::new();
        loop {
            let what = self.one_lock(on, depth)?;
            all.push(Step { row: 0, what });
            let more = self.rest().first().is_some_and(is_blank);
            self.blanks();
            if !more || self.name_length() == 0 {
                break;
            }
        }
        self.ends()?;
        Ok(match all.pop() {
            Some(last) if all.is_empty() => last.what,
            last => {
                all.extend(last);
                What::Block(all)
            }
        })
    }
    /// How deep the values are locked.
    fn locks(&mut self) -> usize {
        let count = word_length(self.rest());
        self.go(count);
        let mut depth = if self.reads(b"!") { 100 } else { 2 };
        self.blanks();
        let digits = self
            .rest()
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits > 0 {
            depth = crate::value::number_of(&self.rest()[..digits]).clamp(0, 100) as usize;
            self.go(digits);
            self.blanks();
        }
        depth
    }
    fn one_lock(&mut self, on: bool, depth: usize) -> Result<What> {
        let count = self.name_length();
        let name = self.rest()[..count].to_vec();
        let alone = !matches!(self.rest().get(count), Some(b'[' | b'.'));
        let local = self
            .makings
            .iter()
            .any(|making| making.locals.iter().any(|local| local.name == name));
        if alone && local {
            return self.fail("E1178: Cannot lock or unlock a local variable");
        }
        if name.is_empty() {
            return self.fail("E471: Argument required");
        }
        if let Some(class) = self.class.clone().filter(|_| !self.makings.is_empty()) {
            let whose = shown(&class.name);
            if name == b"this" && self.rest().get(count) == Some(&b'.') {
                let whole = shown(&self.rest()[..dotted(self.rest())]);
                return self.fail(format!(
                    "E1391: Cannot (un)lock variable \"{whole}\" in class \"{whose}\""
                ));
            }
            if class.shared(&name).is_some() {
                let name = shown(&name);
                return self.fail(format!(
                    "E1392: Cannot (un)lock class variable \"{name}\" in class \"{whose}\""
                ));
            }
        }
        if alone {
            // Whether :const or :final keeps it is known now, and a lock when this runs.
            let (goal, _) = self.named_goal(&name)?;
            return Ok(What::Lock(goal, on, depth, name));
        }
        let (goal, _) = self.goal()?;
        if let Target::Shared(_) = goal.target {
            // Measured: one of another script is no variable for this.
            return self.fail("E715: Dictionary required");
        }
        Ok(What::Lock(goal, on, depth, name))
    }
    /// A function in this one that has a name.
    fn inner_def(&mut self) -> Result<What> {
        self.blanks();
        if self.starts(b"!") {
            return self.fail("E1117: Cannot use ! with nested :def");
        }
        let place = self.at;
        let count = self.name_length();
        let name = self.rest()[..count].to_vec();
        if name.starts_with(b"g:") {
            return self.inner_global(&name[2..], place);
        }
        if !name.first().is_some_and(u8::is_ascii_uppercase) && name.first() != Some(&b'_') {
            if name.is_empty() {
                return self.fail("E129: Function name required");
            }
            if name.get(1) == Some(&b':') {
                return self.fail_here("E1075: Namespace not supported: ");
            }
            return self.fail(format!(
                "E1267: Function name must start with a capital: {}",
                shown(&self.rest().to_vec())
            ));
        }
        let there = self.scope.find(&name).is_some()
            || self
                .makings
                .iter()
                .any(|making| making.locals.iter().any(|local| local.name == name));
        if there {
            return self.fail(format!("E1073: Name already defined: {}", shown(&name)));
        }
        let home = self.declare(&name, Type::function(), Hold::Name, place);
        let value = self.inner_function(count)?;
        if let Some(local) = self
            .makings
            .last_mut()
            .and_then(|making| making.locals.iter_mut().rfind(|local| local.name == name))
        {
            local.kind = value.kind.clone();
        }
        Ok(match home {
            Home::Slot(at) => What::Set(
                Goal {
                    target: Target::Local(at),
                    check: None,
                },
                value.code,
            ),
            Home::Cell(at) => What::Block(vec![
                // It can use itself, and so it is there before it has a value.
                Step {
                    row: 0,
                    what: What::Declare(at, Expr::Value(Value::Number(0))),
                },
                Step {
                    row: 0,
                    what: What::Set(
                        Goal {
                            target: Target::Cell(at),
                            check: None,
                        },
                        value.code,
                    ),
                },
            ]),
        })
    }
    fn inner_function(&mut self, count: usize) -> Result<Typed> {
        self.go(count);
        let start = self.at;
        if !self.starts(b"(") {
            if self.rest().trim_ascii_start().starts_with(b"(") {
                return self.fail_here("E1068: No white space allowed before '(': ");
            }
            return self.fail_here("E124: Missing '(': ");
        }
        self.go(1);
        let (taken, rest) = self.parameters(false)?;
        let gives = self.returned()?.unwrap_or(Type::Void);
        self.ends()?;
        let signature = Self::signature_of(&taken, rest, gives.clone());
        let body = self.at;
        let own = self.editor.name_lambda();
        self.inner(
            &own,
            start,
            (body, false),
            taken,
            signature,
            Some(gives),
            |compiler, returns_kind| {
                let steps = compiler.commands(&["enddef"])?;
                if returns_kind
                    .as_ref()
                    .is_some_and(|kind| !matches!(kind, Type::Void))
                    && !returns(&steps)
                {
                    return compiler.fail("E1027: Missing return statement");
                }
                let count = word_length(compiler.rest());
                compiler.go(count);
                compiler.blanks();
                if !compiler.is_over() && !compiler.starts(b"|") {
                    return compiler.fail_here("E1173: Text found after enddef: ");
                }
                Ok(steps)
            },
        )
    }
    /// :function in a function: its commands are of the older language. Without a scope, only
    /// this function sees its name.
    fn inner_older(&mut self) -> Result<What> {
        if self.reads(b"!") {
            return self.fail("E1117: Cannot use ! with nested :def");
        }
        self.blanks();
        let place = self.at;
        let count = self.name_length();
        let name = self.rest()[..count].to_vec();
        let mut text = [
            if name.get(1) == Some(&b':') {
                &b"function "[..]
            } else {
                b"function! s:"
            },
            self.rest(),
        ]
        .concat();
        let mut open = 1;
        let mut row = self.at.row;
        while open > 0 {
            row += 1;
            let line = self.lines.get(row).filter(|_| row <= self.last_row);
            let Some((_, line)) = line else {
                return self.fail("E126: Missing :endfunction");
            };
            text.push(b'\n');
            text.extend(line);
            let line = line.trim_ascii_start();
            let (word, tail) = line.split_at(word_length(line));
            match command_named(word) {
                Some("endfunction") => open -= 1,
                Some("function") if crate::functions::defines(tail) => open += 1,
                _ => {}
            }
        }
        let col = self.lines[row].1.len();
        let first = self.now;
        self.at = super::code::Place { row, col };
        let mut steps = vec![Step {
            row: self.row_of(first),
            what: What::Older(text),
        }];
        if name.get(1) != Some(&b':') && !self.skips {
            self.is_new_name(&name)?;
            let whole = format!("<SNR>{}_{}", self.scope.script, shown(&name));
            let whole = Typed::new(Expr::Value(Value::Text(whole.into())), Type::Text);
            let value = self.call_with(b"function", vec![whole])?;
            let what = self.declares(
                &name,
                Type::function(),
                Hold::Name,
                place,
                Some(value.code),
                Value::Number(0),
            )?;
            steps.push(Step { row: 0, what });
        }
        Ok(What::Block(steps))
    }
    /// A function that all scripts see, which this one makes when it runs.
    fn inner_global(&mut self, name: &[u8], place: super::code::Place) -> Result<What> {
        self.at = place;
        if name.first().is_some_and(u8::is_ascii_lowercase) && !name.contains(&b'#') {
            return self.fail_here("E1267: Function name must start with a capital: ");
        }
        let value = self.inner_function(name.len() + 2)?;
        Ok(What::Global(name.to_vec(), value.code))
    }

    /// A command of the editor. Its text goes on to the end of the line, or to a bar if it can
    /// have one after it.
    pub(super) fn plain_command(&mut self, start: super::code::Place) -> Result<What> {
        self.at = start;
        while self.reads(b":") {
            self.blanks();
        }
        let line = self.rest().to_vec();
        let bare = crate::unmodified(&line);
        let over =
            bare.is_empty() || bare[0] == b'#' && line[..line.len() - bare.len()].ends_with(b" ");
        if over
            && line.first().is_some_and(u8::is_ascii_alphabetic)
            && !line.starts_with(b"hid")
            && !self.skips
        {
            let text = shown(line[..line.len() - bare.len()].trim_ascii_end());
            return self.fail(format!("E1082: Command modifier without command: {text}"));
        }
        if let Some(rest) = self.modifiers(&line) {
            // A command of the script language comes after some modifiers.
            let count = line.len() - rest;
            // A colon before a range stays with it.
            let before = &line[..count];
            let end = before.iter().rposition(|b| *b != b':' && !is_blank(b));
            let end = end.map_or(0, |at| at + 1);
            let colon = before[end..].iter().position(|b| *b == b':');
            let count = colon.map_or(count, |at| end + at);
            self.go(count);
            let sign: &[u8] = if colon.is_some() { b":" } else { b"" };
            let mut steps = Vec::new();
            let from = self.at;
            // Some commands of a script act while they are read, and a function that comes now
            // is made here: those are in the sandbox too.
            let boxed = self.loose()
                && line[..count]
                    .split(|b| !b.is_ascii_alphabetic())
                    .any(|word| word.len() > 2 && b"sandbox".starts_with(word));
            let before = self.boxed;
            self.boxed |= boxed;
            self.editor.sandboxes += usize::from(boxed);
            let made = self.command(&mut steps);
            self.editor.sandboxes -= usize::from(boxed);
            self.boxed = before;
            if let Err(error) = made {
                let quiet = line[..count].contains(&b'!')
                    && line[..count].windows(3).any(|part| part == b"sil");
                if !quiet || !self.loose() || error == crate::script::THROWN {
                    return Err(error);
                }
                // The error is one of the command, and the script goes on after it.
                let detail = std::mem::take(&mut self.editor.detail);
                self.at = from;
                self.over_command();
                let code = Expr::Fail(error, detail);
                steps = vec![Step {
                    row: 0,
                    what: What::Do(code),
                }];
            }
            if !matches!(
                steps[..],
                [Step {
                    what: What::Command(_),
                    ..
                }]
            ) {
                return Ok(What::Under(line[..count].to_vec(), Rc::new(steps)));
            }
            let Some(Step {
                what: What::Command(mut parts),
                ..
            }) = steps.pop()
            else {
                return Ok(What::Nothing);
            };
            parts.insert(0, Part::Text([&line[..count], sign].concat()));
            return Ok(What::Command(parts));
        }
        let name: Vec<u8> = line
            .iter()
            .copied()
            .take_while(u8::is_ascii_alphanumeric)
            .collect();
        if matches!(
            &name[..],
            b"t" | b"k"
                | b"x"
                | b"xit"
                | b"xi"
                | b"append"
                | b"a"
                | b"ap"
                | b"app"
                | b"appe"
                | b"appen"
                | b"change"
                | b"c"
                | b"ch"
                | b"cha"
                | b"chan"
                | b"chang"
                | b"insert"
                | b"i"
                | b"in"
                | b"ins"
                | b"inse"
                | b"inser"
        ) {
            let shown = shown(&line);
            return self.fail(format!(
                "E1100: Command not supported in Vim9 script (missing :var?): {shown}"
            ));
        }
        if name.starts_with(b"scriptv") && b"scriptversion".starts_with(&name) {
            return self.fail("E1040: Cannot use :scriptversion after :vim9script");
        }
        if let Some(what) = self.redirection(&line)? {
            return Ok(what);
        }
        if line.get(name.len()) == Some(&b':')
            && matches!(
                crate::script::full_name(&line).as_slice(),
                b"global" | b"vglobal" | b"substitute"
            )
        {
            let shown = shown(&line[name.len()..]);
            return self.fail(format!("E1241: Separator not supported: {shown}"));
        }
        let known = line.first().is_none_or(|b| !b.is_ascii_alphabetic())
            || !crate::script::full_name(&line).is_empty()
            || self.editor.has_command(&name) > 0
            || super::late::has_command(&name);
        if !known {
            if self.skips {
                self.over_command();
                return Ok(What::Nothing);
            }
            return self.unknown_command(&shown(&line));
        }
        // The commands in braces after some go over lines.
        let more = matches!(
            crate::script::full_name(&line).as_slice(),
            b"command" | b"autocmd" | b"nnoremap" | b"nmap"
        ) || name.first().is_some_and(u8::is_ascii_uppercase);
        if more && line.trim_ascii_end().ends_with(b"{") {
            let mut text = line.clone();
            let mut row = self.at.row + 1;
            while let Some((_, line)) = self.lines.get(row).filter(|_| row <= self.last_row) {
                text.push(b'\n');
                text.extend(line);
                if line.trim_ascii() == b"}" {
                    self.at = super::code::Place {
                        row,
                        col: line.len(),
                    };
                    return Ok(What::Command(vec![Part::Text(text)]));
                }
                row += 1;
            }
            return self.fail("E1026: Missing }");
        }
        let detail = std::mem::take(&mut self.editor.detail);
        let next = self.editor.rest_of(&line).map(<[u8]>::len);
        self.editor.detail = detail;
        let count = next.map_or(line.len(), |next| line.len() - next - 1);
        self.go(count);
        if self.skips {
            return Ok(What::Nothing);
        }
        Ok(What::Command(self.filled_command(&line[..count])?))
    }
    /// :redir with a variable of this function, and the end of that.
    fn redirection(&mut self, line: &[u8]) -> Result<Option<What>> {
        if self.loose() || !starts_word(line, b"redir") {
            return Ok(None);
        }
        let rest = line[5..].trim_ascii_start();
        let Some(name) = rest.strip_prefix(b"=>") else {
            let ends = rest
                .get(..3)
                .is_some_and(|end| end.eq_ignore_ascii_case(b"end"));
            return Ok(match self.redirects.take().filter(|_| ends) {
                Some((goal, more)) => {
                    self.go(line.len() - rest.len() + 3);
                    self.ends()?;
                    Some(What::Redirect(Some((goal, more))))
                }
                None => None,
            });
        };
        let more = name.starts_with(b">");
        let name = name.strip_prefix(b">").unwrap_or(name).trim_ascii_start();
        self.go(line.len() - name.len());
        let (goal, _) = self.goal()?;
        self.ends()?;
        self.redirects = Some((goal, more));
        Ok(Some(What::Redirect(None)))
    }
    /// The text of a command, with the expressions in `=...` apart, which see the variables of
    /// this function.
    fn filled_command(&mut self, text: &[u8]) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        let mut from = 0;
        while let Some(at) = text[from..].windows(2).position(|part| part == b"`=") {
            let start = from + at + 2;
            let Some(end) = text[start..].iter().position(|&b| b == b'`') else {
                break;
            };
            if self.loose() {
                break;
            }
            parts.push(Part::Text(text[from..start - 2].to_vec()));
            let lines = Rc::new(vec![(
                self.number_at(self.now),
                text[start..start + end].to_vec(),
            )]);
            let back = (self.at, self.last_row);
            let lines = std::mem::replace(&mut self.lines, lines);
            (self.at, self.last_row) = Default::default();
            let value = self.expression();
            self.lines = lines;
            (self.at, self.last_row) = back;
            parts.push(Part::Value(value?.code));
            from = start + end + 1;
        }
        parts.push(Part::Text(text[from..].to_vec()));
        Ok(parts)
    }
    /// How much of a line is left after the modifiers in front of it, if there are any.
    fn modifiers(&self, line: &[u8]) -> Option<usize> {
        let rest = crate::unmodified(line);
        (rest.len() < line.len()
            && !rest.is_empty()
            && line.first().is_some_and(u8::is_ascii_alphanumeric))
        .then_some(rest.len())
    }
}
/// Whether a name is, or can start, a command of the editor.
fn more_command(name: &[u8]) -> bool {
    !crate::script::full_name(name).is_empty()
}
/// Whether something is called with what an option or the like has.
fn rest_is_call(rest: &[u8], name: usize) -> bool {
    rest.get(name..).is_some_and(|rest| rest.starts_with(b"->"))
}
