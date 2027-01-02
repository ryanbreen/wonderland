//! Where the arguments of a command end: Vim's reference manual, :bar and :comment. Both the
//! commands that run and those that are only read over, in a part of a block, ask here.
use super::{
    errors::{Errors, Origin},
    events::Events,
    modifiers::sieve_pattern,
    more::{Colors, More, LANGUAGE, SCRIPT},
    substitute::replacement_field,
    Editor,
};

/// The arguments of a command, and what comes after them.
pub(crate) struct End<'a> {
    pub(crate) args: &'a [u8],
    /// The command after a bar, or after a line break, which a text for :execute can have.
    pub(crate) next: Option<&'a [u8]>,
    /// Whether a backslash in front of a bar or a quotation mark only keeps it.
    quotes: bool,
}

impl End<'_> {
    /// The arguments without the backslashes that kept a bar or a quotation mark, if there are
    /// any. Measured: the last backslash goes, whatever is in front of it.
    pub(crate) fn plain(&self) -> Option<Vec<u8>> {
        let kept = |pair: &[u8]| matches!(pair, [b'\\', b'|' | b'"']);
        if !self.quotes || !self.args.windows(2).any(kept) {
            return None;
        }
        let next = self.args.iter().skip(1).map(Some).chain([None]);
        let bytes = self.args.iter().zip(next);
        let bytes = bytes.filter(|(b, next)| !next.is_some_and(|next| kept(&[**b, *next])));
        Some(bytes.map(|(b, _)| *b).collect())
    }
}

/// What ends the arguments of a command.
#[derive(Clone, Copy, PartialEq)]
enum Ends {
    /// Only the end of the line.
    Line,
    /// A line break.
    Break,
    /// A bar, and a quotation mark is a part of them.
    Bar,
    /// A bar, and a quotation mark, which starts a comment.
    Comment,
}

/// The end of arguments, which can only come after some of them. Measured: what has a
/// backslash right in front of it does not end them.
fn end<'a>(editor: &Editor, args: &'a [u8], from: usize, how: Ends) -> End<'a> {
    let ends = |b: u8| match b {
        // One that is typed after a backslash is a part of them, as in the list of :g.
        b'\n' => editor.executes,
        b'|' => how != Ends::Break,
        b'"' => how == Ends::Comment && !editor.speaks_new(),
        _ => false,
    };
    // In Vim9 script, a comment starts with # after a blank.
    let new = how == Ends::Comment && editor.speaks_new();
    let comment = |at: usize| {
        let before = at.checked_sub(1).and_then(|at| args.get(at));
        new && args[at] == b'#' && before.is_none_or(|b| matches!(b, b' ' | b'\t'))
    };
    let from = from.min(args.len());
    let mut places = from..args.len();
    let at = match how {
        Ends::Line => None,
        _ => places.find(|&at| {
            // Vim's reference manual, :bar: Ctrl-V takes that from it too.
            let quoted = args[from..at]
                .iter()
                .rev()
                .take_while(|b| **b == 22)
                .count();
            comment(at)
                || ends(args[at]) && quoted % 2 == 0 && (at == from || args[at - 1] != b'\\')
        }),
    };
    End {
        args: &args[..at.unwrap_or(args.len())],
        next: at
            .filter(|&at| args[at] != b'"' && !comment(at))
            .map(|at| &args[at + 1..]),
        quotes: how == Ends::Comment,
    }
}

