//! Texts whose last line is typed for a program: Vim's reference manual, prompt-buffer.
use crate::{texts::about, value::Value, Editor, Result};
use std::io::Write;
use Value::{Number, Text};

const NO_BUFFER: &str = "E94: No matching buffer for %s";
const USUAL: &[u8] = b"% ";

#[derive(Default)]
pub(crate) struct Prompt {
    text: Option<Vec<u8>>,
    answer: Option<Value>,
    interrupt: Option<Value>,
}

impl Editor {
    /// What comes before the text that is typed, if this text is one that asks.
    pub fn prompt_text(&self) -> Option<&[u8]> {
        if self.value("buftype") != b"prompt" {
            return None;
        }
        Some(self.prompt_of(self.number))
    }
    fn prompt_of(&self, file: usize) -> &[u8] {
        let known = self.jobs.prompts.get(&file);
        known
            .and_then(|prompt| prompt.text.as_deref())
            .unwrap_or(USUAL)
    }
    /// Whether a function wants to know of Ctrl-C here.
    pub fn minds_interrupt(&self) -> bool {
        let known = self.jobs.prompts.get(&self.number);
        known.is_some_and(|prompt| prompt.interrupt.is_some())
    }
    pub fn interrupt_prompt(&mut self, out: &mut dyn Write) -> Result<()> {
        let known = self.jobs.prompts.get(&self.number);
        if let Some(callback) = known.and_then(|prompt| prompt.interrupt.clone()) {
            self.call_back(&callback, Vec::new(), out);
        }
        Ok(())
    }
    /// Someone typed a line.
    pub fn answer_prompt(&mut self, text: &[u8], out: &mut dyn Write) -> Result<()> {
        let known = self.jobs.prompts.get(&self.number);
        if let Some(callback) = known.and_then(|prompt| prompt.answer.clone()) {
            self.call_back(&callback, vec![Text(crate::builtin::of_line(text))], out);
        }
        Ok(())
    }
    pub(crate) fn on_prompts(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        if !name.starts_with(b"prompt_") {
            return Ok(None);
        }
        let file = self.buffer_named(&given[0])?;
        if name == b"prompt_getprompt" {
            let file = file.filter(|&file| self.kind_of(file, "buftype") == b"prompt");
            let text = file.map(|file| self.prompt_of(file).to_vec());
            return Ok(Some(Text(text.unwrap_or_default())));
        }
        let Some(file) = file else {
            return Err(about(given[0].text()?, NO_BUFFER));
        };
        let callback = match name {
            b"prompt_setprompt" => {
                let text = given[1].text()?;
                self.jobs.prompts.entry(file).or_default().text = Some(text);
                return Ok(Some(Number(0)));
            }
            _ => self.callback_or_none(&given[1])?,
        };
        let prompt = self.jobs.prompts.entry(file).or_default();
        match name {
            b"prompt_setcallback" => prompt.answer = callback,
            b"prompt_setinterrupt" => prompt.interrupt = callback,
            _ => return Ok(None),
        }
        Ok(Some(Number(0)))
    }
}
