//! The parsed form of a script, following POSIX.1-2024 XCU 2.10.
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

pub type Bytes = Vec<u8>;

#[derive(Clone, Debug, Default)]
pub struct Word(pub Vec<Part>);

#[derive(Clone, Debug)]
pub enum Part {
    /// Text whose quoting is that of its surroundings.
    Lit(Bytes),
    /// Text from single quotes or a backslash, possibly empty.
    Quoted(Bytes),
    /// A tilde prefix with the user name, which is usually empty.
    Tilde(Bytes),
    Param(Box<Param>),
    Command(Rc<List>),
    /// Commands in backquotes that have an error, and their line.
    Unparsed(Box<Source>),
    /// The commands of a `$(...)` that is an error unless `extglob` is on when
    /// it runs, and their line. Nothing after it in the same line runs then.
    Late(Box<Source>),
    Arith(Vec<Part>),
    Double(Vec<Part>),
    /// The same where the mode or the compatibility level can change it.
    Varying(Rc<Varying>),
    /// `{a,b}` or `{1..5}`, which makes several words of its word.
    Brace(Box<Brace>),
    /// `<(...)` or `>(...)`, whose value is the name of a file.
    Process {
        list: Rc<List>,
        /// Whether the command that has the word reads from the list.
        read: bool,
    },
    /// The source of a word. Only a parser that prints commands makes it.
    Raw(Bytes),
}

/// Commands as text, and their line.
#[derive(Clone, Debug)]
pub struct Source {
    pub text: Bytes,
    pub line: usize,
}

/// Text in double quotes, or a here-document, whose single quotes or
/// replacements have another meaning at some levels. The function that has it
/// can run at another one than it was read at.
#[derive(Debug)]
pub struct Varying {
    /// The text with its quotes, and its line.
    pub source: Bytes,
    pub line: usize,
    pub here: bool,
    /// Whether single quotes hid a brace where it was read.
    pub hiding: bool,
    /// Whether it has such quotes.
    pub hides: bool,
    /// Whether it has a `${x/pattern/text}` whose quotes can stay.
    pub replaces: bool,
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug)]
pub enum Brace {
    List(Vec<Vec<Part>>),
    /// Numbers with at least so many digits.
    Numbers {
        first: i64,
        last: i64,
        step: i64,
        width: usize,
        /// With the braces, as it was written.
        source: Bytes,
    },
    Letters {
        first: u8,
        last: u8,
        step: i64,
        source: Bytes,
    },
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: Name,
    /// `${!name}`, where the value names another parameter.
    pub indirect: bool,
    /// `$name` without braces, which text from a brace expansion can lengthen.
    pub bare: bool,
    pub op: Op,
}

#[derive(Clone, Debug)]
pub enum Name {
    Var(Bytes),
    Positional(usize),
    Special(u8),
    /// An element of an array. The subscript is an arithmetic expression, or
    /// the key of an associative array.
    Element(Bytes, Box<Vec<Part>>),
    /// An array with `@` or `*` as its subscript.
    Elements(Bytes, u8),
}

#[derive(Clone, Debug)]
pub enum Op {
    Value,
    Length,
    /// `-`, `=`, `?`, or `+`. A colon also selects a null value.
    Test {
        colon: bool,
        action: u8,
        word: Word,
    },
    Trim {
        suffix: bool,
        longest: bool,
        pattern: Word,
    },
    /// `${x:offset:length}`.
    Slice {
        offset: Vec<Part>,
        length: Option<Box<Vec<Part>>>,
    },
    /// `${x/pattern/text}`.
    Replace {
        place: Place,
        pattern: Box<Word>,
        text: Box<Word>,
    },
    /// `${x^}`, `${x^^}`, `${x,}`, `${x,,}`, `${x~}`, and `${x~~}`.
    Case {
        letter: u8,
        all: bool,
        pattern: Word,
    },
    /// `${x@Q}` and the other letters. Other text after the `@` is an error,
    /// but only for a parameter that has a value.
    Transform(Bytes),
    /// `${!a[@]}`, the subscripts of an array.
    Keys,
    /// `${!prefix@}`, the names that begin with the name.
    Names(u8),
    /// The text of one with no meaning, reported when it is expanded.
    Bad(Rc<[u8]>),
    /// The message of an expansion whose end is hidden or not there.
    Failed(Bytes),
}

/// Where `${x/pattern/text}` replaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    First,
    Every,
    Start,
    End,
}

#[derive(Debug, Default)]
pub struct List(pub Vec<Item>);

impl List {
    /// An empty list with room for one item, since most have no more.
    pub fn new() -> Self {
        Self(Vec::with_capacity(1))
    }

