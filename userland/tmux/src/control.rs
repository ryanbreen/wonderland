//! Clients in control mode: programs that have windows of their own for ours, and speak with lines instead of a
//! terminal.
use crate::{
    client::Client,
    format::Context,
    model::{now, Server, Target},
    queue::{State, Timer},
    run::READ_ONLY,
    text,
};
use bu_mux::peer::Peer;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Write as _,
    time::{Duration, Instant},
};

/// So much is on its way to a client at a time. The rest waits here, where it can still be left out.
const AHEAD: usize = 1 << 16;

/// How much may wait for a client that does not read: answers, news, and output, on its way or not.
const MOST: usize = 1 << 28;

/// How much of what a client writes may wait for its turn.
const MOST_LINES: usize = 1 << 26;

/// How long it may wait there, when the client does not say.
const LONGEST: Duration = Duration::from_secs(300);

/// How often the formats of `refresh-client -B` are looked at.
const REPORTS: Duration = Duration::from_secs(1);

/// Something that all clients in control mode hear of. What there is to say is found out when it is said.
#[derive(Clone)]
pub struct Event {
    name: String,
    target: Target,
    /// The client or the buffer that it is about.
    about: String,
}

impl Event {
    /// What it costs to keep it.
    fn size(&self) -> usize {
        128 + self.name.len() + self.about.len()
    }
}

enum Held {
    Line(Vec<u8>),
    Output {
        pane: u32,
        at: Instant,
        bytes: Vec<u8>,
    },
}

impl Held {
    /// What it costs to keep it.
    fn size(&self) -> usize {
        64 + match self {
            Self::Line(bytes) | Self::Output { bytes, .. } => bytes.len(),
        }
    }
}

/// What a client asked for the output of a pane.
#[derive(Clone, Copy, Default)]
struct Valve {
    off: bool,
    paused: bool,
}

/// A format that a client wants to hear about.
struct Report {
    what: String,
    format: String,
    /// What it was, for each window by its number, and each pane.
    known: BTreeMap<(u32, u32, u32), String>,
}

#[derive(Default)]
pub struct Control {
    /// The start of a line, and those that wait until the commands before them have run.
    line: Vec<u8>,
    pub lines: VecDeque<String>,
    /// What those that wait cost.
    ahead: usize,
    /// No more lines come.
    over: bool,
    /// The time, the number, and the flags of the block that has begun.
    block: Option<(i64, u64, u32)>,
    events: Vec<Event>,
    held: VecDeque<Held>,
    /// The output that came within a block.
    aside: Vec<Held>,
    /// What the events cost, and what the other two do.
    news: usize,
    size: usize,
    /// The first output that waits, once somebody asked.
    oldest: Option<(Instant, u32)>,
    valves: BTreeMap<u32, Valve>,
    pub no_output: bool,
    pub pause_after: Option<u64>,
    pub wait_exit: bool,
    /// The sizes that it wants for single windows.
    pub sizes: BTreeMap<u32, (usize, usize)>,
    reports: BTreeMap<String, Report>,
    /// Why it has to go.
    pub reason: &'static str,
}

/// What it costs to keep a line of commands.
fn cost(line: &str) -> usize {
    64 + line.len()
}

/// A line of its own, whatever a name has in it.
fn one_line(text: &str) -> Vec<u8> {
    let mut out = text::printable(&text.replace('\n', "\\012"), true);
    out.push(b'\n');
    out
}

fn escape(bytes: &[u8], out: &mut Vec<u8>) {
    let mut rest = bytes;
    while let Some(at) = rest.iter().position(|&byte| byte < b' ' || byte == b'\\') {
        out.extend_from_slice(&rest[..at]);
        let byte = rest[at];
        out.extend_from_slice(&[
            b'\\',
            b'0' + (byte >> 6),
            b'0' + (byte >> 3 & 7),
            b'0' + (byte & 7),
        ]);
        rest = &rest[at + 1..];
    }
    out.extend_from_slice(rest);
}

