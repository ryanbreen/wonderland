//! Commands wait in queues, one for each client and one for the server, and run one after the other.
use crate::{
    command::{Command, List},
    format::Context,
    keys::Key,
    mode::Mode,
    model::{Server, Target},
    mouse,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

/// The queue that belongs to no client.
pub const OWN: u32 = 0;

/// What commands know besides their arguments.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub queue: u32,
    /// Where the commands are, without a target of their own.
    pub current: Target,
    /// Whether that place is where the client is by now, and not the one where the commands began.
    pub follows: bool,
    /// The place that one of the commands went to, for those after it.
    pub moved: Rc<Cell<Option<Target>>>,
    pub key: Option<Key>,
    pub mouse: Option<mouse::Event>,
    pub extra: Rc<Vec<(String, String)>>,
    /// They come from a configuration file that is read at the start.
    pub config: bool,
    /// They run for a hook, so no hook runs for them.
    pub hook: bool,
    /// A client in control mode wrote them.
    pub typed: bool,
    /// The user who asked for them. Nobody did when they come from a hook or a configuration file.
    pub by: Option<u32>,
}

impl State {
    /// The same for commands that have their own place.
    pub fn at(&self, current: Target) -> Self {
        Self {
            current,
            follows: false,
            moved: Rc::default(),
            ..self.clone()
        }
    }
}

pub struct Item {
    pub command: Rc<Command>,
    pub state: Rc<State>,
    /// When one command of a group fails, the others do not run.
    group: u64,
}

#[derive(Default)]
pub struct Queue {
    pub items: VecDeque<Item>,
    pub waiting: Option<u64>,
    /// The list that the last command was of.
    group: u64,
}

/// What is to happen when something that a queue waits for is there.
pub struct Waiter {
    pub queue: u32,
}

/// How a command ended.
pub enum Flow {
    Next,
    /// The queue goes on when this is resumed.
    Wait(u64),
    /// The rest of the queue does not run.
    Stop,
}

pub type Outcome = Result<Flow, String>;

#[derive(Clone, Debug)]
pub enum Timer {
    /// The server listens again.
    Listen,
    /// A message goes.
    Message(u32, u64),
    /// The key table of a client is the usual one again.
    Table(u32, u64),
    /// An escape was a key of its own.
    Escape(u32, u64),
    /// The status line of a client is due.
    Status(u32),
    Draw(u32),
    /// A window takes the name of its command.
    Rename(u32),
    Silence(u32),
    Lock(u32),
    /// The numbers of the panes go.
    Numbers(u32, u64),
    /// Run what a `run-shell` is for.
    Delayed(Rc<crate::run::Later>),
    Clock(u32),
    Click(u32, u64),
    /// A selection with the mouse goes on past an edge.
    Scroll(u32, u64),
    /// The formats that a client in control mode wants to hear about.
    Reports(u32),
    /// The terminal of a pane has closed, and this program in it should have ended.
    Gone(u32, i32),
    Nothing,
    Shown(String),
    /// A file is looked at again.
    File(u64),
}

impl Server {
    pub fn after(&mut self, time: Duration, timer: Timer) {
        let number = self.counted();
        self.timers.insert((Instant::now() + time, number), timer);
    }

    /// Put commands at the end of a queue.
    pub fn append(&mut self, list: &List, state: State) {
        let items = self.items(list, state);
        if let Some(first) = items.first() {
            self.queues
                .entry(first.state.queue)
                .or_default()
                .items
                .extend(items);
        }
    }

    /// Put commands before all others of a queue.
    pub fn insert(&mut self, list: &List, state: State) {
        let items = self.items(list, state);
        let Some(first) = items.first() else { return };
        let queue = self.queues.entry(first.state.queue).or_default();
        for item in items.into_iter().rev() {
            queue.items.push_front(item);
        }
    }

    fn items(&mut self, list: &List, state: State) -> Vec<Item> {
        let state = Rc::new(state);
        let mut items = Vec::new();
        for group in &list.0 {
            let number = self.counted();
            items.extend(group.iter().map(|command| Item {
                command: command.clone(),
                state: state.clone(),
                group: number,
            }));
        }
        items
    }

