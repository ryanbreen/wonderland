//! The shell execution environment, POSIX.1-2024 XCU 2.13.
pub use crate::variables::{Value, Variable};
use crate::{
    ast::{Bytes, Command},
    condition::Expression,
    edit::Editing,
    history::Past,
    input::Host,
    interactive::Typing,
    jobs::{Jobs, Terminal},
    loadable::Loadable,
    mail::Mail,
    parser::{is_name, Dialect},
    pattern::Charset,
    quote,
    scope::{Given, Layer},
    script::Script,
    toggles::{Toggle, Toggles, LEVEL},
    traps::Traps,
    variables::Item,
    Program,
};
use bu_collate::Collation;
use bu_diag::TROUBLE;
use bu_jobs::input::read_until;
use bu_locale::places::Places;
use bu_nls::{Numbers, Reader, Times};
use bu_sys::{
    shell::{self as sys, Limit},
    signal::SIGINT,
    NamedPipe,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::{CString, OsStr, OsString},
    hash::{BuildHasherDefault, Hasher},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

/// A transfer of control out of the current command. `Shell::status` holds
/// the exit status.
#[derive(Debug)]
pub enum Unwind {
    /// The number of loops to leave, counting the one that continues.
    Break(usize),
    Continue(usize),
    Return,
    Exit,
    /// An error that ends a script but not an interactive shell.
    Abort,
    /// The same from inside `eval` or a file, where `command` cannot stop it.
    Fatal,
    /// An error that ends the rest of a line of bash's, and not the script.
    Discard,
    /// The same for a subscript or the value of an integer. It ends the line
    /// of the script itself, also from inside `eval` or a function, and all of
    /// the text after `-c`.
    Restart,
    /// The user interrupted a command of an interactive shell, or a command
    /// stopped. The shell goes back to its prompt, or to the next line.
    Interrupt,
}

/// What the shell keeps of a process substitution while its command runs.
pub enum Substitution {
    /// The descriptor that its name stands for.
    Open(i32),
    /// Its name, where the system names no descriptors.
    Named(NamedPipe),
}

impl Substitution {
    /// Whether this process has to remove a name after the command.
    pub fn stays(&self) -> bool {
        matches!(self, Self::Named(pipe) if pipe.is_own())
    }
}

/// The path that the shell remembers for a command, how often it was used, and whether it was
/// given by hand.
pub type Hashed = (Bytes, usize, bool);

/// What the locale says of one category, and the values of the variables that
/// name the locale, with whether each is `inherited`. It is empty before the
/// first use.
type Localized<T> = Option<([Option<(OsString, bool)>; 5], Rc<T>)>;

/// What has a name in the shell.
pub type Names<T> = HashMap<Bytes, T, BuildHasherDefault<NameHasher>>;

/// A quick hash of a name. The names come from the script, so nobody gains
/// from names that meet, unlike with the keys of an associative array.
#[derive(Default)]
pub struct NameHasher(u64);

impl Hasher for NameHasher {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }
    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_usize(&mut self, word: usize) {
        self.write_u64(word as u64);
    }
    fn finish(&self) -> u64 {
        // The high bits of a product depend on all of the word.
        self.0 ^ self.0 >> 32
    }
}

pub type Flow<T = ()> = Result<T, Unwind>;

/// A function, and what bash knows about it besides.
#[derive(Clone, Debug)]
pub struct Function {
    pub body: Rc<Command>,
    /// The text of the body, to print it.
    pub source: Rc<[u8]>,
    /// The file that it is from, and the line of its definition.
    pub file: Rc<[u8]>,
    pub line: usize,
    pub export: bool,
    pub readonly: bool,
    /// Whether it has the traps for DEBUG and RETURN of its caller.
    pub trace: bool,
}

/// A function or a file that runs, for `FUNCNAME` and the like.
#[derive(Clone, Debug)]
pub struct Call {
    pub name: Bytes,
    /// Where its commands are from.
    pub file: Rc<[u8]>,
    /// The line of the command that called it.
    pub line: usize,
}

/// What a function call puts back when it ends.
#[derive(Default)]
pub struct Frame {
    /// The place of `getopts`, when `OPTIND` is local.
    pub getopts: Option<(Bytes, usize)>,
    /// The settings from before `local -`.
    pub options: Option<Options>,
    /// The variables of a name in `local -n name=name`, which are from outside
    /// every function. `Shell::outside` has the name that each goes by.
    pub outside: Vec<Bytes>,
}

/// Whether each of `OPTIONS` is on.
pub type Options = [bool; OPTIONS.len()];

/// Option letters, with the names `set -o` uses.
/// The ones after `emacs` are only bash's.
pub const OPTIONS: [(u8, &str); 27] = [
    (b'a', "allexport"),
    (b'e', "errexit"),
    (b'h', "hashall"),
    (0, "ignoreeof"),
    (b'm', "monitor"),
    (b'C', "noclobber"),
    (b'n', "noexec"),
    (b'f', "noglob"),
    (0, "nolog"),
    (b'b', "notify"),
    (b'u', "nounset"),
    (0, "pipefail"),
    (b'v', "verbose"),
    (b'x', "xtrace"),
    (0, "vi"),
    (0, "emacs"),
    (b'B', "braceexpand"),
    (b'E', "errtrace"),
    (b'T', "functrace"),
    (b'H', "histexpand"),
    (0, "history"),
    (0, "interactive-comments"),
    (b'k', "keyword"),
    (b't', "onecmd"),
    (b'P', "physical"),
    (0, "posix"),
    (b'p', "privileged"),
];
/// How many of them psh has.
const POSIX_OPTIONS: usize = 16;
/// The variable that says how many ends of the file in a row to ignore.
pub const IGNORED_ENDS: &[u8] = b"IGNOREEOF";

/// Places in `OPTIONS` of the settings that change what the shell does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opt {
    AllExport = 0,
    ErrExit = 1,
    HashAll = 2,
    IgnoreEof = 3,
    Monitor = 4,
    NoClobber = 5,
    NoExec = 6,
    NoGlob = 7,
    NoLog = 8,
    Notify = 9,
    NoUnset = 10,
    PipeFail = 11,
    Verbose = 12,
    XTrace = 13,
    Vi = 14,
    Emacs = 15,
    BraceExpand = 16,
    ErrTrace = 17,
    FuncTrace = 18,
    HistExpand = 19,
    History = 20,
    Comments = 21,
    Keyword = 22,
    OneCommand = 23,
    Physical = 24,
    Posix = 25,
    Privileged = 26,
}

/// How `-D` and its long forms list each `$"..."`.
#[derive(Clone, Copy, PartialEq)]
pub enum Strings {
    Plain,
    /// As the entries of a catalog for gettext(1).
    Catalog,
}

/// An entry without a translation.
fn catalog_entry(text: &[u8]) -> Bytes {
    let mut entry = b"msgid ".to_vec();
    if text.contains(&b'\n') {
        entry.extend(b"\"\"\n");
    }
    for line in text
        .split_inclusive(|&b| b == b'\n')
        .chain(text.is_empty().then_some(text))
    {
        entry.push(b'"');
        for &byte in line {
            match byte {
                b'\n' => entry.extend(b"\\n"),
                b'"' | b'\\' => entry.extend([b'\\', byte]),
                _ => entry.push(byte),
            }
        }
        entry.extend(b"\"\n");
    }
    entry.extend(b"msgstr \"\"\n");
    entry
}

/// A descriptor to restore. It has no copy if the number was closed.
pub struct Saved {
    pub fd: i32,
    pub copy: Option<i32>,
    /// Whether exec closes it, as `fdflags` can have it.
    pub closes: bool,
    /// Whether the trace went there when a redirection closed it.
    pub traced: bool,
}

