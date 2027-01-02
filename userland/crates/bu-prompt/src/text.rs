//! The commands that move in the line and change it.
use crate::{
    complete::Kind,
    editor::{
        Alert, Ask, Change, Done, Editor, Expansion, Fine, Host, Pending, Region, Step, MOST_KILLS,
    },
    expansion,
    functions::Function::{self, *},
    history::History,
    keymap::{Binding, Mode},
};
use bu_locale::Class;
use std::ops::Range;

/// The argument of an older command that `yank-last-arg` put in the line.
#[derive(Clone, Debug)]
pub struct Argument {
    /// The place in the history.
    place: usize,
    /// Which word of the command, if the user said.
    word: Option<i64>,
    back: bool,
    range: Range<usize>,
}

fn is_word(c: char) -> bool {
    Class::Alnum.matches(c)
}

/// Which characters belong to a word.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Words {
    /// Letters and digits.
    Plain,
    /// Everything but blanks.
    Unix,
    /// Everything but blanks and slashes.
    Files,
}

impl Words {
    pub(crate) fn has(self, c: char) -> bool {
        match self {
            Self::Plain => is_word(c),
            Self::Unix => !matches!(c, ' ' | '\t' | '\n'),
            Self::Files => !matches!(c, ' ' | '\t' | '\n' | '/'),
        }
    }
}

