//! Command mode: counts, registers, operators, and their motions, as Vim's reference manual
//! describes them. One command, including any text typed after it, is an undo group. Dot
//! types the command's keys again at the new cursor, so it is not tied to the old range.
use crate::again::Visit;
use crate::ahead::Ahead;
use crate::digraph::{Pair, Taken};
use crate::insert::{plain_key, Insertion, Quote};
use crate::line_window::LineWindow;
use crate::motion::{first, next, prev, Keys, Offset, Pos, Shape};
use crate::select::{Select, REPLACED};

use crate::mouse::{Event, Mouse};
use crate::operate::{Replaced, Selection, Size};
use crate::pager::Pager;
use crate::places::Where;
use crate::prompt::Prompt;
use crate::rows::{LaidOut, Measured};
use crate::terminal::Step;
use crate::typing::meaning;
use crate::windows::{Aim, Windows};
use bu_bytes::ByteSlice;
use bu_lines::{Editor, Phase, Shows, Tags, CANNOT_OPEN, UNWRITABLE};
use bu_screen::Key;
use std::{cell::RefCell, io, ops::Range, rc::Rc};

pub type Result<T> = std::result::Result<T, &'static str>;
pub use bu_lines::Text;

/// The key Help, which F1 is too. It has the number that the function keys leave free.
pub(crate) const HELP: Key = Key::Function(99);
/// ASCII ESC, and the control characters that commands use.
pub const ESCAPE: u8 = 27;
pub(crate) const fn control(key: u8) -> u8 {
    key & 0x1f
}

/// A word of an abbreviation or a tag.
pub use bu_lines::classes::is_word as word;

// Local resource limit for expansion of a counted command. Reject an
// excessive count before starting an edit, including multiplied counts.
pub const MAX_COUNT: usize = 100_000;
/// The key before the commands of the windows, Ctrl-W.
pub(crate) const WINDOW: u8 = control(b'W');
/// Ctrl-W and g after it, as a prefix.
const WINDOW_G: u8 = WINDOW | 0x80;
/// zu, for one more key.
const NOT_WORD: u8 = b'u' | 0x80;
/// gr, which waits for a character.
const OVER: u8 = b'r' | 0x80;
/// g' and g`, as a prefix.
const G_LINE: u8 = b'\'' | 0x80;
const G_PLACE: u8 = b'`' | 0x80;
/// Before a G: Ctrl-End, which goes to the end of the line too.
pub(crate) const LAST: u8 = 1;
/// Ctrl-\, whose Ctrl-N and Ctrl-G end every mode.
pub(crate) const LEAVE: u8 = 28;
/// How many bytes a UTF-8 character has, which its first one tells.
pub(crate) fn length(lead: u8) -> usize {
    match lead {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    }
}
/// The most that a command which goes to a line or a column in one step takes.
const FARTHEST: usize = 999_999_999;
/// The keys after z that are about folds.
const FOLDING: &[u8] = b"aAcCdDEfFijkmMnNoOrRvxX";
/// The register whose text is what an expression gives, and the sign of its line.
pub(crate) const EXPRESSION: u8 = b'=';
/// A key that has no meaning here.
pub(crate) const NOT_HERE: &str = "Not a command here";
pub(crate) const NO_COMMAND: &str = "No such command";
const TOO_LARGE: &str = "Count too large";
/// What asks for the text of :append and its relatives.
pub(crate) const TEXT: u8 = b'.';
/// Why a key does nothing, where Vim rings and says nothing.
const SILENT: &[&str] = &[
    NO_COMMAND,
    bu_lines::ALREADY,
    "A quoted string does not extend a selection",
    "A text object extends a selection only at its end",
    "Character not found",
    "Empty register",
    "End of buffer",
    "End of line",
    "No character",
    "No delimiter",
    crate::windows::NO_PAGE,
    "No line to restore",
    "No matching delimiter",
    "No more lines",
    "No more mistakes",
    "No more paragraphs",
    "No more sections",
    "No more sentences",
    "No more words",
    "No number",
    "No previous change",
    "No previous find",
    "No selection to make again",
    "No such character",
    "No word here",
    "No such percentage",
    "No such text object",
    crate::object::NONE,
    crate::places::ONE_LINE,
    "Start of buffer",
    crate::prompt_text::ONLY_LAST,
    "Start of line",
    "The line is gone",
];
pub(crate) const NO_CHARACTER: &str = "This key has no character";

/// The keys of the last change, which dot types again.
#[derive(Clone, Default)]
pub(crate) struct Change {
    pub(crate) keys: Vec<Key>,
    /// Whether they were typed over a selection.
    pub(crate) over: bool,
    /// The size of the selection that the keys changed.
    pub(crate) size: Option<Size>,
}

/// What the message line depends on, as it was before a key.
pub(crate) struct Look {
    pub(crate) mode: String,
    pub(crate) asking: Option<u8>,
    /// The window that had the cursor, and its rows and columns.
    pub(crate) window: (usize, usize, usize),
    /// How many changes were made.
    pub(crate) made: usize,

    pub(crate) windows: usize,
    pub(crate) page: usize,
    /// The rows for messages.
    pub(crate) below: usize,
    pub(crate) top: usize,
    /// The rows of the top line that are above the screen.
    pub(crate) skip: usize,
    /// The name of the line at the top, which stays with it.
    pub(crate) first: Option<u64>,
    /// How many lines are after the last one on the screen, and the rows down to it.
    pub(crate) after: usize,
    pub(crate) folds: usize,
    pub(crate) rows: usize,
    pub(crate) end: usize,
}

/// What a message that is too long for its line loses.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Cut {
    /// The start of what vi says of a file, and the middle of a number of lines.
    #[default]
    Usual,
    Middle,
    /// Nothing: it has several lines.
    Never,
}

#[derive(Default)]
pub struct Visual {
    pub editor: Editor,
    pub pos: Pos,
    pub top: usize,
    /// How many rows of the first line are above the screen, for a line that is longer than
    /// the screen.
    pub(crate) skip: usize,
    /// The top line and the cursor's after a command that scrolled, which scrolloff leaves.
    pub(crate) scrolled: Option<(usize, usize)>,
    /// What the top line was settled for, which a second look does not settle again.
    pub(crate) settled: Option<[usize; 9]>,
    /// A top line above which not all of the rows show that stand for the lines of other texts,
    /// and how many do.
    pub(crate) filled: Option<(usize, usize)>,
    /// The command that was typed last, if no operator waited for it.
    pub(crate) ran: Option<&'static [u8]>,
    /// The line that it has to leave to open folds.
    pub(crate) ran_in: usize,
    /// Where the cursor was when the screen was drawn last.
    pub(crate) settled_at: Option<Pos>,
    /// What the closed folds on the screen show, each with its first line.
    pub(crate) fold_texts: Vec<(usize, Vec<u8>)>,
    /// How the lines are laid out.
    pub(crate) lines_laid: RefCell<Option<LaidOut>>,
    /// How many rows the line that was measured last has.
    pub(crate) measured: RefCell<Option<Measured>>,
    /// The first column that shows where lines are not folded.
    pub(crate) left: usize,
    pub height: usize,
    /// The rows of the text after a z command that makes them fewer.
    pub(crate) lowered: Option<usize>,
    /// The size of the screen.
    pub(crate) screen: (usize, usize),
    pub(crate) windows: Windows,
    /// Where the cursor is in its window, which that keeps when its size changes.
    pub(crate) aim: Aim,
    /// The display column that vertical motions keep, or the maximum for a line's end.
    pub goal: Option<usize>,
    pub backward: bool,
    pub line_mode: bool,
    /// The last line of the screen, which stays until something takes its place.
    pub message: Vec<u8>,
    /// Whether the last key had something to say.
    pub said: bool,
    /// The number that was typed so far for a list that asks for one.
    pub(crate) picked: String,
    /// The message comes after what the command printed.
    pub(crate) noted: bool,
    /// Ctrl-C ended the last command, and its own message is on the message line.
    pub(crate) ended: bool,
    /// The message is only what was typed, which the screen loses when it scrolls.
    pub(crate) typed: bool,
    /// Whether the message is a line that a key has found.
    pub(crate) found: bool,
    /// A command line started where the output of a command was, so that the whole screen
    /// comes back after it, without what was typed.
    pub(crate) returns: bool,
    /// The top of the screen and the rows above it before it showed where the search that is
    /// being typed goes.
    pub(crate) previewed: Option<(usize, usize)>,
    /// What the mouse holds of a pop-up window, and where the cursor was when they were told.
    pub(crate) popup_held: Option<crate::popups::Held>,
    pub(crate) popup_place: Option<(usize, usize)>,
    /// What a message that is too long loses.
    pub(crate) cut: Cut,
    /// The commands of the command line run, which the message line does not show.
    pub(crate) starting: bool,
    /// The rows of the text that the screen showed last.
    pub(crate) drawn: Vec<Vec<u8>>,
    /// The rows below it, with the messages.
    pub(crate) drawn_below: Vec<Vec<u8>>,
    /// What they said, for the screen when there is one.
    pub(crate) unseen: Vec<u8>,
    /// Output that covers the text.
    pub pager: Option<Pager>,

    /// What was on the screen with such output when a command line started, which stays
    /// until the command has run.
    pub(crate) covered: Option<Vec<Vec<u8>>>,
    pub prompt: Prompt,
    /// What events were told last.
    pub(crate) watch: crate::watch::Watch,
    /// What the next key is for in a terminal.
    pub(crate) step: crate::terminal::Step,
    pub asking: Option<u8>,
    pub(crate) line_window: Option<LineWindow>,
    /// The cursor can be after the last character of its line until the next key.
    pub(crate) beyond: bool,
    /// The command line that takes text, and the lines of it so far. Each comes at a prompt
    /// without a sign, whose name in `asking` is TEXT.
    pub(crate) gathered: (Vec<u8>, Vec<Vec<u8>>),
    /// Where the change that is being made started in the line that it changed last. The change
    /// list has that place.
    pub(crate) entry: Option<Pos>,
    /// The other end of a selection.
    pub anchor: Option<(Pos, Shape)>,
    /// The cursor moved to the start of a selection, or to before it, and shows at the start
    /// of a tab.
    pub(crate) ahead: bool,
    pub inserting: bool,
    pub insertion: Insertion,
    /// Whether the last key's command failed, which ends a macro and a repeat.
    pub failed: bool,
    pub register: Option<u8>,
    pub redraw: bool,
    pub alert: bool,
    pub cols: usize,
    pub show_match: Option<Pos>,
    /// Which of the matches the last search went to, where shortmess wants that.
    pub counted: String,
    /// Whether a key was typed after the message, so that with showcmd it ends before the
    /// room for the keys of a command.
    pub(crate) clipped: bool,
    /// The cursor is at that place now.
    pub matched: bool,
    /// :noh keeps hlsearch quiet until the next search.
    pub(crate) unlit: bool,
    /// Lines that are put get the indent of the cursor's line.
    pub(crate) aligned: bool,
    /// Whether all windows with scrollbind go to where this one is.
    pub(crate) binds: bool,
    /// The register that q records in, and the keys so far.
    pub recording: Option<(u8, Vec<u8>)>,
    /// The command line is that of the operator !, which dot repeats.
    pub(crate) filtering: bool,
    /// How many jumps of the list Ctrl-O went back.
    pub(crate) jumped: usize,
    /// How many changes the buffer had when the list of them was last up to date, without
    /// and with what was undone and done again, and how many of them g; went back.
    pub(crate) made: (usize, usize),
    pub(crate) change: Option<usize>,
    /// Whether the cursor goes to the middle of the screen.
    pub(crate) middle: bool,
    /// The number of the file whose text started here last.
    shown: Option<usize>,
    pub(crate) selected: Option<Selection>,
    /// What selection a text was put over last.
    pub(crate) replaced: Option<Replaced>,
    pub(crate) expansion: usize,
    /// What `expansion` is for keys that the user typed, and not a mapping.
    pub(crate) typed_at: usize,
    /// The bytes of a character that langmap can have another for, as far as they have come.
    pub(crate) spelled: Vec<u8>,
    /// Lines went away before the cursor, which goes to the start of a closed fold.
    pub(crate) landed: bool,
    /// The first line that this window has by scrollbind. That can be one that its text does not
    /// have, where the others have more lines.
    pub(crate) bound: Option<isize>,
    /// The window had cursorbind when it was the current one last.
    pub(crate) leads: bool,
    /// Whether the last commands for a change of the mode were those of InsertEnter.
    pub(crate) fired: bool,
    /// Where the search that is being typed starts, after Ctrl-G or Ctrl-T.
    pub(crate) search_start: Option<Pos>,
    /// What a command printed last, for g<.
    pub(crate) printed: Option<Pager>,
    /// The keys are those of :normal, whose command line stays in sight.
    pub(crate) normal: bool,
    /// The keys are those of a mapping with <silent>, so that the message line shows none of
    /// their command lines and patterns.
    pub(crate) silent: bool,
    /// The command of a mapping with <Cmd>, as far as its keys have come.
    pub(crate) commanding: Option<Vec<u8>>,
    /// The last expression that was typed for a register, with whether that was in the sandbox,
    /// and the command line that it was typed for: its kind, its text, and the place in it.
    pub(crate) expression: (Vec<u8>, bool),
    pub(crate) outer: Option<(u8, Vec<u8>, usize)>,
    /// Whether that line had the mappings of a language.
    pub(crate) outer_language: bool,
    /// The value of the expression that is typed takes the place of that line.
    pub(crate) rewrites: bool,
    /// What the options with formats make for the window that is drawn now.
    pub(crate) formats: [Vec<bu_lines::status::Item>; 4],
    /// The mode while the windows are drawn, whichever of them is current then.
    pub(crate) drawing: Option<&'static str>,
    /// How a v, a V, or a Ctrl-V after an operator changes what it takes.
    pub(crate) force: Option<Shape>,
    /// Whether the selection goes up to the ends of its lines, as $ leaves it.
    pub(crate) selected_to_end: bool,
    /// The last command was a motion.
    pub(crate) moved: bool,
    /// Where the last change was, for the mark that . names.
    pub(crate) changed: Option<Pos>,
    /// The last keys named a register for the command that follows.
    pub(crate) naming: bool,
    /// Whether what is typed takes the place of the selection.
    pub(crate) select: Select,
    /// Whether the selection comes back after a mapping of Select mode that ends it: not after gV.
    pub(crate) reselects: bool,
    /// The change is of what was typed over a selection.
    pub(crate) over: bool,
    /// Keys that a command leaves for insert mode.
    pub(crate) pushed: Vec<Key>,
    /// The files with a prompt whose insertion Ctrl-W left.
    pub(crate) prompted: std::collections::BTreeSet<usize>,
    /// Keys that an expression made, and that no mapping changes.
    pub(crate) following: Vec<u8>,
    pub(crate) count: usize,
    pub(crate) op: Option<(u8, usize)>,
    pub(crate) prefix: Option<u8>,
    /// The first bytes of a character whose others are to come.
    pub(crate) partial: Vec<u8>,
    pub(crate) keys: Vec<Key>,
    pub(crate) size: Option<Size>,
    /// How much the last operator on a selection took.
    pub(crate) operated: Option<Size>,
    /// The columns of a block whose size is that of an earlier one.
    pub(crate) sized: Option<(usize, usize)>,
    /// How far the cursor and the start of the selection are past their places, where no text is:
    /// the option virtualedit. Each holds as long as the place is the same.
    pub(crate) outside: [Option<(Pos, usize)>; 2],
    /// The same of the place that a motion goes to.
    pub(crate) arrival: Option<(Pos, usize)>,
    /// A block is copied or put without the blanks at the ends of its lines.
    pub(crate) trimmed: bool,
    /// Whether the motion ends where it says, also at the start of a line.
    pub(crate) exact: bool,
    pub(crate) last: Rc<Change>,
    pub(crate) repeating: bool,
    /// Where from its match a search goes, for n and N too.
    pub(crate) offset: Offset,
    /// Where the cursor was when an operator was typed.
    pub(crate) origin: Pos,

