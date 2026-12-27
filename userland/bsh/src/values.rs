//! Values of JavaScript on a command line: `$name`, `${name}`, and an expression such as
//! `${pkg.name}`.
//!
//! A value is data. For a line that this shell runs it becomes words that nothing reads again. A
//! line for another shell gets it in a variable of its own, which that line names in quotes, so
//! that shell neither splits it nor takes it for a pattern or a command.
use crate::{
    library::elements,
    lines::{in_quotes, name_length},
    session::Shell,
    text::{from_js, shown, to_js, Bytes},
    words::{self, Part, Pipeline, Place, Seen, Word},
};
use bu_js::{Res, Value, Vm};

/// What a value is on a command line.
enum Words {
    One(Bytes),
    /// The elements of an array.
    List(Vec<Bytes>),
}
impl Words {
    /// All of it as one text.
    fn joined(self) -> Bytes {
        match self {
            Self::One(text) => text,
            Self::List(list) => list.join(&b' '),
        }
    }
}

/// A text for another shell, with the values that it names.
#[derive(Default)]
pub struct Filled {
    /// Commands that give the variables their values, to go before the text on its first line.
    pub before: Bytes,
    pub text: Bytes,
    /// The variables that have their names from JavaScript, and not from here.
    pub given: Vec<(Bytes, Bytes)>,
    count: usize,
}
impl Filled {
    pub fn script(&self) -> Bytes {
        [&self.before[..], &self.text].concat()
    }
    /// Keep a value, and give the text that stands for it.
    fn refer(&mut self, value: &[u8], quoted: bool) -> Bytes {
        let name = format!("_bsh{}", self.count);
        self.count += 1;
        self.set(name.as_bytes(), &in_quotes(value));
        match quoted {
            true => format!("${{{name}}}").into(),
            false => format!("\"${{{name}}}\"").into(),
        }
    }
    fn set(&mut self, name: &[u8], value: &[u8]) {
        self.before.extend([name, b"=", value, b"; "].concat());
    }
}

/// The one text that a value has. `what` names it in an error.
fn text_of(vm: &mut Vm, v: Value, what: &str) -> Res<Bytes> {
    let why = match v {
        Value::Undefined => "is undefined",
        Value::Null => "is null",
        Value::Sym(_) => "is a symbol",
        Value::Obj(_) if vm.is_callable(v) => "is a function",
        Value::Obj(_) if vm.is_list(v) => "is an array in an array",
        Value::Obj(_) if vm.is_promise(v).is_some() => "is a promise, which needs an await",
        Value::Obj(_) if vm.bytes_of(v).is_some() => "is an array of bytes",
        _ => {
            let text = from_js(&vm.to_str(v)?);
            match &text[..] {
                // An object that says no more than that it is one.
                own if v.is_object() && own.starts_with(b"[object ") => "is an object",
                own if own.contains(&0) => "has a NUL",
                _ => return Ok(text),
            }
        }
    };
    vm.type_error(format!("{what} {why}, and a command needs a text"))
}
fn words_of(vm: &mut Vm, v: Value, what: &str) -> Res<Words> {
    if !vm.is_list(v) {
        return text_of(vm, v, what).map(Words::One);
    }
    // To make a text of an element can run code.
    let handle = vm.keep(v);
    let result = elements(vm, v).and_then(|all| {
        let all = all.into_iter().enumerate();
        all.map(|(i, v)| text_of(vm, v, &format!("element {i} of {what}")))
            .collect()
    });
    vm.release(handle);
    result.map(Words::List)
}

fn is_number(text: &[u8]) -> bool {
    let digits = text.strip_prefix(b"-").unwrap_or(text);
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}
/// Whether `[[` compares what is at this place as numbers, which it computes as `$((` does.
fn is_compared(text: &[u8], place: &Place) -> bool {
    let signs = [&b"-eq"[..], b"-ne", b"-lt", b"-le", b"-gt", b"-ge"];
    let known = |word: Option<&[u8]>| word.is_some_and(|word| signs.contains(&word));
    let blank = |b: &u8| b.is_ascii_whitespace();
    text.windows(2).any(|two| two == b"[[")
        && (known(text[..place.at].split(blank).rev().nth(1))
            || known(text[place.end..].split(blank).nth(1)))
}

impl Shell {
    /// The value of a variable that a line or a script made. What the language and the shell
    /// give is none, except the arguments.
    pub fn own_variable(&self, vm: &mut Vm, name: &[u8]) -> Option<Value> {
        let text = std::str::from_utf8(name).ok()?;
        let value = vm.variable(text)?;
        let given = [&self.given, &self.language].map(|own| own.borrow());
        let known = given.iter().find_map(|own| own.get(text));
        (known.map(|own| vm.kept(own)) != Some(value)).then_some(value)
    }

    /// The length of the expression of JavaScript that a text after `${` starts with, up to its
    /// brace. An operator right after the name, as in `${name:-text}`, is one of sh.
    pub fn expression(&self, vm: &mut Vm, text: &[u8]) -> Option<usize> {
        let len = name_length(text);
        let (name, rest) = text.split_at(len);
        let fits = match rest.first()? {
            b'}' => !words::is_name(name),
            b'?' => rest.starts_with(b"?."),
            b => b".[(".contains(b) || b.is_ascii_whitespace(),
        };
        let begins = matches!(name, b"await" | b"new" | b"typeof");
        let known = std::str::from_utf8(name).ok();
        if len == 0 || !fits || !begins && known.and_then(|own| vm.variable(own)).is_none() {
            return None;
        }
        let mut ends = (len..text.len()).filter(|at| text[*at] == b'}').take(100);
        ends.find(|at| vm.check_line(expression(&text[..*at])).is_ok())
    }
    /// The same in a line for another shell, where a name that the line itself sets is of that
    /// shell, as in `a=(1 2); echo ${a[1]}`.
    pub fn expression_in(&self, vm: &mut Vm, line: &[u8], text: &[u8]) -> Option<usize> {
        let name = &text[..name_length(text)];
        self.expression(vm, text)
            .filter(|_| !words::sets(line, name))
    }
    fn compute(&self, vm: &mut Vm, source: &[u8]) -> Res<Words> {
        let v = self.evaluate(vm, "${}", expression(source), true)?;
        words_of(vm, v, &format!("${{{}}}", shown(source)))
    }

