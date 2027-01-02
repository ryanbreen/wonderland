//! The stack machine. Values of expressions, and the parameters of every
//! active function, share one stack. Calls are frames on a list of their
//! own, so awk recursion takes no native stack.
use super::{
    cli,
    code::{self, *},
    debugger::Debugger,
    exact::{self, Exact},
    folded,
    format::Format,
    held::{Held, LONG_TEXT},
    inplace::Edits,
    input::InputFiles,
    lint::Once,
    modules, parser, pattern,
    record::{Record, Span, Splitter},
    streams::{nameless, standard, Environment, Kind, Lost, Room, Separator, Streams, DEFAULTS},
    syntax,
    table::{Look, Table},
    trace, units,
    value::{
        integer, number, prefix, read_numbers_as, whole, Array, Numbers, Pieces, Shape, Text,
        Value, SHORT,
    },
    wildcard::Wildcard,
    ByteSlice, Flow, OsStringExt, Res,
};
use bu_num::{Context, Round};
use std::{
    cell::{Cell, OnceCell, RefCell},
    cmp::Ordering,
    collections::HashMap,
    ops::Range,
    rc::Rc,
};
use Value::*;

/// Where the caller resumes.
pub(super) struct Frame {
    pub(super) pc: usize,
    pub(super) base: usize,
    pub(super) function: usize,
    iters: usize,
    // Bytes of the strings that wait below, so that a growing one counts too.
    held: usize,
}
/// The return address of a call made by the machine and not by the program.
pub(super) const STOP: usize = usize::MAX;

/// Limit the memory that nested calls take.
const BUDGET: usize = 512 << 20;

/// A resolved left side of an assignment.
pub(super) enum Place {
    Global(usize),
    Special(u32),
    /// NR, FNR, or NF as an element of SYMTAB, which can be read and not be changed.
    Counted(u32),
    Local(usize),
    Field(usize),
    Item(Array, Value),
}

/// The subscripts that a loop has still to visit. The numbers come last.
struct Keys {
    keys: std::vec::IntoIter<Value>,
    numbers: std::vec::IntoIter<i64>,
    /// The numbers, if none is missing between the first and the last.
    run: std::ops::Range<i64>,
}

impl Keys {
    fn len(&self) -> usize {
        self.keys.len() + self.numbers.len() + (self.run.end - self.run.start) as usize
    }
    #[inline]
    fn next(&mut self) -> Option<Value> {
        if let Some(key) = self.keys.next() {
            return Some(key);
        }
        let n = self.numbers.next().or_else(|| self.run.next())?;
        Some(Value::integer(n))
    }
}

/// A time zone, and the value of TZ that names it.
type NamedZone = (Option<Vec<u8>>, Rc<bu_time::Zone>);

pub(super) struct Vm {
    pub(super) cfg: cli::Config,
    pub(super) code: Rc<Code>,
    /// The names of the global variables. The command line can add some.
    pub(super) names: Vec<String>,
    pub(super) globals: Vec<Value>,
    pub(super) counts: Vec<u64>,
    /// Has a warning named text that is not UTF-8?
    malformed: Cell<bool>,
    /// Were IGNORECASE and BINMODE assigned where they mean nothing?
    refused: [bool; 2],
    pub(super) stack: Vec<Value>,
    pub(super) frames: Vec<Frame>,
    pub(super) base: usize,
    held: usize,
    iters: Vec<Keys>,
    /// The arrays that lint watches, with their sizes and the numbers of loops around.
    watched: Vec<(Array, usize, usize)>,
    active: Vec<bool>,
    depth: usize,
    pub(super) at: usize,
    pub(super) record: Record,
    // Settings kept in the form in which they are used.
    mode: u32,
    pub(super) splitter: Splitter,
    pub(super) separator: Separator,
    pub(super) convfmt: Rc<Format>,
    pub(super) ofmt: Rc<Format>,
    pub(super) icase: bool,
    pub(super) lint: bool,
    /// What lint has said that it says only once.
    pub(super) noted: Cell<u32>,
    /// The rules for the end run.
    pub(super) ending: bool,
    /// The words for dates, once a program asks for one.
    pub(super) times: OnceCell<bu_time::Times>,
    /// How the locale writes numbers, once a program asks for it.
    pub(super) numbers: OnceCell<bu_nls::Numbers>,
    /// What PREC and ROUNDMODE ask for under -M, where arithmetic looks at more than a double.
    pub(super) exact: Option<Context>,
    plain: Plain,
    /// The value that ++ or -- replaced.
    before: f64,
    pub(super) fixed: Vec<Option<Rc<pattern::Pattern>>>,
    /// The patterns that decide which records the rules look at, once many records are there.
    /// It holds nothing if that is no use.
    pub(super) sieve: OnceCell<Option<pattern::Sieve>>,
    dynamic: HashMap<Vec<u8>, Rc<pattern::Pattern>>,
    last: Option<(Vec<u8>, Rc<pattern::Pattern>)>,
    pub(super) formats: HashMap<Vec<u8>, Rc<Format>>,
    pub(super) last_format: Option<(Vec<u8>, Rc<Format>)>,
    pub(super) seed: Value,
    /// How far the last time that mktime read was from UTC.
    pub(super) offset: std::cell::Cell<i64>,
    /// The zones in use, local and UTC, each with the name that it was read by.
    pub(super) zones: [RefCell<Option<NamedZone>>; 2],
    pub(super) rng: u64,
    pub(super) status: u8,
    pub(super) streams: Streams,
    pub(super) input: InputFiles,
    pub(super) edits: Edits,
    /// Buffers for text on its way elsewhere, and for fields.
    pub(super) scratch: Vec<u8>,
    pub(super) spans: Vec<Span>,
    spare: Vec<u8>,
    /// The last pattern of fnmatch().
    pub(super) wildcard: Option<Wildcard>,
    /// Whether a module that turns output around is there.
    pub(super) mirrors: bool,
    /// Buffers that nothing refers to.
    pool: Vec<Rc<Held>>,
    pub(super) debugger: Option<Box<Debugger>>,
    /// Where the debugger writes, while it runs statements or a condition of its user.
    pub(super) aside: Option<Rc<std::fs::File>>,
}

/// The array in V. A variable without a type becomes one.
#[inline]
pub(super) fn subscripted(v: &mut Value) -> Option<&Array> {
    match v {
        Arr(_) => {}
        Unset => *v = Arr(Array::default()),
        Pending(cell) => {
            let mut shape = cell.borrow_mut();
            if matches!(*shape, Shape::Open) {
                *shape = Shape::Table(Array::default());
            }
            let Shape::Table(a) = &*shape else {
                return None;
            };
            let a = a.clone();
            drop(shape);
            *v = Arr(a);
        }
        _ => return None,
    }
    match v {
        Arr(a) => Some(a),
        _ => None,
    }
}

/// Make V something that a function can turn into an array.
pub(super) fn argument(v: &mut Value) -> Value {
    if matches!(v, Unset) {
        *v = Pending(Rc::default());
    }
    // What a function made an array is one from here on.
    let made = matches!(v, Pending(_)).then(|| v.array()).flatten();
    if let Some(array) = made {
        *v = Arr(array);
    }
    v.clone()
}

#[inline]
fn update(m: Math, x: f64, y: f64) -> Option<f64> {
    Some(match m {
        Math::Add => x + y,
        Math::Sub => x - y,
        Math::Mul => x * y,
        Math::Pow => x.powf(y),
        _ if y == 0. => return None,
        Math::Div => x / y,
        Math::Rem => remainder(x, y),
    })
}

/// What computes with plain numbers.
#[derive(Clone, Copy)]
pub(super) enum Plain {
    /// Doubles.
    Any,
    /// Under -M, whole numbers, and with true also fractions.
    Exact(bool),
}

/// What an operand is, where it stands.
enum Direct<'a> {
    Text(&'a [u8]),
    Num(f64),
}

/// X M Y where both are plain numbers, and so is the result.
#[inline(always)]
fn quick(plain: Plain, m: Math, x: f64, y: f64) -> Option<f64> {
    match plain {
        Plain::Any => update(m, x, y),
        Plain::Exact(doubles) => exact::small(m, x, y, doubles),
    }
}

/// A M B under -M.
#[cold]
fn exact_math(m: Math, a: &Value, b: &Value, context: Context) -> Res<Value> {
    if let Some(v) = exact::with_doubles(m, a, b, context) {
        return Ok(v);
    }
    let (x, y) = (a.exact(context), b.exact(context));
    x.math(m, &y, context).map(Value::from).ok_or_else(|| {
        // Only fractions say more.
        let whole = |n: &Exact| matches!(n, Exact::Whole { .. });
        if m == Math::Rem && !(whole(&x) && whole(&y)) {
            "division by zero attempted in `%'".into()
        } else {
            "division by zero attempted".into()
        }
    })
}

#[cold]
fn exact_compare(cmp: Cmp, a: &Value, b: &Value, context: Context) -> bool {
    let order = a.exact(context).compare(&b.exact(context));
    // NaN is not even the same as itself.
    order.map_or(cmp == Cmp::Ne, |order| holds(cmp, order))
}

/// The remainder has the sign of X. Whole numbers need no long division.
#[inline]
fn remainder(x: f64, y: f64) -> f64 {
    match (whole(x), whole(y)) {
        (Some(a), Some(b)) if a > 0 && b != 0 => (a % b) as f64,
        // Larger ones too, whose remainder a double holds as well.
        _ if x > 0. && x < LARGE && y.abs() < LARGE && y as i64 as f64 == y && y != 0. => {
            let a = x as i64;
            if a as f64 == x {
                (a % y as i64) as f64
            } else {
                x % y
            }
        }
        _ => x % y,
    }
}
/// The first number that an i64 does not hold.
const LARGE: f64 = (1u64 << 63) as f64;

#[inline]
fn holds(cmp: Cmp, order: Ordering) -> bool {
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Gt => order.is_gt(),
        Cmp::Le => order.is_le(),
        Cmp::Ge => order.is_ge(),
    }
}
#[inline]
fn compares(cmp: Cmp, x: f64, y: f64) -> bool {
    match cmp {
        Cmp::Eq => x == y,
        Cmp::Ne => x != y,
        Cmp::Lt => x < y,
        Cmp::Gt => x > y,
        Cmp::Le => x <= y,
        Cmp::Ge => x >= y,
    }
}

/// Bind LOOK to the subscript that VALUE spells. HOLD keeps its text alive.
macro_rules! look {
    ($vm:expr, $value:expr, $hold:ident) => {
        match &$value {
            Num(n) if Look::number(*n).is_some() => Look::number(*n).unwrap_or(Look::Int(0)),
            v => {
                $hold = $vm.text(v)?;
                Look::text(&$hold)
            }
        }
    };
}
pub(super) use look;

impl Place {
    /// The global variable in SLOT.
    fn of(slot: usize) -> Self {
        if slot < SPECIAL.len() {
            Self::Special(slot as u32)
        } else {
            Self::Global(slot)
        }
    }
}

impl Vm {
    pub(super) fn new(cfg: cli::Config, program: &parser::Program) -> Result<Self, (u8, String)> {
        let numbers = if cfg.posix {
            Numbers::Posix
        } else if cfg.non_decimal {
            Numbers::NonDecimal
        } else {
            Numbers::Decimal
        };
        read_numbers_as(numbers, cfg.big);
        let mut code = code::compile(program, &cfg, &[], None)?;
        let mut vm = Self {
            globals: vec![Unset; code.names.len()],
            names: std::mem::take(&mut code.names),
            counts: vec![0; code.counts.len()],
            malformed: Cell::new(false),
            refused: [false; 2],
            active: vec![false; code.ranges],
            fixed: vec![None; code.regexes.len()],
            sieve: OnceCell::new(),
            code: Rc::new(code),
            stack: Vec::new(),
            frames: Vec::new(),
            base: 0,
            held: 0,
            iters: Vec::new(),
            watched: Vec::new(),
            depth: 0,
            at: usize::MAX,
            record: Record::new(cfg.bytes),
            mode: FS,
            splitter: if cfg.csv {
                Splitter::Csv
            } else {
                Splitter::Space
            },
            separator: if cfg.csv {
                Separator::Csv
            } else {
                Separator::Byte(b'\n')
            },
            convfmt: Rc::default(),
            ofmt: Rc::default(),
            icase: false,
            lint: false,
            noted: Cell::new(0),
            ending: false,
            times: OnceCell::new(),
            numbers: OnceCell::new(),
            exact: None,
            plain: Plain::Any,
            before: 0.,
            dynamic: HashMap::new(),
            last: None,
            formats: HashMap::new(),
            last_format: None,
            seed: Num(1.),
            offset: Default::default(),
            zones: Default::default(),
            rng: 1,
            status: 0,
            streams: Streams::new(!cfg.traditional && !cfg.posix),
            input: InputFiles::default(),
            edits: Edits::default(),
            scratch: Vec::new(),
            spans: Vec::new(),
            spare: Vec::new(),
            wildcard: None,
            mirrors: false,
            pool: Vec::new(),
            debugger: None,
            aside: None,
            cfg,
        };
        for (slot, text) in [
            (FS, " "),
            (OFS, " "),
            (RS, "\n"),
            (ORS, "\n"),
            (SUBSEP, "\x1c"),
            (CONVFMT, "%.6g"),
            (OFMT, "%.6g"),
            (FPAT, "[^[:space:]]+"),
            (FILENAME, ""),
            (RT, ""),
            (ERRNO, ""),
            (FIELDWIDTHS, ""),
            (ROUNDMODE, "N"),
            (TEXTDOMAIN, "messages"),
        ] {
            vm.globals[slot as usize] = Value::text(text.as_bytes());
        }
        for slot in [
            NR, FNR, NF, ARGIND, IGNORECASE, RSTART, RLENGTH, BINMODE, LINT,
        ] {
            vm.globals[slot as usize] = Num(0.);
        }
        vm.convfmt = vm.format_of(b"%.6g").map_err(|_| (2, String::new()))?;
        vm.ofmt = vm.convfmt.clone();
        vm.globals[PREC as usize] = Num(53.);
        if vm.cfg.big {
            vm.exact = Some(Context::new(53, Round::Nearest));
            vm.plain = Plain::Exact(true);
        }
        vm.globals[ARGC as usize] = Num(vm.cfg.args.len() as f64);
        let mut argv = Table::default();
        for (i, s) in vm.cfg.args.iter().enumerate() {
            argv.insert(Look::Int(i as i64), Value::input(s));
        }
        let mut environ = Table::default();
        let mut defaults = Vec::new();
        for (k, v) in DEFAULTS {
            let buf: Rc<[u8]> = v.as_bytes().into();
            defaults.push(buf.clone());
            environ.set(k.as_bytes(), Whole { input: true, buf });
        }
        for (k, v) in std::env::vars_os() {
            environ.set(&k.into_vec(), Value::input(&v.into_vec()));
        }
        for (slot, table) in [(ARGV, argv), (ENVIRON, environ)] {
            vm.globals[slot as usize] = Arr(Rc::new(RefCell::new(table)));
        }
        if let (Arr(table), false) = (&vm.globals[ENVIRON as usize], vm.cfg.posix) {
            vm.streams.environ = Environment {
                table: Some(table.clone()),
                defaults,
            };
        }
        if !vm.cfg.traditional {
            let info = Rc::new(RefCell::new(vm.process()));
            vm.globals[PROCINFO as usize] = Arr(info);
        }
        Ok(vm)
    }

