//! Shell commands that run beside the server.
use crate::{
    command::Arg,
    format::Context,
    model::{now, End, Place, Server},
    queue::{State, Timer},
};
use bu_sys::events::Interest;
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::{fd::{AsFd, OwnedFd}, unix::process::CommandExt},
    process::{Command, Stdio},
    time::Duration,
};

pub enum For {
    /// `#()` in a format, by its text.
    Format(String),
    /// `run-shell`: who waits for it, and who gets what it prints.
    Run { token: Option<u64>, state: State, pane: Option<u32>, command: String },
    /// `if-shell`: what to run then.
    If { token: Option<u64>, state: State, yes: Option<Arg>, no: Option<Arg>, place: crate::command::Origin },
    /// What a pane writes, or what goes to it, for `pipe-pane`.
    Pipe(u32, bool),
    Nothing,
}

pub struct Job {
    pub command: String,
    pub pid: i32,
    pub output: Option<File>,
    pub input: Option<File>,
    pub waiting: VecDeque<u8>,
    /// Its input ends when it has read all that waits.
    pub closes: bool,
    pub bytes: Vec<u8>,
    pub ended: Option<End>,
    pub purpose: For,
}

/// The last output of a command in a format.
pub struct Shown {
    pub text: String,
    pub started: i64,
    pub running: bool,
    /// Something shows it, so it runs again when the status line is drawn.
    pub used: i64,
}

/// What no job may keep in memory.
const MOST: usize = 1 << 26;

impl Server {
    /// The environment of programs, with that of a session.
    pub fn environment_for(&self, session: Option<u32>) -> Vec<(String, String)> {
        let mut all = self.environment.0.clone();
        if let Some(session) = session.and_then(|id| self.sessions.get(&id)) { all.extend(session.environment.0.clone()); }
        let mut all: Vec<(String, String)> = all.into_iter().filter(|(_, variable)| !variable.hidden).filter_map(|(name, variable)| Some((name, variable.value?))).collect();
        let term = self.text(Place::default(), "default-terminal").to_owned();
        let number = session.map_or("0".to_owned(), |id| id.to_string());
        for (name, value) in [("TERM", term), ("TERM_PROGRAM", "tmux".to_owned()), ("TERM_PROGRAM_VERSION", "3.5a".to_owned()),
            ("TMUX", format!("{},{},{number}", self.socket.display(), std::process::id()))] {
            all.retain(|(known, _)| known != name);
            all.push((name.to_owned(), value));
        }
        all
    }

    /// Start a shell command. What it says on its standard error goes nowhere, as with the original.
    pub fn start_job(&mut self, command: &str, session: Option<u32>, folder: Option<&str>, streams: (bool, bool), purpose: For) -> io::Result<u64> {
        let mut child = Command::new("/bin/sh");
        child.arg0("sh").arg("-c").arg(bu_sys::os_string(crate::text::to_bytes(command)));
        child.env_clear();
        for (name, value) in self.environment_for(session) { child.env(bu_sys::os_string(crate::text::to_bytes(&name)), bu_sys::os_string(crate::text::to_bytes(&value))); }
        let session_folder = session.and_then(|id| self.sessions.get(&id)).map(|session| session.path.clone());
        let folder = folder.map(str::to_owned).or(session_folder).filter(|folder| std::path::Path::new(folder).is_dir());
        child.current_dir(folder.unwrap_or_else(|| "/".to_owned()));
        let (takes, gives) = streams;
        child.stdin(if takes { Stdio::piped() } else { Stdio::null() });
        let mut output = None;
        if gives {
            let (reader, writer) = io::pipe()?;
            child.stdout(writer);
            output = Some(File::from(OwnedFd::from(reader)));
        } else {
            child.stdout(Stdio::null());
        }
        child.stderr(Stdio::null());
        bu_sys::launch::new_session(&mut child, false);
        // The server itself waits for its signals.
        bu_sys::launch::ordinary(&mut child, 0, None);
        let mut started = child.spawn()?;
        drop(child);
        let id = self.counted();
        let input = started.stdin.take().map(|stdin| File::from(OwnedFd::from(stdin)));
        for (file, interest, half) in [(&output, Interest::Read, 0), (&input, Interest::Nothing, 1)] {
            if let Some(file) = file {
                bu_sys::nonblocking(file.as_fd())?;
                self.poller.add(file.as_fd(), crate::server::JOB | id << 1 | half, interest)?;
            }
        }
        self.jobs.insert(id, Job { command: command.to_owned(), pid: started.id() as i32, output, input, waiting: VecDeque::new(), closes: matches!(purpose, For::Nothing), bytes: Vec::new(), ended: None, purpose });
        Ok(id)
    }