    /// Whether it is one simple command, or one subshell.
    pub fn is_sole(&self) -> bool {
        let [item] = &self.0[..] else {
            return false;
        };
        let first = &item.and_or.first;
        let plain = !item.background && item.and_or.rest.is_empty();
        let plain = plain && !first.bang && first.timed.is_none();
        plain
            && matches!(&first.commands[..], [command] if matches!(command.kind, Kind::Simple(_) | Kind::Subshell(_)))
    }

    /// Whether it is a function definition.
    pub fn defines(&self) -> bool {
        let first = self
            .0
            .first()
            .and_then(|item| item.and_or.first.commands.first());
        first.is_some_and(|command| matches!(command.kind, Kind::Function { .. }))
    }

    /// Whether bash lets the last command take the place of a process that it
    /// started for the list. A command with redirections has its own process.
    pub fn ends_in_program(&self) -> bool {
        let Some(item) = self.0.last().filter(|item| !item.background) else {
            return false;
        };
        let rest = item.and_or.rest.last();
        let last = rest.map_or(&item.and_or.first, |(_, last)| last);
        let [command] = &last.commands[..] else {
            return false;
        };
        let Kind::Simple(simple) = &command.kind else {
            return false;
        };
        let replaces = matches!(simple.words.first(),
            Some(Argument::Word(word)) if matches!(&word.0[..], [Part::Lit(name)] if name == b"exec"));
        !last.bang && (replaces || command.redirects.is_empty())
    }

    /// The command and its words, of a list that is one simple command without
    /// assignments.
    pub fn only_command(&self) -> Option<(&Command, &[Argument])> {
        let [item] = &self.0[..] else { return None };
        let first = &item.and_or.first;
        let ([command], true) = (&first.commands[..], item.and_or.rest.is_empty()) else {
            return None;
        };
        let Kind::Simple(simple) = &command.kind else {
            return None;
        };
        let plain = !item.background
            && !first.bang
            && first.timed.is_none()
            && simple.assignments.is_empty()
            && !simple.words.is_empty();
        plain.then_some((command, &simple.words))
    }

