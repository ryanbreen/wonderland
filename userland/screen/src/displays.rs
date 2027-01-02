//! Terminals that come to a session and leave it, and the messages that they show.
use crate::{
    encoding::{Encoding, Reader},
    front,
    keys::Keys,
    model::{Context, Display, Id, Message, Pending, Session, Timer},
    regions::Layout,
};
use bu_mux::{
    terminal::{self, Screen, Terminal},
    text,
    wire::{Kind, Taken},
};
use bu_sys::{events::Interest, Termios};
use std::{
    fs,
    os::{fd::AsFd, unix::fs::PermissionsExt},
    time::{Duration, Instant},
};

const MOUSE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";

/// Why a display leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Detached,
    Power,
    Remote,
    RemotePower,
    HungUp,
    Refused,
    Ended,
}

/// What a client says about itself.
pub struct Hello {
    pub task: u32,
    pub flags: u32,
    pub term: String,
    pub tty: String,
    pub folder: String,
    pub size: (usize, usize),
    pub pick: Option<String>,
    pub escape: Option<String>,
    pub modes: Option<Termios>,
    pub words: Vec<String>,
}

impl Hello {
    pub fn read(body: &[u8]) -> Option<Self> {
        let mut fields = Taken(body);
        if fields.bytes()? != front::GREETING.as_bytes() {
            return None;
        }
        let (task, flags, term, tty, folder) = (
            fields.number()?,
            fields.number()?,
            fields.text()?,
            fields.text()?,
            fields.text()?,
        );
        let size = (fields.number()? as usize, fields.number()? as usize);
        let _pixels = (fields.number()?, fields.number()?);
        let mut given = || {
            fields
                .text()
                .map(|word| word.strip_prefix('=').map(str::to_owned))
        };
        let (pick, escape) = (given()?, given()?);
        let modes = fields.modes();
        let words = (0..fields.number()?)
            .map(|_| fields.text())
            .collect::<Option<_>>()?;
        Some(Self {
            task,
            flags,
            term,
            tty,
            folder,
            size,
            pick,
            escape,
            modes,
            words,
        })
    }
}

/// A terminal that says nothing about its size has the usual one, and none has a single column.
pub fn sane((w, h): (usize, usize)) -> (usize, usize) {
    limited((
        if w == 0 { 80 } else { w.max(2) },
        if h == 0 { 24 } else { h },
    ))
}

/// Every size of a display and of a window goes through here: there is always a place, and never more of them than memory
/// has room for.
pub fn limited((w, h): (usize, usize)) -> (usize, usize) {
    let w = w.clamp(1, 10_000);
    (w, h.clamp(1, ((1 << 22) / w).min(10_000)))
}

/// What `termcapinfo` says about a terminal, in parts.
pub fn capabilities(all: &[(String, String, String)], term: &str, inside: bool) -> Vec<String> {
    let mut out = Vec::new();
    // Later lines come first, and so count.
    for (names, outside, window) in all.iter().rev() {
        if !names
            .split('|')
            .any(|name| crate::windows::glob(name, term))
        {
            continue;
        }
        let mut part = String::new();
        let mut chars = if inside { window } else { outside }.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    part.push(c);
                    part.extend(chars.next());
                }
                ':' => out.push(std::mem::take(&mut part)),
                c => part.push(c),
            }
        }
        out.push(part);
    }
    out.retain(|part| !part.trim().is_empty());
    out
}

/// The value of a capability among those: `None` if nothing is said, and an empty one for `name@`.
fn said<'a>(parts: &'a [String], name: &str) -> Option<&'a str> {
    parts.iter().find_map(|part| {
        let rest = part.strip_prefix(name)?;
        if rest.is_empty() || rest == "@" {
            Some("")
        } else {
            rest.strip_prefix(['=', '#'])
        }
    })
}

