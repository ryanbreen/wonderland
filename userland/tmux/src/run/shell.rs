//! Shell commands, conditions, and channels that commands wait at.
use crate::{
    command::{Arg, Command, List, Origin},
    format::is_true,
    jobs::For,
    model::{End, Server},
    queue::{Flow, Outcome, State, Timer, OWN},
};
use std::{collections::VecDeque, rc::Rc, time::Duration};

/// What `wait-for` waits at, by its name.
#[derive(Default)]
pub struct Channel {
    /// Somebody woke it before anybody waited.
    woken: bool,
    locked: bool,
    waiting: Vec<(u64, u32)>,
    lockers: VecDeque<(u64, u32)>,
}

/// What `run-shell -d` does when the time has come.
#[derive(Debug)]
pub struct Later {
    command: Option<String>,
    /// The commands are ours, and not those of a shell.
    own: bool,
    pane: Option<u32>,
    folder: Option<String>,
    token: Option<u64>,
    state: State,
}

impl Server {
    pub fn run_shell(&mut self, command: &Command, state: &State) -> Outcome {
        let found = self.target_pane(command.value('t'), state);
        let given = command.has('t') && found.is_ok();
        let target = found.unwrap_or(state.current);
        let delay = match command.value('d') {
            Some(text) => Some(
                text.parse::<f64>()
                    .ok()
                    .filter(|time| (0.0..1e9).contains(time))
                    .ok_or_else(|| format!("invalid delay time: {text}"))?,
            ),
            None => None,
        };
        let behind = command.has('b');
        let mut state = if command.has('C') && command.has('t') {
            state.at(target)
        } else {
            state.clone()
        };
        state.typed &= !behind;
        let text = command.arg(0).map(|text| {
            if matches!(command.args[0], Arg::List(_)) {
                text
            } else if command.has('C') {
                self.told_as_commands(&state, target, &text)
            } else {
                self.told_for(&state, target, &text)
            }
        });
        if text.is_none() && delay.is_none() {
            return Ok(Flow::Next);
        }
        let shown = if given || behind { target.pane } else { None };
        let folder = command
            .value('c')
            .map(|path| self.told_for(&state, target, path))
            .or_else(|| self.folder_of(&state));
        let token = (!behind).then(|| self.hold(state.queue));
        if behind {
            state.queue = if self
                .clients
                .get(&state.queue)
                .is_some_and(|client| client.session.is_some())
            {
                state.queue
            } else {
                OWN
            };
        }
        let later = Rc::new(Later {
            command: text,
            own: command.has('C'),
            pane: shown,
            folder,
            token,
            state,
        });
        match delay {
            Some(time) => self.after(Duration::from_secs_f64(time), Timer::Delayed(later)),
            None => self.delayed(&later),
        }
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    /// Start what a `run-shell` is for.
    pub fn delayed(&mut self, later: &Later) {
        let Later {
            command,
            own,
            pane,
            folder,
            token,
            state,
        } = later;
        let finished = |server: &mut Self| {
            if let Some(token) = *token {
                server.resume(token);
            }
        };
        let Some(command) = command else {
            return finished(self);
        };
        if let Some(message) = self.demoted(state) {
            self.tell_error(state, message);
            return finished(self);
        }
        if *own {
            match self.parse(command) {
                Ok(list) => {
                    if token.is_some() {
                        self.insert(&list, state.clone());
                    } else {
                        self.append(&list, state.clone());
                    }
                }
                Err(message) => self.tell_error(state, &message),
            }
            return finished(self);
        }
        let purpose = For::Run {
            token: *token,
            state: state.clone(),
            pane: *pane,
            command: command.clone(),
        };
        if let Err(error) = self.start_job(
            command,
            state.current.session,
            folder.as_deref(),
            (false, true),
            purpose,
        ) {
            self.tell_error(
                state,
                &format!("{command}: {}", bu_diag::file_error(&error)),
            );
            finished(self);
        }
    }

    /// A shell command has ended: show what it said.
    pub fn ran(&mut self, state: &State, pane: Option<u32>, command: &str, text: &str, end: End) {
        let mut text = text.to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        match end {
            End::Status(0) => {}
            End::Status(status) => text += &format!("'{command}' returned {status}\n"),
            End::Signal(signal) => text += &format!("'{command}' terminated by signal {signal}\n"),
            End::Unknown => {}
        }
        if text.is_empty() {
            return;
        }
        match pane.filter(|pane| self.panes.contains_key(pane)) {
            Some(pane) => self.show_text(pane, &text),
            None if state.queue == OWN => match state
                .current
                .pane
                .filter(|pane| self.panes.contains_key(pane))
            {
                Some(pane) => self.show_text(pane, &text),
                None => self.config_errors.extend(text.lines().map(str::to_owned)),
            },
            None => self.print_bytes(state, &crate::text::to_bytes(&text)),
        }
    }

    pub fn if_shell(&mut self, command: &Command, state: &State) -> Outcome {
        let target = self
            .target_pane(command.value('t'), state)
            .unwrap_or(state.current);
        let condition = self.told_for(state, target, &command.arg(0).unwrap_or_default());
        let state = if command.has('t') {
            state.at(target)
        } else {
            state.clone()
        };
        let choice = |at: usize| command.args.get(at).cloned();
        if command.has('F') {
            if let Some(chosen) = choice(if is_true(&condition) { 1 } else { 2 }) {
                let list = self.list_of(&chosen, &command.place)?;
                self.insert(&list, state);
            }
            return Ok(Flow::Next);
        }
        let folder = self.folder_of(&state);
        let token = (!command.has('b')).then(|| self.hold(state.queue));
        let purpose = For::If {
            token,
            state: state.clone(),
            yes: choice(1),
            no: choice(2),
            place: command.place.clone(),
        };
        self.start_job(
            &condition,
            state.current.session,
            folder.as_deref(),
            (false, false),
            purpose,
        )
        .map_err(|error| {
            format!(
                "failed to run command: {condition}: {}",
                bu_diag::file_error(&error)
            )
        })?;
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    /// The commands of an argument, whether they were read already or not.
    pub fn list_of(&mut self, arg: &Arg, place: &Origin) -> Result<Rc<List>, String> {
        let text = match arg {
            Arg::List(list) => return Ok(list.clone()),
            Arg::Text(text) => text,
        };
        let mut list = self.parse(text).map_err(|message| match place {
            Some((file, line)) => format!("{file}:{line}: {message}"),
            None => message,
        })?;
        for command in list.0.iter_mut().flatten() {
            Rc::make_mut(command).place = place.clone();
        }
        Ok(Rc::new(list))
    }

    /// The condition of an `if-shell` is known.
    pub fn decided(
        &mut self,
        chosen: Option<Arg>,
        place: &Origin,
        state: State,
        token: Option<u64>,
    ) {
        if let Some(chosen) = chosen {
            match self.list_of(&chosen, place) {
                Ok(list) if token.is_some() => self.insert(&list, state),
                Ok(list) => {
                    let queue = if self.clients.contains_key(&state.queue) {
                        state.queue
                    } else {
                        OWN
                    };
                    self.append(
                        &list,
                        State {
                            queue,
                            typed: false,
                            ..state
                        },
                    );
                }
                Err(message) => self.tell_error(&state, &message),
            }
        }
        if let Some(token) = token {
            self.resume(token);
        }
    }

    pub fn wait_for(&mut self, command: &Command, state: &State) -> Outcome {
        let name = command.arg(0).unwrap_or_default();
        let queue = state.queue;
        if command.has('S') {
            let channel = self.channels.entry(name.clone()).or_default();
            let waiting = std::mem::take(&mut channel.waiting);
            if waiting.is_empty() {
                channel.woken = true;
            }
            for (token, _) in waiting {
                self.resume(token);
            }
            self.settle_channel(&name);
            return Ok(Flow::Next);
        }
        if command.has('U') {
            let next = match self.channels.get_mut(&name) {
                Some(channel) if channel.locked => {
                    let next = channel.lockers.pop_front();
                    channel.locked = next.is_some();
                    next
                }
                _ => return Err(format!("channel {name} not locked")),
            };
            if let Some((token, _)) = next {
                self.resume(token);
            }
            self.settle_channel(&name);
            return Ok(Flow::Next);
        }
        let locks = command.has('L');
        let channel = self.channels.entry(name.clone()).or_default();
        let ready = if locks {
            !std::mem::replace(&mut channel.locked, true)
        } else {
            std::mem::take(&mut channel.woken)
        };
        if ready {
            self.settle_channel(&name);
            return Ok(Flow::Next);
        }
        let token = self.hold(queue);
        if let Some(channel) = self.channels.get_mut(&name) {
            if locks {
                channel.lockers.push_back((token, queue));
            } else {
                channel.waiting.push((token, queue));
            }
        }
        Ok(Flow::Wait(token))
    }

    /// Forget a channel that nobody needs.
    fn settle_channel(&mut self, name: &str) {
        if self
            .channels
            .get(name)
            .is_some_and(|channel| !channel.woken && !channel.locked && channel.waiting.is_empty())
        {
            self.channels.remove(name);
        }
    }

    /// A client that waited is gone.
    pub fn leave_channels(&mut self, client: u32) {
        for channel in self.channels.values_mut() {
            channel.waiting.retain(|&(_, queue)| queue != client);
            channel.lockers.retain(|&(_, queue)| queue != client);
        }
        self.channels
            .retain(|_, channel| channel.woken || channel.locked || !channel.waiting.is_empty());
    }
}
