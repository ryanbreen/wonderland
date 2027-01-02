//! Files that commands read and write, configuration files among them.
use crate::{
    command::{Arg, Command, List},
    config::{self, Problem, World},
    format::{is_true, Context},
    model::Server,
    queue::{Flow, Outcome, State, Timer, OWN},
    text,
    wire::{Fields, Kind},
};
use bu_mux::files::{self, Done, Slow};
use std::{cell::Cell, collections::VecDeque, fs, io, path::Path, rc::Rc, time::Duration};

/// What is done with a file that a client reads.
pub enum Reads {
    Buffer {
        name: Option<String>,
        gives: Option<u32>,
    },
    Source(Source),
    /// It goes to the pane as it comes.
    Pane(u32),
    /// A client writes, and says how that went.
    Written,
    /// The configuration, and the files of it that come after this one.
    Config(VecDeque<String>),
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

/// What waits for a client, or for a file that the server itself has: what for, the name of the file, and what its
/// commands know.
pub struct Reading {
    reads: Reads,
    path: String,
    state: State,
    file: Option<Slow>,
}

/// The most that a client can send for one command. It is kept until the command has all of it.
const MOST_INPUT: usize = 256 << 20;

/// So long after it a pipe is looked at again of which the system does not tell.
const AGAIN: Duration = Duration::from_millis(100);

impl World for Server {
    fn variable(&self, name: &str) -> Option<String> {
        self.environment.get(name).map(str::to_owned)
    }
    fn assign(&mut self, name: &str, value: &str, hidden: bool) {
        self.environment.set(name, Some(value), hidden);
    }
    fn holds(&mut self, condition: &str) -> bool {
        let context = Context::of(self.current_of(OWN));
        is_true(&self.expand(&context, condition))
    }
    fn home(&self, user: &str) -> Option<String> {
        if user.is_empty() {
            if let Some(home) = self.environment.get("HOME").filter(|home| !home.is_empty()) {
                return Some(home.to_owned());
            }
            return bu_sys::accounts::user_by_id(self.user.0)
                .map(|user| text::from_bytes(&user.home));
        }
        bu_sys::accounts::user(user.as_bytes()).map(|user| text::from_bytes(&user.home))
    }
    fn alias(&self, name: &str) -> Option<String> {
        self.array(Default::default(), "command-alias")
            .iter()
            .find_map(|(_, alias)| {
                alias
                    .split_once('=')
                    .filter(|(known, _)| *known == name)
                    .map(|(_, value)| value.to_owned())
            })
    }
}

/// The folder of a path is where the client is.
fn within(folder: Option<&str>, path: &str) -> String {
    match folder {
        Some(folder) if !path.starts_with('/') => {
            Path::new(folder).join(path).to_string_lossy().into_owned()
        }
        _ => path.to_owned(),
    }
}

fn os(path: &str) -> std::ffi::OsString {
    bu_sys::os_string(text::to_bytes(path))
}

fn why(path: &str, error: &io::Error) -> String {
    format!("{path}: {}", bu_diag::file_error(error))
}

impl Server {
    pub fn parse(&mut self, text: &str) -> Result<List, String> {
        config::read(text, None, self).map_err(|Problem(_, message)| message)
    }
    pub fn parse_words(&mut self, words: &[Arg]) -> Result<List, String> {
        config::from_words(words, self)
    }

    /// Read the configuration, before the first client gets its turn.
    pub fn load_config(&mut self) {
        let named = !self.config_files.is_empty();
        let mut files = self.config_files.clone();
        if !named {
            files.push("/etc/tmux.conf".to_owned());
            let home = self.environment.get("HOME").map(str::to_owned);
            let settings = self
                .environment
                .get("XDG_CONFIG_HOME")
                .filter(|folder| !folder.is_empty())
                .map(str::to_owned);
            files.extend(home.as_ref().map(|home| format!("{home}/.tmux.conf")));
            files.extend(settings.map(|folder| format!("{folder}/tmux/tmux.conf")));
            files.extend(
                home.map(|home| format!("{home}/.config/tmux/tmux.conf"))
                    .filter(|path| !files.contains(path)),
            );
            files.retain(|path| Path::new(&os(path)).exists());
            self.config_files.clone_from(&files);
        }
        self.load_files(files.into());
    }

