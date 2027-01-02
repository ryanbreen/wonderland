//! The server: one thread that waits for clients, panes, and jobs, and for the time to come.
use crate::{
    client::Client,
    front,
    model::{now, End, Environment, Server},
    options::{self, Options},
    queue::{State, Timer, OWN},
    run::READ_ONLY,
    terminal::Terminal,
    wire::{Kind, Taken, GREETING},
};
use bu_mux::{direct::Typed, front::Front, peer::TERMINAL};
use bu_sys::{
    events::{Event, Interest, Poller},
    handlers,
    signal::{self, Sigaction, Signal, SignalSet},
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    os::{
        fd::AsFd,
        unix::{net::UnixListener, process::ExitStatusExt},
    },
    path::Path,
    process::ExitStatus,
    time::{Duration, Instant},
};

const LISTENER: u64 = 0;
pub const CLIENT: u64 = 1 << 60;
pub const PANE: u64 = 2 << 60;
pub const JOB: u64 = 3 << 60;
pub const FILE: u64 = 4 << 60;
const KIND: u64 = 7 << 60;

/// While a pane writes without end, its clients see a frame each time that this has passed.
const FRAME: Duration = Duration::from_millis(16);

/// How many frames can come without that wait.
const AT_ONCE: u8 = 3;

pub fn end_of(status: ExitStatus) -> End {
    match (status.code(), status.signal()) {
        (Some(code), _) => End::Status(code),
        (_, Some(signal)) => End::Signal(signal),
        _ => End::Unknown,
    }
}

/// Serve until there is nothing left to serve.
pub fn run(listener: UnixListener, path: &Path, files: Vec<String>, stays: bool) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let mut welcome = SignalSet::default();
    for signal in [
        Signal::CHLD,
        Signal::TERM,
        Signal::HUP,
        Signal::INT,
        Signal::USR2,
    ] {
        welcome.insert(signal);
        signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
    }
    welcome.block()?;
    let mut poller = Poller::new()?;
    poller.add(listener.as_fd(), LISTENER, Interest::Accept)?;
    let mut server = Server::new(poller, listener, path, files);
    if stays {
        server.options.set("exit-empty", options::Value::Number(0));
    }
    server.load_bindings();
    let (mut children, mut toggles) = (0, 0);
    log!("socket {}", path.display());
    let mut events = Vec::new();
    while !server.is_over() {
        server.settle();
        if server.is_over() {
            break;
        }
        let limit = server
            .timers
            .first_key_value()
            .map(|((time, _), _)| time.saturating_duration_since(Instant::now()));
        server.poller.wait(&mut events, limit, welcome)?;
        if handlers::caught(signal::SIGTERM) + handlers::caught(signal::SIGINT) > 0
            && !server.leaving
        {
            server.leave(OWN);
        }
        let asked = handlers::caught(signal::SIGUSR2);
        if (asked - std::mem::replace(&mut toggles, asked)) % 2 == 1 {
            crate::log::toggle();
        }
        let ended = handlers::caught(signal::SIGCHLD);
        for event in &events {
            server.handle(event);
        }
        if ended != children {
            children = ended;
            server.reap();
        }
        server.ring();
    }
    server.save_history();
    // Whoever is still here could not put its terminal right, and nobody is left later who can.
    for (_, client) in std::mem::take(&mut server.clients) {
        client.peer.close(&mut server.poller, &mut server.partings);
    }
    std::mem::take(&mut server.partings).finish(&mut server.poller);
    log!("the server ends");
    Ok(())
}