    /// How often each part of the program ran.
    pub(super) fn profile(&self) -> super::pretty::Counts {
        let counts = self.code.counts.iter().zip(&self.counts);
        counts
            .filter(|(_, n)| **n > 0)
            .map(|(k, n)| (*k, *n))
            .collect()
    }
    fn slot(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }
    /// The value of a global variable, if there is one of this name.
    pub(super) fn get(&self, name: &str) -> Value {
        self.slot(name)
            .map_or(Unset, |slot| self.globals[slot].clone())
    }
    /// Assign a variable named on the command line.
    pub(super) fn set(&mut self, name: &str, v: Value) -> Res<()> {
        match self.slot(name) {
            Some(slot) => self.write(Place::of(slot), v),
            None => {
                self.names.push(name.to_owned());
                self.globals.push(v);
                Ok(())
            }
        }
    }
    /// The source line of the last operation.
    fn line(&self) -> usize {
        self.code.line(self.at)
    }
    /// Name no line of the program in messages.
    pub(super) fn leave_line(&mut self) {
        self.at = usize::MAX;
    }
    /// The program's name, and the line it has come to.
    fn spot(&self) -> String {
        let name = self.cfg.name();
        match self.line() {
            0 => format!("{name}: "),
            line => format!("{name}: {}: ", self.cfg.place(line)),
        }
    }
    pub(super) fn warn(&self, text: &str) {
        // What was printed before comes first where both go to one file.
        self.streams.settle();
        bu_sys::eprintln!("{}warning: {text}", self.record_spot());
    }
    /// Look for bytes that are no character in S, the text of V. A long one is looked at once.
    pub(super) fn check_value(&self, v: &Value, s: &[u8]) {
        let valid = |(held, text): (&Held, Range<usize>)| held.is_valid(text);
        if !self.malformed.get() && !self.cfg.bytes && !v.place().is_some_and(valid) {
            self.check_characters(s);
        }
    }
    /// Say once that S, whose characters are to be counted, has other bytes too.
    pub(super) fn check_characters(&self, s: &[u8]) {
        if !self.malformed.get()
            && !self.cfg.bytes
            && !s.is_ascii()
            && std::str::from_utf8(s).is_err()
        {
            self.malformed.set(true);
            self.warn(
                "Invalid multibyte data detected. \
                 There may be a mismatch between your data and your locale",
            );
        }
    }
    /// The start of a fatal message. A program that has ended is at no line.
    pub(super) fn fatal(&self, ended: bool) -> String {
        if ended {
            return format!("{}: {}fatal: ", self.cfg.name(), self.record_place());
        }
        format!("{}fatal: ", self.record_spot())
    }
    pub(super) fn lost_output(&self, why: &str) {
        let (name, record) = (self.cfg.name(), self.record_place());
        bu_sys::eprintln!("{name}: {record}warning: error writing standard output: {why}");
    }
    /// The program's name, its line, and the record that was read.
    fn record_spot(&self) -> String {
        format!("{}{}", self.spot(), self.record_place())
    }
    pub(super) fn record_place(&self) -> String {
        let fnr = self.globals[FNR as usize].num();
        // Between two files there is no record.
        let between = self.at == usize::MAX;
        if fnr > 0. && !between {
            let file = self.globals[FILENAME as usize].plain();
            format!("(FILENAME={} FNR={fnr}) ", file.diagnostic())
        } else {
            String::new()
        }
    }

    // Text and numbers.

