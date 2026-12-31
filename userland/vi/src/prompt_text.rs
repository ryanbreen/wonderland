//! A text whose last line asks for something: Vim's reference manual, prompt-buffer. Only what
//! comes after the prompt can be typed over, and Enter hands the line to a function.
use crate::edit::{Result, Visual};
use crate::motion::Pos;

/// Measured: a command that would change something else does nothing, without a word.
pub(crate) const ONLY_LAST: &str = "Only the last line can be typed";

impl Visual {
    /// Fail where the text cannot be changed at the cursor.
    pub(crate) fn changeable(&self) -> Result<()> {
        self.editor.modifiable()?;
        let Some(prompt) = self.editor.prompt_text() else {
            return Ok(());
        };
        let opens = matches!(self.keys.last(), Some(bu_screen::Key::Byte(b'o' | b'O')));
        match self.pos.row == self.end() && self.pos.col >= prompt.len() && !opens {
            true => Ok(()),
            false => Err(ONLY_LAST),
        }
    }
    /// Insert only where the last line asks for something: go there, and put the prompt there
    /// if it is missing.
    pub(crate) fn stand_at_prompt(&mut self) {
        if matches!(self.editor.starts, Some(((0, 27), _))) {
            // A function asks for the end of the insertion.
            return;
        }
        let Some(prompt) = self.editor.prompt_text().map(<[u8]>::to_vec) else {
            return;
        };
        let last = self.end();
        let line = self.line(last);
        if !line.starts_with(&prompt) {
            let lines = vec![prompt.clone().into()];
            let empty = line.is_empty();
            let (at, old) = match empty {
                true => (last - 1, usize::from(!self.editor.buffer.is_empty())),
                false => (last, 0),
            };
            if self.editor.buffer.edit(at, old, lines).is_err() {
                return;
            }
        }
        let row = self.end();
        let there = Pos::new(row, self.pos.col.max(prompt.len()));
        let there = self.clamp(there, true);
        if self.pos != there {
            self.pos = there;
            self.insertion.moved_to(there);
        }
    }
    /// How much of the line at the cursor stays whatever is erased.
    pub(crate) fn kept_width(&self) -> usize {
        let prompt = self.editor.prompt_text();
        prompt.map_or(0, |prompt| prompt.len())
    }
    /// Enter: another prompt comes below, and the function gets the line.
    pub(crate) fn answer_prompt(&mut self) -> Result<()> {
        let last = self.end();
        let line = self.line(last);
        let text = line.get(self.kept_width()..).unwrap_or_default().to_vec();
        self.editor.buffer.edit(last, 0, vec![Vec::new().into()])?;
        let below = Pos::new(self.end(), 0);
        self.pos = below;
        self.insertion.moved_to(below);
        self.insertion.typed.clear();
        let file = self.editor.number();
        let mut said = Vec::new();
        self.tell_all(|editor, out| editor.answer_prompt(&text, out), &mut said);
        self.unseen.append(&mut said);
        if self.inserting && self.editor.number() == file {
            self.stand_at_prompt();
        }
        Ok(())
    }
    /// Ctrl-C, where a function wants to know of it. Returns whether one did.
    pub(crate) fn interrupt_prompt(&mut self) -> bool {
        if self.editor.prompt_text().is_none() || !self.editor.minds_interrupt() {
            return false;
        }
        let mut said = Vec::new();
        self.tell_all(|editor, out| editor.interrupt_prompt(out), &mut said);
        self.unseen.append(&mut said);
        true
    }
    /// Ctrl-W is for the windows here. The insertion goes on once this window has its turn
    /// again.
    pub(crate) fn leave_prompt_text(&mut self) -> Result<()> {
        self.input_key(bu_screen::Key::Escape, &[])?;
        self.keys.pop();
        self.prompted.insert(self.editor.number());
        self.pushed.push(bu_screen::Key::Byte(23));
        Ok(())
    }
    /// Go on with the insertion that Ctrl-W left, if it was here.
    pub(crate) fn return_to_prompt(&mut self) {
        if self.prompted.is_empty() || !self.idle() || !self.pushed.is_empty() {
            return;
        }
        let here = self.prompted.remove(&self.editor.number());
        if here && self.editor.prompt_text().is_some() {
            if let Err(error) = self.insert_command((0, b'A'), 1) {
                self.complain(error);
            }
        }
    }
}
