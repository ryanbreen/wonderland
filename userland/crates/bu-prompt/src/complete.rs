//! Completion of the word before the cursor.
use crate::{
    editor::{Alert, Ask, Change, Done, Editor, Fine, Host, Pending, Step},
    functions::Function::{self, *},
    history::History,
    keys,
    paint::{Paint, Shown},
    settings::{Settings, Switch},
    words::{is_directory, quoted},
};

/// What a key asks to complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What the place in the line asks for.
    Any,
    Commands,
    Files,
    /// Files, or those that the word matches as a pattern.
    Paths,
    Users,
    Hosts,
    Variables,
    Glob,
}

/// The words that can stand in the line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// Where the word starts that they replace.
    pub start: usize,
    /// The part of the word before each name, with its quotes.
    pub head: Vec<u8>,
    /// The directory that this part names.
    pub directory: Vec<u8>,
    /// How long the part of the name is that the line has.
    pub typed: usize,
    /// The quote that is open at the cursor.
    pub quote: Option<u8>,
    /// Whether that quote starts after `head`.
    pub opens: bool,
    /// The names as they are, without quotes.
    pub names: Vec<Vec<u8>>,
    /// They are files, of which a list shows the kind and the last part.
    pub files: bool,
    /// They are commands, which can be files in the directories of `PATH`.
    pub commands: bool,
    /// The word is a pattern that finds them. It stays while more than one
    /// does.
    pub pattern: bool,
    /// They need no quotes.
    pub ready: bool,
    /// They are values of a command. No `=`, `:`, or `@` in them gets a backslash, and one that
    /// ends with `/`, `=`, or `:` goes on, so nothing follows it.
    pub values: bool,
    /// What follows the only match, which is a blank for most of them.
    pub suffix: Vec<u8>,
    /// What the file system says about each name, if that is known already. Without it, a list
    /// asks.
    pub looks: Vec<Look>,
}

/// What a list or a menu shows of a name besides its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The character for the kind of file.
    pub mark: Option<u8>,
    /// Its keys in `LS_COLORS`.
    pub kinds: Vec<Vec<u8>>,
    /// What follows it, if it is a directory.
    pub slash: Option<Vec<u8>>,
}

impl Matches {
    /// Ask about all names now, which can be files of this system, so that the editor does not
    /// touch one for them.
    pub fn look(&mut self, settings: &Settings, host: &mut dyn Host) {
        let looks = (0..self.names.len()).map(|at| {
            let path = [&self.directory[..], &self.names[at]].concat();
            let folder = self.files && is_directory(&path);
            Look {
                mark: match settings.is(Switch::VisibleStats) {
                    true => self.mark(at, host),
                    false => folder.then_some(b'/'),
                },
                kinds: self.kinds(at, settings, host),
                slash: folder.then(|| self.slash(at, settings, host)).flatten(),
            }
        });
        self.looks = looks.collect();
    }

    fn mark(&self, at: usize, host: &mut dyn Host) -> Option<u8> {
        if let Some(look) = self.looks.get(at).filter(|_| self.files) {
            return look.mark;
        }
        if self.commands {
            // Every program can run, so only a link says something, or a folder here.
            let name = &self.names[at];
            if is_directory(name) {
                return Some(b'/');
            }
            let path = host.program(name)?;
            return host.kind_of(&path).filter(|kind| *kind == b'@');
        }
        if !self.files {
            return None;
        }
        let path = [&self.directory[..], &self.names[at]].concat();
        host.kind_of(&path)
    }

    fn kinds(&self, at: usize, settings: &Settings, host: &mut dyn Host) -> Vec<Vec<u8>> {
        if let Some(look) = self.looks.get(at) {
            return look.kinds.clone();
        }
        let paint = Paint::new(&host.colors(), false, settings.is(Switch::ColoredStats));
        let kinds = paint.and_then(|paint| paint.asks()).map(|follows| {
            let path = path_of(&self.names[at], self, host);
            host.kinds(&path, follows)
        });
        let kinds = kinds.unwrap_or_default().into_iter();
        kinds.map(|kind| kind.as_bytes().to_vec()).collect()
    }

