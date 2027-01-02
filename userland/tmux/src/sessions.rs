//! Sessions and their windows, and which client looks at which.
use crate::{
    client::Client,
    layout,
    model::{now, Environment, Link, Place, Server, Session, Target, Window},
    options::Value,
    panes::Start,
    queue::Timer,
    wire::Kind,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// Which place a new window gets in a session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot {
    Free,
    At(u32),
}

/// A name for a session has no signs that targets have.
pub fn session_name(name: &str) -> String {
    crate::text::clean(&name.replace([':', '.'], "_"))
}

impl Server {
    /// Make a session without a window.
    pub fn new_session(&mut self, name: &str, path: &str, environment: Environment) -> u32 {
        let id = self.next[0];
        self.next[0] += 1;
        let used = self.counted();
        let time = now();
        self.sessions.insert(
            id,
            Session {
                id,
                name: name.to_owned(),
                path: path.to_owned(),
                created: time,
                activity: time,
                last_attached: 0,
                windows: BTreeMap::new(),
                current: 0,
                last: Vec::new(),
                options: Default::default(),
                environment,
                group: None,
                used,
            },
        );
        id
    }

    /// The name of a session that got none.
    pub fn free_session_name(&self, group: Option<&str>) -> String {
        let base = group.map(|group| format!("{group}-")).unwrap_or_default();
        (self.next[0]..)
            .map(|n| format!("{base}{n}"))
            .find(|name| self.session_named(name).is_none())
            .unwrap_or_default()
    }

    /// Make a window with one pane, in no session yet.
    pub fn new_window(
        &mut self,
        session: u32,
        size: (usize, usize),
        name: Option<&str>,
        start: &Start,
    ) -> Result<u32, String> {
        let id = self.next[1];
        let (w, h) = (size.0.max(1), size.1.max(1));
        self.windows.insert(
            id,
            Window {
                id,
                name: String::new(),
                panes: Vec::new(),
                active: 0,
                last: Vec::new(),
                layout: layout::Cell::pane(0, w, h),
                unzoomed: None,
                old_layout: None,
                preset: None,
                options: Default::default(),
                w,
                h,
                cell: self.cell_of(id),
                manual: (w, h),
                activity: now(),
                heard: Instant::now(),
                naming: false,
            },
        );
        self.next[1] += 1;
        let names = self.names(id);
        let inside = if names == layout::Names::Off || h < 2 {
            h
        } else {
            h - 1
        };
        let pane = match self.new_pane(session, id, (w, inside), start) {
            Ok(pane) => pane,
            Err(message) => {
                self.windows.remove(&id);
                return Err(message);
            }
        };
        let command = self.first_name(pane);
        if let Some(window) = self.windows.get_mut(&id) {
            (window.panes, window.active, window.layout) =
                (vec![pane], pane, layout::Cell::pane(pane, w, h));
            window.name = crate::text::clean(name.unwrap_or(&command));
            if name.is_some() {
                window.options.set("automatic-rename", Value::Number(0));
            }
        }
        if name.is_none() {
            self.after(Duration::from_millis(500), Timer::Rename(id));
        }
        self.used_pane(pane);
        self.fit(id);
        self.tell_sizes();
        self.watch_silence(id);
        Ok(id)
    }

    /// How large a window is that a client shows.
    pub fn window_size_of(&self, client: &Client) -> (usize, usize) {
        (
            client.width.max(1),
            client
                .height
                .saturating_sub(self.status_rows_of(client))
                .max(1),
        )
    }

    /// The clients whose sizes count. Those that ignore theirs do so for others: without one of these they count themselves.
    fn deciding(&self) -> impl Iterator<Item = &Client> {
        let here = |client: &&Client| client.session.is_some() && !client.stopped;
        let is_other = self
            .clients
            .values()
            .filter(here)
            .any(|client| !client.ignores_size);
        self.clients
            .values()
            .filter(here)
            .filter(move |client| !(is_other && client.ignores_size) && client.has_size)
    }