    /// Keys that something typed and that are not used yet.
    pub(crate) coming: Rc<Ahead>,
    /// Keys that can be the start of a mapping.
    pub(crate) waiting: Vec<Key>,
    /// Whether the keys that come now are not to be mapped.
    pub(crate) literal: bool,
    /// Whether the keys of the mapping that comes next are only mapped where a script's own
    /// mapping is named.
    pub(crate) local: bool,
    /// Whether the keys that come now are those of a mapping that was typed into the text,
    /// which can end a change, and do not make one together.
    pub(crate) splits: bool,
    /// The character that r, f, or t takes comes with Ctrl-V or Ctrl-K.
    pub(crate) awaited: Option<Awaited>,
    /// The line of the cursor as it was before it was changed, for U.
    pub(crate) watched: Option<(u64, Text, usize)>,
    /// Whether the last motion or selection took the character at its end.
    pub(crate) including: bool,
    /// Whether the operator that comes next has a selection.
    pub(crate) choosing: bool,
    /// Whether the cursor of this selection went past a character that a motion ended on, as it
    /// does with selection=exclusive.
    pub(crate) passed: bool,
    /// How many lines the text had then.
    pub(crate) watched_lines: usize,
    /// Where the line of `watched` was then, which is probably where it still is.
    watched_row: usize,
    /// The last line that was changed before that, as it was.
    pub(crate) original: Option<(u64, Text, usize)>,
    pub(crate) zsize: usize,
    pub(crate) mouse: Mouse,
    /// The looks at other windows that go on, one within the other.
    pub(crate) visits: Vec<Visit>,
}

/// What a character that is not a plain key comes with.
pub(crate) enum Awaited {
    Pair(Pair),
    Quote(Quote),
}

/// What the option foldopen calls a command.
fn reason(keys: Keys) -> &'static [u8] {
    match keys {
        (0, b'h' | b'l' | b' ' | 8 | b'w' | b'W' | b'b' | b'B' | b'e' | b'E')
        | (0, b'0' | b'^' | b'$' | b'f' | b'F' | b't' | b'T' | b';' | b',') => b"hor",
        (0, b'(' | b')' | b'{' | b'}') => b"block",
        (b'[' | b']', b'\'' | b'`') => b"mark",
        (b'[' | b']', b's' | b'S') => b"search",
        (b'[' | b']', _) => b"block",
        (0, b'%') => b"percent",
        (0, b'G') | (b'g', b'g' | b'o') => b"jump",
        (0, b'\'' | b'`' | 9 | 15) | (b'g', b';' | b',') => b"mark",
        (0, b'n' | b'N' | b'*' | b'#' | b'/' | b'?')
        | (b'g', b'*' | b'#' | b'd' | b'D' | b'n' | b'N') => b"search",
        (0, b'u' | 18) | (b'g', b'-' | b'+') => b"undo",
        (0, 29 | 20) | (b'g', 29) => b"tag",
        _ => b"other",
    }
}

/// The same for a command line, by the start of its name.
fn line_reason(word: &[u8]) -> &'static [u8] {
    const TAGS: [&str; 9] = [
        "tag",
        "tjump",
        "tselect",
        "tnext",
        "tprevious",
        "tNext",
        "trewind",
        "tfirst",
        "tlast",
    ];
    let is = |name: &&str| word.len() > 1 && name.as_bytes().starts_with(word);
    match TAGS.iter().any(|name| is(&name)) || is(&"pop") {
        true => b"tag",
        false => b"other",
    }
}

impl Visual {
    /// What types the keys of :normal where there is no screen. Its size is that of a
    /// terminal that does not tell.
    pub fn typist() -> Self {
        Self {
            top: 1,
            height: 23,
            lowered: None,
            ..Default::default()
        }
    }
    pub(crate) fn width(&self) -> usize {
        match self.cols {
            0 => 80,
            cols => cols,
        }
    }
    pub fn new(editor: Editor) -> Self {
        let mut v = Self {
            editor,
            top: 1,
            ..Default::default()
        };
        v.windows.before = crate::windows::NONE;
        v.editor.ask = true;
        v.shown = Some(v.editor.number());
        v.sync();
        if let Some((row, Some(col))) = v.editor.went.take() {
            // A command of the startup files, or a mark, says where the first file starts.
            v.pos = v.clamp(Pos::new(row, col), false);
        }
        v.prompt.lend(&mut v.editor.histories);
        v.prompt.exchange(&mut v.editor.session.lines, true);
        v.offset = v.editor.session.way.into();
        v.unlit = v.editor.session.dark;
        v
    }
    /// Give the next session what this one had.
    pub(crate) fn remember(&mut self) {
        self.prompt.exchange(&mut self.editor.session.lines, false);
        self.editor.session.way = self.offset.into();
        self.editor.session.dark = self.unlit || !self.editor.flag("hlsearch");
        self.editor.remember();
    }
    pub fn sync(&mut self) {
        let row = self.editor.buffer.current().max(1);
        self.pos = Pos::new(row, first(self.line(row)));
        self.goal = None;
    }
    pub(crate) fn reset(&mut self) {
        self.register = None;
        self.filtering = false;
        self.zsize = 0;
        self.op = None;
        self.force = None;
        self.exact = false;
        self.trimmed = false;
        self.prefix = None;
        self.count = 0;
        self.asking = None;
        self.awaited = None;
        self.partial.clear();
        self.keys.clear();
        self.size = None;
    }

    /// Whether the keys are a command of Vim that is not here, and not just any keys.
    fn lacks_command(&self) -> bool {
        let [.., before, last] = &[&[Key::Escape], &self.keys[..]].concat()[..] else {
            return false;
        };
        let Key::Byte(last) = last else {
            return false;
        };
        let known: &[u8] = match before {
            Key::Byte(b'z') => b"",
            Key::Byte(b'g') => b"QRx",
            Key::Byte(b'[' | b']') => b"*#/",
            Key::Byte(WINDOW) => b"\x06\x0c\x1afFg",
            Key::Byte(b'q') => b":/?",
            _ => b"\x1cK",
        };
        known.contains(last)
    }

    /// Say why a command failed, and end it.
    pub(crate) fn fail(&mut self, error: &'static str) {
        self.complain(error);
        self.stop();
    }

    /// Say why a command failed.
    pub(crate) fn complain(&mut self, error: &'static str) {
        let error = match error {
            NOT_HERE if !self.lacks_command() => NO_COMMAND,
            _ => error,
        };
        // Vim rings for a key that does nothing, and says why a command failed.
        let quiet = SILENT.contains(&error);
        // Measured: that nothing is left to undo is no failure.
        let told = matches!(error, "Nothing to undo" | "Nothing to redo");
        if !quiet && !told && self.expansion > 0 && self.editor.throw(error) {
            return;
        }
        self.editor.rang |= quiet || told;
        self.alert =
            (quiet || self.editor.flag("errorbells")) && self.editor.value("belloff").is_empty();
        if quiet {
            return;
        }
        let mut explained = self.editor.explain(error);
        self.editor.keep_message(&explained);
        if error == NOT_HERE {
            let mut keys = Vec::new();
            for key in &self.keys {
                crate::typing::encode(key, &mut keys);
            }
            explained.extend_from_slice(b": ");
            for b in keys {
                match b {
                    0..32 => explained.extend([b'^', b | 0x40]),
                    _ => explained.push(b),
                }
            }
        }
        self.say(if self.editor.flag("terse") {
            b"?".to_vec()
        } else {
            explained
        });
        self.cut = if told { Cut::Usual } else { Cut::Never };
        self.noted = true;
        if told && self.recording.is_some() {
            // Measured: the name of the register takes its place.
            self.unsay();
            return;
        }
        let line = self.message.clone();
        if error == bu_lines::SAID {
            self.editor.echoed = (line.clone(), vec![(0, b"ErrorMsg".to_vec())]);
        }
        if let (UNWRITABLE, Some(name)) = (error, line.strip_suffix(CANNOT_OPEN)) {
            // Measured: the name of the file is there first, as for a file that is saved.
            self.message = [name, b"\n", &line].concat();
        }
        self.editor.messages.push(line);
    }

    /// End the command, and the keys that come after it.
    fn stop(&mut self) {
        self.failed = true;
        self.inserting = false;
        self.reset();
    }

    /// Say what was done, which :messages shows again.
    pub(crate) fn tell(&mut self, text: impl Into<Vec<u8>>) {
        let text = text.into();
        self.editor.note_down(&text);
        self.say(text);
    }
    /// Put something on the message line.
    pub(crate) fn say(&mut self, text: impl Into<Vec<u8>>) {
        self.message = text.into();
        self.clipped = false;
        self.counted.clear();
        (self.said, self.typed, self.cut) = (true, false, Cut::Usual);
        self.found = false;
    }

    /// Take back what this key has said.
    pub(crate) fn unsay(&mut self) {
        self.message.clear();
        self.said = false;
    }

    /// The cursor's line at the last key, if it is not what it was.
    fn changed_line(&self) -> Option<&(u64, Text, usize)> {
        let saved = self.watched.as_ref()?;
        let buffer = &self.editor.buffer;
        let row = [self.pos.row, self.watched_row]
            .into_iter()
            .find(|&row| buffer.line_id(row) == Some(saved.0))
            .or_else(|| buffer.position_near(saved.0, self.pos.row))?;
        (self.line(row) != saved.1.as_ref()).then_some(saved)
    }

    /// Keep the line that has the cursor for U, before it changes.
    pub(crate) fn watch_line(&mut self) {
        let lines = self.editor.buffer.len();
        if std::mem::replace(&mut self.watched_lines, lines) != lines && !self.inserting {
            // Only changes within one line can be taken back.
            (self.watched, self.original) = (None, None);
        }
        let id = self.editor.buffer.line_id(self.pos.row);
        let changed = self.changed_line().is_some();
        let known = self
            .watched
            .as_ref()
            .is_some_and(|saved| Some(saved.0) == id);
        let again = self
            .original
            .as_ref()
            .filter(|saved| Some(saved.0) == id && !known);
        if let Some(again) = again.filter(|_| !changed) {
            // The line that changed last goes on from what it was before its first change.
            self.watched = Some(again.clone());
        } else if !known || !changed && !self.inserting {
            // The first typed byte creates line one in an empty buffer.
            let before = if self.inserting && self.watched.is_none() {
                &b""[..]
            } else {
                self.line(self.pos.row)
            };
            let now = id.map(|id| (id, before.into(), self.pos.col));
            let last = std::mem::replace(&mut self.watched, now);
            if changed {
                self.original = last;
            }
        }
        if id.is_some() && self.watched.as_ref().map(|saved| saved.0) == id {
            self.watched_row = self.pos.row;
        }
    }

    pub(crate) fn raw_key(&mut self, key: Key, out: &mut dyn io::Write) {
        self.watch_line();
        self.failed = false;
        if self.popup_key(&key, out) || self.command_key(&key, out) || self.program_key(&key, out) {
            return;
        }
        self.moved = false;
        self.naming = false;
        self.beyond = false;
        let once = self.insertion.once.is_some();
        // Measured: insert mode goes on where a selection had its cursor.
        let mouse = Event::of(&key).is_some();
        let kept = once && self.anchor.is_some() && (key == Key::Escape || mouse);
        // Measured: it also goes on past the end of the line where a selection started there.
        let start = self.anchor.map(|(anchor, _)| anchor.min(self.pos));
        let ends = |start: &Pos| start.col > 0 && start.col == self.line(start.row).len();
        let after = start
            .filter(|start| once && !mouse && ends(start))
            .map(|start| start.row);
        let from = self.pos;
        if self.keys.is_empty() && self.editor.question().is_none() {
            self.place();
            self.clipped = true;
        }
        // Ctrl-J is Enter, except as a motion.
        let entered = key == Key::Byte(10) && (self.inserting || self.asking.is_some());
        let key = if entered && !self.insertion.quoting() {
            Key::Enter
        } else {
            key
        };
        if self.idle() {
            self.editor.forget_modifiers();
        }
        if self.is_selecting() && self.register.is_none() {
            // The keys before made or moved the selection.
            self.keys.clear();
        }
        self.keys.push(key.clone());
        self.editor.update_folds();
        let text = (self.editor.buffer.revision(), self.editor.folds_version());
        let (inserting, home) = (self.inserting, key == Key::Home);
        self.ran = None;
        let result = self.assemble(key, out);
        self.editor.update_folds();
        // Measured: Home opens none.
        self.open_folds(inserting, result.is_ok() && !home);
        if (self.editor.buffer.revision(), self.editor.folds_version()) != text {
            // Measured: after a scroll, scrolloff counts again once the text changes.
            self.scrolled = None;
        }
        let result = result.and_then(|()| self.settle_line_window(out));
        match result {
            // The user said so, and knows.
            Err(bu_lines::REFUSED) => self.stop(),
            Err(e) => self.fail(e),
            Ok(()) => {}
        }
        if self.anchor.is_none() {
            self.passed = false;
            if !self.repeating {
                self.sized = None;
            }
        }
        // A selection can reach the end of its line, past the last character.
        let past = self.inserting || self.takes_end() || self.beyond || kept;
        self.pos = self.clamp(self.pos, past);
        self.mouse.pulled &= mouse || self.anchor.is_some();
        if self.pos != from || self.anchor.is_none() {
            self.look_ahead();
        }
        if self.idle() {
            self.remember_change();
            if inserting && !self.insertion.goes_on {
                // Measured: dot repeats an insertion without text too.
                self.keep_keys();
            }
            self.keys.clear();
            self.size = None;
            self.over = false;
            self.register = None;
            self.place();
            // The mouse can start and end what Ctrl-O does at once.
            let once = once || mouse && self.insertion.once.is_some();
            if once && !std::mem::take(&mut self.insertion.stops) {
                if let Some(end) = self.insertion.once.as_mut().filter(|_| after.is_some()) {
                    *end = after;
                }
                self.resume_insertion();
            }
        }
        self.settle_selecting();
        if !self.following.is_empty() {
            let keys = std::mem::take(&mut self.following);
            self.expand(&keys, 1, false, false, out);
        }
        for key in std::mem::take(&mut self.pushed) {
            self.fire_mode(out);
            self.feed(key, out);
        }
    }

