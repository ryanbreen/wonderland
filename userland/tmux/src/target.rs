//! What `-t` and `-s` name: sessions, windows, panes, and clients.
use crate::{
    layout::Names,
    model::{Server, Target},
    queue::State,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    Session,
    Window,
    Pane,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Up,
    Down,
    Left,
    Right,
}

/// What went wrong, and how much of the target there is.
type Miss = (String, Target);

fn missing(what: &str, name: &str) -> String {
    format!("can't find {what}: {name}")
}

/// The one of a list that a name means: exactly, by its start, or by a pattern.
fn named<T: Copy>(all: &[(T, String)], name: &str, exact: bool) -> Option<T> {
    let one = |holds: &dyn Fn(&str) -> bool| {
        let mut found = all.iter().filter(|(_, own)| holds(own));
        (found.next().map(|&(id, _)| id), found.next().is_some())
    };
    let ways: [&dyn Fn(&str) -> bool; 3] =
        [&|own| own == name, &|own| own.starts_with(name), &|own| {
            crate::format::glob(name, own, false)
        }];
    for way in ways.into_iter().take(if exact { 1 } else { 3 }) {
        match one(way) {
            (found, false) if found.is_some() => return found,
            (_, true) => return None,
            _ => {}
        }
    }
    None
}

/// A name after `=` is taken as it is.
fn exactly(name: &str) -> (&str, bool) {
    name.strip_prefix('=')
        .map_or((name, false), |name| (name, true))
}

/// `+` or `-` with a number after it.
fn offset(name: &str) -> Option<i64> {
    let (sign, rest) = match name.as_bytes().first()? {
        b'+' => (1, &name[1..]),
        b'-' => (-1, &name[1..]),
        _ => return None,
    };
    if rest.is_empty() {
        return Some(sign);
    }
    number(rest).map(|n| sign * i64::from(n))
}

/// A number without a sign, which would make it something else.
fn number(name: &str) -> Option<u32> {
    let name = name.trim_start_matches(' ');
    if !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse::<i32>().ok().map(|n| n as u32)
}

impl Server {
    /// The place where commands of a queue are without a target.
    pub fn current_of(&self, queue: u32) -> Target {
        if let Some(client) = self.clients.get(&queue) {
            if let Some(session) = client.session {
                let mut target = self.target_of(session);
                if let Some(&pane) = target
                    .window
                    .filter(|_| client.own_pane)
                    .and_then(|window| client.panes.get(&window))
                {
                    if self
                        .panes
                        .get(&pane)
                        .is_some_and(|pane| Some(pane.window) == target.window)
                    {
                        target.pane = Some(pane);
                    }
                }
                return target;
            }
            let own = client
                .environment
                .get("TMUX_PANE")
                .and_then(|pane| pane.strip_prefix('%'))
                .and_then(|id| id.parse().ok());
            if let Some(target) = own.and_then(|pane| self.target_with(pane)) {
                return target;
            }
        }
        self.best_session(false)
            .map_or(Target::default(), |session| self.target_of(session))
    }

    /// The session that was used last. One without a client can go before the others.
    pub fn best_session(&self, unattached: bool) -> Option<u32> {
        let free = |id: u32| unattached && self.attached(id).next().is_none();
        self.sessions
            .values()
            .max_by_key(|session| (free(session.id), session.used))
            .map(|session| session.id)
    }

    /// The target that a pane is in the session that has it.
    pub fn target_with(&self, pane: u32) -> Option<Target> {
        let window = self.panes.get(&pane)?.window;
        let (session, index) = self.home_of(window)?;
        Some(Target {
            session: Some(session),
            index: Some(index),
            window: Some(window),
            pane: Some(pane),
        })
    }

    /// The best session of a window, and its number there. The current window of a session goes before the others.
    pub fn home_of(&self, window: u32) -> Option<(u32, u32)> {
        self.links_of(window).into_iter().max_by_key(|(id, index)| {
            self.sessions
                .get(id)
                .map(|session| (session.used, session.current == *index, u32::MAX - index))
        })
    }