/// Look a terminal up. The second part is how it shows a text in its title or status line.
fn terminal(
    term: &str,
    parts: Vec<String>,
    encoding: Encoding,
) -> Result<(Terminal, Option<[Vec<u8>; 3]>), String> {
    let has = |name: &str| {
        parts.iter().find_map(|part| {
            if part == name {
                Some(true)
            } else if part.strip_suffix('@') == Some(name) {
                Some(false)
            } else {
                None
            }
        })
    };
    let utf8 = encoding != Encoding::LATIN1;
    let mut given = 0;
    if said(&parts, "Co") == Some("256") {
        given |= terminal::COLORS_256;
    }
    let mut overrides = parts.clone();
    if has("ti") == Some(false) || said(&parts, "ti") == Some("") {
        overrides.push("smcup@".to_owned());
    }
    let mut own = Terminal::new(term, given, &overrides, utf8)
        .map_err(|_| format!("Cannot find terminfo entry for '{term}'."))?;
    // Pastes are marked for a program that asks for it, whatever the terminal is said to do.
    own.has = own.has & !(terminal::FOCUS | terminal::EXTENDED_KEYS) | terminal::PASTE;
    own.raw_bytes = !utf8;
    // All is drawn in UTF-8 for a terminal with a table, but a line that is no byte there is a letter of its line-drawing set.
    if encoding.has_table() {
        own.letters = terminal::graphics()
            .filter(|&c| !encoding.has_byte(c))
            .collect();
    }
    let entry = own.entry.as_ref();
    let text = |name: &str, info: &str| {
        match said(&parts, name) {
            Some(value) => Some(crate::windows::unescaped(value)),
            None => entry.and_then(|entry| entry.text(info)).map(<[u8]>::to_vec),
        }
        .filter(|text| !text.is_empty())
    };
    let shows = has("hs").unwrap_or_else(|| {
        entry.is_some_and(|entry| {
            matches!(
                entry.capability(b"hs"),
                Some(bu_terminfo::Capability::Flag(true))
            )
        })
    });
    let hard = if shows {
        text("ts", "tsl")
            .zip(text("fs", "fsl"))
            .map(|(start, end)| [start, end, text("ds", "dsl").unwrap_or_default()])
    } else {
        None
    };
    Ok((own, hard))
}

impl Session {
    /// The context of what someone does at a display.
    pub fn context_of(&self, id: Id) -> Context {
        let Some(display) = self.displays.get(&id) else {
            return Context::default();
        };
        Context {
            display: Some(id),
            window: display.window(),
            user: display.user,
            ..Context::default()
        }
    }

    /// Give a session a terminal more. The client becomes a display.
    pub fn attach(&mut self, visitor: Id, hello: &Hello, user: usize) -> Result<(), String> {
        let encoding = front::spoken(hello.flags);
        if self.ready && hello.flags & front::ALONE != 0 {
            let leave = if hello.flags & front::POWER != 0 {
                Leave::RemotePower
            } else {
                Leave::Remote
            };
            let others: Vec<Id> = self
                .displays
                .values()
                .filter(|display| display.user == user)
                .map(|display| display.id)
                .collect();
            for other in others {
                self.detach(other, leave);
            }
        }
        let (terminal, hard) = terminal(
            &hello.term,
            capabilities(&self.settings.capabilities, &hello.term, false),
            encoding,
        )?;
        let Some(visitor) = self.visitors.remove(&visitor) else {
            return Ok(());
        };
        let id = visitor.id;
        let (w, h) = sane(hello.size);
        // The window that a display left last, or else one that no display shows.
        let known = |window: &Id| self.windows.contains_key(window);
        let free = if self.parted.as_ref().is_some_and(known) {
            None
        } else {
            self.latest(|window| self.showing(window.id).next().is_none())
        };
        let other = if free.is_some() && !self.displays.is_empty() {
            None
        } else {
            self.previous
        };
        let first = free
            .filter(|_| !self.displays.is_empty())
            .or(self.current.filter(known));
        let saved = self
            .settings
            .layout_attach
            .or(self.layout_last)
            .and_then(|number| Some((number, self.layouts.get(number)?.as_ref()?)));
        let (layout, layout_number) = match saved {
            Some((number, saved)) => (Layout::of(saved), Some(number)),
            None => (Layout::new(first), None),
        };
        let now = Instant::now();
        let mut display = Display {
            id,
            peer: visitor.peer,
            user,
            tty: hello.tty.clone(),
            term: hello.term.clone(),
            modes: hello.modes,
            terminal,
            hard,
            encoding,
            reader: Reader::default(),
            w,
            h,
            shown: None,
            spare: Vec::new(),
            seen: None,
            dirty: true,
            drawn: now,
            busy: false,
            draw_due: false,
            layout,
            layout_number,
            other,
            message: None,
            later: Default::default(),
            last_message: String::new(),
            keys: Keys::default(),
            hard_shown: String::new(),
            status_due: None,
            stopped: !self.ready,
            held: false,
            blanker: None,
            mouse: self.settings.mouse,
            mouse_now: 0,
            ending: false,
            typed_at: now,
            pressed: None,
            scrolled: None,
            pending: None,
        };
        display.peer.terminal_was(display.modes, None);
        display.peer.send(Kind::Attach, b"");
        // Nothing is shown before the password is right.
        let password = self.settings.password.clone().filter(|_| self.ready);
        if let Some(password) = &password {
            display.stopped = true;
            display.pending = Some(Pending {
                password: password.clone(),
                pick: hello.pick.clone(),
                typed: Vec::new(),
            });
            display.send_raw(b"Screen password: ");
        } else if self.ready {
            display.enter();
        }
        self.displays.insert(id, display);
        self.mark_socket();
        // What the configuration says counts for more.
        if let Some(escape) = hello
            .escape
            .as_deref()
            .filter(|_| self.ready)
            .and_then(crate::parse::two_keys)
        {
            self.users[user].escape = escape;
        }
        if !self.ready || password.is_some() {
            return Ok(());
        }
        self.arrive(id, hello.pick.as_deref());
        if hello.flags & front::ADAPT != 0 {
            let windows: Vec<Id> = self.windows.keys().copied().collect();
            for window in windows {
                if self.showing(window).next().is_none() {
                    self.resize_window(window, w, h);
                }
            }
        }
        Ok(())
    }

