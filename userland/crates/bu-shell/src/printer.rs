//! Commands as text, for `declare -f`, `type`, and `BASH_COMMAND`. The words
//! are as they were written, and the rest has a layout of its own.
use crate::{
    ast::*,
    builtins,
    input::{Host, Input},
    parser::{Dialect, Parser},
    shell::{Function, Shell},
    toggles::Toggle,
    traps::EXIT,
};
use bu_diag::TROUBLE;
use std::io;

/// A parser's surroundings where there are no aliases and no more input.
struct Quiet(Dialect);

impl Host for Quiet {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn has_aliases(&self) -> bool {
        false
    }
    fn alias(&self, _: &[u8]) -> Option<Bytes> {
        None
    }
    fn read_line(&mut self, _: bool, _: bool) -> io::Result<Option<Bytes>> {
        Ok(None)
    }
    fn read_script(&mut self, _: bool) -> io::Result<Option<Bytes>> {
        Ok(None)
    }
    fn line_read(&mut self, _: &[u8]) {}
    fn repeat_line(&mut self, _: bool, _: &[u8]) {}
    fn is_saved(&self, _: &[u8]) -> bool {
        false
    }
    fn warn(&mut self, _: usize, _: &[u8]) {}
    fn deep(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct Printer {
    out: Bytes,
    indent: usize,
    /// The bodies of here-documents, which follow the next newline.
    bodies: Vec<Bytes>,
    /// Whether the next semicolon has only a newline, after a body that took
    /// the place of another separator.
    skips: bool,
    /// Whether the commands are those of a function, where each one has a
    /// line of its own.
    inside: bool,
    /// Whether these are the commands of a script, for `--pretty-print`.
    script: bool,
    /// Whether these are the commands of `$(...)`, which keep their lines.
    lined: bool,
}

/// The commands of `$(...)`, without the parentheses.
pub fn substituted(list: &List) -> Bytes {
    let mut printer = Printer {
        lined: true,
        ..Printer::default()
    };
    printer.list(list);
    // Two parentheses would begin an expression.
    let blank: &[u8] = if printer.out.starts_with(b"(") {
        b" "
    } else {
        b""
    };
    [blank, &printer.out].concat()
}

/// The text of a word that is kept as its source.
fn source(word: &Word) -> &[u8] {
    match &word.0[..] {
        [Part::Raw(text)] => text,
        _ => b"",
    }
}

fn raw(parts: &[Part]) -> &[u8] {
    match parts {
        [Part::Raw(text)] => text.trim_ascii(),
        _ => b"",
    }
}

impl Printer {
    fn put(&mut self, text: &str) {
        self.out.extend(text.as_bytes());
    }
    fn word(&mut self, word: &Word) {
        self.out.extend(source(word));
    }

    fn newline(&mut self) {
        self.out.push(b'\n');
        self.out.extend(std::iter::repeat_n(b' ', self.indent * 4));
    }

    /// End a command. The bodies of its here-documents take the place of the
    /// semicolon.
    fn end(&mut self, separator: &str) {
        if self.bodies.is_empty() {
            // Without the end of a line, the commands would be one.
            let skips = !separator.is_empty() && std::mem::take(&mut self.skips);
            return self.put(if skips && self.inside { "" } else { separator });
        }
        self.out.push(b'\n');
        for body in std::mem::take(&mut self.bodies) {
            self.out.extend(body);
        }
    }

    /// Commands on lines of their own in a function, and in one line outside.
    /// The last one has no semicolon.
    fn list(&mut self, list: &List) {
        let last = list.0.len().saturating_sub(1);
        for (i, item) in list.0.iter().enumerate() {
            self.and_or(&item.and_or);
            if item.background {
                self.put(" &");
                if !self.bodies.is_empty() {
                    self.end("");
                    self.put(" ");
                }
                self.put(if i < last { " " } else { "" });
            } else if i < last && self.lined && item.lined {
                self.end("");
                self.out.push(b'\n');
                if self.inside {
                    self.newline();
                }
            } else if i < last {
                self.skips |= i == 0 && !self.bodies.is_empty();
                self.end(";");
                if self.inside {
                    self.newline();
                } else if self.script || self.lined || !self.out.ends_with(b"\n") {
                    self.put(" ");
                }
            } else {
                self.end("");
            }
        }
    }

    /// The commands of a condition, and the word that ends them.
    fn condition_end(&mut self, list: &List, word: &str) {
        self.list(list);
        let background = list.0.last().is_some_and(|item| item.background);
        self.put(match (background, self.out.ends_with(b"\n")) {
            (true, _) => " ",
            (_, true) => "",
            _ => "; ",
        });
        self.put(word);
    }

    /// The commands of a block, one step to the right, on lines of their own.
    fn block(&mut self, list: &List, closes: bool) {
        self.indent += 1;
        self.newline();
        let pending = self.out.len();
        self.list(list);
        let ended = self.out[pending..].ends_with(b"\n");
        let background = list.0.last().is_some_and(|item| item.background);
        if closes && !background && !ended {
            self.put(";");
        }
        self.indent -= 1;
        self.newline();
    }

    fn and_or(&mut self, list: &AndOr) {
        self.pipeline(&list.first);
        for (and, pipeline) in &list.rest {
            self.put(if *and { " && " } else { " || " });
            self.join(" ");
            self.pipeline(pipeline);
        }
    }

    /// Put the bodies that wait after an operator, and a blank.
    fn join(&mut self, blank: &str) {
        if !self.bodies.is_empty() {
            self.skips = true;
            self.end("");
            self.put(blank);
        }
    }

    fn pipeline(&mut self, pipeline: &Pipeline) {
        match pipeline.timed {
            Some(true) => self.put("time -p "),
            Some(false) => self.put("time "),
            None => {}
        }
        if pipeline.bang {
            self.put("! ");
        }
        for (i, command) in pipeline.commands.iter().enumerate() {
            if i > 0 {
                self.put(if self.bodies.is_empty() { " | " } else { " |" });
                self.join("  ");
            }
            self.command(command);
        }
    }

    fn command(&mut self, command: &Command) {
        let start = self.out.len();
        match &command.kind {
            Kind::Simple(simple) => {
                for assignment in &simple.assignments {
                    self.separate(start);
                    self.assignment(assignment);
                }
                for argument in &simple.words {
                    self.separate(start);
                    match argument {
                        Argument::Word(word) => self.word(word),
                        Argument::Assignment(assignment) => self.assignment(assignment),
                    }
                }
            }
            Kind::Brace(list) => self.braces(list),
            Kind::Subshell(list) => {
                self.put("( ");
                self.list(list);
                self.put(" )");
            }
            Kind::For(each) => {
                self.each(each);
                self.put(";");
                self.do_group(&each.body);
            }
            Kind::Count { parts, body } => {
                self.put("for ((");
                for (i, part) in parts.iter().enumerate() {
                    self.put(if i > 0 { "; " } else { "" });
                    let part = raw(part);
                    // A part that is not there is true.
                    self.out.extend(if part.is_empty() { b"1" } else { part });
                }
                self.put("))");
                self.do_group(body);
            }
            Kind::Arith(_) => {
                self.out
                    .extend(command.text.iter().flat_map(|text| &text[..]));
            }
            Kind::Test(condition) => {
                self.put("[[ ");
                self.condition(condition);
                self.put(" ]]");
            }
            Kind::Coprocess { name, body } => {
                self.put("coproc ");
                if !matches!(body.kind, Kind::Simple(_)) {
                    self.out.extend(name);
                    self.put(" ");
                }
                self.command(body);
            }
            Kind::Case { word, arms } => {
                self.put("case ");
                self.word(word);
                self.put(" in ");
                self.indent += 1;
                for arm in arms {
                    self.arm(arm);
                }
                self.indent -= 1;
                self.newline();
                self.put("esac");
            }
            Kind::If { arms, otherwise } => self.conditional(arms, otherwise.as_ref()),
            Kind::Loop {
                until,
                condition,
                body,
            } => {
                self.put(if *until { "until " } else { "while " });
                self.condition_end(condition, "do");
                self.block(body, true);
                self.put("done");
            }
            Kind::Function { name, body, .. } => {
                if !self.script {
                    self.put("function ");
                }
                self.function(name, body);
            }
        }
        for redirect in &command.redirects {
            self.separate(start);
            self.redirect(redirect);
        }
    }

    /// The start of a loop over words.
    fn each(&mut self, each: &For) {
        self.put(if each.menu { "select " } else { "for " });
        self.out.extend(&each.name);
        self.put(" in ");
        match &each.words {
            Some(words) => {
                for (i, word) in words.iter().enumerate() {
                    self.put(if i > 0 { " " } else { "" });
                    self.word(word);
                }
            }
            None => self.put("\"$@\""),
        }
    }

    fn condition(&mut self, condition: &Condition) {
        match condition {
            Condition::Not(inner) => {
                self.put("! ");
                self.condition(inner);
            }
            Condition::Group(inner) => {
                self.put("( ");
                self.condition(inner);
                self.put(" )");
            }
            Condition::All(list) | Condition::Any(list) => {
                let all = matches!(condition, Condition::All(_));
                for (i, condition) in list.iter().enumerate() {
                    if i > 0 {
                        self.put(if all { " && " } else { " || " });
                    }
                    self.condition(condition);
                }
            }
            Condition::Unary { operator, word } => {
                self.out.extend([b'-', *operator, b' ']);
                self.word(word);
            }
            Condition::Binary {
                operator,
                left,
                right,
            } => {
                self.word(left);
                self.put(&format!(" {operator} "));
                self.word(right);
            }
        }
    }

    /// A blank between the words of a command.
    fn separate(&mut self, start: usize) {
        if self.out.len() > start {
            self.out.push(b' ');
        }
    }

    fn braces(&mut self, list: &List) {
        self.put("{ ");
        if self.inside {
            self.block(list, false);
            return self.put("}");
        }
        self.list(list);
        let background = list.0.last().is_some_and(|item| item.background);
        self.put(match (background, self.out.ends_with(b"\n")) {
            (true, _) => " }",
            (_, true) => "}",
            _ => "; }",
        });
    }

    fn do_group(&mut self, body: &List) {
        self.newline();
        self.put("do");
        self.block(body, true);
        self.put("done");
    }

    fn conditional(&mut self, arms: &[(List, List)], otherwise: Option<&List>) {
        let Some(((condition, body), rest)) = arms.split_first() else {
            return;
        };
        self.put("if ");
        self.condition_end(condition, "then");
        self.block(body, true);
        if !rest.is_empty() {
            self.put("else");
            self.indent += 1;
            self.newline();
            self.conditional(rest, otherwise);
            self.put(";");
            self.indent -= 1;
            self.newline();
        } else if let Some(list) = otherwise {
            self.put("else");
            self.block(list, true);
        }
        self.put("fi");
    }

    fn arm(&mut self, arm: &Arm) {
        self.newline();
        for (i, pattern) in arm.patterns.iter().enumerate() {
            self.put(if i > 0 { " | " } else { "" });
            self.word(pattern);
        }
        self.put(")");
        if arm.body.0.is_empty() {
            self.out.push(b'\n');
            self.newline();
        } else {
            self.block(&arm.body, false);
        }
        self.put(match arm.end {
            ArmEnd::Leave => ";;",
            ArmEnd::Continue => ";&",
            ArmEnd::Test => ";;&",
        });
    }

    /// The definition of a function, without the keyword.
    fn function(&mut self, name: &[u8], body: &Command) {
        self.out.extend(name);
        self.put(" () ");
        self.newline();
        let inside = std::mem::replace(&mut self.inside, true);
        if let Kind::Brace(_) = body.kind {
            self.command(body);
        } else {
            self.put("{ ");
            self.indent += 1;
            self.newline();
            self.command(body);
            self.end("");
            self.indent -= 1;
            self.newline();
            self.put("}");
        }
        self.inside = inside;
    }

    fn assignment(&mut self, assignment: &Assignment) {
        self.out.extend(&assignment.name);
        if let Some(subscript) = &assignment.subscript {
            self.put("[");
            self.out.extend(raw(subscript));
            self.put("]");
        }
        self.put(if assignment.append { "+=" } else { "=" });
        match &assignment.value {
            Assigned::Word(word) => self.word(word),
            Assigned::Array { source, .. } => self.out.extend(&source[..]),
        }
    }

    fn redirect(&mut self, redirect: &Redirect) {
        if let Some(name) = &redirect.variable {
            self.out.extend([b"{", &name[..], b"}"].concat());
        }
        let number = |shown: i32| match redirect.fd {
            Some(fd) if fd != shown => fd.to_string(),
            _ => String::new(),
        };
        let (operator, word) = match &redirect.target {
            Target::Read(word) => (number(0) + "< ", word),
            Target::Write { word, clobber } => {
                (number(1) + if *clobber { ">| " } else { "> " }, word)
            }
            Target::Append(word) => (number(1) + ">> ", word),
            // It has its number also where that is the usual one.
            Target::ReadWrite(word) => {
                let fd = redirect.fd.unwrap_or(0);
                let named = redirect.variable.is_some();
                let number = if named { String::new() } else { fd.to_string() };
                (number + "<> ", word)
            }
            Target::Both { word, append } => {
                let operator = if *append { "&>> " } else { "&> " };
                (operator.to_owned(), word)
            }
            Target::Text(word) => (number(0) + "<<< ", word),
            Target::Duplicate { word, output } => {
                let fd = redirect.fd.unwrap_or((*output).into());
                let from = source(word);
                // An expansion hides the number of the usual descriptor.
                let known = from.ends_with(b"-") || from.iter().all(u8::is_ascii_digit);
                let usual = fd == i32::from(*output) && !known;
                let fd = match redirect.variable.is_some() || usual {
                    true => String::new(),
                    false => fd.to_string(),
                };
                let output = *output || from == b"-";
                (fd + if output { ">&" } else { "<&" }, word)
            }
            Target::Here {
                body,
                delimiter,
                end,
                strip,
            } => {
                self.put(&(number(0) + if *strip { "<<-" } else { "<<" }));
                self.out.extend(delimiter);
                let mut text = body.get().map(source).unwrap_or_default().to_vec();
                text.extend(end);
                text.push(b'\n');
                self.bodies.push(text);
                return;
            }
        };
        self.put(&operator);
        self.word(word);
    }
}

/// Parse text whose words are only their source.
fn parse(text: Bytes, dialect: Dialect) -> Option<List> {
    let mut host = Quiet(dialect);
    let mut input = Input::fragment(text, 1);
    let mut list = List::default();
    while let Some(more) = Parser::keeping(&mut input, &mut host)
        .complete_command()
        .ok()?
    {
        list.0.extend(more.0);
    }
    Some(list)
}

impl Shell {
    /// What defines a function, with a newline at the end.
    pub fn function_text(&self, name: &[u8]) -> Bytes {
        let Some(function) = self.functions.get(name) else {
            return Bytes::new();
        };
        let text = [b"f() ", &function.source[..], b"\n"].concat();
        let list = parse(text, self.dialect()).unwrap_or_default();
        let first = list.0.into_iter().next();
        let command = first.and_then(|item| item.and_or.first.commands.into_iter().next());
        let mut printer = Printer::default();
        if let Some(Kind::Function { body, .. }) = command.map(|command| command.kind) {
            printer.function(name, &body);
        }
        printer.end("");
        if !printer.out.ends_with(b"\n") {
            printer.out.push(b'\n');
        }
        printer.out
    }

    /// Print the commands of the input, and run none of them. The status is
    /// that of the shell. The action for EXIT, which a file from `BASH_ENV`
    /// can have set, gets the status of the last command there, and that is
    /// then the status of the shell too, as in the original.
    pub fn pretty_print(&mut self, input: &mut Input) -> i32 {
        let mut printed = self.print_commands(input);
        if let Some(error) = &input.failed {
            self.say_unread(error);
            printed = TROUBLE.into();
        }
        if !self.traps.has(EXIT) {
            return printed;
        }
        if printed != 0 {
            self.status = TROUBLE.into();
        }
        self.run_exit_trap();
        self.status
    }

    /// Lines without a command make one empty line, and so does the end.
    fn print_commands(&mut self, input: &mut Input) -> i32 {
        let mut empty = false;
        loop {
            let command = Parser::keeping(input, self).complete_command();
            if input.failed.is_some() {
                return 1;
            }
            let command = match command {
                Ok(command) => command,
                Err(error) => {
                    self.syntax_error(&error, "");
                    return 1;
                }
            };
            let last = command.is_none();
            let list = command.unwrap_or_default();
            if !list.0.is_empty() || !empty {
                let mut printer = Printer {
                    script: true,
                    ..Printer::default()
                };
                printer.list(&list);
                printer.out.push(b'\n');
                let name = self.program.name.as_bytes();
                if !matches!(builtins::write_out(self, name, &printer.out), Ok(0)) {
                    return 1;
                }
            }
            empty = list.0.is_empty();
            if last {
                return 0;
            }
        }
    }

    /// The body of a function as the environment has it.
    pub fn function_body(&self, function: &Function) -> Option<Bytes> {
        let source = &function.source[..];
        if source.starts_with(b"{") {
            return Some(source.to_vec());
        }
        Some([b"{ ", source, b"\n}"].concat())
    }

    /// Whether functions and options from the environment do not count.
    pub fn is_closed(&self) -> bool {
        self.guarded_start || self.toggles.is(Toggle::Restricted)
    }

    /// Take a function from the environment. Text with anything besides the
    /// one definition is no function, so nothing in it can run.
    pub fn import_function(&mut self, name: &[u8], value: &[u8]) -> bool {
        let name = name
            .strip_prefix(b"BASH_FUNC_")
            .and_then(|name| name.strip_suffix(b"%%"));
        let body = value.strip_prefix(b"() ").filter(|b| b.starts_with(b"{"));
        let (Some(name), Some(body)) = (name.filter(|_| self.bash), body) else {
            return false;
        };
        let safe = |b: &u8| !b" \t\n;&|<>()$`'\"\\/=".contains(b);
        if name.is_empty() || !name.iter().all(safe) || self.is_closed() {
            return false;
        }
        let mut input = Input::fragment([name, b"() ", body, b"\n"].concat(), 1);
        let mut host = Quiet(self.dialect());
        let parsed = Parser::new(&mut input, &mut host).complete_command();
        let Ok(Some(mut list)) = parsed else {
            return false;
        };
        let more = Parser::new(&mut input, &mut host).complete_command();
        let alone = matches!(more, Ok(None)) && list.0.len() == 1;
        let Some(item) = list.0.pop().filter(|item| alone && !item.background) else {
            return false;
        };
        let mut commands = item.and_or.first.commands;
        if !item.and_or.rest.is_empty() || commands.len() != 1 {
            return false;
        }
        let Some(Kind::Function { body, source, .. }) = commands.pop().map(|c| c.kind) else {
            return false;
        };
        let source = source.borrow()[..].into();
        let function = Function {
            line: 0,
            body,
            source,
            file: (*b"environment").into(),
            export: true,
            readonly: false,
            trace: false,
        };
        self.functions.insert(name.to_vec(), function);
        true
    }

    /// Say that a value which looks like a function is not one.
    pub fn refuse_function(&self, name: &[u8], value: &[u8]) {
        let name = name
            .strip_prefix(b"BASH_FUNC_")
            .and_then(|name| name.strip_suffix(b"%%"));
        let asks = self.bash && !self.is_closed() && value.starts_with(b"() {");
        let Some(name) = name.filter(|_| asks) else {
            return;
        };
        let own = &self.program.name.as_bytes();
        if parse([name, value, b"\n"].concat(), self.dialect()).is_some() {
            let text = b": ignoring function definition attempt\n";
            self.error_text(&[own, &b": warning: "[..], name, text].concat());
        }
        let text = b": error importing function definition for `";
        self.error_text(&[own, &text[..], name, b"'\n"].concat());
    }

    /// The start of a loop or a `case`, which has this end, as the trace shows
    /// it.
    pub fn header_text(&self, header: &[u8], end: &[u8]) -> Bytes {
        let header = header.trim_ascii_end();
        let text = [header, b"\n", end, b"\n"].concat();
        let list = parse(text, self.dialect()).unwrap_or_default();
        let command = list.0.first().and_then(|i| i.and_or.first.commands.first());
        let mut printer = Printer::default();
        match command.map(|command| &command.kind) {
            Some(Kind::For(each)) => printer.each(each),
            Some(Kind::Case { word, .. }) => {
                printer.put("case ");
                printer.word(word);
                printer.put(" in");
            }
            _ => return header.to_vec(),
        }
        printer.out
    }

    /// The text of each process of a job of bash, which has `count` of them.
    pub fn job_commands(&self, source: &[u8], count: usize) -> Vec<Bytes> {
        let Some(list) = parse([source, b"\n"].concat(), self.dialect()) else {
            return vec![source.to_vec()];
        };
        if let [item] = &list.0[..] {
            let first = &item.and_or.first;
            let whole = first.bang || first.timed.is_some();
            if item.and_or.rest.is_empty() && first.commands.len() == count && !whole {
                let commands = first.commands.iter().map(|command| {
                    let mut printer = Printer::default();
                    printer.command(command);
                    printer.out
                });
                return commands.collect();
            }
        }
        let mut printer = Printer::default();
        printer.list(&list);
        vec![printer.out]
    }

    /// The command that runs, for `BASH_COMMAND`.
    pub fn running_command(&self) -> Bytes {
        let text = self.running.as_deref().unwrap_or_default();
        let Some(list) = parse([text, b"\n"].concat(), self.dialect()) else {
            return text.to_vec();
        };
        let mut printer = Printer::default();
        printer.list(&list);
        if printer.out.is_empty() {
            return text.to_vec();
        }
        printer.out
    }
}
