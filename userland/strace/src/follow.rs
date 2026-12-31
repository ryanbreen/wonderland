//! The loop that hears of every stop of the traced threads, and writes the trace.
use crate::decode::{ring, signals::signal_info};
use crate::fds::Task;
use crate::filter::MACHINE;
use crate::inject::{Answer, Injection};
use crate::names::KERNEL_ERRORS;
use crate::options::{error_words, quiet, refuse, status, Config, Refusal};
use crate::output::{self, Output};
use crate::show::{local_zone, signal_name, Outcome, Record, Show};
use crate::signatures::{Arg, Returns, Signature};
use crate::stack::{Stacks, Stop};
use crate::start::Program;
use crate::summary::Counts;
use bu_sys::tracer::{self, Event, Follow, Place, Point, Times, Until};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The signals that end strace, which leaves the programs alone before.
const ENDING: [i32; 5] = [1, 2, 3, 13, 15];
const SIGPIPE: i32 = 13;
const SIGCONT: i32 = 18;
const SIGSTOP: i32 = 19;
const SIGTSTP: i32 = 20;
const SIGTTIN: i32 = 21;
const SIGTTOU: i32 = 22;

/// How long strace waits for its programs to stop when a signal ends it. One that waits for a disk or a server doesn't.
const PATIENCE: Duration = Duration::from_secs(1);

/// Whether a signal came that ends strace.
pub fn is_ending() -> bool {
    ENDING.into_iter().any(|signal| bu_sys::handlers::caught(signal) > 0)
}

/// A call that began and hasn't ended.
struct Call {
    number: u32,
    is_native: bool,
    arguments: [u64; 6],
    /// The first argument that isn't shown yet.
    from: usize,
    /// The line so far, where the end of the call decides whether it is shown.
    held: Option<Vec<u8>>,
    start: Option<Instant>,
    /// The processor time of the thread in the kernel, in nanoseconds.
    system: u64,
    injection: Option<usize>,
    given: u64,
    kept: Vec<u8>,
    is_delayed: bool,
    /// Whether an injection wrote into the memory of the program.
    is_poked: bool,
    /// For -k: the functions that led to it, if they are gone when it ends.
    stack: Vec<u8>,
    /// For -r: the time of the line before, and that of this one, which counts only if it is shown.
    times: (Option<Instant>, Option<Instant>),
}

struct Thread {
    /// Its own file, under -ff.
    own: Option<Output>,
    call: Option<Call>,
    /// Whether it is in a call, shown or not.
    is_inside: bool,
    previous: Option<u32>,
    machine: u32,
    /// Its calls are those of strace before it becomes the program.
    is_hidden: bool,
    is_starting: bool,
    /// How often each call was made for each injection.
    invocations: HashMap<(usize, u32), u32>,
    /// When it goes on, with which signal.
    waits: Option<(Instant, i32)>,
    /// A signal that it gets at the end of its call, because it can't get one where a filter stopped it.
    later: i32,
}

/// How the tracing ended.
#[derive(Default)]
pub struct End {
    /// How the program that strace started ended.
    pub program: Option<Event>,
    /// The signal that ended the tracing.
    pub signal: Option<i32>,
    /// Why the trace could not be written.
    pub failure: Option<io::Error>,
}

pub struct Tracer<'a> {
    config: &'a Config,
    show: Show<'a>,
    shared: Output,
    threads: HashMap<i32, Thread>,
    started: Option<i32>,
    /// The program that waits until it is traced.
    program: Option<Program>,
    counts: Counts,
    /// The time of the line before, for -r.
    last_line: Option<Instant>,
    calls: u64,
    end: End,
    /// The paths of -P, with those that they lead to.
    paths: Vec<Vec<u8>>,
    is_leaving: bool,
    /// When it goes without those that haven't stopped, because of a signal.
    leaves_by: Option<Instant>,
    /// Whether it began with more than one process.
    is_group: bool,
    /// The threads that have a file of their own already, for a new thread with the ID of one that ended.
    written: HashSet<i32>,
    /// The children that stopped before their parents said that they are there.
    early: HashSet<i32>,
    stacks: Option<Stacks>,
}

fn say(message: std::fmt::Arguments<'_>) {
    // There is nowhere to say that this failed.
    let _ = output::send_all(io::stderr(), format!("strace: {message}\n").as_bytes());
}

impl<'a> Tracer<'a> {
    pub fn new(config: &'a Config, shared: Output) -> Self {
        let mut paths = config.paths.clone();
        for path in &config.paths {
            let Ok(full) = std::fs::canonicalize(OsStr::from_bytes(path)) else {
                continue;
            };
            let full = full.as_os_str().as_bytes().to_vec();
            if full != *path {
                if config.quiet & quiet::PATH == 0 {
                    let text = |path: &[u8]| String::from_utf8_lossy(path).into_owned();
                    say(format_args!("Requested path \"{}\" resolved into \"{}\"", text(path), text(&full)));
                }
                paths.push(full);
            }
        }
        Self {
            config,
            show: Show::new(config),
            shared,
            threads: HashMap::new(),
            started: None,
            program: None,
            counts: Counts::default(),
            last_line: None,
            calls: 0,
            end: End::default(),
            paths,
            is_leaving: false,
            leaves_by: None,
            is_group: false,
            written: HashSet::new(),
            early: HashSet::new(),
            stacks: config.frames.map(Stacks::new),
        }
    }

    fn add_thread(&mut self, id: i32) -> Result<(), Refusal> {
        let own = if self.config.separate {
            let is_first = self.written.insert(id);
            Some(Output::own(self.config, id, is_first)?)
        } else {
            None
        };
        let thread = Thread {
            own,
            call: None,
            is_inside: false,
            previous: None,
            machine: MACHINE,
            is_hidden: false,
            is_starting: false,
            invocations: HashMap::new(),
            waits: None,
            later: 0,
        };
        self.threads.insert(id, thread);
        Ok(())
    }
    /// Done with the file of a thread. That something was not written there is not forgotten.
    fn close(&mut self, own: Option<Output>) {
        if let Some(failure) = own.and_then(|own| own.failure) {
            self.end.failure.get_or_insert(failure);
        }
    }

