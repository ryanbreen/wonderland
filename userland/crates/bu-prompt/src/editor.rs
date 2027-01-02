//! The state of the line that is being edited, and the way from the keys to
//! the commands.
use crate::{
    complete::{Kind, Matches, Menu, Pager},
    functions::Function,
    history::{History, Stamp},
    keymap::{Binding, Keymap, Mode},
    keys::{self, DELETE, ESCAPE, PASTE, PASTE_END},
    search::{Incremental, Plain},
    settings::{Bell, Settings, Switch},
    vi::Vi,
};
use bu_bytes::Charset;
use bu_locale::{units, wcwidth};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
};

/// How long an incremental search waits for the rest of a sequence, in
/// thousandths of a second.
const SEARCH_WAIT: i64 = 100;
/// How long the cursor shows a matching parenthesis.
const MATCHING_WAIT: i64 = 500;

/// The place of the parenthesis, bracket, or brace that the last character
/// closes. What is between two quotes does not count.
fn opening(line: &[u8]) -> Option<usize> {
    let (&close, before) = line.split_last()?;
    let open = match close {
        b')' => b'(',
        b']' => b'[',
        b'}' => b'{',
        _ => return None,
    };
    let mut quote = None;
    let mut depth = 1;
    for (place, &byte) in before.iter().enumerate().rev() {
        if quote.is_some() {
            quote = quote.filter(|&own| own != byte);
        } else if matches!(byte, b'"' | b'\'') {
            quote = Some(byte);
        } else if byte == close {
            depth += 1;
        } else if byte == open {
            depth -= 1;
            if depth == 0 {
                return Some(place);
            }
        }
    }
    None
}

