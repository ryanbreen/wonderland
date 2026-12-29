//! Files that commands read and write, configuration files among them.
use crate::{
    command::{Arg, Command, List},
    config::{self, Problem, World},
    format::{is_true, Context},
    model::Server,
    queue::{Flow, Outcome, State, OWN},
    text,
    wire::{Fields, Kind},
};
use std::{cell::Cell, collections::VecDeque, fs, io::{self, Read, Write}, path::Path, rc::Rc};

/// What is done with a file that a client reads.
pub enum Reads {
    Buffer { name: Option<String>, gives: Option<u32> },
    Source(Source),
    /// It goes to the pane as it comes.
    Pane(u32),
    /// A client writes, and says how that went.
    Written,
}

/// The files that one `source-file` still has to read, and what it found.
pub struct Source {
    /// Each with whether it is a pattern.
    paths: VecDeque<(String, bool)>,
    lists: Vec<List>,
    quiet: bool,
    only_reads: bool,
    tells: bool,
    /// Whether there was a file to read at all.
    found: bool,
    /// The last file that could not be read.
    missing: Option<String>,
    /// The line of the command, when the configuration has it.
    place: String,
    state: State,
}

/// What waits for a client: what for, the name of the file, and what its commands know.
pub struct Reading {
    pub reads: Reads,
    pub path: String,
    pub state: State,
}

impl World for Server {
    fn variable(&self, name: &str) -> Option<String> { self.environment.get(name).map(str::to_owned) }
    fn assign(&mut self, name: &str, value: &str, hidden: bool) { self.environment.set(name, Some(value), hidden); }
    fn holds(&mut self, condition: &str) -> bool {
        let context = Context::of(self.current_of(OWN));
        is_true(&self.expand(&context, condition))
    }
    fn home(&self, user: &str) -> Option<String> {
        if user.is_empty() {
            if let Some(home) = self.environment.get("HOME").filter(|home| !home.is_empty()) { return Some(home.to_owned()); }
            return bu_sys::accounts::user_by_id(self.user.0).map(|user| text::from_bytes(&user.home));
        }
        bu_sys::accounts::user(user.as_bytes()).map(|user| text::from_bytes(&user.home))
    }
    fn alias(&self, name: &str) -> Option<String> {
        self.array(Default::default(), "command-alias").iter().find_map(|(_, alias)| alias.split_once('=').filter(|(known, _)| *known == name).map(|(_, value)| value.to_owned()))
    }
}

/// The folder of a path is where the client is.
fn within(folder: Option<&str>, path: &str) -> String {
    match folder { Some(folder) if !path.starts_with('/') => Path::new(folder).join(path).to_string_lossy().into_owned(), _ => path.to_owned() }
}

fn os(path: &str) -> std::ffi::OsString { bu_sys::os_string(text::to_bytes(path)) }

