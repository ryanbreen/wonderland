//! The files that are open side by side: Vim's reference manual, windows.txt. Each has a
//! number. The one that is edited is in the editor itself, and the others wait in a list,
//! with their text if an option, a command, or another window keeps it.
use super::{
    address::number,
    commands::{words, Later},
    files::{Disk, Reading},
    maps::{Side, TabCommand, WindowCommand},
    names,
    openers::Answer,
    outside::Known,
    recovery, seen,
    settings::Local,
    Buffer, Editor, Input, Phase, Result, TagStack, MODIFIED, WRITE,
};
use std::{collections::BTreeMap, ffi::OsStr, io::Write, os::unix::ffi::OsStrExt};

/// A place in the jump list: the number of its file, and its line and column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Jump {
    file: usize,
    line: Spot,
    col: usize,
}

/// The ways back that a window has: where its jumps came from, and its tags.
pub type Trail = (Vec<Jump>, TagStack);

/// A line by its identity, or by its number while the text of its file is not there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Line(u64),
    Row(usize),
}

/// Rows and columns that belong to a file whose text is not there.
#[derive(Default)]
pub(crate) struct Left {
    marks: Vec<(u8, usize, usize)>,
    changes: Vec<(usize, usize)>,
}

impl Buffer {
    /// The rows of some lines. One look at the text finds them all.
    pub(crate) fn rows_of(&self, ids: impl Iterator<Item = u64>) -> BTreeMap<u64, usize> {
        let mut wanted: BTreeMap<u64, usize> = ids.map(|id| (id, 0)).collect();
        let mut left = wanted.len();
        for (at, line) in self.lines.iter().enumerate() {
            if left == 0 {
                break;
            }
            if let Some(row) = wanted.get_mut(&line.id) {
                *row = at + 1;
                left -= 1;
            }
        }
        wanted.retain(|_, row| *row > 0);
        wanted
    }

    /// What stays of a text that goes away.
    fn leave(&self) -> Left {
        let ids = self.marks.values().copied();
        let rows = self.rows_of(ids.chain(self.changes.iter().map(|change| change.0)));
        let mark = |(key, id): (&u8, &u64)| Some((*key, *rows.get(id)?, self.column(*key)));
        Left {
            marks: self.marks.iter().filter_map(mark).collect(),
            changes: (self.changes.iter())
                .filter_map(|(id, col)| Some((*rows.get(id)?, *col)))
                .collect(),
        }
    }

    fn take_back(&mut self, left: &Left) {
        for &(key, row, col) in &left.marks {
            let _ = self.mark(key, row.min(self.len()), col);
        }
        let changes = left.changes.iter();
        self.changes = changes
            .filter_map(|&(row, col)| Some((self.line_id(row)?, col)))
            .collect();
        for at in 0..self.changes.len() {
            self.follow_line(self.changes[at].0);
        }
    }

    /// Take the place of another text: its registers are for all files, and so is the clock
    /// that names lines, so that a name is never used twice. The change that has started in
    /// the old one is finished, unless this is a short visit.
    fn succeed(&mut self, old: &mut Buffer, visit: bool) {
        if !visit {
            old.finish();
        }
        let held = old.hold(false);
        if !visit {
            old.finish();
        }
        std::mem::swap(&mut self.registers, &mut old.registers);
        self.clock = self.clock.max(old.clock);
        self.hold(held);
    }
}

/// A file that is open and not edited now.
pub(crate) struct Other {
    pub number: usize,
    /// Whether :ls lists it.
    pub listed: bool,
    pub name: Vec<u8>,
    /// Its text, while that is there.
    pub text: Option<Buffer>,
    left: Left,
    /// Where the cursor was, or where it starts.
    place: Option<(usize, usize)>,
    /// The window that had it is another one, or gone, so that :ls does not know its line.
    apart: bool,
    disk: Disk,
    pub known: Known,
    pub(crate) recovery: recovery::Recovery,
    local: Local,
    /// It was never edited since it is known. It takes the options of a new file once it is.
    unused: bool,
    /// The window that it was in last.
    window: usize,
}

impl Other {
    fn new(number: usize, name: &[u8], local: Local) -> Self {
        Self {
            number,
            listed: true,
            name: name.to_vec(),
            text: None,
            left: Left::default(),
            place: None,
            apart: false,
            disk: Disk::Unread,
            known: Known::default(),
            recovery: Default::default(),
            local,
            unused: true,
            window: 0,
        }
    }
    pub fn is_modified(&self) -> bool {
        self.text.as_ref().is_some_and(Buffer::modified)
    }
}

/// How a command leaves the file that is edited.
#[derive(Clone, Copy, Default)]
pub(crate) struct Leaving {
    /// Whatever it did not save is lost.
    pub force: bool,
    /// Its text stays.
    pub hide: bool,
    /// The option autowrite counts.
    pub write: bool,
    /// The option winfixbuf does not count.
    pub anyway: bool,
}

/// A text that a command made to write into, and the window that it got.
#[derive(Clone, Copy)]
pub(crate) struct Made {
    pub file: usize,
    pub window: usize,
}
pub(crate) const TAKEN: &str = "A command of an event took the new text away";
pub(crate) const ELSEWHERE: &str = "A command of an event went to another file or window";

/// Whether the option buftype says that nobody saves a text. Measured.
pub(crate) fn is_passing(kind: &[u8]) -> bool {
    [&b"nofile"[..], b"nowrite", b"popup", b"terminal"].contains(&kind)
}
/// What is said of a file, with its size in words.
fn in_words(said: String) -> String {
    let said = said
        .replace(" 1L, ", " 1 line, ")
        .replace("L, ", " lines, ");
    match said.strip_suffix('B') {
        Some(said) => format!("{said} bytes"),
        None => said,
    }
}
/// What stands for the name of a text that has none. Measured.
fn unnamed(kind: &[u8]) -> &'static [u8] {
    match kind {
        b"acwrite" | b"nofile" | b"terminal" => b"[Scratch]",
        b"popup" => b"[Popup]",
        b"prompt" => b"[Prompt]",
        b"quickfix" => b"[Quickfix List]",
        _ => b"[No Name]",
    }
}

/// What a command that deletes buffers leaves of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Deletion {
    /// The name, which :ls shows.
    Unload,
    /// The name, for :ls!.
    Delete,
    Wipe,
}

/// Which file a command goes to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    Next,
    Previous,
    First,
    Last,
    Modified,
}

/// The files that a command works in, one after the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum List {
    Buffers,
    Arguments,
    /// The entries of a list of errors, or the files that they are in.
    Entries {
        key: usize,
        files: bool,
    },
}

/// A command that runs in several files, or without a list in several windows.
pub(crate) struct Each {
    pub list: Option<List>,
    /// Whether it ran in one of them already, before it waited for answers.
    pub begun: bool,
    /// Without a list: each tab page, and not each window.
    pub pages: bool,
    /// The first and the last one where it did not run yet, by their numbers from 1.
    pub range: (usize, usize),
    /// How it leaves each file.
    pub how: Leaving,
    pub command: Vec<u8>,
}

/// The jumps of all windows.
fn lists_of<'a>(
    own: &'a mut Vec<Jump>,
    trails: &'a mut BTreeMap<usize, Trail>,
) -> impl Iterator<Item = &'a mut Vec<Jump>> {
    std::iter::once(own).chain(trails.values_mut().map(|trail| &mut trail.0))
}

/// From here on a number is that of a file that has a mark or a jump of another session, and
/// that nobody has opened in this one.
pub(crate) const KNOWN: usize = usize::MAX / 2;

/// The place at the start of a text.
pub(crate) const FIXED: &str = "The window keeps its file, as winfixbuf says";
const TOP: Option<(usize, usize)> = Some((1, 0));

/// Where a command that goes back to a file puts the cursor there. Measured: a user without
/// a startup file of his own goes to the exact place in a file that is read, because the
/// one that he starts with does that.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Back {
    #[default]
    Exact,
    /// The first column of the line where it was, as :buffer does.
    Line,
    /// The first text of that line, as Ctrl-^ and the commands of the argument list do.
    Text,
    /// The same if the text is still there, and the first line of one that is read, as :edit
    /// with a name does.
    Name,
}
const NOT_LISTED: &str = "There is no listed buffer";
const LAST: &str = "Cannot unload last buffer";
const UNKNOWN: &str = "No such buffer";
const LOADED: &str = "File is loaded in another buffer";
/// A file other than the one that is edited has unsaved text.
pub(crate) const UNSAVED: &str = "Another file is not saved";