    /// The size that a new window of a session has, or, without a session, the first one of a new session that nobody has yet.
    /// By `latest`, the clients of all sessions count.
    pub fn size_for(&self, session: Option<u32>) -> Option<(usize, usize)> {
        let sizes = |all: &mut dyn Iterator<Item = &Client>, pick: fn(usize, usize) -> usize| {
            all.map(|client| self.window_size_of(client))
                .reduce(|a, b| (pick(a.0, b.0), pick(a.1, b.1)))
        };
        match (self.text(Place::default(), "window-size"), session) {
            ("latest", Some(_)) => self
                .deciding()
                .max_by_key(|client| client.used)
                .map(|client| self.window_size_of(client)),
            ("latest", None) => sizes(&mut self.deciding(), usize::min),
            ("manual", _) | (_, None) => None,
            (policy, session) => sizes(
                &mut self.deciding().filter(|client| client.session == session),
                if policy == "smallest" {
                    usize::min
                } else {
                    usize::max
                },
            ),
        }
    }

    pub fn default_size(&self, session: u32) -> (usize, usize) {
        let text = self.text(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "default-size",
        );
        let size = text
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
        size.filter(|&(w, h)| (1..=10_000).contains(&w) && (1..=10_000).contains(&h))
            .unwrap_or((80, 24))
    }

    /// Make a window around a pane that is in none.
    pub fn window_with(&mut self, pane: u32, (w, h): (usize, usize), name: &str) -> u32 {
        let id = self.next[1];
        self.next[1] += 1;
        self.windows.insert(
            id,
            Window {
                id,
                name: crate::text::clean(name),
                panes: vec![pane],
                active: pane,
                last: Vec::new(),
                layout: layout::Cell::pane(pane, w, h),
                unzoomed: None,
                old_layout: None,
                preset: None,
                options: Default::default(),
                w,
                h,
                cell: self.cell_of(id),
                manual: (w, h),
                activity: now(),
                heard: Instant::now(),
                naming: false,
            },
        );
        if let Some(pane) = self.panes.get_mut(&pane) {
            pane.window = id;
        }
        self.fit(id);
        self.watch_silence(id);
        id
    }

    /// Let two windows change their places.
    pub fn exchange(&mut self, one: (u32, u32), other: (u32, u32)) {
        let link = |server: &Self, (session, index): (u32, u32)| {
            server
                .sessions
                .get(&session)
                .and_then(|own| own.windows.get(&index))
                .copied()
        };
        let (Some(first), Some(second)) = (link(self, one), link(self, other)) else {
            return;
        };
        for ((session, index), link) in [(one, second), (other, first)] {
            if let Some(own) = self.sessions.get_mut(&session) {
                own.windows.insert(
                    index,
                    Link {
                        window: link.window,
                        ..Link::default()
                    },
                );
            }
        }
        for (session, _) in [one, other] {
            self.sync_group(session);
            self.redraw_session(session);
        }
        self.sizes_due = true;
    }

    /// How many rows the status line of a session takes.
    pub fn status_rows(&self, session: u32) -> usize {
        match self.text(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "status",
        ) {
            "off" => 0,
            "on" => 1,
            rows => rows.parse().unwrap_or(1),
        }
    }

    /// How many of them a client shows: none, unless a pane has room as well.
    pub fn status_rows_of(&self, client: &Client) -> usize {
        client
            .session
            .filter(|_| client.control.is_none())
            .map(|session| self.status_rows(session))
            .filter(|&rows| rows < client.height)
            .unwrap_or(0)
    }

    /// Put a window in a session. An error says that the place is taken.
    pub fn link(&mut self, session: u32, window: u32, slot: Slot) -> Result<u32, String> {
        let index = self.join(session, window, slot)?;
        self.tell_linked(session, index);
        Ok(index)
    }

    pub fn tell_linked(&mut self, session: u32, index: u32) {
        let Some(window) = self
            .sessions
            .get(&session)
            .and_then(|own| own.windows.get(&index))
            .map(|link| link.window)
        else {
            return;
        };
        let pane = self.windows.get(&window).map(|window| window.active);
        self.notify(
            "window-linked",
            Target {
                session: Some(session),
                index: Some(index),
                window: Some(window),
                pane,
            },
        );
    }