fn read(path: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(os(path))?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn why(path: &str, error: &io::Error) -> String { format!("{path}: {}", bu_diag::file_error(error)) }

impl Server {
    pub fn parse(&mut self, text: &str) -> Result<List, String> { config::read(text, None, self).map_err(|Problem(_, message)| message) }
    pub fn parse_words(&mut self, words: &[Arg]) -> Result<List, String> { config::from_words(words, self) }

    /// Read the configuration, before the first client gets its turn.
    pub fn load_config(&mut self) {
        let named = !self.config_files.is_empty();
        let mut files = self.config_files.clone();
        if !named {
            files.push("/etc/tmux.conf".to_owned());
            let home = self.environment.get("HOME").map(str::to_owned);
            let settings = self.environment.get("XDG_CONFIG_HOME").filter(|folder| !folder.is_empty()).map(str::to_owned);
            files.extend(home.as_ref().map(|home| format!("{home}/.tmux.conf")));
            files.extend(settings.map(|folder| format!("{folder}/tmux/tmux.conf")));
            files.extend(home.map(|home| format!("{home}/.config/tmux/tmux.conf")).filter(|path| !files.contains(path)));
            files.retain(|path| Path::new(&os(path)).exists());
            self.config_files.clone_from(&files);
        }
        let state = State { queue: OWN, config: true, follows: true, ..State::default() };
        for path in files {
            match read(&path) {
                Ok(bytes) => match self.read_commands(&path, &bytes, false) {
                    Ok(list) => self.append(&list, state.clone()),
                    Err(message) => self.config_errors.push(message),
                },
                Err(error) if !named && error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => self.config_errors.push(why(&path, &error)),
            }
        }
    }

    fn read_commands(&mut self, path: &str, bytes: &[u8], only_reads: bool) -> Result<List, String> {
        let name: Rc<str> = Rc::from(path);
        let before = only_reads.then(|| self.environment.clone());
        let read = config::read(&text::from_bytes(bytes), Some(&name), self);
        if let Some(before) = before { self.environment = before; }
        read.map_err(|Problem(line, message)| format!("{path}:{line}: {message}"))
    }

    /// What the commands of a client wait for while the configuration still runs.
    pub fn config_hold(&mut self) -> Option<u64> {
        let runs = self.queues.get(&OWN).is_some_and(|queue| queue.waiting.is_some() || queue.items.iter().any(|item| item.state.config));
        if !runs { return None; }
        let token = self.counted();
        self.held.push(token);
        Some(token)
    }

    /// Let the clients go on when the configuration has run.
    pub fn release_held(&mut self) -> bool {
        if self.held.is_empty() || self.queues.get(&OWN).is_some_and(|queue| queue.waiting.is_some() || !queue.items.is_empty()) { return false; }
        for token in std::mem::take(&mut self.held) { self.resume(token); }
        true
    }

    /// Show what was wrong in the configuration to the first who comes.
    pub fn show_config_errors(&mut self, session: u32) {
        let errors = std::mem::take(&mut self.config_errors);
        if errors.is_empty() { return; }
        // A client in control mode heard of them before its first command.
        if let Some(pane) = self.target_of(session).pane { self.show_text(pane, &(errors.join("\n") + "\n")); }
    }

    pub fn source_file(&mut self, command: &Command, state: &State) -> Outcome {
        let target = self.target_pane(command.value('t'), state).unwrap_or(state.current);
        let mut paths = VecDeque::new();
        for word in command.rest(0) {
            let word = if command.has('F') { self.told_for(state, target, &word) } else { word };
            let pattern = word != "-" && word.contains(['*', '?', '[']);
            paths.push_back((word, pattern));
        }
        let place = command.place.as_ref().filter(|_| state.config).map(|(file, line)| format!("{file}:{line}: ")).unwrap_or_default();
        let source = Source { paths, found: false, missing: None, place, lists: Vec::new(), quiet: command.has('q'), only_reads: command.has('n'), tells: command.has('v'), state: if command.has('t') { state.at(target) } else { State { moved: Rc::new(Cell::new(state.moved.get())), ..state.clone() } } };
        self.source_next(source)
    }

    /// Read the next file, or run what was read.
    fn source_next(&mut self, mut source: Source) -> Outcome {
        while let Some((path, pattern)) = source.paths.pop_front() {
            let state = source.state.clone();
            let folder = self.folder_of(&state).or_else(|| state.current.session.and_then(|id| self.sessions.get(&id)).map(|session| session.path.clone()));
            if pattern {
                let found = glob(&within(folder.as_deref(), &path));
                if found.is_empty() { self.source_missing(&mut source, format!("{path}: No such file or directory")); }
                for path in found.into_iter().rev() { source.paths.push_front((path, false)); }
                continue;
            }
            if self.reads_itself(&path, &state) {
                let full = within(folder.as_deref(), &path);
                let read = read(&full);
                self.source_read(&mut source, &full, read.map_err(|error| why(&path, &error)));
                continue;
            }
            return Ok(self.ask_client(&path, Reads::Source(source), &state));
        }
        // What the server could not read when it began, and no one has seen yet.
        if self.clients.get(&source.state.queue).is_some_and(|client| client.session.is_none()) {
            for message in std::mem::take(&mut self.config_errors) { self.print(&source.state, &message); }
        }
        if let Some(message) = source.missing {
            if !source.found { return Err(message); }
            self.tell_missing(&source.state, &source.place, &message);
        }
        for list in source.lists.iter().rev() { self.insert(list, source.state.clone()); }
        Ok(Flow::Next)
    }

    fn source_missing(&mut self, source: &mut Source, message: String) {
        if source.quiet { return; }
        if let Some(before) = source.missing.replace(message) { self.tell_missing(&source.state, &source.place, &before); }
    }

    /// Say it at once, and go on. Someone who looks at a session gets it as a message, not among what the commands print.
    fn tell_missing(&mut self, state: &State, place: &str, message: &str) {
        let looks = self.clients.get(&state.queue).is_some_and(|client| client.session.is_some() && client.control.is_none());
        if looks { self.show_message(state.queue, message, None, false); } else { self.tell_error(state, &format!("{place}{message}")); }
    }

    fn source_read(&mut self, source: &mut Source, path: &str, read: Result<Vec<u8>, String>) {
        match read {
            Ok(bytes) => {
                source.found = true;
                match self.read_commands(path, &bytes, source.only_reads) {
                Ok(list) => {
                    if source.tells { self.tell_commands(&list, &source.state); }
                    if !source.only_reads { source.lists.push(list); }
                }
                Err(message) => self.tell_unread(&source.state.clone(), &message),
                }
            }
            Err(message) => self.source_missing(source, message),
        }
    }

    /// The commands of a file with their lines, for `source-file -v`.
    fn tell_commands(&mut self, list: &List, state: &State) {
        for command in list.0.iter().flatten() {
            let place = command.place.as_ref().map(|(file, line)| format!("{file}:{line}: ")).unwrap_or_default();
            self.print(state, &format!("{place}{}", command.text()));
        }
    }

    /// Say what a file has that is no command. For a client that only runs commands that is output.
    fn tell_unread(&mut self, state: &State, message: &str) {
        match self.clients.get_mut(&state.queue).filter(|client| client.session.is_none()) {
            Some(client) => {
                client.status = 1;
                self.print(state, message);
            }
            None => self.tell_error(state, message),
        }
    }

    /// Say what went wrong without ending a command.
    pub fn tell_error(&mut self, state: &State, message: &str) {
        match self.clients.get_mut(&state.queue) {
            Some(client) if client.session.is_none() => {
                client.status = 1;
                client.complain(message);
            }
            Some(client) => {
                if client.control.is_some() { client.status = 1; }
                self.print(state, message);
            }
            None if state.config => self.config_errors.push(message.to_owned()),
            None => self.log(message),
        }
    }

    /// Whether the server reads a file on its own: for itself, and for a client that has given its terminal away.
    fn reads_itself(&self, path: &str, state: &State) -> bool {
        path != "-" && self.clients.get(&state.queue).is_none_or(|client| client.session.is_some() || client.control.is_some())
    }

    fn ask_client(&mut self, path: &str, reads: Reads, state: &State) -> Flow {
        let token = self.hold(state.queue);
        self.readings.insert(token, Reading { reads, path: path.to_owned(), state: state.clone() });
        if let Some(client) = self.clients.get_mut(&state.queue) {
            client.input = Some((token, Vec::new()));
            client.send(Kind::Read, &text::to_bytes(if path == "-" { "" } else { path }));
        }
        Flow::Wait(token)
    }

    /// Read a file for a command, and do something with it.
    pub fn read_file(&mut self, path: &str, reads: Reads, state: &State) -> Outcome {
        if path == "-" && self.clients.get(&state.queue).is_none_or(|client| client.session.is_some() || client.control.is_some()) { return Err("-: Bad file descriptor".to_owned()); }
        if self.reads_itself(path, state) {
            let folder = self.folder_of(state).or_else(|| state.current.session.and_then(|id| self.sessions.get(&id)).map(|session| session.path.clone()));
            let bytes = read(&within(folder.as_deref(), path)).map_err(|error| why(path, &error))?;
            self.have_read(Reading { reads, path: path.to_owned(), state: state.clone() }, bytes);
            return Ok(Flow::Next);
        }
        Ok(self.ask_client(path, reads, state))
    }

    /// Give the standard input of a client to a pane.
    pub fn read_into_pane(&mut self, pane: u32, state: &State) -> Flow { self.ask_client("-", Reads::Pane(pane), state) }

    fn have_read(&mut self, reading: Reading, bytes: Vec<u8>) {
        if let Reads::Buffer { name, gives } = reading.reads {
            if let Some(client) = gives.and_then(|id| self.clients.get_mut(&id)) {
                if client.terminal.can(crate::terminal::CLIPBOARD) { client.send_raw(&super::buffers::clipboard(&bytes, b"")); }
            }
            self.add_buffer(name.as_deref(), bytes);
        }
    }

    /// What a client read comes, or, `ended`, all of it is here. An error has its text then.
    pub fn input_data(&mut self, id: u32, bytes: &[u8], ended: bool) {
        let Some(client) = self.clients.get_mut(&id) else { return };
        let Some((token, all)) = &mut client.input else { return };
        let token = *token;
        if !ended {
            if let Some(Reading { reads: Reads::Pane(pane), .. }) = self.readings.get(&token) {
                let pane = *pane;
                // A line of a pipe ends as one of a terminal does.
                let mut out = Vec::with_capacity(bytes.len());
                for &byte in bytes { if byte == b'\n' { out.push(b'\r'); } out.push(byte); }
                return self.feed_pane(pane, &out);
            }
            all.extend_from_slice(bytes);
            return;
        }
        let all = std::mem::take(all);
        client.input = None;
        let Some(reading) = self.readings.remove(&token) else { return };
        let error = (!bytes.is_empty()).then(|| format!("{}: {}", reading.path, text::from_bytes(bytes)));
        let state = reading.state.clone();
        match reading.reads {
            Reads::Source(mut source) => {
                let full = if reading.path == "-" { reading.path } else { within(self.folder_of(&state).as_deref(), &reading.path) };
                self.source_read(&mut source, &full, error.map_or(Ok(all), Err));
                // It waits for the next file with another number.
                self.resume(token);
                match self.source_next(source) {
                    Ok(Flow::Wait(token)) => if let Some(queue) = self.queues.get_mut(&id) { queue.waiting = Some(token); },
                    Ok(_) => {}
                    Err(message) => {
                        self.tell_error(&state, &message);
                        self.end_list(id);
                    }
                }
                return;
            }
            _ => match error {
                Some(message) => {
                    self.tell_error(&state, &message);
                    self.end_list(id);
                }
                None => self.have_read(reading, all),
            },
        }
        self.resume(token);
    }

    /// Write a file, or let the client do it.
    pub fn write_file(&mut self, path: &str, appends: bool, bytes: &[u8], state: &State) -> Outcome {
        if self.reads_itself(path, state) {
            let folder = self.folder_of(state).or_else(|| state.current.session.and_then(|id| self.sessions.get(&id)).map(|session| session.path.clone()));
            let written = write(&within(folder.as_deref(), path), appends, bytes);
            return written.map(|()| Flow::Next).map_err(|error| why(path, &error));
        }
        let token = self.hold(state.queue);
        self.readings.insert(token, Reading { reads: Reads::Written, path: path.to_owned(), state: state.clone() });
        if let Some(client) = self.clients.get_mut(&state.queue) {
            client.input = Some((token, Vec::new()));
            let mut parts = bytes.chunks(1 << 20).peekable();
            let mut first = true;
            loop {
                let part = parts.next().unwrap_or_default();
                let last = parts.peek().is_none();
                let mut fields = Fields::default();
                fields.number(u32::from(appends || !first) | u32::from(last) << 1);
                fields.put(&text::to_bytes(path));
                fields.put(part);
                client.send(Kind::Write, &fields.0);
                first = false;
                if last { break; }
            }
        }
        Ok(Flow::Wait(token))
    }

    /// A client is gone, with all that waited for it.
    pub fn forget_waiting(&mut self, id: u32) {
        let gone: Vec<u64> = self.readings.iter().filter(|(_, reading)| reading.state.queue == id).map(|(&token, _)| token).collect();
        for token in gone { self.readings.remove(&token); }
        self.leave_channels(id);
    }
}

pub fn write(path: &str, appends: bool, bytes: &[u8]) -> io::Result<()> {
    fs::File::options().create(true).write(true).append(appends).truncate(!appends).open(os(path))?.write_all(bytes)
}

/// The files that a pattern names, in the order of their names.
fn glob(pattern: &str) -> Vec<String> {
    let mut all = vec![String::from(if pattern.starts_with('/') { "/" } else { "" })];
    for part in pattern.split('/').filter(|part| !part.is_empty()) {
        let mut next = Vec::new();
        for folder in all {
            if !part.contains(['*', '?', '[']) {
                let path = format!("{folder}{part}");
                if fs::symlink_metadata(os(&path)).is_ok() { next.push(path + "/"); }
                continue;
            }
            let Ok(entries) = fs::read_dir(os(if folder.is_empty() { "." } else { &folder })) else { continue };
            let names = entries.flatten().map(|entry| text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(&*entry.file_name())));
            let mut names: Vec<String> = names.filter(|name| (!name.starts_with('.') || part.starts_with('.')) && crate::format::glob(part, name, false)).collect();
            names.sort();
            next.extend(names.into_iter().map(|name| format!("{folder}{name}/")));
        }
        all = next;
    }
    all.into_iter().map(|path| path.trim_end_matches('/').to_owned()).collect()
}
