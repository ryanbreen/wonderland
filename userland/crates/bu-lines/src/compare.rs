//! Comparing the texts of windows: Vim's reference manual, diff.txt. Up to eight texts of a tab
//! page take part. Where they differ is a list of blocks, each with a place and a number of
//! lines in every one of the texts, and all that shows it comes from that list.
use super::{
    buffer::Buffer,
    buffers::ELSEWHERE,
    builtin::number,
    editing::{dictionary, item},
    locks::Lock,
    maps::WindowCommand,
    more::More,
    value::Value,
    Editor, Input, Result,
};
use bu_bytes::ByteSlice;
use bu_diff::{compare_lines, Anchors, Options, Space};
use std::{borrow::Cow, ffi::OsStr, io::Write, ops::Range, os::unix::ffi::OsStrExt};

/// How many texts are compared at most.
pub const MOST: usize = 8;
const MANY: &str = "E96: Cannot diff more than 8 buffers";
const NOT_COMPARED: &str = "E99: Current buffer is not in diff mode";
const NO_OTHER: &str = "E100: No other buffer in diff mode";
const NO_OTHER_TO_CHANGE: &str = "E793: No other buffer in diff mode is modifiable";
const MANY_OTHERS: &str = "E101: More than two buffers in diff mode, don't know which one to use";
const NOT_FOUND: &str = "E102: Can't find buffer \"%s\"";
const OTHER_NOT_COMPARED: &str = "E103: Buffer \"%s\" is not in diff mode";
const NO_FORMAT: &str = "E106: Unsupported diff output format: %s";
const NO_CHANGES: &str = "E97: Cannot create diffs";
const NO_FILES: &str = "E810: Cannot read or write temp files";
const NO_LIST: [&str; 2] = [
    "E1211: List required for argument 1",
    "E1211: List required for argument 2",
];

/// Lines that are not the same in all of the texts: the first of them in each text, from 0, and
/// how many there are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Block {
    pub at: [usize; MOST],
    pub count: [usize; MOST],
    /// Whether its lines were placed beside those that are like them.
    placed: bool,
}

/// Lines that two texts do not have in common, from 0.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub one: Range<usize>,
    pub two: Range<usize>,
    /// Whether the change counts, or is only one of blank lines, which nobody asks for. The
    /// lines after it are at other places all the same.
    pub counts: bool,
}

/// The line of the second text where the first one has a line that no change that counts is
/// around. Changes that end there without counting are above it, except at the end of a block.
fn place_there(changes: &[Change], line: usize, ends: bool) -> usize {
    let mut place = (0, 0);
    for change in changes {
        let one = &change.one;
        let above =
            one.end < line || one.end == line && (one.start < line || ends == change.counts);
        if !above {
            if one.start < line {
                // It is in the middle of blank lines.
                return change.two.start + (line - one.start).min(change.two.len());
            }
            break;
        }
        place = (one.end, change.two.end);
    }
    place.1 + line - place.0
}

impl Block {
    pub(crate) fn end(&self, own: usize) -> usize {
        self.at[own] + self.count[own]
    }
    fn most(&self) -> usize {
        self.count.iter().copied().max().unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Algorithm {
    #[default]
    Myers,
    Minimal,
    Patience,
    Histogram,
}

/// How texts are compared, and how that shows: the option diffopt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct How {
    algorithm: Algorithm,
    by_indent: bool,
    case: bool,
    blank: bool,
    space: Space3,
    pub filler: bool,
    pub context: usize,
    columns: usize,
    follows_wrap: bool,
    across: Option<bool>,
    leaves_hidden: bool,
    closes: bool,
    matched: usize,
}

/// Which blanks do not count: none, how many there are, those at the ends of lines, or all.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Space3 {
    #[default]
    Exact,
    Amount,
    Ends,
    All,
}

impl Default for How {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::Myers,
            by_indent: false,
            case: true,
            blank: true,
            space: Space3::Exact,
            filler: false,
            context: 6,
            columns: 2,
            follows_wrap: false,
            across: None,
            leaves_hidden: false,
            closes: false,
            matched: 0,
        }
    }
}

impl How {
    /// Read the option. Nothing comes back for a value that it cannot have.
    pub(crate) fn parse(value: &[u8]) -> Option<Self> {
        let mut how = Self::default();
        for part in value.split(|&b| b == b',') {
            let part = std::str::from_utf8(part).ok()?;
            let (name, given) = part.split_once(':').unwrap_or((part, ""));
            let number = || {
                let digits = !given.is_empty() && given.bytes().all(|b| b.is_ascii_digit());
                digits.then(|| given.parse().unwrap_or(usize::MAX / 4))
            };
            match name {
                "algorithm" => how.algorithm = Algorithm::named(given)?,
                "context" => how.context = number()?,
                "foldcolumn" => how.columns = number()?,
                "linematch" => how.matched = number()?,
                _ if part.contains(':') => return None,
                "" | "internal" => {}
                "filler" => how.filler = true,
                "closeoff" => how.closes = true,
                "followwrap" => how.follows_wrap = true,
                "horizontal" => how.across = Some(false),
                "vertical" => how.across = Some(true),
                "hiddenoff" => how.leaves_hidden = true,
                "iblank" => how.blank = false,
                "icase" => how.case = false,
                "indent-heuristic" => how.by_indent = true,
                "iwhite" => how.space = how.space.wider(Space3::Amount),
                "iwhiteall" => how.space = Space3::All,
                "iwhiteeol" => how.space = how.space.wider(Space3::Ends),
                _ => return None,
            }
        }
        Some(how)
    }