    /// The redirection of a list that is no more than `<file`.
    pub fn only_reads(&self) -> Option<&[Redirect]> {
        let [item] = &self.0[..] else { return None };
        let [command] = &item.and_or.first.commands[..] else {
            return None;
        };
        let Kind::Simple(simple) = &command.kind else {
            return None;
        };
        let alone = !item.background
            && item.and_or.rest.is_empty()
            && simple.words.is_empty()
            && simple.assignments.is_empty();
        match &command.redirects[..] {
            [redirect] => {
                let input = matches!(redirect.target, Target::Read(_))
                    && matches!(redirect.fd, None | Some(0));
                (alone && input).then_some(&command.redirects)
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Item {
    pub and_or: AndOr,
    pub background: bool,
    /// Whether the end of its line ends it. Only what prints commands asks.
    pub line: bool,
    /// The first line of the source, which names a background job.
    pub text: Rc<[u8]>,
}

#[derive(Debug)]
pub struct AndOr {
    pub first: Pipeline,
    /// Each later pipeline, with true after `&&` and false after `||`.
    pub rest: Vec<(bool, Pipeline)>,
}

#[derive(Debug)]
pub struct Pipeline {
    pub bang: bool,
    /// The keyword `time`, with true for `time -p`.
    pub timed: Option<bool>,
    pub commands: Vec<Command>,
    /// The first line of the source, which names a job.
    pub text: Rc<[u8]>,
}

impl Pipeline {
    /// Whether nothing follows `time` or `!`.
    pub fn is_empty(&self) -> bool {
        match &self.commands[..] {
            [Command {
                kind: Kind::Simple(simple),
                redirects,
                ..
            }] => simple.words.is_empty() && simple.assignments.is_empty() && redirects.is_empty(),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub struct Command {
    pub line: usize,
    /// Where the redirections after a compound command start.
    pub end: usize,
    pub kind: Kind,
    pub redirects: Vec<Redirect>,
    /// The source of a simple command, for `BASH_COMMAND`.
    pub text: Option<Rc<[u8]>>,
}

#[derive(Debug)]
pub enum Kind {
    Simple(Simple),
    Brace(List),
    Subshell(List),
    For(Box<For>),
    /// `for ((first; condition; step))`.
    Count {
        parts: Box<[Vec<Part>; 3]>,
        body: List,
    },
    /// `((expression))`.
    Arith(Vec<Part>),
    Coprocess {
        name: Bytes,
        body: Rc<Command>,
    },
    Case {
        word: Word,
        arms: Vec<Arm>,
    },
    If {
        arms: Vec<(List, List)>,
        otherwise: Option<List>,
    },
    Loop {
        until: bool,
        condition: List,
        body: List,
    },
    Function {
        name: Bytes,
        body: Rc<Command>,
        /// The source of the definition, to print it. The bodies of
        /// here-documents can follow it.
        source: Rc<RefCell<Bytes>>,
    },
    Test(Box<Condition>),
}

#[derive(Debug)]
pub struct For {
    pub name: Bytes,
    /// Without words it runs over the positional parameters.
    pub words: Option<Vec<Word>>,
    pub body: List,
    /// `select`, which asks for each word.
    pub menu: bool,
}

/// What `[[ ... ]]` decides.
#[derive(Debug)]
pub enum Condition {
    Not(Box<Condition>),
    /// Parentheses, which only a parser that prints commands keeps.
    Group(Box<Condition>),
    /// The operands of `&&`.
    All(Vec<Condition>),
    /// The operands of `||`.
    Any(Vec<Condition>),
    /// An operator such as `-f`, by its letter. A lone word has `-n`.
    Unary {
        operator: u8,
        word: Word,
    },
    Binary {
        operator: &'static str,
        left: Word,
        right: Word,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Simple {
    pub assignments: Vec<Assignment>,
    pub words: Vec<Argument>,
}

#[derive(Clone, Debug)]
pub struct Assignment {
    pub name: Bytes,
    pub subscript: Option<Vec<Part>>,
    /// `+=` in the place of `=`.
    pub append: bool,
    pub value: Assigned,
}

#[derive(Clone, Debug)]
pub enum Assigned {
    Word(Word),
    /// `(...)`, the elements of an array.
    Array {
        elements: Vec<Element>,
        /// Their text, with the parentheses.
        source: Rc<[u8]>,
        /// `a[1]` as it is written, which cannot have a list.
        member: Option<Rc<[u8]>>,
    },
}

#[derive(Clone, Debug)]
pub enum Element {
    Word(Word),
    /// `[subscript]=value`.
    Keyed {
        subscript: Vec<Part>,
        append: bool,
        value: Word,
    },
}

#[derive(Clone, Debug)]
pub enum Argument {
    Word(Word),
    /// An assignment operand of `export` or `readonly`, which is one field.
    Assignment(Box<Assignment>),
}

#[derive(Debug)]
pub struct Arm {
    pub patterns: Vec<Word>,
    pub body: List,
    pub end: ArmEnd,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArmEnd {
    /// `;;`, or none.
    Leave,
    /// `;&` continues with the next arm's commands.
    Continue,
    /// `;;&` tests the patterns after it.
    Test,
}

#[derive(Debug)]
pub struct Redirect {
    pub fd: Option<i32>,
    /// `{name}` before the operator, which gets the number.
    pub variable: Option<Bytes>,
    pub target: Target,
}

impl Redirect {
    /// Whether expanding the target cannot fail or change the shell.
    pub fn is_plain(&self) -> bool {
        fn plain(parts: &[Part]) -> bool {
            parts.iter().all(|part| match part {
                Part::Lit(_) | Part::Quoted(_) | Part::Tilde(_) => true,
                Part::Double(parts) => plain(parts),
                Part::Varying(_) => false,
                Part::Param(_) | Part::Command(_) | Part::Late(_) | Part::Arith(_) => false,
                Part::Brace(_) | Part::Process { .. } | Part::Raw(_) | Part::Unparsed(_) => false,
            })
        }
        if self.variable.is_some() {
            return false;
        }
        match &self.target {
            Target::Read(word)
            | Target::Write { word, .. }
            | Target::Append(word)
            | Target::ReadWrite(word)
            | Target::Both { word, .. }
            | Target::Text(word)
            | Target::Duplicate { word, .. } => plain(&word.0),
            Target::Here { body, .. } => body.get().is_none_or(|word| plain(&word.0)),
        }
    }
}

#[derive(Debug)]
pub enum Target {
    Read(Word),
    /// `>` and `>|`.
    Write {
        word: Word,
        clobber: bool,
    },
    Append(Word),
    ReadWrite(Word),
    /// `<&` and `>&`.
    Duplicate {
        word: Word,
        output: bool,
    },
    /// `&>` and `&>>`, for standard output and standard error.
    Both {
        word: Word,
        append: bool,
    },
    /// The body follows the next newline, after the redirection is parsed.
    Here {
        body: Rc<OnceCell<Word>>,
        /// The delimiter with its quotes, and the line that ends the text, for
        /// a parser that prints commands.
        delimiter: Bytes,
        end: Bytes,
        /// Whether tabs are stripped.
        strip: bool,
    },
    /// `<<<`, a word that is the text.
    Text(Word),
}
