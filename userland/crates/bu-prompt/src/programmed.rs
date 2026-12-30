//! Completion with the rules of `complete`: the words that a rule makes for a line, and what the
//! editor makes of them.
use crate::{
    around::{split, Around},
    commands::{Said, Speaks},
    complete::{Kind, Matches},
    expansion::{after_braces, after_quoted},
    functions::FUNCTIONS,
    rules::{Action, How, Now, Spec, Specs, DEFAULT, EMPTY, INITIAL},
    settings::Settings,
    words::{file_names, is_directory, unquoted, Place, Word},
};
use bu_glob::Text;
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, rc::Rc};

type Bytes = Vec<u8>;

/// How often a function can ask to look for its command again.
const MOST_TRIES: usize = 32;
/// Where the names of hosts are, unless `HOSTFILE` says.
const HOSTS: &[u8] = b"/etc/hosts";

/// The line for which the shell makes words. Without one it is empty.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// The first three arguments of a function or command.
    pub name: Bytes,
    pub word: Bytes,
    pub before: Bytes,
    /// `COMP_LINE`, `COMP_KEY`, and `COMP_TYPE`.
    pub line: Bytes,
    pub key: u8,
    pub how: u8,
    /// The place of the cursor in the line, in bytes.
    pub point: usize,
    /// `COMP_WORDS` and `COMP_CWORD`.
    pub words: Vec<Bytes>,
    pub current: Option<usize>,
    /// Whether this is for the line of the editor, where the word can have quotes, and the one
    /// that is open.
    pub typed: bool,
    pub quote: Option<u8>,
}

/// What a rule gave.
#[derive(Debug, Default)]
pub struct Made {
    pub names: Vec<Bytes>,
    pub options: u8,
    /// Whether they are files.
    pub files: bool,
    /// Whether the line gets them with the quotes that they need, as it gets files.
    pub values: bool,
    /// Whether the function asks to look for its command again.
    pub again: bool,
}

impl Made {
    fn is(&self, how: How) -> bool {
        self.options & 1 << how as u8 != 0
    }
}

/// The names that start with a text, in order.
pub fn with_start(names: impl Iterator<Item = Bytes>, start: &[u8]) -> Vec<Bytes> {
    let mut names: Vec<_> = names.filter(|name| name.starts_with(start)).collect();
    names.sort_unstable();
    names
}

/// A word as text, where a quote can be open already before it.
pub fn without_quote(word: &[u8], quote: Option<u8>) -> Bytes {
    let whole: Bytes = quote.into_iter().chain(word.iter().copied()).collect();
    unquoted(&whole)
}

/// The place after the last slash.
fn after_slash(path: &[u8]) -> usize {
    let slash = path.iter().rposition(|&b| b == b'/');
    slash.map_or(0, |at| at + 1)
}

