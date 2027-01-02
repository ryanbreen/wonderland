//! Folds: which lines make them, the commands and the functions that work with them, and the
//! lines that commands reach through them. Vim's reference manual, fold.txt. One place keeps
//! those of a window, buffer/folds.rs, and all that draws, moves, or counts asks here.
use super::{
    buffer::{
        folds::{at, Closed, Fold, Folds, Level, Said, State, Turn, DEEPEST},
        Text,
    },
    columns::Columns,
    locks::Lock,
    value::Value,
    Editor, Input, Result,
};
use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    ops::Range,
};

pub(crate) const NO_FOLD: &str = "E490: No fold found";
const NOT_MADE: &str = "E350: Cannot create fold with current 'foldmethod'";
const NOT_DELETED: &str = "E351: Cannot delete fold with current 'foldmethod'";
const TOO_DEEP: &str = "Too many folds in each other";
const NOT_ERASED: &str = "E352: Cannot erase folds with current 'foldmethod'";

/// What folds are made with.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Made {
    /// The settings that were looked at last.
    version: u64,
    how: How,
}
impl Made {
    pub fn is_manual(&self) -> bool {
        self.how == How::Manual
    }
    /// Whether the folds are blocks that something ends.
    pub fn ends_blocks(&self) -> bool {
        matches!(&self.how, How::Syntax { name, .. } if name != "dosini")
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
enum How {
    #[default]
    Manual,
    Indent {
        width: usize,
        most: usize,
        ignored: Vec<u8>,
        tabstop: crate::Stops,
    },
    Marker {
        start: Vec<u8>,
        end: Vec<u8>,
    },
    Value(Vec<u8>),
    /// The lines that are the same in all of the texts that are compared: the number of the
    /// comparison, and how many lines around a change stay out.
    Common {
        version: usize,
        context: usize,
    },
    Syntax {
        name: String,
        /// Which rules of the user's own there are.
        rules: u64,
        most: usize,
        columns: usize,
    },
}

/// The start and the end marker of foldmarker, if it has both.
pub(crate) fn markers(value: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = value.iter().position(|&b| b == b',')?;
    let (start, end) = (&value[..at], &value[at + 1..]);
    (!start.is_empty() && !end.is_empty()).then_some((start, end))
}

/// The commands that make some folds, those inside of others first.
fn made(list: &[Fold], above: usize, script: &mut Vec<u8>) {
    for fold in list {
        let top = above + fold.top;
        made(&fold.inner, top, script);
        let rows = (top + 1, top + fold.len);
        script.extend(format!("silent! {},{}fold\n", rows.0, rows.1).bytes());
    }
}
/// Whether the user opened or closed a fold, or one in it.
fn is_turned(fold: &Fold) -> bool {
    fold.state != State::ByLevel || fold.inner.iter().any(is_turned)
}
/// The commands that open and close some folds, where `least` more levels are open by the option
/// foldlevel. With `all` those that have no state of their own are turned too, because the
/// commands that made them left them closed.
fn turned(list: &[Fold], above: usize, all: bool, least: usize, script: &mut Vec<u8>) {
    for fold in list.iter().filter(|fold| all || is_turned(fold)) {
        let top = above + fold.top;
        let open = fold.state == State::Open || fold.state == State::ByLevel && least > 0;
        // What is inside can only be reached while this one is open.
        let inner = all || fold.inner.iter().any(is_turned);
        if open || inner && !fold.inner.is_empty() {
            if all || fold.state != State::ByLevel || !open {
                script.extend(format!("silent! {}foldopen\n", top + 1).bytes());
            }
            turned(&fold.inner, top, all, least.saturating_sub(1), script);
            if !open {
                // A line that is in no other fold, so that this one closes.
                let mut free = 0;
                for inner in &fold.inner {
                    if inner.top > free {
                        break;
                    }
                    free = inner.end();
                }
                let row = top + free.min(fold.len.saturating_sub(1)) + 1;
                script.extend(format!("silent! {row}foldclose\n").bytes());
            }
        } else if fold.state == State::Closed && !all {
            script.extend(format!("silent! {}foldclose\n", top + 1).bytes());
        }
    }
}

/// What the value of foldexpr says about a line.
fn said(value: &Value) -> Said {
    let text = match value {
        Value::Number(n) if *n < 0 => return Said::Either,
        Value::Number(n) => return Said::Level(capped(*n)),
        value => value.text().unwrap_or_default(),
    };
    let number = |text: &[u8]| capped(super::value::number_of(text));
    match text.first() {
        Some(b'=') => Said::More(0),
        Some(b'a') => Said::More(number(&text[1..])),
        Some(b's') => Said::Less(number(&text[1..])),
        Some(b'>') => Said::Start(number(&text[1..])),
        Some(b'<') => Said::End(number(&text[1..])),
        Some(b'-') => Said::Either,
        _ => Said::Level(number(&text)),
    }
}
fn capped(n: i64) -> u8 {
    n.clamp(0, DEEPEST as i64) as u8
}

/// What the markers of a line do where some folds are open before it: how many it is in, the
/// first that starts in it, and how many go on after it. All of this is measured.
fn marked(line: &[u8], (start, end): (&[u8], &[u8]), before: u8) -> Level {
    let deepest = DEEPEST as i32;
    let (mut level, mut next) = (i32::from(before), i32::from(before));
    // How many folds start in the line.
    let mut new = 0;
    let mut at = 0;
    while at < line.len() {
        let (word, opens) = if line[at..].starts_with(start) {
            (start, true)
        } else if line[at..].starts_with(end) {
            (end, false)
        } else {
            at += 1;
            continue;
        };
        at += word.len();
        let digits = line[at..].iter().take_while(|b| b.is_ascii_digit()).count();
        let number = i32::from(capped(super::value::number_of(&line[at..at + digits])));
        match (opens, digits > 0) {
            (_, true) if number == 0 => {}
            (true, true) => {
                new = (number - i32::from(before)).max(1);
                (level, next) = (number, number);
            }
            (true, false) => {
                (level, next) = ((level + 1).min(deepest), (next + 1).min(deepest));
                new += 1;
            }
            (false, true) => (level, next) = (number, (number - 1).min(before.into())),
            (false, false) => next -= 1,
        }
    }
    let count = |n: i32| n.clamp(0, deepest) as u8;
    Level {
        said: Said::Marked,
        level: count(level),
        joined: count(level - new),
        next: count(next),
    }
}

impl Folds {
    /// Find out how many folds the lines are in, from the first row on that has another text, as
    /// far as that changes something, or not past the end of the rows. Returns whether one is in
    /// others than before.
    fn settle(
        &mut self,
        rows: &Range<usize>,
        only: bool,
        line: &dyn Fn(usize, u8) -> Level,
    ) -> bool {
        let mut row = rows.start.min(self.levels.len());
        while row > 0 && self.levels[row - 1].said == Said::Either {
            row -= 1;
        }
        let end = if only { rows.end } else { self.levels.len() };
        let mut changed = false;
        while row < end {
            let old = self.levels[row];
            let above = row
                .checked_sub(1)
                .map_or(Level::default(), |row| self.levels[row]);
            let before = above.next;
            let ended = matches!(above.said, Said::End(_) | Said::Less(_));
            let mut new = Level {
                said: old.said,
                level: before,
                joined: before,
                next: before,
            };
            let mut count = 1;
            match old.said {
                Said::Unknown => {}
                Said::Level(n) => (new.level, new.next) = (n, n),
                Said::Start(n) => {
                    (new.level, new.next, new.joined) = (n, n, n.saturating_sub(1));
                }
                Said::End(n) => new.next = before.min(n.saturating_sub(1)),
                Said::More(n) => {
                    new.level = (before + n).min(DEEPEST as u8);
                    new.next = new.level;
                }
                Said::Less(n) => new.next = before.saturating_sub(n),
                Said::Marked | Said::Blocks(_) => new = line(row, before),
                Said::Either => {
                    let rest = &self.levels[row..];
                    count = rest.iter().take_while(|l| l.said == Said::Either).count();
                    new.level = match rest.get(count).map(|level| level.said) {
                        _ if ended => 0,
                        None if matches!(self.made.how, How::Value(_)) => before,
                        None => 0,
                        Some(Said::Level(n)) => before.min(n),
                        Some(Said::Start(1)) => {
                            // Measured: each of them is a fold of its own.
                            new.joined = 0;
                            before.min(1)
                        }
                        Some(Said::Start(n)) => before.min(n.saturating_sub(1)),
                        Some(_) => before,
                    };
                    new.next = if ended { before } else { new.level };
                }
            }
            // Measured: with markers, a fold that ends in the line above can go on.
            let open = match old.said {
                Said::Marked | Said::Blocks(_) => above.level,
                _ => before,
            };
            new.joined = new.joined.min(open).min(above.level).min(new.level);
            let same = self.levels[row] == new;
            changed |= !same;
            self.levels[row] = new;
            for at in row + 1..row + count {
                let next = Level {
                    joined: if new.joined == 0 { 0 } else { new.level },
                    ..new
                };
                changed |= self.levels[at] != next;
                self.levels[at] = next;
            }
            row += count;
            // The one after the rows is looked at too: it can have been right for others.
            if row > rows.end && same && count == 1 {
                break;
            }
        }
        changed
    }
    /// The same for one row, while the ones after it have not been read. Of rows that are as the
    /// ones around them, only the one that ends them tells what they are, so that each of them is
    /// looked at twice at most.
    fn settle_one(&mut self, row: usize) -> bool {
        let old = self.levels[row];
        if old.said != Said::Either {
            return self.settle(&(row..row + 1), true, &|_, _| Level::default());
        }
        let before = row.checked_sub(1).map_or(0, |row| self.levels[row].next);
        let new = Level {
            said: Said::Either,
            level: before,
            joined: before,
            next: before,
        };
        self.levels[row] = new;
        new != old
    }
}

impl Editor {
    fn how(&self) -> How {
        match self.value("foldmethod") {
            b"indent" => How::Indent {
                width: self.shift_width(),
                most: self.num("foldnestmax").min(DEEPEST),
                ignored: self.value("foldignore").to_vec(),
                tabstop: self.stops(),
            },
            b"marker" => {
                let (start, end) = markers(self.value("foldmarker")).unwrap_or((b"{{{", b"}}}"));
                How::Marker {
                    start: start.to_vec(),
                    end: end.to_vec(),
                }
            }
            b"diff" => How::Common {
                version: self.compared_version(),
                context: self.comparing().context,
            },
            b"expr" => How::Value(self.value("foldexpr").to_vec()),
            b"syntax" => How::Syntax {
                name: self.language().unwrap_or_default().to_owned(),
                rules: self.buffer.rules.as_ref().map_or(0, |rules| rules.version),
                most: self.num("foldnestmax").min(DEEPEST),
                columns: self.num("synmaxcol"),
            },
            _ => How::Manual,
        }
    }
    /// The folds of this window, if there are any.
    fn folds(&self) -> Option<&Folds> {
        let all = &self.buffer.lines.folds;
        all.iter().find(|folds| folds.window == self.window_id)
    }
    /// The same, to change them.
    fn folds_mut(&mut self) -> &mut Folds {
        self.folds_changed += 1;
        self.folds_here()
    }
    /// The same, where that is not known yet.
    fn folds_here(&mut self) -> &mut Folds {
        let window = self.window_id;
        let all = &mut self.buffer.lines.folds;
        let at = all.iter().position(|folds| folds.window == window);
        let at = at.unwrap_or_else(|| {
            all.push(Folds {
                window,
                ..Folds::default()
            });
            all.len() - 1
        });
        &mut all[at]
    }
    /// Only some windows are left, and the folds of the others go, but for the last ones of
    /// the text: the next window that shows it starts with them.
    pub fn keep_folds(&mut self, windows: impl Fn(usize) -> bool) {
        let all = &mut self.buffer.lines.folds;
        let mut left = all.len();
        all.retain(|folds| {
            let stays = left == 1 || windows(folds.window);
            left -= usize::from(!stays);
            stays
        });
    }
    /// A window is split: the new one has the same folds.
    pub fn share_folds(&mut self, window: usize) {
        self.take_folds(self.window_id, window);
    }
    /// The window shows another text now: it starts with the folds of the one that had that text
    /// last.
    pub fn enter_folds(&mut self) {
        if let Some(folds) = self.buffer.lines.folds.last() {
            self.take_folds(folds.window, self.window_id);
        }
    }
    fn take_folds(&mut self, from: usize, to: usize) {
        let all = &mut self.buffer.lines.folds;
        if all.iter().any(|folds| folds.window == to) {
            return;
        }
        if let Some(folds) = all.iter().find(|folds| folds.window == from) {
            let mut folds = folds.clone();
            folds.window = to;
            all.push(folds);
        }
    }
    /// Read the lines again that changed, if they make the folds. Each key and each command asks
    /// for this.
    pub fn update_folds(&mut self) {
        if self.folding.is_some() {
            return;
        }
        let version = self.options_version();
        match self.folds() {
            Some(folds)
                if folds.stale.is_none()
                    && folds.made.version == version
                    && !matches!(&folds.made.how, How::Common { version, .. }
                        if *version != self.compared_version()) =>
            {
                return
            }
            None if self.buffer.lines.folds.is_empty() => {
                if self.folds_by_hand == Some(version) {
                    return;
                }
                if self.value("foldmethod") == b"manual" {
                    self.folds_by_hand = Some(version);
                    return;
                }
            }
            _ => {}
        }
        let how = self.how();
        let least = self.num("foldlevel");
        let count = self.buffer.lines.len();
        let folds = self.folds_here();
        folds.least = least;
        folds.made.version = version;
        let mut again = false;
        if folds.made.how != how || how != How::Manual && folds.levels.len() != count {
            let kind = std::mem::discriminant(&how) != std::mem::discriminant(&folds.made.how);
            folds.made.how = how.clone();
            folds.levels.clear();
            folds.stale = None;
            if how != How::Manual {
                // None of the folds that there are is one of these lines, whatever they say.
                again = true;
                if kind {
                    folds.all.clear();
                }
                folds.levels.resize(count, Level::default());
                folds.stale = Some(0..count);
            }
        }
        let Some(rows) = folds.stale.take() else {
            return;
        };
        again |= std::mem::take(&mut folds.moved);
        // With `:syntax foldlevel minimum`, a line goes by the next one too.
        let rules = self.buffer.rules.as_ref();
        let more = rules.is_some_and(|rules| rules.minimum && matches!(how, How::Syntax { .. }));
        let start = rows.start.min(count).saturating_sub(more.into());
        let rows = start..rows.end.min(count);
        let changed = self.read_folds(&how, rows) || again;
        let folds = self.folds_here();
        if changed {
            folds.rebuild();
            self.folds_changed += usize::from(changed);
        }
    }
    fn read_folds(&mut self, how: &How, rows: Range<usize>) -> bool {
        let count = self.buffer.lines.len();
        let mut rows = rows;
        if let How::Value(expression) = how {
            // Measured: the line before a change and the one after it are asked about too.
            rows = rows.start.saturating_sub(1)..(rows.end + 1).min(count);
            let mut changed = false;
            let boxed = self.has_boxed("foldexpr");
            self.quietly(|editor| {
                for row in rows.clone() {
                    if editor.checkpoint().is_err() {
                        break;
                    }
                    editor.folding = Some(rows.start..row);
                    editor.buffer.dot = row + 1;
                    let line = Value::Number(row as i64 + 1);
                    editor.own_variables.insert(b"lnum".to_vec(), line);
                    let value = editor.run_stored(boxed, |editor| {
                        editor.whole_value(expression, &mut std::io::sink())
                    });
                    let folds = editor.folds_here();
                    folds.levels[row].said = value.map_or(Said::Level(0), |value| said(&value));
                    // The next ones can ask for the level of this one.
                    changed |= folds.settle_one(row);
                }
            });
            self.own_variables.remove(&b"lnum"[..]);
            self.folding = None;
            return changed
                | self
                    .folds_here()
                    .settle(&rows, false, &|_, _| Level::default());
        }
        if let How::Common { context, .. } = how {
            for row in rows.clone() {
                let level = u8::from(self.is_common(row + 1, *context));
                self.folds_here().levels[row].said = Said::Level(level);
            }
            return self
                .folds_here()
                .settle(&rows, false, &|_, _| Level::default());
        }
        let window = self.window_id;
        let mut folds = std::mem::replace(
            self.folds_here(),
            Folds {
                window,
                ..Folds::default()
            },
        );
        let lines = &self.buffer.lines;
        for (level, line) in folds.levels[rows.clone()]
            .iter_mut()
            .zip(lines.range(rows.clone()))
        {
            let line: &[u8] = &line.text;
            level.said = match how {
                How::Indent {
                    width,
                    most,
                    ignored,
                    tabstop,
                } => {
                    let blanks = line
                        .iter()
                        .take_while(|b| matches!(b, b' ' | b'\t'))
                        .count();
                    match line.get(blanks) {
                        Some(b) if !ignored.contains(b) => {
                            let columns = Columns {
                                tabstop: *tabstop,
                                list: false,
                            };
                            let level = columns.width(&line[..blanks]) / width;
                            Said::Level(level.min(*most) as u8)
                        }
                        _ => Said::Either,
                    }
                }
                How::Syntax { .. } => Said::Blocks(u64::MAX),
                _ => Said::Marked,
            };
        }
        let none: (&[u8], &[u8]) = (b"", b"");
        let words = match how {
            How::Marker { start, end } => (&start[..], &end[..]),
            _ => none,
        };
        let changed = folds.settle(&rows, false, &|row, before| {
            let How::Syntax {
                name,
                most,
                columns,
                ..
            } = how
            else {
                return marked(&lines[row].text, words, before);
            };
            let depth = self.buffer.blocks(name, row, *columns, before);
            let most = *most as u8;
            Level {
                said: Said::Blocks(depth.mode),
                level: depth.level.min(most),
                joined: depth.joined.min(most),
                next: depth.next,
            }
        });
        let window = self.window_id;
        let all = &mut self.buffer.lines.folds;
        if let Some(place) = all.iter_mut().find(|folds| folds.window == window) {
            *place = folds;
        }
        changed
    }

    /// Run something whose value the screen needs, and leave all as it was.
    pub(crate) fn quietly<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        // Nothing of what the expressions do shows, but for the variables that they set.
        let place = (self.buffer.dot, self.cursor, self.went, self.view);
        let state = (self.typed, self.moved, self.jumped, self.loaded);
        let (starts, note) = (self.starts, std::mem::take(&mut self.note));
        let (redrawn, asker) = (self.redrawn, self.asker.take());
        let coming = self.coming.take();
        let keys = self.keys_to_type.len();
        // Commands that copy or search set these.
        let marks = b"[]'".map(|key| (key, self.buffer.mark_of(key)));
        let span = self.buffer.spanned();
        let result = self.locked(Lock::Drawing, run);
        self.keys_to_type.truncate(keys);
        for (key, mark) in marks {
            self.buffer.put_mark(key, mark);
        }
        self.buffer.work_again(span);
        (self.redrawn, self.asker, self.coming) = (redrawn, asker, coming);
        (self.starts, self.note) = (starts, note);
        (self.typed, self.moved, self.jumped, self.loaded) = state;
        (self.buffer.dot, self.cursor, self.went, self.view) = place;
        result
    }

    /// Whether some lines can be hidden now.
    pub fn has_folds(&self) -> bool {
        self.folds().is_some_and(|folds| !folds.is_empty()) && self.closes()
    }
    /// Whether folds close. Measured: none does while a substitution asks.
    fn closes(&self) -> bool {
        self.flag("foldenable") && self.question().is_none()
    }
    /// A number that is another one when folds may have changed.
    pub fn folds_version(&self) -> usize {
        self.folds_changed * 2 + usize::from(self.has_folds())
    }
    /// Whether some rows are too few on the screen to be hidden.
    fn is_small(&self, rows: Range<usize>) -> bool {
        let least = self.num("foldminlines");
        if rows.len() > least {
            return false;
        }
        let width = self.text_width.unwrap_or(80).max(1);
        let columns = Columns {
            tabstop: self.stops(),
            list: false,
        };
        // Measured: also with nowrap.
        let tall = |row: usize| {
            let line = self.buffer.line(row + 1).unwrap_or_default();
            match line.len() * columns.tabstop.widest() > width {
                true => columns.width(line).max(1).div_ceil(width),
                false => 1,
            }
        };
        rows.map(tall).sum::<usize>() <= least
    }
    fn closed(&self, row: usize) -> Option<Closed> {
        match self.closes() {
            true => self.shut(row),
            false => None,
        }
    }
    /// The same, but also without foldenable, when it is closed only for zj, zk, [z, and ]z.
    fn shut(&self, row: usize) -> Option<Closed> {
        let folds = self.folds().filter(|folds| !folds.is_empty())?;
        folds.closed(row.checked_sub(1)?, &|rows| self.is_small(rows))
    }
    /// The lines of the closed fold that hides one, from its first to its last.
    pub fn closed_fold(&self, row: usize) -> Option<(usize, usize)> {
        let (first, last) = self.closed(row)?.rows;
        Some((first + 1, last + 1))
    }
    /// The first line of the closed fold that hides one, or the line itself.
    pub fn fold_start(&self, row: usize) -> usize {
        self.closed_fold(row).map_or(row, |(first, _)| first)
    }
    /// And the last one.
    pub fn fold_end(&self, row: usize) -> usize {
        self.closed_fold(row).map_or(row, |(_, last)| last)
    }
    /// The first line so many rows down from one, where a closed fold is one row. It can be past
    /// the end.
    pub fn below(&self, mut row: usize, mut n: usize) -> usize {
        if !self.has_folds() {
            return row.saturating_add(n);
        }
        while n > 0 && row <= self.buffer.rows() {
            row = self.fold_end(row) + 1;
            n -= 1;
        }
        row.saturating_add(n)
    }
    /// The first line so many rows up, or 0 if there are not as many.
    pub fn above(&self, row: usize, n: usize) -> usize {
        if !self.has_folds() {
            return row.saturating_sub(n);
        }
        let mut row = self.fold_start(row);
        for _ in 0..n {
            if row < 2 {
                return 0;
            }
            row = self.fold_start(row - 1);
        }
        row
    }
    /// Lines as a command takes them, with all of the closed folds at both ends.
    pub fn whole_folds(&self, (low, high): (usize, usize)) -> (usize, usize) {
        match self.has_folds() {
            true => (self.fold_start(low), self.fold_end(high).max(high)),
            false => (low, high),
        }
    }
    /// The folds that a line is in, each with its first line and its last one, and whether it
    /// is closed. A closed one is the last. For the column that shows them.
    pub fn folds_at(&self, row: usize) -> Vec<(usize, usize, bool)> {
        let mut all = Vec::new();
        let Some(folds) = self.folds().filter(|_| self.closes()) else {
            return all;
        };
        let closed = self.closed(row).map(|closed| closed.level);
        for (start, fold) in folds.around(row.saturating_sub(1)) {
            let closed = closed == Some(all.len() + 1);
            all.push((start + 1, start + fold.len, closed));
            if closed {
                break;
            }
        }
        all
    }

    /// A key after z that is about folds, for some lines, or for one with a count.
    pub fn fold_key(&mut self, key: u8, rows: (usize, usize), count: usize) -> Result<()> {
        self.update_folds();
        let (first, last) = rows;
        match key {
            b'o' | b'O' | b'c' | b'C' => {
                let turn = match key | 0x20 {
                    b'o' => Turn::Open,
                    _ => Turn::Close,
                };
                if turn == Turn::Close {
                    self.enable_folds();
                }
                // Measured: with zO all that a closed fold hides is open, not only its first line.
                let rows = if key == b'O' {
                    self.whole_folds(rows)
                } else {
                    rows
                };
                return self.turn_folds(rows, turn, key < b'a', count);
            }
            b'a' | b'A' => {
                let mut row = first;
                let mut found = false;
                while row <= last {
                    let closed = self.closed_fold(row);
                    let turn = match closed {
                        Some(_) => Turn::Open,
                        None => Turn::Close,
                    };
                    if turn == Turn::Close {
                        self.enable_folds();
                    }
                    let folds = self.folds_mut();
                    found |= match key {
                        b'a' => folds.turn(row - 1, turn, count),
                        _ => {
                            let (first, last) = closed.unwrap_or((row, row));
                            let mut rows = first..=last;
                            rows.all(|row| folds.turn_all(row - 1, turn))
                        }
                    };
                    row = closed.map_or(row, |(_, last)| last).max(self.fold_end(row)) + 1;
                }
                if !found {
                    return Err(NO_FOLD);
                }
            }
            b'v' | b'x' | b'X' => {
                if key != b'v' {
                    self.enable_folds();
                    let folds = self.folds_mut();
                    folds.level_all();
                    if folds.made.how != How::Manual {
                        folds.stale = Some(0..folds.levels.len());
                    }
                    self.update_folds();
                }
                if key != b'X' {
                    self.show_line(first);
                }
            }
            b'm' | b'M' | b'r' | b'R' => {
                let level = self.num("foldlevel");
                let deepest = self.folds().map_or(0, Folds::deepest);
                let level = match key {
                    b'm' => level.saturating_sub(count.max(1)),
                    b'M' => 0,
                    b'r' => level.saturating_add(count.max(1)).min(deepest),
                    _ => deepest,
                };
                self.set_fold_level(level);
                if key | 0x20 == b'm' {
                    self.enable_folds();
                }
            }
            b'n' => self.set_flag("foldenable", false),
            b'N' => self.enable_folds(),
            b'i' => self.set_flag("foldenable", !self.flag("foldenable")),
            b'd' | b'D' | b'E' => return self.delete_folds(rows, key),
            _ => return Err(NO_FOLD),
        }
        Ok(())
    }
    /// Open folds as far as it takes to show a line.
    pub fn show_line(&mut self, row: usize) {
        if self.has_folds() && self.folds().is_some_and(|folds| folds.hides(row - 1)) {
            self.folds_mut().turn_all(row - 1, Turn::Open);
        }
    }
    /// Leave the folds that a line is not in to foldlevel, which closes them.
    pub fn close_other_folds(&mut self, row: usize) {
        if self.folds().is_some_and(|folds| folds.is_opened(row - 1)) {
            self.folds_mut().close_others(row - 1);
        }
    }
    /// The option foldlevel is set, so that it says which folds are open.
    pub(crate) fn set_fold_level(&mut self, level: usize) {
        self.store_number("foldlevel", level);
        if self.folds().is_some() {
            let folds = self.folds_mut();
            folds.least = level;
            folds.level_all();
        }
    }
    pub(crate) fn turn_folds(
        &mut self,
        (first, last): (usize, usize),
        turn: Turn,
        all: bool,
        count: usize,
    ) -> Result<()> {
        let mut row = first;
        let mut found = false;
        while row <= last {
            // A fold that is one of these lines is done once.
            let hidden = self.fold_end(row);
            let folds = self.folds_mut();
            found |= match all {
                true => folds.turn_all(row - 1, turn),
                false => folds.turn(row - 1, turn, count),
            };
            row = match turn {
                _ if all => row,
                Turn::Open => hidden,
                Turn::Close => self.fold_end(row),
            } + 1;
        }
        match found {
            true => Ok(()),
            false => Err(NO_FOLD),
        }
    }
    /// Get ready for zf, whose motion sees the folds that there are.
    pub fn start_folds(&mut self) -> Result<()> {
        match self.how() {
            How::Manual => {}
            How::Marker { .. } => self.modifiable()?,
            _ => return Err(NOT_MADE),
        }
        self.enable_folds();
        Ok(())
    }
    /// The commands that make the folds of this window again where the user made them, and open
    /// and close them all as they are.
    pub(crate) fn fold_commands(&self) -> Vec<u8> {
        let mut script = Vec::new();
        let Some(folds) = self.folds() else {
            return script;
        };
        let manual = self.how() == How::Manual;
        if manual {
            made(&folds.all, 0, &mut script);
        }
        turned(&folds.all, 0, manual, self.num("foldlevel"), &mut script);
        script
    }
    fn enable_folds(&mut self) {
        if !self.flag("foldenable") {
            self.set_flag("foldenable", true);
            self.update_folds();
        }
    }
    /// zf: make a fold of some lines.
    pub fn make_fold(&mut self, (first, last): (usize, usize)) -> Result<()> {
        self.update_folds();
        match self.how() {
            // A text without lines has none that could be in a fold.
            How::Manual if self.buffer.is_empty() => {}
            How::Manual if !self.folds_mut().create(first - 1..last) => return Err(TOO_DEEP),
            How::Manual => {}
            How::Marker { start, end } => {
                self.modifiable()?;
                let dot = self.buffer.dot;
                for (row, word) in [(first, start), (last, end)] {
                    let around = self.value("commentstring").to_vec();
                    let around = match around.windows(2).position(|part| part == b"%s") {
                        Some(at) => [&around[..at], &word[..], &around[at + 2..]].concat(),
                        None => word,
                    };
                    let line = self.buffer.line(row).unwrap_or_default();
                    let line = [line, &around[..]].concat();
                    self.buffer.edit(row - 1, 1, vec![Text::from(line)])?;
                }
                self.buffer.dot = dot;
                self.went = Some((dot, Some(self.cursor)));
                self.update_folds();
            }
            _ => return Err(NOT_MADE),
        }
        Ok(())
    }
    fn delete_folds(&mut self, (first, last): (usize, usize), key: u8) -> Result<()> {
        let words = match self.how() {
            How::Manual => None,
            How::Marker { start, end } => Some([start, end]),
            _ if key == b'E' => return Err(NOT_ERASED),
            _ => return Err(NOT_DELETED),
        };
        if words.is_some() {
            self.modifiable()?;
        }
        if key == b'E' {
            if words.is_none() {
                self.folds_mut().all.clear();
                return Ok(());
            }
            return self.delete_folds((1, self.buffer.rows()), b'D');
        }
        // Which ones go is settled first, and then each line and the tree are changed once.
        let all = key == b'D';
        let Some(folds) = self.folds() else {
            return Err(NO_FOLD);
        };
        let gone = folds.at_rows(first - 1..last);
        if gone.is_empty() {
            return Err(NO_FOLD);
        }
        let mut lines = BTreeMap::new();
        if let Some([start, end]) = &words {
            let mut marks = Vec::new();
            for (rows, _) in &gone {
                if !all {
                    marks.push(rows.clone());
                    continue;
                }
                // The markers of those in it go too. Measured: of open folds of the same lines,
                // one goes.
                let shut = self.closed(rows.start + 1).is_some();
                let mut known = HashSet::new();
                if !shut {
                    known.insert(rows.clone());
                    marks.push(rows.clone());
                }
                for row in rows.clone() {
                    for (start, fold) in folds.around(row) {
                        let inner = start..start + fold.len;
                        let inside = inner.start >= rows.start && inner.end <= rows.end;
                        if start == row && inside && (shut || known.insert(inner.clone())) {
                            marks.push(inner);
                        }
                    }
                }
            }
            for rows in marks {
                for (row, word) in [(rows.start, start), (rows.end - 1, end)] {
                    let old = self.buffer.line(row + 1).unwrap_or_default();
                    let line = lines.entry(row).or_insert_with(|| old.to_vec());
                    self.drop_marker(line, word);
                }
            }
        }
        self.folds_mut().delete(&gone, all);
        for (row, line) in lines {
            self.buffer.edit(row, 1, vec![Text::from(line)])?;
        }
        self.update_folds();
        Ok(())
    }
    /// Take the first marker out of a line, with its number and the comment around it.
    fn drop_marker(&self, line: &mut Vec<u8>, word: &[u8]) {
        let Some(at) = line.windows(word.len()).position(|part| part == word) else {
            return;
        };
        let mut from = at;
        let mut to = at + word.len();
        to += usize::from(line.get(to).is_some_and(u8::is_ascii_digit));
        let around = self.value("commentstring");
        if let Some(at) = around.windows(2).position(|part| part == b"%s") {
            let (before, after) = (&around[..at], &around[at + 2..]);
            if line[..from].ends_with(before) && line[to..].starts_with(after) {
                from -= before.len();
                to += after.len();
            }
        }
        line.drain(from..to);
    }

    /// Where zj goes, the start of the next fold, or zk, the end of the one before. A closed
    /// fold counts as one.
    pub fn next_fold(&self, row: usize, down: bool) -> Option<usize> {
        let folds = self.folds()?;
        let here = row - 1;
        let mut found: Option<usize> = None;
        // At each level that the line is in, and above all, look for the closest one.
        let (mut list, mut start) = (&folds.all, 0);
        loop {
            let near = match down {
                true => {
                    let next = list.partition_point(|fold| start + fold.top <= here);
                    list.get(next).map(|fold| start + fold.top)
                }
                false => {
                    let next = list.partition_point(|fold| start + fold.end() <= here);
                    let last = next.checked_sub(1).map(|last| &list[last]);
                    last.map(|fold| start + fold.end() - 1)
                }
            };
            found = match (near, found) {
                (Some(near), Some(old)) if down => Some(near.min(old)),
                (Some(near), Some(old)) => Some(near.max(old)),
                (near, old) => near.or(old),
            };
            let Some(fold) = at(list, here - start).map(|at| &list[at]) else {
                break;
            };
            start += fold.top;
            if self.shut(row).is_some_and(|closed| closed.rows.0 == start) {
                break;
            }
            list = &fold.inner;
        }
        found.map(|row| row + 1)
    }
    /// Where [z goes, the start of the open fold that a line is in, or ]z, its end.
    pub fn fold_edge(&self, row: usize, end: bool) -> Option<usize> {
        let folds = self.folds()?;
        let closed = self.shut(row).map_or(usize::MAX, |closed| closed.level - 1);
        let mut found = None;
        for (start, fold) in folds.around(row - 1).take(closed) {
            let edge = if end { start + fold.len } else { start + 1 };
            if edge != row {
                found = Some(edge);
            }
        }
        found
    }

    /// What a closed fold shows in the place of its lines.
    pub fn fold_text(&mut self, row: usize) -> Vec<u8> {
        let Some(closed) = self.closed(row) else {
            return Vec::new();
        };
        let expression = self.value("foldtext").to_vec();
        let (first, last) = (closed.rows.0 + 1, closed.rows.1 + 1);
        let boxed = self.has_boxed("foldtext");
        let dashes = vec![b'-'; closed.level];
        for (name, value) in [
            (&b"foldstart"[..], Value::Number(first as i64)),
            (b"foldend", Value::Number(last as i64)),
            (b"foldlevel", Value::Number(closed.level as i64)),
            (b"folddashes", Value::Text(dashes.clone())),
        ] {
            self.own_variables.insert(name.to_vec(), value);
        }
        let text = match &expression[..] {
            b"foldtext()" => Ok(self.usual_fold_text()),
            _ => self.quietly(|editor| {
                editor.buffer.dot = first;
                editor.run_stored(boxed, |editor| editor.text_of(&expression))
            }),
        };
        let none = Value::Text(Vec::new());
        self.own_variables.insert(b"folddashes".to_vec(), none);
        let text = text
            .ok()
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| {
                let count = format!("{:3} lines folded ", last + 1 - first);
                [b"+-", &dashes[..], count.as_bytes()].concat()
            });
        let blank = |&b: &u8| if b == b'\t' { b' ' } else { b };
        super::seen(&text.iter().map(blank).collect::<Vec<_>>()).into_owned()
    }
    /// foldtext(): dashes for the level, how many lines there are, and the first text without
    /// the marks of a comment and of a fold.
    pub(crate) fn usual_fold_text(&self) -> Vec<u8> {
        let number = |name: &[u8]| match self.own_variables.get(name) {
            Some(Value::Number(n)) => *n as usize,
            _ => 0,
        };
        let (first, last) = (number(b"foldstart"), number(b"foldend"));
        if first == 0 {
            return Vec::new();
        }
        let blank = |row: &usize| {
            let line = self.buffer.line(*row).unwrap_or_default();
            line.trim_ascii_start().is_empty()
        };
        let row = (first..last).find(|row| !blank(row)).unwrap_or(last);
        let mut line = self.buffer.line(row).unwrap_or_default().trim_ascii_start();
        for start in [&b"/*"[..], b"//"] {
            if let Some(rest) = line.strip_prefix(start) {
                line = rest.trim_ascii_start();
                // Measured: a comment whose first line has no text shows the next one.
                if line.is_empty() && row < last {
                    let next = self.buffer.line(row + 1).unwrap_or_default();
                    let next = next.trim_ascii_start();
                    let rest = next.strip_prefix(b"/*").or(next.strip_prefix(b"*"));
                    line = rest.unwrap_or(next).trim_ascii_start();
                }
                break;
            }
        }
        let dashes = match self.own_variables.get(&b"folddashes"[..]) {
            Some(Value::Text(dashes)) => dashes.clone(),
            _ => Vec::new(),
        };
        let count = last + 1 - first;
        let lines = if count == 1 { "line" } else { "lines" };
        let start = format!("{count:3} {lines}: ");
        [b"+-", &dashes[..], start.as_bytes(), &self.unmarked(line)].concat()
    }
    /// A text without the marks of a comment and of a fold, and without the blanks after them.
    fn unmarked(&self, line: &[u8]) -> Vec<u8> {
        let around = self.value("commentstring");
        let at = around.windows(2).position(|part| part == b"%s");
        let comments = at.map(|at| [around[..at].trim_ascii(), around[at + 2..].trim_ascii()]);
        let marks = markers(self.value("foldmarker")).unwrap_or((b"{{{", b"}}}"));
        let mut text = Vec::new();
        let mut rest = line;
        while let Some(&b) = rest.first() {
            let word = |words: [&'_ [u8]; 2]| {
                let found = |word: &&[u8]| !word.is_empty() && rest.starts_with(word);
                words.into_iter().find(found).map(<[u8]>::len)
            };
            let length = match (word([marks.0, marks.1]), comments.and_then(word)) {
                (Some(length), _) => {
                    if comments.is_none() {
                        while matches!(text.last(), Some(b' ' | b'\t')) {
                            text.pop();
                        }
                    }
                    length + usize::from(rest.get(length).is_some_and(u8::is_ascii_digit))
                }
                (None, Some(length)) => length,
                (None, None) => {
                    text.push(b);
                    rest = &rest[1..];
                    continue;
                }
            };
            rest = rest[length..].trim_ascii_start();
        }
        text
    }