    /// Put the values into a pipeline that this shell runs.
    pub fn fill(&self, vm: &mut Vm, own: &mut Pipeline) -> Res<()> {
        for command in &mut own.commands {
            let files = command.redirects.iter_mut().map(|own| &mut own.to);
            for word in command.words.iter_mut().chain(files) {
                self.fill_word(vm, word)?;
            }
        }
        Ok(())
    }
    fn fill_word(&self, vm: &mut Vm, word: &mut Word) -> Res<()> {
        let alone = word.parts.len() == 1 && !word.quoted;
        for part in &mut word.parts {
            let value = match part {
                Part::Variable(name) => match self.own_variable(vm, name) {
                    Some(v) => words_of(vm, v, &format!("${}", shown(name)))?,
                    None => continue,
                },
                Part::Script(source) => self.compute(vm, source)?,
                _ => continue,
            };
            *part = Part::Values(match value {
                Words::List(list) if alone => list,
                value => vec![value.joined()],
            });
        }
        Ok(())
    }

    /// Put the values into a text that another shell runs.
    pub fn fill_sh(&self, vm: &mut Vm, text: &[u8]) -> Res<Filled> {
        let mut places = Vec::new();
        words::look(
            text,
            &mut |own| self.expression_in(vm, text, own),
            &mut places,
        );
        let mut filled = Filled::default();
        let mut done = 0;
        for place in &places {
            let (value, what) = match &place.seen {
                Seen::Name(name) if !words::sets(text, name) => {
                    let Some(v) = self.own_variable(vm, name) else {
                        continue;
                    };
                    let what = format!("${}", shown(name));
                    (words_of(vm, v, &what)?, what)
                }
                Seen::Script(source) => {
                    (self.compute(vm, source)?, format!("${{{}}}", shown(source)))
                }
                Seen::Name(name) | Seen::Operand(name) => {
                    self.lend(vm, text, name, place.computes, &mut filled)?;
                    continue;
                }
            };
            let before = &text[..place.at];
            let ends = |b: Option<&u8>, signs: &[u8]| b.is_none_or(|b| signs.contains(b));
            let alone = !place.quoted
                && ends(before.last(), b" \t\n;&|(<>")
                && ends(text.get(place.end), b" \t\n;&|)<>");
            let file = before.trim_ascii_end();
            let file = file.ends_with(b">") || file.ends_with(b"<");
            let file = file && !before.trim_ascii_end().ends_with(b"<<<");
            let own = match value {
                Words::List(list) if alone && file && list.len() != 1 => {
                    return vm.type_error(format!("a redirection names one file, and {what} more"));
                }
                Words::List(list) if alone => {
                    let all = list.iter().map(|own| filled.refer(own, false));
                    all.collect::<Vec<_>>().join(&b' ')
                }
                value => {
                    let value = value.joined();
                    if (place.computes || is_compared(text, place)) && !is_number(&value) {
                        return vm.type_error(format!(
                            "{what} is no whole number, and sh would compute it"
                        ));
                    }
                    filled.refer(&value, place.quoted)
                }
            };
            filled.text.extend(&text[done..place.at]);
            filled.text.extend(own);
            done = place.end;
        }
        filled.text.extend(&text[done..]);
        Ok(filled)
    }
    /// Give another shell a variable by its name in JavaScript, for its own operators.
    fn lend(
        &self,
        vm: &mut Vm,
        text: &[u8],
        name: &[u8],
        computes: bool,
        filled: &mut Filled,
    ) -> Res<()> {
        let Some(v) = self.own_variable(vm, name) else {
            return Ok(());
        };
        if filled.given.iter().any(|(own, _)| own == name) {
            return Ok(());
        }
        // The line gives it another value, so one that is no text does not matter.
        let sets = words::sets(text, name);
        if sets && (v.is_object() || v.is_nullish()) {
            return Ok(());
        }
        let what = format!("${}", shown(name));
        let value = match words_of(vm, v, &what)? {
            Words::One(text) if computes && !is_number(&text) => {
                if sets {
                    return Ok(());
                }
                return vm.type_error(format!(
                    "{what} is no whole number, and sh would compute it"
                ));
            }
            Words::One(text) => in_quotes(&text),
            Words::List(list) => {
                let all: Vec<_> = list.iter().map(|own| in_quotes(own)).collect();
                [b"(", &all.join(&b' ')[..], b")"].concat()
            }
        };
        filled.set(name, &value);
        filled.given.push((name.to_vec(), value));
        Ok(())
    }

    /// Give a variable of JavaScript another value.
    pub fn assign(&self, vm: &mut Vm, name: &[u8], value: &[u8]) -> Res<()> {
        let value = vm.text(to_js(value));
        let handle = vm.keep(value);
        let text = [b"(own => { ", name, b" = own })"].concat();
        let result = self
            .evaluate(vm, "read", to_js(&text), true)
            .and_then(|f| vm.call(f, Value::Undefined, &[value]));
        vm.release(handle);
        result.map(drop)
    }
}

/// An expression as a text of its own, which cannot be a statement.
fn expression(source: &[u8]) -> bu_js::JsStr {
    to_js(&[b"(", source, b"\n)"].concat())
}
