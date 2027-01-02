//! What is typed: which table has a key, and what goes to the program in a pane.
use crate::{
    keys::{encode, Base, Decoder, Input, Key, Modes, Step},
    model::{now, Binding, Place, Server, Target},
    mouse::Event,
    queue::{State, Timer},
    text,
};
use std::time::{Duration, Instant};

const PASTE_BEGINS: &[u8] = b"\x1b[200~";
pub const PASTE_ENDS: &[u8] = b"\x1b[201~";

impl Server {
    /// The table that a client has when nothing else was asked for.
    pub fn usual_table(&self, id: u32) -> String {
        let session = self.clients.get(&id).and_then(|client| client.session);
        self.text(
            Place {
                session,
                ..Place::default()
            },
            "key-table",
        )
        .to_owned()
    }

    pub fn reset_table(&mut self, id: u32) {
        let usual = self.usual_table(id);
        self.set_table(id, &usual, None);
    }

    /// Look the next keys up in another table, for a time or until one was typed.
    pub fn set_table(&mut self, id: u32, table: &str, time: Option<Duration>) {
        let number = self.counted();
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        if client.table != table {
            client.dirty = true;
        }
        client.table = table.to_owned();
        client.table_number = number;
        client.repeats = time.map(|time| Instant::now() + time);
        if let Some(time) = time {
            self.after(time, Timer::Table(id, number));
        }
    }

    /// Bytes from the terminal of a client.
    pub fn typed(&mut self, id: u32, bytes: &[u8]) {
        log!("typed at client {id}, {}", crate::log::Start(bytes));
        let count = self.counted();
        let time = now();
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(session) = client.session else {
            return;
        };
        client.decoder.waiting.extend_from_slice(bytes);
        client.escape_number = 0;
        self.take_keys(id, false);
        let latest = self
            .clients
            .values()
            .filter(|client| client.session.is_some())
            .max_by_key(|client| client.used)
            .map(|client| client.id);
        if let Some(client) = self.clients.get_mut(&id) {
            (client.used, client.activity) = (count, time);
        }
        if latest != Some(id) {
            self.sizes_due = true;
            self.notify_client("client-active", id, session);
        }
        if let Some(session) = self.sessions.get_mut(&session) {
            (session.activity, session.used) = (time, count);
        }
        self.lock_later(id);
    }

    pub fn keys_expired(&mut self, id: u32) {
        self.take_keys(id, true);
    }

    fn take_keys(&mut self, id: u32, expired: bool) {
        loop {
            let Some(client) = self
                .clients
                .get_mut(&id)
                .filter(|client| client.session.is_some())
            else {
                return;
            };
            if client.pastes && self.take_paste(id) {
                return;
            }
            let Some(client) = self.clients.get_mut(&id) else {
                return;
            };
            match client.decoder.next(expired) {
                Step::Empty => return,
                Step::Wait => {
                    let number = self.counted();
                    // An answer or a paste that has begun is no key, so it gets more time.
                    let Some(client) = self.clients.get_mut(&id) else {
                        return;
                    };
                    client.escape_number = number;
                    let begun = client.decoder.waiting.len() > 3;
                    let time = self.number(Place::default(), "escape-time").max(if begun {
                        500
                    } else {
                        1
                    }) as u64;
                    return self.after(Duration::from_millis(time), Timer::Escape(id, number));
                }
                Step::Got(input) => {
                    self.take(id, input);
                    // The next key may be for what this one did.
                    self.run_queues();
                }
            }
        }
    }