    /// The two texts as the case of letters counts in them.
    fn cased<'a>(&self, line: &'a [u8]) -> Cow<'a, [u8]> {
        if self.case {
            return line.into();
        }
        let mut text = Vec::with_capacity(line.len());
        for part in line.utf8_chunks() {
            for c in part.valid().chars() {
                let mut own = c.to_lowercase();
                let one = own.next().filter(|_| own.next().is_none()).unwrap_or(c);
                text.extend(one.encode_utf8(&mut [0; 4]).bytes());
            }
            text.extend(part.invalid());
        }
        text.into()
    }

    /// Whether two lines count as the same.
    /// What of a line counts.
    fn key<'a>(&self, line: &'a [u8]) -> Cow<'a, [u8]> {
        match self.cased(line) {
            Cow::Borrowed(line) => self.space.key(line),
            Cow::Owned(line) => Cow::Owned(self.space.key(&line).into_owned()),
        }
    }
    fn same(&self, one: &[u8], two: &[u8]) -> bool {
        if one == two {
            return true;
        }
        if self.case && self.space == Space3::Exact {
            return false;
        }
        let (one, two) = (self.cased(one), self.cased(two));
        self.space.key(&one) == self.space.key(&two)
    }

    /// Where the lines of two texts differ.
    fn changes(&self, one: &[&[u8]], two: &[&[u8]]) -> Vec<Change> {
        let options = Options {
            space: match self.space {
                Space3::Exact | Space3::Ends => Space::Exact,
                Space3::Amount => Space::Changes,
                Space3::All => Space::All,
            },
            trim_end: self.space == Space3::Ends,
            // Measured: in a small text it chooses the same lines as without it.
            minimal: self.algorithm == Algorithm::Minimal && one.len() + two.len() > 2000,
            by_indent: self.by_indent,
            anchors: match self.algorithm {
                Algorithm::Patience => Anchors::Once,
                Algorithm::Histogram => Anchors::Rare,
                _ => Anchors::None,
            },
            horizon: usize::MAX,
            ..Options::default()
        };
        let find = |one: &[&[u8]], two: &[&[u8]]| compare_lines(one, two, &options);
        let all = match self.case {
            true => find(one, two),
            false => {
                let folded = [one, two].map(|lines| {
                    let lines = lines.iter().map(|line| self.cased(line));
                    lines.collect::<Vec<_>>()
                });
                let [one, two] = &folded;
                let lines = |text: &'_ [Cow<'_, [u8]>]| -> Vec<Vec<u8>> {
                    text.iter().map(|line| line.to_vec()).collect()
                };
                let (one, two) = (lines(one), lines(two));
                let one: Vec<&[u8]> = one.iter().map(Vec::as_slice).collect();
                let two: Vec<&[u8]> = two.iter().map(Vec::as_slice).collect();
                find(&one, &two)
            }
        };
        let blank = |line: &&[u8]| match self.space {
            Space3::Exact => line.is_empty(),
            _ => line.trim_ascii().is_empty(),
        };
        let change = |(a, b): (Range<usize>, Range<usize>)| Change {
            counts: self.blank || !one[a.clone()].iter().chain(&two[b.clone()]).all(blank),
            one: a,
            two: b,
        };
        all.into_iter().map(change).collect()
    }
}

impl Algorithm {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "myers" => Self::Myers,
            "minimal" => Self::Minimal,
            "patience" => Self::Patience,
            "histogram" => Self::Histogram,
            _ => return None,
        })
    }
}

impl Space3 {
    fn wider(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, _) => Self::All,
            (Self::Amount, _) | (_, Self::Amount) => Self::Amount,
            _ => other,
        }
    }
    /// What counts of a line.
    fn key(self, line: &[u8]) -> Cow<'_, [u8]> {
        match self {
            Self::Exact => line.into(),
            Self::Ends => line.trim_ascii_end().into(),
            Self::All | Self::Amount => {
                let words = line.split(u8::is_ascii_whitespace);
                let mut key = Vec::with_capacity(line.len());
                for (at, word) in words.enumerate() {
                    if at > 0 && self == Self::Amount && !key.ends_with(b" ") {
                        key.push(b' ');
                    }
                    key.extend(word);
                }
                if key.ends_with(b" ") {
                    key.pop();
                }
                key.into()
            }
        }
    }
}

/// What a line shows of the comparison.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// Another text lacks it.
    Added,
    /// It is another one there: from which byte on, and up to which one.
    Changed(usize, usize),
}

/// The texts of one tab page that are compared.
#[derive(Default)]
pub(crate) struct Comparison {
    pub(crate) texts: [Option<usize>; MOST],
    /// What was compared last.
    basis: Vec<(usize, [u64; 3])>,
    how: Option<How>,
    pub(crate) blocks: Vec<Block>,
    /// A number that is another one when the blocks are.
    version: usize,
}

impl Comparison {
    fn place_of(&self, text: usize) -> Option<usize> {
        self.texts.iter().position(|own| *own == Some(text))
    }
    fn is_empty(&self) -> bool {
        self.texts.iter().all(Option::is_none)
    }
}

/// Bring the changes between the first text and each of the others together.
fn blocks(changes: &[(usize, Vec<Change>)], first: usize) -> Vec<Block> {
    let mut all: Vec<Block> = Vec::new();
    // Up to where each list is done: `next` for the changes that count, and `done` for the last
    // one above the block, which says where its text is.
    let mut next = vec![0; changes.len()];
    let mut done = vec![0; changes.len()];
    let near = |n: usize, at: usize| {
        let (_, list): &(usize, Vec<Change>) = &changes[n];
        let rest = list.iter().enumerate().skip(at);
        rest.clone().find(|(_, change)| change.counts)
    };
    loop {
        let starts = (0..changes.len()).filter_map(|n| near(n, next[n]));
        let Some(from) = starts.map(|(_, change)| change.one.start).min() else {
            return all;
        };
        let mut to = from;
        // Those that overlap are one block.
        loop {
            let mut more = false;
            for (n, next) in next.iter_mut().enumerate() {
                while let Some((at, change)) =
                    near(n, *next).filter(|(_, change)| change.one.start <= to)
                {
                    to = to.max(change.one.end);
                    *next = at + 1;
                    more = true;
                }
            }
            if !more {
                break;
            }
        }
        let mut block = Block::default();
        (block.at[first], block.count[first]) = (from, to - from);
        for (n, (place, list)) in changes.iter().enumerate() {
            let own = &list[done[n]..];
            let start = place_there(own, from, false);
            let end = place_there(own, to, true).max(start);
            (block.at[*place], block.count[*place]) = (start, end - start);
            done[n] += own
                .partition_point(|change| change.one.end < from)
                .saturating_sub(1);
        }
        all.push(block);
    }
}

/// The part of a line that is not the same in another one, from both ends.
///
/// Measured: with more texts the end is looked for down to where the part starts so far.
fn different(own: &[u8], other: &[u8], how: &How, so_far: usize) -> Option<(usize, usize)> {
    let (a, b) = (how.cased(own), how.cased(other));
    // One whose lowercase has another length is compared as it is.
    let (a, b) = match a.len() == own.len() {
        true => (a, b),
        false => (own.into(), other.into()),
    };
    let white = |b: u8| matches!(b, b' ' | b'\t');
    let loose = matches!(how.space, Space3::Amount | Space3::All);
    let (mut i, mut j) = (0, 0);
    loop {
        let (one, two) = (a.get(i), b.get(j));
        let blank = [one, two].map(|b| b.is_some_and(|b| white(*b)));
        if one.is_none() && two.is_none() {
            return None;
        }
        if loose && blank == [true; 2] || how.space == Space3::All && blank != [false; 2] {
            i += a[i..].iter().take_while(|b| white(**b)).count();
            j += b[j..].iter().take_while(|b| white(**b)).count();
        } else if one == two {
            (i, j) = (i + 1, j + 1);
        } else {
            break;
        }
    }
    while i > 0 && !own.is_boundary(i) {
        (i, j) = (i - 1, j.saturating_sub(1));
    }
    let (mut u, mut v) = (a.len(), b.len());
    let start = i.min(so_far);
    while u > start && v > j {
        if loose
            && (white(a[u - 1]) && white(b[v - 1])
                || how.space == Space3::All && (white(a[u - 1]) || white(b[v - 1])))
        {
            u -= a[start..u].iter().rev().take_while(|b| white(**b)).count();
            v -= b[j..v].iter().rev().take_while(|b| white(**b)).count();
        } else if a[u - 1] == b[v - 1] {
            (u, v) = (u - 1, v - 1);
        } else {
            break;
        }
    }
    while u < own.len() && !own.is_boundary(u) {
        u += 1;
    }
    Some((i, u))
}