/// The names of the services of the system.
fn services() -> Vec<Bytes> {
    let text = fs::read("/etc/services").unwrap_or_default();
    let lines = text.split(|&b| b == b'\n');
    let words = lines.flat_map(|line| {
        let line = line.split(|&b| b == b'#').next().unwrap_or(line);
        let words = line.split(u8::is_ascii_whitespace);
        let words = words.filter(|word| !word.is_empty());
        // The port comes second.
        let words = words.enumerate().filter(|(i, _)| *i != 1);
        words.map(|(_, word)| word.to_vec())
    });
    let mut names: Vec<_> = words.collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The names of the hosts in the file that `HOSTFILE` names.
pub fn host_names(file: Option<Bytes>) -> Vec<Bytes> {
    let file = file.filter(|name| !name.is_empty());
    let file = file.unwrap_or_else(|| HOSTS.to_vec());
    let text = fs::read(OsStr::from_bytes(&file)).unwrap_or_default();
    let lines = text.split(|&b| b == b'\n');
    let lines = lines.map(|line| line.split(|&b| b == b'#').next().unwrap_or(line));
    let words = lines.flat_map(|line| {
        let words = line.split(|&b| b == b' ' || b == b'\t');
        // The address comes first. One of the sixth version is a name too.
        let address = line.first().is_some_and(u8::is_ascii_digit);
        let words = words.filter(|word| !word.is_empty());
        words.skip(usize::from(address))
    });
    let mut all: Vec<_> = words.map(<[u8]>::to_vec).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The words of the list that `-W` has. Characters that the shell would read as syntax get a
/// backslash, and a quote that has no end gets one.
pub fn list_words(list: &[u8], separators: &[u8]) -> Vec<Bytes> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
    let mut words = Vec::new();
    let mut word: Option<Bytes> = None;
    let mut at = 0;
    while let Some(&b) = list.get(at) {
        if separators.contains(&b) {
            // Blanks in a row are one separator, and others are one each.
            if word.is_some() || !blank(&b) {
                words.push(word.take().unwrap_or_default());
            }
            at += 1;
            if blank(&b) {
                let more = list[at..].iter();
                at += more
                    .take_while(|b| blank(b) && separators.contains(b))
                    .count();
            }
            continue;
        }
        let own = word.get_or_insert_with(Vec::new);
        let next = list.get(at + 1);
        let end = match b {
            b'\'' | b'"' | b'`' | b'\\' => after_quoted(list, at),
            b'$' if next == Some(&b'(') => after_quoted(list, at),
            b'$' if next == Some(&b'{') => after_braces(list, at),
            _ => at + 1,
        };
        let part = &list[at..end];
        let quoted = b == b'$' && matches!(next, Some(b'\'' | b'"'));
        let syntax = b" \t\n;&|<>()#".contains(&b) || quoted;
        // A newline after a backslash would be gone.
        if b == b'\n' {
            own.extend(b"'\n'");
        } else {
            own.extend(syntax.then_some(b'\\'));
            own.extend(part);
        }
        let closed = part.len() > 1 && part.ends_with(&[b]);
        if matches!(b, b'\'' | b'"') && end == list.len() && !closed {
            own.push(b);
        }
        at = end;
    }
    words.extend(word);
    words
}

/// Whether a word of that list has something to expand, or a quote.
pub fn expands(word: &[u8]) -> bool {
    word.iter().any(|b| b"\\\"'$`{~".contains(b))
}

/// The word that the keys complete.
pub struct Target {
    /// The name of the rule, and of the command.
    spec: Bytes,
    name: Bytes,
    /// The command, and the place of the cursor in it.
    line: Bytes,
    point: usize,
}

/// A shell whose words can have rules.
pub trait Completes: Speaks {
    /// Use the rules. The shell has them again before it runs anything.
    fn with_specs<T>(&mut self, use_them: impl FnOnce(&mut Specs) -> T) -> T;
    fn settings(&self) -> Settings;
    /// The characters that end a word.
    fn breaks(&self) -> Bytes;
    /// What an alias stands for, if the rules of its command count for it.
    fn alias(&self, name: &[u8]) -> Option<Bytes>;

    /// Whether the rule of the command that an alias stands for comes before the one of `-D`.
    fn aliases_first(&self) -> bool {
        false
    }
    /// Whether the words of a rule are values, each of which has to stay one word of the line.
    fn has_values(&self, _spec: &Spec) -> bool {
        false
    }

    /// Whether the shell has no words of a kind.
    fn lacks(&self, _action: Action) -> bool {
        false
    }
    /// The names of a kind that only the shell knows. Those that do not start with the word can
    /// be among them.
    fn known(&mut self, action: Action, word: &[u8]) -> Vec<Bytes>;
    /// The names of all hosts.
    fn hosts(&self) -> Vec<Bytes>;
    fn is_program(&self, path: &[u8]) -> bool;
    /// The words of `-W`, after its expansions.
    fn listed(&mut self, list: &[u8]) -> Result<Vec<Bytes>, Self::Stop>;
    /// The files that a pattern finds.
    fn found(&mut self, pattern: &[u8]) -> Vec<Bytes>;
    /// The words that a function makes, and its status.
    fn call(
        &mut self,
        spec: &Spec,
        function: &[u8],
        scene: &Scene,
    ) -> Result<(Vec<Bytes>, i32), Self::Stop>;
    /// The lines that a command writes.
    fn lines_of(&mut self, command: &[u8], scene: &Scene) -> Result<Vec<Bytes>, Self::Stop>;
    /// Whether a pattern matches each of the names.
    fn matching(&self, pattern: &Text, names: &[Bytes]) -> Vec<bool>;

    /// The part of a word before the names of files, and the directory that it names.
    fn directory(&mut self, word: &Word) -> (Bytes, Bytes);
    /// The home directory of a user, or of the one that types for no name.
    fn home_of(&mut self, user: &[u8]) -> Option<Bytes>;
    /// Text without quotes, after the expansions that run no command.
    fn quiet(&mut self, text: &[u8]) -> Bytes;
    /// Take the names out that the completion of files ignores.
    fn drop_ignored(&self, _names: &mut Vec<Bytes>) {}
    /// What the shell finds without a rule. `command` is whether the line is one.
    fn usual(&mut self, line: &[u8], point: usize, kind: Kind, command: bool) -> Option<Matches>;
    /// Whether the shell has words of its own for a command without a rule.
    fn has_own(&self, _line: &[u8], _point: usize) -> bool {
        false
    }
    /// What can stand in the line where no rule counts.
    fn own_words(
        &mut self,
        line: &[u8],
        point: usize,
        _key: u8,
        _how: u8,
    ) -> Result<Option<Matches>, Self::Stop> {
        Ok(self.usual(line, point, Kind::Any, true))
    }
    /// The last look at what a rule found.
    fn finish(&mut self, _line: &[u8], _point: usize, _found: &mut Matches) {}

    // What follows is the same for each shell.

    /// The files whose names start with the word, without those that the caller does not want. In
    /// a line, the start can have expansions. `only` is whether they are directories.
    fn paths(&mut self, scene: &Scene, only: bool, wants: fn(&Self, &[u8]) -> bool) -> Vec<Bytes> {
        let settings = self.settings();
        let (shown, directory, typed);
        if scene.typed {
            let line: Bytes = scene.quote.into_iter().chain(scene.word.clone()).collect();
            let place = Place::find(&line, b"");
            shown = unquoted(&line[place.start..place.tail]);
            let word = Word::new(&line, place, &settings);
            directory = self.directory(&word).1;
            typed = word.typed;
        } else {
            // A function gives on the word that it got, which can have quotes of its own. For
            // files they can come twice.
            let quote = self.with_specs(|specs| specs.now.as_ref().map(|now| now.quote));
            let mut word = match quote {
                Some(quote) => without_quote(&scene.word, quote),
                None => scene.word.clone(),
            };
            shown = word[..after_slash(&word)].to_vec();
            if let Some(quote @ Some(_)) = quote.filter(|_| !only) {
                word = without_quote(&word, quote);
            }
            let (start, end) = word.split_at(after_slash(&word));
            typed = end.to_vec();
            let name = start.strip_prefix(b"~").unwrap_or_default();
            let name = &name[..name.iter().position(|&b| b == b'/').unwrap_or(0)];
            let home = match start.starts_with(b"~") {
                true => self.home_of(name),
                false => None,
            };
            directory = match home {
                Some(home) => [&home[..], &start[name.len() + 1..]].concat(),
                None if quote.is_some() => self.quiet(start),
                None => start.to_vec(),
            };
        }
        let names = file_names(&directory, &typed, &settings).into_iter();
        let names = names.filter(|name| wants(self, &[&directory[..], name].concat()));
        names.map(|name| [&shown[..], &name].concat()).collect()
    }

    fn names_of(&mut self, action: Action, scene: &Scene) -> Vec<Bytes> {
        let word = if scene.typed {
            unquoted(&scene.word)
        } else {
            scene.word.clone()
        };
        match action {
            Action::Binding => {
                let names = FUNCTIONS.iter().map(|(name, _)| name.as_bytes().to_vec());
                with_start(names, &word)
            }
            Action::Group => {
                let groups = bu_sys::accounts::database::groups().into_iter();
                with_start(groups.map(|group| group.name), &word)
            }
            Action::HostName => {
                // The word can start with the sign that the host follows.
                let sign = &word[..usize::from(word.starts_with(b"@"))];
                let names = self.hosts().into_iter();
                let names = names.map(|name| [sign, &name].concat());
                names.filter(|name| name.starts_with(&word)).collect()
            }
            Action::Service => with_start(services().into_iter(), &word),
            Action::User => {
                let users = bu_sys::accounts::database::users().into_iter();
                let (sign, start) = match word.strip_prefix(b"~") {
                    Some(start) => (&b"~"[..], start),
                    None => (&b""[..], &word[..]),
                };
                let names = with_start(users.map(|user| user.name), start).into_iter();
                names.map(|name| [sign, &name].concat()).collect()
            }
            Action::Command if word.contains(&b'/') => {
                let runs = |own: &Self, path: &[u8]| is_directory(path) || own.is_program(path);
                self.paths(scene, false, runs)
            }
            Action::File => self.paths(scene, false, |_, _| true),
            Action::Directory => self.paths(scene, true, |_, path| is_directory(path)),
            action => {
                let mut names = self.known(action, &word);
                names.retain(|name| name.starts_with(&word));
                names
            }
        }
    }

    /// Take the words out that `-X` matches, or with `!` those that it does not. An `&` stands
    /// for the word that is being completed.
    fn filter(&self, names: &mut Vec<Bytes>, filter: &[u8], word: &[u8]) {
        let (inverse, filter) = match filter.strip_prefix(b"!") {
            Some(rest) => (true, rest),
            None => (false, filter),
        };
        if filter.is_empty() && !inverse {
            return;
        }
        let mut text = Text::default();
        let mut at = 0;
        while let Some(&b) = filter.get(at) {
            match (b, filter.get(at + 1)) {
                (b'\\', Some(&next)) => {
                    text.add(&[next], true);
                    at += 1;
                }
                (b'&', _) => text.add(word, true),
                _ => text.add(&[b], false),
            }
            at += 1;
        }
        let mut fits = self.matching(&text, names).into_iter();
        names.retain(|_| fits.next() == Some(inverse));
    }

    /// Make the words of a rule.
    fn generate(&mut self, name: &[u8], spec: &Spec, scene: &Scene) -> Result<Made, Self::Stop> {
        let word = unquoted(&scene.word);
        let mut made = Made {
            files: spec.has_files(),
            options: spec.options(),
            values: self.has_values(spec),
            ..Made::default()
        };
        let names = &mut made.names;
        for action in spec.actions() {
            names.extend(self.names_of(action, scene));
        }
        if let Some(pattern) = spec.text(b'G') {
            names.extend(self.found(pattern));
        }
        if let Some(list) = spec.text(b'W') {
            let list = self.listed(list)?.into_iter();
            names.extend(list.filter(|name| name.starts_with(&word)));
        }
        if let Some(function) = spec.text(b'F') {
            let now = scene.typed.then(|| Now {
                name: name.to_vec(),
                options: spec.options(),
                quote: scene.quote,
            });
            let outer = self.with_specs(|specs| std::mem::replace(&mut specs.now, now));
            let result = self.call(spec, function, scene);
            let now = self.with_specs(|specs| std::mem::replace(&mut specs.now, outer));
            made.options = now.map_or(spec.options(), |now| now.options);
            let (own, status) = result?;
            if status == 124 {
                made.again = true;
                return Ok(made);
            }
            names.extend(own);
        }
        if let Some(command) = spec.text(b'C') {
            names.extend(self.lines_of(command, scene)?);
        }
        if let Some(filter) = spec.text(b'X') {
            self.filter(names, filter, &word);
        }
        let ends = [spec.text(b'P'), spec.text(b'S')];
        if ends.iter().any(Option::is_some) {
            let [start, end] = ends.map(|text| text.cloned().unwrap_or_default());
            for name in names.iter_mut() {
                *name = [&start[..], name, &end].concat();
            }
        }
        if made.is(How::PlusDirs) || made.is(How::DirNames) && made.names.is_empty() {
            let directories = self.paths(scene, true, |_, path| is_directory(path));
            made.names.extend(directories);
            made.files = true;
        }
        made.files |= made.is(How::FileNames);
        Ok(made)
    }

    fn target(&mut self, line: &[u8], point: usize) -> Option<(Target, Rc<Spec>)> {
        if self.with_specs(|specs| specs.is_empty()) {
            return None;
        }
        let special = |own: &mut Self, name: &[u8], line: &[u8], point| {
            let target = Target {
                spec: name.to_vec(),
                name: name.to_vec(),
                line: line.to_vec(),
                point,
            };
            Some((target, own.with_specs(|specs| specs.get(name))?))
        };
        if line.is_empty() {
            let empty = special(self, EMPTY, b"", 0);
            return empty.or_else(|| special(self, INITIAL, b"", 0));
        }
        let mut line = line.to_vec();
        let mut point = point;
        // Each alias counts once.
        let mut seen: Vec<Bytes> = Vec::new();
        // The rule of `-D`, while an alias can still lead to another.
        let mut default = None;
        loop {
            let Some(around) = Around::find(&line, point) else {
                return default;
            };
            let start = around.name.start;
            let own = &line[start..around.end];
            if around.is_initial(point) {
                return special(self, INITIAL, own, point - start);
            }
            let name = line[around.name.clone()].to_vec();
            let target = |spec: &[u8]| Target {
                spec: spec.to_vec(),
                name: name.clone(),
                line: own.to_vec(),
                point: point - start,
            };
            if let Some(spec) = self.with_specs(|specs| specs.find(&name)) {
                return Some((target(&name), spec));
            }
            if let Some(spec) = self.with_specs(|specs| specs.get(DEFAULT)) {
                default = Some((target(DEFAULT), spec));
                if !self.aliases_first() {
                    return default;
                }
            }
            let Some(value) = self.alias(&name).filter(|_| !seen.contains(&name)) else {
                return default;
            };
            point = point - name.len() + value.len();
            line.splice(around.name, value);
            seen.push(name);
        }
    }

    /// Whether the completion of this word starts with `complete`, or the shell looks for words of
    /// its own.
    fn is_programmed(&mut self, line: &[u8], point: usize) -> bool {
        self.target(line, point).is_some() || self.has_own(line, point)
    }

    /// Find what a word of the line can be, with the functions and commands of the user. The
    /// editor and the history are back in the shell.
    fn programmed(
        &mut self,
        line: &[u8],
        point: usize,
        key: u8,
        how: u8,
    ) -> Result<Option<Matches>, Self::Stop> {
        let breaks = self.breaks();
        let mut place = Place::find(&line[..point], &breaks);
        if let Some((_, at)) = place.quote.filter(|(_, at)| *at > place.start) {
            // Text before the quote is no part of the word.
            place.start = at;
            place.tail = place.tail.max(at);
        }
        let after_at = place.quote.is_none() && line[..place.start].ends_with(b"@");
        place.start -= usize::from(after_at);
        let skip = usize::from(place.quote.is_some_and(|(_, at)| at == place.start));
        let word = line[(place.start + skip).min(point)..point].to_vec();
        let mut last: Option<Rc<Spec>> = None;
        for _ in 0..=MOST_TRIES {
            let Some((target, spec)) = self.target(line, point) else {
                return self.own_words(line, point, key, how);
            };
            if last.is_some_and(|last| Rc::ptr_eq(&last, &spec)) {
                // The function found nothing new.
                return Ok(None);
            }
            let mut words = split(&target.line, &breaks);
            let at = target.point;
            let mut current = words.iter().position(|word| at <= word.end);
            if current.is_none() {
                // A new word starts at the end.
                current = Some(words.len());
                words.push(at..at);
            }
            if target.line.is_empty() {
                (words, current) = (Vec::new(), None);
            }
            let words = words.into_iter();
            let words: Vec<_> = words.map(|word| target.line[word].to_vec()).collect();
            let before = current.and_then(|own| words.get(own.saturating_sub(1)));
            let scene = Scene {
                before: before.cloned().unwrap_or_default(),
                name: target.name.clone(),
                word: word.clone(),
                quote: place.quote.map(|(quote, _)| quote),
                point: at,
                line: target.line,
                key,
                how,
                words,
                current,
                typed: true,
            };
            let own = self.generate(&target.spec, &spec, &scene)?;
            if !own.again {
                return Ok(self.matched(line, point, place, word, own));
            }
            last = Some(spec);
        }
        let name = self.target(line, point).map(|(target, _)| target.name);
        let subject = [b"completion: ", &name.unwrap_or_default()[..]].concat();
        self.say(Said::Warning(subject, "possible retry loop".into()))?;
        Ok(None)
    }

    /// What a word that is no command completes to without a rule, unless that is only the start
    /// of a file.
    fn usual_words(&mut self, word: &[u8]) -> Vec<Bytes> {
        let found = self.usual(word, word.len(), Kind::Any, word.starts_with(b"$("));
        let Some(found) = found.filter(|found| !found.files || found.pattern) else {
            return Vec::new();
        };
        let start = &word[..found.start];
        if !start.is_empty() && !start.starts_with(b"$(") {
            return Vec::new();
        }
        let whole = |name: &Bytes| [start, &found.head[..], name].concat();
        found.names.iter().map(whole).collect()
    }

    /// Give the editor the words that a rule made.
    fn matched(
        &mut self,
        line: &[u8],
        point: usize,
        place: Place,
        typed: Bytes,
        mut made: Made,
    ) -> Option<Matches> {
        let settings = self.settings();
        if made.files {
            self.drop_ignored(&mut made.names);
        }
        if !made.is(How::NoSort) {
            made.names.sort_unstable();
            made.names.dedup();
        }
        if made.names.is_empty() {
            let mut find = |kind| {
                let found = self.usual(line, point, kind, true);
                found.filter(|found| !found.names.is_empty())
            };
            let own = made.is(How::BashDefault).then(|| find(Kind::Any)).flatten();
            let own = own.filter(|found| !found.files || found.pattern);
            let files = || made.is(How::Default).then(|| find(Kind::Files)).flatten();
            let mut found = own.or_else(files)?;
            // A directory has its slash all the same, but not in a variable.
            if made.is(How::NoSpace) && (found.suffix == b" " || found.is_variable()) {
                found.suffix.clear();
            }
            return Some(found);
        }
        if matches!(&made.names[..], [name] if name.is_empty()) {
            // It does not take the text away.
            made.names = vec![typed];
            made.options |= 1 << How::NoQuote as u8;
        }
        let before = &line[..point];
        let raw = &before[place.start..place.tail];
        let shown = unquoted(raw);
        let word = Word::new(before, place, &settings);
        let inside = made.files
            && !shown.is_empty()
            && made.names.iter().all(|name| name.starts_with(&shown));
        let mut found = if inside {
            // The start of the word stays as it was typed.
            let (head, directory) = self.directory(&word);
            let names = made.names.iter().map(|name| name[shown.len()..].to_vec());
            Matches {
                head,
                directory,
                ..word.matches(names.collect(), b" ")
            }
        } else {
            word.whole(std::mem::take(&mut made.names))
        };
        found.files = made.files;
        found.ready = !(made.files || made.values) || made.is(How::NoQuote);
        if made.files {
            word.finish(&mut found);
        } else if let ([name], true) = (&found.names[..], found.ready) {
            let home = name.strip_prefix(b"~").filter(|user| !user.contains(&b'/'));
            let home = home.and_then(bu_sys::shell::home_directory);
            if home.is_some_and(|home| is_directory(&home)) {
                found.suffix = b"/".to_vec();
            }
        }
        if made.is(How::NoSpace) && found.suffix == b" " {
            found.suffix.clear();
        }
        self.finish(line, point, &mut found);
        Some(found)
    }

    /// The words that `compgen` shows for a rule, and whether it failed.
    fn compgen_words(
        &mut self,
        spec: &Spec,
        word: Bytes,
    ) -> Result<(Vec<Bytes>, bool), Self::Stop> {
        let scene = Scene {
            name: b"compgen".to_vec(),
            word,
            ..Scene::default()
        };
        let made = self.generate(b"compgen", spec, &scene)?;
        let mut names = made.names;
        if names.is_empty() && !made.again && spec.is(How::BashDefault) {
            names = self.usual_words(&scene.word);
        }
        if names.is_empty() && !made.again && spec.is(How::Default) {
            names = self.paths(&scene, false, |_, _| true);
        }
        let failed = !spec.is_empty() && names.is_empty();
        Ok((names, failed))
    }
}