    /// Give a job what it is to read.
    pub fn feed_job(&mut self, id: u64, bytes: &[u8]) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        if job.input.is_none() || job.waiting.len() > MOST { return; }
        job.waiting.extend(bytes);
        self.write_job(id);
    }

    pub fn write_job(&mut self, id: u64) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        let Some(input) = &mut job.input else { return };
        let mut gone = false;
        while !job.waiting.is_empty() {
            match input.write(job.waiting.as_slices().0) {
                Ok(count) => { job.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => { gone = true; break; }
            }
        }
        let interest = if job.waiting.is_empty() { Interest::Nothing } else { Interest::Write };
        let _ = self.poller.change(input.as_fd(), crate::server::JOB | id << 1 | 1, interest);
        if gone || job.waiting.is_empty() && job.closes { self.close_input(id); }
    }

    pub fn close_input(&mut self, id: u64) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        if let Some(input) = job.input.take() { let _ = self.poller.remove(input.as_fd()); }
        job.waiting = VecDeque::new();
    }

    pub fn read_job(&mut self, id: u64) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        let Some(output) = &mut job.output else { return };
        let mut buffer = vec![0; 65536];
        let mut ended = false;
        let mut fresh = Vec::new();
        match output.read(&mut buffer) {
            Ok(0) => ended = true,
            Ok(count) => fresh.extend_from_slice(&buffer[..count]),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            Err(_) => ended = true,
        }
        if ended {
            let _ = self.poller.remove(output.as_fd());
            job.output = None;
        }
        if let For::Pipe(pane, true) = job.purpose {
            if !fresh.is_empty() { self.write_pane(pane, &fresh); }
        } else {
            job.bytes.extend_from_slice(&fresh);
            if job.bytes.len() > MOST { job.bytes.drain(..job.bytes.len() - MOST); }
            if let For::Format(key) = &job.purpose {
                let key = key.clone();
                let bytes = job.bytes.clone();
                self.show_output(&key, &bytes, false);
            }
        }
        self.finish_job(id);
    }

    pub fn job_ended(&mut self, pid: i32, end: End) -> bool {
        let Some((&id, job)) = self.jobs.iter_mut().find(|(_, job)| job.pid == pid && job.ended.is_none()) else { return false };
        job.ended = Some(end);
        self.finish_job(id);
        true
    }

    /// A job is over when its program has ended and all of its output is here.
    fn finish_job(&mut self, id: u64) {
        let Some(job) = self.jobs.get(&id) else { return };
        let (Some(end), None) = (job.ended, &job.output) else { return };
        self.close_input(id);
        let Some(job) = self.jobs.remove(&id) else { return };
        let status = match end { End::Status(status) => status, End::Signal(signal) => 128 + signal, End::Unknown => 1 };
        match job.purpose {
            For::Format(key) => {
                self.show_output(&key, &job.bytes, true);
                if let Some(shown) = self.shown.get_mut(&key) { shown.running = false; }
            }
            For::Run { token, state, pane, command } => {
                let text = crate::text::from_bytes(&job.bytes);
                self.ran(&state, pane, &command, &text, end);
                if token.is_some() {
                    if let Some(client) = self.clients.get_mut(&state.queue).filter(|client| client.session.is_none()) {
                        client.status = status as u32;
                    }
                }
                if let Some(token) = token { self.resume(token); }
            }
            For::If { token, state, yes, no, place } => {
                self.decided(if status == 0 { yes } else { no }, &place, state, token);
            }
            For::Pipe(pane, _) => {
                if let Some(pane) = self.panes.get_mut(&pane).filter(|pane| pane.pipe == Some(id)) { pane.pipe = None; }
            }
            For::Nothing => {}
        }
    }

    /// Stop what a pane writes to a job, which still gets what was written before.
    pub fn end_pipe(&mut self, id: u64) {
        if let Some(job) = self.jobs.get_mut(&id) {
            job.closes = true;
            if let Some(output) = job.output.take() { let _ = self.poller.remove(output.as_fd()); }
        }
        self.write_job(id);
        self.finish_job(id);
    }

    /// Take the last whole line for a format.
    fn show_output(&mut self, key: &str, bytes: &[u8], all: bool) {
        let text = crate::text::from_bytes(bytes);
        let mut lines: Vec<&str> = text.split('\n').collect();
        let rest = lines.pop().unwrap_or_default();
        let line = if all && !rest.is_empty() { Some(rest) } else { lines.last().copied() };
        let Some(line) = line else { return };
        let Some(shown) = self.shown.get_mut(key) else { return };
        if shown.text != line {
            shown.text = line.to_owned();
            for client in self.clients.values_mut() { client.status_time = 0; }
            self.redraw_all();
        }
    }

    /// `#()`: what a shell command printed last. It is started, or started again after a second.
    pub fn shown_output(&self, context: &Context, command: &str) -> String {
        let mut wanted = self.wanted.borrow_mut();
        if !wanted.iter().any(|(known, _)| known == command) { wanted.push((command.to_owned(), context.target.session)); }
        match self.shown.get(command) {
            // The output is not a format, but its styles count.
            Some(shown) => shown.text.clone(),
            None => String::new(),
        }
    }

    /// Start the commands that formats asked for.
    pub fn start_wanted(&mut self) {
        let wanted = std::mem::take(&mut *self.wanted.borrow_mut());
        for (command, session) in wanted {
            let time = now();
            if let Some(shown) = self.shown.get_mut(&command) {
                shown.used = time;
                if shown.running || shown.started == time { continue; }
                (shown.running, shown.started) = (true, time);
            } else {
                self.shown.insert(command.clone(), Shown { text: String::new(), started: time, running: true, used: time });
                self.after(Duration::from_secs(1), Timer::Shown(command.clone()));
            }
            if self.start_job(&command, session, None, (false, true), For::Format(command.clone())).is_err() {
                if let Some(shown) = self.shown.get_mut(&command) { shown.running = false; }
            }
        }
        if self.shown.len() > 100 {
            let time = now();
            self.shown.retain(|_, shown| shown.running || time - shown.used < 3600);
        }
    }
}
