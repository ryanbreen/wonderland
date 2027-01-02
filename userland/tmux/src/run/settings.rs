//! Options, hooks, and the environment, set and shown.
use crate::{
    command::{Arg, Command},
    model::{Environment, Server, Target},
    options::{self, Kind, Options, Value, PANE, SERVER, SESSION, WINDOW},
    queue::{State, Timer},
    text,
};
use std::time::Duration;

/// Where an option is set or read: which kind of place, whether it is for all of them, and what it belongs to otherwise.
#[derive(Clone, Copy)]
struct Where {
    scope: u8,
    global: bool,
    target: Target,
}

impl Server {
    /// The place that the flags of a command name for an option.
    fn place_for(&self, command: &Command, state: &State, scope: u8) -> Result<Where, String> {
        let (word, scope) = if scope & SERVER != 0 && scope & SESSION == 0 {
            ("", SERVER)
        } else if scope & PANE != 0 && command.has('p') {
            ("pane", PANE)
        } else if scope & WINDOW != 0 {
            ("window", WINDOW)
        } else {
            ("session", SESSION)
        };
        let global = command.has('g');
        if global || scope == SERVER {
            return Ok(Where {
                scope,
                global: true,
                target: state.current,
            });
        }
        let name = command.value('t');
        let target = self.target_pane(name, state).map_err(|_| match name {
            Some(name) => format!("no such {word}: {name}"),
            None => format!("no current {word}"),
        })?;
        Ok(Where {
            scope,
            global,
            target,
        })
    }

    /// The kinds of places that an option of this name can have here.
    fn scope_for(&self, command: &Command, name: &str) -> u8 {
        let windows = matches!(command.name(), "set-window-option" | "show-window-options");
        if let Some(spec) = options::find(name) {
            return spec.scope;
        }
        if command.has('s') {
            SERVER
        } else if command.has('w') || windows {
            WINDOW
        } else if command.has('p') {
            PANE | WINDOW
        } else {
            SESSION
        }
    }

    fn options_at(&mut self, at: Where) -> Option<&mut Options> {
        Some(match (at.scope, at.global) {
            (SERVER, _) => &mut self.options,
            (SESSION, true) => &mut self.session_options,
            (_, true) => &mut self.window_options,
            (SESSION, _) => &mut self.sessions.get_mut(&at.target.session?)?.options,
            (WINDOW, _) => &mut self.windows.get_mut(&at.target.window?)?.options,
            _ => &mut self.panes.get_mut(&at.target.pane?)?.options,
        })
    }

    fn known_at(&self, at: Where) -> Option<&Options> {
        Some(match (at.scope, at.global) {
            (SERVER, _) => &self.options,
            (SESSION, true) => &self.session_options,
            (_, true) => &self.window_options,
            (SESSION, _) => &self.sessions.get(&at.target.session?)?.options,
            (WINDOW, _) => &self.windows.get(&at.target.window?)?.options,
            _ => &self.panes.get(&at.target.pane?)?.options,
        })
    }