    /// Give pasted text to the pane at once. Whether more of it is to come.
    fn take_paste(&mut self, id: u32) -> bool {
        let target = self.current_of(id);
        let Some(client) = self.clients.get_mut(&id) else {
            return true;
        };
        // It is typed there, and the decoder finds its end.
        if client.prompt.is_some() || client.overlay.is_some() {
            return false;
        }
        let waiting = &mut client.decoder.waiting;
        let end = waiting
            .windows(PASTE_ENDS.len())
            .position(|part| part == PASTE_ENDS);
        let (count, more) = match end {
            Some(at) => (at, false),
            // The start of the mark for its end stays.
            None => (
                waiting.len()
                    - (1..PASTE_ENDS.len())
                        .rev()
                        .find(|&n| waiting.ends_with(&PASTE_ENDS[..n]))
                        .unwrap_or(0),
                true,
            ),
        };
        let text: Vec<u8> = waiting.drain(..count).collect();
        if !more {
            waiting.drain(..PASTE_ENDS.len());
        }
        client.pastes = more;
        let read_only = client.read_only;
        if let Some(pane) = target.pane.filter(|_| !read_only) {
            self.paste_into(pane, &text, !more);
        }
        more
    }

    fn paste_into(&mut self, pane: u32, text: &[u8], ends: bool) {
        for id in self.typed_into(pane) {
            let Some(own) = self
                .panes
                .get(&id)
                .filter(|own| own.modes.is_empty() && !own.input_off)
            else {
                continue;
            };
            let marks = own.vt.bracketed_paste();
            self.write_pane(id, text);
            if ends && marks {
                self.write_pane(id, PASTE_ENDS);
            }
        }
    }

    /// The panes that get what is typed in one of them.
    pub fn typed_into(&self, pane: u32) -> Vec<u32> {
        let together = |id: u32| self.flag(self.place_of_pane(id), "synchronize-panes");
        let mut all = vec![pane];
        if together(pane) {
            let window = self
                .panes
                .get(&pane)
                .and_then(|pane| self.windows.get(&pane.window));
            all.extend(
                window
                    .into_iter()
                    .flat_map(|window| window.panes.iter().copied())
                    .filter(|&id| id != pane && together(id)),
            );
        }
        all
    }

    fn take(&mut self, id: u32, input: Input) {
        match input {
            Input::Key(key) => self.key(id, key, None),
            Input::Mouse(mouse) => self.mouse(id, mouse),
            Input::Paste(begins) => {
                let target = self.current_of(id);
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                client.pastes = begins;
                if !begins
                    || client.prompt.is_some()
                    || client.overlay.is_some()
                    || client.read_only
                {
                    return;
                }
                let Some(pane) = target.pane else { return };
                for id in self.typed_into(pane) {
                    let marks = self.panes.get(&id).is_some_and(|own| {
                        own.vt.bracketed_paste() && own.modes.is_empty() && !own.input_off
                    });
                    if marks {
                        self.write_pane(id, PASTE_BEGINS);
                    }
                }
            }
            Input::Focus(focused) => {
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                client.focused = focused;
                let session = client.session;
                self.refocus();
                if let Some(session) = session {
                    self.notify_client(
                        if focused {
                            "client-focus-in"
                        } else {
                            "client-focus-out"
                        },
                        id,
                        session,
                    );
                }
            }
            Input::Answer(last, body) => self.terminal_answered(id, last, &body),
        }
    }

