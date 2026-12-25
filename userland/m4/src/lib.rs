#![forbid(unsafe_code)]
mod cli;
mod debug;
mod eval;
mod frozen;
mod pending;
mod strings;
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    cli::main(argv)
}
use pending::Pending;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::rc::Rc;

type Bytes = Vec<u8>;
type Args = Vec<Bytes>;
/// Text that many places share: a definition, or the name of a file.
type Shared = Rc<[u8]>;
type Result<T> = io::Result<T>;

const BUILTINS:&str="changecom changequote decr define defn divert divnum dnl dumpdef errprint eval ifdef ifelse include incr index len m4exit m4wrap maketemp popdef pushdef shift sinclude substr syscmd sysval traceoff traceon translit undefine undivert";
const EXTENSIONS:&str="__file__ __line__ __program__ builtin debugfile debugmode esyscmd format indir mkstemp patsubst regexp";

#[derive(Clone)]
enum Definition {
    Text(Shared),
    Builtin(&'static str),
    /// A builtin of some other m4, which only a frozen file can name.
    Missing(Bytes),
}
/// What a macro call leaves to scan: text, or the meaning of a builtin.
enum Expansion {
    Text(Bytes),
    Builtin(&'static str),
}
struct Call {
    def: Definition,
    name: Shared,
    args: Args,
    /// Arguments that defn turned into a builtin have no text of their own.
    tokens: Vec<Option<&'static str>>,
    parens: usize,
    leading: bool,
    /// Where the call began, its number, and whether to trace it.
    file: Shared,
    line: usize,
    id: usize,
    traced: bool,
}
struct Source {
    name: Shared,
    line: usize,
    /// The line of the call that the text in `expanded` came from.
    origin: usize,
    reader: Box<dyn Read>,
    pending: Pending,
    expanded: usize,
    eof: bool,
    silent: bool,
    /// Whether this is text from m4wrap and not a file.
    wrapped: bool,
}

/// The reference gives no reason here.
/// How deep calls nest without -L. A macro that calls itself without an end
/// stops here, after some 70 MB.
const NESTING: usize = 200_000;
const UNREADABLE_STDIN: &[u8] = b"m4:stdin:1: read error\n";

impl Source {
    fn current(&self) -> usize {
        if self.expanded > 0 {
            self.origin
        } else {
            self.line
        }
    }
}

struct Processor<W> {
    out: W,
    defs: HashMap<Shared, Vec<Definition>>,
    left: Bytes,
    right: Bytes,
    comment: Bytes,
    stop: Bytes,
    files: Vec<Source>,
    stack: Vec<Call>,
    dirs: Vec<PathBuf>,
    /// Text for the end of the input, and where each piece was given.
    wrap: Vec<(Shared, usize, Bytes)>,
    diversions: BTreeMap<i32, Bytes>,
    dest: i32,
    trace: HashSet<Bytes>,
    trace_all: bool,
    flags: Bytes,
    debug: Box<dyn Write>,
    arglen: usize,
    limit: usize,
    quiet: bool,
    sequence: Option<bu_regex::Regex>,
    fatal: u8,
    status: u8,
    exit: bool,
    traditional: bool,
    sysval: i32,
    sync: bool,
    line_start: bool,
    last_line: usize,
    last_file: Shared,
    calls: usize,
    /// Where the running builtin was called, for its messages.
    at: Option<(Shared, usize)>,
    /// Where the text being copied began, for line directives.
    token: (Shared, usize),
    /// Room for a word, or for quoted text outside of calls.
    scratch: Bytes,
    /// Whether the remark on \\0 was made; once is enough.
    zero: bool,
}

/// The number of arguments a builtin needs, and the most it uses.
fn arity(op: &str) -> (usize, usize) {
    match op {
        "divnum" | "dnl" | "sysval" | "__file__" | "__line__" | "__program__" => (0, 0),
        "changecom" | "changequote" => (0, 2),
        "divert" | "m4exit" | "debugfile" | "debugmode" => (0, 1),
        "decr" | "incr" | "include" | "sinclude" | "len" | "maketemp" | "mkstemp" | "syscmd"
        | "esyscmd" => (1, 1),
        "define" | "pushdef" => (1, 2),
        "eval" => (1, 3),
        "ifdef" => (2, 3),
        "index" => (2, 2),
        "substr" | "translit" | "regexp" | "patsubst" => (2, 3),
        "defn" | "errprint" | "m4wrap" | "popdef" | "shift" | "undefine" | "builtin" | "format"
        | "indir" => (1, usize::MAX),
        _ => (0, usize::MAX),
    }
}
/// Read a whole number as the C library does, keeping its low 32 bits. The
/// rest of the input follows it.
fn leading_int(s: &[u8]) -> (i32, &[u8]) {
    let (value, rest) = leading_long(s);
    (value as i32, rest)
}
/// The number at the start, or the nearest one that fits, and what follows it.
fn leading_long(s: &[u8]) -> (i64, &[u8]) {
    let (sign, digits) = match s.first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let count = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    if count == 0 {
        return (0, s);
    }
    let value = digits[..count].iter().fold(0i64, |n, &d| {
        n.saturating_mul(10)
            .saturating_add(sign * i64::from(d - b'0'))
    });
    (value, &digits[count..])
}
fn arg(a: &[Bytes], idx: usize) -> &[u8] {
    a.get(idx).map(Vec::as_slice).unwrap_or_default()
}
fn decimal(n: impl ToString) -> Bytes {
    n.to_string().into_bytes()
}

impl<W: Write> Processor<W> {
    fn new(out: W, prefix: bool, traditional: bool) -> Self {
        let mut defs = HashMap::new();
        let pre = if prefix { "m4_" } else { "" };
        for name in BUILTINS
            .split_whitespace()
            .chain(EXTENSIONS.split_whitespace().filter(|_| !traditional))
        {
            defs.insert(
                format!("{pre}{name}").into_bytes().into(),
                vec![Definition::Builtin(name)],
            );
        }
        for name in if traditional {
            &["unix"][..]
        } else {
            &["__gnu__", "__unix__"]
        } {
            defs.insert(
                name.as_bytes().into(),
                vec![Definition::Text(Rc::default())],
            );
        }
        Self {
            out,
            defs,
            left: vec![96],
            right: vec![39],
            comment: vec![b'#'],
            stop: vec![10],
            files: vec![],
            stack: vec![],
            dirs: vec![],
            wrap: vec![],
            diversions: BTreeMap::new(),
            dest: 0,
            trace: HashSet::new(),
            trace_all: false,
            flags: vec![],
            debug: Box::new(io::stderr()),
            arglen: 0,
            limit: NESTING,
            quiet: false,
            sequence: None,
            fatal: 0,
            status: 0,
            exit: false,
            traditional,
            sysval: 0,
            sync: false,
            line_start: true,
            last_line: 0,
            last_file: Rc::default(),
            calls: 0,
            at: None,
            token: (Rc::default(), 0),
            scratch: vec![],
            zero: false,
        }
    }
    fn prepend(&mut self, text: &[u8], line: usize) {
        let f = self.files.last_mut().unwrap();
        f.origin = line;
        f.expanded += text.len();
        f.pending.prepend(text);
    }
    fn source(&mut self, name: &[u8], reader: impl Read + 'static, silent: bool) {
        self.files.push(Source {
            name: name.into(),
            line: 1,
            origin: 1,
            reader: Box::new(reader),
            pending: Pending::default(),
            expanded: 0,
            eof: false,
            silent,
            wrapped: false,
        });
    }

