//! What goes into a pane, and what is taken from its screen: keys, pasted text, and copies.
use crate::{
    cell::{colour_codes, Colour, Glyph, Look},
    command::Command,
    history,
    input::{keys_of, PASTE_ENDS},
    keys::Key,
    model::{Place, Server, Target},
    queue::State,
    text,
};
use std::fmt::Write;

impl Server {
    pub fn copy_mode_command(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let source = match command.value('s') {
            Some(name) => self.target_pane(Some(name), state)?.pane,
            None => None,
        };
        let options: Vec<(char, bool)> = ['d', 'e', 'H', 'M', 'q', 'u']
            .iter()
            .map(|&flag| (flag, command.has(flag)))
            .collect();
        let id = match state.mouse.filter(|_| command.has('M')) {
            Some(event) => self.mouse_target(&event).and_then(|target| target.pane),
            None => target.pane,
        };
        if let Some(id) = id {
            self.copy_mode(id, source, &options, state.mouse);
        }
        Ok(())
    }

    pub fn send_keys(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(id) = target.pane else {
            return Err("no current target".to_owned());
        };
        if command.name() == "send-prefix" {
            let prefix = self.key_option_at(
                target.into(),
                if command.has('2') {
                    "prefix2"
                } else {
                    "prefix"
                },
            );
            if let Some(key) = prefix {
                self.inject(id, &[key], state, target);
            }
            return Ok(());
        }
        let times = command
            .value('N')
            .map(|text| super::number(text, 1, i64::from(i32::MAX), "repeat count"))
            .transpose()?
            .map(|times| times as usize);
        if command.has('X') {
            let words: Vec<String> = command
                .rest(0)
                .iter()
                .map(|word| {
                    if command.has('F') {
                        self.told_for(state, target, word)
                    } else {
                        word.clone()
                    }
                })
                .collect();
            if self.panes.get(&id).is_none_or(|pane| pane.modes.is_empty()) {
                return Err("not in a mode".to_owned());
            }
            let count = self.copy_of(id).and_then(|copy| copy.count.take());
            return self.copy_command(id, &words, times.or(count).unwrap_or(1), state);
        }
        if let (Some(times), true) = (times, command.args.is_empty()) {
            // The count is for the next command of copy mode.
            if let Some(copy) = self.copy_of(id) {
                copy.count = Some(times);
                return Ok(());
            }
        }
        if command.has('M') {
            let place = state
                .mouse
                .and_then(|event| Some((event, self.mouse_target(&event)?.pane?)));
            let Some((event, pane)) = place else {
                return Err("no mouse target".to_owned());
            };
            if let Some(key) = state.key {
                self.pane_key(state.queue, pane, key, Some(event));
            }
            return Ok(());
        }
        if command.has('R') {
            if let Some(pane) = self.panes.get_mut(&id) {
                pane.vt.feed(b"\x1bc");
                pane.vt.notices();
                pane.history.drain(&mut pane.vt);
            }
            self.redraw_pane(id);
        }
        let client = if command.has('K') {
            self.target_client(command.value('c'), state).ok()
        } else {
            None
        };
        if command.has('K') && client.is_none() {
            return Ok(());
        }
        // Keys that follow each other go together, since a mode does what they are for later.
        let mut keys = Vec::new();
        for _ in 0..times.unwrap_or(1) {
            if command.args.is_empty() {
                if let Some(key) = state.key.filter(|key| !key.is_mouse()) {
                    keys.push(key);
                }
                continue;
            }
            for word in command.rest(0) {
                let named = if command.has('l') {
                    None
                } else {
                    Key::parse(&word)
                };
                let in_mode = self
                    .panes
                    .get(&id)
                    .is_some_and(|pane| !pane.modes.is_empty());
                if let Some(client) = client {
                    let keys = match named {
                        Some(key) => vec![key],
                        None => keys_of(&text::to_bytes(&word)),
                    };
                    for key in keys {
                        self.key(client, key, None);
                    }
                } else if command.has('H') {
                    let byte = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                        .ok()
                        .filter(|&code| code < 256);
                    if let Some(byte) = byte {
                        if in_mode {
                            keys.extend(keys_of(&[byte as u8]));
                        } else {
                            self.type_text(id, &[byte as u8]);
                        }
                    }
                } else if let Some(key) = named {
                    if in_mode {
                        keys.push(key);
                    } else {
                        self.inject(id, &[key], state, target);
                    }
                } else if in_mode {
                    keys.extend(keys_of(&text::to_bytes(&word)));
                } else {
                    self.type_text(id, &text::to_bytes(&word));
                }
            }
        }
        self.inject(id, &keys, state, target);
        Ok(())
    }

