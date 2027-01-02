//! Sessions, and the clients that look at them.
use crate::{
    command::Command,
    model::{Environment, Place, Server, Target},
    options::Value,
    panes::Start,
    queue::State,
    sessions::{session_name, Slot},
    target::Want,
    wire::{Fields, Kind},
};

/// The size that a window may have.
const LARGEST: i64 = 10_000;

impl Server {
    /// Whether a client can show a session at all.
    fn check_client(&self, id: u32) -> Result<(), String> {
        let Some(client) = self.clients.get(&id) else {
            return Ok(());
        };
        if client.session.is_some() {
            return Ok(());
        }
        if client.control.is_some() {
            return Ok(());
        }
        if !client.has_terminal {
            return Err("open terminal failed: not a terminal".to_owned());
        }
        self.terminal_for(client)
            .map(drop)
            .map_err(|message| format!("open terminal failed: {message}"))
    }

    /// A client within a pane would show itself.
    fn check_nested(&self, id: u32) -> Result<(), String> {
        let nested = self.clients.get(&id).is_some_and(|client| {
            client.session.is_none()
                && client
                    .environment
                    .get("TMUX")
                    .is_some_and(|value| !value.is_empty())
                && self
                    .panes
                    .values()
                    .any(|pane| !pane.tty.is_empty() && pane.tty == client.tty)
        });
        if nested {
            Err("sessions should be nested with care, unset $TMUX to force".to_owned())
        } else {
            Ok(())
        }
    }

    fn update_session(&mut self, id: u32, session: u32) {
        let Some(client) = self.clients.get(&id).filter(|client| !client.is_guest) else {
            return;
        };
        let all = self.update_environment(Some(session), &client.environment);
        if let Some(session) = self.sessions.get_mut(&session) {
            for (name, value) in all {
                session.environment.set(&name, value.as_deref(), false);
            }
        }
    }

    /// Show a session to a client, whether or not it has one.
    fn give_session(&mut self, id: u32, session: u32) -> Result<(), String> {
        if self
            .clients
            .get(&id)
            .is_some_and(|client| client.session.is_some())
        {
            self.switch(id, session);
            return Ok(());
        }
        self.attach(id, session)
    }