    pub fn set_option(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let quiet = command.has('q');
        let target = self
            .target_pane(command.value('t'), state)
            .unwrap_or(state.current);
        let given = command.arg(0).unwrap_or_default();
        let given = self.told_for(state, target, &given);
        if given.is_empty() {
            return Err("empty option name".to_owned());
        }
        let (short, index) = options::index(&given);
        if index.is_none() && given.ends_with(']') {
            return if quiet {
                Ok(())
            } else {
                Err(format!("ambiguous option: {given}"))
            };
        }
        let name = match options::complete(short) {
            Ok(name) => name,
            Err(_) if quiet => return Ok(()),
            Err(message) => return Err(message),
        };
        let spec = options::find(&name);
        let kind = spec.as_ref().map_or(Kind::Text, |spec| spec.kind);
        let listed = matches!(kind, Kind::Array(_) | Kind::Hook);
        if index.is_some() && !listed {
            return Err(format!("not an array: {given}"));
        }
        let at = match self.place_for(command, state, self.scope_for(command, &name)) {
            Ok(at) => at,
            Err(_) if quiet => return Ok(()),
            Err(message) => return Err(message),
        };
        if command.has('R') {
            self.run_hook(&name, state, &target);
            return Ok(());
        }
        if command.has('u') || command.has('U') {
            if command.has('U') && at.scope == WINDOW && !at.global {
                let panes = at
                    .target
                    .window
                    .and_then(|id| self.windows.get(&id))
                    .map(|window| window.panes.clone())
                    .unwrap_or_default();
                for pane in panes {
                    if let Some(pane) = self.panes.get_mut(&pane) {
                        pane.options.unset(&name);
                    }
                }
            }
            let Some(own) = self.options_at(at) else {
                return Ok(());
            };
            match (index, &spec) {
                (Some(index), _) => {
                    own.array(&name).remove(&index);
                }
                (None, Some(spec)) if at.global => own.set(&name, options::default(spec)),
                _ => {
                    own.unset(&name);
                }
            }
            self.option_set(&name);
            return Ok(());
        }
        let value = match command.args.get(1) {
            Some(Arg::List(list)) => Some(list.text(false)),
            Some(Arg::Text(text)) if command.has('F') && kind == Kind::Hook => {
                Some(self.told_as_commands(state, target, text))
            }
            Some(Arg::Text(text)) if command.has('F') => Some(self.told_for(state, target, text)),
            Some(Arg::Text(text)) => Some(text.clone()),
            None => None,
        };
        let appends = command.has('a');
        // Hooks keep their commands as they were read. What cannot be read leaves an empty list.
        let value = match value {
            Some(value) if kind == Kind::Hook => match self.parse(&value) {
                Ok(list) if list.0.iter().all(Vec::is_empty) => {
                    if let Some(own) = self.options_at(at).filter(|_| !appends) {
                        match index {
                            Some(index) => {
                                own.array(&name).remove(&index);
                            }
                            None => own.array(&name).clear(),
                        }
                    }
                    return Ok(());
                }
                Ok(list) => Some(list.text(false)),
                Err(message) => {
                    if let Some(own) = self.options_at(at).filter(|_| index.is_none() && !appends) {
                        own.array(&name).clear();
                    }
                    return Err(message);
                }
            },
            value => value,
        };
        let now = self.option(at.target.into(), &name).cloned();
        let Some(own) = self.options_at(at) else {
            return Ok(());
        };
        if command.has('o') {
            let there = match index {
                Some(index) => {
                    matches!(own.get(&name), Some(Value::Array(all)) if all.contains_key(&index))
                }
                None => own.get(&name).is_some(),
            };
            // A global option always has a value, so only one of the user can be missing.
            if there {
                return if quiet {
                    Ok(())
                } else {
                    Err(format!("already set: {given}"))
                };
            }
        }
        let Some(value) = value else {
            let next = match (kind, now) {
                (Kind::Flag, Some(Value::Number(n))) => Value::Number(i64::from(n == 0)),
                (Kind::Choice(all), Some(Value::Text(now))) => {
                    let at = all.iter().position(|&known| known == now).unwrap_or(0);
                    Value::Text(all[if at < 2 { 1 - at } else { at }].to_owned())
                }
                _ => return Err("empty value".to_owned()),
            };
            own.set(&name, next);
            self.option_set(&name);
            return Ok(());
        };
        if listed {
            let parts = match kind {
                Kind::Array(separators) if index.is_none() => options::parts(&value, separators),
                _ => vec![value],
            };
            // The colors before a wrong one stay.
            let known = if name == "pane-colours" {
                parts
                    .iter()
                    .take_while(|part| options::parse(Kind::Colour, part).is_ok())
                    .count()
            } else {
                parts.len()
            };
            let wrong = parts.get(known).cloned();
            let parts: Vec<String> = parts.into_iter().take(known).collect();
            let array = own.array(&name);
            if let Some(index) = index {
                for part in parts {
                    if appends {
                        array.entry(index).or_default().push_str(&part);
                    } else {
                        array.insert(index, part);
                    }
                }
            } else {
                if !appends {
                    array.clear();
                }
                for part in parts {
                    let free = (0..).find(|index| !array.contains_key(index)).unwrap_or(0);
                    array.insert(free, part);
                }
            }
            if let Some(wrong) = wrong {
                self.option_set(&name);
                return Err(format!("bad colour: {wrong}"));
            }
        } else {
            let before = match own.get(&name) {
                Some(Value::Text(before))
                    if appends && matches!(kind, Kind::Text | Kind::Style) =>
                {
                    Some(before.clone())
                }
                _ => None,
            };
            let value = match before {
                Some(before) if kind == Kind::Style && !before.is_empty() => {
                    format!("{before},{value}")
                }
                Some(before) => before + &value,
                None => value,
            };
            own.set(&name, options::parse(kind, &value)?);
        }
        self.option_set(&name);
        Ok(())
    }