    /// The text of V, with CONVFMT for a number with a fraction.
    #[inline]
    pub(super) fn text<'v>(&self, v: &'v Value) -> Res<Text<'v>> {
        self.text_as(v, false)
    }
    #[inline]
    pub(super) fn text_as<'v>(&self, v: &'v Value, output: bool) -> Res<Text<'v>> {
        if let Some(s) = v.bytes() {
            return Ok(Text::Ref(s));
        }
        match v {
            Num(n) => {
                if let Some(i) = whole(*n) {
                    return Ok(integer(i));
                }
                if n.is_finite() && n.fract() != 0. {
                    return self.number_text(v, output);
                }
                Ok(number(*n))
            }
            Big(n) if n.has_fraction() => self.number_text(v, output),
            Big(n) => Ok(n.digits()),
            Bool(_) => Ok(v.plain()),
            Arr(_) | Pending(_) if v.array().is_some() => {
                Err("attempt to use array in a scalar context".into())
            }
            _ => Ok(Text::Ref(b"")),
        }
    }
    fn math(&self, m: Math, a: &Value, b: &Value, assigned: bool) -> Res<Value> {
        if let Some(context) = self.exact {
            return exact_math(m, a, b, context);
        }
        update(m, a.num(), b.num()).map(Num).ok_or_else(|| {
            match (m, assigned) {
                (Math::Div, false) => "division by zero attempted",
                (Math::Div, true) => "division by zero attempted in `/='",
                (_, false) => "division by zero attempted in `%'",
                (_, true) => "division by zero attempted in `%='",
            }
            .into()
        })
    }
    /// V as a number, or MINUS it. The sign of a zero changes too.
    fn signed(&self, v: &Value, minus: bool) -> Value {
        let Some(context) = self.exact else {
            let n = v.num();
            return Num(if minus { -n } else { n });
        };
        match v {
            Num(n) if minus && *n != 0. && n.trunc() == *n => Num(-n),
            _ if minus => v.exact(context).minus().plus(context).into(),
            _ => v.exact(context).plus(context).into(),
        }
    }
    fn compare(&self, cmp: Cmp, a: &Value, b: &Value) -> Res<bool> {
        // A typed pattern is 0 beside a number and another one, and its text beside all else.
        let typed = matches!(a, Pattern(_)) || matches!(b, Pattern(_));
        let number = |v: &Value| match v {
            Num(_) | Big(_) | Bool(_) | Pattern(_) => true,
            _ => !typed && (v.bytes().is_none() || v.is_input()),
        };
        if number(a) && number(b) {
            if let (Some(x), Some(y)) = (a.numeric(), b.numeric()) {
                if let Some(context) = self.exact {
                    return Ok(exact_compare(cmp, a, b, context));
                }
                return Ok(compares(cmp, x, y));
            }
        }
        let (a, b) = (self.text(a)?, self.text(b)?);
        let order = if self.icase {
            folded(&a, &self.cfg).cmp(folded(&b, &self.cfg))
        } else {
            a.cmp(&b)
        };
        Ok(holds(cmp, order))
    }
    #[inline]
    fn satisfies(&self, cmp: Cmp, a: &Value, b: &Value) -> Res<bool> {
        if let (Num(x), Num(y)) = (a, b) {
            return Ok(compares(cmp, *x, *y));
        }
        // Most strings differ in length, which settles equality.
        if let (Cmp::Eq | Cmp::Ne, false, Some(x), Some(y)) =
            (cmp, self.icase, a.bytes(), b.bytes())
        {
            let typed = matches!((a, b), (Pattern(_), Pattern(_)));
            if !typed && (!a.is_input() || !b.is_input()) {
                return Ok((x == y) == (cmp == Cmp::Eq));
            }
        }
        self.compare(cmp, a, b)
    }

    // Regular expressions.

    /// The parser has already warned about a FIXED pattern.
    fn build(&self, s: &[u8], fixed: bool) -> Res<Rc<pattern::Pattern>> {
        let warn = |text: &str| {
            if !fixed {
                self.warn(text);
            }
        };
        pattern::Pattern::build(s, &self.cfg, self.icase, warn)
            .map(Rc::new)
            .map_err(|e| format!("invalid regexp: {e}").into())
    }
    pub(super) fn dynamic(&mut self, s: &[u8]) -> Res<Rc<pattern::Pattern>> {
        if let Some((text, re)) = &self.last {
            if text == s {
                return Ok(re.clone());
            }
        }
        let re = match self.dynamic.get(s) {
            Some(re) => re.clone(),
            None => {
                let re = self.build(s, false)?;
                if self.dynamic.len() >= 500 {
                    self.dynamic.clear();
                }
                self.dynamic.insert(s.to_vec(), re.clone());
                re
            }
        };
        self.last = Some((s.to_vec(), re.clone()));
        Ok(re)
    }
    /// A pattern between slashes, or the text on the stack.
    pub(super) fn regex(&mut self, regex: Regex) -> Res<Rc<pattern::Pattern>> {
        match regex {
            Regex::Fixed(i) => {
                if let Some(Some(re)) = self.fixed.get(i as usize) {
                    return Ok(re.clone());
                }
                let re = self.build(&self.code.regexes[i as usize], true)?;
                self.fixed[i as usize] = Some(re.clone());
                Ok(re)
            }
            Regex::Dynamic => {
                let v = self.pop();
                self.dynamic_of(&v)
            }
        }
    }
    pub(super) fn dynamic_of(&mut self, v: &Value) -> Res<Rc<pattern::Pattern>> {
        let text = self.text(v)?;
        self.dynamic(&text)
    }
    #[inline]
    fn matches(&self, re: &pattern::Pattern, s: &[u8]) -> Res<bool> {
        re.is_match(s)
    }

    // Settings.

    /// Warn once that --traditional does not have the variable NAME.
    fn without_effect(&mut self, which: usize, name: &str) {
        if self.cfg.traditional && !std::mem::replace(&mut self.refused[which], true) {
            self.warn(&format!("`{name}' is a gawk extension"));
        }
    }
    fn set_special(&mut self, slot: u32, v: Value) -> Res<()> {
        self.check_scalar(slot as usize)?;
        match slot {
            NF => return self.set_nf(v.num()),
            // The current record keeps the separators it was read with.
            FS | FPAT | FIELDWIDTHS | RS | IGNORECASE => self.record.find_all(&self.splitter)?,
            OFS => self.build_record()?,
            _ => {}
        }
        self.globals[slot as usize] = v.kept();
        if self.lint {
            self.setting(slot)?;
        }
        match slot {
            FS | FPAT | FIELDWIDTHS if slot == FS || !self.cfg.traditional => {
                self.mode = slot;
                if let Arr(a) = &self.globals[PROCINFO as usize] {
                    let name = Value::text(SPECIAL[slot as usize].as_bytes());
                    a.borrow_mut().set(b"FS", name);
                }
                self.set_splitter()?;
            }
            RS => {
                self.set_separator()?;
                self.set_splitter()?;
            }
            BINMODE => self.without_effect(1, "BINMODE"),
            IGNORECASE => {
                self.without_effect(0, "IGNORECASE");
                let on = self.globals[slot as usize].truth(self.exact) && !self.cfg.traditional;
                if on != self.icase {
                    self.icase = on;
                    self.fixed.fill(None);
                    self.sieve = OnceCell::new();
                    self.dynamic.clear();
                    self.last = None;
                    self.set_separator()?;
                    self.set_splitter()?;
                }
            }
            CONVFMT | OFMT => {
                let value = self.globals[slot as usize].clone();
                let format = self.format_of(&value.plain())?;
                if slot == OFMT {
                    self.ofmt = format;
                } else {
                    self.convfmt = format;
                }
            }
            LINT => {
                let on = self.globals[slot as usize].truth(self.exact);
                if self.lint && !on {
                    self.warn("turning off `--lint' due to assignment to `LINT'");
                }
                self.lint = on;
            }
            PREC | ROUNDMODE => {
                let Some(context) = self.exact else {
                    return Ok(());
                };
                let v = &self.globals[slot as usize];
                let text = self.text(v)?;
                let name = if slot == PREC { "PREC" } else { "ROUNDMODE" };
                match exact::setting(name, &text, v.num(), context) {
                    Some(context) => {
                        let context = context?;
                        self.exact = Some(context);
                        self.plain = Plain::Exact(exact::is_double(context));
                    }
                    None => self.warn(&format!("{name} value `{}' is invalid", text.diagnostic())),
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn plain_global(&self, slot: u32) -> Vec<u8> {
        self.globals[slot as usize].plain().to_vec()
    }
    fn set_splitter(&mut self) -> Res<()> {
        if self.cfg.csv {
            return Ok(());
        }
        let spec = self.plain_global(self.mode);
        let typed = self.globals[self.mode as usize].is_pattern();
        self.splitter = match self.mode {
            FIELDWIDTHS => Splitter::widths(&syntax(&spec))?,
            FPAT => Splitter::Content(self.dynamic(&spec)?),
            _ if typed => Splitter::Regex(self.dynamic(&spec)?),
            _ => {
                let paragraph = matches!(self.separator, Separator::Paragraph);
                if spec.is_empty() && self.cfg.traditional {
                    // No character is empty, so the record stays whole.
                    Splitter::Char(spec, paragraph)
                } else {
                    self.splitter_for(&spec, paragraph)?
                }
            }
        };
        Ok(())
    }
    /// How a string in place of FS divides a text.
    pub(super) fn splitter_for(&mut self, spec: &[u8], paragraph: bool) -> Res<Splitter> {
        Ok(match spec {
            b" " => Splitter::Space,
            [] => Splitter::Every,
            // In UTF-8 any other byte can be part of a character.
            [b] if b.is_ascii() || self.cfg.bytes => Splitter::Byte(*b, paragraph),
            _ if units(spec, self.cfg.bytes).nth(1).is_none() => {
                Splitter::Char(spec.to_vec(), paragraph)
            }
            _ => Splitter::Regex(self.dynamic(spec)?),
        })
    }
    /// Whether the value of RS is a text that matches only itself.
    fn is_literal(&self, rs: &[u8]) -> bool {
        !matches!(self.globals[RS as usize], Pattern(_))
            && !self.icase
            && !rs.iter().any(|b| br"\^$.[]|()*+?{}".contains(b))
    }
    fn set_separator(&mut self) -> Res<()> {
        if self.cfg.csv {
            return Ok(());
        }
        let rs = self.plain_global(RS);
        let first = units(&rs, self.cfg.bytes).next().map_or(0, |c| c.width());
        let long = first < rs.len() || matches!(self.globals[RS as usize], Pattern(_));
        self.separator = match rs.as_slice() {
            [] => Separator::Paragraph,
            // Nothing that follows can make these longer, so the record is over at once.
            _ if long && !self.cfg.traditional && self.is_literal(&rs) => {
                Separator::Text(rs.to_vec())
            }
            _ if long && !self.cfg.traditional => Separator::Regex(self.dynamic(&rs)?),
            [b, ..] if b.is_ascii() || self.cfg.bytes => Separator::Byte(*b),
            _ => Separator::Text(rs[..first].to_vec()),
        };
        Ok(())
    }

    // The record.

    /// Join the fields when one of them has changed.
    pub(super) fn build_record(&mut self) -> Res<()> {
        if !self.record.is_stale() {
            return Ok(());
        }
        let (fields, ofs) = self.record.parts();
        let ofs = ofs.plain();
        let mut text = std::mem::take(&mut self.spare);
        text.clear();
        for (i, v) in fields.iter().enumerate() {
            if i > 0 {
                text.extend_from_slice(&ofs);
            }
            text.extend_from_slice(&self.text(v)?);
        }
        self.record.rebuilt(&mut text);
        self.spare = text;
        Ok(())
    }
    /// Replace $0 by the text in TEXT, which gets another buffer.
    pub(super) fn set_record(&mut self, text: &mut Vec<u8>) {
        self.record.load(text);
    }
    fn set_nf(&mut self, n: f64) -> Res<()> {
        if n < 0. {
            return Err("NF set to negative value".into());
        }
        if !(0. ..=10_000_000.).contains(&n) {
            return Err("invalid value assigned to NF".into());
        }
        let ofs = self.globals[OFS as usize].clone();
        if self.lint {
            self.fields_used()?;
            if (n as usize) < self.record.count(&self.splitter)? && self.first(Once::Fewer, 0) {
                self.remark("decrementing NF is not portable to many awk versions")?;
            }
        }
        let fields = self.record.fields(&self.splitter, ofs)?;
        fields.resize(n as usize, Absent);
        Ok(())
    }
    #[inline]
    pub(super) fn field(&mut self, i: usize) -> Res<Value> {
        let v = self.field_value(i)?;
        if self.lint {
            self.field_read(i, &v)?;
        }
        Ok(v)
    }
    #[inline]
    fn field_value(&mut self, i: usize) -> Res<Value> {
        if i > 0 {
            return self.record.field(i, &self.splitter);
        }
        self.build_record()?;
        Ok(self.record.value())
    }
    fn field_index(&self, v: &Value) -> Res<usize> {
        let n = v.num();
        if self.lint {
            self.field_named(v)?;
        }
        if (0. ..=10_000_000.).contains(&n) {
            return Ok(n as usize);
        }
        Err(if n < 0. {
            format!("attempt to access field {}", n.trunc())
        } else {
            "invalid field index".into()
        }
        .into())
    }

    // Variables.

    #[inline]
    pub(super) fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or_default()
    }
    fn local_name(&self, i: usize) -> &str {
        self.frames
            .last()
            .and_then(|f| self.code.functions[f.function].params.get(i))
            .map_or("", String::as_str)
    }
    #[cold]
    fn array_misused(&self, place: &Place) -> Flow {
        format!(
            "attempt to use array `{}' in a scalar context",
            self.describe(place)
        )
        .into()
    }
    pub(super) fn describe(&self, place: &Place) -> String {
        match place {
            Place::Global(slot) => self.names[*slot].clone(),
            Place::Special(slot) | Place::Counted(slot) => SPECIAL[*slot as usize].to_owned(),
            Place::Local(at) => {
                let name = self.local_name(at - self.base);
                let origins = self.stack[*at].array().map(|array| self.origins(&array));
                match origins.filter(|names| !names.is_empty()) {
                    Some(names) => format!("{name} (from {})", names.join(", from ")),
                    None => name.to_owned(),
                }
            }
            Place::Field(i) => format!("${i}"),
            Place::Item(array, key) => {
                let name = self.array_name(array);
                let key = self.text(key).unwrap_or_else(|_| key.plain());
                format!("{name}[\"{}\"]", key.diagnostic())
            }
        }
    }
    /// What ARRAY is called here.
    pub(super) fn array_name(&self, array: &Array) -> String {
        let name = self.parameter(self.frames.len(), array);
        name.or_else(|| self.owner(array)).unwrap_or_default()
    }
    /// What the callers of this function call ARRAY, the nearest first.
    fn origins(&self, array: &Array) -> Vec<String> {
        let above = (1..self.frames.len()).rev();
        let mut names: Vec<_> = above
            .map_while(|level| self.parameter(level, array))
            .collect();
        names.extend(self.owner(array));
        names
    }
    /// The parameter that ARRAY is in the function of the frame LEVEL, counted from 1.
    fn parameter(&self, level: usize, array: &Array) -> Option<String> {
        let function = &self.code.functions[self.frames.get(level.checked_sub(1)?)?.function];
        let base = self.frames.get(level).map_or(self.base, |f| f.base);
        let i = self.stack[base..]
            .iter()
            .take(function.params.len())
            .position(|v| v.array().is_some_and(|a| Rc::ptr_eq(&a, array)))?;
        Some(function.params[i].clone())
    }
    /// The global variable that ARRAY is, or the element of one.
    pub(super) fn owner(&self, array: &Array) -> Option<String> {
        fn within(name: &str, v: &Value, array: &Array) -> Option<String> {
            let table = v.array()?;
            if Rc::ptr_eq(&table, array) {
                return Some(name.to_owned());
            }
            // The array itself can be in use.
            let table = table.try_borrow().ok()?;
            let mut inner = table
                .iter()
                .filter(|(_, v)| matches!(v, Arr(_) | Pending(_)));
            let found = inner.find_map(|(key, v)| {
                within(&format!("{name}[\"{}\"]", syntax(&key.spelled())), v, array)
            });
            found
        }
        let mut all = self.names.iter().zip(&self.globals);
        all.find_map(|(name, v)| within(name, v, array))
    }
    #[inline]
    fn check_scalar(&mut self, slot: usize) -> Res<()> {
        let v = &mut self.globals[slot];
        if matches!(v, Arr(_) | Pending(_)) {
            if v.array().is_some() {
                return Err(self.array_misused(&Place::Global(slot)));
            }
            v.settle();
        }
        Ok(())
    }
    /// The value of a variable that is neither a number nor a string.
    #[cold]
    #[inline(never)]
    fn unusual(&self, v: &Value, place: &Place) -> Res<Value> {
        if v.array().is_some() {
            return Err(self.array_misused(place));
        }
        if self.lint && !matches!(place, Place::Item(..)) {
            let kind = match place {
                Place::Local(_) => "argument",
                _ => "variable",
            };
            let name = self.describe(place);
            let msg = format!("reference to uninitialized {kind} `{name}'");
            self.remark(&msg)?;
        }
        Ok(Blank)
    }
    /// Whether what --lint finds is an error.
    pub(super) fn lint_fatal(&self) -> bool {
        &*self.globals[LINT as usize].plain() == b"fatal"
    }
    /// Say what lint found.
    pub(super) fn remark(&self, text: &str) -> Res<()> {
        if self.lint_fatal() {
            return Err(text.into());
        }
        self.warn(text);
        Ok(())
    }
    #[inline]
    fn scalar(&self, v: &Value, place: impl FnOnce() -> Place) -> Res<Value> {
        match v {
            Num(n) => Ok(Num(*n)),
            Unset | Arr(_) | Pending(_) => self.unusual(v, &place()),
            Blank if self.lint => self.unusual(v, &place()),
            _ => Ok(v.clone()),
        }
    }
    /// Read a variable, which makes it a scalar.
    #[inline]
    fn global(&mut self, slot: usize) -> Res<Value> {
        let v = self.scalar(&self.globals[slot], || Place::Global(slot))?;
        if matches!(v, Blank) {
            self.globals[slot].settle();
        }
        Ok(v)
    }
    #[inline]
    fn local(&mut self, at: usize) -> Res<Value> {
        let v = self.scalar(&self.stack[at], || Place::Local(at))?;
        if matches!(v, Blank) {
            self.stack[at].settle();
        }
        Ok(v)
    }
    /// A variable is asked for its type or its length, which leaves it without a type.
    fn untyped(&self, place: &Place) -> Res<()> {
        let v = match place {
            Place::Global(slot) => &self.globals[*slot],
            Place::Local(at) => &self.stack[*at],
            _ => return Ok(()),
        };
        if self.lint && v.is_unset() {
            self.unusual(v, place)?;
        }
        Ok(())
    }
    fn global_array(&mut self, slot: usize) -> Res<Array> {
        if let Some(a) = subscripted(&mut self.globals[slot]) {
            return Ok(a.clone());
        }
        Err(self.scalar_misused("", &self.names[slot]))
    }
    fn local_array(&mut self, i: u32) -> Res<Array> {
        if let Some(a) = subscripted(&mut self.stack[self.base + i as usize]) {
            return Ok(a.clone());
        }
        Err(self.scalar_misused("parameter ", self.local_name(i as usize)))
    }
    /// The error of an operation that wants the scalar NAME to be an array.
    #[cold]
    pub(super) fn scalar_misused(&self, kind: &str, name: &str) -> Flow {
        match self.code.wanted.get(&self.at) {
            Some(text) => text.as_str().into(),
            None => format!("attempt to use scalar {kind}`{name}' as an array").into(),
        }
    }
    pub(super) fn pop_array(&mut self) -> Array {
        match self.pop() {
            Arr(array) => array,
            v => v.array().unwrap_or_default(),
        }
    }

    /// The array in the element KEY of ARRAY, which is to lose an element, or nothing.
    fn found(&self, array: &Array, key: &Value) -> Res<Value> {
        let hold;
        let look = look!(self, key, hold);
        let inner = array.borrow().get(look).cloned();
        match inner {
            Some(inner @ Arr(_)) => Ok(inner),
            Some(_) => {
                let name = self.describe(&Place::Item(array.clone(), key.clone()));
                Err(self.scalar_misused("", &name))
            }
            None => {
                if self.lint {
                    self.not_there(array, key)?;
                }
                Ok(Unset)
            }
        }
    }
    #[cold]
    fn not_there(&self, array: &Array, key: &Value) -> Res<()> {
        let (name, key) = (self.array_name(array), key.plain());
        let key = key.diagnostic();
        self.remark(&format!("delete: index `{key}' not in array `{name}'"))
    }

    /// The slot of the variable that the text on the stack names.
    fn symbol(&mut self, assigned: bool) -> Res<usize> {
        let id = self.pop();
        let id = syntax(&self.text(&id)?);
        self.slot(&id).ok_or_else(|| {
            if assigned {
                return "cannot assign to arbitrary elements of SYMTAB".into();
            }
            format!("reference to uninitialized element `SYMTAB[\"{id}\"] is not allowed'").into()
        })
    }
    /// Take the operands of TARGET from the stack.
    pub(super) fn place(&mut self, target: Target) -> Res<Place> {
        Ok(match target {
            Target::Global(i) => Place::Global(i as usize),
            Target::Special(i) => Place::Special(i),
            Target::Local(i) => Place::Local(self.base + i as usize),
            Target::Field => {
                let i = self.pop();
                Place::Field(self.field_index(&i)?)
            }
            Target::GlobalItem(i) => {
                let key = self.pop();
                Place::Item(self.global_array(i as usize)?, key)
            }
            Target::LocalItem(i) => {
                let key = self.pop();
                Place::Item(self.local_array(i)?, key)
            }
            Target::Item => {
                let key = self.pop();
                Place::Item(self.pop_array(), key)
            }
            Target::ItemOf(_) => unreachable!("`with_key` changes it"),
            Target::Symbol => match Place::of(self.symbol(true)?) {
                Place::Special(slot @ (NR | FNR | NF)) => Place::Counted(slot),
                place => place,
            },
        })
    }
    pub(super) fn read(&mut self, place: &Place) -> Res<Value> {
        match place {
            Place::Global(slot) => self.global(*slot),
            Place::Special(slot) | Place::Counted(slot) => self.special(*slot),
            Place::Local(at) => self.local(*at),
            Place::Field(i) => self.field(*i),
            Place::Item(array, key) => {
                if self.lint {
                    self.new_item(array, key, true)?;
                }
                let hold;
                let look = look!(self, key, hold);
                let mut table = array.borrow_mut();
                let v = &*table.entry(look);
                self.scalar(v, || Place::Item(array.clone(), key.clone()))
            }
        }
    }
    pub(super) fn write(&mut self, place: Place, v: Value) -> Res<()> {
        match place {
            Place::Global(slot) => {
                if matches!(self.globals[slot], Arr(_) | Pending(_)) {
                    self.check_scalar(slot)?;
                }
                self.globals[slot] = v.kept();
            }
            Place::Special(slot) => self.set_special(slot, v)?,
            Place::Counted(_) => {}
            Place::Local(at) => {
                if matches!(self.stack[at], Arr(_) | Pending(_)) {
                    if self.stack[at].array().is_some() {
                        return Err(self.array_misused(&Place::Local(at)));
                    }
                    self.stack[at].settle();
                }
                self.stack[at] = v.kept();
            }
            Place::Field(0) => {
                let mut text = self.text(&v)?.to_vec();
                self.set_record(&mut text);
            }
            Place::Field(i) => {
                if self.lint {
                    self.fields_used()?;
                }
                let ofs = self.globals[OFS as usize].clone();
                let counted = self.record.counted;
                let fields = self.record.fields(&self.splitter, ofs)?;
                let within = i < fields.len();
                if fields.len() < i {
                    fields.resize(i, Absent);
                }
                fields[i - 1] = v.kept();
                self.record.counted = counted || !within;
            }
            Place::Item(array, key) => {
                if self.lint {
                    self.new_item(&array, &key, false)?;
                }
                let hold;
                let look = look!(self, key, hold);
                let mut table = array.borrow_mut();
                let slot = table.entry(look);
                if matches!(slot, Arr(_) | Pending(_)) {
                    if slot.array().is_some() {
                        drop(table);
                        return Err(self.array_misused(&Place::Item(array, key)));
                    }
                    slot.settle();
                }
                *slot = v.kept();
            }
        }
        Ok(())
    }
    #[inline]
    fn special(&mut self, slot: u32) -> Res<Value> {
        if slot == NF {
            // Measured: the fields were used before if their number is known.
            if self.lint && !self.record.counted {
                self.fields_used()?;
            }
            return Ok(Num(self.record.count(&self.splitter)? as f64));
        }
        self.scalar(&self.globals[slot as usize], || Place::Special(slot))
    }
    /// The last N values joined, with a separator between them.
    fn join(&mut self, n: usize, separator: Option<u32>) -> Res<()> {
        let base = self.stack.len() - n;
        let size = |v: &Value| v.bytes().map_or(0, <[u8]>::len);
        let size = self.stack[base..].iter().map(size).sum();
        let v = self.made(size, |vm, out| {
            for (i, v) in vm.stack[base..].iter().enumerate() {
                if let (Some(slot), true) = (separator, i > 0) {
                    out.extend_from_slice(&vm.globals[slot as usize].plain());
                }
                match v.bytes() {
                    Some(s) => out.extend_from_slice(s),
                    None => out.extend_from_slice(&vm.text(v)?),
                }
            }
            Ok(())
        })?;
        self.stack.truncate(base);
        self.stack.push(v);
        Ok(())
    }
    // Operations that take their operands from where they are. Each gives nothing if a value
    // is not a plain one, and then the operands are pushed and the work is done as usual.

    /// Push the value of an operand.
    #[cold]
    #[inline(never)]
    fn push(&mut self, code: &Code, op: Op) -> Res<()> {
        let v = match op {
            Op::Num(n) => Num(n),
            Op::Const(i) => code.values[i as usize].clone(),
            Op::Global(i) => self.global(i as usize)?,
            Op::Local(i) => self.local(self.base + i as usize)?,
            Op::Field(i) => self.field(i as usize)?,
            Op::FieldGlobal(i) => {
                let i = self.global(i as usize)?;
                self.field(self.field_index(&i)?)?
            }
            Op::FieldLocal(i) => {
                let i = self.local(self.base + i as usize)?;
                self.field(self.field_index(&i)?)?
            }
            Op::Measured(target) => self.measured(target)?,
            _ => unreachable!("{op:?} is no operand"),
        };
        self.stack.push(v);
        Ok(())
    }
    fn push_all(&mut self, code: &Code, at: u32, n: u32) -> Res<()> {
        for op in &code.operands[at as usize..][..n as usize] {
            self.push(code, *op)?;
        }
        Ok(())
    }
    /// The variable whose length is asked for.
    fn measured(&mut self, target: Target) -> Res<Value> {
        let place = self.place(target)?;
        self.untyped(&place)?;
        let v = self.variable(&place)?;
        v.settle();
        Ok(v.clone())
    }
    /// The number of the field that OP is, if it is one.
    #[inline(always)]
    fn field_of(&self, op: Op) -> Option<usize> {
        let v = match op {
            Op::Field(i) => return Some(i as usize),
            Op::FieldGlobal(i) => &self.globals[i as usize],
            Op::FieldLocal(i) => &self.stack[self.base + i as usize],
            _ => return None,
        };
        match v {
            Num(n) if (0. ..=10_000_000.).contains(n) => Some(*n as usize),
            _ => None,
        }
    }
    /// Find the field that OP is, if it is one.
    #[inline(always)]
    fn reach(&mut self, op: Op) -> Option<()> {
        match self.field_of(op) {
            Some(i) => self.record.reach(i, &self.splitter).ok(),
            None => Some(()),
        }
    }
    /// The value of an operand that is not a field.
    #[inline(always)]
    fn standing<'a>(&'a self, code: &'a Code, op: Op) -> Option<&'a Value> {
        match op {
            Op::Const(i) => Some(&code.values[i as usize]),
            Op::Global(i) | Op::Measured(Target::Global(i)) => Some(&self.globals[i as usize]),
            Op::Local(i) | Op::Measured(Target::Local(i)) => {
                Some(&self.stack[self.base + i as usize])
            }
            _ => None,
        }
    }
    /// The text or the number that an operand is. Its field has been reached.
    #[inline(always)]
    fn plain_of<'a>(&'a self, code: &'a Code, op: Op) -> Option<Direct<'a>> {
        if let Op::Num(n) = op {
            return Some(Direct::Num(n));
        }
        if let Some(v) = self.standing(code, op) {
            return match v {
                Num(n) => Some(Direct::Num(*n)),
                Pattern(_) => None,
                v => v.bytes().map(Direct::Text),
            };
        }
        self.record.known(self.field_of(op)?).map(Direct::Text)
    }
    /// Where the long text of an operand is.
    fn place_of<'a>(&'a self, code: &'a Code, op: Op) -> Option<(&'a Held, Range<usize>)> {
        match self.standing(code, op) {
            Some(v) => v.place(),
            None => self.record.place(self.field_of(op)?),
        }
    }
    /// The number of an operand.
    #[inline(always)]
    fn number_of(&self, code: &Code, op: Op) -> Option<f64> {
        match self.plain_of(code, op)? {
            Direct::Num(n) => Some(n),
            Direct::Text(s) if self.exact.is_none() => Some(prefix(s)),
            Direct::Text(_) => None,
        }
    }
    fn concat_of(&mut self, code: &Code, at: u32, n: u32) -> Option<Value> {
        let ops = &code.operands[at as usize..][..n as usize];
        for op in ops {
            self.reach(*op)?;
        }
        let mut pieces = Pieces::default();
        let mut parts = ops.iter();
        for op in parts.by_ref() {
            let hold;
            let s = match self.plain_of(code, *op)? {
                Direct::Text(s) => s,
                Direct::Num(n) => {
                    hold = integer(whole(n)?);
                    &hold
                }
            };
            if !pieces.add(s) {
                return self.long_concat(code, ops);
            }
        }
        Some(pieces.value())
    }
    fn long_concat(&mut self, code: &Code, ops: &[Op]) -> Option<Value> {
        let mut size = 0;
        for op in ops {
            size += match self.plain_of(code, *op)? {
                Direct::Text(s) => s.len(),
                Direct::Num(n) => whole(n).map(|_| 0)?,
            };
        }
        let made = self.made(size, |vm, out| {
            for op in ops {
                match vm.plain_of(code, *op) {
                    Some(Direct::Text(s)) => out.extend_from_slice(s),
                    Some(Direct::Num(n)) => out.extend_from_slice(&number(n)),
                    None => {}
                }
            }
            Ok(())
        });
        made.ok()
    }
    fn substr_of(&mut self, code: &Code, at: u32, n: u32) -> Option<Value> {
        let ops = &code.operands[at as usize..][..n as usize];
        self.reach(ops[0])?;
        // The first field that is asked for is the text.
        let from = self.number_of(code, ops[1])?;
        let take = match ops.get(2) {
            Some(op) => self.number_of(code, *op)? as usize,
            None => usize::MAX,
        };
        let Direct::Text(s) = self.plain_of(code, ops[0])? else {
            return None;
        };
        let skip = (from as usize).saturating_sub(1);
        let mut piece = Pieces::default();
        if !self.cfg.bytes && s.len() >= LONG_TEXT {
            let (held, text) = self.place_of(code, ops[0])?;
            if !self.malformed.get() && !held.is_valid(text.clone()) {
                return None;
            }
            let part = held.cut(text, skip, take);
            return piece.add(&held[part]).then(|| piece.value());
        }
        if !self.cfg.bytes && !s.is_ascii() {
            return None;
        }
        let start = skip.min(s.len());
        let end = start.saturating_add(take).min(s.len());
        // A longer one can share the bytes.
        piece.add(&s[start..end]).then(|| piece.value())
    }
    fn length_of(&mut self, code: &Code, at: u32) -> Option<f64> {
        let op = code.operands[at as usize];
        if matches!(op, Op::Field(0)) && self.record.ascii {
            return Some(self.record.text().len() as f64);
        }
        self.reach(op)?;
        match self.plain_of(code, op)? {
            Direct::Text(s) if !self.cfg.bytes && s.len() >= LONG_TEXT => {
                let (held, text) = self.place_of(code, op)?;
                if !self.malformed.get() && !held.is_valid(text.clone()) {
                    return None;
                }
                Some(held.count(text) as f64)
            }
            Direct::Text(s) if self.cfg.bytes || s.is_ascii() => Some(s.len() as f64),
            _ => None,
        }
    }
    fn update_of(&mut self, code: &Code, slot: u32, m: Math, at: u32) -> Option<()> {
        let op = code.operands[at as usize];
        self.reach(op)?;
        let y = self.number_of(code, op)?;
        let Num(x) = &mut self.globals[slot as usize] else {
            return None;
        };
        *x = quick(self.plain, m, *x, y)?;
        Some(())
    }
    fn extend_of(&mut self, code: &Code, target: Target, at: u32) -> Option<()> {
        let op = code.operands[at as usize];
        self.reach(op)?;
        let slot = |vm: &mut Self| match target {
            Target::Global(i) => Some(std::mem::take(&mut vm.globals[i as usize])),
            Target::Local(i) => Some(std::mem::take(&mut vm.stack[vm.base + i as usize])),
            _ => None,
        };
        // The variable is unset meanwhile, which is no plain value if it is the operand too.
        let mut v = slot(self)?;
        let done = self.append(code, &mut v, op);
        match target {
            Target::Global(i) => self.globals[i as usize] = v,
            Target::Local(i) => self.stack[self.base + i as usize] = v,
            _ => {}
        }
        done
    }
    #[inline(always)]
    fn append(&self, code: &Code, v: &mut Value, op: Op) -> Option<()> {
        let hold;
        let s = match self.plain_of(code, op)? {
            Direct::Text(s) => s,
            Direct::Num(n) => {
                hold = integer(whole(n)?);
                &hold
            }
        };
        let Long {
            input: false,
            start: 0,
            len,
            buf,
        } = v
        else {
            return None;
        };
        if *len as usize != buf.len() {
            return None;
        }
        let size = u32::try_from(buf.len() + s.len()).ok()?;
        Rc::get_mut(buf)?.add(s);
        *len = size;
        Some(())
    }

    /// Append the last N values to the variable at TARGET, in place if
    /// nothing else holds its bytes.
    fn extend(&mut self, target: Target, n: usize) -> Res<()> {
        let mut base = self.stack.len() - n;
        let place = match target {
            Target::Global(i) => Place::Global(i as usize),
            Target::Local(i) => Place::Local(self.base + i as usize),
            Target::GlobalItem(_) | Target::LocalItem(_) => {
                // The subscript is below what is appended.
                base -= 1;
                let key = std::mem::take(&mut self.stack[base]);
                Place::Item(
                    match target {
                        Target::LocalItem(i) => self.local_array(i)?,
                        Target::GlobalItem(i) => self.global_array(i as usize)?,
                        _ => unreachable!(),
                    },
                    key,
                )
            }
            _ => return Err("invalid assignment target".into()),
        };
        // Check that this is no array before its value is taken out.
        match place {
            Place::Item(..) => self.read(&place).map(|_| ())?,
            _ => self.look_at(&place)?,
        }
        let mut v = match &place {
            Place::Item(array, key) => {
                let hold;
                let look = look!(self, key, hold);
                std::mem::take(array.borrow_mut().entry(look))
            }
            place => std::mem::take(self.variable(place)?),
        };
        let from = self.stack.len() - n;
        let own = match &mut v {
            Long {
                input: false,
                start: 0,
                len,
                buf,
            } if *len as usize == buf.len() => Rc::get_mut(buf).map(|text| (text, len)),
            _ => None,
        };
        if let Some((text, len)) = own {
            for v in &self.stack[from..] {
                text.add(&self.text(v)?);
            }
            if let Ok(size) = u32::try_from(text.len()) {
                *len = size;
            } else {
                v = Value::text(text);
            }
        } else {
            let mut buf = self.pool.pop().unwrap_or_default();
            if let Some(text) = Rc::get_mut(&mut buf) {
                text.clear();
                for v in std::iter::once(&v).chain(&self.stack[from..]) {
                    text.extend_from_slice(&self.text(v)?);
                }
                // A small element of an array must not keep a large buffer.
                if text.len() > SHORT && text.capacity() / 4 > text.len() {
                    let small = Rc::new(Vec::clone(text).into());
                    self.pool.push(std::mem::replace(&mut buf, small));
                }
            }
            v = Value::shared(&buf, false);
            if !matches!(v, Long { .. }) {
                self.pool.push(buf);
            }
        }
        self.stack.truncate(base);
        match &place {
            Place::Item(array, key) => {
                let hold;
                let look = look!(self, key, hold);
                *array.borrow_mut().entry(look) = v;
            }
            place => *self.variable(place)? = v,
        }
        Ok(())
    }
    /// A string of N bytes that WRITE makes, in a buffer that was used before if it is long.
    fn made(&mut self, n: usize, write: impl FnOnce(&Self, &mut Vec<u8>) -> Res<()>) -> Res<Value> {
        if n <= 4096 {
            let mut out = std::mem::take(&mut self.scratch);
            out.clear();
            let done = write(self, &mut out);
            let v = done.map(|()| Value::text(&out));
            self.scratch = out;
            return v;
        }
        let mut buf = self.pool.pop().unwrap_or_default();
        if let Some(text) = Rc::get_mut(&mut buf) {
            text.clear();
            text.reserve(n);
            write(self, text)?;
        }
        Ok(Value::shared(&buf, false))
    }
    fn variable(&mut self, place: &Place) -> Res<&mut Value> {
        match place {
            Place::Global(slot) => Ok(&mut self.globals[*slot]),
            Place::Local(at) => Ok(&mut self.stack[*at]),
            _ => Err("invalid assignment target".into()),
        }
    }

    // Running.

    /// Make the assignments of the command line. What each name is can be
    /// told then.
    pub(super) fn assign(&mut self) -> Res<()> {
        if self.cfg.inplace.is_some() {
            self.set("inplace::enable", Num(1.))?;
        }
        for (name, v) in self.cfg.vars.clone() {
            self.set(&name, Value::input(&v))?;
        }
        self.set_up_modules()?;
        if let Arr(info) = &self.globals[PROCINFO as usize] {
            info.borrow_mut().set(b"identifiers", self.identifiers());
        }
        Ok(())
    }

    pub(super) fn execute(&mut self) -> Res<()> {
        self.assign()?;
        self.perform()
    }
    /// Run the rules, after the assignments.
    pub(super) fn perform(&mut self) -> Res<()> {
        match self.rules() {
            Err(Flow::Exit) => {}
            r => r?,
        }
        self.ending = true;
        match self.hook(self.code.end, "END") {
            Err(Flow::Exit) => Ok(()),
            r => r,
        }
    }
    fn rules(&mut self) -> Res<()> {
        self.hook(self.code.begin, "BEGIN")?;
        if !self.code.reads {
            return Ok(());
        }
        let code = self.code.clone();
        let entry = code.records;
        let idle = matches!(code.ops[entry], Op::End);
        loop {
            // The rules that have run take the next record themselves, if they can.
            while idle && self.quick_record() {}
            match self.next_record() {
                Ok(true) => {}
                Ok(false) => break,
                Err(Flow::Fail(e)) if matches!(*e, crate::Failure::Late(..)) => {
                    let (_, path) = self.input.current();
                    let (path, why) = (path.diagnostic(), e.text());
                    return Err(format!("error reading input file `{path}': {why}").into());
                }
                Err(e) => return Err(e),
            }
            let mut text = std::mem::take(&mut self.scratch);
            self.set_record(&mut text);
            self.scratch = text;
            if idle {
                continue;
            }
            match self.run_code(&code, entry) {
                Ok(()) | Err(Flow::Next) => {}
                Err(Flow::NextFile) => self.end_file()?,
                Err(f) => return Err(f),
            }
        }
        Ok(())
    }
    /// Take the next record, if that is quick. The result is where the rules go on with it.
    #[inline(never)]
    fn goes_on(&mut self) -> Option<usize> {
        let matched = !self.code.sieve.is_empty() && self.sift();
        self.quick_record().then_some(if matched {
            self.code.matched
        } else {
            self.code.records
        })
    }
    /// Run from ENTRY to the end of its rules.
    pub(super) fn run(&mut self, entry: usize) -> Res<()> {
        if matches!(self.code.ops[entry], Op::End) {
            return Ok(());
        }
        let code = self.code.clone();
        self.run_code(&code, entry)
    }
    #[inline]
    fn run_code(&mut self, code: &Code, entry: usize) -> Res<()> {
        let levels = (self.stack.len(), self.frames.len(), self.iters.len());
        let (base, held) = (self.base, self.held);
        if self.depth >= 1000 {
            return Err("function call stack memory exhausted".into());
        }
        self.depth += 1;
        let result = if self.cfg.trace || self.debugger.is_some() {
            self.steps::<true>(code, entry)
        } else {
            self.steps::<false>(code, entry)
        };
        self.depth -= 1;
        if result.is_err() {
            self.stack.truncate(levels.0);
            self.frames.truncate(levels.1);
            self.iters.truncate(levels.2);
            (self.base, self.held) = (base, held);
        }
        result
    }
    /// Call a function of the program from outside of its operations.
    pub(super) fn invoke(&mut self, f: usize, args: [Value; 4]) -> Res<Value> {
        let n = args.len();
        self.stack.extend(args);
        let at = self.at;
        self.enter(f, n, STOP)?;
        self.with_debugger(|debugger, _| debugger.called_from(Some(at)));
        self.run(self.code.functions[f].entry)?;
        if self.debugger.is_some() {
            self.at = at;
            self.with_debugger(|debugger, _| debugger.called_from(None));
            // It stands at the operation that called the function, so it cannot return here.
            self.stopped(0)?;
        }
        Ok(self.pop())
    }
    /// Let the debugger look at this, if there is one.
    #[inline]
    fn with_debugger<T>(&mut self, act: impl FnOnce(&mut Debugger, &mut Self) -> T) -> Option<T> {
        let mut debugger = self.debugger.take()?;
        let done = act(&mut debugger, self);
        self.debugger = Some(debugger);
        Some(done)
    }
    /// The program has come to LINE, or a function has returned if that is 0. The result is a
    /// value that the function shall return at once.
    #[cold]
    #[inline(never)]
    fn stopped(&mut self, line: u32) -> Res<Option<Value>> {
        let found = self.with_debugger(|debugger, vm| debugger.stopped(vm, line as usize));
        found.unwrap_or(Ok(None))
    }
    /// The operation OP comes next. The result is a value that the function shall return at once.
    #[cold]
    #[inline(never)]
    fn watch(&mut self, op: &Op) -> Res<Option<Value>> {
        if trace::is_mark(op) {
            return Ok(None);
        }
        if self.cfg.trace && self.aside.is_none() {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), trace::step(op).as_bytes());
        }
        let found = self.with_debugger(|debugger, vm| debugger.comes_to(vm));
        found.unwrap_or(Ok(None))
    }
    /// Whether the debugger runs this for its user. The program has to stay where it stands then,
    /// so the statement WORD does nothing, also in a function, and this says so.
    #[inline(never)]
    pub(super) fn refuses(&self, word: &str) -> bool {
        let Some(mut out) = self.aside.as_deref() else {
            return false;
        };
        self.streams.settle();
        let what = "not allowed in current context; statement ignored";
        let text = format!("error: `{word}' {what}\n");
        let _ = std::io::Write::write_all(&mut out, text.as_bytes());
        true
    }
    #[inline(always)]
    pub(super) fn enter(&mut self, f: usize, n: usize, pc: usize) -> Res<()> {
        let params = self.code.functions[f].params.len();
        let base = self.stack.len() - n;
        if n != params {
            self.stack.resize(base + params, Unset);
        }
        for v in &mut self.stack[base..] {
            if matches!(v, Long { .. }) {
                *v = std::mem::take(v).kept();
            }
        }
        // What the caller has on the stack stays there until this returns.
        let waiting = &self.stack[self.base..base];
        let held = match waiting {
            [Num(_)] | [Num(_), Num(_)] => 0,
            _ => waiting.iter().map(Value::held).sum(),
        };
        self.held += held;
        self.frames.push(Frame {
            pc,
            base: self.base,
            function: f,
            iters: self.iters.len(),
            held,
        });
        self.base = base;
        let used = self.stack.len() * std::mem::size_of::<Value>()
            + self.frames.len() * std::mem::size_of::<Frame>()
            + self.held;
        if used > BUDGET {
            return Err("function call stack memory exhausted".into());
        }
        Ok(())
    }

    /// End the innermost function with the value V. The result is where its caller goes on.
    #[inline(always)]
    pub(super) fn leave(&mut self, v: Value) -> usize {
        match &mut self.stack[self.base..] {
            // The only parameter of a function is most often a number.
            [own @ Num(_)] => std::mem::replace(own, v).discard(),
            _ => {
                self.stack.truncate(self.base);
                self.stack.push(v);
            }
        }
        let Some(frame) = self.frames.pop() else {
            return STOP;
        };
        if self.iters.len() > frame.iters {
            self.iters.truncate(frame.iters);
        }
        self.base = frame.base;
        self.held -= frame.held;
        frame.pc
    }

    /// Run the operations from ENTRY on. If they are WATCHED, something looks at each of them.
    fn steps<const WATCHED: bool>(&mut self, code: &Code, entry: usize) -> Res<()> {
        let ops = code.ops.as_slice();
        let mut pc = entry;
        let bottom = self.stack.len();
        loop {
            let op = ops[pc];
            self.at = pc;
            pc += 1;
            if WATCHED {
                if let Some(v) = self.watch(&op)? {
                    match self.leave(v) {
                        STOP => return Ok(()),
                        to => {
                            pc = to;
                            continue;
                        }
                    }
                }
            }
            match op {
                Op::Num(n) => self.stack.push(Num(n)),
                Op::Const(i) => self.stack.push(code.values[i as usize].clone()),
                Op::Global(i) => {
                    let v = &self.globals[i as usize];
                    if let Num(n) = v {
                        self.stack.push(Num(*n));
                        continue;
                    }
                    let v = self.global(i as usize)?;
                    self.stack.push(v);
                }
                Op::Special(i) => {
                    let v = self.special(i)?;
                    self.stack.push(v);
                }
                Op::Local(i) => {
                    let at = self.base + i as usize;
                    if let Num(n) = self.stack[at] {
                        self.stack.push(Num(n));
                        continue;
                    }
                    let v = self.local(at)?;
                    self.stack.push(v);
                }
                Op::GlobalAny(NF) => {
                    let v = self.special(NF)?;
                    self.stack.push(v);
                }
                Op::GlobalAny(i) => {
                    self.untyped(&Place::Global(i as usize))?;
                    self.stack.push(self.globals[i as usize].clone());
                }
                Op::LocalAny(i) => {
                    let at = self.base + i as usize;
                    self.untyped(&Place::Local(at))?;
                    self.stack.push(self.stack[at].clone());
                }
                Op::GlobalArg(i) => {
                    let v = argument(&mut self.globals[i as usize]);
                    self.stack.push(v);
                }
                Op::LocalArg(i) => {
                    let v = argument(&mut self.stack[self.base + i as usize]);
                    self.stack.push(v);
                }
                Op::Measured(target) => {
                    let v = self.measured(target)?;
                    self.stack.push(v);
                }
                Op::FieldGlobal(_) | Op::FieldLocal(_) => match self.field_of(op) {
                    Some(i) => {
                        let v = self.field(i)?;
                        self.stack.push(v);
                    }
                    None => self.push(code, op)?,
                },
                // What lint has to say is said where each value is pushed.
                Op::ConcatOf(at, n) if self.lint => {
                    self.push_all(code, at, n)?;
                    self.join(n as usize, None)?;
                }
                Op::ConcatOf(at, n) => match self.concat_of(code, at, n) {
                    Some(v) => self.stack.push(v),
                    None => {
                        self.push_all(code, at, n)?;
                        self.join(n as usize, None)?;
                    }
                },
                Op::SubstrOf(at, n) => {
                    let v = match self.substr_of(code, at, n) {
                        Some(v) if !self.lint => v,
                        _ => {
                            self.push_all(code, at, n)?;
                            self.builtin(Builtin::Substr, n as usize)?
                        }
                    };
                    self.stack.push(v);
                }
                Op::LengthOf(at) => {
                    let v = match self.length_of(code, at) {
                        Some(n) if !self.lint => Num(n),
                        _ => {
                            self.push_all(code, at, 1)?;
                            self.builtin(Builtin::Length, 1)?
                        }
                    };
                    self.stack.push(v);
                }
                Op::UpdateOf(slot, m, at) => {
                    if self.lint || self.update_of(code, slot, m, at).is_none() {
                        self.push_all(code, at, 1)?;
                        if !self.top_updates(slot, m) {
                            self.update(Target::Global(slot), m, false)?;
                        }
                    }
                }
                Op::ExtendOf(target, at) => {
                    if self.lint || self.extend_of(code, target, at).is_none() {
                        self.push_all(code, at, 1)?;
                        self.extend(target, 1)?;
                    }
                }
                Op::JumpCompareOf(cmp, when, to, at) => {
                    let b = code.operands[at as usize];
                    let hit = match (self.stack.last(), self.standing(code, b)) {
                        (Some(a), Some(b))
                            if (a.bytes().is_some() || matches!(a, Num(_)))
                                && (b.bytes().is_some() || matches!(b, Num(_))) =>
                        {
                            self.satisfies(cmp, a, b)?
                        }
                        _ => {
                            self.push(code, b)?;
                            let b = self.pop();
                            let a = self.stack.last().unwrap_or(&Unset);
                            self.satisfies(cmp, a, &b)?
                        }
                    };
                    self.pop().discard();
                    if hit == when {
                        pc = to as usize;
                    }
                }
                Op::ItemArg(target) => {
                    let v = match self.place(target)? {
                        Place::Item(array, key) => {
                            if self.lint {
                                self.new_item(&array, &key, true)?;
                            }
                            let hold;
                            let look = look!(self, key, hold);
                            let mut table = array.borrow_mut();
                            argument(table.entry(look))
                        }
                        Place::Global(slot) => argument(&mut self.globals[slot]),
                        Place::Special(slot) if slot != NF => self.globals[slot as usize].clone(),
                        place => self.read(&place)?,
                    };
                    self.stack.push(v);
                }
                Op::Field(i) => {
                    let v = self.field(i as usize)?;
                    self.stack.push(v);
                }
                Op::FieldTop => {
                    let i = self.pop();
                    let v = self.field(self.field_index(&i)?)?;
                    self.stack.push(v);
                }
                Op::Load(Target::Symbol) => {
                    self.extension(Once::Symbols, "SYMTAB")?;
                    let place = Place::of(self.symbol(false)?);
                    let v = self.read(&place)?;
                    self.stack.push(v);
                }
                Op::FunctionNamed => {
                    self.extension(Once::Functions, "FUNCTAB")?;
                    let name = self.pop();
                    let name = self.text(&name)?;
                    if !self.functions().iter().any(|f| f.as_bytes() == &*name) {
                        let name = name.diagnostic();
                        return Err(format!(
                            "reference to uninitialized element `FUNCTAB[\"{name}\"] is not allowed'"
                        )
                        .into());
                    }
                    self.stack.push(Value::text(&name));
                }
                Op::Load(target) if self.load_item(code, target).is_some() => {}
                Op::Load(target) => {
                    let target = self.with_key(code, target)?;
                    let place = self.place(target)?;
                    let v = self.read(&place)?;
                    self.stack.push(v);
                }
                Op::GlobalArray(i) => {
                    let unset = self.lint && matches!(self.globals[i as usize], Unset);
                    let walked = matches!(ops[pc], Op::IterStart(true));
                    if unset && walked && self.first(Once::Untyped, 0) {
                        self.remark(
                            "behavior of `for' loop on untyped variable is not defined by POSIX",
                        )?;
                    }
                    let a = self.global_array(i as usize)?;
                    self.stack.push(Arr(a));
                }
                Op::LocalArray(i) => {
                    let a = self.local_array(i)?;
                    self.stack.push(Arr(a));
                }
                Op::SubArray => {
                    let key = self.pop();
                    let array = self.pop_array();
                    if self.lint {
                        self.new_item(&array, &key, true)?;
                    }
                    let hold;
                    let look = look!(self, key, hold);
                    let inner = subscripted(array.borrow_mut().entry(look)).cloned();
                    let Some(inner) = inner else {
                        let name = self.describe(&Place::Item(array, key));
                        return Err(self.scalar_misused("", &name));
                    };
                    self.stack.push(Arr(inner));
                }
                Op::SubArrayFound => {
                    let key = self.pop();
                    let inner = match self.pop().array() {
                        Some(array) => self.found(&array, &key)?,
                        None => Unset,
                    };
                    self.stack.push(inner);
                }
                Op::SymbolArray => {
                    let slot = self.symbol(false)?;
                    let a = self.global_array(slot)?;
                    self.stack.push(Arr(a));
                }
                Op::Table(symbols) => {
                    let table = self.table(symbols)?;
                    self.stack.push(table);
                }
                Op::Join(n) => self.join(n as usize, Some(SUBSEP))?,
                Op::Concat(n) => self.join(n as usize, None)?,
                Op::Pop => {
                    self.pop();
                }
                Op::Tested => {
                    if self.lint {
                        self.remark("assignment used in conditional context")?;
                    }
                }
                Op::Store(Target::Global(i), keep) => {
                    let slot = &mut self.globals[i as usize];
                    if matches!(slot, Arr(_) | Pending(_)) {
                        self.check_scalar(i as usize)?;
                    }
                    let v = self.stack.pop().unwrap_or_default().kept();
                    if keep {
                        self.stack.push(v.clone());
                    }
                    let old = std::mem::replace(&mut self.globals[i as usize], v);
                    if let Long { mut buf, .. } = old {
                        // The next string that grows can have the buffer.
                        if self.pool.len() < 4 && Rc::get_mut(&mut buf).is_some() {
                            self.pool.push(buf);
                        }
                    }
                }
                Op::Store(
                    target @ (Target::ItemOf(_) | Target::GlobalItem(_) | Target::LocalItem(_)),
                    keep,
                ) if self.store_item(code, target, keep).is_some() => {}
                Op::Store(target, keep) => {
                    let target = self.with_key(code, target)?;
                    let place = self.place(target)?;
                    let v = self.pop();
                    if keep {
                        self.stack.push(v.clone());
                    }
                    self.write(place, v)?;
                }
                Op::Update(Target::Global(i), m, false) if self.top_updates(i, m) => {}
                Op::Step(Target::Global(i), up, _, false) if self.steps_global(i, up) => {}
                Op::Update(
                    target @ (Target::ItemOf(_) | Target::GlobalItem(_) | Target::LocalItem(_)),
                    m,
                    keep,
                ) if self.update_item(code, target, m, keep).is_some() => {}
                Op::Update(target, m, keep) => {
                    let target = self.with_key(code, target)?;
                    self.update(target, m, keep)?;
                }
                Op::Step(Target::Global(i), up, post, true) if self.steps_global(i, up) => {
                    if let Num(n) = self.globals[i as usize] {
                        self.stack.push(Num(if post { self.before } else { n }));
                    }
                }
                Op::Step(target, up, post, keep)
                    if self.step_item(code, target, up, post, keep).is_some() => {}
                Op::Step(target, up, post, keep) => {
                    let target = self.with_key(code, target)?;
                    let place = self.place(target)?;
                    let m = if up { Math::Add } else { Math::Sub };
                    if let Some(Num(n)) = self.update_number(&place, m, &Num(1.))? {
                        if keep {
                            // Adding one and taking it away again need not
                            // give the old value.
                            self.stack.push(Num(if post { self.before } else { n }));
                        }
                        continue;
                    }
                    let old = self.read(&place)?;
                    let new = self.math(m, &old, &Num(1.), false)?;
                    self.write(place, new.clone())?;
                    if keep {
                        self.stack.push(match old {
                            _ if !post => new,
                            Big(_) => old,
                            _ => match self.exact {
                                Some(context) => old.exact(context).into_owned().into(),
                                None => Num(old.num()),
                            },
                        });
                    }
                }
                Op::Extend(target, n) => self.extend(target, n as usize)?,
                Op::Math(m) => {
                    if let [.., Num(x), Num(y)] = self.stack.as_mut_slice() {
                        if let Some(n) = quick(self.plain, m, *x, *y) {
                            *x = n;
                            self.stack.pop();
                            continue;
                        }
                    }
                    let b = self.pop();
                    let a = self.pop();
                    let v = self.math(m, &a, &b, false)?;
                    self.stack.push(v);
                }
                Op::MathNum(m, y) => {
                    if let Some(Num(x)) = self.stack.last_mut() {
                        if let Some(n) = quick(self.plain, m, *x, y) {
                            *x = n;
                            continue;
                        }
                    }
                    let a = self.pop();
                    let v = self.math(m, &a, &Num(y), false)?;
                    self.stack.push(v);
                }
                Op::MathLocalInt(m, i, y) => {
                    let (at, y) = (self.base + i as usize, f64::from(y));
                    if let Num(x) = self.stack[at] {
                        if let Some(n) = quick(self.plain, m, x, y) {
                            self.stack.push(Num(n));
                            continue;
                        }
                    }
                    let a = self.local(at)?;
                    let v = self.math(m, &a, &Num(y), false)?;
                    self.stack.push(v);
                }
                Op::Compare(cmp) => {
                    let b = self.pop();
                    let a = self.pop();
                    let v = self.satisfies(cmp, &a, &b)?;
                    self.stack.push(v.into());
                }
                Op::Negate | Op::Plus => {
                    let minus = matches!(op, Op::Negate);
                    let v = match self.pop() {
                        Num(n) if self.exact.is_none() => Num(if minus { -n } else { n }),
                        v => self.signed(&v, minus),
                    };
                    self.stack.push(v);
                }
                Op::Not => {
                    let v = self.pop().truth(self.exact);
                    self.stack.push((!v).into());
                }
                Op::Truth => {
                    let v = self.pop().truth(self.exact);
                    self.stack.push(v.into());
                }
                Op::Match(regex, sense) => {
                    let re = self.regex(regex)?;
                    let v = self.pop();
                    let hit = self.matches(&re, &self.text(&v)?)?;
                    self.stack.push((hit == sense).into());
                }
                Op::MatchRecord(i) => {
                    if self.lint {
                        self.fields_used()?;
                    }
                    let re = self.regex(Regex::Fixed(i))?;
                    self.build_record()?;
                    let hit = self.matches(&re, self.record.text())?;
                    self.stack.push(hit.into());
                }
                Op::Has(target) if self.has_item(code, target).is_some() => {}
                Op::In | Op::Has(_) => {
                    let target = match op {
                        Op::Has(target) => self.with_key(code, target)?,
                        _ => Target::Item,
                    };
                    let array = match target {
                        Target::GlobalItem(i) => self.global_array(i as usize)?,
                        Target::LocalItem(i) => self.local_array(i)?,
                        _ => self.pop_array(),
                    };
                    let key = self.pop();
                    let hold;
                    let look = look!(self, key, hold);
                    let hit = array.borrow().get(look).is_some();
                    self.stack.push(hit.into());
                }
                Op::Jump(to) => pc = to as usize,
                Op::JumpIf(when, to) => {
                    if self.pop().truth(self.exact) == when {
                        pc = to as usize;
                    }
                }
                Op::JumpCompareNum(cmp, when, to, y) => {
                    let a = self.pop();
                    let hit = match a {
                        Num(x) => compares(cmp, x, y),
                        _ => self.satisfies(cmp, &a, &Num(y))?,
                    };
                    if hit == when {
                        pc = to as usize;
                    }
                }
                Op::JumpGlobalInt(cmp, when, to, i, y) => {
                    let v = &self.globals[i as usize];
                    let y = f64::from(y);
                    let hit = match v {
                        Num(x) => compares(cmp, *x, y),
                        _ => {
                            let v = self.global(i as usize)?;
                            self.satisfies(cmp, &v, &Num(y))?
                        }
                    };
                    if hit == when {
                        pc = to as usize;
                    }
                }
                Op::JumpLocalInt(cmp, when, to, i, y) => {
                    let (at, y) = (self.base + i as usize, f64::from(y));
                    let hit = match self.stack[at] {
                        Num(x) => compares(cmp, x, y),
                        _ => {
                            let v = self.local(at)?;
                            self.satisfies(cmp, &v, &Num(y))?
                        }
                    };
                    if hit == when {
                        pc = to as usize;
                    }
                }
                Op::JumpCompare(cmp, when, to) => {
                    let b = self.pop();
                    let a = self.pop();
                    if self.satisfies(cmp, &a, &b)? == when {
                        pc = to as usize;
                    }
                }
                Op::JumpCase(to) => {
                    let w = self.pop();
                    let v = self.stack.last().unwrap_or(&Unset);
                    let hit = match (v.numeric(), w.numeric()) {
                        (Some(_), Some(_)) if !matches!(v, Pattern(_)) => {
                            v.cmp_value(&w, self.exact).is_eq()
                        }
                        _ => *self.text(v)? == *self.text(&w)?,
                    };
                    if hit {
                        self.pop();
                        pc = to as usize;
                    }
                }
                Op::JumpCaseMatch(i, to) => {
                    let re = self.regex(Regex::Fixed(i))?;
                    let v = self.stack.last().unwrap_or(&Unset);
                    if self.matches(&re, &self.text(v)?)? {
                        self.pop();
                        pc = to as usize;
                    }
                }
                Op::JumpActive(i, to) => {
                    if self.active[i as usize] {
                        pc = to as usize;
                    }
                }
                Op::SetActive(i, on) => self.active[i as usize] = on,
                Op::IterStart(watched) => {
                    let array = self.pop_array();
                    let order = self.settings().map_or_else(String::new, |info| {
                        let info = info.borrow();
                        let order = info.get(Look::Bytes(b"sorted_in"));
                        order.map_or_else(String::new, |v| syntax(&v.plain()))
                    });
                    let keys = self.keys(&array, &order)?;
                    let level = self.iters.len();
                    // A loop that was left early is not looked at.
                    self.watched.retain(|loops| loops.2 < level);
                    if self.lint && watched {
                        self.watched.push((array, keys.len(), level));
                    }
                    self.iters.push(keys);
                }
                Op::IterNext(target, to) => match self.iters.last_mut().and_then(Keys::next) {
                    None => {
                        pc = to as usize;
                        let level = self.iters.len();
                        self.watched.retain(|loops| loops.2 < level);
                        if self.watched.last().is_some_and(|w| w.2 + 1 == level) {
                            if let Some((array, size, _)) = self.watched.pop() {
                                self.loop_ended(&array, size)?;
                            }
                        }
                    }
                    Some(key) => {
                        if let Target::Global(i) = target {
                            let slot = &mut self.globals[i as usize];
                            if !matches!(slot, Arr(_) | Pending(_)) {
                                std::mem::replace(slot, key).discard();
                                continue;
                            }
                        }
                        let place = self.place(target)?;
                        self.write(place, key)?;
                    }
                },
                Op::IterEnd => {
                    self.iters.pop();
                }
                Op::Print(n, dest) => self.print(n as usize, dest)?,
                Op::Printf(n, dest) => self.printf(n as usize, dest)?,
                Op::Getline(source, target) => {
                    let n = self.getline(source, target)?;
                    self.stack.push(Num(n));
                }
                Op::Call(f, n) => {
                    self.enter(f as usize, n as usize, pc)?;
                    pc = code.functions[f as usize].entry;
                }
                Op::Named => {
                    let v = self.pop();
                    let id = syntax(&self.text(&v)?);
                    let id = id.strip_prefix("awk::").unwrap_or(&id);
                    let called = match code.function(id) {
                        Some(f) => f as f64,
                        None => match modules::callable(&self.cfg.modules, id) {
                            Some(i) => -1. - i as f64,
                            None => {
                                return Err(format!(
                                    "`{id}' is not a function, so it cannot be called indirectly"
                                )
                                .into())
                            }
                        },
                    };
                    self.stack.push(Num(called));
                }
                Op::CallNamed(n) => {
                    let n = n as usize;
                    let called = self.stack.remove(self.stack.len() - n - 1).num();
                    if called >= 0. {
                        self.enter(called as usize, n, pc)?;
                        pc = code.functions[called as usize].entry;
                        continue;
                    }
                    let name = modules::name((-1. - called) as usize);
                    let v = if modules::BUILTINS.contains(&name) {
                        self.named(name, n)?
                    } else {
                        self.module_call(name, n)?
                    };
                    self.stack.push(v);
                }
                Op::Module(i, n) => {
                    let v = self.module_call(&code.texts[i as usize], n as usize)?;
                    self.stack.push(v);
                }
                Op::Count(i) => self.counts[i as usize] += 1,
                Op::Fail(i) => return Err(code.texts[i as usize].as_str().into()),
                Op::Return => {
                    // A number, with a number as the only parameter below it, takes its place.
                    if let [Num(own), Num(n)] = &mut self.stack[self.base..] {
                        *own = *n;
                        self.stack.pop();
                        if let Some(frame) = self.frames.pop_if(|f| f.pc != STOP && f.held == 0) {
                            if self.iters.len() > frame.iters {
                                self.iters.truncate(frame.iters);
                            }
                            self.base = frame.base;
                            pc = frame.pc;
                            continue;
                        }
                    }
                    let v = self.pop();
                    match self.leave(v) {
                        STOP => return Ok(()),
                        to => pc = to,
                    }
                }
                Op::Stop(line) => {
                    if let Some(v) = self.stopped(line)? {
                        match self.leave(v) {
                            STOP => return Ok(()),
                            to => pc = to,
                        }
                    }
                }
                Op::Builtin(Builtin::Length, 0) if self.record.ascii && !self.lint => {
                    let len = self.record.text().len();
                    self.stack.push(Num(len as f64));
                }
                // Nothing is to be said of these numbers.
                Op::Builtin(
                    b @ (Builtin::Sin | Builtin::Cos | Builtin::Sqrt | Builtin::Int),
                    1,
                ) if self.exact.is_none()
                    && !self.lint
                    && matches!(self.stack.last(), Some(Num(x)) if b != Builtin::Sqrt || *x >= 0.) =>
                {
                    if let Some(Num(x)) = self.stack.last_mut() {
                        *x = match b {
                            Builtin::Sin => x.sin(),
                            Builtin::Cos => x.cos(),
                            Builtin::Sqrt => x.sqrt(),
                            _ => x.trunc(),
                        };
                    }
                }
                Op::Builtin(b, n) => {
                    let v = self.builtin(b, n as usize)?;
                    self.stack.push(v);
                }
                Op::Split(separator, content, keep) => {
                    let n = self.split(separator, content, keep)?;
                    self.stack.push(Num(n as f64));
                }
                Op::MatchCall(regex, groups) => {
                    let n = self.match_call(regex, groups)?;
                    self.stack.push(Num(n));
                }
                Op::Substitute(i) => {
                    let (regex, all, edit) = code.edits[i as usize];
                    let n = self.substitute(regex, all, edit)?;
                    self.stack.push(Num(n as f64));
                }
                Op::Gensub(regex, given) => {
                    let v = self.gensub(regex, given)?;
                    self.stack.push(v);
                }
                Op::Sort(n, indices) => {
                    let n = self.sort_array(n as usize, indices)?;
                    self.stack.push(Num(n as f64));
                }
                Op::Delete(target) if self.delete_item(code, target).is_some() => {}
                Op::Delete(target) => {
                    let target = self.with_key(code, target)?;
                    let base = self.stack.len().checked_sub(2);
                    if let (Target::Item, Some(base)) = (target, base) {
                        if self.stack[base].array().is_none() {
                            self.stack.truncate(base);
                            continue;
                        }
                    }
                    let Place::Item(array, key) = self.place(target)? else {
                        unreachable!()
                    };
                    let hold;
                    let look = look!(self, key, hold);
                    if self.lint && array.borrow().get(look).is_none() {
                        self.not_there(&array, &key)?;
                    }
                    array.borrow_mut().remove(look);
                }
                Op::DeleteAll => self.pop_array().borrow_mut().clear(),
                Op::StartEdit => self.start_edit()?,
                Op::FinishEdit => self.finish_edit()?,
                Op::Next => {
                    if !self.refuses("next") {
                        let whole = self.frames.is_empty() && self.iters.is_empty();
                        if whole && entry == code.records {
                            if let Some(next) = self.goes_on() {
                                self.stack.truncate(bottom);
                                pc = next;
                                continue;
                            }
                        }
                        return Err(Flow::Next);
                    }
                }
                Op::NextFile => {
                    if !self.refuses("nextfile") {
                        return Err(Flow::NextFile);
                    }
                }
                Op::Exit(given) => {
                    let status = given.then(|| self.pop().num() as i64 as u8);
                    if !self.refuses("exit") {
                        self.status = status.unwrap_or(self.status);
                        return Err(Flow::Exit);
                    }
                }
                Op::Refused => {
                    self.refuses("return");
                }
                Op::End => {
                    if entry != code.records {
                        return Ok(());
                    }
                    let Some(next) = self.goes_on() else {
                        return Ok(());
                    };
                    pc = next;
                }
            }
        }
    }

    /// Update a global variable by the number on the stack, if both are plain
    /// numbers.
    #[inline(always)]
    fn top_updates(&mut self, i: u32, m: Math) -> bool {
        if let (Some(Num(y)), Num(x)) = (self.stack.last(), &mut self.globals[i as usize]) {
            if let Some(n) = quick(self.plain, m, *x, *y) {
                *x = n;
                self.stack.pop();
                return true;
            }
        }
        false
    }
    #[inline(always)]
    fn steps_global(&mut self, i: u32, up: bool) -> bool {
        let Num(x) = &mut self.globals[i as usize] else {
            return false;
        };
        let m = if up { Math::Add } else { Math::Sub };
        let Some(n) = quick(self.plain, m, *x, 1.) else {
            return false;
        };
        self.before = std::mem::replace(x, n);
        true
    }

    // Operations on an element of an array in a variable, which find it once and leave it where
    // it is. Each gives nothing if something is not plain, and then the work is done as usual.

    /// Let ACT work on the array of TARGET with the subscript that it has.
    #[inline(always)]
    fn with_item<T>(
        &mut self,
        code: &Code,
        target: Target,
        act: impl FnOnce(&mut Table, Look) -> Option<T>,
    ) -> Option<T> {
        if self.lint {
            return None;
        }
        let array = match target {
            Target::ItemOf(at) => code.operands[at as usize + 1],
            Target::GlobalItem(i) => Op::GlobalArray(i),
            Target::LocalItem(i) => Op::LocalArray(i),
            _ => return None,
        };
        let look = if let Target::ItemOf(at) = target {
            let key = code.operands[at as usize];
            self.reach(key)?;
            match self.plain_of(code, key)? {
                Direct::Num(n) => Look::number(n)?,
                Direct::Text(s) => Look::text(s),
            }
        } else {
            match self.stack.last()? {
                Num(n) => Look::number(*n)?,
                v => Look::text(v.bytes()?),
            }
        };
        let array = match array {
            Op::GlobalArray(i) => &self.globals[i as usize],
            Op::LocalArray(i) => &self.stack[self.base + i as usize],
            _ => return None,
        };
        let Arr(table) = array else {
            return None;
        };
        act(&mut table.borrow_mut(), look)
    }
    /// Take the subscript of TARGET from the stack, if it is there.
    #[inline(always)]
    fn drop_key(&mut self, target: Target) {
        if !matches!(target, Target::ItemOf(_)) {
            self.pop().discard();
        }
    }
    /// The value that is to go to TARGET, which leaves nothing in its place.
    #[inline(always)]
    fn take_value(&mut self, target: Target) -> Value {
        let below = 1 + usize::from(!matches!(target, Target::ItemOf(_)));
        let at = self.stack.len() - below;
        std::mem::take(&mut self.stack[at])
    }
    /// Leave V where TARGET had its value, or nothing.
    #[inline(always)]
    fn put_result(&mut self, target: Target, v: Option<Value>) {
        self.drop_key(target);
        match (v, self.stack.last_mut()) {
            (Some(v), Some(place)) => *place = v,
            _ => self.pop().discard(),
        }
    }
    /// Put the value back that `take_value` gave.
    #[cold]
    fn give_back(&mut self, target: Target, v: Value) -> Option<()> {
        let below = 1 + usize::from(!matches!(target, Target::ItemOf(_)));
        let at = self.stack.len() - below;
        self.stack[at] = v;
        None
    }

    #[inline(always)]
    fn load_item(&mut self, code: &Code, target: Target) -> Option<()> {
        let v = self.with_item(code, target, |table, look| match table.entry(look) {
            Num(n) => Some(Num(*n)),
            Unset => Some(Blank),
            Arr(_) | Pending(_) => None,
            v => Some(v.clone()),
        })?;
        self.drop_key(target);
        self.stack.push(v);
        Some(())
    }
    #[inline(always)]
    fn store_item(&mut self, code: &Code, target: Target, keep: bool) -> Option<()> {
        let mut v = self.take_value(target);
        let stored = self.with_item(code, target, |table, look| {
            let slot = table.entry(look);
            if matches!(slot, Arr(_) | Pending(_)) {
                return None;
            }
            let new = std::mem::take(&mut v).kept();
            let kept = keep.then(|| new.clone());
            std::mem::replace(slot, new).discard();
            Some(kept)
        });
        let Some(kept) = stored else {
            return self.give_back(target, v);
        };
        self.put_result(target, kept);
        Some(())
    }
    /// Update an element that is a number or not there yet.
    #[inline(always)]
    fn update_item(&mut self, code: &Code, target: Target, m: Math, keep: bool) -> Option<()> {
        let by = self.take_value(target);
        let (plain, exact) = (self.plain, self.exact.is_some());
        let y = match &by {
            Num(n) => *n,
            _ if exact => return self.give_back(target, by),
            by => by.num(),
        };
        let updated = self.with_item(code, target, |table, look| {
            let slot = table.entry(look);
            let old = match slot {
                Num(n) => *n,
                Unset => 0.,
                _ => return None,
            };
            let n = quick(plain, m, old, y)?;
            *slot = Num(n);
            Some(n)
        });
        let Some(n) = updated else {
            return self.give_back(target, by);
        };
        by.discard();
        self.put_result(target, keep.then_some(Num(n)));
        Some(())
    }
    /// Step an element that is a number or not there yet.
    #[inline(always)]
    fn step_item(
        &mut self,
        code: &Code,
        target: Target,
        up: bool,
        post: bool,
        keep: bool,
    ) -> Option<()> {
        let plain = self.plain;
        let (old, n) = self.with_item(code, target, |table, look| {
            let slot = table.entry(look);
            let old = match slot {
                Num(n) => *n,
                Unset => 0.,
                _ => return None,
            };
            let m = if up { Math::Add } else { Math::Sub };
            let n = quick(plain, m, old, 1.)?;
            *slot = Num(n);
            Some((old, n))
        })?;
        self.drop_key(target);
        if keep {
            self.stack.push(Num(if post { old } else { n }));
        }
        Some(())
    }
    /// Whether an element is there.
    #[inline(always)]
    fn has_item(&mut self, code: &Code, target: Target) -> Option<()> {
        let hit = self.with_item(code, target, |table, look| Some(table.get(look).is_some()))?;
        self.drop_key(target);
        self.stack.push(hit.into());
        Some(())
    }
    #[inline(always)]
    fn delete_item(&mut self, code: &Code, target: Target) -> Option<()> {
        self.with_item(code, target, |table, look| {
            table.remove(look);
            Some(())
        })?;
        self.drop_key(target);
        Some(())
    }
    /// Push the subscript of TARGET if it is not on the stack, and tell what TARGET is then.
    #[inline(always)]
    fn with_key(&mut self, code: &Code, target: Target) -> Res<Target> {
        match target {
            Target::ItemOf(at) => self.push_key(code, at),
            target => Ok(target),
        }
    }
    #[cold]
    #[inline(never)]
    fn push_key(&mut self, code: &Code, at: u32) -> Res<Target> {
        self.push_all(code, at, 1)?;
        Ok(match code.operands[at as usize + 1] {
            Op::GlobalArray(i) => Target::GlobalItem(i),
            Op::LocalArray(i) => Target::LocalItem(i),
            op => unreachable!("{op:?} is no array"),
        })
    }

    /// Update what TARGET is by the value on the stack, and with KEEP push the result.
    fn update(&mut self, target: Target, m: Math, keep: bool) -> Res<()> {
        let place = self.place(target)?;
        let by = self.pop();
        if let Some(v) = self.update_number(&place, m, &by)? {
            if keep {
                self.stack.push(v);
            }
            return Ok(());
        }
        let old = self.read(&place)?;
        let new = self.math(m, &old, &by, true)?;
        if keep {
            self.stack.push(new.clone());
        }
        self.write(place, new)
    }

    /// Update a number where it stands. None if it takes more than that.
    #[inline]
    fn update_number(&mut self, place: &Place, m: Math, by: &Value) -> Res<Option<Value>> {
        let Num(by) = by else {
            return Ok(None);
        };
        let plain = self.plain;
        let mut table;
        let slot = match place {
            Place::Global(slot) => &mut self.globals[*slot],
            Place::Local(at) => &mut self.stack[*at],
            Place::Item(array, key) if !self.lint => {
                let hold;
                let look = look!(self, key, hold);
                table = array.borrow_mut();
                table.entry(look)
            }
            _ => return Ok(None),
        };
        let old = match slot {
            Num(n) => *n,
            Unset if !self.lint => 0.,
            _ => return Ok(None),
        };
        let Some(n) = quick(plain, m, old, *by) else {
            return Ok(None);
        };
        self.before = old;
        *slot = Num(n);
        Ok(Some(Num(n)))
    }

    /// Write the last N values and what separates them.
    fn print(&mut self, n: usize, dest: Dest) -> Res<()> {
        if n == 0 && dest == Dest::Stdout && !self.lint {
            self.build_record()?;
            if let Some(end) = self.globals[ORS as usize].bytes() {
                if self.streams.print_both(self.record.text(), end) {
                    return Ok(());
                }
            }
        }
        let path = (dest != Dest::Stdout).then(|| self.pop());
        let mut line = std::mem::take(&mut self.scratch);
        line.clear();
        if n == 0 {
            if self.lint {
                self.fields_used()?;
                self.field(0)?;
            }
            self.build_record()?;
            line.extend_from_slice(self.record.text());
        }
        // Each part is turned around on its own.
        let turned = match &path {
            Some(path) if self.mirrors => self.is_mirrored(dest, path)?,
            _ => false,
        };
        let mut start = 0;
        let mut turn = |line: &mut Vec<u8>| {
            if turned {
                line[start..].reverse();
                start = line.len();
            }
        };
        turn(&mut line);
        let base = self.stack.len() - n;
        for (i, v) in self.stack[base..].iter().enumerate() {
            if i > 0 {
                line.extend_from_slice(&self.globals[OFS as usize].plain());
                turn(&mut line);
            }
            match v.bytes() {
                Some(s) => line.extend_from_slice(s),
                None => line.extend_from_slice(&self.text_as(v, true)?),
            }
            turn(&mut line);
        }
        self.stack.truncate(base);
        line.extend_from_slice(&self.globals[ORS as usize].plain());
        turn(&mut line);
        self.output(dest, path, &line)?;
        self.scratch = line;
        Ok(())
    }
    fn printf(&mut self, n: usize, dest: Dest) -> Res<()> {
        let path = (dest != Dest::Stdout).then(|| self.pop());
        if n == 0 {
            return Err("printf: no arguments".into());
        }
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        self.formatted(n, &mut out)?;
        if let Some(path) = path.as_ref().filter(|_| self.mirrors) {
            if self.is_mirrored(dest, path)? {
                out.reverse();
            }
        }
        self.output(dest, path, &out)?;
        self.scratch = out;
        Ok(())
    }
    /// Append the last N values, of which the first is the format.
    pub(super) fn formatted(&mut self, n: usize, out: &mut Vec<u8>) -> Res<()> {
        let base = self.stack.len() - n;
        let first = std::mem::take(&mut self.stack[base]);
        if self.lint {
            self.format_given(&first)?;
        }
        let format = match first.bytes() {
            Some(s) => self.format_of(s)?,
            None => {
                let text = self.text(&first)?;
                self.format_of(&text)?
            }
        };
        if self.lint {
            self.format_noted(&format)?;
        }
        self.format(out, &format, &self.stack[base + 1..], false)?;
        self.stack.truncate(base);
        Ok(())
    }
    #[inline]
    fn output(&mut self, dest: Dest, path: Option<Value>, data: &[u8]) -> Res<()> {
        let Some(path) = path else {
            let printed = self.streams.print(data, b"");
            return printed.or_else(|lost| self.unwritten(lost));
        };
        if self.cfg.sandbox {
            return Err("redirection not allowed in sandbox mode".into());
        }
        let name = path;
        let path = self.text(&name)?;
        if path.is_empty() {
            return Err(nameless(match dest {
                Dest::Append => ">>",
                Dest::Pipe => "|",
                Dest::Coprocess => "|&",
                _ => ">",
            }));
        }
        if self.lint {
            self.redirected(&name, &path, Ok(dest))?;
        }
        if dest == Dest::Pipe && !self.streams.is_open(Kind::PipeOutput, &path) {
            // What was printed comes before what the command prints.
            let path = path.to_vec();
            self.flush_all()?;
            let printed = self.with_room(|vm| vm.streams.output(dest, &path, data))?;
            return printed.or_else(|lost| self.unwritten(lost));
        }
        let printed = self.with_room(|vm| vm.streams.output(dest, &path, data))?;
        printed.or_else(|lost| self.unwritten(lost))
    }
    /// Do ACT, which can open something. If an output file has to give up its place for that, and
    /// it is the first one, --lint says so before anything is opened or written.
    #[inline]
    pub(super) fn with_room<T>(&mut self, mut act: impl FnMut(&mut Self) -> T) -> Res<T> {
        let done = act(self);
        if self.streams.room != Room::Short {
            return Ok(done);
        }
        self.streams.room = Room::Shared;
        if self.lint {
            self.remark(
                "reached system limit for open files: starting to multiplex file descriptors",
            )?;
        }
        Ok(act(self))
    }
    /// PROCINFO, where the program can say how gawk is to work.
    pub(super) fn settings(&self) -> Option<&Array> {
        match &self.globals[PROCINFO as usize] {
            Arr(info) if !self.cfg.traditional => Some(info),
            _ => None,
        }
    }
    /// Whether PROCINFO says that the program goes on when output to PATH fails.
    fn nonfatal(&self, path: &[u8]) -> bool {
        // A file that is edited in place must not get its name back with a part missing.
        if standard(path) && self.edits.editing() {
            return false;
        }
        let Some(info) = self.settings() else {
            return false;
        };
        let has = |key: &[u8]| info.borrow().get(Look::text(key)).is_some();
        let between = self.globals[SUBSEP as usize].plain();
        let own = |path: &[u8]| has(&[path, b"NONFATAL"].join(&*between));
        has(b"NONFATAL")
            || match path {
                b"" => own(b"-") || own(b"/dev/stdout"),
                path => own(path),
            }
    }
    /// Write out all that was printed. Whether some was lost, which a warning has told then.
    pub(super) fn flush_all(&mut self) -> Res<bool> {
        let mut any = self.flush_standard()?;
        for (path, mut lost) in self.streams.flush_files() {
            let text = format!("file flush of `{}' failed: {}", path.diagnostic(), lost.why);
            lost.text.clone_from(&text);
            self.unwritten(lost)?;
            self.warn(&text);
            any = true;
        }
        Ok(any)
    }
    /// The same for standard output.
    pub(super) fn flush_standard(&mut self) -> Res<bool> {
        let Some(lost) = self.streams.flush_standard() else {
            return Ok(false);
        };
        let text = format!("error writing standard output: {}", lost.why);
        self.unwritten(lost)?;
        self.warn(&text);
        Ok(true)
    }
    /// Go on after LOST output if PROCINFO says so for each name that it was printed under, and
    /// keep the reason.
    #[cold]
    pub(super) fn unwritten(&mut self, lost: Lost) -> Res<()> {
        if lost.names.iter().all(|path| self.nonfatal(path)) {
            self.failed(&lost.why);
            return Ok(());
        }
        Err(Flow::Fail(Box::new(crate::Failure::Write(lost.text))))
    }

    /// The subscripts of ARRAY in ORDER.
    fn keys(&mut self, array: &Array, order: &str) -> Res<Keys> {
        if order.is_empty() || order == "@unsorted" {
            let array = array.borrow();
            let mut texts = Vec::new();
            let mut numbers = Vec::new();
            let run = array.run();
            if run.is_none() {
                numbers.extend(array.numbers());
                numbers.sort_unstable();
            }
            for key in array.apart() {
                // The first eight bytes settle most comparisons.
                if let Look::Bytes(s) = key.look() {
                    let mut start = [0; 8];
                    let len = s.len().min(8);
                    start[..len].copy_from_slice(&s[..len]);
                    texts.push((u64::from_be_bytes(start), key));
                }
            }
            texts.sort_unstable_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.text().cmp(&y.text())));
            let keys: Vec<_> = texts.into_iter().map(|(_, key)| key.value()).collect();
            return Ok(Keys {
                keys: keys.into_iter(),
                numbers: numbers.into_iter(),
                run: run.unwrap_or(0..0),
            });
        }
        let entries = self.sorted(array, order)?;
        let keys: Vec<_> = entries.iter().map(|(key, _)| key.value()).collect();
        Ok(Keys {
            keys: keys.into_iter(),
            numbers: Vec::new().into_iter(),
            run: 0..0,
        })
    }
}
