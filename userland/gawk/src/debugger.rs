//! The debugger of -D. It looks at the program where the compiler left a mark for it, before
//! each operation that has a line, and after each call. What it shows has a character for each
//! byte, as the source has.
mod command;
mod data;
mod evaluate;
mod input;
mod show;

use super::{
    cli::Config,
    code::{Code, Op},
    finish,
    parser::Program,
    report::shown,
    reports, syntax, trace,
    value::Value,
    vm::{Vm, STOP},
    Flow, Res,
};
use command::{
    Argument, Command, Described, Disposition, Item, Known, List, Place, Ranges, Root, Spot,
};
use data::{Found, Seen, Slot};
use evaluate::{Refused, Snippet};
use input::{Got, Input, Names};
use std::{fs::File, process::ExitCode};

/// A condition, compiled for the function that was the innermost one when it was last needed.
struct Test {
    text: String,
    ready: Option<Snippet>,
}
/// A command of a breakpoint, and how it was written.
type Listed = (String, Command);

struct Breakpoint {
    number: usize,
    /// The mark where it is, and its line.
    at: usize,
    line: usize,
    enabled: bool,
    disposition: Disposition,
    ignore: usize,
    /// Whether it was set where the program stands, and counts from the next time on.
    here: bool,
    hits: usize,
    test: Option<Test>,
    commands: Vec<Listed>,
}
struct Watch {
    number: usize,
    item: Item,
    slot: Slot,
    seen: Seen,
    test: Option<Test>,
    commands: Vec<Listed>,
}
struct Display {
    number: usize,
    item: Item,
    slot: Slot,
}

/// How the program goes on, and so where it stops besides breakpoints and watchpoints.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Free,
    /// At another line, also of a function that is called if true.
    Line(bool, usize),
    /// At a later line of this function, or where it returns.
    Later,
    /// At this mark, or where the function returns.
    At(usize),
    /// Where the function returns that is active with this many.
    Returned(usize),
    /// Where a function has just returned a value from the user.
    Given,
    /// After so many instructions, also of functions that are called if true.
    Instruction(bool, usize),
}

/// What a command does to the program.
enum Go {
    Stay,
    On,
    /// The selected function returns this.
    Give(Value),
    Leave(After),
}
/// What follows a run that is given up.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Run,
    /// The program is ready to run again.
    Reset,
    Quit(u8),
}

/// An active function, or the rule that called it.
pub(super) struct Level {
    /// The operation that it has come to.
    pc: usize,
    function: Option<usize>,
    /// How many functions are active with this one.
    depth: usize,
    /// How many arguments it was called with.
    given: usize,
}

pub(super) struct Debugger {
    input: Input,
    /// Each file of the source, its lines, and where each line of the source is from.
    files: Vec<String>,
    /// These files as they ended, without the command line.
    ended: Vec<usize>,
    texts: Vec<Vec<String>>,
    lines: Vec<(usize, usize)>,
    functions: Vec<Described>,
    /// Where the program prints instead of standard output.
    outfile: Option<File>,
    breakpoints: Vec<Breakpoint>,
    watches: Vec<Watch>,
    displays: Vec<Display>,
    /// The last numbers of a breakpoint or watchpoint, and of a display.
    numbers: [usize; 2],
    running: bool,
    after: After,
    mode: Mode,
    /// The line and the number of active functions of the last stop.
    from: (usize, usize),
    /// The least functions that were active since then, and those at the last mark.
    lowest: usize,
    depth: usize,
    /// Whether the last stop was at an instruction, and not at a mark before it.
    inner: bool,
    /// The line of the last instruction that was shown while each of them is.
    traced: usize,
    /// Whether another function was active since the last stop, before steps that were passed.
    moved: bool,
    /// What the rules are for that the last stop was in.
    kind: &'static str,
    /// The breakpoint of the last stop.
    stopped_by: Option<usize>,
    /// The active function that commands look at, where 0 is the innermost one.
    selected: usize,
    /// The operations that called functions from within, such as one that compares.
    callers: Vec<usize>,
    /// The file that a number alone is a line of.
    file: usize,
    /// The first line of the next list, and the line that a list before this one ends at.
    next: usize,
    first: usize,
    /// What an empty line does.
    repeated: Option<Command>,
}

/// Run PROGRAM under the debugger until the user leaves it.
pub(super) fn session(cfg: Config, program: &Program) -> ExitCode {
    let script = cfg.debug.clone().unwrap_or_default();
    let input = match Input::new(&script) {
        Ok(input) => input,
        Err(e) => {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), &super::raw(&e));
            return 1.into();
        }
    };
    let failed = |(status, e): (u8, String)| {
        bu_sys::eprintln!("{}: {e}", cfg.name());
        ExitCode::from(status)
    };
    // A failed assignment ends the program before the user can.
    let start = || -> Result<Vm, ExitCode> {
        let mut vm = Vm::new(cfg.clone(), program).map_err(failed)?;
        let assigned = vm.assign();
        if assigned.is_err() {
            finish(&mut vm, assigned);
            return Err(vm.status.into());
        }
        Ok(vm)
    };
    let mut vm = match start() {
        Ok(vm) => vm,
        Err(status) => return status,
    };
    let mut debugger = Box::new(Debugger::new(input, &cfg, program));
    let mut used = false;
    let mut after = debugger.converse(&mut vm);
    loop {
        if let After::Quit(status) = after {
            finish(&mut vm, Err(Flow::Abandon));
            if let Err(e) = reports(&mut vm) {
                return failed((2, e));
            }
            return status.into();
        }
        // The program, or the user, can have left the folder that its files are in.
        vm.streams.anchor();
        if let Err(e) = debugger.input.go_back() {
            return failed((2, format!("fatal: cannot go back to the first folder: {e}")));
        }
        // A failed eval leaves a state that no run can start from.
        if used || after == After::Reset {
            // The user can have printed to files since the program ended.
            finish(&mut vm, Err(Flow::Abandon));
            debugger.say(&vm, "Restarting ...");
            vm = match start() {
                Ok(vm) => vm,
                Err(status) => return status,
            };
            debugger.begin(&mut vm);
        }
        used = false;
        if after == After::Run {
            used = true;
            debugger.say(&vm, "Starting program:");
            debugger.running = true;
            vm.debugger = Some(debugger);
            let result = vm.perform();
            debugger = match vm.debugger.take() {
                Some(debugger) => debugger,
                None => return 2.into(),
            };
            debugger.running = false;
            if matches!(result, Err(Flow::Abandon)) {
                after = debugger.after;
                continue;
            }
            let how = if finish(&mut vm, result) {
                "normally"
            } else {
                "abnormally"
            };
            let status = vm.status;
            debugger.say(
                &vm,
                &format!("Program exited {how} with exit value: {status}"),
            );
            vm.leave_line();
            debugger.ended(&mut vm);
        }
        after = debugger.converse(&mut vm);
    }
}

