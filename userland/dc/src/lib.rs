#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics};
use bu_num::Number as N;
use bu_opt::{Arg, Spec};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
};
use std::{
    cmp::Ordering,
    collections::HashMap,
    io::{self, BufRead, Write},
    os::unix::{ffi::OsStrExt, process::CommandExt},
    process::ExitCode,
    rc::Rc,
    sync::OnceLock,
};
type Result<T> = std::result::Result<T, String>;
fn num(n: impl TryInto<u64>) -> N {
    n.try_into().ok().expect("a count").into()
}
/// The integer part of a number, when dc's simple integers can hold it. The original takes
/// a fraction below one for a number that is too large, so that .5 k is an error.
fn integer(n: &N) -> Option<i64> {
    exponent(n).filter(|&whole| whole != 0 || n.is_zero())
}
/// The same for an exponent, where a fraction below one is zero.
fn exponent(n: &N) -> Option<i64> {
    n.to_i64()
        .filter(|whole| whole.unsigned_abs() <= 2_147_483_649)
}
/// A command's integer operand. One that is no number or is too large becomes
/// -1, which each command then refuses in its own words.
fn simple(value: &Value) -> i64 {
    let Value::Number(n) = value else {
        return -1;
    };
    integer(n).unwrap_or_else(|| {
        bu_sys::eprintln!("dc: value overflows simple integer; punting...");
        -1
    })
}
/// A command or register letter as diagnostics show it: with its octal code,
/// and quoted when it prints.
fn letter(c: char) -> String {
    let code = match c as u32 {
        0 => "0".into(),
        n => format!("0{n:o}"),
    };
    if c.is_ascii_graphic() {
        format!("'{c}' ({code})")
    } else {
        code
    }
}
fn arithmetic(e: bu_num::Error) -> String {
    match e {
        bu_num::Error::DivisionByZero => "divide by zero".into(),
        bu_num::Error::NegativeRoot => "square root of negative number".into(),
        bu_num::Error::InvalidNumber => "invalid number".into(),
        bu_num::Error::InvalidBase => "invalid base".into(),
        _ => "number out of range".into(),
    }
}
#[derive(Clone)]
enum Value {
    Number(N),
    Text(Rc<[u8]>),
}
impl Default for Value {
    fn default() -> Self {
        Self::Number(N::default())
    }
}
#[derive(Default)]
struct Register {
    /// None until something is stored, which L tells apart from 0.
    value: Option<Value>,
    array: HashMap<i64, Value>,
}
struct Machine {
    stack: Vec<Value>,
    regs: HashMap<char, Vec<Register>>,
    scale: usize,
    input: u32,
    output: u32,
    width: usize,
    limit: usize,
    /// How many times Ctrl-C had come before this line from a terminal began.
    interrupts: Option<u32>,
    /// Whether a terminal had no line for ?, which ends that input after this line.
    ended: bool,
}
// Unlike bc, dc accumulates even digits larger than the current radix.
fn number(token: &str, base: u32) -> std::result::Result<N, bu_num::Error> {
    let body = token.trim_start_matches('-');
    // A sign or a point alone is zero.
    if !body.contains(|c: char| c.is_ascii_hexdigit()) {
        return Ok(N::default());
    }
    if body
        .chars()
        .filter_map(|c| c.to_digit(16))
        .all(|d| d < base)
    {
        return N::from_bc(token, base);
    }
    let radix = num(base);
    let mut value = N::default();
    for digit in body.chars().filter_map(|c| c.to_digit(16)) {
        value = value.mul(&radix, 0).add(&num(digit));
    }
    if let Some((_, fraction)) = body.split_once('.') {
        value = value.div(&radix.pow(fraction.len() as i64, 0)?, fraction.len())?;
    }
    Ok(if token.starts_with('-') {
        N::default().sub(&value)
    } else {
        value
    })
}

