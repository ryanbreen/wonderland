//! Questions in the status line: the command prompt, and those that need one key.
use crate::{
    cell::{self, Glyph, Look},
    command::{Arg, List},
    format::Context,
    keys::{Base, Key, CTRL, META},
    menu::{Does, Frame, Item, Menu, Overlay},
    model::{Place, Server},
    options,
    queue::State,
    status, text,
};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    Search,
    Target,
    WindowTarget,
}

pub const KINDS: [(&str, Kind); 4] = [
    ("command", Kind::Command),
    ("search", Kind::Search),
    ("target", Kind::Target),
    ("window-target", Kind::WindowTarget),
];

impl Kind {
    pub fn name(self) -> &'static str {
        KINDS
            .iter()
            .find(|(_, kind)| *kind == self)
            .map_or("", |(name, _)| name)
    }
}

/// What the answers are for.
#[derive(Clone)]
pub enum For {
    /// A command with places for the answers.
    Template(Rc<List>, Option<String>, State),
    /// A command that runs if the answer is this key.
    Confirm(Rc<List>, char, bool, State),
    /// Something about what a pane lets choose.
    Choose(u32, crate::choose::Ask),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flags {
    /// One character, or the name of one key.
    pub one: bool,
    pub key: bool,
    pub number: bool,
    pub each: bool,
}

pub struct Prompt {
    pub kind: Kind,
    pub flags: Flags,
    pub purpose: For,
    pub token: Option<u64>,
    /// What is asked, and what is typed at first, which can have values in it.
    asks: Vec<(String, String)>,
    answers: Vec<String>,
    text: Vec<char>,
    at: usize,
    /// In vi, whether keys are commands now.
    commands: bool,
    history: Option<usize>,
    /// What C-w took.
    taken: String,
}

impl Prompt {
    pub fn new(
        kind: Kind,
        flags: Flags,
        purpose: For,
        token: Option<u64>,
        asks: Vec<(String, String)>,
    ) -> Self {
        // One that tells each key begins empty, and has the first text for the key that searches again.
        let text: Vec<char> = asks
            .first()
            .filter(|_| !flags.each)
            .map(|(_, first)| text::with_values(first).chars().collect())
            .unwrap_or_default();
        Self {
            kind,
            flags,
            purpose,
            token,
            asks,
            answers: Vec::new(),
            at: text.len(),
            text,
            commands: false,
            history: None,
            taken: String::new(),
        }
    }

    fn ask(&self) -> &str {
        self.asks.get(self.answers.len()).map_or("", |(ask, _)| ask)
    }
    fn typed(&self) -> String {
        self.text.iter().collect()
    }

    /// An answer in which the values of the first text still are values.
    fn answer(&self, typed: &str) -> String {
        self.asks.get(self.answers.len()).map_or_else(
            || typed.to_owned(),
            |(_, first)| text::typed_over(first, typed),
        )
    }

    fn set(&mut self, text: &str) {
        self.text = text.chars().collect();
        self.at = self.text.len();
    }

    fn insert(&mut self, text: &str) {
        for c in text.chars() {
            self.text.insert(self.at, c);
            self.at += 1;
        }
    }

    /// The row of the prompt.
    pub fn draw(&self, server: &Server, context: &Context, width: usize) -> Vec<Glyph> {
        let base = server.look(
            context,
            if self.commands {
                "message-command-style"
            } else {
                "message-style"
            },
        );
        let ask = status::lay_out(self.ask(), &base, width);
        let start = ask.used.last().map_or(0, |&(_, to)| to).min(width);
        let mut line = ask.glyphs;
        line[start..].fill(Glyph::space(base));
        let room = width - start;
        if room == 0 {
            return line;
        }
        let mut glyphs = Vec::new();
        let mut cursor = None;
        for (at, &c) in self.text.iter().enumerate() {
            if at == self.at {
                cursor = Some(glyphs.len());
            }
            if c.is_control() {
                for c in control(c) {
                    cell::push(&mut glyphs, c, base);
                }
            } else {
                cell::push(&mut glyphs, c, base);
            }
        }
        let cursor = cursor.unwrap_or(glyphs.len());
        glyphs.push(Glyph::space(base));
        let skip = (cursor + 1).saturating_sub(room);
        let shown = &mut glyphs[skip..];
        if let Some(under) = shown.get_mut(cursor - skip) {
            under.look = Look {
                attrs: under.look.attrs ^ cell::REVERSE,
                ..under.look
            };
        }
        let count = shown.len().min(room);
        line[start..start + count].copy_from_slice(&shown[..count]);
        line
    }

