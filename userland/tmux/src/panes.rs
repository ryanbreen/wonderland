//! Panes and the programs in them, and how panes share a window.
use crate::{
    history::{self, History},
    jobs::For,
    layout::{self, Names},
    model::{now, End, Pane, Place, Server, Target},
    options::Value,
    queue::Timer,
    server::PANE,
    text,
};
use bu_sys::{events::Interest, terminal::Winsize};
use libvt::{Notice, TermEmu};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::process::CommandExt,
    },
    process::Command,
    time::{Duration, Instant},
};

/// How the program of a new pane starts.
#[derive(Clone, Default)]
pub struct Start {
    pub command: Vec<String>,
    pub path: Option<String>,
    pub environment: Vec<(String, String)>,
}

/// What no pane may have waiting for its program.
const MOST: usize = 1 << 26;

pub const HOST_CELL: (usize, usize) = (16, 32);

impl Server {
    pub fn names(&self, window: u32) -> Names {
        match self.text(Place { window: Some(window), ..Place::default() }, "pane-border-status") { "top" => Names::Top, "bottom" => Names::Bottom, _ => Names::Off }
    }

    /// Make a pane with a program in it. It belongs to a window, but has no place there yet.
    pub fn new_pane(&mut self, session: u32, window: u32, size: (usize, usize), start: &Start) -> Result<u32, String> {
        let place = Place { session: Some(session), window: Some(window), pane: None };
        // The program in a popup is in no list, so it takes no number.
        let popup = window == crate::menu::NOWHERE;
        let id = if popup { 1 << 31 | self.counted() as u32 } else { self.next[2] };
        let limit = self.number(place, "history-limit") as usize;
        let shell = self.shell(place);
        let default = self.text(place, "default-command").to_owned();
        let command = if start.command.is_empty() && !default.is_empty() { vec![default] } else { start.command.clone() };
        let own_path = self.sessions.get(&session).map(|session| session.path.clone()).unwrap_or_default();
        let empty = command.len() == 1 && command[0].is_empty();
        let path = start.path.clone().unwrap_or(own_path);
        let mut pane = Pane {
            id, window, pid: 0, terminal: None, tty: String::new(), vt: TermEmu::new_pane(size.0, size.1), history: History { limit, ..History::default() },
            options: Default::default(), path, command: if start.command.is_empty() { Vec::new() } else { command.clone() }, shell, title: self.host.clone(),
            reported_path: String::new(), modes: Vec::new(), search: None, ended: None, dead_since: 0, input_off: false, pipe: None,
            waiting: VecDeque::new(), writes: false, x: 0, y: 0, unseen: false, used: 0, resize_due: false, typed: false, focused: false, empty,
        };
        if !empty {
            self.launch(&mut pane, session, &command, &start.environment).map_err(|error| format!("create pane failed: {error}"))?;
        }
        pane.vt.set_outside_colors(self.outside_colors(window));
        if !popup { self.next[2] += 1; }
        self.panes.insert(id, pane);
        self.settle_pane(id);
        Ok(id)
    }

    pub fn shell(&self, place: Place) -> String {
        let shell = self.text(place, "default-shell");
        if shell.starts_with('/') { shell.to_owned() } else { "/bin/sh".to_owned() }
    }