    fn load_files(&mut self, mut files: VecDeque<String>) {
        while let Some(path) = files.pop_front() {
            match files::read(Path::new(&os(&path))) {
                Ok(Done::Now(bytes)) => self.config_read(&path, Ok(bytes)),
                Err(error) => self.config_read(&path, Err(why(&path, &error))),
                Ok(Done::Later(file)) => {
                    let token = self.wait_for_file(
                        Reads::Config(files),
                        path,
                        &State {
                            queue: OWN,
                            ..State::default()
                        },
                        file,
                    );
                    self.queues.entry(OWN).or_default().waiting = Some(token);
                    return;
                }
            }
        }
    }

    fn config_read(&mut self, path: &str, read: Result<Vec<u8>, String>) {
        match read.and_then(|bytes| self.read_commands(path, &bytes, false)) {
            Ok(list) => self.append(
                &list,
                State {
                    queue: OWN,
                    config: true,
                    follows: true,
                    ..State::default()
                },
            ),
            Err(message) => self.config_errors.push(message),
        }
    }

    fn read_commands(
        &mut self,
        path: &str,
        bytes: &[u8],
        only_reads: bool,
    ) -> Result<List, String> {
        let name: Rc<str> = Rc::from(path);
        let before = only_reads.then(|| self.environment.clone());
        let read = config::read(&text::from_bytes(bytes), Some(&name), self);
        if let Some(before) = before {
            self.environment = before;
        }
        read.map_err(|Problem(line, message)| format!("{path}:{line}: {message}"))
    }

    /// What the commands of a client wait for while the configuration still runs.
    pub fn config_hold(&mut self) -> Option<u64> {
        let runs = self.queues.get(&OWN).is_some_and(|queue| {
            queue.waiting.is_some() || queue.items.iter().any(|item| item.state.config)
        });
        if !runs {
            return None;
        }
        let token = self.counted();
        self.held.push(token);
        Some(token)
    }

    /// Let the clients go on when the configuration has run.
    pub fn release_held(&mut self) -> bool {
        if self.held.is_empty()
            || self
                .queues
                .get(&OWN)
                .is_some_and(|queue| queue.waiting.is_some() || !queue.items.is_empty())
        {
            return false;
        }
        for token in std::mem::take(&mut self.held) {
            self.resume(token);
        }
        true
    }

    /// Show what was wrong in the configuration to the first who comes.
    pub fn show_config_errors(&mut self, session: u32) {
        let errors = std::mem::take(&mut self.config_errors);
        if errors.is_empty() {
            return;
        }
        // A client in control mode heard of them before its first command.
        if let Some(pane) = self.target_of(session).pane {
            self.show_text(pane, &(errors.join("\n") + "\n"));
        }
    }

    pub fn source_file(&mut self, command: &Command, state: &State) -> Outcome {
        let target = self
            .target_pane(command.value('t'), state)
            .unwrap_or(state.current);
        let mut paths = VecDeque::new();
        for word in command.rest(0) {
            let word = if command.has('F') {
                self.told_for(state, target, &word)
            } else {
                word
            };
            let pattern = word != "-" && word.contains(['*', '?', '[']);
            paths.push_back((word, pattern));
        }
        let place = command
            .place
            .as_ref()
            .filter(|_| state.config)
            .map(|(file, line)| format!("{file}:{line}: "))
            .unwrap_or_default();
        let source = Source {
            paths,
            found: false,
            missing: None,
            place,
            lists: Vec::new(),
            quiet: command.has('q'),
            only_reads: command.has('n'),
            tells: command.has('v'),
            state: if command.has('t') {
                state.at(target)
            } else {
                State {
                    moved: Rc::new(Cell::new(state.moved.get())),
                    ..state.clone()
                }
            },
        };
        self.source_next(source)
    }

