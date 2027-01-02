//! The parsed program becomes a list of operations for a stack machine.
//! Names turn into slots here, and conditions into jumps, so running a
//! rule looks nothing up. An assignment evaluates its right side before the
//! subscripts and field numbers of its left side, as observed with gawk.
use super::{
    cli::{Config, Lint},
    exact, inplace, modules,
    parser::{self, Expr, Pattern, Program, Stmt},
    value::{self, Value},
};
use bu_num::{Context, Round};
use std::{collections::HashMap, rc::Rc};

/// Variables with a fixed slot. Those before NR have an effect when they are
/// assigned, and the machine sees to it.
pub(super) const SPECIAL: [&str; 28] = [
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
    "BINMODE",
    "ROUNDMODE",
    "TEXTDOMAIN",
];
/// The special variables that the traditional language lacks.
const ADDED: [&str; 12] = [
    "FPAT",
    "FIELDWIDTHS",
    "IGNORECASE",
    "LINT",
    "RT",
    "ARGIND",
    "ERRNO",
    "PROCINFO",
    "PREC",
    "BINMODE",
    "ROUNDMODE",
    "TEXTDOMAIN",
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
pub(super) const BINMODE: u32 = 25;
pub(super) const ROUNDMODE: u32 = 26;
pub(super) const TEXTDOMAIN: u32 = 27;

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
    /// The same with a subscript that is not on the stack: among the operands, the one here
    /// gives it, and the next one is the array.
    ItemOf(u32),
    Item,
    /// An element of SYMTAB, which is the variable it names.
    Symbol,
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
    /// The empty pattern, which every character ends.
    Every,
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
    Dcngettext,
    Bindtextdomain,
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
    /// A variable whose length is asked for, which makes it a scalar if it is no array.
    Measured(Target),
    Field(u32),
    FieldTop,
    /// The field whose number is in a variable.
    FieldGlobal(u32),
    FieldLocal(u32),
    /// An operation on the last N values that takes them from where they are. The operands
    /// from this place on say where that is, and each of them pushes one value.
    ConcatOf(u32, u32),
    SubstrOf(u32, u32),
    LengthOf(u32),
    /// Update a global variable by one operand.
    UpdateOf(u32, Math, u32),
    ExtendOf(Target, u32),
    /// Compare the value on the stack with an operand.
    JumpCompareOf(Cmp, bool, u32, u32),
    Load(Target),
    GlobalArray(u32),
    LocalArray(u32),
    SubArray,
    /// The array that an element of SYMTAB is.
    SymbolArray,
    /// An element of FUNCTAB.
    FunctionNamed,
    /// SYMTAB, or else FUNCTAB.
    Table(bool),
    Join(u32),
    Pop,
    /// Lint warns that a condition was an assignment.
    Tested,
    Store(Target, bool),
    Update(Target, Math, bool),
    /// Whether to add one, or subtract it, and whether the old value stays.
    Step(Target, bool, bool, bool),
    Extend(Target, u32),
    Math(Math),
    /// The same with a constant on the right, which is not zero if it divides.
    MathNum(Math, f64),
    /// The same with a parameter on the left and an integer on the right.
    MathLocalInt(Math, u32, i32),
    Compare(Cmp),
    Negate,
    Plus,
    Not,
    Truth,
    Concat(u32),
    Match(Regex, bool),
    MatchRecord(u32),
    In,
    /// The same for the array in a variable.
    Has(Target),
    Jump(u32),
    JumpIf(bool, u32),
    JumpCompare(Cmp, bool, u32),
    /// The same with a number on the right, or a variable and an integer.
    JumpCompareNum(Cmp, bool, u32, f64),
    JumpGlobalInt(Cmp, bool, u32, u32, i32),
    JumpLocalInt(Cmp, bool, u32, u32, i32),
    JumpCase(u32),
    JumpCaseMatch(u32, u32),
    JumpActive(u32, u32),
    SetActive(u32, bool),
    /// Begin a loop over an array, whose size may change without a word if false.
    IterStart(bool),
    IterNext(Target, u32),
    IterEnd,
    Print(u32, Dest),
    Printf(u32, Dest),
    Getline(Source, Option<Target>),
    Call(u32, u32),
    /// Find the function that the text on the stack names, and call it with
    /// the arguments that follow.
    Named,
    CallNamed(u32),
    /// A function of a module, by its place in the texts.
    Module(u32, u32),
    Return,
    Builtin(Builtin, u32),
    Split(Separator, bool, bool),
    MatchCall(Regex, bool),
    /// An entry of the edits.
    Substitute(u32),
    Gensub(Regex, bool),
    Sort(u32, bool),
    Delete(Target),
    /// The array in an element that is deleted from, or nothing if it is not there.
    SubArrayFound,
    DeleteAll,
    Next,
    NextFile,
    Exit(bool),
    /// The parts of the library that edits in place.
    StartEdit,
    FinishEdit,
    /// Count for the profile.
    Count(u32),
    /// Let the debugger look at what follows, which is on this line, or at what a function
    /// returned to if there is none. Only a program that is debugged has these.
    Stop(u32),
    /// A return that the debugger's user wrote outside of a function.
    Refused,
    /// Stop with one of the texts.
    Fail(u32),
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
    /// What pushes the values of the operations that need not have them on the stack.
    pub(super) operands: Vec<Op>,
    pub(super) regexes: Vec<Vec<u8>>,
    /// The pattern, whether every match counts, and what is changed.
    pub(super) edits: Vec<(Regex, bool, Edit)>,
    pub(super) functions: Vec<Function>,
    pub(super) names: Vec<String>,
    pub(super) begin: usize,
    pub(super) begin_file: usize,
    /// Whether there is a rule there.
    pub(super) has_begin_file: bool,
    pub(super) records: usize,
    /// The patterns that alone decide which records the rules do anything about.
    pub(super) sieve: Vec<u32>,
    /// Where the rules go on with a record that the only pattern of the sieve matches.
    pub(super) matched: usize,
    pub(super) end_file: usize,
    pub(super) end: usize,
    pub(super) reads: bool,
    pub(super) ranges: usize,
    pub(super) texts: Vec<String>,
    /// What the operations say that need an array for a function and find none.
    pub(super) wanted: HashMap<usize, String>,
    /// Where the operations of each rule and function start, and the line of the source where
    /// it starts, for the debugger.
    pub(super) items: Vec<(usize, usize)>,
    /// What each count is of: a place in the source, and an arm there.
    pub(super) counts: Vec<(usize, usize)>,
    lines: Vec<(usize, usize)>,
}