    /// The terminal of a client answers a question.
    fn terminal_answered(&mut self, id: u32, last: u8, body: &[u8]) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        match (last, body) {
            (b'P', [b'>', b'|', name @ ..]) => {
                let before = client.terminal.has;
                client.terminal.learn(&text::from_bytes(name));
                let gained = client.terminal.has & !before;
                let mut out = Vec::new();
                if gained & crate::terminal::FOCUS != 0 && client.terminal.wants_focus {
                    out.extend_from_slice(b"\x1b[?1004h");
                }
                if gained & crate::terminal::PASTE != 0 {
                    out.extend_from_slice(b"\x1b[?2004h");
                }
                if gained & crate::terminal::EXTENDED_KEYS != 0 {
                    out.extend_from_slice(b"\x1b[>4;2m");
                }
                if !out.is_empty() {
                    client.send_raw(&out);
                }
                if gained != 0 {
                    (client.screen, client.dirty) = (None, true);
                }
            }
            (b'c', attributes) => {
                if client.terminal.learn_attributes(attributes) {
                    client.dirty = true;
                }
            }
            (b']', [b'1', which @ (b'0' | b'1'), b';', color @ ..]) => {
                let Some(color) = std::str::from_utf8(color).ok().and_then(rgb) else {
                    return;
                };
                client.terminal.outside[usize::from(which - b'0')] = Some(color);
                let window = client
                    .session
                    .and_then(|id| self.sessions.get(&id))
                    .and_then(|session| session.window());
                let Some(window) = window else { return };
                let panes: Vec<u32> = self
                    .windows
                    .get(&window)
                    .map(|window| window.panes.clone())
                    .unwrap_or_default();
                for pane in panes {
                    self.settle_colors(pane);
                }
            }
            (b']', [b'5', b'2', b';', rest @ ..]) if !client.is_guest => {
                let data = rest
                    .iter()
                    .position(|&byte| byte == b';')
                    .map_or(&[][..], |at| &rest[at + 1..]);
                if let Some(data) = crate::run::buffers::decode(data) {
                    self.add_buffer(None, data);
                }
            }
            _ => {}
        }
    }

    /// A key that was typed, or that the mouse made.
    pub fn key(&mut self, id: u32, key: Key, mouse: Option<Event>) {
        let fast = self.is_fast(id);
        self.key_down(id, key, mouse, fast);
    }

    /// The same, when it is known whether it came at once after the one before it.
    pub fn key_down(&mut self, id: u32, key: Key, mouse: Option<Event>, fast: bool) {
        log!("client {id} key {key}");
        if mouse.is_none() {
            let Some(client) = self.clients.get_mut(&id) else {
                return;
            };
            if let Some(message) = &client.message {
                if message.ignores_keys {
                    return;
                }
                client.message = None;
                client.dirty = true;
            }
            if client.is_guest && (client.overlay.is_some() || client.prompt.is_some()) {
                return;
            }
            if client.overlay.is_some() {
                return self.overlay_key(id, key);
            }
            if client.prompt.is_some() {
                return self.prompt_key(id, key);
            }
        }
        let mut target = self.current_of(id);
        if let Some(event) = &mouse {
            if let Some(place) = self
                .mouse_target(event)
                .filter(|place| place.session == target.session && place.window == target.window)
            {
                target = place;
            }
        }
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let place: Place = target.into();
        let usual = self.usual_table(id);
        let is_usual = client.table == usual;
        if mouse.is_some() && !self.flag(place, "mouse") {
            return self.forward(id, &target, key, mouse);
        }
        // Text that comes at once was pasted.
        if fast && mouse.is_none() {
            return self.forward(id, &target, key, mouse);
        }
        let mode = target
            .pane
            .and_then(|pane| self.panes.get(&pane))
            .and_then(|pane| pane.mode())
            .and_then(|mode| mode.table(self, target.window));
        if is_usual
            && mouse.is_none()
            && (self.key_option_at(place, "prefix") == Some(key)
                || self.key_option_at(place, "prefix2") == Some(key))
        {
            let time = self.number(Place::default(), "prefix-timeout") as u64;
            return self.set_table(
                id,
                "prefix",
                (time > 0).then(|| Duration::from_millis(time)),
            );
        }
        let repeats = client.repeats.is_some()
            && client.table == "prefix"
            && self.number(Place::default(), "prefix-timeout") == 0;
        let mut found = None;
        let table = if is_usual {
            mode.map_or(client.table.clone(), str::to_owned)
        } else {
            client.table.clone()
        };
        let first = table.clone();
        for table in [table, "root".to_owned()] {
            found = self
                .binding(&table, key)
                .map(|binding| (binding.clone(), table.clone()));
            if table == first
                && !is_usual
                && repeats
                && found.as_ref().is_none_or(|(binding, _)| !binding.repeats)
            {
                // It is no key that repeats, so it is one like any other.
                found = None;
                self.reset_table(id);
                if self.key_option_at(place, "prefix") == Some(key) {
                    return self.set_table(id, "prefix", None);
                }
                continue;
            }
            if found.is_some() || !is_usual && table == first {
                break;
            }
        }
        let still_usual = self
            .clients
            .get(&id)
            .is_some_and(|client| client.table == usual);
        let Some((binding, _)) = found else {
            // The key that begins a command does so again after itself.
            if !still_usual && self.key_option_at(place, "prefix") == Some(key) {
                return self.set_table(id, "prefix", None);
            }
            if !still_usual {
                return self.reset_table(id);
            }
            return self.forward(id, &target, key, mouse);
        };
        if !still_usual {
            let time = self.number(place, "repeat-time") as u64;
            if binding.repeats && time > 0 {
                self.set_table(id, &first, Some(Duration::from_millis(time)));
            } else {
                self.reset_table(id);
            }
        }
        if !self.may(id, &binding.list) {
            return;
        }
        self.append(
            &binding.list,
            State {
                queue: id,
                current: target,
                key: Some(key),
                mouse,
                by: self.user_of(id),
                ..State::default()
            },
        );
    }

    fn is_fast(&mut self, id: u32) -> bool {
        let Some(session) = self.clients.get(&id).and_then(|client| client.session) else {
            return false;
        };
        let limit = self.number(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "assume-paste-time",
        ) as u64;
        let Some(client) = self.clients.get_mut(&id) else {
            return false;
        };
        let since = client
            .last_key
            .replace(Instant::now())
            .map(|time| time.elapsed());
        let fast = limit > 0 && since.is_some_and(|since| since < Duration::from_millis(limit));
        // Two keys can be one stroke of the hand, but not three.
        std::mem::replace(&mut client.fast_keys, fast) && fast
    }

    pub fn binding(&self, table: &str, key: Key) -> Option<&Binding> {
        let table = self.tables.get(table)?;
        table.get(&key).or_else(|| {
            table
                .get(&Key::new(Base::Any))
                .filter(|_| !matches!(key.base, Base::Mouse(crate::keys::Act::Move, ..)))
        })
    }

    /// A key that nothing is bound to goes to the pane.
    fn forward(&mut self, id: u32, target: &Target, key: Key, mouse: Option<Event>) {
        if self.clients.get(&id).is_some_and(|client| client.read_only) {
            return;
        }
        let Some(pane) = target.pane else { return };
        self.pane_key(id, pane, key, mouse);
    }

    /// Give a key to a pane, and to those that get the same.
    pub fn pane_key(&mut self, client: u32, pane: u32, key: Key, mouse: Option<Event>) {
        if self
            .panes
            .get(&pane)
            .is_some_and(|pane| !pane.modes.is_empty())
        {
            return self.mode_key(client, pane, key, mouse);
        }
        for id in self.typed_into(pane) {
            self.send_key(id, key, mouse);
        }
    }

    /// Give a key to the program of one pane.
    pub fn send_key(&mut self, id: u32, key: Key, mouse: Option<Event>) {
        let place = Place::default();
        let extended = self.text(place, "extended-keys");
        let (extended, always) = (extended != "off", extended == "always");
        let (csi_u, backspace) = (
            self.text(place, "extended-keys-format") == "csi-u",
            self.key_option_at(place, "backspace"),
        );
        let Some(pane) = self
            .panes
            .get_mut(&id)
            .filter(|pane| pane.modes.is_empty() && !pane.input_off)
        else {
            return;
        };
        pane.typed = true;
        if let Some(event) = mouse {
            if let Some((x, y)) = event.in_pane(pane) {
                pane.vt.mouse(event.event, event.released, x, y);
            }
            let bytes: Vec<u8> = pane.vt.replies.drain(..).collect();
            return self.write_pane(id, &bytes);
        }
        let mut modes = Modes::of(&pane.vt, extended, csi_u, backspace);
        if always {
            modes.extended = modes.extended.max(1);
        }
        let mut bytes = Vec::new();
        encode(key, &modes, &mut bytes);
        self.write_pane(id, &bytes);
    }

    /// Lock a client that nobody has used for a time.
    fn lock_later(&mut self, id: u32) {
        let session = self.clients.get(&id).and_then(|client| client.session);
        let seconds = self.number(
            Place {
                session,
                ..Place::default()
            },
            "lock-after-time",
        );
        if seconds <= 0
            || self
                .timers
                .values()
                .any(|timer| matches!(timer, Timer::Lock(own) if *own == id))
        {
            return;
        }
        self.after(Duration::from_secs(seconds as u64), Timer::Lock(id));
    }

    pub fn lock_idle(&mut self, id: u32) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let seconds = self.number(
            Place {
                session: client.session,
                ..Place::default()
            },
            "lock-after-time",
        );
        let idle = now() - client.activity;
        if seconds <= 0 {
            return;
        }
        if idle >= seconds {
            self.lock(id);
        } else {
            self.after(
                Duration::from_secs((seconds - idle) as u64),
                Timer::Lock(id),
            );
        }
    }

    pub fn lock(&mut self, id: u32) {
        let session = self.clients.get(&id).and_then(|client| client.session);
        let command = self
            .text(
                Place {
                    session,
                    ..Place::default()
                },
                "lock-command",
            )
            .to_owned();
        let Some(client) = self.clients.get_mut(&id).filter(|client| {
            client.session.is_some() && client.control.is_none() && !client.locked
        }) else {
            return;
        };
        if command.is_empty() {
            return;
        }
        client.leave_terminal();
        client.locked = true;
        client.send(crate::wire::Kind::Lock, &text::to_bytes(&command));
    }

    /// Read the keys that the tables have at first.
    pub fn load_bindings(&mut self) {
        let list = match self.parse(include_str!("bindings.conf")) {
            Ok(list) => list,
            Err(message) => return self.log(&message),
        };
        for command in list.0.iter().flatten() {
            let _ = self.bind(command);
        }
        self.usual_keys.clone_from(&self.tables);
    }

    /// Carry out `bind-key`.
    pub fn bind(&mut self, command: &crate::command::Command) -> Result<(), String> {
        let name = command.arg(0).unwrap_or_default();
        let key = Key::parse(&name).ok_or_else(|| format!("unknown key: {name}"))?;
        let table = if command.has('n') {
            "root"
        } else {
            command.value('T').unwrap_or("prefix")
        }
        .to_owned();
        let known = self
            .tables
            .get(&table)
            .and_then(|keys| keys.get(&key))
            .cloned();
        let note = command.value('N').map(str::to_owned);
        let list = match &command.args[1..] {
            [] => {
                // Only the note changes.
                if let Some(mut known) = known {
                    known.note = note.unwrap_or(known.note);
                    known.repeats |= command.has('r');
                    self.tables.entry(table).or_default().insert(key, known);
                }
                return Ok(());
            }
            [crate::command::Arg::List(list)] => list.clone(),
            [crate::command::Arg::Text(text)] => std::rc::Rc::new(self.parse(text)?),
            words => std::rc::Rc::new(self.parse_words(words)?),
        };
        self.tables.entry(table).or_default().insert(
            key,
            Binding {
                list,
                note: note.unwrap_or_default(),
                repeats: command.has('r'),
            },
        );
        Ok(())
    }

    /// Whether the option of a pane or a window changed how it is typed into.
    pub fn set_input(&mut self, pane: u32, off: bool) {
        if let Some(own) = self.panes.get_mut(&pane) {
            own.input_off = off;
        }
        self.redraw_pane(pane);
    }
}

/// `rgb:RRRR/GGGG/BBBB`
pub fn rgb(text: &str) -> Option<libvt::Color> {
    let mut parts = text.strip_prefix("rgb:")?.split('/').map(|part| {
        u32::from_str_radix(part.get(..2)?, 16)
            .ok()
            .map(|n| n as u8)
    });
    Some(libvt::Color {
        r: parts.next()??,
        g: parts.next()??,
        b: parts.next()??,
    })
}

/// The keys of a text, as `send-keys` and prompts take them.
pub fn keys_of(bytes: &[u8]) -> Vec<Key> {
    let mut decoder = Decoder {
        waiting: bytes.to_vec(),
        known: Vec::new(),
    };
    let mut keys = Vec::new();
    while let Step::Got(input) = decoder.next(true) {
        if let Input::Key(key) = input {
            keys.push(key);
        }
    }
    keys
}