    /// Read the next file, or run what was read.
    fn source_next(&mut self, mut source: Source) -> Outcome {
        while let Some((path, pattern)) = source.paths.pop_front() {
            let state = source.state.clone();
            let folder = self.folder_of(&state).or_else(|| {
                state
                    .current
                    .session
                    .and_then(|id| self.sessions.get(&id))
                    .map(|session| session.path.clone())
            });
            if pattern {
                let found = glob(&within(folder.as_deref(), &path));
                if found.is_empty() {
                    self.source_missing(&mut source, format!("{path}: No such file or directory"));
                }
                for path in found.into_iter().rev() {
                    source.paths.push_front((path, false));
                }
                continue;
            }
            if self.asks_client(&state) {
                return Ok(self.ask_client(&path, Reads::Source(source), &state));
            }
            if path == "-" {
                return Ok(self.answer_later(Reads::Source(source), path, &state, Err(no_input())));
            }
            let full = within(folder.as_deref(), &path);
            let read = match files::read(Path::new(&os(&full))) {
                Ok(Done::Now(bytes)) => Ok(bytes),
                Ok(Done::Later(file)) => {
                    return Ok(Flow::Wait(self.wait_for_file(
                        Reads::Source(source),
                        path,
                        &state,
                        file,
                    )))
                }
                Err(error) => Err(why(&path, &error)),
            };
            self.source_read(&mut source, &full, read);
        }
        // What the server could not read when it began, and no one has seen yet.
        if self
            .clients
            .get(&source.state.queue)
            .is_some_and(|client| client.session.is_none())
        {
            for message in std::mem::take(&mut self.config_errors) {
                self.print(&source.state, &message);
            }
        }
        if let Some(message) = source.missing {
            if !source.found {
                return Err(message);
            }
            self.tell_missing(&source.state, &source.place, &message);
        }
        for list in source.lists.iter().rev() {
            self.insert(list, source.state.clone());
        }
        Ok(Flow::Next)
    }

    fn source_missing(&mut self, source: &mut Source, message: String) {
        if source.quiet {
            return;
        }
        if let Some(before) = source.missing.replace(message) {
            self.tell_missing(&source.state, &source.place, &before);
        }
    }

    /// Say it at once, and go on. Someone who looks at a session gets it as a message, not among what the commands print.
    fn tell_missing(&mut self, state: &State, place: &str, message: &str) {
        let looks = self
            .clients
            .get(&state.queue)
            .is_some_and(|client| client.session.is_some() && client.control.is_none());
        if looks {
            self.show_message(state.queue, message, None, false);
        } else {
            self.tell_error(state, &format!("{place}{message}"));
        }
    }

