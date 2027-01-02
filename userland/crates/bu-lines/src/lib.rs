//! Byte-oriented line editing for ed, ex and the visual editor.
//! Commands and addresses follow POSIX.1-2024 ed/ex. GNU ed(1) and the
//! Linux captures in the command suites specify the extra switches.
#![forbid(unsafe_code)]
mod access;
mod address;
mod alike;
mod arguments;
mod assertions;
mod browse;
mod buffer;
mod buffers;
mod builtin;
mod calls;
pub mod classes;
pub mod colors;
mod columns;
mod coming;
pub mod command_line;
mod commands;
pub mod comments;
mod compare;
mod compilers;
mod confirm;
mod cycles;
mod digraphs;
mod disk;
pub mod display;
mod editing;
mod encoding;
mod endings;
mod ends;
mod errorformat;
mod errors;
mod events;
mod expression;
mod extended;
mod file;
mod files;
mod find;
mod folders;
mod folds;
mod format;
mod functions;
mod further;
mod fuzzy;
mod help;
mod here;
mod histories;
mod includes;
mod infos;
mod interrupt;
mod jobs;
mod journal;
mod json;
mod keymap;
mod kinds;
mod known;
mod library;
mod lisp;
mod listeners;
mod lists;
mod locks;
mod maps;
mod memory;
pub mod menus;
mod messages;
mod modelines;
mod modifiers;
mod more;
mod names;
mod odds;
mod offers;
mod openers;
mod outside;
mod own;
pub mod pattern;
mod picks;
mod pieces;
mod plugins;
mod popups;
mod preview;
mod props;
mod recovery;
mod redirect;
mod replace;
mod script;
mod session;
mod sessions;
pub mod settings;
mod shell_line;
pub mod signs;
mod sources;
pub mod spell;
mod startup;
pub mod status;
mod substitute;
mod syntax;
pub use syntax::Span;
#[cfg(test)]
mod compare_tests;
#[cfg(test)]
mod fold_tests;
#[cfg(test)]
mod stored_tests;
mod tabs;
mod tags;
mod terminal;
#[cfg(test)]
mod tests;
mod texts;
mod timers;
mod tongues;
mod typed;
mod undofile;
mod value;
mod vim9;
mod windowing;
mod windows;

use bu_bytes::{ByteSlice, Charset, Unit};
use bu_screen::{InputMode, Terminal};
use bu_sys::signal::{SIGHUP, SIGINT, SIGTERM};
pub use buffer::{
    properties::{Aligned, Property, Virtual},
    Buffer, RegisterShape, Text,
};
pub use buffers::{Jump, Trail};
pub use builtin::{Nest, Shape};
pub use calls::{Completing, Offer, Start};
pub use classes::in_name;
pub use columns::{Columns, Stops};
pub use commands::{global_command, is_substitution, takes_text};
pub use compare::{Before, Block, Mark as Compared};
pub use endings::Ending;
pub use folders::Folder;
pub use further::width_of;
pub use histories::{history_of, History};
pub use includes::{Line, Matches, Wanted};
pub use infos::Aside;
use interrupt::sleep_part;
pub use interrupt::{begin_work, end_work, interrupted, rest, sleep};
pub use locks::Lock;
pub use maps::{
    modified_key, modifiers, shown as shown_keys, Mapping, Side, Size, TabCommand, Typist,
    WindowCommand, CLICK, IGNORED_KEY, MOUSE, SPECIAL,
};
pub use messages::{CANNOT_OPEN, UNWRITABLE};
pub use modifiers::unmodified;
pub use names::{absolute, from_home};
pub use openers::{Answer, Asks, Coming, KeysAhead, Opener, REFUSED};
pub use pattern::Pattern;
pub use picks::{Shows, PICK};
pub use popups::{Beside, Closes, Corner, Placed, Popup, Role, NOT_HERE as IN_POPUP};
pub use props::{Floating, Marked};
pub use recovery::{save_at_panic, Copied};
pub use script::SAID;
pub use session::{Session, Way};
pub use settings::{is_key, lengths, ListChars, Local};
use sources::names_in;
pub use sources::{parts as parts_of_complete, Reader};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    io::{self, BufRead, IsTerminal, Write},
    rc::Rc,
};
pub use tags::{TagStack, Tags};
pub use terminal::{Phase, Piece, Shown};
pub use texts::name_escaped;
pub use vim9::ALREADY;

type Result<T> = std::result::Result<T, &'static str>;
/// A line, and a column if one is known.
type Spot = (usize, Option<usize>);
pub const ADDRESS: &str = "Invalid address";
pub const MODIFIED: &str = "Warning: buffer modified";
pub const FILTER_FAILED: &str = "Filter failed";
/// There is nothing to recover of a file.
pub(crate) const NO_COPY: &str = "No unsaved edits of it are kept";
pub(crate) const RESTRICTED: &str = "Shell commands are not allowed with -Z";
pub const WRITE: &str = "Write error";
const UNOPENED: &str = "Cannot open input file";
const UNREADABLE: &str = "Cannot read input file";
const FOLDER: &str = "Is a directory";
const UNKNOWN: &str = "Unknown command";
const EMPTY: &str = "Empty buffer";
const CUT: &str = "Unexpected end-of-file";
const NO_MATCH: &str = "No match";
const NO_PATTERN: &str = "No previous pattern";
const EMPTY_CASE: &str = "Suffix 'I' not allowed on empty regexp";

/// Vim shows U+0080 to U+009F, and a byte that is no character, as <9b>. A terminal could
/// take them for the start of a control sequence.
pub fn coded(unit: Unit) -> Option<String> {
    let code = match unit {
        Unit::Invalid(b) => u32::from(b),
        Unit::Scalar(c @ '\u{80}'..='\u{9f}') => u32::from(c),
        Unit::Scalar(_) => return None,
    };
    Some(format!("<{code:02x}>"))
}

/// Text or a name as ex writes it: on a terminal without control characters.
fn seen(text: &[u8]) -> Cow<'_, [u8]> {
    if !io::stdout().is_terminal() {
        return text.into();
    }
    without_controls(text).into()
}
pub fn without_controls(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (i, unit) in text.unit_indices() {
        match (coded(unit), text[i]) {
            (Some(code), _) => out.extend(code.bytes()),
            (_, b) if b.is_ascii_control() && b != b'\t' && b != b'\n' => {
                out.extend([b'^', b ^ 0x40]);
            }
            _ => out.extend_from_slice(&text[i..i + unit.width()]),
        }
    }
    out
}