/// How many bytes there are up to the first one that is no blank.
fn blanks(args: &[u8]) -> usize {
    args.iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

/// Where a pattern between two delimiters ends, if one starts at a place.
fn after_pattern(args: &[u8], from: usize, magic: bool) -> usize {
    match args.get(from) {
        Some(&sign) if !sign.is_ascii_alphanumeric() && !b"\\\"|".contains(&sign) => {
            from + 2 + super::pattern::end(&args[from + 1..], sign, magic)
        }
        _ => from,
    }
}

/// Where the last pattern in a rule for the colors ends. Each has one of some names in front of
/// it, or without a name, there is only one. A quotation mark can delimit it.
fn after_rule(args: &[u8], mut at: usize, mut names: &[&str]) -> usize {
    let named = |rest: &[u8], names: &[&str]| {
        let name = names
            .iter()
            .find(|name| rest.starts_with(name.as_bytes()))?;
        let sign = *rest.get(name.len())?;
        let delimits = !sign.is_ascii_alphanumeric() && !b"\\\n".contains(&sign);
        delimits.then_some((name.len(), sign))
    };
    let mut after = at;
    loop {
        at += blanks(&args[at..]);
        if let Some((name, sign)) = named(&args[at..], names) {
            let from = at + name + 1;
            at = args
                .len()
                .min(from + 1 + super::pattern::end(&args[from..], sign, true));
            after = at;
            if names == [""] {
                // A pattern comes once.
                names = &["\n"];
            }
        } else if matches!(args.get(at), None | Some(b'|' | b'"' | b'\n')) {
            return after;
        } else if args[at..].starts_with(b"cchar=") {
            // It can be a bar or a quotation mark.
            at = (at + 7).min(args.len());
            after = at;
        }
        while at < args.len() && !b" \t|\n".contains(&args[at]) {
            at += 1;
        }
    }
}

/// Where the command after a + in front of a file's name ends. The commands in it have bars
/// of their own.
fn after_first(args: &[u8]) -> usize {
    let mut at = usize::from(args.starts_with(b"!"));
    loop {
        at += blanks(&args[at..]);
        if args.get(at) != Some(&b'+') {
            return at;
        }
        while at < args.len() && !matches!(args[at], b' ' | b'\t') {
            at += 1 + usize::from(args[at] == b'\\');
        }
        at = at.min(args.len());
    }
}

/// Where the fields of a substitution end, or nothing if the last one goes on to the end of the
/// line. A bar in them is a part of them.
fn after_fields(editor: &Editor, args: &[u8], magic: bool) -> Option<usize> {
    let mut rest = &args[blanks(args)..];
    let (&delim, fields) = match rest.split_first() {
        Some((b, _)) if b.is_ascii_alphanumeric() || b" &|\"\\".contains(b) => return Some(0),
        Some(parts) => parts,
        None => return Some(0),
    };
    rest = fields;
    let pattern = editor.pattern_with(&mut rest, delim, magic).ok()?;
    let closed = pattern.1 && replacement_field(&mut rest, delim).1;
    closed.then(|| args.len() - rest.len())
}

fn substitution<'a>(editor: &Editor, args: &'a [u8], magic: bool) -> End<'a> {
    let end = match after_fields(editor, args, magic) {
        Some(at) => end(editor, args, at, Ends::Comment),
        None => end(editor, args, 0, Ends::Line),
    };
    End {
        quotes: false,
        ..end
    }
}

/// The arguments of a command that POSIX has, by its letter.
pub(crate) fn of_letter<'a>(editor: &Editor, command: u8, args: &'a [u8]) -> End<'a> {
    let start = blanks(args);
    let program = args[start..].starts_with(b"!");
    match command {
        // The text of :append and the like starts after the bar.
        b'a' | b'i' | b'c' => end(editor, args, 0, Ends::Line),
        b'!' | b'g' | b'v' => end(editor, args, 0, Ends::Break),
        b'r' if program => end(editor, args, 0, Ends::Break),
        b'w' if program && start > 0 => end(editor, args, 0, Ends::Break),
        b's' => substitution(editor, args, editor.flag("magic")),
        // The name of a register can be a quotation mark.
        b'M' => end(editor, args, start + 1, Ends::Comment),
        b'e' | b'V' | b'N' | b'L' | b'F' => end(editor, args, after_first(args), Ends::Comment),
        _ => end(editor, args, 0, Ends::Comment),
    }
}

