//! Programs that run beside the editor, and the channels to them and to sockets: Vim's
//! reference manual, channel.txt.
//!
//! There are no threads. Whenever nobody types, or a script sleeps or waits for an answer, the
//! editor has a turn: it reads what came, writes what waits, and calls the functions that want
//! to know, each apart from the command that runs then.
mod calls;
mod channel;
mod options;
mod prompts;
mod run;
#[cfg(test)]
mod tests;

pub(crate) use channel::{Channel, Which};
pub(crate) use options::{For, Screen, Wanted};
pub(crate) use run::{signal_of, words_of};

use super::{locks::Lock, value::Value, Editor, Input, Result};
use channel::{text_of, Mode, PARTS};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::process::ExitStatusExt},
    process::{Child, ExitStatus},
    rc::Rc,
    time::{Duration, Instant},
};
use Value::{Number, Text};

/// How long calls of functions go on before a key has its turn.
const TURN: Duration = Duration::from_millis(50);
/// What a channel at another machine asks for and does not get.
const FROM_AFAR: &str = "A command from another machine was refused:";
/// How often it is looked whether a program ended, or whether something came where that cannot
/// be waited for.
const LOOK: Duration = Duration::from_millis(10);
/// So many lines go into a buffer at once.
const MOST_LINES: usize = 10_000;
const SELDOM: Duration = Duration::from_millis(100);

/// A program that was started.
#[derive(Debug)]
pub(crate) struct Job {
    pub pid: i64,
    pub command: Vec<Vec<u8>>,
    child: RefCell<Option<Child>>,
    /// The end of it, once it has one, and the signal that ended it.
    pub ended: Cell<Option<(i64, i32)>>,
    /// It could not run at all.
    pub failed: bool,
    pub channel: RefCell<Option<Rc<Channel>>>,
    pub exit: RefCell<Option<Value>>,
    /// The way to stop it when the editor ends.
    pub stop: RefCell<Vec<u8>>,
    /// The terminal that it has for its input and for its output.
    pub tty: Vec<u8>,
    /// Whether its end was told.
    told: Cell<bool>,
    /// The other end of a terminal that has no program, until that is told to end.
    slave: RefCell<Option<File>>,
}
impl Job {
    /// What string() says of it.
    pub(crate) fn text(&self) -> Vec<u8> {
        format!("process {} {}", self.pid, self.status()).into_bytes()
    }
    /// Look whether it ended.
    pub(crate) fn look(&self) {
        let mut child = self.child.borrow_mut();
        if let Some(Ok(Some(status))) = child.as_mut().map(Child::try_wait) {
            *child = None;
            self.ended.set(Some(end_of(status)));
        }
    }
    pub(crate) fn status(&self) -> &'static str {
        self.look();
        match self.ended.get() {
            _ if self.failed => "fail",
            None => "run",
            Some(_) => "dead",
        }
    }
    /// Send it, and what it started, a signal.
    pub(crate) fn signal(&self, signal: i32) -> bool {
        self.look();
        if self.slave.borrow_mut().take().is_some() {
            self.ended.set(Some((0, 0)));
            return true;
        }
        if self.ended.get().is_some() || self.pid <= 0 {
            return false;
        }
        let pid = self.pid as i32;
        let group = bu_sys::process::kill(-pid, signal).is_ok();
        group || bu_sys::process::kill(pid, signal).is_ok()
    }
}
/// The number a program ended with, or -1, and the signal that ended it.
fn end_of(status: ExitStatus) -> (i64, i32) {
    match status.signal() {
        Some(signal) => (-1, signal),
        None => (status.code().unwrap_or(-1).into(), 0),
    }
}

#[derive(Default)]
pub(crate) struct Jobs {
    list: Vec<Rc<Job>>,
    channels: Vec<Rc<Channel>>,
    /// Those that nobody knows any more, but which still have an end.
    left: Vec<Child>,
    /// How many channels there were.
    last: i64,
    /// Functions run for one of them, and for no other one meanwhile.
    runs: bool,
    /// There was more to do than fits into one turn.
    more: bool,
    log: Option<(File, Instant)>,
    /// What the texts ask for whose last line is typed for a program, by their numbers.
    prompts: BTreeMap<usize, prompts::Prompt>,
    /// Where the last error came from, which is said once for all that come from there.
    reported: Option<(Vec<u8>, usize)>,
}