    fn word_start(&self, separators: &str) -> usize {
        let part = |c: char| c == ' ' || separators.contains(c);
        let mut at = self.at;
        while at > 0 && self.text[at - 1] == ' ' {
            at -= 1;
        }
        if at > 0 {
            let kind = part(self.text[at - 1]);
            while at > 0 && self.text[at - 1] != ' ' && part(self.text[at - 1]) == kind {
                at -= 1;
            }
        }
        at
    }

    fn word_end(&self, separators: &str) -> usize {
        let part = |c: char| c == ' ' || separators.contains(c);
        let mut at = self.at;
        while at < self.text.len() && self.text[at] == ' ' {
            at += 1;
        }
        if at < self.text.len() {
            let kind = part(self.text[at]);
            while at < self.text.len() && self.text[at] != ' ' && part(self.text[at]) == kind {
                at += 1;
            }
        }
        at
    }
}

fn control(c: char) -> [char; 2] {
    [
        '^',
        char::from_u32(u32::from(c) ^ 0x40)
            .filter(|c| c.is_ascii())
            .unwrap_or('?'),
    ]
}

/// What a key does to the text.
enum Then {
    /// The text is another one.
    Changed,
    Moved,
    Done(String),
    Cancel,
    Complete,
    Again(char),
}

impl Server {
    pub fn ask(&mut self, id: u32, prompt: Prompt) {
        self.close_prompt(id);
        let each = prompt.flags.each;
        if let Some(client) = self.clients.get_mut(&id) {
            client.prompt = Some(prompt);
            client.message = None;
            client.dirty = true;
        }
        if each {
            self.answer_part(id, '=');
        }
    }

    pub fn close_prompt(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(prompt) = client.prompt.take() else {
            return;
        };
        client.dirty = true;
        if let Some(token) = prompt.token {
            self.resume(token);
        }
    }

    pub fn prompt_key(&mut self, id: u32, key: Key) {
        let place = Place {
            session: self.clients.get(&id).and_then(|client| client.session),
            ..Place::default()
        };
        let vi = self.text(place, "status-keys") == "vi";
        let separators = self.text(place, "word-separators").to_owned();
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.dirty = true;
        let Some(prompt) = &mut client.prompt else {
            return;
        };
        if prompt.flags.key {
            let answer = key.to_string();
            return self.answer_prompt(id, answer);
        }
        if prompt.flags.number {
            if let Some(digit) = key.text().filter(char::is_ascii_digit) {
                return prompt.insert(&digit.to_string());
            }
            // Another key ends the number, and does what it always does.
            let answer = prompt.typed();
            self.answer_prompt(id, answer);
            self.run_queues();
            return self.key(id, key, None);
        }
        if let For::Confirm(..) = prompt.purpose {
            // A letter or an end is an answer, and every other key is none.
            let answer = match key {
                Key {
                    mods: CTRL,
                    base: Base::Char('c' | 'g'),
                } => "\x1b".to_owned(),
                Key {
                    mods: 0,
                    base: Base::Char(c),
                } if !matches!(c, '\t' | '\x7f') => c.to_string(),
                _ => return,
            };
            return self.answer_prompt(id, answer);
        }
        if prompt.flags.one {
            if let Some(c) = key
                .text()
                .or((key.base == Base::Char('\t')).then_some('\t'))
            {
                return self.answer_prompt(id, c.to_string());
            }
            if key.base == Base::Char('\r') {
                return self.answer_prompt(id, String::new());
            }
            if matches!(
                key,
                Key {
                    mods: 0,
                    base: Base::Char('\x1b')
                } | Key {
                    mods: CTRL,
                    base: Base::Char('c' | 'g')
                }
            ) {
                return self.close_prompt(id);
            }
            return;
        }
        let then = prompt.press(key, vi, &separators);
        match then {
            None => {}
            Some(Then::Moved) => {}
            Some(Then::Changed) => {
                if prompt.flags.each {
                    self.answer_part(id, '=');
                }
            }
            Some(Then::Again(sign)) => {
                let begins = prompt.text.is_empty();
                if begins {
                    if let Some((_, last)) = prompt.asks.first().cloned() {
                        prompt.set(&text::with_values(&last));
                    }
                }
                self.answer_part(id, if begins { '=' } else { sign });
            }
            Some(Then::Cancel) => {
                if prompt.flags.each {
                    prompt.set("");
                }
                self.close_prompt(id);
            }
            Some(Then::Complete) => self.complete(id),
            Some(Then::Done(text)) => {
                let kind = prompt.kind;
                if !text.is_empty() {
                    self.remember(kind, &text);
                }
                self.answer_prompt(id, text);
            }
        }
        self.prompt_special(id, key, vi);
    }