impl Control {
    fn hold(&mut self, held: Held) {
        self.size += held.size();
        if self.block.is_some() && matches!(held, Held::Output { .. }) {
            self.aside.push(held);
        } else {
            self.held.push_back(held);
        }
    }

    /// Something happened that it hears of later.
    fn note(&mut self, event: Event) {
        self.news += event.size();
        self.events.push(event);
    }

    fn take_events(&mut self) -> Vec<Event> {
        self.news = 0;
        std::mem::take(&mut self.events)
    }

    /// Say something as it is.
    pub fn say(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut line = bytes.to_vec();
        if !line.ends_with(b"\n") {
            line.push(b'\n');
        }
        self.hold(Held::Line(line));
    }

    pub fn tell(&mut self, line: &str) {
        self.hold(Held::Line(one_line(line)));
    }

    pub fn begin(&mut self, number: u64, flags: u32) {
        let time = now();
        self.tell(&format!("%begin {time} {number} {flags}"));
        self.block = Some((time, number, flags));
    }

    /// End the block, if there still is one.
    pub fn finish(&mut self, failed: bool) {
        let Some((time, number, flags)) = self.block.take() else {
            return;
        };
        self.tell(&format!(
            "%{} {time} {number} {flags}",
            if failed { "error" } else { "end" }
        ));
        self.held.extend(self.aside.drain(..));
    }

    /// Lines from its standard input. The first that is empty is the last. The answer is whether so much may wait.
    fn hear(&mut self, bytes: &[u8]) -> bool {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            if self.over {
                break;
            }
            self.line.extend_from_slice(part);
            if self.line.pop_if(|&mut byte| byte == b'\n').is_none() {
                break;
            }
            let line = std::mem::take(&mut self.line);
            if line.is_empty() {
                self.over = true;
                continue;
            }
            let line = text::from_bytes(&line);
            self.ahead += cost(&line);
            self.lines.push_back(line);
        }
        self.ahead + self.line.len() <= MOST_LINES
    }

    /// The line whose turn it is.
    fn next_line(&mut self) -> Option<String> {
        let line = self.lines.pop_front()?;
        self.ahead -= cost(&line);
        Some(line)
    }

    /// Hear no more. The lines that are here already still have their turn, unless the client waits for something by then.
    pub fn hear_no_more(&mut self) {
        (self.over, self.line) = (true, Vec::new());
    }

    /// Hear no more, and forget what was not begun.
    fn stop(&mut self) {
        (self.over, self.line, self.lines, self.ahead) = (true, Vec::new(), VecDeque::new(), 0);
    }

    /// How much waits here until it can be on its way.
    pub fn behind(&self) -> usize {
        self.size
    }

    fn oldest(&mut self) -> Option<(Instant, u32)> {
        if self.oldest.is_none() {
            self.oldest = self
                .held
                .iter()
                .chain(&self.aside)
                .find_map(|held| match held {
                    Held::Output { pane, at, .. } => Some((*at, *pane)),
                    Held::Line(_) => None,
                });
        }
        self.oldest
    }

    /// Leave out what a pane wrote until somebody asks for more of it.
    fn pause(&mut self, pane: u32) {
        let valve = self.valves.entry(pane).or_default();
        if std::mem::replace(&mut valve.paused, true) {
            return;
        }
        let stays = |held: &Held| !matches!(held, Held::Output { pane: own, .. } if *own == pane);
        self.held.retain(stays);
        self.aside.retain(stays);
        self.size = self.held.iter().chain(&self.aside).map(Held::size).sum();
        self.oldest = None;
        self.tell(&format!("%pause %{pane}"));
    }

    /// Pause the panes for which it is too far behind, with so much on its way. Without a rule for that, it has to go. This is
    /// the one place that has the limit.
    fn keeps_up(&mut self, on_its_way: usize) -> bool {
        let is_full = |control: &Self| on_its_way + control.size + control.news > MOST;
        while let Some((at, pane)) = self.oldest() {
            let full = is_full(self);
            match self.pause_after {
                Some(limit) if full || limit > 0 && at.elapsed() >= Duration::from_secs(limit) => {
                    self.pause(pane)
                }
                None if full || at.elapsed() >= LONGEST => return false,
                _ => break,
            }
        }
        !is_full(self)
    }

    fn output(&mut self, pane: u32, bytes: &[u8]) {
        let valve = self.valves.get(&pane).copied().unwrap_or_default();
        if self.no_output || valve.off || valve.paused {
            return;
        }
        self.hold(Held::Output {
            pane,
            at: Instant::now(),
            bytes: bytes.to_vec(),
        });
    }

    /// Give the client what it can take now, or, `all`, everything.
    fn give(&mut self, peer: &mut Peer, all: bool) {
        let mut out = Vec::new();
        while all || peer.waiting() + out.len() < AHEAD {
            let Some(held) = self.held.pop_front() else {
                break;
            };
            self.size -= held.size();
            match held {
                Held::Line(line) => out.extend_from_slice(&line),
                Held::Output { pane, at, bytes } => {
                    self.oldest = None;
                    let _ = match self.pause_after {
                        Some(_) => write!(
                            out,
                            "%extended-output %{pane} {} : ",
                            at.elapsed().as_millis()
                        ),
                        None => write!(out, "%output %{pane} "),
                    };
                    escape(&bytes, &mut out);
                    out.push(b'\n');
                }
            }
        }
        peer.print(&out);
    }

    pub fn has_more(&self) -> bool {
        !self.held.is_empty()
    }

    /// Everything that waits, before the client ends. One that is far behind gets no more of it.
    pub fn give_last(&mut self, peer: &mut Peer) {
        self.finish(false);
        if self.reason.is_empty() {
            self.give(peer, true);
        }
        (self.held, self.size) = (VecDeque::new(), 0);
    }
}

