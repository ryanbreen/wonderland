//! `customize-mode`: all options and keys in a list, where they can be changed.
use super::{
    about::{about, unit},
    Ask, Choose, Node, Thing,
};
use crate::{
    cell::{self, Colour, Glyph, Look},
    command::{Arg, Command},
    format::{is_true, Context},
    model::{Server, Target},
    options::{self, Kind, Options, Value, PANE, SERVER, SESSION, WINDOW},
    queue::State,
    text,
};

/// A value that no other place gives has the place in front of it, and none of it is a style.
pub const FORMAT: &str = "#{?option_scope,#[reverse](#{option_scope})#[default] ,}#[ignore]#{option_value}#{?option_unit, #{option_unit},}";

const GROUPS: [(&str, u8); 3] = [
    ("Server Options", SERVER),
    ("Session Options", SESSION),
    ("Window & Pane Options", WINDOW | PANE),
];
const PARTS: [&str; 3] = ["Command", "Note", "Repeat"];

/// A place that can have an option, and the options that it has.
struct Level<'a> {
    scope: u8,
    /// Which one it is, or nothing when it is for all of them.
    name: String,
    own: &'a Options,
}

impl Server {
    /// The places for a group of options, the nearest first.
    fn levels(&self, group: u8, home: Target) -> Vec<Level<'_>> {
        let level = |scope, name, own| Level { scope, name, own };
        let mut all = Vec::new();
        match group {
            0 => all.push(level(SERVER, String::new(), &self.options)),
            1 => {
                if let Some(session) = home.session.and_then(|id| self.sessions.get(&id)) {
                    all.push(level(
                        SESSION,
                        format!("session {}", session.name),
                        &session.options,
                    ));
                }
                all.push(level(SESSION, String::new(), &self.session_options));
            }
            _ => {
                if let Some(pane) = home.pane.and_then(|id| self.panes.get(&id)) {
                    all.push(level(
                        PANE,
                        format!("pane {}", self.pane_number(pane.id)),
                        &pane.options,
                    ));
                }
                if let Some(window) = home.window.and_then(|id| self.windows.get(&id)) {
                    all.push(level(
                        WINDOW,
                        format!("window {}", home.index.unwrap_or(0)),
                        &window.options,
                    ));
                }
                all.push(level(WINDOW, String::new(), &self.window_options));
            }
        }
        all
    }

    /// Everything that can be changed, or the part of it that the filter leaves.
    pub(super) fn custom_nodes(
        &self,
        choose: &Choose,
        base: &Context,
        filtered: bool,
    ) -> Vec<Node> {
        let fits = |context: &Context| {
            !filtered || choose.filter.is_empty() || is_true(&self.expand(context, &choose.filter))
        };
        let mut out = Vec::new();
        let mut some = false;
        for (group, (title, scope)) in (0..).zip(GROUPS) {
            let levels = self.levels(group, choose.home);
            let mut names: Vec<&str> = Vec::new();
            for level in levels.iter().rev() {
                for name in level.own.0.keys().filter(|name| name.starts_with('@')) {
                    if !names.contains(&&name[..]) {
                        names.push(name);
                    }
                }
            }
            let first = names.len();
            names.extend(
                options::TABLE
                    .iter()
                    .filter(|spec| spec.scope & scope != 0)
                    .map(|spec| spec.name),
            );
            names[first..].sort_unstable();
            let mut inside = Vec::new();
            for name in names {
                let Some((level, value)) = levels
                    .iter()
                    .find_map(|level| Some((level, level.own.get(name)?)))
                else {
                    continue;
                };
                if choose.hides && level.name.is_empty() {
                    continue;
                }
                let kind = options::find(name).map(|spec| spec.kind);
                let about = |full: &str, value: String, listed: bool| {
                    let mut own = base.clone();
                    for (key, value) in [
                        ("is_option", "1"),
                        ("is_key", "0"),
                        ("option_name", full),
                        ("option_value", &value),
                        ("option_unit", unit(name)),
                        ("option_scope", &level.name),
                        (
                            "option_is_global",
                            if level.name.is_empty() { "1" } else { "0" },
                        ),
                        ("option_is_array", if listed { "1" } else { "0" }),
                    ] {
                        own = own.with(key, value);
                    }
                    own
                };
                let thing = Thing::Setting(group, name.to_owned(), None);
                if let Value::Array(all) = value {
                    let context = about(name, value.show(kind, true), true);
                    if !fits(&context) {
                        continue;
                    }
                    let parts = all
                        .iter()
                        .map(|(&at, text)| {
                            let full = format!("{name}[{at}]");
                            Node {
                                thing: Thing::Setting(group, name.to_owned(), Some(at)),
                                text: Some(
                                    self.expand(&about(&full, text.clone(), true), &choose.format),
                                ),
                                name: full,
                                inside: Vec::new(),
                            }
                        })
                        .collect();
                    inside.push(Node {
                        thing,
                        name: name.to_owned(),
                        text: None,
                        inside: parts,
                    });
                } else {
                    let context = about(name, value.show(kind, true), false);
                    if fits(&context) {
                        inside.push(Node {
                            thing,
                            name: name.to_owned(),
                            text: Some(self.expand(&context, &choose.format)),
                            inside: Vec::new(),
                        });
                    }
                }
            }
            some |= !inside.is_empty();
            out.push(Node {
                thing: Thing::Group(group),
                name: title.to_owned(),
                text: None,
                inside,
            });
        }
        for (table, keys) in &self.tables {
            let mut inside = Vec::new();
            for (&key, binding) in keys {
                let command = binding.list.text(false);
                if filtered && !choose.filter.is_empty() {
                    let mut context = base.clone();
                    for (name, value) in [
                        ("is_option", "0"),
                        ("is_key", "1"),
                        ("key_table", table),
                        ("key_string", &key.to_string()),
                        ("key_command", &command),
                        ("key_note", &binding.note),
                        ("key_repeat", if binding.repeats { "1" } else { "0" }),
                    ] {
                        context = context.with(name, value);
                    }
                    if !fits(&context) {
                        continue;
                    }
                }
                let parts = [
                    command,
                    binding.note.clone(),
                    if binding.repeats { "on" } else { "off" }.to_owned(),
                ];
                let parts = (0..).zip(parts).map(|(at, part)| Node {
                    thing: Thing::Key(table.clone(), key, Some(at)),
                    name: PARTS[usize::from(at)].to_owned(),
                    text: Some(format!("#[ignore]{part}")),
                    inside: Vec::new(),
                });
                inside.push(Node {
                    thing: Thing::Key(table.clone(), key, None),
                    name: key.to_string(),
                    text: None,
                    inside: parts.collect(),
                });
            }
            some |= !inside.is_empty();
            out.push(Node {
                thing: Thing::Table(table.clone()),
                name: format!("Key Table - {table}"),
                text: None,
                inside,
            });
        }
        if some {
            out
        } else {
            Vec::new()
        }
    }

    /// What the box below the list says about a thing, in lines of so many columns.
    pub(super) fn told_about(
        &self,
        choose: &Choose,
        context: &Context,
        thing: &Thing,
        width: usize,
    ) -> Vec<Vec<Glyph>> {
        let mut out = Vec::new();
        let mut say = |text: &str, look: Option<Look>| {
            let mut lines = flow(text, width);
            let last = lines.pop().unwrap_or_default();
            out.extend(lines.iter().map(|line| glyphs(line, Look::default())));
            let mut line = glyphs(&last, Look::default());
            if let Some(look) = look {
                line.extend(glyphs("EXAMPLE", look));
            }
            out.push(line);
        };
        match thing {
            Thing::Setting(group, name, index) => {
                let levels = self.levels(*group, choose.home);
                let Some((at, value)) = levels
                    .iter()
                    .enumerate()
                    .find_map(|(at, level)| Some((at, level.own.get(name)?)))
                else {
                    return out;
                };
                let spec = options::find(name);
                let kind = spec.as_ref().map(|spec| spec.kind);
                let unit = unit(name);
                let with_unit = |value: String| {
                    if unit.is_empty() {
                        value
                    } else {
                        format!("{value} {unit}")
                    }
                };
                say(about(name), None);
                say("", None);
                say(
                    &format!(
                        "This is a {} option.",
                        match spec.as_ref().map(|spec| spec.scope) {
                            None => "user",
                            Some(SERVER) => "server",
                            Some(SESSION) => "session",
                            Some(WINDOW) => "window",
                            _ => "window and pane",
                        }
                    ),
                    None,
                );
                if let Value::Array(all) = value {
                    let Some(index) = index else {
                        say("This is an array option.", None);
                        return out;
                    };
                    say(&format!("This is an array option, index {index}."), None);
                    say("", None);
                    say(
                        &format!("Option value: {}", all.get(index).map_or("", |text| text)),
                        None,
                    );
                    return out;
                }
                let shown = value.show(kind, true);
                say("", None);
                say(&format!("Option value: {}", with_unit(shown.clone())), None);
                if matches!(kind, None | Some(Kind::Text | Kind::Style)) {
                    let expanded = self.expand(
                        &Context {
                            target: choose.home,
                            ..context.clone()
                        },
                        &shown,
                    );
                    if expanded != shown {
                        say(&format!("This expands to: {expanded}"), None);
                    }
                }
                match kind {
                    Some(Kind::Style) => say(
                        "This is a style option: ",
                        Some(
                            cell::style(&self.expand(
                                &Context {
                                    target: choose.home,
                                    ..context.clone()
                                },
                                &shown,
                            ))
                            .look,
                        ),
                    ),
                    Some(Kind::Colour) => say(
                        "This is a colour option: ",
                        Some(Look {
                            fg: Colour::parse(&shown).unwrap_or_default(),
                            ..Look::default()
                        }),
                    ),
                    Some(Kind::Choice(all)) => {
                        say(&format!("Available values are: {}", all.join(", ")), None)
                    }
                    _ => {}
                }
                if let Some(spec) = &spec {
                    let usual = options::default(spec);
                    if usual != *value {
                        say(
                            &format!("The default is: {}", with_unit(usual.show(kind, true))),
                            None,
                        );
                    }
                }
                if let Some((level, value)) = levels[at + 1..]
                    .iter()
                    .find_map(|level| Some((level, level.own.get(name)?)))
                {
                    say("", None);
                    let value = with_unit(value.show(kind, true));
                    say(
                        &if level.name.is_empty() {
                            format!("Global value: {value}")
                        } else {
                            format!("Window value (from {}): {value}", level.name)
                        },
                        None,
                    );
                }
            }
            Thing::Key(table, key, _) => {
                let Some(binding) = self.tables.get(table).and_then(|keys| keys.get(key)) else {
                    return out;
                };
                say(
                    if binding.note.is_empty() {
                        "There is no note for this key."
                    } else {
                        &binding.note
                    },
                    None,
                );
                say("", None);
                say(&format!("This key is in the {table} table."), None);
                say(
                    if binding.repeats {
                        "This key does repeat."
                    } else {
                        "This key does not repeat."
                    },
                    None,
                );
                say("", None);
                let command = binding.list.text(false);
                say(&format!("Command: {command}"), None);
                let usual = self
                    .usual_keys
                    .get(table)
                    .and_then(|keys| keys.get(key))
                    .map(|binding| binding.list.text(false));
                if let Some(usual) = usual.filter(|usual| *usual != command) {
                    say(&format!("The default is: {usual}"), None);
                }
            }
            _ => {}
        }
        out
    }

    /// Change what is selected: `S` for all places, `w` for the window, and otherwise for the nearest place that can have it.
    /// What has only a few values gets the next one, and for anything else there is a prompt.
    pub(super) fn change_custom(&mut self, client: u32, id: u32, way: char) {
        let Some(choose) = self.chooser(id) else {
            return;
        };
        let home = choose.home;
        match choose.selected.clone() {
            Some(Thing::Setting(group, name, index)) => {
                let spec = options::find(&name);
                let kind = spec.as_ref().map_or(Kind::Text, |spec| spec.kind);
                let levels = self.levels(group, home);
                let Some((living, value)) = levels
                    .iter()
                    .enumerate()
                    .find_map(|(at, level)| Some((at, level.own.get(&name)?)))
                else {
                    return;
                };
                let listed = matches!(value, Value::Array(_));
                let last = levels.len() - 1;
                let at = match way {
                    _ if listed => living,
                    'S' => last,
                    'w' if group == 2 => last - 1,
                    _ if spec.is_some_and(|spec| group == 2 && spec.scope & PANE == 0) => last - 1,
                    _ => 0,
                };
                let there = levels[at..].iter().find_map(|level| level.own.get(&name));
                let next = match (kind, there) {
                    (Kind::Flag, Some(Value::Number(n))) => {
                        Some(if *n == 0 { "on" } else { "off" })
                    }
                    (Kind::Choice(all), Some(Value::Text(now))) => all
                        .iter()
                        .cycle()
                        .skip_while(|&known| known != now)
                        .nth(1)
                        .copied(),
                    _ => None,
                };
                let level = &levels[at];
                if let Some(next) = next {
                    let (scope, global) = (level.scope, level.name.is_empty());
                    self.store(home, scope, global, &name, Some(next));
                    return self.with_choose(id, |_, _| {});
                }
                let full = match (listed, index) {
                    (true, None) => format!("{name}[+]"),
                    (true, Some(at)) => format!("{name}[{at}]"),
                    _ => name.clone(),
                };
                let whose = match (group, level.name.is_empty()) {
                    (0, _) => String::new(),
                    (_, true) => ", global".to_owned(),
                    _ => format!(", for {}", level.name),
                };
                let first = match (value, index) {
                    (Value::Array(all), Some(at)) => all.get(&at).cloned().unwrap_or_default(),
                    _ => value.show(Some(kind), true),
                };
                let scope = (level.scope, level.name.is_empty());
                self.ask_custom(
                    client,
                    id,
                    Ask::Set(scope.0, scope.1),
                    format!("({full}{whose}) "),
                    first,
                    false,
                );
            }
            Some(Thing::Key(table, key, Some(part))) => {
                let Some(binding) = self
                    .tables
                    .get_mut(&table)
                    .and_then(|keys| keys.get_mut(&key))
                else {
                    return;
                };
                let first = match part {
                    0 => binding.list.text(false),
                    1 => binding.note.clone(),
                    _ => {
                        binding.repeats = !binding.repeats;
                        return self.with_choose(id, |_, _| {});
                    }
                };
                self.ask_custom(
                    client,
                    id,
                    Ask::Set(0, false),
                    format!("({key}) "),
                    first,
                    false,
                );
            }
            _ => {}
        }
    }

    /// Ask whether a thing, or all tagged ones, are to be as at first, or to go.
    pub(super) fn drop_custom(&mut self, client: u32, id: u32, resets: bool, tagged: bool) {
        let Some(choose) = self.chooser(id) else {
            return;
        };
        let name = if tagged {
            format!("{} tagged", choose.tagged.len())
        } else {
            match &choose.selected {
                Some(Thing::Setting(_, name, None)) => name.clone(),
                Some(Thing::Setting(_, name, Some(at))) if !resets => format!("{name}[{at}]"),
                Some(Thing::Key(_, key, _)) => key.to_string(),
                _ => return,
            }
        };
        if tagged && choose.tagged.is_empty() {
            return;
        }
        self.ask_custom(
            client,
            id,
            Ask::Drop(resets, tagged),
            if resets {
                format!("Reset {name} to default? ")
            } else {
                format!("Unset {name}? ")
            },
            String::new(),
            true,
        );
    }

    fn ask_custom(
        &mut self,
        client: u32,
        id: u32,
        ask: Ask,
        words: String,
        first: String,
        one: bool,
    ) {
        self.with_choose(id, |_, choose| choose.asked = choose.selected.clone());
        // What the words have is no style.
        self.ask_about(
            client,
            id,
            ask,
            &words.replace("#[", "##["),
            text::as_value(&first),
            one,
        );
    }

    /// The answer to a question of this mode.
    pub(super) fn custom_answered(&mut self, client: u32, id: u32, ask: Ask, answer: &str) {
        let Some(choose) = self.chooser(id) else {
            return;
        };
        let (home, asked) = (choose.home, choose.asked.clone());
        let answer = &text::with_values(answer)[..];
        let result = match (ask, asked) {
            (Ask::Drop(resets, tagged), asked) => {
                if !matches!(answer, "y" | "Y") {
                    return;
                }
                // The one above comes in the place of one that is gone.
                let known = choose.lines.clone();
                let all = if tagged {
                    choose.tagged.iter().cloned().collect()
                } else {
                    Vec::from_iter(asked)
                };
                for thing in all {
                    self.drop_one(home, &thing, resets);
                }
                self.with_choose(id, |server, choose| {
                    let Some(selected) = choose.selected.clone() else {
                        return;
                    };
                    server.fill(choose);
                    let is_there =
                        |wanted: &Thing| choose.lines.iter().any(|(thing, _)| thing == wanted);
                    let gone = std::iter::once(selected.clone())
                        .chain(super::parents(&selected))
                        .filter(|thing| !is_there(thing))
                        .last();
                    let Some(at) =
                        gone.and_then(|gone| known.iter().position(|(thing, _)| *thing == gone))
                    else {
                        return;
                    };
                    choose.selected = known[..at]
                        .iter()
                        .rev()
                        .find(|(thing, _)| is_there(thing))
                        .map(|(thing, _)| thing.clone());
                });
                Ok(())
            }
            (Ask::Set(scope, global), Some(Thing::Setting(_, name, index))) => {
                let listed = matches!(
                    options::find(&name).map(|spec| spec.kind),
                    Some(Kind::Array(_))
                );
                let free = || {
                    let own = self
                        .levels(
                            if scope == SERVER {
                                0
                            } else if scope == SESSION {
                                1
                            } else {
                                2
                            },
                            home,
                        )
                        .into_iter()
                        .find(|level| level.scope == scope && level.name.is_empty() == global);
                    let all = own
                        .and_then(|level| level.own.get(&name))
                        .and_then(|value| match value {
                            Value::Array(all) => Some(all),
                            _ => None,
                        });
                    (0..)
                        .find(|at| all.is_none_or(|all| !all.contains_key(at)))
                        .unwrap_or(0)
                };
                let full = if listed {
                    format!("{name}[{}]", index.unwrap_or_else(free))
                } else {
                    name
                };
                if listed && answer.is_empty() {
                    return;
                }
                self.try_store(home, scope, global, &full, Some(answer))
            }
            (_, Some(Thing::Key(table, key, Some(part)))) => {
                let list = if part == 0 && !answer.is_empty() {
                    Some(self.parse(answer))
                } else {
                    None
                };
                let binding = self
                    .tables
                    .get_mut(&table)
                    .and_then(|keys| keys.get_mut(&key));
                match (list, binding) {
                    (Some(Err(message)), _) => Err(message),
                    (Some(Ok(list)), Some(binding)) => {
                        binding.list = list.into();
                        Ok(())
                    }
                    (None, Some(binding)) if part == 1 => {
                        answer.clone_into(&mut binding.note);
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        };
        if let Err(message) = result {
            let mut letters = message.chars();
            let first = letters
                .next()
                .map(|first| first.to_uppercase().collect::<String>())
                .unwrap_or_default();
            self.show_message(client, &(first + letters.as_str()), None, false);
        }
        self.with_choose(id, |_, _| {});
        self.redraw_pane(id);
    }

    fn drop_one(&mut self, home: Target, thing: &Thing, resets: bool) {
        match thing {
            Thing::Setting(group, name, index) => {
                if resets && index.is_some() {
                    return;
                }
                let level = self
                    .levels(*group, home)
                    .into_iter()
                    .find(|level| level.own.get(name).is_some())
                    .map(|level| (level.scope, level.name.is_empty()));
                let Some((scope, global)) = level else { return };
                self.store(
                    home,
                    scope,
                    global,
                    &index.map_or(name.clone(), |at| format!("{name}[{at}]")),
                    None,
                );
            }
            Thing::Key(table, key, _) => {
                let usual = self
                    .usual_keys
                    .get(table)
                    .and_then(|keys| keys.get(key))
                    .filter(|_| resets)
                    .cloned();
                let Some(keys) = self.tables.get_mut(table) else {
                    return;
                };
                match usual {
                    Some(usual) => {
                        keys.insert(*key, usual);
                    }
                    None => {
                        keys.remove(key);
                    }
                }
                if keys.is_empty() && table != "root" {
                    self.tables.remove(table);
                }
            }
            _ => {}
        }
    }

    fn store(&mut self, home: Target, scope: u8, global: bool, name: &str, value: Option<&str>) {
        let _ = self.try_store(home, scope, global, name, value);
    }

    /// Set an option in one place, or take it away, as `set-option` does it.
    fn try_store(
        &mut self,
        home: Target,
        scope: u8,
        global: bool,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let mut words = vec!["set-option".to_owned()];
        if scope != SESSION {
            words.push(
                match scope {
                    SERVER => "-s",
                    WINDOW => "-w",
                    _ => "-p",
                }
                .to_owned(),
            );
        }
        if global {
            words.push("-g".to_owned());
        } else if let Some(pane) = home.pane {
            let session = home
                .session
                .and_then(|id| self.sessions.get(&id))
                .map(|session| format!("${}:", session.id))
                .unwrap_or_default();
            words.extend([
                "-t".to_owned(),
                match (scope, home.index) {
                    (SESSION, _) | (_, None) => session,
                    (_, Some(index)) => format!("{session}{index}.%{pane}"),
                },
            ]);
        }
        if value.is_none() {
            words.push("-u".to_owned());
        }
        words.extend(["--".to_owned(), name.replace('#', "##")]);
        words.extend(value.map(str::to_owned));
        let command = Command::new(words.into_iter().map(Arg::Text).collect(), None)?;
        self.set_option(
            &command,
            &State {
                current: home,
                ..State::default()
            },
        )
    }

    fn chooser(&self, id: u32) -> Option<&Choose> {
        match self.panes.get(&id)?.mode()? {
            crate::mode::Mode::Choose(choose) => Some(choose),
            _ => None,
        }
    }

    pub fn customize(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(pane) = target.pane else {
            return Ok(());
        };
        self.choose(
            pane,
            super::Wish {
                what: super::What::Custom,
                format: command.value('F').unwrap_or(FORMAT).to_owned(),
                filter: command.value('f').unwrap_or_default().to_owned(),
                keys: None,
                sort: None,
                reversed: false,
                preview: !command.has('N'),
                all_grouped: false,
                closed: (true, true),
                template: crate::prompt::For::Template(Default::default(), None, state.clone()),
                state: state.at(target),
                zooms: command.has('Z'),
            },
        )
    }
}

/// A text in lines, broken at spaces, and in a word only when that is longer than a line.
fn flow(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut room = width;
    for (at, word) in text.split(' ').enumerate() {
        let wide = text::width(word);
        let gap = usize::from(at > 0);
        if at > 0 && wide + gap > room {
            out.push(String::new());
            room = width;
        } else if at > 0 {
            if let Some(line) = out.last_mut() {
                line.push(' ');
            }
            room -= gap;
        }
        for c in word.chars() {
            let mut shown = String::new();
            if c.is_control() {
                text::escape_control(c, &mut shown);
            } else {
                shown.push(c);
            }
            let wide = text::width(&shown);
            if wide > room {
                out.push(String::new());
                room = width.max(wide);
            }
            if let Some(line) = out.last_mut() {
                line.push_str(&shown);
            }
            room -= wide;
        }
    }
    out
}

fn glyphs(text: &str, look: Look) -> Vec<Glyph> {
    let mut out = Vec::new();
    for c in text.chars() {
        cell::push(&mut out, c, look);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_option_has_words_of_its_own() {
        let other = super::about("@mine");
        for spec in crate::options::TABLE {
            assert_ne!(super::about(spec.name), other, "{}", spec.name);
        }
    }

    #[test]
    fn a_long_word_begins_a_line_and_is_broken_there() {
        assert_eq!(
            super::flow("value: abcdefghijkl m", 8),
            ["value:", "abcdefgh", "ijkl m"]
        );
        assert_eq!(super::flow("one two three", 8), ["one two", "three"]);
    }
}
