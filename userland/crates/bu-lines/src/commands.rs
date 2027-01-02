use super::{
    address::{number, take, BACKWARDS},
    buffer::Text,
    buffers::Each,
    columns::Columns,
    command_line, ends,
    expression::after_blanks,
    folders::Reach,
    locks,
    maps::WindowCommand,
    modifiers::{unmodified, Modifier},
    more,
    picks::Picking,
    read_line,
    redirect::{Tee, UNKEPT},
    script::Leave,
    seen,
    settings::{ListChars, Scope},
    substitute::repeats,
    Editor, Input, Result, ADDRESS, CUT, EMPTY, MODIFIED, UNKNOWN, WRITE,
};
use bu_bytes::{ByteSlice, Unit};
use std::{
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
};

/// ex's flags after a command, in any order: p prints the line, l shows what does not show
/// otherwise, and # adds its number.
fn suffix(s: &[u8]) -> Result<Option<u8>> {
    let flags = s.trim_ascii();
    if flags.iter().any(|c| !b"pl#".contains(c)) {
        return Err("Invalid command suffix");
    }
    let has = |flag| flags.contains(&flag);
    Ok(match (has(b'l'), has(b'#')) {
        _ if flags.is_empty() => None,
        (true, true) => Some(NUMBERED_LIST),
        (true, false) => Some(b'l'),
        (false, true) => Some(b'#'),
        (false, false) => Some(b'p'),
    })
}
/// A line as ex prints it. Its tabs are blanks up to the next stop, control characters have
/// their caret notation, and an empty line is one blank. With `list`, the characters of
/// listchars stand for blanks and the end.
fn printed(line: &[u8], tabstop: crate::Stops, list: Option<&ListChars>) -> Vec<u8> {
    let columns = Columns {
        tabstop,
        list: list.is_some_and(|list| list.tab.is_none()),
    };
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let lead = line.iter().take_while(|b| blank(b)).count();
    let trail = line.len() - line.iter().rev().take_while(|b| blank(b)).count();
    let mut out = String::new();
    let mut bytes = Vec::with_capacity(line.len());
    for ((at, _, cells), unit) in columns.cells_of(line).zip(line.units()) {
        let stands = list.and_then(|list| match unit {
            Unit::Scalar(' ') if at >= trail && list.trail.is_some() => list.trail,
            Unit::Scalar(' ') if at < lead && list.lead.is_some() => list.lead,
            Unit::Scalar(' ') => list.space,
            Unit::Scalar('\u{a0}' | '\u{202f}') => list.nbsp,
            _ => None,
        });
        match unit {
            Unit::Scalar('\t') if !columns.list => {
                let tab = list.and_then(|list| list.tab).unwrap_or((' ', ' ', None));
                let (first, second, last) = tab;
                out.extend((0..cells).map(|cell| match last {
                    Some(last) if cell + 1 == cells => last,
                    _ if cell == 0 => first,
                    _ => second,
                }));
            }
            _ if stands.is_some() => out.extend(stands),
            Unit::Scalar(c) if c.is_ascii_control() => {
                out.extend(['^', char::from(c as u8 ^ 0x40)]);
            }
            _ => {
                bytes.extend(std::mem::take(&mut out).into_bytes());
                bytes.extend_from_slice(&line[at..at + unit.width()]);
            }
        }
    }
    out.extend(list.and_then(|list| list.eol));
    bytes.extend(out.into_bytes());
    if bytes.is_empty() {
        bytes.push(b' ');
    }
    bytes
}
/// The print mode of a line printed both numbered and unambiguously.
pub(crate) const NUMBERED_LIST: u8 = b'L';
/// ed's print suffix, measured against the reference: any run of l, n, and
/// p, with no blanks, combining their effects. `first` is a print command's
/// own letter, which counts as one of the run.
pub(crate) fn ed_suffix(first: Option<u8>, s: &[u8]) -> Result<Option<u8>> {
    let (mut list, mut numbered) = (false, false);
    if s.iter().enumerate().any(|(i, c)| s[..i].contains(c)) {
        return Err("Invalid command suffix");
    }
    for &c in first.iter().chain(s) {
        match c {
            b'l' => list = true,
            b'n' => numbered = true,
            b'p' => {}
            _ => return Err("Invalid command suffix"),
        }
    }
    Ok(
        (first.is_some() || !s.is_empty()).then_some(match (list, numbered) {
            (true, true) => NUMBERED_LIST,
            (true, false) => b'l',
            (false, true) => b'n',
            (false, false) => b'p',
        }),
    )
}
/// The commands of POSIX ex: the name, how short it can be, and its letter in `single`.
/// How many lines of commands run for each other, as measured.
/// What :mark says of a name that no mark has.
const NOT_A_MARK: &str = "E191: Argument must be a letter or forward/backward quote";
const NESTED: usize = 200;
pub(crate) const TOO_NESTED: &str = "E169: Command too recursive";
const COMMANDS: &[(&str, usize, u8)] = &[
    ("append", 1, b'a'),
    ("args", 2, b'F'),
    ("cd", 2, b'I'),
    ("change", 1, b'c'),
    ("chdir", 3, b'I'),
    ("copy", 2, b't'),
    ("delete", 1, b'd'),
    ("edit", 1, b'e'),
    ("ex", 2, b'e'),
    ("exit", 3, b'Z'),
    ("file", 1, b'f'),
    ("global", 1, b'g'),
    ("insert", 1, b'i'),
    ("iput", 2, b'A'),
    ("join", 1, b'j'),
    ("list", 1, b'l'),
    ("mark", 2, b'k'),
    ("move", 1, b'm'),
    ("next", 1, b'N'),
    ("number", 2, b'n'),
    ("open", 1, b'O'),
    ("preserve", 3, b'P'),
    ("print", 1, b'p'),
    ("Print", 1, b'p'),
    ("put", 2, b'x'),
    ("quit", 1, b'q'),
    ("read", 1, b'r'),
    ("recover", 3, b'T'),
    ("redo", 3, b'R'),
    ("rewind", 3, b'L'),
    ("set", 2, b'S'),
    ("shell", 2, b'H'),
    ("source", 2, b'@'),
    ("stop", 2, b'K'),
    ("substitute", 1, b's'),
    ("suspend", 3, b'K'),
    ("t", 1, b't'),
    ("undo", 1, b'u'),
    ("version", 2, b'J'),
    ("vglobal", 1, b'v'),
    ("visual", 2, b'V'),
    ("wq", 2, b'X'),
    ("write", 1, b'w'),
    ("xit", 1, b'Z'),
    ("yank", 1, b'y'),
    ("z", 1, b'z'),
];
/// The names of these commands.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|(name, ..)| *name)
}
/// All of them with their letters, also those that are a sign.
#[cfg(test)]
pub(crate) fn table() -> impl Iterator<Item = (&'static str, u8)> {
    let signs = ["!", "&", "~", "<", ">", "@", "#", "="];
    let named = COMMANDS.iter().map(|&(name, _, letter)| (name, letter));
    named.chain(signs.map(|sign| (sign, sign.as_bytes()[0])))
}
/// The whole name of one of them.
pub(crate) fn name_of(name: &[u8]) -> Option<&'static str> {
    let mut all = COMMANDS.iter();
    let known =
        all.find(|(full, least, _)| name.len() >= *least && full.as_bytes().starts_with(name));
    known.map(|(full, ..)| *full)
}
/// Read the name of one of these commands, and the flag that can be a part of it.
pub(crate) fn ex_command(s: &mut &[u8]) -> Result<(u8, Option<u8>)> {
    let n = s.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    if n == 0 || s.starts_with(b"k") {
        return take(s).map(|c| match c {
            b'@' => (b'M', None),
            _ => (c, None),
        });
    }
    let (mut name, rest) = s.split_at(n);
    let mut flag = None;
    if let [short @ .., last @ (b'l' | b'p')] = name {
        // Vim's reference manual, :dl.
        let known = |name| b"delete".starts_with(name);
        if !short.is_empty() && known(short) && !known(name) {
            (name, flag) = (short, Some(*last));
        }
    }
    let (.., letter) = COMMANDS
        .iter()
        .find(|(full, least, _)| name.len() >= *least && full.as_bytes().starts_with(name))
        .ok_or(UNKNOWN)?;
    *s = rest;
    Ok((*letter, flag))
}

/// A command with nothing before it but its address.
fn bare(line: &[u8]) -> &[u8] {
    let range = |b: &u8| !b.is_ascii_alphabetic() && *b != b'&';
    &line[line.iter().take_while(|b| range(b)).count()..]
}

/// Whether a command line starts with a substitution.
pub fn is_substitution(line: &[u8]) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii();
    let name = bare(line);
    name.starts_with(b"&")
        || name
            .strip_prefix(b"s")
            .is_some_and(|rest| !word(*rest.first().unwrap_or(&b'/')))
}

/// The command that :g or :v at the start of a line runs.
pub fn global_command(line: &[u8]) -> Option<&[u8]> {
    let name = bare(line);
    let word = name.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let known = |whole: &[u8]| word > 0 && whole.starts_with(&name[..word]);
    if !known(b"global") && !known(b"vglobal") {
        return None;
    }
    let rest = name[word..].trim_ascii_start();
    let (delim, mut rest) = rest.strip_prefix(b"!").unwrap_or(rest).split_first()?;
    while let Some((b, after)) = rest.split_first() {
        rest = after;
        match b {
            b'\\' => rest = rest.get(1..)?,
            b if b == delim => return Some(rest),
            _ => (),
        }
    }
    None
}

/// Whether an error is about all of a command, which its message names.
pub(crate) fn names_command(error: &str) -> bool {
    let own = [
        ADDRESS,
        BACKWARDS,
        more::NO_RANGE,
        "Argument required",
        super::errors::NOT_POSITIVE,
    ];
    own.contains(&error)
}

