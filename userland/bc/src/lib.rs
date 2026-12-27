#![forbid(unsafe_code)]
mod math;
mod parser;
mod stack;
use bu_diag::Diagnostics;
use bu_num::Number as N;
use bu_opt::{Arg, Spec};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    reader::{Reader, Signals, Typed},
    settings::Settings,
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, Signal, SignalSet, SIGINT},
};
use parser::{Expr, Function, Step, Stmt};
use stack::Stack;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::{OsStr, OsString},
    hash::{BuildHasherDefault, Hasher},
    io::{self, BufRead, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    rc::Rc,
};
const DIM_MAX: i64 = 16_777_215;
const EXPONENT_MAX: u64 = 2_147_483_649;
/// What stops a statement. The message is empty, and says nothing, when `halt`
/// ends the run.
type Result<T> = std::result::Result<T, String>;
fn num(n: impl TryInto<u64>) -> N {
    n.try_into().ok().expect("a count").into()
}
/// The integer part of a number, or the nearest one that fits.
fn integer(n: &N) -> i64 {
    n.to_i64()
        .unwrap_or(if n.is_negative() { i64::MIN } else { i64::MAX })
}
fn arithmetic(e: bu_num::Error) -> String {
    match e {
        bu_num::Error::DivisionByZero => "Divide by zero".into(),
        bu_num::Error::NegativeRoot => "Square root of a negative number".into(),
        bu_num::Error::InvalidNumber => "Invalid number".into(),
        bu_num::Error::InvalidBase => "Invalid base".into(),
        _ => "Number out of range".into(),
    }
}
/// The hash of a name or of an index. Both come from the program that bc runs, which only
/// hurts itself with a bad choice, so a quick one will do.
#[derive(Default)]
struct Quick(u64);
impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b.into()))
    }
    fn write_i64(&mut self, n: i64) {
        self.write_u64(n as u64)
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}
type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;
type Array = Rc<RefCell<Map<i64, N>>>;
#[derive(Default)]
struct Scope {
    vars: Map<String, N>,
    arrays: Map<String, Array>,
}
enum Location<'a> {
    Scalar(usize, &'a str),
    Element(Array, i64, &'a str),
}
enum Value {
    Number(N),
    Array(Array),
}
enum Flow {
    Next,
    Break,
    Continue,
    Return(N),
    Halt,
}
#[derive(Default)]
struct Machine {
    scopes: Vec<Scope>,
    functions: HashMap<String, Rc<Function>>,
    voids: HashMap<String, bool>,
    /// See `parser::parse`.
    resumed: Option<isize>,
    scale: usize,
    ibase: u32,
    obase: u32,
    width: usize,
    column: usize,
    /// Whether standard output was looked at.
    ready: bool,
    address: usize,
    function: String,
    constants: math::Constants,
    unavailable: bool,
    call_base: Option<u32>,
    math: bool,
    strict: bool,
    warn: bool,
    halt: bool,
    failed: bool,
    stack: Stack,
    lexer: parser::Lexer,
    /// What was read for read() and is not used yet.
    answers: VecDeque<u8>,
    /// Whether the program comes from standard input, which is no terminal.
    piped: bool,
    /// How many times Ctrl-C has been answered, when it does not end the run.
    interrupts: Option<u32>,
    /// The editor of the lines that are typed.
    reader: Option<Reader>,
}
/// Whether Ctrl-C came since a count of it.
struct Interrupts(Cell<u32>);
impl Signals for Interrupts {
    fn interrupted(&self) -> bool {
        self.0.get() != caught(SIGINT)
    }
    fn clear(&self) {
        self.0.set(caught(SIGINT))
    }
    fn answer(&self) -> Option<&[u8]> {
        // What was typed so far stays in the line, as in the original.
        Some(b"^C\r\n(interrupt) use quit to exit.\r\n")
    }
}
/// Tab completes nothing.
struct Nothing;
impl Host for Nothing {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}
impl Machine {
    fn runtime(&self, kind: &str, message: &str) {
        bu_sys::eprintln!(
            "Runtime {kind} (func={}, adr={}): {message}",
            self.function,
            self.address
        );
    }
    /// Whether Ctrl-C came since it was last answered.
    fn interrupted(&self) -> bool {
        self.interrupts.is_some_and(|seen| seen != caught(SIGINT))
    }
    fn go_on(&self) -> Result<()> {
        if self.interrupted() {
            return Err(String::new());
        }
        Ok(())
    }
    fn answer(&mut self, text: &str) -> Result<()> {
        self.interrupts = Some(caught(SIGINT));
        self.column = 0;
        self.output(text.as_bytes())?;
        bu_sys::stdout().flush().map_err(|e| {
            self.write_failed(&e);
            String::new()
        })
    }
    /// Read a line of standard input, which read() may read from too.
    fn typed(&mut self, line: &mut Vec<u8>) -> io::Result<usize> {
        if let (Some(reader), Some(seen)) = (&mut self.reader, self.interrupts) {
            bu_sys::stdout().flush()?;
            let interrupts = Interrupts(Cell::new(seen));
            let typed = reader.read(b"", &mut Nothing, &interrupts)?;
            if interrupts.0.replace(caught(SIGINT)) != seen {
                self.column = 0;
            }
            self.interrupts = Some(interrupts.0.get());
            let Typed::Line(typed) = typed else {
                return Ok(0);
            };
            line.extend(typed);
            line.push(b'\n');
            return Ok(line.len());
        }
        let mut input = bu_sys::stdin()?;
        while self.interrupts.is_some() {
            match input.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    let _ = self.answer("\n(interrupt) use quit to exit.\n");
                }
                Err(e) => return Err(e),
                Ok(_) => break,
            }
        }
        input.read_until(b'\n', line)
    }
    /// One character for read(), or nothing at the end.
    fn answered(&mut self) -> io::Result<Option<u8>> {
        if self.answers.is_empty() {
            let mut input = bu_sys::stdin()?;
            let bytes = loop {
                match input.fill_buf() {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    result => break result?,
                }
            };
            // What came with an answer is for the next read(), not for the program. In
            // a pipe that holds the program itself, the line after the answer goes on.
            let count = if self.piped {
                bytes.len().min(1)
            } else {
                bytes.len()
            };
            self.answers.extend(&bytes[..count]);
            input.consume(count);
        }
        Ok(self.answers.pop_front())
    }
    /// read() takes one number, and the character that ends it.
    fn read(&mut self) -> Result<N> {
        let _ = bu_sys::stdout().flush();
        let mut next = || self.answered().map_err(|e| bu_diag::file_error(&e));
        let mut digits = String::new();
        while let Some(byte) = next()? {
            match byte {
                _ if byte.is_ascii_alphanumeric() => digits.push(byte.to_ascii_uppercase().into()),
                b'.' if !digits.contains('.') => digits.push('.'),
                b'-' | b'+' if digits.is_empty() => digits.push(byte.into()),
                b'\\' if next()? == Some(b'\n') => (),
                _ if byte.is_ascii_whitespace() && digits.is_empty() => (),
                _ => break,
            }
        }
        // After Ctrl-C the number ends the wait, and the statement with it.
        self.go_on()?;
        if !digits.contains(|c: char| c.is_ascii_alphanumeric()) {
            return Ok(N::default());
        }
        N::from_bc(&digits, self.ibase).map_err(arithmetic)
    }
    fn setting(&self, name: &str, n: &N, min: i64, max: i64) -> Result<i64> {
        let value = integer(n);
        let adjusted = value.clamp(min, max);
        if value != adjusted {
            let reason = if value < 0 {
                format!("negative {name}")
            } else if value < min {
                format!("{name} too small")
            } else {
                format!("{name} too large")
            };
            self.runtime("warning", &format!("{reason}, set to {adjusted}"));
        }
        Ok(adjusted)
    }
    fn array(&mut self, name: &str) -> Array {
        if let Some(a) = self.scopes.iter().rev().find_map(|s| s.arrays.get(name)) {
            return a.clone();
        }
        self.scopes[0]
            .arrays
            .entry(name.into())
            .or_default()
            .clone()
    }
    fn locate<'a>(&mut self, e: &'a Expr) -> Result<Location<'a>> {
        match e {
            Expr::Var(name) => Ok(Location::Scalar(
                self.scopes
                    .iter()
                    .rposition(|s| s.vars.contains_key(name))
                    .unwrap_or(0),
                name,
            )),
            Expr::Index(name, i) => {
                let index = integer(&self.eval(i)?);
                Ok(Location::Element(self.array(name), index, name))
            }
            _ => Err("invalid assignment".into()),
        }
    }
    fn element(index: i64, name: &str) -> Result<()> {
        if (0..=DIM_MAX).contains(&index) {
            Ok(())
        } else {
            Err(format!("Array {name} subscript out of bounds."))
        }
    }
    fn load(&self, l: &Location) -> Result<N> {
        Ok(match l {
            Location::Element(a, i, name) => {
                Self::element(*i, name)?;
                a.borrow().get(i).cloned().unwrap_or_default()
            }
            Location::Scalar(i, s) => match *s {
                "ibase" => num(self.ibase),
                "obase" => num(self.obase),
                "scale" => num(self.scale),
                s => self.scopes[*i].vars.get(s).cloned().unwrap_or_default(),
            },
        })
    }
    fn store(&mut self, l: Location, n: N) -> Result<()> {
        self.go_on()?;
        match l {
            Location::Element(a, i, name) => {
                Self::element(i, name)?;
                a.borrow_mut().insert(i, n);
            }
            Location::Scalar(i, s) => match s {
                "scale" => self.scale = self.setting("scale", &n, 0, i32::MAX.into())? as usize,
                "ibase" => {
                    self.ibase =
                        self.setting("ibase", &n, 2, if self.strict { 16 } else { 36 })? as u32
                }
                "obase" => self.obase = self.setting("obase", &n, 2, i32::MAX.into())? as u32,
                _ => {
                    let vars = &mut self.scopes[i].vars;
                    match vars.get_mut(s) {
                        Some(old) => *old = n,
                        None => {
                            vars.insert(s.into(), n);
                        }
                    }
                }
            },
        }
        Ok(())
    }
    fn binary(&self, op: &str, x: N, y: N) -> Result<N> {
        Ok(match op {
            "+" => x.add(&y),
            "-" => x.sub(&y),
            "*" => x.mul(&y, self.scale),
            "/" => x.div(&y, self.scale).map_err(arithmetic)?,
            "%" if y.is_zero() => return Err("Modulo by zero".into()),
            "%" => x.rem(&y, self.scale).map_err(arithmetic)?,
            "^" => {
                if y.scale() > 0 {
                    self.runtime("warning", "non-zero scale in exponent");
                }
                let exponent = integer(&y);
                if exponent.unsigned_abs() > EXPONENT_MAX {
                    return Err("exponent too large in raise".into());
                }
                if exponent < 0 && x.is_zero() {
                    return Err("divide by zero".into());
                }
                x.pow(exponent, self.scale).map_err(arithmetic)?
            }
            _ => num(u8::from(match op {
                "==" => x == y,
                "!=" => x != y,
                "<" => x < y,
                ">" => x > y,
                "<=" => x <= y,
                ">=" => x >= y,
                _ => return Err("invalid operator".into()),
            })),
        })
    }
    fn eval(&mut self, e: &Expr) -> Result<N> {
        if self.stack.full() {
            return Err("Function calls nest too deeply".into());
        }
        match e {
            Expr::Literal(s, known) => {
                // Diagnostics name the offset in the program's code.
                self.address += parser::constant_size(s);
                let base = self.call_base.unwrap_or(self.ibase);
                if let Some((_, n)) = known.borrow().as_ref().filter(|(b, _)| *b == base) {
                    return Ok(n.clone());
                }
                let n = N::from_bc(s, base).map_err(arithmetic)?;
                known.replace(Some((base, n.clone())));
                Ok(n)
            }
            Expr::Group(inner) => self.eval(inner),
            Expr::Var(name) if !matches!(name.as_str(), "ibase" | "obase" | "scale") => {
                self.address += 2;
                let value = self.scopes.iter().rev().find_map(|s| s.vars.get(name));
                Ok(value.cloned().unwrap_or_default())
            }
            Expr::Var(_) | Expr::Index(..) => {
                let l = self.locate(e)?;
                self.address += 2;
                self.load(&l)
            }
            Expr::Unary(op, arg, post) => match op.as_str() {
                "-" => {
                    let n = self.eval(arg)?;
                    self.address += 1;
                    Ok(N::default().sub(&n))
                }
                "!" => {
                    let n = self.eval(arg)?;
                    self.address += 1;
                    Ok(num(u8::from(n.is_zero())))
                }
                _ => {
                    let l = self.locate(arg)?;
                    // An element's index is copied for the load and the store.
                    let element = matches!(l, Location::Element(..));
                    self.address += if element { 3 } else { 2 };
                    let x = self.load(&l)?;
                    self.address += 2 + usize::from(element && *post);
                    let y = if op == "++" {
                        x.add(&num(1))
                    } else {
                        x.sub(&num(1))
                    };
                    self.store(l, y.clone())?;
                    Ok(if *post { x } else { y })
                }
            },
            Expr::Binary(op, a, b) if parser::assignment(op) => {
                let l = self.locate(a)?;
                let v = if op == "=" {
                    self.eval(b)?
                } else {
                    self.address += if matches!(l, Location::Element(..)) {
                        3
                    } else {
                        2
                    };
                    let x = self.load(&l)?;
                    let y = self.eval(b)?;
                    self.address += 1;
                    self.binary(&op[..1], x, y)?
                };
                self.address += 2;
                self.store(l, v.clone())?;
                Ok(v)
            }
            Expr::Binary(op, a, b) if matches!(op.as_str(), "&&" | "||") => {
                let x = !self.eval(a)?.is_zero();
                let or = op == "||";
                if x == or {
                    self.address += 11 + parser::size(b);
                    return Ok(num(u8::from(or)));
                }
                // The branches around the second operand take 11 bytes.
                let before = if or { 3 } else { 5 };
                self.address += before;
                let y = !self.eval(b)?.is_zero();
                self.address += 11 - before;
                Ok(num(u8::from(y)))
            }
            Expr::Binary(op, a, b) => {
                let x = self.eval(a)?;
                let y = self.eval(b)?;
                self.address += 1;
                self.binary(op, x, y)
            }
            Expr::Call(name, args) => self.call(name, args),
            _ => Err("expected a number".into()),
        }
    }
    /// Check a call's arguments against the names and kinds of the parameters.
    fn matching(&mut self, params: &[(&str, bool)], args: &[Expr]) -> Result<()> {
        let wrong = || Err("Parameter number mismatch".into());
        for (i, arg) in args.iter().rev().enumerate() {
            self.address += 1;
            let Some((name, array)) = params.len().checked_sub(i + 1).map(|i| params[i]) else {
                return wrong();
            };
            if array != matches!(arg, Expr::Array(_)) {
                self.runtime(
                    "error",
                    &if array {
                        format!("Parameter type mismatch parameter {name}.")
                    } else {
                        // The reference has no name to give here.
                        "Parameter type mismatch, parameter (null).".into()
                    },
                );
                self.address += 1;
                return wrong();
            }
        }
        self.address += 1;
        if params.len() == args.len() {
            Ok(())
        } else {
            wrong()
        }
    }
    fn call(&mut self, name: &str, args: &[Expr]) -> Result<N> {
        if let Some(f) = self.functions.get(name).cloned() {
            let mut values = vec![];
            for arg in args {
                values.push(match arg {
                    Expr::Array(s) => {
                        self.address += 3;
                        Value::Array(self.array(s))
                    }
                    e => Value::Number(self.eval(e)?),
                });
            }
            self.address += 2;
            // Arguments are matched from the last to the first.
            let kinds: Vec<_> = f
                .params
                .iter()
                .map(|p| (p.name.as_str(), p.array))
                .collect();
            self.matching(&kinds, args)?;
            let mut frame = Scope::default();
            for (p, value) in f.params.iter().zip(values) {
                match value {
                    Value::Array(a) => {
                        frame.arrays.insert(
                            p.name.clone(),
                            if p.reference {
                                a
                            } else {
                                Rc::new(RefCell::new(a.borrow().clone()))
                            },
                        );
                    }
                    Value::Number(n) => {
                        frame.vars.insert(p.name.clone(), n);
                    }
                }
            }
            for p in &f.locals {
                if p.array {
                    frame.arrays.insert(p.name.clone(), Array::default());
                } else {
                    frame.vars.insert(p.name.clone(), N::default());
                }
            }
            self.go_on()?;
            self.scopes.push(frame);
            let base = self.call_base.replace(self.ibase);
            let caller = std::mem::replace(&mut self.function, name.into());
            let after = self.address;
            let flow = self.list(&f.body);
            if flow.is_ok() {
                self.function = caller;
                self.address = after;
            }
            self.call_base = base;
            self.scopes.pop();
            return match flow? {
                Flow::Return(v) => Ok(v),
                Flow::Halt => {
                    self.halt = true;
                    Err(String::new())
                }
                _ => Ok(N::default()),
            };
        }
        let mut v = vec![];
        for arg in args {
            v.push(match arg {
                Expr::Array(_) => {
                    self.address += 3;
                    N::default()
                }
                e => self.eval(e)?,
            });
        }
        self.address += 2;
        match (name, v.as_slice()) {
            ("random", []) => {
                use std::hash::{BuildHasher, RandomState};
                Ok(num(RandomState::new().hash_one(()) & 0x7fff_ffff))
            }
            ("read", []) => self.read(),
            ("length", [x]) => Ok(num(x
                .to_string()
                .bytes()
                .filter(u8::is_ascii_digit)
                .count()
                .max(x.scale()))),
            ("scale", [x]) => Ok(num(x.scale())),
            ("sqrt", [x]) => x.sqrt(self.scale).map_err(arithmetic),
            ("s" | "c" | "a" | "l" | "e" | "j", _) if self.math => {
                let kinds = [("x", false); 2];
                self.matching(&kinds[..1 + usize::from(name == "j")], args)?;
                math::evaluate(name, &v, self.scale, &mut self.constants)
            }
            _ => Err(format!("Function {name} not defined.")),
        }
    }
    /// Write a number, and what follows it.
    fn display(&mut self, n: N, end: &[u8]) -> Result<()> {
        self.go_on()?;
        let mut raw = n.bc(self.obase, 0).map_err(arithmetic)?.into_bytes();
        raw.extend_from_slice(end);
        self.scopes[0].vars.insert("last".into(), n);
        self.fold(&raw)
    }
    fn text(&mut self, s: &str) -> Result<()> {
        let bytes: Vec<_> = s.chars().map(|c| c as u8).collect();
        self.fold(&bytes)
    }
    /// Write numbers and strings in lines of the width that BC_LINE_LENGTH asks for.
    fn fold(&mut self, bytes: &[u8]) -> Result<()> {
        let width = match self.width {
            0 => usize::MAX,
            1 | 2 => 68,
            v => v - 2,
        };
        let mut out = Vec::with_capacity(bytes.len());
        for &b in bytes {
            if b == b'\n' {
                self.column = 0;
            } else {
                if self.column >= width {
                    out.extend(b"\\\n");
                    self.column = 0;
                }
                self.column += 1;
            }
            out.push(b);
        }
        self.output(&out)
    }
    /// A failed write ends the run.
    fn output(&mut self, bytes: &[u8]) -> Result<()> {
        // Std's handle hides that the descriptor is closed.
        let ready = if self.ready {
            Ok(())
        } else {
            bu_sys::stdout_ready()
        };
        self.ready = true;
        ready
            .and_then(|()| bu_sys::stdout().write_all(bytes))
            .map_err(|e| {
                self.write_failed(&e);
                String::new()
            })
    }
    fn write_failed(&mut self, error: &io::Error) {
        // The reference names dc, which shares its output code.
        bu_sys::eprintln!(
            "dc: could not write output file: {}",
            bu_diag::file_error(error)
        );
        self.failed = true;
        self.halt = true;
    }
    fn list(&mut self, body: &[Step]) -> Result<Flow> {
        for stmt in body {
            let flow = self.execute(stmt)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }
    fn execute(&mut self, step: &Step) -> Result<Flow> {
        self.address = step.at;
        match &step.stmt {
            Stmt::Block(v) => return self.list(v),
            Stmt::If(cond, body, alt) => {
                if !self.eval(cond)?.is_zero() {
                    return self.execute(body);
                }
                if let Some(other) = alt {
                    return self.execute(other);
                }
            }
            Stmt::Loop(start, cond, step, body) => {
                if let Some(e) = start {
                    self.eval(e)?;
                }
                loop {
                    self.go_on()?;
                    if let Some((at, e)) = cond {
                        self.address = *at;
                        if self.eval(e)?.is_zero() {
                            break;
                        }
                    }
                    match self.execute(body)? {
                        Flow::Break => break,
                        Flow::Next | Flow::Continue => (),
                        other => return Ok(other),
                    }
                    if let Some((at, e)) = step {
                        self.address = *at;
                        self.eval(e)?;
                    }
                }
            }
            Stmt::Define(name, f, _) => {
                self.functions.insert(name.clone(), f.clone());
            }
            Stmt::Return(v) => {
                return Ok(Flow::Return(match v {
                    Some(e) => self.eval(e)?,
                    None => N::default(),
                }))
            }
            Stmt::Command(cmd) => match cmd.as_str() {
                "break" => return Ok(Flow::Break),
                "continue" => return Ok(Flow::Continue),
                "halt" | "quit" => return Ok(Flow::Halt),
                "limits" => self.text(&format!(
                    "BC_BASE_MAX     = 2147483647\n\
BC_DIM_MAX      = {DIM_MAX}\n\
BC_SCALE_MAX    = 2147483647\n\
BC_STRING_MAX   = 2147483647\n\
MAX Exponent    = 9223372036854775807\n\
Number of vars  = 32767\n"
                ))?,
                "warranty" => self.text("Wonderland bc is supplied without warranty.\n")?,
                _ => unreachable!(),
            },
            Stmt::Print(items) => {
                for e in items {
                    if let Expr::Text(s) = e {
                        self.address += parser::size(e);
                        self.text(&escaped(s))?
                    } else {
                        let n = self.eval(e)?;
                        self.address += 1;
                        self.display(n, b"")?
                    }
                }
                // A question may wait for its answer.
                if self.column != 0 {
                    bu_sys::stdout().flush().map_err(|e| {
                        self.write_failed(&e);
                        String::new()
                    })?;
                }
            }
            Stmt::Text(s) => self.text(s)?,
            Stmt::Eval(e, shown) => {
                let n = self.eval(e)?;
                if *shown {
                    self.display(n, b"\n")?
                }
            }
        }
        Ok(Flow::Next)
    }
    fn report(label: &OsStr, row: usize, msg: &str) {
        let mut err = io::stderr().lock();
        let _ = err.write_all(if label == "-" {
            b"(standard_in)"
        } else {
            label.as_bytes()
        });
        let _ = writeln!(err, " {row}: {msg}");
    }
    /// Run a file's statements. The files and then standard input are one
    /// program, so that statements may begin in one and end in the next. True
    /// means that the run is over.
    fn file(&mut self, path: &OsStr) -> Result<bool> {
        let unreadable = |machine: &mut Self, row| {
            Self::report(path, row, "read() in flex scanner failed");
            machine.unavailable = true;
            Ok(true)
        };
        // Standard input has none, so that read() can lock it.
        let mut f = None;
        self.piped = path == "-" && !bu_sys::isatty_fd(0);
        let open = if path == "-" {
            bu_sys::stdin().map(drop)
        } else {
            bu_io::input(path).map(|file| f = Some(file))
        };
        if open.is_err() {
            if path == "-" {
                return unreadable(self, 1);
            }
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"File ");
            let _ = err.write_all(path.as_bytes());
            let _ = writeln!(err, " is unavailable.");
            self.unavailable = true;
            return Ok(true);
        };
        let mut line = Vec::new();
        let mut number = 0;
        loop {
            line.clear();
            let read = match &mut f {
                Some(f) => f.read_until(b'\n', &mut line),
                None => self.typed(&mut line),
            };
            let Ok(count) = read else {
                return unreadable(self, number + 1);
            };
            if count == 0 {
                // A quote that nothing closes is no token. Read what follows
                // it again.
                let Some((row, rest)) = self.lexer.string.take() else {
                    break;
                };
                self.lexer
                    .illegal
                    .push((row, b'"', self.lexer.tokens.len()));
                number = row - 1;
                f = Some(Box::new(io::Cursor::new(
                    rest.chars().map(|c| c as u8).collect::<Vec<_>>(),
                )));
                continue;
            }
            number += 1;
            if self.lexer.line(&line, number, self.strict) {
                // A definition ends at its closing brace. Other statements
                // need the end of a line, which the next file may hold.
                let ends = line.ends_with(b"\n");
                if (ends || self.definition()) && self.transaction(path, number + 1)? {
                    return Ok(true);
                }
            }
        }
        if std::mem::take(&mut self.lexer.comment) {
            bu_sys::eprintln!("EOF encountered in a comment.");
        }
        Ok(false)
    }
    fn definition(&self) -> bool {
        matches!(&self.lexer.tokens[..], [first, .., last] if first == "define" && last == "}")
    }
    /// Run the statements read so far, whose end counts for line `end`.
    fn transaction(&mut self, path: &OsStr, end: usize) -> Result<bool> {
        let lexer = std::mem::take(&mut self.lexer);
        let mut illegal = lexer.illegal.iter().peekable();
        // Those among the first `count` tokens and up to the next.
        let mut illegals = |count| {
            while let Some(&(row, b, _)) = illegal.next_if(|(.., at)| *at <= count) {
                let shown = match b {
                    0..=31 => format!("^{}", char::from(b + 64)),
                    32..=126 => char::from(b).into(),
                    _ => format!("\\{b:03o}"),
                };
                Self::report(path, row, &format!("illegal character: {shown}"));
            }
        };
        if lexer.tokens.iter().any(|s| s == "quit") {
            illegals(usize::MAX);
            return Ok(true);
        }
        let resumed = &mut self.resumed;
        let (notes, body) = parser::parse(&lexer, end, &mut self.voids, self.stack, resumed);
        let wrong: Vec<_> = notes
            .iter()
            .map(|note| self.strict || !note.extension)
            .collect();
        let mut stop = !lexer.illegal.is_empty();
        for note in notes {
            let message = note.message;
            illegals(note.at);
            if !note.extension {
                stop = true;
                Self::report(path, note.row, &message);
            } else if self.strict {
                stop = true;
                Self::report(path, note.row, &format!("Error: {message}"));
            } else if self.warn {
                Self::report(path, note.row, &format!("(Warning) {message}"));
            }
        }
        illegals(usize::MAX);
        // Nothing after statements that nest too deeply is read.
        let Some(body) = body else {
            return Ok(true);
        };
        if stop {
            // An error elsewhere on the line leaves a definition as it is. One
            // before its body keeps the body that the function had, and one in
            // its body forgets the function.
            for step in &body {
                if let Stmt::Define(name, _, parts) = &step.stmt {
                    let [header, body] = parts
                        .each_ref()
                        .map(|part| part.broken || wrong[part.notes.clone()].contains(&true));
                    if !header && body {
                        self.functions.remove(name);
                    } else if !header {
                        self.execute(step)?;
                    }
                }
            }
            return Ok(false);
        }
        self.address = 0;
        self.function = "(main)".into();
        match self.list(&body) {
            Ok(Flow::Halt) => return Ok(true),
            Err(_) if self.halt => return Ok(true),
            Err(_) if self.interrupted() => self.answer("\ninterrupted execution.\n")?,
            Err(msg) => self.runtime("error", &msg),
            _ => (),
        }
        Ok(false)
    }
    /// Report what is left when the program ends within a line or a statement.
    fn unfinished(&mut self) {
        if self.lexer.tokens.is_empty() && self.lexer.illegal.is_empty() {
            return;
        }
        let tokens = self.lexer.tokens.len();
        self.lexer.tokens.push(String::new());
        self.lexer.rows.push(1);
        // The empty token fits nowhere, so nothing runs.
        if tokens == 0 {
            self.lexer.tokens.clear();
            self.lexer.rows.clear();
        }
        let _ = self.transaction("-".as_ref(), 1);
    }
}
fn escaped(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match it.next() {
            Some('a') => '\x07',
            Some('b') => '\x08',
            Some('f') => '\x0c',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('q') => '"',
            Some('t') => '\t',
            Some('\\') => '\\',
            _ => continue,
        })
    }
    out
}
fn run(argv: &[OsString], stack: Stack) -> Result<ExitCode> {
    let d = Diagnostics("bc");
    let mut args: Vec<std::ffi::OsString> = std::env::var_os("BC_ENV_ARGS")
        .unwrap_or_default()
        .as_bytes()
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty())
        .map(|s| OsStr::from_bytes(s).to_owned())
        .collect();
    args.extend(argv.iter().skip(1).cloned());
    let table = [
        ("help", 'h'),
        ("version", 'v'),
        ("interactive", 'i'),
        ("mathlib", 'l'),
        ("quiet", 'q'),
        ("standard", 's'),
        ("warn", 'w'),
    ]
    .map(|(s, c)| Spec::new(s, Some(c), Arg::Flag));
    let opts = match bu_opt::getopt_native(&table, &args) {
        Ok(opts) => opts,
        Err(message) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"bc: ");
            let _ = err.write_all(message.as_bytes());
            let _ = writeln!(err);
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut m = Machine {
        ibase: 10,
        obase: 10,
        scopes: vec![Scope::default()],
        strict: std::env::var_os("POSIXLY_CORRECT").is_some(),
        width: std::env::var_os("BC_LINE_LENGTH").map_or(70, |s| {
            let bytes = s.as_bytes().trim_ascii_start();
            if bytes.starts_with(b"-") {
                return 70;
            }
            // What is no number counts as 0, for lines without an end.
            let n = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            let digits = std::str::from_utf8(&bytes[..n]).unwrap_or_default();
            digits.parse().unwrap_or(0)
        }),
        stack,
        ..Default::default()
    };
    let terminal = bu_sys::isatty_fd(0) && bu_sys::isatty_fd(1);
    let mut interactive = terminal;
    let mut quiet = false;
    for o in opts.options {
        match o.name {
            "help" => return Ok(d.help(HELP, 0)),
            "version" => return Ok(d.version(env!("CARGO_PKG_VERSION"), 0)),
            "mathlib" => {
                m.math = true;
                m.scale = 20
            }
            "interactive" => interactive = true,
            "quiet" => quiet = true,
            "warn" => m.warn = true,
            "standard" => m.strict = true,
            _ => unreachable!(),
        }
    }
    if interactive && !quiet {
        let _ = writeln!(
            io::stdout(),
            "{}",
            bu_diag::version_line("bc", env!("CARGO_PKG_VERSION"))
        );
    }
    if terminal {
        sigaction(SIGINT, Some(&Sigaction::counted()), None)
            .map_err(|e| bu_diag::file_error(&e))?;
        m.interrupts = Some(caught(SIGINT));
        let mut reader = Reader::default();
        let messages = reader.configure("bc");
        let _ = io::stderr().write_all(&messages);
        m.reader = Some(reader);
    }
    let mut over = false;
    for path in opts.operands {
        over = m.file(path)?;
        if over {
            break;
        }
    }
    if !over && !m.file("-".as_ref())? {
        m.unfinished();
    }
    if !m.failed {
        if let Err(e) = bu_sys::stdout().flush() {
            m.write_failed(&e);
        }
    }
    Ok(u8::from(m.unavailable || m.failed).into())
}
const HELP: &str = "Usage: bc [OPTIONS] [FILE]...
Evaluate calculator statements in each file and then on standard input.
  -l, --mathlib      enable s c a l e j and start at scale 20
  -q, --quiet        omit the greeting
  -s, --standard     require POSIX syntax
  -w, --warn         flag extensions
  -i, --interactive  show the greeting on a pipe
";
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let argv: Vec<_> = argv.collect();
    // Ctrl-C has to reach the thread that reads, which must be told of it.
    let mut keys = SignalSet::default();
    keys.insert(Signal::INT);
    let before = keys.block();
    stack::with(stack::LARGE, |stack| {
        if let Ok(before) = &before {
            before.restore().map_err(|e| bu_diag::file_error(&e))?;
        }
        let _keeper = bu_sys::heap::keep();
        run(&argv, stack)
    })
    .unwrap_or_else(|e| Diagnostics("bc").error(e, 1))
}