#[derive(Default)]
pub struct Options {
    /// The startup file to use, or NONE, NORC, or DEFAULTS.
    pub startup: Option<std::ffi::OsString>,
    /// Nothing below ~/.vim counts.
    pub clean: bool,
    /// Commands to run before any startup file.
    pub before: Vec<Vec<u8>>,
    /// That file can have what Vim has and vi has not, from its first line on.
    pub usual: bool,
    /// The command's release, for the ex version command.
    pub version: &'static str,
    pub ex: bool,
    /// GNU ed toggles the last change and shares one cut/yank buffer.
    /// The engine normally retains multiple changes and a separate yank.
    pub ed_compat: bool,
    pub extended: bool,
    pub traditional: bool,
    pub quiet: bool,
    pub loose: bool,
    pub script: bool,
    /// No command of the shell runs, and ed keeps to files of its own folder.
    pub restricted: bool,
    pub strip_cr: bool,
    pub unsafe_names: bool,
    pub verbose: bool,
    pub readonly: bool,
    pub prompt: Option<Vec<u8>>,
    pub window: Option<usize>,
    pub initial_address: Option<Vec<u8>>,
    /// The characters of patterns and replacements.
    pub charset: Charset,
}

/// Stands where :redraw came in what commands print for a screen.
pub const REDRAWN: &[u8] = b"\x1b[2J";

/// Keys that a command types when it is done.
#[derive(Clone, Debug, Default)]
pub struct Feed {
    /// Keys before the others that are never mapped.
    pub before: Vec<u8>,
    pub keys: Vec<u8>,
    pub mapped: bool,
    /// Whether they come before the rest of a mapping.
    pub first: bool,
    /// Whether only mappings of a script's own can come in them.
    pub local: bool,
    /// Whether the message line shows no command that they type.
    pub silent: bool,
    /// Whether they count as typed by the user, so that the mappings of a language are for them.
    pub typed: bool,
}