/// The statement that OP is, if it leaves all functions at once.
fn jump(op: Option<&Op>) -> Option<&'static str> {
    Some(match op? {
        Op::Next => "next",
        Op::NextFile => "nextfile",
        Op::Exit(_) => "exit",
        _ => return None,
    })
}
/// What the rules are for that have the operation PC, or nothing if a function has it.
fn rule(code: &Code, pc: usize) -> Option<&'static str> {
    let areas = [
        (code.records, "Rule"),
        (code.end, "END"),
        (code.end_file, "ENDFILE"),
        (code.begin_file, "BEGINFILE"),
        (code.begin, "BEGIN"),
    ];
    areas.iter().find(|area| area.0 <= pc).map(|area| area.1)
}

/// The numbers of ALL that are in RANGES, or all without any. The error is that a single one
/// is not there.
fn chosen(all: &[usize], ranges: &Ranges, what: &str) -> Result<Vec<usize>, String> {
    if ranges.is_empty() {
        return Ok(all.to_vec());
    }
    let mut found = Vec::new();
    for &(first, last) in ranges {
        let before = found.len();
        found.extend(all.iter().filter(|n| (first..=last).contains(n)));
        if found.len() == before && first == last {
            return Err(what.replace('#', &first.to_string()));
        }
    }
    Ok(found)
}

impl Debugger {
    fn new(input: Input, cfg: &Config, program: &Program) -> Self {
        let files: Vec<_> = cfg.files.iter().map(|f| syntax(f.as_bytes())).collect();
        let split = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let mut texts: Vec<_> = cfg.texts.iter().map(|text| split(text)).collect();
        texts.resize(files.len(), Vec::new());
        // The source has the lines of the command line and of what is built in.
        for (&(file, line), text) in cfg.lines.iter().zip(cfg.source.lines()) {
            let Some(own) = texts.get_mut(file) else {
                continue;
            };
            if cfg.texts.get(file).is_none_or(String::is_empty) {
                own.resize(own.len().max(line), String::new());
                text.clone_into(&mut own[line - 1]);
            }
        }
        let start = |name: &String| {
            let at = program.function_at.get(name).copied().unwrap_or(0);
            1 + cfg.source.as_bytes()[..at.min(cfg.source.len())]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
        };
        let mut functions: Vec<_> = program
            .functions
            .iter()
            .map(|(name, (params, _))| Described {
                name: name.clone(),
                params: params.clone(),
                line: start(name),
            })
            .collect();
        functions.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Self {
            input,
            // The program itself comes behind what it includes.
            file: cfg.ended.last().copied().unwrap_or(0),
            ended: cfg.ended.clone(),
            files,
            texts,
            lines: cfg.lines.clone(),
            functions,
            outfile: None,
            breakpoints: Vec::new(),
            watches: Vec::new(),
            displays: Vec::new(),
            numbers: [0; 2],
            running: false,
            after: After::Reset,
            mode: Mode::Free,
            from: (0, 0),
            lowest: 0,
            depth: 0,
            inner: false,
            traced: 0,
            moved: false,
            kind: "",
            stopped_by: None,
            selected: 0,
            callers: Vec::new(),
            next: 1,
            first: 1,
            repeated: None,
        }
    }
    /// Look at a new run of the program.
    fn begin(&mut self, vm: &mut Vm) {
        self.ended(vm);
        if self.outfile.is_some() {
            let _ = vm.streams.divert(self.outfile.as_ref());
        }
        let watches = self.watches.iter_mut().map(|w| (&w.item, &mut w.slot));
        let displays = self.displays.iter_mut().map(|d| (&d.item, &mut d.slot));
        for (item, slot) in watches.chain(displays) {
            let (Root::Named(name), Slot::Global(slot)) = (&item.root, slot) else {
                continue;
            };
            // Only statements of the user had a name that is not there, and it gets a new place.
            *slot = vm.names.iter().position(|n| n == name).unwrap_or_else(|| {
                vm.names.push(name.clone());
                vm.globals.push(Value::Unset);
                vm.names.len() - 1
            });
        }
        for i in 0..self.watches.len() {
            let watch = &self.watches[i];
            let found = data::find(vm, &watch.item, watch.slot);
            self.watches[i].seen = Seen::of(found.map_or(Found::Missing, |part| part.found));
            if let Some(test) = &mut self.watches[i].test {
                test.ready = None;
            }
        }
        for point in &mut self.breakpoints {
            if let Some(test) = &mut point.test {
                test.ready = None;
            }
        }
    }
    /// Forget where the program was.
    fn ended(&mut self, vm: &mut Vm) {
        self.leave_functions(vm, 0);
        (self.mode, self.kind, self.stopped_by) = (Mode::Free, "", None);
        (self.from, self.lowest, self.depth, self.selected) = ((0, 0), 0, 0, 0);
        self.callers.clear();
        for point in &mut self.breakpoints {
            point.here = false;
        }
    }