impl Editor {
    /// Whether programs or sockets can have something to say.
    pub fn has_jobs(&self) -> bool {
        let runs = |job: &Rc<Job>| !job.told.get();
        let open = |channel: &Rc<Channel>| !channel.state.borrow().done;
        let Jobs {
            list,
            channels,
            left,
            ..
        } = &self.jobs;
        list.iter().any(runs) || channels.iter().any(open) || !left.is_empty()
    }
    /// How long it is until the next turn is due, if there is something to have a turn for.
    pub fn next_job(&self) -> Option<Duration> {
        if !self.has_jobs() || self.jobs.runs {
            return None;
        }
        if self.jobs.more {
            return Some(Duration::ZERO);
        }
        // One that says nothing any more ends any moment.
        let ends = |job: &Rc<Job>| {
            let channel = job.channel.borrow();
            job.ended.get().is_none()
                && channel.as_ref().is_none_or(|channel| {
                    channel.status() != "open" || channel.state.borrow().is_silent()
                })
        };
        Some(match self.jobs.list.iter().any(ends) {
            true => LOOK,
            false => SELDOM,
        })
    }
    /// Wait until something comes from a program or a socket, from the keys, or until the time
    /// is over. Returns whether it is one of the programs.
    pub fn wait_for_jobs(
        &self,
        limit: Duration,
        keys: Option<std::os::fd::BorrowedFd<'_>>,
    ) -> bool {
        let (mut reads, mut writes) = (Vec::new(), Vec::new());
        for channel in &self.jobs.channels {
            channel.files(&mut reads, &mut writes);
        }
        let limit = limit.min(match writes.is_empty() {
            true => self.next_job().unwrap_or(LOOK),
            false => LOOK,
        });
        let all: Vec<_> = keys
            .into_iter()
            .chain(reads.iter().map(|file| file.as_fd()))
            .collect();
        if all.is_empty() {
            std::thread::sleep(limit);
            return true;
        }
        let limit = limit.as_nanos().div_ceil(1_000_000) as i32;
        match bu_sys::terminal::poll_inputs(&all, limit) {
            Ok(ready) => !(keys.is_some() && ready[0]),
            Err(_) => true,
        }
    }
    /// Read and write what goes at once, without a word to anyone.
    pub(crate) fn pump_jobs(&mut self) -> bool {
        let mut block = vec![0; 1 << 16];
        let mut changed = false;
        for channel in &self.jobs.channels {
            changed |= channel.turn(&mut block);
        }
        changed
    }
    /// Read what came. Returns whether there is something to have a turn for.
    pub fn has_job_news(&mut self) -> bool {
        self.feed_jobs();
        let came = self.pump_jobs();
        let over = |channel: &Rc<Channel>| {
            let state = channel.state.borrow();
            !state.done && !state.lives()
        };
        let ended = |job: &Rc<Job>| {
            job.look();
            job.ended.get().is_some() && !job.told.get()
        };
        came || self.jobs.more
            || self.jobs.channels.iter().any(over)
            || self.jobs.list.iter().any(ended)
    }
    /// Have a turn. Returns whether functions or commands ran, or a buffer changed.
    pub fn run_jobs(&mut self, out: &mut dyn Write) -> bool {
        if !self.has_jobs() || self.jobs.runs {
            return false;
        }
        // Before all is read, so that a channel is over before its program is.
        self.jobs.list.iter().for_each(|job| job.look());
        self.feed_jobs();
        self.pump_jobs();
        self.jobs.runs = true;
        self.jobs.more = false;
        let mut ran = false;
        let channels = self.jobs.channels.clone();
        // One that never ends leaves some of the turn for the others, and for its errors.
        let time = TURN / (2 * channels.len().max(1) as u32);
        for channel in channels {
            for (which, _) in PARTS {
                ran |= self.serve(&channel, which, Instant::now() + time, out);
            }
            ran |= self.finish(&channel, out);
        }
        for job in self.jobs.list.clone() {
            let Some((status, _)) = job.ended.get().filter(|_| !job.told.replace(true)) else {
                // It is not over yet, or was told already.
                job.told.set(job.ended.get().is_some());
                continue;
            };
            let callback = job.exit.borrow().clone();
            if let Some(callback) = callback {
                ran = true;
                self.call_back(&callback, vec![Value::Job(Some(job)), Number(status)], out);
            }
        }
        ran |= self.end_terminals(out);
        self.jobs.runs = false;
        self.forget_jobs();
        ran
    }
    /// Let go of the programs and the channels that nobody knows, and that have nobody to tell.
    fn forget_jobs(&mut self) {
        let Jobs {
            list,
            channels,
            left,
            ..
        } = &mut self.jobs;
        left.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        list.retain(|job| {
            let alone = Rc::strong_count(job) == 1 && !job.failed;
            let waits = job.exit.borrow().is_some() && !job.told.get();
            let channel = job.channel.borrow();
            let useful = channel.as_ref().is_some_and(|channel| {
                let state = channel.state.borrow();
                Rc::strong_count(channel) > 2
                    || !state.done && (state.has_callbacks() || state.feeds())
            });
            let keep = !alone || waits || useful;
            if !keep {
                left.extend(job.child.borrow_mut().take());
            }
            keep
        });
        channels.retain(|channel| {
            let state = channel.state.borrow();
            Rc::strong_count(channel) > 1 || !state.done && (state.has_callbacks() || state.feeds())
        });
    }
    /// Call a function for a program, apart from all that runs now.
    fn call_back(&mut self, callback: &Value, given: Vec<Value>, out: &mut dyn Write) {
        let run = |editor: &mut Self| {
            editor.reported = editor.jobs.reported.take();
            if let Err(error) = editor.call_value(callback, given, out) {
                let _ = editor.report(error, out);
            }
            editor.jobs.reported = editor.reported.take();
        };
        self.unlocked_do(|editor| editor.apart_from_all(run))
    }
    /// Handle the messages of one part.
    fn serve(
        &mut self,
        channel: &Rc<Channel>,
        which: Which,
        end: Instant,
        out: &mut dyn Write,
    ) -> bool {
        let mut ran = false;
        loop {
            let mut guard = channel.state.borrow_mut();
            let state = &mut *guard;
            let usual = state.callback.clone();
            let keeps = state.keeps || state.close.is_some();
            let part = &mut state.parts[which as usize];
            if !part.used || which == Which::In || !part.has_more() {
                return ran;
            }
            if Instant::now() >= end || self.done() {
                self.jobs.more = true;
                return ran;
            }
            let callback = part.callback.clone().or(usual);
            if let Some(file) = part.screen {
                let data = part.all();
                drop(guard);
                self.feed_terminal(file, &data, out);
                if let Some(callback) = callback {
                    let known = Value::Channel(Some(channel.clone()));
                    self.call_back(&callback, vec![known, text_of(&data)], out);
                }
                ran = true;
                continue;
            }
            let buffer = part.buffer;
            let known = Value::Channel(Some(channel.clone()));
            if !part.mode.has_values() {
                if callback.is_none() && buffer.is_none() {
                    match keeps {
                        true => part.spills = !part.has_room(),
                        false => part.drop_all(),
                    }
                    return ran;
                }
                if let Some(buffer) = buffer.filter(|_| callback.is_none()) {
                    // All lines at once, where nobody looks at each of them.
                    let mut lines = Vec::new();
                    while let Some(line) =
                        (lines.len() < MOST_LINES).then(|| part.message()).flatten()
                    {
                        lines.push(line);
                    }
                    let raw = part.mode == Mode::Raw;
                    let more = part.has_more() && lines.len() >= MOST_LINES;
                    drop(guard);
                    if lines.is_empty() {
                        return ran;
                    }
                    self.jobs.more |= more;
                    self.lay(channel, which, buffer, lines, raw, out);
                    ran = true;
                    continue;
                }
                let Some(message) = part.message() else {
                    return ran;
                };
                let raw = part.mode == Mode::Raw;
                drop(guard);
                if let Some(buffer) = buffer {
                    self.lay(channel, which, buffer, vec![message.clone()], raw, out);
                }
                if let Some(callback) = callback {
                    self.call_back(&callback, vec![known, text_of(&message)], out);
                }
                ran = true;
                continue;
            }
            let next = match callback.is_some() {
                true => part.value(),
                false => part.unseen(),
            };
            let (value, size) = match next {
                Ok(Some(next)) => next,
                Ok(None) => {
                    if !keeps && callback.is_none() {
                        part.forget_values();
                    }
                    return ran;
                }
                Err(error) => {
                    drop(guard);
                    self.unlocked_do(|editor| {
                        editor.apart_from_all(|editor| {
                            let error = editor.named(error);
                            let _ = editor.report(error, out);
                        })
                    });
                    return true;
                }
            };
            let lsp = part.mode == Mode::Lsp;
            let (id, content) = match split(&value, lsp) {
                Some(parts) => parts,
                None if commands(&value) => {
                    drop(guard);
                    self.obey(channel, which, &value, out);
                    ran = true;
                    continue;
                }
                None => continue,
            };
            let asked = part
                .asked
                .iter()
                .position(|(asked, _)| *asked == id && id > 0);
            if let Some(at) = asked {
                let (_, once) = part.asked.remove(at);
                drop(guard);
                self.call_back(&once, vec![known, content], out);
                ran = true;
                continue;
            }
            if callback.is_none() && buffer.is_none() {
                if keeps {
                    part.hold(value, size, true);
                }
                continue;
            }
            if id > 0 && !lsp {
                continue;
            }
            let mode = part.mode;
            drop(guard);
            if let Some(buffer) = buffer {
                let text = crate::json::encoded(&content, mode == Mode::Js);
                self.lay(
                    channel,
                    which,
                    buffer,
                    vec![text.unwrap_or_default()],
                    false,
                    out,
                );
            }
            if let Some(callback) = callback {
                self.call_back(&callback, vec![known, content], out);
            }
            ran = true;
        }
    }
    /// The last word about a channel, once nothing comes any more.
    fn finish(&mut self, channel: &Rc<Channel>, out: &mut dyn Write) -> bool {
        let close = {
            let mut state = channel.state.borrow_mut();
            if state.done || state.lives() {
                return false;
            }
            let keeps = state.keeps || state.close.is_some();
            let waits = |part: &channel::Part| part.has_more() && !keeps;
            if state.parts.iter().any(waits) {
                return false;
            }
            // Nobody reads any more: what is written now is lost.
            state.close();
            state.done = true;
            state.close.take()
        };
        let ran = close.is_some();
        if let Some(close) = close {
            self.call_back(&close, vec![Value::Channel(Some(channel.clone()))], out);
        }
        let mut state = channel.state.borrow_mut();
        if !state.keeps {
            state.parts.iter_mut().for_each(channel::Part::drop_all);
        }
        let released = state.release();
        drop(state);
        drop(released);
        ran
    }
    /// Do what a message asks the editor to do: channel.txt, channel-commands.
    fn obey(&mut self, channel: &Rc<Channel>, which: Which, value: &Value, out: &mut dyn Write) {
        let Value::List(list) = value else { return };
        let items = list.items.borrow().clone();
        let Some(name) = items.first().and_then(|name| name.text().ok()) else {
            return;
        };
        let afar = channel.state.borrow().afar;
        if afar {
            self.log_job(&[FROM_AFAR.as_bytes(), b" ", &name].concat());
        }
        let answer = self.unlocked_do(|editor| {
            editor.apart_from_all(|editor| {
                let result = match afar {
                    true => Err(editor.blame(&name, FROM_AFAR)),
                    false => editor.do_command(&name, &items, out),
                };
                result.unwrap_or_else(|error| {
                    let _ = editor.report(error, out);
                    None
                })
            })
        });
        let at = if name == b"call" { 3 } else { 2 };
        let id = items
            .get(at)
            .filter(|_| matches!(&name[..], b"expr" | b"call"));
        let Some(Number(id)) = id else { return };
        let answer = answer.unwrap_or_else(|| Text(b"ERROR".to_vec()));
        let mut state = channel.state.borrow_mut();
        let to = state.input();
        let js = state.part(which).mode == Mode::Js;
        let pair: Value = vec![Number(*id), answer].into();
        let data = crate::json::encoded(&pair, js);
        let data = data.or_else(|_| {
            let pair: Value = vec![Number(*id), Text(b"ERROR".to_vec())].into();
            crate::json::encoded(&pair, js)
        });
        if let Ok(mut data) = data {
            data.push(b'\n');
            state.part(to).send(&data);
        }
    }