#[derive(Default)]
pub struct Editor {
    pub buffer: Buffer,
    terminal: Option<Rc<Terminal>>,
    digraphs: digraphs::Digraphs,
    /// The rows and the columns of the terminal while vi has it.
    rows: Option<usize>,
    pub cols: Option<usize>,
    options: Options,
    name: Vec<u8>,
    /// The number of the file that is edited, the last number that was given to one, and
    /// the number that # stands for, or 0.
    number: usize,
    last_number: usize,
    other: usize,
    /// Whether :ls leaves out the file that is edited.
    unlisted: bool,
    /// The lists of folders by the numbers of their texts, and the name of the folder that
    /// going up leaves.
    listings: std::collections::HashMap<usize, browse::Listing>,
    left_folder: Option<Vec<u8>>,
    /// The other files that are open, by their numbers.
    others: Vec<buffers::Other>,
    /// The number of a text that has a window for a while and is no file. While it is
    /// edited no command goes to a file or another window.
    aside: Option<usize>,
    /// What scripts cannot do now, because something waits for the value of an expression.
    lock: Lock,
    /// The files that functions and events are away from for a while.
    homes: Vec<usize>,
    /// A command such as :q wants to leave that text.
    pub aside_closes: bool,
    /// The user has no startup file, so that what is seldom meant is explained.
    pub explains: bool,
    /// Those that other windows show, on all tab pages.
    pub elsewhere: Vec<usize>,
    /// The windows of this tab page.
    pub windows_here: Vec<usize>,
    /// The quickfix list and the location lists.
    pub(crate) lists: lists::Lists,
    pub(crate) signs: signs::Signs,
    /// The types of the properties of texts, and a number that is another one after a change.
    props: props::Kinds,
    props_version: u64,
    pub(crate) spelling: spell::Spelling,
    /// The texts that are compared on each tab page, how often that was worked out, and what the
    /// options of this window were before.
    /// Set while an expression finds the changes, and what went wrong then.
    asks_changes: bool,
    comparison_error: Option<(&'static str, Vec<u8>)>,
    comparisons: BTreeMap<usize, compare::Comparison>,
    compared: usize,
    pub before_comparing: Option<compare::Before>,
    /// Another window is looked into for a moment.
    pub(crate) visiting: bool,
    /// A number of the tab page that stays its own.
    pub page_id: usize,
    /// The number of the window that has the cursor, how many there are on its tab page, the
    /// number of that, how many of these there are, and the one before it, or 0.
    pub window: usize,
    pub windows: usize,
    pub tab: usize,
    pub tabs: usize,
    pub last_tab: usize,
    /// The lines where the window that has the cursor left other files, for :ls.
    pub left_at: BTreeMap<usize, usize>,
    /// The file had its place in another window, so that the screen scrolls there as from
    /// its first line.
    pub apart: bool,
    /// The editor's own help: the names of its files, and their texts.
    pub manual: &'static [(&'static str, &'static str)],
    /// Where the next window comes, as a command in front of the one that makes it says, and
    /// whether it comes beside the other.
    shape: (Side, bool),
    /// Where the cursor goes when the text is there, and what else waits for the text.
    place: Option<(usize, usize)>,
    back: buffers::Back,
    /// The name of a file came from its number, or from the argument list.
    by_number: bool,
    left: buffers::Left,
    /// Where jumps in the window came from, and with its tags those of the other windows by
    /// their names.
    pub jumps: Vec<Jump>,
    pub trails: BTreeMap<usize, Trail>,
    /// Whether a jump goes to another file now, which leaves no new one.
    jumping: bool,
    /// What the function mode says: n, i, R, v, V, Ctrl-V, or c.
    pub mode: &'static str,
    /// Whether a window that has the file already is entered.
    showing: bool,
    /// The file that is left now has run the commands for that already.
    parted: bool,
    /// Whether the last file of the argument list was here, and for how many commands more
    /// one that ends the editor does not fail though it was not.
    all_seen: bool,
    /// Where :cd - goes back to.
    last_folder: Option<std::path::PathBuf>,
    /// The folder that the window has for itself, or its page, and that of all others.
    pub folder: Folder,
    pub page_folder: Folder,
    common_folder: Option<std::path::PathBuf>,
    /// Where :redir keeps what commands say, and whether one of them runs.
    redirect: Option<redirect::Redirect>,
    keeping: bool,
    /// What that one wrote and :redir does not have yet, and whether something was kept since
    /// ex read its last command.
    written: Rc<redirect::Written>,
    below: bool,
    /// The command read lines of text.
    fed: bool,
    /// The file of :redir did not take all of it, and no command has said so yet.
    unkept: bool,
    /// What a command wants of the screen editor next: the keys of insert mode, and whether
    /// they go to the end of the line first.
    pub starts: Option<((u8, u8), bool)>,
    asked_more: usize,
    /// Whether the last command printed a table, which comes under its command.
    pub table: bool,
    /// Whether the last command ran one that says nothing.
    pub hushed: bool,
    /// Whether the screen editor is to stop as for Ctrl-Z, after :stop.
    pub stopping: bool,
    /// Whether the command that runs is one of :confirm.
    confirming: bool,
    /// :browse runs a command.
    browsing: bool,
    /// Whether it asked for the screen to be drawn.
    pub redrawn: bool,
    /// Whether :retab gave the lines other blanks, so that the cursor's column holds
    /// another character.
    pub refitted: bool,
    arguments: Vec<Vec<u8>>,
    /// Which of them the window has.
    pub index: usize,
    /// The number of the list, 0 for the one that windows share, and the lists that this
    /// window does not have.
    argument_list: usize,
    argument_lists: std::collections::BTreeMap<usize, Vec<Vec<u8>>>,
    settings: settings::Settings,
    /// The colors of code and of the screen, and what :match marks in this window.
    pub colors: colors::Colors,
    pub matches: Vec<colors::Match>,
    /// The row that an expression is asked about for its folds, and how wide the text of the
    /// window is.
    folding: Option<std::ops::Range<usize>>,
    /// The lines of a range are those that it names, without the closed folds that they are in.
    as_named: bool,
    /// How many times folds could have changed.
    folds_changed: usize,
    /// What the options were when only commands made folds, which each command asks.
    folds_by_hand: Option<u64>,
    pub text_width: Option<usize>,
    recovery: recovery::Recovery,
    maps: maps::Maps,
    events: events::Registry,
    /// The variables of :let, by the letter of their scope and the number of the file, the
    /// window, the page, or the script that has it, and those that cannot change.
    scopes: RefCell<BTreeMap<(u8, usize), Rc<value::Dict>>>,
    /// Whether only the name is locked, and not what it holds, is with each of those.
    locked: BTreeMap<(*const value::Dict, Vec<u8>), bool>,
    /// Those with v: that have a value now.
    own_variables: BTreeMap<Vec<u8>, value::Value>,
    /// The list v:errors, until a script gives it another one.
    errors: std::cell::OnceCell<value::Value>,
    /// The number that the window has as long as it is there.
    pub window_id: usize,
    /// The window that was made last, and the file that a command went to last, wherever the
    /// commands of their events went from there.
    pub split: usize,
    opened: usize,
    /// The functions of scripts, how many have a number for their name, and how many have none.
    functions: BTreeMap<Vec<u8>, Rc<functions::Function>>,
    numbered_functions: usize,
    lambdas: usize,
    /// What Vim9 script has.
    nine: vim9::Nine,
    /// How many times :sandbox is around the command that runs.
    sandboxes: usize,
    /// The code that options got from scripts of the sandbox, each with its option.
    boxed_options: BTreeSet<(&'static str, Vec<u8>)>,
    /// The functions that options got from scripts, by the text that the option has for each.
    calls: BTreeMap<(&'static str, Vec<u8>), value::Value>,
    /// The matches of complete_add(), while a function looks for some.
    offers: Option<Vec<Offer>>,
    /// Where tempname() has its files.
    scratch: disk::Scratch,
    /// The variables of the functions that run, and the lines that :call runs one for.
    frames: Vec<Rc<functions::Frame>>,
    called_for: Option<(usize, usize)>,
    returned: Option<value::Value>,
    /// How deep the expressions that run now go.
    deep: usize,
    /// How many lines of commands run now, each for one before it.
    nested: usize,
    /// Whether they are the text of a script, in which a line break ends a command.
    executes: bool,
    /// Whether the line that runs now has said an error that is not its own result: one of
    /// keys, of a window, or of a function that ended because of it.
    gave_up: bool,
    /// Whether a command that something tries has got the Ctrl-C of this line.
    interrupted: bool,
    /// The names of the files that had commands, the number of the one that has those that run,
    /// and the number of this reading of it among all of them.
    scripts: Vec<Vec<u8>>,
    script: usize,
    reading: usize,
    readings: usize,
    /// The parts of each block that is open, such as an :if, the lines that these commands are
    /// among, and where a loop goes back to.
    branches: Vec<script::Branch>,
    here: Option<(Rc<functions::Lines>, usize)>,
    jump: Option<(usize, usize)>,
    /// How many :try are open, the exception that nothing caught yet, and the one that was
    /// caught last.
    trying: usize,
    thrown: Option<script::Thrown>,
    caught: Option<script::Thrown>,
    /// Whether errors are nothing, as after :silent!, and how many :try were open when that
    /// came. One that opened later still catches them.
    muted: Option<usize>,
    /// Whether :finish or :return ends what runs.
    ended: bool,
    /// What is wrong with the startup files.
    wrong: Vec<Vec<u8>>,
    /// What :echo says, while :echon can add to it, and the highlight group for it.
    echoing: Option<Vec<u8>>,
    /// How much of that the screen has already.
    told: std::cell::Cell<usize>,
    /// Whether the command that runs has said what `echoed` has.
    has_echoed: bool,
    echo_look: Option<Vec<u8>>,
    /// Where the parts of that text start, each with the group of its look, and the last text
    /// that was written with them.
    echo_marks: Vec<(usize, Vec<u8>)>,
    /// What was asked for and typed at input(), which stays on its line. What :echo says next
    /// goes on there.
    answered: Option<Vec<u8>>,
    pub echoed: (Vec<u8>, Vec<(usize, Vec<u8>)>),
    /// The parts of the last match, for submatch().
    groups: Vec<Vec<u8>>,
    /// The patterns that expressions used last, and whether case counts not in each.
    known_patterns: Vec<(Vec<u8>, bool, Rc<Pattern>)>,
    /// execute() keeps what commands say, also after :silent.
    capturing: bool,
    /// Whether the first thing that commands say whose text a function takes is from :echon.
    echoes_on: Option<bool>,
    /// Where the windows are, after WindowCommand::Describe.
    pub shapes: Vec<Shape>,
    /// The pop-up windows, as they were made, and where they and their windows are, after
    /// WindowCommand::Describe.
    popups: Vec<Popup>,
    /// The key and the character of the last f, t, F, or T.
    pub looked_for: (u8, Vec<u8>),
    /// Which keys were held with the last one that getchar() took.
    key_signs: i64,
    /// What is wrong in a call of execute() is no part of its answer.
    unheard: bool,
    /// Something rang, or would have.
    pub rang: bool,
    listeners: Vec<listeners::Listener>,
    listened: i64,
    pub placed: Vec<Placed>,
    pub popup_shapes: Vec<Shape>,
    /// The window that WindowCommand::Pop made.
    pub popped: usize,
    /// The identities of the tab pages in their order.
    pub page_ids: Vec<usize>,
    /// How the windows of each page share it, after WindowCommand::Nest.
    pub nests: Vec<Nest>,
    /// The lines that were typed after each sign, while a function has them.
    pub histories: [History; 5],
    /// The cells that WindowCommand::Cells asks for.
    pub cells: Vec<usize>,
    /// The row of the screen that WindowCommand::Screen asks for.
    pub screen_row: Vec<u8>,
    /// The options of the window that WindowCommand::Options asks for.
    pub options_there: Option<Local>,
    /// The file whose text a ! has given up.
    given_up: Option<usize>,
    /// The start names no file.
    pub opens_nothing: bool,
    /// How many places back the user is in the lists of jumps and of changes, after
    /// WindowCommand::Trails.
    pub trail_back: [usize; 2],
    /// The indent of a line, after WindowCommand::Indentation.
    pub indentation: usize,
    /// What searchcount() found last.
    counted: Option<value::Value>,
    /// The first line and the first column that the window is to show.
    pub view: Option<(usize, usize, usize)>,
    /// Keys of feedkeys() and of menus.
    pub keys_to_type: Vec<Feed>,
    /// Only the mappings of a script itself count for the keys that come next.
    pub own_keys: bool,
    /// The command line that is typed: its kind, its text, and the place in it.
    pub typing: Option<(u8, Vec<u8>, usize)>,
    /// Whether a function changed that.
    pub retyped: bool,
    /// The kind of the lines in the window of command lines, if that is open.
    pub aside_kind: Option<u8>,
    /// What the last insertion did with the text: i, r, or v.
    pub insert_kind: &'static str,
    /// The functions that are called some time later.
    timers: timers::Timers,
    jobs: jobs::Jobs,
    /// The files that show the screen of a program.
    terminals: BTreeMap<usize, Box<terminal::Terminal>>,
    /// The window closes, and its text stays whatever it is.
    hiding: bool,
    /// The keys that are typed now are those of feedkeys(), and not of :normal.
    pub feeding: bool,
    /// Whether these keys count as typed by the user.
    pub fed_as_typed: bool,
    menus: menus::AllMenus,
    /// The menu that waits for a key or the mouse.
    pub pulled: Option<menus::Shown>,
    /// Whether the rest of the command line waits for it. Nothing else does.
    pub popping: bool,
    /// The path to the menu that a function asked for last, which opens before the next key.
    next_menu: Option<Vec<Vec<u8>>>,
    /// Whether a menu of completion is there.
    pub menu: bool,
    /// What functions are told of the completion that goes on, and the matches that complete()
    /// offers from a column on.
    pub completing: Option<Completing>,
    pub offered: Option<(usize, Vec<Offer>)>,
    /// Whether the command line shows what it can be completed with.
    pub wild: bool,
    /// The register that keys are recorded into, and the one whose keys run.
    pub macros: [Option<u8>; 2],
    /// The kind of the last selection, and where the other end of the one that is there is.
    pub last_selection: &'static str,
    /// The count and the register that the keys of a command had, and its operator.
    pub given: (usize, Option<u8>, Vec<u8>),
    /// The count of the command before the last one.
    pub count_before: usize,
    pub selected_from: Option<(usize, usize)>,
    /// How far the cursor, the start of the selection, and the marks < and > are past these
    /// places: the option virtualedit.
    pub beyond: [((usize, usize), usize); 4],
    /// Whether a command ended the selection since the screen looked last.
    pub unselected: bool,
    /// Whether an error names the whole command already.
    quoted: bool,
    /// The commands of the user's own.
    own: Vec<own::Own>,
    /// Whether :set gave the option filetype a value.
    kind_set: bool,
    /// The same for the option keymap.
    keymap_set: bool,
    /// The mappings that :loadkeymap made, by the numbers of the files that they are for.
    keymaps: BTreeMap<usize, Vec<Vec<u8>>>,
    /// What langmap says.
    letters: keymap::Letters,
    syntax_set: bool,
    /// What types the keys of :normal.
    pub typist: Option<Box<dyn Typist>>,
    /// Whether the last command left the cursor where it goes, whether it went to a line,
    /// where an undo by number went, and whether the text is another file's.
    pub typed: bool,
    pub moved: bool,
    /// Where the last command that went to a line did, with the revision of the text.
    landed: Option<(usize, u64)>,
    pub loaded: bool,
    pub went: Option<(usize, Option<usize>)>,
    /// Whether the last command was one that '' and `` go back from.
    pub jumped: bool,
    /// Whether the startup files are read now.
    starting: bool,
    /// Whether the packages of every start are loaded.
    packed: bool,
    /// The modifiers in front of the command that runs, with their places in the order in which
    /// <mods> names them, and whether the line that runs next is still behind them.
    mods: Vec<(usize, String)>,
    keeps_mods: bool,
    /// The locale that :language set.
    tongues: tongues::Tongues,
    /// How many addresses are in front of the command that runs.
    addresses: u8,
    /// Whether the files and the commands of the command line are not done yet. Measured:
    /// their names count from the folder where the program started, whatever autochdir says.
    pub opening: bool,
    /// Whether the first files and their windows come now, before any command of the command
    /// line. No file and no window is left then.
    pub first: bool,
    /// Vim's option compatible, which -s and -u leave on: a sourced line that starts with a
    /// backslash is a line of its own, and :w >> gives a text without a name one.
    compatible: bool,
    /// The files whose commands run, each named by the one before it, and the line of each.
    sources: Vec<startup::Source>,
    /// The files and the line of the last error that was reported.
    reported: Option<(Vec<u8>, usize)>,
    /// While the commands of the command line run, which of them does.
    pub caller: Option<usize>,
    /// Whether it was said that an error was one of the command line.
    pub headed: bool,
    /// What the last sessions left, and what the next one gets.
    pub session: Session,
    /// What :messages shows.
    pub messages: Vec<Vec<u8>>,
    last_macro: Option<u8>,
    recovering: bool,
    open_mode: bool,
    /// What the text of a file that cannot be written was, until it changes.
    read_only: Option<u64>,
    /// Whether the text can replace the file of its name.
    disk: files::Disk,
    /// What the user was told about that file, and whether something ran that can have changed
    /// it or another one that is open.
    known: outside::Known,
    unsure: bool,
    /// The last write did not happen, because the user said so.
    declined: bool,
    /// A command of ex worked on the one line of an empty text and left it empty.
    fruitless: bool,
    /// The text is read-only only because an undo brought back one that lacks some of its file.
    held_back: bool,
    /// What a command says about the form of the file that it reads or writes.
    forced: format::Forced,
    last_pattern: Vec<u8>,
    /// What the function that runs has put into the register /, which stays when it ends.
    pattern_given: Option<Vec<u8>>,
    /// Whether case counts in it, for an empty pattern of ed.
    last_icase: Option<bool>,
    /// The last pattern that a command named since the screen looked, for its search history.
    pub sought: Option<Vec<u8>>,
    /// What to say because the search for a line went around the end of the text.
    pub around: Option<&'static str>,
    /// The last few patterns in the form that searches, with what each was made from.
    compiled: Vec<(Made, Rc<Pattern>)>,
    /// A screen editor's column, and the text that it has selected.
    pub cursor: usize,
    pub tag_stack: TagStack,
    /// The tag that the preview window shows, and how high it is to be, if a key says that.
    previewed: Option<preview::Previewed>,
    pub preview_height: Option<usize>,
    /// Whether a file is to show in the pop-up window for the preview.
    previews: bool,
    /// A list that waits for the number of one of its lines.
    picking: Option<commands::Waiting>,
    pub area: Option<pattern::Area>,
    last_sub: Option<substitute::Substitution>,
    /// Whether the screen asks before each change of a substitution that wants it, and the
    /// one that waits for an answer.
    pub ask: bool,
    asking: Option<replace::Asking>,
    /// Who asks about a file that another editor has open, how many times that happened, and
    /// whether the last answer ends all that runs.
    pub asker: Option<Rc<dyn openers::Asks>>,
    /// The keys that come before those of the user.
    pub coming: Option<Rc<dyn KeysAhead>>,
    /// The keys that the user typed for getchar() and input(), for a macro that is recorded.
    pub answers: Vec<u8>,
    pub asked: usize,
    /// :silent runs a command, and what one with :unsilent in it says.
    hushing: bool,
    loud: Vec<u8>,
    /// :filter chooses what a listing shows.
    sieve: Option<modifiers::Sieve>,
    /// :noswapfile has the files whose text is read go without a copy for -r.
    uncopied: bool,
    /// :verbose has :set say where an option got its value.
    tells_more: bool,
    /// The last command left no jump, because :keepjumps was in front of it.
    pub unnoted: bool,
    pub aborted: bool,
    /// What comes after a substitution that asks, and runs when it has its answers.
    later: VecDeque<commands::Waiting>,
    /// Whether a command line runs. Another one in it, as those of a file, is a part of it.
    running: bool,
    /// How many matches a command has substituted, and on how many lines.
    substituted: (usize, usize),
    /// The last shell command, and the names of files in it.
    last_shell: Vec<u8>,
    last_names: Vec<Vec<u8>>,
    last_command: Vec<u8>,
    /// What a screen editor inserted last, for the list of the registers.
    pub last_insertion: Vec<u8>,
    /// What the last error was about, and what the command had to say before it failed.
    detail: Vec<u8>,
    /// The letter that an option does not take.
    letter: Option<u8>,
    ahead: String,
    /// What the last command did, when it did it to more lines than the option report says.
    note: String,
    /// How many messages there were when Insert mode ended last.
    pub mode_ended: Option<usize>,
    /// Whether keys said that, which :normal typed.
    pub noted_by_keys: bool,
    /// Whether the last command does not say how many lines came or went.
    quiet: bool,
    /// Whether the last command printed a line.
    shown: bool,
    last_error: Option<&'static str>,
    prompt: bool,
    numbered: bool,
    ignore_case: bool,
    /// What a pattern that is read now has to do with others.
    outer_groups: pattern::Outer,
    in_global: bool,
    /// The other side of an undo in the command list of ed's g, the line where g started, and
    /// whether the rest of its lines have no turn any more.
    side: Option<buffer::history::Side>,
    started: Option<usize>,
    cut: bool,
    /// Lines that :g has no turn for any more, by their identities.
    passed: HashSet<u64>,
    toggle: bool,
    warned: bool,
    depth: usize,
    quit: bool,
    /// The exit status that :cquit gave.
    pub exit: Option<u8>,
    visual: bool,
    failed: bool,
    /// Vim's script output: the input bytes as the session consumes them.
    record: Option<std::fs::File>,
    /// The input lines ed has read from a script, when standard input is a
    /// regular file.
    script_lines: Option<Rc<LineCount>>,
    /// What the session has read ahead.
    unread: Rc<typed::Typed>,
}

/// A pattern's text, whether case counts, and the options that change what it means.
type Made = (Vec<u8>, Option<bool>, [bool; 3]);

/// Lines consumed from a reader: the newlines, and one more for a last line
/// without one.
#[derive(Default)]
struct LineCount {
    newlines: std::cell::Cell<usize>,
    partial: std::cell::Cell<bool>,
}
impl LineCount {
    fn lines(&self) -> usize {
        self.newlines.get() + usize::from(self.partial.get())
    }
}

/// Count the lines the session consumes.
struct Counter<'a, R> {
    inner: R,
    count: &'a LineCount,
}
impl<R: BufRead> io::Read for Counter<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Counter<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        if let Ok(bytes) = self.inner.fill_buf() {
            let bytes = &bytes[..amt.min(bytes.len())];
            let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
            self.count
                .newlines
                .set(self.count.newlines.get() + newlines);
            if let Some(&last) = bytes.last() {
                self.count.partial.set(last != b'\n');
            }
        }
        self.inner.consume(amt)
    }
}