    /// Make a queue wait until this number is resumed.
    pub fn hold(&mut self, queue: u32) -> u64 {
        let token = self.counted();
        self.waiters.insert(token, Waiter { queue });
        token
    }

    pub fn resume(&mut self, token: u64) {
        let Some(waiter) = self.waiters.remove(&token) else {
            return;
        };
        if let Some(queue) = self
            .queues
            .get_mut(&waiter.queue)
            .filter(|queue| queue.waiting == Some(token))
        {
            queue.waiting = None;
        }
    }

    /// Run all commands that can run now.
    pub fn run_queues(&mut self) {
        loop {
            let ready = self
                .queues
                .iter()
                .find(|&(&id, queue)| {
                    queue.waiting.is_none() && !queue.items.is_empty() && self.reads_answers(id)
                })
                .map(|(&id, _)| id);
            let Some(id) = ready else {
                if self.take_answer() || self.release_held() || self.run_line() {
                    continue;
                }
                break;
            };
            // Those of one queue run until it has to wait: what an event asks for comes after them.
            while self.reads_answers(id) {
                let Some(item) = self
                    .queues
                    .get_mut(&id)
                    .filter(|queue| queue.waiting.is_none())
                    .and_then(|queue| queue.items.pop_front())
                else {
                    break;
                };
                self.run_item(id, item);
            }
        }
        // A client without a session ends when its commands have, and one in control mode after its last line.
        let done: Vec<u32> = self
            .clients
            .values()
            .filter(|client| {
                client.greeted
                    && !client.ending
                    && (client.session.is_none() && self.has_run(client.id)
                        || self.is_through(client))
            })
            .map(|client| client.id)
            .collect();
        for id in done {
            self.tell_events(id);
            self.give_up(id);
        }
    }

    fn run_item(&mut self, id: u32, item: Item) {
        let Item {
            command,
            state,
            group,
        } = item;
        // The place where it runs may be gone.
        let known = state
            .moved
            .get()
            .or(Some(state.current).filter(|_| !state.follows))
            .filter(|place| self.is_there(place));
        let current = known.unwrap_or_else(|| self.current_of(id));
        let state = if current == state.current {
            state
        } else {
            Rc::new(State {
                current,
                ..(*state).clone()
            })
        };
        if !state.config {
            self.log_command(id, &command, state.key);
        }
        if let Some(queue) = self.queues.get_mut(&id) {
            queue.group = group;
        }
        log!("queue {id} runs: {}", command.text());
        self.begin_block(id, &state);
        let result = match self.refusal(&state, &command) {
            Some(message) => Err(message.to_owned()),
            None => self.run(&command, &state),
        };
        if let Err(message) = &result {
            log!("queue {id}: {} fails: {message}", command.name());
        }
        if let Err(message) = &result {
            self.complain(&command, &state, message);
        }
        self.end_block(id, result.is_err());
        match result {
            Ok(flow) => {
                if let Flow::Wait(token) = flow {
                    // It may have been resumed already.
                    if self.waiters.contains_key(&token) {
                        if let Some(queue) = self.queues.get_mut(&id) {
                            queue.waiting = Some(token);
                        }
                    }
                }
                if matches!(flow, Flow::Stop) {
                    if let Some(queue) = self.queues.get_mut(&id) {
                        queue.items.clear();
                    }
                }
                if !state.hook {
                    self.run_hook(
                        &format!("after-{}", command.name()),
                        &state,
                        &self.after_target(&command, &state),
                    );
                }
            }
            Err(_) => {
                self.end_list(id);
                if !state.hook {
                    self.run_hook("command-error", &state, &state.current);
                }
            }
        }
    }

    /// A command failed, so those after it in its list do not run.
    pub fn end_list(&mut self, id: u32) {
        let Some(queue) = self.queues.get_mut(&id) else {
            return;
        };
        // The commands of a hook can stand before them.
        let failed = queue.group;
        queue.items.retain(|item| item.group != failed);
    }