    fn slash(&self, at: usize, settings: &Settings, host: &mut dyn Host) -> Option<Vec<u8>> {
        let name = &self.names[at];
        if !self.files || self.names.len() < 2 || name.ends_with(b"/") {
            return None;
        }
        if let Some(look) = self.looks.get(at) {
            return look.slash.clone();
        }
        let path = [&self.directory[..], name].concat();
        let slash = host.slash(&path, name.len() == self.typed, settings);
        slash.map(<[u8]>::to_vec)
    }

    pub fn is_variable(&self) -> bool {
        self.names.iter().any(|name| name.starts_with(b"$"))
    }

    /// Names that only a list shows.
    pub(crate) fn plain(names: Vec<Vec<u8>>) -> Self {
        Self {
            names,
            files: true,
            ready: true,
            ..Self::default()
        }
    }
}

/// The file whose color a name in a list has.
fn path_of(name: &[u8], matches: &Matches, host: &mut dyn Host) -> Vec<u8> {
    if matches.files {
        return [&matches.directory[..], name].concat();
    }
    if let Some(rest) = name.strip_prefix(b"~") {
        let user = rest.strip_suffix(b"/").unwrap_or(rest);
        return host.home(user).unwrap_or_default();
    }
    if matches.commands && host.kinds(name, false).is_empty() {
        return host.program(name).unwrap_or_default();
    }
    name.to_vec()
}

/// The matches that `menu-complete` goes through.
#[derive(Clone, Debug)]
pub struct Menu {
    matches: Matches,
    /// The text that they replace, and the one that shows.
    old: Vec<u8>,
    index: usize,
    shown: usize,
    /// Whether the text that shows has the quote in it that was after the
    /// cursor.
    closed: bool,
}

/// A list that needs an answer, or has more pages.
#[derive(Clone, Debug)]
pub struct Pager {
    rows: Vec<Vec<u8>>,
    at: usize,
    asks: bool,
    /// The answer rings the bell, as no match comes into the line.
    rings: bool,
}

/// The start that all names have.
pub fn common(names: &[Vec<u8>], any_case: bool) -> Vec<u8> {
    let Some(first) = names.first() else {
        return Vec::new();
    };
    let same = |a: u8, b: u8| a == b || any_case && a.eq_ignore_ascii_case(&b);
    let mut len = first.len();
    for name in names {
        let pairs = first.iter().zip(name);
        len = len.min(pairs.take_while(|(a, b)| same(**a, **b)).count());
    }
    // No character is cut in two.
    while len < first.len() && len > 0 && first[len] & 0xc0 == 0x80 {
        len -= 1;
    }
    first[..len].to_vec()
}

/// Names in columns, sorted down each one or across the rows. The mark after
/// a name, which its flag says that it has, does not make the columns wider.
fn columns(names: &[Shown], width: usize, most: i64, across: bool) -> Vec<Vec<u8>> {
    let each = names.iter().map(|name| name.width).max().unwrap_or(0) + 2;
    let mut count = (width / each).max(1);
    // A name can reach the edge without the blanks after it.
    if count > 1 && count * each >= width {
        count -= 1;
    }
    match usize::try_from(most) {
        Ok(0) => count = 1,
        Ok(most) => count = ((most.min(width)) / each).max(1),
        Err(_) => {}
    }
    let rows = names.len().div_ceil(count);
    let mut out = Vec::new();
    for row in 0..rows {
        let mut text = Vec::new();
        let places: Vec<usize> = if across {
            (row * count..names.len().min((row + 1) * count)).collect()
        } else {
            (row..names.len()).step_by(rows).collect()
        };
        for (i, &place) in places.iter().enumerate() {
            let name = &names[place];
            text.extend(&name.text);
            if i + 1 < places.len() {
                let own = name.width + usize::from(name.marked);
                text.extend(std::iter::repeat_n(b' ', each - own));
            }
        }
        out.push(text);
    }
    out
}

