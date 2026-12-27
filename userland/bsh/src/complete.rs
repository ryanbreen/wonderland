//! The names that can complete a word at the prompt: commands, files, and what JavaScript has.
use crate::{
    lines::{BUILTINS, KEYWORDS},
    rules::Ruler,
    session::Shell,
    text::{from_js, Bytes},
    words::{self, Piece},
};
use bu_jobs::path::{is_executable, program_names, Found};
use bu_js::{JsStr, Value, Vm};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    programmed::Completes,
    settings::Settings,
    words::{file_names, is_directory, kind_of, kinds, quoted, slash_of, unquoted, Place, BREAKS},
};

/// The shell while its editor asks it for something.
pub struct Words<'a> {
    pub shell: &'a Shell,
    pub vm: &'a mut Vm,
    /// Whether the last names go into a string of JavaScript.
    pub script: bool,
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_$".contains(&b) || b >= 0x80
}
fn to_bytes(name: &str) -> Bytes {
    from_js(&JsStr::from(name))
}

impl Words<'_> {
    /// The value of a path such as `a.b.c`, if no code has to run for it.
    fn value(&mut self, path: &str) -> Option<Value> {
        let mut names = path.split('.');
        let mut value = self.vm.variable(names.next()?)?;
        for name in names {
            value = self.vm.peek(value, name)?;
        }
        Some(value)
    }
    /// Names of JavaScript for the word before the cursor.
    fn names(&mut self, line: &[u8]) -> Option<Matches> {
        let known = |b: &u8| is_name_byte(*b) || *b == b'.';
        let start = line.iter().rposition(|b| !known(b)).map_or(0, |at| at + 1);
        let word = std::str::from_utf8(&line[start..]).ok()?;
        let (names, start, typed) = match word.rsplit_once('.') {
            Some((path, typed)) => {
                let value = self.value(path)?;
                let at = start + path.len() + 1;
                (self.vm.property_names(value), at, typed)
            }
            None => {
                let mut names = self.vm.variable_names();
                names.extend(KEYWORDS.map(String::from));
                (names, start, word)
            }
        };
        let plain = |name: &String| name.starts_with(typed) && name.bytes().all(is_name_byte);
        let mut names: Vec<_> = names.into_iter().filter(plain).collect();
        if typed.is_empty() {
            // What every object has says little about this one.
            let every = self.value("Object.prototype");
            let every = every.map(|v| self.vm.property_names(v)).unwrap_or_default();
            if names.iter().any(|name| !every.contains(name)) {
                names.retain(|name| !every.contains(name));
            }
        }
        names.sort_unstable();
        names.dedup();
        Some(Matches {
            start,
            typed: typed.len(),
            names: names.iter().map(|name| to_bytes(name)).collect(),
            ready: true,
            ..Matches::default()
        })
    }
    /// What the part of a word before the names of files stands for.
    pub fn directory(&self, head: &[u8], quote: Option<u8>) -> Bytes {
        let whole = [head, quote.as_slice()].concat();
        let words = words::parse(vec![Piece::Text(&whole)], &|_| None);
        let word = words.ok().and_then(|list| {
            let command = list.into_iter().next()?.commands.into_iter().next()?;
            command.words.into_iter().next()
        });
        // One that is a pattern finds more than one directory.
        let mut own = word.map(|word| word.expand(self.shell)).unwrap_or_default();
        match own.len() {
            1 => own.remove(0),
            _ => unquoted(&whole),
        }
    }
    fn files(
        &self,
        line: &[u8],
        place: &Place,
        settings: &Settings,
        only_programs: bool,
    ) -> Matches {
        let head = line[place.start..place.tail].to_vec();
        let inside = place
            .quote
            .filter(|(_, at)| *at < place.tail)
            .map(|(quote, _)| quote);
        let typed = match inside {
            Some(quote) => unquoted(&[&[quote][..], &line[place.tail..]].concat()),
            None => unquoted(&line[place.tail..]),
        };
        let directory = if self.script {
            head.iter()
                .copied()
                .filter(|b| !b"'\"`".contains(b))
                .collect()
        } else {
            self.directory(&head, inside)
        };
        let mut names = file_names(&directory, &typed, settings);
        if only_programs {
            let usable = |name: &Bytes| {
                let path = [&directory[..], name].concat();
                is_directory(&path) || is_executable(&path)
            };
            names.retain(usable);
        }
        let end: &[u8] = if self.script { b"" } else { b" " };
        let suffix = match &names[..] {
            [name] => {
                let path = [&directory[..], name].concat();
                slash_of(&path, *name == typed, settings).unwrap_or(end)
            }
            _ => end,
        };
        Matches {
            start: place.start,
            head,
            directory,
            typed: typed.len(),
            quote: place.quote.map(|(quote, _)| quote),
            opens: place.quote.is_some_and(|(_, at)| at >= place.tail),
            names,
            files: true,
            suffix: suffix.to_vec(),
            ..Matches::default()
        }
    }
    fn commands(&mut self, line: &[u8], place: &Place, settings: &Settings) -> Matches {
        let typed = unquoted(&line[place.start..]);
        let path = self.shell.search_list();
        let mut names = program_names(&typed, &path, settings);
        names.extend(BUILTINS.map(|name| name.as_bytes().to_vec()));
        names.extend(self.shell.aliases.borrow().keys().cloned());
        names.retain(|name| name.starts_with(&typed));
        let commands = names.len();
        let globals = self.vm.variable_names();
        let globals = globals.iter().map(|name| to_bytes(name));
        names.extend(globals.filter(|name| name.starts_with(&typed)));
        names.sort_unstable();
        names.dedup();
        Matches {
            start: place.start,
            typed: typed.len(),
            quote: place.quote.map(|(quote, _)| quote),
            opens: true,
            names,
            commands: true,
            ready: true,
            // What follows the name of a function is not known.
            suffix: if commands > 0 {
                b" ".to_vec()
            } else {
                Vec::new()
            },
            ..Matches::default()
        }
    }
    fn variables(&mut self, line: &[u8], start: usize) -> Matches {
        let typed = &line[start..];
        let mut own: Vec<_> = self
            .vm
            .variable_names()
            .iter()
            .map(|n| to_bytes(n))
            .collect();
        own.retain(|name| {
            crate::words::is_name(name) && self.shell.own_variable(self.vm, name).is_some()
        });
        let variables = self.shell.variables.borrow();
        let names = variables.iter().map(|(name, _)| name).chain(&own);
        let names = names.map(|name| [b"$", &name[..]].concat());
        let mut names: Vec<_> = names.filter(|name| name.starts_with(typed)).collect();
        names.sort_unstable();
        names.dedup();
        let value = names.first().filter(|_| names.len() == 1);
        let value = value.and_then(|name| variables.get(&name[1..]));
        let slash = value.is_some_and(|value| is_directory(value));
        Matches {
            start,
            typed: typed.len(),
            names,
            ready: true,
            suffix: if slash { b"/".to_vec() } else { b" ".to_vec() },
            ..Matches::default()
        }
    }
    fn users(&self, line: &[u8], start: usize) -> Matches {
        // The key for users also completes a name without the sign.
        let word = &line[start..];
        let typed = word.strip_prefix(b"~").unwrap_or(word);
        let users = bu_sys::accounts::database::users().into_iter();
        let users = users.filter(|user| user.name.starts_with(typed));
        let mut names: Vec<_> = users.map(|user| [b"~", &user.name[..]].concat()).collect();
        names.sort_unstable();
        names.dedup();
        Matches {
            start,
            typed: word.len(),
            names,
            ready: true,
            suffix: b"/".to_vec(),
            ..Matches::default()
        }
    }
    /// Whether the word at the cursor belongs to a command.
    fn is_command(&mut self, line: &[u8], place: &Place) -> bool {
        let before = line[..place.start].trim_ascii();
        if before.is_empty() {
            return false;
        }
        // The word that is not complete says nothing.
        let whole = [before, b" x"].concat();
        self.shell.is_command(self.vm, &whole)
    }
}

