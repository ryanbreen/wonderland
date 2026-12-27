//! The program written out again, for -o, and with counts for -p. GNU Awk
//! User's Guide, section 12.5.
use super::{
    builtins,
    cli::Config,
    inplace, modules,
    parser::{self, Expr, Item, Pattern, Program, Stmt},
    raw,
    report::quoted,
    syntax,
};
use std::collections::HashMap;

pub(super) type Counts = HashMap<(usize, usize), u64>;

/// What the last line was, which says if a comment can follow it.
#[derive(PartialEq)]
enum Last {
    Statement,
    Opening,
    Other,
}

struct Printer<'a> {
    source: &'a str,
    counts: Option<&'a Counts>,
    /// The comments still to come, by where they start and end.
    comments: std::iter::Peekable<std::vec::IntoIter<(usize, usize)>>,
    last: Last,
    names: Names,
    out: String,
}

/// A rule or function, and the comments in front of it.
struct Part<'a> {
    item: Item<'a>,
    at: usize,
    /// The namespace that starts here, and the text that says so.
    space: Option<(String, String)>,
    leads: String,
    comments: Vec<(usize, usize)>,
}

pub(super) fn source(cfg: &Config, program: &Program, counts: Option<&Counts>) -> Vec<u8> {
    let mut p = Printer {
        source: &cfg.source,
        counts,
        comments: Vec::new().into_iter().peekable(),
        last: Last::Other,
        names: Names::default(),
        out: String::new(),
    };
    let (top, mut parts, end) = p.divide(program);
    let tab = if counts.is_some() { "\t" } else { "" };
    if counts.is_some() {
        p.out = format!("\t# gawk profile, created {}\n\n", builtins::date());
        if !cfg.modules.is_empty() {
            p.out += "\t# Loaded extensions (-l and/or @load)\n\n";
        }
    }
    for module in &cfg.modules {
        p.out += &format!("{tab}@load \"{module}\"\n");
    }
    if !cfg.modules.is_empty() {
        p.out.push('\n');
    }
    p.out += &top;
    let order = [
        (Pattern::Begin, "BEGIN rule(s)"),
        (Pattern::BeginFile, "BEGINFILE rule(s)"),
        (Pattern::Always, "Rule(s)"),
        (Pattern::EndFile, "ENDFILE rule(s)"),
        (Pattern::End, "END rule(s)"),
    ];
    // The rules in front of the library that edits in place stay there. With its
    // whole name no other file is read when the program runs.
    let library = cfg.inplace;
    for behind in [false, true] {
        if library.is_some() && behind {
            p.out += &format!("{tab}@include \"{}\"\n\n", inplace::LIBRARY);
        }
        for (kind, title) in &order {
            let mut first = true;
            for part in &mut parts {
                let Item::Rule(i) = part.item else { continue };
                let (pattern, body) = &program.rules[i];
                let plain = order.iter().all(|(k, _)| k != pattern);
                let other = pattern != kind && !(plain && *kind == Pattern::Always);
                if other || library.is_some_and(|at| at < part.at) != behind {
                    continue;
                }
                if counts.is_some() && std::mem::take(&mut first) {
                    p.out += &format!("\t# {title}\n\n");
                }
                p.enter(part.space.take());
                p.out += &part.leads;
                p.comments = std::mem::take(&mut part.comments).into_iter().peekable();
                p.rule(pattern, body, part.at);
            }
        }
    }
    p.out += &end;
    if counts.is_none() && !cfg.libraries.is_empty() {
        p.out += "\n# Included files (-i and/or @include)\n\n";
        for name in &cfg.libraries {
            p.out += &format!("# @include \"{name}\"\n");
        }
        p.out.push('\n');
    }
    let mut functions: Vec<_> = parts
        .into_iter()
        .filter_map(|part| match part.item {
            Item::Function(name) => Some((name, part)),
            Item::Rule(_) => None,
        })
        .collect();
    // Those of awk come first.
    functions.sort_by_key(|f| (f.0.contains("::"), f.0));
    if counts.is_some() && !functions.is_empty() {
        p.out += "\n\t# Functions, listed alphabetically\n";
    }
    for (name, part) in functions {
        let (params, body) = &program.functions[name];
        p.enter(part.space);
        let shown = p.names.name(name);
        p.names.params = params.clone();
        p.out.push('\n');
        p.out += &part.leads;
        p.comments = part.comments.into_iter().peekable();
        p.line(
            0,
            p.count(part.at, 0),
            &format!("function {shown}({})", params.join(", ")),
        );
        p.line(0, None, "{");
        p.block(1, body);
        p.line(0, None, "}");
    }
    raw(&p.out)
}