    /// Give keys to a pane, or do what they do in the mode that the pane has.
    fn inject(&mut self, id: u32, keys: &[Key], state: &State, target: Target) {
        let table = self
            .panes
            .get(&id)
            .and_then(|pane| pane.mode())
            .and_then(|mode| mode.table(self, target.window));
        let Some(table) = table else {
            for &key in keys {
                self.pane_key(state.queue, id, key, None);
            }
            return;
        };
        // What is put before all others of a queue last comes first.
        for &key in keys.iter().rev() {
            if let Some(list) = self.binding(table, key).map(|binding| binding.list.clone()) {
                self.insert(
                    &list,
                    State {
                        key: Some(key),
                        mouse: None,
                        ..state.at(target)
                    },
                );
            }
        }
    }

    /// Give text to a pane as if it was typed.
    fn type_text(&mut self, id: u32, bytes: &[u8]) {
        for id in self.typed_into(id) {
            if self
                .panes
                .get(&id)
                .is_some_and(|pane| pane.modes.is_empty() && !pane.input_off)
            {
                self.write_pane(id, bytes);
            }
        }
    }

    pub fn paste_buffer(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let buffer = match command.value('b') {
            Some(name) => Some(
                self.buffer(name)
                    .ok_or_else(|| format!("no buffer {name}"))?,
            ),
            None => self.top_buffer(),
        };
        let Some((name, data)) = buffer.map(|buffer| (buffer.name.clone(), buffer.data.clone()))
        else {
            return Ok(());
        };
        if let Some(pane) = target.pane.and_then(|id| self.panes.get(&id)) {
            let (id, marks) = (pane.id, command.has('p') && pane.vt.bracketed_paste());
            if !pane.input_off && pane.modes.is_empty() {
                let separator = match command.value('s') {
                    Some(text) => text::to_bytes(text),
                    None if command.has('r') => b"\n".to_vec(),
                    None => b"\r".to_vec(),
                };
                let mut out = Vec::with_capacity(data.len() + 12);
                if marks {
                    out.extend_from_slice(b"\x1b[200~");
                }
                let mut add = |bytes: &[u8]| {
                    for &byte in bytes {
                        out.push(byte);
                        // The text itself cannot end the paste.
                        if marks && byte == b'~' && out.ends_with(PASTE_ENDS) {
                            out.truncate(out.len() - PASTE_ENDS.len());
                        }
                    }
                };
                for (at, line) in data.split(|&byte| byte == b'\n').enumerate() {
                    if at > 0 {
                        add(&separator);
                    }
                    add(line);
                }
                if marks {
                    out.extend_from_slice(PASTE_ENDS);
                }
                self.write_pane(id, &out);
            }
        }
        if command.has('d') {
            self.remove_buffer(&name);
        }
        Ok(())
    }