    // Only request bytes the scanner actually needs. Lookahead may span
    // an include boundary, but must not advance the caller's line number.
    /// A byte of the input that has not been scanned yet.
    fn peek(&mut self, mut index: usize) -> Result<Option<u8>> {
        if let Some(&b) = self.files.last().and_then(|f| f.pending.text().get(index)) {
            return Ok(Some(b));
        }
        for depth in (0..self.files.len()).rev() {
            let (parents, inputs) = self.files.split_at_mut(depth);
            let f = &mut inputs[0];
            while index >= f.pending.text().len() && !f.eof {
                self.out.flush()?;
                let mut buf = [0; 8192];
                let n = match f.reader.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        // End only this input. Lookahead may already have
                        // buffered bytes from it or from a nested include.
                        if parents.is_empty() && *f.name == *b"stdin" {
                            self.status = 1;
                            io::stderr().write_all(UNREADABLE_STDIN)?;
                        } else if !f.silent {
                            self.status = 1;
                            let at = Self::reached(parents);
                            Self::report_file_error(&at, &f.name, e)?;
                        }
                        0
                    }
                };
                f.eof = n == 0;
                f.pending.append(&buf[..n]);
            }
            if let Some(&b) = f.pending.text().get(index) {
                return Ok(Some(b));
            }
            index -= f.pending.text().len();
        }
        Ok(None)
    }
    fn resume(&mut self) -> Result<()> {
        while self.files.len() > 1
            && self
                .files
                .last()
                .is_some_and(|f| f.eof && f.pending.text().is_empty())
        {
            if self.files.last().is_some_and(|f| f.wrapped) {
                self.files.pop();
                continue;
            }
            let to = &self.files[self.files.len() - 2];
            let (name, line) = (to.name.clone(), decimal(to.current()));
            self.input_note(&[b"input reverted to ", &name, b", line ", &line])?;
            self.files.pop();
        }
        Ok(())
    }
    // Called only after lookahead has established that the byte exists.
    fn pop(&mut self) -> Result<u8> {
        self.resume()?;
        let b = self.files.last().unwrap().pending.text()[0];
        self.skip(1);
        Ok(b)
    }
    /// Go past N bytes that the newest input still holds.
    fn skip(&mut self, n: usize) {
        let f = self.files.last_mut().unwrap();
        let expanded = n.min(f.expanded);
        f.expanded -= expanded;
        let read = &f.pending.text()[expanded..n];
        f.line += read.iter().filter(|&&b| b == b'\n').count();
        f.pending.skip(n);
    }
    /// Move bytes for as long as WANTED holds, and as the newest input has them.
    fn take_run(&mut self, into: &mut Bytes, wanted: impl Fn(u8) -> bool) -> Result<usize> {
        self.resume()?;
        let text = self.files.last().unwrap().pending.text();
        let n = text.iter().position(|&b| !wanted(b)).unwrap_or(text.len());
        into.extend(&text[..n]);
        self.skip(n);
        Ok(n)
    }
    fn discard(&mut self, n: usize) -> Result<()> {
        for _ in 0..n {
            self.pop()?;
        }
        Ok(())
    }
    fn starts(&mut self, delimiter: fn(&Self) -> &[u8]) -> Result<bool> {
        let (wanted, f) = (delimiter(self), self.files.last());
        let len = wanted.len();
        if let Some(text) = f.and_then(|f| f.pending.text().get(..len)) {
            return Ok(len != 0 && text == wanted);
        }
        for i in 0..len {
            if self.peek(i)? != Some(delimiter(self)[i]) {
                return Ok(false);
            }
        }
        Ok(len != 0)
    }
    fn location(&self) -> Bytes {
        match self.here() {
            (_, 0) => b"m4: ".to_vec(),
            (name, line) => [b"m4:", &*name, b":", &decimal(line), b": "].concat(),
        }
    }
    /// Where the running builtin was called, or else the file and line that
    /// the scanner has reached.
    fn here(&self) -> (Shared, usize) {
        self.at
            .clone()
            .unwrap_or_else(|| Self::reached(&self.files))
    }
    fn reached(files: &[Source]) -> (Shared, usize) {
        let f = files.last();
        f.map_or((Rc::default(), 0), |f| (f.name.clone(), f.current()))
    }
    /// Report a problem. It changes the exit status only with -E.
    fn complain(&mut self, parts: &[&[u8]]) -> Result<()> {
        self.out.flush()?;
        self.count_as_error();
        io::stderr().write_all(&[self.location().as_slice(), &parts.concat(), b"\n"].concat())
    }
    /// With -E a message makes the run fail, and with a second one it ends there.
    fn count_as_error(&mut self) {
        if self.fatal > 0 {
            self.status = 1;
        }
        if self.fatal > 1 {
            self.exit = true;
        }
    }
    /// Report where `line` is, and stop.
    fn give_up(&mut self, file: &[u8], line: usize, msg: &[u8]) -> Result<()> {
        self.out.flush()?;
        (self.status, self.exit) = (1, true);
        io::stderr()
            .write_all(&[b"m4:", file, b":", &decimal(line), b": ERROR: ", msg, b"\n"].concat())
    }
    fn numeric(&mut self, s: &[u8], name: &[u8]) -> Result<Option<i32>> {
        let text = s.trim_ascii_start();
        if s.is_empty() {
            self.complain(&[b"empty string treated as 0 in builtin `", name, b"'"])?;
            return Ok(Some(0));
        }
        let (value, rest) = leading_int(text);
        if !rest.is_empty() || text.is_empty() {
            self.complain(&[b"non-numeric argument to builtin `", name, b"'"])?;
            return Ok(None);
        }
        if text.len() < s.len() {
            self.complain(&[b"leading whitespace ignored in builtin `", name, b"'"])?;
        }
        Ok(Some(value))
    }
    fn warn(&mut self, msg: &[u8]) -> Result<()> {
        if !self.quiet {
            self.complain(&[b"Warning: ", msg])?;
        }
        Ok(())
    }
    fn emit(&mut self, s: &[u8]) -> Result<()> {
        if self.dest < 0 || s.is_empty() {
            return Ok(());
        }
        let mut text = Vec::new();
        if self.sync {
            let (name, line) = self.token.clone();
            if self.line_start && (self.last_line != line || self.last_file != name) {
                write!(text, "#line {line}")?;
                if self.last_file != name {
                    text.extend([b" \"", &*name, b"\""].concat());
                    self.last_file = name;
                }
                text.push(b'\n');
                self.last_line = line;
            }
            self.line_start = s.ends_with(b"\n");
            self.last_line += s.iter().filter(|&&b| b == 10).count();
        }
        text.extend(s);
        self.store(&text)
    }
    /// Write to the current diversion as is.
    fn store(&mut self, s: &[u8]) -> Result<()> {
        if self.dest > 0 {
            self.diversions.entry(self.dest).or_default().extend(s);
        } else if self.dest == 0 && !s.is_empty() {
            self.out.write_all(s)?;
        }
        Ok(())
    }
    /// Text from elsewhere breaks the count of lines, so name the next one.
    fn unsync(&mut self) {
        self.last_file = Rc::default();
        self.last_line = 0;
    }
    fn literal(&mut self, s: &[u8]) -> Result<()> {
        if let Some(call) = self.stack.last_mut() {
            call.leading = false;
            call.args.last_mut().unwrap().extend(s);
            Ok(())
        } else {
            self.emit(s)
        }
    }
    /// Quote with these from now on. An empty end is the usual one.
    fn quotes(&mut self, open: &[u8], close: &[u8]) {
        self.left = open.to_vec();
        self.right = if close.is_empty() { b"'" } else { close }.to_vec();
    }
    fn comments(&mut self, open: &[u8], close: &[u8]) {
        self.comment = open.to_vec();
        self.stop = if close.is_empty() { b"\n" } else { close }.to_vec();
    }
    fn quoted(&self, s: &[u8]) -> Bytes {
        [self.left.as_slice(), s, &self.right].concat()
    }
    fn delimited(&mut self, comment: bool) -> Result<()> {
        let (file, line) = self.here();
        let open: fn(&Self) -> &[u8] = if comment { |m| &m.comment } else { |m| &m.left };
        let close: fn(&Self) -> &[u8] = if comment { |m| &m.stop } else { |m| &m.right };
        self.discard(open(self).len())?;
        let mut text = if let Some(call) = self.stack.last_mut() {
            call.leading = false;
            std::mem::take(call.args.last_mut().unwrap())
        } else {
            std::mem::take(&mut self.scratch)
        };
        if comment {
            text.extend(open(self));
        }
        let mut depth = 1;
        if let ([open], [close], false) = (&self.left[..], &self.right[..], comment) {
            let (open, close) = (*open, *close);
            depth = self.nested(&mut text, open, close)?;
        }
        while depth > 0 {
            // Go straight to the next byte that can begin a delimiter.
            let (first, last) = (open(self)[0], close(self)[0]);
            self.take_run(&mut text, |b| b != last && (comment || b != first))?;
            if self.starts(close)? {
                depth -= 1;
                self.discard(close(self).len())?;
                if depth > 0 || comment {
                    text.extend(close(self))
                }
                if depth == 0 {
                    break;
                }
            } else if !comment && self.starts(open)? {
                depth += 1;
                self.discard(open(self).len())?;
                text.extend(open(self));
            } else if self.peek(0)?.is_some() {
                text.push(self.pop()?)
            } else if comment {
                break;
            } else {
                return self.give_up(&file, line, b"end of file in string");
            }
        }
        if let Some(call) = self.stack.last_mut() {
            *call.args.last_mut().unwrap() = text;
        } else {
            self.emit(&text)?;
            text.clear();
            self.scratch = text;
        }
        Ok(())
    }
    /// Read quoted text whose delimiters are one byte each, as far as the newest
    /// input has it, and return how many quotes are still open.
    fn nested(&mut self, into: &mut Bytes, open: u8, close: u8) -> Result<usize> {
        self.resume()?;
        let (text, mut depth, mut at) = (self.files.last().unwrap().pending.text(), 1, 0);
        while at < text.len() {
            // Eight bytes at once: each hit sets the high bit of its byte.
            let (word, size) = match text[at..].first_chunk::<8>() {
                Some(chunk) => (u64::from_le_bytes(*chunk), 8),
                None => (u64::from(text[at]), 1),
            };
            let mut hits = pending::equal(word, open) | pending::equal(word, close);
            hits &= if size == 1 { 0x80 } else { u64::MAX };
            while hits != 0 {
                let here = at + hits.trailing_zeros() as usize / 8;
                hits &= hits - 1;
                if text[here] != close {
                    depth += 1;
                    continue;
                }
                depth -= 1;
                if depth == 0 {
                    into.extend(&text[..here]);
                    self.skip(here + 1);
                    return Ok(0);
                }
            }
            at += size;
        }
        into.extend(text);
        self.skip(at);
        Ok(depth)
    }
    fn word(&mut self) -> Result<()> {
        let mut name = std::mem::take(&mut self.scratch);
        let (file, line) = self.here();
        while self
            .peek(0)?
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.take_run(&mut name, |b| b.is_ascii_alphanumeric() || b == b'_')?;
        }
        if self.sync {
            // A word can end an included file and go on in the one before it,
            // which then gives the name but not the line.
            self.resume()?;
            self.token.0 = self.here().0;
        }
        let known = self.defs.get_key_value(&name[..]);
        let known = known.and_then(|(name, defs)| Some((name.clone(), defs.last()?.clone())));
        if known.is_none() {
            self.literal(&name)?;
        }
        name.clear();
        self.scratch = name;
        let Some((name, def)) = known else {
            return Ok(());
        };
        let parens = self.peek(0)? == Some(b'(');
        if !parens
            && matches!(def,Definition::Builtin(n) if !matches!(n,"changequote"|"changecom"|"divert"|"divnum"|"dnl"|"dumpdef"|"m4exit"|"sysval"|"traceon"|"traceoff"|"undivert"|"__file__"|"__line__"|"__program__"|"debugfile"|"debugmode"))
        {
            return self.literal(&name);
        }
        if self.stack.len() == self.limit {
            return Err(io::Error::other(format!(
                "recursion limit of {} exceeded, use -L<N> to change it",
                self.limit
            )));
        }
        self.calls += 1;
        if let Some(outer) = self.stack.last_mut() {
            // Only blanks before anything else are dropped from an argument,
            // and not those that an expansion gives.
            outer.leading = false;
        }
        let mut call = Call {
            def,
            traced: self.traced(&name),
            name,
            args: vec![],
            tokens: vec![],
            parens: 0,
            leading: true,
            file,
            line,
            id: self.calls,
        };
        if call.traced && self.flag(b'c') {
            self.trace_line(&call, self.stack.len() + 1, b" ...")?;
        }
        if parens {
            self.pop()?;
            call.args.push(vec![]);
            call.tokens.push(None);
            self.stack.push(call);
            Ok(())
        } else {
            self.expand(call)
        }
    }
    #[cfg(test)]
    fn process(&mut self, name: &[u8], text: &[u8]) -> Result<()> {
        self.stream(name, io::Cursor::new(text.to_vec()))
    }
    fn stream(&mut self, name: &[u8], reader: impl Read + 'static) -> Result<()> {
        self.input_note(&[b"input read from ", name])?;
        self.source(name, reader, false);
        self.unsync();
        self.scan()?;
        if !self.exit && self.flag(b'i') {
            self.files.drain(1..);
            self.debug_line(&[b"input exhausted"])?;
        }
        self.files.clear();
        Ok(())
    }
    /// Scan the text that m4wrap saved, the newest piece first.
    fn wrapped(&mut self) -> Result<()> {
        self.unsync();
        for (name, line, text) in std::mem::take(&mut self.wrap) {
            self.source(&name, io::empty(), false);
            self.prepend(&text, line);
            let source = self.files.last_mut().unwrap();
            (source.line, source.wrapped) = (line, true);
        }
        self.scan()?;
        self.files.clear();
        Ok(())
    }
    fn scan(&mut self) -> Result<()> {
        while !self.exit {
            let Some(b) = self.peek(0)? else { break };
            self.resume()?;
            if self.sync {
                self.token = self.here();
            }
            if self.starts(|m| &m.comment)? {
                self.delimited(true)?;
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                self.word()?;
                continue;
            }
            if self.starts(|m| &m.left)? {
                self.delimited(false)?;
                continue;
            }
            if !self.sync && !self.stack.last().is_some_and(|call| call.leading) {
                // Copy text that means nothing at once.
                let first = |s: &[u8]| s.first().copied();
                let (quote, note) = (first(&self.left), first(&self.comment));
                let plain = |b: u8| {
                    !(b.is_ascii_alphabetic() || matches!(b, b'_' | b'(' | b')' | b','))
                        && Some(b) != quote
                        && Some(b) != note
                };
                let mut run = std::mem::take(&mut self.scratch);
                let found = self.take_run(&mut run, plain)? > 0;
                if found {
                    self.literal(&run)?;
                }
                run.clear();
                self.scratch = run;
                if found {
                    continue;
                }
            }
            self.pop()?;
            if let Some(call) = self.stack.last_mut() {
                match b {
                    b'(' => call.parens += 1,
                    b')' if call.parens == 0 => {
                        let call = self.stack.pop().unwrap();
                        self.expand(call)?;
                        continue;
                    }
                    b')' => call.parens -= 1,
                    b',' if call.parens == 0 => {
                        call.args.push(vec![]);
                        call.tokens.push(None);
                        call.leading = true;
                        continue;
                    }
                    _ if call.leading && b.is_ascii_whitespace() => continue,
                    _ => (),
                }
            }
            self.literal(&[b])?;
        }
        if !self.exit {
            if let Some(call) = self.stack.pop() {
                self.give_up(&call.file, call.line, b"end of file in argument list")?;
            }
            self.resume()?;
        }
        Ok(())
    }

    fn substitute(&self, body: &[u8], name: &[u8], args: &[Bytes]) -> Bytes {
        let mut out = Vec::new();
        let mut i = 0;
        while i < body.len() {
            let plain = body[i..].iter().position(|&b| b == b'$');
            let plain = plain.unwrap_or(body.len() - i);
            if plain > 0 {
                out.extend(&body[i..i + plain]);
                i += plain;
                continue;
            }
            let b = body[i];
            i += 1;
            if b == b'$' && i < body.len() {
                match body[i] {
                    b'#' => out.extend(decimal(args.len())),
                    b'0'..=b'9' => {
                        let start = i;
                        if !self.traditional {
                            while body.get(i + 1).is_some_and(u8::is_ascii_digit) {
                                i += 1
                            }
                        }
                        if let Some(n) = std::str::from_utf8(&body[start..=i])
                            .ok()
                            .and_then(|s| s.parse::<usize>().ok())
                        {
                            out.extend(if n == 0 { name } else { arg(args, n - 1) });
                        }
                    }
                    b'*' | b'@' => {
                        for (idx, a) in args.iter().enumerate() {
                            if idx > 0 {
                                out.push(b',')
                            }
                            if body[i] == b'@' {
                                out.extend(&self.left);
                                out.extend(a);
                                out.extend(&self.right)
                            } else {
                                out.extend(a)
                            }
                        }
                    }
                    _ => {
                        out.push(b);
                        continue;
                    }
                }
                i += 1;
            } else {
                out.push(b)
            }
        }
        out
    }

    fn traced(&self, name: &[u8]) -> bool {
        self.flag(b't') || self.trace_all || self.trace.contains(name)
    }
    fn missing(&mut self, name: &[u8]) -> Result<()> {
        self.complain(&[
            b"builtin `",
            name,
            b"' requested by frozen file is not supported",
        ])
    }
    fn expand(&mut self, mut call: Call) -> Result<()> {
        let level = self.stack.len() + 1;
        if call.traced && self.flag(b'c') {
            let line = [self.trace_args(&call), b" -> ???".to_vec()].concat();
            self.trace_line(&call, level, &line)?;
        }
        // The arguments appear in the quotes that the call began with.
        let before = if call.traced && !self.flag(b'c') {
            self.trace_args(&call)
        } else {
            vec![]
        };
        let def = std::mem::replace(&mut call.def, Definition::Text(Rc::default()));
        // Choosing the flags leaves an empty line in place of its own trace.
        let blank = matches!(def, Definition::Builtin("debugmode")) && !call.args.is_empty();
        let result = match def {
            Definition::Text(body) => {
                Expansion::Text(self.substitute(&body, &call.name, &call.args))
            }
            Definition::Builtin(op) => {
                self.at = Some((call.file.clone(), call.line));
                let result = self.builtin(op, &call.name, &call.args, &call.tokens);
                self.at = None;
                result?
            }
            Definition::Missing(_) => {
                self.at = Some((call.file.clone(), call.line));
                self.missing(&call.name)?;
                self.at = None;
                Expansion::Text(vec![])
            }
        };
        if call.traced && blank {
            self.report(&[])?;
        } else if call.traced {
            let mut line = if !self.flag(b'c') {
                before
            } else if call.args.is_empty() {
                vec![]
            } else {
                b"(...)".to_vec()
            };
            if let Expansion::Text(text) = &result {
                if self.flag(b'e') && !text.is_empty() {
                    line.extend(b" -> ");
                    line.extend(self.shown(text));
                }
            }
            self.trace_line(&call, level, &line)?;
        }
        match result {
            Expansion::Text(text) => self.prepend(&text, call.line),
            Expansion::Builtin(op) => {
                // Only an argument with nothing in it yet can be a builtin.
                if let Some(outer) = self.stack.last_mut() {
                    if outer.args.last().is_some_and(Vec::is_empty) {
                        if let Some(token) = outer.tokens.last_mut() {
                            token.get_or_insert(op);
                        }
                        outer.leading = false;
                    }
                }
            }
        }
        Ok(())
    }
}