    /// The functions about folds.
    pub(crate) fn fold_function(&mut self, name: &[u8], row: Option<usize>) -> Result<Value> {
        let row = row.unwrap_or(0);
        if let Some(read) = &self.folding {
            // Measured: a line that has not been read yet is in -1, and so is one that is as
            // those around it, of which the ones below have not been read.
            if name != b"foldlevel" || row > read.end {
                return Ok(Value::Number(-1));
            }
            let level = self.folds().zip(row.checked_sub(1)).map(|(folds, row)| {
                let level = folds.levels[row];
                let open = level.said == Said::Either && read.contains(&row);
                if open {
                    -1
                } else {
                    level.level.into()
                }
            });
            return Ok(Value::Number(level.unwrap_or(0)));
        }
        if self.value("foldmethod") == b"diff" {
            self.compare_now();
        }
        self.update_folds();
        if name == b"foldtext" {
            return Ok(Value::Text(self.usual_fold_text()));
        }
        if name == b"foldtextresult" {
            return Ok(Value::Text(self.fold_text(row)));
        }
        let there = (1..=self.buffer.rows()).contains(&row);
        if name == b"foldlevel" {
            let folds = self.folds().filter(|_| there && self.flag("foldenable"));
            return Ok(folds.map_or(0, |folds| folds.level(row - 1)).into());
        }
        let closed = self.closed_fold(row).filter(|_| there);
        Ok(match closed {
            Some((first, last)) => (if name == b"foldclosed" { first } else { last }).into(),
            None => Value::Number(-1),
        })
    }

    /// :folddoopen and :folddoclosed: a command for each line that is not in a closed fold, or
    /// that is in one.
    pub(crate) fn do_in_folds(
        &mut self,
        range: (usize, usize),
        closed: bool,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.in_global {
            return Err("Cannot nest global commands");
        }
        let mut rows = range.0..=range.1;
        let ids: Vec<_> = rows
            .by_ref()
            .filter(|&row| self.closed(row).is_some() == closed)
            .map(|row| self.buffer.lines[row - 1].id)
            .collect();
        self.passed.clear();
        self.over_lines(ids, (b'g', None), args, input, out)
    }
}
