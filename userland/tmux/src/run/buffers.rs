//! Buffers with copied text, and the form in which clipboards take it.
use crate::{
    command::Command,
    format::Context,
    model::{now, Buffer, Place, Server},
    queue::{Flow, Outcome, State},
    text,
};
use std::rc::Rc;

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64, as RFC 4648 has it.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let bits = part
            .iter()
            .fold(0u32, |bits, &byte| bits << 8 | u32::from(byte))
            << (8 * (3 - part.len()));
        for at in 0..4 {
            out.push(if at <= part.len() {
                char::from(LETTERS[(bits >> (18 - 6 * at)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

pub fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for &byte in text.iter().take_while(|&&byte| byte != b'=') {
        let value = LETTERS.iter().position(|&letter| letter == byte)?;
        (bits, count) = (bits << 6 | value as u32, count + 6);
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// What sets the clipboard of a terminal (OSC 52).
pub fn clipboard(data: &[u8], which: &[u8]) -> Vec<u8> {
    [b"\x1b]52;", which, b";", encode(data).as_bytes(), b"\x07"].concat()
}

impl Server {
    pub fn buffer(&self, name: &str) -> Option<&Buffer> {
        self.buffers.iter().find(|buffer| buffer.name == name)
    }

    /// The buffer that came last, of those that got their names from us.
    pub fn top_buffer(&self) -> Option<&Buffer> {
        self.buffers
            .iter()
            .filter(|buffer| buffer.automatic)
            .max_by_key(|buffer| buffer.order)
    }

    pub fn remove_buffer(&mut self, name: &str) {
        let before = self.buffers.len();
        self.buffers.retain(|buffer| buffer.name != name);
        if self.buffers.len() != before {
            self.happened("paste-buffer-deleted", Default::default(), name);
        }
    }

    /// Keep text in a buffer of this name, or in a new one.
    pub fn add_buffer(&mut self, name: Option<&str>, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        match name {
            Some(name) => self.keep_buffer(name.to_owned(), false, data),
            None => self.add_buffer_named(None, data),
        }
    }

    /// Keep text in a new buffer whose name begins with a word, and has a number.
    pub fn add_buffer_named(&mut self, prefix: Option<&str>, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        let prefix = prefix
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or("buffer");
        let name = (self.buffers_made..)
            .map(|n| format!("{prefix}{n}"))
            .find(|name| self.buffer(name).is_none())
            .unwrap_or_default();
        self.buffers_made = name[prefix.len()..].parse::<u64>().unwrap_or(0) + 1;
        let limit = self.number(Place::default(), "buffer-limit") as usize;
        while self
            .buffers
            .iter()
            .filter(|buffer| buffer.automatic)
            .count()
            >= limit.max(1)
        {
            let oldest = self
                .buffers
                .iter()
                .filter(|buffer| buffer.automatic)
                .min_by_key(|buffer| buffer.order)
                .map(|buffer| buffer.name.clone());
            if let Some(name) = oldest {
                self.remove_buffer(&name);
            }
        }
        self.keep_buffer(name, true, data);
    }

    fn keep_buffer(&mut self, name: String, automatic: bool, data: Vec<u8>) {
        self.remove_buffer(&name);
        let order = self.counted();
        self.happened("paste-buffer-changed", Default::default(), &name);
        self.buffers.push(Buffer {
            name,
            automatic,
            data: Rc::new(data),
            created: now(),
            order,
        });
    }

    /// Put text after that of a buffer.
    pub fn append_buffer(&mut self, name: Option<&str>, data: Vec<u8>) {
        let known = match name {
            Some(name) => self.buffer(name),
            None => self.top_buffer(),
        };
        let Some(name) = known.map(|buffer| buffer.name.clone()) else {
            return self.add_buffer(name, data);
        };
        if let Some(buffer) = self.buffers.iter_mut().find(|buffer| buffer.name == name) {
            Rc::make_mut(&mut buffer.data).extend_from_slice(&data);
        }
        self.happened("paste-buffer-deleted", Default::default(), &name);
        self.happened("paste-buffer-changed", Default::default(), &name);
    }

    /// What formats know of a buffer.
    pub fn buffer_context(&self, context: &Context, buffer: &Buffer) -> Context {
        let sample = text::from_bytes(&buffer.data[..buffer.data.len().min(1000)]);
        let shown = text::clean(&sample);
        let mut sample = text::first_columns(&shown, 200).to_owned();
        if sample.len() < shown.len() || buffer.data.len() > 1000 {
            sample.push_str("...");
        }
        context
            .with("buffer_name", buffer.name.clone())
            .with("buffer_size", buffer.data.len().to_string())
            .with("buffer_created", buffer.created.to_string())
            .with("buffer_sample", sample)
    }

    /// The buffers in the order in which they came, the last one first.
    pub fn buffers_by_time(&self) -> Vec<&Buffer> {
        let mut all: Vec<&Buffer> = self.buffers.iter().collect();
        all.sort_by_key(|buffer| std::cmp::Reverse(buffer.order));
        all
    }

    pub fn delete_buffer(&mut self, command: &Command) -> Result<(), String> {
        let name = match command.value('b') {
            Some(name) => self
                .buffer(name)
                .ok_or_else(|| format!("unknown buffer: {name}"))?
                .name
                .clone(),
            None => self.top_buffer().ok_or("no buffer")?.name.clone(),
        };
        self.remove_buffer(&name);
        Ok(())
    }

    pub fn set_buffer(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let name = command.value('b');
        if let Some(new) = command.value('n') {
            let known = match name {
                Some(name) => self
                    .buffer(name)
                    .ok_or_else(|| format!("unknown buffer: {name}"))?,
                None => self.top_buffer().ok_or("no buffer")?,
            };
            let old = known.name.clone();
            if old != new {
                self.remove_buffer(new);
            }
            if let Some(buffer) = self.buffers.iter_mut().find(|buffer| buffer.name == old) {
                (buffer.name, buffer.automatic) = (new.to_owned(), false);
            }
            self.happened("paste-buffer-deleted", Default::default(), &old);
            self.happened("paste-buffer-changed", Default::default(), new);
            return Ok(());
        }
        let data = text::to_bytes(&command.arg(0).ok_or("no data specified")?);
        if data.is_empty() {
            return Ok(());
        }
        if command.has('a') {
            self.append_buffer(name, data.clone());
        } else {
            self.add_buffer(name, data.clone());
        }
        if command.has('w') {
            self.clipboard_of(command, state, &data);
        }
        Ok(())
    }

    /// Give text to the clipboard of the client that a command names.
    pub fn clipboard_of(&mut self, command: &Command, state: &State, data: &[u8]) {
        let bytes = clipboard(data, b"");
        if let Some(client) = self
            .target_client(command.value('t'), state)
            .ok()
            .and_then(|id| self.clients.get_mut(&id))
        {
            if client.terminal.can(crate::terminal::CLIPBOARD) {
                client.send_raw(&bytes);
            }
        }
    }

    /// `save-buffer` and `show-buffer`.
    pub fn save_buffer(&mut self, command: &Command, state: &State) -> Outcome {
        let buffer = match command.value('b') {
            Some(name) => self
                .buffer(name)
                .ok_or_else(|| format!("no buffer {name}"))?,
            None => self.top_buffer().ok_or("no buffers")?,
        };
        let data = buffer.data.clone();
        let path = command
            .arg(0)
            .map(|path| self.told_for(state, state.current, &path));
        match path.as_deref() {
            None => {
                // In control mode a line ends after it in any case.
                let end: &[u8] = if self.is_control(state) && !data.is_empty() {
                    b"\n"
                } else {
                    b""
                };
                self.print_raw(state, &[&data[..], end].concat());
                Ok(Flow::Next)
            }
            Some("-") if !self.is_control(state) => {
                self.print_raw(state, &data);
                Ok(Flow::Next)
            }
            Some(path) => self.write_file(path, command.has('a'), &data, state),
        }
    }

    /// Print something as it is, for a client that only runs commands.
    pub fn print_raw(&mut self, state: &State, bytes: &[u8]) {
        match self
            .clients
            .get_mut(&state.queue)
            .filter(|client| client.session.is_none() || client.control.is_some())
        {
            Some(client) => client.print(bytes),
            None => self.print_bytes(state, bytes),
        }
    }

    pub fn load_buffer(&mut self, command: &Command, state: &State) -> Outcome {
        let path = command
            .arg(0)
            .map(|path| self.told_for(state, state.current, &path))
            .unwrap_or_default();
        let gives = command
            .has('w')
            .then(|| self.target_client(command.value('t'), state).ok())
            .flatten();
        self.read_file(
            &path,
            super::files::Reads::Buffer {
                name: command.value('b').map(str::to_owned),
                gives,
            },
            state,
        )
    }
}