    /// The keys that need more than the prompt itself: the history and the buffers.
    fn prompt_special(&mut self, id: u32, key: Key, vi: bool) {
        let Some(prompt) = self
            .clients
            .get(&id)
            .and_then(|client| client.prompt.as_ref())
        else {
            return;
        };
        let commands = prompt.commands;
        let (kind, now) = (prompt.kind, prompt.history);
        let up = matches!(
            key,
            Key {
                mods: 0,
                base: Base::Up
            }
        ) || key == Key::ctrl('p')
            || commands && key == Key::char('k');
        let down = matches!(
            key,
            Key {
                mods: 0,
                base: Base::Down
            }
        ) || key == Key::ctrl('n')
            || commands && key == Key::char('j');
        let mut fresh = None;
        if (up || down) && !prompt.flags.each {
            let known = self.history.get(kind.name()).map_or(&[][..], |all| all);
            let at = now.unwrap_or(known.len());
            let next = if up {
                at.checked_sub(1)
            } else {
                Some((at + 1).min(known.len()))
            };
            let Some(next) = next else { return };
            fresh = Some((known.get(next).cloned().unwrap_or_default(), Some(next)));
        }
        let pastes = key == Key::ctrl('y') || vi && commands && key == Key::char('p');
        let mut insert = None;
        if pastes {
            let taken = prompt.taken.clone();
            insert = Some(if taken.is_empty() {
                let buffer = self
                    .top_buffer()
                    .map(|buffer| text::from_bytes(&buffer.data))
                    .unwrap_or_default();
                buffer.chars().take_while(|c| !c.is_control()).collect()
            } else {
                taken
            });
        }
        let Some(prompt) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.prompt.as_mut())
        else {
            return;
        };
        if let Some((text, at)) = fresh {
            prompt.set(&text);
            prompt.history = at;
        }
        if let Some(text) = insert {
            prompt.insert(&text);
            if prompt.flags.each {
                self.answer_part(id, '=');
            }
        }
    }

    /// Tell what is typed so far, for a prompt that wants to know it at each key.
    pub fn answer_part(&mut self, id: u32, sign: char) {
        let Some(prompt) = self
            .clients
            .get(&id)
            .and_then(|client| client.prompt.as_ref())
        else {
            return;
        };
        let answer = format!("{sign}{}", prompt.answer(&prompt.typed()));
        let purpose = prompt.purpose.clone();
        self.give(id, purpose, vec![answer]);
        self.run_queues();
    }