    fn is_there(&self, place: &Target) -> bool {
        let link = place
            .session
            .and_then(|id| self.sessions.get(&id))
            .and_then(|session| session.windows.get(&place.index?));
        let pane = place.pane.and_then(|id| self.panes.get(&id));
        link.is_some_and(|link| Some(link.window) == place.window)
            && pane.is_some_and(|pane| Some(pane.window) == place.window)
    }

    fn log_command(&mut self, id: u32, command: &Command, key: Option<Key>) {
        let name = self
            .clients
            .get(&id)
            .map(|client| client.name.clone())
            .filter(|name| !name.is_empty());
        let text = command.text();
        self.log(&match name {
            Some(name) => match key {
                Some(key) => format!("{name} key {key}: {text}"),
                None => format!("{name} command: {text}"),
            },
            None => format!("command: {text}"),
        });
    }

    /// The place for the hook of a command.
    fn after_target(&self, command: &Command, state: &State) -> Target {
        command
            .value('t')
            .and_then(|name| self.target_pane(Some(name), state).ok())
            .or(state.moved.get())
            .unwrap_or(state.current)
    }

    /// Run the commands of a hook next.
    pub fn run_hook(&mut self, name: &str, state: &State, target: &Target) {
        let Some(crate::options::Value::Array(all)) = self.option((*target).into(), name) else {
            return;
        };
        if all.is_empty() {
            return;
        }
        let all: Vec<String> = all.values().cloned().collect();
        let mut extra = (*state.extra).clone();
        extra.push(("hook".to_owned(), name.to_owned()));
        if let Some(client) = self.clients.get(&state.queue) {
            extra.push(("hook_client".to_owned(), client.name.clone()));
        }
        for text in all.iter().rev() {
            match self.parse(text) {
                Ok(list) => self.insert(
                    &list,
                    State {
                        hook: true,
                        typed: false,
                        by: None,
                        extra: Rc::new(extra.clone()),
                        ..state.at(*target)
                    },
                ),
                Err(message) => self.log(&message),
            }
        }
    }

    /// Tell of an event with its hook. It runs in the server's own queue.
    pub fn notify(&mut self, name: &str, target: Target) {
        self.notify_of(name, target, None);
    }

    /// Something happened to a client, which may have no session now.
    pub fn notify_client(&mut self, name: &str, id: u32, session: u32) {
        let client = self.clients.get(&id).map(|client| client.name.clone());
        self.notify_of(name, self.target_of(session), client);
    }

    /// Run the hooks of an event. They know only what the event is about.
    pub fn notify_of(&mut self, name: &str, target: Target, client: Option<String>) {
        log!(
            "event {name}: session {:?}, window {:?}, pane {:?}",
            target.session,
            target.window,
            target.pane
        );
        self.follow(name, target);
        self.happened(name, target, client.as_deref().unwrap_or_default());
        let mut extra = vec![("hook".to_owned(), name.to_owned())];
        let mut add = |name: &str, value: String| extra.push((name.to_owned(), value));
        let both =
            matches!(name, "window-linked" | "window-unlinked") || name.starts_with("alert-");
        if let Some(client) = client {
            add("hook_client", client);
        }
        if let Some(session) = target
            .session
            .and_then(|id| self.sessions.get(&id))
            .filter(|_| both || name.starts_with("session-"))
        {
            add("hook_session", format!("${}", session.id));
            add("hook_session_name", session.name.clone());
        }
        if let Some(window) = target
            .window
            .and_then(|id| self.windows.get(&id))
            .filter(|_| both || name.starts_with("window-"))
        {
            add("hook_window", format!("@{}", window.id));
            add("hook_window_name", window.name.clone());
        }
        if let Some(pane) = target.pane.filter(|_| name.starts_with("pane-")) {
            add("hook_pane", format!("%{pane}"));
        }
        let Some(crate::options::Value::Array(all)) = self.option(target.into(), name) else {
            return;
        };
        let all: Vec<String> = all.values().cloned().collect();
        for text in all {
            match self.parse(&text) {
                Ok(list) => self.append(
                    &list,
                    State {
                        queue: OWN,
                        hook: true,
                        current: target,
                        extra: Rc::new(extra.clone()),
                        ..State::default()
                    },
                ),
                Err(message) => self.log(&message),
            }
        }
    }