    /// The same without a word to others.
    pub fn join(&mut self, session: u32, window: u32, slot: Slot) -> Result<u32, String> {
        let base = self.number(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "base-index",
        ) as u32;
        let own = self
            .sessions
            .get_mut(&session)
            .ok_or("can't find session")?;
        let index = match slot {
            Slot::Free => (base..)
                .find(|index| !own.windows.contains_key(index))
                .ok_or("couldn't add window")?,
            Slot::At(index) if own.windows.contains_key(&index) => {
                return Err(format!("index {index} in use"))
            }
            Slot::At(index) => index,
        };
        own.windows.insert(
            index,
            Link {
                window,
                ..Link::default()
            },
        );
        if own.windows.len() == 1 {
            own.current = index;
        }
        self.sync_group(session);
        self.redraw_session(session);
        Ok(index)
    }

    /// Make a place free before or after a window, by moving those behind it.
    pub fn make_place(&mut self, session: u32, near: u32, before: bool) -> Result<u32, String> {
        let own = self
            .sessions
            .get_mut(&session)
            .ok_or("can't find session")?;
        let place = if before { near } else { near + 1 };
        let mut end = place;
        while own.windows.contains_key(&end) {
            end = end.checked_add(1).ok_or("couldn't make a place")?;
        }
        let moved = |index: u32| {
            if (place..end).contains(&index) {
                index + 1
            } else {
                index
            }
        };
        own.windows = std::mem::take(&mut own.windows)
            .into_iter()
            .map(|(index, link)| (moved(index), link))
            .collect();
        own.current = moved(own.current);
        for index in &mut own.last {
            *index = moved(*index);
        }
        for (index, was) in (place..end).rev().map(|index| (index + 1, index)) {
            self.moved(session, was, index);
        }
        self.sync_group(session);
        Ok(place)
    }

    /// A marked pane goes with its window.
    fn moved(&mut self, session: u32, from: u32, to: u32) {
        if let Some(marked) = self
            .marked
            .as_mut()
            .filter(|marked| (marked.session, marked.index) == (Some(session), Some(from)))
        {
            marked.index = Some(to);
        }
    }

    /// Number the windows of a session one after the other.
    pub fn renumber(&mut self, session: u32) {
        let base = self.number(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "base-index",
        ) as u32;
        let Some(own) = self.sessions.get_mut(&session) else {
            return;
        };
        let old: Vec<u32> = own.windows.keys().copied().collect();
        let new = |index: u32| {
            old.iter()
                .position(|&known| known == index)
                .map(|at| base + at as u32)
        };
        own.windows = (base..)
            .zip(std::mem::take(&mut own.windows).into_values())
            .collect();
        own.current = new(own.current).unwrap_or(base);
        own.last = own.last.iter().filter_map(|&index| new(index)).collect();
        if let Some(marked) = self
            .marked
            .as_mut()
            .filter(|marked| marked.session == Some(session))
        {
            marked.index = marked.index.and_then(new);
        }
        self.sync_group(session);
        self.redraw_session(session);
    }

    /// The other sessions of a group get the same windows.
    fn sync_group(&mut self, session: u32) {
        let others = self.group_of(session);
        if others.len() < 2 {
            return;
        }
        let Some(windows) = self
            .sessions
            .get(&session)
            .map(|session| session.windows.clone())
        else {
            return;
        };
        for id in others.into_iter().filter(|&id| id != session) {
            let Some(own) = self.sessions.get_mut(&id) else {
                continue;
            };
            let current = own.window();
            let old = std::mem::replace(&mut own.windows, windows.clone());
            for link in own.windows.values_mut() {
                *link = old
                    .values()
                    .find(|known| known.window == link.window)
                    .copied()
                    .unwrap_or(Link {
                        window: link.window,
                        ..Link::default()
                    });
            }
            let by_window = |window: Option<u32>| {
                own.windows
                    .iter()
                    .find(|(_, link)| Some(link.window) == window)
                    .map(|(&index, _)| index)
            };
            let last: Vec<u32> = own
                .last
                .iter()
                .filter_map(|index| by_window(old.get(index).map(|link| link.window)))
                .collect();
            let next = by_window(current);
            own.last = last;
            match next {
                Some(index) => own.current = index,
                None => self.choose_other(id),
            }
            self.redraw_session(id);
        }
    }