impl Editor {
    /// The number of the file that is edited.
    pub fn number(&self) -> usize {
        self.number
    }
    /// The number of the file that # stands for.
    pub fn alternate(&self) -> Option<usize> {
        (self.other != 0).then_some(self.other)
    }
    /// The name of the file that # stands for.
    pub fn alternate_name(&self) -> &[u8] {
        self.name_of(self.other).unwrap_or_default()
    }
    /// A file's name, if there is a file with this number.
    /// The value of bufhidden or of buftype that a file has.
    pub(crate) fn kind_of(&self, number: usize, option: &str) -> &[u8] {
        match self.other_file(number) {
            Some(other) => other.local.text(option),
            None if number == self.number => self.value(option),
            None => b"",
        }
    }
    /// A name for people, also for a text that has none.
    pub fn called(&self, number: usize) -> &[u8] {
        let name = self.name_of(number).filter(|name| !name.is_empty());
        if let Some(name) = name.filter(|_| self.is_help(number)) {
            // Measured: the folder of the help says nothing.
            return name.rsplit(|b| *b == b'/').next().unwrap_or(name);
        }
        name.unwrap_or_else(|| match self.lists.shown_in(number) {
            Some(key) if key != super::lists::QUICKFIX => b"[Location List]",
            _ => unnamed(self.kind_of(number, "buftype")),
        })
    }
    pub fn is_help(&self, number: usize) -> bool {
        self.kind_of(number, "buftype") == b"help"
    }
    /// Whether the text is one that :write writes nowhere by itself.
    pub(crate) fn is_apart(&self) -> bool {
        let kind = self.value("buftype");
        is_passing(kind) || kind == b"prompt"
    }
    /// Whether the text of a file stays, also one that is not saved, when no window shows it any
    /// more: Vim's reference manual, bufhidden and hidden.
    pub fn hides(&self, number: usize) -> bool {
        match self.kind_of(number, "bufhidden") {
            b"" => self.flag("hidden"),
            kind => kind == b"hide",
        }
    }
    /// What bufhidden wants of a text that no window shows any more, also after :hide. Text that
    /// is not saved stays, unless ! said that it can go. One without a file whose buftype says
    /// that nobody saves it never counts as that.
    fn farewell(&self, number: usize) -> Option<Deletion> {
        if self.phase_of(number) == Some(Phase::Over) {
            // Measured: the text of a program that ended goes with its last window.
            return Some(Deletion::Wipe).filter(|_| !self.hiding);
        }
        if self.is_unsaved(number) && self.given_up != Some(number) {
            return None;
        }
        match self.kind_of(number, "bufhidden") {
            b"unload" => Some(Deletion::Unload),
            b"delete" => Some(Deletion::Delete),
            b"wipe" => Some(Deletion::Wipe),
            _ => None,
        }
    }
    pub fn name_of(&self, number: usize) -> Option<&[u8]> {
        if let Some(at) = number.checked_sub(KNOWN) {
            return self.session.files.get(at).map(Vec::as_slice);
        }
        if number == self.number {
            return Some(&self.name);
        }
        self.other_file(number).map(|other| &other.name[..])
    }
    /// The text of a file that is not the one that is edited, if it is here.
    pub(crate) fn text_there(&mut self, number: usize) -> Option<&mut Buffer> {
        let mut others = self.others.iter_mut();
        let other = others.find(|other| other.number == number)?;
        other.text.as_mut()
    }
    fn other_file(&self, number: usize) -> Option<&Other> {
        self.others.iter().find(|other| other.number == number)
    }
    /// The number of the file that has a name.
    pub(crate) fn number_of(&self, name: &[u8]) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        if self.name == name {
            return Some(self.number);
        }
        let key = recovery::key(name).ok()?;
        let same = |known: &[u8]| {
            !known.is_empty()
                && (known == name || recovery::key(known).is_ok_and(|known| known == key))
        };
        if same(&self.name) {
            return Some(self.number);
        }
        let other = self.others.iter().find(|other| same(&other.name));
        other.map(|other| other.number)
    }
    fn add(&mut self, mut other: Other) {
        if other.number == 0 {
            self.last_number += 1;
            other.number = self.last_number;
        }
        let at = self.others.partition_point(|o| o.number < other.number);
        self.others.insert(at, other);
    }
    /// The same for a file that nobody has named before.
    fn add_new(&mut self, other: Other) {
        let (name, listed) = (other.name.clone(), other.listed);
        self.add(other);
        self.tell_new_file(&name, self.last_number, listed);
    }
    fn tell_new_file(&mut self, name: &[u8], number: usize, listed: bool) {
        if std::mem::take(&mut self.events.known) {
            return;
        }
        self.tell("BufNew", name, number);
        if listed {
            self.tell("BufAdd", name, number);
        }
    }
    /// Measured: a file that is new is known before :new leaves the other one.
    pub(crate) fn foretell(&mut self, args: &[u8]) -> Result<()> {
        if args.is_empty() || args.starts_with(b"++") {
            return Ok(());
        }
        let name = self.filename(args)?;
        if self.awaits("BufNew") | self.awaits("BufAdd") && self.number_of(&name).is_none() {
            self.expect(&name, None);
        }
        Ok(())
    }
    /// Make a name the one that # stands for, as writing to it or reading from it does.
    pub(crate) fn mention(&mut self, name: &[u8]) {
        if !self.options.ex || name.starts_with(b"!") {
            return;
        }
        if let Some(number) = self.number_of(name) {
            if number != self.number {
                self.other = number;
            }
            return;
        }
        let mut other = Other::new(0, name, self.settings.fresh());
        other.listed = false;
        other.place = Some((1, 0));
        self.add_new(other);
        self.other = self.last_number;
    }
    /// Give the text another name. The old one stays as the name of a file.
    pub(crate) fn rename(&mut self, name: Vec<u8>, listed: bool) -> Result<()> {
        if self.options.ex && !self.name.is_empty() && self.name != name {
            if let Some(known) = self.number_of(&name).filter(|&n| n != self.number) {
                let known = self.others.iter().position(|other| other.number == known);
                if known.is_some_and(|at| self.others[at].text.is_some()) {
                    return Err("Buffer with this name already exists");
                }
                known.map(|at| self.others.remove(at));
                if self
                    .others
                    .iter()
                    .all(|other| other.number < self.last_number)
                    && self.number < self.last_number
                {
                    self.last_number -= 1;
                }
            }
            let mut other = Other::new(0, &self.name, self.settings.fresh());
            other.listed = listed;
            other.place = Some((self.buffer.dot, self.cursor));
            self.tell_here("BufFilePre");
            self.add_new(other);
            self.other = self.last_number;
        } else {
            self.tell_here("BufFilePre");
        }
        self.name = name;
        self.tell_here("BufFilePost");
        Ok(())
    }
    /// Fail if the text of a file that a command writes is here too.
    pub(crate) fn not_loaded(&self, name: &[u8]) -> Result<()> {
        let number = self.number_of(name).filter(|&n| n != self.number);
        match number.and_then(|number| self.other_file(number)) {
            Some(Other { text: Some(_), .. }) => Err(LOADED),
            _ => Ok(()),
        }
    }
    /// Go to another folder. Measured: the files stay the ones that they were. The name of
    /// one in the new folder is what comes after that, and any other name is whole.
    pub(crate) fn change_folder(&mut self, path: &OsStr, force: bool) -> Result<()> {
        let whole = |name: &[u8], unsaved: bool| match recovery::key(name) {
            // The old folder is gone, and nobody can say where the file was.
            Err(_) if unsaved && !force && !name.is_empty() => Err(MODIFIED),
            whole => Ok(whole.ok().filter(|_| !name.is_empty())),
        };
        // Measured: a text that is no file keeps its name.
        let own_help = |name: &[u8]| name.starts_with(super::help::OWN);
        let fixed = |name: &[u8], kind: &[u8]| kind == b"nofile" || own_help(name);
        // The list of a folder is as much at its place as a file.
        let is_folder = |name: &[u8]| std::path::Path::new(OsStr::from_bytes(name)).is_dir();
        let own = match fixed(&self.name, self.value("buftype")) && !is_folder(&self.name) {
            true => None,
            false => whole(&self.name, self.buffer.modified())?,
        };
        let others = self.others.iter();
        let others = others.map(|other| {
            match fixed(&other.name, other.local.text("buftype")) && !is_folder(&other.name) {
                true => Ok(None),
                false => whole(&other.name, other.is_modified()),
            }
        });
        let others = others.collect::<Result<Vec<_>>>()?;
        let lists = self.argument_lists.values().flatten();
        let arguments = self.arguments.iter().chain(lists);
        let arguments = arguments.map(|name| whole(name, false));
        let arguments = arguments.collect::<Result<Vec<_>>>()?;
        std::env::set_current_dir(path)
            .map_err(|_| self.blame(path.as_bytes(), "Cannot change directory"))?;
        let here = std::env::current_dir().unwrap_or_default();
        let rename = |name: &mut Vec<u8>, whole: Option<Vec<u8>>| {
            if let Some(whole) = whole {
                let short = names::under(&whole, here.as_os_str().as_bytes(), b"");
                if short != whole || !name.starts_with(b"/") {
                    *name = short;
                }
            }
        };
        rename(&mut self.name, own);
        for (other, whole) in self.others.iter_mut().zip(others) {
            rename(&mut other.name, whole);
        }
        let lists = self.argument_lists.values_mut().flatten();
        for (name, whole) in self.arguments.iter_mut().chain(lists).zip(arguments) {
            rename(name, whole);
        }
        Ok(())
    }
    /// The commands of the command line have run, and autochdir counts from now on, unless
    /// some of them wait for the answers to a substitution.
    pub fn opened(&mut self) {
        if !self.waits() && !self.has_more() && std::mem::take(&mut self.opening) {
            self.follow_folder();
        }
    }
    /// Go to the folder of the file, as autochdir wants it.
    pub(crate) fn follow_folder(&mut self) {
        if self.opening || !self.flag("autochdir") || self.name.is_empty() {
            return;
        }
        if let Ok(whole) = recovery::key(&self.name) {
            let folder = std::path::Path::new(OsStr::from_bytes(&whole)).parent();
            // A folder that is not there stays where it is not.
            let _ = folder.map(|folder| self.change_folder(folder.as_os_str(), true));
        }
    }
    /// Make all arguments known files. The text that is here keeps its name, or has none.
    pub(crate) fn list_arguments(&mut self) {
        for name in self.arguments.clone() {
            self.expect(&name, None);
        }
    }
    /// A file that was in no list is in it again.
    pub(crate) fn list_again(&mut self, number: usize) {
        let other = self.others.iter_mut().find(|other| other.number == number);
        if let Some(other) = other.filter(|other| !other.listed) {
            other.listed = true;
            let name = other.name.clone();
            self.tell("BufAdd", &name, number);
        }
    }
    /// Put a name in the list.
    pub(crate) fn expect(&mut self, name: &[u8], place: Option<(usize, usize)>) {
        match self.number_of(name) {
            None => {
                let mut other = Other::new(0, name, self.settings.fresh());
                other.place = place;
                self.add_new(other);
            }
            Some(number) => {
                self.list_again(number);
                if let Some(other) = self.others.iter_mut().find(|o| o.number == number) {
                    other.place = place.or(other.place);
                }
            }
        }
    }

    /// The line that the cursor had in a file, or 1.
    pub(crate) fn last_row(&mut self, number: usize) -> usize {
        if number == self.number {
            return self.buffer.current().max(1);
        }
        let row = |editor: &mut Self| editor.buffer.current().max(1);
        self.within(number, row).unwrap_or_else(|| {
            let other = self.others.iter().find(|other| other.number == number);
            let place = other.and_then(|other| other.place);
            place.map_or(1, |(row, _)| row.max(1))
        })
    }
    /// :balt adds a file as :badd does, and makes it the alternate file.
    pub(crate) fn add_alternate(&mut self, args: &[u8]) -> Result<()> {
        self.add_buffer(args)?;
        let name = args.strip_prefix(b"+").map_or(args, |rest| {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            rest[digits..].trim_ascii_start()
        });
        let name = self.filename(name)?;
        let number = self.number_of(&name);
        self.set_alternate(number.filter(|&number| number != self.number));
        Ok(())
    }

    /// Fail in a window that keeps its file, as winfixbuf says.
    fn may_switch(&self, how: Leaving) -> Result<()> {
        if !self.previews {
            self.not_in_popup()?;
        }
        match self.flag("winfixbuf") && !how.force && !how.anyway {
            true => Err(FIXED),
            false => Ok(()),
        }
    }
    /// Decide whether the text stays when another file takes its place, or fail.
    fn parting(&mut self, how: Leaving) -> Result<bool> {
        self.can_leave()?;
        let shown = self.elsewhere.contains(&self.number);
        if self.runs_in(self.number) && !(shown || how.hide || self.hides(self.number)) {
            // Measured: the program goes on without a window where a ! is there.
            self.part_from_program(self.number, how.force)?;
        }
        let goes = self.farewell(self.number).is_some();
        if shown || !goes && (how.hide || self.hides(self.number)) {
            return Ok(true);
        }
        if how.hide {
            return Ok(false);
        }
        self.save_or_fail(how)?;
        Ok(false)
    }
    /// See to it that nothing is lost when the text goes away.
    fn save_or_fail(&mut self, how: Leaving) -> Result<()> {
        self.part_from_program(self.number, how.force)?;
        if how.force || !self.buffer.modified() {
            return Ok(());
        }
        let writes = how.write && self.flag("autowrite") || self.flag("autowriteall");
        if writes && !self.name.is_empty() {
            return self.save_and_part(&mut std::io::sink());
        }
        match self.asks_to_save(&mut std::io::sink())? {
            true => Ok(()),
            false => Err(MODIFIED),
        }
    }
    /// Save before a command leaves, closes, or replaces the text that is edited, or `all` of them
    /// because the editor ends. Every command that does both comes here, because a command of an
    /// event can change a text again, close the window, or go to another one. Nobody was asked
    /// about that, and a ! was not for it. So all is looked at again: with one text the command
    /// stops, and with all it goes on as :qall does. What `write` did not save, as :wq! with
    /// another name, is for the caller to judge.
    pub(crate) fn save_to_leave(
        &mut self,
        all: bool,
        out: &mut dyn Write,
        write: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let place = |editor: &Self| (editor.number, editor.window_id);
        let text = |editor: &Self| (editor.buffer.revision(), editor.buffer.what_is_saved());
        let before = (place(self), text(self));
        write(self, out)?;
        if all {
            return self.settle_all(Vec::new(), out);
        }
        if place(self) != before.0 {
            return Err("A command of an event went to another file or window");
        }
        match self.buffer.modified() && text(self) != before.1 {
            true => Err(MODIFIED),
            false => Ok(()),
        }
    }
    /// Save the text that is edited to its file, and leave it only if that has all of it.
    pub(crate) fn save_and_part(&mut self, out: &mut dyn Write) -> Result<()> {
        self.save_to_leave(false, out, |editor, out| editor.save(out))?;
        match self.buffer.modified() {
            true => Err(MODIFIED),
            false => Ok(()),
        }
    }
    /// See to it that no text is lost when the editor ends, or fail. The texts in `given`, each in
    /// the version that it had then, can go.
    pub(crate) fn settle_all(
        &mut self,
        given: Vec<(usize, u64)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.end_running(out)?;
        let here = given.contains(&(self.number, self.buffer.revision()));
        if self.asks_to_save_all(given, out)? {
            return Ok(());
        }
        if self.buffer.modified() && !here {
            let name = self.name.clone();
            return Err(self.blame_file(&name));
        }
        self.check_others(out)
    }
    /// The version of a text that is here.
    pub(crate) fn version_of(&self, number: usize) -> u64 {
        let other = || self.other_file(number)?.text.as_ref();
        match number == self.number {
            true => self.buffer.revision(),
            false => other().map_or(0, Buffer::revision),
        }
    }
    /// Whether there is nothing here yet, so that the next file takes this one's number.
    fn is_vacant(&self) -> bool {
        let shown = self.elsewhere.contains(&self.number);
        self.name.is_empty() && self.buffer.is_empty() && !self.buffer.modified() && !shown
    }

    /// Go to a file by its name, or read the one that is edited again.
    pub(crate) fn visit(&mut self, name: &[u8], how: Leaving, out: &mut dyn Write) -> Result<()> {
        let known = self.number_of(name);
        // A file has one name, however a command writes it.
        let name = known
            .and_then(|number| self.name_of(number))
            .unwrap_or(name);
        let name = name.to_vec();
        if known == Some(self.number) {
            // Neither hidden nor another window saves its text from being read again.
            self.save_or_fail(how)?;
            if self.phase().is_some() {
                // Measured: a file with that name takes the place of a terminal.
                let how = Leaving { force: true, ..how };
                self.new_buffer(how, true, out)?;
                return self.visit(&name, how, out);
            }
            self.back = Back::Text;
            if std::mem::take(&mut self.unlisted) {
                self.tell("BufAdd", &name, self.number);
            }
            return self.enter(self.number, &name, false, out);
        }
        // The file is known from now on, also when this one cannot be left.
        let keep = self.may_switch(how).and_then(|()| self.parting(how));
        let keep = keep.inspect_err(|_| self.mention(&name))?;
        self.back = if self.by_number {
            Back::Text
        } else {
            Back::Name
        };
        if let Some(number) = known {
            self.list_again(number);
        }
        self.enter(known.unwrap_or(0), &name, keep, out)?;
        self.unlisted = false;
        Ok(())
    }
    /// Go to a file by its number, also to the very start of its text.
    pub(crate) fn go_to_buffer(
        &mut self,
        number: usize,
        how: Leaving,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.turn_to(number, how, Back::Line, out)?;
        if self.place == TOP {
            self.arrive_at((1, 0));
        }
        Ok(())
    }

    fn turn_to(
        &mut self,
        number: usize,
        how: Leaving,
        back: Back,
        out: &mut dyn Write,
    ) -> Result<()> {
        if number == self.number {
            return Ok(());
        }
        let known = self.other_file(number).map(|other| other.name.clone());
        let name = known.ok_or_else(|| self.blame(number.to_string().as_bytes(), UNKNOWN))?;
        self.may_switch(how)?;
        let keep = self.parting(how)?;
        self.back = back;
        self.enter(number, &name, keep, out)
    }
    /// Put the cursor where it was in a file that is edited again.
    fn return_to(&mut self, (row, col): (usize, usize), back: Back) {
        self.arrive_at((row, col));
        if !self.flag("startofline") {
            return;
        }
        let col = match back {
            Back::Exact => return,
            Back::Line => 0,
            Back::Text | Back::Name => self.first_text(),
        };
        self.arrive_at((self.buffer.dot, col));
    }
    /// Make a file the one that is edited, and run the commands for that.
    fn enter(&mut self, number: usize, name: &[u8], keep: bool, out: &mut dyn Write) -> Result<()> {
        let mut opened = number;
        let result = self.enter_as(&mut opened, name, keep, out);
        // The commands of its events can have opened others meanwhile.
        self.opened = opened;
        result
    }
    /// The same, which tells the number of a file that is a new one.
    fn enter_as(
        &mut self,
        opened: &mut usize,
        name: &[u8],
        keep: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let number = *opened;
        let (before, old) = (self.number, self.name.clone());
        let there = |other: &Other| other.text.is_some();
        let mut here = self.other_file(number).is_some_and(there);
        let mut name = name.to_vec();
        let passed = std::mem::take(&mut self.parted) || self.first || self.showing;
        // Measured: a new text that the file takes the place of is not left.
        let vacant = number == 0 && self.is_vacant();
        let (mut number, mut keep) = (number, keep);
        if number == 0
            && !vacant
            && !name.is_empty()
            && self.awaits("BufNew") | self.awaits("BufAdd")
        {
            // Measured: a new file is known before the other one is left.
            self.add_new(Other::new(0, &name, self.settings.fresh()));
            number = self.last_number;
        }
        let last = !self.elsewhere.contains(&before) && self.awaits("BufWinLeave");
        if before != number && !passed && !vacant && (last || self.awaits("BufLeave")) {
            let saved = !self.buffer.modified();
            name = self.fire_before("BufLeave", &old, &name, out)?;
            if last && self.number == before {
                name = self.fire_before("BufWinLeave", &old, &name, out)?;
            }
            keep |= self.is_new_loss(before, saved);
            if number == 0 {
                number = self.number_of(&name).unwrap_or(0);
            }
            here = self.other_file(number).is_some_and(there);
        }
        *opened = number;
        let gone = number != 0 && number != self.number && self.other_file(number).is_none();
        match number == self.number && before != number || gone {
            // The commands went there themselves, and to read it again would lose what they did.
            // Measured: the file is not entered again, and neither is one that they wiped out.
            true => {
                self.back = Back::default();
                return Ok(());
            }
            false => self.take_file(number, &name, keep, out)?,
        }
        let taken = self.number;
        if number == 0 {
            *opened = self.number_of(&name).unwrap_or(taken);
        }
        // Where the cursor goes is known, and a command can take it elsewhere.
        let name = self.name.clone();
        let entered = !self.showing && before != self.number;
        if !name.is_empty() && (entered || !here) {
            if let Ok(level) = usize::try_from(self.signed("foldlevelstart")) {
                self.set_fold_level(level);
            }
        }
        if here && entered {
            // Measured: the options of the window are set again.
            self.follow_modelines(true, out)?;
        }
        let read = std::mem::take(&mut self.events.read);
        // Measured: a text that is no file is not read again.
        let stays = !here && !name.is_empty() && self.value("buftype") == b"nofile";
        if stays && !self.showing {
            let result = self.with_place(|editor| editor.fire("BufEnter", &name, out));
            return self.go_on_after(result, out);
        }
        if !here && !name.is_empty() && !read {
            let new = self.disk == Disk::Missing;
            let event = if new { "BufNewFile" } else { "BufReadPost" };
            let clean = !self.buffer.modified();
            let result = self.with_place(|editor| editor.fire(event, &name, out));
            if clean && self.number == taken {
                // Measured: what its commands put there is not a change of the user's.
                self.set_flag("modified", false);
            }
            self.go_on_after(result, out)?;
            // The commands can have gone to another file.
            if self.number == taken {
                self.follow_modelines(false, out)?;
            }
        }
        if self.number == taken {
            self.inherit_keymap(out)?;
        }
        // A window has the file already, and says when it is entered.
        if !self.showing && (before != self.number || !here) {
            self.entered(out)?;
        }
        Ok(())
    }
    /// Whether commands for an event left text that is not saved, and that nobody was asked
    /// about: they went to another file than this one, or changed this one, which was saved.
    pub fn is_new_loss(&self, number: usize, saved: bool) -> bool {
        self.buffer.modified() && (saved || self.number != number)
    }
    /// Run the commands for a file that is in the window now. Measured: at the start the window
    /// comes first, and only the first file is entered.
    pub fn entered(&mut self, out: &mut dyn Write) -> Result<()> {
        self.inherit_keymap(out)?;
        let name = self.name.clone();
        let events: &[&str] = match (self.first, self.elsewhere.is_empty()) {
            (true, true) => &["BufWinEnter", "BufEnter"],
            (true, false) => &["BufWinEnter"],
            _ => &["BufEnter", "BufWinEnter"],
        };
        let result = self.with_place(|editor| {
            let mut events = events.iter();
            events.try_for_each(|event| editor.fire(event, &name, out))
        });
        self.go_on_after(result, out)
    }
    /// Measured: the file is here, and what comes after its command runs though a command for an
    /// event threw something, unless a :try waits for that.
    fn go_on_after(&mut self, result: Result<()>, out: &mut dyn Write) -> Result<()> {
        match result {
            Err(super::script::THROWN) if self.trying == 0 => {
                self.report(super::script::THROWN, out)
            }
            result => result,
        }
    }
    /// Run commands with the cursor where it goes, and keep the place that they leave it at.
    pub(crate) fn with_place(&mut self, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let before = (self.buffer.dot, self.cursor);
        let state = (self.typed, self.moved, self.jumped, self.loaded);
        let went = self.went.take();
        let result = run(self);
        self.went = match (self.buffer.dot, self.cursor) == before {
            true => went,
            false => Some((self.buffer.dot, Some(self.cursor))),
        };
        (self.typed, self.moved, self.jumped, self.loaded) = state;
        result
    }
    fn take_file(
        &mut self,
        number: usize,
        name: &[u8],
        keep: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let back = std::mem::take(&mut self.back);
        self.can_leave()?;
        self.quiet = true;
        let there = self
            .other_file(number)
            .is_some_and(|other| other.text.is_some());
        if there {
            self.make_room(number, name, keep);
            self.follow_folder();
            self.loaded = true;
            self.landed = None;
            // Measured: Vim looks whether the file is another one when it is entered.
            self.unsure = self.ask;
            // Another window that shows the file has its own place there.
            match self.place.filter(|_| !self.elsewhere.contains(&number)) {
                Some(place) => self.return_to(place, back),
                None => {
                    self.arrive_at((1, 0));
                    if back != Back::Line {
                        self.arrive_at((1, self.first_text()));
                    }
                }
            }
            self.note = self.describe();
            return Ok(());
        }
        // Vim's reference manual, BufReadPre and BufReadCmd: the file is the one that is edited
        // then, and its text is not here yet.
        let command = !name.is_empty() && self.awaits_for("BufReadCmd", name);
        let kind = match self.other_file(number) {
            Some(other) => other.local.text("buftype"),
            None if number == self.number => self.value("buftype"),
            None => b"",
        };
        let first = !name.is_empty() && kind != b"nofile" && self.awaits("BufReadPre");
        let first = command || first && Disk::now(name) != Disk::Missing;
        let fresh = first && number != self.number;
        if fresh {
            self.make_room(number, name, keep);
            if self.uncopied {
                self.set_flag("swapfile", false);
            }
        }
        if fresh || command {
            self.load(name, Vec::new(), self.fresh_form());
            self.disk = Disk::Refused;
        }
        let number = if fresh { self.number } else { number };
        let told = first && !fresh && self.here().is_some();
        if told {
            self.tell("BufUnload", name, number);
        }
        if first {
            let event = if command { "BufReadCmd" } else { "BufReadPre" };
            let arguments = super::value::Value::Text(self.forced_text());
            let coming = super::coming::Coming {
                event,
                file: name.to_vec(),
                number,
                values: vec![("cmdarg", arguments)],
                about: None,
            };
            self.run_coming(out)?;
            let result = self.with_place(|editor| editor.run_with(&coming, out));
            if self.number != number || command {
                self.events.read = true;
                if self.number == number {
                    self.disk = Disk::Unread;
                    self.buffer.saved();
                }
                return result;
            }
            result?;
        }
        let mut options = match self.other_file(number) {
            Some(other) if !other.unused => {
                self.without_comparison(other.local.clone(), other.window)
            }
            None if number == self.number => self.local(),
            _ => self.settings.fresh(),
        };
        let asked = self.forced.binary;
        // The option of the file that is left says nothing about this one.
        self.forced.binary = asked.or(Some(options.flag("binary").unwrap_or(false)));
        let own_help = self.own_help(name);
        // Read it first: a file that cannot be read leaves the text as it is.
        let disk = Disk::now(name);
        let readonly = std::mem::replace(&mut self.options.readonly, self.settings.only_read);
        let listing = self.list_folder(name);
        let read = match name {
            _ if listing.is_some() => Ok(None),
            _ if options.text("buftype") == b"nofile" || own_help.is_some() => Ok(None),
            b"" => Ok(None),
            _ => self.read(name, true, false, out).map(Some),
        };
        // What reading it found: whether the file can be written.
        let only_read = std::mem::replace(&mut self.options.readonly, readonly);
        self.forced.binary = asked;
        let mut reading = read.inspect_err(|_| {
            if fresh {
                self.disk = Disk::Refused;
            }
        })?;
        if self.uncopied || listing.is_some() {
            options.flags.insert("swapfile", false);
        }
        let answer = match &reading {
            Some(_) if number == self.number && self.recovery.marked == name => Answer::Edit,
            Some(reading) => self
                .answer_for(name, &reading.data, &options)
                .inspect_err(|_| self.mention(name))?,
            None => Answer::Edit,
        };
        if let Some(flags) = reading.as_mut().and_then(|reading| reading.flags.as_mut()) {
            if answer == Answer::OnlyRead && !flags.starts_with(" [RO]") {
                flags.insert_str(0, " [RO]");
            }
        }
        let again = !fresh && number == self.number && self.here().is_some();
        let most = self.signed("undoreload");
        let before = again.then(|| self.buffer.past(most));
        if again && !told {
            self.tell("BufUnload", name, number);
        }
        if !fresh {
            self.make_room(number, name, keep);
        }
        if self.uncopied {
            // Measured: also for one that was known before, but not for a text that is here.
            self.set_flag("swapfile", false);
        }
        self.went = None;
        self.open_known(name);
        let (data, form) = match &mut reading {
            Some(reading) => (std::mem::take(&mut reading.data), reading.form),
            None => {
                let text = own_help.unwrap_or_default().as_bytes();
                let listed = listing.as_ref().map(|(_, text)| &text[..]);
                (listed.unwrap_or(text).to_vec(), self.fresh_form())
            }
        };
        self.load(name, data, form);
        if listing.is_some() {
            self.set_flag("swapfile", false);
        }
        if let Some(on) = asked {
            self.set_binary(on);
        }
        if let Some(reading) = &reading {
            // Saving a text that lacks some of the file would lose that. Measured: reading a
            // file decides this, whatever was set before.
            let only = only_read || answer == Answer::OnlyRead || reading.lossy;
            self.set_flag("readonly", only);
            self.buffer.lossy = reading.lossy;
        }
        if self.asker.is_some() {
            // From now on another editor asks, and this one does not.
            self.mark_open();
        }
        match before.flatten() {
            Some(past) => self.buffer.follow(past, self.place),
            None => self.read_changes(name),
        }
        if !again {
            self.take_known_marks(name);
        }
        self.disk = match own_help {
            Some(_) => Disk::Unread,
            None => disk,
        };
        self.buffer.filed = reading.is_some() && matches!(disk, Disk::File(..));
        if let Some(reading) = reading.as_ref().filter(|reading| !reading.lossy) {
            self.is_in_file(name, reading.form);
        }
        self.follow_folder();
        let name = &self.name.clone()[..];
        if let Some(Reading {
            size,
            flags: Some(flags),
            ..
        }) = reading
        {
            self.tell_file(name, &flags, (self.buffer.len(), size), "");
        }
        // Measured: the very start of a text is no place to go back to, but for :buffer. Without
        // a startup file of its own Vim goes to the exact place, unless that is no further than
        // the first text.
        let line = self.buffer.line(1).unwrap_or_default();
        let start = line.iter().take_while(|b| b.is_ascii_whitespace()).count();
        let below = self.place.is_some_and(|place| place > (1, start));
        let back = if self.explains && below {
            Back::Exact
        } else {
            back
        };
        let known = |place: &_| !self.silent() && Some(*place) != TOP && back != Back::Name;
        match self.place.filter(known) {
            Some(place) => self.return_to(place, back),
            // POSIX ex: without a screen the last line is the current one.
            None if !self.ask => {
                self.buffer.focus(self.buffer.len());
                self.cursor = self.first_text();
            }
            None => {
                self.buffer.focus(1);
                let line = self.buffer.line(1).unwrap_or_default();
                let blanks = line.iter().take_while(|b| b.is_ascii_whitespace());
                self.cursor = blanks.count().min(line.len().saturating_sub(1));
            }
        }
        if let Some((listing, _)) = listing {
            self.show_folder(name, listing);
        } else {
            self.listings.remove(&self.number);
        }
        self.drop_listings();
        if answer == Answer::Recover {
            self.recover(name, true)?;
            self.note = "Recovery completed. Look at the text before you save it.".into();
        }
        Ok(())
    }
    /// Put the cursor where it was, or where a command wants it.
    pub(crate) fn arrive_at(&mut self, (row, col): (usize, usize)) {
        self.buffer.focus(row);
        self.cursor = if self.buffer.dot == row { col } else { 0 };
        self.went = Some((self.buffer.dot, Some(self.cursor)));
        self.moved = true;
    }

    /// Put the file that is edited with the others, and take one of them or a new one in its
    /// place, whose text is not read here.
    pub(crate) fn make_room(&mut self, number: usize, name: &[u8], keep: bool) {
        if let Some((row, col)) = self.here().filter(|_| self.options.ex) {
            let _ = self.buffer.mark(b'"', row, col);
        }
        if number == self.number {
            self.leave_jump(self.buffer.dot, self.cursor);
            self.place = self.here();
            self.left = self.loosen();
            return;
        }
        let known = self.others.iter().position(|other| other.number == number);
        if !self.is_vacant() {
            self.leave_jump(self.buffer.dot, self.cursor);
        }
        if keep && self.buffer.modified() {
            // The copy has everything, though no key makes a new one while it is hidden.
            let _ = self.settle_copy();
        }
        let next = match known {
            Some(at) => self.others.remove(at),
            None if self.is_vacant() => {
                self.place = None;
                if !name.is_empty() {
                    if !self.first && self.events.passing != Some(self.number) {
                        // Measured: the text without a name is told to go away.
                        let events = ["BufUnload", "BufDelete", "BufWipeout"];
                        (events.iter()).for_each(|event| self.tell(event, b"", self.number));
                    }
                    // It is a file of its own from now on.
                    if self.events.passing.take().is_none() && !self.first {
                        self.tell_new_file(name, self.number, true);
                    }
                }
                self.name = name.to_vec();
                // Measured: what :setlocal gave the text without a name goes with it.
                self.set_local_of_file(self.settings.fresh());
                self.buffer.before_binary = None;
                if !self.first {
                    // And so do its mappings and its variables.
                    self.maps.forget(self.number);
                    self.keymaps.remove(&self.number);
                    self.scopes.borrow_mut().remove(&(b'b', self.number));
                }
                return;
            }
            None => {
                self.last_number += 1;
                self.tell_new_file(name, self.last_number, true);
                Other::new(self.last_number, name, self.settings.fresh())
            }
        };
        if let Some((row, _)) = self.here() {
            self.left_at.insert(self.number, row);
        }
        let mut left = self.stash(keep);
        if left.local.text("buftype") == b"quickfix" && !self.elsewhere.contains(&left.number) {
            left.listed = false;
        }
        let goes = match left.local.text("bufhidden") {
            _ if keep => None,
            b"delete" => Some(Deletion::Delete),
            b"wipe" => Some(Deletion::Wipe),
            _ => None,
        };
        let number = left.number;
        self.other = left.number;
        if !self.elsewhere.contains(&left.number) && self.homes.is_empty() {
            let event = if keep { "BufHidden" } else { "BufUnload" };
            self.tell(event, &left.name, left.number);
        }
        self.add(left);
        self.adopt(next);
        let at = self.others.iter().position(|other| other.number == number);
        if let (Some(at), Some(what)) = (at, goes) {
            self.empty_other(at, what);
        }
    }
    /// Where the cursor is, if there is a text.
    fn here(&self) -> Option<(usize, usize)> {
        // A file of the argument list whose text nobody has wanted yet has no place.
        let known = self.name.is_empty() || self.disk != Disk::Unread || !self.buffer.is_empty();
        known.then_some((self.buffer.dot.max(1), self.cursor))
    }
    /// A window closed without the cursor: its options are those of the file from now on.
    pub fn leave_options(&mut self, file: usize, window: usize, options: &Local) {
        if let Some(other) = self.others.iter_mut().find(|other| other.number == file) {
            other.local.take(options);
            other.window = window;
        }
    }
    /// Take the file that is edited out of the editor.
    fn stash(&mut self, keep: bool) -> Other {
        let left = match keep {
            true => Left::default(),
            false => self.loosen(),
        };
        self.buffer.end_loan();
        let place = self.here();
        // Nothing is left of a text without a name.
        let vacant = !keep && self.name.is_empty();
        let mut next = Buffer::default();
        next.succeed(&mut self.buffer, self.visiting);
        let old = std::mem::replace(&mut self.buffer, next);
        Other {
            number: self.number,
            listed: !self.unlisted && !vacant,
            name: std::mem::take(&mut self.name),
            text: keep.then_some(old),
            left,
            place,
            apart: false,
            disk: std::mem::take(&mut self.disk),
            known: std::mem::take(&mut self.known),
            recovery: match keep {
                true => std::mem::take(&mut self.recovery),
                false => {
                    self.recovery = Default::default();
                    Default::default()
                }
            },
            local: self.local(),
            unused: false,
            window: self.window_id,
        }
    }
    /// Make another file the one that is edited.
    fn adopt(&mut self, next: Other) {
        self.toggle = false;
        self.apart = next.apart && next.text.is_none();
        self.number = next.number;
        self.unlisted = !next.listed;
        self.name = next.name;
        self.disk = next.disk;
        self.known = next.known;
        self.recovery = next.recovery;
        self.place = next.place;
        self.left = next.left;
        // Vim asks about the files that are left until the last one was open.
        self.all_seen |= self.arguments.len() > 1 && self.arguments.last() == Some(&self.name);
        if let Some(mut text) = next.text {
            text.succeed(&mut self.buffer, self.visiting);
            self.buffer = text;
        }
        let local = match next.unused {
            true => self.settings.fresh(),
            false => self.without_comparison(next.local, next.window),
        };
        self.set_local_of_file(local);
    }
    /// Name the places in the text by their rows, because the text goes away.
    fn loosen(&mut self) -> Left {
        self.settle_entries_in(self.number);
        let number = self.number;
        let lists = || {
            self.jumps
                .iter()
                .chain(self.trails.values().flat_map(|trail| &trail.0))
        };
        let own = lists().filter(|jump| jump.file == number);
        let ids = own.filter_map(|jump| match jump.line {
            Spot::Line(id) => Some(id),
            Spot::Row(_) => None,
        });
        let rows = self.buffer.rows_of(ids);
        let lists = lists_of(&mut self.jumps, &mut self.trails);
        for list in lists {
            list.retain_mut(|jump| match jump.line {
                Spot::Line(id) if jump.file == number => match rows.get(&id) {
                    Some(row) => {
                        jump.line = Spot::Row(*row);
                        true
                    }
                    None => false,
                },
                _ => true,
            });
        }
        self.buffer.leave()
    }
    /// Name places by their lines again, after the text was read.
    pub(crate) fn fasten(&mut self) {
        let left = std::mem::take(&mut self.left);
        self.buffer.take_back(&left);
        let (number, buffer) = (self.number, &mut self.buffer);
        let lists = lists_of(&mut self.jumps, &mut self.trails);
        for jump in lists.flatten().filter(|jump| jump.file == number) {
            if let Spot::Row(row) = jump.line {
                if let Some(id) = buffer.line_id(row.min(buffer.len())) {
                    buffer.follow_line(id);
                    jump.line = Spot::Line(id);
                }
            }
        }
        self.follow_loaded();
    }

    /// Remember where a jump came from. Each line is in the list once.
    pub fn leave_jump(&mut self, row: usize, col: usize) {
        if self.jumping || !self.ask {
            return;
        }
        // A file without a line has a place all the same, until it has its first line.
        let id = self.buffer.line_id(row);
        if id.is_none() && !self.buffer.is_empty() {
            return;
        }
        id.inspect(|&id| self.buffer.follow_line(id));
        let line = id.map_or(Spot::Row(1), Spot::Line);
        let (file, first) = (self.number, self.buffer.line_id(1).map(Spot::Line));
        self.jumps.retain_mut(|jump| {
            if let (true, Spot::Row(_), Some(Spot::Line(id))) =
                (jump.file == file, jump.line, first)
            {
                self.buffer.follow_line(id);
                jump.line = Spot::Line(id);
            }
            jump.file != file || jump.line != line
        });
        self.jumps.push(Jump { file, line, col });
        // Vim's reference manual, jumplist: it keeps 100.
        let extra = self.jumps.len().saturating_sub(100);
        self.jumps.drain(..extra);
    }
    /// Give the jumps whose lines went away the lines in their place, each of which is in the
    /// list once. Returns how far from the end a place is that was so far from it before.
    pub fn settle_jumps(&mut self, mut back: usize) -> usize {
        let file = self.number;
        let mut changed = false;
        for jump in self.jumps.iter_mut().filter(|jump| jump.file == file) {
            if let Spot::Line(id) = jump.line {
                let heir = self.buffer.heir(id);
                changed |= heir != id;
                jump.line = Spot::Line(heir);
            }
        }
        if changed {
            for at in (0..self.jumps.len()).rev() {
                let jump = &self.jumps[at];
                let mut later = self.jumps[at + 1..].iter();
                if later.any(|other| (other.file, other.line) == (jump.file, jump.line)) {
                    if self.jumps.len() - at < back {
                        back -= 1;
                    }
                    self.jumps.remove(at);
                }
            }
        }
        back
    }
    /// The file, the row, and the column of a place in the jump list.
    pub fn jump(&self, at: usize) -> Option<(usize, usize, usize)> {
        let jump = self.jumps.get(at)?;
        let row = match jump.line {
            Spot::Row(row) => row,
            Spot::Line(id) if jump.file == self.number => self.buffer.position(id)?,
            Spot::Line(id) => {
                let text = self.other_file(jump.file)?.text.as_ref()?;
                text.position(id)?
            }
        };
        Some((jump.file, row, jump.col))
    }
    pub fn count_jumps(&self) -> usize {
        self.jumps.len()
    }
    /// Go to a place in another file.
    pub fn jump_to(
        &mut self,
        file: usize,
        place: Option<(usize, usize)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.jumping = place.is_some();
        let how = Leaving {
            write: true,
            ..Default::default()
        };
        let known = file.checked_sub(KNOWN).and_then(|_| self.name_of(file));
        let name = known.map(|name| {
            let here = std::env::current_dir().unwrap_or_default();
            names::under(name, here.as_os_str().as_bytes(), b"")
        });
        let number = name
            .as_ref()
            .map_or(Some(file), |name| self.number_of(name));
        let back = if self.jumping {
            Back::Exact
        } else {
            Back::Text
        };
        let result = match (number, &name) {
            (None, Some(name)) => self.visit(name, how, out),
            (number, _) => self.turn_to(number.unwrap_or(file), how, back, out),
        };
        self.jumping = false;
        result?;
        if let Some(place) = place {
            self.arrive_at(place);
        }
        Ok(())
    }
    /// The file and the place of a mark with an uppercase name that is in another file.
    pub fn far_mark(&self, key: u8) -> Option<(usize, (usize, usize))> {
        if self.buffer.marks.contains_key(&key) {
            return None;
        }
        let known = || {
            let (name, row, col) = self.known_mark(key)?;
            let at = self.session.files.iter().position(|file| file == name)?;
            Some((KNOWN + at, (*row, *col)))
        };
        if !key.is_ascii_uppercase() {
            return known();
        }
        let found = self.others.iter().find_map(|other| {
            let place = match &other.text {
                Some(text) => text.marked(key).ok()?,
                None => {
                    let mark = other.left.marks.iter().find(|mark| mark.0 == key)?;
                    (mark.1, mark.2)
                }
            };
            Some((other.number, place))
        });
        found.or_else(known)
    }
    /// Start the list of jumps with those of another session.
    pub(crate) fn start_jumps<'a>(
        &mut self,
        places: impl Iterator<Item = &'a (Vec<u8>, usize, usize)>,
    ) {
        let files = &self.session.files;
        let jumps = places.filter_map(|(name, row, col)| {
            let at = files.iter().position(|file| file == name)?;
            let (file, line, col) = (KNOWN + at, Spot::Row(*row), *col);
            Some(Jump { file, line, col })
        });
        self.jumps = jumps.collect();
    }
    /// The number of the file that is about to have its text stands for it from now on.
    fn open_known(&mut self, name: &[u8]) {
        let Ok(name) = recovery::key(name) else {
            return;
        };
        let files = &self.session.files;
        let Some(at) = files.iter().position(|file| *file == name) else {
            return;
        };
        let lists = lists_of(&mut self.jumps, &mut self.trails);
        for jump in lists.flatten().filter(|jump| jump.file == KNOWN + at) {
            jump.file = self.number;
        }
    }
    /// Give the text the marks that it had in another session, unless it was open in this one.
    /// A user without a startup file of his own starts where he was: Vim's reference manual,
    /// last-position-jump, which leaves out messages that are written anew each time.
    fn take_known_marks(&mut self, name: &[u8]) {
        if self.buffer.marks.contains_key(&b'"') {
            return;
        }
        for (key, row, col) in self.known_marks(name) {
            let _ = self.buffer.mark(key, row, col);
        }
        let anew = [
            &b"COMMIT_EDITMSG"[..],
            b"MERGE_MSG",
            b"TAG_EDITMSG",
            b"git-rebase-todo",
        ];
        if self.explains && self.ask && !anew.iter().any(|end| name.ends_with(end)) {
            let last = self.buffer.marks.contains_key(&b'"');
            let last = last.then(|| self.buffer.marked(b'"').ok()).flatten();
            self.place = self.place.or(last);
        }
    }
    /// The files that were open in this session, the one that is edited first, with their
    /// marks and where the cursor was last.
    pub(crate) fn places_of_files(&self) -> Vec<(Vec<u8>, Vec<(u8, usize, usize)>)> {
        let mut all = Vec::new();
        let mut add = |name: &[u8], here: Option<(usize, usize)>, mut marks: Vec<_>| {
            if let Some((row, col)) = here {
                marks.retain(|mark: &(u8, usize, usize)| mark.0 != b'"');
                marks.insert(0, (b'"', row, col));
            }
            let seen = marks.iter().any(|mark| mark.0 == b'"');
            if let (true, Ok(name)) = (seen && !name.is_empty(), recovery::key(name)) {
                all.push((name, marks));
            }
        };
        if self.aside.is_none() {
            add(&self.name, self.here(), self.buffer.mark_rows());
        }
        for other in self.others.iter().rev() {
            match &other.text {
                Some(text) => add(&other.name, other.place, text.mark_rows()),
                None => add(&other.name, None, other.left.marks.clone()),
            }
        }
        all
    }
    /// Where the jumps came from, the last one first.
    pub(crate) fn places_of_jumps(&self) -> Vec<(Vec<u8>, usize, usize)> {
        let jumps = (0..self.jumps.len()).rev().filter_map(|at| self.jump(at));
        let named = jumps.filter_map(|(file, row, col)| {
            let name = self.name_of(file).filter(|name| !name.is_empty())?;
            Some((recovery::key(name).ok()?, row, col))
        });
        named.collect()
    }
    /// A mark with an uppercase name is in one file.
    pub fn forget_far_marks(&mut self, which: impl Fn(u8) -> bool) {
        for other in &mut self.others {
            let gone = |key: u8| key.is_ascii_uppercase() && which(key);
            other.left.marks.retain(|mark| !gone(mark.0));
            if let Some(text) = &mut other.text {
                text.forget_marks(gone);
            }
        }
        self.forget_known_marks(which);
    }

    /// The numbers of the files that :ls lists.
    pub(crate) fn listed(&self) -> Vec<usize> {
        let others = self.others.iter().filter(|other| other.listed);
        let mut all: Vec<_> = others.map(|other| other.number).collect();
        if !self.unlisted {
            all.push(self.number);
        }
        all.sort_unstable();
        all
    }
    /// The files whose text is here.
    pub(crate) fn loaded(&self) -> Vec<usize> {
        let others = self.others.iter().filter(|other| other.text.is_some());
        let mut all: Vec<_> = others.map(|other| other.number).collect();
        all.push(self.number);
        all.sort_unstable();
        all
    }
    /// The file that a command goes to from the one that is edited.
    pub(crate) fn step_to(&mut self, step: Step, count: usize) -> Result<usize> {
        if matches!(step, Step::Modified) {
            let modified = |other: &&Other| other.listed && other.is_modified();
            let mut after = self.others.iter().filter(|o| o.number > self.number);
            let found = after.find(modified).map(|other| other.number);
            let own = (!self.unlisted && self.buffer.modified()).then_some(self.number);
            let before = self.others.iter().find(modified).map(|other| other.number);
            return found.or(before).or(own).ok_or("No modified buffer found");
        }
        let all = self.listed();
        if all.is_empty() {
            return Err(NOT_LISTED);
        }
        let steps = (count % all.len()) as isize;
        // A file that is not listed is between two that are.
        let after = all.partition_point(|&n| n < self.number) as isize;
        let known = all.get(after as usize) == Some(&self.number);
        let at = match step {
            Step::First => return Ok(all[0]),
            Step::Last => return Ok(all[all.len() - 1]),
            Step::Next if known => after + steps,
            Step::Next => after + steps - 1,
            _ => after - steps,
        };
        Ok(all[at.rem_euclid(all.len() as isize) as usize])
    }
    /// The number of the file that an argument names: a number, # or %, or a name or a part
    /// of one.
    pub(crate) fn named_buffer(&mut self, arg: &[u8]) -> Result<usize> {
        match arg {
            b"%" => return Ok(self.number),
            // Without another file this one stays.
            b"#" => return Ok(self.alternate().unwrap_or(self.number)),
            _ => {}
        }
        if arg.iter().all(u8::is_ascii_digit) {
            let number = number(&mut &arg[..])?.unwrap_or(0);
            return match self.name_of(number) {
                Some(_) => Ok(number),
                None => Err(self.blame(arg, UNKNOWN)),
            };
        }
        let name = self.filename(arg)?;
        if let Some(number) = self.number_of(&name) {
            return Ok(number);
        }
        match self.named_like(&name, &self.listed()) {
            Ok(Some(number)) => Ok(number),
            Ok(None) => Err(self.blame(arg, "No matching buffer")),
            Err(error) => Err(self.blame(arg, error)),
        }
    }
    /// The only one of some files whose name fits a pattern: Vim's reference manual, bufname().
    /// Fails if there are several.
    pub(crate) fn named_like(&self, pattern: &[u8], numbers: &[usize]) -> Result<Option<usize>> {
        // A match at the end of a name counts more than one at its start, and that more than
        // one in its middle. The folders before a name count too.
        let mut all: Vec<(&[u8], Vec<u8>, usize)> = Vec::new();
        for &number in numbers {
            let known = self.name_of(number).unwrap_or_default();
            if !known.is_empty() {
                all.push((known, recovery::key(known).unwrap_or_default(), number));
            }
        }
        let body = pattern.strip_prefix(b"^").unwrap_or(pattern);
        let tied = body.len() < pattern.len();
        let start = body.len();
        let body = match body {
            [.., b'\\', b'$'] => body,
            _ => body.strip_suffix(b"$").unwrap_or(body),
        };
        let ended = body.len() < start;
        for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
            if before && tied || after && ended {
                continue;
            }
            let star = |on: bool| if on { &b"*"[..] } else { b"" };
            let whole = [star(before), body, star(after)].concat();
            let fits = |name: &[u8]| super::events::fits_all(&whole, name);
            let mut found = all.iter().filter(|(own, full, _)| fits(own) || fits(full));
            match (found.next(), found.next()) {
                (Some(&(.., number)), None) => return Ok(Some(number)),
                (Some(_), Some(_)) => return Err("More than one match"),
                _ => {}
            }
        }
        Ok(None)
    }
    /// The buffer that a command goes to, from its argument or the number before it.
    pub(crate) fn wanted_buffer(&mut self, count: Option<usize>, arg: &[u8]) -> Result<usize> {
        match (arg, count) {
            (b"", None) => Ok(self.number),
            (b"", Some(number)) => self.named_buffer(number.to_string().as_bytes()),
            _ => self.named_buffer(arg),
        }
    }

    /// :ls, with the files that are not listed too if `all` is set, or only with those that
    /// all of the flags are for.
    pub(crate) fn list_buffers(
        &mut self,
        all: bool,
        flags: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut lines = Vec::new();
        let mut line = |number: usize, state: [bool; 7], name: &[u8], row: usize| {
            let [listed, current, loaded, shown, modified, readonly, fixed] = state;
            let phase = self.phase_of(number);
            let runs = phase.is_some_and(|phase| phase != super::Phase::Over);
            let wanted = |flag: &u8| match flag {
                b'+' => modified,
                b'-' => fixed,
                b'=' => readonly,
                b'a' => shown,
                b'h' => loaded && !shown,
                b'u' => !listed,
                b'%' => current,
                b'#' => number == self.other,
                b'R' => runs,
                b'F' => phase.is_some() && !runs,
                b'?' => phase.is_some() && !self.has_program_in(number),
                _ => true,
            };
            if !(all || listed || flags.contains(&b'u')) || !flags.iter().all(wanted) {
                return;
            }
            if !self.sifts(name) {
                return;
            }
            let mark = |on: bool, flag: char| if on { flag } else { ' ' };
            let mut text = format!(
                "{number:3}{}{}{}{}{} \"",
                mark(!listed, 'u'),
                match current {
                    true => '%',
                    false => mark(number == self.other, '#'),
                },
                match (shown, loaded) {
                    (true, _) => 'a',
                    (_, true) => 'h',
                    _ => ' ',
                },
                match (phase, fixed) {
                    _ if runs => 'R',
                    (Some(_), _) if !self.has_program_in(number) => '?',
                    (Some(_), _) => 'F',
                    (_, true) => '-',
                    _ => mark(readonly, '='),
                },
                mark(modified && !runs, '+'),
            )
            .into_bytes();
            text.extend(super::without_controls(self.called(number)));
            if let Some(state) = self.terminal_state(number) {
                text.extend([b" [", &state[..], b"]"].concat());
            }
            text.push(b'"');
            let width = String::from_utf8_lossy(&text).chars().count();
            text.resize(text.len() + 40usize.saturating_sub(width).max(1), b' ');
            text.extend(format!("line {row}\n").bytes());
            lines.push((number, text));
        };
        for other in &self.others {
            let state = [
                other.listed,
                false,
                other.text.is_some(),
                self.elsewhere.contains(&other.number),
                other.is_modified(),
                other.text.is_some() && other.local.is_readonly(),
                other.text.is_some() && other.local.flag("modifiable") == Some(false),
            ];
            let apart = other.apart || self.elsewhere.contains(&other.number);
            let place = other.place.filter(|_| !apart);
            let row = place.map(|place| place.0);
            let known = self.left_at.get(&other.number).copied();
            // A window that was never left has its cursor at the start.
            let first = usize::from(self.elsewhere.contains(&other.number));
            let row = row.or(known).unwrap_or(0).max(first);
            line(other.number, state, &other.name, row);
        }
        let state = [
            !self.unlisted,
            true,
            true,
            true,
            self.buffer.modified(),
            self.options.readonly,
            !self.flag("modifiable"),
        ];
        line(self.number, state, &self.name, self.buffer.dot.max(1));
        lines.sort_by_key(|line| line.0);
        self.table = true;
        for (_, text) in lines {
            out.write_all(&seen(&text)).map_err(|_| WRITE)?;
        }
        Ok(())
    }

    /// :badd, whose argument can start with +N for the line.
    pub(crate) fn add_buffer(&mut self, args: &[u8]) -> Result<()> {
        let (row, name) = match args.strip_prefix(b"+") {
            Some(mut rest) => (number(&mut rest)?, rest.trim_ascii_start()),
            None => (None, args),
        };
        if name.is_empty() {
            return Err("Argument required");
        }
        let name = self.filename(name)?;
        self.expect(&name, row.map(|row| (row, 0)));
        Ok(())
    }

    /// :bd, :bw, and :bun.
    pub(crate) fn delete_buffers(
        &mut self,
        what: Deletion,
        force: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        self.can_leave()?;
        let mut numbers = Vec::new();
        let mut wrong = Ok(());
        for word in words(args) {
            match self.named_buffer(word) {
                Ok(number) => numbers.push(number),
                Err(error) => {
                    wrong = Err(error);
                    break;
                }
            }
        }
        match range {
            Some((lo, hi)) if args.is_empty() => {
                let mut all: Vec<_> = self.others.iter().map(|other| other.number).collect();
                all.push(self.number);
                all.sort_unstable();
                if !all.iter().any(|n| (lo..=hi).contains(n)) {
                    let text = hi.to_string();
                    return Err(self.blame(text.as_bytes(), UNKNOWN));
                }
                numbers.extend(all.into_iter().filter(|n| (lo..=hi).contains(n)));
            }
            None if args.is_empty() => numbers.push(self.number),
            _ => {}
        }
        let mut done = 0;
        // Going to another file that goes away too is no use.
        numbers.sort_by_key(|&n| n == self.number);
        for number in numbers {
            self.not_home(number)?;
            self.part_from_program(number, force)?;
            let here = number == self.number && self.buffer.modified();
            if !force && self.is_unsaved(number) && !(here && self.asks_to_save(out)?) {
                let text = number.to_string();
                return Err(self.blame(text.as_bytes(), "Buffer not saved"));
            }
            // The windows that show it go away too, as long as another one stays. An empty file
            // without a name can be gone with its window.
            let was = number == self.number;
            if !self.elsewhere.is_empty() {
                self.window_command(WindowCommand::Forget(number), out)?;
            }
            if number == self.number {
                self.leave_buffer(what, out)?;
            } else {
                let Some(at) = self.others.iter().position(|o| o.number == number) else {
                    done += usize::from(was);
                    continue;
                };
                let other = &mut self.others[at];
                let there = other.text.is_some() || what != Deletion::Unload && other.listed;
                if !there && what != Deletion::Wipe {
                    done += usize::from(was);
                    continue;
                }
                self.empty_other(at, what);
            }
            done += 1;
        }
        wrong?;
        self.quiet = true;
        let verb = match what {
            Deletion::Unload => "unloaded",
            Deletion::Delete => "deleted",
            Deletion::Wipe => "wiped out",
        };
        match done {
            0 => {
                return Err(match what {
                    Deletion::Unload => "No buffers were unloaded",
                    Deletion::Delete => "No buffers were deleted",
                    Deletion::Wipe => "No buffers were wiped out",
                })
            }
            1 => {}
            _ => {
                let more = format!("{done} buffers {verb}");
                self.note = match self.note.is_empty() {
                    true => more,
                    false => format!("{}\n{more}", self.note),
                };
            }
        }
        Ok(())
    }
    /// Take the text of another file away, and more of it as the command says.
    fn empty_other(&mut self, at: usize, what: Deletion) {
        let number = self.others[at].number;
        if let Some(text) = self.others[at].text.take() {
            // The places in it need its text a last time.
            let current = std::mem::replace(&mut self.buffer, text);
            let own = std::mem::replace(&mut self.number, number);
            let left = self.loosen();
            self.number = own;
            self.buffer = current;
            self.others[at].left = left;
            self.others[at].recovery = Default::default();
            let name = self.others[at].name.clone();
            self.tell("BufUnload", &name, number);
        }
        self.tell_deletion(at, what);
        match what {
            Deletion::Unload => {}
            Deletion::Delete => {
                self.others[at].place.get_or_insert((1, 0));
                self.clear(at);
            }
            Deletion::Wipe => self.forget(at),
        }
        self.drop_listings();
    }
    fn tell_deletion(&mut self, at: usize, what: Deletion) {
        let (name, number) = (self.others[at].name.clone(), self.others[at].number);
        if what != Deletion::Unload && self.others[at].listed {
            self.tell("BufDelete", &name, number);
        }
        if what == Deletion::Wipe {
            self.tell("BufWipeout", &name, number);
        }
    }
    /// Measured: a file that is deleted has nothing of its own any more.
    fn clear(&mut self, at: usize) {
        let number = self.others[at].number;
        self.others[at].listed = false;
        self.others[at].local.drop_text("buftype");
        self.others[at].unused = true;
        self.maps.forget(number);
        self.keymaps.remove(&number);
        self.signs.forget_file(number);
        // The commands for the events that came meanwhile can still look at them.
        if !self
            .events
            .coming
            .iter()
            .any(|(_, coming)| coming.number == number)
        {
            self.scopes.borrow_mut().remove(&(b'b', number));
        }
    }
    /// The numbers of all files that are known.
    pub(crate) fn known_files(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.number).chain(self.others.iter().map(|other| other.number))
    }
    /// Take a file away that is not the one that is edited.
    pub(crate) fn drop_file(&mut self, number: usize, what: Deletion) {
        if let Some(at) = self.others.iter().position(|other| other.number == number) {
            self.empty_other(at, what);
        }
    }
    /// Do something with the lines of a file whose text is here.
    pub(crate) fn with_lines<T>(
        &mut self,
        number: usize,
        run: impl FnOnce(&mut super::buffer::Lines) -> T,
    ) -> Option<T> {
        if number == self.number {
            return Some(run(&mut self.buffer.lines));
        }
        let other = self
            .others
            .iter_mut()
            .find(|other| other.number == number)?;
        other.text.as_mut().map(|text| run(&mut text.lines))
    }
    fn forget(&mut self, at: usize) {
        let number = self.others.remove(at).number;
        self.maps.forget(number);
        self.keymaps.remove(&number);
        self.signs.forget_file(number);
        let lists = lists_of(&mut self.jumps, &mut self.trails);
        for list in lists {
            list.retain(|jump| jump.file != number);
        }
        if self.other == number {
            self.other = 0;
        }
    }
    /// Forget the text that a new window had before its file, if that was known already. The
    /// other file is the one of the window that was split.
    pub(crate) fn forget_new(&mut self, new: usize, from: usize) {
        if new == self.number || new != self.last_number {
            return;
        }
        let place = self.others.iter().position(|other| other.number == new);
        if let Some(at) = place {
            self.empty_other(at, Deletion::Wipe);
            self.events.passing = None;
            self.last_number -= 1;
            self.other = from;
        }
    }
    /// The file to go to when the one that is edited goes away: the one before it, the one
    /// that a jump came from last, the next one, or the last one.
    fn heir(&self) -> Option<usize> {
        let known = |&number: &usize| self.other_file(number).is_some_and(|other| other.listed);
        let jumps = self.jumps.iter().rev().map(|jump| jump.file);
        let before = std::iter::once(self.other).chain(jumps).find(known);
        before.or_else(|| {
            let mut listed = self.others.iter().filter(|other| other.listed);
            let after = listed.clone().find(|other| other.number > self.number);
            after
                .or_else(|| listed.next_back())
                .map(|other| other.number)
        })
    }
    /// Leave the file that is edited for another one, because it goes away.
    fn leave_buffer(&mut self, what: Deletion, out: &mut dyn Write) -> Result<()> {
        let old = self.number;
        match self.heir() {
            None if what == Deletion::Unload => return Err(LAST),
            None => {
                self.make_new(false);
                self.note.clear();
            }
            Some(next) => {
                let name = self.name_of(next).unwrap_or_default().to_vec();
                self.back = Back::Line;
                self.enter(next, &name, false, out)?;
                if self.place == TOP {
                    self.arrive_at((1, 0));
                }
            }
        }
        if let Some(at) = self.others.iter().position(|other| other.number == old) {
            self.tell_deletion(at, what);
            match what {
                Deletion::Unload => {}
                Deletion::Delete => self.clear(at),
                Deletion::Wipe => self.forget(at),
            }
        }
        self.drop_listings();
        Ok(())
    }
    /// :enew.
    /// A new text without a name. `stays` tells that no file comes in its place at once.
    pub(crate) fn new_buffer(
        &mut self,
        how: Leaving,
        stays: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.may_switch(how)?;
        let mut keep = self.parting(how)?;
        match stays {
            // Measured: a new text is known before the other one is left.
            true if !self.is_vacant() => {
                self.tell_new_file(b"", self.last_number + 1, true);
                self.events.known = true;
            }
            true => (),
            false => self.events.passing = Some(self.last_number + 1),
        }
        if !self.first && !self.is_vacant() {
            let (number, saved) = (self.number, !self.buffer.modified());
            let name = self.name.clone();
            self.fire("BufLeave", &name, out)?;
            if self.number == number && !self.elsewhere.contains(&number) {
                self.fire("BufWinLeave", &name, out)?;
            }
            keep |= self.is_new_loss(number, saved);
        }
        self.make_new(keep);
        let opened = self.number;
        self.events.known = false;
        self.parted = !stays;
        let result = match stays {
            true => self.entered(out),
            false => self.inherit_keymap(out),
        };
        self.opened = opened;
        result
    }
    /// A new text in the window that is there now, for what a command writes. Returns its
    /// number: the commands of its events can go to another one, or wipe it out.
    pub(crate) fn new_text_here(&mut self, how: Leaving, out: &mut dyn Write) -> Result<usize> {
        self.new_buffer(how, true, out)?;
        match self.name_of(self.opened) {
            Some(_) => Ok(self.opened),
            None => Err(TAKEN),
        }
    }
    /// The same in a new window.
    pub(crate) fn make_text(
        &mut self,
        across: bool,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<Made> {
        let from = self.number;
        let (side, beside) = self.shape;
        let command = WindowCommand::Split {
            across: across || beside,
            side,
            size: None,
        };
        self.window_command(command, out)?;
        let window = self.split;
        if self.window_id != window {
            return Err(ELSEWHERE);
        }
        let how = Leaving {
            hide: true,
            ..Leaving::default()
        };
        let last = self.last_number;
        let file = self.new_text_here(how, out);
        // Without the other window an empty text of the user's takes the place of a new one.
        let file = file.and_then(|file| if file > last { Ok(file) } else { Err(TAKEN) });
        self.settle_window(from, window, file.map(drop), None, input, out)?;
        let file = file?;
        match self.name_of(file) {
            Some(_) => Ok(Made { file, window }),
            None => Err(TAKEN),
        }
    }
    /// Do something in such a text, and in its window if that is there and still has it.
    /// Whatever this does can have events of its own, so what comes after them asks again.
    pub(crate) fn in_made(
        &mut self,
        made: Made,
        out: &mut dyn Write,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let Made { file, window } = made;
        if (self.number, self.window_id) == (file, window) {
            return run(self, out);
        }
        match self.window_of_made(made, out)? {
            Some(shape) => self.in_window_do(&shape, out, run),
            None => self
                .there_do(file, |editor| run(editor, out))
                .unwrap_or(Err(TAKEN)),
        }
    }
    pub(crate) fn window_of_made(
        &mut self,
        made: Made,
        out: &mut dyn Write,
    ) -> Result<Option<super::Shape>> {
        let mut shapes = self.windows_now(out)?.into_iter();
        Ok(shapes.find(|shape| (shape.file, shape.id) == (made.file, made.window)))
    }
    /// Go to a file by the name that it has in a list. If its buffer went away it gets
    /// another one, and :ls lists it again. Measured: all of that waits until this one can
    /// be left.
    fn go_to_listed(&mut self, name: &[u8], how: Leaving, out: &mut dyn Write) -> Result<()> {
        match self.number_of(name) {
            Some(number) => self.turn_to(number, how, Back::Text, out)?,
            None => {
                let keep = self.parting(how)?;
                self.enter(0, name, keep, out)?;
            }
        }
        self.unlisted = false;
        Ok(())
    }
    /// Run a command in each file of a list or in each window, and stay in the last one. It
    /// goes on where the command fails, but not where a file cannot be left.
    pub(crate) fn in_each(
        &mut self,
        mut each: Each,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if each.command.is_empty() {
            return Err("Argument required");
        }
        let how = each.how;
        if each.list.is_some() && !std::mem::replace(&mut each.begun, true) {
            // Measured: the first file too, though it is the one that is here.
            self.parting(how)?;
        }
        let command = std::mem::take(&mut each.command);
        // Vim's reference manual, :bufdo: the files that are read meanwhile get no colors, but
        // for the last one.
        let plain = std::mem::replace(&mut self.events.plain, true);
        let result = self.do_each(each, command, input, out);
        self.events.plain = plain;
        if !plain && self.events.bare.remove(&self.number) {
            let kind = self.value("filetype").to_vec();
            self.set_text("syntax", kind);
            return result.and(self.load_syntax(out));
        }
        result
    }
    fn do_each(
        &mut self,
        mut each: Each,
        command: Vec<u8>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let how = each.how;
        let start = each.range.0;
        let mut next = Some(start);
        while let Some(at) = next.filter(|at| *at <= each.range.1) {
            self.checkpoint()?;
            next = match each.list {
                // Measured: the next one is chosen now, and if the command takes it away the
                // ones after it have no turn.
                Some(List::Buffers) => self.listed().into_iter().find(|number| *number > at),
                Some(List::Entries { key, files }) => self.next_place(key, files, at),
                _ => Some(at + 1),
            };
            // The command can change the list, take a buffer away, or close windows. So each
            // file is looked up when its turn comes, and an argument by its name.
            let from = self.number;
            match each.list {
                None if each.pages => {
                    let go = WindowCommand::Tab(TabCommand::Go(at));
                    if !self.window_command(go, out)? {
                        break;
                    }
                }
                None if self.window_command(WindowCommand::Go(at), out)? => {}
                None => break,
                Some(List::Buffers) if self.listed().contains(&at) => {
                    self.go_to_buffer(at, how, out)?;
                }
                // Only the first number can be one that no file has.
                Some(List::Buffers) if at == each.range.0 => continue,
                Some(List::Buffers) => break,
                Some(List::Entries { key, .. }) => {
                    let said = self.visit_entry(key, at, how.anyway, false, out)?;
                    let own = self.take_note();
                    if !self.options.script {
                        // Measured: a file after others has an empty line in front of it.
                        if !said.is_empty() && at != start {
                            writeln!(out).map_err(|_| WRITE)?;
                        }
                        for line in [in_words(said), own].iter().filter(|line| !line.is_empty()) {
                            writeln!(out, "{line}").map_err(|_| WRITE)?;
                        }
                    }
                }
                Some(List::Arguments) => {
                    let Some(name) = self.arguments.get(at - 1).cloned() else {
                        break;
                    };
                    let here = self.number_of(&name) == Some(self.number);
                    // To read the file again would lose the text, as for :rewind.
                    if here && self.index != at - 1 && self.buffer.modified() {
                        return Err(MODIFIED);
                    }
                    // What is said about the file has its place in the list, which stays if
                    // this one cannot be left.
                    let before = std::mem::replace(&mut self.index, at - 1);
                    if !here {
                        self.go_to_listed(&name, how, out)
                            .inspect_err(|_| self.index = before)?;
                    }
                }
            }
            let mut first = String::new();
            if each.list.is_some() && from != self.number {
                first = in_words(self.take_note());
            }
            if each.list.is_some() {
                self.went = None;
            }
            if let Err(error) = self.execute(&command, input, out) {
                self.checkpoint()?;
                if self.starting {
                    return Err(error);
                }
                self.went = None;
                if each.list == Some(List::Buffers) && !first.is_empty() && !self.options.script {
                    // Measured: here what is said of the file comes before the error.
                    writeln!(out, "{first}").map_err(|_| WRITE)?;
                    first.clear();
                }
                self.report(error, out)?;
                self.gave_up = true;
            }
            if each.list.is_some() {
                let note = self.take_note();
                if !note.starts_with('"') && !first.is_empty() && !self.options.script {
                    writeln!(out, "{first}").map_err(|_| WRITE)?;
                }
                if !note.is_empty() && !self.options.script {
                    writeln!(out, "{note}").map_err(|_| WRITE)?;
                }
            }
            if self.quit {
                break;
            }
            if self.waits() {
                // The others wait for the answers.
                each.range.0 = next.unwrap_or(usize::MAX);
                each.command = command;
                self.wait(Later::Each(each));
                return Ok(());
            }
        }
        if each.list.is_some() && self.went.is_none() {
            self.went = Some((self.buffer.dot, Some(self.cursor)));
        }
        Ok(())
    }
    pub(crate) fn make_new(&mut self, keep: bool) {
        self.make_room(0, b"", keep);
        if self.uncopied {
            self.set_flag("swapfile", false);
        }
        self.load(b"", b"", self.fresh_form());
        self.quiet = true;
    }

    /// Fail while the text that is edited is no file, and has its window for a while only.
    pub fn not_aside(&self) -> Result<()> {
        match self.aside {
            Some(_) => Err("Not in the window of command lines"),
            None => Ok(()),
        }
    }
    /// Edit a text that is no file, with a name for :ls. The one that was edited stays.
    pub fn open_aside(&mut self, name: &[u8], text: &[u8]) {
        self.make_room(0, name, true);
        self.load(b"", text, Default::default());
        self.set_text_here("buftype", b"nofile".to_vec());
        (self.loaded, self.went) = (false, None);
        self.unlisted = false;
        (self.aside, self.aside_closes) = (Some(self.number), false);
    }
    /// End that. Returns the number of the text, for `forget_aside` once another file is
    /// edited.
    pub fn close_aside(&mut self) -> Option<usize> {
        self.aside_closes = false;
        self.aside.take()
    }
    pub fn forget_aside(&mut self, number: Option<usize>) {
        let at = self.others.iter().position(|o| Some(o.number) == number);
        if let Some(at) = at {
            self.empty_other(at, Deletion::Wipe);
        }
    }

    /// Close the window, or fail if it is the last one or its text would be lost.
    pub(crate) fn close_window(
        &mut self,
        force: bool,
        hide: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let shown = self.elsewhere.contains(&self.number);
        // Measured: with ! the text that is not saved stays, and nothing is lost.
        let hide = hide || force && self.buffer.modified();
        if !(force || hide || self.hides(self.number) || shown) {
            let how = Leaving {
                write: true,
                ..Default::default()
            };
            self.save_or_fail(how)?;
        }
        self.given_up = force.then_some(self.number);
        self.hiding = hide;
        let done = self.window_command(WindowCommand::Close { force, hide }, out);
        (self.given_up, self.hiding) = (None, false);
        match done? {
            true => Ok(()),
            false => Err("Another window has this text"),
        }
    }
    /// Close the window with a number, or this one. Measured: the cursor does not go there.
    pub(crate) fn close_numbered(
        &mut self,
        range: Option<(usize, usize)>,
        force: bool,
        hide: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let at = range
            .map(|(_, at)| at.max(1))
            .filter(|&at| at != self.window.max(1));
        let Some(at) = at else {
            return self.close_window(force, hide, out);
        };
        let shapes = self.windows_now(out)?;
        let page = shapes
            .iter()
            .find(|shape| shape.current)
            .map(|shape| shape.page);
        let mut here = shapes.iter().filter(|shape| Some(shape.page) == page);
        let found = here.find(|shape| shape.number == at);
        let id = found.ok_or(super::ADDRESS)?.id;
        let command = WindowCommand::Shut { id, force, hide };
        self.window_command(command, out).map(drop)
    }
    /// Close another window.
    pub(crate) fn shut_window(
        &mut self,
        id: usize,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let command = WindowCommand::Shut {
            id,
            force,
            hide: false,
        };
        self.window_command(command, out).map(drop)
    }
    /// Make a window where the commands before this one say. Returns the command that comes
    /// first in it, and the rest of the arguments.
    pub(crate) fn make_window(
        &mut self,
        across: bool,
        range: Option<(usize, usize)>,
        mut args: &[u8],
        out: &mut dyn Write,
    ) -> Result<(Option<Vec<u8>>, Vec<u8>)> {
        let first = super::commands::first_command(&mut args)?;
        // The name of a file is about the window that the command is given in.
        let args = match args {
            b"" => Vec::new(),
            _ => Self::escaped(&self.filename(args)?),
        };
        let command = WindowCommand::Split {
            across: across || self.shape.1,
            side: self.shape.0,
            size: range.map(|range| range.1),
        };
        self.window_command(command, out)?;
        Ok((first, args))
    }
    /// Make a window for a file that no command names, or for a new text.
    pub fn open_window(
        &mut self,
        across: bool,
        side: Side,
        name: Option<&[u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.grouped(|editor| {
            let from = editor.number;
            let size = None;
            editor.window_command(WindowCommand::Split { across, side, size }, out)?;
            let made = editor.split;
            let how = Leaving {
                hide: true,
                ..Default::default()
            };
            let result = editor.new_buffer(how, name.is_none(), out);
            let result = result.and_then(|()| match name {
                Some(name) => editor.visit(name, Leaving::default(), out),
                None => Ok(()),
            });
            let mut nothing = std::io::empty();
            editor.settle_window(
                from,
                made,
                result,
                None,
                &mut Input::typed(&mut nothing),
                out,
            )
        })
    }
    /// Run the first command in a new window, which goes away again if its file could not
    /// be read. `from` is the file of the window that was split, and `made` is the new window.
    pub(crate) fn settle_window(
        &mut self,
        from: usize,
        made: usize,
        result: Result<()>,
        first: Option<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.parted = false;
        if result == Err(super::script::THROWN) && from != self.number {
            // The file was there when a command for its event threw that.
            return result;
        }
        if self.window_id != made {
            // A command of an event went to another window. That one stays as it is.
            result?;
            return self.run_first(first, input, out);
        }
        if let Err(error) = result {
            // What such a command changed is kept.
            let close = WindowCommand::Close {
                force: true,
                hide: self.buffer.modified(),
            };
            self.window_command(close, out)?;
            return Err(error);
        }
        if from != self.number {
            self.left_at.remove(&from);
        }
        self.run_first(first, input, out)
    }
    /// The same after a command that can name a file. Measured: that is the other file of the
    /// window that was split.
    pub(crate) fn settle_named(
        &mut self,
        (from, made, named): (usize, usize, bool),
        result: Result<()>,
        first: Option<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let opened = named && result.is_ok() && self.window_id == made;
        self.settle_window(from, made, result, None, input, out)?;
        if opened {
            self.window_command(WindowCommand::Alternate(self.number), out)?;
        }
        self.run_first(first, input, out)
    }
    /// Make the file of another window the one that is edited. The text that was here goes
    /// away, unless a window or the option hidden keeps it, or `hide`, or it is not saved
    /// and `force` is not set.
    pub fn show(
        &mut self,
        number: usize,
        force: bool,
        hide: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if number == self.number {
            return Ok(());
        }
        let goes = self.farewell(self.number).is_some();
        let stays = self.hides(self.number) || self.buffer.modified();
        let kept = !goes && (hide || !force && stays);
        let keep = kept || self.elsewhere.contains(&self.number);
        let name = self.name_of(number).ok_or(UNKNOWN)?.to_vec();
        let jumping = std::mem::replace(&mut self.jumping, true);
        let (note, left) = (std::mem::take(&mut self.note), self.number);
        self.showing = true;
        let result = self.enter(number, &name, keep, out);
        self.showing = false;
        self.jumping = jumping;
        self.note = note;
        (self.loaded, self.went) = (false, None);
        if let Some(other) = self.others.iter_mut().find(|other| other.number == left) {
            other.apart = true;
        }
        result
    }
    /// Let the text of a file go that no window shows any more, unless it is to stay.
    /// Returns whether the file has unsaved text, which always stays.
    pub fn release(&mut self, number: usize, hide: bool) -> bool {
        let Some(at) = self.others.iter().position(|o| o.number == number) else {
            return false;
        };
        let modified = self.others[at].is_modified();
        if self.elsewhere.contains(&number) {
            return modified;
        }
        if let Some(what) = self.farewell(number) {
            self.empty_other(at, what);
            return false;
        }
        if !modified && !hide && !self.hides(number) {
            self.empty_other(at, Deletion::Unload);
        } else {
            let name = self.others[at].name.clone();
            self.tell("BufHidden", &name, number);
        }
        modified
    }
    /// Whether the text of a file is not saved.
    pub fn is_unsaved(&self, number: usize) -> bool {
        match number == self.number {
            true => self.buffer.modified(),
            false => self.other_file(number).is_some_and(Other::is_modified),
        }
    }
    /// Name the file that # stands for, which each window has its own of.
    pub fn set_alternate(&mut self, number: Option<usize>) {
        self.other = number.unwrap_or(0);
    }

    /// Do something in another file, and come back. Its text has to be here.
    pub(crate) fn within<T>(
        &mut self,
        number: usize,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let at = self.others.iter().position(|o| o.number == number)?;
        self.others[at].text.as_ref()?;
        let next = self.others.remove(at);
        let own = (self.other, self.cursor, self.place, self.jumping);
        self.jumping = true;
        let within = std::mem::replace(&mut self.visiting, true);
        let current = self.stash(true);
        let home = current.number;
        self.add(current);
        self.adopt(next);
        self.visiting = within;
        self.homes.push(home);
        let before = (self.number, self.buffer.revision());
        let result = run(self);
        self.recovery.aside |= before != (self.number, self.buffer.revision());
        self.homes.pop();
        self.visiting = true;
        let done = self.stash(true);
        self.add(done);
        let at = self.others.iter().position(|o| o.number == home);
        if let Some(at) = at {
            let back = self.others.remove(at);
            self.adopt(back);
        }
        self.visiting = within;
        (self.other, self.cursor, self.place, self.jumping) = own;
        Some(result)
    }
    /// The files whose text changed there since this was last asked.
    pub(crate) fn changed_aside(&mut self) -> Vec<usize> {
        let changed = self.others.iter_mut().filter_map(|other| {
            let changed = std::mem::take(&mut other.recovery.aside);
            (changed && other.text.is_some()).then_some(other.number)
        });
        changed.collect()
    }
    /// Read the options of another file. Measured: that is no use of it.
    pub(crate) fn see_options_of<T>(
        &mut self,
        number: usize,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let other = |editor: &Self| editor.others.iter().position(|o| o.number == number);
        let at = other(self)?;
        let unused = std::mem::take(&mut self.others[at].unused);
        let result = self.with_options_of(number, run);
        if let Some(at) = other(self) {
            self.others[at].unused = unused;
        }
        result
    }
    /// Set the options of another file, whose text does not have to be here.
    pub(crate) fn with_options_of<T>(
        &mut self,
        number: usize,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let at = self.others.iter().position(|o| o.number == number)?;
        let other = &mut self.others[at];
        if other.text.is_some() {
            return self.within(number, run);
        }
        other.text = Some(Buffer::default());
        let kept = (std::mem::take(&mut other.left), other.place, other.disk);
        let result = self.within(number, run);
        if let Some(other) = self.others.iter_mut().find(|other| other.number == number) {
            other.text = None;
            (other.left, other.place, other.disk) = kept;
        }
        result
    }
    /// Make a file known that no list shows, and tell its number.
    pub(crate) fn new_file(&mut self, name: &[u8]) -> usize {
        let mut other = Other::new(0, name, self.settings.fresh());
        other.listed = false;
        self.add_new(other);
        self.last_number
    }
    /// Make an empty text known, which has a name but is read from nowhere.
    pub(crate) fn new_text(&mut self, name: &[u8]) -> usize {
        let number = self.new_file(name);
        if let Some(other) = self.others.iter_mut().find(|other| other.number == number) {
            (other.listed, other.text) = (true, Some(Buffer::default()));
        }
        number
    }
    /// Read the text of a file that stays where it is: bufload().
    pub(crate) fn load_apart(&mut self, file: usize, out: &mut dyn Write) -> Result<()> {
        let Some(name) = self.name_of(file).map(<[u8]>::to_vec) else {
            return Ok(());
        };
        let home = self.number;
        let own = (self.other, self.cursor, self.place, self.jumping);
        let state = (self.typed, self.moved, self.jumped, self.loaded);
        let (went, quiet, unsure) = (self.went.take(), self.quiet, self.unsure);
        let (note, line) = (self.take_note(), self.left_at.get(&home).copied());
        self.jumping = true;
        self.homes.push(home);
        let mut result = self.take_file(file, &name, true, out);
        self.homes.pop();
        let read = std::mem::take(&mut self.events.read);
        if self.number != home {
            self.homes.push(home);
            if result.is_ok() && !name.is_empty() && !read {
                let new = self.disk == Disk::Missing;
                let event = if new { "BufNewFile" } else { "BufReadPost" };
                result = self.fire(event, &name, out);
                result = result.and_then(|()| self.follow_modelines(false, out));
            }
            self.homes.pop();
            if self.number != home {
                let done = self.stash(true);
                self.add(done);
                let at = self.others.iter().position(|other| other.number == home);
                if let Some(at) = at {
                    let back = self.others.remove(at);
                    self.adopt(back);
                }
            }
        }
        match line {
            Some(line) => drop(self.left_at.insert(home, line)),
            None => drop(self.left_at.remove(&home)),
        }
        (self.other, self.cursor, self.place, self.jumping) = own;
        (self.typed, self.moved, self.jumped, self.loaded) = state;
        (self.went, self.quiet, self.unsure, self.note) = (went, quiet, unsure, note);
        self.follow_folder();
        result
    }
    /// Show the text of another file for a moment, to draw a window that has it. Nothing may
    /// change meanwhile. Called again with the number that it returns, it brings the file
    /// that is edited back.
    pub fn swap_text(&mut self, number: usize) -> usize {
        let home = self.number;
        let own = self.local();
        let there = |other: &&mut Other| other.number == number && other.text.is_some();
        if let Some(other) = self.others.iter_mut().find(there) {
            if let Some(text) = &mut other.text {
                std::mem::swap(text, &mut self.buffer);
            }
            std::mem::swap(&mut other.name, &mut self.name);
            other.number = home;
            self.number = number;
            let local = std::mem::replace(&mut other.local, own);
            self.set_local(local);
        }
        home
    }
    /// The files with unsaved text that are not edited now.
    pub(crate) fn unsaved(&self) -> Vec<usize> {
        let others = self.others.iter().filter(|other| other.is_modified());
        others.map(|other| other.number).collect()
    }
    /// The files with unsaved text whose copy is as `like` says.
    pub(crate) fn unsaved_without(&self, like: impl Fn(&recovery::Recovery) -> bool) -> Vec<usize> {
        let others = self.others.iter();
        let others = others.filter(|other| other.is_modified() && like(&other.recovery));
        let own = self.buffer.modified() && like(&self.recovery);
        let own = own.then_some(self.number);
        own.into_iter()
            .chain(others.map(|other| other.number))
            .collect()
    }
    /// Whether any file has unsaved text.
    pub fn any_modified(&self) -> bool {
        self.buffer.modified() || self.others.iter().any(Other::is_modified)
    }
    /// Keep copies of all unsaved text, for a session that ends without saving it.
    pub fn preserve_all(&mut self) -> Result<()> {
        let mut result = Ok(());
        if self.buffer.modified() {
            result = self.preserve();
        }
        for number in self.unsaved() {
            let done = self.within(number, |editor| editor.preserve());
            result = result.and(done.unwrap_or(Ok(())));
        }
        result
    }
    /// Go to the first file with unsaved text and say so, or do nothing.
    pub(crate) fn check_others(&mut self, out: &mut dyn Write) -> Result<()> {
        let Some(&number) = self.unsaved().first() else {
            return Ok(());
        };
        let name = self.name_of(number).unwrap_or_default().to_vec();
        self.go_to_unsaved(number, &name, out)?;
        self.note.clear();
        Err(self.blame_file(&name))
    }

    /// Show text that is not saved, which keeps the editor from ending.
    pub(crate) fn go_to_unsaved(
        &mut self,
        number: usize,
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        // Text that a window shows for a moment covers the other, which is seen after it.
        if number == self.number || self.aside.is_some() {
            return Ok(());
        }
        if !self.find_window(number, true, out)? {
            self.enter(number, name, true, out)?;
        }
        Ok(())
    }

    /// Go to a window that shows a file, if there is one.
    pub(crate) fn find_window(
        &mut self,
        file: usize,
        pages: bool,
        out: &mut dyn Write,
    ) -> Result<bool> {
        Ok(self.elsewhere.contains(&file)
            && self.window_command(WindowCommand::Find { file, pages }, out)?)
    }
    /// Go to a window that shows a file if the option switchbuf wants that instead of
    /// another window.
    pub(crate) fn finds_window(&mut self, file: usize, out: &mut dyn Write) -> Result<bool> {
        let has = |name: &[u8]| {
            let mut parts = self.value("switchbuf").split(|&b| b == b',');
            parts.any(|part| part == name)
        };
        let (here, pages) = (has(b"useopen"), has(b"usetab"));
        Ok((here || pages) && (file == self.number || self.find_window(file, pages, out)?))
    }

    pub(crate) fn blame_file(&mut self, name: &[u8]) -> &'static str {
        let name = match name.is_empty() {
            true => unnamed(self.value("buftype")),
            false => name,
        };
        self.blame(name, UNSAVED)
    }
    /// Write every file that has unsaved text. Fails if one could not be written.
    pub(crate) fn write_all(&mut self, force: bool, out: &mut dyn Write) -> Result<()> {
        let mut numbers = self.unsaved();
        if self.buffer.modified() {
            numbers.push(self.number);
        }
        self.write_files(numbers, force, out)
    }
    /// Write some of the files with unsaved text.
    pub(crate) fn write_files(
        &mut self,
        mut numbers: Vec<usize>,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        numbers.sort_unstable();
        let mut last = String::new();
        let mut failed = Ok(());
        for number in numbers {
            let mut write = |editor: &mut Self| match editor.name.is_empty() {
                true => {
                    let text = number.to_string();
                    Err(editor.blame(text.as_bytes(), "No file name for buffer"))
                }
                false => editor.file_command(b'w', None, b"", force, out),
            };
            let done = match number == self.number {
                true => write(self),
                false => self.within(number, write).unwrap_or(Ok(())),
            };
            match done {
                Ok(()) => last = self.take_note(),
                Err(error) if failed.is_ok() => failed = Err(error),
                Err(_) => {}
            }
        }
        self.note = last;
        failed
    }
}