/// Whether a command goes to a line though it changes nothing: one with an address does,
/// and a substitution that only counts.
fn moves(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    let line = line.strip_prefix(b":").unwrap_or(line).trim_ascii_start();
    if is_substitution(line) {
        let flags = line.rsplit(|b| !b.is_ascii_alphanumeric()).next();
        return flags.unwrap_or_default().contains(&b'n');
    }
    let address = |b: &u8| b.is_ascii_digit() || b".$'/?\\+-%,;".contains(b);
    // Measured: a mark, a yank, and a write do not go to their lines.
    let name = bare(line);
    let name = &name[..name.iter().take_while(|b| b.is_ascii_alphabetic()).count()];
    let stays = name.starts_with(b"k")
        || name.starts_with(b"ma")
        || name.starts_with(b"ret")
        || name.starts_with(b"fo") && !name.starts_with(b"foldd")
        || matches!(
            name,
            b"y" | b"ya" | b"yan" | b"yank" | b"w" | b"wr" | b"wri" | b"writ" | b"write"
        )
        || line.ends_with(b"=");
    line.first().is_some_and(address) && !stays
}

/// Whether a command that goes to a line can leave the column as it is there, which it does
/// without startofline: one that has only an address, or that prints, copies, or moves lines.
fn keeps_column(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    let line = line.strip_prefix(b":").unwrap_or(line);
    let name = after_address(line).unwrap_or_default().trim_ascii();
    let end = name.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let names: [&[u8]; 6] = [b"print", b"number", b"list", b"move", b"copy", b"t"];
    match &name[..end] {
        b"" => name.is_empty() || name.starts_with(b"#"),
        b"n" | b"c" => false,
        name => names.iter().any(|whole| whole.starts_with(name)),
    }
}

/// What is left of a command line after the lines that it names, or none if it ends in a
/// pattern.
pub(crate) fn after_address(line: &[u8]) -> Option<&[u8]> {
    let mut s = line;
    loop {
        s = match s {
            [b'\'', _, rest @ ..] | [b'\\', b'/' | b'?' | b'&', rest @ ..] => rest,
            [end @ (b'/' | b'?'), rest @ ..] => {
                let mut at = 0;
                while at < rest.len() && rest[at] != *end {
                    at += 1 + usize::from(rest[at] == b'\\');
                }
                rest.get(at + 1..)?
            }
            [b'*', rest @ ..] if s.len() == line.trim_ascii_start().len() => rest,
            [b, rest @ ..] if b" \t:.$%,;+-".contains(b) || b.is_ascii_digit() => rest,
            _ => return Some(s),
        };
    }
}

/// Whether a command line is :append, :insert, or :change, which take the lines that are typed
/// after it.
pub fn takes_text(line: &[u8]) -> bool {
    let Some(s) = after_address(line) else {
        return false;
    };
    let (name, rest) = s.split_at(s.iter().take_while(|b| b.is_ascii_alphabetic()).count());
    let mut rest = rest.strip_prefix(b"!").unwrap_or(rest).trim_ascii_start();
    let names: [&[u8]; 3] = [b"append", b"insert", b"change"];
    let known = !name.is_empty() && names.iter().any(|whole| whole.starts_with(name));
    if name.starts_with(b"c") {
        // Of the three only :change has a count.
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if rest[..digits].iter().any(|&b| b != b'0') {
            rest = rest[digits..].trim_ascii_start();
        }
    }
    known && matches!(rest.first(), None | Some(b'|' | b'"'))
}