/// Columns and rows, as `refresh-client -C` takes them.
fn size(text: &str) -> Option<(usize, usize)> {
    let digits = |text: &str| {
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len())
    };
    let (w, rest) = text.split_at(digits(text));
    let rest = rest.strip_prefix(['x', ','])?;
    Some((w.parse().ok()?, rest[..digits(rest)].parse().ok()?))
}

impl Server {
    /// All clients in control mode hear of this, once the commands that run have come to their end.
    pub fn happened(&mut self, name: &str, target: Target, about: &str) {
        for control in self
            .clients
            .values_mut()
            .filter(|client| !client.ending)
            .filter_map(|client| client.control.as_mut())
        {
            control.note(Event {
                name: name.to_owned(),
                target,
                about: about.to_owned(),
            });
        }
    }

    /// Only one of them hears of the layouts of its windows.
    fn tell_layouts(&mut self, id: u32) {
        let Some(session) = self.clients.get(&id).and_then(|client| client.session) else {
            return;
        };
        let Some(own) = self.sessions.get(&session) else {
            return;
        };
        let all: Vec<Target> = own
            .windows
            .iter()
            .map(|(&index, link)| Target {
                session: Some(session),
                index: Some(index),
                window: Some(link.window),
                pane: None,
            })
            .collect();
        let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        else {
            return;
        };
        for target in all {
            control.note(Event {
                name: "window-layout-changed".to_owned(),
                target,
                about: String::new(),
            });
        }
    }

    /// The session of a client was asked for once more.
    pub fn tell_session(&mut self, id: u32) {
        let Some(target) = self
            .clients
            .get(&id)
            .and_then(|client| client.session)
            .map(|session| self.target_of(session))
        else {
            return;
        };
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        if let Some(control) = &mut client.control {
            control.note(Event {
                name: "client-session-changed".to_owned(),
                target,
                about: client.name.clone(),
            });
        }
    }

