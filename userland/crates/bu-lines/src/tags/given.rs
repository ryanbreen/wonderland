//! gettagstack() and settagstack(): Vim's reference manual, builtin.txt.
use super::{Definition, Visit, EMPTY};
use crate::{
    builtin::number,
    editing::{dictionary, item},
    popups::items,
    value::Value,
    Editor, Result,
};
use std::{io::Write, rc::Rc};
use Value::{Number, Text};

/// Vim's reference manual, tagstack.
const MOST: usize = 20;

impl Editor {
    pub(crate) fn on_tag_stack(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let gets = name == b"gettagstack";
        if !gets && name != b"settagstack" {
            return Ok(None);
        }
        let here = given.is_empty();
        let shape = match here {
            true => None,
            false => self.window_on(0, &given[0], out)?,
        };
        if !here && shape.is_none() {
            return Ok(Some(if gets { dictionary([]) } else { Number(-1) }));
        }
        let run = |editor: &mut Self| match gets {
            true => Ok(editor.stack_known()),
            false => editor.set_stack(&given[1], given.get(2)),
        };
        Ok(Some(match shape {
            Some(shape) => self.in_window_do(&shape, out, |editor, _| run(editor))?,
            None => run(self)?,
        }))
    }
    fn stack_known(&self) -> Value {
        let known = |visit: &Visit| {
            let row = visit.line.filter(|_| visit.file == self.number);
            let row = row
                .and_then(|line| self.buffer.position(line))
                .unwrap_or(visit.row);
            let from = [visit.file, row, visit.col + 1, 0].map(number).to_vec();
            let mut parts = vec![
                ("tagname", Text(visit.name.clone())),
                ("from", from.into()),
                ("matchnr", number(visit.which)),
                ("bufnr", number(visit.shows)),
            ];
            parts.extend(visit.data.clone().map(|data| ("user_data", data)));
            dictionary(parts)
        };
        let all: Vec<_> = self.tag_stack.visits.iter().map(known).collect();
        dictionary([
            ("length", number(all.len())),
            ("curidx", number(self.tag_stack.at + 1)),
            ("items", all.into()),
        ])
    }
    fn set_stack(&mut self, wanted: &Value, action: Option<&Value>) -> Result<Value> {
        let action = action.map_or(Ok(b"r".to_vec()), Value::text)?;
        if !matches!(&action[..], b"a" | b"r" | b"t") {
            let shown = [b"'", &action[..], b"'"].concat();
            return Err(self.blame(&shown, "E962: Invalid action:"));
        }
        let all = item(wanted, "items").map(|all| items(&all)).transpose()?;
        if let Some(at) = item(wanted, "curidx") {
            let at = usize::try_from(at.number()? - 1).unwrap_or(0);
            self.tag_stack.at = at.min(self.tag_stack.visits.len());
        }
        let Some(all) = all else {
            return Ok(Number(0));
        };
        match &action[..] {
            b"r" => self.tag_stack.visits.clear(),
            b"t" => self.tag_stack.visits.truncate(self.tag_stack.at),
            _ => {}
        }
        for wanted in &all {
            let from = item(wanted, "from").and_then(|from| items(&from).ok());
            let Some(from) = from.filter(|from| from.len() == 4) else {
                continue;
            };
            let part = |at: usize| usize::try_from(from[at].number().unwrap_or(0)).unwrap_or(0);
            let Some(name) = item(wanted, "tagname").and_then(|name| name.text().ok()) else {
                continue;
            };
            let count =
                |name| item(wanted, name).and_then(|n| usize::try_from(n.number().ok()?).ok());
            let file = match part(0) {
                0 => self.number,
                file => file,
            };
            self.tag_stack.visits.push(Visit {
                name,
                all: Rc::default(),
                which: count("matchnr").unwrap_or(1).max(1),
                file,
                row: part(1).max(1),
                line: None,
                col: part(2).saturating_sub(1),
                shows: count("bufnr").unwrap_or(0),
                data: item(wanted, "user_data"),
            });
        }
        let visits = &mut self.tag_stack.visits;
        let extra = visits.len().saturating_sub(MOST);
        visits.drain(..extra);
        self.tag_stack.at = visits.len();
        Ok(Number(0))
    }
    /// The definitions of a tag of the stack, which a script can have put there with its name
    /// alone.
    pub(super) fn visited(&mut self, at: usize) -> Result<(Rc<[Definition]>, usize)> {
        let visit = self.tag_stack.visits.get(at).ok_or(EMPTY)?;
        let (name, which) = (visit.name.clone(), visit.which);
        if !visit.all.is_empty() {
            return Ok((visit.all.clone(), which));
        }
        let all = self.definitions_of(&name)?.1;
        let which = which.min(all.len());
        if let Some(visit) = self.tag_stack.visits.get_mut(at) {
            (visit.all, visit.which) = (all.clone(), which);
        }
        Ok((all, which))
    }
}