    /// Something depends on an option that was set.
    fn option_set(&mut self, name: &str) {
        if name.starts_with('@') {
            return self.redraw_all();
        }
        if matches!(name, "automatic-rename" | "automatic-rename-format") {
            let all: Vec<u32> = self.windows.keys().copied().collect();
            for window in all {
                self.after(Duration::ZERO, Timer::Rename(window));
            }
        }
        if !self.sessions.is_empty()
            && options::find(name).is_none_or(|spec| spec.kind != Kind::Hook)
        {
            self.settle_options();
        }
    }

    pub fn show_options(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let hooks = command.name() == "show-hooks";
        let (raw, inherits) = (command.has('v'), command.has('A'));
        let mut out = String::new();
        if let Some(given) = command.arg(0) {
            let quiet = command.has('q');
            let target = self
                .target_pane(command.value('t'), state)
                .unwrap_or(state.current);
            let given = self.told_for(state, target, &given);
            let (short, index) = options::index(&given);
            let name = match options::complete(short) {
                Ok(name) => name,
                Err(_) if quiet => return Ok(()),
                Err(message) => return Err(message),
            };
            let at = match self.place_for(command, state, self.scope_for(command, &name)) {
                Ok(at) => at,
                Err(_) if quiet => return Ok(()),
                Err(message) => return Err(message),
            };
            let own = self
                .known_at(at)
                .and_then(|own| own.get(&name))
                .map(|value| (value, false));
            let found = own.or_else(|| {
                self.inherited(at, &name)
                    .filter(|_| inherits)
                    .map(|value| (value, true))
            });
            match found {
                Some((value, from_above)) => show(&name, value, index, raw, from_above, &mut out),
                None if name.starts_with('@') && !quiet => {
                    return Err(format!("invalid option: {name}"))
                }
                None if at.global
                    && !raw
                    && options::find(&name).is_some_and(|spec| spec.kind == Kind::Hook) =>
                {
                    out = format!("{name}\n")
                }
                None => {}
            }
            self.print_text(state, &out);
            return Ok(());
        }
        let windows = command.name() == "show-window-options";
        let scope = if command.has('s') {
            SERVER
        } else if command.has('p') {
            PANE | WINDOW
        } else if command.has('w') || windows {
            WINDOW
        } else {
            SESSION
        };
        let at = self.place_for(command, state, scope)?;
        let mut line = |server: &Self, name: &str| {
            let own = server
                .known_at(at)
                .and_then(|own| own.get(name))
                .map(|value| (value, false));
            if let Some((value, from_above)) = own.or_else(|| {
                server
                    .inherited(at, name)
                    .filter(|_| inherits)
                    .map(|value| (value, true))
            }) {
                show(name, value, None, raw, from_above, &mut out);
            }
        };
        if !hooks {
            let own: Vec<String> = self
                .known_at(at)
                .into_iter()
                .flat_map(|own| own.0.keys())
                .filter(|name| name.starts_with('@'))
                .cloned()
                .collect();
            for name in own {
                line(self, &name);
            }
            for spec in options::TABLE
                .iter()
                .filter(|spec| spec.scope & at.scope != 0)
            {
                line(self, spec.name);
            }
        }
        if (hooks || command.has('H')) && at.scope != SERVER && !(at.scope == PANE && at.global) {
            for name in options::hooks(at.scope) {
                match self.known_at(at).and_then(|own| own.get(name)) {
                    None if at.global => {
                        if !raw {
                            out += &format!("{name}\n");
                        }
                    }
                    _ => {
                        let mut line = |value: &Value, from_above| {
                            show(name, value, None, raw, from_above, &mut out)
                        };
                        match self.known_at(at).and_then(|own| own.get(name)) {
                            Some(value) => line(value, false),
                            None if inherits => line(
                                self.inherited(at, name)
                                    .unwrap_or(&Value::Array(Default::default())),
                                true,
                            ),
                            None => {}
                        }
                    }
                }
            }
        }
        self.print_text(state, &out);
        Ok(())
    }