/// What the editor asks of its caller while a command runs.
pub trait Host {
    /// The words that can stand at a place in the line.
    fn matches(
        &mut self,
        line: &[u8],
        point: usize,
        kind: Kind,
        settings: &Settings,
    ) -> Option<Matches>;
    /// Whether only the caller itself can find the words for a place, because
    /// it runs commands for that. Then it gets `Step::Match`.
    fn makes(&mut self, _line: &[u8], _point: usize) -> bool {
        false
    }
    /// The text of a match as the shell reads it back, inside a quote that
    /// can be open. `_starts` is whether it is the start of a word.
    fn quote(&mut self, text: &[u8], _quote: Option<u8>, _starts: bool) -> Vec<u8> {
        text.to_vec()
    }
    /// Whether braces stand for several names in the word that the last
    /// matches are for.
    fn has_braces(&self) -> bool {
        true
    }
    /// Whether a name has characters that a word can have only in quotes.
    fn needs_quotes(&mut self, _name: &[u8]) -> bool {
        false
    }
    /// What follows the name of a directory, or nothing if the path is not
    /// one. `_typed` is whether the line has the whole name.
    fn slash(&mut self, _path: &[u8], _typed: bool, _settings: &Settings) -> Option<&'static [u8]> {
        None
    }
    /// The character that shows what kind of file this is.
    fn kind_of(&mut self, _path: &[u8]) -> Option<u8> {
        None
    }
    /// The keys of `LS_COLORS` that fit a file, the closest one first, or
    /// none if there is no such file. `_follows` is whether a link counts as
    /// what it names.
    fn kinds(&mut self, _path: &[u8], _follows: bool) -> Vec<&'static str> {
        Vec::new()
    }
    /// The file that a command is.
    fn program(&mut self, _name: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The value of `LS_COLORS`.
    fn colors(&self) -> Vec<u8> {
        Vec::new()
    }
    /// The home directory of a user, or of the one that types for no name.
    fn home(&mut self, _user: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The line after `!`, aliases, or all expansions of the shell. An error
    /// is the message.
    fn expand(
        &mut self,
        _line: &[u8],
        _how: Expansion,
        _history: &History,
    ) -> Result<Option<Vec<u8>>, Vec<u8>> {
        Ok(None)
    }
    /// The paths that a pattern matches.
    fn glob(&mut self, _pattern: &[u8]) -> Vec<Vec<u8>> {
        Vec::new()
    }
    /// Another spelling of the path, if there is one like it.
    fn corrected(&mut self, _path: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The version of the program, as `display-shell-version` shows it.
    fn version(&self) -> Vec<u8> {
        Vec::new()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Expansion {
    History,
    Alias,
    Both,
    Shell,
}

/// What the caller does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Draw the line, and give the editor another byte.
    More,
    /// The line is ready.
    Accept,
    /// The end of the input.
    End,
    /// Write this below the line, and draw both again.
    Show(Vec<u8>),
    /// Start again at the top of an empty screen, without the lines that
    /// went off it if that is asked.
    Clear(bool),
    /// Draw the line again in its place.
    Redraw,
    /// Run a command of the shell that a key has. The editor reads and
    /// writes the line again when it goes on.
    Run(Vec<u8>),
    /// Edit the line with an editor of files, and run the result.
    Edit { vi: bool },
    /// Write this below the line, or after what the last one wrote. The line
    /// comes back only after more keys.
    Print(Vec<u8>),
    /// Read the init file again.
    Init,
    /// Find the words that can stand at the cursor, and `give` them to the
    /// editor. `key` is the last one of the sequence, and `how` is the
    /// character that bash(1) has for the kind of completion.
    Match { key: u8, how: u8 },
}

/// One change of the line, for undo.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Insert { at: usize, len: usize },
    Delete { at: usize, text: Vec<u8> },
    Begin,
    End,
}

/// What the next keys are for.
#[derive(Clone, Debug, Default)]
pub enum Pending {
    #[default]
    Nothing,
    /// The next character goes into the line as it is.
    Quoted,
    /// The next character is one to find.
    Find {
        back: bool,
    },
    /// The digits of a count.
    Count,
    Incremental(Box<Incremental>),
    Plain(Box<Plain>),
    /// A bracketed paste.
    Paste(Vec<u8>),
    Vi(crate::vi::Wait),
    /// A list that needs an answer.
    Pager(Pager),
    /// The caller finds the matches for a command, which then goes on.
    Matches(Function),
}

/// Text that the terminal has marked until the next key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region(pub Range<usize>);

/// Macros that run in one another.
const MOST_MACROS: usize = 16;
pub(crate) const MOST_KILLS: usize = 10;
/// The longest text that a count can put.
const MOST_PUT: usize = 1 << 20;
/// The highest count. The digits after a higher one are text again.
pub(crate) const MOST_COUNT: i64 = 1_000_000;
/// How many characters in a row one undo takes back.
const TOGETHER: usize = 20;

#[derive(Default)]
pub struct Editor {
    pub settings: Settings,
    pub(crate) emacs: Keymap,
    pub(crate) insert: Keymap,
    pub(crate) command: Keymap,
    pub mode: Mode,
    pub line: Vec<u8>,
    pub point: usize,
    pub mark: usize,
    pub region: Region,
    pub changes: Vec<Change>,
    /// The place in the history of the line that shows. The new line comes
    /// after the last one.
    pub place: usize,
    /// The command there went while its line showed, and the place is that
    /// of the one after it.
    pub(crate) is_loose: bool,
    /// Whether the line that shows is one of the history.
    pub(crate) is_old: bool,
    /// The new line and the changes of the lines that are not the current
    /// one.
    pub(crate) draft: Vec<u8>,
    pub(crate) undone: BTreeMap<usize, Vec<Change>>,
    /// The line after the next one, for `operate-and-get-next`.
    pub(crate) next: Option<usize>,
    /// The history as these places know it.
    seen: Stamp,
    pub(crate) overwrites: bool,
    /// The count before a command.
    pub count: Option<i64>,
    negative: bool,
    /// Whether the count has digits that the user typed.
    pub(crate) typed: bool,
    pub(crate) pending: Pending,
    /// The keys of a sequence so far.
    keys: Vec<u8>,
    /// The start of a character.
    partial: Vec<u8>,
    /// Bytes that the user typed, and those of macros that run.
    queue: VecDeque<u8>,
    /// What can be the start of a paste, while the next key is for something
    /// that a paste ends.
    held: Vec<u8>,
    macros: Vec<VecDeque<u8>>,
    /// The macro that is being recorded, and the last one.
    recording: Option<Vec<u8>>,
    recorded: Option<Vec<u8>>,
    /// Whether the last recorded macro runs.
    replays: bool,
    expired: bool,
    /// Where the cursor shows for a moment: at the parenthesis that the last
    /// key closed.
    matching: Option<usize>,
    pub(crate) kills: Vec<Vec<u8>>,
    /// Which of the kills the next yank puts.
    pub(crate) kill: usize,
    /// The part of the line that the last yank put.
    pub(crate) yanked: Range<usize>,
    /// Whether the command before this one killed text, and whether this one
    /// does.
    pub(crate) after_kill: bool,
    pub(crate) kills_now: bool,
    /// The command before this one.
    pub last: Option<Function>,
    pub(crate) now: Option<Function>,
    /// The argument that `yank-last-arg` put: how far back it is, and which
    /// way the next one goes.
    pub(crate) argument: Option<crate::text::Argument>,
    pub(crate) searched: Vec<u8>,
    pub(crate) plain: Vec<u8>,
    /// Where the next search without increments starts.
    pub(crate) plain_place: usize,
    pub(crate) prefix: Vec<u8>,
    pub(crate) menu: Option<Menu>,
    /// Whether the last completion changed the line and left more than one
    /// match.
    pub(crate) completed: bool,
    /// What the caller found, which has no names if there is nothing.
    pub(crate) given: Option<Matches>,
    /// The last key of the sequence that runs a command.
    pub(crate) key: u8,
    /// A change that waits until a list below the line is written.
    pub(crate) later: Option<(Range<usize>, Vec<u8>)>,
    pub(crate) vi: Vi,
    /// Whether each byte is a character, as in the POSIX locale.
    pub bytewise: bool,
    /// Whether the variables follow the locale already.
    located: bool,
    /// The width and height of the screen, and the prompt, for the commands
    /// that move by rows.
    pub size: (usize, usize),
    pub prompt: Vec<u8>,
    bells: usize,
    /// Text that a command has to write below the line.
    pub(crate) news: Vec<u8>,
    /// The special characters of the terminal that have bindings.
    specials: Vec<u8>,
    ready: bool,
    /// The keymap that a binding without a name for one changes.
    pub target: crate::init::Target,
}

/// Add a byte to a paste, and say whether that was the end of it. The mark
/// at the end goes, and lines end as they do in the history.
pub(crate) fn takes_all(text: &mut Vec<u8>, byte: u8) -> bool {
    text.push(byte);
    if !text.ends_with(PASTE_END) {
        return false;
    }
    text.truncate(text.len() - PASTE_END.len());
    let ends = text.iter_mut().filter(|b| **b == b'\r');
    ends.for_each(|b| *b = b'\n');
    true
}

/// What a command does besides its change of the line.
pub(crate) enum Done {
    Fine,
    /// It failed, and the terminal sounds.
    Bell,
    Ask(Step),
}
pub(crate) use Done::{Ask, Bell as Alert, Fine};

impl Editor {
    /// Make the bindings, before the init file changes them.
    pub fn prepare(&mut self) {
        if !std::mem::replace(&mut self.ready, true) {
            self.emacs = Keymap::new(Mode::Emacs);
            self.insert = Keymap::new(Mode::Insert);
            self.command = Keymap::new(Mode::Command);
        }
    }

    /// Follow the locale, which has some variables of its own.
    pub fn follow_locale(&mut self, bytewise: bool) {
        if !std::mem::replace(&mut self.located, true) || self.bytewise != bytewise {
            self.bytewise = bytewise;
            self.settings.follow_locale(!bytewise);
        }
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Whether the editor is in one of the two modes of vi.
    pub fn is_vi(&self) -> bool {
        self.mode != Mode::Emacs
    }

    pub fn set_vi(&mut self, on: bool) {
        self.mode = if on { Mode::Insert } else { Mode::Emacs };
    }

    pub fn map(&self, mode: Mode) -> &Keymap {
        match mode {
            Mode::Emacs => &self.emacs,
            Mode::Insert => &self.insert,
            Mode::Command => &self.command,
        }
    }

    pub fn map_mut(&mut self, mode: Mode) -> &mut Keymap {
        self.prepare();
        match mode {
            Mode::Emacs => &mut self.emacs,
            Mode::Insert => &mut self.insert,
            Mode::Command => &mut self.command,
        }
    }

    /// Bind the special characters of the terminal: erase, kill, literal
    /// next, and erase word.
    pub fn bind_specials(&mut self, specials: [Option<u8>; 4]) {
        use Function::{
            BackwardDeleteChar, QuotedInsert, SelfInsert, UnixLineDiscard, UnixWordRubout,
            ViUnixWordRubout,
        };
        let functions = |mode| {
            let word = if mode == Mode::Emacs {
                UnixWordRubout
            } else {
                ViUnixWordRubout
            };
            [BackwardDeleteChar, UnixLineDiscard, QuotedInsert, word]
        };
        self.prepare();
        if !self.settings.is(Switch::BindTtySpecialChars) {
            return;
        }
        let now: Vec<u8> = specials.iter().map(|b| b.unwrap_or(0)).collect();
        let before = std::mem::replace(&mut self.specials, now);
        let before = if before.is_empty() {
            vec![DELETE, 0x15, 0x16, 0x17]
        } else {
            before
        };
        for mode in [Mode::Emacs, Mode::Insert] {
            let own = functions(mode);
            let map = self.map_mut(mode);
            for (key, function) in before.iter().zip(own) {
                if *key != 0
                    && !specials.contains(&Some(*key))
                    && map.get(&[*key]) == Some(&Binding::Run(function))
                {
                    map.bind(&[*key], Binding::Run(SelfInsert));
                }
            }
            for (key, function) in specials.iter().zip(own) {
                // A macro, a command, or a key that starts longer sequences
                // stays. Every other binding makes way at each line.
                let Some(key) = *key else { continue };
                let stays = matches!(
                    map.get(&[key]),
                    Some(Binding::Macro(_) | Binding::Command(_))
                );
                if !stays && !map.goes_on(&[key]) {
                    map.bind(&[key], Binding::Run(function));
                }
            }
        }
    }

    /// Begin a line with some text.
    pub fn start(&mut self, text: &[u8], history: &mut History) {
        self.prepare();
        if self.is_vi() {
            self.mode = Mode::Insert;
            self.target = crate::init::Target {
                mode: Mode::Insert,
                start: b"",
            };
        }
        self.place = history.len();
        self.is_loose = false;
        self.is_old = false;
        self.seen = history.stamp();
        self.draft.clear();
        self.undone.clear();
        self.yanked = 0..0;
        self.held.clear();
        let given = (!text.is_empty()).then_some(Change::Insert {
            at: 0,
            len: text.len(),
        });
        self.load(text.to_vec(), given.into_iter().collect());
        self.mark = 0;
        self.region = Region::default();
        self.overwrites = false;
        self.pending = Pending::Nothing;
        self.keys.clear();
        self.partial.clear();
        self.expired = false;
        self.clear_count();
        self.last = None;
        self.after_kill = false;
        self.menu = None;
        self.given = None;
        self.vi.start();
        if let Some(next) = self.next.take() {
            if next < history.len() {
                self.switch(next, history);
            }
        }
    }

    /// Put the line aside, because a command that runs while the user edits it
    /// asks for another one.
    pub fn put_aside(&mut self) -> Self {
        let mut line = std::mem::take(self);
        self.share(&mut line);
        self.mode = line.mode;
        line
    }

    /// Go on with a line that was put aside.
    pub fn go_back(&mut self, mut line: Self) {
        line.share(self);
        // The command can have chosen the other set of keys.
        if line.is_vi() != self.is_vi() {
            line.mode = self.mode;
        }
        *self = line;
    }

    /// Exchange what does not belong to one line: the settings, the keys, the
    /// text that was killed, and the input.
    fn share(&mut self, other: &mut Self) {
        use std::mem::swap;
        swap(&mut self.settings, &mut other.settings);
        swap(&mut self.emacs, &mut other.emacs);
        swap(&mut self.insert, &mut other.insert);
        swap(&mut self.command, &mut other.command);
        swap(&mut self.target, &mut other.target);
        swap(&mut self.specials, &mut other.specials);
        swap(&mut self.ready, &mut other.ready);
        swap(&mut self.located, &mut other.located);
        swap(&mut self.bytewise, &mut other.bytewise);
        swap(&mut self.kills, &mut other.kills);
        swap(&mut self.kill, &mut other.kill);
        swap(&mut self.searched, &mut other.searched);
        swap(&mut self.plain, &mut other.plain);
        swap(&mut self.queue, &mut other.queue);
        swap(&mut self.macros, &mut other.macros);
        swap(&mut self.recording, &mut other.recording);
        swap(&mut self.recorded, &mut other.recorded);
        swap(&mut self.replays, &mut other.replays);
    }

    pub(crate) fn load(&mut self, text: Vec<u8>, changes: Vec<Change>) {
        self.line = text;
        self.changes = changes;
        self.point = self.line.len();
        self.mark = 0;
        self.region = Region::default();
    }

    pub(crate) fn clear_count(&mut self) {
        (self.count, self.negative, self.typed) = (None, false, false);
    }

    /// The count of a command, which is one unless the user gave another.
    pub(crate) fn times(&self) -> i64 {
        self.count.unwrap_or(1)
    }

    /// The shell can change the history while it has it. The places follow
    /// that, and those of commands that are gone go too.
    fn follow(&mut self, history: &History) {
        let now = history.stamp();
        let old = std::mem::replace(&mut self.seen, now);
        if old == now {
            return;
        }
        let (place, stays) = history.follow(old, self.place);
        self.place = place;
        self.is_loose |= !stays;
        let undone = std::mem::take(&mut self.undone).into_iter();
        let undone = undone.filter_map(|(place, changes)| {
            let (place, stays) = history.follow(old, place);
            stays.then_some((place, changes))
        });
        self.undone = undone.collect();
        self.argument = None;
    }

    /// Take a byte that the user typed.
    pub fn push(&mut self, byte: u8) {
        self.matching = None;
        if self.held.is_empty() && !(byte == ESCAPE && self.is_inside()) {
            self.queue.push_back(byte);
            return;
        }
        self.held.push(byte);
        if self.held == PASTE {
            self.held.clear();
            self.begin_paste();
        } else if !PASTE.starts_with(&self.held) {
            self.held.pop();
            self.queue.extend(self.held.drain(..));
            self.push(byte);
        }
    }

    /// Whether the next key is a part of something that has begun.
    fn is_inside(&self) -> bool {
        match &self.pending {
            Pending::Nothing | Pending::Count => !self.keys.is_empty() || !self.partial.is_empty(),
            Pending::Paste(_) => false,
            Pending::Plain(search) => search.paste.is_none(),
            Pending::Incremental(search) => search.is_inside(),
            _ => true,
        }
    }

    /// A paste goes into the text of a search, and ends anything else that
    /// waits for a key. No part of it is a command.
    fn begin_paste(&mut self) {
        match &mut self.pending {
            Pending::Plain(search) => search.paste = Some(Vec::new()),
            Pending::Incremental(search) => search.begin_paste(),
            pending => {
                if matches!(pending, Pending::Pager(_)) {
                    self.queue.push_back(b'q');
                } else {
                    *pending = Pending::Nothing;
                }
                self.keys.clear();
                self.partial.clear();
                self.queue.extend(PASTE);
            }
        }
    }

    /// Whether the text of a paste comes now.
    pub fn is_pasting(&self) -> bool {
        match &self.pending {
            Pending::Paste(_) => true,
            Pending::Plain(search) => search.paste.is_some(),
            Pending::Incremental(search) => search.is_pasting(),
            _ => false,
        }
    }

    /// Whether the keys spell what to look for in the history.
    pub fn is_searching(&self) -> bool {
        matches!(self.pending, Pending::Plain(_) | Pending::Incremental(_))
    }

    /// Whether the next byte is a key of its own.
    pub fn is_at_rest(&self) -> bool {
        self.held.is_empty() && !self.is_inside() && !self.is_pasting()
    }

    /// Take bytes for the next step.
    pub fn queue_all(&mut self, bytes: &[u8]) {
        self.queue.extend(bytes);
    }

    /// Forget the paste that comes now.
    pub fn drop_paste(&mut self) {
        if self.is_pasting() {
            self.pending = Pending::Nothing;
            self.region = Region::default();
            self.clear_count();
            self.ring();
        }
        self.held.clear();
    }

    /// The line is given up. Whether the star for its changes has to go.
    pub fn forget_changes(&mut self) -> bool {
        let moved = self.matching.take().is_some();
        let marked = self.settings.is(Switch::MarkModifiedLines);
        std::mem::take(&mut self.is_old) && marked || moved
    }

    /// Put a byte in the line that has no command here.
    pub fn put_byte(&mut self, byte: u8) {
        self.region = Region::default();
        self.insert_text(&[byte]);
    }

    /// Give the bytes back that no command has read.
    pub fn take_queue(&mut self) -> Vec<u8> {
        self.queue.drain(..).collect()
    }

    /// How long the editor waits for more of a sequence, if the keys so far
    /// are one already.
    pub fn waits(&self) -> Option<i64> {
        if !self.queue.is_empty() {
            return None;
        }
        if !self.held.is_empty() {
            return Some(SEARCH_WAIT);
        }
        if self.matching.is_some() {
            return Some(MATCHING_WAIT);
        }
        if let Pending::Incremental(search) = &self.pending {
            return (!search.keys.is_empty()).then_some(SEARCH_WAIT);
        }
        if self.keys.is_empty() {
            return None;
        }
        if self.mode == Mode::Command && self.keys == [ESCAPE] && self.count.is_some() {
            return Some(self.settings.timeout);
        }
        let map = self.map(self.mode);
        map.get(&self.keys).map(|_| self.settings.timeout)
    }

    /// The rest of a sequence did not come in time.
    pub fn expire(&mut self) {
        if self.matching.take().is_some() {
            return;
        }
        self.expired = self.held.is_empty();
        self.queue.extend(self.held.drain(..));
    }

    /// How often the terminal has to sound since the last call.
    pub fn take_bells(&mut self) -> usize {
        std::mem::take(&mut self.bells)
    }

    pub(crate) fn ring(&mut self) {
        if self.settings.bell != Bell::None {
            self.bells += 1;
        }
    }

    pub fn take_news(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.news)
    }

    fn next_byte(&mut self) -> Option<u8> {
        while let Some(text) = self.macros.last_mut() {
            if let Some(byte) = text.pop_front() {
                return Some(byte);
            }
            self.macros.pop();
        }
        self.replays = false;
        let byte = self.queue.pop_front()?;
        if let Some(recording) = &mut self.recording {
            recording.push(byte);
        }
        Some(byte)
    }

    /// Put keys before those that wait, as if they came now.
    pub(crate) fn push_back(&mut self, keys: &[u8]) {
        if let Some(recording) = &mut self.recording {
            let kept = recording.len().saturating_sub(keys.len());
            if self.macros.is_empty() {
                recording.truncate(kept);
            }
        }
        if let Some(text) = self.macros.last_mut() {
            keys.iter().rev().for_each(|&b| text.push_front(b));
        } else {
            keys.iter().rev().for_each(|&b| self.queue.push_front(b));
        }
    }

    pub(crate) fn play(&mut self, text: &[u8]) {
        if self.macros.len() >= MOST_MACROS {
            self.macros.clear();
            self.news
                .extend(b"readline: maximum macro execution nesting level exceeded\n");
            self.ring();
            return;
        }
        self.macros.push(text.iter().copied().collect());
    }

    pub(crate) fn record(&mut self) -> bool {
        if self.recording.is_some() {
            return false;
        }
        self.recording = Some(Vec::new());
        true
    }

    /// Play the last recorded macro. It cannot play itself.
    pub(crate) fn replay(&mut self, count: usize) -> bool {
        let text = self
            .recorded()
            .filter(|_| !self.replays)
            .map(<[u8]>::to_vec);
        let Some(text) = text else {
            self.macros.clear();
            return false;
        };
        self.play(&text.repeat(count));
        self.replays = true;
        true
    }

    /// End a macro. The keys that did it are not a part.
    pub(crate) fn stop_recording(&mut self, keys: usize) -> bool {
        let Some(mut text) = self.recording.take() else {
            return false;
        };
        text.truncate(text.len().saturating_sub(keys));
        self.recorded = Some(text);
        true
    }

    /// The last macro, unless another one is being recorded.
    pub(crate) fn recorded(&self) -> Option<&[u8]> {
        let last = self.recorded.as_deref();
        last.filter(|_| self.recording.is_none())
    }

    /// Forget macros and what the keys so far began.
    pub(crate) fn drop_input(&mut self) {
        self.macros.clear();
        self.recording = None;
        self.pending = Pending::Nothing;
        self.vi.start();
    }

    /// Act on the keys typed so far, until one of them needs the caller.
    pub fn step(&mut self, history: &mut History, host: &mut dyn Host) -> Step {
        self.follow(history);
        if let Some((range, text)) = self.later.take() {
            self.replace(range, &text);
        }
        loop {
            let done = if let (Pending::Matches(how), true) = (&self.pending, self.given.is_some())
            {
                let how = *how;
                self.pending = Pending::Nothing;
                self.complete_given(how, host)
            } else if std::mem::take(&mut self.expired) && self.queue.is_empty() {
                self.key_timeout(history, host)
            } else if let Some(byte) = self.next_byte() {
                self.byte(byte, history, host)
            } else {
                return self.report();
            };
            match done {
                Fine => {}
                Alert => self.ring(),
                Ask(Step::More) => return self.report(),
                Ask(step) => return step,
            }
            if !self.news.is_empty() {
                return self.report();
            }
        }
    }

    /// Whether a list is on the screen in place of the line.
    pub fn is_listing(&self) -> bool {
        matches!(self.pending, Pending::Pager(_))
    }

    fn report(&mut self) -> Step {
        if self.news.is_empty() {
            Step::More
        } else {
            Step::Show(self.take_news())
        }
    }

    /// Put the bytes of a character together.
    fn gather(&mut self, byte: u8) -> Option<Vec<u8>> {
        self.partial.push(byte);
        if !self.bytewise && byte >= 0x80 {
            if let Err(error) = std::str::from_utf8(&self.partial) {
                if error.error_len().is_none() {
                    return None;
                }
            }
        }
        Some(std::mem::take(&mut self.partial))
    }

    fn byte(&mut self, byte: u8, history: &mut History, host: &mut dyn Host) -> Done {
        match std::mem::take(&mut self.pending) {
            Pending::Nothing => self.key(byte, history, host),
            Pending::Count => self.count_key(byte, history, host),
            Pending::Paste(text) => self.paste(text, byte),
            Pending::Pager(pager) => self.pager_key(pager, byte),
            // The caller has not answered, so there is nothing.
            Pending::Matches(_) => self.key(byte, history, host),
            Pending::Quoted => match self.gather(byte) {
                None => {
                    self.pending = Pending::Quoted;
                    Fine
                }
                Some(text) => {
                    let start = self.point;
                    let done = self.insert_typed(&text);
                    if self.mode == Mode::Insert {
                        self.vi.note_typed(start, &text);
                    }
                    self.finish(Function::QuotedInsert);
                    done
                }
            },
            Pending::Find { back } => match self.gather(byte) {
                None => {
                    self.pending = Pending::Find { back };
                    Fine
                }
                Some(text) => {
                    let done = self.find(&text, back);
                    self.finish(Function::CharacterSearch);
                    done
                }
            },
            Pending::Incremental(search) => self.incremental(search, byte, history, host),
            Pending::Plain(search) => self.plain_key(search, byte, history),
            Pending::Vi(wait) => match self.gather(byte) {
                None => {
                    self.pending = Pending::Vi(wait);
                    Fine
                }
                Some(text) => self.vi_character(wait, &text),
            },
        }
    }

    /// Find the command of a sequence of keys.
    fn key(&mut self, byte: u8, history: &mut History, host: &mut dyn Host) -> Done {
        if !self.partial.is_empty() {
            // The rest of a character that inserts itself.
            return match self.gather(byte) {
                None => Fine,
                Some(text) => self.type_text(&text),
            };
        }
        self.keys.push(byte);
        let map = self.map(self.mode);
        let found = map.get(&self.keys).cloned();
        if map.goes_on(&self.keys) {
            return Fine;
        }
        let Some(binding) = found else {
            return self.unknown(history, host);
        };
        let keys = std::mem::take(&mut self.keys);
        self.act(binding, &keys, history, host)
    }

    fn key_timeout(&mut self, history: &mut History, host: &mut dyn Host) -> Done {
        if let Pending::Incremental(search) = std::mem::take(&mut self.pending) {
            return self.end_incremental(*search, history, host);
        }
        let keys = std::mem::take(&mut self.keys);
        match self.map(self.mode).get(&keys).cloned() {
            Some(binding) => self.act(binding, &keys, history, host),
            None => {
                self.keys = keys;
                if self.mode == Mode::Command {
                    // An Escape alone is no command, and ends a count.
                    self.clear_count();
                }
                Fine
            }
        }
    }

    /// Nothing has these keys. The longest part that is a sequence itself
    /// runs, and otherwise the keys are gone.
    fn unknown(&mut self, history: &mut History, host: &mut dyn Host) -> Done {
        let keys = std::mem::take(&mut self.keys);
        for len in (1..keys.len()).rev() {
            if let Some(binding) = self.map(self.mode).get(&keys[..len]).cloned() {
                self.push_back(&keys[len..]);
                return self.act(binding, &keys[..len], history, host);
            }
        }
        self.clear_count();
        self.vi.operator = None;
        self.region = Region::default();
        self.after_kill = false;
        self.last = None;
        if let (Mode::Command, [ESCAPE, key]) = (self.mode, &keys[..]) {
            // An Escape there does nothing, and the next key is a command.
            self.push_back(&[*key]);
            return Fine;
        }
        Alert
    }

    fn act(
        &mut self,
        binding: Binding,
        keys: &[u8],
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        match binding {
            Binding::Run(function) => self.command(function, keys, history, host),
            Binding::Macro(text) => {
                self.play(&text);
                Fine
            }
            Binding::Command(text) => {
                self.region = Region::default();
                Ask(Step::Run(text))
            }
        }
    }

    /// Run a command, and remember it for the next one.
    pub(crate) fn command(
        &mut self,
        function: Function,
        keys: &[u8],
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        if !matches!(function, Function::DigitArgument | Function::ViArgDigit) {
            self.region = Region::default();
        }
        self.kills_now = false;
        self.now = Some(function);
        self.key = keys.last().copied().unwrap_or(0);
        if function == Function::BracketedPasteBegin {
            self.vi.operator = None;
        }
        let operator = self.vi.operator;
        if operator.is_some_and(|operator| !Self::takes(operator, function)) {
            self.vi.operator = None;
            self.finish(function);
            return Fine;
        }
        if operator.is_some() && function != Function::ViArgDigit {
            self.note_motion(function, keys.last().copied().unwrap_or(0));
        }
        let done = self.run(function, keys, history, host);
        if !matches!(self.pending, Pending::Nothing) || !self.partial.is_empty() {
            // The next key has the rest of the command.
            return done;
        }
        let done = match operator {
            Some(operator) => {
                self.vi.operator = None;
                self.operate(operator, function, matches!(done, Fine))
            }
            None => done,
        };
        if self.vi.operator.is_none() {
            self.finish(function);
        }
        if function == Function::YankPop && matches!(done, Alert) {
            // There was no yank that the next one could go on with.
            self.last = None;
        }
        done
    }

    /// Whether the last key exchanged the cursor and the mark, which shows the text between them
    /// in any case.
    pub(crate) fn has_exchanged(&self) -> bool {
        self.last == Some(Function::ExchangePointAndMark)
    }

    /// Take the matches that the caller found.
    pub fn give(&mut self, found: Option<Matches>) {
        self.given = Some(found.unwrap_or_default());
    }

    /// Go on with a completion after that.
    fn complete_given(&mut self, how: Function, host: &mut dyn Host) -> Done {
        let done = self.complete(how, Kind::Any, host);
        let Some(function) = self.now else {
            return done;
        };
        if function == Function::ViComplete {
            self.end_vi_completion(how);
        }
        if matches!(self.pending, Pending::Nothing) {
            self.finish(function);
        }
        done
    }

    /// A command that needed more keys is done.
    pub(crate) fn finish(&mut self, function: Function) {
        self.clear_count();
        self.after_kill = std::mem::take(&mut self.kills_now);
        self.last = Some(function);
        self.now = None;
        if !matches!(
            function,
            Function::SelfInsert | Function::BackwardDeleteChar
        ) {
            self.vi.replaced = 0;
        }
        if !std::mem::take(&mut self.vi.stays) && self.mode == Mode::Command {
            self.settle();
        }
    }

    // Counts.

    /// Add a digit or a sign to the count.
    /// `known` is whether the one of a sign alone counts as a digit.
    pub(crate) fn digit(&mut self, key: u8, known: bool) -> Done {
        if key == b'-' && self.typed {
            return self.self_insert(&[key]);
        }
        self.pending = Pending::Count;
        if !key.is_ascii_digit() {
            (self.count, self.negative) = (Some(-1), true);
            return Fine;
        }
        let size = self
            .count
            .filter(|_| self.typed || known)
            .unwrap_or(0)
            .abs();
        let size = size.saturating_mul(10) + i64::from(key - b'0');
        if size > MOST_COUNT {
            self.clear_count();
            self.pending = Pending::Nothing;
            return Alert;
        }
        self.count = Some(if self.negative { -size } else { size });
        self.typed = true;
        Fine
    }

    /// A key after the start of a count.
    fn count_key(&mut self, byte: u8, history: &mut History, host: &mut dyn Host) -> Done {
        let sign = byte == b'-' && !self.typed && self.mode != Mode::Command;
        if byte.is_ascii_digit() || sign {
            return self.digit(byte, false);
        }
        self.key(byte, history, host)
    }

    pub(crate) fn universal(&mut self) -> Done {
        self.count = Some(self.times().saturating_mul(4));
        self.pending = Pending::Count;
        Fine
    }

    // Characters and positions.

    /// The length of the character at a place, with what combines with it.
    pub(crate) fn after(&self, at: usize) -> usize {
        let rest = &self.line[at..];
        if self.bytewise || rest.is_empty() {
            return rest.len().min(1);
        }
        let mut len = 0;
        for (c, text) in units(&rest[..rest.len().min(256)]) {
            if len > 0 && (wcwidth(c) != 0 || text.len() == 1) {
                break;
            }
            len += text.len();
        }
        len
    }

    /// The length of the character before a place.
    pub(crate) fn before(&self, at: usize) -> usize {
        if self.bytewise {
            return at.min(1);
        }
        let near = &self.line[at.saturating_sub(256)..at];
        let start = near.iter().position(|b| b & 0xc0 != 0x80).unwrap_or(0);
        let mut len = 0;
        let all: Vec<_> = units(&near[start..]).collect();
        for (c, text) in all.into_iter().rev() {
            len += text.len();
            if wcwidth(c) != 0 || text.len() == 1 {
                break;
            }
        }
        len
    }

    pub(crate) fn char_at(&self, at: usize) -> Option<char> {
        let rest = &self.line[at..self.line.len().min(at + 4)];
        if self.bytewise {
            return rest.first().map(|&b| {
                if b < 0x80 {
                    b.into()
                } else {
                    char::REPLACEMENT_CHARACTER
                }
            });
        }
        units(rest).next().map(|(c, _)| c)
    }

    /// Go some characters on, or back with a negative count. The result is
    /// false at an end of the line.
    pub(crate) fn advance(&mut self, count: i64) -> bool {
        for _ in 0..count.unsigned_abs() {
            let step = if count > 0 {
                self.after(self.point)
            } else {
                self.before(self.point)
            };
            if step == 0 {
                return false;
            }
            if count > 0 {
                self.point += step;
            } else {
                self.point -= step;
            }
        }
        true
    }

    /// Put the cursor on a character, as the command mode of vi needs it.
    pub(crate) fn settle(&mut self) {
        if self.point >= self.line.len() && self.point > 0 {
            self.point = self.line.len();
            self.point -= self.before(self.point);
        }
    }

    // Changes.

    pub(crate) fn remember(&mut self, change: Change) {
        self.changes.push(change);
    }

    pub(crate) fn insert_text(&mut self, text: &[u8]) {
        if text.is_empty() {
            return;
        }
        let at = self.point;
        self.line.splice(at..at, text.iter().copied());
        self.point += text.len();
        if self.mark > at {
            self.mark += text.len();
        }
        self.remember(Change::Insert {
            at,
            len: text.len(),
        });
    }

    pub(crate) fn delete(&mut self, range: Range<usize>) -> Vec<u8> {
        let at = range.start;
        let text: Vec<u8> = self.line.splice(range, []).collect();
        if text.is_empty() {
            return text;
        }
        if self.point > at {
            self.point = self.point.saturating_sub(text.len()).max(at);
        }
        self.mark = self.mark.min(self.line.len());
        self.remember(Change::Delete {
            at,
            text: text.clone(),
        });
        text
    }

    /// Change a part of the line as one change.
    pub(crate) fn replace(&mut self, range: Range<usize>, text: &[u8]) {
        if range.is_empty() && text.is_empty() {
            self.point = range.start;
            return;
        }
        self.remember(Change::Begin);
        self.delete(range.clone());
        self.point = range.start;
        self.insert_text(text);
        self.remember(Change::End);
    }

    /// Take the last change back.
    pub(crate) fn undo_one(&mut self) -> bool {
        let mut depth = 0;
        loop {
            let Some(change) = self.changes.pop() else {
                return depth > 0;
            };
            match change {
                Change::End => depth += 1,
                Change::Begin => depth -= 1,
                Change::Insert { at, len } => {
                    self.line.drain(at..at + len);
                    self.point = at;
                }
                Change::Delete { at, text } => {
                    self.point = at + text.len();
                    self.line.splice(at..at, text);
                }
            }
            if depth <= 0 {
                self.mark = self.mark.min(self.line.len());
                return true;
            }
        }
    }

    /// Put typed text in the line. Characters in a row are one change.
    pub(crate) fn type_text(&mut self, text: &[u8]) -> Done {
        if self.overwrites && self.mode != Mode::Command {
            return self.overwrite(text);
        }
        let place = self.point;
        let done = self.insert_typed(text);
        if self.mode == Mode::Insert {
            self.vi.note_typed(place, &self.line[place..self.point]);
        }
        self.finish(Function::SelfInsert);
        done
    }

    fn insert_typed(&mut self, text: &[u8]) -> Done {
        let together = match self.changes.last() {
            Some(Change::Insert { at, len }) => at + len == self.point && *len < TOGETHER,
            _ => false,
        };
        let place = self.point;
        let done = self.insert_times(text);
        if together && self.point - place == 1 {
            if let [.., Change::Insert { len, .. }, Change::Insert { len: new, .. }] =
                self.changes.as_mut_slice()
            {
                *len += *new;
                self.changes.pop();
            }
        }
        done
    }

    /// Insert text as often as the count says.
    pub(crate) fn insert_times(&mut self, text: &[u8]) -> Done {
        let mut count = usize::try_from(self.times()).unwrap_or(0);
        if count > 1 {
            // A macro can put it many times.
            let room = MOST_PUT.saturating_sub(self.line.len());
            count = count.min(room / text.len().max(1));
        }
        self.insert_text(&text.repeat(count));
        Fine
    }

    fn overwrite(&mut self, text: &[u8]) -> Done {
        let vi = self.mode == Mode::Insert;
        for _ in 0..self.times().clamp(0, 1 << 16) {
            self.remember(Change::Begin);
            let end = self.point + self.after(self.point);
            let end = if self.line.get(self.point) == Some(&b'\n') {
                self.point
            } else {
                end
            };
            self.delete(self.point..end);
            self.insert_text(text);
            self.remember(Change::End);
            self.vi.replaced += usize::from(vi);
        }
        Fine
    }

    /// A key that inserts itself.
    pub(crate) fn self_insert(&mut self, keys: &[u8]) -> Done {
        let Some(&byte) = keys.last() else {
            return Fine;
        };
        match self.gather(byte) {
            None => Fine,
            Some(text) => {
                let alone = self.times() == 1;
                let done = self.type_text(&text);
                if alone && self.settings.is(Switch::BlinkMatchingParen) {
                    self.matching = opening(&self.line[..self.point]);
                }
                done
            }
        }
    }

    // A paste.

    fn paste(&mut self, mut text: Vec<u8>, byte: u8) -> Done {
        if !takes_all(&mut text, byte) {
            self.pending = Pending::Paste(text);
            return Fine;
        }
        let start = self.point;
        self.insert_text(&text);
        if self.mode == Mode::Insert {
            self.vi.note_typed(start, &text);
        }
        self.mark = start;
        self.finish(Function::BracketedPasteBegin);
        if self.settings.is(Switch::EnableActiveRegion) {
            self.region = Region(start..self.point);
        }
        Fine
    }

    // What shows.

    /// The prompt and the line with the cursor in it.
    pub fn view(&self) -> (Vec<u8>, Vec<u8>, usize, Range<usize>) {
        let region = self.region.0.clone();
        match &self.pending {
            Pending::Incremental(search) => {
                let (line, point) = (self.line.clone(), self.point);
                (search.prompt(), line, point, region)
            }
            Pending::Plain(search) => {
                let line = search.text();
                let end = line.len();
                (self.prompt.clone(), line, end, 0..0)
            }
            _ if self.count.is_some() => {
                let count = format!("(arg: {}) ", self.times());
                (count.into(), self.line.clone(), self.point, region)
            }
            _ => {
                let point = self.matching.unwrap_or(self.point);
                (self.full_prompt(), self.line.clone(), point, region)
            }
        }
    }

    /// The prompt with the string that shows the mode before its last line, and with a star for
    /// a command of the history that has changed.
    pub fn full_prompt(&self) -> Vec<u8> {
        let marks = self.settings.is(Switch::MarkModifiedLines);
        let changed: &[u8] = if marks && self.is_old && !self.changes.is_empty() {
            b"*"
        } else {
            b""
        };
        let mode = match self.mode {
            _ if !self.settings.is(Switch::ShowModeInPrompt) => &Vec::new(),
            Mode::Emacs => &self.settings.emacs_text,
            Mode::Insert => &self.settings.insert_text,
            Mode::Command => &self.settings.command_text,
        };
        let last = self.prompt.iter().rposition(|&b| b == b'\n');
        let start = last.map_or(0, |i| i + 1);
        [&self.prompt[..start], changed, mode, &self.prompt[start..]].concat()
    }

    /// The variables that a command of the shell has for the line. The places count characters.
    pub fn variables_of_line(&self) -> Vec<(&'static str, Vec<u8>)> {
        let count = |end: usize| {
            let text = &self.line[..end.min(self.line.len())];
            let count = self.charset().units(text).count();
            count.to_string().into_bytes()
        };
        let mut own = vec![
            ("READLINE_LINE", self.line.clone()),
            ("READLINE_POINT", count(self.point)),
            ("READLINE_MARK", count(self.mark)),
        ];
        let argument = self.count.map(|count| count.to_string().into());
        own.extend(argument.map(|count| ("READLINE_ARGUMENT", count)));
        own
    }

    /// Take the line and the places after the command, which can change them.
    pub fn take_back(&mut self, variable: impl Fn(&str) -> Option<Vec<u8>>) {
        let line = variable("READLINE_LINE").unwrap_or_default();
        let place = |name: &str| {
            let text = variable(name).and_then(|text| String::from_utf8(text).ok());
            let count: usize = text.and_then(|text| text.parse().ok()).unwrap_or(0);
            let units = self.charset().units(&line).take(count);
            units.map(|unit| unit.width()).sum()
        };
        let places = (place("READLINE_POINT"), place("READLINE_MARK"));
        if line != self.line {
            let end = self.line.len();
            self.replace(0..end, &line);
        }
        (self.point, self.mark) = places;
        self.clear_count();
        self.last = None;
    }

    fn charset(&self) -> Charset {
        match self.bytewise {
            true => Charset::Bytes,
            false => Charset::Utf8,
        }
    }

    /// The keys in the form of an init file.
    pub fn sequence(keys: &[u8]) -> String {
        keys::show(keys, true)
    }
}
