//! Making a terminal: `:terminal` and term_start(), Vim's reference manual, terminal.txt.
use super::{dump::Dump, screen::size_in, Finish, Phase, Terminal, MOST};
use crate::{
    buffers::{Leaving, ELSEWHERE},
    editing::item,
    jobs::{self, For, Wanted, Which},
    locks::Changes::Names,
    maps::WindowCommand,
    shell_line::{variables, Taker},
    texts::about,
    value::Value,
    Editor, Input, Result,
};
use std::io::{self, Write};
use Value::{Number, Text};

const ATTRIBUTE: &str = "E181: Invalid attribute: %s";
const WRONG: &str = "E474: Invalid argument";
const WRONG_VALUE: &str = "E475: Invalid value for argument %s";

/// What a terminal is to be, besides what is said of its program.
#[derive(Default)]
pub(super) struct Asked {
    /// What it is called.
    label: Vec<u8>,
    rows: Option<usize>,
    cols: Option<usize>,
    /// Without a window, in the one that is there, or in one beside it.
    hidden: bool,
    here: bool,
    across: bool,
    finish: Finish,
    kill: Vec<u8>,
    /// The command for a session.
    restore: Option<Vec<u8>>,
    unrestored: bool,
    api: Option<Vec<u8>>,
    group: Vec<u8>,
    colors: Option<[u32; 16]>,
    eof: Vec<u8>,
    /// The file that shows another picture already.
    file: Option<i64>,
}

/// The colors of a list with 16 names.
pub(super) fn colors_in(value: &Value) -> Option<[u32; 16]> {
    let Value::List(list) = value else {
        return None;
    };
    let items = list.items.borrow();
    let color = |value: &Value| {
        let Text(name) = value else { return None };
        crate::colors::rgb(&String::from_utf8_lossy(name))
    };
    let colors = items.iter().map(color).collect::<Option<Vec<_>>>()?;
    colors.try_into().ok()
}

/// A list of words as the command of a session. Measured: each has a blank after it.
fn joined(words: &[Vec<u8>]) -> Vec<u8> {
    let mut all = Vec::new();
    for word in words {
        for &b in word {
            if b" \t\\|\"'*?%#<>;&()$`!".contains(&b) {
                all.push(b'\\');
            }
            all.push(b);
        }
        all.push(b' ');
    }
    all
}

impl Editor {
    /// Read the options that only terminals have.
    fn asked_of_terminal(&mut self, wanted: &Wanted) -> Result<Asked> {
        let mut asked = Asked::default();
        let mut open = None;
        for (name, value) in &wanted.terminal {
            let name = String::from_utf8_lossy(name);
            let wrong = || about(&name[..], WRONG_VALUE);
            let on = || value.number().map(|number| number != 0);
            let size = || {
                let number = value.number()?;
                let size = usize::try_from(number).ok().filter(|size| *size <= MOST);
                size.map(Some).ok_or_else(wrong)
            };
            match &name[..] {
                "term_name" => asked.label = value.text()?,
                "term_rows" => asked.rows = size()?,
                "term_cols" => asked.cols = size()?,
                "vertical" => asked.across = on()?,
                "curwin" => asked.here = on()?,
                "hidden" => asked.hidden = on()?,
                "norestore" => asked.unrestored = on()?,
                "bufnr" => asked.file = Some(value.number()?),
                "term_kill" => asked.kill = value.text()?,
                "term_api" => asked.api = Some(value.text()?),
                "term_highlight" => asked.group = value.text()?,
                "eof_chars" => asked.eof = value.text()?,
                "term_finish" => {
                    asked.finish = match &value.text()?[..] {
                        b"close" => Finish::Close,
                        b"open" => Finish::Open(None),
                        text => return Err(about([b"term_finish: ", text].concat(), WRONG_VALUE)),
                    }
                }
                "term_opencmd" => {
                    let command = value.text()?;
                    let signs = command.iter().filter(|b| **b == b'%').count();
                    let has = command.windows(2).any(|part| part == b"%d");
                    if signs != 1 || !has {
                        return Err(wrong());
                    }
                    open = Some(command);
                }
                "ansi_colors" => asked.colors = Some(colors_in(value).ok_or_else(wrong)?),
                _ => {}
            }
        }
        if let Finish::Open(command) = &mut asked.finish {
            *command = open;
        }
        Ok(asked)
    }