    pub fn capture_pane(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let target = self.target_pane(command.value('t'), state)?;
        let Some(id) = target.pane else {
            return Err("no current target".to_owned());
        };
        let Some(pane) = self.panes.get(&id) else {
            return Ok(());
        };
        let mut out = String::new();
        if command.has('P') {
            let bytes = if command.has('C') {
                pane.unfinished
                    .iter()
                    .map(|&byte| {
                        if (b' '..0x7f).contains(&byte) && byte != b'\\' {
                            char::from(byte).to_string()
                        } else {
                            format!("\\{byte:03o}")
                        }
                    })
                    .collect::<String>()
                    .into_bytes()
            } else {
                pane.unfinished.clone()
            };
            if command.has('p') {
                self.print_raw(state, &[&bytes[..], b"\n"].concat());
            } else if !bytes.is_empty() {
                self.add_buffer(command.value('b'), bytes);
            }
            return Ok(());
        }
        if command.has('a') && !pane.vt.alternate_screen() {
            if !command.has('q') {
                return Err("no alternate screen".to_owned());
            }
            out.push('\n');
        } else {
            let (w, h) = pane.size();
            let past = if command.has('a') {
                0
            } else {
                pane.history.lines.len()
            };
            let last = past + h - 1;
            let edge = |flag: char, usual: usize, whole: usize| match command.value(flag) {
                Some("-") => whole,
                Some(text) => text.parse::<i64>().map_or(usual, |n| {
                    (past as i64).saturating_add(n).clamp(0, last as i64) as usize
                }),
                None => usual,
            };
            let (from, to) = (edge('S', past, 0), edge('E', last, last));
            let main = pane.vt.main();
            let mut writer = Writer {
                look: Look::default(),
                styled: command.has('e'),
                escaped: command.has('C'),
            };
            for line in from.min(to)..=from.max(to) {
                let (mut glyphs, wrapped) = if command.has('a') {
                    let row = &main.cells[line * w..(line + 1) * w];
                    (
                        history::text_of(&pane.vt, row),
                        history::continues(&pane.vt, row),
                    )
                } else if let Some(line) = pane.history.lines.get(line) {
                    (line.glyphs(), line.is_wrapped())
                } else {
                    let row = pane.row(line - past);
                    (
                        history::text_of(&pane.vt, row),
                        history::continues(&pane.vt, row),
                    )
                };
                // Rows end at a quarter of the width, as the original keeps them.
                if !command.has('T') && !command.has('J') && !glyphs.is_empty() {
                    let quarter = (1..=4)
                        .map(|part| if part == 4 { w } else { w * part / 4 })
                        .find(|&end| end >= glyphs.len())
                        .unwrap_or(w);
                    glyphs.resize(quarter.max(glyphs.len()), Glyph::space(Look::default()));
                }
                let mut row = String::new();
                writer.row(pane, &glyphs, &mut row);
                if !command.has('J') && !command.has('N') {
                    row.truncate(row.trim_end_matches(' ').len());
                }
                out.push_str(&row);
                if !command.has('J') || !wrapped {
                    out.push('\n');
                }
            }
        }
        if command.has('p') {
            let bytes = text::to_bytes(&out);
            self.print_raw(state, &bytes);
        } else {
            self.add_buffer(command.value('b'), text::to_bytes(&out));
        }
        Ok(())
    }

    /// Send text that was copied to the clipboards of the terminals that show a pane.
    pub fn give_clipboard(&mut self, id: u32, data: &[u8], which: &[u8]) {
        let Some(window) = self.panes.get(&id).map(|pane| pane.window) else {
            return;
        };
        let bytes = super::buffers::clipboard(data, which);
        let links = self.links_of(window);
        for client in self.clients.values_mut() {
            if client
                .session
                .is_some_and(|session| links.iter().any(|&(own, _)| own == session))
                && client.terminal.can(crate::terminal::CLIPBOARD)
            {
                client.send_raw(&bytes);
            }
        }
    }