/// The positional parameters. A script often takes one after the other from a long list, so those
/// that are gone leave their places behind, until half of the places are such.
#[derive(Default)]
pub struct Parameters {
    all: Vec<Bytes>,
    gone: usize,
}

impl Parameters {
    /// Drop the first COUNT, which are there.
    pub fn shift(&mut self, count: usize) {
        for one in &mut self.all[self.gone..][..count] {
            *one = Bytes::new();
        }
        self.gone += count;
        if self.gone * 2 >= self.all.len() {
            self.all.drain(..self.gone);
            self.gone = 0;
        }
    }
}

impl From<Vec<Bytes>> for Parameters {
    fn from(all: Vec<Bytes>) -> Self {
        Self { all, gone: 0 }
    }
}

impl std::ops::Deref for Parameters {
    type Target = [Bytes];
    fn deref(&self) -> &[Bytes] {
        &self.all[self.gone..]
    }
}

#[test]
fn parameters_go_from_the_front() {
    let list: Vec<Bytes> = (0..100u8).map(|n| vec![n]).collect();
    let mut parameters = Parameters::from(list.clone());
    let mut gone = 0;
    for count in [0, 1, 1, 3, 40, 10, 0, 44, 1, 0] {
        parameters.shift(count);
        gone += count;
        assert_eq!(parameters[..], list[gone..]);
    }
}

pub struct Shell {
    pub program: &'static Program,
    /// Whether the program is bash.
    pub bash: bool,
    /// Whether it is dash, and what only that keeps.
    pub dash: bool,
    pub own: crate::dash::State,
    /// The working directory by the path that led to it, kept apart
    /// from `PWD`. There is none where nothing can name it.
    pub place: Option<Bytes>,
    /// The settings of `shopt`.
    pub toggles: Toggles,
    /// The compatibility level, such as 42 for that of bash 4.2.
    pub level: u8,
    /// The statuses of the last pipeline, for `PIPESTATUS`.
    pub statuses: Vec<i32>,
    /// Whether the last command stopped or was `exit`, which leaves `PIPESTATUS`
    /// as it was.
    pub halted: bool,
    /// The state of `RANDOM`.
    pub random: Cell<u64>,
    /// When the shell started, and what `SECONDS` was then.
    pub started: (Instant, i64),
    /// When the shell started, in seconds since the epoch.
    pub born: i64,
    /// How many subshells this process is inside.
    pub subshells: usize,
    /// The functions and files that run, the innermost last.
    pub calls: Vec<Call>,
    /// The value of `GLOBIGNORE`, if a command of this shell assigned it.
    pub ignored_names: Option<Bytes>,
    /// The arguments of the calls while `shopt -s extdebug` was on, each with
    /// the last argument first.
    pub arguments: Vec<Vec<Bytes>>,
    /// The parameters of the script in the same order, from when the script
    /// first wanted them.
    pub first_arguments: OnceCell<Vec<Bytes>>,
    /// The arrays that the arguments of the current commands assign. A word
    /// for one has the name, a NUL, a plus sign if it adds to the array, and
    /// the place in this list.
    pub compounds: Vec<Vec<Item>>,
    /// The ends of the pipes to process substitutions, which the command with
    /// the words closes.
    pub ends: Vec<Substitution>,
    pub coprocesses: Vec<crate::bash::Coprocess>,
    /// How many commands this shell read, for the prompt.
    pub entries: usize,
    /// Whether a typed command runs, which the history has already.
    pub runs_typed: bool,
    /// Whether a command of a list runs, so that one that begins now is inside it.
    pub inside: bool,
    /// Whether the commands of `PROMPT_COMMAND` run.
    pub prompts: bool,
    /// The command that runs, for `BASH_COMMAND`.
    pub running: Option<Rc<[u8]>>,
    /// Whether the action for DEBUG has run for the command that a child of
    /// a pipeline starts with.
    pub announced: bool,
    /// Whether this process was started for the command that it runs next.
    pub starts: bool,
    /// Whether the words of that command are expanded.
    pub outside: bool,
    /// The status from before the last `return`.
    pub before_return: i32,
    /// The line of the last `return`.
    pub returned: Option<usize>,
    /// The status that the last action of a trap ended with.
    pub trap_answer: i32,
    /// Whether the last `Unwind::Interrupt` is that of SIGINT.
    pub interrupted: bool,
    /// Whether it is that of `push`, in the copy.
    pub pushed: bool,
    /// The last word of the last command, for `$_`.
    pub last_word: Bytes,
    /// `$0`.
    pub name: Bytes,
    /// The name that the shell itself has while it runs a script.
    pub invoked: Option<Bytes>,
    /// The script, after BASH_ARGV0 changed the name.
    pub script: Option<Bytes>,
    /// What a message names: the script, or the file that `.` reads.
    pub source: Bytes,
    pub line: usize,
    /// The line of the command that failed, while the action for ERR runs. In
    /// `BASH_LINENO` it is that of each call there, so a function that writes
    /// messages can name it from any depth.
    pub failed_line: Option<usize>,
    /// Where the function begins whose commands run now. Not in a file that it reads.
    pub body_line: Option<usize>,
    /// The lines before the function that runs, which bash does not count for
    /// one that a command typed at a prompt calls. In a substitution, how far its text is ahead.
    pub lines_before: isize,
    /// How many lines of the command that is read are there.
    pub typed_lines: usize,
    pub parameters: Parameters,
    /// Whether `set` replaced them since the function or file began.
    pub replaced: bool,
    pub variables: Names<Variable>,
    /// Environment entries that are not variables, which pass through.
    pub foreign: Vec<CString>,
    pub functions: Names<Function>,
    pub aliases: BTreeMap<Bytes, Bytes>,
    pub options: Options,
    pub status: i32,
    pub pid: u32,
    pub background: Option<i32>,
    pub jobs: Jobs,
    /// Whether this process gives each job a group. `set -m` stays on in a
    /// subshell, which does not.
    pub control: bool,
    pub terminal: Terminal,
    /// While the processes of a job with the terminal start, the pipe whose end lets them begin.
    pub gate: Option<(io::PipeReader, io::PipeWriter)>,
    /// The source of the pipeline that runs, which names its job.
    pub text: Rc<[u8]>,
    pub traps: Traps,
    /// Inside a trap's action, the status from before it and the value that
    /// `returns` had.
    pub trapped: Option<(i32, usize)>,
    /// What a signal asked for while the shell read a line.
    pub unwind: Option<Unwind>,
    /// Why a part of an arithmetic expression failed, after its message.
    pub failed_part: Option<Unwind>,
    pub editing: Editing,
    /// The history of bash, and its editor of lines.
    pub past: Past,
    pub typing: Typing,
    /// What `complete` knows.
    pub specs: bu_prompt::rules::Specs,
    pub mail: Mail,
    /// The status of the last command substitution in this command.
    pub substituted: Option<i32>,
    /// Remembered command paths.
    pub hashed: BTreeMap<Bytes, Hashed>,
    numbers: RefCell<Localized<Numbers>>,
    times: RefCell<Localized<Times>>,
    collation: RefCell<Localized<Collation>>,
    places: RefCell<Localized<Option<Arc<Places>>>>,
    pub saved: Vec<Saved>,
    /// The files that commands come from, the innermost last.
    pub scripts: Vec<Script>,
    /// Whether the name of a job as a command sends it to the background.
    pub behind: bool,
    /// Where `popd` goes back to, the next one first.
    pub directories: Vec<Bytes>,
    /// The built-ins that `enable -n` took away.
    pub disabled: BTreeSet<Bytes>,
    /// The built-ins that `enable -f` turned on, and whether `-s` made them special ones.
    pub loaded: BTreeMap<&'static str, (&'static Loadable, bool)>,
    /// Where in `saved` the redirections of a command start for which the shell
    /// itself writes to the standard error from before them: a trace of `psh`,
    /// or how a process of the command died.
    pub trace_scope: Option<usize>,
    /// The assignments before a command while the trace shows it, and the number of the
    /// command. `PS4` itself does not see them, but its substitutions do.
    pub set_aside: Option<(u64, Vec<Layer>)>,
    /// Whether the assignments before a command are made.
    pub assigning: bool,
    /// How many functions and built-ins with redirections of their own run,
    /// and whether a command in them failed after `set -e`.
    pub redirected: usize,
    /// Whether this process is there for the command that runs, so that the
    /// redirections of that one stay.
    pub settles: bool,
    /// Whether the next command is all that a subshell has.
    pub sole: bool,
    /// Whether this process ends with the simple command that runs. In bash a program then
    /// takes its place, also when there is an action for ERR.
    pub apart: bool,
    pub failing: bool,
    /// `exec` without a command makes its redirections permanent.
    pub keeps_redirects: bool,
    pub loops: usize,
    /// Functions and `.` scripts, where `return` works.
    pub returns: usize,
    /// The functions that run, the innermost last.
    pub frames: Vec<Frame>,
    /// The variables that hide others, those of the latest command last.
    pub layers: Vec<Layer>,
    /// What the built-in that runs has from the assignments before it.
    pub given: Given,
    /// How many commands had assignments before them.
    pub commands: u64,
    /// Whether `set -e` is ignored, as in a condition.
    pub guarded: bool,
    /// Whether that was so when `eval` or `.` started. Then an error in its
    /// commands does not end the shell either.
    pub excused: bool,
    pub interactive: bool,
    /// Still true in an interactive shell's children, whose messages name no
    /// line.
    pub session: bool,
    /// Whether the shell started with `-p`, or for another user than the one
    /// that it runs as. The environment has no say then.
    pub guarded_start: bool,
    /// Whether the shell only lists its strings that have translations.
    pub strings: Option<Strings>,
    /// Whether this is a restricted shell whose startup files have run. It
    /// cannot leave its directory, its `PATH`, or its files.
    pub restricted: bool,
    /// Whether a built-in runs, and not a command that it runs in turn.
    pub in_builtin: bool,
    /// Whether the assignments that run are for a program alone.
    pub for_program: bool,
    /// `-c`, for the `$-` flags and the trace depth.
    pub from_string: bool,
    /// Whether this is a subshell of more than one command, whose status
    /// after an error does not depend on `from_string`.
    pub nested: bool,
    pub from_stdin: bool,
    /// Whether the shell still runs its startup files.
    pub starting: bool,
    /// Whether the files for the end of a login shell have run.
    pub logged_out: bool,
    /// How many times a trace repeats the first character of `PS4`.
    pub levels: usize,
    /// The descriptor that `BASH_XTRACEFD` names, if it is not standard error.
    trace_file: Option<i32>,
    /// Whether this is a command substitution, which does not say how its
    /// commands died.
    pub captured: bool,
    /// What a built-in writes in a substitution that needs no process.
    pub sink: RefCell<Option<Bytes>>,
    /// Whether the innermost subshell is a command or process substitution.
    pub substitutes: bool,
    /// How many turns of loops and commands of scripts there were.
    pub turns: u64,
    /// The last regular expression of `[[`.
    pub regex: Option<(Expression, bu_regex::Regex)>,
    /// The `OPTIND` that `getopts` left, and its place within a word.
    pub getopts: (Bytes, usize),
    stack: Stack,
}