/// What the options of a window were before its text was compared.
#[derive(Clone, Debug, Default)]
pub struct Before {
    flags: [bool; 4],
    method: Vec<u8>,
    numbers: [usize; 2],
}
const FLAGS: [&str; 4] = ["scrollbind", "cursorbind", "wrap", "foldenable"];
const NUMBERS: [&str; 2] = ["foldcolumn", "foldlevel"];

impl Editor {
    /// The text of a file, while it is there.
    fn buffer_there(&self, number: usize) -> Option<&Buffer> {
        if number == self.number {
            return Some(&self.buffer);
        }
        let other = self.others.iter().find(|other| other.number == number);
        other.and_then(|other| other.text.as_ref())
    }
    /// Its lines. The empty one that a text without lines shows does not count.
    fn lines_there(&self, number: usize) -> Vec<&[u8]> {
        let Some(buffer) = self.buffer_there(number) else {
            return Vec::new();
        };
        (1..=buffer.len())
            .map(|row| buffer.line(row).unwrap_or_default())
            .collect()
    }

    pub(crate) fn comparing(&self) -> How {
        How::parse(self.value("diffopt")).unwrap_or_default()
    }

    /// Bring the comparison of this tab page up to date, with the files that its windows show and
    /// whether each is compared. Returns whether it is another one now.
    pub fn compare_texts(&mut self, shown: &[(usize, bool)]) -> bool {
        let page = self.page_id;
        if self.asks_changes {
            return false;
        }
        if !shown.iter().any(|(_, on)| *on) && !self.comparisons.contains_key(&page) {
            return false;
        }
        let how = self.comparing();
        let mut own = self.comparisons.remove(&page).unwrap_or_default();
        for slot in &mut own.texts {
            let stays = slot.is_some_and(|text| {
                let seen = shown.iter().any(|(file, _)| *file == text);
                let on = shown.contains(&(text, true));
                self.buffer_there(text).is_some() && (on || !seen && !how.leaves_hidden)
            });
            if !stays {
                *slot = None;
            }
        }
        for (file, _) in shown.iter().filter(|(_, on)| *on) {
            if own.place_of(*file).is_none() {
                if let Some(free) = own.texts.iter_mut().find(|slot| slot.is_none()) {
                    *free = Some(*file);
                }
            }
        }
        if own.is_empty() {
            return !own.blocks.is_empty();
        }
        let basis: Vec<_> = own
            .texts
            .iter()
            .flatten()
            .filter_map(|&text| {
                let buffer = self.buffer_there(text)?;
                let state = [buffer.revision(), buffer.ticks(), buffer.len() as u64];
                Some((text, state))
            })
            .collect();
        let changed = own.how != Some(how) || own.basis != basis;
        if changed {
            own.blocks = self.find_blocks(&own.texts, &how);
            (own.how, own.basis) = (Some(how), basis);
            self.compared += 1;
            own.version = self.compared;
        }
        self.comparisons.insert(page, own);
        changed
    }

    fn find_blocks(&mut self, texts: &[Option<usize>; MOST], how: &How) -> Vec<Block> {
        let mut there = texts.iter().enumerate();
        let mut there = there
            .by_ref()
            .filter_map(|(place, text)| Some((place, (*text)?)));
        let Some((first, text)) = there.next() else {
            return Vec::new();
        };
        let others: Vec<_> = there.collect();
        if !self.value("diffexpr").is_empty() {
            self.asks_changes = true;
            let changes = self.asked_changes(text, &others, how);
            self.asks_changes = false;
            return match changes {
                Ok(changes) => self.matched_blocks(blocks(&changes, first), texts, how),
                Err(error) => {
                    self.comparison_error = Some((error, std::mem::take(&mut self.detail)));
                    Vec::new()
                }
            };
        }
        let lines = self.lines_there(text);
        let changes: Vec<_> = others
            .into_iter()
            .map(|(place, other)| (place, how.changes(&lines, &self.lines_there(other))))
            .collect();
        let all = blocks(&changes, first);
        self.matched_blocks(all, texts, how)
    }
    /// Lines that are like each other are beside each other, in blocks that are not too long.
    fn matched_blocks(
        &self,
        all: Vec<Block>,
        texts: &[Option<usize>; MOST],
        how: &How,
    ) -> Vec<Block> {
        if how.matched == 0 {
            return all;
        }
        let mut made = Vec::new();
        for block in all {
            let here: Vec<usize> = (0..MOST).filter(|&at| block.count[at] > 0).collect();
            let rows = block.count.iter().sum::<usize>();
            if here.len() < 2 || rows > how.matched {
                let placed = here.len() < 2;
                made.push(Block { placed, ..block });
                continue;
            }
            let lines: Vec<Vec<Vec<u8>>> = here
                .iter()
                .map(|&at| {
                    let text = texts[at].and_then(|text| self.buffer_there(text));
                    let line = |row| text.and_then(|text| text.line(row)).unwrap_or_default();
                    let rows = block.at[at] + 1..=block.end(at);
                    rows.map(|row| how.key(line(row)).into_owned()).collect()
                })
                .collect();
            let Some(parts) = super::alike::placed(&lines) else {
                made.push(block);
                continue;
            };
            let mut at = block.at;
            for (kind, count) in parts {
                let mut part = Block {
                    at,
                    placed: true,
                    ..Block::default()
                };
                for (bit, &text) in here
                    .iter()
                    .enumerate()
                    .filter(|(bit, _)| kind >> bit & 1 == 1)
                {
                    let _ = bit;
                    part.count[text] = count;
                    at[text] += count;
                }
                made.push(part);
            }
        }
        made
    }