/// Whether standard input is a regular file, which GNU ed reads as a script:
/// measured, it names the script line in explained errors.
fn stdin_is_regular() -> bool {
    use std::os::fd::AsFd;
    io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(std::fs::File::from)
        .and_then(|f| f.metadata())
        .is_ok_and(|m| m.is_file())
}

/// Copy the bytes the session consumes to the script output. A failed write
/// to the script is dropped so that the edit goes on.
struct Recorder<'a, R> {
    inner: R,
    file: &'a std::fs::File,
}
impl<R: BufRead> io::Read for Recorder<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Recorder<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        if let Ok(bytes) = self.inner.fill_buf() {
            let _ = self.file.write_all(&bytes[..amt.min(bytes.len())]);
        }
        self.inner.consume(amt)
    }
}

/// What a command reads. Measured: the text of :append is on the lines after it, and in a
/// list of commands, such as those of :g or of a file, those are in the list. The answers to
/// a substitution that asks always come from the user.
struct Input<'a> {
    list: Option<&'a mut dyn BufRead>,
    answers: &'a mut dyn BufRead,
}
impl<'a> Input<'a> {
    fn typed(answers: &'a mut dyn BufRead) -> Self {
        Self {
            list: None,
            answers,
        }
    }
    /// For the commands of a list.
    fn within<'b>(&'b mut self, list: &'b mut dyn BufRead) -> Input<'b> {
        Input {
            list: Some(list),
            answers: &mut *self.answers,
        }
    }
    fn text(&mut self) -> &mut dyn BufRead {
        match &mut self.list {
            Some(list) => &mut **list,
            None => &mut *self.answers,
        }
    }
}