/// How much of the stack the shell uses.
struct Stack {
    start: usize,
    most: Cell<usize>,
    /// The limits that programs get, while this shell has more.
    given: Cell<Option<[Option<u64>; 2]>>,
}

/// The usual limit, which is also the most that is used of a larger one.
const STACK: u64 = 8 << 20;
/// What deep recursion gets. Linux keeps at least 128 MiB below the stack
/// free for it.
#[cfg(target_os = "linux")]
const WIDE_STACK: u64 = 64 << 20;
/// The room below the deepest function for the expressions in it.
const CALL_ROOM: usize = 128 << 10;
/// The room below everything else for the calls that it makes.
const ROOM: usize = 1 << 20;

/// How much of a stack with this limit the shell uses.
fn stack_room(limit: Option<u64>) -> usize {
    let stack = limit.map_or(STACK, |soft| soft.min(STACK)) as usize;
    stack - (stack / 4).min(ROOM)
}

/// The address of a local variable, for the depth of the stack.
#[inline(never)]
fn stack_address() -> usize {
    let local = 0_u8;
    std::hint::black_box(&local) as *const u8 as usize
}

impl Shell {
    pub fn new(program: &'static Program, name: Bytes, parameters: Vec<Bytes>) -> Self {
        let stack = sys::limit(Limit::Stack).ok().and_then(|[soft, _]| soft);
        let mut options = [false; OPTIONS.len()];
        options[Opt::HashAll as usize] = true;
        options[Opt::BraceExpand as usize] = program.bash;
        options[Opt::Comments as usize] = program.bash;
        let pid = std::process::id();
        Self {
            program,
            bash: program.bash,
            dash: program.dash,
            own: crate::dash::State::default(),
            place: None,
            toggles: Toggles::default(),
            level: LEVEL,
            statuses: Vec::new(),
            halted: false,
            random: Cell::new(first_random(pid)),
            started: (Instant::now(), 0),
            born: crate::prompt::now(),
            subshells: 0,
            calls: Vec::new(),
            compounds: Vec::new(),
            ends: Vec::new(),
            coprocesses: Vec::new(),
            entries: 0,
            invoked: None,
            script: None,
            runs_typed: false,
            inside: false,
            prompts: false,
            running: None,
            announced: false,
            starts: false,
            outside: false,
            before_return: 0,
            returned: None,
            ignored_names: None,
            strings: None,
            restricted: false,
            guarded_start: false,
            in_builtin: false,
            for_program: false,
            trap_answer: 0,
            interrupted: false,
            pushed: false,
            arguments: Vec::new(),
            first_arguments: OnceCell::new(),
            last_word: Bytes::new(),
            source: name.clone(),
            name,
            line: 0,
            failed_line: None,
            body_line: None,
            lines_before: 0,
            typed_lines: 0,
            parameters: parameters.into(),
            replaced: false,
            variables: Names::default(),
            foreign: Vec::new(),
            functions: Names::default(),
            aliases: BTreeMap::new(),
            options,
            status: 0,
            pid,
            background: None,
            jobs: Jobs::default(),
            control: false,
            terminal: Terminal::default(),
            gate: None,
            text: Rc::default(),
            traps: Traps::new(program.dash),
            trapped: None,
            unwind: None,
            failed_part: None,
            editing: Editing::default(),
            past: Past::default(),
            typing: Typing::default(),
            specs: Default::default(),
            mail: Mail::default(),
            substituted: None,
            hashed: BTreeMap::new(),
            numbers: Default::default(),
            collation: Default::default(),
            places: Default::default(),
            times: Default::default(),
            saved: Vec::new(),
            scripts: Vec::new(),
            behind: false,
            directories: Vec::new(),
            disabled: BTreeSet::new(),
            loaded: BTreeMap::new(),
            trace_scope: None,
            set_aside: None,
            assigning: false,
            redirected: 0,
            settles: false,
            sole: false,
            apart: false,
            failing: false,
            keeps_redirects: false,
            loops: 0,
            returns: 0,
            frames: Vec::new(),
            layers: Vec::new(),
            given: Given::default(),
            commands: 0,
            guarded: false,
            excused: false,
            interactive: false,
            session: false,
            from_string: false,
            nested: false,
            from_stdin: false,
            starting: false,
            logged_out: false,
            levels: 0,
            trace_file: None,
            captured: false,
            sink: RefCell::new(None),
            substitutes: false,
            turns: 0,
            regex: None,
            getopts: (Vec::new(), 0),
            stack: Stack {
                start: stack_address(),
                most: Cell::new(stack_room(stack)),
                given: Cell::new(None),
            },
        }
    }