    fn launch(&mut self, pane: &mut Pane, session: u32, command: &[String], environment: &[(String, String)]) -> Result<(), String> {
        let failed = |error: io::Error| bu_diag::file_error(&error).to_string();
        let os = |text: &str| bu_sys::os_string(text::to_bytes(text));
        let (master, slave) = bu_sys::process::terminal_pair().map_err(failed)?;
        let (w, h) = pane.size();
        bu_sys::terminal::set_window_size(master.as_fd(), &winsize(w, h)).map_err(failed)?;
        // One erase of the terminal's own line editor takes a whole character.
        let _ = bu_sys::set_utf8_input(slave.as_fd(), true);
        let name = pane.shell.rsplit('/').next().unwrap_or("sh").to_owned();
        let popup = pane.window == crate::menu::NOWHERE;
        let mut child = match command {
            // The shell of a window is a login shell.
            [] => { let mut child = Command::new(&pane.shell); child.arg0(if popup { name } else { format!("-{name}") }); child }
            [line] => { let mut child = Command::new(&pane.shell); child.arg0(&name).arg("-c").arg(os(line)); child }
            [program, rest @ ..] => { let mut child = Command::new(os(program)); child.args(rest.iter().map(|word| os(word))); child }
        };
        child.env_clear();
        for (name, value) in self.environment_for(Some(session)) { child.env(os(&name), os(&value)); }
        child.env("SHELL", &pane.shell);
        if !popup { child.env("TMUX_PANE", format!("%{}", pane.id)); }
        for (name, value) in environment { child.env(os(name), os(value)); }
        let home = self.environment.get("HOME").unwrap_or("/").to_owned();
        let folder = [&pane.path, &home].into_iter().find(|folder| std::path::Path::new(folder).is_dir()).cloned().unwrap_or_else(|| "/".to_owned());
        child.current_dir(os(&folder)).env("PWD", os(&folder));
        let tty = bu_sys::identity::session::terminal_name(slave.as_raw_fd());
        bu_sys::launch::give_terminal(&mut child, slave, [true; 3]).map_err(failed)?;
        bu_sys::launch::new_session(&mut child, false);
        // The server itself waits for its signals.
        bu_sys::launch::ordinary(&mut child, 0, None);
        bu_sys::launch::controlling_stdout(&mut child);
        let started = child.spawn().map_err(failed)?;
        drop(child);
        bu_sys::nonblocking(master.as_fd()).map_err(failed)?;
        self.poller.add(master.as_fd(), PANE | u64::from(pane.id), Interest::Read).map_err(failed)?;
        pane.pid = started.id() as i32;
        pane.tty = tty.map(|name| std::path::Path::new("/dev").join(name).display().to_string()).unwrap_or_default();
        pane.terminal = Some(master);
        Ok(())
    }

    /// Put another program in a pane whose own has ended, or, `kill`, has not.
    pub fn respawn(&mut self, target: &Target, start: &Start, kill: bool) -> Result<(), String> {
        let (Some(id), Some(session)) = (target.pane, target.session) else { return Err("no current target".to_owned()) };
        let Some(mut pane) = self.panes.remove(&id) else { return Ok(()) };
        if pane.terminal.is_some() {
            if !kill {
                let place = target.index.map(|index| format!("{}:{index}", self.sessions[&session].name)).unwrap_or_default();
                self.panes.insert(id, pane);
                return Err(format!("respawn pane failed: pane {place}.{} still active", self.pane_number(id)));
            }
            self.close_terminal(&mut pane);
        }
        let (w, h) = pane.size();
        if !start.command.is_empty() { pane.command = start.command.clone(); }
        if let Some(path) = &start.path { pane.path = path.clone(); }
        (pane.ended, pane.modes, pane.empty, pane.input_off) = (None, Vec::new(), false, false);
        pane.vt = TermEmu::new_pane(w, h);
        let default = self.text(Place { session: Some(session), ..Place::default() }, "default-command").to_owned();
        let command = if pane.command.is_empty() && !default.is_empty() { vec![default] } else { pane.command.clone() };
        let result = self.launch(&mut pane, session, &command, &start.environment);
        let window = pane.window;
        self.panes.insert(id, pane);
        self.settle_pane(id);
        self.redraw_window(window);
        result.map_err(|error| format!("respawn pane failed: {error}"))
    }

    /// Let a program go: its terminal hangs up.
    fn close_terminal(&mut self, pane: &mut Pane) {
        if let Some(terminal) = pane.terminal.take() {
            let _ = self.poller.remove(terminal.as_fd());
            drop(terminal);
            if pane.ended.is_none() { let _ = bu_sys::signal::kill(pane.pid, bu_sys::signal::SIGHUP); }
        }
        (pane.waiting, pane.writes) = (VecDeque::new(), false);
    }

    /// What the options of a pane say about its terminal.
    pub fn settle_pane(&mut self, id: u32) {
        let place = self.place_of_pane(id);
        let (alternate, keeps) = (self.flag(place, "alternate-screen"), self.flag(place, "scroll-on-clear"));
        if let Some(pane) = self.panes.get_mut(&id) { pane.vt.allow(alternate, keeps); }
    }

    /// The colors of the terminals that show a window, for programs that ask.
    pub fn outside_colors(&self, window: u32) -> [Option<libvt::Color>; 2] {
        let sessions = self.links_of(window);
        let shows = |client: &&crate::client::Client| client.session.is_some_and(|id| sessions.iter().any(|&(own, _)| own == id));
        self.clients.values().filter(shows).map(|client| client.terminal.outside).find(|colors| colors[0].is_some()).unwrap_or_default()
    }