impl Server {
    fn new(poller: Poller, listener: UnixListener, path: &Path, files: Vec<String>) -> Self {
        let mut environment = Environment::default();
        for (name, value) in std::env::vars_os() {
            let text = |word: std::ffi::OsString| {
                crate::text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(&*word))
            };
            let name = text(name);
            if !matches!(&name[..], "TMUX" | "TMUX_PANE") {
                environment.set(&name, Some(&text(value)), false);
            }
        }
        let uid = bu_sys::user_ids().0;
        let account = bu_sys::accounts::user_by_id(uid);
        let name = account
            .as_ref()
            .map(|user| crate::text::from_bytes(&user.name))
            .unwrap_or_default();
        let mut session_options = Options::defaults(options::SESSION);
        // The shell of the user, from the environment or the list of users.
        let usable = |shell: &String| {
            shell.starts_with('/') && !shell.ends_with("/tmux") && Path::new(shell).is_file()
        };
        let shell = environment
            .get("SHELL")
            .map(str::to_owned)
            .filter(usable)
            .or_else(|| {
                account
                    .map(|user| crate::text::from_bytes(&user.shell))
                    .filter(usable)
            });
        session_options.set(
            "default-shell",
            options::Value::Text(shell.unwrap_or_else(|| "/bin/sh".to_owned())),
        );
        let mut server_options = Options::defaults(options::SERVER);
        if let Some(editor) = environment
            .get("VISUAL")
            .or_else(|| environment.get("EDITOR"))
        {
            server_options.set("editor", options::Value::Text(editor.to_owned()));
            // Who edits with vi has its keys here too.
            let keys = if editor.rsplit('/').next().unwrap_or_default().contains("vi") {
                "vi"
            } else {
                "emacs"
            };
            session_options.set("status-keys", options::Value::Text(keys.to_owned()));
        }
        let mut window_options = Options::defaults(options::WINDOW | options::PANE);
        if let Some(options::Value::Text(keys)) = session_options.get("status-keys") {
            let keys = keys.clone();
            window_options.set("mode-keys", options::Value::Text(keys));
        }
        let host = bu_sys::system_fields()
            .map(|[_, node, ..]| node.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            poller,
            listener: Some(listener),
            socket: path.to_owned(),
            start: now(),
            options: server_options,
            session_options,
            window_options,
            environment,
            sessions: BTreeMap::new(),
            windows: BTreeMap::new(),
            panes: BTreeMap::new(),
            clients: BTreeMap::new(),
            next: [0, 0, 0, 1],
            tables: BTreeMap::new(),
            usual_keys: BTreeMap::new(),
            buffers: Vec::new(),
            marked: None,
            messages: VecDeque::new(),
            queues: BTreeMap::new(),
            waiters: BTreeMap::new(),
            channels: BTreeMap::new(),
            jobs: BTreeMap::new(),
            shown: BTreeMap::new(),
            wanted: Default::default(),
            told: Default::default(),
            timers: BTreeMap::new(),
            config_files: files,
            config_errors: Vec::new(),
            ready: false,
            read_config: false,
            history: BTreeMap::new(),
            count: 0,
            zone: bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc()),
            names: bu_time::Times::current(),
            leaving: false,
            leaves_at: None,
            partings: Default::default(),
            user: (uid, name),
            host,
            sizes_due: false,
            buffer: Vec::new(),
            served: false,
            held: Vec::new(),
            read_history: false,
            access: BTreeMap::new(),
            readings: BTreeMap::new(),
            answers: VecDeque::new(),
            buffers_made: 0,
        }
    }

    /// Whether nothing is left for which the server should be there.
    fn is_over(&mut self) -> bool {
        // What a pane wrote last goes to its pipe first, and what puts a terminal right to that.
        let gives = !self.partings.is_empty()
            || self
                .jobs
                .values()
                .any(|job| job.closes && !job.waiting.is_empty());
        if self.leaving {
            return self.clients.is_empty() && !gives
                || self.leaves_at.is_some_and(|time| time <= Instant::now());
        }
        if !self.ready
            || !self.clients.is_empty() && !self.clients.values().all(|client| client.ending)
        {
            return false;
        }
        if self
            .queues
            .values()
            .any(|queue| !queue.items.is_empty() || queue.waiting.is_some())
        {
            return false;
        }
        if self.sessions.is_empty() {
            self.served
                && self.flag(Default::default(), "exit-empty")
                && self.clients.is_empty()
                && !gives
        } else {
            false
        }
    }

    /// Do all that can be done now, and show it.
    fn settle(&mut self) {
        if self.ready && !self.read_config {
            self.read_config = true;
            self.load_config();
        }
        for _ in 0..100 {
            self.run_queues();
            self.settle_sizes();
            if !self.sizes_due
                && self
                    .queues
                    .values()
                    .all(|queue| queue.items.is_empty() || queue.waiting.is_some())
            {
                break;
            }
        }
        if self.read_config
            && !self.read_history
            && self
                .queues
                .get(&crate::queue::OWN)
                .is_none_or(|queue| queue.items.is_empty() && queue.waiting.is_none())
        {
            self.read_history = true;
            self.load_history();
        }
        if self.flag(Default::default(), "exit-unattached")
            && self.read_config
            && self.served
            && !self.leaving
            && !self.sessions.is_empty()
            && self
                .clients
                .values()
                .all(|client| client.session.is_none() && client.ending)
        {
            self.leave(OWN);
        }
        self.tell_sizes();
        self.partings.flush(&mut self.poller);
        let mut gone = Vec::new();
        let mut draws = true;
        while draws {
            self.draw_clients();
            self.start_wanted();
            self.give_controls();
            draws = false;
            for client in self.clients.values_mut() {
                match client.peer.flush() {
                    Ok(caught_up) => draws |= caught_up,
                    Err(_) => gone.push(client.id),
                }
                let more = client
                    .control
                    .as_ref()
                    .is_some_and(|control| control.has_more());
                client
                    .peer
                    .watch(&mut self.poller, CLIENT | u64::from(client.id), more);
            }
        }
        if gone.is_empty() {
            return;
        }
        for id in gone {
            self.lose_client(id);
        }
        // Others hear of that.
        self.settle();
    }

    /// End all, for `kill-server` in this queue, or for a signal.
    pub fn leave(&mut self, queue: u32) {
        log!("everything ends");
        // Whoever comes now finds no server, and not one that has no sessions.
        if let Some(listener) = self.listener.take() {
            let _ = self.poller.remove(listener.as_fd());
        }
        let early = |client: &&Client| {
            !client.greeted
                || client.id != queue
                    && client.session.is_none()
                    && self
                        .queues
                        .get(&client.id)
                        .is_some_and(|queue| !queue.items.is_empty())
        };
        let early: Vec<u32> = self
            .clients
            .values()
            .filter(early)
            .map(|client| client.id)
            .collect();
        for id in early {
            self.lose_client(id);
        }
        self.leaving = true;
        self.leaves_at = Some(Instant::now() + Duration::from_secs(2));
        self.after(Duration::from_secs(2), Timer::Nothing);
        if !self.sessions.is_empty() {
            self.happened("session-closed", Default::default(), "");
        }
        let clients: Vec<u32> = self.clients.keys().copied().collect();
        for id in clients {
            // How a program ended does not count now.
            if let Some(client) = self.clients.get_mut(&id) {
                client.status = u32::from(
                    client.failed || client.session.is_some() && client.control.is_none(),
                );
            }
            let message = if self
                .clients
                .get(&id)
                .is_some_and(|client| client.session.is_some())
            {
                "[server exited]"
            } else {
                ""
            };
            self.end_client(id, message);
        }
        let all: Vec<u32> = self.panes.keys().copied().collect();
        for pane in all {
            self.drop_pane(pane);
        }
        self.sessions.clear();
        self.windows.clear();
        for queue in self.queues.values_mut() {
            queue.items.clear();
        }
    }

    fn handle(&mut self, event: &Event) {
        let id = event.token & !KIND;
        match event.token & KIND {
            CLIENT => {
                let from_terminal = id & TERMINAL != 0;
                let id = id as u32;
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                if event.writable && client.peer.waiting() > 0 && client.peer.flush().is_err() {
                    return self.lose_client(id);
                }
                match event.readable.then_some(from_terminal) {
                    Some(true) => match client.peer.typed() {
                        Typed::Bytes(bytes) => self.typed(id, &bytes),
                        Typed::End => self.end_client(id, "[lost tty]"),
                        Typed::Nothing => {}
                    },
                    Some(false) => self.hear(id),
                    None => {}
                }
            }
            PANE => {
                let id = id as u32;
                if event.readable && !self.read_pane(id) {
                    return;
                }
                if event.writable {
                    self.flush_pane(id);
                }
            }
            JOB => {
                if id & 1 == 0 {
                    return self.read_job(id >> 1);
                }
                // Nobody reads any more if there is something to tell and nothing to write.
                match self.jobs.get(&(id >> 1)) {
                    Some(job) if job.waiting.is_empty() => self.close_input(id >> 1),
                    _ => self.write_job(id >> 1),
                }
            }
            FILE => self.step_file(id, true),
            _ => self.welcome(),
        }
    }

    fn welcome(&mut self) {
        while let Some(listener) = &self.listener {
            let stream = match bu_mux::front::accept(listener) {
                Ok(Some(stream)) => stream,
                Ok(None) => return,
                Err(wait) => {
                    let _ = self.poller.remove(listener.as_fd());
                    return self.after(wait, Timer::Listen);
                }
            };
            let Ok(uid) = bu_sys::socket::peer_user(stream.as_fd()) else {
                continue;
            };
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            let id = self.next[3];
            self.next[3] += 1;
            if self
                .poller
                .add(stream.as_fd(), CLIENT | u64::from(id), Interest::Read)
                .is_err()
            {
                continue;
            }
            log!("client {id} comes, of user {uid}");
            let mut client = Client::new(id, stream, uid);
            client.send(Kind::Welcome, GREETING.as_bytes());
            self.clients.insert(id, client);
        }
    }

    /// Take what a client says.
    fn hear(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        // The first word can have a terminal with it.
        let takes = (!client.greeted && client.uid == self.user.0)
            .then_some(<front::Options as Front>::make_raw as fn(&mut _));
        match client.peer.read(takes) {
            Ok(0) => return self.lose_client(id),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return
            }
            Err(_) => return self.lose_client(id),
            Ok(_) => {}
        }
        loop {
            let Some(client) = self.clients.get_mut(&id) else {
                return;
            };
            let (kind, body) = match client.peer.frames.next() {
                Ok(Some(frame)) => frame,
                Ok(None) => return,
                Err(_) => return self.lose_client(id),
            };
            if !client.greeted {
                if kind != Kind::Hello || self.greet(id, &body).is_none() {
                    return self.lose_client(id);
                }
                continue;
            }
            log!("from client {id}: {kind:?}, {}", crate::log::Start(&body));
            match kind {
                Kind::Input if client.control.is_some() => self.heard_lines(id, Some(&body)),
                Kind::DataEnd if client.control.is_some() => self.heard_lines(id, None),
                Kind::Size if client.control.is_some() => {}
                Kind::Input => self.typed(id, &body),
                Kind::Size => {
                    let mut fields = Taken(&body);
                    let size: Vec<u32> = std::iter::from_fn(|| fields.number()).collect();
                    if let [w, h, xpixel, ypixel] = size[..] {
                        self.client_resized(id, (w, h), (xpixel, ypixel));
                    }
                }
                Kind::Shown => client.peer.shown(&body),
                Kind::Returned => client.peer.returned(&body),
                Kind::Data => self.input_data(id, &body, false),
                Kind::DataEnd => {
                    if client.input.is_some() {
                        self.input_data(id, &body, true);
                    } else if client.session.is_some() {
                        self.end_client(id, "[lost tty]");
                    }
                }
                Kind::Back => {
                    if client.peer.is_back() {
                        (client.stopped, client.locked, client.dirty) = (false, false, true);
                        client.enter_terminal();
                        self.sizes_due = true;
                    }
                }
                _ => return self.lose_client(id),
            }
        }
    }

    /// A client says who it is and what it wants.
    fn greet(&mut self, id: u32, body: &[u8]) -> Option<()> {
        let mut fields = Taken(body);
        if fields.bytes()? != GREETING.as_bytes() {
            return None;
        }
        let flags = fields.number()?;
        let (term, features, tty, cwd, pid) = (
            fields.text()?,
            fields.text()?,
            fields.text()?,
            fields.text()?,
            fields.number()?,
        );
        let size = [
            fields.number()?,
            fields.number()?,
            fields.number()?,
            fields.number()?,
        ];
        let mut environment = Environment::default();
        for _ in 0..fields.number()? {
            let (name, value) = (fields.text()?, fields.text()?);
            environment.set(&name, Some(&value), false);
        }
        let words: Option<Vec<_>> = (0..fields.number()?)
            .map(|_| fields.text().map(crate::command::Arg::Text))
            .collect();
        let words = words?;
        let (before, quiet) = (fields.modes(), fields.modes());
        let count = self.counted();
        // Only the user, root, and those whom `server-access` added may come in, whoever can open the socket.
        let uid = self.clients.get(&id)?.uid;
        log!("client {id} is process {pid} at \"{tty}\", TERM {term}, features \"{features}\", flags {flags}, size {size:?}, folder {cwd}, {} words", words.len());
        let writes = self.rights(uid);
        let has = |flag: u32| flags & flag != 0;
        let client = self.clients.get_mut(&id)?;
        client.greeted = true;
        client.peer.terminal_was(
            before,
            quiet.map(|quiet| (quiet, crate::front_control::STRING_END)),
        );
        if writes.is_none() {
            if flags & front::CONTROL != 0 {
                client.control = Some(Box::default());
            }
            self.turn_away(id);
            return Some(());
        }
        (client.read_only, client.is_guest) = (writes == Some(false), writes == Some(false));
        client.name = if tty.is_empty() {
            format!("client-{pid}")
        } else {
            tty.clone()
        };
        (
            client.term,
            client.features,
            client.tty,
            client.cwd,
            client.pid,
            client.environment,
        ) = (term, features, tty, cwd, pid, environment);
        client.user = bu_sys::accounts::user_by_id(client.uid)
            .map(|user| crate::text::from_bytes(&user.name))
            .unwrap_or_default();
        client.utf8 = has(front::UTF8);
        (client.has_terminal, client.force_256, client.used) =
            (has(front::TERMINAL), has(front::COLORS_256), count);
        // Its windows have no size until it says so.
        if has(front::CONTROL) {
            client.control = Some(Box::default());
        } else {
            client.set_size((size[0], size[1]), (size[2], size[3]));
        }
        self.ready = true;
        self.served = true;
        let first = !self.read_config;
        if first {
            self.read_config = true;
            self.load_config();
        }
        if has(front::SHELL) {
            let shell = self.shell(self.current_of(OWN).into());
            let mut fields = crate::wire::Fields::default();
            fields.put(shell.as_bytes());
            self.clients.get_mut(&id)?.send(Kind::Exec, &fields.0);
            return Some(());
        }
        // The commands of others run at once: they may come from a program that the configuration waits for.
        let hold = if first { self.config_hold() } else { None };
        let state = State {
            queue: id,
            follows: true,
            by: Some(uid),
            ..State::default()
        };
        match self.parse_words(&words).and_then(|list| {
            if self.may(id, &list) {
                Ok(list)
            } else {
                Err(READ_ONLY.to_owned())
            }
        }) {
            Ok(list) => self.append(&list, state),
            Err(message) => {
                let client = self.clients.get_mut(&id)?;
                client.status = 1;
                client.complain(&message);
            }
        }
        // Its commands come after those of the configuration.
        if let Some(token) = hold {
            self.waiters
                .insert(token, crate::queue::Waiter { queue: id });
            self.queues.entry(id).or_default().waiting = Some(token);
        }
        Some(())
    }

    fn client_resized(&mut self, id: u32, size: (u32, u32), pixels: (u32, u32)) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let (before, cell) = ((client.width, client.height), client.cell);
        client.set_size(size, pixels);
        if client.cell != cell {
            self.sizes_due = true;
        }
        log!(
            "client {id} has {} columns and {} rows",
            client.width,
            client.height
        );
        client.dirty = true;
        if before == (client.width, client.height) && client.screen.is_some() {
            return;
        }
        client.overlay_resized();
        self.sizes_due = true;
        if let Some(session) = self.clients.get(&id).and_then(|client| client.session) {
            self.notify_client("client-resized", id, session);
        }
    }

    /// A client is gone, whether it said so or not.
    fn lose_client(&mut self, id: u32) {
        self.close_overlay(id);
        self.close_prompt(id);
        let Some(mut client) = self.clients.remove(&id) else {
            return;
        };
        log!("client {id} is gone");
        client.leave_terminal();
        client.peer.close(&mut self.poller, &mut self.partings);
        if !self.partings.is_empty() {
            self.after(bu_mux::direct::PARTING, Timer::Nothing);
        }
        self.queues.remove(&id);
        self.waiters.retain(|_, waiter| waiter.queue != id);
        self.forget_waiting(id);
        if let Some(session) = client.session {
            let target = self.target_of(session);
            self.notify_of("client-detached", target, Some(client.name));
            self.session_left(session);
            self.refocus();
        }
    }

    fn reap(&mut self) {
        while let Ok(Some((pid, status))) = bu_sys::shell::wait(-1, false, false) {
            let end = end_of(status);
            if self.job_ended(pid, end) {
                continue;
            }
            let Some(pane) = self
                .panes
                .values_mut()
                .find(|pane| pane.pid == pid && pane.terminal.is_some())
            else {
                continue;
            };
            pane.ended = Some(end);
            let id = pane.id;
            // What it wrote last may still be on its way.
            if self.read_pane(id) {
                while self
                    .panes
                    .get(&id)
                    .is_some_and(|pane| pane.terminal.is_some())
                    && self.has_output(id)
                {
                    if !self.read_pane(id) {
                        break;
                    }
                }
                self.pane_ended(id);
            }
        }
    }

    /// Whether the terminal of a pane has something to read now.
    fn has_output(&self, id: u32) -> bool {
        let Some(terminal) = self.panes.get(&id).and_then(|pane| pane.terminal.as_ref()) else {
            return false;
        };
        let Ok(mut poller) = Poller::new() else {
            return false;
        };
        let mut events = Vec::new();
        let _ = poller.add(terminal.as_fd(), 0, Interest::Read);
        let _ = poller.wait(&mut events, Some(Duration::ZERO), SignalSet::default());
        events.iter().any(|event| event.readable)
    }

    /// Do what the time has come for.
    fn ring(&mut self) {
        let now = Instant::now();
        while let Some(entry) = self
            .timers
            .first_entry()
            .filter(|entry| entry.key().0 <= now)
        {
            let timer = entry.remove();
            self.timed(timer);
        }
    }

    fn timed(&mut self, timer: Timer) {
        match timer {
            Timer::Nothing => {}
            Timer::File(token) => self.step_file(token, false),
            Timer::Listen => {
                if let Some(listener) = &self.listener {
                    let _ = self
                        .poller
                        .add(listener.as_fd(), LISTENER, Interest::Accept);
                }
            }
            Timer::Message(id, number) => {
                if let Some(client) = self.clients.get_mut(&id).filter(|client| {
                    client
                        .message
                        .as_ref()
                        .is_some_and(|message| message.number == number)
                }) {
                    client.message = None;
                    client.dirty = true;
                }
            }
            Timer::Table(id, number) => {
                if self
                    .clients
                    .get(&id)
                    .is_some_and(|client| client.table_number == number)
                {
                    self.reset_table(id);
                }
            }
            Timer::Escape(id, number) => {
                if self
                    .clients
                    .get(&id)
                    .is_some_and(|client| client.escape_number == number)
                {
                    self.keys_expired(id);
                }
            }
            Timer::Status(id) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    (client.status_time, client.dirty) = (0, true);
                }
                self.set_status_timer(id);
            }
            Timer::Draw(id) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.draw_due = false;
                }
            }
            Timer::Rename(window) => self.check_name(window),
            Timer::Silence(window) => self.watch_silence(window),
            Timer::Lock(id) => self.lock_idle(id),
            Timer::Numbers(id, number) => self.numbers_over(id, number),
            Timer::Delayed(later) => self.delayed(&later),
            Timer::Clock(pane) => self.clock_tick(pane),
            Timer::Click(id, number) => self.click_over(id, number),
            Timer::Scroll(id, number) => self.scroll_selection(id, number),
            Timer::Reports(id) => self.tell_reports(id),
            Timer::Gone(id, pid) => {
                // The pane can have another program by now.
                if self.panes.get(&id).is_some_and(|pane| pane.pid == pid) {
                    self.pane_ended(id);
                }
            }
            Timer::Shown(command) => {
                let time = now();
                // Only what the status line still shows runs again, and it asks for that itself.
                if self
                    .shown
                    .get(&command)
                    .is_some_and(|shown| !shown.running && time - shown.used > 3600)
                {
                    self.shown.remove(&command);
                }
            }
        }
    }

    fn draw_clients(&mut self) {
        // What was left out could have changed anything on the terminal.
        for client in self.clients.values_mut() {
            if client.peer.has_missed() {
                (client.screen, client.dirty) = (None, true);
            }
        }
        let due: Vec<u32> = self
            .clients
            .values()
            .filter(|client| {
                (client.dirty || client.has_output)
                    && client.session.is_some()
                    && !client.stopped
                    && !client.locked
                    && client.peer.keeps_up()
                    && !client.draw_due
                    && client.control.is_none()
            })
            .map(|client| client.id)
            .collect();
        for id in due {
            let Some(client) = self.clients.get_mut(&id) else {
                continue;
            };
            let since = client.drawn.elapsed();
            if since < FRAME && client.busy >= AT_ONCE {
                client.draw_due = true;
                self.after(FRAME - since, Timer::Draw(id));
                continue;
            }
            // So many frames right after each other are a program that draws, and not a key and its echo, or a new window and its prompt.
            client.busy = if since < FRAME {
                client.busy + 1
            } else if since < 4 * FRAME {
                client.busy.saturating_sub(1)
            } else {
                0
            };
            client.drawn = Instant::now();
            self.draw(id);
        }
    }

    /// The terminal of a client, with what the options know of it.
    pub fn terminal_for(&self, client: &Client) -> Result<Terminal, String> {
        let place = Default::default();
        let applies = |entry: &str| {
            let (pattern, rest) = entry.split_once(':')?;
            crate::format::glob(pattern, &client.term, false).then(|| rest.to_owned())
        };
        let mut given = crate::terminal::named(&client.features);
        for (_, entry) in self.array(place, "terminal-features") {
            given |= applies(&entry).map_or(0, |list| crate::terminal::named(&list));
        }
        if client.force_256 {
            given |= crate::terminal::COLORS_256;
        }
        let overrides: Vec<String> = self
            .array(place, "terminal-overrides")
            .iter()
            .filter_map(|(_, entry)| applies(entry))
            .flat_map(|list| list.split(':').map(str::to_owned).collect::<Vec<_>>())
            .collect();
        Terminal::new(&client.term, given, &overrides, client.utf8)
    }

    /// Take the options into account that something else depends on.
    pub fn settle_options(&mut self) {
        let panes: Vec<u32> = self.panes.keys().copied().collect();
        for pane in panes {
            self.settle_pane(pane);
        }
        self.sizes_due = true;
        let windows: Vec<u32> = self.windows.keys().copied().collect();
        self.timers
            .retain(|_, timer| !matches!(timer, Timer::Silence(_)));
        for window in windows {
            self.fit(window);
            self.watch_silence(window);
        }
        let focuses = self.flag(Default::default(), "focus-events");
        let clients: Vec<u32> = self
            .clients
            .values()
            .filter(|client| client.session.is_some())
            .map(|client| client.id)
            .collect();
        for id in clients {
            self.set_status_timer(id);
            let known = self
                .clients
                .get(&id)
                .map(|client| crate::client::known_keys(self, &client.terminal))
                .unwrap_or_default();
            let usual = self.usual_table(id);
            let Some(client) = self.clients.get_mut(&id) else {
                continue;
            };
            if client.terminal.wants_focus != focuses {
                client.terminal.wants_focus = focuses;
                if client.terminal.can(crate::terminal::FOCUS) {
                    client.send_raw(if focuses {
                        b"\x1b[?1004h"
                    } else {
                        b"\x1b[?1004l"
                    });
                }
            }
            client.decoder.known = known;
            if client.repeats.is_none() && client.table != "prefix" {
                client.table = usual;
            }
        }
        self.redraw_all();
    }
}
