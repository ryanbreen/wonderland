//! The window of the command lines that were typed, where one of them can be edited like a
//! text and run. Vim's reference manual, cmdline.txt: cmdline-window.
use crate::{
    edit::{Result, Visual},
    layout::Layout,
    motion::Pos,
    windows::Window,
};
use bu_screen::Key;
use std::{collections::BTreeMap, io};

const NOTICE: &str = "You discovered the command-line window! You can close it with \":q\".";

/// The window of command lines while it is open, and what it changes until it is closed.
pub(crate) struct LineWindow {
    /// The sign of the lines: a colon, or a / or a ? for searches.
    pub kind: u8,
    /// The number of its text.
    pub text: usize,
    /// The window that it was opened from.
    home: usize,
    own: Window,
    before: usize,
    others: BTreeMap<usize, Window>,
    layout: Layout,
}

pub(crate) const OPEN: &str = "The window of command lines is open";
const VISIT: &str = "The window of command lines does not open from win_execute()";

impl Visual {
    /// Open the window with the lines of a kind and one more, and the cursor in that.
    pub(crate) fn open_line_window(
        &mut self,
        kind: u8,
        line: &[u8],
        col: usize,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if self.line_window.is_some() {
            return Err(OPEN);
        }
        if !self.visits.is_empty() {
            return Err(VISIT);
        }
        self.reset();
        self.unselect();
        self.follow(self.pos);
        self.take_aim();
        let (home, before) = (self.windows.current, self.windows.before);
        let (own, others) = (self.parked(), self.windows.others.clone());
        let layout = self.layout().clone();
        let rows = self.editor.num("cmdwinheight");
        self.split(false, bu_lines::Side::Last, Some(rows))?;
        self.prompt.forget(self.editor.num("history"));
        let mut text = self.prompt.history(kind).join(&b'\n');
        if !text.is_empty() {
            text.push(b'\n');
        }
        text.extend_from_slice(line);
        text.push(b'\n');
        self.editor.open_aside(b"[Command Line]", &text);
        self.line_window = Some(LineWindow {
            kind,
            text: self.editor.number(),
            home,
            own,
            before,
            others,
            layout,
        });
        self.start_text();
        // Measured: until the next key it can be after the last character.
        self.beyond = true;
        self.pos = self.clamp(Pos::new(self.end(), col), true);
        self.goal = None;
        self.fit();
        self.editor.buffer.focus(self.pos.row);
        if self.editor.explains {
            self.say(NOTICE);
        } else {
            self.say([&[kind], line].concat());
        }
        self.editor.aside_kind = Some(kind);
        self.fire_prompt("CmdwinEnter", kind, out);
        Ok(())
    }

    /// Close the window, and leave everything else as it was. Returns the kind of its lines
    /// and the one with the cursor.
    fn close_line_window(&mut self, out: &mut dyn io::Write) -> Result<Option<(u8, Vec<u8>)>> {
        if let Some(kind) = self.line_window.as_ref().map(|window| window.kind) {
            self.fire_prompt("CmdwinLeave", kind, out);
        }
        self.editor.aside_kind = None;
        let Some(window) = self.line_window.take() else {
            return Ok(None);
        };
        let line = self.line(self.pos.row).to_vec();
        // Meanwhile no command opens or closes a window.
        self.leave_window(true, false, true, out);
        let text = self.editor.close_aside();
        let leave = crate::windows::Leave::Closed {
            force: true,
            hide: false,
        };
        self.switch(window.home, leave, out)?;
        self.editor.forget_aside(text);
        self.windows.before = window.before;
        if self.windows.current == window.home && self.editor.number() == window.own.file() {
            self.take_place(&window.own);
        }
        // The other windows have the sizes and the places that they had, as far as they are the
        // same.
        let mut same = window.others.len() == self.windows.others.len();
        for (id, own) in &mut self.windows.others {
            match window.others.get(id).filter(|old| old.file() == own.file()) {
                Some(old) => own.clone_from(old),
                None => same = false,
            }
        }
        if same && self.windows.current == window.home {
            *self.layout() = window.layout;
        }
        self.tell_files();
        self.fit();
        self.locate();
        self.enter_window(true, false, out);
        if self.message == NOTICE.as_bytes() && self.editor.flag("ruler") {
            // The ruler covers its end.
            self.message.truncate(self.screen.1.saturating_sub(18));
        }
        Ok(Some((window.kind, line)))
    }

    /// Take a key that ends the window: Enter runs the line with the cursor, and Ctrl-C goes
    /// back to the command line with it. Returns whether this was one.
    pub(crate) fn line_window_key(&mut self, key: &Key, out: &mut dyn io::Write) -> Result<bool> {
        let ends = matches!(key, Key::Enter | Key::Byte(3));
        let free = self.asking.is_none()
            && self.editor.question().is_none()
            && !self.is_taking_a_character()
            && !self.is_operating();
        if !ends || !free || self.line_window.is_none() {
            return Ok(false);
        }
        let col = self.pos.col;
        if self.inserting {
            self.input_key(Key::Escape, &[])?;
        }
        self.reset();
        self.unselect();
        self.remember_change();
        let Some((kind, line)) = self.close_line_window(out)? else {
            return Ok(true);
        };
        if *key != Key::Enter {
            self.unsay();
            self.asking = Some(kind);
            self.prompt.start(line, col);
        } else if !line.is_empty() || kind != b':' {
            if !line.is_empty() {
                self.prompt.remember(kind, &line);
            }
            let before = std::mem::take(&mut self.message);
            let result = self.run_line(kind, line.clone(), out);
            let command = &line[line.iter().take_while(|&&b| b == b':').count()..];
            if kind == b':' && self.message == [b":", command].concat() {
                // Measured: here the command line does not stay.
                self.message = before;
            }
            result?;
        }
        Ok(true)
    }

    /// Close the window if a command such as :q asked for it.
    pub(crate) fn settle_line_window(&mut self, out: &mut dyn io::Write) -> Result<()> {
        if self.line_window.is_some() && std::mem::take(&mut self.editor.aside_closes) {
            self.close_line_window(out)?;
            self.unsay();
        }
        Ok(())
    }

    /// The sign before each line of the window, if that is the text that is here.
    pub(crate) fn line_sign(&self) -> Option<u8> {
        let window = self.line_window.as_ref()?;
        (window.text == self.editor.number()).then_some(window.kind)
    }
}
