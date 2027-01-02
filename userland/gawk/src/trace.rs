//! The instructions of the machine in vm.rs as a text, for --trace and for the debugger. Their
//! names are those of `Op` here, which are our own, and change with it.
use super::{
    code::{Code, Op, Regex, Separator, Target},
    report::shown,
    vm::Vm,
};
use std::fmt::{Debug, Write};

/// The name of what is shown as `Name(...)`, in small letters.
fn name(value: &impl Debug) -> String {
    let text = format!("{value:?}");
    let end = text.find(|c: char| !c.is_ascii_alphanumeric());
    let mut out = String::new();
    for c in text[..end.unwrap_or(text.len())].chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Whether the instruction is only there for the debugger or the profile.
pub(super) fn is_mark(op: &Op) -> bool {
    matches!(op, Op::Stop(_) | Op::Count(_))
}

/// The line that --trace shows before an instruction.
pub(super) fn step(op: &Op) -> String {
    format!("+ {}\n", name(op))
}

struct Listing<'a> {
    vm: &'a Vm,
    code: &'a Code,
}

impl Listing<'_> {
    fn global(&self, i: u32) -> String {
        let name = self.vm.names.get(i as usize);
        name.cloned().unwrap_or_else(|| format!("global {i}"))
    }
    /// The variable I of the function that has the instruction PC.
    fn local(&self, i: u32, pc: usize) -> String {
        let functions = self.code.functions.iter();
        let own = functions.filter(|f| f.entry <= pc).max_by_key(|f| f.entry);
        let param = own.and_then(|f| f.params.get(i as usize));
        param.cloned().unwrap_or_else(|| format!("local {i}"))
    }
    fn target(&self, target: Target, pc: usize) -> String {
        match target {
            Target::Global(i) | Target::Special(i) => self.global(i),
            Target::Local(i) => self.local(i, pc),
            Target::GlobalItem(i) => format!("{}[]", self.global(i)),
            Target::LocalItem(i) => format!("{}[]", self.local(i, pc)),
            Target::ItemOf(at) => {
                let parts = self.operands(at, 2, pc);
                format!("[{parts}]")
            }
            Target::Field => "$".into(),
            Target::Item => "item".into(),
            Target::Symbol => "SYMTAB[]".into(),
        }
    }
    fn regex(&self, regex: Regex) -> String {
        match regex {
            Regex::Fixed(i) => self.fixed(i),
            Regex::Dynamic => "from the stack".into(),
        }
    }
    fn fixed(&self, i: u32) -> String {
        let text = self.code.regexes.get(i as usize);
        let text = text.map_or(String::new(), |text| text.escape_ascii().to_string());
        format!("/{text}/")
    }
    fn operands(&self, at: u32, count: u32, pc: usize) -> String {
        let ops = self.code.operands.iter().skip(at as usize);
        let parts = ops.take(count as usize).map(|op| match self.about(op, pc) {
            about if about.is_empty() => name(op),
            about => about,
        });
        parts.collect::<Vec<_>>().join(" ")
    }
    fn text(&self, i: u32) -> String {
        let text = self.code.texts.get(i as usize);
        text.map_or(String::new(), |text| format!("{text:?}"))
    }

    /// What the instruction at PC has besides its name.
    fn about(&self, op: &Op, pc: usize) -> String {
        let keeps = |keep: bool| if keep { ", push" } else { "" };
        // The place where it goes on, without the marks there.
        let next = |to: u32| {
            let ops = self.code.ops.iter().skip(to as usize);
            format!(
                "to {}",
                to as usize + ops.take_while(|op| is_mark(op)).count()
            )
        };
        match *op {
            Op::Num(n) => n.to_string(),
            Op::Const(i) => shown(&self.code.values[i as usize], self.vm.exact),
            Op::Global(i) | Op::Special(i) | Op::GlobalAny(i) | Op::GlobalArg(i) => self.global(i),
            Op::GlobalArray(i) => self.global(i),
            Op::Local(i) | Op::LocalAny(i) | Op::LocalArg(i) | Op::LocalArray(i) => {
                self.local(i, pc)
            }
            Op::ItemArg(t) | Op::Measured(t) | Op::Load(t) | Op::Delete(t) | Op::Has(t) => {
                self.target(t, pc)
            }
            Op::Field(i) => format!("${i}"),
            Op::FieldGlobal(i) => format!("${}", self.global(i)),
            Op::FieldLocal(i) => format!("${}", self.local(i, pc)),
            Op::ConcatOf(at, n) | Op::SubstrOf(at, n) => self.operands(at, n, pc),
            Op::LengthOf(at) => self.operands(at, 1, pc),
            Op::UpdateOf(i, math, at) => {
                let by = self.operands(at, 1, pc);
                format!("{} {} {by}", self.global(i), name(&math))
            }
            Op::ExtendOf(t, at) => format!("{} {}", self.target(t, pc), self.operands(at, 1, pc)),
            Op::JumpCompareOf(cmp, when, to, at) => {
                let by = self.operands(at, 1, pc);
                format!("{} {by} is {when}, {}", name(&cmp), next(to))
            }
            Op::Store(t, keep) => self.target(t, pc) + keeps(keep),
            Op::Update(t, math, keep) => {
                format!("{} {}{}", self.target(t, pc), name(&math), keeps(keep))
            }
            Op::Step(t, up, old, keep) => {
                let sign = if up { "+ 1" } else { "- 1" };
                let which = if old && keep { " the old value" } else { "" };
                format!("{} {sign}{}{which}", self.target(t, pc), keeps(keep))
            }
            Op::Extend(t, n) => format!("{} {n}", self.target(t, pc)),
            Op::Math(math) => name(&math),
            Op::MathNum(math, n) => format!("{} {n}", name(&math)),
            Op::MathLocalInt(math, i, n) => {
                format!("{} {} {n}", self.local(i, pc), name(&math))
            }
            Op::Compare(cmp) => name(&cmp),
            Op::Match(regex, no) | Op::MatchCall(regex, no) | Op::Gensub(regex, no) => {
                format!("{}, {no}", self.regex(regex))
            }
            Op::MatchRecord(i) => self.fixed(i),
            Op::Jump(to) => next(to),
            Op::JumpIf(when, to) => format!("{when}, {}", next(to)),
            Op::JumpCompare(cmp, when, to) => format!("{} is {when}, {}", name(&cmp), next(to)),
            Op::JumpCompareNum(cmp, when, to, n) => {
                format!("{} {n} is {when}, {}", name(&cmp), next(to))
            }
            Op::JumpGlobalInt(cmp, when, to, i, n) | Op::JumpLocalInt(cmp, when, to, i, n) => {
                let variable = match op {
                    Op::JumpGlobalInt(..) => self.global(i),
                    _ => self.local(i, pc),
                };
                format!("{variable} {} {n} is {when}, {}", name(&cmp), next(to))
            }
            Op::JumpCase(to) => next(to),
            Op::JumpCaseMatch(i, to) => format!("{}, {}", self.fixed(i), next(to)),
            Op::JumpActive(range, to) => format!("range {range}, {}", next(to)),
            Op::SetActive(range, on) => format!("range {range}, {on}"),
            Op::IterNext(t, to) => format!("{}, {}", self.target(t, pc), next(to)),
            Op::Print(n, dest) | Op::Printf(n, dest) => format!("{n}, {}", name(&dest)),
            Op::Getline(source, into) => {
                let into = into.map_or("$0".into(), |t| self.target(t, pc));
                format!("{}, {into}", name(&source))
            }
            Op::Call(f, n) => {
                let f = self.code.functions.get(f as usize);
                format!("{}, {n}", f.map_or("", |f| &f.name))
            }
            Op::Module(i, n) => format!("{}, {n}", self.text(i)),
            Op::Builtin(builtin, n) => format!("{}, {n}", name(&builtin)),
            Op::Split(separator, content, keep) => {
                let by = match separator {
                    Separator::Fixed(i) => self.fixed(i),
                    other => name(&other),
                };
                format!("{by}, {content}, {keep}")
            }
            Op::Fail(i) => self.text(i),
            Op::Sort(n, by_index) => format!("{n}, {by_index}"),
            Op::Table(symbols) => if symbols { "SYMTAB" } else { "FUNCTAB" }.into(),
            Op::Concat(n) | Op::Join(n) | Op::CallNamed(n) | Op::Substitute(n) => n.to_string(),
            Op::Truth | Op::Pop => String::new(),
            _ => {
                // The others have nothing, or a word that says itself.
                let text = format!("{op:?}");
                let rest = text
                    .split_once('(')
                    .map(|(_, rest)| rest.trim_end_matches(')'));
                rest.unwrap_or_default().to_owned()
            }
        }
    }

    fn line(&self, pc: usize) -> String {
        let op = &self.code.ops[pc];
        let line = format!("[{:>5}:{pc:>5}] {:<16}", self.code.line(pc), name(op));
        let about = self.about(op, pc);
        let about = if about.is_empty() {
            about
        } else {
            format!(" : {about}")
        };
        (line + &about).trim_end().to_owned()
    }
}