/// Whether a byte separates arguments. Any other control character can be in a name.
fn separates(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// What is left after the blanks in front of an argument.
fn unblanked(args: &[u8]) -> &[u8] {
    &args[args.iter().take_while(|b| separates(b)).count()..]
}

/// An argument without the blanks around it. A backslash keeps the one after it.
pub(crate) fn trimmed(args: &[u8]) -> &[u8] {
    let args = unblanked(args);
    let end = args.len() - args.iter().rev().take_while(|b| separates(b)).count();
    let marks = args[..end].iter().rev().take_while(|&&b| b == b'\\');
    let kept = marks.count() % 2;
    &args[..(end + kept).min(args.len())]
}

/// The words of a list of names. A backslash takes a blank into a name.
pub(crate) fn words(args: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = unblanked(args);
    std::iter::from_fn(move || {
        let mut end = 0;
        while end < rest.len() && !separates(&rest[end]) {
            end += 1 + usize::from(rest[end] == b'\\');
        }
        let (word, more) = rest.split_at(end.min(rest.len()));
        rest = unblanked(more);
        (!word.is_empty()).then_some(word)
    })
}

/// The command after a + in front of a file's name, which runs in that file.
pub(crate) fn first_command(s: &mut &[u8]) -> Result<Option<Vec<u8>>> {
    if s.starts_with(b"++") {
        return Err("Invalid argument");
    }
    let Some(rest) = s.strip_prefix(b"+") else {
        return Ok(None);
    };
    let mut command = Vec::new();
    let mut at = 0;
    while at < rest.len() && !separates(&rest[at]) {
        if rest[at] == b'\\' && at + 1 < rest.len() {
            at += 1;
        }
        command.push(rest[at]);
        at += 1;
    }
    *s = unblanked(&rest[at..]);
    if command.is_empty() {
        command.push(b'$');
    }
    Ok(Some(command))
}

/// What comes after a substitution that asks, or after a list that asks for a number. The
/// lines of :g have its command, and the lines where it did not run yet by their identities.
pub(crate) enum Later {
    /// The files or the windows where a command did not run yet.
    Each(Each),
    /// Commands, one on each line, and whether they are those of :g.
    Lines(Vec<u8>, bool),
    Global(Vec<u64>, Vec<u8>),
    /// The command that came with a file's name.
    First(Vec<u8>),
    /// The keys of :normal, whether they are mapped, and the lines where they were not typed.
    Normal(Vec<u8>, bool, (usize, usize)),
    /// The rest of a file of commands: where it is, its text, and the line where it goes on.
    Script(super::startup::Source, Vec<u8>, usize),
    /// What to do with the line of a list that has a number, which is 0 for none.
    Pick(Picking, usize),
}

/// That, with the place that it came from: a file of commands says what is wrong there, and
/// asks nothing.
pub(crate) struct Waiting {
    step: Later,
    /// The files, each named by the one before it, and the line of each.
    sources: Vec<super::startup::Source>,
    /// Which command of the command line it is from, if from any.
    caller: Option<usize>,
    /// The parts of each :if that it is in.
    branches: Vec<super::script::Branch>,
    /// The script that it is in, and which reading of it.
    script: (usize, usize),
}

impl Waiting {
    pub(crate) fn number(&mut self, answer: usize) {
        if let Later::Pick(_, number) = &mut self.step {
            *number = answer;
        }
    }
    pub(crate) fn is_global(&self) -> bool {
        matches!(self.step, Later::Lines(_, true) | Later::Global(..))
    }
    /// The command of the command line that led to it, and through how many files.
    pub(crate) fn place(&self) -> (Option<usize>, usize) {
        (self.caller, self.sources.len())
    }
    /// Whether it ends too when a command from there fails.
    pub(crate) fn is_of(&self, (caller, files): (Option<usize>, usize)) -> bool {
        self.caller == caller && self.sources.len() >= files
    }
}

impl Editor {
    /// Run commands with one on each line, until one asks something.
    fn run_list(
        &mut self,
        list: &mut &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        while let Some(line) = command_line(list)? {
            self.execute(&line, &mut input.within(list), out)?;
            if self.quit {
                break;
            }
            if self.waits() {
                self.defer(list);
                break;
            }
        }
        Ok(())
    }
    /// Whether the commands that come next wait for the answers to a substitution, for the
    /// number of a line in a list, or for the menu that one before them opened.
    pub fn waits(&self) -> bool {
        self.asking.is_some() || self.picks() || self.popping && self.frames.is_empty()
    }
    /// Keep commands for when a substitution has its answers.
    pub fn defer(&mut self, list: &[u8]) {
        if list.is_empty() {
            return;
        }
        let here = (self.in_global, self.caller);
        if let Some(Waiting {
            step: Later::Lines(text, global),
            sources,
            caller,
            branches,
            ..
        }) = self.later.back_mut()
        {
            let same = *sources == self.sources && *branches == self.branches;
            if (*global, *caller) == here && same {
                text.push(b'\n');
                text.extend_from_slice(list);
                return;
            }
        }
        self.wait(Later::Lines(list.to_vec(), self.in_global));
    }
    /// Keep something for then, with the place where the editor is.
    pub(crate) fn wait(&mut self, step: Later) {
        let waiting = self.at_this_place(step);
        self.later.push_back(waiting);
    }
    pub(crate) fn at_this_place(&self, step: Later) -> Waiting {
        Waiting {
            step,
            sources: self.sources.clone(),
            caller: self.caller,
            branches: self.branches.clone(),
            script: (self.script, self.reading),
        }
    }
    /// Run some of what a substitution kept waiting, as if at its place. Returns whether that
    /// went well. What is wrong in a file of commands or on the command line is said there, and
    /// only that line ends.
    pub(crate) fn resume(&mut self, waiting: Waiting, out: &mut dyn Write) -> Result<bool> {
        let sources = std::mem::replace(&mut self.sources, waiting.sources);
        let caller = std::mem::replace(&mut self.caller, waiting.caller);
        let branches = std::mem::replace(&mut self.branches, waiting.branches);
        let script = (self.script, self.reading);
        (self.script, self.reading) = waiting.script;
        let result = self.step(waiting.step, out);
        let said = self.say_pending(out);
        let result = match result.and(said) {
            Err(error) if self.caller.is_some() || !self.sources.is_empty() => {
                self.report_there(error, out).map(|()| false)
            }
            result => result.map(|()| true),
        };
        (self.sources, self.caller) = (sources, caller);
        (self.script, self.reading) = script;
        self.branches = branches;
        result
    }
    /// Say what is wrong at the place that a step came from.
    pub(crate) fn report_there(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        self.checkpoint()?;
        if self.sources.is_empty() && !std::mem::replace(&mut self.headed, true) {
            let head = b"Error detected while processing command line:\n";
            out.write_all(head).map_err(|_| WRITE)?;
        }
        self.report(error, out)
    }
    fn step(&mut self, step: Later, out: &mut dyn Write) -> Result<()> {
        // Only a screen keeps commands waiting, and there keys are the answers.
        let mut nothing = io::empty();
        let mut input = Input::typed(&mut nothing);
        match step {
            Later::Each(each) => self.in_each(each, &mut input, out),
            Later::Lines(text, global) => {
                let before = std::mem::replace(&mut self.in_global, global);
                let result = self.run_list(&mut &text[..], &mut input, out);
                self.in_global = before;
                result
            }
            Later::Global(ids, text) => self.over_lines(ids, (b'g', None), &text, &mut input, out),
            Later::First(command) => self.run_first(Some(command), &mut input, out),
            Later::Normal(keys, mapped, rows) => self.type_in_lines(&keys, mapped, rows, out),
            Later::Script(source, text, line) => {
                let result = self.run_lines(source, &text, line, &mut input, out);
                self.quiet = true;
                result
            }
            Later::Pick(picking, number) => self.picked(picking, number, &mut input, out),
        }
    }
    /// Run the command that came with a file's name.
    pub(crate) fn run_first(
        &mut self,
        command: Option<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let Some(command) = command else {
            return Ok(());
        };
        if self.waits() {
            self.wait(Later::First(command));
            return Ok(());
        }
        self.forced = Default::default();
        let note = self.take_note();
        let before = (self.buffer.dot, self.went.take());
        if self.ask && command.iter().all(u8::is_ascii_digit) {
            // A number past the end is the last line.
            let row = number(&mut &command[..])?.unwrap_or(1);
            self.buffer.focus(row);
            self.went = Some((self.buffer.dot, None));
            self.note = note;
            return Ok(());
        }
        if command.starts_with(b"/") && self.place.is_none() {
            // The first line counts too for a pattern.
            self.buffer.dot = self.buffer.len();
        }
        // Measured: nothing comes after the command that it could take for its text.
        let mut nothing = io::empty();
        if let Err(error) = self.execute(&command, &mut input.within(&mut nothing), out) {
            (self.buffer.dot, self.went) = before;
            self.ahead = note;
            return Err(error);
        }
        if self.went.is_none() {
            self.went = Some((self.buffer.dot, None));
        }
        if self.note.is_empty() {
            self.note = note;
        }
        Ok(())
    }
    /// Run what is to be done before a window closes that a command wants to leave, or the whole
    /// editor, and tell whether the commands went to another one.
    pub(crate) fn before_leaving(&mut self, all: bool, out: &mut dyn Write) -> Result<bool> {
        if !self.awaits("QuitPre") && !self.awaits("ExitPre") {
            return Ok(false);
        }
        let here = |editor: &mut Self, out: &mut dyn Write| {
            let all = editor.windows_now(out).map_or(1, |all| all.len());
            (editor.number, all)
        };
        let before = here(self, out);
        let name = self.name.clone();
        self.fire("QuitPre", &name, out)?;
        if all || before.1 <= 1 {
            self.fire("ExitPre", &name, out)?;
        }
        Ok(here(self, out) != before && !all)
    }
    /// End the editor, unless there is text to save. ed says so once. What changes a text that is
    /// `saved` came after the !, which is not for that.
    fn leave_text(&mut self, force: bool, saved: bool, out: &mut dyn Write) -> Result<()> {
        if self.before_leaving(false, out)? {
            return Ok(());
        }
        let shown = self.elsewhere.contains(&self.number);
        if !shown {
            self.part_from_program(self.number, force)?;
        }
        let force = force && !(saved && self.buffer.modified());
        let modified = !force && self.buffer.modified() && !shown;
        let mut settled = false;
        if modified && self.flag("autowriteall") && !self.name.is_empty() {
            self.save_and_part(out)?;
            settled = true;
        } else if modified && !self.hides(self.number) && (!self.warned || self.options.ex) {
            settled = self.asks_to_save(out)?;
            if !settled {
                return Err(MODIFIED);
            }
        }
        // What nobody wants to save goes without another question.
        let force = force || settled;
        let close = WindowCommand::Close { force, hide: false };
        if self.window_command(close, out)? {
            return Ok(());
        }
        if !force || settled {
            self.check_arguments()?;
        }
        if modified && !settled && self.options.ex && !self.asks_to_save(out)? {
            // Hidden text stays when a window closes, but not when the editor ends.
            let name = self.name.clone();
            return Err(self.blame_file(&name));
        }
        // Text that is not to be saved does not go with the text of other files.
        self.settle_all(vec![(self.number, self.buffer.revision())], out)?;
        self.quit = true;
        Ok(())
    }
    /// Undo or redo. On the screen the other commands of the line run when there is nothing.
    fn undone(&mut self, back: bool) -> Result<()> {
        let done = match self.ask {
            true => self.travel(if back { -1 } else { 1 }),
            false if back => self.with_losses(crate::Buffer::undo),
            false => self.with_losses(crate::Buffer::redo),
        };
        match done {
            Ok(place) if self.ask => self.went = Some(place),
            Ok((row, _)) if self.options.ex => self.buffer.focus(row),
            // Measured: that there is nothing to undo is no failure.
            Err(e) if self.options.ex => {
                self.note = String::from_utf8_lossy(&self.explain(e)).into();
            }
            result => {
                result?;
            }
        }
        Ok(())
    }
    /// The print suffix after a command: ed's strict form, or ex's.
    fn print_suffix(&self, s: &[u8]) -> Result<Option<u8>> {
        if self.options.ex {
            suffix(s)
        } else {
            ed_suffix(None, s)
        }
    }
    /// A line as :print shows it.
    pub(crate) fn printed_row(&self, row: usize) -> Vec<u8> {
        let chars = ListChars::parse(self.value("listchars")).filter(|_| self.flag("list"));
        let text = self.buffer.line(row).unwrap_or_default();
        printed(text, self.stops(), chars.as_ref())
    }
    pub(crate) fn print(
        &mut self,
        lo: usize,
        hi: usize,
        how: u8,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.options.ex && self.buffer.is_empty() {
            return Err(EMPTY);
        }
        self.buffer.check(lo, hi)?;
        self.warn_read_only();
        // Measured: what is printed takes the place of what the search for it said.
        self.around = None;
        let list = matches!(how, b'l' | NUMBERED_LIST) || self.options.ex && self.flag("list");
        let chars = ListChars::parse(self.value("listchars")).filter(|_| list);
        for i in lo..=hi {
            self.checkpoint()?;
            let text = &self.buffer.lines[i - 1].text;
            if !self.sifts(text) {
                continue;
            }
            if self.numbered || matches!(how, b'n' | b'#' | NUMBERED_LIST) {
                // Measured: a script has wider numbers than a terminal.
                if self.options.ex {
                    let width = if self.options.script {
                        7
                    } else {
                        self.buffer.len().to_string().len().max(3)
                    };
                    write!(out, "{i:width$} ")
                } else {
                    write!(out, "{i}\t")
                }
                .map_err(|_| WRITE)?;
            }
            if self.options.ex {
                let tabstop = self.stops();
                let line = printed(text, tabstop, chars.as_ref());
                out.write_all(&seen(&line)).map_err(|_| WRITE)?
            } else if list {
                // POSIX ed List uses C escapes and three-digit octal.
                for &b in text.iter() {
                    match b {
                        b'\\' => out.write_all(b"\\\\"),
                        b'\t' => out.write_all(b"\\t"),
                        b'\r' => out.write_all(b"\\r"),
                        7 => out.write_all(b"\\a"),
                        8 => out.write_all(b"\\b"),
                        11 => out.write_all(b"\\v"),
                        12 => out.write_all(b"\\f"),
                        b' '..=b'~' => out.write_all(&[b]),
                        _ => write!(out, "\\{b:03o}"),
                    }
                    .map_err(|_| WRITE)?;
                }
                if !self.options.traditional {
                    out.write_all(b"$").map_err(|_| WRITE)?
                }
            } else {
                out.write_all(text).map_err(|_| WRITE)?
            }
            out.write_all(b"\n").map_err(|_| WRITE)?;
        }
        self.buffer.dot = hi;
        self.shown = true;
        Ok(())
    }
    /// :z prints a window of lines at a place. Vim's reference manual, :z, and measured where
    /// that does not say it.
    fn window(&mut self, at: Option<usize>, mut s: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut skip = |c: u8| {
            let n = s.iter().take_while(|&&b| b == c).count();
            s = &s[n..];
            n
        };
        let whole = skip(b'!') > 0;
        let how = if skip(b'#') > 0 { b'#' } else { b'p' };
        let kind = [b'+', b'-', b'^', b'.', b'=']
            .into_iter()
            .map(|kind| (kind, skip(kind)))
            .find(|&(_, times)| times > 0);
        if kind.is_some_and(|(kind, times)| times > 1 && b"^.=".contains(&kind))
            || s.first().is_some_and(|b| b"+-^.=".contains(b))
        {
            return Err("Invalid argument");
        }
        let count = number(&mut s)?;
        let kind = kind.unwrap_or((b' ', 1));
        let rows = self.terminal.as_ref().map_or(24, |tty| tty.window().0);
        let size = match (count, kind.0) {
            // The marks around the line count too.
            (Some(n), b'=') => n.saturating_add(2),
            (Some(n), _) => n,
            (None, _) if whole => rows.saturating_sub(1),
            (None, _) => self.num("scroll").saturating_mul(2).max(1),
        };
        let line = at.unwrap_or(self.buffer.dot);
        // The line before the first one, and the last one.
        let around = size.saturating_add(1) / 2;
        let (before, end) = match kind {
            (b'+', times) => {
                let before = line.saturating_add(size.saturating_mul(times - 1));
                (before, before.saturating_add(size))
            }
            (b'-', times) => {
                let above = size.saturating_mul(times);
                let end = line.saturating_add(size).saturating_sub(above);
                (line.saturating_sub(above), end)
            }
            (b'^', _) => {
                let end = line.saturating_sub(size);
                (end.saturating_sub(size.saturating_add(1)), end)
            }
            (b'.' | b'=', _) => (
                line.saturating_sub(around),
                line.saturating_add(around).saturating_sub(1),
            ),
            _ => {
                let before = line - usize::from(at.is_some() && line > 0);
                (before, before.saturating_add(size))
            }
        };
        let len = self.buffer.len();
        let end = end.min(len);
        if kind.0 == b'=' && !self.silent() && before < line && line <= end {
            // Measured: a terminal gets a rule above and below the line, one cell short of its
            // width.
            let width = self.terminal.as_ref().map_or(80, |tty| tty.window().1);
            let rule = "-".repeat(width.saturating_sub(1));
            if before + 1 < line {
                self.print(before + 1, line - 1, how, out)?;
            }
            writeln!(out, "{rule}").map_err(|_| WRITE)?;
            self.print(line, line, how, out)?;
            writeln!(out, "{rule}").map_err(|_| WRITE)?;
            if line < end {
                self.print(line + 1, end, how, out)?;
            }
        } else if before < end {
            self.print(before + 1, end, how, out)?;
        }
        self.buffer.focus(if kind.0 == b'=' { line } else { end });
        Ok(())
    }
    fn global(
        &mut self,
        range: (usize, usize),
        kind: u8,
        mut s: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<Option<u8>> {
        if self.in_global {
            return Err("Cannot nest global commands");
        }
        self.substituted = (0, 0);
        self.passed.clear();
        let (lo, hi) = range;
        self.buffer.check(lo, hi)?;
        let delim = self.delimiter(&mut s)?;
        let (pattern, closed) = self.pattern_field(&mut s, delim)?;
        let icase = self.any_case(&mut s, (&pattern, closed))?;
        let re = self.matcher(&pattern, icase)?;
        let positive = matches!(kind, b'g' | b'G');
        let mut print = None;
        if kind.is_ascii_uppercase() {
            print = ed_suffix(None, s)?;
            s = &[];
        }
        let mut ids = Vec::new();
        for row in lo..=hi {
            self.checkpoint()?;
            if re.matches(&self.buffer, row)? == positive {
                ids.push(self.buffer.lines[row - 1].id)
            }
        }
        if !self.options.ex {
            // Measured: u goes back no further than to here, also when no line is left.
            self.buffer.forget_changes();
            self.toggle = false;
            self.started = Some(self.buffer.dot);
        }
        if s.is_empty() {
            s = b"p"
        }
        if ids.is_empty() && self.options.ex {
            let pattern = String::from_utf8_lossy(&self.last_pattern);
            let (number, text) = match positive {
                true => ("E486", format!("Pattern not found: {pattern}")),
                false => ("E538", format!("Pattern found in every line: {pattern}")),
            };
            if self.speaks_new() {
                // Vim9 script makes an error of it.
                self.detail = format!("{number}: {text}").into_bytes();
                return Err(super::functions::WHOLE);
            }
            self.note = text;
        }
        self.jumped |= !ids.is_empty();
        // In a function it is not what the command line on the screen does.
        self.table |= self.sources.is_empty() && self.caller.is_none();
        let result = self.over_lines(ids, (kind, print), s, input, out);
        if !self.options.ex {
            self.cut = false;
            self.buffer.end_global(self.side.take(), self.started);
        }
        result.map(|()| print)
    }
    /// The line where ed goes on without an address. Measured: for g it is the line that was
    /// found.
    fn after_dot(&self) -> usize {
        self.buffer.dot + usize::from(!self.in_global)
    }
    /// The lines that :put takes from a register.
    fn lines_of(&self, name: u8) -> Result<Vec<Text>> {
        let (text, none) = match name {
            b'_' => return Ok(vec![Text::from(&b""[..])]),
            b'%' => (&self.name, "No current filename"),
            b':' => (&self.last_command, "No previous command line"),
            b'.' => (&self.last_insertion, "No inserted text yet"),
            b'/' => (&self.last_pattern, "No previous regular expression"),
            _ => {
                let found = self.buffer.register(name);
                let found = found.map(|(data, _)| data.to_vec());
                return found.ok_or(match self.options.ex {
                    true => "Nothing in the register",
                    false => "Nothing to put",
                });
            }
        };
        match text.is_empty() {
            true => Err(none),
            false => Ok(text.split(|&b| b == b'\n').map(Text::from).collect()),
        }
    }
    /// ed goes back over one command. Measured: that is the last one that can change the text,
    /// also when it changed nothing, or found nothing to change.
    pub(crate) fn start_over(&mut self) {
        if self.options.ed_compat && !self.in_global {
            self.buffer.forget_changes();
            self.toggle = false;
        }
    }
    /// Put lines in the place of others as a whole. A mark stays on its row, but for :g the
    /// old lines are gone.
    pub(crate) fn rework(&mut self, lo: usize, hi: usize, lines: Vec<Text>) {
        self.pass(lo, hi);
        self.buffer.replace_each(lo - 1, hi + 1 - lo, lines);
    }
    /// Take the turn of :g from some lines.
    pub(crate) fn pass(&mut self, lo: usize, hi: usize) {
        if self.in_global {
            let old = self.buffer.lines.range(lo - 1..hi);
            self.passed.extend(old.map(|line| line.id));
        }
    }
    /// Runs a :g that is a command of another one, which sees only the line that the outer one is at.
    fn global_here(
        &mut self,
        kind: u8,
        mut s: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let delim = self.delimiter(&mut s)?;
        let (pattern, closed) = self.pattern_field(&mut s, delim)?;
        let icase = self.any_case(&mut s, (&pattern, closed))?;
        let re = self.matcher(&pattern, icase)?;
        let row = self.buffer.dot;
        self.buffer.check(row, row)?;
        if re.matches(&self.buffer, row)? != (kind == b'g') {
            return Ok(());
        }
        if s.is_empty() {
            s = b"p"
        }
        self.run_list(&mut s, input, out)
    }
    /// Run the commands of :g on some lines. The kind can come with how G shows them.
    pub(crate) fn over_lines(
        &mut self,
        ids: Vec<u64>,
        (kind, how): (u8, Option<u8>),
        s: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let ex = self.options.ex;
        // Measured: a last line of a list that is empty counts in ed.
        let whole = |list: &[u8]| match !ex && list.ends_with(b"\n") {
            true => [list, b"\n"].concat(),
            false => list.to_vec(),
        };
        let s = &whole(s)[..];
        self.in_global = true;
        self.buffer.watch(true);
        let home = self.number;
        let result = (|| {
            let mut previous = Vec::new();
            let mut hint = 1;
            let mut ids = ids.into_iter();
            let word = s.trim_ascii();
            // As in d _, which leaves the registers alone.
            let bare = word.strip_suffix(b"_").filter(|_| self.options.ex);
            let (word, keeps) = (bare.unwrap_or(word).trim_ascii(), bare.is_none());
            // An empty line of the list is a command too.
            let deletes = kind.is_ascii_lowercase()
                && !s.contains(&b'\n')
                && !word.is_empty()
                && (word == b"d" || self.options.ex && b"delete".starts_with(word));
            while let Some(id) = ids.next() {
                self.checkpoint()?;
                if self.passed.contains(&id) || self.buffer.is_gone(id) {
                    continue;
                }
                let Some(row) = self.buffer.position_near(id, hint) else {
                    continue;
                };
                hint = row;
                self.buffer.dot = row;
                self.buffer.place_global(row);
                let mut list = s;
                if kind.is_ascii_uppercase() {
                    self.print(row, row, how.unwrap_or(b'p'), out)?;
                    out.flush().map_err(|_| WRITE)?;
                    let line = command_line(input.text())?.ok_or(match self.options.ex {
                        true => "Unexpected end of file",
                        false => CUT,
                    })?;
                    if line.is_empty() {
                        continue;
                    }
                    if line != b"&" {
                        previous = whole(&line)
                    }
                    if previous.is_empty() {
                        return Err("No previous command");
                    }
                    list = &previous;
                }
                self.run_list(&mut list, input, out)?;
                if self.skips() {
                    // A :try around it has an exception now, and nothing more of it runs.
                    break;
                }
                if self.waits() {
                    self.wait(Later::Global(ids.collect(), s.to_vec()));
                    break;
                }
                if self.quit || self.cut || self.number != home {
                    // The lines that are left are not those of the file that is here now.
                    break;
                }
                if deletes && ids.len() > 1 {
                    if self.options.ex {
                        self.modifiable()?;
                    }
                    // The lines between the first and the last one go at once, because each
                    // that goes alone moves all the lines after it.
                    let last = ids.next_back();
                    self.buffer
                        .remove_lines(ids.as_slice(), hint, self.options.ex && keeps);
                    ids = Vec::from_iter(last).into_iter();
                }
            }
            Ok(())
        })();
        self.in_global = false;
        self.buffer.watch(false);
        self.keep_written(true);
        if self.options.ex && !self.waits() {
            self.tell_substitutions();
        }
        result
    }
    pub(crate) fn source(
        &mut self,
        path: &[u8],
        own: bool,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.in_global {
            return Err("Invalid global command");
        }
        // Measured: all of the file is one change for undo.
        let held = self.buffer.hold(true);
        let result = match own {
            true => self.source_own(path, input, out),
            false => self.source_file(path, input, out),
        };
        self.buffer.hold(held);
        // Each command has said what it did.
        self.quiet = true;
        result?;
        self.went_well(path)
    }
    pub(crate) fn execute(
        &mut self,
        line: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.nested == NESTED {
            return self.mind(TOO_NESTED, line);
        }
        self.nested += 1;
        // What is in front of the command that led here is not in front of these.
        let keeps = std::mem::take(&mut self.keeps_mods);
        let mods = (!keeps).then(|| std::mem::take(&mut self.mods));
        let result = self.execute_line(line, input, out);
        if let Some(mods) = mods {
            self.mods = mods;
        }
        self.nested -= 1;
        result
    }
    fn execute_line(
        &mut self,
        line: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut next = Some(line);
        let mut chained = false;
        while let Some(part) = next.take() {
            // What a modifier said of the command before is about that one.
            let quiet = (self.buffer.unnoted, self.buffer.locked, self.buffer.noted);
            (self.buffer.unnoted, self.buffer.locked) = (false, false);
            if quiet.0 || quiet.2 .1.is_some() {
                self.buffer.noted = (self.buffer.edits(), None);
            }
            self.asked_more = self.asked_more.saturating_sub(1);
            if let Err(error) = self.checkpoint() {
                // A :try can take it. What is left of the block then does not run.
                self.mind(error, part)?;
            }
            if self.options.ex {
                self.buffer.lend();
                if !self.in_global {
                    self.update_folds();
                }
            }
            let before = (self.buffer.dot, self.buffer.revision(), self.went);
            let goal = self.goal_of(part);
            let landed = self.landed.take();
            let typed = std::mem::take(&mut self.typed);
            let said = self.ask && !self.in_global;
            let chain = said && (chained || part.contains(&b'|'));
            let echoes = bare(part.trim_ascii_start()).starts_with(b"ec");
            let chain = chain && !echoes;
            let (lines, earlier) = (self.buffer.len(), chain.then(|| self.take_note()));
            let skipped = self.skips();
            if self.options.ex {
                // Vim's reference manual, quickfix-title: the command is the title of its list.
                self.lists.keep_line(part);
            }
            let mut result = self.single(part, &mut next, input, out);
            if let Err(error) = result {
                result = self.mind(error, part);
                if result.is_ok() && next.is_none() {
                    // A block that is open takes it, and goes on to its :catch or :finally.
                    next = self.rest_of(part);
                }
            }
            if self.waits() && self.cannot_wait() {
                result = Err(Self::NO_ANSWERS);
            }
            if self.ask && !self.waits() {
                self.buffer.mark_ends();
            }
            if self.ask && self.buffer.revision() == before.1 {
                // The whole line is one change there, and this one has no part in it.
                self.buffer.unnoted |= quiet.0;
                self.buffer.locked |= quiet.1;
                self.buffer.noted = quiet.2;
            }
            chained |= next.is_some();
            if let Some(earlier) = earlier.filter(|_| chained) {
                // Measured: only at the end is it said how many lines a join took away.
                if !bare(part.trim_ascii_start()).starts_with(b"j") {
                    self.tell_after(earlier, lines);
                    self.quiet |= next.is_none();
                } else if self.note.is_empty() {
                    self.note = earlier;
                }
            }
            self.forced = Default::default();
            if self.options.ex && !self.ask {
                // Only a screen has more to do for the place.
                if let Some((row, _)) = self.went.take() {
                    self.buffer.focus(row);
                }
            }
            if skipped {
                self.typed |= typed;
            } else if self.options.ex {
                let own = part.len() - next.map_or(0, |rest| rest.len() + 1);
                self.land(&part[..own], before, goal, typed, result.is_ok());
                self.landed = self.landed.or(landed);
            }
            result?;
            if self.quit {
                break;
            }
            if self.ended {
                // A :finally has something to do before that.
                if !self.leave_blocks(Leave::End) {
                    break;
                }
                self.ended = false;
            }
            if let Some((row, left)) = self.jump {
                if self.here.as_ref().map_or(0, |(_, at)| *at) != row {
                    break;
                }
                self.jump = None;
                next = Some(&line[line.len() - left..]);
            }
            if self.waits() {
                // A newline inside a command had a backslash.
                let rest = next.unwrap_or_default().split(|&b| b == b'\n');
                self.defer(&rest.collect::<Vec<_>>().join(&b"\\\n"[..]));
                break;
            }
            // Measured: on the screen the commands of a line are undone together.
            if next.is_some() && !self.in_global && !self.ask && self.buffer.finish() {
                self.toggle = false
            }
        }
        Ok(())
    }
    /// What is wrong with a line whose range is not there: first of all a command that does not
    /// exist, as measured.
    fn unheard(&mut self, error: &'static str, line: &[u8], rest: &[u8]) -> &'static str {
        let rest = rest.trim_ascii_start();
        let sign = rest.first().is_some_and(|b| b"()".contains(b));
        let known = || {
            let letters = rest
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count();
            let own = !rest.first().is_some_and(u8::is_ascii_alphabetic);
            let own = own || self.has_command(&rest[..letters]) > 0;
            own || more::command(&mut &rest[..]).is_some() || ex_command(&mut &rest[..]).is_ok()
        };
        if error != ADDRESS || !self.options.ex || !sign && known() {
            return error;
        }
        self.detail = line.trim_ascii_end().to_vec();
        UNKNOWN
    }
    pub(crate) fn plain_columns(&self) -> Columns {
        Columns {
            tabstop: self.stops(),
            list: false,
        }
    }
    /// The column on the screen that a command leaves the cursor in, if it does.
    fn goal_of(&self, part: &[u8]) -> Option<usize> {
        if self.flag("startofline") || !self.options.ex || !keeps_column(unmodified(part)) {
            return None;
        }
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        Some(
            self.plain_columns()
                .column(line, self.cursor.min(line.len())),
        )
    }
    /// Keep where a command of a line left the cursor, for the ones after it.
    fn land(
        &mut self,
        part: &[u8],
        (dot, revision, went): (usize, u64, Option<(usize, Option<usize>)>),
        goal: Option<usize>,
        typed: bool,
        done: bool,
    ) {
        if self.typed {
            return;
        }
        let changed = (dot, revision) != (self.buffer.dot, self.buffer.revision());
        let stays = || super::script::is_word(part) || !moves(unmodified(part));
        if !changed && (!done || stays()) {
            self.typed = typed;
            return;
        }
        self.moved = true;
        if self.went == went {
            self.went = None;
        }
        let here = Some((self.buffer.dot, self.buffer.revision()));
        if self.landed == here {
            // A command in this one, such as one in a function, has put the cursor there.
            return;
        }
        self.landed = here;
        self.cursor = match goal {
            Some(goal) => {
                let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
                self.plain_columns().at_column(line, goal)
            }
            None => self.first_text(),
        };
    }
    /// The column of the first text in the current line, or of its last blank.
    pub(crate) fn first_text(&self) -> usize {
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        let blanks = line.iter().take_while(|b| matches!(b, b' ' | b'\t'));
        blanks.count().min(line.len().saturating_sub(1))
    }
    fn single<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.detail.clear();
        self.quoted = false;
        let result = match self.redirect.is_some() && !self.keeping {
            true => {
                let mut tee = Tee(out, self.written.clone());
                let before = std::mem::take(&mut self.note);
                self.keeping = true;
                let result = self.single_with(line, next, input, &mut tee);
                self.keeping = false;
                self.keep_written(false);
                match self.note.is_empty() {
                    true => self.note = before,
                    false => self.keep_message(&self.note.clone().into_bytes()),
                }
                result
            }
            false => self.single_with(line, next, input, out),
        };
        let result = match result {
            Ok(()) if !self.keeping && std::mem::take(&mut self.unkept) => Err(UNKEPT),
            result => result,
        };
        if result == Err(UNKNOWN) && !std::mem::replace(&mut self.quoted, true) {
            // Measured: it names all of what was typed, with what is in front of the command.
            let whole = line.trim_ascii_end();
            if whole.ends_with(&self.detail) {
                self.detail = whole.to_vec();
            }
        }
        if result.is_err_and(names_command) {
            // Measured: these errors name the command, unless it is all that was typed. One of
            // :g has its own name.
            let typed = self.sources.is_empty() && self.caller.is_none() && !self.in_global;
            if self.detail.is_empty() && !typed {
                self.detail = line.to_vec();
            }
        }
        result
    }
    pub(crate) fn single_with<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let ex = self.options.ex;
        let mut s = line.trim_ascii_start();
        if ex {
            while let [b':' | b' ' | b'\t', rest @ ..] = s {
                s = rest;
            }
            if s.starts_with(b"\"") || s.is_empty() {
                // Measured: a comment that is a line of its own ends with that.
                let end = s.iter().position(|&b| b == b'\n');
                *next = end.map(|end| &s[end + 1..]);
                return Ok(());
            }
        }
        if ex {
            // The command is after lines that have nothing. An error names the blanks before it.
            let blanks = &line[..line.len() - s.len()];
            let row = blanks
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |at| at + 1);
            let line = &line[row..];
            if let Some(result) = self.scripted(line, next, input, out) {
                return result;
            }
            self.say_pending(out)?;
            self.lets_run(s, line)?;
        }
        // The numbers before some commands are not those of lines.
        let start = s;
        let counted = if ex { self.counted(&mut s)? } else { None };
        let mut folds = self.has_folds() && !self.in_global && counted.is_none();
        // Whether the range has two addresses.
        let mut two = false;
        let range = match counted {
            Some(range) => Some(range),
            None => {
                let dot = self.buffer.dot;
                let mut named = self.range(&mut s);
                if folds && more::goes_by_line(s) {
                    // Vim's help, fold-behavior: these take the lines as they are named.
                    folds = false;
                    (s, self.buffer.dot, self.as_named) = (start, dot, true);
                    named = self.range(&mut s);
                    self.as_named = false;
                }
                match named.map_err(|e| self.unheard(e, start, s))? {
                    Some(((low, high), _))
                        if low > high && self.unheard(ADDRESS, start, s) == UNKNOWN =>
                    {
                        return Err(UNKNOWN);
                    }
                    Some((range, both)) => {
                        two = both;
                        Some(self.turned(range, s.trim_ascii_start(), out)?)
                    }
                    None => None,
                }
            }
        };
        s = after_blanks(s);
        let dot = self.buffer.dot;
        let len = self.buffer.rows();
        // An end of the range that is in a closed fold takes all of it. This is the one place
        // where that is done: what follows gets the numbers of lines and does not look at folds.
        let named = range;
        let whole = match range.unwrap_or((dot, dot)) {
            range if folds && range.0 > 0 => self.whole_folds(range),
            range => range,
        };
        let range = if two { range.and(Some(whole)) } else { range };
        let (mut lo, mut hi) = range.unwrap_or((dot, dot));
        if s.is_empty() || ex && matches!(s[0], b'|' | b'"' | b'\n') {
            if let [b'|' | b'\n', rest @ ..] = s {
                *next = Some(rest);
            }
            if self.buffer.is_empty() && self.speaks_new() {
                // Measured: in Vim9 script that is no error.
                return Ok(());
            }
            if self.ask && range.is_some() {
                // On the screen the cursor goes there, and the line is there to see.
                self.buffer.dot = hi.min(len);
                return Ok(());
            }
            if ex {
                // Measured: ex prints all of a range, and a bar alone this line.
                let least = len.min(1);
                if range.is_some() && dot > 0 {
                    self.buffer.mark(b'\'', dot, 0)?;
                }
                return self.print(lo.max(least), hi.max(least), b'p', out);
            }
            let n = range.map_or(self.after_dot(), |r| r.1);
            return self.print(n, n, b'p', out);
        }
        if ex && range.is_some() {
            if let Some(args) = super::script::called(s) {
                let rest = self.call_over(range, args, out)?;
                *next = self.after(rest)?;
                return Ok(());
            }
        }
        if ex && s.first().is_some_and(u8::is_ascii_uppercase) {
            let typed = &start[..start.len() - s.len()];
            let both = two || typed.iter().any(|b| b",;%".contains(b));
            self.addresses = named.map_or(0, |_| 1 + u8::from(both));
            if let Some(result) = self.run_own(s, (range, named), next, input, out) {
                return result;
            }
        }
        // ed has none of these, and its own commands start with the same letters.
        if let Some((what, bang)) = ex.then(|| more::command(&mut s)).flatten() {
            let modifier = what.modifier(s);
            if range.is_some() {
                what.allow_range(counted.is_some())?;
            }
            if modifier.is_none() {
                self.may(what.changes())?;
            }
            if let Some(modifier) = modifier {
                let split = {
                    use Modifier::{Beside, Paged, Placed};
                    matches!(modifier, Placed(_) | Beside | Paged)
                };
                if range.is_none() || !split {
                    let named = modifier.named(bang, range.map(|range| range.1));
                    return self.with_modifier(named, |editor| {
                        editor.modified(modifier, bang, s, next, input, out)
                    });
                }
            }
            let range = match folds && what.takes_folds() {
                true => range
                    .or(what.is_of_line().then_some((dot, dot)))
                    .and(Some(whole)),
                false => range,
            };
            if let more::More::EchoWindow = what {
                return self.echo_in_window(s, range.map(|range| range.1), next, out);
            }
            let end = ends::of_more(self, what, s);
            *next = end.next;
            let plain = end.plain();
            let args = plain.as_deref().unwrap_or(end.args);
            if what.only_tells() && self.silent() {
                return self.unseen(|editor, out| editor.more(what, bang, range, args, input, out));
            }
            return self.more(what, bang, range, args, input, out);
        }
        let exit_if_clean = ex && (s.starts_with(b"x") || s.starts_with(b"exi"));
        let (mut cmd, flag) = if ex {
            ex_command(&mut s).inspect_err(|_| self.detail = start.trim_ascii_end().to_vec())?
        } else {
            (take(&mut s)?, None)
        };
        if cmd == b'#' && !ex {
            return Ok(());
        }
        if cmd == b'V' && self.ask {
            // Measured: on the screen :visual is :edit.
            cmd = b'e'
        }
        // Only this one says where the lines start.
        let indents = ex && cmd == b'A';
        if indents {
            cmd = b'x';
        }
        if b"aicdxjmtrs&~<>uR".contains(&cmd) || cmd == b'!' && range.is_some() {
            self.modifiable()?;
        }
        if ex && range.is_some() && b"FIePRLSHKJV@T".contains(&cmd) {
            return Err(more::NO_RANGE);
        }
        if b"dys&~j><mtp#lnwWrx!gvaic".contains(&cmd) && (range.is_some() || cmd != b'!') {
            (lo, hi) = whole;
        }
        let range = match cmd {
            b'r' if folds => Some((lo, hi)),
            _ => range.and(Some((lo, hi))),
        };
        let mut plain = None;
        if ex {
            let end = ends::of_letter(self, cmd, s);
            *next = end.next;
            plain = end.plain();
            s = end.args;
        }
        let mut s = plain.as_deref().unwrap_or(s);
        if cmd == b'w' && s.starts_with(b"q") {
            cmd = b'X';
            s = &s[1..]
        }
        if exit_if_clean {
            cmd = if self.buffer.modified() { b'X' } else { b'q' }
        }
        if ex {
            if let Some(changes) = locks::changes(cmd, range.is_some()) {
                self.may(changes)?;
            }
        }
        // These act on the whole buffer or on none of it.
        if !ex && range.is_some() && b"!EHPQefhqu".contains(&cmd) {
            return Err("Unexpected address");
        }
        if ex && self.in_global && matches!(cmd, b'u' | b'R' | b'e' | b'@') {
            return Err("Invalid global command");
        }
        let force =
            ex && matches!(
                cmd,
                b'w' | b'X'
                    | b'q'
                    | b'e'
                    | b'V'
                    | b'j'
                    | b'g'
                    | b'I'
                    | b'N'
                    | b'F'
                    | b'T'
                    | b'L'
                    | b'K'
                    | b'x'
                    | b'a'
                    | b'i'
                    | b'c'
            ) && s.starts_with(b"!");
        if force {
            s = &s[1..]
        }
        if force && cmd == b'g' {
            cmd = b'v'
        }
        if ex && s.trim_ascii_start().starts_with(b"++") {
            let files = matches!(cmd, b'w' | b'X' | b'r' | b'e' | b'N' | b'L' | b'F');
            if files || exit_if_clean {
                s = s.trim_ascii_start();
                self.file_options(&mut s)?;
            }
        }
        if ex && cmd == b'w' && s.trim_ascii_start().starts_with(b">>") {
            cmd = b'W';
            s = &s.trim_ascii_start()[2..]
        }
        let mut reg = None;
        if ex && matches!(cmd, b'd' | b'y' | b'x' | b'p' | b'n' | b'l' | b'j' | b'c') {
            s = s.trim_ascii_start();
            let known = |b: &u8| match b {
                b'0'..=b'9' | b'%' | b':' | b'.' | b'/' => cmd == b'x',
                b => b.is_ascii_alphabetic() || matches!(b, b'_' | b'-'),
            };
            if matches!(cmd, b'd' | b'y' | b'x') {
                if s.first().is_some_and(known) {
                    reg = Some(take(&mut s)?);
                    s = s.trim_ascii_start();
                } else if s.starts_with(b"\"") {
                    // It is the unnamed register, or a comment, which comes to the same.
                    s = &[];
                }
            }
            if let Some(n) = number(&mut s)? {
                if n == 0 {
                    return Err(ADDRESS);
                }
                lo = hi;
                hi = lo.saturating_add(n.max(1 + usize::from(cmd == b'j')) - 1);
                hi = hi.min(len.max(lo));
            }
        }
        if ex && lo == 0 && len > 0 && b"dysjgv<>cklpn#z&~T".contains(&cmd) {
            // Where line 0 has no meaning it is line 1.
            lo = 1;
            hi = hi.max(1);
        }
        let mut print = None;
        match cmd {
            b'p' | b'l' | b'n' if !ex => {
                self.buffer.check(lo, hi)?;
                let how = ed_suffix(Some(cmd), s)?.unwrap_or(cmd);
                return self.print(lo, hi, how, out);
            }
            b'p' | b'l' | b'n' | b'#' => {
                let how = match (cmd, suffix(s)?) {
                    (_, None) | (b'l' | b'n' | b'#', Some(b'p')) => cmd,
                    (b'l', Some(b'#')) | (b'n' | b'#', Some(b'l')) => NUMBERED_LIST,
                    (_, Some(how)) => how,
                };
                self.jumped = true;
                return self.print(lo, hi, how, out);
            }
            b'=' => {
                print = self.print_suffix(s)?;
                let row = range.map_or(self.buffer.len(), |r| r.1);
                match self.silent() {
                    true => self.keep_message(row.to_string().as_bytes()),
                    false => writeln!(out, "{row}").map_err(|_| WRITE)?,
                }
            }
            b'a' | b'i' | b'c' => {
                let mut first = None;
                if ex {
                    s = s.trim_ascii_start();
                    first = s.strip_prefix(b"|").map(<[u8]>::to_vec);
                    if !matches!(s.first(), None | Some(b'|' | b'"')) {
                        return Err(self.blame(s, "Trailing characters"));
                    }
                } else {
                    if cmd == b'c' {
                        // Measured: ed looks at the lines first here.
                        self.buffer.check(lo, hi)?;
                    }
                    print = self.print_suffix(s)?;
                }
                let (at, remove) = match cmd {
                    // Measured: the empty line of an empty text goes when others come.
                    _ if ex && self.buffer.is_empty() => (0, 1),
                    b'c' => {
                        self.buffer.check(lo, hi)?;
                        (lo - 1, hi - lo + 1)
                    }
                    b'i' => (self.fold_start(hi).saturating_sub(1), 0),
                    _ => (hi, 0),
                };
                self.start_over();
                if !ex && remove > 0 {
                    // Measured: x can put back what c, j, and s took the place of.
                    self.buffer.yank(lo, hi, None, false);
                    self.pass(lo, hi);
                }
                let auto = ex && !self.options.script && (self.flag("autoindent") != force);
                let mut indent: Vec<u8> = if auto {
                    self.buffer
                        .line(hi)
                        .unwrap_or_default()
                        .iter()
                        .copied()
                        .take_while(|b| matches!(b, b' ' | b'\t'))
                        .collect()
                } else {
                    vec![]
                };
                let mut data = Vec::new();
                // What a person types goes into the text line by line, so that the copy has it.
                let typed = ex
                    && !self.options.script
                    && !self.ask
                    && !self.in_global
                    && self.sources.is_empty();
                let mut below = 0;
                loop {
                    let line = match first.take() {
                        None => read_line(input.text()),
                        first => Ok(first),
                    };
                    if let (Ok(Some(text)), None) = (&line, &input.list) {
                        self.keep_typed(text);
                    }
                    match line {
                        Ok(Some(mut text)) if text != b"." => {
                            if ex && self.flag("beautify") {
                                text.retain(|b| !b.is_ascii_control() || *b == b'\t');
                            }
                            if auto && !text.is_empty() {
                                text.splice(..0, indent.iter().copied());
                                indent = text
                                    .iter()
                                    .copied()
                                    .take_while(|b| matches!(b, b' ' | b'\t'))
                                    .collect();
                            }
                            let size = text.len() + 1;
                            data.push(Text::from(text));
                            if typed {
                                let remove = if below == 0 { remove } else { 0 };
                                self.buffer
                                    .replace(at + below, remove, std::mem::take(&mut data));
                                below += 1;
                                self.keep_line(size, out)?;
                            }
                        }
                        Ok(_) => break,
                        Err(err) => {
                            // POSIX ex Asynchronous Events requires keeping
                            // completed lines and discarding the partial line.
                            if crate::interrupted() && !data.is_empty() {
                                self.buffer.replace(at, remove, data);
                            }
                            return Err(err);
                        }
                    }
                }
                let empty = data.is_empty() && below == 0;
                if below == 0 && !(empty && self.buffer.is_empty()) {
                    self.buffer.replace(at, remove, data);
                }
                if ex && empty {
                    self.buffer.focus(at);
                } else if empty && remove == 0 {
                    self.buffer.dot = hi;
                }
            }
            b'd' | b'y' => {
                print = self.print_suffix(s)?.or(flag);
                self.buffer.check(lo, hi)?;
                self.end_visual();
                if cmd == b'd' && self.buffer.is_empty() {
                    // Measured: there is nothing to delete, and no register gets anything.
                    return Ok(());
                }
                if cmd == b'y' || self.options.ed_compat || ex {
                    self.buffer.yank(lo, hi, reg, ex && cmd == b'd');
                    if self.awaits("TextYankPost") {
                        let rows = lo..=hi;
                        let text: Vec<Text> = rows
                            .map(|row| Text::from(self.buffer.line(row).unwrap_or_default()))
                            .collect();
                        self.tell_yank(
                            cmd,
                            reg,
                            (&text, super::RegisterShape::Lines),
                            (false, false),
                        );
                    }
                }
                if cmd == b'd' {
                    self.jumped = true;
                    self.buffer.replace(lo - 1, hi - lo + 1, vec![])
                } else {
                    let into = reg.map(|r| format!(" into \"{}", char::from(r)));
                    self.note(hi - lo + 1, &format!("yanked{}", into.unwrap_or_default()));
                }
            }
            b'x' => {
                self.end_visual();
                let mut made = None;
                if let Some(expression) = s.strip_prefix(b"=") {
                    if hi > len {
                        return Err(ADDRESS);
                    }
                    // Measured: the line is the current one while the expression makes the
                    // text, and that goes below or above the line that is the current one then,
                    // in the file that is here now.
                    let above = hi == 0;
                    if len > 0 {
                        self.buffer.focus(hi.max(1));
                    }
                    made = Some(self.lines_made(expression, out)?);
                    s = b"";
                    self.modifiable()?;
                    self.buffer.lend();
                    hi = self.buffer.dot.clamp(1, self.buffer.rows()) - usize::from(above);
                }
                print = self.print_suffix(s)?;
                if made.is_none() && hi > len {
                    return Err(ADDRESS);
                }
                let named = hi;
                if force {
                    // pu! puts above the line.
                    hi = self.fold_start(hi).saturating_sub(1);
                }
                self.start_over();
                let data = match made {
                    Some(lines) => Ok(lines),
                    None => self.lines_of(reg.unwrap_or(b'"')),
                };
                if ex && data.is_err() && hi > 0 {
                    self.buffer.focus(hi);
                }
                let mut data = data.map_err(|error| self.blame(&[reg.unwrap_or(b'"')], error))?;
                if indents {
                    let like = self.buffer.line(named.max(1)).unwrap_or_default().to_vec();
                    data = self.indented_like(&data, &like);
                }
                let last = hi + data.len();
                if ex && named > 0 {
                    // Measured: undoing it goes to the line that it had.
                    self.buffer.place(named, self.cursor);
                }
                self.buffer.replace(hi, 0, data);
                // Its last character is the end.
                let end = self.buffer.line(last).unwrap_or_default();
                let wide = end.units().next_back().map_or(0, |unit| unit.width());
                self.buffer.span((hi + 1, 0), (last, end.len() - wide));
            }
            b'j' => {
                print = self.print_suffix(s)?;
                if lo == hi && (range.is_none() || ex) {
                    hi += 1
                }
                if ex && (hi > len || range.is_some_and(|(lo, hi)| lo == hi && two)) {
                    // Measured: there is nothing to join, and that is no failure.
                    self.buffer.focus(lo);
                    return Ok(());
                }
                self.buffer.check(lo, hi)?;
                self.start_over();
                if lo == hi {
                    return if let Some(how) = print {
                        self.print(dot, dot, how, out)
                    } else {
                        Ok(())
                    };
                }
                let (data, _) = self.joined(lo, hi, !ex || force);
                if !ex {
                    self.buffer.yank(lo, hi, None, false);
                }
                let data = vec![Text::from(data)];
                self.buffer.replace_at(lo - 1, hi - lo + 1, data, Some(&[]));
                // Only :g says how many lines went.
                self.quiet = !self.in_global;
            }
            b'k' => {
                self.buffer.check(if ex { lo } else { hi }, hi)?;
                if ex {
                    s = s.trim_ascii_start();
                }
                if !ex && s.first().is_none_or(u8::is_ascii_whitespace) {
                    return Err("Invalid command suffix");
                }
                let key = take(&mut s)?;
                let more = |key: u8| key.is_ascii_alphabetic() || b"'`[]<>\"".contains(&key);
                if !key.is_ascii_lowercase() && !(ex && more(key)) {
                    return Err(if ex {
                        NOT_A_MARK
                    } else {
                        "Invalid mark character"
                    });
                }
                let key = if key == b'`' { b'\'' } else { key };
                print = self.print_suffix(s)?;
                self.forget_far_marks(|other| other == key);
                self.buffer.mark(key, hi, 0)?;
            }
            b'm' | b't' => {
                self.buffer.check(lo, hi)?;
                if (self.ask || !ex) && s.trim_ascii().is_empty() {
                    return Err(ADDRESS);
                }
                let dest = match ex {
                    true => self.address(&mut s)?,
                    false => self.addresses(&mut s)?.map(|(_, last)| last),
                };
                let mut dest = dest.unwrap_or(dot);
                if cmd == b'm' && (lo..hi).contains(&dest) {
                    return Err("Invalid destination");
                }
                print = self.print_suffix(s)?;
                if ex && cmd == b'm' && (dest + 1 == lo || dest == hi) {
                    // Measured: the lines are there already, and that is no change.
                    self.buffer.focus(hi);
                    if self.ask {
                        self.cursor = self.first_text();
                        self.moved = true;
                    }
                } else if cmd == b'm' {
                    if dest >= hi {
                        dest -= hi - lo + 1
                    }
                    if !ex {
                        self.pass(lo, hi);
                    }
                    if !ex && dest + 1 == lo {
                        // Measured: this counts as a change, but there is nothing to undo.
                        self.start_over();
                        self.buffer.alter();
                        self.buffer.dot = hi;
                        self.cursor = self.first_text();
                    } else {
                        self.buffer.relocate(lo - 1, hi - lo + 1, dest);
                    }
                    self.note(hi - lo + 1, "moved");
                } else {
                    let block = self.buffer.lines.range(lo - 1..hi);
                    let block = block.map(|l| l.text.clone()).collect();
                    self.buffer.replace(dest, 0, block)
                }
            }
            b'u' | b'R' => {
                print = self.print_suffix(s)?;
                // GNU ed and compatible ex toggle a change on consecutive u.
                // The engine's undo and redo operations remain independent.
                // The screen has the whole history.
                let ex = ex && !self.ask;
                // With undolevels=0 the engine's undo turns around by itself.
                let own = self.buffer.levels == Some(0);
                // Measured: in ex redo goes on in the direction of the last undo.
                if self.in_global {
                    // Only ed. Measured: what is undone is all that g did, and the lines that
                    // it has not reached get no turn.
                    self.side = Some(self.buffer.flip(self.side.take(), self.started)?);
                    self.cut = true;
                } else if ex && cmd == b'R' && self.toggle && !own {
                    self.undone(true)?;
                } else if cmd == b'R' || (self.options.ed_compat || ex) && self.toggle && !own {
                    self.undone(false)?;
                    self.toggle = false;
                } else {
                    self.undone(true)?;
                    self.toggle = true;
                }
            }
            b's' => {
                print = self.substitute(lo, hi, s, input, out)?;
                if !ex && self.in_global && repeats(s) {
                    // Measured: in the list of g the line is printed after it, once more if
                    // the substitution prints it.
                    if let Some(how) = print.replace(b'p') {
                        self.print(self.buffer.dot, self.buffer.dot, how, out)?;
                    }
                }
            }
            b'&' if ex => print = self.substitute(lo, hi, s, input, out)?,
            // The last substitution, with the last pattern of any command.
            b'~' if ex => print = self.substitute(lo, hi, &[b"r", s].concat(), input, out)?,
            b'V' | b'O' if ex && !self.options.script && !self.in_global => {
                let mut s = trimmed(s);
                if cmd == b'V' && !s.is_empty() {
                    // Measured: with a file, :visual goes there, and then to the screen.
                    let first = first_command(&mut s)?;
                    if range.is_some_and(|range| range != (1, len)) {
                        return Err(more::NO_RANGE);
                    }
                    self.file_command(b'e', None, s, force, out)?;
                    self.buffer.focus(1);
                    self.visual = true;
                    return self.run_first(first, input, out);
                }
                if !s.is_empty() {
                    return Err("Invalid visual command");
                }
                self.buffer.dot = hi;
                self.visual = true;
                self.open_mode = cmd == b'O';
            }
            b'V' if ex => return Err("visual requires a terminal"),
            b'O' if ex => return Err("open requires a terminal"),
            b'g' | b'v' | b'G' | b'V' => {
                if ex && self.in_global {
                    if range.is_some_and(|range| range != (1, len)) {
                        return Err("Cannot use a range with a global command inside another");
                    }
                    return self.global_here(cmd, s, input, out);
                }
                print = self.global(range.unwrap_or((1, len)), cmd, s, input, out)?
            }
            b'f' | b'r' | b'e' | b'E' | b'w' | b'W' | b'X' => {
                if !ex && !s.is_empty() && !s[0].is_ascii_whitespace() {
                    return Err("Unexpected command suffix");
                }
                let mut s = if ex { trimmed(s) } else { s.trim_ascii_start() };
                let first = match ex && cmd == b'e' {
                    true => first_command(&mut s)?,
                    false => None,
                };
                let write = |editor: &mut Self, out: &mut dyn Write| {
                    editor.file_command(cmd, range, s, force, out)
                };
                let written = match cmd {
                    b'X' => self.save_to_leave(false, out, write),
                    _ => write(self, out),
                };
                if std::mem::take(&mut self.declined) && (cmd != b'X' || !self.ask) {
                    // Measured: the commands after it on the line run all the same.
                    return Ok(());
                }
                written?;
                self.run_first(first, input, out)?;
                if cmd == b'X' {
                    // Measured: wq does not leave text that its file does not have, in ed
                    // and in ex.
                    self.leave_text(force, !self.buffer.modified(), out)?;
                }
            }
            b'!' => self.escape(range, s, out)?,
            b'F' if self.silent() && s.trim_ascii().is_empty() => {
                self.unseen(|editor, out| editor.show_args(out))?;
            }
            b'F' if ex && s.trim_ascii().is_empty() => self.show_args(out)?,
            b'N' | b'L' | b'F' if ex => {
                let mut s = trimmed(s);
                let first = first_command(&mut s)?;
                let count = range.map_or(1, |r| r.1);
                self.advance(cmd == b'L', force, count, s, out)?;
                self.run_first(first, input, out)?;
            }
            b'I' if ex => {
                self.go_to_folder(Reach::All, s, force, out)?;
            }
            b'P' if ex => {
                self.preserve()?;
                if self.ask {
                    writeln!(out, "File preserved").map_err(|_| WRITE)?;
                }
            }
            b'T' if ex => self.recover(&self.filename(trimmed(s))?, force)?,
            b'J' if ex => {
                let version = format!("Wonderland ex {}", self.options.version);
                match self.silent() {
                    true => self.keep_message(version.as_bytes()),
                    false => writeln!(out, "{version}").map_err(|_| WRITE)?,
                }
            }
            b'H' if ex => {
                self.unrestricted()?;
                self.warn_unsaved(out)?;
                self.expect_changes();
                out.flush().map_err(|_| WRITE)?;
                std::process::Command::new(OsStr::from_bytes(self.value("shell")))
                    .status()
                    .map_err(|_| "Cannot execute shell")?;
                // The screen comes back at once.
                (self.hushed, self.redrawn) = (true, true);
            }
            b'K' if ex => {
                self.unrestricted()?;
                if self.flag("autowrite") && self.buffer.modified() && !force {
                    self.file_command(b'w', None, b"", false, out)?;
                }
                if self.ask {
                    (self.stopping, self.redrawn) = (true, true);
                    return Ok(());
                }
                self.expect_changes();
                out.flush().map_err(|_| WRITE)?;
                bu_sys::process::kill(std::process::id() as i32, bu_sys::signal::SIGSTOP)
                    .map_err(|_| "Cannot suspend")?;
            }
            b'M' if ex => {
                if self.depth > 0 {
                    return Err("Recursive macro");
                }
                let text = self.macro_bytes(*s.trim_ascii().first().ok_or("Missing buffer")?)?;
                self.depth += 1;
                let mut list = text.as_slice();
                let result = self.run_list(&mut list, input, out);
                self.depth -= 1;
                result?;
            }
            b'<' | b'>' if ex => {
                let more = s.iter().take_while(|&&b| b == cmd).count();
                s = s[more..].trim_ascii();
                if let Some(n) = number(&mut s)? {
                    lo = hi;
                    hi = hi
                        .checked_add(n)
                        .and_then(|v| v.checked_sub(1))
                        .ok_or(ADDRESS)?;
                }
                print = suffix(s)?;
                hi = hi.min(len);
                self.end_visual();
                for _ in 0..=more {
                    self.jumped = true;
                    self.shift(lo, hi, cmd == b'>')?;
                }
                self.fruitless = !self.ask;
                let times = if more == 0 { "time" } else { "times" };
                let what = format!("{}ed {} {times}", char::from(cmd), more + 1);
                self.note(hi - lo + 1, &what);
                if self.ask && self.in_global && !self.note.is_empty() {
                    // Measured: :g says it for each of its lines.
                    writeln!(out, "{}", self.take_note()).map_err(|_| WRITE)?;
                }
                self.buffer.focus(hi);
                self.update_folds();
                self.show_line(hi);
            }
            4 if ex => {
                let rows = self.num("scroll").max(1);
                self.print(hi + 1, hi.saturating_add(rows).min(len), b'p', out)?;
            }
            b'P' => {
                print = self.print_suffix(s)?;
                self.prompt = !self.prompt
            }
            b'h' | b'H' => {
                print = self.print_suffix(s)?;
                if cmd == b'H' {
                    self.options.verbose = !self.options.verbose
                }
                if cmd == b'h' || self.options.verbose {
                    if let Some(err) = self.last_error {
                        writeln!(out, "{err}").map_err(|_| WRITE)?
                    }
                }
            }
            b'q' | b'Q' => {
                // GNU ed takes a print suffix on q and Q without printing a line.
                if ex && !s.trim_ascii().is_empty() {
                    return Err("Invalid command suffix");
                }
                let other = range.is_some_and(|(_, at)| at.max(1) != self.window.max(1));
                if ex && other && !self.elsewhere.is_empty() {
                    return self.close_numbered(range, force || cmd == b'Q', false, out);
                }
                if !ex {
                    self.print_suffix(s)?;
                }
                self.leave_text(force || cmd == b'Q', false, out)?;
            }
            b'S' if ex => self.set_options(Scope::Both, s, out)?,
            b'@' if ex => self.source(&self.filename(trimmed(s))?, false, input, out)?,
            b'z' if ex => self.window(range.map(|_| hi), s, out)?,
            b'z' => {
                if s.starts_with(b"0") {
                    return Err("Invalid command suffix");
                }
                let start = range.map_or(self.after_dot(), |r| r.1);
                if let Some(n) = number(&mut s)? {
                    self.options.window = Some(n)
                }
                // GNU ed's LINES and the suite terminal's 24 rows leave a prompt line.
                let rows = self.options.window.unwrap_or(23);
                let end = start.saturating_add(rows.saturating_sub(1)).min(len);
                // GNU ed rejects the scroll's first line before its suffix.
                if start == 0 || start > len {
                    return Err(ADDRESS);
                }
                let how = self.print_suffix(s)?.unwrap_or(b'p');
                self.print(start, end, how, out)?;
            }
            _ => {
                self.detail = line.trim_ascii().to_vec();
                return Err(UNKNOWN);
            }
        }
        if let Some(how) = print {
            let n = self.buffer.dot;
            self.print(n, n, how, out)?
        }
        Ok(())
    }
}