    /// What a client is told of an event.
    fn notice(&self, client: &Client, event: &Event) -> Option<String> {
        let own = client.session?;
        let Event {
            name,
            target,
            about,
        } = event;
        let window = target.window.unwrap_or_default();
        let index = self.index_of(own, window);
        let kind = if index.is_some() {
            "window"
        } else {
            "unlinked-window"
        };
        Some(match &name[..] {
            "client-detached" => format!("%client-detached {about}"),
            "client-session-changed" => {
                let session = self.sessions.get(&target.session?)?;
                if *about == client.name {
                    format!("%session-changed ${} {}", session.id, session.name)
                } else {
                    format!(
                        "%client-session-changed {about} ${} {}",
                        session.id, session.name
                    )
                }
            }
            "pane-mode-changed" => format!("%pane-mode-changed %{}", target.pane?),
            "paste-buffer-changed" | "paste-buffer-deleted" => format!("%{name} {about}"),
            "session-created" | "session-closed" => "%sessions-changed".to_owned(),
            "session-renamed" => {
                let session = self.sessions.get(&target.session?)?;
                format!("%session-renamed ${} {}", session.id, session.name)
            }
            "session-window-changed" => {
                let session = self.sessions.get(&target.session?)?;
                format!(
                    "%session-window-changed ${} @{}",
                    session.id,
                    session.window()?
                )
            }
            "window-layout-changed" => {
                let own = self.windows.get(&window)?;
                let place = Target {
                    session: client.session,
                    index: Some(index?),
                    window: Some(window),
                    pane: Some(own.active),
                };
                let flags = self.expand(&Context::of(place), "#{window_raw_flags}");
                format!(
                    "%layout-change @{window} {} {} {flags}",
                    own.full_layout().text(),
                    own.layout.text()
                )
            }
            "window-linked" => format!("%{kind}-add @{window}"),
            "window-pane-changed" => format!(
                "%window-pane-changed @{window} %{}",
                self.windows.get(&window)?.active
            ),
            "window-renamed" => format!(
                "%{kind}-renamed @{window} {}",
                self.windows.get(&window)?.name
            ),
            "window-unlinked" => format!("%{kind}-close @{window}"),
            _ => return None,
        })
    }

    /// Say what happened, but not between the commands of a line.
    pub fn tell_controls(&mut self) {
        let due: Vec<u32> = self
            .clients
            .values()
            .filter(|client| {
                client
                    .control
                    .as_ref()
                    .is_some_and(|control| !control.events.is_empty())
                    && self.is_idle(client.id)
            })
            .map(|client| client.id)
            .collect();
        for id in due {
            self.tell_events(id);
        }
    }

    pub fn tell_events(&mut self, id: u32) {
        let Some(events) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
            .map(|control| control.take_events())
        else {
            return;
        };
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        // What is said once need not be said again, since all of it is as of now. But a window goes from each place on its own.
        let mut said = BTreeSet::new();
        let lines: Vec<String> = events
            .iter()
            .filter_map(|event| {
                self.notice(client, event)
                    .filter(|line| said.insert(line.clone()) || event.name == "window-unlinked")
            })
            .collect();
        if let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        {
            for line in lines {
                control.tell(&line);
            }
        }
    }

    /// Whether no command of a client is left to run now.
    fn is_idle(&self, id: u32) -> bool {
        self.queues
            .get(&id)
            .is_none_or(|queue| queue.items.is_empty() || queue.waiting.is_some())
    }

    /// Whether all commands of a client have run.
    pub fn has_run(&self, id: u32) -> bool {
        self.queues
            .get(&id)
            .is_none_or(|queue| queue.items.is_empty() && queue.waiting.is_none())
    }