    /// One answer is there. With the last one, the command runs.
    fn answer_prompt(&mut self, id: u32, text: String) {
        let Some(prompt) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.prompt.as_mut())
        else {
            return;
        };
        let answer = prompt.answer(&text);
        prompt.answers.push(answer);
        if prompt.answers.len() < prompt.asks.len() {
            let first = prompt.asks[prompt.answers.len()].1.clone();
            prompt.set(&text::with_values(&first));
            (prompt.history, prompt.commands) = (None, false);
            return;
        }
        let (purpose, answers, each) = (
            prompt.purpose.clone(),
            prompt.answers.clone(),
            prompt.flags.each,
        );
        self.close_prompt(id);
        if !each {
            self.give(id, purpose, answers);
        }
    }

    pub fn give(&mut self, id: u32, purpose: For, answers: Vec<String>) {
        match purpose {
            For::Template(list, text, state) => match text {
                Some(text) => self.run_template(&text, &answers, self.state_for(id, state)),
                None => {
                    let list = filled(&list, &answers);
                    self.insert(&list, self.state_for(id, state));
                }
            },
            For::Confirm(list, key, usual, state) => {
                let answer = answers.first().and_then(|answer| answer.chars().next());
                if answer == Some(key) || usual && answer == Some('\r') {
                    self.insert(&list, self.state_for(id, state));
                }
            }
            For::Choose(pane, ask) => self.choose_answered(
                id,
                pane,
                ask,
                answers.first().map(String::as_str).unwrap_or_default(),
            ),
        }
    }

    /// Put answers in a text, and run it.
    pub fn run_template(&mut self, template: &str, answers: &[String], state: State) {
        let mut first = true;
        let mut text = template.to_owned();
        for (number, answer) in answers.iter().enumerate() {
            text = replaced(&text, number, answer, &mut first, true);
        }
        match self.parse(&text) {
            Ok(list) => self.insert(&list, state),
            Err(message) => {
                let mut letters = message.chars();
                let big = letters
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>())
                    .unwrap_or_default();
                self.show_message(state.queue, &(big + letters.as_str()), None, false);
            }
        }
    }

    pub fn remember(&mut self, kind: Kind, text: &str) {
        let limit = self.number(Place::default(), "prompt-history-limit") as usize;
        let all = self.history.entry(kind.name()).or_default();
        if all.last().map(String::as_str) != Some(text) {
            all.push(text.to_owned());
        }
        if all.len() > limit {
            all.drain(..all.len() - limit);
        }
    }

    /// The file for the lines that were typed at prompts.
    fn history_file(&self) -> Option<std::path::PathBuf> {
        let name = self.text(Place::default(), "history-file");
        let path = match name.strip_prefix("~/") {
            Some(rest) => format!("{}/{rest}", self.environment.get("HOME")?),
            None => name.to_owned(),
        };
        path.starts_with('/')
            .then(|| bu_sys::os_string(crate::text::to_bytes(&path)).into())
    }

    /// Take the lines of `history-file`: each is the kind of its prompt, a colon, and what was typed.
    pub fn load_history(&mut self) {
        let Some(bytes) = self
            .history_file()
            .and_then(|path| bu_mux::files::read_now(&path).ok())
        else {
            return;
        };
        for line in crate::text::from_bytes(&bytes)
            .lines()
            .filter(|line| !line.is_empty())
        {
            let named = line.split_once(':').and_then(|(name, text)| {
                Some((KINDS.iter().find(|(known, _)| *known == name)?.1, text))
            });
            let (kind, text) = named.unwrap_or((Kind::Command, line));
            self.remember(kind, text);
        }
    }

    /// Write them back when the server ends. Only the user can read a new file, because what is typed can be a secret.
    pub fn save_history(&self) {
        use std::os::unix::fs::OpenOptionsExt;
        let Some(path) = self.history_file().filter(|_| self.read_history) else {
            return;
        };
        let mut out = String::new();
        for (name, lines) in &self.history {
            for line in lines {
                out += &format!("{name}:{line}\n");
            }
        }
        // Nobody waits for a reader of a pipe.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(path);
        if let Ok(mut file) = file {
            let _ = std::io::Write::write_all(&mut file, &crate::text::to_bytes(&out));
        }
    }

    /// Offer what a word can become.
    fn complete(&mut self, id: u32) {
        let session = self.clients.get(&id).and_then(|client| client.session);
        let Some(prompt) = self
            .clients
            .get(&id)
            .and_then(|client| client.prompt.as_ref())
        else {
            return;
        };
        // The word is the whole one that the cursor is in.
        let end = prompt.text[prompt.at..]
            .iter()
            .position(|&c| c == ' ')
            .map_or(prompt.text.len(), |at| prompt.at + at);
        let before: String = prompt.text[..end].iter().collect();
        let (start, word) = before
            .rfind(' ')
            .map_or((0, &before[..]), |at| (at + 1, &before[at + 1..]));
        let first = start == 0;
        let kind = prompt.kind;
        let mut all: Vec<String> = Vec::new();
        // What a menu shows for a word, when it is not the word.
        let mut shown: HashMap<String, String> = HashMap::new();
        let mut lead = "";
        let mut targets = |server: &Self, word: &str, windows_only: bool| -> Vec<String> {
            let mut out = Vec::new();
            if windows_only || word.contains(':') {
                let (own, _) = word.split_once(':').unwrap_or(("", word));
                let own = if own.is_empty() {
                    session
                } else {
                    server.find_session(own, true)
                };
                if let Some(session) = own.and_then(|id| server.sessions.get(&id)) {
                    for (index, link) in &session.windows {
                        let value = if windows_only {
                            index.to_string()
                        } else {
                            format!("{}:{index}", session.name)
                        };
                        shown.insert(
                            value.clone(),
                            format!(
                                "{value} ({})",
                                server
                                    .windows
                                    .get(&link.window)
                                    .map_or("", |window| &window.name)
                            ),
                        );
                        out.push(value);
                    }
                }
            } else {
                out.extend(
                    server
                        .sessions
                        .values()
                        .map(|session| format!("{}:", session.name)),
                );
            }
            out
        };
        match kind {
            Kind::Search => return,
            Kind::Target => all.extend(targets(self, word, false)),
            Kind::WindowTarget => all.extend(targets(self, word, true)),
            Kind::Command => {
                if let Some(name) = word.strip_prefix("-t").or_else(|| word.strip_prefix("-s")) {
                    lead = &word[..2];
                    all.extend(targets(self, name, false));
                } else if first || !word.starts_with('-') {
                    for spec in crate::command::SPECS {
                        all.extend(
                            [spec.name, spec.alias]
                                .iter()
                                .filter(|name| !name.is_empty())
                                .map(|&name| name.to_owned()),
                        );
                    }
                    all.extend(
                        self.array(Place::default(), "command-alias")
                            .iter()
                            .filter_map(|(_, alias)| alias.split_once('='))
                            .map(|(name, _)| name.to_owned()),
                    );
                }
                if lead.is_empty() && !first && !word.starts_with('-') {
                    all.extend(options::all_hooks().map(str::to_owned));
                    all.extend(options::TABLE.iter().map(|spec| spec.name.to_owned()));
                    all.extend(crate::layout::PRESETS.iter().map(|&name| name.to_owned()));
                }
            }
        }
        // `-t:` is about the windows of the session of the client.
        let own = word[lead.len()..]
            .strip_prefix(':')
            .and_then(|rest| Some(format!("{}:{rest}", self.sessions.get(&session?)?.name)));
        let begun = own.as_deref().unwrap_or(&word[lead.len()..]);
        all.retain(|name| name.starts_with(begun));
        all.sort();
        all.dedup();
        if word.is_empty() && kind == Kind::Command {
            return;
        }
        let common = common(&all);
        match &all[..] {
            [] => {}
            [one] => {
                let one = if one.ends_with(':') {
                    format!("{lead}{one}")
                } else if shown.contains_key(one) {
                    format!("{lead}{one}")
                } else {
                    format!("{lead}{one} ")
                };
                self.prompt_completed(id, &one);
            }
            _ if common.len() > begun.len() => {
                self.prompt_completed(id, &format!("{lead}{common}"))
            }
            _ => {
                // As many as there is room for above the prompt.
                let rows = self.clients.get(&id).map_or(0, |client| {
                    client
                        .height
                        .saturating_sub(self.status_rows_of(client).max(1) + 2)
                });
                let names = &all[all.len().saturating_sub(rows.min(10))..];
                let items: Vec<Option<Item>> = names
                    .iter()
                    .enumerate()
                    .map(|(at, name)| {
                        let label = shown.get(name).unwrap_or(name).clone();
                        Some(Item {
                            name: label,
                            key: Some(Key::char(char::from(b'0' + at as u8))),
                            does: Does::Complete(format!("{lead}{name}")),
                            off: false,
                        })
                    })
                    .collect();
                self.offer(id, items, start + lead.len());
            }
        }
    }

    fn offer(&mut self, id: u32, items: Vec<Option<Item>>, start: usize) {
        let target = self.current_of(id);
        let context = Context {
            client: Some(id),
            ..Context::of(target)
        };
        let (w, h) = Menu::size(&items, "");
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let Some(prompt) = &client.prompt else { return };
        let column = status::pieces(prompt.ask())
            .iter()
            .filter_map(|piece| piece.ok())
            .count()
            + start;
        let rows = self.status_rows_of(client).max(1);
        let top = self.text(target.into(), "status-position") == "top";
        let x = column.saturating_sub(2).min(client.width.saturating_sub(w));
        let y = if top {
            rows
        } else {
            client.height.saturating_sub(rows + h)
        };
        if w > client.width || h + rows > client.height {
            return;
        }
        let menu = Menu {
            frame: Frame {
                x,
                y,
                w,
                h,
                title: String::new(),
                lines: self.text(target.into(), "menu-border-lines").to_owned(),
                look: self.look(&context, "menu-style"),
                border: self.look(&context, "menu-border-style"),
            },
            items,
            choice: Some(0),
            selected: self.look(&context, "menu-selected-style"),
            takes_mouse: false,
            stays: false,
            state: State::default(),
            token: None,
        };
        self.show_overlay(id, Overlay::Menu(menu));
    }

    /// Put a whole word in the place of the one that was begun.
    pub fn prompt_completed(&mut self, id: u32, word: &str) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.dirty = true;
        let Some(prompt) = &mut client.prompt else {
            return;
        };
        let start = prompt.text[..prompt.at]
            .iter()
            .rposition(|&c| c == ' ')
            .map_or(0, |at| at + 1);
        let end = prompt.text[prompt.at..]
            .iter()
            .position(|&c| c == ' ')
            .map_or(prompt.text.len(), |at| prompt.at + at);
        prompt.text.drain(start..end);
        prompt.at = start;
        prompt.insert(word);
    }
}