    /// The current window of a session is gone: take another one.
    fn choose_other(&mut self, session: u32) {
        let Some(own) = self.sessions.get_mut(&session) else {
            return;
        };
        let now = own.current;
        let last = own.last_index();
        let near = own
            .windows
            .range(..now)
            .next_back()
            .or_else(|| own.windows.iter().next())
            .map(|(&index, _)| index);
        let Some(index) = last.or(near) else { return };
        own.current = index;
        own.last.retain(|&known| known != index);
        self.shown_window(session);
    }

    /// Another window of a session is the current one.
    fn shown_window(&mut self, session: u32) {
        let Some(own) = self.sessions.get_mut(&session) else {
            return;
        };
        if let Some(link) = own.windows.get_mut(&own.current) {
            *link = Link {
                window: link.window,
                ..Link::default()
            };
        }
        let window = own.window();
        for client in self
            .clients
            .values_mut()
            .filter(|client| client.session == Some(session))
        {
            client.pan = None;
        }
        if let Some(window) = window {
            if let Some(pane) = self.windows.get(&window).map(|window| window.active) {
                self.used_pane(pane);
            }
        }
        self.sizes_due = true;
        self.refocus();
        self.redraw_session(session);
        let target = self.target_of(session);
        self.notify("session-window-changed", target);
    }

    pub fn refocus(&mut self) {
        if !self.flag(Place::default(), "focus-events") {
            return;
        }
        let all: Vec<u32> = self.windows.keys().copied().collect();
        for window in all {
            self.focus_changed(window);
        }
    }

    /// Whether another window is the current one now.
    pub fn select_window(&mut self, session: u32, index: u32) -> bool {
        let Some(own) = self
            .sessions
            .get_mut(&session)
            .filter(|own| own.windows.contains_key(&index))
        else {
            return false;
        };
        if own.current == index {
            return false;
        }
        let before = own.current;
        own.last.retain(|&known| known != before && known != index);
        own.last.push(before);
        own.current = index;
        self.shown_window(session);
        true
    }

    /// Take a window out of a session. What no session has any more goes.
    pub fn unlink(&mut self, session: u32, index: u32) {
        let Some(own) = self.sessions.get_mut(&session) else {
            return;
        };
        let Some(link) = own.windows.remove(&index) else {
            return;
        };
        own.last.retain(|&known| known != index);
        let was_current = own.current == index;
        if was_current && !own.windows.is_empty() {
            self.choose_other(session);
        }
        self.sync_group(session);
        let window = link.window;
        let pane = self.windows.get(&window).map(|window| window.active);
        self.notify(
            "window-unlinked",
            Target {
                session: Some(session),
                index: Some(index),
                window: Some(window),
                pane,
            },
        );
        if self.links_of(window).is_empty() {
            self.drop_window(window);
        }
        self.redraw_session(session);
    }

    fn drop_window(&mut self, window: u32) {
        let Some(own) = self.windows.remove(&window) else {
            return;
        };
        for pane in own.panes {
            self.drop_pane(pane);
        }
    }

    /// End a window in all sessions that have it.
    pub fn kill_window(&mut self, window: u32) {
        let links = self.links_of(window);
        let mut sessions: Vec<u32> = links.iter().map(|&(session, _)| session).collect();
        sessions.dedup();
        for (session, index) in links {
            // The group may have lost it already.
            if self
                .sessions
                .get(&session)
                .and_then(|own| own.windows.get(&index))
                .is_some_and(|link| link.window == window)
            {
                self.unlink(session, index);
            }
        }
        self.drop_window(window);
        for session in sessions {
            self.settle_session(session);
        }
    }