    /// Show a line after what the program printed before.
    fn say(&mut self, vm: &Vm, line: &str) {
        vm.streams.settle();
        self.input.write(&format!("{line}\n"));
    }
    /// Show lines, and let the user stop in between if they fill the screen.
    fn page(&mut self, vm: &Vm, lines: &[String]) {
        const MORE: &str = "\t------[Enter] to continue or [q] + [Enter] to quit------";
        let size = self.input.page();
        for (i, line) in lines.iter().enumerate() {
            if size.is_some_and(|size| i > 0 && i % size == 0)
                && self.ask(vm, MORE).is_none_or(|answer| answer.trim() == "q")
            {
                return;
            }
            self.say(vm, line);
        }
    }
    fn names<'a>(functions: &'a [Described], files: &'a [String], vm: &'a Vm) -> Names<'a> {
        let mut variables: Vec<&str> = vm.names.iter().map(String::as_str).collect();
        for frame in &vm.frames {
            let params = vm.code.functions[frame.function].params.iter();
            variables.extend(params.map(String::as_str));
        }
        Names {
            functions,
            files,
            variables,
        }
    }
    /// Ask at the terminal. The answer is no command.
    fn ask(&mut self, vm: &Vm, question: &str) -> Option<String> {
        vm.streams.settle();
        let mut names = Self::names(&[], &[], vm);
        names.variables.clear();
        let edited = vm.edits.editing();
        self.input.ask(question, &mut names, false, edited)
    }
    fn agrees(&mut self, vm: &Vm, question: &str) -> Result<bool, After> {
        if !self.input.asks() {
            return Ok(true);
        }
        let answer = self.ask(vm, question).ok_or(After::Quit(1))?;
        Ok(answer.trim().to_ascii_lowercase().starts_with('y'))
    }
    /// The next line of the user. The error is how the session ends without one.
    fn line(&mut self, vm: &Vm, prompt: &str, new: bool) -> Result<String, After> {
        vm.streams.settle();
        let mut names = Self::names(&self.functions, &self.files, vm);
        let edited = vm.edits.editing();
        match self.input.line(prompt, &mut names, new, edited) {
            Got::Line(line) => Ok(line),
            Got::End => Err(After::Quit(2)),
            Got::Done => Err(After::Quit(vm.status)),
        }
    }

    // Places.

    /// The file and the number of a line of the source.
    fn place(&self, line: usize) -> (usize, usize) {
        let found = self.lines.get(line.wrapping_sub(1));
        found.copied().unwrap_or((0, line))
    }
    fn spot(&self, line: usize) -> String {
        let (file, line) = self.place(line);
        format!("`{}':{line}", self.name(file))
    }
    fn name(&self, file: usize) -> &str {
        self.files.get(file).map_or("", |name| match file {
            0 => "cmd. line",
            _ => name,
        })
    }
    /// The function with its parameters, or the rules, and the line there.
    fn active(&self, vm: &Vm, level: &Level) -> String {
        let name = match level.function {
            Some(f) => {
                let f = &vm.code.functions[f];
                format!("{}({})", f.name, f.params.join(", "))
            }
            None => "main()".into(),
        };
        format!("{name} at {}", self.spot(vm.code.line(level.pc)))
    }
    fn frame(&self, vm: &Vm, levels: &[Level], i: usize) -> String {
        let within = if i == 0 { " " } else { "in " };
        format!("#{i}\t{within}{}", self.active(vm, &levels[i]))
    }
    /// The active functions, from the innermost one out to the rule.
    fn levels(&self, vm: &Vm) -> Vec<Level> {
        let mut found = Vec::new();
        let mut pc = vm.at;
        let mut callers = self.callers.iter().rev();
        for (i, frame) in vm.frames.iter().enumerate().rev() {
            if self.running && rule(&vm.code, pc).is_some() {
                // The rules for a new file, which a function asked for.
                break;
            }
            let to = pc;
            pc = match frame.pc {
                STOP => callers.next().copied().unwrap_or(0),
                next => next - 1,
            };
            let params = vm.code.functions[frame.function].params.len();
            let given = match vm.code.ops.get(pc) {
                Some(Op::Call(_, n) | Op::CallNamed(n)) => *n as usize,
                _ => params,
            };
            found.push(Level {
                pc: to,
                function: Some(frame.function),
                depth: i + 1,
                given: given.min(params),
            });
        }
        found.push(Level {
            pc,
            function: None,
            depth: 0,
            given: 0,
        });
        found
    }
    fn level(&self, vm: &Vm) -> Level {
        let mut levels = self.levels(vm);
        levels.swap_remove(self.selected.min(levels.len() - 1))
    }
    /// The mark where a breakpoint at LINE of the source is: the first of the rule or function
    /// there that has this line or a later one.
    fn mark(&self, code: &Code, line: usize) -> Option<(usize, usize)> {
        let file = self.place(line).0;
        let own = |l: usize| l >= line && self.place(l).0 == file;
        let before = code.items.iter().map(|item| item.1);
        let start = before
            .filter(|&l| l <= line && self.place(l).0 == file)
            .max()?;
        let mut items = code.items.iter().enumerate();
        items.find_map(|(i, &(from, l))| {
            let to = code.items.get(i + 1).map_or(code.ops.len(), |next| next.0);
            let mut ops = code.ops[from..to].iter().enumerate();
            ops.find_map(|(at, op)| match op {
                Op::Stop(line @ 1..) if l == start && own(*line as usize) => {
                    Some((from + at, *line as usize))
                }
                _ => None,
            })
        })
    }
    /// The line of the source that has the line NUMBER of FILE. WORDS tell of one too many.
    fn numbered(&self, file: usize, number: usize, words: &str) -> Result<usize, String> {
        if number > self.texts[file].len() {
            return Err(format!(
                "error: line number {number} in file `{}'{words} out of range",
                self.name(file)
            ));
        }
        let mut all = self.lines.iter();
        // A line that includes a file can be missing.
        let found = all.position(|&(f, line)| f == file && line >= number);
        Ok(found.map_or(self.lines.len(), |i| i + 1))
    }
    /// The mark that PLACE leads to. Without one, the result is the name of the place.
    fn find(&self, vm: &Vm, place: Place, words: &str) -> Result<Result<Mark, String>, String> {
        let line = match place.spot {
            Spot::Line(number) => self.numbered(place.file.unwrap_or(self.file), number, words)?,
            Spot::Function(f) => {
                let entry = vm.code.functions[f].entry;
                let ops = vm.code.ops[entry..].iter();
                let first = ops
                    .take_while(|op| !matches!(op, Op::Return))
                    .position(|op| matches!(op, Op::Stop(1..)));
                if let Some(Op::Stop(line)) = first.map(|i| vm.code.ops[entry + i]) {
                    let at = entry + first.unwrap_or(0);
                    return Ok(Ok((at, line as usize)));
                }
                self.functions[f].line
            }
        };
        Ok(self.mark(&vm.code, line).ok_or_else(|| {
            let (file, mut number) = self.place(line);
            if let Spot::Line(asked) = place.spot {
                number = asked;
            }
            format!("`{}':{number}", self.name(file))
        }))
    }

    // Stops.

    /// Leave a function that was called from within, or enter one from the operation AT.
    pub(super) fn called_from(&mut self, at: Option<usize>) {
        match at {
            Some(at) => self.callers.push(at),
            None => {
                self.callers.pop();
            }
        }
    }
    /// Forget the watchpoints and displays of parameters of functions that returned.
    fn leave_functions(&mut self, vm: &Vm, depth: usize) {
        let gone = |slot: Slot| matches!(slot, Slot::Local(own, _) if own > depth);
        let mut lines = Vec::new();
        for watch in self.watches.iter().rev().filter(|w| gone(w.slot)) {
            lines.push(format!("Watchpoint {}", watch.number));
        }
        for display in self.displays.iter().rev().filter(|d| gone(d.slot)) {
            lines.push(format!("Display {}", display.number));
        }
        self.watches.retain(|w| !gone(w.slot));
        self.displays.retain(|d| !gone(d.slot));
        for line in lines {
            self.say(
                vm,
                &format!("{line} deleted because parameter is out of scope."),
            );
        }
    }
    /// The program has come to LINE, or a function has returned if that is 0. The result is what
    /// the function here shall return at once.
    pub(super) fn stopped(&mut self, vm: &mut Vm, line: usize) -> Res<Option<Value>> {
        let depth = vm.frames.len();
        let returned = line == 0;
        let line = if returned { vm.code.line(vm.at) } else { line };
        if depth < self.depth {
            self.leave_functions(vm, depth);
        }
        self.depth = depth;
        self.lowest = self.lowest.min(depth);
        if !self.watches.is_empty() {
            let numbers: Vec<_> = self.watches.iter().map(|w| w.number).collect();
            for number in numbers {
                let Some(header) = self.changed(vm, number)? else {
                    continue;
                };
                let commands = self.watches.iter().find(|w| w.number == number);
                let commands = commands.map_or_else(Vec::new, |w| w.commands.clone());
                self.stopped_by = None;
                let given = self.stop_at_mark(vm, line, Some(&header), &commands)?;
                if given.is_some() {
                    return Ok(given);
                }
            }
        }
        if !returned && self.breakpoints.iter().any(|b| b.at == vm.at) {
            let here = self.breakpoints.iter().filter(|b| b.at == vm.at);
            let numbers: Vec<_> = here.map(|b| b.number).collect();
            for number in numbers {
                let Some(commands) = self.reached(vm, number)? else {
                    continue;
                };
                self.stopped_by = Some(number);
                let header = format!("Breakpoint {number}, ");
                let given = self.stop_at_mark(vm, line, Some(&header), &commands)?;
                if given.is_some() {
                    return Ok(given);
                }
            }
        }
        let (from, above) = self.from;
        let left = depth < above;
        let same = depth == above;
        let back = same && self.lowest < depth;
        let arrived = match self.mode {
            Mode::Free => false,
            Mode::Returned(of) => returned && depth < of,
            Mode::Given => returned,
            Mode::Instruction(..) => false,
            // The caller goes on with something that has a mark, maybe on another line.
            _ if returned => false,
            Mode::Line(true, _) => line != from || !same || back,
            Mode::Line(false, _) => left || same && (line != from || back),
            Mode::Later => left || same && line > from,
            Mode::At(at) => left || vm.at == at,
        };
        if arrived {
            if let Mode::Line(into, more @ 2..) = self.mode {
                self.mode = Mode::Line(into, more - 1);
                self.moved |= depth != above || back;
                (self.from, self.lowest) = ((line, depth), depth);
                return Ok(None);
            }
            if matches!(self.mode, Mode::Returned(_)) {
                let value = vm
                    .stack
                    .last()
                    .map_or_else(String::new, |v| shown(v, vm.exact));
                self.say(vm, &format!("Returned value = {value}"));
            }
            self.stopped_by = None;
            let given = self.stop_at_mark(vm, line, None, &[])?;
            if given.is_some() {
                return Ok(given);
            }
        }
        let word = match self.mode {
            Mode::Later | Mode::At(_) => "until",
            Mode::Returned(_) => "finish",
            _ => return Ok(None),
        };
        if let Some(jump) = jump(vm.code.ops.get(vm.at + 1)).filter(|_| !returned) {
            let line = format!("'{word}' not meaningful with non-local jump '{jump}'");
            self.say(vm, &line);
            self.mode = Mode::Free;
        }
        Ok(None)
    }
    /// The program has come to an instruction. The result is as for `stopped`.
    pub(super) fn comes_to(&mut self, vm: &mut Vm) -> Res<Option<Value>> {
        let (line, depth) = (vm.code.line(vm.at), vm.frames.len());
        if self.input.options.trace {
            let source = (line != self.traced).then(|| self.source_line(line));
            self.traced = line;
            let text = trace::instruction(vm, vm.at);
            self.say(vm, &source.map_or(text.clone(), |source| source + "\n" + &text));
        }
        // Where the user stood at a mark, this one was the next, and it runs now.
        if !std::mem::replace(&mut self.inner, true) {
            return Ok(None);
        }
        let Mode::Instruction(into, more) = self.mode else {
            return Ok(None);
        };
        if !into && depth > self.from.1 {
            return Ok(None);
        }
        if more > 1 {
            self.mode = Mode::Instruction(into, more - 1);
            return Ok(None);
        }
        self.lowest = self.lowest.min(depth);
        self.stopped_by = None;
        self.stop(vm, line, None, &[])
    }
    /// What to say of the watchpoint NUMBER, if its value has changed.
    fn changed(&mut self, vm: &mut Vm, number: usize) -> Res<Option<String>> {
        let Some(i) = self.watches.iter().position(|w| w.number == number) else {
            return Ok(None);
        };
        let watch = &mut self.watches[i];
        let now = match data::find(vm, &watch.item, watch.slot) {
            Ok(part) => Seen::of(part.found),
            Err(_) => Seen::Other(Found::Missing),
        };
        if now.is(&watch.seen, vm.exact) {
            return Ok(None);
        }
        if let Some(test) = watch.test.take() {
            let (test, holds) = self.holds(vm, test)?;
            self.watches[i].test = Some(test);
            if !holds {
                return Ok(None);
            }
        }
        let watch = &mut self.watches[i];
        let old = std::mem::replace(&mut watch.seen, now);
        Ok(Some(format!(
            "Watchpoint {number}: {}\n  Old value: {}\n  New value: {}\n",
            watch.item.label(vm),
            old.text(vm.exact),
            watch.seen.text(vm.exact)
        )))
    }
    /// The program has come to the breakpoint NUMBER. If it stops there, the result is the
    /// commands for that.
    fn reached(&mut self, vm: &mut Vm, number: usize) -> Res<Option<Vec<Listed>>> {
        let Some(i) = self.breakpoints.iter().position(|b| b.number == number) else {
            return Ok(None);
        };
        if !self.breakpoints[i].enabled {
            return Ok(None);
        }
        if let Some(test) = self.breakpoints[i].test.take() {
            let (test, holds) = self.holds(vm, test)?;
            self.breakpoints[i].test = Some(test);
            if !holds {
                return Ok(None);
            }
        }
        let point = &mut self.breakpoints[i];
        if point.ignore > 0 {
            point.ignore -= 1;
            return Ok(None);
        }
        point.hits += 1;
        let commands = point.commands.clone();
        match point.disposition {
            Disposition::Keep => {}
            Disposition::Once => {
                point.enabled = false;
                point.disposition = Disposition::Keep;
            }
            Disposition::Delete => {
                self.breakpoints.remove(i);
            }
        }
        Ok(Some(commands))
    }
    /// Whether the condition holds here. One that names a variable of another function does not.
    fn holds(&mut self, vm: &mut Vm, mut test: Test) -> Res<(Test, bool)> {
        let function = self.levels(vm)[0].function;
        if test.ready.as_ref().is_none_or(|s| s.function != function) {
            test.ready = Snippet::new(vm, &test.text, &[], function, true).ok();
        }
        let Some(snippet) = &mut test.ready else {
            return Ok((test, false));
        };
        match snippet.run(vm, self.input.aside()) {
            Ok(value) => {
                let holds = value.truth(vm.exact);
                Ok((test, holds))
            }
            Err(e) => {
                Self::failed(e);
                self.after = After::Reset;
                Err(Flow::Abandon)
            }
        }
    }
    /// Tell why statements of the user failed.
    fn failed(mut message: Vec<u8>) {
        message.extend_from_slice(b"fatal error during eval, need to restart.\n");
        let _ = std::io::Write::write_all(&mut std::io::stderr(), &message);
    }

    /// Stop at LINE, and do what the user wants until the program goes on.
    fn stop_at_mark(
        &mut self,
        vm: &mut Vm,
        line: usize,
        header: Option<&str>,
        commands: &[Listed],
    ) -> Res<Option<Value>> {
        self.inner = false;
        self.stop(vm, line, header, commands)
    }
    fn stop(
        &mut self,
        vm: &mut Vm,
        line: usize,
        header: Option<&str>,
        commands: &[Listed],
    ) -> Res<Option<Value>> {
        let depth = vm.frames.len();
        let moved = self.moved || depth != self.from.1 || self.lowest < depth;
        let same = self.inner && self.from == (line, depth);
        self.moved = false;
        (self.from, self.lowest) = ((line, depth), depth);
        (self.mode, self.selected) = (Mode::Free, 0);
        let file = self.place(line).0;
        self.file = file;
        self.centered(line);
        self.first = self.next_line(line);
        let silent = commands.iter().any(|(_, c)| *c == Command::Silent);
        if !silent {
            let levels = self.levels(vm);
            let mut text = String::new();
            let mut rules = levels.iter().rev();
            let kind = rules.find_map(|level| rule(&vm.code, level.pc));
            let kind = rule(&vm.code, vm.at).or(kind).unwrap_or_default();
            if self.kind != kind {
                text += &format!("Stopping in {kind} ...\n");
                self.kind = kind;
            }
            if header.is_some() || moved {
                text += header.unwrap_or_default();
                text += &self.active(vm, &levels[0]);
                text.push('\n');
            }
            if !same {
                text += &self.source_line(line);
                text.push('\n');
            }
            if self.inner {
                text += &trace::instruction(vm, vm.at);
            }
            self.say(vm, text.trim_end_matches('\n'));
            self.show_displays(vm);
        }
        let after = self.obey(vm, commands).unwrap_or_else(|| loop {
            match self.command(vm) {
                Go::Stay => {}
                go => break go,
            }
        });
        for point in &mut self.breakpoints {
            point.here = false;
        }
        match after {
            Go::Give(value) => {
                self.mode = Mode::Given;
                Ok(Some(value))
            }
            Go::Leave(after) => {
                self.after = after;
                Err(Flow::Abandon)
            }
            _ => Ok(None),
        }
    }
    /// Run the commands of a breakpoint until one of them lets the program go on.
    fn obey(&mut self, vm: &mut Vm, commands: &[Listed]) -> Option<Go> {
        for (_, command) in commands.iter().filter(|(_, c)| *c != Command::Silent) {
            let before = self.input.open_scripts();
            let mut go = self.execute(vm, command.clone());
            // A file has to end before the next command.
            while matches!(go, Go::Stay) && self.input.open_scripts() > before {
                go = self.command(vm);
            }
            if !matches!(go, Go::Stay) {
                return Some(go);
            }
        }
        None
    }
    /// The next command while the program does not run.
    fn converse(&mut self, vm: &mut Vm) -> After {
        loop {
            if let Go::Leave(after) = self.command(vm) {
                return after;
            }
        }
    }

    // Commands.

    /// Read a command and run it.
    fn command(&mut self, vm: &mut Vm) -> Go {
        let prompt = self.input.options.prompt.clone();
        let line = match self.line(vm, &prompt, true) {
            Ok(line) => line,
            Err(after) => return Go::Leave(after),
        };
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() && self.input.script().is_some() {
            return Go::Stay;
        }
        if trimmed.is_empty() {
            return match self.repeated.clone().filter(|_| self.input.terminal) {
                Some(command) => {
                    self.input.repeat();
                    self.execute(vm, command)
                }
                None => Go::Stay,
            };
        }
        match self.parse(&line) {
            Ok(command) => self.execute(vm, command),
            Err(e) => {
                self.repeated = None;
                self.say(vm, &e);
                Go::Stay
            }
        }
    }
    fn parse(&self, line: &str) -> Result<Command, String> {
        let known = Known {
            functions: &self.functions,
            files: &self.files,
        };
        command::parse(line, &known)
    }
    fn execute(&mut self, vm: &mut Vm, command: Command) -> Go {
        self.repeated = match &command {
            Command::Step(into, _) => Some(Command::Step(*into, None)),
            Command::Instruction(into, _) => Some(Command::Instruction(*into, None)),
            Command::Continue(_) => Some(Command::Continue(None)),
            Command::List(List::Before) => None,
            Command::List(_) => Some(Command::List(List::More)),
            _ => None,
        };
        match self.run(vm, command) {
            Ok(go) => go,
            Err(e) => {
                self.say(vm, &e);
                Go::Stay
            }
        }
    }
    /// Run a command. The error is what to say then.
    fn run(&mut self, vm: &mut Vm, command: Command) -> Result<Go, String> {
        let needs = matches!(
            command,
            Command::Backtrace(_)
                | Command::Break(_, None, _)
                | Command::Clear(None)
                | Command::Continue(_)
                | Command::Finish
                | Command::Frame(_)
                | Command::Return(_)
                | Command::Step(..)
                | Command::Instruction(..)
                | Command::Until(_)
                | Command::Up(_)
        );
        let needs = needs
            || matches!(&command, Command::Info(topic)
                if matches!(topic.as_str(), "args" | "frame" | "locals"));
        if needs && !self.running {
            return Err("error: program not running".into());
        }
        match command {
            Command::Backtrace(count) => self.backtrace(vm, count),
            Command::Break(once, place, test) => self.set_breakpoint(vm, once, place, test)?,
            Command::Clear(place) => self.clear(vm, place)?,
            Command::Commands(number) => return self.commands(vm, number),
            Command::Condition(number, test) => self.condition(vm, number, test)?,
            Command::Continue(count) => {
                if let Some(count) = count {
                    let here = self.stopped_by.and_then(|number| {
                        self.breakpoints.iter_mut().find(|b| b.number == number)
                    });
                    let line = match here {
                        Some(point) => {
                            point.ignore = count;
                            let n = point.number;
                            format!("Will ignore next {count} crossings of breakpoint {n}.")
                        }
                        None => "Not stopped at any breakpoint; argument ignored.".into(),
                    };
                    self.say(vm, &line);
                }
                return Ok(Go::On);
            }
            Command::Delete(ranges) => {
                if ranges.is_empty() {
                    if self.breakpoints.is_empty() {
                        return Ok(Go::Stay);
                    }
                    match self.agrees(vm, "Delete all breakpoints? (y or n) ") {
                        Ok(true) => {}
                        Ok(false) => return Ok(Go::Stay),
                        Err(after) => return Ok(Go::Leave(after)),
                    }
                }
                let numbers = self.numbered_points(&ranges)?;
                self.breakpoints.retain(|b| !numbers.contains(&b.number));
            }
            Command::Enable(how, ranges) => {
                let numbers = self.numbered_points(&ranges)?;
                for point in &mut self.breakpoints {
                    if numbers.contains(&point.number) {
                        point.enabled = how.is_some();
                        // Without a word it also keeps one that was for a single stop.
                        point.disposition = match how {
                            Some(Disposition::Keep) if !ranges.is_empty() => point.disposition,
                            how => how.unwrap_or(point.disposition),
                        };
                    }
                }
            }
            Command::Display(None) => self.show_displays(vm),
            Command::Display(Some(item)) => self.display(vm, item)?,
            Command::End => {
                return Err("error: `end' valid only in command `commands' or `eval'".into())
            }
            Command::Eval(text) => return self.eval(vm, &text, &[]),
            Command::EvalLines(own) => {
                if self.input.asks() {
                    let line = "Type (g)awk statement(s). End with the command `end'";
                    self.say(vm, line);
                }
                let mut text = String::new();
                loop {
                    let line = match self.line(vm, "@> ", false) {
                        Ok(line) => line,
                        Err(after) => return Ok(Go::Leave(after)),
                    };
                    if line.trim() == "end" {
                        break;
                    }
                    text = text + &line + "\n";
                }
                return self.eval(vm, &text, &own);
            }
            Command::Finish => return self.leave(vm, None),
            Command::Return(value) => {
                let value = value.map_or(Value::Blank, |v| data::constant(vm, &v));
                return self.leave(vm, Some(value));
            }
            Command::Frame(n) => {
                let count = self.levels(vm).len();
                if let Some(n) = n {
                    let known = usize::try_from(n);
                    let known = known.map_err(|_| format!("error: invalid frame number: {n}"))?;
                    if known >= count {
                        return Err("error: invalid frame number".into());
                    }
                    self.selected = known;
                }
                self.select(vm);
            }
            Command::Up(n) => {
                let last = self.levels(vm).len() - 1;
                let to = i64::try_from(self.selected).unwrap_or(0).saturating_add(n);
                self.selected = usize::try_from(to).unwrap_or(0).min(last);
                self.select(vm);
            }
            Command::Help(name) => self.help(vm, name)?,
            Command::Ignore(number, count) => {
                self.numbered_points(&vec![(number, number)])?;
                let point = self.breakpoints.iter_mut().find(|b| b.number == number);
                if let Some(point) = point {
                    point.ignore = count;
                }
                let line = match count {
                    0 => format!("Will stop next time breakpoint {number} is reached."),
                    _ => format!("Will ignore next {count} crossing(s) of breakpoint {number}."),
                };
                self.say(vm, &line);
            }
            Command::Info(topic) => self.info(vm, &topic)?,
            Command::List(list) => self.list(vm, list)?,
            Command::Step(into, count) => {
                self.mode = Mode::Line(into, count.unwrap_or(1));
                return Ok(Go::On);
            }
            Command::Instruction(into, count) => {
                self.mode = Mode::Instruction(into, count.unwrap_or(1));
                return Ok(Go::On);
            }
            Command::Until(place) => {
                self.mode = Mode::Later;
                if let Some(place) = place {
                    let (at, _) = self
                        .find(vm, place, "")?
                        .map_err(|spot| {
                            let (file, line) = spot.rsplit_once(':').unwrap_or((&spot, ""));
                            format!("cannot find specified location {line} in file {file}")
                        })
                        .inspect_err(|_| self.mode = Mode::Free)?;
                    self.mode = Mode::At(at);
                }
                return Ok(Go::On);
            }
            Command::Option(option) => self.option(vm, option)?,
            Command::Print(items) => {
                for item in items {
                    if let Err(e) = self.print(vm, &item) {
                        self.say(vm, &e);
                    }
                }
            }
            Command::Printf(arguments) => self.printf(vm, &arguments)?,
            Command::Quit => {
                if self.running {
                    let question = "The program is running. Exit anyway (y/n)? ";
                    match self.agrees(vm, question) {
                        Ok(true) => {}
                        Ok(false) => return Ok(Go::Stay),
                        Err(after) => return Ok(Go::Leave(after)),
                    }
                }
                self.input.keep();
                return Ok(Go::Leave(After::Quit(vm.status)));
            }
            Command::Run => {
                if self.running {
                    if let Some(name) = self.input.script() {
                        let e = format!(
                            "error ({name}): cannot restart, ignoring rest of the commands"
                        );
                        self.input.give_up();
                        return Err(e);
                    }
                    let question = "Program already running. Restart from beginning (y/n)? ";
                    match self.agrees(vm, question) {
                        Ok(true) => {}
                        Ok(false) => return Err("Program not restarted".into()),
                        Err(after) => return Ok(Go::Leave(after)),
                    }
                }
                return Ok(Go::Leave(After::Run));
            }
            Command::Save(name) => self.input.save(&name)?,
            Command::Set(item, value) => {
                let slot = self.slot(vm, &item)?;
                let value = data::constant(vm, &value);
                let line = data::assign(vm, &item, slot, value)?;
                self.say(vm, &line);
            }
            Command::Silent => {
                return Err("error: `silent' valid only in command `commands'".into())
            }
            Command::Source(name) => self.input.open(&name, false)?,
            Command::Trace(on) => self.input.options.trace = on,
            Command::Dump(None) => {
                let text = trace::listing(vm);
                let lines: Vec<_> = text.lines().map(str::to_owned).collect();
                self.page(vm, &lines);
            }
            Command::Dump(Some(name)) => self.input.keep_dump(&name, &trace::listing(vm))?,
            Command::Undisplay(ranges) => {
                let all: Vec<_> = self.displays.iter().map(|d| d.number).collect();
                let numbers = chosen(&all, &ranges, "error: no display item numbered #")?;
                self.displays.retain(|d| !numbers.contains(&d.number));
            }
            Command::Unwatch(ranges) => {
                let all: Vec<_> = self.watches.iter().map(|w| w.number).collect();
                let numbers = chosen(&all, &ranges, "error: no watch item numbered #")?;
                self.watches.retain(|w| !numbers.contains(&w.number));
            }
            Command::Watch(item, test) => self.watch(vm, item, test)?,
        }
        Ok(Go::Stay)
    }
    fn numbered_points(&self, ranges: &Ranges) -> Result<Vec<usize>, String> {
        let all: Vec<_> = self.breakpoints.iter().map(|b| b.number).collect();
        chosen(&all, ranges, "error: invalid breakpoint number")
    }

    /// Where the selected function goes on.
    fn here(&self, vm: &Vm) -> Option<Mark> {
        let from = self.level(vm).pc;
        let mut marks = vm.code.ops[from..].iter().enumerate();
        marks.find_map(|(i, op)| match op {
            Op::Stop(line @ 1..) => Some((from + i, *line as usize)),
            _ => None,
        })
    }
    fn set_breakpoint(
        &mut self,
        vm: &mut Vm,
        once: bool,
        place: Option<Place>,
        test: Option<String>,
    ) -> Result<(), String> {
        let (at, line) = match place {
            Some(place) => self
                .find(vm, place, " is")?
                .map_err(|spot| format!("cannot set breakpoint at {spot}"))?,
            None => self.here(vm).ok_or("cannot set breakpoint here")?,
        };
        let mut notes = String::new();
        for point in self.breakpoints.iter().filter(|b| b.at == at) {
            let state = if point.enabled { "enabled" } else { "disabled" };
            let (file, line) = self.place(line);
            notes += &format!(
                "Note: breakpoint {} ({state}), also set at {}:{line}",
                point.number,
                self.name(file)
            );
        }
        self.input.write(&notes);
        self.numbers[0] += 1;
        let number = self.numbers[0];
        let (file, own) = self.place(line);
        let spot = format!("{number} set at file `{}', line {own}", self.name(file));
        self.say(vm, &format!("Breakpoint {spot}"));
        let entries = &vm.code.functions;
        let function = (at < vm.code.begin)
            .then(|| {
                (0..entries.len())
                    .filter(|&f| entries[f].entry <= at)
                    .max_by_key(|&f| entries[f].entry)
            })
            .flatten();
        self.breakpoints.push(Breakpoint {
            number,
            at,
            line,
            enabled: true,
            disposition: if once {
                Disposition::Delete
            } else {
                Disposition::Keep
            },
            ignore: 0,
            here: place.is_none() && self.selected == 0,
            hits: 0,
            test: None,
            commands: Vec::new(),
        });
        if let Some(text) = test {
            match self.test(vm, text, function) {
                Ok(test) => {
                    if let Some(point) = self.breakpoints.last_mut() {
                        point.test = Some(test);
                    }
                }
                Err(e) => return Err(format!("{e}breakpoint {spot} is unconditional")),
            }
        }
        Ok(())
    }
    /// Read a condition for FUNCTION. The error ends with its line.
    fn test(&mut self, vm: &mut Vm, text: String, function: Option<usize>) -> Result<Test, String> {
        match Snippet::new(vm, &text, &[], function, true) {
            Ok(snippet) => Ok(Test {
                text,
                ready: Some(snippet),
            }),
            Err(Refused::Symbol(name)) => {
                Err(format!("error: no symbol `{name}' in current context\n"))
            }
            Err(Refused::Reads) => Err("error: `getline' not allowed in current context\n".into()),
            Err(Refused::Syntax(e)) => {
                self.refused(vm, &e);
                Err(String::new())
            }
        }
    }
    /// Say what the parser said.
    fn refused(&self, vm: &Vm, e: &str) {
        vm.streams.settle();
        bu_sys::eprintln!("{}: {e}", vm.cfg.name());
    }
    fn clear(&mut self, vm: &mut Vm, place: Option<Place>) -> Result<(), String> {
        let found = match place {
            Some(place) => self.find(vm, place, "")?,
            None => self.here(vm).ok_or_else(String::new),
        };
        let gone: Vec<_> = match &found {
            Ok((at, _)) => {
                let here = self.breakpoints.iter().filter(|b| b.at == *at);
                here.map(|b| b.number.to_string()).collect()
            }
            Err(_) => Vec::new(),
        };
        if gone.is_empty() {
            if let Some(Spot::Function(f)) = place.map(|place| place.spot) {
                let name = &self.functions[f].name;
                return Err(format!("No breakpoint(s) at entry to function `{name}'"));
            }
            let (file, line) = match (found, place) {
                (
                    _,
                    Some(
                        place @ Place {
                            spot: Spot::Line(n),
                            ..
                        },
                    ),
                ) => (place.file.unwrap_or(self.file), n),
                (Ok((_, line)), _) => self.place(line),
                (Err(_), _) => (self.file, 0),
            };
            let name = self.name(file);
            return Err(format!("No breakpoint at file `{name}', line #{line}"));
        }
        self.breakpoints
            .retain(|b| !gone.contains(&b.number.to_string()));
        self.say(vm, &format!("Deleted breakpoint {}", gone.join(", ")));
        Ok(())
    }
    fn condition(
        &mut self,
        vm: &mut Vm,
        number: usize,
        text: Option<String>,
    ) -> Result<(), String> {
        let point = self.breakpoints.iter().position(|b| b.number == number);
        let watch = self.watches.iter().position(|w| w.number == number);
        if point.is_none() && watch.is_none() {
            return Err("error: condition: invalid breakpoint/watchpoint number".into());
        }
        let function = match point {
            Some(i) => {
                let at = self.breakpoints[i].at;
                let functions = vm.code.functions.iter().enumerate();
                let before = functions.filter(|(_, f)| f.entry <= at && at < vm.code.begin);
                before.max_by_key(|(_, f)| f.entry).map(|(i, _)| i)
            }
            None => self.level(vm).function,
        };
        let test = match text {
            Some(text) => match self.test(vm, text, function) {
                Ok(test) => Some(test),
                Err(e) if e.is_empty() => return Ok(()),
                Err(e) => return Err(e.trim_end().into()),
            },
            None => None,
        };
        match (point, watch) {
            (Some(i), _) => self.breakpoints[i].test = test,
            (_, Some(i)) => self.watches[i].test = test,
            _ => {}
        }
        Ok(())
    }
    /// Read the commands for the breakpoint or watchpoint NUMBER, or for the last one.
    fn commands(&mut self, vm: &mut Vm, number: Option<usize>) -> Result<Go, String> {
        let points = self.breakpoints.iter().map(|b| (b.number, "breakpoint"));
        let mut all: Vec<_> = points
            .chain(self.watches.iter().map(|w| (w.number, "watchpoint")))
            .collect();
        all.sort_unstable();
        let found = match number {
            None => all.last(),
            Some(number) => all.iter().find(|found| found.0 == number),
        };
        let Some(&(number, what)) = found else {
            return Err(match number {
                None => "error: no breakpoint/watchpoint has been set yet".into(),
                Some(_) => "error: invalid breakpoint/watchpoint number".into(),
            });
        };
        if self.input.asks() {
            self.say(
                vm,
                &format!(
                    "Type commands for when {what} {number} is hit, one per line.\n\
                     End with the command `end'"
                ),
            );
        }
        let mut list = Vec::new();
        loop {
            let line = match self.line(vm, "> ", false) {
                Ok(line) => line,
                Err(after) => return Ok(Go::Leave(after)),
            };
            let first = line.trim_start();
            if first.is_empty() || first.starts_with('#') {
                continue;
            }
            let word = line.split_ascii_whitespace().next().unwrap_or_default();
            match self.parse(&line) {
                Ok(Command::End) => break,
                Ok(Command::Commands(_) | Command::EvalLines(_)) => {
                    let name = command::named(word).unwrap_or(word);
                    let e = "for breakpoint/watchpoint commands";
                    self.say(vm, &format!("error: cannot use command `{name}' {e}"));
                }
                Ok(command) => list.push((line, command)),
                Err(e) => self.say(vm, &e),
            }
        }
        for point in self.breakpoints.iter_mut().filter(|b| b.number == number) {
            point.commands = std::mem::take(&mut list);
        }
        for watch in self.watches.iter_mut().filter(|w| w.number == number) {
            watch.commands = std::mem::take(&mut list);
        }
        Ok(Go::Stay)
    }

    /// Where ITEM leads to from the selected function.
    fn slot(&self, vm: &Vm, item: &Item) -> Result<Slot, String> {
        let found = item.slot(vm, &self.level(vm));
        found.ok_or_else(|| format!("no symbol `{}' in current context", item.name()))
    }
    fn print(&mut self, vm: &mut Vm, item: &Item) -> Result<(), String> {
        let slot = self.slot(vm, item)?;
        let part = data::find(vm, item, slot)?;
        if !item.whole {
            let line = part.line(&part.label(), vm.exact);
            self.say(vm, &line);
            return Ok(());
        }
        let Some(lines) = part.elements(vm.exact) else {
            if let Found::Missing = part.found {
                return Err(part.line("", vm.exact));
            }
            return Err(format!("`{}' is not an array", part.label()));
        };
        self.page(vm, &lines);
        Ok(())
    }
    fn printf(&mut self, vm: &mut Vm, arguments: &[Argument]) -> Result<(), String> {
        let mut values = Vec::new();
        for argument in arguments {
            values.push(match argument {
                Argument::Constant(value) => data::constant(vm, value),
                Argument::Item(item) => {
                    let slot = self.slot(vm, item)?;
                    let part = data::find(vm, item, slot)?;
                    match part.found {
                        Found::Value(v) if v.array().is_none() => v,
                        Found::Missing | Found::NoField => Value::Blank,
                        _ => {
                            let name = part.label();
                            return Err(format!("error: `{name}' is not a scalar variable"));
                        }
                    }
                }
            });
        }
        let (height, count) = (vm.stack.len(), values.len());
        vm.stack.append(&mut values);
        let mut out = Vec::new();
        let done = vm.formatted(count, &mut out);
        vm.stack.truncate(height);
        if let Err(Flow::Fail(e)) = done {
            return Err(format!("error: {}", syntax(e.text().as_bytes())));
        }
        vm.streams.settle();
        self.input.write_bytes(&out);
        Ok(())
    }
    /// What a watchpoint or a display starts with. A name with subscripts has to be an array.
    fn shown_item(&mut self, vm: &mut Vm, item: &Item) -> Result<(Slot, data::Part), String> {
        let slot = self.slot(vm, item)?;
        if slot == Slot::Function {
            return Err(format!("error: `{}' is a function", item.name()));
        }
        let part = data::find(vm, item, slot).map_err(|e| format!("error: {e}\n"))?;
        Ok((slot, part))
    }
    fn display(&mut self, vm: &mut Vm, item: Item) -> Result<(), String> {
        let (slot, _) = self.shown_item(vm, &item)?;
        self.numbers[1] += 1;
        let number = self.numbers[1];
        self.displays.push(Display { number, item, slot });
        self.show_display(vm, self.displays.len() - 1);
        Ok(())
    }
    fn show_display(&mut self, vm: &mut Vm, i: usize) {
        let display = &self.displays[i];
        let line = match data::find(vm, &display.item, display.slot) {
            Ok(part) => {
                // An array is shown with the name of the outermost one.
                let label = match &part.key {
                    Some(key) if !matches!(&part.found, Found::Value(v) if v.array().is_some()) => {
                        format!("{}[\"{key}\"]", display.item.name())
                    }
                    _ => display.item.name(),
                };
                part.line(&label, vm.exact)
            }
            Err(e) => e,
        };
        let line = format!("{}: {line}", display.number);
        self.say(vm, &line);
    }
    /// Show the displays that are for this function or for all.
    fn show_displays(&mut self, vm: &mut Vm) {
        let depth = vm.frames.len();
        for i in 0..self.displays.len() {
            if !matches!(self.displays[i].slot, Slot::Local(own, _) if own != depth) {
                self.show_display(vm, i);
            }
        }
    }
    fn watch(&mut self, vm: &mut Vm, item: Item, test: Option<String>) -> Result<(), String> {
        let (slot, part) = self.shown_item(vm, &item)?;
        self.numbers[0] += 1;
        let number = self.numbers[0];
        let mut notes = String::new();
        let mut ready = None;
        if let Some(text) = test {
            let function = self.level(vm).function;
            match self.test(vm, text, function) {
                Ok(test) => ready = Some(test),
                Err(e) => notes = format!("{e}watchpoint {number} is unconditional\n"),
            }
        }
        notes += &format!("Watchpoint {number}: {}", item.label(vm));
        self.say(vm, &notes);
        self.watches.push(Watch {
            number,
            item,
            slot,
            seen: Seen::of(part.found),
            test: ready,
            commands: Vec::new(),
        });
        Ok(())
    }

    /// Run statements in the innermost function, with their OWN variables.
    fn eval(&mut self, vm: &mut Vm, text: &str, own: &[String]) -> Result<Go, String> {
        let function = self.levels(vm)[0].function;
        let mut snippet = match Snippet::new(vm, text, own, function, false) {
            Ok(found) => found,
            Err(Refused::Syntax(e)) => {
                self.refused(vm, &e);
                return Ok(Go::Stay);
            }
            // Only a condition has these.
            Err(Refused::Symbol(_) | Refused::Reads) => return Ok(Go::Stay),
        };
        let result = snippet.run(vm, self.input.aside());
        vm.streams.settle();
        match result {
            Ok(_) => Ok(Go::Stay),
            Err(e) => {
                Self::failed(e);
                Ok(Go::Leave(After::Reset))
            }
        }
    }

    /// Go on until the selected function returns, or let it return VALUE now.
    fn leave(&mut self, vm: &mut Vm, value: Option<Value>) -> Result<Go, String> {
        let levels = self.levels(vm);
        let level = &levels[self.selected.min(levels.len() - 1)];
        let word = if value.is_some() { "return" } else { "finish" };
        if level.function.is_none() {
            let main = "not meaningful in the outermost frame main()";
            return Err(format!("'{word}' {main}"));
        }
        let Some(value) = value else {
            let frame = self.frame(vm, &levels, self.selected);
            self.mode = Mode::Returned(level.depth);
            self.say(vm, &format!("Run until return from {frame}"));
            return Ok(Go::On);
        };
        let depth = level.depth;
        let above = vm.frames[depth..].iter();
        let marked = matches!(vm.code.ops.get(vm.at), Some(Op::Stop(_)));
        if !(marked || self.inner) || above.into_iter().any(|frame| frame.pc == STOP) {
            // Its caller still runs, and waits for a value.
            return Err("error: cannot return past a function that the language called".into());
        }
        while vm.frames.len() > depth {
            vm.leave(Value::Blank);
        }
        Ok(Go::Give(value))
    }
}

/// A mark in the operations, and its line of the source.
type Mark = (usize, usize);
