//! The commands of Vim's script language: Vim's reference manual, eval.txt,
//! expression-commands. The values are in value.rs, the expressions in expression.rs, and the
//! functions in functions.rs and builtin.rs.
use super::{
    commands::trimmed,
    ends,
    expression::{after_blanks, is_name, Step, Target},
    functions::{
        defines, word_of, Lines, Made, Turn, ARGUMENT_REQUIRED, WHOLE, WRONG_ARGUMENT,
    },
    more, read_line, seen,
    value::{fits, List, Special, Value},
    Editor, Input, Result, WRITE,
};
use std::{cell::Cell, io::Write, rc::Rc};
use Value::{Number, Text};

pub(crate) const UNDEFINED: &str = "Undefined variable";
pub(crate) const BAD_EXPRESSION: &str = "Invalid expression";
/// The same in the text that eval() got.
pub(crate) const BAD_INNER: &str = "E15: Invalid expression";
/// These name the command as it stands there, with the blanks before it.
pub(crate) const NO_IF: &str = "E580: :endif without :if:";
pub(crate) const NO_FILE: &str = ":finish outside of a file";
pub(crate) const NO_IF_ELSE: &str = "E581: :else without :if:";
pub(crate) const MORE_ELSE: &str = "E583: Multiple :else:";
const NO_IF_ELSEIF: &str = "E582: :elseif without :if:";
const LATE_ELSEIF: &str = "E584: :elseif after :else:";
pub(crate) const NO_VARIABLE: &str = "No such variable";
pub(crate) const NO_OPTION: &str = "Unknown option in an expression";
pub(crate) const OPEN_IF: &str = "Missing :endif";
pub(crate) const LOCKED: &str = "Cannot change read-only variable";
pub(crate) const OPEN_WHILE: &str = "E170: Missing :endwhile";
pub(crate) const OPEN_FOR: &str = "E170: Missing :endfor";
pub(crate) const OPEN_TRY: &str = "E600: Missing :endtry";
const NO_WHILE: &str = "E588: :endwhile without :while:";
const NO_FOR: &str = "E588: :endfor without :for:";
const WHILE_FOR: &str = "E732: Using :endfor with :while:";
const FOR_WHILE: &str = "E733: Using :endwhile with :for:";
const NO_LOOP_BREAK: &str = "E587: :break without :while or :for:";
const NO_LOOP_CONTINUE: &str = "E586: :continue without :while or :for:";
const NO_TRY_CATCH: &str = "E603: :catch without :try:";
const NO_TRY_FINALLY: &str = "E606: :finally without :try:";
const NO_TRY: &str = "E602: :endtry without :try:";
const LATE_CATCH: &str = "E604: :catch after :finally:";
const MORE_FINALLY: &str = "E607: Multiple :finally:";
/// Those that say that a block is not there, or that its parts have another order.
const MISPLACED: &[&str] = &[
    NO_IF,
    NO_IF_ELSE,
    MORE_ELSE,
    NO_IF_ELSEIF,
    LATE_ELSEIF,
    NO_WHILE,
    NO_FOR,
    WHILE_FOR,
    FOR_WHILE,
    NO_TRY_CATCH,
    NO_TRY_FINALLY,
    NO_TRY,
    LATE_CATCH,
    MORE_FINALLY,
    OPEN_IF,
    OPEN_WHILE,
    OPEN_FOR,
    OPEN_TRY,
];
const NO_FUNCTION: &str = "E193: :endfunction not inside a function";
const NO_RETURN: &str = "E133: :return not inside a function";
const NO_IN: &str = "E690: Missing \"in\" after :for";
const NO_ITEMS: &str = "E1098: String, List or Blob required";
const LIST_WANTED: &str = "E714: List required";
const MORE_NAMES: &str = "E688: More targets than List items";
const FEWER_NAMES: &str = "E687: Less targets than List items";
const WRONG_SIGN: &str = "E734: Wrong variable type for %s";
const VARIABLE_THERE: &str = "E995: Cannot modify existing variable";
const TWO_RESTS: &str = "E452: Double ; in list of variables";
const TEXT_WANTED: &str = "E928: String required";
const NO_SUCH_OPTION: &str = "E355: Unknown option:";
const NOT_LOCKABLE: &str = "E940: Cannot lock or unlock variable %s";
const TRAILING: &str = "E488: Trailing characters:";
const NO_MARKER: &str = "E172: Missing marker";
const SMALL_MARKER: &str = "E221: Marker cannot start with lower case letter";
const NO_ANSWERS: &str = "A command that asks for each change is not here in a function or a loop";
/// The error is an exception that nothing has caught yet, which `thrown` has.
pub(crate) const THROWN: &str = "Exception not caught";
/// The text of the error is all in the detail.
pub const SAID: &str = "An error of :echoerr";
/// The version of Vim that has what scripts can ask for here, and its last patch.
pub(crate) const VERSION: i64 = 901;
pub(crate) const PATCH: i64 = 1230;

/// An exception: Vim's reference manual, exception-handling.
#[derive(Clone, Debug)]
pub(crate) struct Thrown {
    pub text: Vec<u8>,
    /// Where it comes from, as v:throwpoint says it.
    pub place: Vec<u8>,
    /// The same place as errors on the screen name it, without the line.
    pub chain: Vec<u8>,
    /// The error of a command that it was made from.
    pub error: Option<&'static str>,
    /// Whether the command that led to it is not known yet.
    pub open: bool,
}

/// What a step of v:throwpoint is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Line,
    File,
    Function,
}

/// Why commands do not go on with the next one.
#[derive(Clone, Debug)]
pub(crate) enum Leave {
    Throw(Thrown),
    /// :return and :finish.
    End,
    Break,
    Continue,
}

/// Where a loop goes back to: a line by its place among those that run, and how much of its end
/// is left there.
type Start = (usize, usize);

/// What the parts of a block do that is open.
#[derive(Clone, Debug)]
enum Kind {
    If,
    While {
        start: Start,
        again: bool,
    },
    For {
        body: Start,
        again: bool,
        names: Rc<Names>,
        items: Rc<List>,
        at: Rc<Cell<Option<usize>>>,
    },
    Try {
        stage: Stage,
        /// What waits for the commands after :finally.
        waits: Option<Leave>,
        /// What :return gives back if that is what waits. Another way out forgets it.
        returns: Option<Value>,
        /// The exception that an outer :catch has.
        before: Option<Thrown>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Body,
    Catch,
    Finally,
}

/// A block that is open: which part of it runs.
#[derive(Clone, Debug)]
pub(crate) struct Branch {
    /// Whether the lines that come now run.
    runs: bool,
    /// Whether no other part can run any more.
    done: bool,
    /// Whether the :else was there.
    last: bool,
    /// Whether the block itself is where commands run.
    live: bool,
    kind: Kind,
}
impl PartialEq for Branch {
    fn eq(&self, other: &Self) -> bool {
        (self.runs, self.done, self.last) == (other.runs, other.done, other.last)
    }
}
impl Branch {
    fn new(runs: bool, kind: Kind) -> Self {
        Self {
            runs,
            done: true,
            last: false,
            live: runs,
            kind,
        }
    }
    /// The error of a block without its end.
    pub fn missing(&self) -> &'static str {
        match self.kind {
            Kind::If => OPEN_IF,
            Kind::While { .. } => OPEN_WHILE,
            Kind::For { .. } => OPEN_FOR,
            Kind::Try { .. } => OPEN_TRY,
        }
    }
    fn is_loop(&self) -> bool {
        matches!(self.kind, Kind::While { .. } | Kind::For { .. })
    }
}

