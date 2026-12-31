//! :disassemble: what a function of :def was made into, one step of it after the other, with the
//! lines of its text. Vim's reference manual, vim9.txt, :disassemble. The steps are those of
//! this editor, and so are their names.
use super::code::{Code, Def, Expr, State, Step, What};
use crate::{Editor, Result};
use std::io::Write;

/// How deep the parts of an expression are shown.
const DEPTH: usize = 40;

impl Editor {
    pub(super) fn disassemble(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        if name.is_empty() {
            return Err(self.blame(b"disassemble", crate::functions::ARGUMENT_REQUIRED));
        }
        let def = self.def_named(name, out)?;
        self.make_def(&def, out)?;
        let mut text = String::from_utf8_lossy(&def.name).into_owned();
        if let State::Made(code) = &*def.state.borrow() {
            write_code(&def, code, &mut text);
        }
        self.echo(text.as_bytes(), false, out)
    }
}

impl Def {
    /// How :function shows its first line: each parameter with its type, and what it returns.
    pub(crate) fn heading(&self) -> Vec<u8> {
        let signature = self.signature();
        let mut text = Vec::new();
        for row in self.head.row..=self.body.row {
            let Some((_, line)) = self.lines.get(row) else {
                break;
            };
            let line = match row == self.head.row {
                true => line.get(self.head.col..).unwrap_or_default(),
                false => line.trim_ascii_start(),
            };
            let line = match row == self.body.row {
                true => line,
                false => line.trim_ascii_end(),
            };
            if row > self.head.row && !text.ends_with(b"(") {
                text.push(b' ');
            }
            text.extend_from_slice(line);
        }
        let mut out = [b"def ", &self.name[..]].concat();
        let (mut depth, mut quote, mut param, mut starts) = (0, None, 0, false);
        let mut place = 0;
        while let Some(&byte) = text.get(place) {
            if starts && !matches!(byte, b' ' | b'.') {
                // A parameter that has no type of its own has that of its usual value.
                starts = false;
                let name = &text[place..];
                let count = super::text::word_length(name);
                let kind = signature.params.get(param);
                if let (true, Some(kind)) = (count > 0 && name.get(count) != Some(&b':'), kind) {
                    out.extend_from_slice(&name[..count]);
                    out.extend(format!(": {}", kind.name()).bytes());
                    place += count;
                    continue;
                }
            }
            place += 1;
            match (quote, byte) {
                (Some(end), _) => quote = (end != byte).then_some(end),
                (None, b'"' | b'\'') => quote = Some(byte),
                (None, b'(' | b'[' | b'{') => {
                    depth += 1;
                    starts = depth == 1;
                }
                (None, b')' | b']' | b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        out.push(byte);
                        break;
                    }
                }
                (None, b',') if depth == 1 => (param, starts) = (param + 1, true),
                _ => {}
            }
            out.push(byte);
        }
        if signature.returns != super::types::Type::Void {
            out.extend(format!(": {}", signature.returns.name()).bytes());
        }
        out
    }
    /// The lines of its text.
    pub(crate) fn text(&self) -> &[(usize, Vec<u8>)] {
        self.lines
            .get(self.body.row + 1..self.last)
            .unwrap_or_default()
    }
}

