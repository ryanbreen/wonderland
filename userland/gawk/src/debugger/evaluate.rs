//! Statements and conditions of the language that the debugger runs within the program.
use crate::{
    cli::Lint,
    code::{self, Code, Op},
    complaint, parser,
    parser::{Expr, Stmt},
    value::Value,
    vm::{argument, Vm, STOP},
};
use std::{fs::File, rc::Rc};

/// The name that the text gets as a function. It is after all others, so that they keep their
/// numbers, and no program can have it.
const NAME: &str = "~eval";

/// A text that can run while the function it was made for is the innermost one.
pub(super) struct Snippet {
    code: Rc<Code>,
    pub(super) function: Option<usize>,
    /// The parameters of that function which the text can see.
    passed: Vec<usize>,
    /// Where each line of the source is from.
    lines: Vec<(usize, usize)>,
    /// Whether it is a condition, and gives a value.
    condition: bool,
}

pub(super) enum Refused {
    /// No variable has this name.
    Symbol(String),
    /// The condition would read the next record.
    Reads,
    /// What the parser says.
    Syntax(String),
}

fn reads(stmt: &Stmt) -> bool {
    let mut reads = false;
    parser::statements(std::slice::from_ref(stmt), 0, &mut |e, _| {
        reads |= matches!(e, Expr::Getline(_, None));
    });
    reads
}
/// Refuse each return, which only a function can have. The machine refuses what else would move
/// the program from where it stands, because a function can have that too.
fn permitted(body: Vec<Stmt>) -> Vec<Stmt> {
    let mut kept = Vec::new();
    for stmt in body {
        let mut inner = &stmt;
        while let Stmt::Located(_, s) = inner {
            inner = s;
        }
        kept.push(match inner {
            Stmt::Return(_) => Stmt::Refused,
            _ => within(stmt),
        });
    }
    kept
}
fn within(stmt: Stmt) -> Stmt {
    match stmt {
        Stmt::Located(spot, s) => Stmt::Located(spot, Box::new(within(*s))),
        Stmt::If(e, yes, no) => Stmt::If(e, permitted(yes), permitted(no)),
        Stmt::While(e, body) => Stmt::While(e, permitted(body)),
        Stmt::Do(body, e) => Stmt::Do(permitted(body), e),
        Stmt::For(a, b, c, body) => Stmt::For(a, b, c, permitted(body)),
        Stmt::ForIn(k, a, body) => Stmt::ForIn(k, a, permitted(body)),
        Stmt::Switch(e, arms) => {
            let arms = arms.into_iter().map(|(e, body)| (e, permitted(body)));
            Stmt::Switch(e, arms.collect())
        }
        stmt => stmt,
    }
}