    /// The changes between a text and others that the expression of diffexpr finds.
    fn asked_changes(
        &mut self,
        text: usize,
        others: &[(usize, usize)],
        how: &How,
    ) -> Result<Vec<(usize, Vec<Change>)>> {
        // The manual says that it is tried with two lines first.
        let tried = self.asked_change(b"line1\n", b"line2\n");
        let expected = Change {
            one: 0..1,
            two: 0..1,
            counts: true,
        };
        if tried != Ok(vec![expected]) {
            return Err(tried
                .err()
                .filter(|error| *error != NO_FILES)
                .unwrap_or(NO_CHANGES));
        }
        let own = self.whole_text(text, how);
        let mut all = Vec::new();
        for &(place, other) in others {
            let other = self.whole_text(other, how);
            all.push((place, self.asked_change(&own, &other)?));
        }
        Ok(all)
    }
    fn asked_change(&mut self, one: &[u8], two: &[u8]) -> Result<Vec<Change>> {
        let mut names = Vec::new();
        for text in [Some(one), Some(two), None] {
            let name = self.scratch_name()?;
            if let Some(text) = text {
                std::fs::write(OsStr::from_bytes(&name), text).map_err(|_| NO_FILES)?;
            }
            names.push(name);
        }
        let own = ["fname_in", "fname_new", "fname_out"];
        let own: Vec<_> = own
            .into_iter()
            .zip(names.iter().map(|name| Value::Text(name.clone())))
            .collect();
        let asked = self.ask_option("diffexpr", &own, Lock::Text, &mut std::io::sink());
        let found = std::fs::read(OsStr::from_bytes(&names[2]));
        for name in &names {
            let _ = std::fs::remove_file(OsStr::from_bytes(name));
        }
        asked?;
        let rows = |text: &[u8]| text.iter().filter(|b| **b == b'\n').count();
        let found = found.map_err(|_| NO_FILES)?;
        let changes = listed_changes(&found, rows(one), rows(two)).ok_or(NO_CHANGES)?;
        let changes = changes.into_iter().map(|(one, two)| Change {
            one,
            two,
            counts: true,
        });
        Ok(changes.collect())
    }
    /// A text as a file has it. Lowercase where letters of both cases are the same.
    fn whole_text(&self, number: usize, how: &How) -> Vec<u8> {
        let mut text = Vec::new();
        for line in self.lines_there(number) {
            text.extend_from_slice(&how.cased(line));
            text.push(b'\n');
        }
        text
    }
    /// Compare for a command, which tells what went wrong.
    fn compare_and_tell(&mut self) -> Result<()> {
        self.comparison_error = None;
        self.compare_now();
        match self.comparison_error.take() {
            None => Ok(()),
            Some((error, detail)) => {
                self.detail = detail;
                Err(error)
            }
        }
    }

    /// The same for commands and functions, which ask the screen editor for the windows.
    pub(crate) fn compare_now(&mut self) {
        match self.ask {
            // While the screen editor draws, it has told what there is.
            true if self.typist.is_none() => {}
            true => {
                let _ = self.window_command(WindowCommand::Compare, &mut std::io::sink());
            }
            false => {
                self.compare_texts(&[(self.number, self.flag("diff"))]);
            }
        }
    }

    /// The comparison that this window shows, and which of its texts this one is.
    fn compared_here(&self) -> Option<(&Comparison, usize)> {
        if !self.flag("diff") {
            return None;
        }
        let own = self.comparisons.get(&self.page_id)?;
        Some((own, own.place_of(self.number)?))
    }
    /// A number that is another one when the comparison is, and 0 without one.
    pub fn compared_version(&self) -> usize {
        self.compared_here().map_or(0, |(own, _)| own.version)
    }

    /// How many lines another text has more above a line, which is one past the last one for
    /// those at the end.
    pub fn fillers(&self, row: usize) -> usize {
        self.compared_here().map_or(0, |(own, place)| {
            let filler = own.how.is_some_and(|how| how.filler);
            if !filler || row == 0 {
                return 0;
            }
            let at = own
                .blocks
                .partition_point(|block| block.end(place) < row - 1);
            let above = own.blocks[at..].iter();
            above
                .take_while(|block| block.end(place) == row - 1)
                .map(|block| block.most() - block.count[place])
                .sum()
        })
    }

    /// Whether rows stand for missing lines anywhere in this window.
    pub fn has_fillers(&self) -> bool {
        self.compared_here().is_some_and(|(own, place)| {
            own.how.is_some_and(|how| how.filler)
                && own
                    .blocks
                    .iter()
                    .any(|block| block.most() > block.count[place])
        })
    }
    /// How far down a line is where all texts have the lines of the others too.
    pub fn common_row(&self, row: usize) -> usize {
        let Some((own, place)) = self.compared_here() else {
            return row;
        };
        let above = own.blocks.iter().take_while(|block| block.end(place) < row);
        row + above
            .map(|block| block.most() - block.count[place])
            .sum::<usize>()
    }
    /// The line that is there, and how many of the lines that this text lacks are between.
    pub fn row_in_common(&self, common: usize) -> (usize, usize) {
        let last = self.buffer.rows().max(1);
        let Some((own, place)) = self.compared_here() else {
            return (common.clamp(1, last), 0);
        };
        let mut shift = 0;
        for block in &own.blocks {
            let end = block.end(place);
            if common <= end + shift {
                break;
            }
            shift += block.most() - block.count[place];
            if common <= end + 1 + shift && end < last {
                return (end + 1, end + 1 + shift - common);
            }
        }
        (common.saturating_sub(shift).clamp(1, last), 0)
    }