/// How many columns a text takes.
fn width_of(text: &[u8]) -> usize {
    let characters = bu_locale::units(text);
    characters
        .map(|(c, _)| bu_locale::wcwidth(c).max(0) as usize)
        .sum()
}

impl Editor {
    /// The word with a name, or with the start of one.
    fn quoted(&self, name: &[u8], matches: &Matches, host: &mut dyn Host) -> Vec<u8> {
        let mut text = matches.head.clone();
        text.extend(matches.quote.filter(|_| matches.opens));
        if matches.ready {
            text.extend(name);
        } else if matches.values {
            text.extend(quoted(name, matches.quote, matches.head.is_empty(), b""));
        } else {
            text.extend(host.quote(name, matches.quote, matches.head.is_empty()));
        }
        text
    }

    /// The start that all matches have, for the text that they replace.
    fn shared(&self, matches: &Matches, old: &[u8]) -> Vec<u8> {
        let any_case = self.settings.is(Switch::CompletionIgnoreCase);
        let start = common(&matches.names, any_case);
        if any_case {
            // The first name whose case is that of the line gives the text.
            let typed = old.get(matches.head.len()..).unwrap_or_default();
            let quote = typed.first().filter(|b| b"'\"".contains(b));
            let typed = &typed[quote.into_iter().len()..];
            if let Some(name) = matches.names.iter().find(|name| name.starts_with(typed)) {
                return name[..start.len()].to_vec();
            }
        }
        start
    }

    /// What comes after a match, for the text that follows it, and whether that
    /// takes the place of the quote with which this text begins.
    fn after_match(
        &self,
        name: &[u8],
        matches: &Matches,
        host: &mut dyn Host,
        rest: &[u8],
    ) -> (Vec<u8>, bool) {
        let path = [&matches.directory[..], name].concat();
        let mut suffix = matches.suffix.clone();
        if matches.values && matches!(name.last(), Some(b'/' | b'=' | b':')) {
            return (Vec::new(), false);
        }
        if let Some(at) = matches.names.iter().position(|own| own == name) {
            suffix = matches.slash(at, &self.settings, host).unwrap_or(suffix);
        }
        if matches.commands && is_directory(name) {
            suffix = b"/".to_vec();
        }
        if suffix == b"/" {
            // The quote ends before the slash where the name needs it.
            let quote = matches.quote.filter(|_| host.needs_quotes(&path));
            let mut text: Vec<u8> = quote.into_iter().collect();
            let after = rest.strip_prefix(&text[..]).unwrap_or(rest);
            let taken = after.len() < rest.len();
            text.extend((!after.starts_with(b"/")).then_some(b'/'));
            return (text, taken);
        }
        let mut text: Vec<u8> = matches.quote.into_iter().collect();
        // The cursor goes over the quote that ends the word.
        let taken = !text.is_empty() && rest == text && suffix == b" ";
        if !taken && !rest.is_empty() {
            return (Vec::new(), false);
        }
        text.extend(suffix);
        (text, taken)
    }