    /// Give a display another encoding than that of its locale.
    pub fn recode_display(&mut self, id: Id, encoding: Encoding) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        display.encoding = encoding;
        if let Ok((terminal, hard)) = terminal(
            &display.term,
            capabilities(&self.settings.capabilities, &display.term, false),
            encoding,
        ) {
            (display.terminal, display.hard) = (terminal, hard);
        }
        display.shown = None;
        self.refit(id);
    }

    /// The configuration is read, and it can have changed what the terminal is known to do.
    pub fn first_display(&mut self, id: Id) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        if let Ok((terminal, hard)) = terminal(
            &display.term,
            capabilities(&self.settings.capabilities, &display.term, false),
            display.encoding,
        ) {
            (display.terminal, display.hard) = (terminal, hard);
        }
        display.mouse |= self.settings.mouse;
        display.stopped = false;
        display.enter();
        // What went wrong until now is there for a moment, until the first window is drawn. `lastmsg` still knows the last of it.
        let messages = std::mem::take(&mut display.later);
        for message in messages {
            let (title, text) = message.split_at(1);
            let text = text.replace(|c: char| c.is_control(), "");
            match display.hard.clone().filter(|_| title == "+") {
                Some([start, end, clear]) => {
                    display.send_raw(&[&start[..], text.as_bytes(), &end, &clear].concat())
                }
                None => {
                    let row = format!("\x1b[{};1H\x1b[J", display.h);
                    display.send_raw(
                        &[
                            row.as_bytes(),
                            text::first_columns(&text, display.w - 1).as_bytes(),
                        ]
                        .concat(),
                    );
                }
            }
        }
    }

    /// A display can show windows now.
    pub fn arrive(&mut self, id: Id, pick: Option<&str>) {
        if self
            .displays
            .get(&id)
            .is_some_and(|display| display.window().is_none() && display.layout.regions.len() == 1)
        {
            let window = self
                .current
                .filter(|window| self.windows.contains_key(window))
                .or_else(|| self.in_order().first().map(|window| window.id));
            self.show_window(id, window);
        }
        self.arrange(id);
        match pick {
            None => {}
            Some("=") => {
                self.show_window(id, None);
                self.show_windows(id, true, false, false);
            }
            Some("+") => {
                let context = self.context_of(id);
                self.run(&context, "screen", &[]);
            }
            Some("-") => self.show_window(id, None),
            Some(name) => {
                if let Some(window) = self.window_named(name) {
                    self.show_window(id, Some(window));
                }
            }
        }
        self.watch_idle(id);
        for text in std::mem::take(&mut self.unheard)
            .into_iter()
            .chain(std::mem::take(&mut self.lost))
        {
            self.tell(id, &text);
        }
    }

    /// The mode of the socket says whether someone is attached, and whether others may come in.
    pub fn mark_socket(&self) {
        let mode = 0o600
            | if self.displays.values().any(|display| !display.ending) {
                0o100
            } else {
                0
            }
            | if self.settings.multiuser { 1 } else { 0 };
        let _ = fs::set_permissions(&self.socket, fs::Permissions::from_mode(mode));
    }

    /// Send a display away.
    pub fn detach(&mut self, id: Id, leave: Leave) {
        self.keep_layout(id);
        let name = self.full_name();
        let parting = self.settings.detach_message.clone();
        self.unblank(id);
        let Some(display) = self.displays.get_mut(&id).filter(|display| !display.ending) else {
            return;
        };
        let power = matches!(leave, Leave::Power | Leave::RemotePower);
        // The terminal of one that is stopped or did not begin is its own already.
        if !display.stopped {
            let end = display.leave_bytes();
            display.send_raw(&end);
        }
        let words = match leave {
            Leave::Detached => "detached",
            Leave::Power => "power detached",
            Leave::Remote => "remote detached",
            Leave::RemotePower => "remote power detached",
            _ => "",
        };
        let lost = self
            .lost
            .iter()
            .fold(String::new(), |all, text| format!("{all}\n{text}"));
        let mut message = match leave {
            Leave::HungUp => String::new(),
            Leave::Refused => "\nPassword incorrect.".to_owned(),
            Leave::Ended => format!("[screen is terminating]{lost}"),
            _ => format!("[{words} from {name}]"),
        };
        if power && !parting.is_empty() {
            message = format!("{parting}\r\n{message}");
        }
        if power {
            display.peer.send(Kind::HangUp, b"");
        }
        display.peer.exit(0, &text::to_bytes(&message));
        (display.ending, display.dirty) = (true, false);
        let (window, other) = (display.window(), display.other);
        if window.is_some() {
            (self.current, self.previous, self.parted) = (window, other, window);
        }
        self.left(id);
        self.mark_socket();
    }

    /// Windows that only this display showed are no longer watched by anyone.
    fn left(&mut self, id: Id) {
        let shown: Vec<Id> = self
            .displays
            .get(&id)
            .map(|display| {
                display
                    .layout
                    .regions
                    .values()
                    .filter_map(|region| region.window)
                    .collect()
            })
            .unwrap_or_default();
        let user = self.displays.get(&id).map_or(0, |display| display.user);
        if let Some(display) = self.displays.get_mut(&id) {
            for region in display.layout.regions.values_mut() {
                (region.window, region.over) = (None, Vec::new());
            }
        }
        // They keep their sizes.
        for window in shown {
            self.window_left(window, user);
        }
        self.redraw_all();
    }

    /// A display is gone, whether it said so or not.
    pub fn lose_display(&mut self, id: Id) {
        let was_there = self
            .displays
            .get(&id)
            .is_some_and(|display| !display.ending);
        if was_there {
            self.detach(id, Leave::HungUp);
        }
        let Some(display) = self.displays.remove(&id) else {
            return;
        };
        display.peer.close(&mut self.poller, &mut self.partings);
        if !self.partings.is_empty() {
            self.after(bu_mux::direct::PARTING, Timer::Nothing);
        }
        self.mark_socket();
        if was_there && !self.settings.autodetach {
            self.leave();
        }
    }

    /// Stop a client, or let it lock its terminal. The display is still there when it comes back.
    pub fn lend_back(&mut self, id: Id, locks: bool) {
        // One that is lent already, or that waits for a password, has nothing to give back.
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| !display.stopped && !display.ending)
        else {
            return;
        };
        let end = display.leave_bytes();
        display.send_raw(&end);
        // With which program it locks the terminal is the client's own affair.
        display
            .peer
            .send(if locks { Kind::Lock } else { Kind::Stop }, b"");
        display.stopped = true;
    }

    pub fn came_back(&mut self, id: Id) {
        if !self.ready {
            return;
        }
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.pending.is_none())
        else {
            return;
        };
        if !display.peer.is_back() {
            return;
        }
        display.stopped = false;
        display.enter();
        display.dirty = true;
        self.refit(id);
    }

    pub fn display_resized(&mut self, id: Id, size: (usize, usize)) {
        let size = sane(size);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        if (display.w, display.h) == size {
            return;
        }
        (display.w, display.h) = size;
        self.arrange(id);
    }

    /// Show a message in the last row, or in the title of the terminal.
    pub fn tell(&mut self, id: Id, text: &str) {
        let number = self.counted();
        let (least, most, on) = (
            self.settings.msgminwait,
            self.settings.msgwait,
            self.settings.hard_on,
        );
        let ignores = self.settings.hard_always;
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        display.dirty = true;
        display.last_message = crate::windows::without_controls(text);
        // What the configuration says about the terminal is not known yet, but whether messages go to its title is.
        if !self.ready {
            let message = format!("{}{text}", if on && !ignores { "+" } else { "-" });
            if display.later.len() < 100 && display.later.back() != Some(&message) {
                display.later.push_back(message);
            }
            return;
        }
        let in_title = display.hard.is_some() && on && !ignores;
        if let Some(message) = display
            .message
            .as_ref()
            .filter(|message| !message.in_title && !message.old && message.shown.elapsed() < least)
        {
            let (wait, number) = (least - message.shown.elapsed(), message.number);
            if display.later.len() < 100 {
                display.later.push_back(text.to_owned());
            }
            return self.after(wait, Timer::Message(id, number));
        }
        display.message = Some(Message {
            text: text.to_owned(),
            shown: Instant::now(),
            number,
            in_title,
            old: false,
        });
        self.after(most, Timer::Message(id, number));
    }

    /// The time of a message is over.
    pub fn message_over(&mut self, id: Id, number: u64) {
        let Some(display) = self.displays.get_mut(&id).filter(|display| {
            display
                .message
                .as_ref()
                .is_some_and(|message| message.number == number)
        }) else {
            return;
        };
        display.message = None;
        display.dirty = true;
        if let Some(next) = display.later.pop_front() {
            self.tell(id, &next);
        }
    }

    /// With the next key of those that came together, a message stays, but need not be there for its time.
    pub fn age_message(&mut self, id: Id) {
        if let Some(message) = self
            .displays
            .get_mut(&id)
            .and_then(|display| display.message.as_mut())
        {
            message.old = true;
        }
    }

    /// A key takes the message away. One that covers only the status line stays for its time, or until there is something else to see.
    pub fn pass_message(&mut self, id: Id) {
        if !self.in_status_line(id) {
            self.take_message(id);
        }
    }

    /// Whether messages take the place of the status line, and nothing more.
    pub fn in_status_line(&self, id: Id) -> bool {
        self.displays
            .get(&id)
            .is_some_and(|display| display.hard.is_none())
            && self.status_row(id).is_some()
    }

    pub fn take_message(&mut self, id: Id) {
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.message.is_some())
        else {
            return;
        };
        display.message = None;
        display.dirty = true;
    }

    pub fn tell_all(&mut self, text: &str) {
        let ids: Vec<Id> = self
            .displays
            .values()
            .filter(|display| !display.ending)
            .map(|display| display.id)
            .collect();
        for id in ids {
            self.tell(id, text);
        }
    }

    /// Run a command after a time without keys.
    pub fn watch_idle(&mut self, id: Id) {
        let Some((seconds, _)) = self.settings.idle else {
            return;
        };
        self.timers.retain(|_, timer| *timer != Timer::Idle(id));
        self.after(Duration::from_secs(seconds), Timer::Idle(id));
    }

    pub fn is_idle(&mut self, id: Id) {
        let Some((_, action)) = self.settings.idle.clone() else {
            return;
        };
        if self.displays.get(&id).is_none_or(|display| display.ending) {
            return;
        }
        let context = self.context_of(id);
        self.act(&context, &action);
    }

    /// Show nothing, or what a program draws, until the next key.
    pub fn blank(&mut self, id: Id) {
        let words = self.settings.blanker.clone();
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.blanker.is_none())
        else {
            return;
        };
        let (w, h) = (display.w, display.h);
        // A paste or a move of the mouse would bring the windows back by its first byte, and type the rest.
        display.send_raw(&[MOUSE_OFF, b"\x1b[?2004l\x1b[m\x1b[H\x1b[2J\x1b[?25l"].concat());
        (display.shown, display.mouse_now, display.pressed) = (None, 0, None);
        display.blanker = Some(None);
        if words.is_empty() {
            return;
        }
        let folder = self.folder.clone();
        let Ok((master, pid, _)) = self.start_program(&words, &[], &folder, (w, h), true, None)
        else {
            return;
        };
        if self
            .poller
            .add(
                master.as_fd(),
                crate::server::BLANKER | u64::from(id),
                Interest::Read,
            )
            .is_err()
        {
            return;
        }
        if let Some(display) = self.displays.get_mut(&id) {
            display.blanker = Some(Some((master, pid)));
        }
    }

    /// Pass on what the blanker draws.
    pub fn read_blanker(&mut self, id: Id) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let Some(Some((master, _))) = &mut display.blanker else {
            return;
        };
        let mut buffer = [0; 1 << 13];
        let (used, there) = bu_mux::program::read(master, &mut buffer);
        if !there {
            let _ = self.poller.remove(master.as_fd());
        }
        // A terminal that is slower than the program misses some of it.
        if used > 0 && display.peer.waiting() < 1 << 18 {
            display.offer(&buffer[..used]);
        }
    }

    /// Its number can be that of another program from now on.
    pub fn blanker_ended(&mut self, ended: i32) -> bool {
        let found = self.displays.values_mut().find_map(|display| {
            display
                .blanker
                .as_mut()?
                .as_mut()
                .map(|(_, pid)| pid)
                .filter(|pid| **pid == ended)
        });
        found.map(|pid| *pid = 0).is_some()
    }

    pub fn unblank(&mut self, id: Id) -> bool {
        let Some(blanker) = self
            .displays
            .get_mut(&id)
            .and_then(|display| display.blanker.take())
        else {
            return false;
        };
        if let Some((master, pid)) = blanker {
            let _ = self.poller.remove(master.as_fd());
            if pid > 1 {
                let _ = bu_sys::signal::kill(pid, bu_sys::signal::SIGHUP);
            }
        }
        if let Some(display) = self.displays.get_mut(&id) {
            (display.shown, display.dirty) = (None, true);
        }
        true
    }
}