/// The arguments of one of the other commands.
pub(crate) fn of_more<'a>(editor: &Editor, command: More, args: &'a [u8]) -> End<'a> {
    let start = blanks(args);
    match command {
        More::Substitute { magic } => substitution(editor, args, magic),
        More::Errors(what, _) => match what {
            Errors::Each { .. } => end(editor, args, 0, Ends::Line),
            Errors::Make | Errors::Grep { .. } => end(editor, args, 0, Ends::Bar),
            Errors::SearchHelp => end(editor, args, 0, Ends::Break),
            Errors::Search { .. } => {
                let from = after_pattern(args, start, editor.flag("magic"));
                end(editor, args, from, Ends::Bar)
            }
            Errors::Read(Origin::Value, _) => {
                let from = super::errors::after_value(args);
                end(editor, args, from, Ends::Comment)
            }
            _ => end(editor, args, 0, Ends::Comment),
        },
        // The keys can have a bar with Ctrl-V in front of it.
        More::Map(_) | More::Menu(_) => {
            let mut at = 0;
            while at < args.len() && args[at] != b'|' && !(editor.executes && args[at] == b'\n') {
                at += match args[at..] {
                    [22, ..] | [b'\\', b'|', ..] => 2,
                    _ => 1,
                };
            }
            end(editor, args, at, Ends::Bar)
        }
        More::Sort | More::Unique => {
            let slash = args.iter().position(|b| matches!(b, b'/' | b'|'));
            let from = slash.map_or(0, |at| after_pattern(args, at, editor.flag("magic")));
            end(editor, args, from, Ends::Bar)
        }
        More::Colors(Colors::Match) => {
            let name = args[start..]
                .iter()
                .take_while(|b| !b.is_ascii_whitespace());
            let name = start + name.count();
            let from = name + blanks(&args[name..]);
            End {
                quotes: false,
                ..end(
                    editor,
                    args,
                    after_pattern(args, from, editor.flag("magic")),
                    Ends::Comment,
                )
            }
        }
        // Rules for the colors have patterns.
        More::Colors(Colors::Syntax) => {
            let word = args[start..].iter().take_while(|b| b.is_ascii_alphabetic());
            let word = start + word.count();
            let from = match &args[start..word] {
                b"match" => after_rule(args, word, &[""]),
                b"region" => after_rule(args, word, &["start=", "skip=", "end="]),
                _ => 0,
            };
            End {
                quotes: from == 0,
                ..end(editor, args, from, Ends::Comment)
            }
        }
        // A word goes on to the end of the line, and a bar can come after a pattern.
        More::Included(..) => {
            let digits = args[start..].iter().take_while(|b| b.is_ascii_digit());
            let from = start + digits.count();
            let from = from + blanks(&args[from..]);
            match args.get(from) {
                Some(b'/') => {
                    let from = after_pattern(args, from, editor.flag("magic"));
                    End {
                        quotes: false,
                        ..end(editor, args, from, Ends::Comment)
                    }
                }
                _ => end(editor, args, 0, Ends::Break),
            }
        }
        // The key can be a bar.
        More::WindowKey => end(editor, args, start + 1, Ends::Comment),
        // The name of the register can be a quotation mark.
        More::Redirect if args[start..].starts_with(b"@") => {
            end(editor, args, start + 2, Ends::Comment)
        }
        More::Help(super::help::Help::Show) => {
            // Vim's reference manual, :help: a bar can be what is asked about.
            let ends = |&at: &usize| match args[at] {
                b'\n' | b'\r' => true,
                b'|' => {
                    let doubled = |at: usize| args.get(at) == Some(&b'|');
                    let last = args[at + 1..].trim_ascii().is_empty();
                    !last && !doubled(at + 1) && !(at > 0 && doubled(at - 1))
                }
                _ => false,
            };
            let at = (0..args.len()).find(ends);
            End {
                args: &args[..at.unwrap_or(args.len())],
                next: at.map(|at| &args[at + 1..]),
                quotes: false,
            }
        }
        More::Registers | More::Scripted => end(editor, args, 0, Ends::Bar),
        // A bar before the pattern ends it, one after that is a part of the command.
        More::Events(Events::Command) if editor.bar_before_pattern(args) => {
            end(editor, args, 0, Ends::Bar)
        }
        _ if takes_bars(command) => end(editor, args, 0, Ends::Line),
        _ if command.opens_files() => end(editor, args, after_first(args), Ends::Comment),
        _ => end(editor, args, 0, Ends::Comment),
    }
}

