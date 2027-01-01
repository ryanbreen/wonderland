//! listener_add(), listener_flush(), and listener_remove(): Vim's reference manual, builtin.txt.
use super::{
    builtin::number,
    editing::dictionary,
    locks::Lock,
    value::{Held, Value},
    Editor, Result,
};
use std::io::Write;
use Value::Number;

/// A function that is told of the changes of a file.
#[derive(Clone)]
pub(crate) struct Listener {
    id: i64,
    file: usize,
    callback: Value,
}

impl Editor {
    pub(crate) fn on_listeners(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        if !name.starts_with(b"listener_") {
            return Ok(None);
        }
        let at = usize::from(name == b"listener_add");
        let file = match given.get(at).filter(|_| name != b"listener_remove") {
            None => self.number,
            Some(file) => match self.buffer_named(file)? {
                Some(file) => file,
                None => return Err(self.blame(&file.text()?, "E158: Invalid buffer name:")),
            },
        };
        Ok(Some(match name {
            b"listener_add" => {
                let callback = self.callback(&given[0])?;
                // Those that were there are told of what came before.
                self.tell_changes(file, out)?;
                self.listened += 1;
                let id = self.listened;
                self.listeners.push(Listener { id, file, callback });
                self.there_do(file, |editor| {
                    editor.buffer.lines.heard.get_or_insert_default();
                });
                Number(id)
            }
            b"listener_flush" => {
                self.tell_changes(file, out)?;
                Number(0)
            }
            b"listener_remove" => {
                let id = given[0].number()?;
                let count = self.listeners.len();
                self.listeners.retain(|listener| listener.id != id);
                number(usize::from(self.listeners.len() < count))
            }
            _ => return Ok(None),
        }))
    }
    pub fn listens(&self) -> bool {
        !self.listeners.is_empty()
    }
    /// Tell the functions that listen of what changed, just before the screen is drawn.
    pub fn tell_listeners(&mut self, out: &mut dyn Write) -> Result<()> {
        if self.listeners.is_empty() {
            return Ok(());
        }
        let mut files: Vec<_> = self
            .listeners
            .iter()
            .map(|listener| listener.file)
            .collect();
        files.sort_unstable();
        files.dedup();
        for file in files {
            self.tell_changes(file, out)?;
        }
        Ok(())
    }
    pub(crate) fn tell_changes(&mut self, file: usize, out: &mut dyn Write) -> Result<()> {
        let told: Vec<_> = self
            .listeners
            .iter()
            .filter(|listener| listener.file == file)
            .cloned()
            .collect();
        let on = !told.is_empty();
        // A text that was read again listens from here on.
        let heard = self.there_do(file, |editor| {
            std::mem::replace(&mut editor.buffer.lines.heard, on.then(Default::default))
        });
        let Some(heard) = heard.flatten() else {
            return Ok(());
        };
        let Some(whole) = heard.whole() else {
            return Ok(());
        };
        let all = heard.all.iter().map(|change| {
            dictionary([
                ("lnum", number(change.row)),
                ("end", number(change.end)),
                ("added", Number(change.added as i64)),
                ("col", number(change.col)),
            ])
        });
        let all: Value = all.collect::<Vec<_>>().into();
        let Value::List(list) = &all else {
            return Ok(());
        };
        let held = Held::new(list, true);
        let lock = std::mem::replace(&mut self.lock, Lock::Text);
        let mut done = Ok(());
        // Measured: the last one that was added is told first.
        for listener in told.iter().rev() {
            let given = vec![
                number(file),
                number(whole.row),
                number(whole.end),
                Number(whole.added as i64),
                all.clone(),
            ];
            done = done.and(self.call_value(&listener.callback, given, out).map(drop));
        }
        self.lock = lock;
        drop(held);
        done
    }
}