impl Display {
    /// The number of colors that the terminal has.
    pub fn colors(&self) -> u32 {
        self.terminal.colors
    }

    /// Take a text out of the title or the status line of the terminal.
    pub fn hide_title(&mut self) {
        if self.hard_shown.is_empty() {
            return;
        }
        self.hard_shown.clear();
        if let Some([_, _, clear]) = self.hard.clone() {
            self.send_raw(&clear);
        }
    }

    /// The terminal is the session's from here on.
    pub fn enter(&mut self) {
        let mut out = self.terminal.enter.clone();
        out.extend_from_slice(
            format!("\x1b[?1h\x1b=\x1b[m\x1b(B\x1b[1;{}r\x1b[H\x1b[2J", self.h).as_bytes(),
        );
        self.shown = None;
        (self.mouse_now, self.pressed) = (0, None);
        self.hard_shown.clear();
        self.send_raw(&out);
    }

    /// Give the terminal back as it was. What was on it stays, if it has no other screen.
    pub fn leave_bytes(&self) -> Vec<u8> {
        let mut out = b"\x1b[r\x1b[m".to_vec();
        // While nothing is known of what it shows, any mode could be set.
        let could = |has: fn(&Screen) -> bool| self.shown.as_ref().is_none_or(has);
        if self.terminal.can(terminal::MOUSE) && could(|shown| shown.mouse != 0) {
            out.extend_from_slice(MOUSE_OFF);
        }
        if could(|shown| shown.pastes) {
            out.extend_from_slice(b"\x1b[?2004l");
        }
        if self.terminal.can(terminal::CURSOR_STYLE) && could(|shown| shown.shape != 0) {
            out.extend_from_slice(b"\x1b[0 q");
        }
        if could(|shown| shown.cursor.is_none()) {
            out.extend_from_slice(b"\x1b[?25h");
        }
        if let Some([_, _, clear]) = self.hard.as_ref().filter(|_| !self.hard_shown.is_empty()) {
            out.extend_from_slice(clear);
        }
        out.extend_from_slice(format!("\x1b[?1l\x1b>\x1b[{};1H\r\n", self.h).as_bytes());
        out.extend_from_slice(&self.terminal.leave);
        out
    }
}