    /// term_start().
    pub(super) fn start_terminal(
        &mut self,
        command: &Value,
        options: Option<&Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let wanted = self.options_of(options, For::Terminal)?;
        let mut asked = self.asked_of_terminal(&wanted)?;
        let none = matches!(command, Text(text) if text == b"NONE");
        let words = match none {
            true => Vec::new(),
            false => self.command_of(command)?,
        };
        let nowhere = |which: Which| {
            wanted.sides[which as usize]
                .io
                .is_some_and(|io| io != "pipe")
        };
        if [Which::Out, Which::Err, Which::In].into_iter().all(nowhere) {
            return Err(WRONG);
        }
        let (label, restore) = match command {
            _ if none => (b"pty".to_vec(), None),
            Text(text) => (text.clone(), Some(text.clone())),
            _ => (words[0].clone(), Some(joined(&words))),
        };
        if asked.label.is_empty() {
            asked.label = [b"!", &label[..]].concat();
        }
        asked.restore = restore.filter(|_| !asked.unrestored);
        self.open_terminal(asked, words, wanted, out)
            .map(|file| Number(file as i64))
    }

    /// `:terminal`.
    pub(crate) fn terminal_command(
        &mut self,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let result = self.read_terminal(range, args, out);
        if result.is_err() {
            if let Some(about) = crate::texts::what_about() {
                self.detail = about;
            }
        }
        result.map(drop)
    }
    fn read_terminal(
        &mut self,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<usize> {
        let mut asked = Asked::default();
        let (mut shell, mut closes) = (false, None);
        let mut rest = args.trim_ascii_start();
        while let Some(option) = rest.strip_prefix(b"++") {
            let end = option.iter().position(u8::is_ascii_whitespace);
            let (word, after) = option.split_at(end.unwrap_or(option.len()));
            let (name, value) = match word.iter().position(|b| *b == b'=') {
                Some(at) => (&word[..at], Some(&word[at + 1..])),
                None => (word, None),
            };
            let size = |value: &[u8]| {
                let text = std::str::from_utf8(value).ok()?;
                let digits = text.bytes().all(|b| b.is_ascii_digit());
                text.parse::<usize>().ok().filter(|_| digits)
            };
            match (name, value) {
                (b"close", None) => closes = Some(true),
                (b"noclose", None) => closes = Some(false),
                (b"open", None) => asked.finish = Finish::Open(None),
                (b"curwin", None) => asked.here = true,
                (b"hidden", None) => asked.hidden = true,
                (b"norestore", None) => asked.unrestored = true,
                (b"shell", None) => shell = true,
                (b"kill", Some(value)) => asked.kill = value.to_vec(),
                (b"api", Some(value)) => asked.api = Some(value.to_vec()),
                (b"eof", Some(value)) => asked.eof = value.to_vec(),
                (b"rows" | b"cols", Some(value)) if size(value).is_some() => {
                    let size = size(value)
                        .filter(|size| *size > 0)
                        .map(|size| size.min(MOST));
                    match name {
                        b"rows" => asked.rows = size,
                        _ => asked.cols = size,
                    }
                }
                _ => return Err(about(name, ATTRIBUTE)),
            }
            rest = after.trim_ascii_start();
        }
        let taker = if shell { Taker::Shell } else { Taker::Words };
        let line = self.shell_line(rest, taker).map_err(|error| match error {
            "No current filename" => crate::disk::NO_CURRENT,
            error => error,
        })?;
        let text = line.shown;
        let mut wanted = Wanted::default();
        let words = match () {
            () if text == b"NONE" => Vec::new(),
            () if text.is_empty() => {
                // Measured: a shell takes its window along when it ends.
                closes = closes.or(Some(true));
                jobs::words_of(self.value("shell"))
            }
            () if shell => {
                let mut words = jobs::words_of(self.value("shell"));
                words.extend(jobs::words_of(self.value("shellcmdflag")));
                words.push(line.script);
                let names = variables(&line.names);
                let names = names.map(|(variable, name)| (variable.into_bytes(), name.to_vec()));
                wanted.env = names.collect();
                words
            }
            () => self.command_of(&Text(text.clone()))?,
        };
        if closes == Some(true) && asked.finish == Finish::Stay {
            asked.finish = Finish::Close;
        }
        let own = self.value("shell").to_vec();
        asked.label = match &text[..] {
            b"NONE" => b"!pty".to_vec(),
            b"" => [b"!", &own[..]].concat(),
            // Measured.
            _ if shell => b"!system".to_vec(),
            text => [b"!", text].concat(),
        };
        let kept = !asked.unrestored && !shell && text != b"NONE";
        asked.restore = kept.then_some(text);
        if let Some((top, bottom)) = range {
            let side = &mut wanted.sides[Which::In as usize];
            (side.io, side.buffer) = (Some("buffer"), Some(self.number as i64));
            (wanted.top, wanted.bottom) = (Some(top as i64), Some(bottom as i64));
        }
        self.open_terminal(asked, words, wanted, out)
    }
    /// Make the text for a terminal, with its window. Returns its number, and the size that the
    /// window has.
    fn make_place(
        &mut self,
        asked: &Asked,
        out: &mut dyn Write,
    ) -> Result<(usize, (usize, usize))> {
        self.not_aside()?;
        if asked.hidden {
            self.may(Names)?;
            let file = self.new_text(b"");
            self.tell("BufAdd", b"", file);
            self.call_terminal(file, &asked.label)?;
            let size = (self.window_limit(), self.screen_columns());
            return Ok((file, size));
        }
        let last = self.last_number;
        if asked.here {
            self.new_buffer(Leaving::default(), true, out)?;
        } else {
            let across = asked.across || self.shape.1;
            // The window gets the size that termwinsize asks for.
            let option = self.value("termwinsize").to_vec();
            let own = |at: usize| {
                let mut parts = option.split(|b| matches!(b, b'x' | b'*'));
                let text = std::str::from_utf8(parts.nth(at)?).ok()?;
                text.parse::<usize>().ok().filter(|size| *size > 0)
            };
            let split = WindowCommand::Split {
                across,
                side: self.shape.0,
                size: if across {
                    asked.cols.or(own(1))
                } else {
                    asked.rows.or(own(0))
                },
            };
            let from = self.number;
            self.window_command(split, out)?;
            let made = self.split;
            let how = Leaving {
                hide: true,
                ..Leaving::default()
            };
            let result = self.new_buffer(how, true, out);
            let mut nothing = io::empty();
            let mut input = Input::typed(&mut nothing);
            self.settle_window(from, made, result, None, &mut input, out)?;
        }
        let file = self.opened;
        let empty = |editor: &mut Self| editor.name.is_empty() && editor.buffer.is_empty();
        if file <= last && !asked.here || self.there_do(file, empty) != Some(true) {
            return Err(ELSEWHERE);
        }
        self.call_terminal(file, &asked.label)?;
        let shapes = self.windows_now(out)?;
        let shape = shapes.iter().find(|shape| shape.current);
        let size = shape.map_or((1, 1), |shape| (shape.height, shape.width));
        Ok((file, size))
    }
    /// Give a terminal its name, and a number after that where another one has it already.
    fn call_terminal(&mut self, file: usize, label: &[u8]) -> Result<()> {
        let mut name = label.to_vec();
        let mut count = 0;
        while self.number_of(&name).is_some_and(|known| known != file) {
            count += 1;
            name = [label, format!(" ({count})").as_bytes()].concat();
        }
        let named = self.there_do(file, |editor| editor.rename(name, true));
        named.unwrap_or(Ok(()))
    }

    fn open_terminal(
        &mut self,
        asked: Asked,
        command: Vec<Vec<u8>>,
        mut wanted: Wanted,
        out: &mut dyn Write,
    ) -> Result<usize> {
        self.unrestricted()?;
        let (file, window) = self.make_place(&asked, out)?;
        let option = self.terminal_text(file, "termwinsize");
        let usual = size_in(&option, window);
        let size = (asked.rows.unwrap_or(usual.0), asked.cols.unwrap_or(usual.1));
        let shown = (size.0.clamp(1, MOST), size.1.clamp(1, MOST));
        wanted.screen = Some(jobs::Screen {
            file,
            rows: shown.0,
            cols: shown.1,
            eof: asked.eof.clone(),
        });
        let job = self.start_job(command, &wanted, out)?;
        let mut terminal = Terminal::new(Some(job), shown);
        if asked.rows.is_some() || asked.cols.is_some() {
            terminal.fixed = Some((shown, Some(window).filter(|_| !asked.hidden)));
        }
        self.keep_terminal(file, terminal, asked, out)?;
        Ok(file)
    }
    /// Let a file show a terminal, and tell that it does.
    fn keep_terminal(
        &mut self,
        file: usize,
        mut terminal: Terminal,
        asked: Asked,
        out: &mut dyn Write,
    ) -> Result<()> {
        terminal.finish = asked.finish;
        terminal.kill = asked.kill;
        terminal.restore = asked.restore;
        terminal.group = asked.group;
        terminal.colors = asked.colors.or_else(|| self.usual_colors());
        if let Some(api) = asked.api {
            terminal.api = api;
        }
        let over = terminal.is_over();
        self.terminals.insert(file, Box::new(terminal));
        self.there_do(file, |editor| {
            editor.set_text_here("buftype", b"terminal".to_vec());
            let _ = editor.set_value(b"l:modifiable", &Number(0));
            if !over {
                editor.buffer.put_apart(0, 0, vec![Vec::new().into()]);
                editor.buffer.busy = true;
                editor.stand_at(1, 0);
            }
        });
        if over {
            return Ok(());
        }
        let name = self.name_of(file).unwrap_or_default().to_vec();
        if asked.hidden {
            self.tell("TerminalOpen", &name, file);
            return Ok(());
        }
        self.quiet = true;
        self.fire("TerminalOpen", &name, out)?;
        match self.number == file {
            true => self.fire("TerminalWinOpen", &name, out),
            false => Ok(()),
        }
    }
    /// g:terminal_ansi_colors.
    fn usual_colors(&self) -> Option<[u32; 16]> {
        let scope = self.scope_of(b'g', 0);
        colors_in(&item(&Value::Dict(scope), "terminal_ansi_colors")?)
    }

    /// term_dumpload() and term_dumpdiff().
    pub(super) fn show_dump(
        &mut self,
        one: &[u8],
        two: Option<&[u8]>,
        options: Option<&Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let wanted = self.options_of(options, For::Terminal)?;
        let mut asked = self.asked_of_terminal(&wanted)?;
        let (dump, width) = self.dump_from(one, two)?;
        if asked.label.is_empty() {
            // Measured: also one that has no difference.
            asked.label = [b"dump diff ", one].concat();
        }
        if let Some(number) = asked.file {
            let known = usize::try_from(number).ok();
            let known = known.filter(|file| {
                let terminal = self.terminals.get(file);
                terminal.is_some_and(|terminal| terminal.dump.is_some())
            });
            let shapes = self.windows_now(out)?;
            let known = known.filter(|file| shapes.iter().any(|shape| shape.file == *file));
            let Some(file) = known else {
                return Err(about("bufnr", WRONG_VALUE));
            };
            self.put_dump(file, dump);
            return Ok(Number(number));
        }
        let (file, window) = self.make_place(&asked, out)?;
        let size = (window.0, if two.is_some() { width } else { window.1 });
        let shown = (size.0.clamp(1, MOST), size.1.clamp(1, MOST));
        let mut terminal = Terminal::new(None, shown);
        terminal.phase = Phase::Over;
        self.keep_terminal(file, terminal, asked, out)?;
        self.put_dump(file, dump);
        Ok(Number(file as i64))
    }
    fn put_dump(&mut self, file: usize, dump: Dump) {
        let (rows, cursor) = (dump.lines(), dump.cursor);
        let Some(terminal) = self.terminals.get_mut(&file) else {
            return;
        };
        terminal.dump = Some(dump);
        let known = terminal.above + terminal.laid;
        self.lay_rows(file, known, rows, true);
        self.there_do(file, |editor| {
            let (row, cell) = cursor.unwrap_or((0, 0));
            let line = editor.buffer.line(row + 1).unwrap_or_default();
            let text = String::from_utf8_lossy(line);
            let col = text.char_indices().nth(cell).map_or(0, |(at, _)| at);
            editor.stand_at(row + 1, col);
            editor.buffer.saved();
        });
    }

    /// The command that makes the terminal of a file again, for a session.
    pub(crate) fn terminal_again(&self, file: usize) -> Option<Vec<u8>> {
        let terminal = self
            .terminals
            .get(&file)
            .filter(|terminal| !terminal.is_over())?;
        let command = terminal.restore.as_ref()?;
        let (rows, cols) = terminal.size();
        let mut line = format!("terminal ++curwin ++cols={cols} ++rows={rows} ").into_bytes();
        for b in command {
            // The names are in it already.
            line.extend(b"%#<".contains(b).then_some(b'\\'));
            line.push(*b);
        }
        Some(line)
    }
    /// Give the windows of a terminal its size.
    pub(super) fn fit_windows(
        &mut self,
        file: usize,
        (rows, cols): (Option<usize>, Option<usize>),
        out: &mut dyn Write,
    ) -> Result<()> {
        use crate::maps::Size::Exactly;
        let shapes = self.windows_now(out)?;
        let page = self.tab.max(1);
        let there = shapes
            .iter()
            .filter(|shape| shape.file == file && shape.page == page);
        for shape in there {
            for (across, size) in [(false, rows), (true, cols)] {
                let Some(size) = size else { continue };
                let resize = WindowCommand::Resize {
                    across,
                    size: Exactly(size),
                    window: Some(shape.number),
                };
                self.window_command(resize, out)?;
            }
        }
        Ok(())
    }
}