    /// After a window went: a session without windows ends, and others can be numbered anew.
    pub fn settle_session(&mut self, session: u32) {
        let Some(own) = self.sessions.get(&session) else {
            return;
        };
        if own.windows.is_empty() {
            return self.kill_session(session);
        }
        if self.flag(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "renumber-windows",
        ) {
            self.renumber(session);
        }
    }

    pub fn kill_session(&mut self, id: u32) {
        if !self.sessions.contains_key(&id) {
            return;
        }
        let target = self.target_of(id);
        let rule = self
            .text(
                Place {
                    session: Some(id),
                    ..Place::default()
                },
                "detach-on-destroy",
            )
            .to_owned();
        let next = self.after_session(id, &rule);
        let clients: Vec<u32> = self.attached(id).map(|client| client.id).collect();
        self.notify("session-closed", target);
        let Some(own) = self.sessions.remove(&id) else {
            return;
        };
        if self.marked.is_some_and(|marked| marked.session == Some(id)) {
            self.marked = None;
        }
        for client in clients {
            match next {
                Some(next) => self.switch(client, next),
                None => self.end_client(client, "[exited]"),
            }
        }
        // The other sessions of a group keep the windows.
        for (index, link) in own.windows {
            let pane = self.windows.get(&link.window).map(|window| window.active);
            self.notify(
                "window-unlinked",
                Target {
                    session: Some(id),
                    index: Some(index),
                    window: Some(link.window),
                    pane,
                },
            );
            if self.links_of(link.window).is_empty() {
                self.drop_window(link.window);
            }
        }
    }

    /// Where the clients of a session go when it ends.
    fn after_session(&self, id: u32, rule: &str) -> Option<u32> {
        let mut others: Vec<&Session> = self
            .sessions
            .values()
            .filter(|session| session.id != id)
            .collect();
        match rule {
            "off" => others
                .into_iter()
                .max_by_key(|session| session.used)
                .map(|session| session.id),
            "no-detached" => {
                others.retain(|session| self.attached(session.id).next().is_none());
                others
                    .into_iter()
                    .max_by_key(|session| session.used)
                    .map(|session| session.id)
            }
            "previous" | "next" => self
                .beside_session(id, rule == "next")
                .filter(|&next| next != id),
            _ => None,
        }
    }

    /// The next or the previous session by name.
    pub fn beside_session(&self, id: u32, next: bool) -> Option<u32> {
        let all = self.sorted_sessions();
        let at = all.iter().position(|&own| own == id)?;
        let count = all.len();
        all.get(if next { at + 1 } else { at + count - 1 } % count)
            .copied()
    }

    /// Show a session to a client that has one, or that has given its terminal.
    pub fn switch(&mut self, id: u32, session: u32) {
        let count = self.counted();
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let before = client.session;
        if before != Some(session) {
            if before.is_some() {
                client.last_session = before;
            }
            client.pan = None;
        }
        client.session = Some(session);
        client.table = String::new();
        client.used = count;
        client.status_time = 0;
        client.dirty = true;
        let table = self.usual_table(id);
        let time = now();
        if let Some(client) = self.clients.get_mut(&id) {
            client.table = table;
        }
        let index = self.sessions.get_mut(&session).map(|own| {
            (own.last_attached, own.activity, own.used) = (time, time, count);
            own.current
        });
        if let (Some(index), Some(own)) = (index, self.sessions.get_mut(&session)) {
            if let Some(link) = own.windows.get_mut(&index) {
                *link = Link {
                    window: link.window,
                    ..Link::default()
                };
            }
        }
        self.sizes_due = true;
        if before != Some(session) {
            self.notify_client("client-session-changed", id, session);
            if let Some(before) = before {
                self.session_left(before);
            }
        } else {
            self.tell_session(id);
        }
        self.refocus();
        self.set_status_timer(id);
    }

