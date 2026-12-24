//! The parsed program becomes a list of operations for a stack machine.
//! Names turn into slots here, and conditions into jumps, so running a
//! rule looks nothing up. An assignment evaluates its right side before the
//! subscripts and field numbers of its left side, as observed with gawk.
use super::{
    cli::Config,
    parser::{Expr, Pattern, Program, Stmt},
    value::Value,
};
use std::collections::HashMap;

/// Variables with a fixed slot. Those before NR have an effect when they are
/// assigned, and the machine sees to it.
pub(super) const SPECIAL: [&str; 25] = [
    "NF",
    "FS",
    "FPAT",
    "FIELDWIDTHS",
    "RS",
    "IGNORECASE",
    "CONVFMT",
    "OFMT",
    "OFS",
    "LINT",
    "NR",
    "FNR",
    "ORS",
    "SUBSEP",
    "FILENAME",
    "RT",
    "RSTART",
    "RLENGTH",
    "ARGIND",
    "ERRNO",
    "PROCINFO",
    "ARGV",
    "ARGC",
    "ENVIRON",
    "PREC",
];
pub(super) const NF: u32 = 0;
pub(super) const FS: u32 = 1;
pub(super) const FPAT: u32 = 2;
pub(super) const FIELDWIDTHS: u32 = 3;
pub(super) const RS: u32 = 4;
pub(super) const IGNORECASE: u32 = 5;
pub(super) const CONVFMT: u32 = 6;
pub(super) const OFMT: u32 = 7;
pub(super) const OFS: u32 = 8;
pub(super) const LINT: u32 = 9;
pub(super) const NR: u32 = 10;
pub(super) const FNR: u32 = 11;
pub(super) const ORS: u32 = 12;
pub(super) const SUBSEP: u32 = 13;
pub(super) const FILENAME: u32 = 14;
pub(super) const RT: u32 = 15;
pub(super) const RSTART: u32 = 16;
pub(super) const RLENGTH: u32 = 17;
pub(super) const ARGIND: u32 = 18;
pub(super) const ERRNO: u32 = 19;
pub(super) const PROCINFO: u32 = 20;
pub(super) const ARGV: u32 = 21;
pub(super) const ARGC: u32 = 22;
pub(super) const ENVIRON: u32 = 23;
pub(super) const PREC: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Math {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cmp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

/// Where a result goes. The operands, if any, are on top of the stack: a
/// field number, a subscript, or an array and a subscript.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Global(u32),
    Special(u32),
    Local(u32),
    Field,
    GlobalItem(u32),
    LocalItem(u32),
    Item,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    Main,
    File,
    Pipe,
    Coprocess,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dest {
    Stdout,
    File,
    Append,
    Pipe,
    Coprocess,
}

/// A pattern known in advance, or the value on the stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Regex {
    Fixed(u32),
    Dynamic,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Separator {
    Default,
    Fixed(u32),
    Dynamic,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edit {
    Record,
    Target(Target),
    /// The text is no variable. It is on the stack, and the result is lost.
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Builtin {
    Length,
    Typeof,
    Isarray,
    Sprintf,
    Substr,
    Tolower,
    Toupper,
    Index,
    Int,
    Mkbool,
    Dcgettext,
    Sqrt,
    Log,
    Sin,
    Cos,
    Exp,
    Atan2,
    Strtonum,
    Srand,
    Rand,
    Systime,
    Mktime,
    Strftime,
    Compl,
    And,
    Or,
    Xor,
    Lshift,
    Rshift,
    System,
    Close,
    Fflush,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    Num(f64),
    /// The first constant is the value of a variable never assigned.
    Const(u32),
    Global(u32),
    Special(u32),
    Local(u32),
    /// A variable that may be an array or have no type yet.
    GlobalAny(u32),
    LocalAny(u32),
    /// The same for an argument of a function, which can give it a type.
    GlobalArg(u32),
    LocalArg(u32),
    ItemArg(Target),
    Field(u32),
    FieldTop,
    Load(Target),
    GlobalArray(u32),
    LocalArray(u32),
    SubArray,
    Join(u32),
    Pop,
    Store(Target, bool),
    Update(Target, Math, bool),
    /// Whether to add one, or subtract it, and whether the old value stays.
    Step(Target, bool, bool, bool),
    Extend(Target, u32),
    Math(Math),
    /// The same with a constant on the right, which is not zero if it divides.
    MathNum(Math, f64),
    Compare(Cmp),
    Negate,
    Plus,
    Not,
    Truth,
    Concat(u32),
    Match(Regex, bool),
    MatchRecord(u32),
    In,
    InGlobal(u32),
    InLocal(u32),
    Jump(u32),
    JumpIf(bool, u32),
    JumpCompare(Cmp, bool, u32),
    /// The same with a number on the right, or a variable and an integer.
    JumpCompareNum(Cmp, bool, u32, f64),
    JumpGlobalInt(Cmp, bool, u32, u32, i32),
    JumpCase(u32),
    JumpCaseMatch(u32, u32),
    JumpActive(u32, u32),
    SetActive(u32, bool),
    IterStart,
    IterNext(Target, u32),
    IterEnd,
    Print(u32, Dest),
    Printf(u32, Dest),
    Getline(Source, Option<Target>),
    Call(u32, u32),
    Return,
    Builtin(Builtin, u32),
    Split(Separator, bool, bool),
    MatchCall(Regex, bool),
    /// An entry of the edits.
    Substitute(u32),
    Gensub(Regex, bool),
    Sort(u32, bool),
    Delete(Target),
    DeleteAll,
    Next,
    NextFile,
    Exit(bool),
    End,
}

const _: () = assert!(std::mem::size_of::<Op>() == 16);

#[derive(Debug, Default)]
pub(super) struct Function {
    pub(super) name: String,
    pub(super) params: Vec<String>,
    pub(super) entry: usize,
}

#[derive(Debug, Default)]
pub(super) struct Code {
    pub(super) ops: Vec<Op>,
    pub(super) values: Vec<Value>,
    pub(super) regexes: Vec<Vec<u8>>,
    /// The pattern, whether every match counts, and what is changed.
    pub(super) edits: Vec<(Regex, bool, Edit)>,
    pub(super) functions: Vec<Function>,
    pub(super) names: Vec<String>,
    pub(super) begin: usize,
    pub(super) begin_file: usize,
    pub(super) records: usize,
    pub(super) end_file: usize,
    pub(super) end: usize,
    pub(super) reads: bool,
    pub(super) ranges: usize,
    lines: Vec<(usize, usize)>,
}

impl Code {
    /// The source line of the operation at PC.
    pub(super) fn line(&self, pc: usize) -> usize {
        let i = self.lines.partition_point(|&(at, _)| at <= pc);
        i.checked_sub(1).map_or(1, |i| self.lines[i].1)
    }
    pub(super) fn function(&self, name: &str) -> Option<usize> {
        self.functions.iter().position(|f| f.name == name)
    }
}

/// The parameters and the body of a function.
type Definition = (Vec<String>, Vec<Stmt>);
/// The exit status and the text, which starts after the line number.
type Failed = (u8, String);
type Done<T = ()> = Result<T, Failed>;

fn syntax(text: impl Into<String>) -> Failed {
    (1, text.into())
}

#[derive(Default)]
struct Loop {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    switch: bool,
}

struct Compiler<'a> {
    cfg: &'a Config,
    code: Code,
    globals: HashMap<String, u32>,
    functions: HashMap<&'a str, u32>,
    params: Option<&'a [String]>,
    loops: Vec<Loop>,
    /// The rule being compiled, if it runs between two files.
    hook: Option<&'static str>,
    line: usize,
    /// The last place that a jump leads to. Operations on both sides of it
    /// cannot become one.
    landed: usize,
}

fn assignment(op: &str) -> Option<Option<Math>> {
    Some(match op {
        "=" => None,
        "+=" => Some(Math::Add),
        "-=" => Some(Math::Sub),
        "*=" => Some(Math::Mul),
        "/=" => Some(Math::Div),
        "%=" => Some(Math::Rem),
        "^=" => Some(Math::Pow),
        _ => return None,
    })
}
fn math(op: &str) -> Option<Math> {
    Some(match op {
        "+" => Math::Add,
        "-" => Math::Sub,
        "*" => Math::Mul,
        "/" => Math::Div,
        "%" => Math::Rem,
        "^" => Math::Pow,
        _ => return None,
    })
}
fn comparison(op: &str) -> Option<Cmp> {
    Some(match op {
        "==" => Cmp::Eq,
        "!=" => Cmp::Ne,
        "<" => Cmp::Lt,
        ">" => Cmp::Gt,
        "<=" => Cmp::Le,
        ">=" => Cmp::Ge,
        _ => return None,
    })
}

pub(super) fn compile(program: &Program, cfg: &Config) -> Result<Code, (u8, String)> {
    let mut c = Compiler {
        cfg,
        code: Code {
            values: vec![Value::Unset],
            ..Default::default()
        },
        globals: HashMap::new(),
        functions: HashMap::new(),
        params: None,
        loops: Vec::new(),
        hook: None,
        landed: 0,
        line: 1,
    };
    for name in SPECIAL {
        c.global(name);
    }
    // A command-line assignment can name a variable the program lacks.
    for (name, _) in &cfg.vars {
        c.global(name);
    }
    let mut names: Vec<_> = program.functions.iter().collect();
    names.sort_unstable_by_key(|(name, _)| *name);
    for (i, (name, (params, _))) in names.iter().enumerate() {
        c.functions.insert(name, i as u32);
        c.code.functions.push(Function {
            name: (*name).clone(),
            params: params.clone(),
            entry: 0,
        });
    }
    c.program(program, &names)
        .map_err(|(status, text)| (status, format!("cmd. line:{}: {text}", c.line)))?;
    Ok(c.code)
}

impl<'a> Compiler<'a> {
    fn program(
        &mut self,
        program: &'a Program,
        functions: &[(&'a String, &'a Definition)],
    ) -> Done {
        for (i, (name, (params, body))) in functions.iter().enumerate() {
            for param in params {
                if param == *name {
                    return Err(syntax(format!(
                        "error: function `{name}': cannot use function name as parameter name"
                    )));
                }
                if SPECIAL.contains(&param.as_str()) && !self.cfg.traditional {
                    return Err(syntax(format!(
                        "error: function `{name}': cannot use special variable `{param}' as a function parameter"
                    )));
                }
            }
            self.code.functions[i].entry = self.here();
            self.params = Some(params);
            self.block(body)?;
            self.emit(Op::Const(0));
            self.emit(Op::Return);
            self.params = None;
        }
        self.code.begin = self.rules(program, |p| *p == Pattern::Begin)?;
        self.code.begin_file = self.rules(program, |p| *p == Pattern::BeginFile)?;
        self.code.end_file = self.rules(program, |p| *p == Pattern::EndFile)?;
        self.code.end = self.rules(program, |p| *p == Pattern::End)?;
        self.code.records = self.rules(program, |p| {
            matches!(p, Pattern::Always | Pattern::Test(_) | Pattern::Range(..))
        })?;
        self.code.reads = program.rules.iter().any(|(p, _)| *p != Pattern::Begin);
        Ok(())
    }
    fn rules(&mut self, program: &'a Program, chosen: impl Fn(&Pattern) -> bool) -> Done<usize> {
        let entry = self.here();
        for (pattern, body) in program.rules.iter().filter(|(p, _)| chosen(p)) {
            self.hook = match pattern {
                Pattern::BeginFile => Some("BEGINFILE"),
                Pattern::EndFile => Some("ENDFILE"),
                _ => None,
            };
            let skip = match pattern {
                Pattern::Test(e) => self.branch(e, false)?,
                Pattern::Range(first, last) => {
                    let i = self.code.ranges as u32;
                    self.code.ranges += 1;
                    let active = self.emit(Op::JumpActive(i, 0));
                    let skip = self.branch(first, false)?;
                    self.emit(Op::SetActive(i, true));
                    self.land(active);
                    let more = self.branch(last, false)?;
                    self.emit(Op::SetActive(i, false));
                    self.land_all(more);
                    skip
                }
                _ => Vec::new(),
            };
            self.block(body)?;
            self.land_all(skip);
        }
        self.emit(Op::End);
        Ok(entry)
    }

    fn here(&self) -> usize {
        self.code.ops.len()
    }
    fn emit(&mut self, op: Op) -> usize {
        self.code.ops.push(op);
        self.here() - 1
    }
    /// Make the jump at PC lead to the next operation.
    fn land(&mut self, pc: usize) {
        self.landed = self.here();
        let here = self.landed as u32;
        match &mut self.code.ops[pc] {
            Op::Jump(to)
            | Op::JumpIf(_, to)
            | Op::JumpCompare(.., to)
            | Op::JumpCompareNum(.., to, _)
            | Op::JumpGlobalInt(_, _, to, ..)
            | Op::JumpCase(to)
            | Op::JumpCaseMatch(_, to)
            | Op::JumpActive(_, to)
            | Op::IterNext(_, to) => *to = here,
            op => unreachable!("{op:?}"),
        }
    }
    /// Take back the number that was just pushed, if it was one and nothing
    /// jumps past it.
    fn number(&mut self) -> Option<f64> {
        match self.code.ops.last() {
            Some(&Op::Num(n)) if self.landed < self.here() => {
                self.code.ops.pop();
                Some(n)
            }
            _ => None,
        }
    }
    fn land_all(&mut self, jumps: Vec<usize>) {
        for pc in jumps {
            self.land(pc);
        }
    }
    fn jump_back(&mut self, to: usize) {
        self.emit(Op::Jump(to as u32));
    }
    fn global(&mut self, name: &str) -> u32 {
        if let Some(&slot) = self.globals.get(name) {
            return slot;
        }
        let slot = self.code.names.len() as u32;
        self.code.names.push(name.to_owned());
        self.globals.insert(name.to_owned(), slot);
        slot
    }
    fn local(&self, name: &str) -> Option<u32> {
        self.params?
            .iter()
            .position(|p| p == name)
            .map(|i| i as u32)
    }
    fn constant(&mut self, s: &[u8]) {
        let i = self
            .code
            .values
            .iter()
            .position(|v| v.bytes() == Some(s))
            .unwrap_or_else(|| {
                self.code.values.push(Value::text(s));
                self.code.values.len() - 1
            });
        self.emit(Op::Const(i as u32));
    }
    fn regex(&mut self, s: &[u8]) -> u32 {
        let known = self.code.regexes.iter().position(|r| r == s);
        known.unwrap_or_else(|| {
            self.code.regexes.push(s.to_vec());
            self.code.regexes.len() - 1
        }) as u32
    }

    /// Push the operands of an assignable expression.
    fn target(&mut self, e: &'a Expr) -> Done<Target> {
        Ok(match e {
            Expr::Var(name) => match self.local(name) {
                Some(i) => Target::Local(i),
                None => match self.global(name) {
                    slot if slot < SPECIAL.len() as u32 => Target::Special(slot),
                    slot => Target::Global(slot),
                },
            },
            Expr::Field(e) => {
                self.expr(e)?;
                Target::Field
            }
            Expr::Index(base, keys) => {
                if let Expr::Var(name) = base.as_ref() {
                    let local = self.local(name);
                    let slot = local.unwrap_or_else(|| self.global(name));
                    self.key(keys)?;
                    return Ok(match local {
                        Some(_) => Target::LocalItem(slot),
                        None => Target::GlobalItem(slot),
                    });
                }
                self.array(base)?;
                self.key(keys)?;
                Target::Item
            }
            _ => return Err(syntax("syntax error")),
        })
    }
    fn array(&mut self, e: &'a Expr) -> Done {
        match e {
            Expr::Var(name) => {
                let op = match self.local(name) {
                    Some(i) => Op::LocalArray(i),
                    None => Op::GlobalArray(self.global(name)),
                };
                self.emit(op);
            }
            Expr::Index(base, keys) => {
                self.array(base)?;
                self.key(keys)?;
                self.emit(Op::SubArray);
            }
            _ => return Err(syntax("syntax error")),
        }
        Ok(())
    }
    fn key(&mut self, keys: &'a [Expr]) -> Done {
        for key in keys {
            self.expr(key)?;
        }
        if keys.len() > 1 {
            self.emit(Op::Join(keys.len() as u32));
        }
        Ok(())
    }
    /// Push a pattern, unless it is written between slashes.
    fn pattern(&mut self, e: &'a Expr) -> Done<Regex> {
        if let Expr::Regex(s) = e {
            return Ok(Regex::Fixed(self.regex(s)));
        }
        self.expr(e)?;
        Ok(Regex::Dynamic)
    }

    /// Jump when the truth of E is WHEN. The caller lands the jumps.
    fn branch(&mut self, e: &'a Expr, when: bool) -> Done<Vec<usize>> {
        match e {
            Expr::Unary(op, a) if op == "!" => return self.branch(a, !when),
            Expr::Binary(op, a, b) if op == "&&" || op == "||" => {
                // The value of the left side that decides the whole.
                let decides = op == "||";
                let mut jumps = self.branch(a, decides)?;
                if decides == when {
                    jumps.extend(self.branch(b, when)?);
                    return Ok(jumps);
                }
                let others = self.branch(b, when)?;
                self.land_all(jumps);
                return Ok(others);
            }
            Expr::Binary(op, a, b) => {
                if let Some(cmp) = comparison(op) {
                    self.expr(a)?;
                    self.expr(b)?;
                    let op = match self.number() {
                        Some(n) => match (self.code.ops.last(), n as i32) {
                            (Some(&Op::Global(slot)), i)
                                if f64::from(i) == n && self.landed < self.here() =>
                            {
                                self.code.ops.pop();
                                Op::JumpGlobalInt(cmp, when, 0, slot, i)
                            }
                            _ => Op::JumpCompareNum(cmp, when, 0, n),
                        },
                        None => Op::JumpCompare(cmp, when, 0),
                    };
                    return Ok(vec![self.emit(op)]);
                }
            }
            _ => {}
        }
        self.expr(e)?;
        Ok(vec![self.emit(Op::JumpIf(when, 0))])
    }

    /// Push the value of E.
    fn expr(&mut self, e: &'a Expr) -> Done {
        match e {
            Expr::Num(s) if self.cfg.big && !s.contains(['e', 'E']) => {
                self.code.values.push(Value::Big(s.as_str().into()));
                self.emit(Op::Const(self.code.values.len() as u32 - 1));
            }
            Expr::Num(s) => {
                let n = s.parse().map_err(|_| syntax("invalid number"))?;
                self.emit(Op::Num(n));
            }
            Expr::Str(s) => self.constant(s),
            Expr::Regex(s) => {
                let i = self.regex(s);
                self.emit(Op::MatchRecord(i));
            }
            Expr::Var(_) => match self.target(e)? {
                Target::Global(i) => {
                    self.emit(Op::Global(i));
                }
                Target::Special(i) => {
                    self.emit(Op::Special(i));
                }
                Target::Local(i) => {
                    self.emit(Op::Local(i));
                }
                _ => unreachable!(),
            },
            Expr::Field(i) => {
                if let Expr::Num(n) = i.as_ref() {
                    if let Ok(n @ 0..=1_000_000) = n.parse() {
                        self.emit(Op::Field(n));
                        return Ok(());
                    }
                }
                self.expr(i)?;
                self.emit(Op::FieldTop);
            }
            Expr::Index(..) => {
                let target = self.target(e)?;
                self.emit(Op::Load(target));
            }
            Expr::Call(name, args) => self.call(name, args)?,
            Expr::Unary(op, a) => match op.as_str() {
                "!" => {
                    self.expr(a)?;
                    self.emit(Op::Not);
                }
                "-" | "+" => {
                    self.expr(a)?;
                    let last = self.code.ops.last_mut();
                    match last {
                        Some(Op::Num(n)) if matches!(**a, Expr::Num(_)) => {
                            if op == "-" {
                                *n = 0. - *n;
                            }
                        }
                        _ => {
                            self.emit(if op == "-" { Op::Negate } else { Op::Plus });
                        }
                    }
                }
                _ => self.step(op, a, true)?,
            },
            Expr::Binary(op, a, b) => self.binary(op, a, b)?,
            Expr::Ternary(test, yes, no) => {
                let skip = self.branch(test, false)?;
                self.expr(yes)?;
                let done = self.emit(Op::Jump(0));
                self.land_all(skip);
                self.expr(no)?;
                self.land(done);
            }
            Expr::Tuple(items) => self.key(items)?,
            Expr::Getline(target, src) => {
                let source = match (src, self.hook) {
                    (None, Some(rule)) => {
                        return Err(syntax(format!(
                            "error: non-redirected `getline' invalid inside `{rule}' rule"
                        )))
                    }
                    (None, None) => Source::Main,
                    (Some((op, e)), _) => {
                        self.expr(e)?;
                        match op.as_str() {
                            "|" => Source::Pipe,
                            "|&" => Source::Coprocess,
                            _ => Source::File,
                        }
                    }
                };
                let target = match target {
                    Some(e) => Some(self.target(e)?),
                    None => None,
                };
                self.emit(Op::Getline(source, target));
            }
        }
        Ok(())
    }
    fn step(&mut self, op: &str, a: &'a Expr, keep: bool) -> Done {
        let target = self.target(a)?;
        self.emit(Op::Step(
            target,
            op.ends_with("++"),
            op.starts_with("post"),
            keep,
        ));
        Ok(())
    }
    fn assign(&mut self, op: Option<Math>, a: &'a Expr, b: &'a Expr, keep: bool) -> Done {
        self.expr(b)?;
        let target = self.target(a)?;
        self.emit(match op {
            None => Op::Store(target, keep),
            Some(op) => Op::Update(target, op, keep),
        });
        Ok(())
    }
    fn binary(&mut self, op: &str, a: &'a Expr, b: &'a Expr) -> Done {
        if let Some(math) = assignment(op) {
            return self.assign(math, a, b, true);
        }
        match op {
            "in" => {
                self.expr(a)?;
                let op = match b {
                    Expr::Var(name) => match self.local(name) {
                        Some(i) => Op::InLocal(i),
                        None => Op::InGlobal(self.global(name)),
                    },
                    _ => {
                        self.array(b)?;
                        Op::In
                    }
                };
                self.emit(op);
            }
            "&&" | "||" => {
                let decides = op == "||";
                let short = self.branch(a, decides)?;
                self.expr(b)?;
                self.emit(Op::Truth);
                let done = self.emit(Op::Jump(0));
                self.land_all(short);
                self.emit(Op::Num(if decides { 1. } else { 0. }));
                self.land(done);
            }
            "~" | "!~" => {
                self.expr(a)?;
                let regex = self.pattern(b)?;
                self.emit(Op::Match(regex, op == "~"));
            }
            " " => {
                let mut parts = vec![b];
                let mut head = a;
                while let Expr::Binary(op, left, right) = head {
                    if op != " " {
                        break;
                    }
                    parts.push(right);
                    head = left;
                }
                parts.push(head);
                for part in parts.iter().rev() {
                    self.expr(part)?;
                }
                self.emit(Op::Concat(parts.len() as u32));
            }
            _ => {
                self.expr(a)?;
                self.expr(b)?;
                if let Some(cmp) = comparison(op) {
                    self.emit(Op::Compare(cmp));
                } else if let Some(math) = math(op) {
                    if let (Expr::Num(_), [.., Op::Num(_), Op::Num(0.)]) =
                        (a, self.code.ops.as_slice())
                    {
                        match math {
                            Math::Div => return Err(syntax("error: division by zero attempted")),
                            Math::Rem => {
                                return Err(syntax("error: division by zero attempted in `%'"))
                            }
                            _ => {}
                        }
                    }
                    let zero = |n: &f64| *n == 0. && matches!(math, Math::Div | Math::Rem);
                    if matches!(self.code.ops.last(), Some(Op::Num(n)) if zero(n)) {
                        self.emit(Op::Math(math));
                    } else {
                        let op = self
                            .number()
                            .map_or(Op::Math(math), |n| Op::MathNum(math, n));
                        self.emit(op);
                    }
                } else {
                    return Err(syntax("syntax error"));
                }
            }
        }
        Ok(())
    }

    /// Whether evaluating E leaves every variable alone, so that it can come
    /// before the variable it is appended to is read.
    fn read_only(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(_) | Expr::Str(_) | Expr::Num(_) | Expr::Regex(_) => true,
            Expr::Field(i) => self.read_only(i),
            Expr::Index(base, keys) => {
                self.read_only(base) && keys.iter().all(|key| self.read_only(key))
            }
            Expr::Call(name, args) => {
                matches!(
                    name.as_str(),
                    "sprintf" | "substr" | "length" | "tolower" | "toupper" | "int" | "index"
                ) && !self.functions.contains_key(name.as_str())
                    && args.iter().all(|arg| self.read_only(arg))
            }
            Expr::Ternary(test, yes, no) => {
                self.read_only(test) && self.read_only(yes) && self.read_only(no)
            }
            Expr::Binary(op, a, b) => {
                assignment(op).is_none() && self.read_only(a) && self.read_only(b)
            }
            _ => false,
        }
    }
    /// Compile `s = s x` so that it adds to the bytes S already holds.
    fn extend(&mut self, a: &'a Expr, b: &'a Expr) -> Done<bool> {
        let Expr::Var(name) = a else {
            return Ok(false);
        };
        let mut parts = Vec::new();
        let mut head = b;
        while let Expr::Binary(op, left, right) = head {
            if op != " " || !self.read_only(right) {
                return Ok(false);
            }
            parts.push(right);
            head = left;
        }
        if parts.is_empty() || !matches!(head, Expr::Var(n) if n == name) {
            return Ok(false);
        }
        let target = self.target(a)?;
        if matches!(target, Target::Special(_)) {
            return Ok(false);
        }
        for part in parts.iter().rev() {
            self.expr(part)?;
        }
        self.emit(Op::Extend(target, parts.len() as u32));
        Ok(true)
    }
    /// Evaluate E for its effects.
    fn discard(&mut self, e: &'a Expr) -> Done {
        match e {
            Expr::Binary(op, a, b) => {
                if let Some(math) = assignment(op) {
                    if math.is_none() && self.extend(a, b)? {
                        return Ok(());
                    }
                    return self.assign(math, a, b, false);
                }
            }
            Expr::Unary(op, a) if op.len() > 1 => return self.step(op, a, false),
            _ => {}
        }
        self.expr(e)?;
        self.emit(Op::Pop);
        Ok(())
    }

    fn block(&mut self, body: &'a [Stmt]) -> Done {
        for stmt in body {
            self.statement(stmt)?;
        }
        Ok(())
    }
    fn body(&mut self, body: &'a [Stmt]) -> Done<Loop> {
        self.loops.push(Loop::default());
        self.block(body)?;
        Ok(self.loops.pop().unwrap_or_default())
    }
    fn statement(&mut self, stmt: &'a Stmt) -> Done {
        match stmt {
            Stmt::Located(line, inner) => {
                self.line = *line;
                self.code.lines.push((self.here(), *line));
                self.statement(inner)?;
            }
            Stmt::Expr(e) => self.discard(e)?,
            Stmt::Print(formatted, args, redirect) => {
                for arg in args {
                    self.expr(arg)?;
                }
                let dest = match redirect {
                    None => Dest::Stdout,
                    Some((op, e)) => {
                        self.expr(e)?;
                        match op.as_str() {
                            ">>" => Dest::Append,
                            "|" => Dest::Pipe,
                            "|&" => Dest::Coprocess,
                            _ => Dest::File,
                        }
                    }
                };
                let n = args.len() as u32;
                self.emit(if *formatted {
                    Op::Printf(n, dest)
                } else {
                    Op::Print(n, dest)
                });
            }
            Stmt::If(test, yes, no) => {
                let skip = self.branch(test, false)?;
                self.block(yes)?;
                if no.is_empty() {
                    self.land_all(skip);
                } else {
                    let done = self.emit(Op::Jump(0));
                    self.land_all(skip);
                    self.block(no)?;
                    self.land(done);
                }
            }
            Stmt::While(test, body) => {
                let start = self.here();
                let done = self.branch(test, false)?;
                let jumps = self.body(body)?;
                for pc in jumps.continues {
                    self.code.ops[pc] = Op::Jump(start as u32);
                }
                self.jump_back(start);
                self.land_all(done);
                self.land_all(jumps.breaks);
            }
            Stmt::Do(body, test) => {
                let start = self.here();
                let jumps = self.body(body)?;
                self.land_all(jumps.continues);
                for pc in self.branch(test, true)? {
                    self.aim(pc, start);
                }
                self.land_all(jumps.breaks);
            }
            Stmt::For(init, test, step, body) => {
                if let Some(e) = init {
                    self.discard(e)?;
                }
                // The test stands below the body, so a round takes one jump.
                let done = match test {
                    Some(e) => self.branch(e, false)?,
                    None => Vec::new(),
                };
                let start = self.here();
                let jumps = self.body(body)?;
                self.land_all(jumps.continues);
                if let Some(e) = step {
                    self.discard(e)?;
                }
                match test {
                    Some(e) => {
                        for pc in self.branch(e, true)? {
                            self.aim(pc, start);
                        }
                    }
                    None => self.jump_back(start),
                }
                self.land_all(done);
                self.land_all(jumps.breaks);
            }
            Stmt::ForIn(name, array, body) => {
                self.array(array)?;
                self.emit(Op::IterStart);
                let target = match self.local(name) {
                    Some(i) => Target::Local(i),
                    None => match self.global(name) {
                        slot if slot < SPECIAL.len() as u32 => Target::Special(slot),
                        slot => Target::Global(slot),
                    },
                };
                let start = self.emit(Op::IterNext(target, 0));
                let jumps = self.body(body)?;
                for pc in jumps.continues {
                    self.code.ops[pc] = Op::Jump(start as u32);
                }
                self.jump_back(start);
                self.land(start);
                self.land_all(jumps.breaks);
                self.emit(Op::IterEnd);
            }
            Stmt::Switch(e, cases) => self.switch(e, cases)?,
            Stmt::Break => {
                let jump = self.emit(Op::Jump(0));
                match self.loops.last_mut() {
                    Some(l) => l.breaks.push(jump),
                    None => {
                        return Err(syntax(
                            "error: `break' is not allowed outside a loop or switch",
                        ))
                    }
                }
            }
            Stmt::Continue => {
                let jump = self.emit(Op::Jump(0));
                match self.loops.iter_mut().rfind(|l| !l.switch) {
                    Some(l) => l.continues.push(jump),
                    None => return Err(syntax("error: `continue' is not allowed outside a loop")),
                }
            }
            Stmt::Next => {
                if let Some(rule) = self.hook {
                    return Err(syntax(format!("error: `next' used in {rule} action")));
                }
                self.emit(Op::Next);
            }
            Stmt::NextFile => {
                self.emit(Op::NextFile);
            }
            Stmt::Exit(e) => {
                if let Some(e) = e {
                    self.expr(e)?;
                }
                self.emit(Op::Exit(e.is_some()));
            }
            Stmt::Return(e) => {
                match e {
                    Some(e) => self.expr(e)?,
                    None => {
                        self.emit(Op::Const(0));
                    }
                }
                self.emit(Op::Return);
            }
            Stmt::Delete(e) => match e {
                Expr::Index(..) => {
                    let target = self.target(e)?;
                    self.emit(Op::Delete(target));
                }
                _ => {
                    self.array(e)?;
                    self.emit(Op::DeleteAll);
                }
            },
        }
        Ok(())
    }
    /// Make the conditional jump at PC lead back to START.
    fn aim(&mut self, pc: usize, start: usize) {
        match &mut self.code.ops[pc] {
            Op::JumpIf(_, to)
            | Op::JumpCompare(.., to)
            | Op::JumpCompareNum(.., to, _)
            | Op::JumpGlobalInt(_, _, to, ..) => *to = start as u32,
            op => unreachable!("{op:?}"),
        }
    }
    fn switch(&mut self, e: &'a Expr, cases: &'a [(Option<Expr>, Vec<Stmt>)]) -> Done {
        self.expr(e)?;
        let mut jumps = Vec::new();
        for (case, _) in cases {
            jumps.push(match case {
                None => None,
                Some(Expr::Regex(s)) => {
                    let i = self.regex(s);
                    Some(self.emit(Op::JumpCaseMatch(i, 0)))
                }
                Some(e) => {
                    self.expr(e)?;
                    Some(self.emit(Op::JumpCase(0)))
                }
            });
        }
        self.emit(Op::Pop);
        let other = self.emit(Op::Jump(0));
        self.loops.push(Loop {
            switch: true,
            ..Default::default()
        });
        let mut default = false;
        for ((_, body), jump) in cases.iter().zip(jumps) {
            default |= jump.is_none();
            self.land(jump.unwrap_or(other));
            self.block(body)?;
        }
        if !default {
            self.land(other);
        }
        let ended = self.loops.pop().unwrap_or_default();
        self.land_all(ended.breaks);
        Ok(())
    }

    fn call(&mut self, name: &'a str, args: &'a [Expr]) -> Done {
        if let Some(&f) = self.functions.get(name) {
            for arg in args {
                match arg {
                    Expr::Var(_) => {
                        let op = match self.target(arg)? {
                            Target::Global(i) => Op::GlobalArg(i),
                            Target::Local(i) => Op::LocalArg(i),
                            Target::Special(i) => Op::GlobalAny(i),
                            _ => unreachable!(),
                        };
                        self.emit(op);
                    }
                    Expr::Index(..) => {
                        let target = self.target(arg)?;
                        self.emit(Op::ItemArg(target));
                    }
                    _ => self.expr(arg)?,
                }
            }
            if args.len() > self.code.functions[f as usize].params.len() {
                eprintln!(
                    "{}: cmd. line:{}: warning: function `{name}' called with more arguments than declared",
                    super::program_name(self.cfg),
                    self.line
                );
            }
            self.emit(Op::Call(f, args.len() as u32));
            return Ok(());
        }
        let undefined = || (2, format!("fatal: function `{name}' not defined"));
        if self.cfg.traditional
            && matches!(
                name,
                "mkbool"
                    | "dcgettext"
                    | "gensub"
                    | "patsplit"
                    | "asort"
                    | "asorti"
                    | "isarray"
                    | "typeof"
                    | "strtonum"
                    | "and"
                    | "or"
                    | "xor"
                    | "lshift"
                    | "rshift"
                    | "compl"
                    | "systime"
                    | "mktime"
                    | "strftime"
            )
        {
            return Err(undefined());
        }
        let count = args.len();
        let counted = |min: usize, max: usize| {
            if (min..=max).contains(&count) {
                Ok(())
            } else {
                Err(syntax(format!(
                    "{count} is invalid as number of arguments for {name}"
                )))
            }
        };
        match name {
            "split" | "patsplit" => {
                counted(2, 4)?;
                self.expr(&args[0])?;
                self.array(&args[1])?;
                let separator = match args.get(2) {
                    None => Separator::Default,
                    Some(e) => match self.pattern(e)? {
                        Regex::Fixed(i) => Separator::Fixed(i),
                        Regex::Dynamic => Separator::Dynamic,
                    },
                };
                if let Some(e) = args.get(3) {
                    self.array(e)?;
                }
                self.emit(Op::Split(separator, name == "patsplit", count == 4));
                return Ok(());
            }
            "match" => {
                counted(2, 3)?;
                self.expr(&args[0])?;
                let regex = self.pattern(&args[1])?;
                if let Some(e) = args.get(2) {
                    self.array(e)?;
                }
                self.emit(Op::MatchCall(regex, count == 3));
                return Ok(());
            }
            "sub" | "gsub" => {
                counted(2, 3)?;
                let regex = self.pattern(&args[0])?;
                self.expr(&args[1])?;
                let edit = match args.get(2) {
                    None => Edit::Record,
                    Some(e @ (Expr::Var(_) | Expr::Field(_) | Expr::Index(..))) => {
                        Edit::Target(self.target(e)?)
                    }
                    Some(e) => {
                        self.expr(e)?;
                        Edit::Text
                    }
                };
                self.code.edits.push((regex, name == "gsub", edit));
                self.emit(Op::Substitute(self.code.edits.len() as u32 - 1));
                return Ok(());
            }
            "gensub" => {
                counted(3, 4)?;
                let regex = self.pattern(&args[0])?;
                self.expr(&args[1])?;
                self.expr(&args[2])?;
                if let Some(e) = args.get(3) {
                    self.expr(e)?;
                }
                self.emit(Op::Gensub(regex, count == 4));
                return Ok(());
            }
            "asort" | "asorti" => {
                counted(1, 3)?;
                self.array(&args[0])?;
                if let Some(e) = args.get(1) {
                    self.array(e)?;
                }
                if let Some(e) = args.get(2) {
                    self.expr(e)?;
                }
                self.emit(Op::Sort(count as u32, name == "asorti"));
                return Ok(());
            }
            _ => {}
        }
        let (builtin, min, max) = match name {
            "length" => (Builtin::Length, 0, 1),
            "typeof" => (Builtin::Typeof, 1, 1),
            "isarray" => (Builtin::Isarray, 1, 1),
            "sprintf" => (Builtin::Sprintf, 1, usize::MAX),
            "substr" => (Builtin::Substr, 2, 3),
            "tolower" => (Builtin::Tolower, 1, 1),
            "toupper" => (Builtin::Toupper, 1, 1),
            "index" => (Builtin::Index, 2, 2),
            "int" => (Builtin::Int, 1, 1),
            "mkbool" => (Builtin::Mkbool, 1, 1),
            "dcgettext" => (Builtin::Dcgettext, 1, 3),
            "sqrt" => (Builtin::Sqrt, 1, 1),
            "log" => (Builtin::Log, 1, 1),
            "sin" => (Builtin::Sin, 1, 1),
            "cos" => (Builtin::Cos, 1, 1),
            "exp" => (Builtin::Exp, 1, 1),
            "atan2" => (Builtin::Atan2, 2, 2),
            "strtonum" => (Builtin::Strtonum, 1, 1),
            "srand" => (Builtin::Srand, 0, 1),
            "rand" => (Builtin::Rand, 0, 0),
            "systime" => (Builtin::Systime, 0, 0),
            "mktime" => (Builtin::Mktime, 1, 2),
            "strftime" => (Builtin::Strftime, 0, 3),
            "compl" => (Builtin::Compl, 1, 1),
            "and" => (Builtin::And, 2, usize::MAX),
            "or" => (Builtin::Or, 2, usize::MAX),
            "xor" => (Builtin::Xor, 2, usize::MAX),
            "lshift" => (Builtin::Lshift, 2, 2),
            "rshift" => (Builtin::Rshift, 2, 2),
            "system" => (Builtin::System, 1, 1),
            "close" => (Builtin::Close, 1, 2),
            "fflush" => (Builtin::Fflush, 0, 1),
            _ => return Err(undefined()),
        };
        counted(min, max)?;
        let any = matches!(
            builtin,
            Builtin::Length | Builtin::Typeof | Builtin::Isarray
        );
        for arg in args {
            match arg {
                Expr::Var(_) if any => {
                    let op = match self.target(arg)? {
                        Target::Global(i) | Target::Special(i) => Op::GlobalAny(i),
                        Target::Local(i) => Op::LocalAny(i),
                        _ => unreachable!(),
                    };
                    self.emit(op);
                }
                Expr::Index(..) if any => {
                    let target = self.target(arg)?;
                    self.emit(Op::ItemArg(target));
                }
                // This function, given no arguments, takes one as a field.
                Expr::Field(_) if builtin == Builtin::Typeof => {
                    self.expr(arg)?;
                    self.emit(Op::Builtin(builtin, 0));
                    return Ok(());
                }
                Expr::Regex(_) if builtin == Builtin::Index => {
                    return Err((
                        2,
                        "fatal: index: regexp constant as second argument is not allowed".into(),
                    ))
                }
                _ => self.expr(arg)?,
            }
        }
        self.emit(Op::Builtin(builtin, count as u32));
        Ok(())
    }
}