    /// Returns what an expression or a function has for an answer.
    fn do_command(
        &mut self,
        name: &[u8],
        items: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let first = items.get(1).map_or(Ok(Vec::new()), Value::text)?;
        match name {
            b"redraw" => self.redrawn = true,
            b"ex" => self.run_told(&first, out)?,
            b"normal" => self.run_told(&[b"normal ", &first[..]].concat(), out)?,
            b"expr" => return Ok(Some(self.evaluate(&first, false, out)?.0)),
            b"call" => {
                if let Some(Value::List(given)) = items.get(2) {
                    let given = given.items.borrow().clone();
                    return self.call_value(&Text(first), given, out).map(Some);
                }
            }
            _ => {}
        }
        Ok(None)
    }
    fn run_told(&mut self, text: &[u8], out: &mut dyn Write) -> Result<()> {
        self.execute_text(text, &mut Input::typed(&mut io::empty()), out)
    }
    /// Sleep, while programs go on, but no longer than until one of them says something.
    pub(crate) fn rest_with_jobs(&mut self, time: Duration, out: &mut dyn Write) {
        self.run_jobs(out);
        if !self.jobs.more {
            self.wait_for_jobs(time.min(SELDOM), None);
        }
        self.run_jobs(out);
    }
    /// Whether functions can run for programs now: a command that sleeps with a lock or in the
    /// sandbox would hold them too.
    pub(crate) fn may_run_jobs(&self) -> bool {
        self.sandboxes == 0 && self.lock == Lock::Free && self.has_jobs() && !self.jobs.runs
    }
    /// The editor ends: stop what is to be stopped.
    pub fn end_jobs(&mut self) {
        for file in self.terminals.keys().copied().collect::<Vec<_>>() {
            self.drop_terminal(file);
        }
        for job in &self.jobs.list {
            let way = job.stop.borrow().clone();
            if !way.is_empty() {
                if let Some(signal) = run::signal_of(&way) {
                    job.signal(signal);
                }
            }
        }
        for channel in &self.jobs.channels {
            channel.turn(&mut [0; 4096]);
        }
        self.jobs = Jobs::default();
    }
    fn log_job(&mut self, text: &[u8]) {
        if let Some((file, start)) = &mut self.jobs.log {
            let time = format!("{:>10.6} : ", start.elapsed().as_secs_f64());
            let _ = file.write_all(&[time.as_bytes(), text, b"\n"].concat());
        }
    }
}

/// What a message is about, and what it says: a pair of an ID and a value, or what the Language
/// Server Protocol has.
fn split(value: &Value, lsp: bool) -> Option<(i64, Value)> {
    match value {
        Value::Dict(dict) if lsp => {
            let items = dict.items.borrow();
            // One with a method asks for something: its ID is one of the server.
            let id = match items.get(&b"id"[..]) {
                Some(Number(id)) if !items.contains_key(&b"method"[..]) => *id,
                _ => 0,
            };
            Some((id, value.clone()))
        }
        Value::List(list) if !lsp => match &list.items.borrow()[..] {
            [Number(id), content, ..] => Some((*id, content.clone())),
            _ => None,
        },
        _ => None,
    }
}
/// Whether a message is a command for the editor.
fn commands(value: &Value) -> bool {
    match value {
        Value::List(list) => matches!(list.items.borrow().first(), Some(Text(_))),
        _ => false,
    }
}
