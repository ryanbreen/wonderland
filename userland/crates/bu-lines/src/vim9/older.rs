//! What the older language sees of the names of a script of this one: Vim's reference manual,
//! vim9.txt, vim9-access-modes and :import.
use super::{
    scopes::{Entry, Hold, Import},
    types::{Fit, Type},
};
use crate::{
    functions::WHOLE,
    value::{Dict, Value},
    Editor, Result,
};

impl Editor {
    /// The value of a variable that has the name `s:name` or `file#name`, if a script of this
    /// language has it. An imported script is a dictionary of what it exports.
    pub(crate) fn value_of_new(&self, name: &[u8]) -> Option<Value> {
        if self.nine.scripts.is_empty() {
            return None;
        }
        if let Some(own) = name.strip_prefix(b"s:") {
            let scope = self.nine.scripts.get(&self.script)?;
            let entry = scope.names.borrow().get(own).cloned();
            return match entry? {
                Entry::Var(var) if scope.new => Some(var.value()),
                Entry::Import(import) => self.exports_of(&import),
                Entry::Class(class, _) => Some(Value::Class(Some(class))),
                _ => None,
            };
        }
        if name.contains(&b'#') {
            return self.exported_var(name).map(|var| var.value());
        }
        None
    }
    /// The arguments of :call with s: in front, if they start with an import and a dot.
    pub(crate) fn of_import(&self, args: &[u8]) -> Option<Vec<u8>> {
        let args = args.trim_ascii_start();
        let count = super::text::word_length(args);
        if count == 0 || self.speaks_new() || args.get(count) != Some(&b'.') {
            return None;
        }
        let scope = self.nine.scripts.get(&self.script)?;
        let is = matches!(
            scope.names.borrow().get(&args[..count]),
            Some(Entry::Import(_))
        );
        is.then(|| [b"s:", args].concat())
    }
    fn exports_of(&self, import: &Import) -> Option<Value> {
        let scope = self.nine.scripts.get(&import.script.get())?;
        let mut all = std::collections::BTreeMap::new();
        for (name, entry) in scope.names.borrow().iter() {
            let value = match entry {
                Entry::Var(var) if var.exported.get() => var.value(),
                Entry::Function(def) if def.exported.get() => {
                    super::named_def(self, def)
                }
                Entry::Class(class, true) => Value::Class(Some(class.clone())),
                _ => continue,
            };
            all.insert(name.clone(), value);
        }
        Some(Value::Dict(Dict::new(all)))
    }
    /// Give such a variable a value, or only find out whether it can have it.
    pub(crate) fn set_of_new(
        &mut self,
        name: &[u8],
        value: &Value,
        writes: bool,
    ) -> Option<Result<()>> {
        if self.nine.scripts.is_empty() {
            return None;
        }
        if let Some(own) = name.strip_prefix(b"s:") {
            let var = self.script_slot(self.script, own)?;
            if var.hold.get() != Hold::Free {
                return Some(Err(self.blame(own, "E46: Cannot change read-only variable")));
            }
            let kind = var.kind.borrow().clone();
            let may = self.slot_is_free(&var.slot, true, Some(name));
            if let Err(error) = may.and_then(|()| self.fits_type(&kind, value)) {
                return Some(Err(error));
            }
            if writes {
                drop(var.slot.replace(value.clone()));
            }
            return Some(Ok(()));
        }
        let var = self.exported_var(name).filter(|_| name.contains(&b'#'))?;
        if var.hold.get() != Hold::Free {
            return Some(Err(self.blame(name, crate::value::FIXED)));
        }
        let kind = var.kind.borrow().clone();
        let may = self.slot_is_free(&var.slot, true, Some(name));
        if let Err(error) = may.and_then(|()| self.fits_type(&kind, value)) {
            return Some(Err(error));
        }
        if writes {
            drop(var.slot.replace(value.clone()));
        }
        Some(Ok(()))
    }
    fn fits_type(&mut self, kind: &Type, value: &Value) -> Result<()> {
        if kind.is_open() || kind.admits(value) && kind.takes(&Type::of(value)) != Fit::No {
            return Ok(());
        }
        let text = super::expressions::mismatch(kind, &Type::of(value), 0);
        self.detail = text.into_bytes();
        Err(WHOLE)
    }
}
