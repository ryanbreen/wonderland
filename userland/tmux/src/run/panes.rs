//! Panes: splitting, joining, swapping, and sizing them, and choosing one.
use crate::{
    command::Command,
    layout::Way,
    model::{Server, Target},
    mouse::Drag,
    options::Value,
    panes::{Split, Start},
    queue::{Flow, Outcome, State},
    sessions::Slot,
    target::Side,
};

const SMALL: &str = "create pane failed: pane too small";
const PLACE: &str = "#{session_name}:#{window_index}.#{pane_index}";

impl Server {
    /// How `-h`, `-v`, `-b`, `-f`, `-l`, and `-p` divide a pane or its window.
    fn split_of(&self, command: &Command, state: &State, target: &Target) -> Result<Split, String> {
        let way = if command.has('h') {
            Way::Row
        } else {
            Way::Column
        };
        let whole = command.has('f');
        let (w, h) = match (
            whole,
            target.pane.and_then(|id| self.panes.get(&id)),
            target.window.and_then(|id| self.windows.get(&id)),
        ) {
            (true, _, Some(window)) => (window.w, window.h),
            (false, Some(pane), _) => pane.size(),
            _ => (0, 0),
        };
        let all = if way == Way::Row { w } else { h };
        let given = match command.value('l') {
            Some(text) => Some(super::size(
                &self.told_for(state, *target, text),
                all,
                0,
                "size",
            )?),
            None => match command.value('p') {
                Some(text) => Some(all * super::number(text, 0, 100, "percentage")? as usize / 100),
                None => None,
            },
        };
        Ok(Split {
            way,
            size: given,
            before: command.has('b'),
            whole,
            zooms: command.has('Z') && !command.has('d'),
        })
    }

    pub fn split_window(&mut self, command: &Command, state: &State) -> Outcome {
        let target = self.target_pane(command.value('t'), state)?;
        let (Some(beside), Some(window), Some(session)) =
            (target.pane, target.window, target.session)
        else {
            return Err("no current target".to_owned());
        };
        let wish = self.split_of(command, state, &target)?;
        let mut start = self.start_of(command, state, target);
        let reads = command.has('I') && start.command.iter().all(String::is_empty);
        if reads {
            start.command = vec![String::new()];
        }
        let zooms = command.has('Z');
        let id = self.split(beside, &start, session, &wish)?;
        if !command.has('d') {
            self.select_pane(id);
            state.moved.set(Some(Target {
                pane: Some(id),
                ..target
            }));
        }
        self.layout_changed(window);
        if zooms {
            self.zoom(if command.has('d') { beside } else { id });
        }
        self.redraw_window(window);
        self.print_place(
            command,
            state,
            Target {
                pane: Some(id),
                ..target
            },
            PLACE,
        );
        if reads
            && self
                .clients
                .get(&state.queue)
                .is_some_and(|client| client.session.is_none())
        {
            return Ok(self.read_into_pane(id, state));
        }
        Ok(Flow::Next)
    }

    /// The pane that `-s` names, or the marked one, or the current one.
    fn source(&self, command: &Command, state: &State) -> Result<Target, String> {
        match command.value('s') {
            None if self.marked().is_some() => Ok(self.marked().unwrap_or_default()),
            name => self.target_pane(name, state),
        }
    }