/// What :let and :for give values to.
#[derive(Debug)]
struct Names {
    all: Vec<Place>,
    /// Whether they take the items of a list, one each.
    many: bool,
    /// Whether the last one takes all that is left.
    rest: bool,
}
#[derive(Debug)]
enum Place {
    Variable(Target),
    /// The letter of its scope with a colon, or nothing, and its name.
    Option(Vec<u8>, Vec<u8>),
    Register(u8),
    Environment(Vec<u8>),
}
impl Place {
    fn target(&self) -> Option<&Target> {
        match self {
            Place::Variable(target) => Some(target),
            _ => None,
        }
    }
    /// Whether both are one variable.
    fn is_same(&self, other: &Self) -> bool {
        let (a, b) = (self.target(), other.target());
        a.zip(b)
            .is_some_and(|(a, b)| a.plain_name() == b.plain_name())
    }
    /// Whether another one that gets its value before can be what this one is in, so that
    /// nothing is known about this one yet.
    fn follows(&self, other: &Self) -> bool {
        let Some((own, other)) = self.target().zip(other.target()) else {
            return false;
        };
        if own.plain_name() != other.plain_name() {
            // Two variables can have the same list.
            return own.steps.len() > 1 && !other.steps.is_empty();
        }
        let key = |step: &Step| match step {
            Step::Item(key) => key.text().ok().filter(|key| !key.starts_with(b"-")),
            Step::Items(..) => None,
        };
        let differ = |(a, b): (&Step, &Step)| key(a).zip(key(b)).is_some_and(|(a, b)| a != b);
        own.steps.len() > other.steps.len() && !own.steps.iter().zip(&other.steps).any(differ)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Word {
    If,
    ElseIf,
    Else,
    EndIf,
    While,
    EndWhile,
    For,
    EndFor,
    Break,
    Continue,
    Try,
    Catch,
    Finally,
    EndTry,
    Throw,
    Finish,
    Return,
    Function,
    EndFunction,
    DeleteFunction,
    Let,
    Constant,
    Unlet,
    Lock,
    Unlock,
    Echo,
    EchoOn,
    EchoMessage,
    EchoWindow,
    EchoError,
    EchoLook,
    Execute,
    Evaluate,
    Call,
    Defer,
    ScriptNames,
}

/// The commands, with how short their names can be. The shortest names that two of them share
/// are those of the first.
const WORDS: &[(&[u8], usize, Word)] = &[
    (b"if", 2, Word::If),
    (b"elseif", 5, Word::ElseIf),
    (b"else", 2, Word::Else),
    (b"endif", 2, Word::EndIf),
    (b"while", 2, Word::While),
    (b"endwhile", 4, Word::EndWhile),
    (b"for", 3, Word::For),
    (b"endfor", 5, Word::EndFor),
    (b"break", 4, Word::Break),
    (b"continue", 3, Word::Continue),
    (b"try", 3, Word::Try),
    (b"catch", 3, Word::Catch),
    (b"finally", 4, Word::Finally),
    (b"endtry", 4, Word::EndTry),
    (b"throw", 2, Word::Throw),
    (b"finish", 4, Word::Finish),
    (b"return", 4, Word::Return),
    (b"function", 2, Word::Function),
    (b"endfunction", 4, Word::EndFunction),
    (b"delfunction", 4, Word::DeleteFunction),
    (b"let", 3, Word::Let),
    (b"const", 4, Word::Constant),
    (b"unlet", 3, Word::Unlet),
    (b"lockvar", 5, Word::Lock),
    (b"unlockvar", 4, Word::Unlock),
    (b"echo", 2, Word::Echo),
    (b"echon", 5, Word::EchoOn),
    (b"echomsg", 5, Word::EchoMessage),
    (b"echoerr", 5, Word::EchoError),
    (b"echowindow", 5, Word::EchoWindow),
    (b"echohl", 5, Word::EchoLook),
    (b"execute", 3, Word::Execute),
    (b"eval", 2, Word::Evaluate),
    (b"call", 3, Word::Call),
    (b"defer", 4, Word::Defer),
    (b"scriptnames", 3, Word::ScriptNames),
];
impl Word {
    /// Whether nothing works without an argument.
    fn needs(self) -> bool {
        use Word::*;
        let words = [Throw, DeleteFunction, Unlet, Lock, Unlock, Call, Defer];
        words.contains(&self)
    }
    fn of(word: &[u8]) -> Option<Self> {
        let first = word.first()?;
        let fits = |(name, least, _): &&(&[u8], usize, Word)| {
            name[0] == *first && word.len() >= *least && name.starts_with(word)
        };
        WORDS.iter().find(fits).map(|(.., word)| *word)
    }
}
#[cfg(test)]
pub(crate) fn table() -> impl Iterator<Item = (&'static str, Word)> {
    let name = |name| std::str::from_utf8(name).unwrap_or_default();
    WORDS.iter().map(move |&(word, _, kind)| (name(word), kind))
}
/// Whether a line starts with a command that is only for scripts.
pub(crate) fn is_word(line: &[u8]) -> bool {
    Word::of(word_of(line).0).is_some()
}
/// The whole name of a command, for an exception.
pub(crate) fn full_name(line: &[u8]) -> Vec<u8> {
    let start = line;
    let line = super::unmodified(line);
    if line.is_empty() {
        // Measured: a modifier alone is a command.
        let name = more::name_of(word_of(start).0);
        return name.map_or(Vec::new(), |name| name.as_bytes().to_vec());
    }
    let command = super::commands::after_address(line);
    let ends = |rest: &[u8]| matches!(rest.trim_ascii_start(), [] | [b'|', ..]);
    if command.is_some_and(|rest| rest.len() < line.len() && ends(rest)) {
        // Measured: a line without a command is the one that goes there and prints it.
        return b"print".to_vec();
    }
    let line = command.unwrap_or(line);
    let (word, _) = word_of(line);
    if let Some(known) = Word::of(word) {
        let found = WORDS.iter().find(|(.., word)| *word == known);
        return found.map_or(Vec::new(), |(name, ..)| name.to_vec());
    }
    if let (b"", [sign, ..]) = (word, line) {
        // One that is a sign is its own name.
        let named = sign.is_ascii_punctuation() && !b"\"|*".contains(sign);
        return if named { vec![*sign] } else { Vec::new() };
    }
    if word == b"k" {
        return word.to_vec();
    }
    let more = more::name_of(word).or_else(|| super::commands::name_of(word));
    more.or_else(|| super::maps::name_of(word))
        .map_or(Vec::new(), |name| name.as_bytes().to_vec())
}

impl Editor {
    /// Whether the lines that come now are in a part of a block that does not run.
    pub(crate) fn skips(&self) -> bool {
        self.branches.last().is_some_and(|branch| !branch.runs)
    }
    fn begin(&mut self, runs: bool, kind: Kind) {
        self.branches.push(Branch::new(runs, kind));
    }
    /// Where the rest of a line is, for a loop that comes back to it.
    fn start(&self, rest: &[u8]) -> Start {
        let line = self.here.as_ref().map_or(0, |(_, line)| *line);
        (line, rest.len())
    }

    /// Run a command of the script language, or read over any command in a part of a block that
    /// does not run. None if the command is another one.
    pub(crate) fn scripted<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Option<Result<()>> {
        if let Some(result) = self.scripted_new(line, next, input, out) {
            return Some(result);
        }
        let is_blank = |b: &&u8| matches!(b, b':' | b' ' | b'\t');
        let whole = line;
        let line = &line[line.iter().take_while(is_blank).count()..];
        let (name, args) = word_of(line);
        let word = Word::of(name);
        // The blanks before a command are named with it.
        let whole = whole.strip_suffix(b"\n").unwrap_or(whole);
        if self.skips() {
            // A block opens and ends behind modifiers too, as in "silent! if".
            let inside = match word {
                None => ends::inner(line).filter(|inside| inside.len() < line.len()),
                Some(_) => None,
            };
            let (line, word, args) = match inside {
                Some(inside) => {
                    let (name, args) = word_of(inside);
                    (inside, Word::of(name), args)
                }
                None => (line, word, args),
            };
            let result = self.skip(word, line, args, next, input, out);
            return Some(match result {
                // Measured: nothing is wrong with the end of a block while an exception goes
                // over the lines.
                Err(error) if MISPLACED.contains(&error) && self.throws() => Ok(()),
                Err(error) => Err(self.placed(error, whole)),
                Ok(()) => Ok(()),
            });
        }
        let word = word?;
        if word.needs() && after_blanks(args).is_empty() {
            self.detail = whole.to_vec();
            return Some(Err(ARGUMENT_REQUIRED));
        }
        let result = self.run_word(word, line, args, next, input, out);
        Some(match result {
            Ok(()) => Ok(()),
            Err(TRAILING_PART) => {
                // The command can have nothing after it, and is named too.
                let mut text = std::mem::take(&mut self.detail);
                text.extend([b": ", up_to_bar(whole)].concat());
                self.detail = text;
                Err(TRAILING)
            }
            Err(error) => Err(self.placed(error, whole)),
        })
    }
    /// Whether an exception waits for a :catch or a :finally now.
    fn throws(&self) -> bool {
        self.branches.iter().any(|branch| {
            let waits = |waits: &Option<Leave>| matches!(waits, Some(Leave::Throw(_)));
            branch.live && matches!(&branch.kind, Kind::Try { waits: how, .. } if waits(how))
        })
    }
    /// Name the command that an error is about, if that one names it.
    fn placed(&mut self, error: &'static str, whole: &[u8]) -> &'static str {
        let named = error.ends_with(':') && MISPLACED.contains(&error);
        if named || matches!(error, NO_LOOP_BREAK | NO_LOOP_CONTINUE) {
            // Measured: a command that can have a bar in it is there with all that follows.
            let all = matches!(
                error,
                NO_IF_ELSEIF | LATE_ELSEIF | NO_TRY_CATCH | LATE_CATCH
            );
            self.detail = if all { whole } else { up_to_bar(whole) }.to_vec();
        }
        error
    }
    /// What comes after a command that has no arguments.
    fn alone<'a>(&mut self, args: &'a [u8]) -> Result<Option<&'a [u8]>> {
        self.after(args).map_err(|_| {
            self.detail = up_to_bar(after_blanks(args)).to_vec();
            TRAILING_PART
        })
    }
    /// Read over a command. Blocks open and end all the same.
    fn skip<'a>(
        &mut self,
        word: Option<Word>,
        line: &'a [u8],
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let kind = match word {
            Some(Word::If) => Kind::If,
            Some(Word::While) => Kind::While {
                start: (0, 0),
                again: false,
            },
            Some(Word::For) => Kind::For {
                body: (0, 0),
                again: false,
                names: Rc::new(Names {
                    all: Vec::new(),
                    many: false,
                    rest: false,
                }),
                items: Rc::default(),
                at: Rc::default(),
            },
            Some(Word::Try) => Kind::Try {
                stage: Stage::Body,
                waits: None,
                returns: None,
                before: None,
            },
            Some(
                word @ (Word::ElseIf
                | Word::Else
                | Word::EndIf
                | Word::EndWhile
                | Word::EndFor
                | Word::Catch
                | Word::Finally
                | Word::EndTry),
            ) => return self.run_word(word, line, args, next, input, out),
            Some(Word::Function) if defines(args) => {
                let mut lines = self.following(input);
                let mut depth = 1;
                while depth > 0 {
                    let Some((_, line)) = lines() else { break };
                    let (word, tail) = word_of(&line);
                    match Word::of(word) {
                        Some(Word::EndFunction) => depth -= 1,
                        Some(Word::Function) if defines(tail) => depth += 1,
                        _ => {}
                    }
                }
                return Ok(());
            }
            Some(Word::Let | Word::Constant) if args.contains(&b'<') => {
                if let Some(at) = heredoc(args) {
                    let (marker, _, trims) = marker_of(&args[at..])?;
                    let mut lines = self.following(input);
                    while lines().is_some_and(|(_, line)| !ends_there(&line, &marker, trims)) {}
                    return Ok(());
                }
                *next = self.next_after(line, args, word);
                return Ok(());
            }
            _ => {
                *next = self.next_after(line, args, word);
                return Ok(());
            }
        };
        *next = self.next_after(line, args, word);
        self.begin(false, kind);
        Ok(())
    }
    /// What comes after a command that does not run.
    fn next_after<'a>(
        &mut self,
        line: &'a [u8],
        args: &'a [u8],
        word: Option<Word>,
    ) -> Option<&'a [u8]> {
        let end = match word {
            Some(Word::Unlet) => return ends::of_unlet(self, args).next,
            Some(
                Word::Finish
                | Word::Try
                | Word::Break
                | Word::Continue
                | Word::EchoLook
                | Word::Function
                | Word::Lock
                | Word::Unlock
                | Word::DeleteFunction,
            ) => return ends::of_word(self, args).next,
            None => {
                // The word can have an address or a modifier in front of it.
                let inner = ends::inner(line)?;
                let (name, args) = word_of(inner);
                return match Word::of(name) {
                    word @ Some(_) if inner.len() < line.len() => {
                        self.next_after(inner, args, word)
                    }
                    _ => self.next_over(line),
                };
            }
            // The others have expressions, in which a bar can be a part of a text.
            Some(word) => {
                let mut rest = after_blanks(args);
                if let Word::Let | Word::Constant | Word::For = word {
                    let sign = match word {
                        Word::For => rest.windows(4).position(|w| w == b" in ").map(|at| at + 4),
                        _ => rest.iter().position(|&b| b == b'=').map(|at| at + 1),
                    };
                    rest = sign.map_or(rest, |at| &rest[at..]);
                }
                loop {
                    rest = after_blanks(rest);
                    match rest {
                        [] | [b'|' | b'\n', ..] => break,
                        _ => match self.evaluate(rest, true, &mut std::io::sink()) {
                            Ok((_, tail)) if tail.len() < rest.len() => rest = tail,
                            // A comment.
                            _ if rest.starts_with(b"\"") => return None,
                            _ => return self.next_over(line),
                        },
                    }
                }
                (!rest.is_empty()).then(|| line.len() - rest.len())
            }
        };
        end.map(|at| &line[at + 1..])
    }
    /// The lines after the one that runs, each with its number from there.
    pub(crate) fn following<'x, 'i>(
        &self,
        input: &'x mut Input<'i>,
    ) -> impl FnMut() -> Option<(usize, Vec<u8>)> + use<'x, 'i> {
        let here = self.here.clone();
        let mut count = 0;
        move || {
            let line = read_line(input.text()).ok().flatten()?;
            count += 1;
            let row = here.as_ref().and_then(|(lines, at)| {
                Some(lines.get(at + count)?.0.saturating_sub(lines.get(*at)?.0))
            });
            Some((row.unwrap_or(count), line))
        }
    }

    fn run_word<'a>(
        &mut self,
        word: Word,
        line: &'a [u8],
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.may(word.changes())?;
        match word {
            Word::If => {
                // Whatever is wrong with the condition, no part of this one runs.
                self.begin(false, Kind::If);
                let yes = self.last_value(args, next, out)?.is_true()?;
                if let Some(branch) = self.branches.last_mut() {
                    (branch.runs, branch.done, branch.live) = (yes, yes, true);
                }
            }
            Word::ElseIf | Word::Else => return self.other_branch(word, args, next, out),
            Word::EndIf => {
                let rest = self.alone(args);
                if let (Err(_), Some(branch)) = (&rest, self.branches.last_mut()) {
                    // Measured: the block stays open and nothing more of it runs.
                    branch.runs = false;
                }
                *next = rest?;
                match self.branches.last() {
                    Some(Branch { kind: Kind::If, .. }) => drop(self.branches.pop()),
                    Some(branch) if !self.branches.iter().any(|b| matches!(b.kind, Kind::If)) => {
                        let _ = branch;
                        return Err(NO_IF);
                    }
                    Some(branch) => return Err(branch.missing()),
                    None => return Err(NO_IF),
                }
            }
            Word::While => {
                let start = self.start(line);
                self.begin(
                    false,
                    Kind::While {
                        start,
                        again: false,
                    },
                );
                let yes = self.last_value(args, next, out)?.is_true()?;
                if let Some(branch) = self.branches.last_mut() {
                    (branch.runs, branch.live) = (yes, true);
                    branch.kind = Kind::While { start, again: yes };
                }
            }
            Word::For => return self.begin_for(args, next, out),
            Word::EndWhile | Word::EndFor => return self.end_loop(word, args, next),
            Word::Break | Word::Continue => {
                let inside = self
                    .branches
                    .iter()
                    .any(|branch| branch.live && branch.is_loop());
                *next = self.alone(args)?;
                let how = match word {
                    Word::Break if !inside => return Err(NO_LOOP_BREAK),
                    Word::Continue if !inside => return Err(NO_LOOP_CONTINUE),
                    Word::Break => Leave::Break,
                    _ => Leave::Continue,
                };
                self.leave_blocks(how);
            }
            Word::Try => {
                *next = self.alone(args)?;
                self.trying += 1;
                let before = self.caught.clone();
                self.begin(
                    true,
                    Kind::Try {
                        stage: Stage::Body,
                        waits: None,
                        returns: None,
                        before,
                    },
                );
            }
            Word::Catch => return self.catch(args, next),
            Word::Finally => {
                *next = self.alone(args)?;
                let Some(branch) = self.branches.last_mut() else {
                    return Err(NO_TRY_FINALLY);
                };
                let live = branch.live;
                let Kind::Try { stage, before, .. } = &mut branch.kind else {
                    return Err(branch.missing());
                };
                if *stage == Stage::Finally {
                    return Err(MORE_FINALLY);
                }
                *stage = Stage::Finally;
                branch.runs = live;
                if live {
                    // Measured: what was caught is over when :finally comes.
                    self.caught.clone_from(before);
                }
            }
            Word::EndTry => {
                *next = self.alone(args)?;
                let Some(Branch {
                    kind: Kind::Try { .. },
                    ..
                }) = self.branches.last()
                else {
                    let open = self.branches.last().map(Branch::missing);
                    return Err(open.unwrap_or(NO_TRY));
                };
                let branch = self.branches.pop();
                if let Some(Branch {
                    live: true,
                    kind:
                        Kind::Try {
                            waits,
                            returns,
                            before,
                            ..
                        },
                    ..
                }) = branch
                {
                    self.trying = self.trying.saturating_sub(1);
                    self.caught = before;
                    match waits {
                        None => {}
                        Some(Leave::Throw(thrown)) => {
                            self.thrown = Some(thrown);
                            return Err(THROWN);
                        }
                        Some(Leave::End) => (self.returned, self.ended) = (returns, true),
                        Some(how) => drop(self.leave_blocks(how)),
                    }
                }
            }
            Word::Throw => {
                let text = self.last_value(args, next, out)?.text()?;
                return Err(self.throw_text(text));
            }
            Word::Finish => {
                if self.sources.last().is_none_or(|source| source.function) {
                    return Err(NO_FILE);
                }
                *next = self.alone(args)?;
                self.ended = true;
            }
            Word::Return => {
                if self.frames.is_empty() {
                    return Err(NO_RETURN);
                }
                let value = match after_blanks(args) {
                    [] => Number(0),
                    [b'|' | b'\n', rest @ ..] => {
                        *next = Some(rest);
                        Number(0)
                    }
                    args => self.last_value(args, next, out)?,
                };
                self.returned = Some(value);
                self.ended = true;
            }
            Word::Function => {
                if !defines(args) {
                    return self.list_functions(args, out);
                }
                let lines = self.following(input);
                let rest = self.define_function(args, lines, out)?;
                if !rest.is_empty() {
                    return self.execute(&rest, input, out);
                }
            }
            Word::EndFunction => return Err(NO_FUNCTION),
            Word::DeleteFunction => {
                let end = args.iter().position(|&b| matches!(b, b'|' | b'\n'));
                *next = end.map(|at| &args[at + 1..]);
                return self.delete_function(&args[..end.unwrap_or(args.len())], out);
            }
            Word::Let | Word::Constant => {
                return self.assign(word == Word::Constant, args, next, input, out)
            }
            Word::Unlet => return self.forget_variables(args, next, out),
            Word::Lock | Word::Unlock => {
                return self.lock_variables(word == Word::Lock, args, next, out)
            }
            Word::Defer => {
                let rest = self.keep_call(args, out)?;
                *next = self.after(rest)?;
            }
            Word::ScriptNames => {
                *next = self.alone(args)?;
                let mut text = Vec::new();
                for (at, name) in self.scripts.iter().enumerate() {
                    text.extend(format!("{:3}: ", at + 1).bytes());
                    text.extend([name, &b"\n"[..]].concat());
                }
                if let Some(text) = text.strip_suffix(b"\n") {
                    return self.echo(text, false, out);
                }
            }
            Word::Echo | Word::EchoOn => {
                let mut values = Vec::new();
                let result = self.values_in(args, &mut values, next, out);
                let mut text = Vec::new();
                for (i, value) in values.iter().enumerate() {
                    text.extend(if i > 0 && word == Word::Echo {
                        &b" "[..]
                    } else {
                        b""
                    });
                    text.extend(value.echoed()?);
                }
                if result.is_ok() || !values.is_empty() {
                    // Measured: what comes before an error shows.
                    self.echo(&text, word == Word::EchoOn, out)?;
                }
                return result;
            }
            Word::EchoMessage => {
                let text = self.texts_joined(args, next, true, out)?;
                self.messages.push(text.clone());
                return self.echo(&text, false, out);
            }
            Word::EchoWindow => return self.echo_in_window(args, None, next, out),
            Word::EchoError if after_blanks(args).is_empty() => {}
            Word::EchoError => {
                let text = self.texts_joined(args, next, true, out)?;
                return Err(self.blame(&text, SAID));
            }
            Word::EchoLook => {
                let end = args.iter().position(|&b| matches!(b, b'|' | b'\n'));
                *next = end.map(|at| &args[at + 1..]);
                let name = args[..end.unwrap_or(args.len())].trim_ascii();
                let none = name.is_empty() || name.eq_ignore_ascii_case(b"none");
                self.echo_look = (!none).then(|| name.to_vec());
            }
            Word::Execute => {
                let text = self.texts_joined(args, next, false, out)?;
                return match split_function(&text) {
                    Some((first, mut rest)) => {
                        self.execute_text(first, &mut input.within(&mut rest), out)
                    }
                    None => self.execute_text(&text, input, out),
                };
            }
            Word::Evaluate => return self.last_value(args, next, out).map(drop),
            Word::Call => {
                let rest = match self.of_import(args) {
                    // Only here an import needs no s: in front of it.
                    Some(whole) => {
                        let left = self.call_over(None, &whole, out)?.len();
                        &args[args.len() - left..]
                    }
                    None => self.call_over(None, args, out)?,
                };
                *next = self.after(rest)?;
            }
        }
        Ok(())
    }

    /// Run commands that are the text of a script, each of which a line break can end.
    pub(crate) fn execute_text(
        &mut self,
        text: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let before = std::mem::replace(&mut self.executes, true);
        let result = self.apart(|editor| editor.execute(text, input, out));
        self.executes = before;
        result
    }
    /// Run commands whose blocks have nothing to do with those that are open here.
    pub(crate) fn apart(&mut self, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let branches = std::mem::take(&mut self.branches);
        let (here, trying) = (self.here.take(), self.trying);
        let result = run(self);
        let ends = self.ended || self.quit || self.waits();
        let open = self.branches.last().filter(|_| !ends).map(Branch::missing);
        self.branches = branches;
        (self.here, self.trying) = (here, trying);
        result.and(open.map_or(Ok(()), Err))
    }

    /// Leave the blocks that are open for some reason. Returns whether one of them has
    /// something to do before that, or ends it.
    pub(crate) fn leave_blocks(&mut self, how: Leave) -> bool {
        for branch in self.branches.iter_mut().rev().filter(|branch| branch.live) {
            branch.runs = false;
            match &mut branch.kind {
                Kind::While { again, .. } | Kind::For { again, .. }
                    if matches!(how, Leave::Break | Leave::Continue) =>
                {
                    *again = matches!(how, Leave::Continue);
                    return true;
                }
                Kind::Try {
                    stage,
                    waits,
                    returns,
                    ..
                } if *stage != Stage::Finally => {
                    // The value waits here too. Only the :endtry of this block gives it back.
                    *returns = self.returned.take();
                    *waits = Some(how);
                    return true;
                }
                Kind::Try { .. } => {
                    // What waited for the end of it is forgotten.
                    self.trying = self.trying.saturating_sub(1);
                }
                _ => {}
            }
            (branch.live, branch.done) = (false, true);
        }
        if let Leave::Throw(thrown) = how {
            self.thrown = Some(thrown);
        }
        false
    }
    /// Leave the loops that are open because of an error that nothing caught. Measured: the
    /// blocks around them end with them, and in a function without "abort" none do. Loops that
    /// a person typed go on to their end, and do not start again.
    pub(crate) fn leave_loops(&mut self, typed: bool) {
        let mut any = false;
        for branch in self.branches.iter_mut().filter(|branch| branch.live) {
            if let Kind::While { again, .. } | Kind::For { again, .. } = &mut branch.kind {
                *again &= !typed;
                any = true;
            }
        }
        if any && !typed {
            self.leave_blocks(Leave::End);
        }
    }
    /// What an error of a command does to the blocks that are open. Returns an error if none of
    /// them minds.
    pub(crate) fn mind(&mut self, error: &'static str, part: &[u8]) -> Result<()> {
        let error = match error {
            error if self.trying == 0 && error != THROWN => return Err(error),
            error => self.caught_error(error, &full_name(part)),
        };
        if error != THROWN {
            return Err(error);
        }
        let thrown = self.thrown.take();
        match thrown.is_some_and(|thrown| self.leave_blocks(Leave::Throw(thrown))) {
            true => Ok(()),
            false => Err(THROWN),
        }
    }
    /// Whether a loop, a :try, or a function goes on after the command that runs now.
    pub(crate) fn is_inside(&self) -> bool {
        let blocks = |branch: &Branch| !matches!(branch.kind, Kind::If);
        !self.frames.is_empty() || self.branches.iter().any(blocks)
    }
    /// Refuse what waits for answers where a loop or a function cannot wait for it.
    pub(crate) fn cannot_wait(&mut self) -> bool {
        if self.is_inside() && self.waits() {
            self.give_up_answers();
            return true;
        }
        false
    }
    pub(crate) const NO_ANSWERS: &'static str = NO_ANSWERS;

    fn catch<'a>(&mut self, args: &'a [u8], next: &mut Option<&'a [u8]>) -> Result<()> {
        let args = after_blanks(args);
        let mut pattern = &b""[..];
        match args {
            [] | [b'"', ..] => {}
            [b'|' | b'\n', rest @ ..] => *next = Some(rest),
            [delim, rest @ ..] => {
                let end = super::pattern::end(rest, *delim, true);
                pattern = &rest[..end.min(rest.len())];
                *next = self.after(rest.get(end + 1..).unwrap_or_default())?;
            }
        }
        let Some(branch) = self.branches.last() else {
            return Err(NO_TRY_CATCH);
        };
        let live = branch.live;
        let Kind::Try { stage, waits, .. } = &branch.kind else {
            return Err(branch.missing());
        };
        if *stage == Stage::Finally {
            return Err(LATE_CATCH);
        }
        let caught = match (stage, waits) {
            (Stage::Body, Some(Leave::Throw(thrown))) if live => Some(thrown.clone()),
            _ => None,
        };
        let caught = match caught {
            Some(thrown) if pattern.is_empty() => Some(thrown),
            Some(thrown) => match self.matches(&thrown.text, pattern, false) {
                Ok(found) => found.then_some(thrown),
                Err(_) => {
                    // Measured: this is thrown then, and no other :catch here takes it.
                    if let Some(Branch {
                        kind: Kind::Try { stage, .. },
                        ..
                    }) = self.branches.last_mut()
                    {
                        *stage = Stage::Catch;
                    }
                    return Err(self.blame(&args[1..], WRONG_ARGUMENT));
                }
            },
            _ => None,
        };
        if let Some(branch) = self.branches.last_mut() {
            branch.runs = caught.is_some();
            if let (Kind::Try { stage, waits, .. }, true) = (&mut branch.kind, caught.is_some()) {
                (*stage, *waits) = (Stage::Catch, None);
            }
        }
        if caught.is_some() {
            self.caught = caught;
        }
        Ok(())
    }

    fn other_branch<'a>(
        &mut self,
        word: Word,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (branch, asks) = (self.branches.last(), word == Word::ElseIf);
        let Some(Branch {
            done,
            last,
            live,
            kind: Kind::If,
            ..
        }) = branch
        else {
            if asks && after_blanks(args).is_empty() {
                return self.evaluate(b"", true, out).map(drop);
            }
            return Err(if asks { NO_IF_ELSEIF } else { NO_IF_ELSE });
        };
        if *last {
            return Err(if asks { LATE_ELSEIF } else { MORE_ELSE });
        }
        let turn = !done && *live;
        if let Some(branch) = self.branches.last_mut() {
            (branch.runs, branch.done, branch.last) = (false, true, !asks);
        }
        let yes = match (asks, turn) {
            (true, true) => self.last_value(args, next, out)?.is_true()?,
            (true, false) => {
                let rest = self.evaluate(args, true, out).map(|(_, rest)| rest);
                *next = rest.and_then(|rest| self.after(rest)).unwrap_or(None);
                false
            }
            (false, turn) => {
                *next = self.alone(args)?;
                turn
            }
        };
        if let Some(branch) = self.branches.last_mut() {
            (branch.runs, branch.done) = (yes, yes || !turn);
        }
        Ok(())
    }

    fn begin_for<'a>(
        &mut self,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let none = Names {
            all: Vec::new(),
            many: false,
            rest: false,
        };
        let kind = |body, again, names, items: Rc<List>| Kind::For {
            body,
            again,
            names,
            at: items.follow(),
            items,
        };
        self.begin(false, kind((0, 0), false, Rc::new(none), Rc::default()));
        let mut s = after_blanks(args);
        let names = self.names(&mut s, out)?;
        s = after_blanks(s);
        let s = s
            .strip_prefix(b"in")
            .filter(|s| !s.first().is_some_and(is_name));
        let value = self.last_value(s.ok_or(NO_IN)?, next, out)?;
        let items = match value {
            Value::List(list) => list,
            Text(text) => List::new(
                super::builtin::characters(&text)
                    .into_iter()
                    .map(Text)
                    .collect(),
            ),
            // Measured: what comes to a blob in the loop has no turn.
            Value::Blob(bytes) => {
                let bytes = bytes.items.borrow();
                List::new(bytes.iter().map(|&b| Number(b.into())).collect())
            }
            _ => return Err(NO_ITEMS),
        };
        let body = self.start(next.unwrap_or_default());
        if let Some(branch) = self.branches.last_mut() {
            branch.live = true;
            branch.kind = kind(body, true, Rc::new(names), items);
        }
        self.next_item()
    }
    /// Give the names of the innermost :for the next item, if there is one.
    fn next_item(&mut self) -> Result<()> {
        let Some(branch) = self.branches.last_mut() else {
            return Ok(());
        };
        let Kind::For {
            names,
            items,
            at,
            again,
            ..
        } = &mut branch.kind
        else {
            return Ok(());
        };
        let item = at
            .get()
            .and_then(|at| items.items.borrow().get(at).cloned());
        let more = at.get().map(|at| at + 1);
        at.set(more.filter(|&more| more < items.items.borrow().len()));
        *again = item.is_some();
        branch.runs = item.is_some();
        let names = names.clone();
        match item {
            Some(item) => self.give(&names, b"=", item, false),
            None => Ok(()),
        }
    }
    fn end_loop<'a>(
        &mut self,
        word: Word,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
    ) -> Result<()> {
        *next = self.alone(args)?;
        let any = self.branches.iter().any(Branch::is_loop);
        let Some(branch) = self.branches.last_mut().filter(|_| any) else {
            return Err(if word == Word::EndFor {
                NO_FOR
            } else {
                NO_WHILE
            });
        };
        let start = match (&branch.kind, word) {
            // Measured: the wrong end is the end all the same.
            (Kind::While { .. }, Word::EndFor) => {
                self.branches.pop();
                return Err(WHILE_FOR);
            }
            (Kind::For { .. }, Word::EndWhile) => {
                self.branches.pop();
                return Err(FOR_WHILE);
            }
            (Kind::While { start, again: true }, _) if branch.live => *start,
            (
                Kind::For {
                    body, again: true, ..
                },
                _,
            ) if branch.live => *body,
            (Kind::While { .. } | Kind::For { .. }, _) => {
                self.branches.pop();
                return Ok(());
            }
            _ => return Err(branch.missing()),
        };
        self.checkpoint()?;
        // A loop can be in one line.
        super::cycles::tidy();
        if word == Word::EndWhile {
            self.branches.pop();
        } else {
            if let Err(error) = self.next_item() {
                // The loop ends there, so that a :catch around it has its turn.
                self.branches.pop();
                return Err(error);
            }
            if self.skips() {
                self.branches.pop();
                return Ok(());
            }
        }
        // What comes after the loop is not next now.
        *next = None;
        self.jump = Some(start);
        Ok(())
    }

    /// Say something in a line of its own, or go on with the last one. It waits for :echon,
    /// until another command says something or nothing runs any more.
    pub(crate) fn echo(&mut self, text: &[u8], goes_on: bool, out: &mut dyn Write) -> Result<()> {
        if !goes_on {
            self.say_pending(out)?;
        }
        if self.ask && self.redirect.is_none() && !self.note.is_empty() {
            // What the command before it did comes first.
            let note = self.take_note().into_bytes();
            self.note_down(&note);
            out.write_all(&[&seen(&note)[..], b"\n"].concat())
                .map_err(|_| WRITE)?;
        }
        let look = self.echo_look.clone().unwrap_or_default();
        if let Some(line) = self.answered.take() {
            self.echo_marks.push((0, Vec::new()));
            self.echoing = Some(line);
        }
        if self.capturing && self.echoes_on.is_none() {
            self.echoes_on = Some(goes_on);
        }
        let whole = self.echoing.get_or_insert_default();
        self.echo_marks.push((whole.len(), look));
        whole.extend(text);
        Ok(())
    }
    /// Write what :echo said last.
    pub(crate) fn say_pending(&mut self, out: &mut dyn Write) -> Result<()> {
        self.told.set(0);
        let Some(mut text) = self.echoing.take() else {
            return Ok(());
        };
        if self.options.script && self.redirect.is_none() && !self.capturing {
            // Measured: with -s only a few commands write what they have to say.
            self.echo_marks.clear();
            return Ok(());
        }
        self.has_echoed = true;
        self.echoed = (seen(&text).into(), std::mem::take(&mut self.echo_marks));
        text.push(b'\n');
        let written = self.written.clone();
        if self.redirect.is_none() {
            return out.write_all(&seen(&text)).map_err(|_| WRITE);
        }
        self.keep_message(&text[..text.len() - 1]);
        if self.options.script && !self.capturing {
            return Ok(());
        }
        written
            .again(|| out.write_all(&seen(&text)))
            .map_err(|_| WRITE)
    }
    /// What comes after a command that failed.
    pub(crate) fn rest_of<'a>(&mut self, line: &'a [u8]) -> Option<&'a [u8]> {
        let blanks = line.iter().take_while(|b| matches!(b, b':' | b' ' | b'\t'));
        let line = &line[blanks.count()..];
        let (name, args) = word_of(line);
        self.next_after(line, args, Word::of(name))
    }
    /// The lines that :put puts for an expression.
    pub(crate) fn lines_made(
        &mut self,
        expression: &[u8],
        out: &mut dyn Write,
    ) -> Result<Vec<super::buffer::Text>> {
        // Vim's reference manual, :put: a bar and a quotation mark have a backslash there.
        let mut text = Vec::new();
        let mut rest = expression;
        while let Some((&b, tail)) = rest.split_first() {
            rest = tail;
            if b != b'\\' || !matches!(tail.first(), Some(b'|' | b'"')) {
                text.push(b);
            }
        }
        let value = self.whole_value(&text, out)?;
        // Measured: a newline ends a line of the text also in an item of a list.
        let texts = match value {
            Value::List(list) => list.items.borrow().iter().map(Value::laid).collect(),
            value => value.laid().map(|mut text| {
                text.pop_if(|b| *b == b'\n');
                vec![text]
            }),
        }?;
        if texts.is_empty() {
            // Measured: a list without items has an empty text.
            return Ok(vec![Vec::new().into()]);
        }
        let lines = texts.iter().flat_map(|text| text.split(|&b| b == b'\n'));
        Ok(lines.map(|line| line.to_vec().into()).collect())
    }
    /// Forget a question that a command asked.
    fn give_up_answers(&mut self) {
        (self.asking, self.picking) = (None, None);
    }
    /// The values of some expressions.
    fn values<'a>(
        &mut self,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<Vec<Value>> {
        let mut values = Vec::new();
        self.values_in(args, &mut values, next, out)
            .map(|()| values)
    }
    fn values_in<'a>(
        &mut self,
        args: &'a [u8],
        values: &mut Vec<Value>,
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut rest = after_blanks(args);
        // A quotation mark is no comment here.
        while !matches!(rest, [] | [b'|' | b'\n', ..]) {
            let (value, tail) = self.evaluate(rest, false, out)?;
            values.push(value);
            rest = after_blanks(tail);
        }
        *next = self.after(rest)?;
        Ok(())
    }
    /// The texts of some expressions, with a blank between them.
    pub(crate) fn texts_joined<'a>(
        &mut self,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        shows: bool,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let mut text = Vec::new();
        for (i, value) in self.values(args, next, out)?.iter().enumerate() {
            text.extend(if i > 0 { &b" "[..] } else { b"" });
            text.extend(match shows {
                true => value.echoed()?,
                false => value.text()?,
            });
            super::value::fits(text.len())?;
        }
        Ok(text)
    }
    /// The value of an expression that a command ends with, up to the bar in front of another.
    pub(crate) fn last_value<'a>(
        &mut self,
        s: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let (value, rest) = self.evaluate(s, false, out)?;
        *next = self.after(rest)?;
        Ok(value)
    }
    /// What comes after a bar where an expression ends, which is all that can be there.
    pub(crate) fn after<'a>(&mut self, rest: &'a [u8]) -> Result<Option<&'a [u8]>> {
        let blanks = rest.iter().take_while(|b| matches!(b, b' ' | b'\t'));
        match &rest[blanks.count()..] {
            [] | [b'"', ..] => Ok(None),
            [b'|' | b'\n', rest @ ..] => Ok(Some(rest)),
            rest => Err(self.blame(rest, "Trailing characters")),
        }
    }

    /// The names in front of the sign of :let, or in front of "in".
    fn names(&mut self, s: &mut &[u8], out: &mut dyn Write) -> Result<Names> {
        let Some(mut rest) = s.strip_prefix(b"[") else {
            return Ok(Names {
                all: vec![self.name_at(s, out)?],
                many: false,
                rest: false,
            });
        };
        let (mut all, mut takes_rest) = (Vec::new(), false);
        loop {
            rest = after_blanks(rest);
            let named = self.name_at(&mut rest, out);
            all.push(named.map_err(|error| match error {
                super::settings::INVALID => WRONG_ARGUMENT,
                error => error,
            })?);
            rest = after_blanks(rest);
            match rest {
                [b',', tail @ ..] if !takes_rest => rest = tail,
                [b';', tail @ ..] if !takes_rest => (rest, takes_rest) = (tail, true),
                [b';', ..] => return Err(TWO_RESTS),
                [b']', tail @ ..] => {
                    *s = tail;
                    return Ok(Names {
                        all,
                        many: true,
                        rest: takes_rest,
                    });
                }
                _ => return Err(self.blame(rest, WRONG_ARGUMENT)),
            }
        }
    }
    fn name_at(&mut self, s: &mut &[u8], out: &mut dyn Write) -> Result<Place> {
        Ok(match s {
            [b'&', rest @ ..] => {
                let scope = usize::from(matches!(rest, [b'g' | b'l', b':', ..])) * 2;
                let count = rest[scope..].iter().take_while(|b| is_name(b)).count();
                *s = &rest[scope + count..];
                if count == 0 {
                    return Err(self.blame(&[b"&", rest].concat(), "E112: Option name missing:"));
                }
                Place::Option(rest[..scope].to_vec(), rest[scope..scope + count].to_vec())
            }
            [b'@', register, rest @ ..] => {
                *s = rest;
                Place::Register(*register)
            }
            [b'$', rest @ ..] => {
                let count = rest.iter().take_while(|b| is_name(b)).count();
                *s = &rest[count..];
                Place::Environment(rest[..count].to_vec())
            }
            _ => Place::Variable(self.target(s, out)?),
        })
    }
    /// Give a value to one name, or its items to many.
    fn give(&mut self, names: &Names, sign: &[u8], value: Value, constant: bool) -> Result<()> {
        if !names.many {
            return self.give_one(&names.all[0], sign, value, constant, Turn::Writes);
        }
        let Value::List(list) = &value else {
            return Err(LIST_WANTED);
        };
        let items = list.items.borrow().clone();
        let least = names.all.len() - usize::from(names.rest);
        if items.len() < least {
            return Err(MORE_NAMES);
        }
        if items.len() > least && !names.rest {
            return Err(FEWER_NAMES);
        }
        let mut items: Vec<Value> = items;
        if names.rest {
            let rest = items.split_off(least);
            items.push(rest.into());
        }
        // Each one can get its value, or none does. What an earlier one makes is not there yet.
        for (at, (place, item)) in names.all.iter().zip(&items).enumerate() {
            let earlier = &names.all[..at];
            if constant && earlier.iter().any(|other| other.is_same(place)) {
                return Err(VARIABLE_THERE);
            }
            if !earlier.iter().any(|other| place.follows(other)) {
                self.give_one(place, sign, item.clone(), constant, Turn::Checks)?;
            }
        }
        for (place, item) in names.all.iter().zip(items) {
            self.give_one(place, sign, item, constant, Turn::Writes)?;
        }
        Ok(())
    }
    /// Fail if :const cannot have a place.
    fn can_be_constant(&mut self, place: &Place) -> Result<()> {
        if let Place::Variable(target) = place {
            if !target.steps.is_empty() {
                self.holder(target)?;
            }
        }
        Err(match place {
            Place::Variable(target) if !target.steps.is_empty() => {
                "E996: Cannot lock a list or dict"
            }
            Place::Variable(target) => match self.has_variable(&target.name) {
                true => VARIABLE_THERE,
                false => return Ok(()),
            },
            Place::Option(..) => "E996: Cannot lock an option",
            Place::Register(_) => "E996: Cannot lock a register",
            Place::Environment(_) => "E996: Cannot lock an environment variable",
        })
    }
    /// What a value is after a sign as += has: Vim's reference manual, :let+=. Measured.
    fn combined(&mut self, old: Value, sign: &[u8], new: &Value) -> Result<Value> {
        let (plain, float) = (
            |value: &Value| value.kind() < 2,
            |value: &Value| value.kind() == 5,
        );
        let fits_in = match sign[0] {
            b'.' => plain(&old) && (plain(new) || matches!(new, Value::Special(_))),
            b'%' => plain(&old) && plain(new),
            _ => (plain(&old) || float(&old)) && (plain(new) || float(new)),
        };
        if !fits_in {
            if let (true, Value::Blob(_)) = (plain(&old), new) {
                return Err(match sign[0] {
                    b'.' => new.text().err(),
                    _ => new.number().err(),
                }
                .unwrap_or(WRONG_SIGN));
            }
            let sign = if sign[0] == b'.' { b".=" } else { sign };
            return Err(self.blame(sign, WRONG_SIGN));
        }
        if sign[0] != b'.' {
            return old.with(sign[0], new);
        }
        let (mut text, new) = (old.text()?, new.text()?);
        fits(text.len().saturating_add(new.len()))?;
        text.extend(new);
        Ok(Text(text))
    }
    /// Give an option a value, or change the one that it has.
    fn give_option(&mut self, scope: &[u8], name: &[u8], sign: &[u8], new: Value) -> Result<()> {
        let old = self.read_option(scope, name);
        let old = old.ok_or_else(|| self.blame(name, NO_SUCH_OPTION))?;
        let is_text = matches!(old, Text(_));
        let value = if is_text {
            if !matches!(sign, b"=" | b".=" | b"..=") {
                return Err(self.blame(sign, WRONG_SIGN));
            }
            if let Value::Special(_) = new {
                return Err(TEXT_WANTED);
            }
            if let (b"=", Value::Function(_)) = (sign, &new) {
                // What an option calls: Vim's reference manual, option-value-function.
                return self.set_value(&[scope, name].concat(), &new);
            }
            let (mut text, new) = (old.text()?, new.text()?);
            if sign == b"=" {
                text.clear();
            }
            text.extend(new);
            Text(text)
        } else {
            if sign[0] == b'.' {
                return Err(self.blame(b".=", WRONG_SIGN));
            }
            if let (Text(text), b"=") = (&new, sign) {
                let digits = text.strip_prefix(b"-").unwrap_or(text);
                if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                    let text = new.written()?;
                    let about = [b"E521: Number required: &", name, b" = ", &text].concat();
                    return Err(self.blame(&about, WHOLE));
                }
            }
            let new = Number(new.number()?);
            match sign {
                b"=" => new,
                sign => old.with(sign[0], &new)?,
            }
        };
        // What it had before can be code of the sandbox.
        let old = self.read_option(scope, name).filter(|_| sign != b"=");
        let boxed = old.is_some_and(|old| self.is_code_of_sandbox(name, &old));
        let result = self.run_stored(boxed, |editor| {
            editor.set_value(&[scope, name].concat(), &value)
        });
        if matches!(
            result,
            Err(super::settings::INVALID | super::status::ILLEGAL)
        ) {
            // Measured: these do not name the option.
            self.detail.clear();
        }
        result.map_err(|error| match error {
            "Expected positive number" => "E487: Argument must be positive",
            error => error,
        })
    }
    /// Put a text at the end of the one that a variable has, in its place. Returns whether that
    /// could be done so.
    fn append(&mut self, target: &Target, new: &Value) -> Result<bool> {
        let (Text(_) | Number(_) | Value::Special(_)) = new else {
            return Ok(false);
        };
        let Some(scope) = self.appendable(target) else {
            return Ok(false);
        };
        let name = target.name.get(2..).filter(|_| target.name[1] == b':');
        let mut items = scope.items.borrow_mut();
        let Some(Text(old)) = items.get_mut(name.unwrap_or(&target.name)) else {
            return Ok(false);
        };
        match new {
            Text(new) => {
                fits(old.len().saturating_add(new.len()))?;
                old.extend(new);
            }
            new => old.extend(new.text()?),
        }
        Ok(true)
    }
    /// Give one name a value, or only find out whether it can get that.
    fn give_one(
        &mut self,
        place: &Place,
        sign: &[u8],
        value: Value,
        constant: bool,
        turn: Turn,
    ) -> Result<()> {
        if constant {
            self.can_be_constant(place)?;
        }
        let of_text = matches!(place, Place::Register(_) | Place::Environment(_));
        if of_text && !matches!(sign, b"=" | b".=" | b"..=") {
            return Err(self.blame(sign, WRONG_SIGN));
        }
        if let Place::Variable(target) = place {
            if sign != b"=" && target.steps.is_empty() {
                self.can_be_set(&target.name)?;
            }
        }
        let old = match place {
            Place::Option(scope, name) if turn == Turn::Checks => {
                return match self.read_option(scope, name) {
                    Some(_) => Ok(()),
                    None => Err(self.blame(name, NO_SUCH_OPTION)),
                };
            }
            Place::Option(scope, name) => return self.give_option(scope, name, sign, value),
            _ if sign == b"=" => None,
            Place::Variable(target) => {
                if let Some(&Step::Items(from, to)) = target.steps.last() {
                    let places = (from, to);
                    return self.change_items(target, places, &value, turn, |editor, old, new| {
                        match old.may_grow(new).filter(|_| sign == b"+=") {
                            Some(may) => may.map(|()| Made::Grows(old, new.clone())),
                            None => editor.combined(old, sign, new).map(Made::New),
                        }
                    });
                }
                if sign[0] == b'.' && turn == Turn::Writes && self.append(target, &value)? {
                    return Ok(());
                }
                let old = self.held(target)?;
                Some(match old {
                    Some(old) => old,
                    None => self.nothing_there(target)?,
                })
            }
            Place::Register(name) => Some(Text(self.register_text(*name))),
            Place::Environment(name) => Some(Text(environment(name))),
        };
        let value = match (old, sign) {
            (None, _) => value,
            (Some(old @ (Value::List(_) | Value::Blob(_))), b"+=") => {
                let may = old.may_grow(&value);
                let may = may.ok_or_else(|| self.blame(sign, WRONG_SIGN))?;
                may.map_err(|error| match (place, error) {
                    (Place::Variable(target), super::value::FIXED | super::value::CONSTANT) => {
                        self.blame(&target.name, error)
                    }
                    (_, super::texts::MISTYPED) => {
                        self.detail = super::texts::what_about().unwrap_or_default();
                        error
                    }
                    _ => error,
                })?;
                return match turn {
                    Turn::Checks => Ok(()),
                    Turn::Writes => old.grow(&value).map(drop),
                };
            }
            (Some(Text(mut old)), _) if of_text => {
                old.extend(value.text()?);
                Text(old)
            }
            (Some(old), _) => self.combined(old, sign, &value)?,
        };
        match place {
            Place::Variable(target) => self.put(target, value, turn),
            Place::Option(scope, name) => self.give_option(scope, name, b"=", value),
            Place::Register(_) if turn == Turn::Checks => value.text().map(drop),
            Place::Register(name) => self.fill_register(*name, &value.text()?),
            Place::Environment(name) => {
                use std::os::unix::ffi::OsStrExt;
                self.trusted()?;
                let text = value.text()?;
                if !is_environment_name(name) || text.contains(&0) {
                    return Err(self.blame(name, super::settings::INVALID));
                }
                if turn == Turn::Checks {
                    return Ok(());
                }
                let (name, text) = (
                    std::ffi::OsStr::from_bytes(name),
                    std::ffi::OsStr::from_bytes(&text),
                );
                std::env::set_var(name, text);
                Ok(())
            }
        }
    }
    /// Take a variable of the environment away. What can't be the name of one is no name.
    pub(crate) fn unset(&mut self, name: &[u8]) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        if !is_environment_name(name) {
            return Err(self.blame(&[b"$", name].concat(), WRONG_ARGUMENT));
        }
        std::env::remove_var(std::ffi::OsStr::from_bytes(name));
        Ok(())
    }
    /// What :throw does with a text.
    pub(crate) fn throw_text(&mut self, text: Vec<u8>) -> &'static str {
        if matches!(text.strip_prefix(b"Vim"), Some([] | [b'(' | b':', ..])) {
            return "E608: Cannot :throw exceptions with 'Vim' prefix";
        }
        self.thrown = Some(Thrown {
            text,
            place: self.throw_place(),
            chain: self.chain(),
            error: None,
            open: false,
        });
        THROWN
    }
    /// Give a value to what a script of Vim9 names as the older language does: an option, a
    /// register, or a variable of the environment.
    pub(crate) fn give_new(&mut self, name: &[u8], sign: &[u8], value: Value) -> Result<()> {
        let place = self.name_at(&mut &name[..], &mut std::io::sink())?;
        self.give_one(&place, sign, value, false, Turn::Writes)
    }
    /// Give the items of a list to places of another one.
    pub(crate) fn put_items(
        &mut self,
        holder: Value,
        from: i64,
        to: Option<i64>,
        value: Value,
    ) -> Result<()> {
        let Value::List(list) = &holder else {
            return Err(match holder {
                Value::Dict(_) => super::functions::NO_SLICE,
                _ => super::functions::NOT_A_LIST,
            });
        };
        let new = |_: &mut Self, _, new: &Value| Ok(Made::New(new.clone()));
        self.change_places(list, (from, to), &value, Turn::Writes, b"", new)
    }
    /// :let and :const: Vim's reference manual, :let-=.
    fn assign<'a>(
        &mut self,
        constant: bool,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut s = after_blanks(args);
        if matches!(s, [] | [b'|' | b'"' | b'\n', ..]) {
            *next = self.after(s)?;
            return self.list_variables(b"g:", out);
        }
        let start = s;
        let names = self.names(&mut s, out).map_err(|error| match error {
            super::settings::INVALID if start.starts_with(b"=") => WRONG_ARGUMENT,
            super::settings::INVALID => BAD_INNER,
            error => error,
        })?;
        s = after_blanks(s);
        let signs: [&[u8]; 8] = [b"..=", b".=", b"+=", b"-=", b"*=", b"/=", b"%=", b"="];
        let Some(sign) = signs.into_iter().find(|sign| s.starts_with(sign)) else {
            if names.many {
                return Err(self.blame(s, super::settings::INVALID));
            }
            let shown = self.show_variables(start, next, out);
            return shown.map_err(|error| match error {
                super::settings::INVALID => BAD_INNER,
                error => error,
            });
        };
        if constant && sign != b"=" {
            return Err(VARIABLE_THERE);
        }
        let value = match s.strip_prefix(b"=<<") {
            Some(rest) => {
                let (marker, evaluates, trims) = marker_of(rest)?;
                let mut following = self.following(input);
                let mut lines = Vec::new();
                loop {
                    let (_, line) = following().ok_or(NO_MARKER)?;
                    if ends_there(&line, &marker, trims) {
                        break;
                    }
                    lines.push(line);
                }
                let blank = |b: &&u8| matches!(b, b' ' | b'\t');
                let first = lines.iter().find(|line| !line.is_empty());
                let first = first.filter(|_| trims).map_or(Vec::new(), |line| {
                    line[..line.iter().take_while(blank).count()].to_vec()
                });
                let mut texts = Vec::with_capacity(lines.len());
                for line in lines {
                    let same = line.iter().zip(&first).take_while(|(a, b)| a == b).count();
                    texts.push(Text(match evaluates {
                        true => self.fill_line(&line[same..], out)?,
                        false => line[same..].to_vec(),
                    }));
                }
                texts.into()
            }
            None => self.last_value(&s[sign.len()..], next, out)?,
        };
        self.give(&names, sign, value, constant)?;
        if constant {
            for place in &names.all {
                if let Place::Variable(target) = place {
                    self.lock_variable(&target.name, true, 2)?;
                }
            }
        }
        Ok(())
    }
    /// :let with names alone, which shows what they hold.
    fn show_variables<'a>(
        &mut self,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut s = args;
        loop {
            s = after_blanks(s);
            if matches!(s, [] | [b'|' | b'"' | b'\n', ..]) {
                *next = self.after(s)?;
                return Ok(());
            }
            if let [scope, b':', b' ', ..] | [scope, b':'] = s {
                self.list_variables(&[*scope, b':'], out)?;
                s = &s[2..];
                continue;
            }
            let start = s;
            let value = match s {
                [b'&' | b'@' | b'$', ..] => {
                    let (value, rest) = self.evaluate(s, false, out)?;
                    s = rest;
                    value
                }
                _ => {
                    let target = self.target(&mut s, out)?;
                    match self.held(&target)? {
                        Some(value) => value,
                        None => self.nothing_there(&target)?,
                    }
                }
            };
            self.show_variable(&start[..start.len() - s.len()], &value, out)?;
        }
    }
    fn show_variable(&mut self, name: &[u8], value: &Value, out: &mut dyn Write) -> Result<()> {
        let mark = match value {
            Number(_) => b'#',
            Value::Function(_) => b'*',
            _ => b' ',
        };
        let mut line = name.to_vec();
        line.resize(line.len().max(21), b' ');
        line.extend([b' ', mark]);
        if let Value::List(_) | Value::Dict(_) = value {
            line.pop();
        }
        if let Value::Special(Special::Null | Special::None) = value {
            line.pop();
            line.push(b' ');
        }
        line.extend(value.echoed()?);
        if let Value::Function(_) = value {
            line.extend(b"()");
        }
        self.echo(&line, false, out)
    }
    fn list_variables(&mut self, scope: &[u8], out: &mut dyn Write) -> Result<()> {
        let Some(Value::Dict(dict)) = self.variable(scope) else {
            return Err(self.blame(scope, super::settings::INVALID));
        };
        let items = dict.items.borrow().clone();
        for (name, value) in items {
            let name = match scope {
                b"g:" => name,
                scope => [scope, &name].concat(),
            };
            self.show_variable(&name, &value, out)?;
        }
        Ok(())
    }
    fn forget_variables<'a>(
        &mut self,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let force = args.starts_with(b"!");
        let mut s = trimmed(&args[usize::from(force)..]);
        loop {
            s = after_blanks(s);
            match s {
                [] | [b'|' | b'"' | b'\n', ..] => {
                    *next = self.after(s)?;
                    return Ok(());
                }
                [b'0'..=b'9' | b'&' | b'@', ..] => return Err(self.blame(s, TRAILING)),
                [b'$', rest @ ..] => {
                    let count = rest.iter().take_while(|b| is_name(b)).count();
                    if count == 0 {
                        return Err(self.blame(s, WRONG_ARGUMENT));
                    }
                    self.unset(&rest[..count])?;
                    s = &rest[count..];
                }
                _ => {
                    let target = self.target(&mut s, out)?;
                    self.take_away(&target, force)?;
                }
            }
        }
    }
    fn lock_variables<'a>(
        &mut self,
        on: bool,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut depth = if args.starts_with(b"!") { 100 } else { 2 };
        let mut s = after_blanks(&args[usize::from(args.starts_with(b"!"))..]);
        let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            depth = super::value::number_of(&s[..digits]).clamp(0, 100) as usize;
            s = &s[digits..];
        }
        loop {
            s = after_blanks(s);
            match s {
                [] | [b'|' | b'"' | b'\n', ..] => {
                    *next = self.after(s)?;
                    return Ok(());
                }
                [b'$', rest @ ..] => {
                    let count = rest.iter().take_while(|b| is_name(b)).count();
                    return Err(self.blame(&s[..=count], NOT_LOCKABLE));
                }
                [b'0'..=b'9' | b'&' | b'@', ..] => return Err(self.blame(s, TRAILING)),
                _ => {
                    let target = self.target(&mut s, out)?;
                    self.lock_target(&target, on, depth)?;
                    if !matches!(s, [] | [b' ' | b'\t' | b'|' | b'"' | b'\n', ..]) {
                        return Err(self.blame(s, TRAILING));
                    }
                }
            }
        }
    }

    /// Where a command is, as v:throwpoint says it.
    pub(crate) fn throw_place(&self) -> Vec<u8> {
        let mut place = self.trace();
        let line = self.sources.last().map_or(0, |source| source.row);
        if line > 0 {
            place.extend(format!(", line {line}").bytes());
        }
        place
    }
    /// What led to the command that runs, as v:throwpoint and <stack> say it: the command line,
    /// events, files, and functions. Measured.
    pub(crate) fn trace(&self) -> Vec<u8> {
        self.steps(true)
    }
    /// The same without the command line, and with the line of each step, for an error's place.
    pub(crate) fn chain(&self) -> Vec<u8> {
        self.steps(false)
    }
    fn steps(&self, whole: bool) -> Vec<u8> {
        let early = self
            .sources
            .first()
            .is_some_and(|source| *source.name == *super::startup::BEFORE);
        let line = |name: &[u8]| (Link::Line, name.to_vec(), 0);
        let mut steps = Vec::new();
        // The errors of the start have the short name of the user's file.
        let short = self.starting && !whole;
        if early && whole {
            steps.push(line(b"pre-vimrc command line"));
        } else if self.caller.is_some() && whole {
            steps.push(line(b"command line"));
        }
        for source in &self.sources[usize::from(early && whole)..] {
            let event = source
                .name
                .windows(14)
                .any(|part| part == b" Autocommands ");
            steps.push(match &source.file {
                _ if source.function => (Link::Function, source.name.to_vec(), source.row),
                Some(_) if short && !event => (Link::File, source.name.to_vec(), source.row),
                Some(file) if !event => (Link::File, file.clone(), source.row),
                _ => (Link::Line, source.name.to_vec(), source.row),
            });
        }
        let mut place = Vec::new();
        let mut before = None;
        for (at, (kind, name, row)) in steps.iter().enumerate() {
            place.extend_from_slice(match kind {
                Link::Function if before != Some(kind) => b"function ",
                Link::File if before.is_some_and(|before| before != kind) => b"script ",
                _ => &b""[..],
            });
            place.extend_from_slice(name);
            if at + 1 < steps.len() {
                if *row > 0 {
                    place.extend(format!("[{row}]").bytes());
                }
                place.extend(b"..");
            }
            before = Some(kind);
        }
        place
    }

    /// The commands of a loop or a function that a person types, or a script of ex -s has, up to
    /// its end: all its lines, or None if the line has all of it.
    /// If the input ends before the block does, that is all of it, and what is missing is said.
    pub(crate) fn whole_block(&mut self, line: &[u8], input: &mut Input<'_>) -> Option<Lines> {
        if !self.options.ex || self.skips() {
            return None;
        }
        let mut depth = self.blocks_in(line);
        if depth <= 0 {
            return None;
        }
        let mut lines = vec![(1, line.to_vec())];
        // The end of the text that a :let has in the lines after it.
        let mut end: Option<(Vec<u8>, bool)> = None;
        while depth > 0 {
            let Some(line) = read_line(input.text()).ok()? else {
                break;
            };
            match &end {
                Some((marker, trims)) if ends_there(&line, marker, *trims) => end = None,
                Some(_) => {}
                None => {
                    depth += self.blocks_in(&line);
                    let (name, args) = word_of(&line);
                    if matches!(Word::of(name), Some(Word::Let | Word::Constant)) {
                        let marker = heredoc(args).and_then(|at| marker_of(&args[at..]).ok());
                        end = marker.map(|(marker, _, trims)| (marker, trims));
                    }
                }
            }
            lines.push((lines.len() + 1, line));
        }
        Some(lines)
    }
    /// How many blocks that go over lines a line opens, less those that it ends.
    fn blocks_in(&mut self, line: &[u8]) -> i32 {
        let steps = |line: &[u8]| match Word::of(word_of(line).0) {
            Some(Word::For | Word::While | Word::Try) => 1,
            Some(Word::EndFor | Word::EndWhile | Word::EndTry) => -1,
            _ => 0,
        };
        if line.split(|&b| b == b'|').all(|part| steps(part) == 0) {
            return 0;
        }
        // A bar can be a part of a command, and then no other one starts there.
        let detail = std::mem::take(&mut self.detail);
        let (mut depth, mut rest) = (0, Some(line));
        while let Some(line) = rest {
            depth += steps(line);
            rest = self.rest_of(line);
        }
        self.detail = detail;
        depth
    }
}