    /// A program set the clipboard, or asks for it (OSC 52).
    pub fn program_clipboard(&mut self, id: u32, data: &[u8], which: &[u8], bell: bool) {
        let rule = self.text(Place::default(), "set-clipboard").to_owned();
        if rule != "on" {
            return;
        }
        if data == b"?" {
            let Some(data) = self.top_buffer().map(|buffer| buffer.data.clone()) else {
                return;
            };
            let answer = [
                &b"\x1b]52;;"[..],
                super::buffers::encode(&data).as_bytes(),
                if bell { b"\x07" } else { b"\x1b\\" },
            ]
            .concat();
            return self.write_pane(id, &answer);
        }
        let Some(data) = super::buffers::decode(data) else {
            return;
        };
        if data.is_empty() {
            return;
        }
        // The kinds of selections that there are.
        let kinds: Vec<u8> = which
            .iter()
            .copied()
            .filter(|kind| b"cpqs01234567".contains(kind))
            .collect();
        self.give_clipboard(id, &data, &kinds);
        self.add_buffer(None, data);
        if let Some(target) = self.target_with(id) {
            self.notify("pane-set-clipboard", target);
        }
    }
}

/// Text with its looks as escape sequences.
struct Writer {
    look: Look,
    styled: bool,
    escaped: bool,
}

impl Writer {
    fn row(&mut self, pane: &crate::model::Pane, glyphs: &[Glyph], out: &mut String) {
        let mut link = 0;
        for glyph in glyphs.iter().filter(|glyph| glyph.width > 0) {
            if self.styled {
                let mut codes = String::new();
                self.wear(&glyph.look, &mut codes);
                if glyph.look.link != link {
                    link = glyph.look.link;
                    open_link(pane, link, &mut codes);
                }
                self.put(&codes, out);
            }
            let mut text = String::new();
            glyph.push_to(&mut text);
            self.put(&text, out);
        }
        if link != 0 {
            let mut codes = String::new();
            open_link(pane, 0, &mut codes);
            self.put(&codes, out);
        }
    }

    fn put(&self, text: &str, out: &mut String) {
        if !self.escaped {
            return out.push_str(text);
        }
        for c in text.chars() {
            if c == '\\' {
                out.push_str("\\\\");
            } else if c.is_ascii_control() {
                let _ = write!(out, "\\{:03o}", u32::from(c));
            } else {
                out.push(c);
            }
        }
    }

    fn wear(&mut self, look: &Look, out: &mut String) {
        let look = Look { link: 0, ..*look };
        if look == self.look {
            return;
        }
        let gone = self.look.attrs & !look.attrs != 0
            || self.look.line != look.line && look.line == Colour::Default;
        let before = if gone { Look::default() } else { self.look };
        let mut codes: Vec<String> = if gone {
            vec!["0".to_owned()]
        } else {
            Vec::new()
        };
        for (bit, code) in crate::cell::SGR {
            if look.attrs & !before.attrs & bit != 0 {
                codes.push(code.to_owned());
            }
        }
        if !codes.is_empty() {
            let _ = write!(out, "\x1b[{}m", codes.join(";"));
        }
        for (now, old, base) in [(look.fg, before.fg, 30), (look.bg, before.bg, 40)] {
            if now == old {
                continue;
            }
            let mut codes = Vec::new();
            colour_codes(now, base, &mut codes);
            let _ = write!(out, "\x1b[{}m", codes.join(";"));
        }
        if look.line != before.line {
            let _ = match look.line {
                Colour::Rgb(r, g, b) => write!(out, "\x1b[58;2;{r};{g};{b}m"),
                Colour::Basic(n) | Colour::Indexed(n) => write!(out, "\x1b[58;5;{n}m"),
                _ => Ok(()),
            };
        }
        self.look = look;
    }
}

fn open_link(pane: &crate::model::Pane, link: u32, out: &mut String) {
    match pane.vt.link(link) {
        Some((name, address)) => {
            let name = if name.is_empty() {
                String::new()
            } else {
                format!("id={}", text::address(name))
            };
            let _ = write!(out, "\x1b]8;{name};{}\x1b\\", text::address(address));
        }
        None => out.push_str("\x1b]8;;\x1b\\"),
    }
}
