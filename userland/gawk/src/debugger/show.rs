//! What the debugger shows of the program and of itself, and its options.
use super::{
    command::{named, Disposition, List, Spot, COMMANDS, SYNTAX},
    data,
    input::STDOUT,
    Debugger, Listed, Test,
};
use crate::{raw, report::shown, syntax, vm::Vm};
use std::fs::File;

impl Debugger {
    pub(super) fn backtrace(&mut self, vm: &Vm, count: Option<i64>) {
        let levels = self.levels(vm);
        let all = 0..levels.len();
        let wanted = count.map_or(levels.len(), |n| {
            usize::try_from(n.unsigned_abs()).unwrap_or(usize::MAX)
        });
        let outer = levels.len().saturating_sub(wanted);
        let inner = if count.is_some_and(|n| n < 0) {
            outer
        } else {
            0
        };
        let range = all.skip(inner).take(wanted);
        let mut lines: Vec<_> = range.map(|i| self.frame(vm, &levels, i)).collect();
        if outer > 0 && count >= Some(0) {
            lines.push("More stack frames follow ...".into());
        }
        self.page(vm, &lines);
    }
    /// Show the selected function.
    pub(super) fn select(&mut self, vm: &Vm) {
        let levels = self.levels(vm);
        let line = vm.code.line(levels[self.selected].pc);
        let frame = self.frame(vm, &levels, self.selected);
        let text = format!("{frame}\n{}", self.source_line(line));
        self.say(vm, &text);
        self.file = self.place(line).0;
        self.centered(line);
        self.first = self.next;
    }
    pub(super) fn source_line(&self, line: usize) -> String {
        let (file, line) = self.place(line);
        let text = self
            .texts
            .get(file)
            .and_then(|t| t.get(line.wrapping_sub(1)));
        format!("{line:<8}{}", text.map_or("", String::as_str))
    }
    pub(super) fn next_line(&self, line: usize) -> usize {
        self.place(line).1 + 1
    }
    /// Let the next list have LINE of the source in its middle.
    pub(super) fn centered(&mut self, line: usize) {
        let half = self.input.options.listsize / 2;
        self.next = self.next_line(line).saturating_sub(half).max(1);
    }
    pub(super) fn list(&mut self, vm: &Vm, list: List) -> Result<(), String> {
        let size = self.input.options.listsize;
        let (first, last) = match list {
            List::More => (self.next, self.next.saturating_add(size - 1)),
            List::Before if self.first <= 1 => return Ok(()),
            List::Before => {
                let first = self.first.saturating_sub(size).max(1);
                (first, first.saturating_add(size - 1))
            }
            List::Lines(first, last) => (first, last),
            List::Around(place) => {
                let line = match place.spot {
                    Spot::Line(line) => {
                        self.file = place.file.unwrap_or(self.file);
                        line
                    }
                    Spot::Function(f) => {
                        let (file, line) = self.place(self.functions[f].line);
                        self.file = file;
                        line
                    }
                };
                let first = line.saturating_sub(size / 2).max(1);
                (first, first.saturating_add(size - 1))
            }
        };
        let text = &self.texts[self.file];
        if first > text.len() {
            return Err(format!(
                "error: line number {first} out of range; `{}' has {} lines",
                self.name(self.file),
                text.len()
            ));
        }
        let last = last.min(text.len());
        let stop = self.running.then(|| self.place(self.from.0));
        let mut lines = Vec::new();
        for number in first..=last {
            let here = (self.file, number);
            let marked = self.breakpoints.iter().any(|b| self.place(b.line) == here);
            lines.push(format!(
                "{number:<4}{:2}{:2}{}",
                if marked { ":b" } else { "" },
                if stop == Some(here) { "=>" } else { "" },
                text[number - 1]
            ));
        }
        (self.first, self.next) = (first, last + 1);
        self.say(vm, &lines.join("\n"));
        Ok(())
    }
    pub(super) fn help(&mut self, vm: &Vm, name: Option<String>) -> Result<(), String> {
        let Some(name) = name else {
            let lines: Vec<_> = COMMANDS
                .iter()
                .map(|(_, short, text)| match *short {
                    "" => (*text).to_owned(),
                    short => format!("{text} ({short})"),
                })
                .collect();
            self.page(vm, &lines);
            return Ok(());
        };
        let known = named(&name);
        let found = COMMANDS.iter().find(|c| Some(c.0) == known);
        let (_, _, text) = found.ok_or_else(|| format!("undefined command: {name}"))?;
        self.say(vm, text);
        Ok(())
    }
    pub(super) fn option(
        &mut self,
        vm: &mut Vm,
        option: Option<(String, Option<String>)>,
    ) -> Result<(), String> {
        let (name, value) = option.map_or((None, None), |(name, value)| (Some(name), value));
        let (Some(name), Some(value)) = (&name, value) else {
            let lines = self.input.options.shown(name.as_deref())?;
            self.page(vm, &lines);
            return Ok(());
        };
        let value = match name.as_str() {
            "outfile" if value.is_empty() => STDOUT.into(),
            _ => value,
        };
        if name == "outfile" {
            if vm.edits.editing() {
                return Err(
                    "error: cannot change `outfile' while a file is edited in place".into(),
                );
            }
            let standard = value == STDOUT;
            let opened = (!standard).then(|| {
                use std::os::unix::ffi::OsStringExt;
                File::create(std::ffi::OsString::from_vec(raw(&value)))
            });
            self.outfile = match opened.transpose() {
                Ok(file) => file,
                Err(e) => {
                    let why = bu_diag::file_error(&e);
                    let e = format!("error: could not open `{value}' for writing: {why}");
                    self.outfile = None;
                    self.input.options.set(name, STDOUT.into())?;
                    let _ = vm.streams.divert(None);
                    return Err(e + "\nsending output to stdout");
                }
            };
            if let Err(e) = vm.streams.divert(self.outfile.as_ref()) {
                return Err(format!("error: {}", bu_diag::file_error(&e)));
            }
        }
        self.input.options.set(name, value)
    }
    /// The condition and the commands of a breakpoint or watchpoint.
    pub(super) fn details(test: Option<&Test>, commands: &[Listed]) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(test) = test {
            lines.push(format!("\tstop condition: {}", test.text));
        }
        if !commands.is_empty() {
            lines.push("\tcommands:".into());
            lines.extend(commands.iter().map(|(text, _)| format!("\t{text}")));
        }
        lines
    }
    pub(super) fn info(&mut self, vm: &mut Vm, topic: &str) -> Result<(), String> {
        let title = |text: &str| vec![format!("{text}:\n")];
        let lines = match topic {
            "break" => {
                let mut lines = vec!["Number  Disp  Enabled  Location\n".to_owned()];
                for point in &self.breakpoints {
                    let kind = match point.disposition {
                        Disposition::Keep => "keep",
                        Disposition::Once => "dis",
                        Disposition::Delete => "del",
                    };
                    let enabled = if point.enabled { "yes" } else { "no" };
                    let (file, line) = self.place(point.line);
                    lines.push(format!(
                        "{:<8}{kind:<6}{enabled:<9}file {}, line #{line}",
                        point.number,
                        self.name(file)
                    ));
                    let ignore = point.ignore.saturating_add(usize::from(point.here));
                    if ignore > 0 {
                        lines.push(format!("\tignore next {ignore} hit(s)"));
                    }
                    if point.hits > 0 {
                        lines.push(format!("\tnumber of hits = {}", point.hits));
                    }
                    lines.extend(Self::details(point.test.as_ref(), &point.commands));
                }
                lines
            }
            "watch" => {
                let mut lines = title("Watch variables");
                for watch in &self.watches {
                    lines.push(format!("{}:\t{}", watch.number, watch.item.label(vm)));
                    lines.extend(Self::details(watch.test.as_ref(), &watch.commands));
                }
                lines
            }
            "display" => {
                let mut lines = title("Auto-display variables");
                let all = self.displays.iter();
                lines.extend(all.map(|d| format!("{}:\t{}", d.number, d.item.label(vm))));
                lines
            }
            "source" => {
                let (name, count) = (self.name(self.file), self.texts[self.file].len());
                vec![
                    format!("Current source file: {name}"),
                    format!("Number of lines: {count}"),
                ]
            }
            "sources" => self
                .ended
                .iter()
                .map(|&i| {
                    let count = self.texts[i].len();
                    format!("Source file (lines): {} ({count})", self.name(i))
                })
                .collect(),
            "functions" => {
                let mut lines = title("All defined functions");
                lines.extend(self.functions.iter().map(|f| {
                    let (file, line) = self.place(f.line);
                    let params = f.params.join(", ");
                    let file = self.name(file);
                    format!("{}({params}) in file `{file}', line {line}", f.name)
                }));
                lines
            }
            "variables" => {
                let _ = vm.count_fields();
                let mut lines = title("All defined variables");
                lines.extend(syntax(&vm.dump()).lines().map(str::to_owned));
                lines
            }
            "frame" => {
                let levels = self.levels(vm);
                let i = self.selected;
                let mut lines = vec![format!("Current frame: {}", self.frame(vm, &levels, i))];
                if i + 1 < levels.len() {
                    let outer = self.frame(vm, &levels, i + 1);
                    lines.push(format!("Called by frame: {outer}"));
                }
                if i > 0 {
                    let inner = self.frame(vm, &levels, i - 1);
                    lines.push(format!("Caller of frame: {inner}"));
                }
                lines
            }
            // The rest is about parameters.
            _ => {
                let level = self.level(vm);
                let Some(f) = level.function else {
                    return Err("None in main().".into());
                };
                let params = &vm.code.functions[f].params;
                let at = data::base(vm, level.depth);
                let line = |i: usize| {
                    let value = vm
                        .stack
                        .get(at + i)
                        .map_or_else(String::new, |v| shown(v, vm.exact));
                    format!("{} = {value}", params[i])
                };
                match topic {
                    "args" => (0..level.given).map(line).collect(),
                    "locals" => (level.given..params.len()).map(line).collect(),
                    _ => return Err(SYNTAX.into()),
                }
            }
        };
        self.page(vm, &lines);
        Ok(())
    }
}