fn enclosed(yes: bool, s: String) -> String {
    if yes {
        format!("({s})")
    } else {
        s
    }
}

/// Is this an operation of its own next to something that joins or compares?
fn arithmetic(e: &Expr) -> bool {
    matches!(e, Expr::Binary(op, ..) if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%" | "^"))
}
fn joined(e: &Expr) -> bool {
    matches!(e, Expr::Binary(op, ..) if op == " ")
}

/// The line that starts a namespace, with the comments that follow it.
fn directive(name: &str, tab: &str, notes: &str) -> String {
    let name = if name.is_empty() { "awk" } else { name };
    let gap = if notes.is_empty() { "\n" } else { "\t" };
    format!("\n{tab}@namespace \"{name}\"{gap}{notes}\n")
}

/// Where the printer is, which decides how much of each name it writes.
#[derive(Default)]
struct Names {
    /// The namespace, or nothing for awk.
    space: String,
    params: Vec<String>,
}

impl Names {
    /// The name of a variable or function as the source would have it here.
    fn name(&self, id: &str) -> String {
        let local = |id: &str| self.params.iter().any(|p| p == id);
        if self.space.is_empty() || local(id) || parser::shared(id) {
            return id.to_owned();
        }
        let Some((space, name)) = id.split_once("::") else {
            return format!("awk::{id}");
        };
        // The short name would be the parameter, or awk's own variable.
        if space == self.space && !local(name) && !parser::shared(name) {
            name.to_owned()
        } else {
            id.to_owned()
        }
    }

    /// Print arguments, separated by commas.
    fn list(&self, args: &[Expr]) -> String {
        args.iter()
            .map(|e| self.text(e))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn text(&self, e: &Expr) -> String {
        match e {
            Expr::Num(s) => s.clone(),
            Expr::Str(s) => quoted(s),
            Expr::Regex(s) => format!("/{}/", syntax(s)),
            Expr::Var(s) => self.name(s),
            Expr::Field(e) => format!("${}", self.text(e)),
            Expr::Index(e, args) => format!("{}[{}]", self.text(e), self.list(args)),
            Expr::Paren(e) => format!("({})", self.text(e)),
            Expr::Tested(e) | Expr::At(_, e) => self.text(e),
            Expr::Tuple(args) => format!("({})", self.list(args)),
            Expr::Call(name, args) => {
                let more = match (name.as_str(), args.len()) {
                    (parser::MARK, _) => return format!("_{}", self.list(args)),
                    ("length", 0) => "$0",
                    ("sub" | "gsub", 2) | ("gensub", 3) => ", $0",
                    ("split", 2) => ", FS",
                    ("patsplit", 2) => ", FPAT",
                    _ => "",
                };
                let name = match name.strip_prefix('@') {
                    Some(id) => format!("@{}", self.name(id)),
                    None if modules::BUILTINS.contains(&name.as_str()) => {
                        // Without awk:: a function that gawk added to awk is the program's own.
                        let own = !self.space.is_empty() && parser::NEW.contains(&name.as_str());
                        format!("{}{name}", if own { "awk::" } else { "" })
                    }
                    None => self.name(name),
                };
                format!("{name}({}{more})", self.list(args))
            }
            Expr::Unary(op, e) => match op.as_str() {
                "!" => format!("! {}", self.text(e)),
                "-" | "+" => {
                    let inner =
                        matches!(&**e, Expr::Unary(op, _) if matches!(op.as_str(), "-" | "+"));
                    let inner = inner || matches!(**e, Expr::Binary(..));
                    format!("{op}{}", enclosed(inner, self.text(e)))
                }
                _ => match op.strip_prefix("post") {
                    Some(op) => format!("{}{op}", self.text(e)),
                    None => format!("{op}{}", self.text(e)),
                },
            },
            Expr::Binary(op, a, b) => {
                let wrap = |e: &Expr| match op.as_str() {
                    " " => arithmetic(e) || matches!(e, Expr::Getline(..)),
                    "~" | "!~" => arithmetic(e) || joined(e),
                    _ => false,
                };
                let negative = op == "^"
                    && matches!(&**b, Expr::Unary(op, e) if op == "-" && !matches!(**e, Expr::Num(_)));
                let left = enclosed(wrap(a), self.text(a));
                let right = enclosed(wrap(b) || negative, self.text(b));
                if op == " " {
                    format!("{left} {right}")
                } else {
                    format!("{left} {op} {right}")
                }
            }
            Expr::Ternary(a, b, c) => {
                format!("{} ? {} : {}", self.text(a), self.text(b), self.text(c))
            }
            Expr::Getline(target, from) => {
                let mut s = String::from("getline");
                if let Some(e) = target {
                    s = format!("{s} {}", self.text(e));
                }
                match from {
                    Some((op, e)) if op == "<" => {
                        format!("{s} < {}", enclosed(joined(e), self.text(e)))
                    }
                    Some((op, e)) => format!("{} {op} {s}", enclosed(joined(e), self.text(e))),
                    None => s,
                }
            }
        }
    }

    /// A statement without a body.
    fn simple(&self, stmt: &Stmt) -> String {
        let value = |word: &str, e: &Option<Expr>| match e {
            None => word.to_owned(),
            Some(e) => {
                let s = self.text(e);
                let wrap = matches!(e, Expr::Binary(..) | Expr::Ternary(..));
                format!("{word} {}", enclosed(wrap && !s.starts_with('('), s))
            }
        };
        match stmt {
            Stmt::Expr(e) => self.text(e),
            Stmt::Print(formatted, args, to) => {
                let word = if *formatted { "printf" } else { "print" };
                let args = self.list(args);
                match to {
                    None if args.is_empty() => word.into(),
                    None => format!("{word} {args}"),
                    Some((op, e)) => {
                        let args = enclosed(!args.is_empty() && !args.starts_with('('), args);
                        let gap = if args.is_empty() { "" } else { &args };
                        format!("{word}{gap} {op} {}", enclosed(joined(e), self.text(e)))
                    }
                }
            }
            Stmt::Return(e) => value("return", e),
            Stmt::Exit(e) => value("exit", e),
            Stmt::Delete(e) => format!("delete {}", self.text(e)),
            Stmt::Break => "break".into(),
            Stmt::Continue => "continue".into(),
            Stmt::Next => "next".into(),
            Stmt::NextFile => "nextfile".into(),
            _ => String::new(),
        }
    }
}

impl<'a> Printer<'a> {
    /// Give each item its comments. The first ones belong to the program.
    fn divide<'p>(&self, program: &'p Program) -> (String, Vec<Part<'p>>, String) {
        if self.counts.is_some() {
            let mut spaces = program.spaces.iter().peekable();
            let parts = program.items().into_iter().map(|item| {
                let at = program.start(&item);
                let mut space = None;
                while let Some((_, name)) = spaces.next_if(|s| s.0 < at) {
                    let (_, text) = space.unwrap_or_default();
                    space = Some((name.clone(), text + directive(name, "\t", "").as_str()));
                }
                Part {
                    at,
                    item,
                    space,
                    leads: String::new(),
                    comments: Vec::new(),
                }
            });
            return (String::new(), parts.collect(), String::new());
        }
        let mut comments = program.comments.iter().copied().peekable();
        let mut parts = Vec::new();
        let mut top = String::new();
        let mut block = Vec::new();
        let first = program.items().first().map(|item| program.start(item));
        let mut spaces = program.spaces.iter().peekable();
        let space = spaces.peek().map(|s| s.0).filter(|&at| first > Some(at));
        while let Some(&(at, end)) = comments.peek() {
            if space.is_some_and(|space| at < space) {
                block.push((at, end));
                comments.next();
                continue;
            }
            let after =
                space.is_none() && block.last().is_none_or(|&(_, end)| !self.apart(end, at));
            if first.is_some_and(|first| at > first) || !after {
                break;
            }
            block.push((at, end));
            comments.next();
        }
        self.write(&mut top, &block);
        for item in program.items() {
            let at = program.start(&item);
            let body = match item {
                Item::Rule(i) => &program.rules[i].1,
                Item::Function(name) => &program.functions[name].1,
            };
            let end = match body.last() {
                Some(Stmt::Close(end)) => *end,
                _ => {
                    at + self.source[at..]
                        .find('\n')
                        .unwrap_or(self.source.len() - at)
                }
            };
            let (mut before, mut inside) = (Vec::new(), Vec::new());
            while let Some((start, stop)) = comments.next_if(|c| c.0 < end) {
                if start < at || !self.source[at..start].contains('{') {
                    before.push((start, stop));
                } else {
                    inside.push((start, stop));
                }
            }
            let mut leads = String::new();
            let mut space = None;
            let mut early = Vec::new();
            while let Some((start, name)) = spaces.next_if(|s| s.0 < at) {
                let first = space.is_none();
                let (_, mut text) = space.unwrap_or_default();
                let next = spaces.peek().map_or(at, |s| s.0.min(at));
                let split = before.iter().position(|c| c.0 > *start);
                let rest = before.split_off(split.unwrap_or(before.len()));
                // Those in front of a function stay with it.
                if first && matches!(item, Item::Function(_)) {
                    early = before;
                } else {
                    self.write(&mut text, &before);
                }
                before = rest;
                let split = before.iter().position(|c| c.0 > next);
                let rest = before.split_off(split.unwrap_or(before.len()));
                let mut notes = String::new();
                self.write(&mut notes, &before);
                before = rest;
                space = Some((name.clone(), text + directive(name, "", &notes).as_str()));
            }
            early.append(&mut before);
            self.write(&mut leads, &early);
            parts.push(Part {
                item,
                at,
                space,
                leads,
                comments: inside,
            });
        }
        let mut end = String::new();
        self.write(&mut end, &comments.collect::<Vec<_>>());
        (top, parts, end)
    }
    /// Write what stands before an item that starts a namespace.
    fn enter(&mut self, space: Option<(String, String)>) {
        self.names.params.clear();
        if let Some((name, text)) = space {
            self.names.space = name;
            self.out += &text;
        }
    }
    /// Is there an empty line between two places?
    fn apart(&self, from: usize, to: usize) -> bool {
        self.source[from..to].matches('\n').count() > 1
    }
    fn write(&self, out: &mut String, comments: &[(usize, usize)]) {
        let mut last = None;
        for &(at, end) in comments {
            if last.is_some_and(|last| self.apart(last, at)) {
                out.push('\n');
            }
            *out += &self.source[at..end];
            out.push('\n');
            last = Some(end);
        }
    }

    fn count(&self, at: usize, arm: usize) -> Option<u64> {
        self.counts?.get(&(at, arm)).copied()
    }
    /// Write a line. A profile has room for a count in front of each.
    fn line(&mut self, depth: usize, count: Option<u64>, text: &str) {
        match count.filter(|&n| n > 0) {
            Some(n) => self.out += &format!("{n:6}  "),
            None if self.counts.is_some() => self.out.push('\t'),
            None => {}
        }
        self.out += &"\t".repeat(depth);
        self.out += text;
        self.out.push('\n');
        self.last = Last::Other;
    }
    /// Write the comments that stand before a place.
    fn flush(&mut self, at: usize, depth: usize) {
        while let Some((start, end)) = self.comments.next_if(|c| c.0 < at) {
            let text = &self.source[start..end];
            let before = &self.source[..start];
            let line = before.rsplit('\n').next().unwrap_or_default();
            let follows = match line.trim_ascii_end().chars().next_back() {
                None => false,
                Some('{') => self.last == Last::Opening,
                Some(_) => self.last == Last::Statement,
            };
            if follows {
                self.out.pop();
                self.out += &format!("\t{text}\n");
                self.last = Last::Other;
            } else {
                self.line(depth, None, text);
            }
        }
    }
    fn open(&mut self, depth: usize, count: Option<u64>, text: &str) {
        self.line(depth, count, text);
        self.last = Last::Opening;
    }

    fn rule(&mut self, pattern: &Pattern, body: &[Stmt], at: usize) {
        let (words, counted) = match pattern {
            Pattern::Begin => ("BEGIN ".to_owned(), None),
            Pattern::End => ("END ".to_owned(), None),
            Pattern::BeginFile => ("BEGINFILE ".to_owned(), None),
            Pattern::EndFile => ("ENDFILE ".to_owned(), None),
            Pattern::Always => (String::new(), self.count(at, 0)),
            Pattern::Test(e) => (format!("{} ", self.names.text(e)), self.count(at, 0)),
            Pattern::Range(a, b) => (
                format!("{}, {} ", self.names.text(a), self.names.text(b)),
                self.count(at, 0),
            ),
        };
        let matched = self.count(at, 1);
        let shown = matched.filter(|_| !words.is_empty() && counted.is_some());
        let note = shown.map_or_else(String::new, |n| format!(" # {n}"));
        self.open(0, counted, &format!("{words}{{{note}"));
        if let [stmt @ Stmt::Print(..)] = body {
            self.line(1, matched, &self.names.simple(stmt));
        } else {
            self.block(1, body);
        }
        self.line(0, None, "}");
        self.out.push('\n');
    }
    fn block(&mut self, depth: usize, body: &[Stmt]) {
        for stmt in body {
            match stmt {
                Stmt::Close(at) => self.flush(*at, depth),
                Stmt::Located(spot, stmt) => {
                    self.flush(spot.at, depth);
                    self.statement(depth, stmt, spot.at);
                }
                stmt => self.statement(depth, stmt, 0),
            }
        }
    }
    fn body(&mut self, depth: usize, count: Option<u64>, head: &str, body: &[Stmt], tail: &str) {
        self.open(depth, count, head);
        self.block(depth + 1, body);
        self.line(depth, None, tail);
        self.last = Last::Statement;
    }
    fn statement(&mut self, depth: usize, stmt: &Stmt, at: usize) {
        let runs = self.count(at, 1);
        match stmt {
            Stmt::If(test, yes, no) => self.branch(depth, "", test, yes, no, at),
            Stmt::While(test, body) => {
                self.body(
                    depth,
                    runs,
                    &format!("while ({}) {{", self.names.text(test)),
                    body,
                    "}",
                );
            }
            Stmt::Do(body, test) => {
                self.body(
                    depth,
                    runs,
                    "do {",
                    body,
                    &format!("}} while ({})", self.names.text(test)),
                );
            }
            Stmt::For(init, test, step, body) => {
                let part = |e: &Option<Expr>, gap: &str| {
                    e.as_ref()
                        .map_or_else(String::new, |e| gap.to_owned() + &self.names.text(e))
                };
                let head = if init.is_none() && test.is_none() && step.is_none() {
                    "for (;;) {".to_owned()
                } else {
                    let (a, b) = (part(init, ""), part(test, " "));
                    format!("for ({a};{b}; {}) {{", part(step, ""))
                };
                self.body(depth, runs, &head, body, "}");
            }
            Stmt::ForIn(key, array, body) => {
                let head = format!(
                    "for ({} in {}) {{",
                    self.names.text(key),
                    self.names.text(array)
                );
                self.body(depth, runs, &head, body, "}");
            }
            Stmt::Switch(value, arms) => {
                self.open(
                    depth,
                    self.count(at, 0),
                    &format!("switch ({}) {{", self.names.text(value)),
                );
                for (i, (label, body)) in arms.iter().enumerate() {
                    let label = match label {
                        Some(e) => format!("case {}:", self.names.text(e)),
                        None => "default:".into(),
                    };
                    self.line(depth, self.count(at, 1 + i), &label);
                    self.block(depth + 1, body);
                }
                self.line(depth, None, "}");
                self.last = Last::Statement;
            }
            stmt => {
                self.line(depth, self.count(at, 0), &self.names.simple(stmt));
                self.last = Last::Statement;
            }
        }
    }
    fn branch(
        &mut self,
        depth: usize,
        start: &str,
        test: &Expr,
        yes: &[Stmt],
        no: &[Stmt],
        at: usize,
    ) {
        let (all, taken) = (self.count(at, 0), self.count(at, 1));
        let note = taken.map_or_else(String::new, |n| format!(" # {n}"));
        self.open(
            depth,
            all,
            &format!("{start}if ({}) {{{note}", self.names.text(test)),
        );
        self.block(depth + 1, yes);
        match no {
            [] => {}
            [Stmt::Located(spot, inner)] | [Stmt::Located(spot, inner), Stmt::Close(_)]
                if matches!(**inner, Stmt::If(..)) =>
            {
                let Stmt::If(test, yes, no) = &**inner else {
                    unreachable!()
                };
                self.branch(depth, "} else ", test, yes, no, spot.at);
                return;
            }
            _ => {
                let rest = all.map(|n| n - taken.unwrap_or(0));
                self.open(depth, rest, "} else {");
                self.block(depth + 1, no);
            }
        }
        self.line(depth, None, "}");
        self.last = Last::Statement;
    }
}