    /// A client went from a session, which may not stay without one.
    pub fn session_left(&mut self, session: u32) {
        self.sizes_due = true;
        if self.attached(session).next().is_some() {
            return;
        }
        let ends = match self.text(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "destroy-unattached",
        ) {
            "on" => true,
            "keep-last" => {
                self.sessions
                    .get(&session)
                    .is_some_and(|own| own.group.is_some())
                    && self.group_of(session).len() > 1
            }
            "keep-group" => {
                self.sessions
                    .get(&session)
                    .is_some_and(|own| own.group.is_none())
                    || self.group_of(session).len() > 1
            }
            _ => false,
        };
        if ends {
            self.kill_session(session);
        }
    }

    /// Give a client its first session.
    pub fn attach(&mut self, id: u32, session: u32) -> Result<(), String> {
        let Some(client) = self.clients.get_mut(&id) else {
            return Ok(());
        };
        if client.control.is_some() {
            client.send(Kind::Attach, b"");
            self.switch(id, session);
            self.notify_client("client-attached", id, session);
            return Ok(());
        }
        let Some(client) = self.clients.get(&id) else {
            return Ok(());
        };
        if !client.has_terminal {
            return Err("open terminal failed: not a terminal".to_owned());
        }
        let terminal = self
            .terminal_for(client)
            .map_err(|message| format!("open terminal failed: {message}"))?;
        let known = crate::client::known_keys(self, &terminal);
        let focuses = self.flag(Place::default(), "focus-events");
        let Some(client) = self.clients.get_mut(&id) else {
            return Ok(());
        };
        client.terminal = terminal;
        client.terminal.wants_focus = focuses;
        client.decoder.known = known;
        client.send(Kind::Attach, b"");
        client.session = Some(session);
        client.enter_terminal();
        client.session = None;
        self.switch(id, session);
        self.notify_client("client-attached", id, session);
        self.show_config_errors(session);
        Ok(())
    }

    /// Take the session from a client and let it end with a message.
    pub fn end_client(&mut self, id: u32, message: &str) {
        self.end_block(id, false);
        self.tell_events(id);
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.leave_terminal();
        let session = client.session.take();
        client.end(message);
        self.close_overlay(id);
        self.close_prompt(id);
        if let Some(session) = session {
            self.notify_client("client-detached", id, session);
            self.session_left(session);
            self.refocus();
        }
    }