/// The arguments of an own command, for which :command says whether a bar ends them.
pub(crate) fn of_own<'a>(editor: &Editor, args: &'a [u8], bar: bool) -> End<'a> {
    end(
        editor,
        args,
        0,
        if bar { Ends::Comment } else { Ends::Line },
    )
}

/// The arguments of a word of the script language that has no expression in them.
pub(crate) fn of_word<'a>(editor: &Editor, args: &'a [u8]) -> End<'a> {
    end(editor, args, 0, Ends::Comment)
}

/// The arguments of :unlet, whose keys can be texts with a bar.
pub(crate) fn of_unlet<'a>(editor: &Editor, args: &'a [u8]) -> End<'a> {
    let (mut at, mut depth) = (0, 0);
    while at < args.len() {
        match args[at] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            sign @ (b'\'' | b'"') if depth > 0 => {
                let mut rest = args[at + 1..].iter();
                let mut length = 1;
                while let Some(b) = rest.next().filter(|b| **b != sign) {
                    length += 1;
                    if *b == b'\\' && sign == b'"' && rest.next().is_some() {
                        length += 1;
                    }
                }
                at += length;
            }
            b'|' | b'"' | b'\n' => break,
            _ => {}
        }
        at += 1;
    }
    end(editor, args, at, Ends::Comment)
}

/// Whether a bar is a part of the command, and does not end it.
fn takes_bars(command: More) -> bool {
    use super::tabs::Tabs;
    matches!(
        command,
        More::Normal
            | More::Refused(SCRIPT | LANGUAGE)
            | More::Newer(_)
            | More::Events(Events::Command | Events::Own)
            | More::Each(_)
            | More::EachWindow
            | More::DoInFolds { .. }
            | More::Placed(_)
            | More::Sign
            | More::Terminal
            | More::Beside
            | More::Tab(Tabs::Placed | Tabs::Each)
    )
}

/// The command that is left of a line without all that can be in front of it: addresses, and
/// modifiers with their own arguments.
pub(crate) fn inner(line: &[u8]) -> Option<&[u8]> {
    let mut s = line;
    loop {
        s = super::commands::after_address(s)?;
        let mut args = s;
        let Some((what, _)) = super::more::command(&mut args) else {
            return Some(s);
        };
        match what.modifier(args) {
            None => return Some(s),
            Some(super::modifiers::Modifier::Filter) => {
                sieve_pattern(&mut args)?;
            }
            Some(_) => {}
        }
        s = args;
    }
}

impl Editor {
    /// What comes after a bar behind a command that does not run.
    pub(crate) fn next_over<'a>(&self, line: &'a [u8]) -> Option<&'a [u8]> {
        let mut s = inner(line)?;
        if let [b'|' | b'\n', rest @ ..] = s {
            return Some(rest);
        }
        if s.starts_with(b"\"") {
            return None;
        }
        let mut args = s;
        if let Some((command, _)) = super::more::command(&mut args) {
            return of_more(self, command, args).next;
        }
        if let Some((bar, args)) = self.own_bar(s) {
            return of_own(self, args, bar).next;
        }
        let (command, _) = super::commands::ex_command(&mut s).ok()?;
        of_letter(self, command, s).next
    }
}