    /// Remember the command that was typed, for foldopen.
    fn note_command(&mut self, op: Option<u8>, keys: Keys) {
        if self.expansion == 0 {
            self.ran = op.is_none().then(|| reason(keys));
            // Measured: these open nothing in the line that they start in.
            let stays = matches!(keys, (0, b'%') | (b'[' | b']', b'\'' | b'`'));
            self.ran_in = if stays { self.pos.row } else { 0 };
        }
    }

    /// Open the folds at the cursor as far as the option foldopen says so for what was typed,
    /// and close others as foldclose does.
    fn open_folds(&mut self, was_inserting: bool, moved: bool) {
        if self.editor.flag("diff") && self.editor.value("foldmethod") == b"diff" {
            // The folds are those of the text as it is now.
            self.compare_windows();
            self.editor.update_folds();
        }
        if !self.editor.has_folds() {
            return;
        }
        if self.inserting {
            return self.editor.show_line(self.pos.row);
        }
        if self.expansion > 0 {
            // Vim's reference manual, foldopen: not for the keys of a mapping.
            return;
        }
        let kind = match self.ran {
            _ if was_inserting => &b"insert"[..],
            Some(kind) if moved && self.ran_in != self.pos.row => kind,
            _ => return,
        };
        if self.opens_folds(kind) {
            self.editor.show_line(self.pos.row);
        }
    }
    fn opens_folds(&self, name: &[u8]) -> bool {
        let mut parts = self.editor.value("foldopen").split(|&b| b == b',');
        parts.any(|part| part == name)
    }

    /// What is done to folds before the next key: foldclose closes those without the cursor, and
    /// a selection takes the whole of a closed fold.
    pub(crate) fn settle_folds(&mut self) {
        let landed = std::mem::take(&mut self.landed);
        self.editor.update_folds();
        if !self.editor.has_folds() || self.asking.is_some() {
            return;
        }
        if self.editor.value("foldclose") == b"all" {
            self.editor.close_other_folds(self.pos.row);
        }
        if self.opens_folds(b"all") {
            self.editor.show_line(self.pos.row);
        }
        if let Some((anchor, _)) = self.anchor.as_mut().filter(|_| !self.inserting) {
            let (low, high) = match *anchor <= self.pos {
                true => (anchor, &mut self.pos),
                false => (&mut self.pos, anchor),
            };
            if let Some((first, _)) = self.editor.closed_fold(low.row) {
                *low = Pos::new(first, 0);
            }
            if let Some((_, last)) = self.editor.closed_fold(high.row) {
                let line = self.editor.buffer.line(last).unwrap_or_default();
                *high = Pos::new(last, line.len());
            }
        } else if landed {
            let row = self.editor.fold_start(self.pos.row);
            if row < self.pos.row {
                self.pos = Pos::new(row, self.landing(row));
            }
        }
    }

    /// Keep the keys of an operator for dot, whose change a command line has made and closed.
    pub(crate) fn keep_keys(&mut self) {
        if !self.keys.is_empty() && !self.repeating {
            self.last = Rc::new(Change {
                keys: std::mem::take(&mut self.keys),
                over: std::mem::take(&mut self.over),
                size: self.size.take(),
            });
        }
    }

    /// What the dot repeats: Typist::lend_change().
    pub(crate) fn kept_change(&mut self) -> Box<dyn std::any::Any> {
        Box::new(self.last.clone())
    }
    pub(crate) fn put_change(&mut self, change: Box<dyn std::any::Any>) {
        if let Ok(change) = change.downcast::<Rc<Change>>() {
            self.last = *change;
        }
    }

    /// Close the undo group, and keep the keys that made it for dot.
    pub(crate) fn remember_change(&mut self) {
        let finished = self.close_change() | std::mem::take(&mut self.insertion.parted);
        if finished {
            self.keep_keys();
        }
    }

    /// Close the undo group. Returns whether it changed the text.
    pub(crate) fn close_change(&mut self) -> bool {
        let changed = self.changed.take();
        let finished = self.editor.buffer.finish();
        if let Some(p) = changed.filter(|_| finished && !self.editor.buffer.unnoted) {
            let p = self.clamp(p, false);
            let _ = self.editor.buffer.mark(b'.', p.row, p.col);
        }
        let made = (self.editor.buffer.made(), self.editor.buffer.steps());
        let before = std::mem::replace(&mut self.made, made);
        if before != made {
            self.leave_change(before.0 != made.0);
        }
        self.entry = None;
        finished
    }

    /// Close the undo group here, also within the keys of a mapping, which are one otherwise.
    pub(crate) fn split_change(&mut self) -> bool {
        let finished = self.close_change();
        self.editor.buffer.settle();
        self.made = (self.editor.buffer.made(), self.editor.buffer.steps());
        self.place();
        finished
    }

    /// Note where the change that is being made is.
    pub(crate) fn enter_change(&mut self, p: Pos) {
        if self.entry.is_none_or(|entry| entry.row != p.row) {
            self.entry = Some(p);
        }
    }

    /// Put the place of the last change at the end of the change list. Changes near each
    /// other in one line are one place, and an undo or a redo takes the place of the last one.
    fn leave_change(&mut self, new: bool) {
        if std::mem::take(&mut self.editor.buffer.unnoted) {
            return;
        }
        let entry = self.entry.filter(|p| p.row <= self.end());
        let entry = entry.map(|p| (p.row, p.col));
        let Some((row, col)) = entry.or_else(|| self.editor.buffer.marked(b'.').ok()) else {
            return;
        };
        let Some(id) = self.editor.buffer.line_id(row) else {
            return;
        };
        self.change = None;
        let last = self.editor.buffer.changes.last();
        let last = last.map(|last| self.editor.buffer.heir(last.0));
        let changes = &mut self.editor.buffer.changes;
        match changes.last_mut().filter(|_| !new || last == Some(id)) {
            Some(last) => *last = (id, col),
            None => changes.push((id, col)),
        }
        // Vim's reference manual, changelist: it keeps 100.
        let extra = changes.len().saturating_sub(100);
        changes.drain(..extra);
        self.editor.buffer.follow_line(id);
    }

    /// Whether the next key is a character or a name, and not a command.
    pub(crate) fn is_taking_a_character(&self) -> bool {
        self.prefix.is_some()
            || !self.partial.is_empty()
            || self.insertion.quoting()
            || self.prompt.quoting()
            || self.commanding.is_some()
            || !matches!(self.step, Step::Program | Step::Expression)
    }

    /// The next command takes this register.
    pub(crate) fn name_register(&mut self, name: u8) {
        self.register = Some(name);
        self.naming = true;
    }

    /// Tell the editor the count, the register, and the operator that were typed so far.
    pub(crate) fn note_count(&mut self) {
        let operator = self.op.map_or(Vec::new(), |(op, _)| match op {
            b'u' | b'U' | b'~' | b'?' | b'q' | b'w' | b'@' => vec![b'g', op],
            b'f' => vec![b'z', op],
            op => vec![op],
        });
        if self.editor.given.0 != self.count {
            self.editor.count_before = self.editor.given.0;
        }
        self.editor.given = (self.count, self.register, operator);
    }

    /// The same for a command that starts now, so that the count before it is the one of the
    /// command before.
    pub(crate) fn start_count(&mut self) {
        let before = self.editor.given.0;
        self.note_count();
        self.editor.count_before = before;
    }

    /// Give the operator that waits a new selection.
    pub(crate) fn operate_selection(&mut self, op: u8, out: &mut dyn io::Write) -> Result<()> {
        let prefix = if b"?qw@".contains(&op) { b'g' } else { 0 };
        self.command((prefix, op), out)
    }

    /// Whether the last command is complete, though its selection stays.
    pub(crate) fn is_between_keys(&self) -> bool {
        self.prefix.is_none() && self.count == 0 && self.partial.is_empty() && !self.naming
    }

    /// Whether an operator waits for its motion, or a key for the one after it.
    pub(crate) fn is_mid_command(&self) -> bool {
        self.op.is_some() || self.prefix.is_some()
    }

    /// Whether the last key was one that waits for another.
    pub(crate) fn is_after(&self, key: u8) -> bool {
        self.prefix == Some(key)
    }

    /// Whether an operator waits for its motion.
    pub(crate) fn is_operating(&self) -> bool {
        self.op.is_some()
    }

    /// Whether a command has ended, so that the next key starts another.
    pub(crate) fn idle(&self) -> bool {
        !self.inserting
            && self.partial.is_empty()
            && self.asking.is_none()
            && self.editor.question().is_none()
            && !self.editor.picks()
            && self.editor.pulled.is_none()
            && self.op.is_none()
            && self.prefix.is_none()
            && self.count == 0
            && self.anchor.is_none()
            && !self.naming
    }

    /// Whether a selection is all that is going on.
    pub(crate) fn is_selecting(&self) -> bool {
        let still = self.partial.is_empty() && self.asking.is_none() && self.op.is_none();
        self.anchor.is_some() && still && self.prefix.is_none() && self.count == 0 && !self.naming
    }

    /// Note on which side of the start of the selection the cursor is.
    pub(crate) fn look_ahead(&mut self) {
        let before = self.leaves_end();
        self.ahead = self
            .anchor
            .is_some_and(|(anchor, _)| before || self.pos <= anchor);
    }

    /// Tell the buffer where the cursor is, so that undoing the next change returns here.
    pub(crate) fn place(&mut self) {
        self.editor.buffer.place(self.pos.row, self.pos.col);
    }

    /// Put the bytes of a character together before a command sees them.
    fn assemble(&mut self, key: Key, out: &mut dyn io::Write) -> Result<()> {
        let Key::Byte(b) = key else {
            for b in std::mem::take(&mut self.partial) {
                self.dispatch(Key::Byte(b), &[b], out)?;
            }
            return self.dispatch(key, &[], out);
        };
        if !self.partial.is_empty() && b & 0xc0 != 0x80 {
            for b in std::mem::take(&mut self.partial) {
                self.dispatch(Key::Byte(b), &[b], out)?;
            }
        }
        self.partial.push(b);
        if self.partial.len() < length(self.partial[0]) {
            return Ok(());
        }
        let character = std::mem::take(&mut self.partial);
        self.dispatch(Key::Byte(character[0]), &character, out)
    }