    /// Text for the program in a pane.
    pub fn write_pane(&mut self, id: u32, bytes: &[u8]) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let Some(terminal) = &mut pane.terminal else { return };
        let mut rest = bytes;
        while pane.waiting.is_empty() && !rest.is_empty() {
            match terminal.write(rest) {
                Ok(0) => break,
                Ok(count) => rest = &rest[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if pane.waiting.len() + rest.len() <= MOST { pane.waiting.extend(rest); }
        watch(&mut self.poller, pane);
    }

    /// The program can read again.
    pub fn flush_pane(&mut self, id: u32) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let Some(terminal) = &mut pane.terminal else { return };
        while !pane.waiting.is_empty() {
            match terminal.write(pane.waiting.as_slices().0) {
                Ok(count) if count > 0 => { pane.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        watch(&mut self.poller, pane);
    }

    /// Take what a program wrote. Whether its terminal still is there.
    pub fn read_pane(&mut self, id: u32) -> bool {
        let Some(terminal) = self.panes.get_mut(&id).and_then(|pane| pane.terminal.as_mut()) else { return false };
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.resize(32768, 0);
        // A program gets a turn like all others, whatever it writes.
        let mut there = true;
        let mut used = 0;
        while used < buffer.len() {
            match terminal.read(&mut buffer[used..]) {
                Ok(0) => { there = false; break; }
                Ok(count) => used += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => { there = error.kind() == io::ErrorKind::WouldBlock; break; }
            }
        }
        if used > 0 { self.feed_pane(id, &buffer[..used]); }
        self.buffer = buffer;
        if !there { self.terminal_closed(id); }
        there
    }

    /// Show text in a pane, as if its program wrote it.
    pub fn feed_pane(&mut self, id: u32, bytes: &[u8]) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let window = pane.window;
        // A few bytes clear a whole screen, which goes to the history. So the history takes them often.
        for part in bytes.chunks(512) {
            pane.vt.feed(part);
            pane.history.drain(&mut pane.vt);
        }
        let replies: Vec<u8> = pane.vt.replies.drain(..).collect();
        let mut notices = pane.vt.notices();
        // Many bells at once are one.
        let mut rang = false;
        notices.retain(|notice| *notice != Notice::Bell || !std::mem::replace(&mut rang, true));
        let pipe = pane.pipe;
        if !replies.is_empty() { self.write_pane(id, &replies); }
        if let Some(pipe) = pipe.filter(|pipe| self.jobs.get(pipe).is_some_and(|job| job.input.is_some())) { self.feed_job(pipe, bytes); }
        for notice in notices { self.heed(id, notice); }
        if window == crate::menu::NOWHERE {
            if let Some(client) = self.client_of_popup(id).and_then(|id| self.clients.get_mut(&id)) { client.dirty = true; }
            return;
        }
        let Some(own) = self.windows.get_mut(&window) else { return };
        own.activity = now();
        own.heard = Instant::now();
        let naming = own.naming;
        if !naming { own.naming = true; }
        let shown = own.layout.find(id).is_some();
        if !naming && self.flag(Place { window: Some(window), ..Place::default() }, "automatic-rename") { self.after(Duration::from_millis(500), Timer::Rename(window)); }
        else if !naming { if let Some(own) = self.windows.get_mut(&window) { own.naming = false; } }
        let mut seen = false;
        let typed = self.panes.get_mut(&id).is_some_and(|pane| std::mem::take(&mut pane.typed));
        if shown {
            for client in self.clients.values_mut() {
                if client.session.and_then(|id| self.sessions.get(&id)).and_then(|session| session.window()) != Some(window) { continue; }
                (client.dirty, seen) = (true, true);
                // The echo of a key is not held back by what another pane writes.
                if typed { (client.busy, client.draw_due) = (false, false); }
            }
        }
        if let Some(pane) = self.panes.get_mut(&id) { pane.unseen = !seen || !pane.modes.is_empty(); }
        self.alert(window, Alert::Activity);
    }

    /// Do what a program asked of its terminal.
    fn heed(&mut self, id: u32, notice: Notice) {
        let place = self.place_of_pane(id);
        let Some(window) = place.window else { return };
        match notice {
            Notice::Bell => self.alert(window, Alert::Bell),
            Notice::Title(title) => {
                if self.flag(place, "allow-set-title") { self.set_title(id, &short(&title)); }
            }
            Notice::Name(name) => {
                if !self.flag(place, "allow-rename") { return; }
                let name = short(&name);
                let Some(own) = self.windows.get_mut(&window) else { return };
                if name.is_empty() { own.options.unset("automatic-rename"); return; }
                own.options.set("automatic-rename", Value::Number(0));
                self.name_window(window, &name);
            }
            Notice::Path(path) => {
                let path = short(&path);
                // No terminal and no shell gets a control from it.
                if path.contains(char::is_control) { return; }
                if let Some(pane) = self.panes.get_mut(&id) { pane.reported_path = path; }
                self.redraw_window(window);
            }
            Notice::Clipboard(data, which, bell) => self.program_clipboard(id, &data, &which, bell),
            Notice::ColorName(which, name) => {
                let Some(value) = crate::cell::named_by_program(&text::from_bytes(&name).to_ascii_lowercase()) else { return };
                if let Some(pane) = self.panes.get_mut(&id) { pane.vt.feed(format!("\x1b]{which};#{value:06x}\x07").as_bytes()); }
            }
            Notice::Outside(bytes) => {
                let allowed = match self.text(place, "allow-passthrough") { "all" => true, "on" => self.windows.get(&window).is_some_and(|window| window.shows(id)), _ => false };
                if !allowed { return; }
                for client in self.clients.values_mut() {
                    if client.session.and_then(|id| self.sessions.get(&id)).and_then(|session| session.window()) == Some(window) { client.send_raw(&bytes); }
                }
            }
            Notice::ForgetHistory => if let Some(pane) = self.panes.get_mut(&id) { pane.history.clear(); },
        }
    }

    pub fn set_title(&mut self, id: u32, title: &str) {
        let title = text::clean(title);
        let Some(pane) = self.panes.get_mut(&id).filter(|pane| pane.title != title) else { return };
        pane.title = title;
        self.redraw_pane(id);
        if let Some(target) = self.target_with(id) { self.notify("pane-title-changed", target); }
    }

    fn terminal_closed(&mut self, id: u32) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        if let Some(terminal) = &pane.terminal { let _ = self.poller.remove(terminal.as_fd()); }
        if pane.ended.is_none() {
            if let Ok(Some((_, status))) = bu_sys::shell::wait(pane.pid, false, false) { pane.ended = Some(crate::server::end_of(status)); }
        }
        if pane.ended.is_some() { self.pane_ended(id); } else { let pid = pane.pid; self.after(Duration::from_millis(200), Timer::Gone(id, pid)); }
    }

    /// The program of a pane has ended, and all that it wrote is here.
    pub fn pane_ended(&mut self, id: u32) {
        if self.panes.get(&id).is_some_and(|pane| pane.window == crate::menu::NOWHERE) {
            if let Some(mut pane) = self.panes.remove(&id) {
                self.close_terminal(&mut pane);
                self.panes.insert(id, pane);
            }
            return self.popup_ended(id);
        }
        let place = self.place_of_pane(id);
        let Some(pane) = self.panes.get(&id).filter(|pane| pane.terminal.is_some()) else { return };
        let end = pane.ended.unwrap_or(End::Unknown);
        let keeps = match self.text(place, "remain-on-exit") { "on" => true, "failed" => end != End::Status(0), _ => false };
        let target = self.target_with(id).unwrap_or_default();
        let Some(mut pane) = self.panes.remove(&id) else { return };
        self.close_terminal(&mut pane);
        pane.dead_since = now();
        if !keeps {
            self.panes.insert(id, pane);
            self.notify("pane-exited", target);
            return self.remove_pane(id);
        }
        self.panes.insert(id, pane);
        let context = crate::format::Context::of(target);
        let words = self.text(place, "remain-on-exit-format").to_owned();
        let words = self.expand(&context, &words);
        if let Some(pane) = self.panes.get_mut(&id).filter(|_| !words.is_empty()) {
            let (_, h) = pane.size();
            // It stands in the last row, below what the program left.
            pane.vt.feed(format!("\x1b[r\x1b[{h};1H\n").as_bytes());
            pane.vt.feed(&text::to_bytes(&text::first_columns(&words, pane.size().0).replace(|c: char| c.is_control(), "")));
            pane.vt.feed(b"\x1b[?25l");
            pane.history.drain(&mut pane.vt);
        }
        self.redraw_pane(id);
        self.notify("pane-died", target);
    }

    /// Take a pane away, and its window if it was the last one.
    pub fn remove_pane(&mut self, id: u32) {
        let Some(window) = self.panes.get(&id).map(|pane| pane.window) else { return };
        let is_last = self.windows.get(&window).is_none_or(|window| window.panes.len() <= 1);
        if is_last { return self.kill_window(window); }
        self.take_pane(id);
        self.drop_pane(id);
    }

    /// Forget a pane that no window has.
    pub fn drop_pane(&mut self, id: u32) {
        let Some(mut pane) = self.panes.remove(&id) else { return };
        self.close_terminal(&mut pane);
        if let Some(pipe) = pane.pipe { self.end_pipe(pipe); }
        if self.marked.is_some_and(|marked| marked.pane == Some(id)) { self.marked = None; }
    }

    /// Take a pane out of its window, which has others.
    pub fn take_pane(&mut self, id: u32) {
        let Some(window) = self.panes.get(&id).map(|pane| pane.window) else { return };
        self.unzoom(window);
        let Some(own) = self.windows.get_mut(&window) else { return };
        let at = own.panes.iter().position(|&pane| pane == id).unwrap_or(0);
        own.panes.retain(|&pane| pane != id);
        own.last.retain(|&pane| pane != id);
        own.layout.remove(id);
        if own.active == id {
            let next = own.last.pop().unwrap_or_else(|| own.panes[at.saturating_sub(1).min(own.panes.len() - 1)]);
            own.active = next;
            self.used_pane(next);
            self.focus_changed(window);
            if let Some((session, _)) = self.home_of(window) { let target = self.target_of(session); self.notify("window-pane-changed", target); }
        }
        self.fit(window);
        self.layout_changed(window);
    }

    pub fn used_pane(&mut self, id: u32) {
        let count = self.counted();
        if let Some(pane) = self.panes.get_mut(&id) { (pane.used, pane.unseen) = (count, false); }
    }

    /// Make a pane the active one. Whether it was not.
    pub fn select_pane(&mut self, id: u32) -> bool {
        let Some(window) = self.panes.get(&id).and_then(|pane| self.windows.get_mut(&pane.window)) else { return false };
        if window.active == id { return false; }
        let before = window.active;
        window.last.retain(|&pane| pane != id && pane != before);
        window.last.push(before);
        window.active = id;
        let window = window.id;
        self.used_pane(id);
        self.focus_changed(window);
        self.redraw_window(window);
        if let Some(target) = self.target_with(id) { self.notify("window-pane-changed", target); }
        true
    }

    /// Give each pane of a window its place and size.
    pub fn fit(&mut self, window: u32) {
        let names = self.names(window);
        let Some(own) = self.windows.get(&window) else { return };
        let mut places = Vec::new();
        cells(&own.layout, &mut |id, cell| {
            places.push((id, cell.x, inside(cell, own.h, names)));
        });
        for (id, x, (y, w, h)) in places {
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            (pane.x, pane.y) = (x, y);
            if pane.size() != (w, h) {
                history::resize(&mut pane.vt, &mut pane.history, w, h);
                pane.resize_due = true;
            }
        }
        let all: Vec<u32> = self.windows.get(&window).map(|own| own.panes.clone()).unwrap_or_default();
        for pane in all { self.fit_modes(pane); }
        self.redraw_window(window);
    }

    /// Tell the programs of their new sizes. This comes once after all changes of a turn.
    pub fn tell_sizes(&mut self) {
        for pane in self.panes.values_mut().filter(|pane| pane.resize_due) {
            pane.resize_due = false;
            let (w, h) = pane.size();
            if let Some(terminal) = &pane.terminal { let _ = bu_sys::terminal::set_window_size(terminal.as_fd(), &winsize(w, h)); }
        }
    }

    pub fn resize_window(&mut self, id: u32, w: usize, h: usize) {
        let names = self.names(id);
        let Some(window) = self.windows.get_mut(&id) else { return };
        if (window.w, window.h) == (w, h) { return; }
        (window.w, window.h) = (w, h);
        if let Some(full) = &mut window.unzoomed { full.resize(w, h, names); }
        window.layout.resize(w, h, names);
        self.fit(id);
        if let Some((session, _)) = self.home_of(id) {
            let target = Target { window: Some(id), ..self.target_of(session) };
            self.notify("window-resized", target);
        }
        self.layout_changed(id);
    }

    pub fn layout_changed(&mut self, window: u32) {
        let Some((session, index)) = self.home_of(window) else { return };
        let pane = self.windows.get(&window).map(|window| window.active);
        self.notify("window-layout-changed", Target { session: Some(session), index: Some(index), window: Some(window), pane });
    }

    pub fn zoom(&mut self, pane: u32) {
        let Some(window) = self.panes.get(&pane).and_then(|pane| self.windows.get_mut(&pane.window)) else { return };
        if window.zoomed() || window.panes.len() < 2 { return; }
        let (id, w, h) = (window.id, window.w, window.h);
        window.unzoomed = Some(std::mem::replace(&mut window.layout, layout::Cell::pane(pane, w, h)));
        self.select_pane(pane);
        self.fit(id);
        self.layout_changed(id);
    }

    /// Show all panes again. Whether one had the window.
    pub fn unzoom(&mut self, window: u32) -> bool {
        let Some(own) = self.windows.get_mut(&window) else { return false };
        let Some(full) = own.unzoomed.take() else { return false };
        own.layout = full;
        self.fit(window);
        self.layout_changed(window);
        true
    }

    /// Split the place of a pane. `size` is that of the new one.
    pub fn split(&mut self, beside: u32, start: &Start, session: u32, wish: &Split) -> Result<u32, String> {
        let window = self.panes.get(&beside).map(|pane| pane.window).ok_or("can't find pane")?;
        self.make_room(beside, self.next[2], wish)?;
        // The program finds its size as soon as it looks.
        let names = self.names(window);
        let cell = self.windows.get(&window).and_then(|own| {
            let zoomed = layout::Cell::pane(self.next[2], own.w, own.h);
            Some(inside(if wish.zooms { &zoomed } else { own.layout.find(self.next[2])? }, own.h, names))
        });
        let size = cell.map_or((1, 1), |(_, w, h)| (w, h));
        let id = match self.new_pane(session, window, size, start) {
            Ok(id) => id,
            Err(message) => {
                let next = self.next[2];
                if let Some(window) = self.windows.get_mut(&window) { window.layout.remove(next); }
                self.fit(window);
                return Err(message);
            }
        };
        self.put_pane(id, beside, wish);
        Ok(id)
    }

    /// Change the layout for a pane that comes.
    pub fn make_room(&mut self, beside: u32, new: u32, wish: &Split) -> Result<(), String> {
        let window = self.panes.get(&beside).map(|pane| pane.window).ok_or("can't find pane")?;
        self.unzoom(window);
        let names = self.names(window);
        let own = self.windows.get_mut(&window).ok_or("can't find window")?;
        let mut layout = own.layout.clone();
        layout.split(beside, new, wish.way, wish.size, wish.before, wish.whole, names).ok_or("no space for new pane")?;
        own.layout = layout;
        Ok(())
    }

    /// Put a pane that the layout has already among the others.
    pub fn put_pane(&mut self, id: u32, beside: u32, wish: &Split) {
        let Some(window) = self.panes.get(&beside).map(|pane| pane.window) else { return };
        let Some(own) = self.windows.get_mut(&window) else { return };
        let near = own.panes.iter().position(|&pane| pane == beside).unwrap_or(0);
        let at = match (wish.whole, wish.before) { (true, true) => 0, (true, false) => own.panes.len(), (false, true) => near, (false, false) => near + 1 };
        own.panes.insert(at, id);
        if let Some(pane) = self.panes.get_mut(&id) { pane.window = window; }
        self.fit(window);
        self.layout_changed(window);
    }

    /// The group in front of a pane's terminal.
    fn foreground(&self, id: u32) -> Option<i32> {
        let terminal = self.panes.get(&id)?.terminal.as_ref()?;
        Some(bu_sys::shell::foreground_group(terminal.as_raw_fd())).filter(|&group| group > 0)
    }

    /// The name of the program in front.
    pub fn current_command(&self, id: u32) -> Option<String> {
        let group = self.foreground(id)?;
        let line = bu_proc::Proc::new("/").text(format!("{group}/cmdline")).ok()?;
        let word = line.split(|&byte| byte == 0).next().filter(|word| !word.is_empty())?;
        Some(program(&text::from_bytes(word)))
    }

    /// The name of what a pane was started with.
    pub fn first_command(&self, id: u32) -> String {
        self.panes.get(&id).map(|pane| program(pane.command.first().map_or(&pane.shell, |command| command))).unwrap_or_default()
    }

    /// The name for a window that this pane begins.
    pub fn first_name(&self, id: u32) -> String {
        let default = self.text(self.place_of_pane(id), "default-command");
        match self.panes.get(&id) { Some(pane) if pane.command.is_empty() && !default.is_empty() => program(default), _ => self.first_command(id) }
    }

    pub fn current_path(&self, id: u32) -> Option<String> {
        let own = self.panes.get(&id)?;
        let read = |pid: i32| bu_proc::Proc::new("/").read_link(format!("{pid}/cwd")).ok();
        let path = self.foreground(id).and_then(read).or_else(|| read(own.pid).filter(|_| own.terminal.is_some()));
        path.map(|path| path.to_string_lossy().into_owned())
    }

    pub fn name_window(&mut self, window: u32, name: &str) {
        let name = text::clean(name);
        let Some(own) = self.windows.get_mut(&window) else { return };
        own.name = name;
        self.redraw_window(window);
        if let Some((session, index)) = self.home_of(window) {
            let pane = self.windows.get(&window).map(|window| window.active);
            self.notify("window-renamed", Target { session: Some(session), index: Some(index), window: Some(window), pane });
        }
    }

    /// Give a window the name of the program in it.
    pub fn check_name(&mut self, window: u32) {
        let place = Place { window: Some(window), ..Place::default() };
        let Some(own) = self.windows.get_mut(&window) else { return };
        own.naming = false;
        let pane = own.active;
        if !self.flag(place, "automatic-rename") { return; }
        let Some(target) = self.target_with(pane) else { return };
        let format = self.text(place, "automatic-rename-format").to_owned();
        let name = self.expand(&crate::format::Context::of(target), &format);
        if self.windows.get(&window).is_some_and(|own| own.name != text::clean(&name)) { self.name_window(window, &name); }
    }

    /// Something happened in a window that someone may want to know.
    pub fn alert(&mut self, window: u32, kind: Alert) {
        let place = Place { window: Some(window), ..Place::default() };
        let (monitor, action, visual, hook, word) = match kind {
            Alert::Bell => ("monitor-bell", "bell-action", "visual-bell", "alert-bell", "Bell"),
            Alert::Activity => ("monitor-activity", "activity-action", "visual-activity", "alert-activity", "Activity"),
            Alert::Silence => ("monitor-silence", "silence-action", "visual-silence", "alert-silence", "Silence"),
        };
        if !self.flag(place, monitor) { return; }
        for (id, index) in self.links_of(window) {
            let Some(session) = self.sessions.get_mut(&id) else { continue };
            let current = session.current == index;
            let watched = current && self.clients.values().any(|client| client.session == Some(id));
            let Some(link) = session.windows.get_mut(&index) else { continue };
            let flag = match kind { Alert::Bell => &mut link.bell, Alert::Activity => &mut link.activity, Alert::Silence => &mut link.silence };
            let known = *flag;
            if (kind != Alert::Bell && current) || known && kind != Alert::Bell { continue; }
            if !watched && !current { *flag = true; }
            let own = Place { session: Some(id), window: Some(window), pane: None };
            let does = match self.text(own, action) { "any" => true, "current" => current, "other" => !current, _ => false };
            let visual = self.text(own, visual).to_owned();
            if !known { self.redraw_session(id); }
            let pane = self.windows.get(&window).map(|window| window.active);
            self.notify(hook, Target { session: Some(id), index: Some(index), window: Some(window), pane });
            if !does { continue; }
            let clients: Vec<u32> = self.attached(id).filter(|client| !client.control).map(|client| client.id).collect();
            for client in clients {
                if visual != "on" { if let Some(client) = self.clients.get_mut(&client) { (client.rings, client.dirty) = (true, true); } }
                if visual != "off" {
                    let text = if current { format!("{word} in current window") } else { format!("{word} in window {index}") };
                    self.show_message(client, &text, None, false);
                }
            }
        }
    }

    /// Wait until a window is silent for the time that its option names.
    pub fn watch_silence(&mut self, window: u32) {
        let seconds = self.number(Place { window: Some(window), ..Place::default() }, "monitor-silence");
        let Some(own) = self.windows.get(&window).filter(|_| seconds > 0) else { return };
        let (limit, quiet) = (Duration::from_secs(seconds as u64), own.heard.elapsed());
        if quiet >= limit {
            self.alert(window, Alert::Silence);
            self.after(limit, Timer::Silence(window));
        } else {
            self.after(limit - quiet, Timer::Silence(window));
        }
    }

    /// Tell programs that want to know which pane has the focus.
    pub fn focus_changed(&mut self, window: u32) {
        if !self.flag(Place::default(), "focus-events") { return; }
        let seen = self.clients.values().any(|client| {
            client.focused && client.session.and_then(|id| self.sessions.get(&id)).and_then(|session| session.window()) == Some(window)
        });
        let Some(own) = self.windows.get(&window) else { return };
        let (active, panes) = (own.active, own.panes.clone());
        for id in panes {
            let focused = seen && id == active;
            let Some(pane) = self.panes.get_mut(&id).filter(|pane| pane.focused != focused) else { continue };
            pane.focused = focused;
            pane.vt.focus(focused);
            let replies: Vec<u8> = pane.vt.replies.drain(..).collect();
            if !replies.is_empty() { self.write_pane(id, &replies); }
            if let Some(target) = self.target_with(id) { self.notify(if focused { "pane-focus-in" } else { "pane-focus-out" }, target); }
        }
    }

    /// Connect a pane with a shell command. `streams` says what the command reads and what it writes to the pane.
    pub fn pipe(&mut self, target: &Target, command: &str, streams: (bool, bool)) -> Result<(), String> {
        let Some(id) = target.pane else { return Ok(()) };
        let job = self.start_job(command, target.session, None, streams, For::Pipe(id, streams.1)).map_err(|error| bu_diag::file_error(&error).to_string())?;
        if let Some(pane) = self.panes.get_mut(&id) { pane.pipe = Some(job); }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Alert {
    Bell,
    Activity,
    Silence,
}

/// Where a new pane goes.
pub struct Split {
    pub way: layout::Way,
    pub size: Option<usize>,
    pub before: bool,
    /// Beside all other panes, not only one.
    pub whole: bool,
    /// It has the whole window at once.
    pub zooms: bool,
}

/// A title, a name, or a path that a program sets. It is drawn again and again, so it has an end.
fn short(bytes: &[u8]) -> String { text::from_bytes(&bytes[..bytes.len().min(1 << 16)]) }

fn watch(poller: &mut bu_sys::events::Poller, pane: &mut Pane) {
    let writes = !pane.waiting.is_empty();
    if writes == pane.writes { return; }
    pane.writes = writes;
    if let Some(terminal) = &pane.terminal {
        let _ = poller.change(terminal.as_fd(), PANE | u64::from(pane.id), if writes { Interest::Both } else { Interest::Read });
    }
}

pub fn winsize(w: usize, h: usize) -> Winsize {
    let short = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    Winsize { ws_row: short(h), ws_col: short(w), ws_xpixel: short(w * HOST_CELL.0), ws_ypixel: short(h * HOST_CELL.1) }
}

/// The first row of a pane in its cell, and its size, without the row that has its name.
fn inside(cell: &layout::Cell, window_h: usize, names: Names) -> (usize, usize, usize) {
    let (mut y, mut h) = (cell.y, cell.h);
    let at_edge = match names { Names::Off => false, Names::Top => cell.y == 0, Names::Bottom => cell.y + cell.h == window_h };
    if at_edge && h > 1 {
        h -= 1;
        if names == Names::Top { y += 1; }
    }
    (y, cell.w.max(1), h.max(1))
}

/// Go through the panes of a layout.
pub fn cells(cell: &layout::Cell, each: &mut dyn FnMut(u32, &layout::Cell)) {
    match &cell.kind {
        layout::Kind::Pane(id) => each(*id, cell),
        layout::Kind::Group(_, inside) => for cell in inside { cells(cell, each); },
    }
}

/// The name of a program from the start of a shell command, or from its path.
pub fn program(command: &str) -> String {
    let mut rest = command.trim_start_matches(['"', ' ']);
    if let Some(after) = rest.strip_prefix("exec ") { rest = after; }
    let rest = rest.trim_start_matches([' ', '-']);
    let word = rest.split([' ', '"']).next().unwrap_or_default();
    word.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned()
}

impl Pane {
    /// The text of a line, counted from the start of the history.
    pub fn row_text(&self, line: usize) -> String {
        let mut out = String::new();
        for glyph in self.line_glyphs(line) { glyph.push_to(&mut out); }
        out.truncate(out.trim_end_matches(' ').len());
        out
    }

    pub fn line_glyphs(&self, line: usize) -> Vec<crate::cell::Glyph> {
        let past = self.history.lines.len();
        if let Some(line) = self.history.lines.get(line) { return line.glyphs(); }
        let (_, h) = self.size();
        let y = line - past;
        if y >= h { return Vec::new(); }
        history::text_of(&self.vt, self.row(y))
    }

    pub fn row(&self, y: usize) -> &[libvt::Cell] { self.vt.row(y) }
}
