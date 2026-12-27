//! Values of JavaScript on a command line: `$name`, `${name}`, and an expression such as
//! `${pkg.name}`.
//!
//! A value is data. For a line that this shell runs it becomes words that nothing reads again. A
//! line for another shell gets it in a variable of its own, which that line names in quotes, so
//! that shell neither splits it nor takes it for a pattern or a command. The values come to that
//! shell through a pipe, because the arguments of a program are there for all users to see.
use crate::{
    library::elements,
    lines::{in_quotes, name_length},
    programs::Order,
    session::Shell,
    sh::{self, Reading, Seen, Use},
    text::{from_js, shown, to_js, Bytes},
    words::{self, Part, Pipeline, Word},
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

/// The descriptor from which another shell reads the values, before it runs anything else.
const VALUES: i32 = 8;

/// A text for another shell, with the values that it names.
#[derive(Default)]
pub struct Filled {
    pub text: Bytes,
    /// Commands that give the variables their values.
    before: Bytes,
    /// The variables that have their names from JavaScript, and not from here.
    given: Vec<(Bytes, Bytes)>,
    /// Those that the text itself gives a value.
    sets: Vec<Bytes>,
    count: usize,
}
impl Filled {
    /// What has to be on the first line of the script, before the text.
    pub fn start(&self) -> Bytes {
        if self.before.is_empty() {
            return Bytes::new();
        }
        // The last of the values says that all of them came.
        let fd = VALUES;
        format!("eval \"$(/bin/cat <&{fd})\"; : \"${{_bsh?has no values}}\"; exec {fd}<&-; ").into()
    }
    /// Let the shell that runs the script read the values.
    pub fn send(&mut self, order: &mut Order) {
        if !self.before.is_empty() {
            let text = [&std::mem::take(&mut self.before)[..], b"_bsh="].concat();
            order.values = Some((VALUES, text));
        }
    }
    /// Whether a variable has only the value that it had from JavaScript, which the text did not
    /// give it. `known` says whether the environment has the variable: without that, sh does not
    /// show one that it got here.
    pub fn is_only_lent(&self, name: &[u8], value: &[u8], known: bool) -> bool {
        let same = |(own, of): &(Bytes, Bytes)| own == name && *of == in_quotes(value);
        known && self.given.iter().any(same) && !self.sets.iter().any(|own| own == name)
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
        self.before.extend([name, b"=", value, b"\n"].concat());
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
/// Say why sh cannot have a value where it would do more with it than read it.
fn check(vm: &mut Vm, text: &[u8], used: Use, what: &str) -> Res<()> {
    let why = match used {
        Use::Number if !is_number(text) => "is no whole number, and sh would compute it",
        Use::Name if text.iter().any(|b| b"[($`".contains(b)) => {
            "is no name, and sh could run a command in it"
        }
        _ => return Ok(()),
    };
    vm.type_error(format!("{what} {why}"))
}
/// An expression with nothing in its quotes. One that can have a regular expression, a comment, or a
/// template stays as it is, because a quote in these may begin no text.
fn without_texts(source: &[u8]) -> Bytes {
    if source.iter().any(|b| b"/`".contains(b)) {
        return source.to_vec();
    }
    let mut out = Bytes::new();
    let mut quote = None;
    let mut all = source.iter();
    while let Some(b) = all.next() {
        match quote {
            Some(_) if *b == b'\\' => drop(all.next()),
            Some(own) if own != b => {}
            _ => {
                out.push(*b);
                quote = (quote.is_none() && b"'\"".contains(b)).then_some(b);
            }
        }
    }
    out
}
/// Whether an expression can do more than give a value: it calls something, waits, or changes a
/// variable.
fn acts(source: &[u8]) -> bool {
    let source = &without_texts(source)[..];
    let calls = source.iter().enumerate().any(|(at, b)| {
        let before = source[..at].trim_ascii_end().last();
        let value = |b: &u8| b.is_ascii_alphanumeric() || b"_$)].\"'`".contains(b) || *b >= 0x80;
        matches!(b, b'(' | b'`') && before.is_some_and(value)
    });
    let changes = (0..source.len()).any(|at| {
        let (before, rest) = (&source[..at], &source[at..]);
        let compares = before.last().is_some_and(|b| b"=!<>".contains(b));
        let shifts = [b"<<", b">>"].iter().any(|own| before.ends_with(*own));
        rest.starts_with(b"++")
            || rest.starts_with(b"--")
            || rest[0] == b'=' && (!compares || shifts) && !matches!(rest.get(1), Some(b'=' | b'>'))
    });
    let mut words = source.split(|b| !b.is_ascii_alphanumeric() && !b"_$".contains(b));
    calls || changes || words.any(|own| matches!(own, b"await" | b"new" | b"delete" | b"yield"))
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
    /// Read a text of another shell. A name that the text itself sets is of that shell, so it begins
    /// no expression of JavaScript, as in `a=(1 2); echo ${a[1]}`.
    fn read_text(&self, vm: &mut Vm, text: &[u8]) -> Reading {
        let mut own: Vec<Bytes> = Vec::new();
        loop {
            let mut script = |rest: &[u8]| {
                let name = &rest[..name_length(rest)];
                let known = own.iter().any(|own| own == name);
                (!known).then(|| self.expression(vm, rest)).flatten()
            };
            let found = sh::read(text, &mut script);
            // Without an expression, there can be more that the text sets.
            let taken = found.places.iter().filter_map(|place| match &place.seen {
                Seen::Script(source) => Some(&source[..name_length(source)]),
                _ => None,
            });
            let taken: Vec<_> = taken
                .filter(|name| found.sets.iter().any(|own| own == name))
                .map(<[u8]>::to_vec)
                .collect();
            if taken.is_empty() {
                return found;
            }
            own.extend(taken);
        }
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
        let Reading { places, sets } = self.read_text(vm, text);
        let mut filled = Filled::default();
        let mut done = 0;
        for place in &places {
            let (value, what) = match &place.seen {
                Seen::Name(name) if !sets.contains(name) => {
                    let Some(v) = self.own_variable(vm, name) else {
                        continue;
                    };
                    let what = format!("${}", shown(name));
                    (words_of(vm, v, &what)?, what)
                }
                Seen::Script(source) => {
                    let what = format!("${{{}}}", shown(source));
                    // The rest of the line may decide that it is not to run, or change what it sees.
                    if !place.first && acts(source) {
                        return vm.type_error(format!(
                            "{what} would run once, before the commands of this line: \
                             give its value to a variable first"
                        ));
                    }
                    (self.compute(vm, source)?, what)
                }
                Seen::Name(name) | Seen::Operand(name) => {
                    let same = |own: &&sh::Place| match &own.seen {
                        Seen::Name(own) | Seen::Operand(own) => own == name,
                        Seen::Script(_) => false,
                    };
                    let used = places.iter().filter(same).map(|own| own.used).max();
                    let used = used.unwrap_or(place.used);
                    self.lend(vm, name, used, sets.contains(name), &mut filled)?;
                    continue;
                }
            };
            let own = match value {
                Words::List(list) if place.file && list.len() != 1 => {
                    return vm.type_error(format!(
                        "a redirection names one file, and {what} has {}",
                        list.len()
                    ));
                }
                Words::List(list) if place.alone => {
                    for own in &list {
                        check(vm, own, place.used, &what)?;
                    }
                    let all = list.iter().map(|own| filled.refer(own, false));
                    all.collect::<Vec<_>>().join(&b' ')
                }
                value => {
                    let value = value.joined();
                    check(vm, &value, place.used, &what)?;
                    filled.refer(&value, place.quoted)
                }
            };
            filled.text.extend(&text[done..place.at]);
            filled.text.extend(own);
            done = place.end;
        }
        filled.text.extend(&text[done..]);
        filled.sets = sets;
        Ok(filled)
    }
    /// Give another shell a variable by its name in JavaScript, for its own operators. `sets` says
    /// whether the text gives it a value too.
    fn lend(
        &self,
        vm: &mut Vm,
        name: &[u8],
        used: Use,
        sets: bool,
        filled: &mut Filled,
    ) -> Res<()> {
        if filled.given.iter().any(|(own, _)| own == name) {
            return Ok(());
        }
        let Some(v) = self.own_variable(vm, name) else {
            return Ok(());
        };
        // The line gives it a value, and until then it has none in sh either.
        if sets && v.is_nullish() {
            return Ok(());
        }
        let what = format!("${}", shown(name));
        let value = words_of(vm, v, &what).and_then(|value| {
            let texts = match &value {
                Words::One(text) => std::slice::from_ref(text),
                Words::List(list) => list,
            };
            let mut texts = texts.iter();
            texts.try_for_each(|text| check(vm, text, used, &what))?;
            Ok(value)
        });
        let value = match value {
            // Whether the line gives it another value before it uses this one, only sh knows.
            Err(_) if sets => {
                return vm.type_error(format!(
                "this line sets {what}, and sh cannot have the value that it has in JavaScript: \
                     use another name in the line"
            ))
            }
            value => value?,
        };
        let value = match value {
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
        // The function must not have a variable of its own with that name.
        let own: &[u8] = if name == b"own" { b"text" } else { b"own" };
        let text = [b"(", own, b" => { ", name, b" = ", own, b" })"].concat();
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

#[cfg(test)]
mod tests {
    use super::acts;

    #[test]
    fn some_expressions_do_more_than_give_a_value() {
        for source in [
            "f()",
            "a.b (1)",
            "n++",
            "n = 1",
            "n >>= 1",
            "await a",
            "f`a`",
            "a[0](1)",
            "a['b'](1)",
            "/'/.test(f()) + \"'\"",
            "`'${f()}'`",
        ] {
            assert!(acts(source.as_bytes()), "{source}");
        }
        for source in [
            "a.b",
            "a[0]",
            "n + (1)",
            "n == 1",
            "n >= 1 && n !== 2",
            "typeof n",
            "a['--b']",
            r#"a["\"f()"]"#,
        ] {
            assert!(!acts(source.as_bytes()), "{source}");
        }
    }
}