    fn dispatch(&mut self, key: Key, character: &[u8], out: &mut dyn io::Write) -> Result<()> {
        if self.editor.pulled.is_some() {
            return self.menu_key(&key, out);
        }
        if let Some(event) = Event::of(&key) {
            return self.mouse_event(event, out);
        }
        let key = meaning(self.key_of_model(key)?);
        if self.line_window_key(&key, out)? {
            return Ok(());
        }
        if self.inserting && self.asking.is_none() {
            if matches!(key, HELP | Key::Function(1)) && !self.insertion.quoting() {
                // Vim's reference manual, i_<F1>: it stops the insertion.
                self.input_key(Key::Escape, &[])?;
                return self.ex(b"help", out);
            }
            // Shift-Tab is a Tab here.
            return match key {
                Key::Modified(base, 1) if *base == Key::Byte(b'\t') => self.input_key(*base, b"\t"),
                key => self.input_key(key, character),
            };
        }
        if self.asking.is_some() {
            return self.answer(key, character, out);
        }
        if self.editor.question().is_some() {
            return self.reply(&key, out);
        }
        if self.editor.picks() {
            if key != Key::Byte(b':') {
                return self.pick_key(&key, out);
            }
            // Measured: what comes after the list runs before the next command line opens.
            self.pick(Some(0), out)?;
            if self.editor.waits() {
                return Ok(());
            }
        }
        // A paste and an Escape act on the selection too, and are no commands.
        self.selected_to_end = self.anchor.is_some() && self.goal == Some(usize::MAX);
        if let (Some(awaited), Some(prefix)) = (self.awaited.take(), self.prefix) {
            return self.awaited_key(awaited, prefix, key, character, out);
        }
        if matches!(key, Key::Escape | Key::Byte(3)) {
            let nothing = self.idle() && self.count == 0 && self.register.is_none();
            let how = match self.editor.buffer.modified() {
                true => "Type  :qa!  and press <Enter> to abandon all changes and exit vi",
                false => "Type  :qa  and press <Enter> to exit vi",
            };
            if key == Key::Byte(3) && nothing && self.anchor.is_none() {
                self.say(how);
            }
            // The window of :echowindow closes in place of a beep.
            let beeps = nothing && self.anchor.is_none() && !self.editor.hide_messages(out);
            self.editor.rang |= beeps;
            // Measured: a key that waits for another one takes any, and the selection stays.
            let waited = self.prefix.is_some() && self.anchor.is_some();
            self.reset();
            if waited {
                return Ok(());
            }
            if self.anchor.is_some() && key == Key::Byte(3) {
                // Measured: it ends insert mode too.
                self.insertion.stops = self.insertion.once.take().is_some();
            }
            self.unselect();
            return Ok(());
        }
        if self.is_replacing_selection()
            && self.prefix.is_none()
            && self.select_key(&key, character, out)?
        {
            return Ok(());
        }
        if matches!(key, Key::Enter | Key::Byte(b'-' | 13))
            && self.editor.is_folder()
            && self.idle()
            && self.anchor.is_none()
        {
            self.reset();
            self.locate();
            return match self.editor.from_folder(key == Key::Byte(b'-')) {
                Some(Ok(command)) => self.ex(&command, out),
                Some(Err(text)) => {
                    self.say(text);
                    Ok(())
                }
                None => Ok(()),
            };
        }
        let k = match key {
            Key::Byte(b) => b,
            Key::Backspace => 8,
            Key::Left => b'h',
            Key::Right => b'l',
            Key::Up => b'k',
            Key::Down => b'j',
            Key::Enter => 13,
            Key::Home => b'0',
            Key::End => b'$',
            Key::Delete => b'x',
            Key::Insert if self.anchor.is_some() && self.prefix.is_none() => return Ok(()),
            Key::Insert => b'i',
            Key::PageUp => control(b'B'),
            Key::PageDown => control(b'F'),
            // Ctrl-Page Down and Ctrl-Page Up
            Key::Modified(key, 4) if *key == Key::PageDown && self.prefix.is_none() => {
                return self.command((b'g', b't'), out);
            }
            Key::Modified(key, 4) if *key == Key::PageUp && self.prefix.is_none() => {
                return self.command((b'g', b'T'), out);
            }
            Key::Modified(key, bits) if self.prefix.is_none() => {
                let word = if bits == 4 {
                    [b'B', b'W']
                } else {
                    [b'b', b'w']
                };
                return match *key {
                    Key::Left => self.command((0, word[0]), out),
                    Key::Right => self.command((0, word[1]), out),
                    Key::Home => self.command((b'g', b'g'), out),
                    Key::End => self.command((LAST, b'G'), out),
                    _ => Ok(()),
                };
            }
            HELP | Key::Function(1)
                if self.anchor.is_none() && self.op.is_none() && self.prefix.is_none() =>
            {
                self.reset();
                return self.ex(b"help", out);
            }
            Key::Function(_) | Key::Unknown(_) if self.prefix.is_none() => return Ok(()),
            Key::Function(_) | Key::Modified(..) | Key::Unknown(_) => return Err(NO_COMMAND),
            Key::Paste(data) => return self.paste(&data),
            Key::Escape => unreachable!(),
        };
        // Home is a motion even after a count.
        let digit = k.is_ascii_digit() && matches!(self.keys.last(), Some(Key::Byte(_)));
        if self.prefix.is_none() && digit && (k != b'0' || self.count != 0) {
            self.count = (self.count * 10 + usize::from(k - b'0')).min(FARTHEST);
            return Ok(());
        }
        if self.prefix == Some(WINDOW) && k.is_ascii_digit() {
            // A count can also come after Ctrl-W.
            self.count = (self.count * 10 + usize::from(k - b'0')).min(FARTHEST);
            return Ok(());
        }
        if self
            .prefix
            .is_some_and(|prefix| b"rfFtT\xf2".contains(&prefix))
        {
            self.awaited = match k {
                11 => Some(Awaited::Pair(Pair::default())),
                22 if matches!(self.prefix, Some(b'r' | OVER)) => {
                    Some(Awaited::Quote(Quote::default()))
                }
                _ => None,
            };
            if self.awaited.is_some() {
                return Ok(());
            }
        }
        if let Some(prefix) = self.prefix.take() {
            let entered = matches!(self.keys.last(), Some(Key::Enter));
            // An arrow stands for a command, and not for a character or a name.
            if character.is_empty() && !entered && b"rfFtTm'`\"@q\xf2\xa7\xe0".contains(&prefix) {
                return Err(NO_CHARACTER);
            }
            return self.prefixed(prefix, k, character, entered, out);
        }
        let selecting = self.anchor.is_some();
        if self.op.is_some() && matches!(k, b'm' | b'"' | b'Z' | WINDOW) {
            // Measured: these take the operator back without another key.
            return Err(NO_COMMAND);
        }
        let object = matches!(k, b'i' | b'a') && (self.op.is_some() || selecting);
        let replacing = k == b'r' && !selecting && self.op.is_none();
        if object
            || replacing
            || matches!(k, b'g' | b'Z' | b'm' | b'"' | b'\'' | b'`' | b'[' | b']')
            || matches!(k, b'f' | b'F' | b't' | b'T' | b'z' | WINDOW | LEAVE)
            || k == b'@' && self.op.is_none()
            || k == b'r' && selecting
        {
            self.prefix = Some(k);
            return Ok(());
        }
        if k == b'q' && self.op.is_none() {
            return self.record_macro();
        }
        if k == 13 && self.op.is_none() && self.editor.is_list() {
            return self.enter_entry(false, out);
        }
        let rotating = k == b'?' && matches!(self.op, Some((b'?', _)));
        if matches!(k, b'/' | b'?') && !rotating || k == b':' {
            if k == b':' {
                self.ask_command();
            } else {
                self.search_start = None;
                self.asking = Some(k);
            }
            return Ok(());
        }
        self.command((0, k), out)
    }

    /// Start a command line, with the lines of the selection or of the count on it.
    fn ask_command(&mut self) {
        self.start_count();
        let count = std::mem::take(&mut self.count);
        let range = if self.anchor.is_some() {
            self.leave_selection();
            "'<,'>".to_owned()
        } else {
            match count {
                0 => String::new(),
                1 => ".".to_owned(),
                n => format!(".,.+{}", n - 1),
            }
        };
        self.prompt.insert(range.as_bytes());
        self.asking = Some(b':');
    }

    /// End the selection for a command line. Measured: the cursor goes to its start.
    pub(crate) fn leave_selection(&mut self) {
        let Some((anchor, shape)) = self.anchor else {
            return;
        };
        let start = anchor.min(self.pos);
        let start = match shape {
            Shape::Lines if anchor <= self.pos => Pos::new(start.row, 0),
            Shape::Block => {
                let block = self.block_between(anchor, self.pos, false);
                let line = self.line(block.top);
                Pos::new(block.top, self.columns().at_column(line, block.left))
            }
            _ => start,
        };
        self.note_selected();
        let noted = self.windows.selected;
        self.windows.left = self.pos;
        self.unselect();
        self.windows.selected = noted;
        self.pos = self.clamp(start, false);
    }

    /// A key after Ctrl-V or Ctrl-K, for a command that takes a character.
    fn awaited_key(
        &mut self,
        awaited: Awaited,
        prefix: u8,
        key: Key,
        character: &[u8],
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let mut last = None;
        let text = match awaited {
            Awaited::Pair(pair) => match pair.take(&self.editor, &key, character) {
                Taken::First(pair) => {
                    self.awaited = Some(Awaited::Pair(pair));
                    return Ok(());
                }
                Taken::Text(text) => text,
                Taken::Nothing => {
                    self.reset();
                    return Ok(());
                }
            },
            Awaited::Quote(mut quote) => {
                let goes_on = matches!(key, Key::Byte(b) if quote.digit(b));
                if goes_on && !quote.full() {
                    self.awaited = Some(Awaited::Quote(quote));
                    return Ok(());
                }
                match quote.given() {
                    true => {
                        last = (!goes_on).then_some(key);
                        quote.text()?
                    }
                    false => plain_key(&key, character).ok_or(NO_CHARACTER)?.to_vec(),
                }
            }
        };
        self.prefix = None;
        let (first, whole) = (text.first().copied().unwrap_or(0), &text[..]);
        self.prefixed(prefix, first, whole, false, out)?;
        match last {
            // The key that ends a number has its own meaning.
            Some(key) => self.dispatch(key, character, out),
            None => Ok(()),
        }
    }

    /// The key after one that needs another.
    fn prefixed(
        &mut self,
        prefix: u8,
        k: u8,
        character: &[u8],
        entered: bool,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        match (prefix, k) {
            (b'"', EXPRESSION) if self.op.is_none() => {
                self.count = 0;
                self.asking = Some(EXPRESSION);
                Ok(())
            }
            (REPLACED, r) => self.name_replaced(r),
            (b'"', r) if r.is_ascii_alphanumeric() || b"\"-_/:.%#".contains(&r) => {
                self.register = Some(r);
                self.naming = true;
                Ok(())
            }
            (b'm', r) if r.is_ascii_alphabetic() || b"'`[]<>\"".contains(&r) => {
                self.count = 0;
                let r = if r == b'`' { b'\'' } else { r };
                self.editor.forget_far_marks(|name| name == r);
                match self.editor.buffer.len() {
                    // Measured: a text without lines takes a mark and says nothing.
                    0 => Ok(()),
                    _ => self.editor.buffer.mark(r, self.pos.row, self.pos.col),
                }
            }
            (b'\'' | b'`' | G_LINE | G_PLACE, r) => self.go_to_mark(prefix, r, out),
            (LEAVE, 14 | 7) => {
                self.reset();
                self.unselect();
                Ok(())
            }
            (b'f' | b'F' | b't' | b'T', _) => {
                let (op, n) = self.take_count()?;
                let target = if entered { b"\r" } else { character };
                self.editor.looked_for = (prefix, target.to_vec());
                self.note_command(op, (0, prefix));
                self.goal = None;
                let (p, shape) = self.find_char(prefix, target, n, false)?;
                self.apply(op, p, shape, false)
            }
            (b'i' | b'a', _) => {
                let (op, n) = self.take_count()?;
                let done = self.object(prefix == b'a', k, n, op);
                if done.is_ok() && op.is_none() {
                    self.goal = None;
                }
                done
            }
            (b'z', b'0'..=b'9') => {
                self.zsize = self
                    .zsize
                    .saturating_mul(10)
                    .saturating_add(usize::from(k - b'0'));
                self.prefix = Some(prefix);
                Ok(())
            }
            (b'z', b'p' | b'P' | b'y') if self.zsize == 0 => {
                self.trimmed = true;
                let result = self.command((prefix, k), out);
                // The operator takes it to its motion.
                self.trimmed = result.is_ok() && self.op.is_some();
                result
            }
            (b'z', _) if self.zsize == 0 && FOLDING.contains(&k) => self.command((prefix, k), out),
            (b'z', b'u') => {
                self.prefix = Some(NOT_WORD);
                Ok(())
            }
            (b'z' | NOT_WORD, b'g' | b'G' | b'w' | b'W') => {
                let (_, count) = self.take_count()?;
                self.say_word(k, prefix == NOT_WORD, count)
            }
            (b'z', b'=') => {
                let (_, count) = self.take_count()?;
                self.suggest_words(count, out)
            }
            (b'z', _) => {
                let (_, count) = self.take_count_to(FARTHEST)?;
                if self.zsize != 0 {
                    let size = std::mem::take(&mut self.zsize);
                    if !entered {
                        return Err(NOT_HERE);
                    }
                    // Measured: the text and the cursor stay where they are, if they can.
                    self.lower(size);
                    return Ok(());
                }
                self.reposition(k, count)
            }
            (b'@', r) => {
                let (_, count) = self.take_count()?;
                let bytes = self.editor.macro_bytes(r)?;
                self.keys.clear();
                let before = self.editor.macros[1].replace(r);
                self.expand(&bytes, count.max(1), true, false, out);
                self.editor.macros[1] = before;
                if self.failed {
                    // The message of the key that failed stays.
                    self.keys.clear();
                }
                Ok(())
            }
            (b'q', r) if r.is_ascii_alphanumeric() || r == b'"' => {
                self.recording = Some((r, Vec::new()));
                self.keys.clear();
                self.count = 0;
                Ok(())
            }
            (b'q', b':' | b'/' | b'?') if self.anchor.is_none() => {
                self.open_line_window(k, b"", 0, out)
            }
            (b'r' | OVER, _) if self.changeable().is_err() => self.changeable(),
            (b'r', _) => {
                self.replace_characters(character, entered)?;
                self.goal = None;
                Ok(())
            }
            (OVER, _) if entered => self.replace_characters(character, entered),
            (OVER, _) => self.replace_cells(character),
            (b'g', b'r') if self.anchor.is_none() && self.op.is_none() => {
                self.prefix = Some(OVER);
                Ok(())
            }
            (b'g', b'\'' | b'`') => {
                self.prefix = Some(k | 0x80);
                Ok(())
            }
            (WINDOW, b'g') => {
                self.prefix = Some(WINDOW_G);
                Ok(())
            }
            (WINDOW, b':') => {
                self.ask_command();
                Ok(())
            }
            (WINDOW_G, b'f' | b'F') => {
                let (_, count) = self.take_count()?;
                self.open_named(Where::Page, k == b'F', count, out)
            }
            (WINDOW_G, b']' | 29) => {
                self.follow(self.pos);
                self.take_aim();
                let (_, count) = self.take_count()?;
                let what = if k == 29 { Tags::Jump } else { Tags::Select };
                let result = self.tag_key(what, count, Shows::Window, out);
                self.fit();
                result
            }
            (WINDOW_G, b'}') => {
                let (_, count) = self.take_count()?;
                self.preview_key(Tags::Jump, count, out)
            }
            (WINDOW_G, b't' | b'T' | 9) => self.command((b'g', k), out),
            (WINDOW, _) => {
                let (_, count) = self.take_count_to(FARTHEST)?;
                self.window_key(k, (count > 0).then_some(count), out)
            }
            (b'Z', b'Z') => self.ex(b"x", out),
            (b'Z', b'Q') => self.ex(b"q!", out),
            // Vim's reference manual, ]f: the same as gf.
            (b'[' | b']', b'f') => self.command((b'g', b'f'), out),
            (b'[' | b']', b'i' | b'I' | b'd' | b'D') => {
                let (_, count) = self.take_count()?;
                self.include_key((prefix, k), count, out).map(drop)
            }
            (b'g' | b'[' | b']', _) => self.command((prefix, k), out),
            _ => Err(NOT_HERE),
        }
    }

    fn go_to_mark(&mut self, prefix: u8, mark: u8, out: &mut dyn io::Write) -> Result<()> {
        let (op, _) = self.take_count()?;
        // After a g the list of jumps stays as it is.
        let (prefix, jumps) = (prefix & 0x7f, prefix & 0x80 == 0);
        self.note_command(op, (0, prefix));
        let mark = if mark == b'`' { b'\'' } else { mark };
        if let Some((file, place)) = self.editor.far_mark(mark) {
            if op.is_some() || self.anchor.is_some() {
                return Err("Unset mark");
            }
            if jumps {
                self.editor.leave_jump(self.pos.row, self.pos.col);
            }
            self.go_to_buffer(file, Some(place), out)?;
            self.jumped = 0;
            if prefix == b'\'' {
                self.pos.col = first(self.line(self.pos.row));
            }
            return Ok(());
        }
        let (row, col) = match self.editor.buffer.marked(mark) {
            // Without a jump before it, the context mark is the start of the text.
            Err("Unset mark") if mark == b'\'' => (1, first(self.line(1))),
            Err(_) if mark == b'\'' => return Err("Unset mark"),
            found => found?,
        };
        let lines = prefix == b'\'';
        let col = if lines { first(self.line(row)) } else { col };
        let p = self.clamp(Pos::new(row, col), false);
        let shape = if lines {
            Shape::Lines
        } else {
            Shape::Exclusive
        };
        let start = self.pos;
        self.operate_far(op, p, shape, !lines)?;
        if op.is_none() && jumps {
            self.context(start);
        }
        Ok(())
    }

    /// q starts recording, and ends it.
    fn record_macro(&mut self) -> Result<()> {
        let Some((name, mut keys)) = self.recording.take() else {
            self.prefix = Some(b'q');
            return Ok(());
        };
        // The q that ends the recording is not a part of it.
        keys.pop();
        let lines = keys.split(|&b| b == b'\n').map(Text::from).collect();
        self.editor
            .buffer
            .set_register(name, lines, bu_lines::RegisterShape::Chars);
        Ok(())
    }

