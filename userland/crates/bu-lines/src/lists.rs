//! The lists of errors, the quickfix list and the location lists of windows, and the functions
//! that read and make them: Vim's reference manual, quickfix.txt, and builtin.txt for
//! getqflist() and setqflist(). The commands are in errors.rs.
use super::{
    buffer::Text as Line,
    buffers::Deletion,
    builtin::number,
    editing::{dictionary, item},
    errorformat::{Format, Made, Said, State},
    find, recovery,
    value::Value,
    Editor, Result,
};
use bu_bytes::find_byte;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write,
};
use Value::{Number, Text};

/// Vim's reference manual, quickfix-error-lists: so many lists stay.
const MOST: usize = 10;
/// Local bound for a title.
const LONGEST: usize = 4096;
/// The key of the quickfix list, which belongs to no window.
pub(crate) const QUICKFIX: usize = 0;
pub(crate) const NO_ERRORS: &str = "E42: No Errors";
pub(crate) const NO_LOCATIONS: &str = "E776: No location list";
const LIST: &str = "E714: List required";
const DICTIONARY: &str = "E715: Dictionary required";
const TEXT: &str = "E928: String required";
const BAD_ACTION: &str = "E927: Invalid action: '%s'";

/// An error, or a line of the output that is none.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// The file, or 0 for none.
    pub file: usize,
    pub line: i64,
    pub end_line: i64,
    pub col: i32,
    pub end_col: i32,
    pub on_screen: bool,
    pub number: i32,
    pub kind: u8,
    pub pattern: Vec<u8>,
    pub module: Vec<u8>,
    pub text: Vec<u8>,
    pub valid: bool,
    pub data: Option<Value>,
}
impl Entry {
    pub fn new(said: Said, file: usize) -> Self {
        Self {
            file: said.buffer.unwrap_or(file),
            line: said.line,
            end_line: said.end_line,
            col: said.col,
            end_col: said.end_col,
            on_screen: said.on_screen,
            number: said.number,
            kind: said.kind,
            pattern: said.pattern,
            module: said.module,
            text: said.text,
            valid: said.valid,
            data: None,
        }
    }
    /// Take what another line says of the same message. Measured: what is known stays.
    fn go_on(&mut self, said: Said, file: usize) {
        if !said.text.is_empty() {
            self.text.push(b'\n');
            self.text.extend(said.text);
        }
        if self.number == -1 {
            self.number = said.number;
        }
        if self.kind == 0 {
            self.kind = said.kind;
        }
        if self.line == 0 {
            self.line = said.line;
        }
        if self.end_line == 0 {
            self.end_line = said.end_line;
        }
        if self.col == 0 {
            (self.col, self.on_screen) = (said.col, said.on_screen);
        }
        if self.end_col == 0 {
            self.end_col = said.end_col;
        }
        if self.file == 0 {
            self.file = said.buffer.unwrap_or(file);
        }
    }
    /// `known` tells whether its file is still there.
    fn described(&self, known: bool) -> Value {
        let kind = if self.kind == 0 {
            vec![]
        } else {
            vec![self.kind]
        };
        let mut items = vec![
            ("bufnr", number(if known { self.file } else { 0 })),
            ("lnum", Number(self.line)),
            ("end_lnum", Number(self.end_line)),
            ("col", Number(self.col.into())),
            ("end_col", Number(self.end_col.into())),
            ("vcol", Number(self.on_screen.into())),
            ("nr", Number(self.number.into())),
            ("module", Text(self.module.clone())),
            ("pattern", Text(self.pattern.clone())),
            ("text", Text(self.text.clone())),
            ("type", Text(kind)),
            ("valid", Number(self.valid.into())),
        ];
        if let Some(data) = &self.data {
            items.push(("user_data", data.clone()));
        }
        dictionary(items)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct List {
    pub id: usize,
    pub title: Vec<u8>,
    pub entries: Vec<Entry>,
    /// The current entry, from 0.
    pub at: usize,
    tick: usize,
    context: Option<Value>,
    pub says: Option<Value>,
    state: State,
}
impl List {
    /// The first entry that names a place, or the first one.
    pub fn first(&self) -> usize {
        let first = self.entries.iter().position(|entry| entry.valid);
        first.unwrap_or(0)
    }
    pub fn has_errors(&self) -> bool {
        self.entries.iter().any(|entry| entry.valid)
    }
}

/// The lists of the quickfix window, or of a location list, the oldest one first.
#[derive(Clone, Default)]
pub(crate) struct Stack {
    pub lists: Vec<List>,
    pub at: usize,
    /// The file that shows the list.
    pub buffer: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Lists {
    pub stacks: BTreeMap<usize, Stack>,
    /// The key of the location lists that a window has. The window that shows them has the
    /// same one.
    pub of_window: BTreeMap<usize, usize>,
    last_key: usize,
    last_id: usize,
    /// The files that entries name, or did, and those with signs.
    pub files: HashSet<usize>,
    /// The command line that runs, which becomes the title of a list.
    pub line: Vec<u8>,
}
impl Lists {
    pub fn list(&self, key: usize) -> Option<&List> {
        let stack = self.stacks.get(&key)?;
        stack.lists.get(stack.at)
    }
    pub fn list_mut(&mut self, key: usize) -> Option<&mut List> {
        let stack = self.stacks.get_mut(&key)?;
        stack.lists.get_mut(stack.at)
    }
    /// Whose list a file shows.
    pub fn shown_in(&self, file: usize) -> Option<usize> {
        let mut all = self.stacks.iter();
        let shown = all.find(|(_, stack)| stack.buffer == Some(file));
        shown.map(|(key, _)| *key)
    }
    /// Keep the command that runs next, as far as a title needs it.
    pub fn keep_line(&mut self, line: &[u8]) {
        self.line.clear();
        self.line
            .extend_from_slice(&line[..line.len().min(LONGEST)]);
    }
    /// The title of a list that a command makes. Measured: it ends at the bar after the
    /// arguments, but not where these are an expression.
    pub fn title(&self, args: Option<&[u8]>) -> Vec<u8> {
        let mut line = self.line.strip_suffix(b"\n").unwrap_or(&self.line);
        if let Some(args) = args {
            let place = line
                .windows(args.len().max(1))
                .position(|part| part == args);
            let place = place.or(args.is_empty().then_some(0));
            let from = place.map_or(line.len(), |at| at + args.len());
            let bar = find_byte(&line[from..], b'|');
            if let Some(bar) = bar {
                line = line[..from + bar].trim_ascii_end();
            }
        }
        [b":", line.strip_prefix(b":").unwrap_or(line)].concat()
    }
}

/// The numbers of files by their names, while a list is made: to look for each name among all
/// files would take long.
#[derive(Default)]
pub(crate) struct Numbers {
    names: HashMap<Vec<u8>, usize>,
    keys: Option<HashMap<Vec<u8>, usize>>,
}

/// How entries come to a stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum How {
    /// As a new list after the current one.
    New,
    Add,
    Replace,
}

impl Editor {
    /// The key of the location lists of this window, which can be new.
    pub(crate) fn location(&mut self, make: bool) -> Option<usize> {
        if let Some(key) = self.lists.of_window.get(&self.window_id) {
            return Some(*key);
        }
        make.then(|| {
            self.lists.last_key += 1;
            let key = self.lists.last_key;
            self.lists.of_window.insert(self.window_id, key);
            self.lists.stacks.insert(key, Stack::default());
            key
        })
    }
    /// A window is split: the new one has a copy of the lists. That of a window that shows the
    /// list itself is another window for it.
    pub fn share_lists(&mut self, window: usize) {
        let Some(&key) = self.lists.of_window.get(&self.window_id) else {
            return;
        };
        let stack = self.lists.stacks.get(&key).cloned().unwrap_or_default();
        if stack.buffer == Some(self.number) {
            self.lists.of_window.insert(window, key);
            return;
        }
        self.lists.last_key += 1;
        let new = self.lists.last_key;
        self.lists.of_window.insert(window, new);
        let mut lists = stack.lists;
        for list in &mut lists {
            self.lists.last_id += 1;
            list.id = self.lists.last_id;
        }
        let buffer = None;
        let stack = Stack {
            lists,
            buffer,
            ..stack
        };
        self.lists.stacks.insert(new, stack);
    }
    /// Forget the lists of windows that are not there any more.
    pub fn keep_lists(&mut self, windows: impl Fn(usize) -> bool) {
        let count = self.lists.of_window.len();
        if count == 0 {
            return;
        }
        self.lists.of_window.retain(|window, _| windows(*window));
        if self.lists.of_window.len() < count {
            let kept: HashSet<usize> = self.lists.of_window.values().copied().collect();
            let mut files = Vec::new();
            self.lists.stacks.retain(|key, stack| {
                let stays = *key == QUICKFIX || kept.contains(key);
                files.extend(stack.buffer.filter(|_| !stays));
                stays
            });
            for file in files {
                self.forget_list_file(file);
            }
        }
    }

    /// The entries follow the lines of the texts that are here.
    pub(crate) fn follow_entries(&mut self, from: usize, key: usize) {
        let Some(list) = self.lists.list(key) else {
            return;
        };
        let mut places: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for entry in list
            .entries
            .iter()
            .skip(from)
            .filter(|entry| entry.file > 0)
        {
            for line in [entry.line, entry.end_line] {
                if let Some(line) = usize::try_from(line).ok().filter(|line| *line > 0) {
                    places.entry(entry.file).or_default().push(line);
                }
            }
        }
        for (file, lines) in places {
            self.lists.files.insert(file);
            self.with_lines(file, |all| all.follow(lines));
        }
    }
    /// Its text is here now, so that its entries go with the lines from now on.
    pub(crate) fn follow_loaded(&mut self) {
        if !self.lists.files.contains(&self.number) {
            return;
        }
        let number = self.number;
        let lists = self.lists.stacks.values().flat_map(|stack| &stack.lists);
        let own = lists
            .flat_map(|list| &list.entries)
            .filter(|entry| entry.file == number);
        let lines = own.flat_map(|entry| [entry.line, entry.end_line]);
        let lines = lines.filter_map(|line| usize::try_from(line).ok().filter(|line| *line > 0));
        let mut lines: Vec<usize> = lines.collect();
        lines.extend(self.signs.lines(number));
        self.buffer.lines.follow(lines);
    }
    /// Bring the entries to where their lines are.
    pub fn settle_entries(&mut self) {
        if self.lists.files.is_empty() {
            return;
        }
        for file in self.loaded() {
            self.settle_entries_in(file);
        }
    }
    pub(crate) fn settle_entries_in(&mut self, file: usize) {
        if !self.lists.files.contains(&file) {
            return;
        }
        let moved = self.with_lines(file, |lines| lines.followed());
        let Some(moved) = moved.filter(|moved| !moved.is_empty()) else {
            return;
        };
        self.signs.move_with(file, &moved);
        let lists = self.lists.stacks.values_mut();
        let lists = lists.flat_map(|stack| &mut stack.lists);
        for entry in lists.flat_map(|list| &mut list.entries) {
            if entry.file != file {
                continue;
            }
            for line in [&mut entry.line, &mut entry.end_line] {
                let now = usize::try_from(*line).ok().and_then(|at| moved.get(&at));
                if let Some(now) = now {
                    *line = *now as i64;
                }
            }
        }
    }

    /// The number of a file that has a name.
    pub(crate) fn known_number(&self, numbers: &mut Numbers, name: &[u8]) -> Option<usize> {
        if let Some(number) = numbers.names.get(name) {
            return Some(*number);
        }
        let keys = numbers.keys.get_or_insert_with(|| {
            let named = |(name, number)| Some((recovery::key(name).ok()?, number));
            self.all_names().filter_map(named).collect()
        });
        let number = *keys.get(&recovery::key(name).ok()?)?;
        numbers.names.insert(name.to_vec(), number);
        Some(number)
    }
    /// The number of a file of the output, which nobody has to have named before.
    pub(crate) fn number_for(&mut self, numbers: &mut Numbers, name: &[u8]) -> usize {
        if name.is_empty() {
            return 0;
        }
        if let Some(number) = self.known_number(numbers, name) {
            return number;
        }
        let plain = Some(find::plain(name)).filter(|plain| !plain.is_empty());
        let number = self.new_file(plain.as_deref().unwrap_or(name));
        if let (Some(keys), Ok(key)) = (&mut numbers.keys, recovery::key(name)) {
            keys.insert(key, number);
        }
        numbers.names.insert(name.to_vec(), number);
        number
    }
    /// The entries that some lines make, which go on after others.
    fn entries_of<'a>(
        &mut self,
        formats: &[Format],
        state: &mut State,
        before: &mut Vec<Entry>,
        lines: impl Iterator<Item = &'a [u8]>,
    ) -> Result<()> {
        let mut numbers = Numbers::default();
        for line in lines {
            self.checkpoint()?;
            match self.read_output(formats, state, line)? {
                Made::Nothing => {}
                Made::Entry(mut said) => {
                    let file = self.number_for(&mut numbers, &std::mem::take(&mut said.file));
                    before.push(Entry::new(said, file));
                }
                Made::More(mut said) => {
                    let file = self.number_for(&mut numbers, &std::mem::take(&mut said.file));
                    match before.last_mut() {
                        Some(last) => last.go_on(said, file),
                        None => before.push(Entry::new(said, file)),
                    }
                }
            }
        }
        Ok(())
    }
    /// Make a list after the current one, which takes the place of the later ones.
    fn new_list(&mut self, key: usize, title: Vec<u8>) {
        self.lists.last_id += 1;
        let list = List {
            id: self.lists.last_id,
            title,
            ..List::default()
        };
        let stack = self.lists.stacks.entry(key).or_default();
        stack.lists.truncate(stack.at + 1);
        stack.lists.push(list);
        let extra = stack.lists.len().saturating_sub(MOST);
        stack.lists.drain(..extra);
        stack.at = stack.lists.len() - 1;
    }
    /// Read output into the lists of a key. The errors of the format come before anything is
    /// changed.
    pub(crate) fn fill<'a>(
        &mut self,
        key: usize,
        how: How,
        title: Vec<u8>,
        format: &[u8],
        lines: impl Iterator<Item = &'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let formats = self.formats_of(format)?;
        let known = self.lists.list(key).filter(|_| how == How::Add);
        let mut state = known.map(|list| list.state.clone()).unwrap_or_default();
        // A line can go on with the last one that is there.
        let last = known.and_then(|list| list.entries.last().cloned());
        let had = usize::from(last.is_some());
        let mut entries: Vec<Entry> = last.into_iter().collect();
        self.entries_of(&formats, &mut state, &mut entries, lines)?;
        if had == 1 {
            let last = entries.remove(0);
            let known = self.lists.list_mut(key).and_then(|l| l.entries.last_mut());
            known.into_iter().for_each(|known| *known = last.clone());
        }
        self.put_entries(key, how, title, entries, out)?;
        if let Some(list) = self.lists.list_mut(key) {
            list.state = state;
        }
        Ok(())
    }
    /// Give the lists of a key some entries.
    pub(crate) fn put_entries(
        &mut self,
        key: usize,
        how: How,
        title: Vec<u8>,
        mut entries: Vec<Entry>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.settle_entries();
        let mut how = how;
        if how == How::New || self.lists.list(key).is_none() {
            self.new_list(key, title);
            how = How::New;
        } else if how == How::Replace {
            let state = State::default();
            if let Some(list) = self.lists.list_mut(key) {
                (list.title, list.state) = (title, state);
                list.entries.clear();
            }
        }
        let Some(list) = self.lists.list_mut(key) else {
            return Ok(());
        };
        let from = list.entries.len();
        list.entries.append(&mut entries);
        list.tick += 1;
        if from == 0 {
            list.at = list.first();
        }
        self.follow_entries(from, key);
        self.show_list(key, (how == How::Add).then_some(from), out)
    }