    pub(crate) fn complete(&mut self, how: Function, kind: Kind, host: &mut dyn Host) -> Done {
        if self.settings.is(Switch::DisableCompletion) {
            return self.insert_times(b"\t");
        }
        let menu = matches!(how, MenuComplete | MenuCompleteBackward | OldMenuComplete);
        let back = (how == MenuCompleteBackward) != (self.times() < 0);
        if menu && self.menu.is_some() && self.last.is_some_and(is_menu) {
            return self.next_match(back, false, host);
        }
        self.menu = None;
        // A key that changed the word is the first one for the new word.
        let words = self.now == Some(DynamicCompleteHistory);
        let again = self.last == self.now && self.now.is_some() && (words || !self.completed);
        let given = self.given.take();
        if given.is_none() && kind == Kind::Any && host.makes(&self.line, self.point) {
            self.pending = Pending::Matches(how);
            return Ask(Step::Match {
                key: self.key,
                how: self.kind_of_completion(how, again),
            });
        }
        self.completed = false;
        let found = given.or_else(|| host.matches(&self.line, self.point, kind, &self.settings));
        let found = found.map(|mut found| {
            // For vi, nothing is the pattern that finds all files but hidden ones.
            if kind == Kind::Paths && found.typed == 0 {
                found.names.retain(|name| !name.starts_with(b"."));
            }
            found
        });
        let Some(mut matches) = found.filter(|found| !found.names.is_empty()) else {
            return Alert;
        };
        let start = matches.start.min(self.point);
        let old = self.line[start..self.point].to_vec();
        match how {
            PossibleCompletions => return self.list(&matches, host),
            InsertCompletions => {
                let names = std::mem::take(&mut matches.names);
                let names = names.iter().map(|name| {
                    if matches.opens && matches.quote.is_some() && !host.needs_quotes(name) {
                        return [&matches.head[..], name].concat();
                    }
                    let mut text = self.quoted(name, &matches, host);
                    text.extend(matches.quote);
                    text
                });
                let mut text = names.collect::<Vec<_>>().join(&b' ');
                text.push(b' ');
                self.replace(start..self.point, &text);
                return Fine;
            }
            // The only match is no menu, and the next key completes again.
            _ if menu && matches.names.len() > 1 => {
                let lists = self.settings.is(Switch::ShowAllIfAmbiguous);
                let list = lists.then(|| self.list(&matches, host));
                if let Pending::Pager(pager @ Pager { asks: true, .. }) = &mut self.pending {
                    pager.rings = true;
                    // The line stays, and the next key asks again.
                    return list.unwrap_or(Alert);
                }
                let late = list.is_some();
                self.menu = Some(Menu {
                    shown: old.len(),
                    old,
                    index: usize::MAX,
                    closed: false,
                    matches,
                });
                if how != OldMenuComplete && self.settings.is(Switch::MenuCompleteDisplayPrefix) {
                    if let Some(menu) = self.menu.clone() {
                        let text = self.shared(&menu.matches, &menu.old);
                        let text = self.quoted(&text, &menu.matches, host);
                        if text.len() >= menu.old.len() {
                            self.put_match(&text, late, false);
                        }
                        self.ring();
                        return list.unwrap_or(Fine);
                    }
                }
                let done = self.next_match(back, late, host);
                return list.unwrap_or(done);
            }
            _ => {}
        }
        if let [name] = &matches.names[..] {
            let mut text = self.quoted(name, &matches, host);
            let mut end = self.point;
            if self.settings.is(Switch::SkipCompletedText) {
                // The part of the match that is there already is not put
                // again.
                let new = text.get(old.len()..).unwrap_or_default();
                let pairs = new.iter().zip(&self.line[self.point..]);
                end += pairs.take_while(|(a, b)| a == b).count();
                self.delete(self.point..end);
            }
            let rest = &self.line[self.point..];
            let (mut after, taken) = self.after_match(name, &matches, host, rest);
            if taken {
                self.delete(self.point..self.point + 1);
                if matches.suffix == b" " {
                    text.push(after.remove(0));
                }
            }
            self.completed = text != old || !after.is_empty();
            if text != old {
                self.replace(start..self.point, &text);
            }
            // The first undo takes only this.
            self.insert_text(&after);
            return Fine;
        }
        let start_of_all = self.shared(&matches, &old);
        let mut text = self.quoted(&start_of_all, &matches, host);
        // Quotes around nothing stay.
        let empty = start_of_all.is_empty() && old.starts_with(&matches.head);
        if start_of_all.len() < matches.typed || empty || matches.pattern {
            text.clone_from(&old);
        }
        let changed = text != old;
        self.completed = changed;
        if changed && self.settings.is(Switch::ShowAllIfAmbiguous) {
            // The list comes below the line as it was.
            self.later = Some((start..self.point, text));
            return self.list(&matches, host);
        }
        if changed {
            self.replace(start..self.point, &text);
        } else {
            // The key counts for the next undo also when it put nothing.
            self.remember(Change::Begin);
            self.remember(Change::End);
        }
        let at_once = self.settings.is(Switch::ShowAllIfAmbiguous)
            || self.settings.is(Switch::ShowAllIfUnmodified) && !changed && !words;
        if at_once || again && !changed {
            return self.list(&matches, host);
        }
        let quiet = changed && self.settings.is(Switch::ShowAllIfUnmodified);
        if quiet || self.is_vi() {
            Fine
        } else {
            Alert
        }
    }