impl Code {
    /// Follow the rules for a record that none of the patterns between slashes matches. If that
    /// leads to the end past nothing else, most records can be passed over without the rules.
    fn find_sieve(&mut self) {
        let mut at = self.records;
        let mut sieve = Vec::new();
        while let [Op::MatchRecord(i), Op::JumpIf(when, to), ..] = self.ops[at..] {
            if sieve.is_empty() {
                self.matched = if when { to as usize } else { at + 2 };
            }
            sieve.push(i);
            let next = if when { at + 2 } else { to as usize };
            if next <= at {
                // A loop, which such a record may never leave.
                return;
            }
            at = next;
        }
        if matches!(self.ops[at], Op::End) {
            self.sieve = sieve;
        }
    }
    /// The source line of the operation at PC. It is 0 before the first.
    pub(super) fn line(&self, pc: usize) -> usize {
        if pc == usize::MAX {
            return 0;
        }
        let i = self.lines.partition_point(|&(at, _)| at <= pc);
        i.checked_sub(1).map_or(1, |i| self.lines[i].1)
    }
    pub(super) fn function(&self, name: &str) -> Option<usize> {
        self.functions
            .binary_search_by(|f| f.name.as_str().cmp(name))
            .ok()
    }
}

/// The function of the language that NAME is, if its arguments are values.
pub(super) fn builtin(name: &str) -> Option<Builtin> {
    Some(match name {
        "length" => Builtin::Length,
        "typeof" => Builtin::Typeof,
        "isarray" => Builtin::Isarray,
        "sprintf" => Builtin::Sprintf,
        "substr" => Builtin::Substr,
        "tolower" => Builtin::Tolower,
        "toupper" => Builtin::Toupper,
        "index" => Builtin::Index,
        "int" => Builtin::Int,
        "mkbool" => Builtin::Mkbool,
        parser::MARK | "dcgettext" => Builtin::Dcgettext,
        "dcngettext" => Builtin::Dcngettext,
        "bindtextdomain" => Builtin::Bindtextdomain,
        "sqrt" => Builtin::Sqrt,
        "log" => Builtin::Log,
        "sin" => Builtin::Sin,
        "cos" => Builtin::Cos,
        "exp" => Builtin::Exp,
        "atan2" => Builtin::Atan2,
        "strtonum" => Builtin::Strtonum,
        "srand" => Builtin::Srand,
        "rand" => Builtin::Rand,
        "systime" => Builtin::Systime,
        "mktime" => Builtin::Mktime,
        "strftime" => Builtin::Strftime,
        "compl" => Builtin::Compl,
        "and" => Builtin::And,
        "or" => Builtin::Or,
        "xor" => Builtin::Xor,
        "lshift" => Builtin::Lshift,
        "rshift" => Builtin::Rshift,
        "system" => Builtin::System,
        "close" => Builtin::Close,
        "fflush" => Builtin::Fflush,
        _ => return None,
    })
}