    pub fn join_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let from = self.source(command, state)?;
        let to = self.target_pane(command.value('t'), state)?;
        let (Some(beside), Some(id)) = (to.pane, from.pane) else {
            return Err("no current target".to_owned());
        };
        if beside == id {
            return Err("source and target panes must be different".to_owned());
        }
        let wish = self.split_of(command, state, &to)?;
        if from.window == to.window {
            // Its old place counts until it has the new one.
            let Some(window) = to.window else {
                return Ok(());
            };
            self.unzoom(window);
            let Some(before) = self
                .windows
                .get(&window)
                .map(|window| window.layout.clone())
            else {
                return Ok(());
            };
            if let Some(window) = self.windows.get_mut(&window) {
                window.layout.replace(id, u32::MAX);
            }
            if self.make_room(beside, id, &wish).is_err() {
                if let Some(window) = self.windows.get_mut(&window) {
                    window.layout = before;
                }
                return Err(SMALL.to_owned());
            }
            if let Some(window) = self.windows.get_mut(&window) {
                {
                    window.layout.remove(u32::MAX);
                    window.panes.retain(|&pane| pane != id);
                }
            }
        } else {
            self.make_room(beside, id, &wish).map_err(|_| SMALL)?;
            self.release(id);
        }
        self.put_pane(id, beside, &wish);
        self.sizes_due = true;
        if !command.has('d') {
            self.select_pane(id);
            if let (Some(session), Some(index)) = (
                to.session,
                to.window
                    .and_then(|window| self.index_of(to.session.unwrap_or(0), window)),
            ) {
                self.select_window(session, index);
                state.moved.set(Some(self.target_of(session)));
            }
        }
        if let Some(window) = to.window {
            self.layout_changed(window);
        }
        Ok(())
    }

    /// Take a pane out of its window. A window without panes goes.
    fn release(&mut self, id: u32) {
        let Some(window) = self.panes.get(&id).map(|pane| pane.window) else {
            return;
        };
        if self
            .windows
            .get(&window)
            .is_some_and(|window| window.panes.len() > 1)
        {
            return self.take_pane(id, true);
        }
        if let Some(window) = self.windows.get_mut(&window) {
            window.panes.clear();
        }
        self.kill_window(window);
    }

    pub fn break_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let from = self.source(command, state)?;
        let (Some(id), Some(old), Some(from_session), Some(from_index)) =
            (from.pane, from.window, from.session, from.index)
        else {
            return Err("no current target".to_owned());
        };
        let (session, index) = self.target_index(command.value('t'), state)?;
        let made = command.has('a') || command.has('b');
        let slot = if made {
            let near = index
                .or_else(|| self.sessions.get(&session).map(|own| own.current))
                .unwrap_or(0);
            Slot::At(self.make_place(session, near, command.has('b'))?)
        } else {
            index.map_or(Slot::Free, Slot::At)
        };
        let name = command
            .value('n')
            .map(|name| self.told_for(state, from, name));
        let alone = self
            .windows
            .get(&old)
            .is_some_and(|window| window.panes.len() == 1);
        if let Slot::At(at) = slot {
            if alone && !made && session == from_session && at == from_index {
                return Err(format!("same index: {at}"));
            }
            if self
                .sessions
                .get(&session)
                .is_some_and(|own| own.windows.contains_key(&at))
            {
                return Err(format!("index in use: {at}"));
            }
        }
        if alone {
            let index = self.link(session, old, slot)?;
            let from_index = self
                .sessions
                .get(&from_session)
                .and_then(|own| {
                    own.windows.iter().find(|(&at, link)| {
                        link.window == old && (from_session != session || at != index)
                    })
                })
                .map(|(&at, _)| at);
            if let Some(from_index) = from_index {
                self.unlink(from_session, from_index);
            }
            if let Some(name) = name {
                self.keep_name(old, &name);
            }
            if !command.has('d') {
                self.select_window(session, index);
                state.moved.set(Some(self.target_of(session)));
            }
            self.settle_session(from_session);
            return Ok(());
        }
        let size = self
            .windows
            .get(&old)
            .map(|window| (window.w, window.h))
            .unwrap_or((80, 24));
        self.take_pane(id, true);
        let title = self.first_name(id);
        let window = self.window_with(id, size, &title);
        let index = self.join(session, window, slot)?;
        match name {
            Some(name) => self.keep_name(window, &name),
            None => self.after(
                std::time::Duration::from_millis(100),
                crate::queue::Timer::Rename(window),
            ),
        }
        self.tell_linked(session, index);
        if !command.has('d') {
            self.select_window(session, index);
            state.moved.set(Some(self.target_of(session)));
        }
        self.sizes_due = true;
        self.print_place(
            command,
            state,
            Target {
                session: Some(session),
                index: Some(index),
                window: Some(window),
                pane: Some(id),
            },
            PLACE,
        );
        Ok(())
    }

    fn keep_name(&mut self, window: u32, name: &str) {
        if let Some(window) = self.windows.get_mut(&window) {
            window.options.set("automatic-rename", Value::Number(0));
        }
        self.name_window(window, name);
    }

    pub fn swap_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let to = self.target_pane(command.value('t'), state)?;
        let (Some(to_id), Some(to_window)) = (to.pane, to.window) else {
            return Err("no current target".to_owned());
        };
        let (up, down) = (command.has('U'), command.has('D'));
        let from_id = if (up || down) && !command.has('s') {
            let Some(window) = self.windows.get(&to_window) else {
                return Ok(());
            };
            let (at, count) = (
                window
                    .panes
                    .iter()
                    .position(|&pane| pane == to_id)
                    .unwrap_or(0),
                window.panes.len(),
            );
            window.panes[if down { at + 1 } else { at + count - 1 } % count]
        } else {
            self.source(command, state)?
                .pane
                .ok_or("no current target")?
        };
        if from_id == to_id {
            return Ok(());
        }
        let Some(from_window) = self.panes.get(&from_id).map(|pane| pane.window) else {
            return Ok(());
        };
        let zoomed = [from_window, to_window].map(|window| self.unzoom(window));
        for window in [from_window, to_window] {
            let Some(own) = self.windows.get_mut(&window) else {
                continue;
            };
            // A number that no pane has stands for one of them meanwhile.
            own.layout.replace(from_id, u32::MAX);
            own.layout.replace(to_id, from_id);
            own.layout.replace(u32::MAX, to_id);
            for pane in &mut own.panes {
                *pane = if *pane == from_id {
                    to_id
                } else if *pane == to_id {
                    from_id
                } else {
                    *pane
                };
            }
            if from_window == to_window {
                break;
            }
        }
        for (pane, window) in [(from_id, to_window), (to_id, from_window)] {
            if let Some(pane) = self.panes.get_mut(&pane) {
                pane.window = window;
            }
        }
        if from_window == to_window {
            if !command.has('d') {
                self.select_pane(to_id);
            }
        } else {
            for (window, gone, came) in [(from_window, from_id, to_id), (to_window, to_id, from_id)]
            {
                let Some(own) = self.windows.get_mut(&window) else {
                    continue;
                };
                own.last.retain(|&pane| pane != gone);
                let was_active = own.active == gone;
                if was_active {
                    own.active = came;
                }
                if !command.has('d') || was_active {
                    self.select_pane(came);
                    self.used_pane(came);
                }
            }
        }
        for (window, zoomed) in [from_window, to_window].into_iter().zip(zoomed) {
            self.fit(window);
            self.layout_changed(window);
            if zoomed && command.has('Z') {
                if let Some(active) = self.windows.get(&window).map(|window| window.active) {
                    self.zoom(active);
                }
            }
        }
        Ok(())
    }

    pub fn rotate_window(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let Some(id) = target.window else {
            return Ok(());
        };
        let zoomed = self.unzoom(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let at = window
            .panes
            .iter()
            .position(|&pane| pane == window.active)
            .unwrap_or(0);
        if command.has('D') {
            window.panes.rotate_right(1);
        } else {
            window.panes.rotate_left(1);
        }
        let panes = window.panes.clone();
        window.layout.assign(&mut panes.iter().copied());
        self.fit(id);
        self.select_pane(panes[at]);
        self.layout_changed(id);
        if zoomed && command.has('Z') {
            self.zoom(panes[at]);
        }
        Ok(())
    }

    pub fn kill_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let (Some(id), Some(window)) = (target.pane, target.window) else {
            return Err("no current target".to_owned());
        };
        if !command.has('a') {
            self.remove_pane(id);
            return Ok(());
        }
        self.unzoom(window);
        let others: Vec<u32> = self
            .windows
            .get(&window)
            .map(|window| {
                window
                    .panes
                    .iter()
                    .copied()
                    .filter(|&pane| pane != id)
                    .collect()
            })
            .unwrap_or_default();
        for other in others {
            self.remove_pane(other);
        }
        Ok(())
    }

    /// Make a pane the active one of its window, for a client or for all.
    fn choose_pane(&mut self, state: &State, target: &Target, id: u32, keeps_zoom: bool) {
        let Some(window) = self.panes.get(&id).map(|pane| pane.window) else {
            return;
        };
        if let Some(client) = self
            .clients
            .get_mut(&state.queue)
            .filter(|client| client.own_pane && client.session.is_some())
        {
            client.panes.insert(window, id);
            client.dirty = true;
            return;
        }
        if self
            .windows
            .get(&window)
            .is_some_and(|window| window.active == id)
        {
            return;
        }
        let zoomed = self.unzoom(window);
        self.select_pane(id);
        if zoomed && keeps_zoom {
            self.zoom(id);
        }
        state.moved.set(Some(Target {
            pane: Some(id),
            ..*target
        }));
    }

    pub fn last_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_window(command.value('t'), state)?;
        let id = target
            .window
            .and_then(|id| self.windows.get(&id))
            .and_then(|window| window.last_pane())
            .ok_or("no last pane")?;
        if command.has('e') || command.has('d') {
            self.set_input(id, command.has('d'));
        } else {
            self.choose_pane(state, &target, id, command.has('Z'));
        }
        Ok(())
    }

    pub fn select_pane_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        if command.has('l') {
            return self.last_pane(command, state);
        }
        let mut target = self.target_pane(command.value('t'), state)?;
        let Some(id) = target.pane else {
            return Err("no current target".to_owned());
        };
        if command.has('m') || command.has('M') {
            let same = self.marked().is_some_and(|marked| marked.pane == Some(id));
            self.set_mark((command.has('m') && !same).then_some(target));
            return Ok(());
        }
        if let Some(title) = command.value('T') {
            let title = self.told_for(state, target, title);
            self.set_title(id, &title);
            return Ok(());
        }
        let side = [
            ('U', Side::Up),
            ('D', Side::Down),
            ('L', Side::Left),
            ('R', Side::Right),
        ]
        .into_iter()
        .find(|&(flag, _)| command.has(flag));
        if let Some((_, side)) = side {
            // Behind a pane that has the window, the others keep their places.
            let zoomed = target.window.is_some_and(|window| self.unzoom(window));
            let found = self.pane_beside(id, side);
            if zoomed && (command.has('Z') || found.is_none()) {
                self.zoom(found.unwrap_or(id));
            }
            let Some(found) = found else { return Ok(()) };
            target.pane = Some(found);
        }
        let Some(id) = target.pane else { return Ok(()) };
        if command.has('e') || command.has('d') {
            self.set_input(id, command.has('d'));
            return Ok(());
        }
        self.choose_pane(state, &target, id, command.has('Z'));
        Ok(())
    }

    /// Mark a pane, or no pane.
    pub fn set_mark(&mut self, target: Option<Target>) {
        self.marked = target;
        self.redraw_all();
    }

    pub fn resize_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        if command.has('M') {
            if let Some(event) = state.mouse {
                let Some(client) = self.clients.get_mut(&event.client) else {
                    return Ok(());
                };
                // From where the button went down.
                let Some(from) = client.clicks.from else {
                    return Ok(());
                };
                let drag = Drag::Border(from.window_x, from.window_y);
                client.clicks.drag = Some(drag);
                self.drag(event.client, drag, &event);
            }
            return Ok(());
        }
        let target = self.target_pane(command.value('t'), state)?;
        let (Some(id), Some(window)) = (target.pane, target.window) else {
            return Err("no current target".to_owned());
        };
        if command.has('T') {
            return self.trim_pane(id);
        }
        if command.has('Z') {
            if !self.unzoom(window) {
                self.zoom(id);
            }
            return Ok(());
        }
        let by = command.arg(0).map_or(Ok(1), |text| {
            super::number(&text, 1, i64::from(i32::MAX), "adjustment")
        })? as isize;
        let names = self.names(window);
        let Some((w, h)) = self.windows.get(&window).map(|window| (window.w, window.h)) else {
            return Ok(());
        };
        let wide = command
            .value('x')
            .map(|text| super::size(text, w, 0, "width"))
            .transpose()?;
        let high = command
            .value('y')
            .map(|text| super::size(text, h, 0, "height"))
            .transpose()?;
        self.unzoom(window);
        let edge = usize::from(names != crate::layout::Names::Off);
        if let Some(own) = self.windows.get_mut(&window) {
            if let Some(w) = wide {
                own.layout.resize_to(id, Way::Row, w, names);
            }
            if let Some(h) = high {
                // The row for the name is not one of the pane's.
                let at_edge = edge == 1
                    && own.layout.find(id).is_some_and(|cell| {
                        if names == crate::layout::Names::Top {
                            cell.y == 0
                        } else {
                            cell.y + cell.h == own.h
                        }
                    });
                own.layout
                    .resize_to(id, Way::Column, h + usize::from(at_edge), names);
            }
            for (flag, way, sign) in [
                ('L', Way::Row, -1),
                ('R', Way::Row, 1),
                ('U', Way::Column, -1),
                ('D', Way::Column, 1),
            ] {
                if command.has(flag) {
                    own.layout.move_border(id, way, by * sign, names);
                }
            }
        }
        self.fit(window);
        self.layout_changed(window);
        Ok(())
    }

    /// Take the lines below the cursor away, so that lines of the history come back above.
    fn trim_pane(&mut self, id: u32) -> Result<(), String> {
        let Some(pane) = self.panes.get_mut(&id).filter(|pane| pane.modes.is_empty()) else {
            return Ok(());
        };
        crate::history::drop_below(&mut pane.vt, &mut pane.history);
        self.redraw_pane(id);
        Ok(())
    }

    /// The command and the folder for `respawn-pane` and `respawn-window`. Nothing stands for what was there.
    pub fn start_for_respawn(&self, command: &Command, state: &State, target: Target) -> Start {
        let start = self.start_of(command, state, target);
        Start {
            path: command.has('c').then_some(start.path).flatten(),
            ..start
        }
    }

    pub fn respawn_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let start = self.start_for_respawn(command, state, target);
        self.respawn(&target, &start, command.has('k'))
    }

    pub fn clear_history(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        if let Some(pane) = target.pane.and_then(|id| self.panes.get_mut(&id)) {
            pane.history.clear();
            if command.has('H') {
                pane.vt.forget_links();
            }
        }
        if let Some(pane) = target.pane {
            self.leave_modes(pane);
            self.redraw_pane(pane);
        }
        Ok(())
    }

    pub fn pipe_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(id) = target.pane else { return Ok(()) };
        if self.panes.get(&id).is_some_and(|pane| pane.is_dead()) {
            return Err("target pane has exited".to_owned());
        }
        let old = self.panes.get_mut(&id).and_then(|pane| pane.pipe.take());
        if let Some(old) = old {
            self.end_pipe(old);
        }
        let words = command.arg(0).unwrap_or_default();
        if words.is_empty() || old.is_some() && command.has('o') {
            return Ok(());
        }
        let context = self.context(state, target);
        let words = self.expand_time(&context, &words);
        let (reads, writes) = (command.has('I'), command.has('O') || !command.has('I'));
        self.pipe(&target, &words, (writes, reads))
    }
}