    pub fn detach(&mut self, id: u32, hangs_up: bool) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let Some(name) = client
            .session
            .and_then(|id| self.sessions.get(&id))
            .map(|session| session.name.clone())
        else {
            return;
        };
        let message = if hangs_up {
            format!("[detached and SIGHUP (from session {name})]")
        } else {
            format!("[detached (from session {name})]")
        };
        let has_more = self
            .queues
            .get(&id)
            .is_some_and(|queue| !queue.items.is_empty());
        if let Some(client) = self.clients.get_mut(&id) {
            client.status = 0;
            if hangs_up {
                client.send(Kind::HangUp, b"");
            }
            // The answers to the commands after this one still come, also to those of lines that came with this one.
            if let Some(control) = client
                .control
                .as_mut()
                .filter(|control| has_more || !control.lines.is_empty())
            {
                return control.hear_no_more();
            }
        }
        self.end_client(id, &message);
    }

    /// Whether a client has a window in front of it. One in control mode has all windows of its session.
    fn is_shown(&self, window: u32) -> bool {
        self.clients.values().any(|client| {
            let Some(session) = client.session.and_then(|id| self.sessions.get(&id)) else {
                return false;
            };
            session.window() == Some(window)
                || client.control.is_some()
                    && session.windows.values().any(|link| link.window == window)
        })
    }

    /// Give windows the sizes that their clients want. A window that nobody sees keeps its own until somebody does.
    pub fn settle_sizes(&mut self) {
        if !std::mem::take(&mut self.sizes_due) {
            return;
        }
        let all: Vec<u32> = self
            .windows
            .keys()
            .copied()
            .filter(|&id| self.is_shown(id))
            .collect();
        for id in all {
            if let Some((w, h)) = self.wanted_size(id, None) {
                self.resize_window(id, w, h);
            }
            let cell = self.cell_of(id);
            let Some(window) = self
                .windows
                .get_mut(&id)
                .filter(|window| window.cell != cell)
            else {
                continue;
            };
            window.cell = cell;
            for pane in self.panes.values_mut().filter(|pane| pane.window == id) {
                pane.vt.set_cell_size(cell);
                pane.resize_due = true;
            }
        }
    }

    /// The size of a cell in pixels as the client has it that was used last, of those that show a window, or else of all.
    pub fn cell_of(&self, window: u32) -> (usize, usize) {
        let shows = |client: &Client| {
            client
                .session
                .and_then(|id| self.sessions.get(&id))
                .and_then(|session| session.window())
                == Some(window)
        };
        let all = self
            .clients
            .values()
            .filter_map(|client| Some((client, client.pixels()?)));
        all.max_by_key(|(client, _)| (shows(client), client.used))
            .map_or(crate::panes::HOST_CELL, |(_, cell)| cell)
    }

    /// The size for a window, by its own policy or another one. No client in control mode whose size counts gets more than
    /// it wants for this window alone, whatever the policy.
    pub fn wanted_size(&self, id: u32, policy: Option<&str>) -> Option<(usize, usize)> {
        let place = Place {
            window: Some(id),
            ..Place::default()
        };
        let policy = policy.unwrap_or_else(|| self.text(place, "window-size"));
        let only_current = self.flag(place, "aggressive-resize");
        let links = self.links_of(id);
        let own = |client: &Client| {
            client
                .control
                .as_ref()
                .and_then(|control| control.sizes.get(&id).copied())
        };
        let sees = |client: &&Client| {
            client
                .session
                .is_some_and(|session| links.iter().any(|&(own, _)| own == session))
        };
        let counts = |client: &&Client| {
            !only_current
                || links.iter().any(|&(own, index)| {
                    client.session == Some(own)
                        && self
                            .sessions
                            .get(&own)
                            .is_some_and(|own| own.current == index)
                })
        };
        let size = |client: &Client| own(client).unwrap_or_else(|| self.window_size_of(client));
        let least = |a: (usize, usize), b: (usize, usize)| (a.0.min(b.0), a.1.min(b.1));
        let all = self.deciding().filter(sees).filter(counts);
        let single = self.deciding().filter(sees).filter_map(own);
        let wanted = match policy {
            "manual" => self.windows.get(&id).map(|window| window.manual),
            "latest" => all.max_by_key(|client| client.used).map(size),
            "smallest" => all.map(size).reduce(least),
            _ => all.map(size).reduce(|a, b| (a.0.max(b.0), a.1.max(b.1))),
        };
        single.chain(wanted).reduce(least)
    }

    /// Begin the time after which the status line of a client is drawn anew.
    pub fn set_status_timer(&mut self, id: u32) {
        let Some(session) = self
            .clients
            .get(&id)
            .filter(|client| client.control.is_none())
            .and_then(|client| client.session)
        else {
            return;
        };
        let seconds = self.number(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "status-interval",
        );
        self.timers
            .retain(|_, timer| !matches!(timer, Timer::Status(own) if *own == id));
        if seconds > 0 {
            self.after(Duration::from_secs(seconds as u64), Timer::Status(id));
        }
    }

    /// The variables that a session takes from the client that makes it or comes to it.
    pub fn update_environment(
        &self,
        session: Option<u32>,
        client: &Environment,
    ) -> Vec<(String, Option<String>)> {
        let mut all = Vec::new();
        for (_, pattern) in self.array(
            Place {
                session,
                ..Place::default()
            },
            "update-environment",
        ) {
            let mut found = false;
            for (name, variable) in &client.0 {
                if crate::format::glob(&pattern, name, false) {
                    found = true;
                    all.push((name.clone(), variable.value.clone()));
                }
            }
            if !found && !pattern.contains(['*', '?', '[']) {
                all.push((pattern, None));
            }
        }
        all
    }
}
