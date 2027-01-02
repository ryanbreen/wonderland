#![forbid(unsafe_code)]
mod math;
mod names;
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
use names::{Memory, Name, Names};
use parser::{Expr, Function, Op, Step, Stmt};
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
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into())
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
enum Location {
    Scalar(usize, Name),
    Element(Array, i64, Name),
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
    names: Names,
    memory: Memory,
    functions: Map<Name, Rc<Function>>,
    voids: Map<Name, bool>,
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
    /// The function that runs, if one does.
    function: Option<Name>,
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
        let function = self.function.map_or("(main)", |name| self.names.text(name));
        bu_sys::eprintln!(
            "Runtime {kind} (func={function}, adr={}): {message}",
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
    fn array(&mut self, name: Name) -> Array {
        let depth = self.memory.arrays.depth(name);
        self.memory.arrays.at(name, depth).clone()
    }
    fn locate(&mut self, e: &Expr) -> Result<Location> {
        match e {
            Expr::Var(name) => Ok(Location::Scalar(self.memory.vars.depth(*name), *name)),
            Expr::Index(name, i) => {
                let index = integer(&self.eval(i)?);
                Ok(Location::Element(self.array(*name), index, *name))
            }
            _ => Err("invalid assignment".into()),
        }
    }
    fn element(&self, index: i64, name: Name) -> Result<()> {
        if (0..=DIM_MAX).contains(&index) {
            Ok(())
        } else {
            let name = self.names.text(name);
            Err(format!("Array {name} subscript out of bounds."))
        }
    }
    fn load(&mut self, l: &Location) -> Result<N> {
        Ok(match l {
            Location::Element(a, i, name) => {
                self.element(*i, *name)?;
                a.borrow().get(i).cloned().unwrap_or_default()
            }
            Location::Scalar(depth, name) => match *name {
                Name::IBASE => num(self.ibase),
                Name::OBASE => num(self.obase),
                Name::SCALE => num(self.scale),
                name => self.memory.vars.at(name, *depth).clone(),
            },
        })
    }
    fn store(&mut self, l: Location, n: N) -> Result<()> {
        self.go_on()?;
        match l {
            Location::Element(a, i, name) => {
                self.element(i, name)?;
                a.borrow_mut().insert(i, n);
            }
            Location::Scalar(depth, name) => match name {
                Name::SCALE => self.scale = self.setting("scale", &n, 0, i32::MAX.into())? as usize,
                Name::IBASE => {
                    self.ibase =
                        self.setting("ibase", &n, 2, if self.strict { 16 } else { 36 })? as u32
                }
                Name::OBASE => self.obase = self.setting("obase", &n, 2, i32::MAX.into())? as u32,
                _ => *self.memory.vars.at(name, depth) = n,
            },
        }
        Ok(())
    }
    fn binary(&self, op: Op, x: N, y: N) -> Result<N> {
        Ok(match op {
            Op::Add => x.add(&y),
            Op::Sub => x.sub(&y),
            Op::Mul => x.mul(&y, self.scale),
            Op::Div => x.div(&y, self.scale).map_err(arithmetic)?,
            Op::Rem if y.is_zero() => return Err("Modulo by zero".into()),
            Op::Rem => x.rem(&y, self.scale).map_err(arithmetic)?,
            Op::Pow => {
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
                Op::Equal => x == y,
                Op::Unequal => x != y,
                Op::Less => x < y,
                Op::Greater => x > y,
                Op::AtMost => x <= y,
                Op::AtLeast => x >= y,
                _ => return Err("invalid operator".into()),
            })),
        })
    }
    fn eval(&mut self, e: &Expr) -> Result<N> {
        if self.stack.full() {
            return Err("Function calls nest too deeply".into());
        }
        match e {
            Expr::Literal(s, size, known) => {
                // Diagnostics name the offset in the program's code.
                self.address += size;
                let base = self.call_base.unwrap_or(self.ibase);
                if let Some((_, n)) = known.borrow().as_ref().filter(|(b, _)| *b == base) {
                    return Ok(n.clone());
                }
                let n = N::from_bc(s, base).map_err(arithmetic)?;
                known.replace(Some((base, n.clone())));
                Ok(n)
            }
            Expr::Group(inner) => self.eval(inner),
            Expr::Var(name) if !name.setting() => {
                self.address += 2;
                Ok(self.memory.vars.get(*name).cloned().unwrap_or_default())
            }
            Expr::Var(_) | Expr::Index(..) => {
                let l = self.locate(e)?;
                self.address += 2;
                self.load(&l)
            }
            Expr::Negative(arg) => {
                let n = self.eval(arg)?;
                self.address += 1;
                Ok(N::default().sub(&n))
            }
            Expr::Not(arg) => {
                let n = self.eval(arg)?;
                self.address += 1;
                Ok(num(u8::from(n.is_zero())))
            }
            Expr::Count(arg, count) => {
                let l = self.locate(arg)?;
                // An element's index is copied for the load and the store.
                let element = matches!(l, Location::Element(..));
                self.address += if element { 3 } else { 2 };
                let x = self.load(&l)?;
                self.address += 2 + usize::from(element && count.post);
                let y = if count.up {
                    x.add(&num(1))
                } else {
                    x.sub(&num(1))
                };
                self.store(l, y.clone())?;
                Ok(if count.post { x } else { y })
            }
            Expr::Assign(op, a, b) => {
                let l = self.locate(a)?;
                let v = if let Some(op) = op {
                    self.address += if matches!(l, Location::Element(..)) {
                        3
                    } else {
                        2
                    };
                    let x = self.load(&l)?;
                    let y = self.eval(b)?;
                    self.address += 1;
                    self.binary(*op, x, y)?
                } else {
                    self.eval(b)?
                };
                self.address += 2;
                self.store(l, v.clone())?;
                Ok(v)
            }
            Expr::Chain(first, rest) => {
                let mut x = self.eval(first)?;
                for (op, e) in rest {
                    if !matches!(op, Op::And | Op::Or) {
                        let y = self.eval(e)?;
                        self.address += 1;
                        x = self.binary(*op, x, y)?;
                        continue;
                    }
                    let or = *op == Op::Or;
                    if x.is_zero() != or {
                        self.address += 11 + parser::size(e);
                        x = num(u8::from(or));
                        continue;
                    }
                    // The branches around the second operand take 11 bytes.
                    let before = if or { 3 } else { 5 };
                    self.address += before;
                    let y = !self.eval(e)?.is_zero();
                    self.address += 11 - before;
                    x = num(u8::from(y));
                }
                Ok(x)
            }
            Expr::Call(name, args) => self.call(*name, args),
            _ => Err("expected a number".into()),
        }
    }
    /// Check a call's arguments against the names and kinds of the parameters.
    fn matching(&mut self, count: usize, f: Option<&Function>, args: &[Expr]) -> Result<()> {
        let wrong = || Err("Parameter number mismatch".into());
        for (i, arg) in args.iter().rev().enumerate() {
            self.address += 1;
            let Some(i) = count.checked_sub(i + 1) else {
                return wrong();
            };
            // The functions of the library take numbers.
            let array = f.map(|f| &f.params[i]).filter(|p| p.array);
            if array.is_some() != matches!(arg, Expr::Array(_)) {
                self.runtime(
                    "error",
                    &if let Some(p) = array {
                        let name = self.names.text(p.name);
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
        if count == args.len() {
            Ok(())
        } else {
            wrong()
        }
    }
    fn call(&mut self, name: Name, args: &[Expr]) -> Result<N> {
        if let Some(f) = self.functions.get(&name).cloned() {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                values.push(match arg {
                    Expr::Array(s) => {
                        self.address += 3;
                        Value::Array(self.array(*s))
                    }
                    e => Value::Number(self.eval(e)?),
                });
            }
            self.address += 2;
            // Arguments are matched from the last to the first.
            self.matching(f.params.len(), Some(&f), args)?;
            self.go_on()?;
            for (p, value) in f.params.iter().zip(values) {
                match value {
                    Value::Array(a) if p.reference => self.memory.arrays.push(p.name, a),
                    Value::Array(a) => {
                        let copy = a.borrow().clone();
                        self.memory.arrays.push(p.name, Rc::new(RefCell::new(copy)));
                    }
                    Value::Number(n) => self.memory.vars.push(p.name, n),
                }
            }
            for p in &f.locals {
                if p.array {
                    self.memory.arrays.push(p.name, Array::default());
                } else {
                    self.memory.vars.push(p.name, N::default());
                }
            }
            let base = self.call_base.replace(self.ibase);
            let caller = self.function.replace(name);
            let after = self.address;
            let flow = self.list(&f.body);
            if flow.is_ok() {
                self.function = caller;
                self.address = after;
            }
            self.call_base = base;
            for p in f.params.iter().chain(&f.locals) {
                if p.array {
                    self.memory.arrays.pop(p.name);
                } else {
                    self.memory.vars.pop(p.name);
                }
            }
            return match flow? {
                Flow::Return(v) => Ok(v),
                Flow::Halt => {
                    self.halt = true;
                    Err(String::new())
                }
                _ => Ok(N::default()),
            };
        }
        let mut v = Vec::with_capacity(args.len());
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
            (Name::RANDOM, []) => {
                use std::hash::{BuildHasher, RandomState};
                Ok(num(RandomState::new().hash_one(()) & 0x7fff_ffff))
            }
            (Name::READ, []) => self.read(),
            (Name::LENGTH, [x]) => Ok(num(x
                .to_string()
                .bytes()
                .filter(u8::is_ascii_digit)
                .count()
                .max(x.scale()))),
            (Name::SCALE, [x]) => Ok(num(x.scale())),
            (Name::SQRT, [x]) => x.sqrt(self.scale).map_err(arithmetic),
            _ => {
                let name = self.names.text(name).clone();
                if !self.math || !matches!(&*name, "s" | "c" | "a" | "l" | "e" | "j") {
                    return Err(format!("Function {name} not defined."));
                }
                self.matching(1 + usize::from(&*name == "j"), None, args)?;
                math::evaluate(&name, &v, self.scale, &mut self.constants)
            }
        }
    }
    /// Write a number, and what follows it.
    fn display(&mut self, n: N, end: &[u8]) -> Result<()> {
        self.go_on()?;
        let mut raw = n.bc(self.obase, 0).map_err(arithmetic)?.into_bytes();
        raw.extend_from_slice(end);
        *self.memory.vars.at(Name::LAST, 0) = n;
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
        // Most of them fit.
        if let [line @ .., b'\n'] = bytes {
            if self.column + line.len() <= width && !line.contains(&b'\n') {
                self.column = 0;
                return self.output(bytes);
            }
        }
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
                self.functions.insert(*name, f.clone());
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
        self.lexer.tokens.get(0) == Some("define") && self.lexer.tokens.last() == Some("}")
    }
    /// Run the statements read so far, whose end counts for line `end`.
    fn transaction(&mut self, path: &OsStr, end: usize) -> Result<bool> {
        let mut lexer = std::mem::take(&mut self.lexer);
        let over = self.statements(&lexer, path, end);
        lexer.clear();
        self.lexer = lexer;
        over
    }
    fn statements(&mut self, lexer: &parser::Lexer, path: &OsStr, end: usize) -> Result<bool> {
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
        let names = (&mut self.voids, &mut self.names);
        let (notes, body) = parser::parse(lexer, end, names, self.stack, resumed);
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
        self.function = None;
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
        self.lexer.tokens.push("");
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