    pub fn option(&self, option: Opt) -> bool {
        self.options[option as usize]
    }
    pub fn is_set(&self, index: usize) -> bool {
        if self.bash && index == Opt::IgnoreEof as usize {
            // One from the environment counts only at a prompt.
            let own = self.variables.get(IGNORED_ENDS);
            return own.is_some_and(|own| self.interactive || !own.inherited);
        }
        self.options[index]
    }
    pub fn set_option(&mut self, index: usize, on: bool) {
        self.options[index] = on;
    }

    /// How many ends of the file in a row do not end the session. The option
    /// `ignoreeof` is a variable of bash, `IGNOREEOF`.
    pub fn ignored_ends(&self) -> usize {
        if !self.bash {
            return if self.option(Opt::IgnoreEof) {
                usize::MAX
            } else {
                0
            };
        }
        let value = self
            .variables
            .contains_key(IGNORED_ENDS)
            .then(|| self.value(IGNORED_ENDS));
        let number = value.map(|n| {
            std::str::from_utf8(&n.unwrap_or_default())
                .ok()?
                .parse()
                .ok()
        });
        number.map_or(0, |n| n.unwrap_or(10))
    }

    /// The options that this shell has.
    pub fn known_options(&self) -> &'static [(u8, &'static str)] {
        if self.bash {
            &OPTIONS
        } else {
            &OPTIONS[..POSIX_OPTIONS]
        }
    }

    /// Whether the shell differs from POSIX where bash does.
    pub fn lenient(&self) -> bool {
        self.bash && !self.option(Opt::Posix)
    }

    /// The value of `SECONDS`.
    pub fn seconds(&self) -> i64 {
        let (start, first) = self.started;
        first.wrapping_add(start.elapsed().as_secs() as i64)
    }
    pub fn start_seconds(&mut self, value: i64) {
        self.started = (Instant::now(), value);
    }

    /// The functions and files that run, the innermost first.
    pub fn call_names(&self) -> Vec<Bytes> {
        let inside = self.calls.iter().any(|call| call.name != b"source");
        if !inside {
            return Vec::new();
        }
        self.all_call_names()
    }
    pub fn all_call_names(&self) -> Vec<Bytes> {
        self.calls_with(|call| call.name.clone(), b"main".to_vec())
    }
    pub fn call_sources(&self) -> Vec<Bytes> {
        self.calls_with(|call| call.file.to_vec(), self.script().to_vec())
    }
    pub fn call_lines(&self) -> Vec<Bytes> {
        self.calls_with(|call| call.line.to_string().into(), b"0".to_vec())
    }
    /// The calls, and the script itself if there is one.
    fn calls_with(&self, get: impl Fn(&Call) -> Bytes, script: Bytes) -> Vec<Bytes> {
        let own = !self.from_string && !self.from_stdin;
        let calls = self.calls.iter().rev().map(get);
        calls.chain(own.then_some(script)).collect()
    }

    /// The arguments of each call, the innermost first, for `BASH_ARGC` and
    /// `BASH_ARGV`.
    pub fn argument_stack(&self) -> impl Iterator<Item = &Vec<Bytes>> {
        let first = if self.frames.is_empty() {
            let all = || self.parameters.iter().rev().cloned().collect();
            Some(self.first_arguments.get_or_init(all))
        } else if self.acts_as(44) {
            // A function that asks first finds a script without arguments.
            Some(self.first_arguments.get_or_init(Vec::new))
        } else {
            self.first_arguments.get()
        };
        self.arguments.iter().rev().chain(first)
    }

    /// Remember the arguments of a call, if a debugger wants them.
    pub fn count_arguments(&mut self, words: &[Bytes]) -> bool {
        let counts = self.toggles.is(Toggle::ExtDebug);
        if counts {
            self.arguments.push(words.iter().rev().cloned().collect());
        }
        counts
    }

    /// The script, also after BASH_ARGV0 changed `$0`.
    fn script(&self) -> &[u8] {
        self.script.as_ref().unwrap_or(&self.name)
    }

    /// The file that commands are from now.
    pub fn file(&self) -> Rc<[u8]> {
        match self.calls.last() {
            Some(call) => call.file.clone(),
            None if self.from_string => (*b"environment").into(),
            None if self.from_stdin => (*b"main").into(),
            None => self.script().into(),
        }
    }

    /// The value of `$-`.
    pub fn flags(&self) -> Bytes {
        if self.dash {
            return crate::dash::options::flags(self);
        }
        let mut flags: Bytes = OPTIONS
            .into_iter()
            .zip(self.options)
            .filter(|((letter, _), on)| *on && *letter != 0)
            .map(|((letter, _), _)| letter)
            .collect();
        flags.extend(self.restricted.then_some(b'r'));
        flags.extend(self.interactive.then_some(b'i'));
        flags.sort_unstable_by_key(|letter| (letter.is_ascii_uppercase(), *letter));
        flags.extend(self.from_string.then_some(b'c'));
        flags.extend(self.from_stdin.then_some(b's'));
        flags
    }

    /// Begin the restrictions, which last as long as the shell.
    pub fn restrict(&mut self) {
        self.restricted = true;
        for name in ["SHELL", "PATH", "HISTFILE", "ENV", "BASH_ENV"] {
            self.variable(name.as_bytes()).readonly = true;
        }
    }

    /// Whether a restricted shell refuses something, with the message.
    pub fn refuses(&self, what: &[u8]) -> bool {
        if self.restricted {
            self.error_about(what, "restricted");
        }
        self.restricted
    }

    /// Count one shell less while another program takes this one's place.
    /// The result is the variable as it was.
    pub fn step_down(&mut self) -> Option<Variable> {
        let level = self.value(b"SHLVL").unwrap_or_default();
        let level = std::str::from_utf8(&level).ok();
        let level = level.and_then(|n| n.parse::<i64>().ok()).unwrap_or(0);
        let shown = Variable {
            export: true,
            ..Variable::new((level - 1).max(0).to_string().into())
        };
        self.variables.insert(b"SHLVL".to_vec(), shown)
    }

    /// Import the environment and set the variables a shell starts with.
    pub fn start_environment(&mut self) {
        use std::os::unix::ffi::OsStringExt;
        for (name, value) in std::env::vars_os() {
            let (name, value) = (name.into_vec(), value.into_vec());
            if is_name(&name) {
                let variable = Variable {
                    export: true,
                    inherited: true,
                    ..Variable::new(value)
                };
                self.variables.insert(name, variable);
            } else if !self.dash && !self.import_function(&name, &value) {
                self.refuse_function(&name, &value);
                self.foreign
                    .extend(CString::new([&name[..], b"=", &value].concat()));
            }
        }
        self.set_startup_variables();
        if self.bash {
            let file = self.value(b"BASH_XTRACEFD");
            self.move_trace(file.as_deref());
        }
        if ["LOCPATH", "PATH_LOCALE"].map(std::env::var_os) != [None, None] {
            // They can be relative to this directory, which the shell can leave.
            let _ = (self.numbers(), self.times());
            let _ = (self.collation(), self.places());
        }
    }

    /// Set the variables that a shell starts with.
    pub fn set_startup_variables(&mut self) {
        let (real, effective) = bu_sys::user_ids();
        let prompt: &[u8] = match effective {
            _ if self.bash => b"\\s-\\v\\$ ",
            0 => b"# ",
            _ => b"$ ",
        };
        self.set_default("IFS", b" \t\n");
        self.set_default("OPTIND", b"1");
        self.variable(b"OPTIND").integer = self.bash;
        if !self.variables.contains_key(&b"PATH"[..]) {
            // That of bash has the current directory too, where anyone could
            // have put a program.
            let path: &[u8] = if self.bash {
                b"/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin"
            } else if self.dash {
                crate::dash::PATH
            } else {
                crate::builtins::STANDARD_PATH
            };
            self.set_default("PATH", path);
        }
        self.set_default("PPID", sys::parent_id().to_string().as_bytes());
        // Scripts test PS1 to see whether a user is there.
        let prompts = [("PS4", &b"+ "[..]), ("PS1", prompt), ("PS2", b"> ")];
        let all = self.interactive || self.dash;
        let count = if all { prompts.len() } else { 1 };
        if self.bash && !self.interactive {
            // Scripts, and what they start, see that nobody is there.
            self.variables.remove(&b"PS1"[..]);
            self.variables.remove(&b"PS2"[..]);
        }
        for (name, value) in &prompts[..count] {
            // A raised privilege must not run text from the environment. A
            // program that raised its own can have both numbers of root, so
            // root never takes the prompt of a trace from there.
            let raised = real != effective || effective == 0 && *name == "PS4" && !self.dash;
            if raised || self.value(name.as_bytes()).is_none() {
                self.variable(name.as_bytes()).value = Value::Text(value.to_vec());
            }
        }
        if self.bash {
            self.set_bash_variables();
        }
        // Keep an inherited PWD that names this directory without dots.
        let inherited = self.value(b"PWD").filter(|pwd| is_current(pwd));
        let pwd = inherited.or_else(|| {
            use std::os::unix::ffi::OsStringExt;
            match std::env::current_dir() {
                Ok(pwd) => Some(pwd.into_os_string().into_vec()),
                Err(error) => {
                    if self.bash {
                        crate::directory::lost("shell-init", &error);
                    }
                    None
                }
            }
        });
        self.place.clone_from(&pwd);
        match pwd {
            Some(pwd) => {
                let variable = self.variable(b"PWD");
                variable.value = Value::Text(pwd);
                variable.export = true;
            }
            // bash leaves the inherited value as it is.
            None if self.bash => {}
            None => drop(self.variables.remove(&b"PWD"[..])),
        }
    }

    pub fn set_default(&mut self, name: &str, value: &[u8]) {
        let variable = Variable::new(value.to_vec());
        self.variables.insert(name.into(), variable);
    }

    pub fn variable(&mut self, name: &[u8]) -> &mut Variable {
        self.variables.entry(name.to_vec()).or_default()
    }

    /// What a locale says, by the variables of the shell itself. CATEGORY is
    /// the variable of it, and LOAD reads the files.
    fn localized<T>(
        &self,
        kept: &RefCell<Localized<T>>,
        category: &str,
        load: impl Fn(&bu_nls::Variables, Reader) -> T,
    ) -> Rc<T> {
        let set = |name: &str| {
            let variable = self.variables.get(name.as_bytes())?;
            Some((OsStr::from_bytes(variable.text()?), variable.inherited))
        };
        let find = |name: &str| set(name).map(|(value, own)| (value.to_owned(), own));
        let keys = ["LC_ALL", category, "LANG", "LOCPATH", "PATH_LOCALE"];
        let is_same = |(of, key): (&Option<(OsString, bool)>, &str)| {
            of.as_ref().map(|(value, own)| (&value[..], *own)) == set(key)
        };
        let mut kept = kept.borrow_mut();
        match &*kept {
            Some((of, value)) if of.iter().zip(keys).all(is_same) => value.clone(),
            _ => {
                let names = keys.map(find);
                // The environment of the process stays as it was at the start,
                // and has the other categories too.
                let started = |key: &str| std::env::var_os(key);
                let value = if names == keys.map(|key| Some((started(key)?, true))) {
                    load(&started, Reader::ShellStart)
                } else {
                    load(&|key| Some(find(key)?.0), Reader::Shell)
                };
                let value = Rc::new(value);
                *kept = Some((names, value.clone()));
                value
            }
        }
    }

    /// How numbers are written.
    pub fn numbers(&self) -> Rc<Numbers> {
        self.localized(&self.numbers, "LC_NUMERIC", Numbers::of)
    }

    /// The names and the formats of dates.
    pub fn times(&self) -> Rc<Times> {
        self.localized(&self.times, "LC_TIME", Times::of)
    }

    /// How texts are ordered.
    pub fn collation(&self) -> Rc<Collation> {
        self.localized(&self.collation, "LC_COLLATE", Collation::of)
    }

    /// Where the characters are for the ranges of a regular expression.
    pub fn places(&self) -> Rc<Option<Arc<Places>>> {
        self.localized(&self.places, "LC_COLLATE", bu_nls::places)
    }

    /// What a character is, by the variables of the shell itself.
    pub fn charset(&self) -> Charset {
        if self.dash {
            return Charset::Bytes;
        }
        Charset::named(|name| self.variables.get(name.as_bytes())?.text())
    }

    /// Whether `set -e` ends the shell at an error here.
    pub fn watched(&self) -> bool {
        self.option(Opt::ErrExit) && !self.excused
    }

    /// The status of an error that ends the shell. Where bash is lenient it
    /// ends the line, but after `set -e` the shell, also in a condition.
    pub fn abort(&mut self) -> Unwind {
        let ends = self.lenient() && self.watched();
        match self.discard() {
            Unwind::Discard if ends => Unwind::Exit,
            unwind => unwind,
        }
    }

    /// The same for an error that `set -e` does not watch, such as one of
    /// arithmetic.
    pub fn discard(&mut self) -> Unwind {
        // The reference reports 127 for `-c`, which here means only that a
        // command was not found.
        self.status = if self.dash { TROUBLE.into() } else { 1 };
        if self.lenient() {
            Unwind::Discard
        } else {
            Unwind::Abort
        }
    }

    /// The error of a subscript or of the value of an integer.
    pub fn restart(&mut self) -> Unwind {
        match self.discard() {
            Unwind::Discard => Unwind::Restart,
            unwind => unwind,
        }
    }

    /// End a command after an error whose message is written, in a part of
    /// its expression.
    pub fn fail_part(&mut self) -> Unwind {
        let kept = self.failed_part.take();
        kept.unwrap_or_else(|| self.abort())
    }

    /// Go on after an error whose message is written, unless `set -e` ends
    /// the shell.
    pub fn pass_error(&mut self) -> Flow {
        let status = self.status;
        match self.abort() {
            Unwind::Exit => Err(Unwind::Exit),
            _ => {
                self.status = status;
                Ok(())
            }
        }
    }

    /// The same for `${name?}` and `set -u`, which end a script of bash too.
    pub fn fail_expansion(&mut self) -> Unwind {
        if self.lenient() && self.starting {
            return self.restart();
        }
        let unwind = self.abort();
        if self.lenient() && !self.interactive {
            // With `set -e` it is the status of a command that failed.
            let failed = matches!(unwind, Unwind::Exit);
            let first = self.from_string && !self.nested && !failed;
            self.status = match self.trapped.filter(|_| self.traps.exiting && !failed) {
                // In the action for EXIT it changes nothing of how the script ended.
                Some((status, _)) => status,
                None if first => 127,
                None => 1,
            };
            (self.statuses, self.halted) = (vec![1], true);
            return Unwind::Exit;
        }
        unwind
    }

    /// The same for a variable that is not set, after `set -u`. It ends the shell as `exit`
    /// does, so that the action for EXIT has the function that runs. It also has its variables
    /// when KEEPS says so, as for arithmetic, or after `set -e`.
    pub fn fail_unset(&mut self, keeps: bool) -> Unwind {
        let unwind = self.fail_expansion();
        if self.bash && matches!(unwind, Unwind::Exit) && self.ends_in_place() {
            if self.subshells == 0 && !keeps && !self.option(Opt::ErrExit) {
                self.drop_layers(0);
            }
            self.run_exit_action();
        }
        unwind
    }

    /// An error of an expansion that ends the line in POSIX mode as well.
    pub fn fail_line(&mut self) -> Unwind {
        match self.abort() {
            Unwind::Abort if self.bash && !self.watched() => Unwind::Discard,
            unwind => unwind,
        }
    }

    /// The error of an expansion that has no meaning.
    pub fn fail_substitution(&mut self) -> Unwind {
        // Up to bash 4.3 it ended no script in POSIX mode either.
        if self.acts_as(43) {
            self.fail_line()
        } else {
            self.abort()
        }
    }

    /// Write a message to standard error, naming the script and line.
    pub fn error(&self, message: &[u8]) {
        self.error_text(&self.located(message));
    }

    /// What a message names. Commands that come from no file have the name
    /// that BASH_ARGV0 gives.
    pub fn shown_source(&self) -> &[u8] {
        let named = self.calls.is_empty() && self.scripts.is_empty();
        if named && (self.from_string || self.from_stdin) {
            &self.name
        } else {
            &self.source
        }
    }

    /// A message with the name of the script and the line.
    pub fn located(&self, message: &[u8]) -> Bytes {
        if self.dash {
            return crate::dash::located(self, message);
        }
        let own = self.bash && self.session;
        let mut text = if own {
            self.short_name()
        } else {
            self.shown_source()
        }
        .to_vec();
        // Before the first line, bash names none.
        if !self.session && !(self.bash && self.line == 0) {
            let start = if self.toggles.is(Toggle::GnuErrors) && !self.in_builtin {
                ":"
            } else {
                ": line "
            };
            text.extend(format!("{start}{}", self.line).as_bytes());
        }
        text.extend(b": ");
        text.extend(message);
        text.push(b'\n');
        text
    }

    /// The name of the shell without its folder.
    pub fn short_name(&self) -> &[u8] {
        let name = self.invoked.as_ref().unwrap_or(&self.name);
        let start = name.iter().rposition(|&b| b == b'/');
        &name[start.map_or(0, |slash| slash + 1)..]
    }

    pub fn error_text(&self, text: &[u8]) {
        // A failure of standard error itself cannot be reported there.
        let _ = write_all(2, text);
    }

    /// Whether the command that runs is one that the user typed, and not one
    /// of a file or of a subshell.
    pub fn is_typed(&self) -> bool {
        self.interactive && !self.starting && self.scripts.is_empty() && self.subshells == 0
    }

    /// Tell the user at a prompt that the shell ends.
    pub fn say_exit(&self) {
        let ends = self.logged_out || self.traps.exits();
        if self.bash && (self.starting || self.prompts || ends || !self.scripts.is_empty()) {
            return;
        }
        let login = self.bash && self.toggles.is(Toggle::LoginShell);
        self.error_text(if login { b"logout\n" } else { b"exit\n" });
    }

    pub fn error_about(&self, subject: &[u8], reason: &str) {
        // The variable that `local -n x=x` refers to has a NUL in its name.
        let subject: Bytes = subject.iter().copied().filter(|&b| b != 0).collect();
        self.error(&[&subject[..], b": ", reason.as_bytes()].concat());
    }

    /// Show a command for `set -x`, after the expanded `PS4`.
    pub fn trace(&mut self, words: &[u8]) -> Flow {
        let status = self.status;
        self.set_option(Opt::XTrace as usize, false);
        let prompt = self.value(b"PS4").unwrap_or_default();
        let prompt = if self.bash {
            self.expand_shown_prompt(prompt)
        } else {
            self.expand_prompt(prompt)
        };
        self.set_option(Opt::XTrace as usize, true);
        self.status = status;
        let mut text = prompt?;
        // The reference repeats the first character for each level.
        if let Some(&first) = text.first().filter(|_| !self.dash) {
            text.splice(0..0, std::iter::repeat_n(first, self.levels));
        }
        text.extend(words);
        text.push(b'\n');
        match self.trace_file {
            // As in `error_text`, a failure cannot be reported.
            Some(file) => drop(write_all(file, &text)),
            None => self.outer_error_text(&text),
        }
        Ok(())
    }

    /// Follow a new value of `BASH_XTRACEFD`, or its end.
    pub fn move_trace(&mut self, value: Option<&[u8]>) {
        let value = value.filter(|value| !value.is_empty());
        let number = value.map(<[u8]>::trim_ascii_start);
        let file = number.and_then(|number| std::str::from_utf8(number).ok()?.parse().ok());
        if file.is_some() && file == self.trace_file {
            return;
        }
        if let Some(value) = value {
            let wrong = match file.map(bu_sys::shell::access) {
                Some(Ok((_, false))) => Some("cannot open as FILE"),
                Some(Ok(_)) if file.is_some_and(|file| self.unusable(file).is_ok()) => None,
                _ => Some("invalid value for trace file descriptor"),
            };
            if let Some(wrong) = wrong {
                let name = [b"BASH_XTRACEFD: ", value].concat();
                self.error_about(&name, wrong);
                return;
            }
        }
        // What a redirection had closed before this value no longer counts.
        for saved in &mut self.saved {
            saved.traced = false;
        }
        // Standard error has a way of its own.
        let new = file.filter(|file| *file != 2);
        // The end of the variable closes the old one, and another number leaves it open. By
        // now the number can be one of the shell's own.
        if let Some(old) = std::mem::replace(&mut self.trace_file, new) {
            if value.is_none() && self.unusable(old).is_ok() {
                bu_sys::shell::close(old);
            }
        }
    }

    /// Trace to standard error again when a redirection closed the descriptor of the trace,
    /// also after that redirection has ended. `restore_apart` takes this back.
    pub fn lose_trace(&mut self, closed: i32) {
        if self.trace_file == Some(closed) {
            self.trace_file = None;
            if let Some(saved) = self.saved.last_mut() {
                saved.traced = true;
            }
        }
    }

    /// Undo the redirections made since `scope` for a process of its own. In bash they were
    /// never those of the shell, so its trace goes where it went, also if they closed that.
    pub fn restore_apart(&mut self, scope: usize) {
        let mut own = self.saved.iter().skip(scope);
        let traced = own.find(|saved| saved.traced).map(|saved| saved.fd);
        self.restore(scope);
        self.trace_file = traced.or(self.trace_file);
    }

    /// Write to the standard error that the command itself does not have, if
    /// it has redirections.
    pub fn outer_error_text(&self, text: &[u8]) {
        let own = self.trace_scope.and_then(|scope| self.saved.get(scope..));
        match own.and_then(|own| own.iter().find(|saved| saved.fd == 2)) {
            // As in `error_text`, a failure cannot be reported.
            Some(Saved { copy, .. }) => drop(copy.map(|copy| write_all(copy, text))),
            None => self.error_text(text),
        }
    }

    pub fn trace_words(&mut self, words: &[Bytes]) -> Flow {
        if self.dash {
            return crate::dash::trace_words(self, words);
        }
        let mut text = Vec::new();
        for (i, word) in words.iter().enumerate() {
            if i > 0 {
                text.push(b' ');
            }
            // The elements of an array have a trace of their own.
            let name = word.split(|&b| b == 0).next();
            text.extend(self.traced(name.unwrap_or(word)));
        }
        self.trace(&text)
    }

    /// Text as a word that reads back as the same. Only psh leaves control
    /// characters as they are.
    pub fn quoted(&self, text: &[u8]) -> Bytes {
        if self.lenient() && quote::has_controls(text, self.charset()) {
            return quote::ansi(text, self.charset());
        }
        quote::word(text)
    }

    /// The same for a trace, where a word that needs quotes anyway shows its
    /// control characters as they are.
    fn traced(&self, text: &[u8]) -> Bytes {
        if quote::is_plain(text) {
            self.quoted(text)
        } else {
            quote::single(text)
        }
    }

    /// The value of an assignment for a trace. In bash nothing stands for an
    /// empty one.
    pub fn assigned(&self, text: &[u8]) -> Bytes {
        if text.is_empty() && self.bash || self.dash {
            return text.to_vec();
        }
        self.traced(text)
    }

    /// Close the shell's own descriptors, which only this process needs.
    pub fn close_own(&mut self) {
        for saved in std::mem::take(&mut self.saved) {
            if let Some(copy) = saved.copy {
                sys::close(copy);
            }
        }
        self.scripts.clear();
    }

    /// Close the pipes to the coprocesses, which only the shell itself has.
    pub fn leave_coprocesses(&mut self) {
        let coprocesses = std::mem::take(&mut self.coprocesses);
        for fd in coprocesses.iter().flat_map(|own| own.ends).flatten() {
            sys::close(fd);
        }
    }

    /// Become the copy that runs a subshell. With `muted`, the keyboard does
    /// not reach it.
    pub fn enter_child(&mut self, muted: bool) {
        // A copy of a pipe's end would keep its reader waiting.
        self.close_own();
        self.trace_scope = None;
        let kept = self.kept_traps(false);
        self.traps.enter_child(muted, self.bash, &kept);
        self.traps.forget_all();
        self.interactive = false;
        self.control = false;
        self.terminal = Terminal::default();
        self.jobs.nest(self.dash);
        (self.jobs.ends, self.jobs.only) = (0, None);
        self.forget_loops();
        self.trapped = None;
        self.redirected = 0;
        self.substitutes = false;
        self.subshells += usize::from(!std::mem::take(&mut self.outside));
        self.random.set(first_random(std::process::id()));
    }

    /// Leave the loops around a subshell out of what `break` can end.
    pub fn forget_loops(&mut self) {
        // In dash, and up to bash 4.4, it ends the subshell.
        if !self.dash && !self.acts_as(44) {
            self.loops = 0;
        }
    }

    /// Close the ends of pipes to process substitutions that came since.
    pub fn close_ends(&mut self, since: usize) {
        for end in self.ends.drain(since..) {
            if let Substitution::Open(fd) = end {
                sys::close(fd);
            }
        }
    }
}