    /// What a client in control mode wrote.
    pub fn heard_lines(&mut self, id: u32, bytes: Option<&[u8]>) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(control) = &mut client.control else {
            return;
        };
        let fits = bytes.is_none_or(|bytes| control.hear(bytes));
        if bytes.is_none() {
            control.over = true;
        }
        if !fits {
            (control.reason, client.status) = ("too many commands", 1);
        }
        client.activity = now();
        if !fits {
            self.give_up(id);
        }
    }

    /// Nothing that a client still had to do happens, and it ends.
    pub fn give_up(&mut self, id: u32) {
        if let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        {
            control.stop();
        }
        if let Some(queue) = self.queues.get_mut(&id) {
            (queue.items, queue.waiting) = (VecDeque::new(), None);
        }
        self.end_client(id, "");
    }

    /// Run the next line that a client in control mode wrote, if there is one whose turn it is.
    pub fn run_line(&mut self) -> bool {
        let ready = self.clients.values().filter(|client| {
            client.session.is_some()
                && client
                    .control
                    .as_ref()
                    .is_some_and(|control| !control.lines.is_empty())
        });
        let Some(id) = ready
            .map(|client| client.id)
            .find(|&id| self.has_run(id) && self.reads_answers(id))
        else {
            return false;
        };
        self.settle_sizes();
        self.tell_events(id);
        let Some(line) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
            .and_then(|control| control.next_line())
        else {
            return false;
        };
        // A line that has something in it gets an answer.
        let list = if line.trim_start().starts_with(';') {
            Err("syntax error".to_owned())
        } else {
            self.parse_for(id, &line)
        };
        let refused = list.as_ref().is_ok_and(|list| !self.may(id, list));
        match list {
            Ok(list) if !refused => self.append(
                &list,
                State {
                    queue: id,
                    follows: true,
                    typed: true,
                    by: self.user_of(id),
                    ..State::default()
                },
            ),
            result => {
                let message = result.err().map_or(READ_ONLY.to_owned(), |message| {
                    format!("parse error: {message}")
                });
                let number = self.counted();
                if let Some(control) = self
                    .clients
                    .get_mut(&id)
                    .and_then(|client| client.control.as_mut())
                {
                    control.begin(number, 1);
                    control.tell(&message);
                    control.finish(true);
                }
            }
        }
        true
    }

    /// Whether a client has nothing more to say, and either everything has run or something is waited for: a program that
    /// goes does not wait.
    pub fn is_through(&self, client: &Client) -> bool {
        let waits = self
            .queues
            .get(&client.id)
            .is_some_and(|queue| queue.waiting.is_some());
        client.session.is_some()
            && client.control.as_ref().is_some_and(|control| {
                control.over && (waits || control.lines.is_empty() && self.has_run(client.id))
            })
    }

    /// Whether a client has read enough of what was printed for it. Until then, no other command of it runs.
    pub fn reads_answers(&self, id: u32) -> bool {
        self.clients
            .get(&id)
            .is_none_or(|client| client.ending || client.behind() <= MOST_LINES)
    }

    /// Begin the block of a command. What was wrong in the configuration comes before the first one.
    pub fn begin_block(&mut self, id: u32, state: &State) {
        if self
            .clients
            .get(&id)
            .is_none_or(|client| client.control.is_none() || client.ending)
        {
            return;
        }
        let number = self.counted();
        let errors = std::mem::take(&mut self.config_errors);
        let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        else {
            return;
        };
        for error in errors {
            control.tell(&format!("%config-error {error}"));
        }
        control.begin(number, u32::from(state.typed));
    }

    pub fn end_block(&mut self, id: u32, failed: bool) {
        if let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        {
            control.finish(failed);
        }
    }

    /// Whether anybody in control mode sees a pane.
    fn watchers(&self, pane: u32) -> Vec<u32> {
        if self.clients.values().all(|client| client.control.is_none()) {
            return Vec::new();
        }
        let Some(window) = self.panes.get(&pane).map(|pane| pane.window) else {
            return Vec::new();
        };
        let has = |session: u32| {
            self.sessions
                .get(&session)
                .is_some_and(|own| own.windows.values().any(|link| link.window == window))
        };
        self.clients
            .values()
            .filter(|client| client.control.is_some() && client.session.is_some_and(has))
            .map(|client| client.id)
            .collect()
    }

    /// A program wrote something. One client that does not read this never holds up the others, or the program.
    pub fn output_for_controls(&mut self, pane: u32, bytes: &[u8]) {
        for id in self.watchers(pane) {
            let Some(client) = self.clients.get_mut(&id) else {
                continue;
            };
            let Some(control) = &mut client.control else {
                continue;
            };
            control.output(pane, bytes);
            if !control.keeps_up(client.peer.waiting()) {
                self.too_far_behind(id);
            }
        }
    }

    fn too_far_behind(&mut self, id: u32) {
        if let Some(client) = self.clients.get_mut(&id) {
            if let Some(control) = &mut client.control {
                control.reason = "too far behind";
            }
            client.status = 1;
        }
        self.give_up(id);
    }

    /// Give all of them what they can take.
    pub fn give_controls(&mut self) {
        self.tell_controls();
        let mut late = Vec::new();
        for client in self.clients.values_mut() {
            let Some(control) = &mut client.control else {
                continue;
            };
            if client.ending {
                continue;
            }
            if control.keeps_up(client.peer.waiting()) {
                control.give(&mut client.peer, false);
            } else {
                late.push(client.id);
            }
        }
        for id in late {
            self.too_far_behind(id);
        }
        self.close_valves();
    }

    /// A pane that nobody wants to hear is not read, so its program waits.
    fn close_valves(&mut self) {
        let any = self
            .clients
            .values()
            .filter_map(|client| client.control.as_ref())
            .any(|control| control.valves.values().any(|valve| valve.off));
        if !any && !self.panes.values().any(|pane| pane.typed_ahead.mute) {
            return;
        }
        let all: Vec<(u32, u32)> = self
            .panes
            .iter()
            .map(|(&id, pane)| (id, pane.window))
            .collect();
        for (id, window) in all {
            let sessions: Vec<u32> = self
                .links_of(window)
                .into_iter()
                .map(|(session, _)| session)
                .collect();
            let mut seen = self
                .clients
                .values()
                .filter(|client| {
                    client
                        .session
                        .is_some_and(|session| sessions.contains(&session))
                })
                .peekable();
            let mute = seen.peek().is_some()
                && seen.all(|client| {
                    client.control.as_ref().is_some_and(|control| {
                        control.valves.get(&id).is_some_and(|valve| valve.off)
                    })
                });
            let Some(pane) = self
                .panes
                .get_mut(&id)
                .filter(|pane| pane.typed_ahead.mute != mute)
            else {
                continue;
            };
            pane.typed_ahead.mute = mute;
            self.flush_pane(id);
        }
    }

    /// `refresh-client -A`.
    pub fn set_valve(&mut self, id: u32, text: &str) {
        let Some((pane, wish)) = text.split_once(':') else {
            return;
        };
        let Some(pane) = pane
            .strip_prefix('%')
            .and_then(|pane| pane.parse().ok())
            .filter(|pane| self.panes.contains_key(pane))
        else {
            return;
        };
        let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        else {
            return;
        };
        let valve = control.valves.entry(pane).or_default();
        match wish {
            "on" => valve.off = false,
            "off" => valve.off = true,
            "continue" => {
                if std::mem::take(&mut valve.paused) {
                    control.tell(&format!("%continue %{pane}"));
                }
            }
            "pause" => control.pause(pane),
            _ => {}
        }
    }

    /// `refresh-client -C`: a size for all windows, or for one.
    pub fn set_control_size(&mut self, id: u32, text: &str) -> Result<(), String> {
        let Some(client) = self.clients.get_mut(&id) else {
            return Ok(());
        };
        let Some(control) = &mut client.control else {
            return Ok(());
        };
        let fits =
            |&(w, h): &(usize, usize)| (1..=10_000).contains(&w) && (1..=10_000).contains(&h);
        if let Some((window, wish)) = text.strip_prefix('@').and_then(|text| text.split_once(':')) {
            let Ok(window) = window.parse() else {
                return Ok(());
            };
            if wish.is_empty() {
                control.sizes.remove(&window);
            } else if let Some(size) = size(wish).filter(fits) {
                control.sizes.insert(window, size);
                // From now on it has a size for all others too.
                client.has_size = true;
            }
        } else {
            let size = size(text).ok_or("bad size argument")?;
            if !fits(&size) {
                return Err("size too small or too big".to_owned());
            }
            (client.width, client.height) = size;
            client.has_size = true;
        }
        self.sizes_due = true;
        self.tell_layouts(id);
        Ok(())
    }

    /// `refresh-client -B`.
    pub fn set_report(&mut self, id: u32, text: &str) {
        let mut parts = text.splitn(3, ':');
        let (name, what, format) = (parts.next().unwrap_or_default(), parts.next(), parts.next());
        let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        else {
            return;
        };
        let had = !control.reports.is_empty();
        match (what, format) {
            (Some(what), Some(format)) => {
                control.reports.insert(
                    name.to_owned(),
                    Report {
                        what: what.to_owned(),
                        format: format.to_owned(),
                        known: BTreeMap::new(),
                    },
                );
            }
            (None, _) => {
                control.reports.remove(name);
            }
            _ => {}
        }
        if !had
            && !control.reports.is_empty()
            && !self
                .timers
                .values()
                .any(|timer| matches!(timer, Timer::Reports(own) if *own == id))
        {
            self.after(REPORTS, Timer::Reports(id));
        }
    }

    /// Say which formats have changed.
    pub fn tell_reports(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let session = client.session;
        let Some(mut reports) = client
            .control
            .as_mut()
            .map(|control| std::mem::take(&mut control.reports))
            .filter(|reports| !reports.is_empty())
        else {
            return;
        };
        let mut lines = Vec::new();
        for (name, report) in &mut reports {
            let Some(own) = session.and_then(|id| self.sessions.get(&id)) else {
                break;
            };
            let current = self.target_of(own.id);
            let mut places = Vec::new();
            match report.what.split_at_checked(1) {
                Some((kind @ ("%" | "@"), which)) => {
                    for (&index, link) in &own.windows {
                        let Some(window) = self.windows.get(&link.window) else {
                            continue;
                        };
                        let target = Target {
                            session,
                            index: Some(index),
                            window: Some(link.window),
                            pane: Some(window.active),
                        };
                        let wanted = |id: u32| which == "*" || which.parse() == Ok(id);
                        if kind == "%" {
                            places.extend(window.panes.iter().filter(|&&pane| wanted(pane)).map(
                                |&pane| {
                                    (
                                        Some(pane),
                                        Target {
                                            pane: Some(pane),
                                            ..target
                                        },
                                    )
                                },
                            ));
                        } else if wanted(window.id) {
                            places.push((None, target));
                        }
                    }
                }
                _ => places.push((None, current)),
            }
            let single = !report.what.starts_with(['%', '@']);
            let mut known = BTreeMap::new();
            for (pane, target) in places {
                let value = self.expand(
                    &Context {
                        client: Some(id),
                        ..Context::of(target)
                    },
                    &report.format,
                );
                let (index, window) = (
                    target.index.unwrap_or_default(),
                    target.window.unwrap_or_default(),
                );
                let key = if single {
                    (0, 0, 0)
                } else {
                    (index, window, pane.map_or(0, |pane| pane + 1))
                };
                if report.known.get(&key) != Some(&value) {
                    let place = if single {
                        "- - -".to_owned()
                    } else {
                        format!(
                            "@{window} {index} {}",
                            pane.map_or("-".to_owned(), |pane| format!("%{pane}"))
                        )
                    };
                    lines.push(format!(
                        "%subscription-changed {name} ${} {place} : {value}",
                        own.id
                    ));
                }
                known.insert(key, value);
            }
            report.known = known;
        }
        if let Some(control) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.control.as_mut())
        {
            control.reports = reports;
            for line in lines {
                control.tell(&line);
            }
        }
        self.after(REPORTS, Timer::Reports(id));
    }

    /// `refresh-client -r`: what a terminal answered to the question for a pane.
    pub fn set_answer(&mut self, text: &str) {
        let Some((pane, answer)) = text.split_once(':') else {
            return;
        };
        let Some(pane) = pane
            .strip_prefix('%')
            .and_then(|pane| pane.parse().ok())
            .and_then(|pane: u32| self.panes.get_mut(&pane))
        else {
            return;
        };
        let Some((which, color)) = answer
            .strip_prefix("\x1b]")
            .and_then(|answer| answer.split_once(';'))
        else {
            return;
        };
        let Some(color) = crate::input::rgb(color.trim_end_matches(['\x07', '\\', '\x1b'])) else {
            return;
        };
        match which {
            "10" => pane.answered[0] = Some(color),
            "11" => pane.answered[1] = Some(color),
            _ => return,
        }
        pane.vt.set_outside_colors(pane.answered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_have_two_numbers() {
        assert_eq!(
            [size("80x24"), size("80,24x"), size("0x0")],
            [Some((80, 24)), Some((80, 24)), Some((0, 0))]
        );
        assert_eq!([size("80"), size("x3"), size("3x"), size("")], [None; 4]);
    }

    #[test]
    fn a_line_ends_only_with_its_newline_and_an_empty_one_is_the_last() {
        let mut control = Control::default();
        for part in [&b"new"[..], b"-window\nls\n\nls\n"] {
            assert!(control.hear(part));
        }
        assert_eq!(control.lines, ["new-window", "ls"]);
        assert!(control.over);
    }

    #[test]
    fn what_waits_to_be_run_has_a_limit() {
        for part in [vec![b'x'; 1 << 16], b"ls\n".repeat(1 << 14)] {
            let mut control = Control::default();
            let count = (0..5000).take_while(|_| control.hear(&part)).count();
            assert!(count > 40 && count < 1025, "{count}");
            while control.next_line().is_some() {}
            assert_eq!(control.ahead, 0);
        }
    }

    #[test]
    fn a_pane_that_is_paused_loses_what_waits_and_no_other_does() {
        let mut control = Control {
            pause_after: Some(1),
            ..Control::default()
        };
        control.hold(Held::Output {
            pane: 1,
            at: Instant::now() - Duration::from_secs(2),
            bytes: b"old".to_vec(),
        });
        control.output(2, b"a\\\n\xff");
        assert!(control.keeps_up(0));
        control.output(1, b"lost");
        let left: Vec<_> = control
            .held
            .iter()
            .map(|held| match held {
                Held::Line(line) => line.clone(),
                Held::Output { pane, bytes, .. } => {
                    let mut out = vec![*pane as u8];
                    escape(bytes, &mut out);
                    out
                }
            })
            .collect();
        assert_eq!(
            left,
            [b"\x02a\\134\\012\xff".to_vec(), b"%pause %1\n".to_vec()]
        );
    }

    #[test]
    fn who_does_not_read_costs_no_more_than_the_limit() {
        let part = vec![b'x'; 1 << 20];
        let about = "x".repeat(1 << 20);
        let more: [&dyn Fn(&mut Control); 3] = [
            &|control| control.output(1, &part),
            &|control| control.tell(&about),
            &|control| {
                control.note(Event {
                    name: String::new(),
                    target: Target::default(),
                    about: about.clone(),
                })
            },
        ];
        for (kind, more) in more.iter().enumerate() {
            for in_block in [false, true] {
                let mut control = Control::default();
                if in_block {
                    control.begin(1, 1);
                }
                let most = (0..1000)
                    .take_while(|_| {
                        more(&mut control);
                        control.keeps_up(1 << 20)
                    })
                    .count();
                assert_eq!(most, 254, "{kind} {in_block}");
                control.finish(false);
                control.take_events();
                while let Some(held) = control.held.pop_front() {
                    control.size -= held.size();
                }
                assert_eq!((control.size, control.news), (0, 0));
            }
        }
    }
}