/// The pattern that E is, between slashes or as a value.
fn fixed(e: &Expr) -> Option<&[u8]> {
    match e.bare() {
        Expr::Regex(s) => Some(s),
        Expr::Unary(op, e) if op == "@" => fixed(e),
        _ => None,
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
    /// How -M reads constants.
    context: Context,
    code: Code,
    globals: HashMap<String, u32>,
    functions: HashMap<&'a str, u32>,
    params: Option<&'a [String]>,
    loops: Vec<Loop>,
    /// The rule being compiled, if it runs between two files.
    hook: Option<&'static str>,
    line: usize,
    /// Where each line of the source starts.
    starts: Vec<usize>,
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

/// Compile PROGRAM. Its variables get their places after those that have NAMES already. The
/// constants of its last function are rounded as LAST says, if that is there.
pub(super) fn compile(
    program: &Program,
    cfg: &Config,
    names: &[String],
    last: Option<Context>,
) -> Result<Code, (u8, String)> {
    // The command line decides how constants are rounded.
    let mut context = Context::new(53, Round::Nearest);
    let settings = |(name, _): &&(String, _)| matches!(name.as_str(), "PREC" | "ROUNDMODE");
    for (name, text) in cfg.vars.iter().filter(settings) {
        let found = exact::setting(name, text, value::prefix(text), context);
        if let Some(Ok(found)) = found {
            context = found;
        }
    }
    let mut c = Compiler {
        cfg,
        context,
        code: Code {
            values: vec![Value::Blank],
            ..Default::default()
        },
        globals: HashMap::new(),
        functions: HashMap::new(),
        params: None,
        loops: Vec::new(),
        hook: None,
        landed: 0,
        line: 1,
        starts: Vec::new(),
    };
    let breaks = cfg.source.bytes().enumerate().filter(|b| b.1 == b'\n');
    c.starts = std::iter::once(0).chain(breaks.map(|b| b.0 + 1)).collect();
    for name in names {
        c.global(name);
    }
    for name in SPECIAL {
        c.global(name);
    }
    // A command-line assignment can name a variable the program lacks.
    for (name, _) in &cfg.vars {
        c.global(name);
    }
    for name in modules::variables(&cfg.modules) {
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
    c.program(program, &names, last)
        .map_err(|(status, text)| (status, format!("{}: {text}", cfg.place(c.line))))?;
    Ok(c.code)
}

impl<'a> Compiler<'a> {
    fn program(
        &mut self,
        program: &'a Program,
        functions: &[(&'a String, &'a Definition)],
        last: Option<Context>,
    ) -> Done {
        for (i, (name, (params, body))) in functions.iter().enumerate() {
            if i + 1 == functions.len() {
                self.context = last.unwrap_or(self.context);
            }
            let at = program.function_at.get(*name).copied();
            let at = at.unwrap_or(usize::MAX);
            self.line = self.line_of(at);
            for param in params {
                let param = param.as_str();
                let hidden = self.cfg.traditional && ADDED.contains(&param);
                if SPECIAL.contains(&param) && !hidden {
                    return Err(syntax(format!(
                        "error: function `{name}': cannot use special variable `{param}' as a function parameter"
                    )));
                }
            }
            self.code.functions[i].entry = self.here();
            self.code.items.push((self.here(), self.line));
            self.params = Some(params);
            self.count(at, 0);
            self.block(body)?;
            self.push_op(Op::Const(0));
            self.push_op(Op::Return);
            self.params = None;
        }
        self.code.begin = self.rules(program, &[], |p| *p == Pattern::Begin)?;
        self.code.begin_file =
            self.rules(program, &inplace::AT_FILE, |p| *p == Pattern::BeginFile)?;
        let begins = |(p, _): &(Pattern, _)| *p == Pattern::BeginFile;
        self.code.has_begin_file = self.cfg.inplace.is_some() || program.rules.iter().any(begins);
        self.code.end_file = self.rules(program, &[], |p| *p == Pattern::EndFile)?;
        self.code.end = self.rules(program, &inplace::AT_END, |p| *p == Pattern::End)?;
        self.code.records = self.rules(program, &[], |p| {
            matches!(p, Pattern::Always | Pattern::Test(_) | Pattern::Range(..))
        })?;
        // A trace has the instructions for each record.
        if !self.cfg.trace {
            self.code.find_sieve();
        }
        self.code.reads =
            self.cfg.inplace.is_some() || program.rules.iter().any(|(p, _)| *p != Pattern::Begin);
        Ok(())
    }
    /// Compile the chosen rules, with the operations OWN where the library
    /// that edits in place stands among them.
    fn rules(
        &mut self,
        program: &'a Program,
        own: &[(usize, Op)],
        chosen: impl Fn(&Pattern) -> bool,
    ) -> Done<usize> {
        let entry = self.here();
        let mut library = self.cfg.inplace;
        for (i, (pattern, body)) in program.rules.iter().enumerate() {
            if !chosen(pattern) {
                continue;
            }
            let at = program.rule_at[i];
            if let Some(start) = library.take_if(|start| *start < at) {
                self.edit(start, own);
            }
            self.mark(self.line_of(at));
            self.code.items.push((self.here(), self.line));
            self.count(at, 0);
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
            if matches!(
                pattern,
                Pattern::Always | Pattern::Test(_) | Pattern::Range(..)
            ) {
                self.count(at, 1);
            }
            self.block(body)?;
            // To print the record without an action is part of the pattern.
            if let [Stmt::Print(..)] = body.as_slice() {
                let before = self.here() - 2;
                if matches!(self.code.ops[before], Op::Stop(_)) {
                    self.code.ops.remove(before);
                }
            }
            self.land_all(skip);
        }
        if let Some(start) = library {
            self.edit(start, own);
        }
        self.emit(Op::End);
        Ok(entry)
    }
    /// Emit each of the operations on its line of the library at START.
    fn edit(&mut self, start: usize, own: &[(usize, Op)]) {
        for &(line, op) in own {
            self.mark(self.line_of(start) + line - 1);
            self.emit(op);
        }
    }

    fn here(&self) -> usize {
        self.code.ops.len()
    }
    fn emit(&mut self, op: Op) -> usize {
        if self.cfg.debug.is_some() {
            return self.watched(op);
        }
        self.push_op(op)
    }
    fn push_op(&mut self, op: Op) -> usize {
        self.code.ops.push(op);
        self.here() - 1
    }
    /// Emit an operation with what lets the debugger stop before it, and after a call.
    #[cold]
    fn watched(&mut self, op: Op) -> usize {
        // These belong to no line of their own.
        let hidden = matches!(
            op,
            Op::Pop
                | Op::Jump(_)
                | Op::JumpIf(..)
                | Op::JumpActive(..)
                | Op::SetActive(..)
                | Op::Concat(_)
                | Op::ConcatOf(..)
                | Op::Join(_)
                | Op::IterStart(_)
                | Op::IterEnd
                | Op::Tested
                | Op::Truth
                | Op::Count(_)
                | Op::End
        );
        if !hidden {
            self.stop();
        }
        let at = self.push_op(op);
        if matches!(op, Op::Call(..) | Op::CallNamed(_)) {
            self.push_op(Op::Stop(0));
        }
        at
    }
    /// Let the debugger stop at this line.
    fn stop(&mut self) {
        if self.cfg.debug.is_some() {
            self.push_op(Op::Stop(self.line as u32));
        }
    }
    /// Read an expression on another line, if E is one. The line goes back at `leave`.
    fn approach(&mut self, e: &'a Expr) -> &'a Expr {
        if let Expr::At(line, e) = e {
            self.mark(*line);
            return e;
        }
        e
    }
    fn leave(&mut self, line: usize) {
        if self.line != line {
            self.mark(line);
        }
    }
    /// The line that has the byte AT of the source.
    fn line_of(&self, at: usize) -> usize {
        self.starts.partition_point(|&start| start <= at)
    }
    /// What follows stands on LINE.
    fn mark(&mut self, line: usize) {
        self.line = line;
        self.code.lines.push((self.here(), line));
    }
    /// Count what follows, if there is to be a profile.
    fn count(&mut self, at: usize, arm: usize) {
        if self.cfg.profile.is_some() && at != usize::MAX {
            self.code.counts.push((at, arm));
            self.emit(Op::Count(self.code.counts.len() as u32 - 1));
        }
    }
    fn text(&mut self, text: String) -> u32 {
        self.code.texts.push(text);
        self.code.texts.len() as u32 - 1
    }
    fn fail(&mut self, text: String) {
        let text = self.text(text);
        self.emit(Op::Fail(text));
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
            | Op::JumpCompareOf(.., to, _)
            | Op::JumpGlobalInt(_, _, to, ..)
            | Op::JumpLocalInt(_, _, to, ..)
            | Op::JumpCase(to)
            | Op::JumpCaseMatch(_, to)
            | Op::JumpActive(_, to)
            | Op::IterNext(_, to) => *to = here,
            op => unreachable!("{op:?}"),
        }
    }
    /// Take back the operations that push the last N values, if each is one that only looks a
    /// value up, and nothing jumps past it. Give their place among the operands.
    fn operands(&mut self, n: usize) -> Option<u32> {
        let start = self.here().checked_sub(n).filter(|&at| self.landed <= at)?;
        let simple = |op: &Op| {
            matches!(
                op,
                Op::Num(_)
                    | Op::Const(_)
                    | Op::Global(_)
                    | Op::Local(_)
                    | Op::Field(_)
                    | Op::FieldGlobal(_)
                    | Op::FieldLocal(_)
                    | Op::Measured(Target::Global(_) | Target::Local(_))
            )
        };
        if !self.code.ops[start..].iter().all(simple) {
            return None;
        }
        let at = self.code.operands.len() as u32;
        self.code.operands.extend(self.code.ops.drain(start..));
        Some(at)
    }
    /// TARGET, with its subscript taken back from the stack if that is only looked up.
    fn direct(&mut self, target: Target) -> Target {
        let array = match target {
            Target::GlobalItem(i) => Op::GlobalArray(i),
            Target::LocalItem(i) => Op::LocalArray(i),
            _ => return target,
        };
        // The debugger stops before each value.
        if self.cfg.debug.is_some() {
            return target;
        }
        let Some(at) = self.operands(1) else {
            return target;
        };
        self.code.operands.push(array);
        Target::ItemOf(at)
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
    /// Whether NAME is SYMTAB, or else FUNCTAB, if it is one of them.
    fn table(&self, name: &str) -> Option<bool> {
        let own = || self.local(name).is_some() || self.globals.contains_key(name);
        match name {
            _ if self.cfg.traditional => None,
            "SYMTAB" if !own() => Some(true),
            "FUNCTAB" if !own() => Some(false),
            _ => None,
        }
    }
    /// Whether E is one of these tables, or with SYMBOLS only SYMTAB.
    fn is_table(&self, e: &Expr, symbols: bool) -> bool {
        matches!(e.bare(), Expr::Var(name) if self.table(name) == Some(symbols))
    }
    fn constant(&mut self, s: &[u8]) {
        let i = self
            .code
            .values
            .iter()
            .position(|v| v.bytes() == Some(s) && !matches!(v, Value::Pattern(_)))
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

    fn variable(&mut self, name: &str) -> Target {
        match self.local(name) {
            Some(i) => Target::Local(i),
            None => match self.global(name) {
                slot if slot < SPECIAL.len() as u32 => Target::Special(slot),
                slot => Target::Global(slot),
            },
        }
    }
    /// Push the value of a variable.
    fn read(&mut self, name: &str) {
        let op = match self.variable(name) {
            Target::Special(i) => Op::Special(i),
            Target::Local(i) => Op::Local(i),
            Target::Global(i) => Op::Global(i),
            _ => unreachable!(),
        };
        self.emit(op);
    }
    /// Push the operands of an assignable expression.
    fn target(&mut self, e: &'a Expr) -> Done<Target> {
        Ok(match e {
            Expr::At(_, e) => return self.target(e),
            Expr::Var(name) if self.table(name).is_some() => {
                self.fail(format!("attempt to use array `{name}' in a scalar context"));
                Target::Special(PROCINFO)
            }
            Expr::Var(name) => self.variable(name),
            Expr::Field(e) => {
                self.expr(e)?;
                Target::Field
            }
            Expr::Index(base, keys) if self.is_table(base, true) => {
                self.key(keys)?;
                Target::Symbol
            }
            Expr::Index(base, keys) => {
                let own = |name: &str| self.table(name).is_none();
                if let Some(name) = base.variable().filter(|name| own(name)) {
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
            Expr::At(_, e) => return self.array(e),
            Expr::Var(name) => {
                if let Some(symbols) = self.table(name) {
                    self.emit(Op::Table(symbols));
                    return Ok(());
                }
                let op = match self.local(name) {
                    Some(i) => Op::LocalArray(i),
                    None => Op::GlobalArray(self.global(name)),
                };
                self.emit(op);
            }
            Expr::Index(base, keys) => {
                let symbols = self.is_table(base, true);
                if !symbols {
                    self.array(base)?;
                }
                self.key(keys)?;
                self.emit(if symbols {
                    Op::SymbolArray
                } else {
                    Op::SubArray
                });
            }
            _ => return Err(syntax("syntax error")),
        }
        Ok(())
    }
    /// Push an array to delete from. No element is made on the way to it.
    fn array_found(&mut self, e: &'a Expr) -> Done {
        match e.bare() {
            Expr::Index(base, keys) if !self.is_table(base, true) => {
                self.array_found(base)?;
                self.key(keys)?;
                self.emit(Op::SubArrayFound);
                Ok(())
            }
            e => self.array(e),
        }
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
        if let Some(s) = fixed(e) {
            return Ok(Regex::Fixed(self.regex(s)));
        }
        self.expr(e)?;
        Ok(Regex::Dynamic)
    }
    /// Push the array that the function NAME takes as the argument WHICH.
    fn array_for(&mut self, name: &str, which: &str, e: &'a Expr) -> Done {
        let wanted = format!("{name}: {which} argument is not an array");
        let line = self.line;
        let e = self.approach(e);
        if matches!(e, Expr::Var(_) | Expr::Index(..)) {
            self.array(e)?;
            self.code.wanted.insert(self.here() - 1, wanted);
        } else {
            self.expr(e)?;
            self.fail(wanted);
        }
        self.leave(line);
        Ok(())
    }

    /// Jump when the truth of E is WHEN. The caller lands the jumps.
    fn branch(&mut self, e: &'a Expr, when: bool) -> Done<Vec<usize>> {
        match e {
            Expr::At(line, e) => {
                let around = self.line;
                self.mark(*line);
                let jumps = self.branch(e, when)?;
                self.leave(around);
                return Ok(jumps);
            }
            Expr::Unary(op, a) if op == "!" => return self.branch(a, !when),
            // The debugger stops at each of these operators.
            Expr::Binary(op, a, b) if (op == "&&" || op == "||") && self.cfg.debug.is_none() => {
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
                        Some(n) => match self.variable_before(n) {
                            Some((Op::Global(slot), i)) => Op::JumpGlobalInt(cmp, when, 0, slot, i),
                            Some((Op::Local(slot), i)) => Op::JumpLocalInt(cmp, when, 0, slot, i),
                            _ => Op::JumpCompareNum(cmp, when, 0, n),
                        },
                        None => match self.operands(1) {
                            Some(at) => Op::JumpCompareOf(cmp, when, 0, at),
                            None => Op::JumpCompare(cmp, when, 0),
                        },
                    };
                    return Ok(vec![self.emit(op)]);
                }
            }
            _ => {}
        }
        self.expr(e)?;
        Ok(vec![self.emit(Op::JumpIf(when, 0))])
    }

    /// Take back the operation before, if it pushes a variable that a small integer N follows.
    fn variable_before(&mut self, n: f64) -> Option<(Op, i32)> {
        // No integer stands for the zero with a sign.
        let is_same = |i: &i32| f64::from(*i).to_bits() == n.to_bits();
        let whole = Some(n as i32).filter(|i| is_same(i) && self.landed < self.here())?;
        match self.code.ops.last() {
            Some(Op::Global(_) | Op::Local(_)) => Some((self.code.ops.pop()?, whole)),
            _ => None,
        }
    }

    /// Push the value of E.
    fn expr(&mut self, e: &'a Expr) -> Done {
        match e {
            Expr::Num(s) if self.cfg.big => {
                let op = match exact::constant(s, self.context).into() {
                    Value::Num(n) => Op::Num(n),
                    v => {
                        self.code.values.push(v);
                        Op::Const(self.code.values.len() as u32 - 1)
                    }
                };
                self.emit(op);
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
            Expr::Var(name) => match self.table(name) {
                Some(symbols) => {
                    self.emit(Op::Table(symbols));
                }
                None => self.read(name),
            },
            Expr::Field(i) => {
                if let Expr::Num(n) = i.as_ref() {
                    if let Ok(n @ 0..=1_000_000) = n.parse() {
                        self.emit(Op::Field(n));
                        return Ok(());
                    }
                }
                self.expr(i)?;
                let op = match self.code.ops.last() {
                    Some(&Op::Global(i)) if self.landed < self.here() => Op::FieldGlobal(i),
                    Some(&Op::Local(i)) if self.landed < self.here() => Op::FieldLocal(i),
                    _ => {
                        self.emit(Op::FieldTop);
                        return Ok(());
                    }
                };
                self.code.ops.pop();
                self.emit(op);
            }
            Expr::Index(base, keys) if self.is_table(base, false) => {
                self.key(keys)?;
                self.emit(Op::FunctionNamed);
            }
            Expr::Index(..) => {
                let target = self.target(e)?;
                let target = self.direct(target);
                self.emit(Op::Load(target));
            }
            Expr::Call(name, args) => self.call(name, args)?,
            Expr::Paren(_) => return Err(syntax("syntax error")),
            Expr::At(line, e) => {
                let around = self.line;
                self.mark(*line);
                self.expr(e)?;
                self.leave(around);
            }
            Expr::Tested(e) => {
                self.expr(e)?;
                self.emit(Op::Tested);
            }
            Expr::Unary(op, a) => match op.as_str() {
                "@" => match a.as_ref() {
                    Expr::Regex(s) => {
                        self.code.values.push(Value::Pattern(s.as_slice().into()));
                        self.emit(Op::Const(self.code.values.len() as u32 - 1));
                    }
                    _ => return Err(syntax("syntax error")),
                },
                "!" => {
                    self.expr(a)?;
                    self.emit(Op::Not);
                }
                "-" | "+" => {
                    self.expr(a)?;
                    let last = self.code.ops.last_mut();
                    match last {
                        // The number has its precision already. Minus the whole number 0 is
                        // another number with -M.
                        Some(Op::Const(_)) if op == "-" && matches!(**a, Expr::Num(_)) => {
                            if let Some(Value::Big(n)) = self.code.values.last_mut() {
                                *n = Rc::new(n.minus());
                            }
                        }
                        Some(Op::Num(n))
                            if matches!(**a, Expr::Num(_)) && !(self.cfg.big && *n == 0.) =>
                        {
                            if op == "-" {
                                *n = -*n;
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
    /// Let no assignment change FUNCTAB.
    fn guard(&mut self, a: &Expr) {
        if matches!(a.bare(), Expr::Index(base, _) if self.is_table(base, false)) {
            self.fail("cannot assign to elements of FUNCTAB".into());
        }
    }
    fn step(&mut self, op: &str, a: &'a Expr, keep: bool) -> Done {
        self.guard(a);
        let target = self.target(a)?;
        let target = self.direct(target);
        self.emit(Op::Step(
            target,
            op.ends_with("++"),
            op.starts_with("post"),
            keep,
        ));
        Ok(())
    }
    fn assign(&mut self, op: Option<Math>, a: &'a Expr, b: &'a Expr, keep: bool) -> Done {
        match b.bare() {
            // The debugger does not stop at a constant on a line of its own.
            constant @ (Expr::Num(..) | Expr::Str(_)) if op.is_none() => self.expr(constant)?,
            _ => self.expr(b)?,
        }
        self.guard(a);
        let target = self.target(a)?;
        let target = self.direct(target);
        let op = match (op, target) {
            (None, _) => Op::Store(target, keep),
            (Some(op), Target::Global(slot)) if !keep => match self.operands(1) {
                Some(at) => Op::UpdateOf(slot, op, at),
                None => Op::Update(target, op, keep),
            },
            (Some(op), _) => Op::Update(target, op, keep),
        };
        self.emit(op);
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
                    Expr::Var(name) if self.table(name).is_none() => {
                        let target = match self.local(name) {
                            Some(i) => Target::LocalItem(i),
                            None => Target::GlobalItem(self.global(name)),
                        };
                        Op::Has(self.direct(target))
                    }
                    _ => {
                        self.array(b)?;
                        Op::In
                    }
                };
                self.emit(op);
            }
            "&&" | "||" => {
                let decides = op == "||";
                let short = if self.cfg.debug.is_some() {
                    self.expr(a)?;
                    self.stop();
                    vec![self.push_op(Op::JumpIf(decides, 0))]
                } else {
                    self.branch(a, decides)?
                };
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
                let n = parts.len();
                let at = self.operands(n);
                if let Some(at) = at.map(|at| at as usize) {
                    let text = |op: &Op| match op {
                        Op::Const(i) => self.code.values[*i as usize].bytes(),
                        _ => None,
                    };
                    let all: Option<Vec<_>> = self.code.operands[at..].iter().map(text).collect();
                    if let Some(text) = all.map(|all| all.concat()) {
                        self.code.operands.truncate(at);
                        self.constant(&text);
                        return Ok(());
                    }
                }
                let op = match at {
                    Some(at) => Op::ConcatOf(at, n as u32),
                    None => Op::Concat(n as u32),
                };
                self.emit(op);
            }
            _ => {
                self.expr(a)?;
                self.expr(b)?;
                if let Some(cmp) = comparison(op) {
                    self.emit(Op::Compare(cmp));
                } else if let Some(math) = math(op) {
                    let zero = |n: &f64| *n == 0. && matches!(math, Math::Div | Math::Rem);
                    if matches!(self.code.ops.last(), Some(Op::Num(n)) if zero(n)) {
                        self.emit(Op::Math(math));
                    } else {
                        let op = match self.number() {
                            Some(n) => match self.variable_before(n) {
                                Some((Op::Local(slot), i)) => Op::MathLocalInt(math, slot, i),
                                Some((global, _)) => {
                                    self.code.ops.push(global);
                                    Op::MathNum(math, n)
                                }
                                None => Op::MathNum(math, n),
                            },
                            None => Op::Math(math),
                        };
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
    /// Whether E, which is read only, can tell if an array has an element. A variable that is
    /// passed to length() can be an array.
    fn counts(e: &Expr) -> bool {
        match e {
            Expr::Field(i) => Self::counts(i),
            Expr::Index(base, keys) => Self::counts(base) || keys.iter().any(Self::counts),
            Expr::Call(name, args) => {
                name == "length" && matches!(args.as_slice(), [Expr::Var(_) | Expr::Index(..)])
                    || args.iter().any(Self::counts)
            }
            Expr::Ternary(test, yes, no) => [test, yes, no].into_iter().any(|e| Self::counts(e)),
            Expr::Binary(op, a, b) => op == "in" || Self::counts(a) || Self::counts(b),
            _ => false,
        }
    }
    /// Compile `s = s x` so that it adds to the bytes S already holds. X is evaluated before S
    /// is read, so nothing in it may tell the difference: --lint would, by what it says first.
    fn extend(&mut self, a: &'a Expr, b: &'a Expr) -> Done<bool> {
        if self.cfg.lint != Lint::Off {
            return Ok(false);
        }
        let (base, item) = match a {
            Expr::Index(base, keys)
                if keys
                    .iter()
                    .all(|key| self.read_only(key) && !Self::counts(key)) =>
            {
                (&**base, true)
            }
            e => (e, false),
        };
        if !matches!(base, Expr::Var(name) if self.table(name).is_none()) {
            return Ok(false);
        }
        let mut parts = Vec::new();
        let mut head = b;
        while let Expr::Binary(op, left, right) = head {
            if op != " " || !self.read_only(right) || item && Self::counts(right) {
                return Ok(false);
            }
            parts.push(right);
            head = left;
        }
        if parts.is_empty() || head != a {
            return Ok(false);
        }
        let target = self.target(a)?;
        if matches!(target, Target::Special(_)) {
            return Ok(false);
        }
        for part in parts.iter().rev() {
            self.expr(part)?;
        }
        let alone = (parts.len() == 1 && !item).then(|| self.operands(1));
        let alone = alone.flatten();
        let op = match alone {
            Some(at) => Op::ExtendOf(target, at),
            None => Op::Extend(target, parts.len() as u32),
        };
        self.emit(op);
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
    fn statement(&mut self, mut stmt: &'a Stmt) -> Done {
        let mut at = usize::MAX;
        while let Stmt::Located(spot, inner) = stmt {
            self.mark(spot.line);
            at = spot.at;
            stmt = inner;
        }
        let line = self.line;
        self.count(at, 0);
        match stmt {
            Stmt::Located(..) | Stmt::Close(_) => return Err(syntax("syntax error")),
            Stmt::Expr(e) => self.discard(e)?,
            Stmt::Print(formatted, args, redirect) => {
                // This writes the record, as print alone does.
                let record = |e: &Expr| matches!(e, Expr::Field(i) if **i == Expr::Num("0".into()));
                let args = match args.as_slice() {
                    [e] if !*formatted && record(e) => &[],
                    args => args,
                };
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
                self.count(at, 1);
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
                self.count(at, 1);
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
                self.count(at, 1);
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
                self.count(at, 1);
                let jumps = self.body(body)?;
                self.land_all(jumps.continues);
                self.mark(line);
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
            Stmt::ForIn(key, array, body) => {
                self.array(array)?;
                // The usual way to empty an array, before there was another.
                let empties = match body.as_slice() {
                    [Stmt::Located(_, one)] => match (&**one, array, key) {
                        (Stmt::Delete(Expr::Index(from, keys)), Expr::Var(_), Expr::Var(_)) => {
                            **from == *array && matches!(keys.as_slice(), [k] if k == key)
                        }
                        _ => false,
                    },
                    _ => false,
                };
                self.emit(Op::IterStart(!empties));
                let target = self.target(key)?;
                let start = self.here();
                let next = self.emit(Op::IterNext(target, 0));
                self.count(at, 1);
                let jumps = self.body(body)?;
                for pc in jumps.continues {
                    self.code.ops[pc] = Op::Jump(start as u32);
                }
                self.jump_back(start);
                self.land(next);
                self.land_all(jumps.breaks);
                self.emit(Op::IterEnd);
            }
            Stmt::Switch(e, cases) => self.switch(e, cases, at)?,
            Stmt::Break => {
                self.stop();
                let jump = self.emit(Op::Jump(0));
                match self.loops.last_mut() {
                    Some(l) => l.breaks.push(jump),
                    None => return Err(syntax("syntax error")),
                }
            }
            Stmt::Continue => {
                self.stop();
                let jump = self.emit(Op::Jump(0));
                match self.loops.iter_mut().rfind(|l| !l.switch) {
                    Some(l) => l.continues.push(jump),
                    None => return Err(syntax("syntax error")),
                }
            }
            Stmt::Next => {
                self.emit(Op::Next);
            }
            Stmt::NextFile => {
                self.emit(Op::NextFile);
            }
            Stmt::Refused => {
                self.emit(Op::Refused);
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
            Stmt::Delete(Expr::At(_, e)) => self.delete(e)?,
            Stmt::Delete(Expr::Var(name)) if self.table(name).is_some() => {
                return Err((2, format!("fatal: `delete' is not allowed with {name}")));
            }
            Stmt::Delete(Expr::Index(base, _)) if matches!(base.as_ref(), Expr::Var(name) if self.table(name).is_some()) =>
            {
                let name = if self.is_table(base, true) {
                    "SYMTAB"
                } else {
                    "FUNCTAB"
                };
                return Err((2, format!("fatal: `delete' is not allowed with {name}")));
            }
            Stmt::Delete(e) => self.delete(e)?,
        }
        Ok(())
    }
    fn delete(&mut self, e: &'a Expr) -> Done {
        match e {
            Expr::Index(base, keys) => {
                let target = match &**base {
                    Expr::Index(..) => {
                        self.array_found(base)?;
                        self.key(keys)?;
                        Target::Item
                    }
                    _ => self.target(e)?,
                };
                let target = self.direct(target);
                self.emit(Op::Delete(target));
            }
            _ => {
                self.array(e)?;
                self.emit(Op::DeleteAll);
            }
        }
        Ok(())
    }
    /// Make the conditional jump at PC lead back to START.
    fn aim(&mut self, pc: usize, start: usize) {
        match &mut self.code.ops[pc] {
            Op::JumpIf(_, to)
            | Op::JumpCompare(.., to)
            | Op::JumpCompareNum(.., to, _)
            | Op::JumpCompareOf(.., to, _)
            | Op::JumpGlobalInt(_, _, to, ..)
            | Op::JumpLocalInt(_, _, to, ..) => *to = start as u32,
            op => unreachable!("{op:?}"),
        }
    }
    fn switch(&mut self, e: &'a Expr, cases: &'a [(Option<Expr>, Vec<Stmt>)], at: usize) -> Done {
        self.expr(e)?;
        let mut jumps = Vec::new();
        for (case, _) in cases {
            jumps.push(match case.as_ref().map(|e| self.approach(e)) {
                None => None,
                Some(e) if fixed(e).is_some() => {
                    let i = self.regex(fixed(e).unwrap_or_default());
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
        for (i, ((_, body), jump)) in cases.iter().zip(jumps).enumerate() {
            default |= jump.is_none();
            self.land(jump.unwrap_or(other));
            self.count(at, 1 + i);
            self.block(body)?;
        }
        if !default {
            self.land(other);
        }
        let ended = self.loops.pop().unwrap_or_default();
        self.land_all(ended.breaks);
        Ok(())
    }

    /// Push an argument of a function that can make an array of it.
    fn argument(&mut self, arg: &'a Expr) -> Done {
        let line = self.line;
        match self.approach(arg) {
            Expr::Var(name) if self.table(name).is_none() => {
                let op = match self.variable(name) {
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
            arg => self.expr(arg)?,
        }
        self.leave(line);
        Ok(())
    }
    /// Compile a call. The parser has counted the arguments of the functions
    /// of the language.
    fn call(&mut self, name: &'a str, args: &'a [Expr]) -> Done {
        let count = args.len();
        if let Some(id) = name.strip_prefix('@') {
            self.read(id);
            self.emit(Op::Named);
            for arg in args {
                self.argument(arg)?;
            }
            self.emit(Op::CallNamed(count as u32));
            return Ok(());
        }
        if let Some(&f) = self.functions.get(name) {
            for arg in args {
                self.argument(arg)?;
            }
            self.emit(Op::Call(f, count as u32));
            return Ok(());
        }
        if self.cfg.traditional && parser::NEW.contains(&name) {
            self.fail(format!("function `{name}' not defined"));
            return Ok(());
        }
        if modules::function(&self.cfg.modules, name).is_some() {
            for (i, arg) in args.iter().enumerate() {
                if name == "reada" && matches!(arg, Expr::Var(name) if self.table(name).is_some()) {
                    self.fail("reada: SYMTAB and FUNCTAB cannot be filled".into());
                } else if modules::arrays(name).contains(&i) {
                    self.argument(arg)?;
                } else {
                    self.expr(arg)?;
                }
            }
            let name = self.text(name.to_owned());
            self.emit(Op::Module(name, count as u32));
            return Ok(());
        }
        match (name, args) {
            ("split" | "patsplit", [text, array, rest @ ..]) => {
                self.expr(text)?;
                self.array_for(name, "second", array)?;
                let separator = match rest.first() {
                    None => Separator::Default,
                    Some(e) if fixed(e) == Some(b"") && name == "split" => Separator::Every,
                    Some(e) => match self.pattern(e)? {
                        Regex::Fixed(i) => Separator::Fixed(i),
                        Regex::Dynamic => Separator::Dynamic,
                    },
                };
                if let Some(e) = rest.get(1) {
                    if self.cfg.traditional {
                        self.fail("split: fourth argument is a gawk extension".into());
                    }
                    self.array_for(name, "fourth", e)?;
                }
                self.emit(Op::Split(separator, name == "patsplit", rest.len() > 1));
                return Ok(());
            }
            ("match", [text, pattern, rest @ ..]) => {
                self.expr(text)?;
                let regex = self.pattern(pattern)?;
                if let Some(e) = rest.first() {
                    self.array_for(name, "third", e)?;
                }
                self.emit(Op::MatchCall(regex, !rest.is_empty()));
                return Ok(());
            }
            ("sub" | "gsub", [pattern, text, rest @ ..]) => {
                let regex = self.pattern(pattern)?;
                self.expr(text)?;
                let edit = match rest.first() {
                    None => Edit::Record,
                    Some(e)
                        if matches!(e.bare(), Expr::Var(_) | Expr::Field(_) | Expr::Index(..)) =>
                    {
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
            ("gensub", [pattern, rest @ ..]) => {
                let regex = self.pattern(pattern)?;
                for e in rest {
                    self.expr(e)?;
                }
                self.emit(Op::Gensub(regex, count == 4));
                return Ok(());
            }
            ("asort" | "asorti", _) => {
                for (i, e) in args.iter().enumerate() {
                    if i < 2 {
                        self.array_for(name, ["first", "second"][i], e)?;
                    } else {
                        self.expr(e)?;
                    }
                }
                self.emit(Op::Sort(count as u32, name == "asorti"));
                return Ok(());
            }
            _ => {}
        }
        // A function that is missing only matters when it is called.
        let Some(builtin) = builtin(name) else {
            self.fail(format!("function `{name}' not defined"));
            return Ok(());
        };
        let any = matches!(
            builtin,
            Builtin::Length | Builtin::Typeof | Builtin::Isarray
        );
        let line = self.line;
        for (i, arg) in args.iter().enumerate() {
            self.leave(line);
            match self.approach(arg) {
                Expr::Var(name) if any && self.table(name).is_none() => {
                    let op = match self.variable(name) {
                        target @ (Target::Global(_) | Target::Local(_))
                            if builtin == Builtin::Length =>
                        {
                            Op::Measured(target)
                        }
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
                arg @ Expr::Field(_) if builtin == Builtin::Typeof => {
                    self.expr(arg)?;
                    self.leave(line);
                    self.emit(Op::Builtin(builtin, 0));
                    return Ok(());
                }
                e if builtin == Builtin::Index && i == 1 && fixed(e).is_some() => {
                    return Err((
                        2,
                        "fatal: index: regexp constant as second argument is not allowed".into(),
                    ))
                }
                arg => self.expr(arg)?,
            }
        }
        self.leave(line);
        let at = match builtin {
            Builtin::Length if count == 1 => self.operands(1),
            Builtin::Substr => self.operands(count),
            _ => None,
        };
        self.emit(match at {
            Some(at) if builtin == Builtin::Length => Op::LengthOf(at),
            Some(at) => Op::SubstrOf(at, count as u32),
            None => Op::Builtin(builtin, count as u32),
        });
        Ok(())
    }
}