/// Whether a variable of the environment can have a name. The standard library ends the program
/// for one that can't, and so all that sets one or takes it away asks this first.
pub(crate) fn is_environment_name(name: &[u8]) -> bool {
    !name.is_empty() && !name.contains(&b'=') && !name.contains(&0)
}
pub(crate) fn environment(name: &[u8]) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let value = std::env::var_os(std::ffi::OsStr::from_bytes(name));
    value.map_or(Vec::new(), |value| value.as_bytes().to_vec())
}

/// Where the marker of a text starts that the lines after a :let have.
pub(crate) fn heredoc(args: &[u8]) -> Option<usize> {
    let at = args.windows(3).position(|part| part == b"=<<")?;
    // It is no part of a text in quotation marks.
    let name = args[..at]
        .iter()
        .all(|b| is_name(b) || b":# \t[].&$'\"".contains(b));
    name.then_some(at + 3)
}
/// The marker, and whether "eval" and "trim" are in front of it.
pub(crate) fn marker_of(s: &[u8]) -> Result<(Vec<u8>, bool, bool)> {
    let (mut evaluates, mut trims) = (false, false);
    for word in s
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
    {
        match word {
            b"trim" => trims = true,
            b"eval" => evaluates = true,
            word if word[0].is_ascii_lowercase() => return Err(SMALL_MARKER),
            word if word.starts_with(b"\"") => break,
            word => return Ok((word.to_vec(), evaluates, trims)),
        }
    }
    Err(NO_MARKER)
}
pub(crate) fn ends_there(line: &[u8], marker: &[u8], trims: bool) -> bool {
    let line = if trims { line.trim_ascii_start() } else { line };
    line == marker
}
/// The first line of a function that :execute makes, and the others.
fn split_function(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = text.iter().position(|&b| b == b'\n')?;
    let (word, args) = word_of(&text[..at]);
    let makes = Word::of(word) == Some(Word::Function) && defines(args);
    makes.then(|| (&text[..at], &text[at + 1..]))
}

/// A command up to the bar that ends it, with that text for an error.
fn up_to_bar(line: &[u8]) -> &[u8] {
    let end = line.iter().position(|&b| matches!(b, b'|' | b'\n'));
    &line[..end.unwrap_or(line.len())]
}
/// Something comes after a command that has no arguments, which the detail has.
const TRAILING_PART: &str = "Trailing characters after a command";

/// The arguments of a :call.
pub(crate) fn called(line: &[u8]) -> Option<&[u8]> {
    let (word, args) = word_of(line);
    (Word::of(word) == Some(Word::Call)).then_some(args)
}