/// What all names begin with. One that is the beginning of another, as an alias can be, does not count.
fn common(all: &[String]) -> String {
    let goes_on = |name: &String| {
        all.iter()
            .any(|other| other != name && other.starts_with(&name[..]))
    };
    let all: Vec<&String> = all.iter().filter(|name| !goes_on(name)).collect();
    let Some(first) = all.first() else {
        return String::new();
    };
    let len = first
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .take_while(|&end| all.iter().all(|name| name.starts_with(&first[..end])))
        .last();
    first[..len.unwrap_or(0)].to_owned()
}

/// Put one answer in a text: for the first `%%`, and for all `%1` and so on.
fn replaced(text: &str, number: usize, answer: &str, first: &mut bool, escapes: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    let own = char::from(b'1' + number.min(8) as u8);
    let escaped = |out: &mut String| {
        for c in answer.chars() {
            if escapes && "\"\\$;~".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
    };
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.chars().next() {
            Some(c) if c == own => {
                rest = &rest[1..];
                out.push_str(answer);
            }
            Some('%') if number == 0 && *first => {
                *first = false;
                rest = &rest[1..];
                if let Some(after) = rest.strip_prefix('%') {
                    rest = after;
                    escaped(&mut out);
                } else {
                    out.push_str(answer);
                }
            }
            _ => out.push('%'),
        }
    }
    out + rest
}