    /// What a line shows of the comparison.
    pub fn compared_line(&self, row: usize) -> Option<Mark> {
        let (own, place) = self.compared_here()?;
        let how = own.how?;
        let row = row.checked_sub(1)?;
        let at = own.blocks.partition_point(|block| block.end(place) <= row);
        let block = own.blocks.get(at).filter(|block| block.at[place] <= row)?;
        let nth = row - block.at[place];
        let line = self.buffer.line(row + 1).unwrap_or_default();
        let others = own.texts.iter().enumerate();
        let others = others.filter_map(|(at, text)| Some((at, (*text)?)));
        let others: Vec<_> = others.filter(|(at, _)| *at != place).collect();
        // Measured: a line that is only in this text is an added one, and so is each line of a
        // block that the texts have either as it is here or not at all. With iblank a blank line
        // is the same as any there.
        let buffer = |text| self.buffer_there(text);
        let whole = |at: usize, text| {
            let there = buffer(text);
            block.count[at] == block.count[place]
                && (0..block.count[at]).all(|n| {
                    let line = |buffer: Option<&'_ Buffer>, at: usize| -> Vec<u8> {
                        let line = buffer.and_then(|buffer| buffer.line(at + n + 1));
                        line.unwrap_or_default().to_vec()
                    };
                    let one = line(Some(&self.buffer), block.at[place]);
                    let two = line(there, block.at[at]);
                    let blank = |line: &[u8]| !how.blank && line.trim_ascii().is_empty();
                    how.same(&one, &two) || blank(&one) || blank(&two)
                })
        };
        let mut have = others.iter().filter(|(at, _)| block.count[*at] > 0);
        // Measured: one that was placed beside others is another one.
        if (!block.placed || have.clone().next().is_none())
            && have.all(|&(at, text)| whole(at, text))
        {
            let lacks = others.iter().any(|(at, _)| block.count[*at] == 0);
            return lacks.then_some(Mark::Added);
        }
        let mut changed: Option<(usize, usize)> = None;
        let mut alone = true;
        for (at, text) in others.into_iter().filter(|(at, _)| nth < block.count[*at]) {
            alone = false;
            let other = buffer(text)?.line(block.at[at] + nth + 1);
            let other = other.unwrap_or_default();
            // Measured: also in a line that counts as the same.
            let so_far = changed.map_or(usize::MAX, |(start, _)| start);
            if let Some((from, to)) = different(line, other, &how, so_far) {
                changed = Some(match changed {
                    Some((start, end)) => (start.min(from), end.max(to)),
                    None => (from, to),
                });
            }
        }
        if alone {
            return Some(Mark::Added);
        }
        let (from, to) = changed.unwrap_or_default();
        Some(Mark::Changed(from, to))
    }

    /// Whether a line is far enough from all changes to be in a fold.
    pub(crate) fn is_common(&self, row: usize, context: usize) -> bool {
        let Some((own, place)) = self.compared_here() else {
            return false;
        };
        if own.texts.iter().flatten().count() < 2 {
            // Measured: one text alone has no folds.
            return false;
        }
        let context = context.max(1);
        let row = row - 1;
        let at = own
            .blocks
            .partition_point(|block| block.end(place) + context <= row);
        let near = own.blocks.get(at);
        !near.is_some_and(|block| block.at[place] <= row.saturating_add(context))
    }

    /// The line that another text has where this one has some line, from 1.
    pub fn matching_line(&self, from: usize, row: usize) -> Option<usize> {
        let (own, place) = self.compared_here()?;
        let there = own.place_of(from)?;
        let row = row.checked_sub(1)?;
        let at = own.blocks.partition_point(|block| block.at[there] <= row);
        let Some(block) = at.checked_sub(1).map(|at| &own.blocks[at]) else {
            return Some(row + 1);
        };
        let far = row - block.at[there];
        Some(match far < block.count[there] {
            true => block.at[place] + far.min(block.count[place]) + 1,
            false => row - block.end(there) + block.end(place) + 1,
        })
    }

    /// The line where the next change starts, or the one before.
    pub fn next_change(&self, row: usize, down: bool) -> Option<usize> {
        let (own, place) = self.compared_here()?;
        let mut starts = own.blocks.iter().map(|block| block.at[place] + 1);
        let last = self.buffer.rows().max(1);
        match down {
            true => starts.find(|start| *start > row).map(|row| row.min(last)),
            false => starts.rev().find(|start| *start < row),
        }
    }

    /// A start that compares the files: the startup files see that the option diff is on.
    pub fn is_to_compare(&mut self, on: bool) {
        self.set_flag("diff", on);
    }
    /// Whether windows for a comparison open side by side.
    pub fn compares_across(&self) -> bool {
        self.comparing().across != Some(false)
    }
    pub fn compare_from_start(&mut self) {
        // The windows have the options also where there are too many texts.
        let _ = self.start_comparing();
    }

    /// `:diffthis`: compare the text of this window with the others.
    pub(crate) fn start_comparing(&mut self) -> Result<()> {
        self.compare_now();
        let page = self.comparisons.get(&self.page_id);
        let full = |own: &Comparison| {
            own.place_of(self.number).is_none() && own.texts.iter().all(Option::is_some)
        };
        let full = page.is_some_and(full);
        let how = self.comparing();
        if !self.flag("diff") {
            self.before_comparing = Some(Before {
                flags: FLAGS.map(|name| self.flag(name)),
                method: self.value("foldmethod").to_vec(),
                numbers: NUMBERS.map(|name| self.num(name)),
            });
        }
        for name in ["diff", "scrollbind", "cursorbind", "foldenable"] {
            self.set_flag(name, true);
        }
        if !how.follows_wrap {
            self.set_flag("wrap", false);
        }
        self.set_text_here("foldmethod", b"diff".to_vec());
        self.set_number("foldcolumn", how.columns.min(12))?;
        self.set_number("foldlevel", 0)?;
        self.bind_across(true);
        self.compare_now();
        self.tell_comparison();
        // Measured: the window has the options of the others all the same.
        if full {
            Err(MANY)
        } else {
            Ok(())
        }
    }
    /// The event for a comparison that is a new one, if there is more than one text.
    pub(crate) fn tell_comparison(&mut self) {
        let own = self.comparisons.get(&self.page_id);
        if own.is_some_and(|own| own.texts.iter().flatten().count() > 1) {
            self.tell_here("DiffUpdated");
        }
    }
    /// Have the option scrollopt with "hor", or without it.
    fn bind_across(&mut self, on: bool) {
        let value = self.value("scrollopt").to_vec();
        let mut parts: Vec<_> = value.split(|&b| b == b',').collect();
        let has = parts.contains(&&b"hor"[..]);
        if on == has {
            return;
        }
        match on {
            true => parts.push(b"hor"),
            false => parts.retain(|part| part != b"hor"),
        }
        let value = parts.join(&b',');
        self.set_text("scrollopt", value);
    }

    /// `:diffoff` for one window.
    pub(crate) fn stop_comparing(&mut self) -> Result<()> {
        self.set_flag("diff", false);
        let before = self.before_comparing.clone();
        for (at, name) in FLAGS.iter().take(3).enumerate() {
            let own = before.as_ref().map(|before| before.flags[at]);
            match own {
                Some(on) => self.set_flag(name, on),
                None if *name == "wrap" => {}
                None => self.set_flag(name, false),
            }
        }
        if let Some(before) = before {
            let manual = before.method == b"manual";
            self.set_text_here("foldmethod", before.method);
            for (name, n) in NUMBERS.iter().zip(before.numbers) {
                self.set_number(name, n)?;
            }
            self.set_flag("foldenable", before.flags[3] && !manual);
        }
        Ok(())
    }

    /// Whether the last window that is left of a comparison leaves it: "closeoff" in diffopt.
    pub fn comparison_closes(&self) -> bool {
        self.comparing().closes
    }
    pub fn end_comparison(&mut self) {
        // None of the options can be one that a window does not have.
        let _ = self.stop_comparing();
        self.bind_across(false);
    }

    /// Do something in each window of this page that is compared, and leave the others.
    pub(crate) fn stop_all(&mut self, out: &mut dyn Write) -> Result<()> {
        self.compare_now();
        let page = self.tab;
        let here = self.window_id;
        for shape in self.windows_now(out)? {
            if shape.page != page {
                continue;
            }
            if shape.id == here {
                if self.flag("diff") {
                    self.stop_comparing()?;
                }
                continue;
            }
            self.in_window_do(&shape, out, |editor, _| match editor.flag("diff") {
                true => editor.stop_comparing(),
                false => Ok(()),
            })?;
        }
        self.tell_comparison();
        self.comparisons.remove(&self.page_id);
        self.compared += 1;
        self.bind_across(false);
        Ok(())
    }

    /// The functions about comparisons.
    pub(crate) fn on_comparing(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"diff" => self.differences(given)?,
            b"diff_filler" => {
                let row = self.row_named(&given[0])?;
                self.compare_now();
                number(if row > self.buffer.rows() + 1 {
                    0
                } else {
                    self.fillers(row)
                })
            }
            b"diff_hlID" => {
                let row = self.row_named(&given[0])?;
                let col = given[1].number()? - 1;
                self.compare_now();
                let group = match self.compared_line(row) {
                    None => return Ok(Some(number(0))),
                    Some(Mark::Added) => "DiffAdd",
                    Some(Mark::Changed(from, to)) => {
                        match (from as i64..to as i64).contains(&col) {
                            true => "DiffText",
                            false => "DiffChange",
                        }
                    }
                };
                self.ensure_colors();
                number(self.colors.group(group) + 1)
            }
            _ => return Ok(None),
        }))
    }

    /// The function diff().
    fn differences(&mut self, given: &[Value]) -> Result<Value> {
        let mut texts = Vec::new();
        for (value, error) in given.iter().zip(NO_LIST) {
            let Value::List(list) = value else {
                return Err(error);
            };
            let mut lines = Vec::new();
            for line in list.items.borrow().iter() {
                let line = line.text()?;
                lines.extend(line.split(|&b| b == b'\n').map(<[u8]>::to_vec));
            }
            texts.push(lines);
        }
        let empty = dictionary([]);
        let options = given.get(2).unwrap_or(&empty);
        let mut how = How {
            context: 0,
            ..How::default()
        };
        let mut indices = false;
        if let Some(output) = item(options, "output") {
            let output = output.text()?;
            match &output[..] {
                b"unified" => {}
                b"indices" => indices = true,
                other => return Err(self.blame(other, NO_FORMAT)),
            }
        }
        let on = |name: &str| -> Result<bool> {
            Ok(item(options, name)
                .map(|on| on.number().map(|on| on != 0))
                .transpose()?
                .unwrap_or(false))
        };
        if let Some(algorithm) = item(options, "algorithm") {
            let name = algorithm.text()?;
            let name = std::str::from_utf8(&name).unwrap_or_default();
            how.algorithm = Algorithm::named(name).unwrap_or_default();
        }
        if let Some(context) = item(options, "context") {
            how.context = usize::try_from(context.number()?).unwrap_or(0);
        }
        how.case = !on("icase")?;
        how.blank = !on("iblank")?;
        how.by_indent = on("indent-heuristic")?;
        for (name, space) in [
            ("iwhiteeol", Space3::Ends),
            ("iwhite", Space3::Amount),
            ("iwhiteall", Space3::All),
        ] {
            if on(name)? {
                how.space = how.space.wider(space);
            }
        }
        let [one, two] =
            [&texts[0], &texts[1]].map(|lines| lines.iter().map(Vec::as_slice).collect::<Vec<_>>());
        let changes = how.changes(&one, &two);
        // Measured: the lines come in the letters that were compared.
        let shown: [Vec<_>; 2] =
            [&one, &two].map(|lines| lines.iter().map(|line| how.cased(line)).collect());
        let [one, two] =
            [0, 1].map(|side| shown[side].iter().map(|line| &line[..]).collect::<Vec<_>>());
        if indices {
            let parts = grouped(&changes, how.context, one.len(), two.len());
            let parts = parts.into_iter().map(|(changes, ..)| {
                // Measured: without the lines around them.
                let (first, last) = (&changes[0], &changes[changes.len() - 1]);
                let own = first.one.start..last.one.end;
                let other = first.two.start..last.two.end;
                dictionary([
                    ("from_idx", number(own.start)),
                    ("from_count", number(own.len())),
                    ("to_idx", number(other.start)),
                    ("to_count", number(other.len())),
                ])
            });
            return Ok(parts.collect::<Vec<_>>().into());
        }
        Ok(Value::Text(unified(&changes, how.context, &one, &two)))
    }
}