    fn source_read(&mut self, source: &mut Source, path: &str, read: Result<Vec<u8>, String>) {
        match read {
            Ok(bytes) => {
                source.found = true;
                match self.read_commands(path, &bytes, source.only_reads) {
                    Ok(list) => {
                        if source.tells {
                            self.tell_commands(&list, &source.state);
                        }
                        if !source.only_reads {
                            source.lists.push(list);
                        }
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
            let place = command
                .place
                .as_ref()
                .map(|(file, line)| format!("{file}:{line}: "))
                .unwrap_or_default();
            self.print(state, &format!("{place}{}", command.text()));
        }
    }

    /// Say what a file has that is no command. For a client that only runs commands that is output.
    fn tell_unread(&mut self, state: &State, message: &str) {
        match self
            .clients
            .get_mut(&state.queue)
            .filter(|client| client.session.is_none())
        {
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
                if client.control.is_some() {
                    client.status = 1;
                }
                self.print(state, message);
            }
            None if state.config => self.config_errors.push(message.to_owned()),
            None => self.log(message),
        }
    }

    /// Whether a client reads and writes files itself. For others, and for itself, the server does it: a client with a
    /// session needs its standard input for something else.
    fn asks_client(&self, state: &State) -> bool {
        self.clients
            .get(&state.queue)
            .is_some_and(|client| client.session.is_none() && client.control.is_none())
    }

    pub fn is_control(&self, state: &State) -> bool {
        self.clients
            .get(&state.queue)
            .is_some_and(|client| client.control.is_some())
    }

    fn wait_for_file(&mut self, reads: Reads, path: String, state: &State, file: Slow) -> u64 {
        let token = self.hold(state.queue);
        self.readings.insert(
            token,
            Reading {
                reads,
                path,
                state: state.clone(),
                file: Some(file),
            },
        );
        self.watch_file(token);
        token
    }

    /// The answer comes once the block of the command has ended.
    fn answer_later(
        &mut self,
        reads: Reads,
        path: String,
        state: &State,
        answer: io::Result<Vec<u8>>,
    ) -> Flow {
        let token = self.hold(state.queue);
        self.readings.insert(
            token,
            Reading {
                reads,
                path,
                state: state.clone(),
                file: None,
            },
        );
        self.answers.push_back((token, answer));
        Flow::Wait(token)
    }

    fn watch_file(&mut self, token: u64) {
        let Some(file) = self
            .readings
            .get_mut(&token)
            .and_then(|reading| reading.file.as_mut())
        else {
            return;
        };
        if !file.watch(&mut self.poller, crate::server::FILE | token) {
            self.after(AGAIN, Timer::File(token));
        }
    }

    /// Go on with a file. The system says that it is ready, or else some time has passed.
    pub fn step_file(&mut self, token: u64, is_ready: bool) {
        let Some(file) = self
            .readings
            .get_mut(&token)
            .and_then(|reading| reading.file.as_mut())
        else {
            return;
        };
        let answer = match if is_ready { file.step() } else { file.again() } {
            Ok(None) => {
                return if !is_ready {
                    self.watch_file(token);
                }
            }
            Ok(Some(bytes)) => Ok(bytes),
            Err(error) => Err(error),
        };
        self.answers.push_back((token, answer));
    }

    /// Take what has come of a file. The answer is whether there was something.
    pub fn take_answer(&mut self) -> bool {
        let Some((token, answer)) = self.answers.pop_front() else {
            return false;
        };
        let Some(path) = self
            .readings
            .get(&token)
            .map(|reading| reading.path.clone())
        else {
            return true;
        };
        self.answered(token, answer.map_err(|error| why(&path, &error)));
        true
    }

    fn ask_client(&mut self, path: &str, reads: Reads, state: &State) -> Flow {
        let token = self.hold(state.queue);
        self.readings.insert(
            token,
            Reading {
                reads,
                path: path.to_owned(),
                state: state.clone(),
                file: None,
            },
        );
        if let Some(client) = self.clients.get_mut(&state.queue) {
            client.input = Some((token, Vec::new()));
            client.send(
                Kind::Read,
                &text::to_bytes(if path == "-" { "" } else { path }),
            );
        }
        Flow::Wait(token)
    }

    /// Read a file for a command, and do something with it.
    pub fn read_file(&mut self, path: &str, reads: Reads, state: &State) -> Outcome {
        let path = &self.full_path(path, state);
        if self.asks_client(state) {
            return Ok(self.ask_client(path, reads, state));
        }
        let answer = if path == "-" {
            Err(no_input())
        } else {
            files::read(Path::new(&os(path)))
        };
        self.have_file(path, reads, state, answer)
    }

    /// Where a file of a command is, as messages also have it.
    fn full_path(&self, path: &str, state: &State) -> String {
        if path == "-" {
            return path.to_owned();
        }
        let folder = self.folder_of(state).or_else(|| {
            state
                .current
                .session
                .and_then(|id| self.sessions.get(&id))
                .map(|session| session.path.clone())
        });
        within(folder.as_deref(), path)
    }

    /// The server itself has looked at a file.
    fn have_file(
        &mut self,
        path: &str,
        reads: Reads,
        state: &State,
        answer: io::Result<Done>,
    ) -> Outcome {
        match answer {
            Ok(Done::Later(file)) => Ok(Flow::Wait(self.wait_for_file(
                reads,
                path.to_owned(),
                state,
                file,
            ))),
            // A client in control mode hears of it after the block of the command, which has not failed.
            Ok(Done::Now(bytes)) if self.is_control(state) => {
                Ok(self.answer_later(reads, path.to_owned(), state, Ok(bytes)))
            }
            Err(error) if self.is_control(state) => {
                Ok(self.answer_later(reads, path.to_owned(), state, Err(error)))
            }
            Ok(Done::Now(bytes)) => {
                self.have_read(reads, bytes);
                Ok(Flow::Next)
            }
            Err(error) => Err(why(path, &error)),
        }
    }

    /// Give the standard input of a client to a pane. One that has a session has none to give.
    pub fn read_into_pane(&mut self, pane: u32, state: &State) -> Flow {
        if self.asks_client(state) {
            self.ask_client("-", Reads::Pane(pane), state)
        } else {
            Flow::Next
        }
    }

    fn have_read(&mut self, reads: Reads, bytes: Vec<u8>) {
        if let Reads::Buffer { name, gives } = reads {
            if let Some(client) = gives.and_then(|id| self.clients.get_mut(&id)) {
                if client.terminal.can(crate::terminal::CLIPBOARD) {
                    client.send_raw(&super::buffers::clipboard(&bytes, b""));
                }
            }
            self.add_buffer(name.as_deref(), bytes);
        }
    }

    /// What a client read comes, or, `ended`, all of it is here. An error has its text then.
    pub fn input_data(&mut self, id: u32, bytes: &[u8], ended: bool) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some((token, all)) = &mut client.input else {
            return;
        };
        let token = *token;
        if !ended {
            if let Some(Reading {
                reads: Reads::Pane(pane),
                ..
            }) = self.readings.get(&token)
            {
                let pane = *pane;
                // A line of a pipe ends as one of a terminal does.
                let mut out = Vec::with_capacity(bytes.len());
                for &byte in bytes {
                    if byte == b'\n' {
                        out.push(b'\r');
                    }
                    out.push(byte);
                }
                return self.feed_pane(pane, &out);
            }
            if all.len() + bytes.len() <= MOST_INPUT {
                all.extend_from_slice(bytes);
                return;
            }
            client.input = None;
            let Some(path) = self
                .readings
                .get(&token)
                .map(|reading| reading.path.clone())
            else {
                return;
            };
            return self.answered(token, Err(why(&path, &io::ErrorKind::FileTooLarge.into())));
        }
        let all = std::mem::take(all);
        client.input = None;
        let Some(path) = self
            .readings
            .get(&token)
            .map(|reading| reading.path.clone())
        else {
            return;
        };
        self.answered(
            token,
            if bytes.is_empty() {
                Ok(all)
            } else {
                Err(format!("{path}: {}", text::from_bytes(bytes)))
            },
        );
    }

    /// All of a file is here, or is written, or it went wrong.
    fn answered(&mut self, token: u64, answer: Result<Vec<u8>, String>) {
        let Some(Reading {
            reads,
            path,
            state,
            file,
        }) = self.readings.remove(&token)
        else {
            return;
        };
        if let Some(file) = file {
            file.close(&mut self.poller);
        }
        let id = state.queue;
        let is_own = !self.asks_client(&state);
        match reads {
            Reads::Config(files) => {
                self.config_read(&path, answer);
                self.resume(token);
                return self.load_files(files);
            }
            Reads::Source(mut source) => {
                if path == "-" && is_own {
                    // That is no reason for the commands after it not to run.
                    source.found = true;
                    if let Err(message) = answer {
                        self.tell_failed(&state, &message);
                    }
                } else {
                    let full = if path == "-" {
                        path
                    } else {
                        self.full_path(&path, &state)
                    };
                    self.source_read(&mut source, &full, answer);
                }
                // It waits for the next file with another number.
                self.resume(token);
                match self.source_next(source) {
                    Ok(Flow::Wait(token)) => {
                        if let Some(queue) = self.queues.get_mut(&id) {
                            queue.waiting = Some(token);
                        }
                    }
                    Ok(_) => {}
                    Err(message) => {
                        self.tell_error(&state, &message);
                        self.end_list(id);
                    }
                }
                return;
            }
            _ => match answer {
                Err(message) if is_own => {
                    self.tell_failed(&state, &message);
                    if !self.is_control(&state) {
                        self.end_list(id);
                    }
                }
                Err(message) => {
                    self.tell_error(&state, &message);
                    self.end_list(id);
                }
                Ok(bytes) => self.have_read(reads, bytes),
            },
        }
        self.resume(token);
    }

    /// Say that a file that the server itself has went wrong, after its command.
    fn tell_failed(&mut self, state: &State, message: &str) {
        if !self.is_control(state) {
            return self.tell_missing(state, "", message);
        }
        self.print(state, message);
        if let Some(client) = self.clients.get_mut(&state.queue) {
            client.status = 1;
        }
    }

    /// Write a file, or let the client do it.
    pub fn write_file(
        &mut self,
        path: &str,
        appends: bool,
        bytes: &[u8],
        state: &State,
    ) -> Outcome {
        let path = &self.full_path(path, state);
        if !self.asks_client(state) {
            let answer = if path == "-" {
                Err(no_input())
            } else {
                files::write(Path::new(&os(path)), appends, bytes.to_vec())
            };
            return self.have_file(path, Reads::Written, state, answer);
        }
        let token = self.hold(state.queue);
        self.readings.insert(
            token,
            Reading {
                reads: Reads::Written,
                path: path.to_owned(),
                state: state.clone(),
                file: None,
            },
        );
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
                if last {
                    break;
                }
            }
        }
        Ok(Flow::Wait(token))
    }