/// Put answers in the arguments of commands.
fn filled(list: &List, answers: &[String]) -> List {
    fn inside(list: &List, answers: &[String], first: &mut bool) -> List {
        List(
            list.0
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .map(|command| {
                            let mut fill = |arg: &Arg| match arg {
                                Arg::Text(text) => {
                                    let mut text = text.clone();
                                    for (number, answer) in answers.iter().enumerate() {
                                        text = replaced(&text, number, answer, first, false);
                                    }
                                    Arg::Text(text)
                                }
                                Arg::List(list) => Arg::List(Rc::new(inside(list, answers, first))),
                            };
                            let flags = command
                                .flags
                                .iter()
                                .map(|(&flag, all)| {
                                    (
                                        flag,
                                        all.iter()
                                            .map(|value| value.as_ref().map(&mut fill))
                                            .collect(),
                                    )
                                })
                                .collect();
                            let args = command.args.iter().map(&mut fill).collect();
                            let mut command = crate::command::Command {
                                spec: command.spec,
                                flags,
                                args,
                                place: command.place.clone(),
                            };
                            command.settle();
                            Rc::new(command)
                        })
                        .collect()
                })
                .collect(),
        )
    }
    inside(list, answers, &mut true)
}

impl Prompt {
    /// Where the next word starts, or, for `e`, has its last character.
    fn word_from(&self, c: char, separators: &str) -> usize {
        let whole = c.is_uppercase();
        let class = |at: usize| match self.text[at] {
            ' ' => 0,
            c if !whole && separators.contains(c) => 1,
            _ => 2,
        };
        let end = self.text.len();
        let mut at = self.at;
        if matches!(c, 'e' | 'E') {
            at = (at + 1).min(end);
            while at < end && class(at) == 0 {
                at += 1;
            }
            while at + 1 < end && class(at + 1) == class(at) {
                at += 1;
            }
        } else {
            let from = at;
            while at < end && class(at) == class(from) {
                at += 1;
            }
            while at < end && class(at) == 0 {
                at += 1;
            }
        }
        at
    }