fn output(bytes: &[u8]) -> Result<()> {
    // Std's handle hides that the descriptor is closed.
    static TERMINAL: OnceLock<bool> = OnceLock::new();
    bu_sys::stdout_ready()
        .and_then(|()| io::stdout().write_all(bytes))
        .and_then(|()| {
            // What n prints is there while the next commands run.
            if bytes.ends_with(b"\n") || !*TERMINAL.get_or_init(|| bu_sys::isatty_fd(1)) {
                return Ok(());
            }
            io::stdout().flush()
        })
        .map_err(|e| write_error(&e))
}

/// Wait for a line at a terminal. True means that its input ended.
fn wait(input: &mut dyn BufRead) -> io::Result<bool> {
    loop {
        match input.fill_buf() {
            // Ctrl-C drops what was typed so far.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            line => return line.map(<[u8]>::is_empty),
        }
    }
}

fn read_error(error: &io::Error) -> String {
    format!("error reading input: {}", file_error(error))
}

fn write_error(error: &io::Error) -> String {
    format!("{WRITE_ERROR}: {}", file_error(error))
}
const WRITE_ERROR: &str = "could not write output file";

/// The commands that print a number word a failed write in their own way.
fn print_error(message: String) -> String {
    match message.strip_prefix(WRITE_ERROR) {
        Some(reason) => format!("error writing to stdout{reason}"),
        None => message,
    }
}