    /// A user may not read or write files any more, so what is on its way stops here.
    pub fn drop_readings(&mut self, uid: u32) {
        let theirs: Vec<u64> = self
            .readings
            .iter()
            .filter(|(_, reading)| reading.state.by == Some(uid))
            .map(|(&token, _)| token)
            .collect();
        for token in theirs {
            let Some(Reading { state, file, .. }) = self.readings.remove(&token) else {
                continue;
            };
            if let Some(file) = file {
                file.close(&mut self.poller);
            }
            if let Some(client) = self.clients.get_mut(&state.queue) {
                client.input = None;
            }
            // One who may not even be here is told that alone.
            if self.rights(uid).is_some() {
                self.tell_error(&state, super::READ_ONLY);
            }
            self.end_list(state.queue);
            self.resume(token);
        }
    }

    /// A client is gone, with all that waited for it.
    pub fn forget_waiting(&mut self, id: u32) {
        let gone: Vec<u64> = self
            .readings
            .iter()
            .filter(|(_, reading)| reading.state.queue == id)
            .map(|(&token, _)| token)
            .collect();
        for token in gone {
            if let Some(file) = self
                .readings
                .remove(&token)
                .and_then(|reading| reading.file)
            {
                file.close(&mut self.poller);
            }
        }
        self.leave_channels(id);
    }
}