/// Where a shell's random numbers start. They only need to differ between
/// processes, and `SRANDOM` has the numbers that nobody can guess.
fn first_random(pid: u32) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap_or_default();
    (now.as_micros() as u64 ^ u64::from(pid) << 16) % 0x7fff_fffe + 1
}

/// Whether an absolute path without dot components is the current directory.
pub fn is_current(pwd: &[u8]) -> bool {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(pwd));
    let plain = pwd.starts_with(b"/")
        && !pwd
            .split(|&b| b == b'/')
            .any(|part| part == b"." || part == b"..");
    let id = |path| std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    plain && id(path).is_some_and(|own| Some(own) == id(std::path::Path::new(".")))
}

pub fn write_all(fd: i32, text: &[u8]) -> io::Result<()> {
    struct Number(i32);
    impl Write for Number {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            sys::write(self.0, bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    Number(fd).write_all(text)
}

impl Shell {
    /// Act on signals that interrupted the reading of a command. An error
    /// means that the command is not wanted any more, and `unwind` says why.
    pub fn attend(&mut self) -> io::Result<()> {
        let interrupt = self.interactive && self.traps.interrupting() == Some(SIGINT);
        if interrupt && self.traps.traps_interrupt() {
            self.error_text(b"\n");
        }
        let result = self.run_traps();
        self.unwind = match result {
            Err(unwind) => Some(unwind),
            Ok(()) => interrupt.then_some(Unwind::Interrupt),
        };
        match self.unwind {
            Some(_) => Err(io::ErrorKind::Interrupted.into()),
            None => Ok(()),
        }
    }

    /// Run the actions that waited for the user to enter this line, which come before its
    /// commands.
    pub fn entered(&mut self, line: Bytes) -> io::Result<Bytes> {
        if let Err(unwind) = self.run_traps() {
            self.unwind = Some(unwind);
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(line)
    }

    /// The expanded prompt. One that cannot be expanded must not end the
    /// session.
    pub fn prompt(&mut self, first: bool) -> Bytes {
        let prompt = self.value(if first { b"PS1" } else { b"PS2" });
        let prompt = prompt.unwrap_or_default();
        let prompt = if self.bash {
            self.expand_shown_prompt(prompt)
        } else {
            self.expand_prompt(prompt)
        };
        let prompt = prompt.unwrap_or_default();
        if first && !self.lenient() && !self.dash && prompt.contains(&b'!') {
            return self.number_prompt(&prompt);
        }
        prompt
    }

    /// Replace `!` with the number of the next command, and `!!` with `!`.
    /// POSIX lets this come after the other expansions, so that a command in
    /// the prompt can use `!`.
    fn number_prompt(&mut self, prompt: &[u8]) -> Bytes {
        let number = if self.bash {
            self.history_number(true)
        } else {
            self.open_history();
            self.history().numbers().end
        };
        let number = number.to_string();
        let mut out = Vec::new();
        let mut bytes = prompt.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            if b == b'!' && bytes.next_if_eq(&b'!').is_none() {
                out.extend(number.as_bytes());
            } else {
                out.push(b);
            }
        }
        out
    }

    /// Read a line that the terminal edits, if there is one.
    pub fn read_plain(&mut self, first: bool) -> io::Result<Option<Bytes>> {
        let notify = first && self.notifies();
        if self.interactive {
            self.traps.watch_children();
        }
        let mut prompts = self.interactive;
        loop {
            let seen = self.traps.arrivals();
            if prompts {
                if first && self.dash {
                    crate::dash::before_prompt(self);
                } else if first && !self.bash {
                    self.notify();
                }
                let prompt = self.plain_prompt(first);
                self.error_text(&prompt);
            }
            let line = if !self.interactive {
                Ok(())
            } else if self.has_news(notify) {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                // What is there after a signal was typed after it, and is for the next prompt.
                let signal = io::ErrorKind::Interrupted;
                let key = self.traps.wait_input(seen);
                key.and_then(|()| match self.traps.interrupting() {
                    Some(_) => Err(signal.into()),
                    None => Ok(()),
                })
            };
            // The rest of a line that the terminal has edited is there, too.
            let stops = || notify || self.traps.interrupting().is_some();
            match line.and_then(|()| read_until(b'\n', stops)) {
                Ok((line, _)) if line.is_empty() => return Ok(None),
                Ok((line, _)) => return self.entered(line).map(Some),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
            let news = self.collect(notify);
            prompts = !news.is_empty();
            if prompts {
                self.error_text(&[b"\n", &news[..]].concat());
            }
            // The action for the end of a child waits until the user has entered the line.
            if self.traps.interrupting().is_some() {
                self.attend()?;
            }
        }
    }
}

impl Host for Shell {
    fn found_string(&mut self, line: usize, text: &[u8]) {
        let written = if self.strings == Some(Strings::Catalog) {
            let place = if self.from_string {
                b"-c"
            } else {
                &self.source[..]
            };
            let place = [b"#: ", place, format!(":{line}\n").as_bytes()].concat();
            [place, catalog_entry(text)].concat()
        } else {
            [b"\"", text, b"\"\n"].concat()
        };
        let _ = crate::builtins::write_out(self, b"bash", &written);
    }

    fn dialect(&self) -> Dialect {
        Dialect {
            bash: self.bash,
            groups: self.toggles.is(Toggle::ExtGlob),
            late_groups: self.acts_as(51) && !self.toggles.is(Toggle::ExtGlob),
            braces: self.option(Opt::BraceExpand),
            tildes: self.lenient(),
            inner_quotes: self.lenient() && self.toggles.is(Toggle::ExtQuote),
            literal: self.toggles.is(Toggle::NoExpandTranslation),
            lists: self.strings.is_some(),
            no_comments: self.bash
                && self.interactive
                && !self.option(Opt::Comments)
                && self.scripts.is_empty()
                && self.trapped.is_none()
                && !self.prompts,
            time_command: !self.lenient() && !self.acts_as(41),
            // At 42 these two count only when the text is expanded.
            hiding: self.lenient() || self.acts_as(41),
            kept_quotes: false,
            texts: self.dash && (self.interactive || self.option(Opt::Monitor)),
            charset: if self.bash {
                self.charset()
            } else {
                Charset::default()
            },
        }
    }

    fn has_aliases(&self) -> bool {
        !self.aliases.is_empty() && (!self.lenient() || self.toggles.is(Toggle::ExpandAliases))
    }

    fn alias(&self, name: &[u8]) -> Option<Bytes> {
        self.aliases
            .get(name)
            .filter(|_| self.has_aliases())
            .cloned()
    }

    fn read_line(&mut self, first: bool, starts: bool) -> io::Result<Option<Bytes>> {
        if self.bash {
            // PS2 is on the line that it asks for.
            let line = self.line;
            if first {
                self.typed_lines = 0;
            }
            self.line += self.typed_lines;
            let read = self.read_command(first, starts);
            self.line = line;
            if let Ok(Some(lines)) = &read {
                self.typed_lines += lines.iter().filter(|&&b| b == b'\n').count();
            }
            read
        } else if self.dash && !self.interactive {
            crate::dash::read_block(self)
        } else if self.dash {
            crate::dash::read_typed(self, first)
        } else if self.interactive && self.can_edit() {
            self.read_edited(first)
        } else {
            self.read_plain(first)
        }
    }

    fn read_script(&mut self, starts: bool) -> io::Result<Option<Bytes>> {
        loop {
            let mut line = Vec::new();
            if !self.script_line(&mut line)? {
                return Ok(None);
            }
            if let Some(line) = self.keep_line(starts, line) {
                return Ok(Some(line));
            }
        }
    }

    fn add_script(&mut self, to: &mut Bytes) -> Option<io::Result<bool>> {
        (!self.keeps_lines()).then(|| self.script_line(to))
    }

    fn text_line(&mut self, starts: bool, line: Bytes) -> Option<Bytes> {
        self.keep_line(starts, line)
    }

    fn repeat_line(&mut self, starts: bool, line: &[u8]) {
        if self.bash {
            self.error_text(line);
            // They go in the history also while that is off.
            self.record_as(starts, line, true);
        }
    }

    fn line_read(&mut self, line: &[u8]) {
        if self.option(Opt::Verbose) {
            self.error_text(line);
        }
    }

    fn is_saved(&self, lines: &[u8]) -> bool {
        if self.bash {
            return false;
        }
        let command = lines.strip_suffix(b"\n").unwrap_or(lines);
        let history = self.history();
        let mut numbers = history.numbers();
        command.contains(&b'\n') && numbers.any(|n| history.command_at(n) == Some(command))
    }

    fn warn(&mut self, line: usize, message: &[u8]) {
        let line = std::mem::replace(&mut self.line, line);
        self.error(message);
        self.line = line;
    }

    fn deep(&self) -> bool {
        self.lacks_stack(0)
    }
}

impl Shell {
    /// Whether one more function no longer fits on the stack.
    pub fn is_too_deep(&self) -> bool {
        self.lacks_stack(CALL_ROOM)
    }

    /// Count from where the stack of another shell in this process starts.
    pub fn share_stack(&mut self, outer: &Self) {
        self.stack.start = outer.stack.start;
    }

    fn lacks_stack(&self, room: usize) -> bool {
        let used = self.stack.start.abs_diff(stack_address()) + room;
        used > self.stack.most.get() && !(self.widen_stack() && used <= self.stack.most.get())
    }

    /// Take a larger stack, which the kernel gives as it is used.
    #[cfg(target_os = "linux")]
    fn widen_stack(&self) -> bool {
        let Ok(given @ [soft, hard]) = sys::limit(Limit::Stack) else {
            return false;
        };
        let wide = hard.map_or(WIDE_STACK, |hard| hard.min(WIDE_STACK));
        if self.stack.given.get().is_some() || soft.is_some_and(|soft| soft < STACK) {
            return false;
        }
        let small = soft.is_some_and(|soft| soft < wide);
        if small && sys::set_limit(Limit::Stack, [Some(wide), hard]).is_err() {
            return false;
        }
        self.stack.given.set(Some(given));
        self.stack.most.set(wide as usize - ROOM);
        true
    }

    #[cfg(not(target_os = "linux"))]
    fn widen_stack(&self) -> bool {
        false
    }

    /// A limit as the programs of the shell have it.
    pub fn limit(&self, which: Limit) -> io::Result<[Option<u64>; 2]> {
        match self.stack.given.get() {
            Some(given) if matches!(which, Limit::Stack) => Ok(given),
            _ => sys::limit(which),
        }
    }

    pub fn set_limit(&self, which: Limit, next: [Option<u64>; 2]) -> io::Result<()> {
        if !matches!(which, Limit::Stack) {
            return sys::set_limit(which, next);
        }
        let [soft, hard] = next;
        if self.stack.given.get().is_some() && soft.is_some() {
            // The shell itself stays as deep as it is.
            let own = [sys::limit(which)?[0], hard];
            sys::set_limit(which, own)?;
            self.stack.given.set(Some(next));
            return Ok(());
        }
        sys::set_limit(which, next)?;
        self.stack.most.set(stack_room(soft));
        Ok(())
    }

    /// Whether the limit of the stack is not the one that the shell was given.
    pub fn is_stack_wide(&self) -> bool {
        self.stack.given.get().is_some()
    }

    /// Go back to the limit of the stack that the shell was given, for a
    /// program that takes its place.
    pub fn restore_stack(&self) {
        if let Some(given) = self.stack.given.take() {
            // It was the limit before, so it can be again.
            let _ = sys::set_limit(Limit::Stack, given);
            self.stack.most.set(stack_room(given[0]));
        }
    }
}