    /// The value that a place has from the places above it.
    fn inherited(&self, at: Where, name: &str) -> Option<&Value> {
        let window = || {
            at.target
                .window
                .and_then(|id| self.windows.get(&id))
                .and_then(|window| window.options.get(name))
        };
        match (at.scope, at.global) {
            (_, true) => None,
            (SESSION, _) => self.session_options.get(name),
            (PANE, _) => window().or_else(|| self.window_options.get(name)),
            _ => self.window_options.get(name),
        }
    }

    pub fn set_environment(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let name = command.arg(0).unwrap_or_default();
        if name.is_empty() {
            return Err("empty variable name".to_owned());
        }
        if name.contains('=') {
            return Err("variable name contains =".to_owned());
        }
        let target = self.target_session(command.value('t'), state);
        let value = command.arg(1).map(|value| {
            if command.has('F') {
                self.told_for(
                    state,
                    target
                        .as_ref()
                        .map_or(state.current, |&id| self.target_of(id)),
                    &value,
                )
            } else {
                value
            }
        });
        for flag in ['u', 'r'] {
            if command.has(flag) && value.is_some() {
                return Err(format!("can't specify a value with -{flag}"));
            }
        }
        if !command.has('u') && !command.has('r') && value.is_none() {
            return Err("no value specified".to_owned());
        }
        let own = self.environment_at(command, state)?;
        if command.has('u') {
            own.0.remove(&name);
        } else {
            own.set(&name, value.as_deref(), command.has('h'));
        }
        Ok(())
    }

    fn environment_at(
        &mut self,
        command: &Command,
        state: &State,
    ) -> Result<&mut Environment, String> {
        if command.has('g') {
            return Ok(&mut self.environment);
        }
        let name = command.value('t');
        let id = self.target_session(name, state).map_err(|_| match name {
            Some(name) => format!("no such session: {name}"),
            None => "no current session".to_owned(),
        })?;
        self.sessions
            .get_mut(&id)
            .map(|session| &mut session.environment)
            .ok_or_else(|| "no current session".to_owned())
    }

    pub fn show_environment(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let named = command.arg(0);
        let own = self.environment_at(command, state)?;
        if let Some(name) = named.as_ref().filter(|name| !own.0.contains_key(*name)) {
            return Err(format!("unknown variable: {name}"));
        }
        let mut out = String::new();
        for (name, variable) in own
            .0
            .iter()
            .filter(|(name, _)| named.as_ref().is_none_or(|named| named == *name))
        {
            if variable.hidden != command.has('h') {
                continue;
            }
            out += &match (&variable.value, command.has('s')) {
                (Some(value), false) => format!("{name}={value}\n"),
                (None, false) => format!("-{name}\n"),
                (Some(value), true) => {
                    let mut safe = String::new();
                    for c in value.chars() {
                        if "$`\"\\".contains(c) {
                            safe.push('\\');
                        }
                        safe.push(c);
                    }
                    format!("{name}=\"{safe}\"; export {name};\n")
                }
                (None, true) => format!("unset {name};\n"),
            };
        }
        self.print_text(state, &out);
        Ok(())
    }
}

/// Write an option as it is set: a list with one line for each part of it.
fn show(
    name: &str,
    value: &Value,
    index: Option<u32>,
    raw: bool,
    from_above: bool,
    out: &mut String,
) {
    let star = if from_above { "*" } else { "" };
    let kind = options::find(name).map(|spec| spec.kind);
    let mut line = |name: &str, value: String| {
        *out += &if raw {
            value + "\n"
        } else {
            format!("{name}{star} {value}\n")
        }
    };
    let word = |text: &str| {
        if raw || kind == Some(Kind::Hook) || name == "pane-colours" {
            text.to_owned()
        } else {
            text::quoted(text)
        }
    };
    match (value, index) {
        (Value::Array(all), Some(index)) => line(
            &format!("{name}[{index}]"),
            word(all.get(&index).map_or("", |text| text)),
        ),
        (Value::Array(all), None) if all.is_empty() => {
            if !raw {
                *out += &format!("{name}{star}\n");
            }
        }
        (Value::Array(all), None) => {
            for (index, text) in all {
                line(&format!("{name}[{index}]"), word(text));
            }
        }
        _ => line(name, value.show(kind, raw)),
    }
}