/// What a client that speaks with lines, and one that has a session, has as its standard input for a command.
fn no_input() -> io::Error {
    io::Error::from_raw_os_error(9)
}

/// The files that a pattern names, in the order of their names.
fn glob(pattern: &str) -> Vec<String> {
    let mut all = vec![String::from(if pattern.starts_with('/') {
        "/"
    } else {
        ""
    })];
    for part in pattern.split('/').filter(|part| !part.is_empty()) {
        let mut next = Vec::new();
        for folder in all {
            if !part.contains(['*', '?', '[']) {
                let path = format!("{folder}{part}");
                if fs::symlink_metadata(os(&path)).is_ok() {
                    next.push(path + "/");
                }
                continue;
            }
            let Ok(entries) = fs::read_dir(os(if folder.is_empty() { "." } else { &folder }))
            else {
                continue;
            };
            let names = entries.flatten().map(|entry| {
                text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(&*entry.file_name()))
            });
            let mut names: Vec<String> = names
                .filter(|name| {
                    (!name.starts_with('.') || part.starts_with('.'))
                        && crate::format::glob(part, name, false)
                })
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|name| format!("{folder}{name}/")));
        }
        all = next;
    }
    all.into_iter()
        .map(|path| path.trim_end_matches('/').to_owned())
        .collect()
}