fn read_line(input: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    if input
        .read_until(b'\n', &mut line)
        .map_err(|_| "Read error")?
        == 0
    {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(Some(line))
}
fn command_line(input: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
    let Some(mut line) = read_line(input)? else {
        return Ok(None);
    };
    while quoted_end(&line) {
        line.pop();
        line.push(b'\n');
        line.extend(read_line(input)?.ok_or("Unexpected end of file")?);
    }
    Ok(Some(line))
}
/// Whether a line ends in a backslash that no other one quotes.
pub(crate) fn quoted_end(line: &[u8]) -> bool {
    line.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1
}

impl Editor {
    /// Change places with another. Each :normal of a :g does this twice, so it stays in this
    /// crate, which is made for speed, where vi's is made to be small.
    #[inline(never)]
    pub fn swap(&mut self, other: &mut Self) {
        std::mem::swap(self, other)
    }
    pub fn new(options: Options) -> Self {
        let mut editor = Self {
            prompt: options.prompt.is_some(),
            number: 1,
            last_number: 1,
            looked_for: (b't', Vec::new()),
            manual: &[],
            // The first window, as win_getid() numbers them.
            window_id: 1000,
            split: 1000,
            opened: 1,
            options,
            ..Default::default()
        };
        editor.settings.only_read = editor.options.readonly;
        editor
    }
    /// Append the bytes that line sessions read to `file` (vim's -w and -W).
    pub fn record_input(&mut self, file: std::fs::File) {
        self.record = Some(file);
    }
    fn diagnose(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        self.failed = true;
        self.last_error = Some(error);
        if error == REFUSED {
            // The user knows.
            return Ok(());
        }
        if !self.options.ex {
            writeln!(out, "?").map_err(|_| WRITE)?;
            if self.options.verbose {
                if let Some(count) = &self.script_lines {
                    write!(out, "script, line {}: ", count.lines()).map_err(|_| WRITE)?
                }
                writeln!(out, "{error}").map_err(|_| WRITE)?
            }
            return Ok(());
        }
        let explained = self.explain(error);
        self.keep_message(&explained);
        if !self.options.script {
            if self.flag("errorbells") {
                out.write_all(b"\x07").map_err(|_| WRITE)?;
            }
            let mut text = match self.flag("terse") {
                true => b"?".to_vec(),
                false => explained,
            };
            text.push(b'\n');
            out.write_all(&seen(&text)).map_err(|_| WRITE)?;
        }
        Ok(())
    }
    /// Execute one logical command, grouping the complete global list for undo.
    pub fn command(
        &mut self,
        line: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.command_from(line, &mut Input::typed(input), out)
    }
    fn command_from(
        &mut self,
        line: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.running && self.lock == Lock::Free {
            self.forget_modifiers();
        }
        let first = !self.running && self.sources.is_empty();
        self.has_echoed &= !first;
        self.interrupted &= !first;
        if first {
            memory::begin();
            cycles::tidy();
        }
        self.grouped(|editor| {
            let before = std::mem::take(&mut editor.executes);
            let result = match editor.execute(line, input, out) {
                // The screen has the message already.
                Err(vim9::ALREADY) => Ok(()),
                result => result,
            };
            editor.executes = before;
            if !first {
                return result;
            }
            if let Some(line) = editor.answered.take() {
                if editor.note.is_empty() && editor.echoing.is_none() && result.is_ok() {
                    editor.echoing = Some(line);
                }
            }
            let said = editor.say_pending(out);
            match result {
                Err(script::THROWN) => editor.report_thrown(out),
                result => result.and(said),
            }
        })
    }
    /// The same where nothing can come after the line, so that each block has to end in it.
    pub fn whole_command(
        &mut self,
        line: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        let open = self.branches.len();
        let result = self.command(line, input, out);
        if self.waits() || self.branches.len() <= open {
            return result;
        }
        let missing = self.branches[open].missing();
        self.branches.truncate(open);
        self.trying = 0;
        result.and(Err(missing))
    }
    /// What :keepjumps and :lockmarks left to do is about the command that they were for.
    pub fn forget_modifiers(&mut self) {
        self.unnoted = false;
        (self.buffer.unnoted, self.buffer.locked) = (false, false);
        self.buffer.noted = (0, None);
    }
    /// Run what is left of a command line that has its answers.
    pub fn go_on(&mut self, out: &mut dyn Write) -> Result<()> {
        let mut steps = std::mem::take(&mut self.later);
        self.grouped(|editor| {
            while let Some(waiting) = steps.pop_front() {
                let place = waiting.place();
                if !editor.resume(waiting, out)? {
                    // The file goes on with its next line, and the command line with its next
                    // command.
                    while steps.front().is_some_and(|next| next.is_of(place)) {
                        steps.pop_front();
                    }
                }
                if editor.quit || editor.waits() {
                    break;
                }
            }
            if !editor.quit {
                editor.later.extend(steps);
            }
            Ok(())
        })
    }
    /// Whether a command line has more to run.
    pub fn has_more(&self) -> bool {
        !self.later.is_empty()
    }
    fn grouped(&mut self, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let before = self.buffer.len();
        self.note.clear();
        (self.shown, self.quiet) = (false, false);
        let part = std::mem::replace(&mut self.running, true);
        let result = run(self);
        self.running = part;
        self.settle_text();
        self.settle_terminals();
        // On the screen all that a typed command leads to is one change, but each has its marks.
        let joins = part && self.ask && !self.buffer.is_held();
        if joins {
            self.buffer.hold(true);
        }
        self.finish_line();
        if joins {
            self.buffer.hold(false);
        }
        let after = self.buffer.len();
        let changed = before.abs_diff(after);
        let quiet = std::mem::take(&mut self.quiet);
        if self.ask && after == 0 && before > 0 && self.note.is_empty() && !quiet {
            self.note = "--No lines in buffer--".to_owned();
        }
        if changed > 0 && self.note.is_empty() && !quiet && changed > self.num("report") {
            self.tell_lines(before);
        }
        if result.is_err() && result != Err(REFUSED) && self.ask {
            // The commands before the one that failed have something to say too.
            self.ahead = std::mem::take(&mut self.note);
        }
        self.warned = matches!(result, Err(MODIFIED));
        result
    }
    /// The one empty line of an empty text is there for a whole command line, with the answers
    /// to its questions and with what waits for them. After that, however it ended, the text
    /// is empty again and has no change if nothing was done to the line.
    pub fn settle_text(&mut self) {
        if !self.running && !self.waits() && !self.has_more() {
            self.buffer.end_loan();
        }
    }
    /// Finish the change, unless more answers to a substitution can add to it. Measured:
    /// what the answers change in one line is a change of its own.
    fn finish_line(&mut self) {
        // What runs while the text is locked is in the middle of a change of the user, or of a
        // command, and changes nothing that is a change of its own.
        if self.lock != Lock::Free {
            return;
        }
        if self.asking.as_ref().is_some_and(|asking| asking.counted) {
            return;
        }
        if self.buffer.finish() {
            self.toggle = false
        }
        if self.asking.is_some() {
            self.buffer.place_there(true);
        }
    }
    /// Say how many lines came or went.
    fn tell_lines(&mut self, before: usize) {
        let after = self.buffer.len();
        self.note = match (before.abs_diff(after), after > before) {
            (1, true) => "1 more line".to_owned(),
            (1, false) => "1 line less".to_owned(),
            (n, true) => format!("{n} more lines"),
            (n, false) => format!("{n} fewer lines"),
        };
    }
    /// Put what a command of a line says after what the ones before it said. Measured: the
    /// number of lines that came or went says less than what those did, unless they read a
    /// file or moved lines, and what is said of a file takes the place of the line before it.
    fn tell_after(&mut self, earlier: String, before: usize) {
        let changed = before.abs_diff(self.buffer.len()) > self.num("report");
        let (first, last) = match earlier.rsplit_once('\n') {
            Some((first, last)) => (first, last),
            None => ("", &earlier[..]),
        };
        let more = [" substitution", " yanked", " written"];
        let less = more.iter().any(|said| last.contains(said));
        let quiet = std::mem::take(&mut self.quiet);
        if self.note.is_empty() && changed && !less && !quiet {
            self.tell_lines(before);
        }
        let earlier = match self.note.starts_with('"') {
            true => first,
            false => &earlier[..],
        };
        if self.note.is_empty() {
            self.note = earlier.into();
        } else if !earlier.is_empty() {
            self.note = format!("{earlier}\n{}", self.note);
        }
    }
    /// Say what a command did to some lines, unless they are few.
    pub(crate) fn note(&mut self, lines: usize, what: &str) {
        if lines > self.num("report") {
            self.note = format!("{lines} line{} {what}", if lines == 1 { "" } else { "s" });
        }
    }
    /// What the last command did to many lines.
    pub fn take_note(&mut self) -> String {
        std::mem::take(&mut self.note)
    }
    /// ex -s writes what commands print and what options have, and nothing else. A script that
    /// asks what a command says is told all of it.
    pub(crate) fn silent(&self) -> bool {
        self.options.ex && self.options.script && !self.capturing
    }
    pub fn numbered(&self) -> bool {
        self.numbered
    }
    pub fn readonly(&self) -> bool {
        self.options.readonly
    }
    /// Whether a command has failed.
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn done(&self) -> bool {
        self.quit
    }
    pub fn take_visual(&mut self) -> bool {
        std::mem::take(&mut self.visual)
    }
    fn checkpoint(&self) -> Result<()> {
        if interrupted() {
            return Err("Interrupted");
        }
        // A command of a person can take what it needs for a large file.
        let runs = !(self.branches.is_empty() && self.frames.is_empty() && self.sources.is_empty());
        if runs && memory::is_full() {
            return Err(memory::FULL);
        }
        if self.echoing.is_some() && interrupt::is_long() {
            self.tell_pending();
        }
        match self.aborted {
            true => Err(REFUSED),
            false => Ok(()),
        }
    }
    /// Show what :echo said before a command that takes its time.
    fn tell_pending(&self) {
        let text = self.echoing.as_deref().unwrap_or_default();
        if self.told.replace(text.len()) != text.len() && self.ask && !self.capturing {
            if let Some(asker) = &self.asker {
                asker.tell(&seen(text));
            }
        }
    }
    pub fn run(&mut self, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<()> {
        while !self.quit && !self.visual {
            self.aborted = false;
            self.checkpoint()?;
            if self.prompt {
                out.write_all(self.options.prompt.as_deref().unwrap_or(b"*"))
                    .map_err(|_| WRITE)?;
            }
            out.flush().map_err(|_| WRITE)?;
            let mut cut = false;
            let line = match self.options.ex {
                true => command_line(input)?,
                false => match self.ed_line(input) {
                    // Measured: that is wrong with the command, and then the script ends.
                    Err(CUT) => {
                        cut = true;
                        Some(Vec::new())
                    }
                    line => line?,
                },
            };
            self.checkpoint()?;
            let Some(line) = line else {
                if !self.options.ex && self.buffer.modified() && !self.warned {
                    self.diagnose(MODIFIED, out)?;
                    return Err("Unexpected end of file");
                }
                if self.options.ex && self.any_modified() {
                    return Err("Unexpected end of file");
                }
                break;
            };
            let previous = self.buffer.revision();
            let file = self.number;
            let blank = line.iter().all(|b| b" \t:".contains(b));
            if self.options.ex {
                self.keep_command(&line);
            }
            (self.fruitless, self.fed) = (false, false);
            let result = if cut {
                Err(CUT)
            } else if self.options.ex && blank {
                self.next_line(out)
            } else {
                match self.whole_block(&line, &mut Input::typed(input)) {
                    Some(lines) if self.options.ex => self.run_typed(lines, input, out),
                    _ => self.command(&line, input, out),
                }
            };
            self.warn_read_only();
            if let Err(err) = result {
                self.aborted = false;
                self.checkpoint()?;
                self.diagnose(err, out)?;
                // A script in a file stops at its first error even under -l,
                // which then only keeps the exit status at 0. Commands from a
                // pipe go on (measured).
                if !self.options.ex && self.script_lines.is_some() {
                    return Err(err);
                }
            } else if self.options.ex
                && self.buffer.is_empty()
                && (previous != self.buffer.revision() || self.fruitless)
                && !self.quit
                && file == self.number
            {
                // Measured: a line that leaves no text ends like this, also in a script.
                self.diagnose(EMPTY, out)?;
            } else if self.options.ex {
                let note = self.take_note();
                let filtered = note.ends_with("filtered");
                if previous != self.buffer.revision() && self.buffer.modified() {
                    if !self.options.script {
                        // The edit goes on without a copy, and says so once.
                        self.keep_line(line.len() + 1, out)?;
                    }
                    let row = self.buffer.current();
                    // What was done to a file that was left says more than another's line.
                    let left = file != self.number && !note.is_empty();
                    if self.flag("autoprint") && row != 0 && !filtered && !self.shown && !left {
                        if !self.fed {
                            self.keep_row(row);
                        }
                        if !self.options.script {
                            self.print(row, row, b'p', out)?;
                        }
                    }
                }
                if self.options.script {
                    continue;
                }
                // The line that a command leaves says more than how many it changed.
                if !self.shown && !note.is_empty() {
                    writeln!(out, "{note}").map_err(|_| WRITE)?;
                }
            }
        }
        Ok(())
    }
    /// A command of ed, with the lines after it that it goes on in.
    fn ed_line(&mut self, input: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
        let Some(mut line) = read_line(input)? else {
            return Ok(None);
        };
        while quoted_end(&line) {
            let Some(keeps) = self.goes_on(&line)? else {
                break;
            };
            line.pop();
            if keeps {
                line.push(b'\n');
            }
            line.extend(read_line(input)?.ok_or(CUT)?);
        }
        Ok(Some(line))
    }
    /// Whether a backslash at its end takes a command of ed to the next line, and if so,
    /// whether the newline stays. Measured: an address that is wrong keeps it from that, and
    /// the next line is then a command of its own.
    fn goes_on(&mut self, line: &[u8]) -> Result<Option<bool>> {
        let before = (self.buffer.dot, self.last_pattern.clone(), self.last_icase);
        let mut rest = line;
        let range = self.addresses(&mut rest);
        let result = range.map_or(Ok(None), |range| self.goes_on_after(range, rest));
        // The command looks at them once more, when it has all of its lines.
        (self.buffer.dot, self.last_pattern, self.last_icase) = before;
        result
    }
    /// The same, for what follows the address. Measured: a list of commands goes on, and a
    /// replacement without its end. So do a shell command and the name of a file, which lose
    /// the newline.
    fn goes_on_after(
        &mut self,
        range: Option<(usize, usize)>,
        command: &[u8],
    ) -> Result<Option<bool>> {
        let Some((command, mut rest)) = command.trim_ascii_start().split_first() else {
            return Ok(None);
        };
        let (dot, len) = (self.buffer.dot, self.buffer.len());
        let (lo, hi) = match command {
            b'!' | b'e' | b'E' | b'f' if range.is_some() => return Ok(None),
            b'!' => return Ok(Some(false)),
            // It first says that there is text to save.
            b'e' if self.buffer.modified() && !self.warned => return Ok(None),
            b'e' | b'E' | b'f' | b'r' | b'w' | b'W' => {
                let quits = rest.strip_prefix(b"q").filter(|_| *command == b'w');
                let name = quits.unwrap_or(rest).first();
                return Ok(name.is_some_and(u8::is_ascii_whitespace).then_some(false));
            }
            b's' => range.unwrap_or((dot, dot)),
            b'g' | b'v' | b'G' | b'V' => range.unwrap_or((1, len)),
            _ => return Ok(None),
        };
        if rest.is_empty() || self.buffer.check(lo, hi).is_err() {
            return Ok(None);
        }
        let delim = address::take(&mut rest)?;
        // What is wrong with a pattern is for the command to say.
        let Ok((pattern, true)) = self.pattern_field(&mut rest, delim) else {
            return Ok(None);
        };
        if *command != b's' && self.any_case(&mut rest, (&pattern, true)).is_err() {
            return Ok(None);
        }
        let goes = if *command == b's' {
            let known = !pattern.is_empty() || !self.last_pattern.is_empty();
            known && !address::field(&mut rest, delim, false)?.1
        } else {
            self.regex(&pattern, None).is_ok()
        };
        Ok(goes.then_some(true))
    }
    /// An empty line at ex's prompt goes to the next line and shows it.
    fn next_line(&mut self, out: &mut dyn Write) -> Result<()> {
        let next = self.buffer.dot + 1;
        if next > self.buffer.len() {
            return Err("At the last line");
        }
        self.buffer.dot = next;
        self.keep_row(next);
        if self.silent() {
            return Ok(());
        }
        self.print(next, next, b'p', out)
    }
    /// Run a command-line editor. GNU ed(1) distinguishes command errors
    /// (1) from an unexpected end of input on a modified buffer (2).
    pub fn session(&mut self, file: Option<&[u8]>, initial: &[Vec<u8>]) -> u8 {
        let Ok(tty) = Terminal::open_input(InputMode::Line {
            catch_term: self.options.ex,
        }) else {
            return 1;
        };
        let tty = Rc::new(tty);
        self.terminal = Some(tty.clone());
        self.unread = Rc::default();
        let is_file = !self.options.ex && stdin_is_regular();
        let takes_back = self.options.ex || is_file || io::stdin().is_terminal();
        let mut reader = typed::Script {
            tty: tty.as_ref(),
            typed: self.unread.clone(),
            bytes: Rc::default(),
            step: if takes_back { 8192 } else { 1 },
        };
        let status = match self.record.take() {
            Some(record) => {
                let status = self.line_session(
                    file,
                    initial,
                    &mut Recorder {
                        inner: &mut reader,
                        file: &record,
                    },
                );
                self.record = Some(record);
                status
            }
            None if is_file => {
                let count = Rc::new(LineCount::default());
                self.script_lines = Some(count.clone());
                let mut input = Counter {
                    inner: &mut reader,
                    count: &count,
                };
                self.line_session(file, initial, &mut input)
            }
            None => self.line_session(file, initial, &mut reader),
        };
        if !self.options.ex {
            self.unread.give_back();
        }
        // Release the signal actions before vi acquires the same terminal.
        self.terminal = None;
        status
    }
    fn line_session(
        &mut self,
        file: Option<&[u8]>,
        initial: &[Vec<u8>],
        input: &mut dyn BufRead,
    ) -> u8 {
        let mut out = bu_sys::stdout();
        let mut refused = false;
        if let Some(name) = file {
            if let Err(err) = self.open(name, &mut out) {
                // Measured: GNU ed ends a script whose file it cannot open
                // with status 2, after the system error alone.
                if self.script_lines.is_some() {
                    return 2;
                }
                if self.options.ex {
                    return 1;
                }
                // Commands from a terminal or a pipe go on without the text, and a file
                // that cannot be opened does not count against the exit status.
                self.last_error = Some(err);
                if [UNOPENED, UNREADABLE].contains(&err) {
                    self.load(name, b"", format::Form::default());
                    self.disk = files::Disk::unreadable(name);
                }
                if err == UNREADABLE {
                    self.notice(name, false);
                }
                if err != UNOPENED {
                    refused = true;
                    if !self.options.quiet {
                        let _ = diagnostic(name, err);
                    }
                }
            }
        }
        if let Some(address) = self.options.initial_address.take() {
            let mut rest = address.as_slice();
            self.buffer.dot = if rest.starts_with(b"?") {
                1.min(self.buffer.len())
            } else {
                self.buffer.len()
            };
            match self.address(&mut rest) {
                Ok(Some(n)) if rest.is_empty() => self.buffer.dot = n,
                Ok(None) if address.is_empty() => {}
                _ => {
                    let _ = self.diagnose(ADDRESS, &mut out);
                    return 1;
                }
            }
        }
        // Each has one command line, or several with newlines between them. The text after
        // :append and the like is on the lines that follow, and not in the input.
        let mut initial = initial.iter().map(|text| &text[..]);
        let mut rest = initial.next();
        while let Some(text) = &mut rest {
            if self.quit || self.aborted || interrupted() {
                break;
            }
            self.caller = self.options.ex.then_some(0);
            let result = match command_line(text) {
                Ok(Some(line)) => {
                    self.command_from(&line, &mut Input::typed(input).within(text), &mut out)
                }
                Ok(None) => {
                    rest = initial.next();
                    continue;
                }
                Err(error) => {
                    *text = b"";
                    Err(error)
                }
            };
            if let Err(err) = result {
                if self.aborted || interrupted() {
                    break;
                }
                if self.diagnose(err, &mut out).is_err() {
                    if self.options.ex && self.any_modified() {
                        let _ = self.preserve_all();
                    }
                    return 1;
                }
                if !self.options.ex && !self.options.loose {
                    return 1;
                }
            }
        }
        self.caller = None;
        self.opened();
        if self.options.ex && !self.options.script && !self.quit && !self.visual {
            let _ = writeln!(
                out,
                "Entering Ex mode.  Type \"visual\" to go to Normal mode."
            );
        }
        let result = loop {
            let result = self.run(input, &mut out);
            let Some(tty) = &self.terminal else {
                break result;
            };
            match tty.take_signal() {
                Some(SIGHUP | SIGTERM) => return self.hangup(&mut out),
                Some(SIGINT) => {
                    // POSIX ex exits for non-terminal input. In command mode
                    // discard the unfinished line, including any tty typeahead.
                    if self.options.ex && !io::stdin().is_terminal() {
                        return 1;
                    }
                    // A disconnect can race the interrupt. Preserve the
                    // buffer if the tty can no longer accept commands.
                    if tty.discard_input().is_err() {
                        return self.hangup(&mut out);
                    }
                    self.warned = false;
                    let message: &[u8] = if self.options.ex { b"\n" } else { b"\n?\n" };
                    if out.write_all(message).is_err() {
                        return self.hangup(&mut out);
                    }
                }
                _ => break result,
            }
        };
        if result.is_err() && self.options.ex && self.any_modified() {
            // The commands ended before the text was saved.
            let _ = self.preserve_all();
        }
        if out.flush().is_err() {
            return 1;
        }
        if let Some(status) = self.exit {
            return status;
        }
        if self.script_lines.is_some() && self.options.loose {
            return 0;
        }
        if result == Err("Unexpected end of file") && !self.options.ex {
            return if self.options.loose { 0 } else { 2 };
        }
        u8::from(refused || result.is_err() || self.failed && !self.options.loose)
    }
}

fn diagnostic(name: &[u8], error: &str) -> io::Result<()> {
    let mut err = bu_sys::messages().lock();
    err.write_all(name)?;
    writeln!(err, ": {error}")
}