    /// The flags of a client, as `-f` lists them. Some matter only in control mode.
    fn set_client_flags(&mut self, id: u32, list: &str) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        for flag in list.split(',') {
            let (name, on) = flag
                .strip_prefix('!')
                .map_or((flag, true), |name| (name, false));
            match name {
                "read-only" => client.read_only = on || client.is_guest,
                "ignore-size" => client.ignores_size = on,
                "active-pane" => client.own_pane = on,
                _ => {
                    if let Some(control) = &mut client.control {
                        match name.split_once('=').unwrap_or((name, "")) {
                            ("no-output", _) => control.no_output = on,
                            ("wait-exit", _) => control.wait_exit = on,
                            ("pause-after", "") => control.pause_after = on.then_some(0),
                            ("pause-after", time) => {
                                if let Ok(time) = time.parse() {
                                    control.pause_after = on.then_some(time);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// Detach the other clients of a session.
    fn detach_others(&mut self, session: u32, id: u32, hangs_up: bool) {
        let others: Vec<u32> = self
            .attached(session)
            .map(|client| client.id)
            .filter(|&other| other != id)
            .collect();
        for other in others {
            self.detach(other, hangs_up);
        }
    }

    pub fn attach_session(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let id = state.queue;
        if self.sessions.is_empty() {
            return Err("no sessions".to_owned());
        }
        self.check_nested(id)?;
        let target = match command.value('t') {
            Some(name) => self.target_to_show(Some(name), state)?,
            None => self
                .best_session(true)
                .map(|session| self.target_of(session))
                .unwrap_or_default(),
        };
        let session = target.session.ok_or("no sessions")?;
        if !self.clients.contains_key(&id) {
            return Ok(());
        }
        self.check_client(id)?;
        if !self.only_looks(state) {
            self.go_to(&target, false);
        }
        if let Some(path) = command.value('c') {
            let path = self.told_for(state, target, path);
            if let Some(session) = self.sessions.get_mut(&session) {
                session.path = path;
            }
        }
        if command.has('r') {
            self.set_client_flags(id, "read-only,ignore-size");
        }
        if let Some(flags) = command.value('f') {
            self.set_client_flags(id, flags);
        }
        if !command.has('E') {
            self.update_session(id, session);
        }
        // It comes before the others go, so that the session has a client all the time.
        self.give_session(id, session)?;
        if command.has('d') || command.has('x') {
            self.detach_others(session, id, command.has('x'));
        }
        Ok(())
    }

    /// A session by its name, or one with a window and a pane in it.
    fn target_to_show(&self, name: Option<&str>, state: &State) -> Result<Target, String> {
        match name {
            // A percent sign begins the number of a pane, and is a part of a name elsewhere.
            Some(name) if name.contains([':', '.']) || name.starts_with('%') || name == "=" => {
                self.target_pane(Some(name), state)
            }
            name => self
                .target_session(name, state)
                .map(|session| self.target_of(session)),
        }
    }

    /// Make a window the current one, and a pane the active one.
    pub fn go_to(&mut self, target: &Target, keeps_zoom: bool) {
        if let Some(pane) = target.pane {
            let window = target.window.unwrap_or_default();
            let other = self
                .windows
                .get(&window)
                .is_some_and(|window| window.active != pane);
            if other {
                let zoomed = self.unzoom(window);
                self.select_pane(pane);
                if zoomed && keeps_zoom {
                    self.zoom(pane);
                }
            }
        }
        if let (Some(session), Some(index)) = (target.session, target.index) {
            self.select_window(session, index);
        }
    }

    pub fn new_session_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let id = state.queue;
        let words = command.rest(0);
        if command.has('t') && (command.has('n') || !words.is_empty()) {
            return Err("command or window name given with target".to_owned());
        }
        let told = |server: &Self, text: &str| server.told_for(state, state.current, text);
        let name = match command.value('s') {
            Some(name) => {
                let name = session_name(&told(self, name));
                if name.is_empty() {
                    return Err("invalid session: ".to_owned());
                }
                Some(name)
            }
            None => None,
        };
        if let Some(known) = name
            .as_deref()
            .and_then(|name| self.session_named(name))
            .map(|session| session.id)
        {
            if !command.has('A') {
                return Err(format!("duplicate session: {}", name.unwrap_or_default()));
            }
            self.check_nested(id)?;
            self.check_client(id)?;
            if let Some(flags) = command.value('f') {
                self.set_client_flags(id, flags);
            }
            if !command.has('E') {
                self.update_session(id, known);
            }
            self.give_session(id, known)?;
            if command.has('D') || command.has('X') {
                self.detach_others(known, id, command.has('X'));
            }
            return Ok(());
        }
        // The group is that of a session, or one with this name.
        let mut beside = None;
        let group = match command.value('t') {
            Some(name) => {
                let of_session = self
                    .target(Some(name), state, Want::Session)
                    .ok()
                    .and_then(|target| target.session);
                let own = of_session.and_then(|id| self.sessions.get(&id));
                let named = self
                    .sessions
                    .values()
                    .find(|session| session.group.as_deref() == Some(name));
                beside = named.or(own).map(|session| session.id);
                let group = match named.or(own) {
                    Some(session) => session
                        .group
                        .clone()
                        .unwrap_or_else(|| session.name.clone()),
                    None => session_name(name),
                };
                if group.is_empty() {
                    return Err("invalid session group: ".to_owned());
                }
                Some(group)
            }
            None => None,
        };
        let detached = command.has('d') || !self.clients.contains_key(&id);
        if !detached {
            self.check_nested(id)?;
            self.check_client(id)?;
        }
        let client = self
            .clients
            .get(&id)
            .filter(|client| client.has_size)
            .map(|client| (client.width, client.height));
        let mut wanted = [None; 2];
        for (at, flag, what) in [(0, 'x', "width"), (1, 'y', "height")] {
            wanted[at] = match command.value(flag) {
                Some("-") => client.map(|(w, h)| [w, h][at]),
                Some(text) => Some(super::number(text, 1, LARGEST, what)? as usize),
                None => None,
            };
        }
        let path = match command.value('c') {
            Some(path) => told(self, path),
            None => self
                .start_of(command, state, state.current)
                .path
                .unwrap_or_else(|| "/".to_owned()),
        };
        let mut environment = Environment::default();
        if !command.has('E') {
            if let Some(client) = self.clients.get(&id) {
                for (name, value) in self.update_environment(None, &client.environment) {
                    environment.set(&name, value.as_deref(), false);
                }
            }
        }
        for (name, value) in super::variables(command) {
            environment.set(&name, Some(&value), false);
        }
        let name = name.unwrap_or_else(|| self.free_session_name(group.as_deref()));
        let session = self.new_session(&name, &path, environment);
        if wanted != [None; 2] {
            let (w, h) = self.default_size(session);
            let size = format!("{}x{}", wanted[0].unwrap_or(w), wanted[1].unwrap_or(h));
            if let Some(session) = self.sessions.get_mut(&session) {
                session.options.set("default-size", Value::Text(size));
            }
        }
        let rows = if self
            .clients
            .get(&id)
            .is_some_and(|client| client.control.is_some())
        {
            0
        } else {
            self.status_rows(session)
        };
        let attached = self
            .clients
            .get(&id)
            .is_some_and(|client| client.session.is_some());
        let size = match client.filter(|_| !detached || attached && wanted == [None; 2]) {
            Some((w, h)) => (w, h.saturating_sub(rows).max(1)),
            None => self
                .size_for(None)
                .filter(|_| wanted == [None; 2])
                .unwrap_or_else(|| self.default_size(session)),
        };
        if let Some(beside) = beside {
            let links = self
                .sessions
                .get(&beside)
                .map(|own| (own.windows.clone(), own.current))
                .unwrap_or_default();
            if let Some(known) = self.sessions.get_mut(&beside) {
                known.group.clone_from(&group);
            }
            if let Some(own) = self.sessions.get_mut(&session) {
                (own.windows, own.current, own.group) = (links.0, links.1, group);
                for link in own.windows.values_mut() {
                    *link = crate::model::Link {
                        window: link.window,
                        ..Default::default()
                    };
                }
            }
        } else {
            if let Some(own) = self.sessions.get_mut(&session) {
                own.group = group;
            }
            let start = Start {
                command: words,
                path: Some(path),
                environment: Vec::new(),
            };
            let window_name = command.value('n').map(|name| told(self, name));
            let window = self
                .new_window(session, size, window_name.as_deref(), &start)
                .and_then(|window| self.link(session, window, Slot::Free));
            if let Err(message) = window {
                self.sessions.remove(&session);
                return Err(message);
            }
        }
        self.notify("session-created", self.target_of(session));
        if !detached {
            if let Some(flags) = command.value('f') {
                self.set_client_flags(id, flags);
            }
            self.give_session(id, session)?;
            state.moved.set(Some(self.target_of(session)));
        }
        self.print_place(command, state, self.target_of(session), "#{session_name}:");
        Ok(())
    }

    pub fn detach_client(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let own = self.target_client(command.value('t'), state)?;
        let clients: Vec<u32> = if let Some(session) = command.value('s') {
            let session = self.target_session(Some(session), state)?;
            self.attached(session).map(|client| client.id).collect()
        } else if command.has('a') {
            self.clients
                .values()
                .filter(|client| client.session.is_some() && client.id != own)
                .map(|client| client.id)
                .collect()
        } else {
            vec![own]
        };
        for id in clients {
            match command.value('E') {
                Some(shell) => self.replace_client(id, shell),
                None => self.detach(id, command.has('P')),
            }
        }
        Ok(())
    }

    /// Put a shell command in the place of a client. One in control mode stays, as with the original: the program that
    /// speaks with it expects no other.
    fn replace_client(&mut self, id: u32, command: &str) {
        let Some(session) = self
            .clients
            .get(&id)
            .filter(|client| client.control.is_none())
            .and_then(|client| client.session)
        else {
            return;
        };
        let shell = self.shell(Place {
            session: Some(session),
            ..Place::default()
        });
        let mut fields = Fields::default();
        fields.put(&crate::text::to_bytes(&shell));
        fields.put(&crate::text::to_bytes(command));
        if let Some(client) = self.clients.get_mut(&id) {
            client.leave_terminal();
            client.send(Kind::Exec, &fields.0);
        }
        self.end_client(id, "");
    }

    pub fn switch_client(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let id = self.target_client(command.value('c'), state)?;
        if command.has('r') {
            let on = self
                .clients
                .get(&id)
                .is_some_and(|client| !client.read_only);
            self.set_client_flags(
                id,
                if on {
                    "read-only,ignore-size"
                } else {
                    "!read-only,!ignore-size"
                },
            );
        }
        if let Some(table) = command.value('T') {
            if !self.tables.contains_key(table) {
                return Err(format!("table {table} doesn't exist"));
            }
            self.set_table(id, table, None);
            return Ok(());
        }
        let now = self.clients.get(&id).and_then(|client| client.session);
        let beside = |next: bool| {
            let now = now?;
            self.beside_session(now, next).filter(|&other| other != now)
        };
        let session = if command.has('n') {
            beside(true).ok_or("can't find next session")?
        } else if command.has('p') {
            beside(false).ok_or("can't find previous session")?
        } else if command.has('l') {
            self.clients
                .get(&id)
                .and_then(|client| client.last_session)
                .filter(|session| self.sessions.contains_key(session))
                .ok_or("can't find last session")?
        } else {
            let target = self.target_to_show(command.value('t'), state)?;
            if !self.only_looks(state) {
                self.go_to(&target, command.has('Z'));
            }
            let session = target.session.ok_or("no current session")?;
            state.moved.set(Some(self.target_of(session)));
            session
        };
        if !command.has('E') {
            self.update_session(id, session);
        }
        self.switch(id, session);
        Ok(())
    }

    pub fn refresh_client(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let id = self.target_client(command.value('t'), state)?;
        if ['A', 'B', 'C', 'r'].iter().any(|&flag| command.has(flag)) {
            if self
                .clients
                .get(&id)
                .is_none_or(|client| client.control.is_none())
            {
                return Err("not a control client".to_owned());
            }
            for valve in command.values('A') {
                self.set_valve(id, valve);
            }
            for report in command.values('B') {
                self.set_report(id, report);
            }
            for answer in command.values('r') {
                self.set_answer(answer);
            }
            for size in command.values('C') {
                self.set_control_size(id, size)?;
            }
        }
        let view = self.view(id);
        if ['c', 'L', 'R', 'U', 'D']
            .iter()
            .any(|&flag| command.has(flag))
        {
            let by = command.arg(0).map_or(Ok(1), |text| {
                super::number(&text, 1, i64::from(i32::MAX), "adjustment")
            })? as usize;
            let Some(client) = self.clients.get_mut(&id) else {
                return Ok(());
            };
            client.dirty = true;
            if command.has('c') {
                client.pan = None;
                return Ok(());
            }
            let Some(view) = view else { return Ok(()) };
            let (mut x, mut y) = (view.x, view.y);
            if command.has('L') {
                x = x.saturating_sub(by);
            } else if command.has('R') {
                x += by;
            } else if command.has('U') {
                y = y.saturating_sub(by);
            } else {
                y += by;
            }
            // What is shown stays within the window.
            client.pan = Some((x, y));
            return Ok(());
        }
        if let Some(flags) = command.value('f') {
            // Windows get their sizes by the flags from before, and by the new ones when something else changes them.
            self.sizes_due = true;
            self.settle_sizes();
            self.set_client_flags(id, flags);
            return Ok(());
        }
        let Some(client) = self.clients.get_mut(&id) else {
            return Ok(());
        };
        if command.has('l') {
            client.send_raw(b"\x1b]52;;?\x07");
            return Ok(());
        }
        (client.dirty, client.status_time) = (true, 0);
        if !command.has('S') {
            client.screen = None;
        }
        Ok(())
    }

    pub fn kill_session_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let id = self.target_session(command.value('t'), state)?;
        if command.has('C') {
            if let Some(session) = self.sessions.get_mut(&id) {
                for link in session.windows.values_mut() {
                    (link.bell, link.activity, link.silence) = (false, false, false);
                }
            }
            self.redraw_session(id);
        } else if command.has('a') {
            let others: Vec<u32> = self
                .sessions
                .keys()
                .copied()
                .filter(|&other| other != id)
                .collect();
            for other in others {
                self.kill_session(other);
            }
        } else {
            self.kill_session(id);
        }
        Ok(())
    }

    pub fn rename_session(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self
            .target(command.value('t'), state, Want::Session)
            .map_err(|(message, _)| message)?;
        let name = session_name(&self.told_for(state, target, &command.arg(0).unwrap_or_default()));
        if name.is_empty() {
            return Err("invalid session: ".to_owned());
        }
        let id = target.session.ok_or("no current session")?;
        match self.session_named(&name) {
            Some(own) if own.id == id => return Ok(()),
            Some(_) => return Err(format!("duplicate session: {name}")),
            None => {}
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            session.name = name;
        }
        self.redraw_all();
        self.notify("session-renamed", self.target_of(id));
        Ok(())
    }

    pub fn lock_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let clients: Vec<u32> = match command.name() {
            "lock-server" => self.clients.keys().copied().collect(),
            "lock-session" => {
                let session = self.target_session(command.value('t'), state)?;
                self.attached(session).map(|client| client.id).collect()
            }
            _ => vec![self.target_client(command.value('t'), state)?],
        };
        for id in clients {
            self.lock(id);
        }
        Ok(())
    }

    /// Stop a client, as C-z does a program.
    pub fn suspend(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id).filter(|client| {
            client.session.is_some() && client.control.is_none() && !client.stopped
        }) else {
            return;
        };
        client.leave_terminal();
        client.stopped = true;
        client.send(Kind::Stop, b"");
        self.sizes_due = true;
    }
}