impl<W: Write> Processor<W> {
    fn define(&mut self, name: &[u8], value: Definition, push: bool) {
        let entries = self.defs.entry(name.into()).or_default();
        if !push {
            entries.pop();
        }
        entries.push(value);
    }
    fn file(&self, name: &[u8]) -> io::Result<(Bytes, Bytes)> {
        let (path, mut file) = self.open(name)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok((path, data))
    }
    fn open(&self, name: &[u8]) -> io::Result<(Bytes, std::fs::File)> {
        let path = std::path::Path::new(OsStr::from_bytes(name));
        let mut err = std::fs::File::open(path);
        if path.is_relative() && err.is_err() {
            for dir in &self.dirs {
                let path = dir.join(path);
                err = std::fs::File::open(&path);
                if let Ok(text) = err {
                    return Ok((path.as_os_str().as_bytes().to_vec(), text));
                }
            }
        }
        err.map(|data| (name.to_vec(), data))
    }
    fn undivert(&mut self, n: i32) -> Result<()> {
        if n != self.dest {
            if let Some(data) = self.diversions.remove(&n) {
                self.store(&data)?;
                self.unsync();
            }
        }
        Ok(())
    }
    fn drain(&mut self) -> Result<()> {
        for key in self.diversions.keys().copied().collect::<Vec<_>>() {
            self.undivert(key)?
        }
        Ok(())
    }
    fn builtin<'a>(
        &mut self,
        mut op: &'static str,
        mut name: &'a [u8],
        mut args: &'a [Bytes],
        mut tokens: &[Option<&'static str>],
    ) -> Result<Expansion> {
        self.check_count(op, name, args)?;
        // An indirect call consumes its target before dispatching again.
        while matches!(op, "builtin" | "indir") {
            if tokens.first().is_some_and(Option::is_some) {
                self.warn(&[name, b": invalid macro name ignored"].concat())?;
                return Ok(Expansion::Text(vec![]));
            }
            let target = arg(args, 0);
            let direct = op == "builtin";
            let def = if direct {
                BUILTINS
                    .split_whitespace()
                    .chain(EXTENSIONS.split_whitespace())
                    .find(|s| s.as_bytes() == target)
                    .map(Definition::Builtin)
            } else {
                self.defs.get(target).and_then(|v| v.last()).cloned()
            };
            args = args.get(1..).unwrap_or_default();
            tokens = tokens.get(1..).unwrap_or_default();
            name = target;
            match def {
                Some(Definition::Builtin(n)) => op = n,
                Some(Definition::Missing(_)) => {
                    self.missing(target)?;
                    return Ok(Expansion::Text(vec![]));
                }
                Some(Definition::Text(s)) => {
                    return Ok(Expansion::Text(self.substitute(&s, target, args)))
                }
                None => {
                    let what: &[u8] = if direct { b"builtin" } else { b"macro" };
                    self.complain(&[b"undefined ", what, b" `", target, b"'"])?;
                    return Ok(Expansion::Text(vec![]));
                }
            }
            self.check_count(op, name, args)?;
        }
        let x = arg(args, 0);
        let y = arg(args, 1);
        let z = arg(args, 2);
        if self.exit {
            return Ok(Expansion::Text(vec![]));
        }
        if args.len() < arity(op).0 {
            return Ok(Expansion::Text(match op {
                "index" | "regexp" => vec![b'0'],
                "substr" | "translit" | "patsubst" => x.to_vec(),
                _ => vec![],
            }));
        }
        let mut out = Vec::new();
        match op {
            "define" | "pushdef" => {
                if tokens.first().is_some_and(Option::is_some) {
                    self.warn(&[name, b": invalid macro name ignored"].concat())?;
                    return Ok(Expansion::Text(out));
                }
                if let Some(Some(target)) = tokens.get(1) {
                    self.define(x, Definition::Builtin(target), op == "pushdef");
                    return Ok(Expansion::Text(out));
                }
                let mut pos = 0;
                while let Some(re) = &self.sequence {
                    let Some(hit) = re.find_at_bytes(y, pos).map_err(io::Error::other)? else {
                        break;
                    };
                    if hit.is_empty() {
                        if hit.end == y.len() {
                            break;
                        }
                        pos = hit.end + strings::step(&y[hit.end..]);
                        continue;
                    }
                    pos = hit.end;
                    self.warn(
                        &[
                            b"definition of `",
                            x,
                            b"' contains sequence `",
                            &y[hit],
                            b"'",
                        ]
                        .concat(),
                    )?;
                }
                self.define(x, Definition::Text(y.into()), op == "pushdef")
            }
            "undefine" | "popdef" => {
                for name in args {
                    if op == "undefine"
                        || self.defs.get_mut(&name[..]).is_some_and(|v| {
                            v.pop();
                            v.is_empty()
                        })
                    {
                        self.defs.remove(&name[..]);
                    }
                }
            }
            "defn" => {
                for name in args {
                    match self.defs.get(&name[..]).and_then(|v| v.last()) {
                        Some(Definition::Text(v)) => out.extend(self.quoted(v)),
                        Some(Definition::Missing(_)) => self.missing(name)?,
                        Some(Definition::Builtin(op)) if args.len() == 1 => {
                            return Ok(Expansion::Builtin(op));
                        }
                        Some(Definition::Builtin(_)) => {
                            self.warn(
                                &[b"cannot concatenate builtin `", name.as_slice(), b"'"].concat(),
                            )?;
                        }
                        None => (),
                    }
                }
            }
            "dumpdef" => {
                let mut names = if args.is_empty() {
                    self.defs.keys().map(|name| name.to_vec()).collect::<Args>()
                } else {
                    args.to_vec()
                };
                names.sort();
                // Report every unknown name before the first definition.
                for name in &names {
                    if !self.defs.contains_key(&name[..]) {
                        self.complain(&[b"undefined macro `", name, b"'"])?;
                    }
                }
                for name in names {
                    let text = match self.defs.get(&name[..]).and_then(|v| v.last()) {
                        Some(Definition::Text(v)) if self.flag(b'q') => self.quoted(v),
                        Some(Definition::Text(v)) => v.to_vec(),
                        Some(Definition::Builtin(n)) => format!("<{n}>").into_bytes(),
                        Some(Definition::Missing(n)) => [b"<", n.as_slice(), b">"].concat(),
                        None => continue,
                    };
                    self.report(&[&name, b":\t", &text])?;
                }
            }
            "ifdef" => out.extend(if self.defs.contains_key(x) { y } else { z }),
            "ifelse" => {
                // One argument is a comment.
                if args.len() == 2 {
                    self.warn(&[b"too few arguments to builtin `", name, b"'"].concat())?;
                }
                if args.len() > 4 && args.len() % 3 == 2 {
                    let what = b"excess arguments to builtin `";
                    self.warn(&[what, name, b"' ignored"].concat())?;
                }
                if args.len() > 2 {
                    while args.len() >= 3 {
                        if args[0] == args[1] {
                            return Ok(Expansion::Text(args[2].clone()));
                        }
                        args = &args[3..];
                    }
                    out.extend(arg(args, 0));
                }
            }
            "shift" => {
                for (i, a) in args.iter().skip(1).enumerate() {
                    if i > 0 {
                        out.push(b',')
                    }
                    out.extend(self.quoted(a))
                }
            }
            "changequote" => {
                let open = args.first().cloned().unwrap_or_else(|| vec![96]);
                self.quotes(&open, y);
            }
            "changecom" => self.comments(x, y),
            "dnl" => {
                while self.peek(0)?.is_some() {
                    if self.pop()? == 10 {
                        break;
                    }
                }
            }
            "divnum" => out = decimal(self.dest),
            "divert" => {
                let to = if args.is_empty() {
                    Some(0)
                } else {
                    self.numeric(x, name)?
                };
                if let Some(to) = to.filter(|&to| to != self.dest) {
                    self.dest = to;
                    self.unsync();
                }
            }
            "undivert" if args.is_empty() => self.drain()?,
            "undivert" => {
                for a in args.iter().filter(|a| !a.is_empty()) {
                    if let Some(n) = std::str::from_utf8(a).ok().and_then(|s| s.parse().ok()) {
                        self.undivert(n)?
                    } else if self.traditional {
                        self.complain(&[b"non-numeric argument to builtin `", name, b"'"])?;
                    } else {
                        match self.file(a) {
                            Ok((_, data)) => {
                                self.store(&data)?;
                            }
                            Err(e) => {
                                let why = bu_diag::file_error(&e);
                                let why = why.as_bytes();
                                self.complain(&[b"cannot undivert `", a, b"': ", why])?
                            }
                        }
                    }
                }
            }
            "m4wrap" => {
                let text = if self.traditional {
                    x.to_vec()
                } else {
                    args.join(&b' ')
                };
                let (name, line) = self.here();
                self.wrap.push((name, line, text));
            }
            "include" | "sinclude" => match self.open(x) {
                Ok((path, reader)) => {
                    if path != x && self.flag(b'p') {
                        self.debug_line(&[b"path search for `", x, b"' found `", &path, b"'"])?;
                    }
                    self.input_note(&[b"input read from ", &path])?;
                    self.source(&path, reader, op == "sinclude")
                }
                Err(e) if op == "include" => self.file_error(x, e)?,
                _ => (),
            },
            "__file__" => {
                out = self.quoted(&self.here().0);
            }
            "__line__" => out = decimal(self.here().1),
            "__program__" => out = self.quoted(b"m4"),
            "m4exit" => {
                // An earlier failure still shows when the macro says 0.
                let code = if args.is_empty() {
                    0
                } else {
                    self.numeric(x, name)?.unwrap_or(1)
                };
                match u8::try_from(code) {
                    Ok(0) => (),
                    Ok(code) => self.status = code,
                    Err(_) => {
                        self.complain(&[b"exit status out of range: `", x, b"'"])?;
                        self.status = 1;
                    }
                }
                self.exit = true;
            }
            "errprint" => {
                self.out.flush()?;
                io::stderr().write_all(&args.join(&b' '))?
            }
            "incr" | "decr" => {
                if let Some(n) = self.numeric(x, name)? {
                    out = decimal(n.wrapping_add(if op == "incr" { 1 } else { -1 }))
                }
            }
            "eval" => {
                let mut base = Some(10);
                if !y.is_empty() {
                    base = self.numeric(y, name)?;
                }
                let Some(base) = base else {
                    return Ok(Expansion::Text(out));
                };
                if !(1..=36).contains(&base) {
                    let radix = decimal(base);
                    self.complain(&[b"radix ", &radix, b" in builtin `", name, b"' out of range"])?;
                    return Ok(Expansion::Text(out));
                }
                let mut width = Some(1);
                if !z.is_empty() {
                    width = self.numeric(z, name)?;
                }
                let Some(width) = width else {
                    return Ok(Expansion::Text(out));
                };
                let Ok(width) = usize::try_from(width) else {
                    self.complain(&[b"negative width to builtin `", name, b"'"])?;
                    return Ok(Expansion::Text(out));
                };
                if x.trim_ascii().is_empty() {
                    self.complain(&[b"empty string treated as 0 in builtin `", name, b"'"])?;
                    out = eval::number(0, base, width).map_err(io::Error::other)?;
                    return Ok(Expansion::Text(out));
                }
                let (value, loose) = eval::evaluate(x);
                for _ in 0..loose {
                    self.warn(b"recommend ==, not =, for equality operator")?;
                }
                match value {
                    Ok(n) => out = eval::number(n, base, width).map_err(io::Error::other)?,
                    Err(e) if e == eval::INVALID => {
                        self.diagnostic(&[e.as_bytes(), b": ", x].concat())?
                    }
                    Err(e) => self.complain(&[e.as_bytes(), b": ", x])?,
                }
            }
            "len" => out = decimal(x.len()),
            "index" => {
                out = if y.is_empty() {
                    vec![b'0']
                } else {
                    x.windows(y.len())
                        .position(|w| w == y)
                        .map(decimal)
                        .unwrap_or_else(|| b"-1".to_vec())
                }
            }
            "substr" => {
                let start = self.numeric(y, name)?;
                let len = if args.len() < 3 {
                    i32::MAX
                } else {
                    let Some(n) = self.numeric(z, name)? else {
                        return Ok(Expansion::Text(out));
                    };
                    n
                };
                let start = start.and_then(|n| usize::try_from(n).ok());
                if let Some(data) = start.and_then(|n| x.get(n..)) {
                    let len = usize::try_from(len).unwrap_or(0);
                    out.extend(&data[..len.min(data.len())])
                }
            }
            "translit" => out = strings::translit(x, y, z),
            "regexp" | "patsubst" => {
                let global = op == "patsubst";
                let replacement = if global {
                    Some(z)
                } else {
                    args.get(2).map(Vec::as_slice)
                };
                let mut notes = vec![];
                match strings::regex(global, x, y, replacement, &mut notes) {
                    Ok(v) => out = v,
                    Err(msg) => {
                        let colon: &[u8] = if global { b" `" } else { b": `" };
                        let msg = msg.as_bytes();
                        self.complain(&[b"bad regular expression", colon, y, b"': ", msg])?
                    }
                }
                for note in notes {
                    let zero = note.starts_with("\\0");
                    if !(zero && self.zero) {
                        self.warn(note.as_bytes())?;
                    }
                    self.zero |= zero;
                }
            }
            "format" => {
                let (text, notes) = strings::format(x, args.get(1..).unwrap_or_default());
                out = text;
                for note in notes {
                    match note {
                        strings::Note::Warning(s) => self.warn(&s)?,
                        strings::Note::Plain(s) => self.complain(&[&s])?,
                    }
                }
            }
            "traceon" | "traceoff" => {
                let on = op == "traceon";
                if args.is_empty() {
                    self.trace_all = on;
                    self.trace.clear()
                }
                for name in args {
                    if on {
                        self.trace.insert(name.clone());
                    } else {
                        self.trace.remove(name);
                    }
                }
            }
            "debugmode" => {
                let spec = args.first().map(Vec::as_slice);
                if !self.set_flags(spec.unwrap_or(b"-V")) {
                    self.complain(&[b"Debugmode: bad debug flags: `", x, b"'"])?;
                }
            }
            "debugfile" => {
                if x.is_empty() && !args.is_empty() {
                    self.debug = Box::new(io::sink());
                } else if let Err(e) = self.set_debug(x) {
                    let why = bu_diag::file_error(&e);
                    self.complain(&[b"cannot set debug file `", x, b"': ", why.as_bytes()])?;
                }
            }
            "sysval" => out = decimal(self.sysval),
            "syscmd" | "esyscmd" => {
                self.out.flush()?;
                let mut cmd = std::process::Command::new("/bin/sh");
                cmd.arg("-c").arg(OsStr::from_bytes(x));
                let status = if op == "esyscmd" {
                    cmd.stderr(std::process::Stdio::inherit())
                        .output()
                        .map(|result| {
                            out = result.stdout;
                            result.status
                        })
                } else {
                    cmd.status()
                };
                use std::os::unix::process::ExitStatusExt;
                self.sysval = status.map_or(127, |s| match s.signal() {
                    Some(signal) => signal << 8,
                    None => s.code().unwrap_or(127),
                });
            }
            "maketemp" | "mkstemp" => {
                let count = x.iter().rev().take_while(|&&b| b == b'X').count();
                if op == "maketemp" && self.traditional {
                    // The old macro only makes up a name, from the process ID.
                    self.complain(&[b"recommend using mkstemp instead"])?;
                    out = x[..x.len() - count].to_vec();
                    let digits = format!("{:0count$}", std::process::id());
                    out.extend(&digits.as_bytes()[digits.len() - count..]);
                    return Ok(Expansion::Text(out));
                }
                let prefix = &x[..x.len() - count.min(6)];
                use std::hash::{BuildHasher, RandomState};
                use std::os::unix::fs::OpenOptionsExt;
                let suffix = RandomState::new().hash_one(x) % 0x1000000;
                let path = [prefix, format!("{suffix:06x}").as_bytes()].concat();
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(OsStr::from_bytes(&path))
                {
                    Ok(_) => out = path,
                    Err(e) => {
                        let why = bu_diag::file_error(&e);
                        let what = b": cannot create tempfile `";
                        self.complain(&[name, what, x, b"': ", why.as_bytes()])?
                    }
                }
            }
            _ => return Err(io::Error::other("invalid builtin")),
        }
        Ok(Expansion::Text(out))
    }
    fn check_count(&mut self, op: &str, name: &[u8], args: &[Bytes]) -> Result<()> {
        let (least, most) = arity(op);
        if args.len() < least {
            self.warn(&[b"too few arguments to builtin `", name, b"'"].concat())
        } else if args.len() > most {
            self.warn(&[b"excess arguments to builtin `", name, b"' ignored"].concat())
        } else {
            Ok(())
        }
    }
    fn set_debug(&mut self, path: &[u8]) -> Result<()> {
        self.debug = if path.is_empty() {
            Box::new(io::stderr())
        } else {
            // What an earlier run or macro wrote there stays.
            let mut file = std::fs::OpenOptions::new();
            Box::new(
                file.append(true)
                    .create(true)
                    .open(OsStr::from_bytes(path))?,
            )
        };
        Ok(())
    }
    fn diagnostic(&mut self, msg: &[u8]) -> Result<()> {
        self.status = 1;
        self.complain(&[msg])
    }
    fn unreadable_stdin(&mut self) -> Result<()> {
        self.status = 1;
        self.out.flush()?;
        io::stderr().write_all(UNREADABLE_STDIN)
    }
    fn file_error(&mut self, path: &[u8], err: io::Error) -> Result<()> {
        self.status = 1;
        self.count_as_error();
        self.out.flush()?;
        Self::report_file_error(&self.here(), path, err)
    }
    fn report_file_error(at: &(Shared, usize), path: &[u8], err: io::Error) -> Result<()> {
        let mut text = b"m4:".to_vec();
        if at.1 > 0 {
            text.extend([&*at.0, b":", &decimal(at.1), b":"].concat());
        }
        let msg = bu_diag::file_error(&err);
        text.extend([b" cannot open `", path, b"': ", msg.as_bytes(), b"\n"].concat());
        io::stderr().write_all(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_include_resumes_at_the_caller() {
        for (op, status) in [("include", 1), ("sinclude", 0)] {
            let mut m = Processor::new(Vec::new(), false, false);
            m.process(b"stdin", format!("a\n{op}(`.')b\nc\n").as_bytes())
                .unwrap();
            assert_eq!(m.out, b"a\nb\nc\n");
            assert_eq!(m.status, status);
        }
    }

    #[test]
    fn rescanning_only_forwards_explicit_arguments() {
        let mut m = Processor::new(Vec::new(), false, false);
        m.process(
            b"stdin",
            b"define(`pair',`<$1,$2>')define(`name',`pair')name(`a,b',`\xff')",
        )
        .unwrap();
        assert_eq!(m.out, b"<,>");

        let mut m = Processor::new(Vec::new(), false, false);
        m.process(
            b"stdin",
            b"define(`pair',`<$1,$2>')define(`name',`pair($@)')name(`a,b',`\xff')",
        )
        .unwrap();
        assert_eq!(m.out, b"<a,b,\xff>");
    }

    #[test]
    fn diversion_is_literal_and_does_not_expand_twice() {
        let mut m = Processor::new(Vec::new(), false, false);
        m.process(
            b"stdin",
            b"divert(4)`answer'divert(0)define(`answer',42)undivert(4) answer",
        )
        .unwrap();
        assert_eq!(m.out, b"answer 42");
    }

    #[test]
    fn nesting_limit_stops_before_inner_evaluation() {
        let mut m = Processor::new(Vec::new(), false, false);
        m.limit = 2;
        assert!(m.process(b"stdin", b"incr(incr(incr(1)))").is_err());
    }
}