    fn press(&mut self, key: Key, vi: bool, separators: &str) -> Option<Then> {
        let Key { mods, base } = key;
        if vi && self.commands {
            // Letters stand for the keys of the other table.
            let (key, stays) = match (mods, base) {
                (0, Base::Char(c)) => match c {
                    'a' | 'i' | 'A' | 'I' | 's' | 'S' | 'C' => {
                        self.commands = false;
                        match c {
                            'a' => self.at = (self.at + 1).min(self.text.len()),
                            'A' => self.at = self.text.len(),
                            'I' => self.at = 0,
                            'S' => {
                                self.text.clear();
                                self.at = 0;
                            }
                            's' => {
                                if self.at < self.text.len() {
                                    self.text.remove(self.at);
                                }
                            }
                            'C' => self.text.truncate(self.at),
                            _ => {}
                        }
                        return Some(Then::Changed);
                    }
                    '$' => (Key::new(Base::End), true),
                    '0' | '^' => (Key::new(Base::Home), true),
                    'D' => (Key::ctrl('k'), true),
                    'X' => (Key::ctrl('h'), true),
                    'x' => (Key::new(Base::Delete), true),
                    'h' => (Key::new(Base::Left), true),
                    'l' => (Key::new(Base::Right), true),
                    'b' => (
                        Key {
                            mods: META,
                            base: Base::Char('b'),
                        },
                        true,
                    ),
                    'B' => {
                        while self.at > 0 && self.text[self.at - 1] == ' ' {
                            self.at -= 1;
                        }
                        while self.at > 0 && self.text[self.at - 1] != ' ' {
                            self.at -= 1;
                        }
                        return Some(Then::Moved);
                    }
                    'w' | 'W' | 'e' | 'E' => {
                        self.at = self.word_from(c, separators);
                        return Some(Then::Moved);
                    }
                    'd' => (Key::ctrl('u'), true),
                    'q' => return Some(Then::Cancel),
                    '\x1b' => {
                        self.commands = false;
                        return Some(Then::Moved);
                    }
                    'j' | 'k' | 'p' => return Some(Then::Moved),
                    '\r' => (key, false),
                    _ => return None,
                },
                (0, Base::BSpace) => (Key::new(Base::Left), true),
                (0, Base::Left | Base::Right | Base::Up | Base::Down) | (CTRL, Base::Char('h')) => {
                    (key, true)
                }
                (CTRL, Base::Char('c')) => return Some(Then::Cancel),
                _ => return None,
            };
            self.commands = false;
            let then = self.press(key, false, separators);
            self.commands = stays;
            return then;
        }
        if vi && key == Key::char('\x1b') {
            self.commands = true;
            return Some(Then::Moved);
        }
        // With vi keys, those of emacs that only move or delete forward do nothing.
        if vi
            && matches!(
                (mods, base),
                (CTRL, Base::Char('b' | 'd' | 'f')) | (META, Base::Char('b' | 'f'))
            )
        {
            return None;
        }
        Some(match (mods, base) {
            (0, Base::Left) | (CTRL, Base::Char('b')) => {
                self.at = self.at.saturating_sub(1);
                Then::Moved
            }
            (0, Base::Right) | (CTRL, Base::Char('f')) => {
                self.at = (self.at + 1).min(self.text.len());
                Then::Moved
            }
            (0, Base::Home) | (CTRL, Base::Char('a')) => {
                self.at = 0;
                Then::Moved
            }
            (0, Base::End) | (CTRL, Base::Char('e')) => {
                self.at = self.text.len();
                Then::Moved
            }
            (0, Base::Char('\t')) => Then::Complete,
            (0, Base::BSpace) | (CTRL, Base::Char('h')) => {
                if self.at == 0 {
                    return None;
                }
                self.at -= 1;
                self.text.remove(self.at);
                Then::Changed
            }
            (0, Base::Delete) | (CTRL, Base::Char('d')) => {
                if self.at == self.text.len() {
                    return None;
                }
                self.text.remove(self.at);
                Then::Changed
            }
            (CTRL, Base::Char('u')) => {
                self.text.clear();
                self.at = 0;
                Then::Changed
            }
            (CTRL, Base::Char('k')) => {
                self.text.truncate(self.at);
                Then::Changed
            }
            (CTRL, Base::Char('w')) => {
                let from = self.word_start(separators);
                self.taken = self.text.drain(from..self.at).collect();
                self.at = from;
                Then::Changed
            }
            (META, Base::Char('f')) | (CTRL, Base::Right) => {
                self.at = self.word_end(separators);
                Then::Moved
            }
            (META, Base::Char('b')) | (CTRL, Base::Left) => {
                self.at = self.word_start(separators);
                Then::Moved
            }
            (CTRL, Base::Char('t')) => {
                let at = if self.at < self.text.len() {
                    self.at + 1
                } else {
                    self.at
                };
                if at < 2 {
                    return None;
                }
                self.text.swap(at - 2, at - 1);
                self.at = at;
                Then::Changed
            }
            (CTRL, Base::Char('r')) if self.flags.each => Then::Again('-'),
            (CTRL, Base::Char('s')) if self.flags.each => Then::Again('+'),
            (0, Base::Char('\r')) | (CTRL, Base::Char('j' | 'm')) => Then::Done(self.typed()),
            (0, Base::Char('\x1b')) | (CTRL, Base::Char('c' | 'g')) => Then::Cancel,
            (0, Base::Up | Base::Down) | (CTRL, Base::Char('p' | 'n' | 'y')) => Then::Moved,
            _ => {
                let c = key.text()?;
                self.insert(&c.to_string());
                Then::Changed
            }
        })
    }
}