    fn answer(&mut self, key: Key, character: &[u8], out: &mut dyn io::Write) -> Result<()> {
        let kind = self.asking.unwrap_or(b':');
        if self.prompt.leaves(&key) {
            self.prompt.finish(kind);
            self.leave_prompt(kind, None, out);
            self.outer = None;
            self.reset();
            return Ok(());
        }
        if !self.prompt.quoting() {
            if self.incremental_key(&key) {
                return Ok(());
            }
            if key == Key::Byte(6) && !matches!(kind, TEXT | EXPRESSION) {
                let (line, col) = (
                    self.prompt.line().to_vec(),
                    self.prompt.before_cursor().len(),
                );
                self.prompt.drop_line();
                return self.open_line_window(kind, &line, col, out);
            }
            let empty = self.prompt.line().is_empty();
            let leaves = matches!(key, Key::Escape | Key::Byte(3));
            let erases = matches!(key, Key::Backspace | Key::Delete) && empty;
            if kind == TEXT && leaves {
                // What was typed since the last Enter is dropped.
                self.prompt.finish(kind);
                return self.end_text(out);
            }
            if kind == TEXT && erases {
                return Ok(());
            }
            if (leaves || erases) && kind == EXPRESSION {
                self.prompt.drop_line();
                self.leave_prompt(kind, None, out);
                self.leave_expression();
                self.return_prompt();
                if self.asking.is_none() && !self.inserting {
                    self.reset();
                }
                return Ok(());
            }
            if leaves || erases {
                self.prompt.finish(kind);
                self.leave_prompt(kind, None, out);
                self.reset();
                return Ok(());
            }
            let ends_word = match key {
                // Ctrl-] completes one, as it does in insert mode.
                Key::Byte(b) => !word(b) && (b >= b' ' || b == 29),
                _ => key == Key::Enter,
            };
            if ends_word {
                self.abbreviate_command();
            }
        }
        let Some(line) = self.prompt_key(kind, key, character) else {
            return Ok(());
        };
        if kind == TEXT {
            if line == b"." {
                return self.end_text(out);
            }
            self.gathered.1.push(line);
            return Ok(());
        }
        if kind == EXPRESSION {
            return self.take_expression(line, out);
        }
        self.leave_prompt(kind, Some(&line), out);
        self.asking = None;
        self.watch_mode(out);
        if kind == b':' && !self.filtering && self.op.is_some() {
            return self.operate_to_command(&line, out);
        }
        self.run_line(kind, line, out)
    }

    /// Do what a command line or a search says.
    pub(crate) fn run_line(
        &mut self,
        kind: u8,
        line: Vec<u8>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if kind == b':' && !self.filtering && bu_lines::takes_text(&line) {
            self.locate();
            self.editor.check_lines(&line)?;
            self.asking = Some(TEXT);
            self.gathered = (line, Vec::new());
            return Ok(());
        }
        if kind == b':' {
            // Dot does not repeat a command line, but it does the operator !.
            let keys = std::mem::take(&mut self.keys);
            if std::mem::take(&mut self.filtering) && !self.repeating {
                self.last = Rc::new(Change {
                    keys,
                    over: false,
                    size: None,
                });
            }
            return self.ex(&line, out);
        }
        let (op, n) = self.take_count()?;
        let start = self.pos;
        let from = self.search_start.unwrap_or(start);
        let mut found = self.search_line(kind, &line, n.max(1), from);
        if self.search_start.take().is_some() && kind == b'/' {
            // Measured: a match at the start of the text that Ctrl-G or Ctrl-T came to is
            // passed over at Enter.
            let top = Pos::new(1, 0);
            if matches!(found, Ok((p, _)) if p == top) {
                found = self.search_line(kind, &line, n.max(1), top);
            }
        }
        if matches!(found, Err("No previous regular expression")) {
            // Measured: the line of the search stays above the error.
            self.complain("No previous regular expression");
            self.message = [&[kind], &line[..], b"\n", &self.message].concat();
            self.stop();
            return Ok(());
        }
        let (p, shape) = found?;
        self.operate_after_search(op, p, shape)?;
        self.note_command(op, (0, kind));
        if op.is_none() {
            self.context(start);
        }
        Ok(())
    }

    /// Run a command line that is the motion of an operator: the text up to where it goes.
    fn operate_to_command(&mut self, line: &[u8], out: &mut dyn io::Write) -> Result<()> {
        let (op, _) = self.take_count()?;
        let (force, keys) = (self.force.take(), std::mem::take(&mut self.keys));
        let (start, file) = (self.keep_spot(self.pos), self.editor.number());
        self.ex(line, out)?;
        if self.failed || self.editor.question().is_some() || self.inserting {
            return Ok(());
        }
        if self.editor.number() != file {
            return Ok(());
        }
        (self.force, self.keys) = (force, keys);
        if self.anchor.is_some() {
            // Vim's reference manual, omap-info: a command can select what it means.
            // Measured: the window scrolls to the end of that first.
            self.follow(self.pos);
            return op.map_or(Ok(()), |op| self.operate_selection(op, out));
        }
        let to = self.pos;
        self.pos = self.clamp(self.find_spot(start), false);
        self.operate_after_search(op, to, Shape::Exclusive)
    }

    /// Run the command whose text has ended.
    fn end_text(&mut self, out: &mut dyn io::Write) -> Result<()> {
        self.asking = None;
        self.keys.clear();
        let (line, lines) = std::mem::take(&mut self.gathered);
        let text: Vec<u8> = lines
            .into_iter()
            .flat_map(|l| [l, vec![b'\n']])
            .flatten()
            .collect();
        let result = self.ex_with(&line, &mut &text[..], out);
        if result.is_ok() {
            self.unsay();
        }
        result
    }

    /// Answer a substitution that asks.
    fn reply(&mut self, key: &Key, out: &mut dyn io::Write) -> Result<()> {
        let answer = match key {
            Key::Byte(b @ (5 | 25)) => {
                return self.motion((0, *b), 1, None).map(|_| ());
            }
            Key::Byte(b @ (b'y' | b'n' | b'a' | b'q' | b'l')) => *b,
            Key::Byte(3) => 3,
            Key::Escape => b'q',
            _ => return Ok(()),
        };
        match self.editor.reply(answer)? {
            Some((row, col)) => {
                self.pos = Pos::new(row, col);
                self.keys.clear();
                let note = self.editor.take_note();
                if note.is_empty() {
                    self.unsay();
                } else {
                    self.tell(note);
                }
                let result = self.go_on(out);
                self.editor.opened();
                return result;
            }
            None => self.go_to_question(),
        }
        Ok(())
    }

    /// Run what waited for the last answer: the rest of the command line.
    fn go_on(&mut self, out: &mut dyn io::Write) -> Result<()> {
        if !self.editor.has_more() {
            return Ok(());
        }
        self.locate();
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let result = self.run_command(|editor| editor.go_on(out));
        let note = self.editor.take_note();
        if result.is_ok() && !note.is_empty() {
            self.tell(note);
        }
        self.arrive(old);
        result
    }

    fn go_to_question(&mut self) {
        if let Some(((row, col), ..)) = self.editor.question() {
            self.pos = self.clamp(Pos::new(row, col), true);
        }
    }

    /// A command whose keys are all here. The first is 0 for a command of one key.
    pub(crate) fn command(&mut self, keys: Keys, out: &mut dyn io::Write) -> Result<()> {
        let (goal, pos, op) = (self.goal, self.pos, self.op);
        let result = self.command_of(keys, out);
        if result.is_err() && op.is_none() && self.pos == pos {
            // Measured: a motion that fails leaves the column for j and k.
            self.goal = goal;
        }
        result
    }

    fn command_of(&mut self, keys: Keys, out: &mut dyn io::Write) -> Result<()> {
        // Vim's help, CTRL-V-alternative: some terminals keep Ctrl-V.
        let keys = if keys == (0, 17) { (0, 22) } else { keys };
        let k = keys.1;
        self.selected_to_end = self.anchor.is_some() && self.goal == Some(usize::MAX);
        let selects = matches!(keys, (0, b'v' | b'V' | 22) | (b'g', b'h' | b'H' | 8));
        let keeps = !self.editor.flag("startofline")
            && matches!(
                k,
                2 | 4
                    | 6
                    | 21
                    | b'g'
                    | b'G'
                    | b'H'
                    | b'M'
                    | b'L'
                    | b'%'
                    | b'd'
                    | b'D'
                    | b'x'
                    | b'X'
                    | b'<'
                    | b'>'
            )
            || matches!(k, b'j' | b'k' | b'y' | 10 | 14 | 16 | 5 | 25 | 1 | 24)
            || keys.0 == b'z';
        // An operator leaves it to its motion.
        let waits = self.anchor.is_none()
            && match keys.0 {
                0 => matches!(k, b'd' | b'c' | b'!' | b'<' | b'>' | b'='),
                key => key == b'g' && matches!(k, b'u' | b'U' | b'~' | b'?' | b'q' | b'w' | b'@'),
            };
        if keys.0 == b'z' && FOLDING.contains(&k) || matches!(keys, (b'[' | b']', b'z')) {
            // Measured: these keep the column that the cursor has on the screen before them.
            self.goal = Some(self.goal.unwrap_or_else(|| self.goal_here(&self.rows())));
        } else if !selects && !keeps && !waits {
            self.goal = None
        }
        // Vim's reference manual, tildeop: ~ waits for a motion.
        let turns = keys == (0, b'~') && self.anchor.is_none() && self.editor.flag("tildeop");
        if self.op.is_some() && keys.0 == 0 {
            // The shape that an operator takes can be named before its motion.
            self.force = match k {
                b'v' => Some(Shape::Inclusive),
                b'V' => Some(Shape::Lines),
                22 => Some(Shape::Block),
                _ => None,
            }
            .or(self.force);
            if matches!(k, b'v' | b'V' | 22) {
                return Ok(());
            }
        }
        let one_step = matches!(keys, (0, b'j' | b'k' | 10 | 13 | 14 | 16))
            || matches!(
                keys,
                (0, b'+' | b'-' | b'_' | b'$' | b'G' | b'H' | b'L' | b'|')
            )
            || matches!(keys, (b'g', b'g' | b'j' | b'k' | b'_' | b'o'))
            || keys.0 == b'z'
            || self.op.is_some_and(|(op, _)| op == k)
            || self.anchor.is_none()
                && (matches!(keys, (0, b'd' | b'y' | b'c' | b'!' | b'<' | b'>' | b'='))
                    || turns
                    || matches!(keys, (0, b'D' | b'Y' | b'C' | b'S'))
                    || matches!(keys, (b'g', b'u' | b'U' | b'~' | b'?' | b'q' | b'w' | b'@')));
        let inserts = matches!(keys, (0, b'i' | b'a' | b'A' | b'I' | b'o' | b'O' | b'R'))
            || matches!(keys, (b'g', b'i' | b'I' | b'R'));
        let most = if one_step { FARTHEST } else { MAX_COUNT };
        if inserts && self.op.is_none() && self.anchor.is_none() && self.count > most {
            // What is typed next is text, and never commands.
            self.count = 1;
            self.say(TOO_LARGE);
        }
        let (op, count) = self.take_count_to(most)?;
        self.note_command(op, keys);
        if op == Some(b'd') && matches!(keys, (0, b'o' | b'p')) {
            return self.copy_change(k, count, out);
        }
        let changes = match op {
            Some(op) => op != b'y',
            None => changes(keys, self.anchor.is_some()),
        };
        if changes {
            let starts = matches!(
                keys,
                (0, b'i' | b'a' | b'I' | b'A' | b'R') | (b'g', b'i' | b'I')
            );
            let plain = op.is_none() && self.anchor.is_none();
            if plain && starts && k != b'R' && self.resume_program() {
                return Ok(());
            }
            if plain && keys == (0, b's') && self.editor.swap_dump() {
                self.stand_where_told();
                return Ok(());
            }
            let fixed = match starts && op.is_none() || keys == (0, b'J') {
                true => self.editor.modifiable(),
                false => self.changeable(),
            };
            fixed.inspect_err(|_| self.anchor = None)?;
        }
        let n = count.max(1);
        if keys.0 == 0 && matches!(k, b';' | b',') {
            let (mut kind, target) = self.editor.looked_for.clone();
            if target.is_empty() {
                return Err("No previous find");
            }
            if k == b',' {
                kind ^= 0x20;
            } // ASCII case bit swaps the search direction
            let (p, shape) = self.find_char(kind, &target, n, true)?;
            return self.apply(op, p, shape, false);
        }
        // An operator typed twice takes lines: dd, and gUU or gUgU.
        let cased = matches!(k, b'u' | b'U' | b'~' | b'?' | b'q' | b'w' | b'@');
        if op == Some(k) && (keys.0 == 0 || keys.0 == b'g' && cased) {
            let row = self.rows_down(n)?;
            let col = match k {
                b'y' => self.pos.col,
                _ => first(self.line(row)),
            };
            return self.apply(op, Pos::new(row, col), Shape::Lines, false);
        }
        if op.is_none() {
            let places = matches!(
                keys,
                (
                    b'g',
                    b'a' | b'8' | b't' | b'T' | 7 | 9 | b'f' | b'F' | b']' | 29
                ) | (0, 29 | b'K')
            ) || keys.0 == b'z' && FOLDING.contains(&k) && !b"cCdDfFoO".contains(&k);
            if self.anchor.is_some() && !places {
                if self.selection_command(keys, count)? {
                    return Ok(());
                }
            } else if self.normal_command(keys, count, out)? {
                return Ok(());
            }
        }
        let start = self.pos;
        let (p, shape) = match keys {
            (b'[' | b']', 4 | 9) => match self.include_key(keys, count, out)? {
                Some(place) => (place, Shape::Exclusive),
                None => return Ok(()),
            },
            _ => {
                let found = self.motion(keys, count, op);
                let words = matches!(keys, (0, b'w' | b'W' | b'b' | b'B' | b'e' | b'E'));
                if found.is_err() && words && self.is_free() {
                    // Measured: a word that is not there leaves the cursor at its character.
                    self.outside[0] = Some((self.pos, 0));
                }
                found?
            }
        };
        if op.is_none() {
            let free = self.is_free().then_some((p, 0));
            self.outside[0] = self.arrival.take().or(free);
        }
        // Vim's help, quote1: these motions always fill the numbered registers.
        let numbered = keys.0 == 0 && b"%(){}nN".contains(&k);
        let jumps = matches!(
            keys,
            (0, b'G' | b'n' | b'N' | b'*' | b'#' | b'H' | b'M' | b'L')
        ) || matches!(keys, (0, b'%' | b'(' | b')' | b'{' | b'}'))
            || matches!(
                keys,
                (b'[' | b']', _) | (b'g', b'g' | b'*' | b'#' | b'o' | b'd' | b'D')
            );
        match jumps {
            true if keys.0 == 0 && matches!(k, b'n' | b'N' | b'*' | b'#') => {
                self.operate_after_search(op, p, shape)?;
            }
            true => self.operate_far(op, p, shape, numbered)?,
            false => self.apply(op, p, shape, numbered)?,
        }
        if op.is_none() && jumps {
            self.context(start);
        }
        Ok(())
    }

