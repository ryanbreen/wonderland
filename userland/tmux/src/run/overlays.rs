//! Questions, menus, popups, the numbers of the panes, and lists to choose from.
use crate::{
    cell::Look,
    choose::{self, What, Wish},
    command::{Arg, Command, List},
    format::{unquoted, Context},
    keys::Key,
    menu::{Does, Frame, Item, Menu, Overlay},
    model::{Place, Server, Target},
    options::BOXES,
    panes::Start,
    prompt::{Flags, For, Kind, Prompt, KINDS},
    queue::{Flow, Outcome, State},
    text,
};
use std::rc::Rc;

/// The name of the first command in a text.
fn first_word(text: &str) -> &str {
    text.trim_start_matches([' ', '{'])
        .split(' ')
        .next()
        .unwrap_or_default()
}

impl Server {
    /// The answer that a command waits for, unless it goes on behind it.
    fn token_for(&mut self, command: &Command, state: &State) -> Option<u64> {
        (!command.has('b')).then(|| self.hold(state.queue))
    }

    pub fn command_prompt(&mut self, command: &Command, state: &State) -> Outcome {
        let id = self.target_client(command.value('t'), state)?;
        // Who has no screen for it is not asked.
        if self
            .clients
            .get(&id)
            .is_some_and(|client| client.prompt.is_some() || client.control.is_some())
        {
            return Ok(Flow::Next);
        }
        let kind = match command.value('T') {
            Some(name) => {
                KINDS
                    .iter()
                    .find(|(known, _)| *known == name)
                    .ok_or_else(|| format!("unknown type: {name}"))?
                    .1
            }
            None => Kind::Command,
        };
        let target = self.target_of_client(id, state);
        let state = state.at(target);
        let template = command.args.first().cloned();
        let template = match template {
            Some(Arg::Text(text)) if command.has('F') => {
                Some(Arg::Text(self.told_as_commands(&state, target, &text)))
            }
            other => other,
        };
        let asks: Vec<String> = match (command.value('p'), &template) {
            (Some(all), _) => all.split(',').map(|ask| format!("{ask} ")).collect(),
            (None, Some(template)) => vec![format!(
                "({}) ",
                text::with_values(first_word(&template.text()))
            )],
            (None, None) => vec![":".to_owned()],
        };
        let firsts: Vec<&str> = command
            .value('I')
            .map(|all| all.split(',').collect())
            .unwrap_or_default();
        let asks = asks
            .into_iter()
            .enumerate()
            .map(|(at, ask)| {
                (
                    self.told_for(&state, target, &ask),
                    firsts
                        .get(at)
                        .map(|first| self.told_as_commands(&state, target, first))
                        .unwrap_or_default(),
                )
            })
            .collect();
        let flags = Flags {
            one: command.has('1'),
            key: command.has('k'),
            number: command.has('N'),
            each: command.has('i'),
        };
        let token = if flags.each {
            None
        } else {
            self.token_for(command, &state)
        };
        let purpose = match template {
            Some(Arg::List(list)) => For::Template(list, None, state),
            Some(Arg::Text(text)) => For::Template(Rc::default(), Some(text), state),
            None => For::Template(Rc::default(), Some("%1".to_owned()), state),
        };
        self.ask(id, Prompt::new(kind, flags, purpose, token, asks));
        if flags.each {
            self.answer_part(id, '=');
        }
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    /// The place that a client shows, unless the command came from its own keys.
    fn target_of_client(&self, id: u32, state: &State) -> Target {
        if state.queue == id {
            state.current
        } else {
            self.current_of(id)
        }
    }

    pub fn confirm_before(&mut self, command: &Command, state: &State) -> Outcome {
        let id = self.target_client(command.value('t'), state)?;
        if self
            .clients
            .get(&id)
            .is_some_and(|client| client.control.is_some())
        {
            return Ok(Flow::Next);
        }
        let target = self.target_of_client(id, state);
        let list = self.list_of(&command.args[0], &command.place)?;
        let key = match command.value('c') {
            None => 'y',
            Some(key) => {
                let mut letters = key.chars();
                match (letters.next(), letters.next()) {
                    (Some(c), None) if c.is_ascii_graphic() => c,
                    _ => return Err("invalid confirm key".to_owned()),
                }
            }
        };
        let ask = match command.value('p') {
            Some(ask) => format!("{} ", self.told_for(state, target, ask)),
            None => format!(
                "Confirm '{}'? ({key}/n) ",
                list.0
                    .iter()
                    .flatten()
                    .next()
                    .map_or("", |command| command.name())
            ),
        };
        let state = state.at(target);
        let token = self.token_for(command, &state);
        self.ask(
            id,
            Prompt::new(
                Kind::Command,
                Flags {
                    one: true,
                    ..Flags::default()
                },
                For::Confirm(list, key, command.has('y'), state),
                token,
                vec![(ask, String::new())],
            ),
        );
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    /// The looks of a box: the options, and what the command says instead.
    fn box_look(
        &self,
        command: &Command,
        context: &Context,
        flag: char,
        option: &str,
    ) -> Result<Look, String> {
        let base = self.look(context, option);
        let Some(style) = command.value(flag) else {
            return Ok(base);
        };
        let mut own = crate::cell::Style::of(base);
        own.apply(&self.expand(context, style), &base)
            .ok_or_else(|| format!("invalid style: {style}"))?;
        Ok(own.look)
    }

    fn box_lines(&self, command: &Command, target: Target, option: &str) -> Result<String, String> {
        match command.value('b') {
            Some(lines) if BOXES.contains(&lines) => Ok(lines.to_owned()),
            Some(lines) => Err(format!("{}: unknown value: {lines}", option)),
            None => Ok(self.text(target.into(), option).to_owned()),
        }
    }

    /// The commands of an item with the formats in them that they themselves would take as text.
    fn filled(&self, context: &Context, list: &List) -> List {
        let commands = Context {
            commands: true,
            ..context.clone()
        };
        let mut list = list.clone();
        for command in list.0.iter_mut().flatten() {
            let command = Rc::make_mut(command);
            let (types, runs) = (
                matches!(command.name(), "send-keys" | "set-buffer"),
                command.name() == "if-shell",
            );
            for (at, arg) in command.args.iter_mut().enumerate() {
                match arg {
                    Arg::Text(text) if types => {
                        let value = self.expand(context, text);
                        *text = if text.contains("#{q") {
                            unquoted(&value)
                        } else {
                            value
                        };
                    }
                    // The condition is expanded when it is asked.
                    Arg::Text(text) if runs && at > 0 => *text = self.expand(&commands, text),
                    Arg::List(inside) if runs => *inside = Rc::new(self.filled(context, inside)),
                    _ => {}
                }
            }
        }
        list
    }

    pub fn display_menu(&mut self, command: &Command, state: &State) -> Outcome {
        let id = self.target_client(command.value('c'), state)?;
        let target = match command.value('t') {
            Some(name) => self.target_pane(Some(name), state)?,
            None => self.target_of_client(id, state),
        };
        if self
            .clients
            .get(&id)
            .is_none_or(|client| client.overlay.is_some() || client.control.is_some())
        {
            return Ok(Flow::Next);
        }
        let mut context = self.context(state, target);
        context.client = Some(id);
        let commands = Context {
            commands: true,
            ..context.clone()
        };
        let mut items: Vec<Option<Item>> = Vec::new();
        let mut words = command.args.iter();
        while let Some(name) = words.next() {
            let name = text::with_values(&name.text());
            if name.is_empty() {
                items.push(None);
                continue;
            }
            let (Some(key), Some(does)) = (words.next(), words.next()) else {
                return Err("not enough arguments".to_owned());
            };
            let name = self.expand(&context, &name);
            // What a format leaves empty is no item at all.
            if name.is_empty() {
                continue;
            }
            let off = name.starts_with('-');
            items.push(Some(Item {
                name: if off { name[1..].to_owned() } else { name },
                key: Key::parse(&text::with_values(&key.text())),
                does: Does::Run(match does {
                    Arg::Text(text) => Arg::Text(self.expand(&commands, text)),
                    Arg::List(list) => Arg::List(Rc::new(self.filled(&context, list))),
                }),
                off,
            }));
        }
        // No line begins or ends a menu, or comes after another one.
        items = items.into_iter().fold(Vec::new(), |mut all, item| {
            if item.is_some() || matches!(all.last(), Some(Some(_))) {
                all.push(item);
            }
            all
        });
        if matches!(items.last(), Some(None)) {
            items.pop();
        }
        if items.is_empty() {
            return Ok(Flow::Next);
        }
        let title = command
            .value('T')
            .map(|title| self.expand(&context, title))
            .unwrap_or_default();
        let (w, h) = Menu::size(&items, &title);
        let look = self.box_look(command, &context, 's', "menu-style")?;
        let border = self.box_look(command, &context, 'S', "menu-border-style")?;
        let selected = self.box_look(command, &context, 'H', "menu-selected-style")?;
        let lines = self.box_lines(command, target, "menu-border-lines")?;
        let first = command
            .value('C')
            .map(|text| {
                if text == "-" {
                    Ok(None)
                } else {
                    super::number(text, 0, i64::from(u32::MAX), "starting choice").map(Some)
                }
            })
            .transpose()?
            .flatten();
        let Some(client) = self.clients.get(&id) else {
            return Ok(Flow::Next);
        };
        if w > client.width || h > client.height {
            return Ok(Flow::Next);
        }
        let (x, y) = self.box_place(id, command, state, target, (w, h));
        let takes_mouse = state.mouse.is_some() || command.has('M');
        let count = items.len();
        let choice = match first {
            _ if takes_mouse => None,
            Some(first) => (0..count)
                .map(|by| (first as usize).min(count - 1).wrapping_add(by) % count)
                .find(|&at| items[at].as_ref().is_some_and(|item| !item.off)),
            None if command.value('C') == Some("-") => None,
            None => items
                .iter()
                .position(|item| item.as_ref().is_some_and(|item| !item.off)),
        };
        let state = state.at(target);
        let token = self.token_for(command, &state);
        let menu = Menu {
            frame: Frame {
                x,
                y,
                w,
                h,
                title,
                lines,
                look,
                border,
            },
            items,
            choice,
            selected,
            takes_mouse,
            stays: command.has('O'),
            state,
            token,
        };
        self.show_overlay(id, Overlay::Menu(menu));
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    pub fn display_popup(&mut self, command: &Command, state: &State) -> Outcome {
        let id = self.target_client(command.value('c'), state)?;
        if command.has('C') {
            if matches!(
                self.clients
                    .get(&id)
                    .and_then(|client| client.overlay.as_ref()),
                Some(Overlay::Popup(_))
            ) {
                self.close_overlay(id);
            }
            return Ok(Flow::Next);
        }
        let target = match command.value('t') {
            Some(name) => self.target_pane(Some(name), state)?,
            None => self.target_of_client(id, state),
        };
        let Some(client) = self
            .clients
            .get(&id)
            .filter(|client| client.overlay.is_none() && client.control.is_none())
        else {
            return Ok(Flow::Next);
        };
        let (all_w, all_h) = (client.width, client.height);
        let mut context = self.context(state, target);
        context.client = Some(id);
        let wanted = |flag: char, whole: usize, what: &str| match command.value(flag) {
            Some(text) => super::size(text, whole, 1, what).and_then(|size| {
                if size > whole {
                    Err(format!("{what} too large"))
                } else {
                    Ok(size)
                }
            }),
            None => Ok(whole / 2),
        };
        let h = wanted('h', all_h, "height")?;
        let w = wanted('w', all_w, "width")?;
        let look = self.box_look(command, &context, 's', "popup-style")?;
        let border = self.box_look(command, &context, 'S', "popup-border-style")?;
        let lines = if command.has('B') {
            "none".to_owned()
        } else {
            self.box_lines(command, target, "popup-border-lines")?
        };
        let title = command
            .value('T')
            .map(|title| self.expand(&context, title))
            .unwrap_or_default();
        let (x, y) = self.box_place(id, command, state, target, (w, h));
        let session = target.session.ok_or("no current session")?;
        let own = self.folder_of(state).or_else(|| {
            self.sessions
                .get(&session)
                .map(|session| session.path.clone())
        });
        let path = command
            .value('d')
            .map(|path| self.expand(&context, path))
            .or(own);
        let start = Start {
            command: command.rest(0),
            path,
            environment: super::variables(command),
        };
        let token = self.token_for(command, state);
        self.show_popup(
            id,
            Frame {
                x,
                y,
                w,
                h,
                title,
                lines,
                look,
                border,
            },
            &start,
            session,
            command.count('E'),
            token,
        )?;
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    pub fn display_panes(&mut self, command: &Command, state: &State) -> Outcome {
        let id = self.target_client(command.value('t'), state)?;
        if self
            .clients
            .get(&id)
            .is_none_or(|client| client.overlay.is_some() || client.control.is_some())
        {
            return Ok(Flow::Next);
        }
        let session = self.clients.get(&id).and_then(|client| client.session);
        let time = match command.value('d') {
            Some(text) => super::number(text, 0, i64::from(u32::MAX), "delay")?,
            None => self.number(
                Place {
                    session,
                    ..Place::default()
                },
                "display-panes-time",
            ),
        };
        let template = command
            .args
            .first()
            .map_or_else(|| "select-pane -t \"%%%\"".to_owned(), Arg::text);
        let token = self.token_for(command, state);
        self.show_numbers(
            id,
            template,
            state.at(self.target_of_client(id, state)),
            token,
            time as u64,
            command.has('N'),
        );
        Ok(token.map_or(Flow::Next, Flow::Wait))
    }

    pub fn choose_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(pane) = target.pane else {
            return Ok(());
        };
        let (what, format, usual) = match command.name() {
            "choose-buffer" => (
                What::Buffers,
                choose::BUFFER_FORMAT,
                "paste-buffer -p -b \"%%\"",
            ),
            "choose-client" => (
                What::Clients,
                choose::CLIENT_FORMAT,
                "detach-client -t \"%%\"",
            ),
            _ => (What::Tree, choose::TREE_FORMAT, "switch-client -Zt \"%%\""),
        };
        if what == What::Buffers && self.buffers.is_empty() {
            return Ok(());
        }
        let state = state.at(target);
        let template = match command.args.first() {
            Some(Arg::List(list)) => For::Template(list.clone(), None, state.clone()),
            Some(Arg::Text(text)) => {
                For::Template(Rc::default(), Some(text.clone()), state.clone())
            }
            None => For::Template(Rc::default(), Some(usual.to_owned()), state.clone()),
        };
        let sort = command.value('O').map(str::to_owned);
        if let Some(sort) = sort.as_deref().filter(|sort| !what.sorts().contains(sort)) {
            return Err(format!("invalid sort order: {sort}"));
        }
        self.choose(
            pane,
            Wish {
                what,
                format: command.value('F').unwrap_or(format).to_owned(),
                filter: command.value('f').unwrap_or_default().to_owned(),
                keys: command.value('K').map(str::to_owned),
                sort,
                reversed: command.has('r'),
                preview: !command.has('N'),
                all_grouped: command.has('G'),
                closed: (command.has('s'), command.has('w')),
                template,
                state,
                zooms: command.has('Z'),
            },
        )
    }

    /// Show the windows that a filter leaves, for `find-window`.
    pub fn open_tree(
        &mut self,
        pane: u32,
        filter: String,
        zooms: bool,
        state: &State,
    ) -> Result<(), String> {
        self.choose(
            pane,
            Wish {
                what: What::Tree,
                format: choose::TREE_FORMAT.to_owned(),
                filter,
                keys: None,
                sort: None,
                reversed: false,
                preview: true,
                all_grouped: false,
                closed: (false, false),
                template: For::Template(
                    Rc::default(),
                    Some("switch-client -Zt \"%%\"".to_owned()),
                    state.clone(),
                ),
                state: state.clone(),
                zooms,
            },
        )
    }
}
