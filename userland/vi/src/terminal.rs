//! A window whose text is the screen of a program: Vim's reference manual, terminal.txt. The
//! program gets the keys there, up to one that is for the editor.
use crate::display::Painted;
use crate::edit::{control, Visual, EXPRESSION, LEAVE, WINDOW};
use crate::motion::Pos;
use crate::mouse::Event;
use crate::paint::dressed;
use crate::typing::encode;
use bu_lines::{Phase, RegisterShape, Shown};
use bu_screen::Key;
use std::io;

/// What the next key is for, where it is not for the program.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Step {
    #[default]
    Program,
    /// After Ctrl-W, or the key that termwinkey names.
    Window,
    /// After Ctrl-\.
    Leave,
    /// The name of a register, whose text the program gets.
    Register,
    /// The program gets what the expression that is typed now gives.
    Expression,
}

impl Visual {
    /// Whether a program in a terminal gets the keys that are typed now.
    pub(crate) fn has_program(&self) -> bool {
        self.editor.phase() == Some(Phase::Runs)
            && (!self.normal || self.editor.feeding)
            && self.pager.is_none()
            && self.idle()
    }
    /// Give a key to the program of the terminal, or do what it means here. Returns whether
    /// that was all.
    pub(crate) fn program_key(&mut self, key: &Key, out: &mut dyn io::Write) -> bool {
        if !self.has_program() {
            if self.asking.is_none() || self.step != Step::Expression {
                self.step = Step::Program;
            }
            return false;
        }
        let mut bytes = Vec::new();
        encode(key, &mut bytes);
        let own = self.editor.terminal_window_key();
        let starts = bytes == own;
        match std::mem::take(&mut self.step) {
            Step::Program | Step::Expression if starts => self.step = Step::Window,
            Step::Program | Step::Expression => match key {
                Key::Byte(LEAVE) => self.step = Step::Leave,
                key if Event::of(key).is_some() => return self.program_mouse(key),
                key => self.type_to_program(key),
            },
            Step::Leave if bytes == [control(b'N')] => self.rest_program(),
            Step::Leave => {
                self.type_to_program(&Key::Byte(LEAVE));
                return self.program_key(key, out);
            }
            Step::Window => match key {
                Key::Byte(b'.') => self.send_to_program(&own),
                // Measured: Ctrl-W twice goes to the next window.
                _ if starts && own != [WINDOW] => self.send_to_program(&own),
                Key::Byte(LEAVE) => self.type_to_program(key),
                Key::Byte(b'N') => self.rest_program(),
                Key::Byte(14) if own != [WINDOW] => self.rest_program(),
                Key::Byte(b'"') => self.step = Step::Register,
                Key::Byte(3) => self.editor.end_program(),
                _ => {
                    self.editor.copy_screen();
                    self.prefix = Some(WINDOW);
                    return false;
                }
            },
            Step::Register => match key {
                Key::Byte(EXPRESSION) => {
                    self.outer = None;
                    self.asking = Some(EXPRESSION);
                    self.step = Step::Expression;
                }
                Key::Byte(name) => {
                    if let Ok((lines, shape)) = self.contents(*name) {
                        let mut text = lines.join(&b'\n');
                        if shape != RegisterShape::Chars {
                            text.push(b'\n');
                        }
                        self.paste_to_program(&text);
                    }
                }
                _ => {}
            },
        }
        true
    }
    /// Give the program the text of a register or of an expression, whose lines end as if Enter
    /// was typed.
    pub(crate) fn paste_to_program(&mut self, text: &[u8]) {
        let typed: Vec<u8> = text
            .iter()
            .map(|&b| if b == b'\n' { b'\r' } else { b })
            .collect();
        self.send_to_program(&typed);
    }
    fn send_to_program(&mut self, bytes: &[u8]) {
        self.editor.write_to_program(bytes);
    }
    fn type_to_program(&mut self, key: &Key) {
        let mut bytes = Vec::new();
        match key {
            // What the key of a terminal sends.
            Key::Backspace => return self.send_to_program(&[127]),
            key => encode(key, &mut bytes),
        }
        self.editor.type_to(self.editor.number(), &bytes);
    }
    /// The mouse: a program that wants to hear of it does.
    fn program_mouse(&mut self, key: &Key) -> bool {
        let Some((event, released, cell)) = self.told_of_mouse(key) else {
            return false;
        };
        if self.editor.point_in_program(event, released, cell) {
            return true;
        }
        // The wheel is for the text that left the screen.
        if event & 64 != 0 {
            self.rest_program();
        }
        event & 64 == 0
    }
    /// The keys go on to move around in what the program wrote.
    pub(crate) fn rest_program(&mut self) {
        self.editor.rest_terminal();
        self.goal = None;
        self.stand_where_told();
        // The screen stays where it is.
        self.top = self.editor.terminal_top().min(self.end());
        self.skip = 0;
    }
    /// The commands that would insert here give the keys to the program again.
    pub(crate) fn resume_program(&mut self) -> bool {
        if self.editor.phase() != Some(Phase::Rests) || !self.editor.resume_terminal() {
            return false;
        }
        self.stand_where_told();
        true
    }
    pub(crate) fn stand_where_told(&mut self) {
        let there = Pos::new(self.editor.buffer.current().max(1), self.editor.cursor);
        self.pos = self.clamp(there, false);
    }

    /// Give all terminals the sizes of their windows.
    pub(crate) fn fit_programs(&mut self, places: &[crate::layout::Place]) {
        if !self.editor.has_terminals() {
            return;
        }
        let mut sizes = Vec::new();
        for place in places {
            let file = self.in_window_of(place, |vi| Some(vi.editor.number()));
            sizes.extend(file.map(|file| (file, place.height, place.width)));
        }
        self.editor.fit_terminals(&sizes);
        self.pos = self.clamp(self.pos, self.inserting || self.anchor.is_some());
    }
}

/// The rows of a window for the screen of a program.
pub(crate) fn painted(shown: Shown) -> Vec<Painted> {
    let row = |pieces: Vec<bu_lines::Piece>| Painted {
        cells: pieces.iter().map(|piece| piece.cells).sum(),
        text: pieces
            .iter()
            .flat_map(|piece| dressed(piece.look, &piece.text))
            .collect(),
    };
    shown.rows.into_iter().map(row).collect()
}