fn write_code(def: &Def, code: &Code, out: &mut String) {
    let mut writer = Writer {
        def,
        out,
        row: None,
    };
    for (at, usual) in &code.usual {
        writer.line(1, &format!("argument {at} without a value"));
        writer.expression(usual, 2);
    }
    writer.steps(&code.steps, 1);
}
struct Writer<'a> {
    def: &'a Def,
    out: &'a mut String,
    row: Option<u32>,
}
impl Writer<'_> {
    fn line(&mut self, depth: usize, text: &str) {
        self.out.push('\n');
        self.out.push_str(&"  ".repeat(depth.min(DEPTH)));
        self.out.push_str(text);
    }
    fn steps(&mut self, steps: &[Step], depth: usize) {
        for step in steps {
            if self.row != Some(step.row) {
                self.row = Some(step.row);
                let first = self.def.lines.first().map_or(0, |(row, _)| *row);
                let mut lines = self.def.lines.iter();
                let head = self
                    .def
                    .lines
                    .get(self.def.head.row)
                    .map_or(first, |(row, _)| *row);
                let line = lines.find(|(row, _)| *row == head + step.row as usize);
                if let Some((_, line)) = line {
                    let line = String::from_utf8_lossy(line.trim_ascii_start()).into_owned();
                    self.line(0, &line);
                }
            }
            self.step(&step.what, depth);
        }
    }
    fn step(&mut self, what: &What, depth: usize) {
        self.line(depth, &named(&format!("{what:?}")));
        let deeper = depth + 1;
        match what {
            What::Set(_, value) | What::Append(_, value) | What::Change(_, _, value) => {
                self.expression(value, deeper);
            }
            What::Declare(_, value)
            | What::Count(_, value)
            | What::Do(value)
            | What::Throw(value) => {
                self.expression(value, deeper);
            }
            What::Spread(_, _, value, _) | What::Return(Some(value)) | What::Global(_, value) => {
                self.expression(value, deeper);
            }
            What::Say(_, values) | What::Execute(values) => self.all(values, deeper),
            What::If(parts) => {
                for (condition, steps) in parts {
                    if let Some(condition) = condition {
                        self.expression(condition, deeper);
                    }
                    self.steps(steps, deeper);
                }
            }
            What::While(condition, steps) => {
                self.expression(condition, deeper);
                self.steps(steps, deeper);
            }
            What::For(_, _, items, steps, _) => {
                self.expression(items, deeper);
                self.steps(steps, deeper);
            }
            What::Block(steps) => self.steps(steps, deeper),
            What::Under(_, steps) => self.steps(steps, deeper),
            What::Try(parts) => {
                self.steps(&parts.body, deeper);
                for (_, _, steps) in &parts.catches {
                    self.line(depth, "Catch");
                    self.steps(steps, deeper);
                }
                if let Some(steps) = &parts.last {
                    self.line(depth, "Finally");
                    self.steps(steps, deeper);
                }
            }
            What::Defer(called, given) => {
                self.expression(called, deeper);
                self.all(given, deeper);
            }
            _ => {}
        }
    }
    fn all(&mut self, values: &[Expr], depth: usize) {
        for value in values {
            self.expression(value, depth);
        }
    }
    fn expression(&mut self, value: &Expr, depth: usize) {
        if depth > DEPTH {
            return;
        }
        let deeper = depth + 1;
        let shown = match value {
            Expr::Value(value) => {
                let mut text = Vec::new();
                if value.write(true, &mut Vec::new(), &mut text).is_err() {
                    text.extend(b"...");
                }
                format!("Value {}", String::from_utf8_lossy(&text))
            }
            Expr::Math(sign, _) | Expr::AnyMath(sign, _) => {
                format!("{} {}", named(&format!("{value:?}")), char::from(*sign))
            }
            Expr::Compare(order, _)
            | Expr::AnyCompare(order, ..)
            | Expr::TextCompare(order, ..) => {
                format!("{} {}", named(&format!("{value:?}")), order.sign())
            }
            Expr::Local(at) | Expr::Cell(at) | Expr::Outer(at) => {
                format!("{} {at}", named(&format!("{value:?}")))
            }
            Expr::Builtin(name, ..) => format!("Builtin {name}()"),
            Expr::Call(def, _) => format!("Call {}()", String::from_utf8_lossy(&def.name)),
            Expr::Check(_, kind, _) => format!("Check {}", kind.name()),
            other => named(&format!("{other:?}")),
        };
        self.line(depth, &shown);
        match value {
            Expr::Math(_, pair) | Expr::AnyMath(_, pair) => self.pair(pair, deeper),
            Expr::Compare(_, pair) | Expr::AnyCompare(_, _, pair) => self.pair(pair, deeper),
            Expr::TextCompare(_, _, pair) | Expr::And(pair) | Expr::Or(pair) => {
                self.pair(pair, deeper);
            }
            Expr::Falsy(pair) | Expr::Item(pair) => self.pair(pair, deeper),
            Expr::IsNull(_, one) | Expr::Not(one) | Expr::Minus(one) | Expr::Plus(one) => {
                self.expression(one, deeper);
            }
            Expr::Check(one, ..)
            | Expr::Marked(one, _)
            | Expr::Truth(one)
            | Expr::Text(one)
            | Expr::Length(one) => {
                self.expression(one, deeper);
            }
            Expr::Something(one) | Expr::Kept(one) | Expr::Member(one, _) => {
                self.expression(one, deeper);
            }
            Expr::Field(one, ..) | Expr::NamedField(one, _) | Expr::Bound(one, _) => {
                self.expression(one, deeper);
            }
            Expr::Either(three) => {
                self.expression(&three.0, deeper);
                self.expression(&three.1, deeper);
                self.expression(&three.2, deeper);
            }
            Expr::Join(all)
            | Expr::List(all, _)
            | Expr::Call(_, all)
            | Expr::Builtin(_, _, all) => {
                self.all(all, deeper);
            }
            Expr::CallNamed(_, all) | Expr::New(_, _, all) | Expr::Closure(_, all) => {
                self.all(all, deeper);
            }
            Expr::Dict(all, _) => {
                for pair in all {
                    self.pair(pair, deeper);
                }
            }
            Expr::Items(three) => {
                self.expression(&three.0, deeper);
                for part in [&three.1, &three.2].into_iter().flatten() {
                    self.expression(part, deeper);
                }
            }
            Expr::CallValue(one, all)
            | Expr::NamedMethod(one, _, all)
            | Expr::Fixed(_, one, all) => {
                self.expression(one, deeper);
                self.all(all, deeper);
            }
            Expr::Method(one, _, all) => {
                self.expression(one, deeper);
                self.all(all, deeper);
            }
            _ => {}
        }
    }
    fn pair(&mut self, pair: &(Expr, Expr), depth: usize) {
        self.expression(&pair.0, depth);
        self.expression(&pair.1, depth);
    }
}
/// The first word of a text that shows a value of an enumeration of this program.
fn named(text: &str) -> String {
    let end = text.find(|c: char| !c.is_ascii_alphanumeric());
    text[..end.unwrap_or(text.len())].to_owned()
}