    /// The commands of command mode that are not motions. Returns whether this was one.
    fn normal_command(
        &mut self,
        keys: Keys,
        count: usize,
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        let n = count.max(1);
        let k = keys.1;
        match keys {
            (b'g', b'&') => {
                // Measured: without any pattern it is that of a search that is missed.
                if let Err(error) = self.editor.pattern(b"", None) {
                    self.complain(error);
                    self.message.extend(b"\nE476: Invalid command");
                    self.stop();
                    return Ok(true);
                }
                self.ex(b"%s//~/&", out)?;
            }
            (b'g', b'-' | b'+') => {
                self.keep_original();
                self.jump_and(|vi| {
                    if let Some(place) = vi.editor.go_by_states(k == b'-', n)? {
                        vi.go(place);
                    }
                    Ok(())
                })?;
                let note = self.editor.take_note();
                self.tell(note);
                self.keys.clear();
            }
            (0, b'v' | b'V' | 22) | (b'g', b'h' | b'H' | 8) => {
                let shape = match k {
                    b'v' | b'h' => Shape::Inclusive,
                    b'V' | b'H' => Shape::Lines,
                    _ => Shape::Block,
                };
                self.anchor = Some((self.pos, shape));
                match keys.0 {
                    0 => self.select_as_for(b"cmd"),
                    _ => self.select = Select::Yes,
                }
                self.outside = [None; 2];
                let seen = self.goal_here(&self.rows());
                let goal = self.goal.unwrap_or(seen);
                self.goal = Some(goal);
                if self.is_free() {
                    self.outside = [Some((self.pos, 0)); 2];
                }
                if self.is_free() {
                    // On a tab it starts where the cursor is seen.
                    let place = self.place_at(self.pos.row, seen);
                    if place.0 == self.pos {
                        self.outside = [Some(place); 2];
                    }
                }
                if let Some((first, last)) = self.editor.closed_fold(self.pos.row) {
                    // Measured: all of a closed fold is selected.
                    self.anchor = Some((Pos::new(first, 0), shape));
                    self.pos = Pos::new(last, self.line(last).len());
                }
                if count > 0 {
                    // Vim's reference manual, v: so many times what was selected last.
                    self.select_again_by(count, shape);
                }
                self.show_selecting();
            }
            (0, b'~') if self.editor.flag("tildeop") => {
                self.op = Some((k, count));
                self.origin = self.pos;
            }
            (b'g', b'v') => self.select_again()?,
            (b'g', b'V') => self.reselects = false,
            (b'g', b't' | b'T' | 9) => {
                self.page_key(k, (count > 0).then_some(count), out)?;
            }
            (0, b'd' | b'y' | b'c' | b'!' | b'<' | b'>' | b'=')
            | (b'g', b'u' | b'U' | b'~' | b'?' | b'q' | b'w' | b'@') => {
                self.op = Some((k, count));
                self.origin = self.pos;
            }
            (0, b'D' | b'C') => {
                let op = Some(k.to_ascii_lowercase());
                if k == b'D' && n == 1 && self.line(self.pos.row).is_empty() {
                    if !self.repeating {
                        self.last = Rc::new(Change {
                            keys: vec![Key::Byte(k)],
                            over: false,
                            size: None,
                        });
                    }
                    return Ok(true);
                }
                let (p, shape) = self.motion((0, b'$'), n, op)?;
                self.apply(op, p, shape, false)?;
            }
            (0, b'Y' | b'S') => {
                let row = self.rows_down(n)?;
                let op = if k == b'Y' { b'y' } else { b'c' };
                if k == b'S' && n == 1 {
                    // Measured: undoing it goes to the first text, and with a count to the
                    // column where the cursor was.
                    self.pos.col = first(self.line(self.pos.row));
                }
                self.apply(Some(op), Pos::new(row, self.pos.col), Shape::Lines, false)?;
            }
            (0, b'x' | b's' | b'X') => {
                let op = if k == b's' { b'c' } else { b'd' };
                let back = k == b'X';
                if back && self.pos.col == 0 {
                    // Measured: that is no mistake, and dot repeats it.
                    self.keep_keys();
                    return Ok(true);
                }
                if op == b'd' && self.line(self.pos.row).is_empty() {
                    self.editor.buffer.touch(self.pos.row);
                    return Ok(true);
                }
                let (p, shape) = self.motion((0, if back { b'h' } else { b'l' }), n, Some(op))?;
                self.apply(Some(op), p, shape, false)?;
            }
            (0, b'i' | b'a' | b'A' | b'I' | b'o' | b'O' | b'R') | (b'g', b'i' | b'I' | b'R') => {
                self.insert_command(keys, n)?;
            }
            (b'[' | b']', b'p' | b'P') => {
                self.aligned = true;
                let result = self.put(keys == (b']', b'p'), n, false);
                self.aligned = false;
                result?;
            }
            (b'z', b'a' | b'A' | b'c' | b'C' | b'd' | b'D' | b'E' | b'i' | b'm' | b'M')
            | (b'z', b'n' | b'N' | b'o' | b'O' | b'r' | b'R' | b'v' | b'x' | b'X') => {
                self.locate();
                self.keys.clear();
                self.turn_folds(k, (self.pos.row, self.pos.row), count)?;
            }
            (0 | b'g' | b'z', b'p' | b'P') => self.put(k == b'p', n, keys.0 == b'g')?,
            (b'z', b'j' | b'k') => return Ok(false),
            (b'z', b'F') => {
                // Measured: the count goes over closed folds only if they were on before.
                let row = self.rows_down(n);
                self.editor.start_folds()?;
                let row = row?;
                let place = Pos::new(row, first(self.line(row)));
                self.apply(Some(b'f'), place, Shape::Lines, false)?;
            }
            (b'z', b'y' | b'f') => {
                if k == b'f' {
                    self.editor.start_folds()?;
                }
                self.op = Some((k, count));
                self.origin = self.pos;
            }
            // It is for a mapping that types over a selection in Vim's Select mode.
            (b'g', b'<') => match self.printed.clone() {
                Some(printed) => self.pager = Some(printed),
                None => self.keys.clear(),
            },
            (0, b'u' | 18) => {
                self.travel(if k == b'u' { -(n as isize) } else { n as isize })?;
                self.keys.clear();
            }
            (0, b'.') => self.repeat(count, out)?,
            (0 | b'g', b'Q') => {
                // The line with the cursor is the current one there.
                self.editor.buffer.focus(self.pos.row);
                self.line_mode = true;
            }
            (0, b'&') => self.ex(b"s", out)?,
            (0 | b'g', b'J') => {
                let hi = self.pos.row + n.max(2) - 1;
                self.join(self.pos.row, hi, keys.0 == b'g')?;
            }
            (0, b'U') => {
                // The last line that changed, from wherever the cursor is.
                let saved = self.changed_line().or(self.original.as_ref()).cloned();
                let (id, text, col) = saved.ok_or("No line to restore")?;
                let row = self.editor.buffer.position(id).ok_or("The line is gone")?;
                let now = Text::from(self.line(row));
                self.original = None;
                self.watched = Some((id, now, self.pos.col));
                self.pos = Pos::new(row, col);
                self.editor.buffer.edit(row - 1, 1, vec![text])?;
                // Measured: dot repeats the change before it.
                self.keys.clear();
            }
            (0, b'~') => {
                let line = self.line(self.pos.row);
                if line.is_empty() && !self.wraps(b'~') {
                    return Err("No character");
                }
                let mut end = self.pos;
                for _ in 0..n {
                    end.col = next(self.line(end.row), end.col);
                    if end.col < self.line(end.row).len() {
                        continue;
                    }
                    if !self.wraps(b'~') || end.row == self.end() {
                        break;
                    }
                    end = Pos::new(end.row + 1, 0);
                }
                let last = match end {
                    Pos { row, col: 0 } if row > self.pos.row => {
                        Pos::new(row - 1, self.line(row - 1).len())
                    }
                    _ => end,
                };
                self.change_case(self.pos, last, b'~')?;
                self.enter_change(self.pos);
                self.editor.buffer.touch(self.pos.row);
                self.span(self.pos, last);
                self.pos = end;
            }
            (0, 1 | 24) => self.add(n, k == 24)?,
            (0, 7) => {
                self.editor.buffer.focus(self.pos.row);
                self.tell(self.editor.describe());
                self.cut = Cut::Never;
                if self.recording.is_some() {
                    self.unsay();
                }
            }
            (b'g', 7) => {
                self.say(self.count_words());
                self.cut = Cut::Never;
            }
            (b'g', b'a') => self.tell(self.editor.character(self.pos.row, self.pos.col)),
            (b'g', b's') => bu_lines::sleep(1000 * n as u64),
            (b'g', b'8') => {
                let line = &self.line(self.pos.row)[self.pos.col..];
                let width = line.units().next().map_or(0, |unit| unit.width());
                let bytes: Vec<_> = line[..width].iter().map(|b| format!("{b:02x}")).collect();
                self.say(match width {
                    0 => "NUL".to_owned(),
                    _ => bytes.join(" "),
                });
            }
            (0, 12) => {
                self.redraw = true;
                self.say("");
            }
            (0, 15 | 9) => {
                let back = k == 15;
                self.jump(if back { n as isize } else { -(n as isize) }, out)?;
            }
            (0, 30) => {
                let number = match count {
                    0 => self.editor.alternate().ok_or("No alternate filename")?,
                    number => number,
                };
                if self.editor.name_of(number).is_none() {
                    let text = number.to_string();
                    return Err(self.editor.blame(text.as_bytes(), "Buffer not found"));
                }
                self.go_to_buffer(number, None, out)?;
            }
            (0, 29) => {
                self.tag_key(Tags::Go, count, Shows::Here, out)?;
            }
            (b'g', b']') => self.tag_key(Tags::Select, count, Shows::Here, out)?,
            (b'g', 29) => self.tag_key(Tags::Jump, count, Shows::Here, out)?,
            (0, 20) => self.tag_key(Tags::Back, count, Shows::Here, out)?,
            (b'g', b'f' | b'F') => self.open_named(Where::Here, k == b'F', count, out)?,
            (0, b'K') => self.open_manual(count, out)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The last of so many lines from the cursor on, for a command that takes whole lines.
    fn rows_down(&self, n: usize) -> Result<usize> {
        let end = self.end();
        if n > 1 && self.editor.fold_end(self.pos.row) == end {
            return Err("No more lines");
        }
        Ok(self.editor.below(self.pos.row, n - 1).min(end))
    }

    pub(crate) fn take_count(&mut self) -> Result<(Option<u8>, usize)> {
        self.take_count_to(MAX_COUNT)
    }

    fn take_count_to(&mut self, most: usize) -> Result<(Option<u8>, usize)> {
        let mut count = std::mem::take(&mut self.count);
        let op = self.op.take();
        if let Some((_, before)) = op {
            if before != 0 {
                count = count.max(1).checked_mul(before).ok_or(TOO_LARGE)?
            }
        }
        self.editor.count_before = std::mem::replace(&mut self.editor.given.0, count);
        if count > most {
            return Err(TOO_LARGE);
        }
        Ok((op.map(|p| p.0), count))
    }

    /// Remember that the keys so far changed a selection of this size.
    pub(crate) fn changed_selection(&mut self, size: Size, typed: Vec<Key>) {
        // The keys that made the selection are not a part of the change.
        let register = self.register.map(|r| [Key::Byte(b'"'), Key::Byte(r)]);
        self.keys = register.into_iter().flatten().chain(typed).collect();
        self.size = Some(size);
    }

    fn repeat(&mut self, n: usize, out: &mut dyn io::Write) -> Result<()> {
        let Change {
            mut keys,
            over,
            size,
        } = (*self.last).clone();
        if keys.is_empty() && !over {
            return Err("No previous change");
        }
        self.keys.clear();
        if let [Key::Byte(b'"'), Key::Byte(r @ b'1'..=b'8'), ..] = &mut keys[..] {
            // "1pu.u. puts each older deletion in turn.
            *r += 1;
            Rc::make_mut(&mut self.last).keys.clone_from(&keys);
        }
        if n > 0 && size.is_none() {
            let digits = |keys: &[Key]| {
                let digit = |k: &&Key| matches!(k, Key::Byte(b'0'..=b'9'));
                keys.iter().take_while(digit).count()
            };
            let at = if keys.first() == Some(&Key::Byte(b'"')) {
                2
            } else {
                0
            };
            keys.drain(at..at + digits(&keys[at..]));
            // POSIX vi Repeat replaces both counts. Keep the 0 motion.
            let op = match &keys[at..] {
                [Key::Byte(b'd' | b'c' | b'<' | b'>' | b'!' | b'='), ..] => 1,
                [Key::Byte(b'g'), Key::Byte(b'u' | b'U' | b'~' | b'?'), ..] => 2,
                _ => 0,
            };
            if op > 0 && matches!(keys.get(at + op), Some(Key::Byte(b'1'..=b'9'))) {
                let start = at + op;
                keys.drain(start..start + digits(&keys[start..]));
            }
            keys.splice(at..at, n.to_string().bytes().map(Key::Byte));
            Rc::make_mut(&mut self.last).keys.clone_from(&keys);
        }
        if let Some(size) = size {
            self.select_size(size);
        }
        self.repeating = true;
        if over {
            let replaced = self.replace_with_typed(out);
            if replaced.is_err() {
                self.repeating = false;
                return replaced;
            }
        }
        for k in keys {
            self.raw_key(k, out);
            self.fire_mode(out);
            if self.inserting && !self.said {
                self.message.clear();
            }
            if self.failed {
                break;
            }
        }
        self.repeating = false;
        self.sized = None;
        Ok(())
    }

    /// Keep the line that changed last for U, whatever the next command changes.
    fn keep_original(&mut self) {
        if self.changed_line().is_some() {
            self.original = self.watched.take();
        }
        self.watched = None;
    }

    /// Undo some changes, or redo them, and go to where the last of them was.
    fn travel(&mut self, steps: isize) -> Result<()> {
        self.editor.modifiable()?;
        if self.editor.prompt_text().is_some() {
            return Err(crate::prompt_text::ONLY_LAST);
        }
        // Measured: '' goes back to where the cursor was before an undo or a redo, and U
        // goes on with the line that another command changed last.
        self.keep_original();
        self.jump_and(|vi| {
            let place = vi.editor.travel(steps)?;
            vi.go(place);
            vi.select_undone();
            let note = vi.editor.take_note();
            vi.tell(note);
            Ok(())
        })
    }

    /// Run the commands of the command line, with what was said of the file before them.
    pub(crate) fn start(&mut self, note: Vec<u8>, commands: Vec<Vec<u8>>, first: bool) {
        if first && self.editor.explains {
            // Measured: only a later file starts at its first text.
            self.pos.col = 0;
        }
        // Measured: Ctrl-O goes back to where the first file started.
        self.editor.leave_jump(1, 0);
        let mut said = vec![note];
        said.retain(|line| !line.is_empty());
        let mut printed = false;
        (self.starting, self.editor.headed) = (true, false);
        let mut commands = commands.into_iter().enumerate();
        let mut alone = true;
        while let Some((number, line)) = commands.next() {
            self.editor.caller = Some(number);
            let from = self.pos;
            let whole = std::mem::take(&mut alone) && line.starts_with(b"/");
            if whole && from.row == 1 {
                // The first line counts too for a pattern.
                self.pos = Pos::new(self.end(), 0);
            }
            self.message.clear();
            let mut text = Vec::new();
            if let Err(error) = self.ex(&line, &mut text) {
                self.pos = from;
                if error != bu_lines::REFUSED {
                    if !std::mem::replace(&mut self.editor.headed, true) {
                        text.extend(b"Error detected while processing command line:\n");
                    }
                    text.extend(self.editor.explain(error));
                }
            }
            if whole && self.message.starts_with(b"search hit") {
                self.message.clear();
            }
            // Measured: what is said of a file that was read or written takes the place of the
            // messages before it, but not of what a command printed.
            let sized = [
                &b"B"[..],
                b"B written",
                b"[New]",
                b"[w]",
                b"bytes",
                b"bytes written",
            ];
            let sized = sized.iter().any(|end| self.message.ends_with(end));
            if sized && self.message.starts_with(b"\"") && !printed {
                said.clear();
            }
            printed |= !text.is_empty();
            for part in [std::mem::take(&mut self.message), text] {
                let part = part.strip_suffix(b"\n").unwrap_or(&part);
                if !part.is_empty() {
                    said.push(part.to_vec());
                }
            }
            if self.editor.waits() {
                // The screen asks, and the other commands come after the answers.
                for (number, line) in commands.by_ref() {
                    self.editor.caller = Some(number);
                    self.editor.defer(&line);
                }
            }
            if self.editor.done() || std::mem::take(&mut self.editor.aborted) {
                break;
            }
        }
        (self.starting, self.editor.caller) = (false, None);
        let said = crate::since_redraw(said.join(&b'\n'));
        if said.contains(&b'\n') {
            self.unseen = said;
        } else {
            self.say(said);
        }
    }

    pub(crate) fn ex(&mut self, line: &[u8], out: &mut dyn io::Write) -> Result<()> {
        self.ex_with(line, &mut io::empty(), out)
    }

    /// Run a command line that a user typed, with the text that it takes.
    fn ex_with(
        &mut self,
        line: &[u8],
        text: &mut dyn io::BufRead,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if self.insertion.stays && self.insertion.once == Some(Some(self.pos.row)) {
            self.pos.col = self.line(self.pos.row).len();
        }
        self.locate();
        self.editor.table = false;
        (self.editor.hushed, self.editor.redrawn) = (false, false);
        self.editor.refitted = false;
        // In screen mode these commands traverse the same history as
        // u and Ctrl-R. Scripted ex retains its compatibility toggle.
        let line = line.trim_ascii_start();
        let line = &line[line.iter().take_while(|&&b| b == b':').count()..];
        self.editor.last_insertion.clone_from(&self.insertion.last);
        let range = |b: &u8| !b.is_ascii_alphabetic() && *b != b'&';
        let after = |line: &[u8]| line.iter().take_while(|b| range(b)).count();
        // What comes in front of a command does not change what the command is.
        let whole = line;
        let line = bu_lines::unmodified(whole);
        let name = &line[after(line)..];
        let substitute = bu_lines::is_substitution(line);
        let word = &name[..name.iter().take_while(|b| b.is_ascii_alphabetic()).count()];
        // Measured: undoing these goes to the first column, or to where the cursor is now.
        // With :g it is the command that :g runs that counts.
        let range = &line[..line.len() - name.len()];
        let each = bu_lines::global_command(line).map(|inner| &inner[after(inner)..]);
        let run = each.unwrap_or(name);
        let ran = &run[..run.iter().take_while(|b| b.is_ascii_alphabetic()).count()];
        let filters = range.len() > 1 && range.contains(&b'!');
        let inner = bu_lines::global_command(line).is_some_and(bu_lines::is_substitution);
        let joins = !ran.is_empty() && b"join".starts_with(ran);
        let least = |least: usize, whole: &[u8]| ran.len() >= least && whole.starts_with(ran);
        let places = least(2, b"left") || least(2, b"right") || least(2, b"center");
        let copies = ran == b"t" || least(2, b"copy");
        let moves = least(1, b"move") || copies || places || least(3, b"sort");
        if moves && !filters {
            self.editor.buffer.return_to(self.pos.row, self.pos.col);
        } else if joins {
            self.editor.buffer.place(0, self.pos.col);
        } else {
            let there = substitute || inner || filters;
            self.editor.buffer.place_there(there);
        }
        // Measured: the place of a change is the first line that these reach.
        let first = substitute || !word.is_empty() && b"move".starts_with(word);
        let shifts = |line: &[u8]| match line.trim_ascii_end() {
            [.., before, b'<' | b'>'] => *before != b'\'',
            rest => matches!(rest, [b'<' | b'>']),
        };
        let first = first || word.is_empty() && shifts(line);
        self.editor.buffer.mark_first(first);
        crate::typing::stay(&mut self.editor);
        match line.trim_ascii() {
            b"u" | b"un" | b"undo" | b"red" | b"redo" => {
                self.note_command(None, (0, b'u'));
                let back = line.trim_ascii().starts_with(b"u");
                return self.travel(if back { -1 } else { 1 });
            }
            b"noh" | b"nohl" | b"nohlsearch" => self.unlit = true,
            _ => (),
        }
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let start = self.pos;
        let place = self.editor.buffer.line_id(start.row);
        let window = self.windows.current;
        let (lines, echo) = (self.editor.buffer.len(), [b":", whole].concat());
        let (top, first) = (self.top, self.editor.buffer.line_id(self.top));
        let shown = self.last_shown() >= lines;
        let selecting = self.anchor.is_some();
        let before = std::mem::take(&mut self.message);
        if !self.silent && !self.starting {
            // The command stays on the message line, unless something else is said.
            self.say(echo.clone());
            self.editor.keep_message(b"");
        } else {
            self.message.clone_from(&before);
        }
        let undone = self.editor.buffer.undone();
        let (least, equal) = (self.least(), self.editor.flag("equalalways"));
        let signs = self.sign_width();
        let (folds, goal) = (self.editor.folds_version(), self.goal_here(&self.rows()));
        let column = line.windows(3).any(|part| part == b"ret").then(|| {
            let place = self
                .rows_of(start.row)
                .place(self.line(start.row), start.col);
            self.goal.unwrap_or(place.end.saturating_sub(1))
        });
        let result = match name.trim_ascii() {
            b"ju" | b"jum" | b"jump" | b"jumps" => self.list_jumps(out),
            b"changes" => self.list_changes(out),
            _ => self.run_command(|editor| editor.whole_command(whole, text, out)),
        };
        let result = match result {
            // A line past the end alone is the last one.
            Err(bu_lines::ADDRESS) if name.trim_ascii().is_empty() && !line.contains(&b'-') => {
                self.editor.buffer.focus(self.end());
                self.editor.moved = true;
                Ok(())
            }
            Err(bu_lines::REFUSED) => {
                self.message = before;
                Err(bu_lines::REFUSED)
            }
            other => other,
        };
        self.editor.buffer.mark_first(false);
        self.editor.remember_command(whole);
        self.keep_patterns();
        // What follows the name of :read.
        let letters = name.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let (word, rest) = name.split_at(letters);
        let reads = (!word.is_empty() && b"read".starts_with(word)).then_some(rest);
        let mut note = self.editor.take_note();
        let around = self.editor.around.take();
        // Measured: this is said, and not how many lines came or went.
        let counts = [" more line", " more lines", " fewer lines", "1 line less"];
        if let Some(around) = around {
            if note.is_empty() || counts.iter().any(|end| note.ends_with(end)) {
                note = around.into();
            }
        }
        let refused = result == Err(bu_lines::REFUSED);
        let by_keys = std::mem::take(&mut self.editor.noted_by_keys);
        if (result.is_ok() || refused) && !note.is_empty() {
            match by_keys {
                true => self.say(note),
                false => self.tell(note),
            }
            self.noted = true;
            if reads.is_some() {
                self.cut = Cut::Middle;
            } else if name.starts_with(b"f") {
                self.cut = Cut::Never;
            }
        }
        let loaded = self.editor.loaded;
        self.arrive(old);
        if self.pos == start && folds != self.editor.folds_version() {
            // Measured: a fold that closes around the cursor does not change where j goes.
            self.goal = self.goal.or(Some(goal));
        }
        if let Some(column) = column.filter(|_| self.editor.refitted) {
            // Measured: the cursor stays in the column of the screen.
            let rows = self.rows_of(self.pos.row);
            self.pos.col = rows.at_column(self.line(self.pos.row), column);
        }
        let searches = name.trim_ascii().is_empty() && matches!(line.first(), Some(b'/' | b'?'));
        let undone = undone != self.editor.buffer.undone();
        let unnoted = std::mem::take(&mut self.editor.unnoted);
        if result.is_ok() && !loaded && !unnoted && (searches || undone || self.editor.jumped) {
            let row = place.and_then(|id| self.editor.buffer.position(id));
            match row {
                Some(row) => self.context(Pos::new(row, start.col)),
                // Measured: '' goes where it went before if the line is gone.
                None if self.editor.jumped && !undone => {}
                None => self.context(Pos::new(start.row.min(self.end()), 0)),
            }
        }
        if self.expansion == 0 {
            (self.ran, self.ran_in) = (Some(if undone { b"undo" } else { line_reason(word) }), 0);
        }
        self.typed |= self.message == echo;
        let same = !loaded && window == self.windows.current;
        // Nothing on the screen moves either when lines come or go at the end of a text that
        // it shows.
        let at_end = shown && self.editor.buffer.ends_changed();
        let moved = lines != self.editor.buffer.len() && !at_end && !self.pushed(top, first, lines);
        // Measured: what a command writes into the text takes it away too.
        let read = reads.is_some_and(|rest| rest.trim_ascii_start().starts_with(b"!"));
        // The name of a mode that :normal started takes its place.
        let selects = !selecting && self.anchor.is_some();
        if least != self.least() {
            // Measured: a new winheight counts at once.
            self.widen();
        }
        if !equal && self.editor.flag("equalalways") {
            let (current, least) = (self.windows.current, self.least());
            self.layout().equalize(current, None, least);
        }
        if self.editor.hushed && result.is_ok() {
            self.message = echo.clone();
        }
        // Vim's reference manual, Terminal-Normal: :startinsert does nothing there.
        let runs = matches!(self.editor.phase(), Some(Phase::Runs | Phase::Rests));
        if let Some((keys, end)) = self.editor.starts.take().filter(|_| !runs) {
            self.unsay();
            match keys {
                (_, 27) => self.insertion.stops = self.insertion.once.take().is_some(),
                _ if self.insertion.once.is_some() => {}
                _ => {
                    if end {
                        self.pos.col = self.line(self.pos.row).len();
                    }
                    self.insert_command(keys, 1)?;
                    // Measured: . inserts the text again, also after ! and :startreplace.
                    self.keys = vec![Key::Byte(b'i')];
                }
            }
            return result;
        }
        let signs = signs != self.sign_width();
        // Measured: a command that took several rows goes from the screen when it has run.
        let tall = crate::display::PLAIN.width(&echo) > self.screen.1;
        let returns = std::mem::take(&mut self.returns);
        let shows = moved || read || selects || signs || tall || returns || self.editor.redrawn;
        if self.message == echo && shows && same {
            self.unsay();
        }
        result
    }

    /// Ask about files that other programs changed, after a command that they could have done
    /// it in.
    pub(crate) fn look_around(&mut self, out: &mut dyn io::Write) {
        // The commands of an event can end the editor, and the key before them stays.
        self.editor.owe_copy(0);
        self.locate();
        self.editor.loaded = false;
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        if let Err(error) = self.run_command(|editor| editor.look_around(out)) {
            self.fail(error);
        }
        let note = self.editor.take_note();
        if !note.is_empty() {
            self.tell(note);
        }
        if self.editor.loaded {
            self.arrive(old);
        }
        self.settle_place();
    }

    /// Put the cursor where a command line left it.
    pub(crate) fn arrive(&mut self, old: (usize, u64)) {
        if std::mem::take(&mut self.editor.loaded) {
            let again = self.shown == Some(self.editor.number());
            self.start_text();
            self.sync();
            if let Some(place) = self.editor.went.take() {
                self.go(place);
                // Measured: a file that is read again scrolls as from the first line.
                self.middle = place.1.is_some() && !self.editor.apart && !again;
            }
        } else if let Some(place) = self.editor.went.take() {
            self.go(place);
        } else if self.editor.typed {
            // The keys of :normal, or a function, have left the cursor there.
            let there = Pos::new(self.editor.buffer.current().max(1), self.editor.cursor);
            if there != self.pos {
                self.pos = self.clamp(there, self.may_pass());
                self.goal = None;
            }
        } else if self.editor.moved
            || old != (self.editor.buffer.current(), self.editor.buffer.revision())
        {
            let row = self.editor.buffer.current().clamp(1, self.end());
            let moved = self.editor.moved;
            let col = match moved && !self.editor.flag("startofline") {
                true => self.editor.cursor.min(self.line(row).len()),
                false => first(self.line(row)),
            };
            self.pos = Pos::new(row, col);
            self.goal = None;
        }
        self.editor.take_visual();
        self.go_to_question();
        self.settle_place();
        self.restore_view();
    }

    /// Forget what belongs to the text that was here, because there is another now.
    pub(crate) fn start_text(&mut self) {
        (self.original, self.watched) = (None, None);
        self.watched_lines = self.editor.buffer.len();
        (self.top, self.skip, self.left) = (1, 0, 0);
        self.shown = Some(self.editor.number());
        self.editor.enter_folds();
        self.settled = None;
        self.made = (self.editor.buffer.made(), self.editor.buffer.steps());
        self.change = None;
        self.jumped = 0;
    }

    /// Go to another file, and to a place in it, or to where its cursor was.
    pub(crate) fn go_to_buffer(
        &mut self,
        file: usize,
        place: Option<(usize, usize)>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        self.locate();
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let result = self.run_command(|editor| editor.jump_to(file, place, out));
        let note = self.editor.take_note();
        if result.is_ok() {
            self.tell(note);
        }
        self.arrive(old);
        if place.is_some() {
            // Measured: the screen scrolls to a mark as from the first line.
            self.middle = false;
        }
        result
    }

    /// Remember where a jump came from, for Ctrl-O, and for '' and `` if it went anywhere.
    pub(crate) fn context(&mut self, from: Pos) {
        if from != self.pos {
            let _ = self.editor.buffer.mark(b'\'', from.row, from.col);
        }
        self.editor.leave_jump(from.row, from.col);
        self.jumped = 0;
    }

    /// Do an operator up to a match. Measured: one after which the lines below move up takes the
    /// pattern off the message line too, but what is there about the end of the text stays.
    pub(crate) fn operate_after_search(
        &mut self,
        op: Option<u8>,
        to: Pos,
        shape: Shape,
    ) -> Result<()> {
        // Measured: a search does not take the character that its offset names with "exclusive".
        let shape = if op.is_none() {
            Shape::Exclusive
        } else {
            shape
        };
        let said = self.message.clone();
        let row = self.pos.row.min(to.row);
        let rows = (self.end(), self.tall(row));
        self.operate_far(op, to, shape, true)?;
        let quiet = self.message.is_empty() || self.message == said;
        let fewer = rows != (self.end(), self.tall(row.min(self.end())));
        match said.first() {
            _ if self.inserting => self.unsay(),
            Some(b's') if (quiet || fewer) && op.is_some_and(|op| op != b'y') => self.say(said),
            _ if quiet && fewer && self.counted.is_empty() => self.unsay(),
            _ => {}
        }
        Ok(())
    }

    /// Do an operator whose motion is a jump, so that '' and `` go back to where it started.
    /// They go where they went before if the cursor is there anyway, or if the line is gone.
    fn operate_far(&mut self, op: Option<u8>, to: Pos, shape: Shape, numbered: bool) -> Result<()> {
        if op.is_none() {
            return self.apply(op, to, shape, numbered);
        }
        self.jump_and(|vi| vi.apply(op, to, shape, numbered))
    }

    /// Do something that is a jump, though it changes the text too.
    fn jump_and(&mut self, act: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let start = self.pos;
        let before = self.editor.buffer.mark_of(b'\'');
        let _ = self.editor.buffer.mark(b'\'', start.row, start.col);
        self.editor.leave_jump(start.row, start.col);
        self.jumped = 0;
        let result = act(self);
        let now = self.editor.buffer.marked(b'\'');
        if result.is_err() || now.is_err() || now == Ok((self.pos.row, self.pos.col)) {
            self.editor.buffer.put_mark(b'\'', before);
        }
        result
    }

    /// Go back in the jump list, or forward with a negative count.
    pub(crate) fn jump(&mut self, by: isize, out: &mut dyn io::Write) -> Result<()> {
        self.jumped = self.editor.settle_jumps(self.jumped);
        let mut by = by;
        if self.jumped == 0 && by > 0 {
            // Where the cursor is now comes after the others, so that Tab returns to it.
            let here = self.pos;
            let known = self.editor.count_jumps().checked_sub(1);
            let last = self.editor.jump(known.ok_or("No more lines")?);
            let last = last.filter(|to| (to.0, to.1) == (self.editor.number(), here.row));
            self.editor.leave_jump(here.row, here.col);
            let _ = self.editor.buffer.mark(b'\'', here.row, here.col);
            self.jumped = 1;
            if let Some((_, row, col)) = last {
                // Measured: the last jump counts also when the cursor is still in its line.
                by -= 1;
                if by == 0 {
                    self.pos = self.clamp(Pos::new(row, col), false);
                    self.goal = None;
                    return Ok(());
                }
            }
        }
        let count = self.editor.count_jumps();
        let to = self.jumped.checked_add_signed(by);
        let to = to.filter(|to| (1..=count).contains(to));
        let to = to.ok_or("No more lines")?;
        let (file, row, col) = self.editor.jump(count - to).ok_or("The line is gone")?;
        if file != self.editor.number() {
            self.go_to_buffer(file, Some((row, col)), out)?;
        } else {
            self.pos = self.clamp(Pos::new(row, col), false);
            self.goal = None;
        }
        self.jumped = to;
        Ok(())
    }

    pub(crate) fn list_jumps(&mut self, out: &mut dyn io::Write) -> Result<()> {
        self.jumped = self.editor.settle_jumps(self.jumped);
        let count = self.editor.count_jumps();
        let place = |at| {
            let (file, row, col) = self.editor.jump(at)?;
            let text = match file == self.editor.number() {
                true => self.line(row).trim_ascii_start(),
                false => self.editor.name_of(file)?,
            };
            Some((row, col, text))
        };
        let at = count - self.jumped.min(count);
        let places: Vec<_> = (0..count).map(place).collect();
        self.list_places(" jump line  col file/text", 2, &places, at, out)
    }

    pub(crate) fn list_changes(&self, out: &mut dyn io::Write) -> Result<()> {
        let changes = &self.editor.buffer.changes;
        let at = self.change.unwrap_or(changes.len());
        let place = |&(id, col): &(u64, usize)| {
            let row = self.editor.buffer.position(self.editor.buffer.heir(id))?;
            Some((row, col, self.line(row).trim_ascii_start()))
        };
        let places: Vec<_> = changes.iter().map(place).collect();
        self.list_places("change line  col text", 3, &places, at, out)
    }

    /// List places, each with how far it is from the one that the next step starts from.
    fn list_places(
        &self,
        title: &str,
        width: usize,
        places: &[Option<(usize, usize, &[u8])>],
        at: usize,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let mut text = format!("{title}\n").into_bytes();
        for (i, place) in places.iter().enumerate() {
            let Some((row, col, line)) = place else {
                continue;
            };
            let sign = if i == at { '>' } else { ' ' };
            let far = i.abs_diff(at);
            let start = text.len();
            text.extend(format!("{sign} {far:>width$} {row:5} {col:4} ").bytes());
            text.extend_from_slice(line);
            // Measured: the last column stays free. Commands of the start come before a screen.
            let cols = if self.screen.1 == 0 {
                80
            } else {
                self.screen.1
            };
            let shown = crate::display::one_row(&text[start..], 0, cols - 1);
            text.truncate(start);
            text.extend(shown);
            text.push(b'\n');
        }
        if at >= places.len() {
            text.extend(b">\n");
        }
        out.write_all(&text).map_err(|_| "Cannot write the list")
    }

    /// Go to an older change, or with a negative count to a newer one.
    pub(crate) fn go_to_change(&mut self, by: isize) -> Result<Pos> {
        const NONE: &str = "E664: Changelist is empty";
        let changes = &self.editor.buffer.changes;
        let last = changes.len().checked_sub(1).ok_or(NONE)?;
        let to = match self.change {
            // The first step goes to the last change.
            None if by > 0 => (last + 1).saturating_sub(by.unsigned_abs()),
            None => last,
            Some(0) if by > 0 => return Err("E662: At start of changelist"),
            Some(at) if by < 0 && at >= last => return Err("E663: At end of changelist"),
            Some(at) => at.saturating_add_signed(-by).min(last),
        };
        let (id, col) = changes[to];
        self.change = Some(to);
        let line = self.editor.buffer.heir(id);
        let row = self.editor.buffer.position(line);
        let row = row.ok_or("The line is gone")?;
        Ok(self.clamp(Pos::new(row, col), false))
    }

    /// Ctrl-A and Ctrl-X add to the number at or after the cursor.
    fn add(&mut self, n: usize, subtract: bool) -> Result<()> {
        let row = self.pos.row;
        let line = self.line(row);
        let Some(number) = Number::find(line, self.pos.col, self.editor.value("nrformats")) else {
            // Measured: this leaves an undo that changes nothing.
            self.editor.buffer.touch(row);
            self.keep_keys();
            return Err("No number");
        };
        let text = number.add(line, n, subtract);
        let end = number.start + text.len();
        let bytes = [&line[..number.start], text.as_slice(), &line[number.end..]].concat();
        self.editor.buffer.edit(row - 1, 1, vec![bytes.into()])?;
        self.pos.col = prev(self.line(row), end);
        self.goal = None;
        Ok(())
    }

    /// Ctrl-A and Ctrl-X in a selection add to the first number of each line's part of it.
    /// With `grow`, each number gets the count once more than the one before it.
    pub(crate) fn add_to_each(
        &mut self,
        from: Pos,
        places: Vec<Range<usize>>,
        n: usize,
        subtract: bool,
        grow: bool,
    ) -> Result<()> {
        let formats = self.editor.value("nrformats").to_vec();
        let mut step = n;
        let (mut head, mut last, mut changed) = (None, None, 0);
        let mut lines = Vec::with_capacity(places.len());
        for (row, place) in (from.row..).zip(places) {
            let line = self.line(row);
            let part = &line[place.clone()];
            let Some(number) = Number::find(part, 0, &formats) else {
                lines.push(Text::from(line));
                continue;
            };
            let text = number.add(part, step, subtract);
            if grow {
                step = step.checked_add(n).ok_or(TOO_LARGE)?;
            }
            let start = place.start + number.start;
            head = head.or(Some((row, start)));
            last = Some((row, prev(&text, text.len()) + start));
            changed += 1;
            let rest = &line[place.start + number.end..];
            lines.push([&line[..start], &text, rest].concat().into());
        }
        self.pos = self.clamp(from, false);
        let (Some(head), Some(last)) = (head, last) else {
            return Err("No number");
        };
        self.editor.buffer.edit(from.row - 1, lines.len(), lines)?;
        self.editor.buffer.span(head, last);
        self.report(changed, "changed");
        Ok(())
    }
}

/// A number in a line: decimal, or one of the kinds that Vim's option nrformats names.
struct Number {
    /// Whether it can go below 0.
    signed: bool,
    /// Whether a zero before the digits means an octal number.
    octal: bool,
    start: usize,
    end: usize,
    radix: u32,
}

impl Number {
    fn find(line: &[u8], col: usize, formats: &[u8]) -> Option<Self> {
        let has = |name: &[u8]| formats.split(|&b| b == b',').any(|format| format == name);
        let digits = |from: usize, radix: u32| {
            from + line[from..]
                .iter()
                .take_while(|&&b| char::from(b).is_digit(radix))
                .count()
        };
        let letter = line.iter().skip(col).position(u8::is_ascii_alphanumeric);
        let letter = letter
            .map(|at| col + at)
            .filter(|&at| has(b"alpha") && line[at].is_ascii_alphabetic());
        let mut at = 0;
        while at < line.len() {
            let radix = match &line[at..] {
                [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() && has(b"hex") => 16,
                [b'0', b'b' | b'B', b'0' | b'1', ..] if has(b"bin") => 2,
                [b'0', b'0'..=b'7', rest @ ..]
                    if has(b"octal")
                        && !rest
                            .iter()
                            .take_while(|b| b.is_ascii_digit())
                            .any(|b| *b > b'7') =>
                {
                    8
                }
                [d, ..] if d.is_ascii_digit() => 10,
                _ => {
                    at += 1;
                    continue;
                }
            };
            let end = digits(at + if matches!(radix, 2 | 16) { 2 } else { 0 }, radix);
            if letter.is_some_and(|letter| letter < at) {
                break;
            }
            if end > col && !letter.is_some_and(|letter| letter >= end) {
                let minus = radix == 10 && at > 0 && line[at - 1] == b'-';
                // Vim's reference manual, nrformats: a dash can be no part of a number, which
                // then does not go below 0 either.
                let signed = !has(b"unsigned")
                    && !(minus && has(b"blank") && at > 1 && !line[at - 2].is_ascii_whitespace());
                let minus = minus && signed;
                return Some(Self {
                    signed,
                    octal: has(b"octal"),
                    start: at - usize::from(minus),
                    end,
                    radix,
                });
            }
            at = end;
        }
        letter.map(|at| Self {
            signed: false,
            octal: false,
            start: at,
            end: at + 1,
            radix: 0,
        })
    }

    fn add(&self, line: &[u8], n: usize, subtract: bool) -> Vec<u8> {
        let text = String::from_utf8_lossy(&line[self.start..self.end]).into_owned();
        let n = n as u64;
        if self.radix == 0 {
            let first = if line[self.start].is_ascii_lowercase() {
                b'a'
            } else {
                b'A'
            };
            let place = u64::from(line[self.start] - first);
            let place = if subtract {
                place.saturating_sub(n)
            } else {
                place.saturating_add(n)
            };
            return vec![first + place.min(25) as u8];
        }
        if self.radix != 10 {
            let (mark, digits) = text.split_at(if self.radix == 8 { 1 } else { 2 });
            let value = u64::from_str_radix(digits, self.radix).unwrap_or(u64::MAX);
            let value = if subtract {
                value.wrapping_sub(n)
            } else {
                value.wrapping_add(n)
            };
            let width = digits.len();
            let upper = digits.bytes().rev().find(u8::is_ascii_alphabetic);
            let digits = match (self.radix, upper.is_some_and(|b| b.is_ascii_uppercase())) {
                (2, _) => format!("{value:0width$b}"),
                (8, _) => format!("{value:0width$o}"),
                (_, true) => format!("{value:0width$X}"),
                _ => format!("{value:0width$x}"),
            };
            return [mark.as_bytes(), digits.as_bytes()].concat();
        }
        let value: i128 = text.parse().unwrap_or(i128::from(i64::MAX));
        let n = i128::from(n);
        let value = if subtract { value - n } else { value + n };
        let value = match self.signed {
            true => value,
            false => value.clamp(0, u64::MAX.into()),
        };
        let digits = text.trim_start_matches('-');
        // Leading zeros stay, unless they are for octal numbers.
        let width = if !self.octal && digits.len() > 1 && digits.starts_with('0') {
            digits.len()
        } else {
            0
        };
        let sign = if value < 0 { "-" } else { "" };
        format!("{sign}{:0width$}", value.unsigned_abs()).into_bytes()
    }
}

/// Whether a command that is no operator changes the text, or starts to.
fn changes((first, key): Keys, selecting: bool) -> bool {
    match first {
        0 if selecting => b"cdxXDCSsRrJpPuU~<>=!IA\x01\x18".contains(&key),
        0 => b"iaAIoORxXsDCSpPJuU~&\x01\x18\x12".contains(&key),
        b'g' => {
            b"iIRpPJ&-+\x01\x18?uU~qw".contains(&key) && (selecting || !b"?uU~qw".contains(&key))
        }
        b'[' | b']' | b'z' => matches!(key, b'p' | b'P'),
        b'r' => true,
        _ => false,
    }
}
