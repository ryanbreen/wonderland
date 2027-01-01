//! Select mode: a selection that what is typed takes the place of. Vim's reference manual,
//! Select-mode, keymodel, and selectmode.
use crate::edit::{control, Result, Visual, NO_CHARACTER};
use crate::motion::{Pos, Shape};
use bu_screen::Key;
use std::io;

/// Ctrl-R in Select mode, and what waits for the name of the register after it.
pub(crate) const REPLACED: u8 = control(b'R');

/// What the keys do to a selection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Select {
    /// They are the commands of Visual mode.
    #[default]
    No,
    /// What is typed takes its place.
    Yes,
    /// Ctrl-O: the next command is one of Visual mode. It is typed itself, or is one of the keys
    /// of so many mappings within each other.
    Once(usize),
}

/// Whether a key is one of those that keymodel is about.
fn moves(key: &Key) -> bool {
    matches!(
        key,
        Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

impl Visual {
    /// Whether what is typed takes the place of the selection.
    pub(crate) fn is_replacing_selection(&self) -> bool {
        self.anchor.is_some() && self.select == Select::Yes
    }

    /// The mode of a selection that was started by a key, the mouse, or a command, as selectmode
    /// says.
    pub(crate) fn select_as_for(&mut self, by: &[u8]) {
        let mut parts = self.editor.value("selectmode").split(|&b| b == b',');
        self.select = match parts.any(|part| part == by) {
            true => Select::Yes,
            false => Select::No,
        };
    }

    /// The end of a command: after the one of Ctrl-O the selection is replaced again.
    /// So it is after a mapping too, however many keys that typed.
    pub(crate) fn settle_selecting(&mut self) {
        if self.anchor.is_none() {
            self.select = Select::No;
        } else if self.select == Select::Once(self.expansion) && self.is_selecting() {
            self.select = Select::Yes;
        }
    }

    /// Take a key of Select mode. Returns whether it was one.
    pub(crate) fn select_key(
        &mut self,
        key: &Key,
        character: &[u8],
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        match key {
            // Ctrl-O
            Key::Byte(15) => {
                self.select = Select::Once(self.expansion);
                self.show_selecting();
                self.naming = true;
            }
            // Ctrl-G
            Key::Byte(7) => {
                self.select = Select::No;
                self.show_selecting();
            }
            Key::Byte(REPLACED) => self.prefix = Some(REPLACED),
            Key::Backspace | Key::Delete | Key::Byte(8 | 127) => {
                if let Some((anchor, Shape::Lines)) = self.anchor.filter(|_| self.keeps_end()) {
                    // Measured: the last line stays, without its text.
                    let (first, last) = (anchor.min(self.pos).row, anchor.max(self.pos).row);
                    self.anchor = Some((Pos::new(first, 0), Shape::Inclusive));
                    self.pos = Pos::new(last, self.line(last).len());
                }
                self.command((0, b'd'), out)?;
            }
            Key::Enter | Key::Byte(b' '..=b'~' | 10 | 13 | 0x80..) => {
                self.replace_with_typed(out)?;
                // Vim's reference manual, Select-mode-mapping: mappings of insert mode are for it.
                self.pushed = match key {
                    Key::Enter | Key::Byte(10 | 13) => vec![Key::Enter],
                    _ => character.iter().map(|&b| Key::Byte(b)).collect(),
                };
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The register that Ctrl-R named for what is typed over.
    pub(crate) fn name_replaced(&mut self, name: u8) -> Result<()> {
        if !name.is_ascii_alphanumeric() && !b"\"-_+*".contains(&name) {
            return Err(NO_CHARACTER);
        }
        self.name_register(name);
        Ok(())
    }

    /// Delete the selection, and start insert mode in its place.
    pub(crate) fn replace_with_typed(&mut self, out: &mut dyn io::Write) -> Result<()> {
        let Some((anchor, shape)) = self.anchor else {
            return Ok(());
        };
        if shape == Shape::Lines {
            // Vim's reference manual: as with characters, up to the end of the last line.
            self.change_lines(anchor)?;
        } else {
            self.command((0, b'c'), out)?;
        }
        self.keys.clear();
        // Measured: a repeat takes no register of its own.
        self.over = true;
        Ok(())
    }

    /// Do what keymodel says for a key that moves the cursor, and find the key that it is then.
    pub(crate) fn key_of_model(&mut self, key: Key) -> Result<Key> {
        let model = self.editor.value("keymodel");
        if model.is_empty() {
            return Ok(key);
        }
        let has = |name: &[u8]| model.split(|&b| b == b',').any(|part| part == name);
        let (starts, stops) = (has(b"startsel"), has(b"stopsel"));
        let (base, shifted) = match &key {
            Key::Modified(base, bits) => (&**base, bits & 1 != 0),
            key => (key, false),
        };
        if !moves(base) || self.asking.is_some() || self.prefix.is_some() {
            return Ok(key);
        }
        if !shifted {
            if stops && !self.inserting {
                self.unselect();
            }
            return Ok(key);
        }
        if !starts || self.inserting && self.is_taking_a_character() {
            return Ok(key);
        }
        let key = match &key {
            Key::Modified(base, bits) if bits & 4 != 0 => Key::Modified(base.clone(), 4),
            _ => base.clone(),
        };
        if self.is_operating() {
            // Measured: the operator takes what the key selects.
            self.force = Some(Shape::Inclusive);
        } else if self.anchor.is_none() || self.inserting {
            let from = self.pos;
            if self.inserting {
                self.pause_for_command()?;
                // It can begin past the end of the line.
                self.pos = from;
            }
            self.anchor = Some((from, Shape::Inclusive));
            self.select_as_for(b"key");
            self.show_selecting();
        }
        Ok(key)
    }

    /// The keys of a mapping that was used on a selection of Select mode were typed. Vim's
    /// reference manual, Select-mode-mapping: the text is selected again, also when the mapping
    /// ended the selection, unless it changed the text or went elsewhere.
    pub(crate) fn select_after_mapping(&mut self, before: (usize, usize, usize)) {
        let same = before == self.selected_in();
        if self.anchor.is_none() && same && self.reselects && self.idle() {
            let _ = self.select_again();
        }
        if self.anchor.is_some() {
            self.select = Select::Yes;
        }
    }
    /// The file, the window, and how many windows there are: what a mapping has to leave.
    pub(crate) fn selected_in(&self) -> (usize, usize, usize) {
        (
            self.editor.number(),
            self.windows.current,
            self.windows.count(),
        )
    }
}