    /// What shows an event besides the hooks: the name of a window, and lists to choose from.
    fn follow(&mut self, name: &str, target: Target) {
        match (target.window, name) {
            (Some(window), "pane-mode-changed") => self.check_name(window),
            // The command of a new pane may not have begun.
            (Some(window), "window-pane-changed" | "window-resized") => {
                self.after(Duration::from_millis(100), Timer::Rename(window))
            }
            _ => {}
        }
        if name.starts_with("client-") || name.starts_with("pane-") {
            return;
        }
        let choosing: Vec<u32> = self
            .panes
            .iter()
            .filter(|(_, pane)| matches!(pane.mode(), Some(Mode::Choose(_))))
            .map(|(_, pane)| pane.window)
            .collect();
        for window in choosing {
            self.refresh_choosers(window);
            self.redraw_window(window);
        }
    }

    /// What a format in a command is about.
    pub fn context(&self, state: &State, target: Target) -> Context {
        let client = self.client_of(state);
        let guest = self.only_looks(state);
        Context {
            target,
            client,
            extra: state.extra.clone(),
            mouse: state.mouse,
            quiet: guest,
            guest,
            ..Context::default()
        }
    }

    /// The client that runs these commands, or the best one for them.
    pub fn client_of(&self, state: &State) -> Option<u32> {
        if self
            .clients
            .get(&state.queue)
            .is_some_and(|client| client.session.is_some())
        {
            return Some(state.queue);
        }
        let own = self
            .clients
            .get(&state.queue)
            .and_then(|client| client.environment.get("TMUX_PANE").map(str::to_owned));
        let session = own.and_then(|_| state.current.session);
        let best = |session: Option<u32>| {
            let all = self.clients.values().filter(|client| {
                client.session.is_some() && (session.is_none() || client.session == session)
            });
            all.max_by_key(|client| client.used).map(|client| client.id)
        };
        session
            .and_then(|session| best(Some(session)))
            .or_else(|| best(None))
    }

    /// Print a line for whoever ran a command.
    pub fn print(&mut self, state: &State, text: &str) {
        self.print_bytes(state, format!("{text}\n").as_bytes());
    }

    pub fn print_bytes(&mut self, state: &State, bytes: &[u8]) {
        match self.clients.get_mut(&state.queue) {
            Some(client) if client.session.is_none() || client.control.is_some() => {
                client.print(&crate::text::printable(
                    &crate::text::from_bytes(bytes),
                    client.utf8 || client.control.is_some(),
                ))
            }
            Some(client) => {
                let session = client.session;
                let pane = session
                    .map(|session| self.target_of(session))
                    .and_then(|target| target.pane);
                if let Some(pane) = pane {
                    self.show_text(pane, &crate::text::from_bytes(bytes));
                }
            }
            None => {
                if state.config {
                    self.config_errors
                        .extend(crate::text::from_bytes(bytes).lines().map(str::to_owned));
                }
            }
        }
    }

    fn complain(&mut self, command: &Command, state: &State, message: &str) {
        if message.is_empty() {
            return;
        }
        let place = command
            .place
            .as_ref()
            .map(|(file, line)| format!("{file}:{line}: "))
            .unwrap_or_default();
        match self.clients.get_mut(&state.queue) {
            Some(client) if client.session.is_none() => {
                (client.status, client.failed) = (1, true);
                client.complain(message);
            }
            Some(client) if client.control.is_some() => {
                client.status = 1;
                client.complain(message);
            }
            Some(_) => {
                let mut letters = message.chars();
                let first = letters
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>())
                    .unwrap_or_default();
                self.show_message(state.queue, &(first + letters.as_str()), None, false);
            }
            None => {
                if state.config {
                    self.config_errors.push(place + message);
                }
                self.log(message);
            }
        }
    }
}