/// The commands about comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compare {
    This,
    Off,
    Split,
    Patch,
    Update,
    Get,
    Put,
}

impl Editor {
    pub(crate) fn compare_command(
        &mut self,
        what: Compare,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if matches!(what, Compare::This | Compare::Off | Compare::Update) && !args.is_empty() {
            return Err(self.blame(args, "Trailing characters"));
        }
        match what {
            Compare::This => {
                self.start_comparing()?;
                self.compare_and_tell()
            }
            Compare::Off if bang => self.stop_all(out),
            Compare::Off => {
                self.stop_comparing()?;
                self.compare_now();
                let any = self.comparisons.get(&self.page_id);
                if any.is_none_or(Comparison::is_empty) {
                    self.bind_across(false);
                }
                Ok(())
            }
            Compare::Update => {
                if bang {
                    self.look_at_files(None, out)?;
                }
                if let Some(own) = self.comparisons.get_mut(&self.page_id) {
                    own.basis.clear();
                }
                self.compare_and_tell()?;
                if self.comparisons.contains_key(&self.page_id) {
                    self.tell_here("DiffUpdated");
                }
                Ok(())
            }
            Compare::Split => {
                let across = self.comparing().across == Some(true);
                let (old, row) = (self.window_id, self.buffer.dot);
                let split = More::Split {
                    across,
                    view: false,
                };
                self.more(split, false, None, args, input, out)?;
                if self.window_id != self.split {
                    return Err(ELSEWHERE);
                }
                self.compare_with(old, row, out)
            }
            Compare::Patch => self.compare_patched(args, input, out),
            Compare::Get | Compare::Put => {
                let puts = what == Compare::Put;
                self.copy_changes(puts, range, super::commands::trimmed(args))
            }
        }
    }

    /// Compare the text of a window that was just made with that of the one it came from, whose
    /// cursor was in some row.
    fn compare_with(&mut self, old: usize, row: usize, out: &mut dyn Write) -> Result<()> {
        if self.window_id == old {
            return Ok(());
        }
        self.start_comparing()?;
        let from = self
            .windows_now(out)?
            .into_iter()
            .find(|shape| shape.id == old);
        let Some(from) = from else {
            return Ok(());
        };
        self.in_window_do(&from, out, |editor, _| editor.start_comparing())?;
        self.compare_now();
        // Measured: from line 1 it stays there.
        if let Some(row) = self.matching_line(from.file, row).filter(|_| row > 1) {
            let row = row.min(self.buffer.rows().max(1));
            self.stand_at(row, 0);
        }
        Ok(())
    }