    /// The functions of this file.
    pub(crate) fn on_lists(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let (gets, first) = match name {
            b"getqflist" => (true, 0),
            b"setqflist" => (false, 0),
            b"getloclist" => (true, 1),
            b"setloclist" => (false, 1),
            _ => return Ok(None),
        };
        let given_rest = &given[first..];
        let mut key = Some(QUICKFIX);
        let mut shape = None;
        if first == 1 {
            shape = self.window_named(&given[0], out)?;
            let Some(shape) = &shape else {
                return Ok(Some(match (gets, given_rest.is_empty()) {
                    (true, true) => Vec::new().into(),
                    (true, false) => dictionary([]),
                    _ => Number(-1),
                }));
            };
            key = self.lists.of_window.get(&shape.id).copied();
        }
        self.settle_entries();
        if gets {
            let what = match given_rest.first() {
                None => {
                    let list = key.and_then(|key| self.lists.list(key));
                    let entries = list.map_or(&[][..], |list| &list.entries);
                    return Ok(Some(self.described(entries)));
                }
                Some(what @ Value::Dict(_)) => what,
                Some(_) => return Err(DICTIONARY),
            };
            if let Some(lines) = item(what, "lines") {
                return self.parsed(&lines, what).map(Some);
            }
            return self.asked(key, first == 1, what, out).map(Some);
        }
        self.may_set_lists()?;
        let Value::List(items) = &given_rest[0] else {
            return Err(LIST);
        };
        let items = items.items.borrow().clone();
        let action = match given_rest.get(1) {
            None => b' ',
            Some(Text(text)) => match text[..] {
                [action @ (b' ' | b'a' | b'r' | b'u' | b'f')] => action,
                _ => {
                    let text = text.clone();
                    return Err(self.blame(&text, BAD_ACTION));
                }
            },
            Some(_) => return Err(TEXT),
        };
        let what = match given_rest.get(2) {
            None => None,
            Some(what @ Value::Dict(_)) => Some(what),
            Some(_) => return Err(DICTIONARY),
        };
        let key = match key {
            Some(key) => key,
            None => {
                self.lists.last_key += 1;
                let key = self.lists.last_key;
                let window = shape.map_or(self.window_id, |shape| shape.id);
                self.lists.of_window.insert(window, key);
                key
            }
        };
        if action == b'f' {
            if let Some(stack) = self.lists.stacks.get_mut(&key) {
                (stack.lists, stack.at) = (Vec::new(), 0);
                self.show_list(key, None, out)?;
            }
            return Ok(Some(Number(0)));
        }
        let title = match key {
            QUICKFIX => &b":setqflist()"[..],
            _ => b":setloclist()",
        };
        let done = match what {
            Some(what) => self.set_properties(key, action, title, what, out)?,
            None => {
                let (entries, all) = self.entries_from(&items);
                let how = match action {
                    b'a' => How::Add,
                    b' ' => How::New,
                    _ => How::Replace,
                };
                let empty =
                    action != b'a' || self.lists.list(key).is_none_or(|l| l.entries.is_empty());
                self.put_entries(key, how, title.to_vec(), entries, out)?;
                // Measured: here the first one is the current one, whatever it is.
                if let Some(list) = self.lists.list_mut(key).filter(|_| empty) {
                    list.at = 0;
                }
                if !all {
                    let unknown = std::mem::take(&mut self.detail);
                    return Err(self.blame(&unknown, "Buffer not found"));
                }
                true
            }
        };
        Ok(Some(Number(if done { 0 } else { -1 })))
    }
    /// The entries of a list of dictionaries, and whether all buffers that they name are there.
    fn entries_from(&mut self, items: &[Value]) -> (Vec<Entry>, bool) {
        let mut numbers = Numbers::default();
        let (mut entries, mut all) = (Vec::with_capacity(items.len()), true);
        for one in items.iter().filter(|one| matches!(one, Value::Dict(_))) {
            let text = |name: &str| {
                let value = item(one, name).and_then(|value| value.text().ok());
                value.unwrap_or_default()
            };
            let number = |name: &str| {
                let value = item(one, name).and_then(|value| value.number().ok());
                value.unwrap_or(0)
            };
            let (name, buffer) = (text("filename"), number("bufnr"));
            let mut file = self.number_for(&mut numbers, &name);
            if buffer != 0 {
                let known = usize::try_from(buffer).unwrap_or(0);
                file = match self.name_of(known) {
                    Some(_) => known,
                    None => {
                        self.detail = buffer.to_string().into();
                        all = false;
                        0
                    }
                };
            }
            let pattern = text("pattern");
            let line = number("lnum");
            let valid = file > 0 && (line > 0 || !pattern.is_empty());
            let valid = item(one, "valid").map_or(valid, |on| on.is_true().unwrap_or(false));
            entries.push(Entry {
                file,
                line,
                end_line: number("end_lnum"),
                col: number("col") as i32,
                end_col: number("end_col") as i32,
                on_screen: number("vcol") != 0,
                number: number("nr") as i32,
                kind: text("type").first().copied().unwrap_or(0),
                pattern,
                module: text("module"),
                text: text("text"),
                valid,
                data: item(one, "user_data"),
            });
        }
        (entries, all)
    }
    /// getqflist() with lines: the entries that they make, which no list gets.
    fn parsed(&mut self, lines: &Value, what: &Value) -> Result<Value> {
        let format = match item(what, "efm") {
            Some(Text(format)) => format,
            Some(_) => return Ok(dictionary([])),
            None => self.value("errorformat").to_vec(),
        };
        let Some(lines) = texts_in(lines).filter(|_| matches!(lines, Value::List(_))) else {
            return Ok(dictionary([]));
        };
        let formats = self.formats_of(&format)?;
        let (mut entries, mut state) = (Vec::new(), State::default());
        let lines = lines.iter().map(|line| &line[..]);
        self.entries_of(&formats, &mut state, &mut entries, lines)?;
        Ok(dictionary([("items", self.described(&entries))]))
    }
    /// The list that a dictionary means, by its place in the stack or its identity.
    fn meant(&self, key: usize, what: &Value) -> Option<usize> {
        let stack = self.lists.stacks.get(&key)?;
        let mut at = stack.at;
        if let Some(nr) = item(what, "nr") {
            at = match nr {
                Number(0) => at,
                Number(nr) => usize::try_from(nr).ok()?.checked_sub(1)?,
                Text(text) if text == b"$" => stack.lists.len().checked_sub(1)?,
                _ => return None,
            };
        }
        match item(what, "id") {
            Some(Number(0)) | None => {}
            Some(Number(id)) => {
                at = (stack.lists.iter()).position(|list| i64::try_from(list.id) == Ok(id))?;
            }
            Some(_) => return None,
        }
        (at < stack.lists.len()).then_some(at)
    }
    /// getqflist() and getloclist() with a dictionary of what they are asked.
    fn asked(
        &mut self,
        key: Option<usize>,
        location: bool,
        what: &Value,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let all = item(what, "all").is_some();
        let wants = |name: &str| all || item(what, name).is_some();
        let stack = key.and_then(|key| self.lists.stacks.get(&key));
        let count = stack.map_or(0, |stack| stack.lists.len());
        let file = stack.and_then(|stack| stack.buffer).unwrap_or(0);
        let at = key.and_then(|key| self.meant(key, what));
        let mut items: Vec<(&str, Value)> = Vec::new();
        if wants("winid") || location && wants("filewinid") {
            let (shows, owner) = match key {
                Some(key) => self.windows_of_list(key, out)?,
                None => (None, None),
            };
            if wants("winid") {
                items.push(("winid", number(shows.unwrap_or(0))));
            }
            if location && wants("filewinid") {
                // Measured: only the window with the list tells which window it is of.
                let owner = owner.filter(|_| shows == Some(self.window_id));
                items.push(("filewinid", number(owner.unwrap_or(0))));
            }
        }
        if wants("qfbufnr") {
            items.push(("qfbufnr", number(file)));
        }
        if wants("nr") {
            let asks_last = matches!(item(what, "nr"), Some(Text(text)) if text == b"$");
            let nr = if asks_last {
                count
            } else {
                at.map_or(0, |at| at + 1)
            };
            items.push(("nr", number(nr)));
        }
        let list = at.and_then(|at| {
            let stack = self.lists.stacks.get(&key?)?;
            stack.lists.get(at)
        });
        let none = List::default();
        let list = list.unwrap_or(&none);
        let index = match item(what, "idx") {
            Some(Number(index)) if index > 0 => usize::try_from(index).ok(),
            _ => None,
        };
        if wants("changedtick") {
            items.push(("changedtick", number(list.tick)));
        }
        if wants("context") {
            let context = list.context.clone();
            items.push(("context", context.unwrap_or(Text(Vec::new()))));
        }
        if wants("id") {
            items.push(("id", number(list.id)));
        }
        if wants("idx") {
            let own = if list.entries.is_empty() {
                0
            } else {
                list.at + 1
            };
            let asked = index.map(|at| if at > list.entries.len() { 0 } else { at });
            items.push(("idx", number(asked.unwrap_or(own))));
        }
        if wants("items") {
            let entries = match index {
                Some(at) => list.entries.get(at - 1..at).unwrap_or_default(),
                None => &list.entries,
            };
            items.push(("items", self.described(entries)));
        }
        if wants("quickfixtextfunc") {
            let says = list.says.clone();
            items.push(("quickfixtextfunc", says.unwrap_or(Text(Vec::new()))));
        }
        if wants("size") {
            items.push(("size", number(list.entries.len())));
        }
        if wants("title") {
            items.push(("title", Text(list.title.clone())));
        }
        Ok(dictionary(items))
    }
    /// setqflist() and setloclist() with a dictionary.
    fn set_properties(
        &mut self,
        key: usize,
        action: u8,
        usual: &[u8],
        what: &Value,
        out: &mut dyn Write,
    ) -> Result<bool> {
        let title = item(what, "title").and_then(|title| title.text().ok());
        let has_list = self.lists.list(key).is_some();
        let new = action == b' ' || !has_list;
        let mut at = None;
        if has_list && !new {
            at = Some(match self.meant(key, what) {
                Some(at) => at,
                None => return Ok(false),
            });
        } else if new && has_list && item(what, "nr").is_some() {
            // A new list comes after that one.
            let Some(after) = self.meant(key, what) else {
                return Ok(false);
            };
            if let Some(stack) = self.lists.stacks.get_mut(&key) {
                stack.at = after;
            }
        }
        // What is wrong with the text changes nothing.
        let mut entries = None;
        let (mut result, mut parsed) = (true, false);
        let mut state = State::default();
        if let Some(lines) = item(what, "lines") {
            let format = match item(what, "efm") {
                Some(Text(format)) => Some(format),
                Some(_) => None,
                None => Some(self.value("errorformat").to_vec()),
            };
            let texts = texts_in(&lines).filter(|_| matches!(lines, Value::List(_)));
            match (texts, format) {
                (Some(lines), Some(format)) => {
                    // Measured: reading the lines takes an identity too.
                    self.lists.last_id += 1;
                    let formats = self.formats_of(&format)?;
                    let mut made = Vec::new();
                    let lines = lines.iter().map(|line| &line[..]);
                    self.entries_of(&formats, &mut state, &mut made, lines)?;
                    (entries, parsed) = (Some(made), true);
                }
                _ => result = false,
            }
        }
        if let Some(items) = item(what, "items") {
            match items {
                Value::List(items) => {
                    let items = items.items.borrow().clone();
                    (entries, parsed) = (Some(self.entries_from(&items).0), false);
                    self.detail.clear();
                }
                _ => result = false,
            }
        }
        if new {
            self.settle_entries();
            self.new_list(key, title.clone().unwrap_or_else(|| usual.to_vec()));
        }
        let Some(stack) = self.lists.stacks.get_mut(&key) else {
            return Ok(false);
        };
        let place = at.unwrap_or(stack.at);
        let Some(list) = stack.lists.get_mut(place) else {
            return Ok(false);
        };
        let mut from = None;
        if let Some(title) = title {
            list.title = title;
        }
        let refilled = entries.is_some();
        if let Some(mut entries) = entries {
            match action {
                b'a' => from = Some(list.entries.len()),
                _ => list.entries.clear(),
            }
            list.state = state;
            let empty = list.entries.is_empty();
            list.entries.append(&mut entries);
            if empty {
                list.at = if parsed { list.first() } else { 0 };
            }
        }
        if let Some(context) = item(what, "context") {
            list.context = Some(context);
        }
        if let Some(says) = item(what, "quickfixtextfunc") {
            list.says = Some(says).filter(|says| !matches!(says, Text(text) if text.is_empty()));
        }
        if let Some(index) = item(what, "idx") {
            let last = list.entries.len();
            let index = match index {
                Number(index) => usize::try_from(index).unwrap_or(0).min(last),
                Text(text) if text == b"$" => last,
                _ => 0,
            };
            match index.checked_sub(1) {
                Some(index) => list.at = index,
                None => result = false,
            }
        }
        if result || refilled || new {
            list.tick += 1;
        }
        let current = place == stack.at;
        if refilled {
            // The entries of a list that is not the current one follow their lines too.
            let own = std::mem::replace(&mut stack.at, place);
            self.follow_entries(from.unwrap_or(0), key);
            if let Some(stack) = self.lists.stacks.get_mut(&key) {
                stack.at = own;
            }
        }
        if current {
            match refilled || new {
                true => self.show_list(key, from, out)?,
                false => self.title_list(key, out)?,
            }
        }
        Ok(result)
    }