    fn options(&self) -> Follow {
        Follow { children: self.config.children, filter: self.config.filter, kill: self.config.kill }
    }

    /// Trace the program that waits to start.
    pub fn follow(&mut self, program: Program) -> Result<(), Refusal> {
        let id = program.id;
        let begun = tracer::seize(id, self.options()).and_then(|()| tracer::interrupt(id));
        if let Err(error) = begun {
            return refuse(format!("attach: ptrace(PTRACE_SEIZE, {id}): {}", bu_diag::file_error(&error)));
        }
        self.add_thread(id)?;
        if let Some(thread) = self.threads.get_mut(&id) {
            thread.is_hidden = true;
            thread.is_starting = true;
        }
        if self.config.daemon != 0 && self.config.quiet & quiet::ATTACH == 0 {
            say(format_args!("Process {id} attached"));
        }
        self.started = Some(id);
        self.program = Some(program);
        Ok(())
    }

    /// Trace processes that run already.
    pub fn attach(&mut self) -> Result<(), Refusal> {
        for &process in &self.config.attach {
            if self.threads.contains_key(&process) {
                say(format_args!("attach: ptrace(PTRACE_SEIZE, {process}): Operation not permitted"));
                continue;
            }
            let blocked = blocked_call(process);
            let begun = tracer::seize(process, self.options()).and_then(|()| tracer::interrupt(process));
            if let Err(error) = begun {
                say(format_args!("attach: ptrace(PTRACE_SEIZE, {process}): {}", bu_diag::file_error(&error)));
                continue;
            }
            self.add_thread(process)?;
            self.threads.entry(process).and_modify(|thread| thread.previous = blocked);
            let count = 1 + if self.config.children { self.attach_threads(process)? } else { 0 };
            if self.config.quiet & quiet::ATTACH == 0 {
                if count > 1 {
                    say(format_args!("Process {process} attached with {count} threads"));
                } else {
                    say(format_args!("Process {process} attached"));
                }
            }
        }
        if self.threads.is_empty() {
            return Err(Refusal { message: Default::default(), hint: false });
        }
        Ok(())
    }
    /// The other threads of a process, also those that begin meanwhile.
    fn attach_threads(&mut self, process: i32) -> Result<usize, Refusal> {
        let mut count = 0;
        loop {
            let mut is_new = false;
            let Ok(tasks) = std::fs::read_dir(format!("/proc/{process}/task")) else {
                return Ok(count);
            };
            for task in tasks.flatten() {
                let Some(id) = task.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
                    continue;
                };
                if self.threads.contains_key(&id) {
                    continue;
                }
                let blocked = blocked_call(id);
                if tracer::seize(id, self.options()).and_then(|()| tracer::interrupt(id)).is_ok() {
                    self.add_thread(id)?;
                    self.threads.entry(id).and_modify(|thread| thread.previous = blocked);
                    is_new = true;
                    count += 1;
                }
            }
            if !is_new {
                return Ok(count);
            }
        }
    }

    /// Follow the threads until none is left.
    pub fn run(mut self) -> Result<End, Refusal> {
        self.is_group = self.threads.len() > 1;
        let needs_times = self.config.summary.as_ref().is_some_and(|summary| !summary.wall);
        let mut times = Times::default();
        while !self.threads.is_empty() {
            let resumes = self.threads.values().filter_map(|thread| thread.waits).map(|(when, _)| when).min();
            if resumes.is_some() {
                self.go_on_delayed();
            }
            if self.leaves_by.is_some_and(|when| when <= Instant::now()) {
                // The kernel lets go of these as soon as strace is gone.
                for id in self.threads.keys().copied().collect::<Vec<_>>() {
                    self.let_go(id, 0);
                }
                break;
            }
            let looks_again = resumes.or(self.leaves_by);
            let ended = match self.config.pids & crate::options::decode::COMMAND {
                0 => Ok(None),
                _ => tracer::next_ended(looks_again.is_none()),
            };
            if let Ok(Some(id)) = ended {
                self.show.keep_command(id);
            }
            let next = match ended {
                // A signal came first, which may end strace.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
                _ => tracer::wait(looks_again.is_none(), needs_times.then_some(&mut times)),
            };
            match next {
                Ok(Some((id, event))) => {
                    if self.config.debug {
                        say(format_args!("{id}: {event:?}"));
                    }
                    self.event(id, event, times)?;
                }
                Ok(None) => {
                    // No event has come yet, and a thread goes on soon, or strace does not wait for long.
                    let left = looks_again.map_or(Duration::ZERO, |when| when.saturating_duration_since(Instant::now()));
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
            if let Some(signal) = self.ending_signal().filter(|_| self.leaves_by.is_none()) {
                self.end.signal = Some(signal);
                self.leave();
            }
        }
        if let (Some(id), Some(signal)) = (self.started.filter(|_| self.end.program.is_none()), self.end.signal) {
            // Whoever ends strace wants the program that it started to end as well.
            let _ = bu_sys::signal::kill(id, signal);
            let _ = bu_sys::signal::kill(id, SIGCONT);
        }
        if let Some(summary) = &self.config.summary {
            let _ = self.counts.write(summary, &mut self.shared);
        }
        self.shared.finish();
        self.end.failure = self.end.failure.take().or(self.shared.failure.take());
        Ok(self.end)
    }

    fn ending_signal(&mut self) -> Option<i32> {
        let caught = ENDING.into_iter().find(|&signal| bu_sys::handlers::caught(signal) > 0);
        let is_deaf = self.config.interruptible > 2;
        match &self.shared.failure {
            Some(error) if error.kind() == io::ErrorKind::BrokenPipe && !is_deaf => Some(SIGPIPE),
            _ => caught,
        }
    }

    /// Let go of all threads, each at its next stop.
    fn leave(&mut self) {
        self.is_leaving = true;
        self.leaves_by = self.end.signal.map(|_| Instant::now() + PATIENCE);
        if self.config.kill && self.end.signal.is_some() {
            // The kernel kills them all as soon as strace is gone.
            for thread in std::mem::take(&mut self.threads).into_values() {
                self.close(thread.own);
            }
            return;
        }
        let ids: Vec<i32> = self.threads.keys().copied().collect();
        for id in ids {
            if let Some(thread) = self.threads.get_mut(&id).filter(|thread| thread.waits.is_some()) {
                // A delay goes on to its end, unless a signal ends strace.
                if let Some((_, signal)) = thread.waits.take_if(|_| self.end.signal.is_some()) {
                    self.leave_delayed(id, signal);
                }
            } else if tracer::interrupt(id).is_err() {
                // It has ended, and says so by itself.
            }
        }
    }
    /// Let go of a thread that waited. If it is in a call that an injection answers, the answer is still to be given.
    fn leave_delayed(&mut self, id: i32, signal: i32) {
        let is_answered = self.threads.get(&id).is_some_and(|thread| thread.is_inside && self.is_answered(thread));
        if is_answered {
            self.go(id, Until::Call, signal);
        } else {
            self.let_go(id, signal);
        }
    }
    fn is_answered(&self, thread: &Thread) -> bool {
        let injection = thread.call.as_ref().and_then(|call| call.injection);
        injection.is_some_and(|index| self.config.injections[index].answer.is_some())
    }
    fn let_go(&mut self, id: i32, signal: i32) {
        let is_shown = self.config.statuses & status::DETACHED != 0;
        let Some(thread) = self.threads.get_mut(&id) else {
            return;
        };
        if let Some(held) = thread.call.as_mut().and_then(|call| call.held.take()).filter(|_| is_shown) {
            self.show.text.extend(held);
            self.put(id);
        }
        let _ = tracer::detach(id, signal);
        if self.config.quiet & quiet::ATTACH == 0 {
            say(format_args!("Process {id} detached"));
        }
        if self.output(id).open == Some(id) {
            self.show.put(" <detached ...>\n");
            self.put(id);
        }
        if let Some(thread) = self.threads.remove(&id) {
            self.close(thread.own);
        }
        if self.config.daemon != 0 && self.end.signal.is_none() && self.started == Some(id) {
            // It is no child of strace, which never hears of its end. Its ID may stand for another process then.
            self.started = None;
        }
    }

    fn go_on_delayed(&mut self) {
        let now = Instant::now();
        if self.is_leaving {
            let is_due = |thread: &Thread| thread.waits.is_some_and(|(when, _)| when <= now);
            let due: Vec<i32> = self.threads.iter().filter(|(_, thread)| is_due(thread)).map(|(&id, _)| id).collect();
            for id in due {
                if let Some((_, signal)) = self.threads.get_mut(&id).and_then(|thread| thread.waits.take()) {
                    self.leave_delayed(id, signal);
                }
            }
            return;
        }
        let until = self.until();
        for (&id, thread) in &mut self.threads {
            if let Some((_, signal)) = thread.waits.filter(|(when, _)| *when <= now) {
                thread.waits = None;
                let until = if thread.is_inside { Until::Call } else { until };
                // A thread that was killed meanwhile says so by itself.
                let _ = tracer::go(id, until, signal);
            }
        }
    }

    /// How far a thread goes that is in no call.
    fn until(&self) -> Until {
        // The filter stops it at each call that matters.
        if self.config.filter {
            Until::Event
        } else {
            Until::Call
        }
    }
    fn go(&self, id: i32, until: Until, signal: i32) {
        let _ = tracer::go(id, until, signal);
    }

    fn output(&mut self, id: i32) -> &mut Output {
        match self.threads.get_mut(&id).and_then(|thread| thread.own.as_mut()) {
            Some(own) => own,
            None => &mut self.shared,
        }
    }
    /// Send the text that is ready to the output of a thread.
    fn put(&mut self, id: i32) {
        let mut text = std::mem::take(&mut self.show.text);
        self.output(id).add(id, &text);
        text.clear();
        self.show.text = text;
    }

    // What happens to a thread.

    fn event(&mut self, id: i32, event: Event, times: Times) -> Result<(), Refusal> {
        if !self.threads.contains_key(&id) {
            match event {
                // The command that takes the output, or a thread that ended while it was attached.
                Event::Exited(_) | Event::Killed(..) => {
                    if self.started == Some(id) {
                        // The program that -b let go. Its ID may stand for another process from now on.
                        self.started = None;
                    }
                    return Ok(());
                }
                // It stops for the first time before its parent says that it is there.
                _ if self.config.children => {
                    self.early.insert(id);
                    self.new_child(id)?;
                }
                _ => return Ok(()),
            }
        }
        match event {
            Event::Exited(_) | Event::Killed(..) => {
                self.ended(id, event);
                return Ok(());
            }
            _ if self.is_leaving => {
                let signal = if let Event::Signal(signal) = event { signal } else { 0 };
                // The result of a call that was changed is still to be put in place. Any other goes on by itself.
                let is_changed = |thread: &Thread| thread.call.as_ref().is_some_and(|call| call.injection.is_some());
                if event == Event::Call && self.threads.get(&id).is_some_and(is_changed) {
                    self.call(id, times);
                    return Ok(());
                }
                if event == Event::Child {
                    // The child stops too, and would wait for strace to end.
                    self.meet_child(id)?;
                }
                self.let_go(id, signal);
                return Ok(());
            }
            Event::Call | Event::Filter => return Ok(self.call(id, times)),
            Event::Signal(signal) => {
                self.signal(id, signal);
                self.go(id, self.until(), signal);
            }
            Event::Child => {
                self.meet_child(id)?;
                self.go(id, Until::Call, 0);
            }
            Event::Program => {
                let is_start = self.threads.get(&id).is_some_and(|thread| thread.is_starting);
                self.program_changed(id);
                if self.config.leave_at_exec && !is_start {
                    self.let_go(id, 0);
                } else {
                    self.go(id, Until::Call, 0);
                }
            }
            Event::Stop(signal @ (SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU)) => {
                if self.is_signal_shown(id, signal) {
                    self.leader(id, true);
                    let name = signal_name(signal as u64).unwrap_or_default();
                    self.show.write(format_args!("--- stopped by {name} ---\n"));
                    self.put(id);
                }
                let _ = tracer::listen(id);
            }
            Event::Stop(_) => {
                let is_inside = self.threads.get(&id).is_some_and(|thread| thread.is_inside);
                self.go(id, if is_inside { Until::Call } else { self.until() }, 0);
                if self.started == Some(id) {
                    if let Some(program) = self.program.take() {
                        // If it is gone already, its end is the next event.
                        let _ = program.go();
                    }
                }
            }
        }
        Ok(())
    }

    /// A thread says that it has a child, which may have stopped, or even ended, before.
    fn meet_child(&mut self, parent: i32) -> Result<(), Refusal> {
        let Ok(child) = tracer::event_message(parent) else {
            return Ok(());
        };
        let child = child as i32;
        if self.early.remove(&child) || self.threads.contains_key(&child) {
            return Ok(());
        }
        self.new_child(child)
    }
    fn new_child(&mut self, id: i32) -> Result<(), Refusal> {
        self.add_thread(id)?;
        if self.config.quiet & quiet::ATTACH == 0 {
            say(format_args!("Process {id} attached"));
        }
        Ok(())
    }

    /// A thread runs a new program. If it was not the first of its process, it takes the ID of that one, and all others
    /// are gone.
    fn program_changed(&mut self, id: i32) {
        let old = tracer::event_message(id).map_or(id, |old| old as i32);
        let speaks = self.config.quiet & quiet::THREAD == 0 && !self.is_only_counted();
        if old != id {
            if let Some(call) = self.threads.get_mut(&id).and_then(|thread| thread.call.take()) {
                if !self.is_only_counted() {
                    self.never_ended(id, call);
                }
            }
            if let Some(mut thread) = self.threads.remove(&old) {
                let output = thread.own.as_mut().unwrap_or(&mut self.shared);
                if output.open == Some(old) {
                    output.add(old, format!(" <pid changed to {id} ...>\n").as_bytes());
                }
                if speaks {
                    self.leader(id, false);
                    self.show.write(format_args!("+++ superseded by execve in pid {old} +++\n"));
                    self.put(id);
                }
                if let Some(first) = self.threads.remove(&id) {
                    let own = std::mem::replace(&mut thread.own, first.own);
                    self.close(own);
                }
                self.threads.insert(id, thread);
            }
        }
        if let Some(thread) = self.threads.get_mut(&id) {
            thread.is_hidden = false;
            thread.is_starting = false;
        }
    }

    fn ended(&mut self, id: i32, event: Event) {
        let Some(call) = self.threads.get_mut(&id).map(|thread| thread.call.take()) else {
            return;
        };
        if let Some(call) = call.filter(|_| !self.is_only_counted()) {
            self.never_ended(id, call);
        }
        let is_hidden = self.threads.get(&id).is_some_and(|thread| thread.is_hidden && !thread.is_starting);
        if self.config.quiet & quiet::EXIT == 0 && !is_hidden && !self.is_only_counted() {
            self.leader(id, false);
            match event {
                Event::Exited(status) => self.show.write(format_args!("+++ exited with {status} +++\n")),
                Event::Killed(signal, has_core) => {
                    let name = signal_name(signal as u64).unwrap_or_default();
                    let core = if has_core { " (core dumped)" } else { "" };
                    self.show.write(format_args!("+++ killed by {name}{core} +++\n"));
                }
                _ => {}
            }
            self.put(id);
        }
        if let Some(thread) = self.threads.remove(&id) {
            self.close(thread.own);
        }
        self.show.forget_command(id);
        if self.started == Some(id) {
            // A later process may get the same ID.
            self.end.program.get_or_insert(event);
        }
    }
    /// End the line of a call from which the thread never comes back.
    fn never_ended(&mut self, id: i32, call: Call) {
        let signature = self.signature(&call);
        let count = signature.map_or(6, |signature| signature.args.len());
        if let Some(held) = call.held {
            if self.config.statuses & status::UNFINISHED == 0 {
                return self.forget_line(call.times);
            }
            self.show.text.extend(held);
        } else if self.output(id).open != Some(id) {
            self.leader(id, false);
            self.resumed(&call.name(signature));
        }
        if call.from < count {
            self.show.put(" <unfinished ...>");
        }
        self.show.put(")");
        self.align(id);
        self.show.put("= ?\n");
        self.show.text.extend(call.stack);
        self.put(id);
    }

    fn is_only_counted(&self) -> bool {
        self.config.summary.as_ref().is_some_and(|summary| summary.only)
    }

    fn is_signal_shown(&self, id: i32, signal: i32) -> bool {
        let is_hidden = self.threads.get(&id).is_some_and(|thread| thread.is_hidden);
        !is_hidden && !self.is_only_counted() && self.config.signals.has(signal as u32)
    }
    fn signal(&mut self, id: i32, signal: i32) {
        if !self.is_signal_shown(id, signal) {
            return;
        }
        self.show.turn_to(id);
        self.show.outcome = None;
        (self.show.short, self.show.follow) = (true, true);
        self.leader(id, true);
        self.show.put("--- ");
        let name = signal_name(signal as u64).unwrap_or_default();
        self.show.put(&name);
        if let Ok(info) = tracer::signal_info(id) {
            self.show.put(" ");
            signal_info(&mut self.show, Record(&info));
        }
        self.show.put(" ---\n");
        self.put(id);
    }

    // Calls.

    fn call(&mut self, id: i32, times: Times) {
        let Some(thread) = self.threads.get_mut(&id) else {
            return;
        };
        let is_left_out = thread.is_inside && thread.call.is_none();
        if is_left_out {
            // Its end is of no interest, and asking where it is would take time.
            thread.is_inside = false;
            return self.after_call(id, 0);
        }
        let now = (self.config.duration.is_some() || self.config.summary.is_some()).then(Instant::now);
        let Ok(place) = tracer::place(id) else {
            // It was killed, and says so by itself.
            return self.go(id, Until::Call, 0);
        };
        match place.point {
            Point::Start { number, arguments, .. } => {
                let signal = self.begin(id, &place, number, arguments, now, times);
                if self.is_leaving {
                    return self.let_go(id, signal);
                }
                let is_waiting = self.threads.get(&id).is_some_and(|thread| thread.waits.is_some());
                if !is_waiting {
                    self.go(id, Until::Call, signal);
                }
            }
            Point::End { result, failed } => {
                let call = self.threads.get_mut(&id).and_then(|thread| {
                    thread.is_inside = false;
                    thread.call.take()
                });
                if let Some(call) = call {
                    self.finish(id, &place, call, Outcome { result, failed }, now, times);
                }
                let signal = self.threads.get_mut(&id).map_or(0, |thread| {
                    let signal = std::mem::take(&mut thread.later);
                    if let Some(waits) = &mut thread.waits {
                        waits.1 = signal;
                    }
                    signal
                });
                self.after_call(id, signal);
            }
            Point::None => self.go(id, Until::Call, 0),
        }
    }
    fn is_limit_reached(&self) -> bool {
        self.config.limit.is_some_and(|limit| self.calls >= limit)
    }
    fn after_call(&mut self, id: i32, signal: i32) {
        let mut is_waiting = self.threads.get(&id).is_some_and(|thread| thread.waits.is_some());
        if self.is_leaving {
            if self.end.signal.is_some() {
                is_waiting = false;
            }
            if !is_waiting {
                self.let_go(id, signal);
            }
            return;
        }
        if self.is_limit_reached() {
            if self.config.quiet & quiet::ATTACH == 0 {
                say(format_args!("System call limit has been reached, detaching tracees"));
            }
            self.leave();
            if !is_waiting {
                self.let_go(id, signal);
            }
        } else if !is_waiting {
            self.go(id, self.until(), signal);
        }
    }

    fn signature(&self, call: &Call) -> Option<&'static Signature> {
        crate::names::signature(call.number).filter(|_| call.is_native)
    }

    /// A call begins. The result is the signal that the thread gets with it.
    fn begin(
        &mut self,
        id: i32,
        place: &Place,
        number: u64,
        arguments: [u64; 6],
        now: Option<Instant>,
        times: Times,
    ) -> i32 {
        let number = number as u32;
        let is_native = place.machine == MACHINE;
        let signature = crate::names::signature(number).filter(|_| is_native);
        let Some(thread) = self.threads.get_mut(&id) else {
            return 0;
        };
        thread.is_inside = true;
        thread.call = None;
        if thread.is_hidden {
            if signature.is_none_or(|signature| signature.name != "execve") {
                return 0;
            }
            thread.is_hidden = false;
        }
        if thread.machine != place.machine {
            thread.machine = place.machine;
            if self.config.quiet & quiet::PERSONALITY == 0 {
                let bits = if place.machine >> 31 != 0 { 64 } else { 32 };
                say(format_args!("[ Process PID={id} runs in {bits} bit mode. ]"));
            }
        }
        let is_starting = thread.is_starting;
        let previous = thread.previous.replace(number);
        let mut is_shown = self.config.traced.has(is_native, number);
        if is_shown && (self.config.descriptors.is_some() || !self.paths.is_empty()) {
            self.show.turn_to(id);
            is_shown = signature.is_some_and(|signature| self.concerns(id, signature, &arguments));
        }
        let connects = signature.is_some_and(|signature| signature.name == "connect");
        if !is_shown {
            if connects {
                self.forget_peer(id, &arguments);
            }
            return 0;
        }
        let mut injection = None;
        let Some(thread) = self.threads.get_mut(&id) else {
            return 0;
        };
        for (index, given) in self.config.injections.iter().enumerate() {
            // The call with which the program starts is not one of its own.
            if is_native && !is_starting && given.calls.has(true, number) {
                let count = thread.invocations.entry((index, number)).or_insert(0);
                *count += 1;
                if given.is_due(*count) {
                    injection = Some(index);
                }
            }
        }
        let mut call = Call {
            number,
            is_native,
            arguments,
            from: 0,
            held: None,
            start: now,
            system: times.system,
            injection,
            given: 0,
            kept: Vec::new(),
            is_delayed: false,
            // The arguments are shown as the program's call will find them.
            is_poked: injection.is_some_and(|index| poke(id, &self.config.injections[index].poke_enter, &arguments)),
            stack: Vec::new(),
            times: (self.last_line, None),
        };
        let leaves = |name: &str| matches!(name, "execve" | "execveat" | "exit" | "exit_group" | "rt_sigreturn");
        if let Some(stacks) = self.stacks.as_mut().filter(|_| !is_starting && signature.is_some_and(|it| leaves(it.name))) {
            stacks.show(id, Stop::Call, &mut call.stack);
        }
        if !self.is_only_counted() {
            let show = &mut self.show;
            show.turn_to(id);
            show.number = number;
            show.arguments = arguments;
            show.previous = previous;
            show.stack = place.stack;
            show.outcome = None;
            show.short = self.config.abbreviated.has(is_native, number);
            show.follow = self.config.followed.has(is_native, number);
            show.given = 0;
            show.kept.clear();
            self.leader_at(id, Some(place.instruction));
            call.times.1 = self.last_line;
            let show = &mut self.show;
            show.put(&call.name(signature));
            show.put("(");
            call.from = match signature {
                Some(signature) if !self.config.raw.has(is_native, number) => signature.begin(show),
                _ => {
                    let count = signature.map_or(6, |signature| signature.count);
                    for (index, &argument) in arguments[..count].iter().enumerate() {
                        show.put(if index == 0 { "" } else { ", " });
                        show.hex(argument);
                    }
                    usize::MAX
                }
            };
            call.given = show.given;
            call.kept = std::mem::take(&mut show.kept);
            if self.config.statuses == status::ALL {
                self.put(id);
            } else {
                call.held = Some(std::mem::take(&mut self.show.text));
            }
        }
        if connects {
            // Only now, because the line of the call has the peer that the socket had before it.
            self.forget_peer(id, &arguments);
        }
        if let Some(index) = injection {
            call.is_delayed = self.config.injections[index].delay_enter.is_some();
            let is_filtered = matches!(place.point, Point::Start { filtered: true, .. });
            return self.tamper_begin(id, index, call, is_filtered);
        }
        if let Some(thread) = self.threads.get_mut(&id) {
            thread.call = Some(call);
        }
        0
    }

    fn forget_peer(&mut self, id: i32, arguments: &[u64; 6]) {
        self.show.thread = id;
        self.show.forget_peer(arguments[0] as i32);
    }

    /// Change what an injection changes where a call begins.
    fn tamper_begin(&mut self, id: i32, index: usize, call: Call, is_filtered: bool) -> i32 {
        let injection = &self.config.injections[index];
        if injection.answer.is_some() {
            let instead = injection.instead.map_or(-1, i64::from);
            if let Err(error) = tracer::set_call(id, instead) {
                say(format_args!("Failed to change the call of process {id}: {}", bu_diag::file_error(&error)));
            }
        }
        let mut signal = injection.signal.unwrap_or(0);
        if let Some(thread) = self.threads.get_mut(&id) {
            thread.call = Some(call);
            if is_filtered {
                thread.later = std::mem::take(&mut signal);
            }
            if let Some(delay) = injection.delay_enter {
                thread.waits = Some((Instant::now() + Duration::from_nanos(delay), signal));
            }
        }
        signal
    }
    /// The same where it ends, with what the program gets.
    fn tamper_end(&mut self, id: i32, injection: &Injection, outcome: Outcome) -> Outcome {
        let outcome = match injection.answer {
            None => outcome,
            Some(answer) => {
                let result = match answer {
                    Answer::Error(error) => -i64::from(error),
                    Answer::Value(value) => value as i64,
                };
                if let Err(error) = tracer::set_result(id, result) {
                    say(format_args!("Failed to change a result of process {id}: {}", bu_diag::file_error(&error)));
                }
                Outcome { result, failed: (-4095..0).contains(&result) }
            }
        };
        if let (Some(delay), Some(thread)) = (injection.delay_exit, self.threads.get_mut(&id)) {
            thread.waits = Some((Instant::now() + Duration::from_nanos(delay), 0));
        }
        outcome
    }

    fn finish(
        &mut self,
        id: i32,
        place: &Place,
        mut call: Call,
        mut outcome: Outcome,
        now: Option<Instant>,
        times: Times,
    ) {
        if let Some(thread) = self.threads.get_mut(&id) {
            // strace itself goes on if its call to become the program failed.
            thread.is_hidden = thread.is_starting;
        }
        let injection = call.injection.map(|index| &self.config.injections[index]);
        if let Some(injection) = injection {
            call.is_poked |= poke(id, &injection.poke_exit, &call.arguments);
            outcome = self.tamper_end(id, injection, outcome);
            call.is_delayed |= injection.delay_exit.is_some();
        }
        if self.is_limit_reached() {
            // Another thread came first, and this one was only let finish its delay. It is let go of inside its call.
            if let Some(thread) = self.threads.get_mut(&id) {
                thread.call = Some(call);
            }
            return;
        }
        let signature = self.signature(&call);
        let wall = match (now, call.start) {
            (Some(now), Some(start)) => now.saturating_duration_since(start),
            _ => Duration::ZERO,
        };
        let wanted = if outcome.failed { status::FAILED } else { status::SUCCESSFUL };
        if self.config.statuses & wanted == 0 {
            return self.forget_line(call.times);
        }
        self.calls += 1;
        if let Some(summary) = &self.config.summary {
            let time = if summary.wall { wall.as_nanos() as u64 } else { times.system.saturating_sub(call.system) };
            self.counts.add(call.is_native, call.number, time, outcome.failed);
            if summary.only {
                return;
            }
        }
        let show = &mut self.show;
        show.turn_to(id);
        show.number = call.number;
        show.arguments = call.arguments;
        show.short = self.config.abbreviated.has(call.is_native, call.number);
        show.follow = self.config.followed.has(call.is_native, call.number);
        if let Some(held) = call.held.take() {
            show.text.extend(held);
        } else if self.output(id).open != Some(id) {
            self.leader_at(id, Some(place.instruction));
            self.resumed(&call.name(signature));
        }
        let show = &mut self.show;
        show.outcome = Some(outcome);
        show.given = call.given;
        show.kept = std::mem::take(&mut call.kept);
        if let Some(signature) = signature {
            signature.end(show, call.from);
        }
        show.put(")");
        self.align(id);
        self.result(signature, &call, outcome);
        let show = &mut self.show;
        match (injection.is_some_and(|injection| injection.answer.is_some()), call.is_poked) {
            (true, false) => show.put(" (INJECTED)"),
            (true, true) => show.put(" (INJECTED: args, retval)"),
            (false, true) => show.put(" (INJECTED: args)"),
            (false, false) => {}
        }
        if call.is_delayed {
            show.put(" (DELAYED)");
        }
        if let Some(precision) = self.config.duration {
            let nanoseconds = wall.subsec_nanos();
            show.write(format_args!(" <{}{}>", wall.as_secs(), Fraction(nanoseconds, precision)));
        }
        show.put("\n");
        self.dump(id, &call, outcome);
        if !call.stack.is_empty() {
            self.show.text.append(&mut call.stack);
        } else if let Some(stacks) = self.stacks.as_mut().filter(|_| call.is_native) {
            let is_new = !outcome.failed && signature.is_some_and(|signature| signature.name.starts_with("execve"));
            stacks.show(id, if is_new { Stop::Program } else { Stop::Call }, &mut self.show.text);
        }
        self.put(id);
    }

    /// The line of a call is not shown, so the time since the line before goes on.
    fn forget_line(&mut self, (before, own): (Option<Instant>, Option<Instant>)) {
        if own.is_some() && self.last_line == own {
            self.last_line = before;
        }
    }
    fn resumed(&mut self, name: &str) {
        self.show.write(format_args!("<... {name} resumed>"));
    }
    /// Go to the column of the results.
    fn align(&mut self, id: i32) {
        let before = match self.output(id) {
            output if output.open == Some(id) => output.column,
            _ => 0,
        };
        let width = self.config.column.saturating_sub(before + self.show.text.len()).max(1);
        self.show.write(format_args!("{:width$}", ""));
    }

    fn result(&mut self, signature: Option<&Signature>, call: &Call, outcome: Outcome) {
        let show = &mut self.show;
        show.put("= ");
        let result = outcome.result;
        if outcome.failed {
            let error = -result;
            match error {
                512 => show.put("? ERESTARTSYS (To be restarted if SA_RESTART is set)"),
                513 => show.put("? ERESTARTNOINTR (To be restarted)"),
                514 => show.put("? ERESTARTNOHAND (To be restarted if no handler)"),
                516 => show.put("? ERESTART_RESTARTBLOCK (Interrupted by signal)"),
                _ => match bu_calls::error_name(error as u64) {
                    Some(name) => show.write(format_args!("-1 {name} ({})", error_words(error as i32))),
                    None => match KERNEL_ERRORS.iter().find(|known| known.1 == error) {
                        Some((name, _)) => show.write(format_args!("-1 {name} (Unknown error {error})")),
                        None => show.write(format_args!("-1 (errno {error})")),
                    },
                },
            }
        } else {
            let returns = signature.map_or(Returns::Number, |signature| signature.returns);
            match returns {
                _ if show.hex_result || self.config.raw.has(call.is_native, call.number) => show.hex(result as u64),
                Returns::Address => show.hex(result as u64),
                Returns::Permissions => show.octal(result as u32),
                Returns::Descriptor => show.fd(result as i32),
                Returns::Process => show.pid(result as i32),
                Returns::Thread => show.task(Task::Thread, result as i32),
                Returns::ProcessGroup => show.task(Task::Group, result as i32),
                Returns::Session => show.task(Task::Session, result as i32),
                Returns::Number if show.is_descriptor => show.fd(result as i32),
                Returns::Number => match show.result_task {
                    Some(kind) => show.task(kind, result as i32),
                    None => show.signed(result),
                },
            }
        }
        let note = std::mem::take(&mut show.note);
        show.text.extend(note);
    }

    /// Whether a call has to do with the files of -P or the descriptors of --trace-fds.
    fn concerns(&mut self, id: i32, signature: &Signature, arguments: &[u64; 6]) -> bool {
        for (index, arg) in signature.args.iter().enumerate() {
            let is_wanted = match arg {
                Arg::Fd | Arg::Dir => self.is_wanted(id, arguments[index] as i32),
                Arg::Path if self.paths.is_empty() => false,
                Arg::Path => {
                    let path = self.show.get_string(arguments[index], 4096);
                    path.is_some_and(|(path, _)| self.paths.contains(&path))
                }
                _ => false,
            };
            if is_wanted {
                return true;
            }
        }
        match signature.name {
            "perf_event_open" => self.is_wanted(id, arguments[3] as i32),
            name @ ("io_uring_enter" | "io_uring_register") => {
                !ring::is_index(name, arguments) && self.is_wanted(id, arguments[0] as i32)
            }
            "mmap" => arguments[3] & 0x20 == 0 && self.is_wanted(id, arguments[4] as i32),
            "poll" | "ppoll" => (0..arguments[1].min(1 << 20)).any(|index| {
                let fd = self.show.get_u32(arguments[0].wrapping_add(index * 8));
                fd.is_some_and(|fd| self.is_wanted(id, fd as i32))
            }),
            "select" | "pselect6" => {
                let sets = [arguments[1], arguments[2], arguments[3]];
                (0..arguments[0].min(1 << 20)).any(|fd| {
                    let has = |show: &mut Show<'_>, set: u64| {
                        set != 0 && show.get_u64(set.wrapping_add(fd / 64 * 8)).is_some_and(|word| word >> (fd % 64) & 1 != 0)
                    };
                    sets.into_iter().any(|set| has(&mut self.show, set)) && self.is_wanted(id, fd as i32)
                })
            }
            _ => false,
        }
    }
    fn is_wanted(&self, id: i32, fd: i32) -> bool {
        if fd < 0 {
            return false;
        }
        if self.config.descriptors.as_ref().is_some_and(|wanted| wanted.has(fd as u32)) {
            return true;
        }
        !self.paths.is_empty()
            && std::fs::read_link(format!("/proc/{id}/fd/{fd}"))
                .is_ok_and(|path| self.paths.iter().any(|wanted| path.as_os_str().as_bytes() == wanted))
    }

    /// All data that was read from or written to the descriptors of -e read= and -e write=.
    fn dump(&mut self, id: i32, call: &Call, outcome: Outcome) {
        if outcome.failed || outcome.result <= 0 || self.config.read.is_empty() && self.config.write.is_empty() {
            return;
        }
        let name = self.signature(call).map_or("", |signature| signature.name);
        let done = outcome.result as u64;
        let [fd, address, count, ..] = call.arguments;
        let is_read = matches!(
            name,
            "read" | "pread64" | "recvfrom" | "readv" | "preadv" | "preadv2" | "recvmsg" | "recvmmsg"
        );
        let wanted = if is_read { &self.config.read } else { &self.config.write };
        if !wanted.has(fd as u32) {
            return;
        }
        match name {
            // With MSG_TRUNC, recvfrom(2) returns more than there is room for.
            "read" | "pread64" | "recvfrom" | "write" | "pwrite64" | "sendto" => {
                self.dump_memory(id, address, done.min(count));
            }
            "readv" | "preadv" | "preadv2" | "writev" | "pwritev" | "pwritev2" | "vmsplice" => {
                self.dump_pieces(id, address, count, done);
            }
            "recvmsg" | "sendmsg" => {
                if let Some(header) = self.show.get::<32>(address) {
                    let header = Record(&header);
                    self.dump_pieces(id, header.u64(16), header.u64(24), done);
                }
            }
            "recvmmsg" | "sendmmsg" => {
                for index in 0..done.min(1024) {
                    let Some(message) = self.show.get::<64>(address.wrapping_add(index * 64)) else {
                        return;
                    };
                    let message = Record(&message);
                    let count = message.u64(24);
                    self.show.write(format_args!(" = {count} buffers in vector {index}\n"));
                    self.dump_pieces(id, message.u64(16), count, u64::from(message.u32(56)));
                }
            }
            _ => {}
        }
    }
    fn dump_pieces(&mut self, id: i32, address: u64, count: u64, mut left: u64) {
        for index in 0..count.min(1024) {
            let Some(piece) = self.show.get::<16>(address.wrapping_add(index * 16)) else {
                return;
            };
            let piece = Record(&piece);
            let length = piece.u64(8).min(left);
            if left == 0 {
                return;
            }
            if length == 0 {
                continue;
            }
            left -= length;
            self.show.write(format_args!(" * {length} bytes in buffer {index}\n"));
            self.dump_memory(id, piece.u64(0), length);
        }
    }
    fn dump_memory(&mut self, id: i32, address: u64, length: u64) {
        let mut bytes = [0; 16];
        for at in (0..length).step_by(16) {
            let count = (length - at).min(16) as usize;
            if self.show.read(address.wrapping_add(at), &mut bytes[..count]) < count {
                return;
            }
            if self.show.text.len() > 1 << 20 {
                // The data may be larger than what fits in memory once more.
                self.put(id);
            }
            let show = &mut self.show;
            show.write(format_args!(" | {at:05x} "));
            for index in 0..16 {
                if index == 8 {
                    show.put(" ");
                }
                match bytes[..count].get(index) {
                    Some(byte) => show.write(format_args!(" {byte:02x}")),
                    None => show.put("   "),
                }
            }
            show.put("  ");
            for index in 0..16 {
                let byte = bytes[..count].get(index).copied().unwrap_or(b' ');
                show.text.push(if matches!(byte, b' '..=b'~') { byte } else { b'.' });
            }
            show.put(" |\n");
        }
    }

    // The start of a line.

    /// What stands before a line about a thread. Where it is in its program is known while it is stopped.
    fn leader(&mut self, id: i32, is_stopped: bool) {
        let place = (is_stopped && self.config.instruction).then(|| tracer::place(id).ok()).flatten();
        self.leader_at(id, place.map(|place| place.instruction));
    }
    fn leader_at(&mut self, id: i32, instruction: Option<u64>) {
        let config = self.config;
        let is_file = config.output.is_some();
        let has_others = self.threads.len() > 1;
        let show = &mut self.show;
        if config.separate {
            // The name of the file says it.
        } else if config.show_pid || is_file && self.is_group {
            if config.pids & crate::options::decode::COMMAND != 0 {
                // The kernel tells strace of its threads by the numbers of its own namespace.
                show.write(format_args!("{id}"));
                show.command(id);
                show.put(" ");
            } else {
                show.write(format_args!("{id:<5} "));
            }
        } else if has_others {
            show.write(format_args!("[pid {id:5}"));
            show.command(id);
            show.put("] ");
        }
        if let Some((is_unix, precision)) = config.clock {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            if is_unix {
                show.write(format_args!("{}", now.as_secs()));
            } else if let Ok(time) = bu_time::Timestamp::new(now.as_secs() as i64, 0) {
                show.put(&local_zone().format(time, "%H:%M:%S").unwrap_or_default());
            }
            show.write(format_args!("{} ", Fraction(now.subsec_nanos(), precision)));
        }
        if let Some(precision) = config.relative {
            let now = Instant::now();
            let since = self.last_line.replace(now).map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
            let part = Fraction(since.subsec_nanos(), precision);
            let seconds = since.as_secs();
            if config.clock.is_some() {
                show.write(format_args!("(+{seconds:6}{part}) "));
            } else {
                show.write(format_args!("{seconds:6}{part} "));
            }
        }
        if config.numbered {
            match self.threads.get(&id).and_then(|thread| thread.previous) {
                Some(number) => show.write(format_args!("[{number:4}] ")),
                None => show.put("[????] "),
            }
        }
        if config.instruction {
            match instruction {
                Some(instruction) => show.write(format_args!("[{instruction:016x}] ")),
                None => show.put("[????????????????] "),
            }
        }
    }
}