    pub fn target(&self, name: Option<&str>, state: &State, want: Want) -> Result<Target, Miss> {
        let current = state.current;
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return if current.session.is_some() {
                Ok(current)
            } else {
                Err(("no current target".to_owned(), current))
            };
        };
        let none = Target::default();
        match name {
            "=" | "{mouse}" => {
                return state
                    .mouse
                    .and_then(|mouse| self.mouse_target(&mouse))
                    .ok_or_else(|| ("no mouse target".to_owned(), none))
            }
            "~" | "{marked}" => {
                return self
                    .marked()
                    .ok_or_else(|| ("no marked target".to_owned(), none))
            }
            _ => {}
        }
        let (session, rest) = match name.split_once(':') {
            Some((session, rest)) => (Some(session), rest),
            None => (None, name),
        };
        let (window, pane) = match rest.split_once('.') {
            Some((window, pane)) => (Some(window), Some(pane)),
            None if session.is_some() => (Some(rest), None),
            None => return self.plain(name, state, want),
        };
        let is_plain = session.is_none();
        let target = match session.filter(|session| !session.is_empty()) {
            Some(session) => {
                let (session, exact) = exactly(session);
                self.target_of(
                    self.find_session(session, exact)
                        .ok_or_else(|| (missing("session", session), none))?,
                )
            }
            None if current.session.is_none() => {
                return Err(("no current target".to_owned(), none))
            }
            None => current,
        };
        let target = match window.filter(|window| !window.is_empty()) {
            Some(window) => {
                let (window, exact) = exactly(window);
                // Without a colon, what is before the period can also be a session.
                let session = || {
                    is_plain
                        .then(|| self.find_session(window, exact))
                        .flatten()
                        .map(|id| self.target_of(id))
                };
                self.find_window(&target, window, exact)
                    .or_else(session)
                    .ok_or_else(|| {
                        (
                            missing("window", short(window)),
                            if is_plain { none } else { target },
                        )
                    })?
            }
            None => target,
        };
        match pane.filter(|pane| !pane.is_empty()) {
            Some(pane) => self
                .find_pane(&target, pane)
                .ok_or_else(|| (missing("pane", pane), target)),
            None => Ok(target),
        }
    }

    /// A name without a colon or a period, which is what the command wants, or else what has that.
    fn plain(&self, name: &str, state: &State, want: Want) -> Result<Target, Miss> {
        let none = Target::default();
        let (what, by_id) = match name.as_bytes()[0] {
            b'$' if name.len() > 1 => (
                "session",
                self.find_session(name, true).map(|id| self.target_of(id)),
            ),
            b'@' => (
                "window",
                number(&name[1..]).and_then(|id| {
                    let (session, index) = self.home_of(id)?;
                    Some(Target {
                        session: Some(session),
                        index: Some(index),
                        window: Some(id),
                        pane: Some(self.windows.get(&id)?.active),
                    })
                }),
            ),
            b'%' => (
                "pane",
                number(&name[1..]).and_then(|pane| self.target_with(pane)),
            ),
            _ => ("", None),
        };
        if !what.is_empty() && (by_id.is_some() || want != Want::Window || name != "$") {
            return by_id.ok_or_else(|| (missing(what, name), none));
        }
        let (plain, exact) = exactly(name);
        let session = || self.find_session(plain, exact).map(|id| self.target_of(id));
        let has_place = state.current.session.is_some();
        match want {
            Want::Session => session().ok_or_else(|| (missing("session", plain), none)),
            Want::Window => {
                let own = if has_place {
                    self.find_window(&state.current, plain, exact)
                } else {
                    None
                };
                own.or_else(session)
                    .ok_or_else(|| (missing("window", short(plain)), none))
            }
            Want::Pane => {
                let own = if has_place {
                    self.find_pane(&state.current, name).or_else(|| {
                        self.find_window(&state.current, name, false)
                            .filter(|_| !matches!(name, "{start}" | "{end}"))
                    })
                } else {
                    None
                };
                own.or_else(|| self.find_session(name, false).map(|id| self.target_of(id)))
                    .ok_or_else(|| (missing("pane", name), none))
            }
        }
    }

    pub fn find_session(&self, name: &str, exact: bool) -> Option<u32> {
        if let Some(id) = name.strip_prefix('$').and_then(number) {
            return self.sessions.contains_key(&id).then_some(id);
        }
        if let Some(client) = self.find_client(name).filter(|_| name.contains('/')) {
            return self.clients.get(&client)?.session;
        }
        let all: Vec<_> = self
            .sessions
            .values()
            .map(|session| (session.id, session.name.clone()))
            .collect();
        named(&all, name, exact)
    }

    fn window_at(&self, session: u32, index: u32) -> Option<Target> {
        let window = self.sessions.get(&session)?.windows.get(&index)?.window;
        Some(Target {
            session: Some(session),
            index: Some(index),
            window: Some(window),
            pane: Some(self.windows.get(&window)?.active),
        })
    }

    fn find_window(&self, base: &Target, name: &str, exact: bool) -> Option<Target> {
        let session = self.sessions.get(&base.session?)?;
        let at = |index: u32| self.window_at(session.id, index);
        let numbers: Vec<u32> = session.windows.keys().copied().collect();
        if !exact {
            match short(name) {
                "^" => return at(*numbers.first()?),
                "$" => return at(*numbers.last()?),
                "!" => return at(session.last_index()?),
                name => {
                    if let Some(by) = offset(name) {
                        let now = numbers
                            .iter()
                            .position(|&index| Some(index) == base.index)
                            .unwrap_or(0) as i64;
                        return at(numbers[(now + by).rem_euclid(numbers.len() as i64) as usize]);
                    }
                }
            }
        }
        if let Some(id) = name.strip_prefix('@') {
            return at(self.index_of(session.id, number(id)?)?);
        }
        if let Some(found) = number(name).and_then(at) {
            return Some(found);
        }
        let all: Vec<_> = session
            .windows
            .iter()
            .filter_map(|(&index, link)| {
                Some((index, self.windows.get(&link.window)?.name.clone()))
            })
            .collect();
        at(named(&all, name, exact)?)
    }

    fn find_pane(&self, base: &Target, name: &str) -> Option<Target> {
        let window = self.windows.get(&base.window?)?;
        let with = |pane: u32| {
            Some(Target {
                pane: Some(pane),
                ..*base
            })
        };
        let own = base
            .pane
            .filter(|pane| window.panes.contains(pane))
            .unwrap_or(window.active);
        if let Some(id) = name.strip_prefix('%') {
            return number(id)
                .filter(|id| window.panes.contains(id))
                .and_then(with);
        }
        let short = match name {
            "{last}" => "!",
            "{next}" => "+",
            "{previous}" => "-",
            name => name,
        };
        if short == "!" {
            return with(window.last_pane()?);
        }
        if let Some(by) = offset(short) {
            let now = window
                .panes
                .iter()
                .position(|&pane| pane == own)
                .unwrap_or(0) as i64;
            return with(window.panes[(now + by).rem_euclid(window.panes.len() as i64) as usize]);
        }
        let side = match short {
            "{up-of}" => Some(Side::Up),
            "{down-of}" => Some(Side::Down),
            "{left-of}" => Some(Side::Left),
            "{right-of}" => Some(Side::Right),
            _ => None,
        };
        if let Some(side) = side {
            return with(self.pane_beside(own, side)?);
        }
        // The corner or the edge that a pane covers.
        let (right, bottom) = (window.w.saturating_sub(1), window.h.saturating_sub(1));
        let names = self.names(window.id);
        let (top, bottom) = (
            usize::from(names == Names::Top),
            bottom.saturating_sub(usize::from(names == Names::Bottom)),
        );
        let point = match short {
            "{top}" => Some((window.w / 2, top)),
            "{bottom}" => Some((window.w / 2, bottom)),
            "{left}" => Some((0, window.h / 2)),
            "{right}" => Some((right, window.h / 2)),
            "{top-left}" => Some((0, top)),
            "{top-right}" => Some((right, top)),
            "{bottom-left}" => Some((0, bottom)),
            "{bottom-right}" => Some((right, bottom)),
            _ => None,
        };
        if let Some((x, y)) = point {
            // A border belongs to the pane before it.
            let covers = |&&id: &&u32| {
                self.panes.get(&id).is_some_and(|pane| {
                    let (w, h) = pane.size();
                    x >= pane.x && x <= pane.x + w && y >= pane.y && y <= pane.y + h
                })
            };
            return with(*window.panes.iter().find(covers)?);
        }
        let index = i64::from(number(short)?);
        with(
            *window
                .panes
                .iter()
                .find(|&&pane| self.pane_number(pane) == index)?,
        )
    }

    /// The pane on one side of another. Past an edge it goes on at the other one. Of several, the one used last.
    pub fn pane_beside(&self, id: u32, side: Side) -> Option<u32> {
        let own = self.panes.get(&id)?;
        let window = self.windows.get(&own.window)?;
        let names = self.names(window.id);
        let (top, bottom) = (
            usize::from(names == Names::Top),
            window.h - usize::from(names == Names::Bottom),
        );
        let (w, h) = own.size();
        let near = |pane: &crate::model::Pane| {
            let (pane_w, pane_h) = pane.size();
            let across = pane.x <= own.x + w && own.x <= pane.x + pane_w;
            let along = pane.y <= own.y + h && own.y <= pane.y + pane_h;
            match side {
                Side::Up => {
                    across && pane.y + pane_h + 1 == if own.y <= top { bottom + 1 } else { own.y }
                }
                Side::Down => {
                    across
                        && pane.y
                            == if own.y + h >= bottom {
                                top
                            } else {
                                own.y + h + 1
                            }
                }
                Side::Left => {
                    along && pane.x + pane_w + 1 == if own.x == 0 { window.w + 1 } else { own.x }
                }
                Side::Right => {
                    along
                        && pane.x
                            == if own.x + w >= window.w {
                                0
                            } else {
                                own.x + w + 1
                            }
                }
            }
        };
        let all = window
            .panes
            .iter()
            .filter_map(|id| self.panes.get(id))
            .filter(|pane| pane.id != id && near(pane));
        all.reduce(|best, pane| if pane.used > best.used { pane } else { best })
            .map(|pane| pane.id)
    }

    pub fn target_session(&self, name: Option<&str>, state: &State) -> Result<u32, String> {
        let target = self
            .target(name, state, Want::Session)
            .map_err(|(message, _)| message)?;
        target.session.ok_or_else(|| "no current target".to_owned())
    }
    pub fn target_window(&self, name: Option<&str>, state: &State) -> Result<Target, String> {
        self.target(name, state, Want::Window)
            .map_err(|(message, _)| message)
    }
    pub fn target_pane(&self, name: Option<&str>, state: &State) -> Result<Target, String> {
        self.target(name, state, Want::Pane)
            .map_err(|(message, _)| message)
    }

    /// The place for a window, which may be free: a session, and a number unless any will do.
    pub fn target_index(
        &self,
        name: Option<&str>,
        state: &State,
    ) -> Result<(u32, Option<u32>), String> {
        let current = || {
            state
                .current
                .session
                .ok_or_else(|| "no current target".to_owned())
        };
        let beside = |now: u32, by: i64, name: &str| {
            i32::try_from(i64::from(now) + by)
                .ok()
                .and_then(|index| u32::try_from(index).ok())
                .ok_or_else(|| missing("window", name))
        };
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok((current()?, None));
        };
        let (session, window) = match name.split_once(':') {
            Some((session, window)) => {
                (Some(session).filter(|session| !session.is_empty()), window)
            }
            None => {
                if let Some(index) = number(name) {
                    return Ok((current()?, Some(index)));
                }
                if let (Some(by), Some(now)) = (offset(short(name)), state.current.index) {
                    return Ok((current()?, Some(beside(now, by, name)?)));
                }
                if matches!(name, "=" | "{mouse}" | "~" | "{marked}")
                    || name.starts_with(['@', '%', '$'])
                {
                    let target = self.target_window(Some(name), state)?;
                    return Ok((
                        target.session.ok_or("no current target")?,
                        target.index.filter(|_| !name.starts_with('$')),
                    ));
                }
                let own = state
                    .current
                    .session
                    .is_some()
                    .then(|| self.find_window(&state.current, exactly(name).0, exactly(name).1))
                    .flatten();
                if let Some(target) = own {
                    return Ok((current()?, target.index));
                }
                let (plain, exact) = exactly(name);
                return Ok((
                    self.find_session(plain, exact)
                        .ok_or_else(|| missing("window", plain))?,
                    None,
                ));
            }
        };
        let base = match session {
            Some(session) => {
                let (session, exact) = exactly(session);
                self.target_of(
                    self.find_session(session, exact)
                        .ok_or_else(|| missing("session", session))?,
                )
            }
            None => {
                current()?;
                state.current
            }
        };
        let session = base.session.ok_or("no current target")?;
        if window.is_empty() {
            return Ok((session, None));
        }
        let window = window.split('.').next().unwrap_or(window);
        if let Some(index) = number(window) {
            return Ok((session, Some(index)));
        }
        if let (Some(by), Some(now)) = (offset(short(window)), base.index) {
            return Ok((session, Some(beside(now, by, window)?)));
        }
        let (plain, exact) = exactly(window);
        let found = self
            .find_window(&base, plain, exact)
            .ok_or_else(|| missing("window", plain))?;
        Ok((session, found.index))
    }

    /// A client by its name, that of its terminal, or the end of that.
    pub fn find_client(&self, name: &str) -> Option<u32> {
        let name = name.strip_suffix(':').unwrap_or(name);
        let short = |path: &str| path.strip_prefix("/dev/").map(str::to_owned);
        let fits =
            |own: &str| !own.is_empty() && own == name || short(own).as_deref() == Some(name);
        self.clients
            .values()
            .filter(|client| client.session.is_some())
            .find(|client| fits(&client.name) || fits(&client.tty))
            .map(|client| client.id)
    }

    pub fn target_client(&self, name: Option<&str>, state: &State) -> Result<u32, String> {
        match name {
            Some(name) => self
                .find_client(name)
                .ok_or_else(|| missing("client", name.strip_suffix(':').unwrap_or(name))),
            // Nobody who may only look does something with a client of another.
            None => self
                .client_of(state)
                .filter(|&id| id == state.queue || !self.only_looks(state))
                .ok_or_else(|| "no current client".to_owned()),
        }
    }
}

fn short(name: &str) -> &str {
    match name {
        "{start}" => "^",
        "{end}" => "$",
        "{last}" => "!",
        "{next}" => "+",
        "{previous}" => "-",
        name => name,
    }
}