    fn described(&self, entries: &[Entry]) -> Value {
        let mut files = HashMap::new();
        let all = entries.iter().map(|entry| {
            let there = || self.name_of(entry.file).is_some();
            entry.described(*files.entry(entry.file).or_insert_with(there))
        });
        all.collect::<Vec<_>>().into()
    }
    /// The names of all files, each with its number.
    fn all_names(&self) -> impl Iterator<Item = (&[u8], usize)> {
        let all = self.known_files();
        all.filter_map(|number| Some((self.name_of(number)?, number)))
            .filter(|(name, _)| !name.is_empty())
    }
    fn may_set_lists(&self) -> Result<()> {
        self.may(super::locks::Changes::Names)
    }
    /// The file of a list goes with it.
    fn forget_list_file(&mut self, file: usize) {
        if file != self.number && !self.elsewhere.contains(&file) {
            self.drop_file(file, Deletion::Wipe);
        }
    }
    /// Put lines into the file that shows a list, all of them or more of them.
    pub(crate) fn write_list(&mut self, file: usize, lines: Vec<Vec<u8>>, from: Option<usize>) {
        self.there_do(file, |editor| {
            let new: Vec<Line> = lines.into_iter().map(super::builtin::one_line).collect();
            let rows = editor.buffer.rows();
            let (at, gone) = match from {
                Some(from) if from > 0 => (rows.min(from), 0),
                _ => (0, rows),
            };
            let dot = editor.buffer.dot;
            editor.buffer.replace(at, gone, new);
            // Nobody takes back what a list says.
            editor.buffer.forget_changes();
            editor.buffer.saved();
            editor.buffer.focus(dot);
        });
    }
}

/// The lines of a text, or those of a list that are texts.
pub(crate) fn texts_in(value: &Value) -> Option<Vec<Vec<u8>>> {
    match value {
        Text(text) => {
            let text = text.strip_suffix(b"\n").unwrap_or(text);
            let none = text.is_empty();
            let lines = text.split(|&b| b == b'\n').map(<[u8]>::to_vec);
            Some(if none { Vec::new() } else { lines.collect() })
        }
        Value::List(list) => {
            let items = list.items.borrow();
            let texts = items.iter().filter_map(|item| match item {
                Text(text) => Some(text.clone()),
                _ => None,
            });
            Some(texts.collect())
        }
        _ => None,
    }
}