impl Call {
    fn name(&self, signature: Option<&Signature>) -> std::borrow::Cow<'static, str> {
        match signature {
            Some(signature) => signature.name.into(),
            None => call_name(self.is_native, self.number),
        }
    }
}

/// The name of a call, or its number where it has none.
pub fn call_name(is_native: bool, number: u32) -> std::borrow::Cow<'static, str> {
    let name = if is_native { crate::names::name(number) } else { bu_calls::old_name(number) };
    name.map_or_else(|| format!("syscall_{number:#x}").into(), Into::into)
}

/// The digits after the point of a second, with the point, or nothing for whole seconds.
struct Fraction(u32, usize);
impl std::fmt::Display for Fraction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(nanoseconds, precision) = *self;
        match precision {
            0 => Ok(()),
            _ => write!(f, ".{:0precision$}", nanoseconds / 10u32.pow(9 - precision as u32)),
        }
    }
}

/// Write what an injection says where the arguments point to, and tell whether any of it went in.
fn poke(id: i32, changes: &[(usize, Vec<u8>)], arguments: &[u64; 6]) -> bool {
    let written = changes.iter().filter(|(argument, bytes)| tracer::write_memory(id, arguments[*argument], bytes).is_ok());
    written.count() > 0
}

/// The call that a thread waits in.
fn blocked_call(id: i32) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{id}/syscall")).ok()?;
    text.split_whitespace().next()?.parse().ok()
}