impl Editor {
    /// Run a command. `keys` are those that had it.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn run(
        &mut self,
        function: Function,
        keys: &[u8],
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        let count = self.times();
        let end = self.line.len();
        let key = keys.last().copied().unwrap_or(0);
        match function {
            // Moving.
            BeginningOfLine => self.move_to(0),
            EndOfLine => self.move_to(end),
            ForwardChar => self.moved(count),
            BackwardChar => self.moved(-count),
            ForwardByte => self.move_bytes(count),
            BackwardByte => self.move_bytes(-count),
            ForwardWord => self.move_words(count, Words::Plain),
            BackwardWord => self.move_words(-count, Words::Plain),
            ShellForwardWord => self.move_shell_words(count),
            ShellBackwardWord => self.move_shell_words(-count),
            PreviousScreenLine => self.move_rows(-count),
            NextScreenLine => self.move_rows(count),
            ClearScreen if self.count.is_some() => Ask(Step::Redraw),
            ClearScreen => Ask(Step::Clear(false)),
            ClearDisplay => Ask(Step::Clear(true)),
            RedrawCurrentLine => Ask(Step::Redraw),
            CharacterSearch | CharacterSearchBackward => {
                let back = function == CharacterSearchBackward;
                self.pending = Pending::Find { back };
                Fine
            }
            SetMark => {
                let place = usize::try_from(count).ok().filter(|_| self.count.is_some());
                self.mark = place.unwrap_or(self.point).min(end);
                Fine
            }
            ExchangePointAndMark => {
                if self.mark > end {
                    return Alert;
                }
                std::mem::swap(&mut self.point, &mut self.mark);
                let other = match self.mark {
                    mark if mark == self.point => end,
                    mark => mark,
                };
                self.region = Region(self.point.min(other)..self.point.max(other));
                Fine
            }

            // The end of the line, and the history.
            AcceptLine => self.accept(history),
            OperateAndGetNext => {
                let next = self.place + usize::from(!self.is_loose);
                let next = (self.place < history.len()).then_some(next);
                let done = self.accept(history);
                // The line that runs pushes the oldest one out of a history
                // that is full.
                let full = history.limit() == Some(history.len());
                self.next = next.map(|next| next - usize::from(full && next > 0));
                done
            }
            PreviousHistory => self.move_history(-count, history),
            NextHistory => self.move_history(count, history),
            BeginningOfHistory | EndOfHistory => {
                let begins = function == BeginningOfHistory;
                let place = if begins { 0 } else { history.len() };
                if begins && !history.has_begun() {
                    return Fine;
                }
                if self.place == place {
                    return Alert;
                }
                self.switch(place, history);
                if self.mode == Mode::Command {
                    self.point = 0;
                }
                Fine
            }
            FetchHistory => {
                let wanted = match self.count {
                    Some(count) => count - history.base() as i64,
                    None => 0,
                };
                let back = wanted - self.place as i64;
                if wanted < 0 || back > 0 {
                    return Alert;
                }
                self.move_history(back, history)
            }
            ReverseSearchHistory => self.begin_incremental(true),
            ForwardSearchHistory => self.begin_incremental(false),
            NonIncrementalReverseSearchHistory => self.begin_plain(true, b':'),
            NonIncrementalForwardSearchHistory => self.begin_plain(false, b':'),
            NonIncrementalReverseSearchHistoryAgain => self.search_again(true, history),
            NonIncrementalForwardSearchHistoryAgain => self.search_again(false, history),
            HistorySearchBackward => self.search_prefix(-count, false, history),
            HistorySearchForward => self.search_prefix(count, false, history),
            HistorySubstringSearchBackward => self.search_prefix(-count, true, history),
            HistorySubstringSearchForward => self.search_prefix(count, true, history),
            YankNthArg => self.yank_argument(history),
            InsertLastArgument => self.yank_last(function, history),

            // Text.
            DeleteChar | DeleteCharOrList => {
                let list = function == DeleteCharOrList && self.point == end;
                if list && end > 0 {
                    return self.complete(PossibleCompletions, Kind::Any, host);
                }
                // The key that ends the input does so only as the first one, and
                // not after a count.
                if end == 0 && keys == [4] && self.count.is_none() {
                    return Ask(Step::End);
                }
                self.delete_characters(count)
            }
            // Replace mode brings back what it wrote over.
            BackwardDeleteChar if self.overwrites && self.mode == Mode::Insert => {
                for _ in 0..count.max(0) {
                    if self.vi.replaced == 0 {
                        return Alert;
                    }
                    self.vi.replaced -= 1;
                    let place = self.point - self.before(self.point);
                    self.undo_one();
                    self.point = place;
                }
                Fine
            }
            BackwardDeleteChar => self.delete_characters(-count),
            ForwardBackwardDeleteChar if self.point == end => self.delete_characters(-count),
            ForwardBackwardDeleteChar => self.delete_characters(count),
            QuotedInsert => {
                self.pending = Pending::Quoted;
                Fine
            }
            TabInsert => self.insert_times(b"\t"),
            SelfInsert => self.self_insert(keys),
            BracketedPasteBegin => {
                self.pending = Pending::Paste(Vec::new());
                Fine
            }
            TransposeChars => self.transpose_characters(count),
            TransposeWords => self.transpose_words(count, |editor, count| {
                editor.move_words(count, Words::Plain);
            }),
            ShellTransposeWords => self.transpose_words(count, |editor, count| {
                editor.move_shell_words(count);
            }),
            UpcaseWord | DowncaseWord | CapitalizeWord => self.change_words(function, count),
            OverwriteMode => {
                self.overwrites = self.count.map_or(!self.overwrites, |count| count > 0);
                Fine
            }
            DeleteHorizontalSpace => {
                let blank = |b: &&u8| matches!(b, b' ' | b'\t');
                let before = self.line[..self.point].iter().rev().take_while(blank);
                let start = self.point - before.count();
                let after = self.line[self.point..].iter().take_while(blank).count();
                self.delete(start..self.point + after);
                self.point = start;
                Fine
            }

            // Killing and yanking.
            KillLine if count < 0 => self.kill_to(0),
            KillLine => self.kill_to(end),
            BackwardKillLine if count < 0 => self.kill_to(end),
            BackwardKillLine | UnixLineDiscard => {
                if self.point == 0 {
                    return Alert;
                }
                self.kill_to(0)
            }
            KillWholeLine => {
                self.point = end;
                self.kill_to(0)
            }
            KillWord => self.kill_moved(|editor| editor.move_words(count, Words::Plain)),
            BackwardKillWord => self.kill_moved(|editor| editor.move_words(-count, Words::Plain)),
            ShellKillWord => self.kill_moved(|editor| editor.move_shell_words(count)),
            ShellBackwardKillWord => self.kill_moved(|editor| editor.move_shell_words(-count)),
            UnixWordRubout | UnixFilenameRubout => {
                if self.point == 0 {
                    return Alert;
                }
                let words = if function == UnixWordRubout {
                    Words::Unix
                } else {
                    Words::Files
                };
                self.kill_moved(|editor| editor.move_words(-count.abs(), words))
            }
            KillRegion | CopyRegionAsKill => {
                let mark = self.mark.min(end);
                let range = self.point.min(mark)..self.point.max(mark);
                let text = self.line[range.clone()].to_vec();
                self.save_kill(text, self.point < mark);
                if function == KillRegion {
                    self.delete(range);
                }
                Fine
            }
            CopyForwardWord | CopyBackwardWord => {
                let start = self.point;
                let forward = (function == CopyForwardWord) == (count > 0);
                let count = count.abs();
                self.move_words(if forward { count } else { -count }, Words::Plain);
                let range = start.min(self.point)..start.max(self.point);
                let text = self.line[range].to_vec();
                self.save_kill(text, forward);
                self.point = start;
                Fine
            }
            Yank => {
                // After `yank-pop`, the text that it put is the next one again.
                let Some(text) = self.kills.get(self.kill).cloned() else {
                    return Alert;
                };
                self.put(&text);
                Fine
            }
            YankPop => {
                if !matches!(self.last, Some(Yank | YankPop)) || self.kills.is_empty() {
                    return Alert;
                }
                self.kill = self.kill.checked_sub(1).unwrap_or(self.kills.len() - 1);
                let text = self.kills[self.kill].clone();
                self.delete(self.yanked.clone());
                self.point = self.yanked.start;
                self.put(&text);
                Fine
            }

            // Counts and macros.
            DigitArgument => self.digit(key, true),
            UniversalArgument => self.universal(),
            StartKbdMacro => {
                if self.count.is_some() {
                    let text = self.recorded().unwrap_or_default().to_vec();
                    self.play(&text);
                }
                if self.record() {
                    Fine
                } else {
                    Alert
                }
            }
            EndKbdMacro => {
                if !self.stop_recording(keys.len()) {
                    return Alert;
                }
                let text = self.recorded().unwrap_or_default().to_vec();
                self.play(&text.repeat((count - 1).clamp(0, 1 << 10) as usize));
                Fine
            }
            CallLastKbdMacro => {
                if self.replay(count.clamp(0, 1 << 10) as usize) {
                    Fine
                } else {
                    Alert
                }
            }
            PrintLastKbdMacro => match self.recorded().map(crate::keys::show_macro) {
                Some(text) if !text.is_empty() => Ask(Step::Show([&text[..], b"\n"].concat())),
                _ => Alert,
            },

            // The rest.
            Abort => {
                self.drop_input();
                Alert
            }
            DoLowercaseVersion => {
                let mut lower = keys.to_vec();
                if let Some(last) = lower.last_mut() {
                    last.make_ascii_lowercase();
                }
                match self.map(self.mode).get(&lower).cloned() {
                    Some(Binding::Run(DoLowercaseVersion)) | None => Alert,
                    Some(Binding::Run(function)) => self.run(function, &lower, history, host),
                    Some(Binding::Macro(text)) => {
                        self.play(&text);
                        Fine
                    }
                    Some(Binding::Command(text)) => Ask(Step::Run(text)),
                }
            }
            Undo | ViUndo => {
                for _ in 0..count.max(0) {
                    if !self.undo_one() {
                        return Alert;
                    }
                }
                Fine
            }
            RevertLine => {
                if self.changes.is_empty() {
                    return Alert;
                }
                while self.undo_one() {}
                if self.mode == Mode::Command {
                    self.point = 0;
                }
                Fine
            }
            TildeExpand => self.expand_tilde(host),
            InsertComment => self.comment(history),
            EmacsEditingMode => {
                self.mode = Mode::Emacs;
                Fine
            }
            ViEditingMode => {
                self.mode = Mode::Insert;
                Fine
            }
            ReReadInitFile => Ask(Step::Init),
            DisplayShellVersion => Ask(Step::Show(host.version())),
            DumpFunctions => {
                let list = crate::init::functions(self, self.shown_target(), self.count.is_some());
                Ask(Step::Show(list))
            }
            DumpVariables => {
                let limit = history.limit().map_or(-1, |limit| limit as i64);
                let list = crate::init::variables(self, limit, self.count.is_some());
                Ask(Step::Show(list))
            }
            DumpMacros => {
                let list = crate::init::macros(self, self.shown_target(), self.count.is_some());
                Ask(Step::Show(list))
            }
            ShellExpandLine => self.expand_line(Expansion::Shell, history, host),
            HistoryExpandLine => self.expand_line(Expansion::History, history, host),
            AliasExpandLine => self.expand_line(Expansion::Alias, history, host),
            HistoryAndAliasExpandLine => self.expand_line(Expansion::Both, history, host),
            MagicSpace => {
                // It works on the text before the cursor.
                let after = self.line.split_off(self.point);
                let done = self.expand_line(Expansion::History, history, host);
                self.point = self.line.len();
                self.line.extend(after);
                self.insert_times(b" ");
                done
            }
            EditAndExecuteCommand => Ask(Step::Edit { vi: false }),
            ViEditAndExecuteCommand => Ask(Step::Edit { vi: true }),
            SpellCorrectWord => self.correct_word(host),
            GlobExpandWord | GlobListExpansions => self.expand_glob(function, host),
            GlobCompleteWord => self.complete(Complete, Kind::Glob, host),
            SkipCsiSequence | ArrowKeyPrefix | TtyStatus => {
                if function == TtyStatus {
                    return Alert;
                }
                Fine
            }

            // Completion.
            Complete | PossibleCompletions | InsertCompletions | MenuComplete
            | MenuCompleteBackward | OldMenuComplete => self.complete(function, Kind::Any, host),
            CompleteCommand => self.complete(Complete, Kind::Commands, host),
            CompleteFilename => self.complete(Complete, Kind::Files, host),
            CompleteHostname => self.complete(Complete, Kind::Hosts, host),
            CompleteUsername => self.complete(Complete, Kind::Users, host),
            CompleteVariable => self.complete(Complete, Kind::Variables, host),
            PossibleCommandCompletions => self.complete(PossibleCompletions, Kind::Commands, host),
            PossibleFilenameCompletions => self.complete(PossibleCompletions, Kind::Files, host),
            PossibleHostnameCompletions => self.complete(PossibleCompletions, Kind::Hosts, host),
            PossibleUsernameCompletions => self.complete(PossibleCompletions, Kind::Users, host),
            PossibleVariableCompletions => {
                self.complete(PossibleCompletions, Kind::Variables, host)
            }
            CompleteIntoBraces => self.complete_braces(host),
            DynamicCompleteHistory => self.complete_history(Complete, history),
            DabbrevExpand => self.complete_history(MenuComplete, history),
            _ => self.vi_command(function, key, history, host),
        }
    }

    pub(crate) fn move_to(&mut self, place: usize) -> Done {
        self.point = place;
        Fine
    }

    fn moved(&mut self, count: i64) -> Done {
        // The command mode of vi stops on the last character.
        if self.mode == Mode::Command && count > 0 && self.vi.operator.is_none() {
            for _ in 0..count {
                let next = self.point + self.after(self.point);
                if next >= self.line.len() {
                    return Alert;
                }
                self.point = next;
            }
            return Fine;
        }
        if self.advance(count) {
            Fine
        } else {
            Alert
        }
    }

    fn move_bytes(&mut self, count: i64) -> Done {
        let wanted = self.point as i64 + count;
        self.point = wanted.clamp(0, self.line.len() as i64) as usize;
        if wanted == self.point as i64 {
            Fine
        } else {
            Alert
        }
    }

    pub(crate) fn move_words(&mut self, count: i64, words: Words) -> Done {
        for _ in 0..count.unsigned_abs() {
            let old = self.point;
            if count > 0 {
                for inside in [false, true] {
                    while let Some(c) = self.char_at(self.point) {
                        if words.has(c) != inside {
                            break;
                        }
                        self.point += self.after(self.point);
                    }
                }
            } else {
                for inside in [false, true] {
                    while self.point > 0 {
                        let start = self.point - self.before(self.point);
                        if self.char_at(start).is_some_and(|c| words.has(c)) != inside {
                            break;
                        }
                        self.point = start;
                    }
                }
            }
            if self.point == old {
                break;
            }
        }
        Fine
    }

    fn move_shell_words(&mut self, count: i64) -> Done {
        for _ in 0..count.unsigned_abs() {
            let place = if count > 0 {
                expansion::word_after(&self.line, self.point)
            } else {
                expansion::word_before(&self.line, self.point)
            };
            if std::mem::replace(&mut self.point, place) == place {
                break;
            }
        }
        Fine
    }

    /// Go some rows of the screen up or down.
    fn move_rows(&mut self, count: i64) -> Done {
        let mut screen = crate::screen::Screen::default();
        screen.begin(crate::screen::Shape {
            rows: self.size.0,
            columns: self.size.1,
            bytewise: self.bytewise,
            ..Default::default()
        });
        let prompt = self.full_prompt();
        let last = prompt.iter().rposition(|&b| b == b'\n');
        let prompt = &prompt[last.map_or(0, |i| i + 1)..];
        let (row, column) = screen.locate(prompt, &self.line, self.point);
        let wanted = (row as i64 + count).max(0) as usize;
        let mut best = self.point;
        let mut at = 0;
        loop {
            let place = screen.locate(prompt, &self.line, at);
            if place.0 == wanted && (place.1 <= column || best == self.point) {
                best = at;
            }
            let step = self.after(at);
            if step == 0 || place.0 > wanted {
                break;
            }
            at += step;
        }
        self.point = best;
        Fine
    }

    /// Go to the next or the last place of a character.
    pub(crate) fn find(&mut self, text: &[u8], back: bool) -> Done {
        let count = self.times();
        let back = back != (count < 0);
        for _ in 0..count.unsigned_abs() {
            let found = if back {
                let before = &self.line[..self.point];
                before.windows(text.len()).rposition(|part| part == text)
            } else {
                let start = (self.point + self.after(self.point)).min(self.line.len());
                let after = &self.line[start..];
                let found = after.windows(text.len()).position(|part| part == text);
                found.map(|i| start + i)
            };
            match found {
                Some(place) => self.point = place,
                None => return Alert,
            }
        }
        Fine
    }

    // Changes.

    pub(crate) fn delete_characters(&mut self, count: i64) -> Done {
        let start = self.point;
        let whole = self.advance(count);
        let range = start.min(self.point)..start.max(self.point);
        if range.is_empty() {
            return Alert;
        }
        // A backspace in overwrite mode leaves blanks, except at the end.
        let blanks = self.overwrites && count < 0 && start < self.line.len();
        let characters = self.line[range.clone()].to_vec();
        if self.count.is_some() {
            self.save_kill(characters, count > 0);
        }
        let place = range.start;
        if blanks {
            let width = range.len();
            self.replace(range, &vec![b' '; width]);
        } else {
            self.delete(range);
        }
        self.point = place;
        if whole {
            Fine
        } else {
            Alert
        }
    }

    fn transpose_characters(&mut self, count: i64) -> Done {
        if self.point == 0 || self.line.len() < 2 || count == 0 {
            return if count == 0 { Fine } else { Alert };
        }
        let at_end = self.point == self.line.len();
        // With a negative count, only the last two of the line swap.
        if count < 0 && !at_end {
            return Fine;
        }
        let count = count.max(1);
        if at_end {
            self.point -= self.before(self.point);
            if self.point == 0 {
                self.point = self.line.len();
                return Alert;
            }
        }
        let start = self.point - self.before(self.point);
        let moved = self.line[start..self.point].to_vec();
        let old = self.point;
        self.remember(Change::Begin);
        self.point = old;
        self.advance(count);
        let to = self.point - moved.len();
        self.delete(start..old);
        self.point = to;
        self.insert_text(&moved);
        self.remember(Change::End);
        Fine
    }

    fn transpose_words(&mut self, count: i64, go: impl Fn(&mut Self, i64)) -> Done {
        if count == 0 {
            return Fine;
        }
        let start = self.point;
        go(self, count);
        let second_end = self.point;
        go(self, -1);
        let second = self.point;
        go(self, -count);
        let first = self.point;
        go(self, 1);
        let first_end = self.point;
        if first == second || second < first_end {
            self.point = start;
            return Alert;
        }
        let one = &self.line[first..first_end];
        let two = &self.line[second..second_end];
        let between = &self.line[first_end..second];
        let text = [two, between, one].concat();
        self.replace(first..second_end, &text);
        self.point = second_end;
        Fine
    }

    fn change_words(&mut self, function: Function, count: i64) -> Done {
        let start = self.point;
        self.move_words(count, Words::Plain);
        let end = self.point;
        let range = start.min(end)..start.max(end);
        let mut inside = false;
        let mut text = Vec::new();
        let mut at = range.start;
        while at < range.end {
            let c = self.char_at(at).unwrap_or(' ');
            let step = self.after(at).max(1);
            let up = match function {
                UpcaseWord => true,
                DowncaseWord => false,
                _ => !inside,
            };
            inside = is_word(c);
            let own = &self.line[at..at + step];
            text.extend(changed_case(c, own, up));
            at += step;
        }
        let place = range.start + text.len();
        self.replace(range, &text);
        // Backward, the cursor stays.
        self.point = if count < 0 { start } else { place };
        Fine
    }

    // Kills.

    /// Keep text that was killed. Kills in a row are one.
    pub(crate) fn save_kill(&mut self, text: Vec<u8>, forward: bool) {
        self.kills_now = true;
        if self.after_kill {
            if let Some(last) = self.kills.last_mut() {
                if forward {
                    last.extend(text);
                } else {
                    last.splice(..0, text);
                }
                return;
            }
        }
        self.kills.push(text);
        if self.kills.len() > MOST_KILLS {
            self.kills.remove(0);
        }
        self.kill = self.kills.len() - 1;
    }

    pub(crate) fn kill_to(&mut self, place: usize) -> Done {
        let forward = place > self.point;
        let range = self.point.min(place)..self.point.max(place);
        if range.is_empty() {
            self.mark = self.point;
            return Fine;
        }
        let start = range.start;
        let text = self.delete(range);
        self.point = start;
        self.mark = start;
        self.save_kill(text, forward);
        Fine
    }

    pub(crate) fn kill_moved(&mut self, go: impl FnOnce(&mut Self) -> Done) -> Done {
        let start = self.point;
        go(self);
        let end = std::mem::replace(&mut self.point, start);
        self.kill_to(end)
    }

    /// Put text in the line as a yank.
    pub(crate) fn put(&mut self, text: &[u8]) {
        let start = self.point;
        self.mark = start;
        self.insert_text(text);
        self.yanked = start..self.point;
        self.mark = start;
    }

    /// Put an argument of the last command.
    fn yank_argument(&mut self, history: &History) -> Done {
        let text = self
            .place
            .checked_sub(1)
            .and_then(|place| history.text(place));
        let words = text
            .map(|line| expansion::words(line, history.comment))
            .unwrap_or_default();
        let last = words.len() as i64 - 1;
        // Those that count from the end start with the word before the last.
        let index = match self.times() {
            count if count < 0 => last + count,
            count => count,
        };
        let word = usize::try_from(index).ok().and_then(|i| words.get(i));
        let Some(word) = word.cloned() else {
            return Alert;
        };
        self.yank_word(&word);
        Fine
    }

    fn yank_word(&mut self, word: &[u8]) {
        if self.mode == Mode::Command {
            self.vi_append();
            self.insert_text(b" ");
        }
        let start = self.point;
        // What is typed after it is a change of its own.
        self.remember(Change::Begin);
        self.insert_text(word);
        self.remember(Change::End);
        self.yanked = start..self.point;
        self.mark = start;
    }

    /// Put the last argument of the last command, or in a row, that of the
    /// one before it.
    fn yank_last(&mut self, function: Function, history: &History) -> Done {
        let again = self.last == Some(InsertLastArgument);
        let _ = function;
        let mut argument = match self.argument.take().filter(|_| again) {
            Some(mut argument) => {
                if self.times() < 0 {
                    argument.back = !argument.back;
                }
                if !argument.back && argument.place + 1 >= history.len() {
                    self.argument = Some(argument);
                    return Fine;
                }
                // It takes the place of the last one as if that had not been there.
                if !argument.range.is_empty() {
                    self.undo_one();
                }
                self.point = argument.range.start;
                argument
            }
            None => Argument {
                place: self.place,
                word: self.count,
                back: true,
                range: self.point..self.point,
            },
        };
        let next = if argument.back {
            argument.place.checked_sub(1)
        } else {
            Some(argument.place + 1).filter(|&place| place < history.len())
        };
        let Some(place) = next else {
            argument.range = self.point..self.point;
            self.argument = Some(argument);
            return Alert;
        };
        argument.place = place;
        let words = history
            .text(place)
            .map(|line| expansion::words(line, history.comment))
            .unwrap_or_default();
        let last = words.len() as i64 - 1;
        let index = match argument.word {
            None => last,
            Some(count) if count < 0 => last + count,
            Some(count) => count,
        };
        let word = usize::try_from(index)
            .ok()
            .and_then(|i| words.get(i))
            .cloned();
        let start = self.point;
        let found = word.is_some();
        if let Some(word) = word.filter(|word| !word.is_empty()) {
            // What is typed after it is a change of its own.
            self.remember(Change::Begin);
            self.insert_text(&word);
            self.remember(Change::End);
        }
        argument.range = start..self.point;
        self.mark = start;
        self.argument = Some(argument);
        if found {
            Fine
        } else {
            Alert
        }
    }

    // Expansions.

    fn expand_tilde(&mut self, host: &mut dyn Host) -> Done {
        let end = self.point;
        let blank = |&b: &u8| matches!(b, b' ' | b'\t' | b'\n');
        let start = self.line[..end]
            .iter()
            .rposition(blank)
            .map_or(0, |i| i + 1);
        let after = self.line[end..].iter().position(blank);
        let end = after.map_or(self.line.len(), |i| end + i);
        let word = &self.line[start..end];
        let Some(rest) = word.strip_prefix(b"~") else {
            return Fine;
        };
        let slash = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let (user, path) = rest.split_at(slash);
        let Some(home) = host.home(user) else {
            return Fine;
        };
        // Nothing in the name of the directory is a command.
        let text = [&host.quote(&home, None, true)[..], path].concat();
        self.replace(start..end, &text);
        Fine
    }

    fn expand_line(&mut self, how: Expansion, history: &History, host: &mut dyn Host) -> Done {
        match host.expand(&self.line, how, history) {
            Ok(None) => Fine,
            Ok(Some(text)) => {
                let (place, end) = (self.point, self.line.len());
                if text != self.line {
                    self.replace(0..end, &text);
                }
                // The cursor stays at the end, or goes to the end of the word where it was.
                self.point = self.line.len();
                if place < end.min(self.line.len()) {
                    self.point = place;
                    while !self.bytewise && self.line[self.point] & 0xc0 == 0x80 {
                        self.point -= 1;
                    }
                    while self
                        .char_at(self.point)
                        .is_some_and(|c| Words::Plain.has(c))
                    {
                        self.point += self.after(self.point);
                    }
                }
                Fine
            }
            Err(message) => {
                self.news.extend(message);
                Fine
            }
        }
    }

    fn correct_word(&mut self, host: &mut dyn Host) -> Done {
        let end = expansion::word_after(&self.line, self.point);
        let start = expansion::word_before(&self.line, end);
        if let Some(text) = host.corrected(&self.line[start..end]) {
            self.replace(start..end, &text);
        }
        Fine
    }

    fn expand_glob(&mut self, function: Function, host: &mut dyn Host) -> Done {
        let blank = |&b: &u8| matches!(b, b' ' | b'\t' | b'\n');
        let end = self.point;
        let start = self.line[..end]
            .iter()
            .rposition(blank)
            .map_or(0, |i| i + 1);
        let mut pattern = self.line[start..end].to_vec();
        let magic = pattern.iter().any(|b| b"*?[".contains(b));
        if self.count.is_some() {
            pattern.push(b'*');
        } else if !magic && !pattern.is_empty() {
            return Alert;
        }
        // Nothing stands for itself.
        let found = match &pattern[..] {
            [] => vec![Vec::new()],
            _ => host.glob(&pattern),
        };
        if found.is_empty() {
            return Alert;
        }
        if function == GlobListExpansions {
            return self.list(&crate::complete::Matches::plain(found), host);
        }
        let mut text = Vec::new();
        for name in &found {
            text.extend((!name.is_empty()).then(|| host.quote(name, None, true)).into_iter().flatten());
            text.push(b' ');
        }
        self.replace(start..end, &text);
        Fine
    }

    /// Make the line a comment, or with a count, make one of it again.
    fn comment(&mut self, history: &mut History) -> Done {
        let mark = self.settings.comment.clone();
        let has = self.line.starts_with(&mark);
        if self.count.is_some() && has {
            self.delete(0..mark.len());
        } else {
            self.point = 0;
            self.insert_text(&mark);
        }
        self.accept(history)
    }

    fn shown_target(&self) -> crate::init::Target {
        crate::init::Target {
            mode: self.mode,
            start: b"",
        }
    }
}

/// A character in the other case, or its own bytes.
pub(crate) fn changed_case(c: char, own: &[u8], up: bool) -> Vec<u8> {
    let base = c.len_utf8();
    if c == char::REPLACEMENT_CHARACTER || base > own.len() {
        return own.to_vec();
    }
    let mut all: Box<dyn Iterator<Item = char>> = if up {
        Box::new(c.to_uppercase())
    } else {
        Box::new(c.to_lowercase())
    };
    match (all.next(), all.next()) {
        (Some(new), None) => {
            let mut text = new.to_string().into_bytes();
            text.extend(&own[base..]);
            text
        }
        _ => own.to_vec(),
    }
}