    /// `:diffpatch`: open the text as a patch makes it.
    fn compare_patched(
        &mut self,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        const FAILED: &str = "E816: Cannot read patch output";
        let name = self.filename(args)?;
        let patch = std::fs::read(std::ffi::OsStr::from_bytes(&name)).map_err(|_| FAILED)?;
        let mut text = Vec::new();
        for line in self.lines_there(self.number) {
            text.extend_from_slice(line);
            text.push(b'\n');
        }
        let patched = match self.value("patchexpr").is_empty() {
            true => {
                let options = bu_diff::PatchOptions::default();
                bu_diff::apply(&text, &patch, options)
                    .map_err(|_| FAILED)?
                    .bytes
            }
            false => {
                let (from, to) = (self.scratch_name()?, self.scratch_name()?);
                std::fs::write(OsStr::from_bytes(&from), &text).map_err(|_| NO_FILES)?;
                let whole = super::names::absolute(&name);
                let own = [
                    ("fname_in", &from),
                    ("fname_diff", &whole),
                    ("fname_out", &to),
                ];
                let own = own.map(|(name, file)| (name, Value::Text(file.clone())));
                let asked = self.ask_option("patchexpr", &own, Lock::Text, out);
                let made = std::fs::read(OsStr::from_bytes(&to));
                for name in [&from, &to] {
                    let _ = std::fs::remove_file(OsStr::from_bytes(name));
                }
                asked?;
                made.map_err(|_| FAILED)?
            }
        };
        let across = self.comparing().across == Some(true);
        let old = self.window_id;
        let own = self.name_of(self.number).unwrap_or_default().to_vec();
        let kind = self.value("filetype").to_vec();
        let made = self.make_text(across, input, out)?;
        let lines = patched.strip_suffix(b"\n").unwrap_or(&patched);
        let lines = lines.split(|&b| b == b'\n').map(Into::into).collect();
        self.in_made(made, out, |editor, _| {
            editor.change(0, editor.buffer.len(), lines)
        })?;
        if !own.is_empty() {
            let name = Self::escaped(&[&own[..], b".new"].concat());
            let line = [b"silent file ", &name[..]].concat();
            self.in_made(made, out, |editor, out| editor.execute(&line, input, out))?;
        }
        if !kind.is_empty() {
            let set = [b"filetype=", &kind[..]].concat();
            let scope = super::settings::Scope::Local;
            self.in_made(made, out, |editor, out| {
                editor.set_options(scope, &set, out)
            })?;
        }
        self.in_made(made, out, |editor, _| {
            // No file has it: whoever leaves it is asked.
            editor.set_flag("modified", true);
            Ok(())
        })?;
        // Two windows are compared, and a text without one is not.
        let Some(shape) = self.window_of_made(made, out)? else {
            return Err(ELSEWHERE);
        };
        self.in_window_do(&shape, out, |editor, out| {
            editor.compare_with(old, 1, out)?;
            editor.stand_at(1, 0);
            Ok(())
        })
    }

    /// The text that a command names, or the only other one that is compared.
    fn other_text(&mut self, puts: bool, args: &[u8]) -> Result<Option<usize>> {
        let page = self.page_id;
        let texts = |editor: &Self| -> Vec<usize> {
            let own = editor.comparisons.get(&page);
            own.map_or(Vec::new(), |own| {
                own.texts.iter().flatten().copied().collect()
            })
        };
        let here = self.number;
        if args.is_empty() {
            let mut others = texts(self);
            others.retain(|text| *text != here);
            if puts {
                others.retain(|&text| {
                    self.see_options_of(text, |editor| editor.flag("modifiable"))
                        .unwrap_or(false)
                });
            }
            return match others[..] {
                [] if puts && texts(self).len() > 1 => Err(NO_OTHER_TO_CHANGE),
                [] => Err(NO_OTHER),
                [other] => Ok(Some(other)),
                _ => Err(MANY_OTHERS),
            };
        }
        let number = std::str::from_utf8(args).ok();
        let found = match number.and_then(|args| args.parse::<usize>().ok()) {
            Some(number) => self.name_of(number).map(|_| number),
            None => {
                let all = texts(self);
                let mut found = self.named_like(args, &all);
                if found == Ok(None) {
                    found = self.named_like(args, &self.listed());
                }
                match found {
                    Ok(None) => return Err(self.blame(args, "No matching buffer")),
                    Ok(found) => found,
                    Err(error) => return Err(self.blame(args, error)),
                }
            }
        };
        let Some(found) = found else {
            return Err(self.blame(args, NOT_FOUND));
        };
        if found == here {
            return Ok(None);
        }
        if !texts(self).contains(&found) {
            return Err(self.blame(args, OTHER_NOT_COMPARED));
        }
        Ok(Some(found))
    }

    /// `:diffget` and `:diffput`.
    fn copy_changes(
        &mut self,
        puts: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
    ) -> Result<()> {
        self.compare_now();
        if self.compared_here().is_none() {
            return Err(NOT_COMPARED);
        }
        let Some(other) = self.other_text(puts, args)? else {
            return Ok(());
        };
        if !puts {
            self.modifiable()?;
        }
        let Some((own, here)) = self.compared_here() else {
            return Err(NOT_COMPARED);
        };
        let Some(there) = own.place_of(other) else {
            return Err(NO_OTHER);
        };
        let last = self.buffer.rows();
        // The rows, from 0, of which the last one counts where lines are missing below it.
        let (low, high) = match range {
            Some((low, high)) => (low.max(1) - 1, high.max(1)),
            None => {
                let row = self.buffer.dot.max(1);
                // Measured: lines that are missing above count only when the window shows them.
                // Those above the line before that one count too.
                let near = self.fillers(row) + self.fillers(row - 1) > 0
                    || own.blocks.iter().any(|block| {
                        let count = block.count[here];
                        count > 0 && block.at[here] < row && block.end(here) + 1 >= row
                    });
                let row = row - usize::from(near || puts || row < last);
                (row, row + 1)
            }
        };
        let (from, to) = match puts {
            true => (here, there),
            false => (there, here),
        };
        let holds = |block: &Block, row| block.at[here] <= row && row < block.end(here);
        let within = |row| own.blocks.iter().any(|block| holds(block, row));
        let mut edits = Vec::new();
        for block in &own.blocks {
            let (at, end) = (block.at[here], block.end(here));
            let near = match range {
                // Measured: of lines that were placed only those where the cursor is count.
                None if block.placed => {
                    let row = self.buffer.dot.max(1) - 1;
                    at <= row && row < end || at == end && at == row && !within(row)
                }
                None => at < high && end >= low,
                // Lines that are missing are between two of them.
                Some(_) if at == end => at > low && at < high,
                Some(_) => at < high && end > low,
            };
            if !near || block.count[from] == 0 && block.count[to] == 0 {
                continue;
            }
            // Only the lines of the range, unless all of them are.
            let (skip, short) = match range {
                None => (0, 0),
                Some(_) => (low.saturating_sub(at), end.saturating_sub(high)),
            };
            let mut taken = block.at[from] + skip.min(block.count[from])..block.end(from);
            let mut given = block.at[to] + skip.min(block.count[to])..block.end(to);
            if short > 0 {
                let count = block.count[here] - skip - short;
                taken.end = taken.end.min(taken.start + count);
                given.end = given.end.min(given.start + count);
            }
            edits.push((taken, given));
        }
        let source = self.buffer_there(if puts { self.number } else { other });
        let texts: Vec<_> = edits
            .into_iter()
            .map(|(taken, given)| {
                let line = |row| source.and_then(|text| text.shared_line(row + 1)).cloned();
                (taken.filter_map(line).collect::<Vec<_>>(), given)
            })
            .collect();
        if texts.is_empty() {
            self.tell_here("DiffUpdated");
            return Ok(());
        }
        let run = |editor: &mut Self| -> Result<()> {
            let mut shift = 0isize;
            for (lines, given) in texts {
                let at = given.start.saturating_add_signed(shift);
                shift += lines.len() as isize - given.len() as isize;
                let (dot, col, count) = (editor.buffer.dot, editor.cursor, lines.len());
                if editor.buffer.is_empty() {
                    // The empty line that shows is none of the text.
                    editor.change(at, editor.buffer.rows(), lines)?;
                    editor.stand_at(count.max(1), 0);
                    continue;
                }
                editor.change(at, given.len(), lines)?;
                if count < given.len() && (at + count + 1..=at + given.len()).contains(&dot) {
                    editor.stand_at((at + 1).min(editor.buffer.rows().max(1)), col);
                }
            }
            Ok(())
        };
        let target = if puts { other } else { self.number };
        let done = self.there_do(target, |editor| {
            let done = run(editor);
            if puts {
                // It is a change of its own there.
                editor.buffer.finish();
            }
            done
        });
        done.unwrap_or(Ok(()))?;
        self.compare_now();
        self.tell_here("DiffUpdated");
        Ok(())
    }
}