    /// The character for `COMP_TYPE` of bash(1).
    fn kind_of_completion(&self, how: Function, again: bool) -> u8 {
        match how {
            PossibleCompletions => b'?',
            InsertCompletions => b'*',
            MenuComplete | MenuCompleteBackward | OldMenuComplete => b'%',
            _ if self.settings.is(Switch::ShowAllIfAmbiguous) => b'!',
            _ if self.settings.is(Switch::ShowAllIfUnmodified) => b'@',
            _ if again => b'?',
            _ => b'\t',
        }
    }

    /// Show a match of a menu, at once or after the list below the line. With
    /// `taken`, it has the quote in it that was after the cursor. That one
    /// comes back with the next match that does not have it.
    fn put_match(&mut self, text: &[u8], late: bool, taken: bool) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let start = self.point - menu.shown;
        let was_taken = std::mem::replace(&mut menu.closed, taken);
        menu.shown = text.len();
        let quote = menu.matches.quote.filter(|_| was_taken && !taken);
        let range = start..self.point + usize::from(taken && !was_taken);
        if late {
            self.later = Some((range, text.to_vec()));
        } else if let Some(quote) = quote {
            self.replace(range, &[text, &[quote]].concat());
            self.point -= 1;
        } else {
            self.replace(range, text);
        }
    }

    /// Show the next match of a menu. After the last one comes the start that
    /// all of them have.
    fn next_match(&mut self, back: bool, late: bool, host: &mut dyn Host) -> Done {
        let Some(mut menu) = self.menu.take() else {
            return Alert;
        };
        let count = menu.matches.names.len();
        let steps = self.times().unsigned_abs().min(1 << 16) as usize;
        for _ in 0..steps {
            menu.index = match (menu.index, back) {
                (usize::MAX, false) => 0,
                (usize::MAX, true) => count - 1,
                (index, false) if index + 1 == count => usize::MAX,
                (index, false) => index + 1,
                (0, true) => usize::MAX,
                (index, true) => index - 1,
            };
        }
        let mut taken = false;
        let text = match menu.matches.names.get(menu.index) {
            Some(name) => {
                let mut text = self.quoted(name, &menu.matches, host);
                let quote = menu.matches.quote.filter(|_| menu.closed);
                let mut rest: Vec<u8> = quote.into_iter().collect();
                rest.extend(&self.line[self.point..]);
                let after;
                (after, taken) = self.after_match(name, &menu.matches, host, &rest);
                text.extend(after);
                text
            }
            None if menu.matches.pattern => menu.old.clone(),
            None => {
                let start = self.shared(&menu.matches, &menu.old);
                self.quoted(&start, &menu.matches, host)
            }
        };
        let ended = menu.index == usize::MAX;
        self.menu = Some(menu);
        self.put_match(&text, late, taken);
        if ended {
            Alert
        } else {
            Fine
        }
    }

    pub(crate) fn list(&mut self, matches: &Matches, host: &mut dyn Host) -> Done {
        let marks = self.settings.is(Switch::VisibleStats);
        let mut start = common(&matches.names, false).len();
        if matches.names.len() == 1 {
            start = 0;
        }
        let paint = Paint::new(
            &host.colors(),
            self.settings.is(Switch::ColoredCompletionPrefix),
            self.settings.is(Switch::ColoredStats),
        );
        let shown = matches.names.iter().enumerate().map(|(at, name)| {
            let mut text = name.clone();
            let mut shared = start;
            // The name of a user has its slash already.
            let slashed = !matches.files && text.starts_with(b"~") && text.ends_with(b"/");
            let mut mark = None;
            if matches.commands {
                mark = matches.mark(at, host);
                mark = mark.filter(|kind| marks || *kind == b'/');
            }
            if matches.files {
                let end = text.len().saturating_sub(1);
                let slash = text[..end].iter().rposition(|&b| b == b'/');
                let slash = slash.map_or(0, |i| i + 1);
                text.drain(..slash);
                shared = shared.saturating_sub(slash);
                let kind = matches.mark(at, host);
                let slashes = self.settings.is(Switch::MarkDirectories);
                let kind = kind.filter(|kind| marks || *kind == b'/' && slashes);
                mark = kind.filter(|_| !name.ends_with(b"/"));
            }
            if let Ok(most @ 1..) = usize::try_from(self.settings.prefix_length) {
                if shared > most && matches.names.len() > 1 {
                    text.splice(..shared, *b"...");
                    shared = 0;
                }
            }
            let plain = keys::visible(&text);
            let width = width_of(&plain) - usize::from(slashed);
            let mut text = match &paint {
                Some(paint) => {
                    let kinds = matches.kinds(at, &self.settings, host);
                    let kinds = kinds
                        .iter()
                        .filter_map(|kind| std::str::from_utf8(kind).ok());
                    paint.name(&text, shared, &kinds.collect::<Vec<_>>(), name)
                }
                None => plain,
            };
            text.extend(mark);
            Shown {
                text,
                width,
                marked: mark.is_some() || slashed,
            }
        });
        let shown: Vec<_> = shown.collect();
        let across = self.settings.is(Switch::PrintCompletionsHorizontally);
        let width = self.size.1.max(2);
        let rows = columns(&shown, width, self.settings.display_width, across);
        let limit = self.settings.query_items;
        let asks = limit > 0 && shown.len() as i64 >= limit;
        if asks {
            let question = format!("Display all {} possibilities? (y or n)", shown.len());
            self.pending = Pending::Pager(Pager {
                rows,
                at: 0,
                asks,
                rings: false,
            });
            return Ask(Step::Print(question.into()));
        }
        self.page(Pager {
            rows,
            at: 0,
            asks,
            rings: false,
        })
    }

    /// Write as much of a list as the screen has room for.
    fn page(&mut self, mut pager: Pager) -> Done {
        let paged = self.settings.is(Switch::PageCompletions);
        let room = if paged {
            self.size.0.max(3) - 1
        } else {
            usize::MAX
        };
        let end = pager.at.saturating_add(room).min(pager.rows.len());
        let mut text = pager.rows[pager.at..end].join(&b'\n');
        text.push(b'\n');
        if end == pager.rows.len() {
            return Ask(Step::Show(text));
        }
        text.extend(b"--More--");
        pager.at = end;
        self.pending = Pending::Pager(pager);
        Ask(Step::Print(text))
    }

    /// An answer to the question before a list, or between its pages.
    pub(crate) fn pager_key(&mut self, mut pager: Pager, byte: u8) -> Done {
        self.now = None;
        let erase = b"\r        \r";
        if pager.asks && pager.rings && b"yY nNqQ\x7f\x07".contains(&byte) {
            self.ring();
        }
        match byte {
            b'y' | b'Y' | b' ' => {
                let start: &[u8] = if pager.asks { b"\n" } else { erase };
                pager.asks = false;
                self.with_start(start, |editor| editor.page(pager))
            }
            b'n' | b'N' | b'q' | b'Q' | 0x7f | 7 => {
                let text: &[u8] = if pager.asks { b"\n" } else { erase };
                Ask(Step::Show(text.to_vec()))
            }
            b'\r' | b'\n' if !pager.asks => {
                let mut text = [&erase[..], &pager.rows[pager.at], b"\n"].concat();
                pager.at += 1;
                if pager.at == pager.rows.len() {
                    return Ask(Step::Show(text));
                }
                text.extend(b"--More--");
                self.pending = Pending::Pager(pager);
                Ask(Step::Print(text))
            }
            _ => {
                self.pending = Pending::Pager(pager);
                Alert
            }
        }
    }

    fn with_start(&mut self, start: &[u8], go: impl FnOnce(&mut Self) -> Done) -> Done {
        match go(self) {
            Ask(Step::Show(text)) => Ask(Step::Show([start, &text].concat())),
            Ask(Step::Print(text)) => Ask(Step::Print([start, &text].concat())),
            done => done,
        }
    }

    /// Put the matches in braces, as `{a,b}`.
    pub(crate) fn complete_braces(&mut self, host: &mut dyn Host) -> Done {
        let found = host.matches(&self.line, self.point, Kind::Files, &self.settings);
        let Some(matches) = found.filter(|found| !found.names.is_empty()) else {
            return Alert;
        };
        if matches.names.len() > 1 && !host.has_braces() {
            return Alert;
        }
        let start = matches.start.min(self.point);
        let mut text = matches.head.clone();
        text.extend(matches.quote.filter(|_| matches.opens));
        text.extend(self.braces(&matches.names, &matches, host));
        text.extend(matches.quote);
        text.extend((self.point == self.line.len()).then_some(b' '));
        self.replace(start..self.point, &text);
        Fine
    }

    /// Sorted names, where those with the same start share it.
    fn braces(&self, names: &[Vec<u8>], matches: &Matches, host: &mut dyn Host) -> Vec<u8> {
        let same = common(names, false);
        // Only a name at the start of the word has a start of its own.
        let mut text = host.quote(&same, matches.quote, false);
        if names.len() < 2 {
            return text;
        }
        let ends: Vec<_> = names
            .iter()
            .map(|name| name[same.len()..].to_vec())
            .collect();
        let groups = ends.chunk_by(|a, b| !common(&[a.clone(), b.clone()], false).is_empty());
        let groups = groups.map(|group| self.braces(group, matches, host));
        let groups = groups.collect::<Vec<_>>().join(&b',');
        text.extend([b"{", &groups[..], b"}"].concat());
        text
    }

    /// Complete with the words of the history.
    pub(crate) fn complete_history(&mut self, how: Function, history: &History) -> Done {
        let blank = |&b: &u8| matches!(b, b' ' | b'\t' | b'\n');
        let before = &self.line[..self.point];
        let start = before.iter().rposition(blank).map_or(0, |i| i + 1);
        let word = before[start..].to_vec();
        let words = history
            .iter()
            .rev()
            .flat_map(|entry| crate::expansion::words(&entry.text, history.comment));
        let mut names: Vec<Vec<u8>> = Vec::new();
        for name in words.filter(|name| name.starts_with(&word) && *name != word) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if how == Complete {
            names.sort_unstable();
        }
        let matches = Matches {
            start,
            typed: word.len(),
            names,
            ready: true,
            suffix: b" ".to_vec(),
            ..Matches::default()
        };
        self.complete(how, Kind::Any, &mut Fixed(matches))
    }
}

fn is_menu(function: Function) -> bool {
    matches!(
        function,
        MenuComplete | MenuCompleteBackward | OldMenuComplete | DabbrevExpand
    )
}

/// A host with only these matches.
struct Fixed(Matches);

impl Host for Fixed {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        Some(self.0.clone())
    }
}