impl Snippet {
    /// Compile TEXT for the parameters of FUNCTION and for its OWN variables.
    pub(super) fn new(
        vm: &mut Vm,
        text: &str,
        own: &[String],
        function: Option<usize>,
        condition: bool,
    ) -> Result<Self, Refused> {
        let params = function.map_or(&[][..], |f| &vm.code.functions[f].params);
        let seen = params.iter().enumerate().filter(|(_, p)| !own.contains(p));
        let (passed, mut names): (Vec<usize>, Vec<String>) =
            seen.map(|(i, p)| (i, p.clone())).unzip();
        names.extend_from_slice(own);

        let mut cfg = vm.cfg.clone();
        (cfg.lint, cfg.debug, cfg.profile) = (Lint::Off, None, None);
        // The text is read behind the program, whose functions it can call.
        let source = &mut cfg.source;
        let mut name = String::from("debugger_eval");
        while source.contains(&name) {
            name.push('_');
        }
        if !source.ends_with('\n') {
            source.push('\n');
        }
        if source.contains("@namespace") {
            source.push_str("@namespace \"awk\"\n");
        }
        let count = |s: &str| s.bytes().filter(|&b| b == b'\n').count();
        cfg.lines.resize(count(source), (0, 0));
        cfg.lines.push((0, 1));
        cfg.lines.extend((1..=count(text) + 2).map(|i| (0, i)));
        let body = if condition {
            format!("return ({text})")
        } else {
            text.to_owned()
        };
        *source += &format!("function {name}({}) {{\n{body}\n}}\n", names.join(", "));

        let mut program = match parser::compile(&cfg, false) {
            Ok(program) => program,
            Err(e) if condition => {
                // Say what is wrong with the text alone, if that is wrong.
                let alone = Self::new(vm, text, own, function, false).err();
                return Err(alone.unwrap_or(Refused::Syntax(e)));
            }
            Err(e) => return Err(Refused::Syntax(e)),
        };
        let foreign = || Refused::Syntax("cmd. line:1: syntax error".into());
        // Nothing but the text itself may come from it.
        let rules = vm.code.items.len() - vm.code.functions.len();
        if program.functions.len() != vm.code.functions.len() + 1 || program.rules.len() != rules {
            return Err(foreign());
        }
        let (names, mut body) = program.functions.remove(&name).ok_or_else(foreign)?;
        if condition {
            let mut only = body.as_slice();
            while let [Stmt::Located(_, s)] = only {
                only = std::slice::from_ref(s);
            }
            if !matches!(only, [Stmt::Return(Some(_))]) {
                return Err(foreign());
            }
            let mut unknown = None;
            parser::statements(&body, 0, &mut |e, _| {
                let Expr::Var(id) = e else { return };
                let table = matches!(id.as_str(), "SYMTAB" | "FUNCTAB");
                if !table && !names.contains(id) && !vm.names.contains(id) {
                    unknown.get_or_insert_with(|| id.clone());
                }
            });
            if let Some(id) = unknown {
                return Err(Refused::Symbol(id));
            }
            if only.iter().any(reads) {
                return Err(Refused::Reads);
            }
        } else {
            body = permitted(body);
        }
        program.functions.insert(NAME.into(), (names, body));
        if let Some(at) = program.function_at.remove(&name) {
            program.function_at.insert(NAME.into(), at);
        }
        let mut code = code::compile(&program, &cfg, &vm.names, vm.exact)
            .map_err(|(_, e)| Refused::Syntax(e))?;
        if !condition {
            // The end of the function keeps its variables, to be copied back.
            let last = code.begin - 2;
            code.ops[last] = Op::End;
        }
        vm.names = std::mem::take(&mut code.names);
        vm.globals.resize(vm.names.len(), Value::Unset);
        let snippet = Self {
            code: Rc::new(code),
            function,
            passed,
            lines: cfg.lines,
            condition,
        };
        Ok(snippet)
    }

    /// Run the text in the innermost function. A condition gives its value. What is refused
    /// there is told to OUT. The error is the message for the end of the program.
    pub(super) fn run(&mut self, vm: &mut Vm, out: Rc<File>) -> Result<Value, Vec<u8>> {
        vm.aside = Some(out);
        let icase = vm.icase;
        let code = std::mem::replace(&mut vm.code, self.code.clone());
        let fixed = std::mem::replace(&mut vm.fixed, vec![None; self.code.regexes.len()]);
        std::mem::swap(&mut vm.cfg.lines, &mut self.lines);
        let (at, outer) = (vm.at, vm.base);
        for i in &self.passed {
            let v = argument(&mut vm.stack[outer + i]);
            vm.stack.push(v);
        }
        let f = self.code.functions.len() - 1;
        let mut result = vm.enter(f, self.passed.len(), STOP);
        if result.is_ok() {
            result = vm.run(self.code.functions[f].entry);
            if result.is_ok() && !self.condition {
                for (new, i) in self.passed.iter().enumerate() {
                    vm.stack[outer + i] = vm.stack[vm.base + new].clone();
                }
            }
            if result.is_err() || !self.condition {
                vm.leave(Value::Unset);
            }
        }
        let value = vm.pop();
        let result = match result {
            Ok(()) => Ok(value),
            Err(flow) => {
                vm.streams.settle();
                Err(complaint(vm, false, flow))
            }
        };
        vm.aside = None;
        std::mem::swap(&mut vm.cfg.lines, &mut self.lines);
        (vm.at, vm.code, vm.fixed) = (at, code, fixed);
        if vm.icase != icase {
            // The patterns of the program were made for the other setting.
            vm.fixed.fill(None);
        }
        result
    }
}