/// The changes in a listing of diff: the normal format, that for ed, or the unified one. None when
/// it says nothing or names lines that are not there.
pub(crate) fn listed_changes(
    text: &[u8],
    one: usize,
    two: usize,
) -> Option<Vec<(Range<usize>, Range<usize>)>> {
    let mut all: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut lines = text.split(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        if let Some(line) = line.strip_prefix(b"@@ -") {
            let mut parts = line.split(|&b| b == b' ');
            let (own, other) = (parts.next()?, parts.next()?.strip_prefix(b"+")?);
            let own = numbers(own, b',').filter(|_| parts.next() == Some(b"@@"))?;
            let start = |(first, count): (usize, Option<usize>)| {
                first.saturating_sub(usize::from(count != Some(0)))
            };
            let (mut a, mut b) = (start(own), start(numbers(other, b',')?));
            let (ends_a, ends_b) = (
                a.checked_add(own.1.unwrap_or(1))?,
                b.checked_add(numbers(other, b',')?.1.unwrap_or(1))?,
            );
            let mut open = false;
            while a < ends_a || b < ends_b {
                let sign = lines.next()?.first().copied().unwrap_or(b' ');
                if matches!(sign, b'-' | b'+') && !std::mem::replace(&mut open, true) {
                    all.push((a..a, b..b));
                }
                match sign {
                    b'-' => a += 1,
                    b'+' => b += 1,
                    b' ' => (a, b, open) = (a + 1, b + 1, false),
                    _ => continue,
                }
                if let Some(last) = all.last_mut().filter(|_| open) {
                    (last.0.end, last.1.end) = (a, b);
                }
            }
            continue;
        }
        // 5a6,7, 5,7c8, or 5,7d4.
        if !line.first().is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let Some(at) = line.iter().position(u8::is_ascii_alphabetic) else {
            continue;
        };
        let (own, other) = (numbers(&line[..at], b',')?, numbers(&line[at + 1..], b','));
        let range = |(first, last): (usize, Option<usize>)| {
            first
                .checked_sub(1)
                .map(|start| start..last.unwrap_or(first))
        };
        all.push(match line[at] {
            b'a' => (own.0..own.0, range(other?)?),
            b'c' => (range(own)?, range(other?)?),
            b'd' => (range(own)?, other?.0..other?.0),
            _ => continue,
        });
    }
    let mut at = (0, 0);
    for (a, b) in &all {
        let fits = at.0 <= a.start && a.start <= a.end && a.end <= one;
        // What is the same is as long in both.
        let same = a.start.checked_sub(at.0) == b.start.checked_sub(at.1);
        if !fits || !same || b.start > b.end || b.end > two {
            return None;
        }
        at = (a.end, b.end);
    }
    Some(all)
}
/// A number, and maybe another one after a comma.
fn numbers(text: &[u8], between: u8) -> Option<(usize, Option<usize>)> {
    let mut parts = text.split(|&b| b == between);
    let mut number = || -> Option<Option<usize>> {
        let Some(part) = parts.next() else {
            return Some(None);
        };
        std::str::from_utf8(part)
            .ok()?
            .trim()
            .parse()
            .ok()
            .map(Some)
    };
    Some((number()??, number()?))
}

type Part<'a> = (&'a [Change], Range<usize>, Range<usize>);

/// The changes with the lines around them, where those that meet are one part. Measured: those
/// that do not count are in it too if they are nearer to one of it than the lines around it go,
/// and the lines of others are between the parts.
fn grouped(changes: &[Change], context: usize, one: usize, two: usize) -> Vec<Part<'_>> {
    let mut all = Vec::new();
    let mut at = 0;
    let counting = |from: usize| (from..changes.len()).find(|at| changes[*at].counts);
    // How many lines are the same between a change and the one before it.
    let same = |at: usize| changes[at].one.start - changes[at - 1].one.end;
    let near = |at: usize| same(at) < context;
    // The first change of a part that has one that counts.
    let start = |low: usize, at: usize| {
        let far = (low + 1..=at).rev().find(|at| !near(*at));
        far.unwrap_or(low)
    };
    while let Some(first) = counting(at) {
        let mut last = first;
        let first = start(at, first);
        while last + 1 < changes.len() {
            if near(last + 1) {
                last += 1;
                continue;
            }
            let Some(count) = counting(last + 1) else {
                break;
            };
            let next = start(last + 1, count);
            let lines = |change: &Change| change.one.len() + change.two.len();
            let gap = (last + 1..=next).map(same).sum::<usize>()
                + changes[last + 1..next].iter().map(lines).sum::<usize>();
            if gap > context.saturating_mul(2) {
                break;
            }
            last = count;
        }
        at = last + 1;
        let (from, to) = (&changes[first], &changes[last]);
        let above = context.min(from.one.start).min(from.two.start);
        let below = context.min(one - to.one.end).min(two - to.two.end);
        all.push((
            &changes[first..=last],
            from.one.start - above..to.one.end + below,
            from.two.start - above..to.two.end + below,
        ));
    }
    all
}

/// The changes in the unified format.
fn unified(changes: &[Change], context: usize, one: &[&[u8]], two: &[&[u8]]) -> Vec<u8> {
    let mut text = Vec::new();
    let mut put = |sign: u8, line: &[u8]| {
        text.push(sign);
        text.extend_from_slice(line);
        text.push(b'\n');
    };
    let range = |lines: &Range<usize>| match lines.len() {
        0 => format!("{},0", lines.start),
        1 => format!("{}", lines.start + 1),
        count => format!("{},{count}", lines.start + 1),
    };
    for (own, from, to) in grouped(changes, context, one.len(), two.len()) {
        put(
            b'@',
            format!("@ -{} +{} @@", range(&from), range(&to)).as_bytes(),
        );
        let mut at = to.start;
        for change in own {
            two[at..change.two.start]
                .iter()
                .for_each(|line| put(b' ', line));
            one[change.one.clone()]
                .iter()
                .for_each(|line| put(b'-', line));
            two[change.two.clone()]
                .iter()
                .for_each(|line| put(b'+', line));
            at = change.two.end;
        }
        two[at..to.end].iter().for_each(|line| put(b' ', line));
    }
    text
}
