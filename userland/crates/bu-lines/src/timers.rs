//! Functions that are called some time later, and those that change the command line while it is
//! typed: Vim's reference manual, timers and cmdline-functions.
use super::{editing::dictionary, locks::Lock, texts::number_at, value::Value, Editor, Result};
use std::{
    io::Write,
    time::{Duration, Instant},
};
use Value::{Number, Text};

/// Local bound for how many can wait.
const MOST: usize = 1000;
const NOT_ABOVE: &str = "Positive number required for argument";
const NO_CALLEE: &str = "E921: Invalid callback argument";
const TOO_MANY: &str = "Too many timers";
/// Vim's reference manual, timer_start(): so many errors one after the other end a timer.
const ERRORS: u32 = 3;

pub(crate) struct Timer {
    id: i64,
    callback: Value,
    every: Duration,
    next: Instant,
    /// How often it is still called, or below 0 without an end.
    left: i64,
    /// What was left of its time when it was stopped for a while.
    paused: Option<Duration>,
    errors: u32,
}

#[derive(Default)]
pub(crate) struct Timers {
    list: Vec<Timer>,
    last: i64,
    /// One of them runs, and no other one does meanwhile.
    runs: bool,
}

impl Editor {
    /// How long it is until the next one is called, if there is one.
    pub fn next_timer(&self) -> Option<Duration> {
        let waits = self
            .timers
            .list
            .iter()
            .filter(|timer| timer.paused.is_none());
        let next = waits
            .map(|timer| timer.next)
            .min()
            .map(|next| next.saturating_duration_since(Instant::now()));
        next.into_iter()
            .chain(self.next_popup())
            .min()
            .filter(|_| !self.timers.runs)
    }
    /// Call those whose time has come. Returns whether there were some.
    pub fn run_timers(&mut self, out: &mut dyn Write) -> bool {
        if self.next_timer().is_none_or(|time| !time.is_zero()) {
            return false;
        }
        self.end_popups(out);
        let now = Instant::now();
        let due = |timer: &&Timer| timer.paused.is_none() && timer.next <= now;
        // Measured: the newest is the first.
        let list = self.timers.list.iter().rev().filter(due);
        let list: Vec<_> = list.map(|timer| timer.id).collect();
        self.timers.runs = true;
        for id in list {
            let Some(at) = self.timers.list.iter().position(|timer| timer.id == id) else {
                continue;
            };
            let callback = self.timers.list[at].callback.clone();
            let result = self.unlocked_do(|editor| {
                editor.apart_from_all(|editor| {
                    let result = editor
                        .call_value(&callback, vec![Number(id)], out)
                        .map(drop);
                    let fails = result.is_err();
                    if let Err(error) = result {
                        let _ = editor.report(error, out);
                    }
                    fails
                })
            });
            let Some(at) = self.timers.list.iter().position(|timer| timer.id == id) else {
                continue;
            };
            let timer = &mut self.timers.list[at];
            timer.errors = if result { timer.errors + 1 } else { 0 };
            timer.left -= i64::from(timer.left > 0);
            timer.next = Instant::now() + timer.every;
            if timer.left == 0 || timer.errors >= ERRORS {
                self.timers.list.remove(at);
            }
            if self.done() {
                break;
            }
        }
        self.timers.runs = false;
        true
    }
    /// Sleep, while timers go on.
    pub(crate) fn sleep_for(&mut self, time: Duration, out: &mut dyn Write) {
        let end = Instant::now() + time;
        // What holds the command that sleeps would hold them too.
        let free = self.sandboxes == 0 && self.lock == Lock::Free;
        while !super::interrupted() && !self.done() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.next_timer().filter(|_| free) {
                Some(next) if next.is_zero() => drop(self.run_timers(out)),
                next => {
                    let time = next.unwrap_or(left).min(left);
                    match self.may_run_jobs() {
                        true => self.rest_with_jobs(time, out),
                        false => super::sleep_part(time),
                    }
                }
            }
        }
    }
    /// What locks and the sandbox do not reach: a timer that runs has none of its own.
    pub(crate) fn unlocked_do<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let lock = std::mem::replace(&mut self.lock, Lock::Free);
        let result = run(self);
        self.lock = lock;
        result
    }

    /// timer_start() and its relatives, and those for the command line that is typed.
    pub(crate) fn on_timing(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"timer_start" => {
                let time = given[0].number()?;
                let callback = self.callback(&given[1])?;
                let left = match given.get(2) {
                    Some(Value::Dict(options)) => {
                        options.items.borrow().get(&b"repeat"[..]).cloned()
                    }
                    _ => None,
                };
                let left = left.map_or(Ok(1), |value| value.number())?;
                if self.timers.list.len() >= MOST {
                    return Err(TOO_MANY);
                }
                let every = Duration::from_millis(time.clamp(0, i64::from(i32::MAX)) as u64);
                self.timers.last += 1;
                let id = self.timers.last;
                self.timers.list.push(Timer {
                    id,
                    callback,
                    every,
                    next: Instant::now() + every,
                    left: if left == 0 { 1 } else { left.max(-1) },
                    paused: None,
                    errors: 0,
                });
                Number(id)
            }
            b"timer_stop" => {
                let id = given[0].number()?;
                self.timers.list.retain(|timer| timer.id != id);
                Number(0)
            }
            b"timer_stopall" => {
                self.timers.list.clear();
                Number(0)
            }
            b"timer_pause" => {
                let id = given[0].number()?;
                let stops = given[1].is_true()?;
                if let Some(timer) = self.timers.list.iter_mut().find(|timer| timer.id == id) {
                    let left = timer.next.saturating_duration_since(Instant::now());
                    match (stops, timer.paused) {
                        (true, None) => timer.paused = Some(left),
                        (false, Some(_)) => timer.paused = None,
                        _ => {}
                    }
                }
                Number(0)
            }
            b"timer_info" => {
                let id = given.first().map(Value::number).transpose()?;
                let now = Instant::now();
                let known = self.timers.list.iter().rev();
                let known = known.filter(|timer| id.is_none_or(|id| id == timer.id));
                let list: Vec<Value> = known
                    .map(|timer| {
                        let left = timer.next.saturating_duration_since(now);
                        let left = timer.paused.unwrap_or(left);
                        dictionary([
                            ("id", Number(timer.id)),
                            ("time", Number(timer.every.as_millis() as i64)),
                            ("remaining", Number(left.as_millis() as i64)),
                            ("repeat", Number(timer.left)),
                            ("paused", Number(i64::from(timer.paused.is_some()))),
                            ("callback", timer.callback.clone()),
                        ])
                    })
                    .collect();
                list.into()
            }
            b"setcmdline" => {
                let text = given[0].text()?;
                let at = match given.len() {
                    2 => match given[1].number()? {
                        at if at > 0 => (at as usize - 1).min(text.len()),
                        _ => return Err(self.blame(b"2", NOT_ABOVE)),
                    },
                    _ => text.len(),
                };
                Number(match &mut self.typing {
                    Some(typing) => {
                        (typing.1, typing.2) = (text, at);
                        self.retyped = true;
                        0
                    }
                    None => 1,
                })
            }
            b"setcmdpos" => {
                let at = number_at(given, 0, 1)?.max(1) as usize - 1;
                Number(match &mut self.typing {
                    Some(typing) => {
                        typing.2 = at.min(typing.1.len());
                        self.retyped = true;
                        0
                    }
                    None => 1,
                })
            }
            b"getcmdscreenpos" => {
                let typing = self.typing.as_ref();
                let end = typing.map_or(0, |typing| typing.2 + 2);
                Number(end as i64)
            }
            b"getcmdwintype" => Text(self.aside_kind.into_iter().collect()),
            _ => return Ok(None),
        }))
    }
    /// The function that an argument names for later.
    pub(crate) fn callback(&mut self, value: &Value) -> Result<Value> {
        match value {
            Value::Function(_) => Ok(value.clone()),
            Text(name) if !name.is_empty() && !name[0].is_ascii_digit() => Ok(value.clone()),
            _ => Err(NO_CALLEE),
        }
    }
}