/// The instruction at PC of the program: the line of the source, its place, its name, and more.
pub(super) fn instruction(vm: &Vm, pc: usize) -> String {
    let code = &*vm.code;
    Listing { vm, code }.line(pc)
}

/// All instructions of the program, by rules and functions.
pub(super) fn listing(vm: &Vm) -> String {
    let code = &*vm.code;
    let listing = Listing { vm, code };
    let mut parts: Vec<(usize, String)> = [
        (code.begin, "BEGIN"),
        (code.begin_file, "BEGINFILE"),
        (code.records, "Rule(s)"),
        (code.end_file, "ENDFILE"),
        (code.end, "END"),
    ]
    .map(|(at, name)| (at, format!("# {name}")))
    .into();
    parts.extend(code.functions.iter().map(|f| {
        let params = f.params.join(", ");
        (f.entry, format!("# Function: {}({params})", f.name))
    }));
    let mut out = String::new();
    for (from, title) in &parts {
        // It ends where the next one in the program begins.
        let starts = parts.iter().map(|part| part.0).filter(|at| at > from);
        let to = starts.min().unwrap_or(code.ops.len());
        let mut all = (*from..to).filter(|&pc| !is_mark(&code.ops[pc])).peekable();
        // What no rule is for only ends.
        if all.peek().is_none_or(|&pc| matches!(code.ops[pc], Op::End)) {
            continue;
        }
        let _ = write!(out, "\n\t{title}\n\n");
        for pc in all {
            let _ = writeln!(out, "{}", listing.line(pc));
        }
    }
    out
}