impl Host for Words<'_> {
    fn makes(&mut self, line: &[u8], point: usize) -> bool {
        let place = Place::find(&line[..point], BREAKS);
        let starts = line[..place.start].trim_ascii().is_empty();
        let mut rules = Ruler::new(self.shell, self.vm);
        rules.is_programmed(line, point) && (starts || self.is_command(&line[..point], &place))
    }
    fn matches(
        &mut self,
        line: &[u8],
        point: usize,
        kind: Kind,
        settings: &Settings,
    ) -> Option<Matches> {
        let line = &line[..point];
        let place = Place::find(line, BREAKS);
        self.script = false;
        match kind {
            Kind::Commands => return Some(self.commands(line, &place, settings)),
            Kind::Files | Kind::Paths | Kind::Glob => {
                return Some(self.files(line, &place, settings, false));
            }
            Kind::Variables => return Some(self.variables(line, place.start)),
            Kind::Users => return Some(self.users(line, place.start)),
            Kind::Hosts => return None,
            Kind::Any => {}
        }
        let word = &line[place.start..];
        let starts = line[..place.start].trim_ascii().is_empty();
        let path = word.contains(&b'/') || word.starts_with(b"~");
        if starts && place.quote.is_none() {
            if word.starts_with(b"~") && place.tail == place.start {
                return Some(self.users(line, place.start));
            }
            if path {
                return Some(self.files(line, &place, settings, true));
            }
            if word.contains(&b'.') {
                if let Some(found) = self.names(line).filter(|own| !own.names.is_empty()) {
                    return Some(found);
                }
            }
            return Some(self.commands(line, &place, settings));
        }
        if !self.is_command(line, &place) {
            self.script = true;
            return match place.quote {
                Some(_) => Some(self.files(line, &place, settings, false)),
                None => self.names(line),
            };
        }
        let open = place
            .quote
            .map_or(place.start, |(_, at)| at + 1)
            .max(place.start);
        let raw = place.quote.is_some_and(|(quote, _)| quote == b'\'');
        if place.tail == place.start && line[open..].starts_with(b"$") && !raw {
            let found = self.variables(line, open);
            if !found.names.is_empty() {
                return Some(found);
            }
        }
        if place.tail == place.start && word.starts_with(b"~") {
            return Some(self.users(line, place.start));
        }
        // After a sign such as `|`, another command comes.
        let programs = place.command && !path;
        if programs {
            return Some(self.commands(line, &place, settings));
        }
        Some(self.files(line, &place, settings, place.command))
    }
    fn quote(&mut self, text: &[u8], quote: Option<u8>, starts: bool) -> Bytes {
        if self.script {
            let mut out = Bytes::new();
            for &b in text {
                let special = b == b'\\' || Some(b) == quote;
                out.extend(special.then_some(b'\\'));
                out.push(b);
            }
            return out;
        }
        quoted(text, quote, starts, BREAKS)
    }
    fn needs_quotes(&mut self, name: &[u8]) -> bool {
        !self.script && bu_prompt::words::needs_quotes(name)
    }
    fn slash(&mut self, path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
        slash_of(path, typed, settings)
    }
    fn kind_of(&mut self, path: &[u8]) -> Option<u8> {
        kind_of(path, is_executable(path))
    }
    fn kinds(&mut self, path: &[u8], follows: bool) -> Vec<&'static str> {
        kinds(path, follows)
    }
    fn program(&mut self, name: &[u8]) -> Option<Bytes> {
        match self.shell.find_program(name) {
            Found::Path(path) => Some(path),
            _ => None,
        }
    }
    fn colors(&self) -> Bytes {
        self.shell.variable(b"LS_COLORS").unwrap_or_default()
    }
    fn home(&mut self, user: &[u8]) -> Option<Bytes> {
        self.shell.home(user)
    }
    fn version(&self) -> Bytes {
        let line = bu_diag::version_line("bsh", env!("CARGO_PKG_VERSION"));
        [line.as_bytes(), b"\n"].concat()
    }
}
