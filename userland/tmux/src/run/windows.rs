//! Windows: making, naming, moving, and sizing them, and choosing one.
use crate::{
    command::Command,
    layout::{Cell, PRESETS},
    model::{Place, Server, Target},
    options::Value,
    queue::State,
    sessions::Slot,
};

const LARGEST: i64 = 10_000;

impl Server {
    pub fn new_window_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let (session, index) = self.target_index(command.value('t'), state)?;
        let place = self.target_of(session);
        let name = command
            .value('n')
            .map(|name| self.told_for(state, place, name));
        if let (true, Some(name)) = (command.has('S'), &name) {
            let own = self
                .sessions
                .get(&session)
                .into_iter()
                .flat_map(|session| &session.windows);
            let mut same = own
                .filter(|(_, link)| {
                    self.windows
                        .get(&link.window)
                        .is_some_and(|window| window.name == *name)
                })
                .map(|(&index, _)| index);
            if let Some(known) = same.next() {
                if same.next().is_some() {
                    return Err(format!("multiple windows named {name}"));
                }
                if !command.has('d') {
                    self.select_window(session, known);
                }
                return Ok(());
            }
        }
        let slot = self.slot_for(command, state, session, index)?;
        let start = self.start_of(command, state, place);
        let size = self
            .size_for(Some(session))
            .unwrap_or_else(|| self.default_size(session));
        let window = self
            .new_window(session, size, name.as_deref(), &start)
            .map_err(|message| message.replacen("create pane failed", "create window failed", 1))?;
        self.clear_slot(session, slot);
        let index = self
            .join(session, window, slot)
            .map_err(|message| format!("create window failed: {message}"))?;
        if !command.has('d') {
            self.select_window(session, index);
            state.moved.set(Some(self.target_of(session)));
        }
        self.tell_linked(session, index);
        let target = Target {
            session: Some(session),
            index: Some(index),
            window: Some(window),
            pane: self.windows.get(&window).map(|window| window.active),
        };
        self.print_place(
            command,
            state,
            target,
            "#{session_name}:#{window_index}.#{pane_index}",
        );
        self.redraw_session(session);
        Ok(())
    }

    /// The place that `-a`, `-b`, and `-k` make or allow for a window that comes to a session.
    fn slot_for(
        &mut self,
        command: &Command,
        state: &State,
        session: u32,
        index: Option<u32>,
    ) -> Result<Slot, String> {
        if command.has('a') || command.has('b') {
            let own = state
                .current
                .index
                .filter(|_| state.current.session == Some(session));
            let near = index
                .or(own)
                .or_else(|| self.sessions.get(&session).map(|session| session.current))
                .unwrap_or(0);
            return self
                .make_place(session, near, command.has('b'))
                .map(Slot::At);
        }
        let Some(index) = index else {
            return Ok(Slot::Free);
        };
        let taken = self
            .sessions
            .get(&session)
            .is_some_and(|session| session.windows.contains_key(&index));
        if taken && !command.has('k') {
            return Err(if command.name() == "new-window" {
                format!("create window failed: index {index} in use")
            } else {
                format!("index in use: {index}")
            });
        }
        Ok(Slot::At(index))
    }

    /// End what has the place of a window that comes.
    fn clear_slot(&mut self, session: u32, slot: Slot) {
        if let Slot::At(index) = slot {
            self.unlink(session, index);
        }
    }

    pub fn link_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let moves = command.name() == "move-window";
        if command.has('r') {
            let session = self.target_session(command.value('t'), state)?;
            self.renumber(session);
            return Ok(());
        }
        let from = self.target_window(command.value('s'), state)?;
        let (Some(from_session), Some(from_index), Some(window)) =
            (from.session, from.index, from.window)
        else {
            return Err("no current target".to_owned());
        };
        let (session, index) = self.target_index(command.value('t'), state)?;
        if session == from_session
            && index == Some(from_index)
            && !command.has('a')
            && !command.has('b')
        {
            return Err(format!("same index: {from_index}"));
        }
        if self.share_windows(session, from_session) {
            return Err("sessions are grouped".to_owned());
        }
        let slot = self.slot_for(command, state, session, index)?;
        // A place that was made may have moved the window itself.
        let from_index = if session == from_session {
            self.shifted(&from, slot, command)
        } else {
            from_index
        };
        self.clear_slot(session, slot);
        if !self.windows.contains_key(&window) {
            return Ok(());
        }
        let index = self.link(session, window, slot)?;
        if !command.has('d') {
            self.select_window(session, index);
        }
        if moves {
            self.unlink(from_session, from_index);
            self.settle_session(from_session);
        }
        self.sizes_due = true;
        Ok(())
    }

    /// Where a window is after a place was made before or after another one.
    fn shifted(&self, from: &Target, slot: Slot, command: &Command) -> u32 {
        let index = from.index.unwrap_or(0);
        let made = command.has('a') || command.has('b');
        let holds = |index: u32| {
            from.session
                .and_then(|id| self.sessions.get(&id))
                .and_then(|own| own.windows.get(&index))
                .map(|link| link.window)
                == from.window
        };
        match slot {
            Slot::At(at) if made && index >= at && holds(index + 1) => index + 1,
            _ => index,
        }
    }

    pub fn swap_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let from = match command.value('s') {
            None if self.marked().is_some() => self.marked().unwrap_or_default(),
            name => self.target_window(name, state)?,
        };
        let to = self.target_window(command.value('t'), state)?;
        let (Some(from_session), Some(from_index), Some(from_window)) =
            (from.session, from.index, from.window)
        else {
            return Err("no current target".to_owned());
        };
        let (Some(to_session), Some(to_index), Some(to_window)) = (to.session, to.index, to.window)
        else {
            return Err("no current target".to_owned());
        };
        if self.share_windows(from_session, to_session) {
            return Err("can't move window, sessions are grouped".to_owned());
        }
        if from_window == to_window {
            return Ok(());
        }
        self.exchange((from_session, from_index), (to_session, to_index));
        if command.has('d') {
            self.select_window(to_session, to_index);
            if from_session != to_session {
                self.select_window(from_session, from_index);
            }
        }
        self.sizes_due = true;
        self.redraw_all();
        Ok(())
    }

    pub fn unlink_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let (Some(session), Some(index), Some(window)) =
            (target.session, target.index, target.window)
        else {
            return Err("no current target".to_owned());
        };
        if !command.has('k') && self.places_of(window) < 2 {
            return Err("window only linked to one session".to_owned());
        }
        self.unlink(session, index);
        self.settle_session(session);
        Ok(())
    }

    pub fn kill_window_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let (Some(session), Some(index), Some(window)) =
            (target.session, target.index, target.window)
        else {
            return Err("no current target".to_owned());
        };
        if !command.has('a') {
            self.kill_window(window);
            return Ok(());
        }
        let others: Vec<(u32, u32)> = self
            .sessions
            .get(&session)
            .into_iter()
            .flat_map(|own| &own.windows)
            .filter(|(&other, _)| other != index)
            .map(|(&at, link)| (at, link.window))
            .collect();
        for (at, other) in others {
            // The same window at another place is not the one that stays.
            if other == window {
                self.unlink(session, at);
            } else {
                self.kill_window(other);
            }
        }
        self.settle_session(session);
        Ok(())
    }

    /// `last-window`, `next-window`, and `previous-window`.
    pub fn step_window(
        &mut self,
        command: &Command,
        state: &State,
        way: &str,
    ) -> Result<(), String> {
        let id = self.target_session(command.value('t'), state)?;
        self.step(id, way, command.has('a'))?;
        state.moved.set(Some(self.target_of(id)));
        Ok(())
    }

    /// Go to another window of a session, or to one that had an alert.
    fn step(&mut self, id: u32, way: &str, alerts: bool) -> Result<(), String> {
        let Some(session) = self.sessions.get(&id) else {
            return Ok(());
        };
        let now = session.current;
        let good = |index: &u32| {
            !alerts
                || session
                    .windows
                    .get(index)
                    .is_some_and(|link| link.bell || link.activity || link.silence)
        };
        let after = || {
            session
                .windows
                .range(now + 1..)
                .chain(session.windows.range(..now))
                .map(|(&index, _)| index)
        };
        let before = || {
            session
                .windows
                .range(..now)
                .rev()
                .chain(session.windows.range(now + 1..).rev())
                .map(|(&index, _)| index)
        };
        let (found, name) = match way {
            "last-window" => (session.last_index(), "last"),
            "next-window" => (after().find(good), "next"),
            _ => (before().find(good), "previous"),
        };
        let index = match found {
            Some(index) => index,
            None => return Err(format!("no {name} window")),
        };
        self.select_window(id, index);
        Ok(())
    }

    pub fn select_window_command(
        &mut self,
        command: &Command,
        state: &State,
    ) -> Result<(), String> {
        let way = [
            ('l', "last-window"),
            ('n', "next-window"),
            ('p', "previous-window"),
        ]
        .iter()
        .find(|(flag, _)| command.has(*flag));
        let target = self.target_window(command.value('t'), state)?;
        let (Some(session), Some(index)) = (target.session, target.index) else {
            return Err("no current target".to_owned());
        };
        let before = self.target_of(session);
        if let Some((_, way)) = way {
            self.step(session, way, false)?;
        } else if command.has('T') && before.index == Some(index) {
            self.step(session, "last-window", false)?;
        } else {
            self.select_window(session, index);
        }
        if self.target_of(session) != before {
            state.moved.set(Some(self.target_of(session)));
        }
        Ok(())
    }

    pub fn rename_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let name = self.told_for(state, target, &command.arg(0).unwrap_or_default());
        let Some(window) = target.window else {
            return Ok(());
        };
        if let Some(window) = self.windows.get_mut(&window) {
            window.options.set("automatic-rename", Value::Number(0));
        }
        self.name_window(window, &name);
        Ok(())
    }

    pub fn resize_window_command(
        &mut self,
        command: &Command,
        state: &State,
    ) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let by = command.arg(0).map_or(Ok(1), |text| {
            super::number(&text, 1, i64::from(i32::MAX), "adjustment")
        })? as usize;
        let Some((id, mut w, mut h)) = target
            .window
            .and_then(|id| self.windows.get(&id))
            .map(|window| (window.id, window.w, window.h))
        else {
            return Ok(());
        };
        if let Some(text) = command.value('x') {
            w = super::number(text, 1, LARGEST, "width")? as usize;
        }
        if let Some(text) = command.value('y') {
            h = super::number(text, 1, LARGEST, "height")? as usize;
        }
        if command.has('L') {
            w = w.saturating_sub(by);
        } else if command.has('R') {
            w += by;
        } else if command.has('U') {
            h = h.saturating_sub(by);
        } else if command.has('D') {
            h += by;
        }
        for (flag, policy) in [('A', "largest"), ('a', "smallest")] {
            if command.has(flag) {
                (w, h) = self
                    .wanted_size(id, Some(policy))
                    .unwrap_or_else(|| self.default_size(target.session.unwrap_or(0)));
            }
        }
        let size = (w.clamp(1, LARGEST as usize), h.clamp(1, LARGEST as usize));
        if let Some(window) = self.windows.get_mut(&id) {
            window
                .options
                .set("window-size", Value::Text("manual".to_owned()));
            window.manual = size;
        }
        self.resize_window(id, size.0, size.1);
        self.sizes_due = true;
        Ok(())
    }

    /// Give the next or the previous of the layouts that have a name.
    pub fn step_layout(
        &mut self,
        command: &Command,
        state: &State,
        next: bool,
    ) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let Some(window) = target.window else {
            return Ok(());
        };
        let count = PRESETS.len();
        let at = match self.windows.get(&window).and_then(|window| window.preset) {
            Some(at) => {
                if next {
                    (at + 1) % count
                } else {
                    (at + count - 1) % count
                }
            }
            None => {
                if next {
                    0
                } else {
                    count - 1
                }
            }
        };
        self.apply_preset(window, at)
    }

    fn apply_preset(&mut self, id: u32, at: usize) -> Result<(), String> {
        self.unzoom(id);
        let place = Place {
            window: Some(id),
            ..Place::default()
        };
        let names = self.names(id);
        let Some(window) = self.windows.get(&id) else {
            return Ok(());
        };
        let of = |name: &str, whole: usize| {
            let text = self.text(place, name);
            super::size(text, whole, 0, "size").unwrap_or(0)
        };
        let (w, h) = (window.w, window.h);
        let main = [
            of("main-pane-width", w.saturating_sub(1)),
            of("main-pane-height", h.saturating_sub(1)),
        ];
        let other = [
            of("other-pane-width", w.saturating_sub(1)),
            of("other-pane-height", h.saturating_sub(1)),
        ];
        let Some(layout) = Cell::preset(PRESETS[at], &window.panes, w, h, main, other, names)
        else {
            return Ok(());
        };
        self.apply_layout(id, layout);
        if let Some(window) = self.windows.get_mut(&id) {
            window.preset = Some(at);
        }
        Ok(())
    }

    fn apply_layout(&mut self, id: u32, layout: Cell) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.old_layout = Some(window.layout.text());
            window.layout = layout;
        }
        self.fit(id);
        self.layout_changed(id);
    }

    pub fn select_layout(&mut self, command: &Command, state: &State) -> Result<(), String> {
        if command.has('n') || command.has('p') {
            return self.step_layout(command, state, command.has('n'));
        }
        let target = self.target_pane(command.value('t'), state)?;
        let (Some(id), Some(pane)) = (target.window, target.pane) else {
            return Ok(());
        };
        if command.has('E') {
            self.unzoom(id);
            let names = self.names(id);
            if let Some(window) = self.windows.get(&id) {
                let mut layout = window.layout.clone();
                layout.spread(pane, names);
                self.apply_layout(id, layout);
            }
            return Ok(());
        }
        let Some(window) = self.windows.get(&id) else {
            return Ok(());
        };
        let old = window.old_layout.clone().filter(|_| command.has('o'));
        let Some(name) = command.arg(0).or(old) else {
            // The last one again.
            return match window.preset.filter(|_| !command.has('o')) {
                Some(at) => self.apply_preset(id, at),
                None => Ok(()),
            };
        };
        let like: Vec<usize> = (0..PRESETS.len())
            .filter(|&at| PRESETS[at].starts_with(&name[..]))
            .collect();
        if let Some(at) = PRESETS
            .iter()
            .position(|&known| known == name)
            .or(match like[..] {
                [one] => Some(one),
                _ => None,
            })
        {
            return self.apply_preset(id, at);
        }
        let bad = || format!("invalid layout: {name}");
        let mut layout = Cell::parse(&name).ok_or_else(bad)?;
        let (count, mut cells) = (window.panes.len(), layout.panes());
        if cells.len() < count {
            return Err(format!(
                "have {count} panes but need {}: {name}",
                cells.len()
            ));
        }
        // Places without a pane go, the last first.
        layout.assign(&mut (0..));
        cells = layout.panes();
        while cells.len() > count {
            if let Some(last) = cells.pop() {
                layout.remove(last);
            }
        }
        layout.assign(&mut window.panes.clone().into_iter());
        self.unzoom(id);
        // The window takes the size that the text says, until its clients ask for another.
        if let Some(window) = self.windows.get_mut(&id) {
            (window.w, window.h) = (layout.w, layout.h);
        }
        self.apply_layout(id, layout);
        Ok(())
    }

    pub fn respawn_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let (Some(id), Some(session)) = (target.window, target.session) else {
            return Ok(());
        };
        let panes = self
            .windows
            .get(&id)
            .map(|window| window.panes.clone())
            .unwrap_or_default();
        if !command.has('k')
            && panes
                .iter()
                .any(|pane| self.panes.get(pane).is_some_and(|pane| !pane.is_dead()))
        {
            let name = self
                .sessions
                .get(&session)
                .map(|session| session.name.clone())
                .unwrap_or_default();
            return Err(format!(
                "respawn window failed: window {name}:{} still active",
                target.index.unwrap_or(0)
            ));
        }
        let start = self.start_for_respawn(command, state, target);
        self.unzoom(id);
        let Some((&first, others)) = panes.split_first() else {
            return Ok(());
        };
        for &pane in others {
            self.remove_pane(pane);
        }
        self.select_pane(first);
        if let Some(index) = target.index {
            self.select_window(session, index);
        }
        self.respawn(
            &Target {
                pane: Some(first),
                ..target
            },
            &start,
            true,
        )
        .map_err(|message| message.replacen("respawn pane", "respawn window", 1))
    }

    /// Search the windows for a text, and choose from those that have it.
    pub fn find_window_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(pane) = target.pane else {
            return Ok(());
        };
        if !self.clients.values().any(|client| client.session.is_some()) {
            return Ok(());
        }
        let word = command.arg(0).unwrap_or_default();
        let all = !['C', 'N', 'T'].iter().any(|&flag| command.has(flag));
        let how = match (command.has('r'), command.has('i')) {
            (true, true) => "/ri",
            (true, false) => "/r",
            (false, true) => "/i",
            _ => "",
        };
        let star = if command.has('r') { "" } else { "*" };
        let mut filter = String::new();
        // The last one first, so that each is in the brackets of the one before it.
        for (flag, part) in [
            ('C', format!("#{{C{how}:{word}}}")),
            (
                'N',
                format!("#{{m{how}:{star}{word}{star},#{{window_name}}}}"),
            ),
            (
                'T',
                format!("#{{m{how}:{star}{word}{star},#{{pane_title}}}}"),
            ),
        ]
        .into_iter()
        .rev()
        {
            if all || command.has(flag) {
                filter = if filter.is_empty() {
                    part
                } else {
                    format!("#{{||:{part},{filter}}}")
                };
            }
        }
        self.open_tree(pane, filter, command.has('Z'), state)
    }
}