fn open_error(path: &std::ffi::OsStr) {
    let mut err = io::stderr().lock();
    let _ = err.write_all(b"dc: Could not open file ");
    let _ = err.write_all(path.as_bytes());
    let _ = writeln!(err);
}
fn modexp(mut x: N, exponent: &N, m: &N, scale: usize) -> Result<N> {
    for (n, name) in [(&x, "base"), (exponent, "exponent"), (m, "modulus")] {
        if n.scale() != 0 {
            bu_sys::eprintln!("Runtime warning: non-zero scale in {name}");
        }
    }
    // The reference refuses a negative exponent without a word.
    if exponent.is_negative() {
        return Err(String::new());
    }
    let mut e = exponent.rescale(0);
    // GNU dc applies k at each reduction, including intermediate squares.
    if m.is_zero() {
        return Err("remainder by zero".into());
    }
    let mut y = num(1);
    let two = num(2);
    while !e.is_zero() {
        let (q, r) = e.div_rem(&two, 0).map_err(arithmetic)?;
        if !r.is_zero() {
            y = y.mul(&x, scale).rem(m, scale).map_err(arithmetic)?
        }
        e = q;
        x = x.mul(&x, scale).rem(m, scale).map_err(arithmetic)?;
    }
    Ok(y)
}
impl Machine {
    fn push(&mut self, n: N) {
        self.stack.push(Value::Number(n))
    }
    fn pop(&mut self) -> Result<Value> {
        self.stack.pop().ok_or_else(|| "stack empty".into())
    }
    // Compute from borrowed operands. Commit the stack change only on success,
    // except that a square root uses up its operand either way.
    fn calculate(&mut self, op: char, count: usize) -> Result<()> {
        if op == 'v' {
            let Value::Number(n) = self.pop()? else {
                return Err("square root of nonnumeric attempted".into());
            };
            let root = n.sqrt(self.scale).map_err(arithmetic)?;
            self.push(root);
            return Ok(());
        }
        let start = self.stack.len() - count;
        let mut operands = self.stack[start..].iter().rev().map(|v| match v {
            Value::Number(n) => Ok(n),
            Value::Text(_) => Err("non-numeric value"),
        });
        let b = operands.next().unwrap()?;
        let mut quotient = None;
        let a = operands.next().unwrap()?;
        let result = match op {
            '+' => a.add(b),
            '-' => a.sub(b),
            '*' => a.mul(b, self.scale),
            '^' => {
                if b.scale() != 0 {
                    bu_sys::eprintln!("Runtime warning: non-zero scale in exponent");
                }
                match exponent(b) {
                    None => {
                        bu_sys::eprintln!("Runtime error: exponent too large in raise");
                        num(1)
                    }
                    Some(exponent) if exponent < 0 && a.is_zero() => N::default(),
                    Some(exponent) => a.pow(exponent, self.scale).map_err(arithmetic)?,
                }
            }
            '|' => modexp(operands.next().unwrap()?.clone(), a, b, self.scale)?,
            '%' if b.is_zero() => return Err("remainder by zero".into()),
            _ => {
                let (q, r) = a.div_rem(b, self.scale).map_err(arithmetic)?;
                if op == '/' {
                    q
                } else {
                    if op == '~' {
                        quotient = Some(q);
                    }
                    r
                }
            }
        };
        self.stack.truncate(start);
        if let Some(q) = quotient {
            self.push(q);
        }
        self.push(result);
        Ok(())
    }
    fn top(&self) -> Result<&Value> {
        self.stack.last().ok_or_else(|| "stack empty".into())
    }
    fn show(&self, v: &Value) -> Result<()> {
        match v {
            Value::Text(s) => output(s),
            Value::Number(n) => {
                let width = match self.width {
                    0 => 0,
                    1 => 71,
                    n => n.saturating_add(1),
                };
                output(n.bc(self.output, width).map_err(arithmetic)?.as_bytes())
            }
        }
    }
    fn reg(&mut self, name: char) -> &mut Register {
        self.regs
            .entry(name)
            .or_insert_with(|| vec![Register::default()])
            .last_mut()
            .unwrap()
    }
    /// Run a script, or standard input for `-`. True means that q ended the run,
    /// which in a script is status 1.
    fn path(&mut self, path: &std::ffi::OsStr) -> Result<bool> {
        if path != "-" && std::path::Path::new(path).is_dir() {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"dc: Will not attempt to process directory ");
            let _ = err.write_all(path.as_bytes());
            let _ = writeln!(err);
            return Ok(false);
        }
        match bu_io::input(path) {
            Ok(file) => self.file(path, file),
            Err(e) if path == "-" => Err(read_error(&e)),
            Err(_) => {
                open_error(path);
                Ok(false)
            }
        }
    }
    fn file(&mut self, path: &std::ffi::OsStr, mut f: impl BufRead) -> Result<bool> {
        let mut line = Vec::new();
        let terminal = path == "-" && bu_sys::isatty_fd(0);
        let prompt = std::env::var_os("DC_PROMPT").unwrap_or_default();
        loop {
            if terminal {
                output(prompt.as_bytes())?;
                io::stdout().flush().map_err(|e| bu_diag::file_error(&e))?;
            }
            line.clear();
            if f.read_until(b'\n', &mut line).map_err(|e| read_error(&e))? == 0 {
                return Ok(false);
            }
            let mut depth = 0usize;
            let mut start = 0;
            loop {
                for &byte in &line[start..] {
                    match byte {
                        b'[' => depth += 1,
                        b']' => depth = depth.saturating_sub(1),
                        b'#' if depth == 0 => break,
                        _ => (),
                    }
                }
                start = line.len();
                if depth == 0 || f.read_until(b'\n', &mut line).map_err(|e| read_error(&e))? == 0 {
                    break;
                }
            }
            let program = (path == "-").then_some(&mut f as &mut dyn BufRead);
            // Ctrl-C stops the macros of a line. At the prompt it ends the run.
            let was = if terminal {
                let mut was = Sigaction::default();
                sigaction(SIGINT, Some(&Sigaction::counted()), Some(&mut was))
                    .map_err(|e| file_error(&e))?;
                self.interrupts = Some(caught(SIGINT));
                Some(was)
            } else {
                None
            };
            let quit = self.execute(&line, 0, program)?;
            if let Some(was) = was {
                sigaction(SIGINT, Some(&was), None).map_err(|e| file_error(&e))?;
                self.interrupts = None;
            }
            if quit || std::mem::take(&mut self.ended) {
                return Ok(quit);
            }
        }
    }
    // Explicit frames keep recursive macros off the Rust call stack. Each
    // cursor is a byte offset just past a command. A line of a file runs at
    // level 0, and the text of -e, itself a string, at level 1: q and Q count
    // from there. `program` is standard input when the line came from it.
    // True means that q ended the run.
    fn execute(
        &mut self,
        source: &[u8],
        base: usize,
        mut program: Option<&mut dyn BufRead>,
    ) -> Result<bool> {
        let mut frames = vec![(Rc::<[u8]>::from(source), 0usize, base)];
        while let Some((code, offset, depth)) = frames.pop() {
            let mut it = code[offset..].iter().copied().map(char::from).peekable();

            while it.peek().is_some() {
                let count = self.interrupts.map(|_| caught(SIGINT));
                if count != self.interrupts {
                    self.interrupts = count;
                    bu_sys::eprintln!("\nInterrupt!");
                    if depth > base {
                        // The line goes on after the macro that it started.
                        frames.retain(|(_, _, level)| *level == base);
                        break;
                    }
                }
                let Some(mut c) = it.next() else { break };
                let mut call = None;
                let mut invert = false;
                if c == '!' && it.peek().is_some_and(|x| "<=>".contains(*x)) {
                    invert = true;
                    c = it.next().unwrap()
                }
                let name = if "sSlL:;<>=".contains(c) {
                    let Some(name) = it.next() else {
                        bu_sys::eprintln!("dc: unexpected EOS");
                        continue;
                    };
                    Some(name)
                } else {
                    None
                };
                // Validate before popping. A recoverable error leaves the stack
                // available for the following commands, including f.
                let needed = match c {
                    '|' => 3,
                    '+' | '-' | '*' | '/' | '%' | '~' | '^' => 2,
                    'p' | 'n' | 'P' | 'a' | 'd' | 'R' | 'v' | 'i' | 'o' | 'k' | 'Z' | 'X' | 's'
                    | 'S' | ':' | ';' | 'x' | 'Q' => 1,
                    _ => 0,
                };
                if self.stack.len() < needed {
                    bu_sys::eprintln!("dc: stack empty");
                    continue;
                }
                let parameter = if "Riko:;Q".contains(c) {
                    Some(simple(&self.pop()?))
                } else {
                    None
                };
                match c {
                    ' ' | '\t' | '\n' => continue,
                    '#' => {
                        it.by_ref().take_while(|&x| x != '\n').for_each(drop);
                    }
                    '!' => {
                        let cmd: Vec<u8> = it
                            .by_ref()
                            .take_while(|&x| x != '\n')
                            .map(|x| x as u8)
                            .collect();
                        io::stdout().flush().map_err(|e| bu_diag::file_error(&e))?;
                        std::process::Command::new("/bin/sh")
                            .arg0("sh")
                            .arg("-c")
                            .arg(std::ffi::OsStr::from_bytes(&cmd))
                            .status()
                            .map_err(|e| bu_diag::file_error(&e))?;
                    }
                    '0'..='9' | 'A'..='F' | '_' | '.' => {
                        let mut token = if c == '_' { "-".into() } else { c.to_string() };
                        while let Some(x) = it.next_if(|x| {
                            x.is_ascii_hexdigit() && !x.is_ascii_lowercase()
                                || *x == '.' && !token.contains('.')
                        }) {
                            token.push(x)
                        }
                        match number(&token, self.input) {
                            Ok(n) => self.push(n),
                            Err(e) => bu_sys::eprintln!("dc: {}", arithmetic(e)),
                        }
                    }
                    '[' => {
                        let mut nesting = 1;
                        let mut s = Vec::new();
                        for x in it.by_ref() {
                            if x == '[' {
                                nesting += 1
                            } else if x == ']' {
                                nesting -= 1;
                                if nesting == 0 {
                                    break;
                                }
                            }
                            s.push(x as u8)
                        }
                        self.stack.push(Value::Text(s.into()))
                    }
                    'p' => self
                        .show(self.top()?)
                        .and_then(|()| output(b"\n"))
                        .map_err(print_error)?,
                    'f' => {
                        for v in self.stack.iter().rev() {
                            self.show(v)?;
                            output(b"\n")?
                        }
                    }
                    'n' => {
                        let v = self.pop()?;
                        self.show(&v).map_err(print_error)?
                    }
                    'a' => {
                        let byte = match self.pop()? {
                            Value::Text(s) => s.first().copied().unwrap_or(0),
                            // Negative numbers count down from 256.
                            n => simple(&n) as u8,
                        };
                        self.stack.push(Value::Text([byte].into()))
                    }
                    'P' => {
                        let bytes = match self.pop()? {
                            Value::Text(s) => s.to_vec(),
                            Value::Number(n) => {
                                let mut x = n.rescale(0);
                                let mut b = Vec::new();
                                loop {
                                    let (q, r) = x.div_rem(&num(256), 0).map_err(arithmetic)?;
                                    b.push(integer(&r).unwrap_or(0).unsigned_abs() as u8);
                                    if q.is_zero() {
                                        break;
                                    }
                                    x = q
                                }
                                b.reverse();
                                b
                            }
                        };
                        output(&bytes)?
                    }
                    'c' => self.stack.clear(),
                    'd' => self.stack.push(self.top()?.clone()),
                    'r' | 'R' => {
                        let n = if c == 'R' { parameter.unwrap() } else { 2 };
                        let count = (n.unsigned_abs() as usize).min(self.stack.len());
                        if count > 1 {
                            let start = self.stack.len() - count;
                            if n > 0 {
                                self.stack[start..].rotate_left(1)
                            } else {
                                self.stack[start..].rotate_right(1)
                            }
                        }
                    }
                    '+' | '-' | '*' | '/' | '%' | '~' | '^' | '|' | 'v' => {
                        if let Err(e) = self.calculate(c, needed) {
                            if !e.is_empty() {
                                bu_sys::eprintln!("dc: {e}");
                            }
                        }
                    }
                    'i' | 'o' | 'k' => {
                        let n = parameter.unwrap();
                        match c {
                            'i' if (2..=16).contains(&n) => self.input = n as u32,
                            'o' if (2..=i32::MAX.into()).contains(&n) => self.output = n as u32,
                            'k' if (0..=i32::MAX.into()).contains(&n) => self.scale = n as usize,
                            'i' => bu_sys::eprintln!(
                                "dc: input base must be a number between 2 and 16 (inclusive)"
                            ),
                            'o' => {
                                bu_sys::eprintln!("dc: output base must be a number greater than 1")
                            }
                            _ => bu_sys::eprintln!("dc: scale must be a nonnegative number"),
                        }
                    }
                    'I' => self.push(num(self.input)),
                    'O' => self.push(num(self.output)),
                    'K' => self.push(num(self.scale)),
                    'z' => self.push(num(self.stack.len())),
                    'Z' | 'X' => {
                        let n = match self.pop()? {
                            Value::Text(s) => {
                                if c == 'Z' {
                                    s.len()
                                } else {
                                    0
                                }
                            }
                            Value::Number(n) => {
                                if c == 'X' {
                                    n.scale()
                                } else {
                                    n.to_string()
                                        .trim_start_matches(['-', '.', '0'])
                                        .replace('.', "")
                                        .len()
                                        .max(1)
                                }
                            }
                        };
                        self.push(num(n))
                    }
                    's' | 'S' => {
                        let name = name.unwrap();
                        let value = self.pop()?;
                        if c == 's' {
                            self.reg(name).value = Some(value)
                        } else {
                            self.regs.entry(name).or_default().push(Register {
                                value: Some(value),
                                ..Default::default()
                            })
                        }
                    }
                    'l' | 'L' => {
                        let name = name.unwrap();
                        let v = if c == 'l' {
                            self.reg(name).value.clone().unwrap_or_default()
                        } else {
                            let Some(value) = self.reg(name).value.take() else {
                                bu_sys::eprintln!("dc: stack register {} is empty", letter(name));
                                continue;
                            };
                            let register = self.regs.get_mut(&name).unwrap();
                            register.pop();
                            if register.is_empty() {
                                self.regs.remove(&name);
                            }
                            value
                        };
                        self.stack.push(v)
                    }
                    ':' | ';' => {
                        let name = name.unwrap();
                        let index = parameter.unwrap();
                        let value = if c == ':' { self.stack.pop() } else { None };
                        // By now the index is gone.
                        if c == ':' && value.is_none() {
                            bu_sys::eprintln!("dc: stack empty");
                            continue;
                        }
                        if !(0..=i32::MAX.into()).contains(&index) {
                            bu_sys::eprintln!("dc: array index must be a nonnegative integer");
                            continue;
                        }
                        if let Some(v) = value {
                            self.reg(name).array.insert(index, v);
                        } else {
                            let v = self
                                .reg(name)
                                .array
                                .get(&index)
                                .cloned()
                                .unwrap_or_default();
                            self.stack.push(v)
                        }
                    }
                    'x' => match self.pop()? {
                        Value::Text(s) => call = Some(s),
                        v => self.stack.push(v),
                    },
                    '<' | '>' | '=' => {
                        let name = name.unwrap();
                        // What cannot be compared stays, and counts as equal.
                        let order = match &self.stack[..] {
                            [.., Value::Number(y), Value::Number(x)] => {
                                let order = x.cmp(y);
                                self.stack.truncate(self.stack.len() - 2);
                                order
                            }
                            [_, _, ..] => {
                                bu_sys::eprintln!("dc: non-numeric value");
                                Ordering::Equal
                            }
                            _ => {
                                bu_sys::eprintln!("dc: stack empty");
                                Ordering::Equal
                            }
                        };
                        let matched = match c {
                            '<' => order.is_lt(),
                            '>' => order.is_gt(),
                            _ => order.is_eq(),
                        };
                        if matched != invert {
                            match self.reg(name).value.clone().unwrap_or_default() {
                                Value::Text(s) => call = Some(s),
                                number => self.stack.push(number),
                            }
                        }
                    }
                    '?' => {
                        io::stdout().flush().map_err(|e| write_error(&e))?;
                        let mut line = Vec::new();
                        if let Some(program) = program.as_deref_mut() {
                            // The program and its answers share one stream:
                            // the rest of the line that is running comes first. As in
                            // the original, a terminal is asked for a line before that.
                            if depth == base {
                                if self.interrupts.is_some() {
                                    self.ended = wait(program).map_err(|e| read_error(&e))?;
                                    self.interrupts = Some(caught(SIGINT));
                                }
                                for c in it.by_ref() {
                                    line.push(c as u8);
                                    if c == '\n' {
                                        break;
                                    }
                                }
                            } else if let Some((code, offset, 0)) = frames.first_mut() {
                                let rest = &code[*offset..];
                                let end = rest.iter().position(|&b| b == b'\n');
                                line.extend(&rest[..end.map_or(rest.len(), |n| n + 1)]);
                                *offset += line.len();
                            }
                            if line.is_empty() {
                                program.read_until(b'\n', &mut line)
                            } else {
                                Ok(0)
                            }
                        } else {
                            bu_sys::stdin().and_then(|mut input| input.read_until(b'\n', &mut line))
                        }
                        .map_err(|e| read_error(&e))?;
                        call = Some(line.into())
                    }
                    'q' | 'Q' => {
                        let n = if c == 'q' { 2 } else { parameter.unwrap() };
                        if n < 1 {
                            bu_sys::eprintln!("dc: Q command requires a number >= 1");
                            continue;
                        }
                        let target = depth.checked_sub(n as usize);
                        if target.is_none() {
                            if c == 'q' {
                                return Ok(true);
                            }
                            // Too many levels end the text of -e, and send a
                            // file on with the rest of its line.
                            if base > 0 {
                                return Ok(false);
                            }
                            bu_sys::eprintln!(
                                "dc: Q command argument exceeded string execution depth"
                            );
                            if depth == 0 {
                                continue;
                            }
                        } else if n == 1 {
                            // The reference's 1Q leaves nothing.
                            continue;
                        }
                        let target = target.unwrap_or(0);
                        while frames.last().is_some_and(|(_, _, level)| *level > target) {
                            frames.pop();
                        }
                        break;
                    }
                    _ => {
                        bu_sys::eprint!("dc: ");
                        output(format!("{} unimplemented\n", letter(c)).as_bytes())?
                    }
                }
                if let Some(s) = call {
                    if depth - base >= self.limit {
                        return Err("recursion limit exceeded".into());
                    }
                    let remaining = it.len();
                    // Empty continuations count for Q but need no storage.
                    if remaining != 0 {
                        frames.push((code.clone(), code.len() - remaining, depth));
                    }
                    frames.push((s, 0, depth + 1));
                    break;
                }
            }
        }
        Ok(false)
    }
}
fn run(argv: impl Iterator<Item = std::ffi::OsString>) -> Result<ExitCode> {
    let args: Vec<_> = argv.skip(1).collect();
    let opts = match bu_opt::getopt_native(
        &[
            Spec::new("expression", Some('e'), Arg::Required),
            Spec::new("file", Some('f'), Arg::Required),
            Spec::new("max-recursion", None, Arg::Required),
            Spec::new("version", Some('V'), Arg::Flag),
            Spec::new("help", Some('h'), Arg::Flag),
        ],
        &args,
    ) {
        Ok(opts) => opts,
        Err(message) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"dc: ");
            let _ = err.write_all(message.as_bytes());
            let _ = writeln!(err);
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut m = Machine {
        stack: vec![],
        regs: HashMap::new(),
        scale: 0,
        input: 10,
        output: 10,
        width: std::env::var_os("DC_LINE_LENGTH")
            .and_then(|s| {
                let bytes = s.as_bytes().trim_ascii_start();
                let n = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
                std::str::from_utf8(&bytes[..n]).ok()?.parse().ok()
            })
            .unwrap_or(70),
        limit: usize::MAX,
        interrupts: None,
        ended: false,
    };
    let mut used = false;
    for o in opts.options {
        let v = o.value.unwrap_or_default();
        match o.name {
            "help" => return Ok(Diagnostics("dc").help(HELP, 0)),
            "version" => return Ok(Diagnostics("dc").version(env!("CARGO_PKG_VERSION"), 0)),
            "max-recursion" => {
                m.limit = v
                    .to_str()
                    .ok_or("invalid recursion depth")?
                    .parse()
                    .map_err(|_| "invalid recursion depth")?
            }
            _ => {
                used = true;
                let quit = if o.name == "expression" {
                    if m.execute(v.as_bytes(), 1, None)? {
                        return Ok(ExitCode::SUCCESS);
                    }
                    false
                } else {
                    m.path(v)?
                };
                if quit {
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
    }
    for path in opts.operands {
        used = true;
        if m.path(path)? {
            return Ok(ExitCode::FAILURE);
        }
    }
    if !used && m.path("-".as_ref())? {
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}
const HELP: &str = "Usage: dc [-e SCRIPT] [-f FILE]... [FILE]...
Run stack commands in order. Use p to display the top, f for the stack,
[commands]x to run a macro, and q to quit. Use --max-recursion=N to limit nesting.
";
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return Diagnostics("dc").error(e, 1);
    }
    run(argv)
        .and_then(|status| {
            bu_sys::stdout_ready()
                .map_err(|e| format!("error closing stdout: {}", file_error(&e)))?;
            io::stdout()
                .flush()
                .map(|_| status)
                .map_err(|e| write_error(&e))
        })
        .unwrap_or_else(|e| Diagnostics("dc").error(e, 1))
}
