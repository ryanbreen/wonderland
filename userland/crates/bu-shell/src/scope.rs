//! Which variable a name stands for while a function or a command has one of
//! its own, and what is left of that one at the end.
//!
//! bash(1) says that a function's local variables hide those of its callers,
//! and that `x=1 command` changes the environment of that command alone. How
//! these meet comes from runs of the original:
//!
//! - A name stands for one stack of variables. The one at the bottom is
//!   outside every function. A call and a command each put at most one of
//!   their own on top, which takes nothing over from the one below besides,
//!   for `x+=1 command`, the value.
//! - An assignment before a function call belongs to that call. `local x`
//!   there is the same variable, and keeps the value. In a function that it
//!   calls, `local x` starts with the value too.
//! - `unset` takes away the variable on top, whoever it is of, and the one
//!   below comes back. A local variable of the function that runs stays,
//!   without a value.
//! - At the end of the call or the command its variables go. One from an
//!   assignment that `export`, `readonly`, or `declare -x` or `-r` named goes
//!   to the function around it, with its value and attributes, and from there
//!   to the next one at that end, up to the outside.
//! - `x=1 export x` and the like assign to the variable below at once, and so
//!   does an assignment before a special built-in in POSIX mode at its end.
//! - A child gets the value of the uppermost variable that is exported.
//!
//! dash is simpler. Whatever a function does with a variable of its own, local or from an
//! assignment before the call, ends with the function: `unset`, `export`, and `readonly` too.
//! `unset` leaves it there without a value, and one that was exported still is, so that a later
//! value goes to a child. A child gets what the shell itself sees, and nothing from below.
use crate::{
    ast::Bytes,
    options,
    shell::{Flow, Opt, Shell, Value, Variable},
    toggles::Toggle,
    variables::outside,
};
use std::collections::BTreeMap;

/// One of the variables on top of another one of its name, or of none.
#[derive(Debug)]
pub struct Layer {
    pub name: Bytes,
    /// The one below.
    pub hidden: Option<Variable>,
    /// How many functions run where it belongs, which for an assignment before
    /// a call counts that function. It never falls from one layer to the next.
    pub depth: usize,
    /// The number of the command that is no function and that it was assigned
    /// before, or 0.
    pub command: u64,
    /// Whether it is a local variable of the function.
    pub local: bool,
}

/// The built-in that runs, as far as the assignments before it matter to it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Given {
    /// Its number, or 0 if there are none.
    pub command: u64,
    /// Whether they stay, as before a special built-in in POSIX mode.
    pub lasts: bool,
}

impl Shell {
    /// The layer of the variable that a name stands for, if it is not the one
    /// at the bottom.
    pub fn topmost(&self, name: &[u8]) -> Option<usize> {
        self.layers.iter().rposition(|layer| layer.name == name)
    }

    /// The layer on the variable that is outside every function.
    pub fn bottom(&self, name: &[u8]) -> Option<usize> {
        self.layers.iter().position(|layer| layer.name == name)
    }

    /// The same as `topmost`, if it is of the function that runs.
    fn own_layer(&self, name: &[u8]) -> Option<usize> {
        let depth = self.frames.len();
        let mut own = self.layers.iter().enumerate().rev();
        own.by_ref()
            .take_while(|(_, layer)| layer.depth >= depth)
            .find(|(_, layer)| layer.name == name)
            .map(|(at, _)| at)
    }

    /// Whether the function that runs has a variable of its own.
    pub fn has_own(&self, name: &[u8]) -> bool {
        self.own_layer(name).is_some()
    }

    /// Whether `declare`, `export`, and the like find an assignment to this
    /// name before themselves.
    fn is_given(&self, name: &[u8]) -> Option<usize> {
        let command = self.given.command;
        self.own_layer(name)
            .filter(|&at| command != 0 && self.layers[at].command == command)
    }

    /// Put a variable on top of the one that has the name now.
    fn cover(&mut self, name: &[u8], depth: usize, command: u64, local: bool) {
        self.layers.push(Layer {
            name: name.to_vec(),
            hidden: self.variables.remove(name),
            depth,
            command,
            local,
        });
    }

    /// Take a variable out of the stack of its name, for a caller that gives
    /// its value to the one below.
    fn take_layer(&mut self, at: usize) -> Option<Variable> {
        let layer = self.layers.remove(at);
        let mut above = self.layers[at..].iter_mut();
        if let Some(above) = above.find(|above| above.name == layer.name) {
            return std::mem::replace(&mut above.hidden, layer.hidden);
        }
        match layer.hidden {
            Some(below) => self.variables.insert(layer.name, below),
            None => self.variables.remove(&layer.name),
        }
    }

    /// Take a variable out of the stack of its name, and follow the value that
    /// the name has now.
    fn uncover(&mut self, at: usize) -> Option<Variable> {
        let name = self.layers[at].name.clone();
        let own = self.take_layer(at);
        let below = self.variables.remove(&name);
        self.put_back(name, below);
        own
    }

    /// Start the variable that an assignment before a command makes, with the
    /// value of the one below if it adds to that.
    pub fn give(&mut self, name: &[u8], depth: usize, command: u64, append: bool) {
        let topmost = self.topmost(name).map(|at| &self.layers[at]);
        if topmost.is_some_and(|layer| layer.depth == depth && layer.command == command) {
            return;
        }
        let old = self.variables.get(name).filter(|_| append).cloned();
        self.cover(name, depth, command, false);
        let old = old
            .filter(|old| !old.reference)
            .map(|old| Variable { own: None, ..old });
        self.variables
            .insert(name.to_vec(), old.unwrap_or_default());
    }

    /// Take away the variables of a command that ended, or that did not start.
    /// `lasts` says that all of them stay, and `apart` that they were before
    /// `command`, which hands on less.
    pub fn end_given(&mut self, command: u64, lasts: bool, apart: bool) {
        let depth = self.frames.len();
        while self.layers.last().is_some_and(|layer| layer.depth > depth) {
            self.uncover(self.layers.len() - 1);
        }
        if command == 0 {
            return;
        }
        let mut ended = Vec::new();
        for at in (0..self.layers.len()).rev() {
            let layer = &self.layers[at];
            if layer.depth < depth {
                break;
            }
            if layer.command == command {
                let (name, local) = (layer.name.clone(), layer.local);
                let own = if lasts {
                    self.take_layer(at)
                } else {
                    self.uncover(at)
                };
                ended.extend(own.map(|own| (name, local, own)));
            }
        }
        let status = self.status;
        for (name, local, own) in ended.into_iter().rev() {
            if lasts {
                self.stay_below(&name, own, local);
            } else if own.lasts && apart {
                if depth == 0 || self.own_layer(&name).is_some() {
                    let _ = self.merge(&name, own);
                    let variable = self.variable(&name);
                    variable.lasts |= variable.given;
                }
            } else if own.lasts {
                self.hand_on(&name, own, local);
            }
        }
        self.status = status;
    }

    /// Take away the variables of a function that ended.
    pub fn end_layers(&mut self) {
        let depth = self.frames.len();
        let kept = self.layers.iter().rposition(|layer| layer.depth <= depth);
        let status = self.status;
        for layer in self
            .layers
            .split_off(kept.map_or(0, |at| at + 1))
            .into_iter()
            .rev()
        {
            let own = self.variables.remove(&layer.name);
            self.put_back(layer.name.clone(), layer.hidden);
            if let Some(own) = own.filter(|own| own.lasts) {
                self.hand_on(&layer.name, own, false);
            }
        }
        self.status = status;
    }

    /// Leave only the variables of the first COUNT functions and commands.
    pub fn drop_layers(&mut self, count: usize) {
        while self.layers.len() > count {
            self.uncover(self.layers.len() - 1);
        }
    }

    /// Give a variable to the function that runs now, or to the outside.
    fn hand_on(&mut self, name: &[u8], own: Variable, local: bool) {
        let depth = self.frames.len();
        if let Some(at) = self.own_layer(name) {
            self.layers[at].local |= local;
            let _ = self.merge(name, own);
            let variable = self.variable(name);
            (variable.given, variable.lasts) = (true, true);
        } else if depth == 0 {
            let _ = self.merge(name, own);
        } else {
            self.cover(name, depth, 0, local);
            self.put_back(name.to_vec(), Some(own));
        }
    }

    /// Give a variable to the one below, whoever has that.
    fn stay_below(&mut self, name: &[u8], own: Variable, local: bool) {
        let lasts = own.lasts;
        let _ = self.merge(name, own);
        if let Some(at) = self.own_layer(name) {
            self.layers[at].local |= local;
        }
        if let Some(at) = self.topmost(name) {
            let local = self.layers[at].local;
            let variable = self.variable(name);
            variable.given = true;
            variable.lasts |= lasts || !local;
        }
    }

    /// Assign the value of a variable to another one, which also gets its
    /// attributes.
    fn merge(&mut self, name: &[u8], from: Variable) -> Flow {
        match from.value {
            Value::Unset => {}
            Value::Text(text) => self.assign(name, text)?,
            array if self.can_change(name) => {
                let variable = self.variable(name);
                (variable.value, variable.bare) = (array, from.bare);
            }
            _ => return Err(self.abort()),
        }
        let variable = self.variable(name);
        variable.export |= from.export;
        variable.readonly |= from.readonly;
        variable.integer |= from.integer;
        variable.reference |= from.reference;
        variable.trace |= from.trace;
        variable.letters = from.letters.or(variable.letters);
        Ok(())
    }

    /// For `x=1 export x` and the like, assign to the variable below. True
    /// means that there was such an assignment.
    pub fn settle_given(&mut self, name: &[u8]) -> Flow<bool> {
        let Some(at) = self.is_given(name) else {
            return Ok(false);
        };
        if !self.given.lasts {
            if let Some(own) = self.take_layer(at) {
                self.merge(name, own)?;
            }
            if self.acts_as(44) && self.lenient() && !self.frames.is_empty() {
                // Up to bash 4.4, those of all callers get it too.
                let variable = self.variable(name);
                (variable.given, variable.lasts) = (true, true);
            }
        }
        Ok(true)
    }

    /// Let the variable of an assignment before a call or a command stay after
    /// it. Outside functions, only `declare` can do that for a command.
    pub fn keep_given(&mut self, name: &[u8], declares: bool) {
        let topmost = self.topmost(name).map(|at| &self.layers[at]);
        if topmost.is_some_and(|layer| declares || layer.depth > 0) {
            if let Some(variable) = self.variables.get_mut(name).filter(|v| v.given) {
                variable.lasts = true;
            }
        }
    }

    /// Keep a variable to the function that runs. False means that it cannot
    /// be, and a message says why.
    pub fn make_local(&mut self, command: &str, name: &[u8], inherit: bool) -> bool {
        if self.frames.is_empty() {
            return false;
        }
        let given = self.is_given(name).filter(|_| !self.given.lasts);
        let given = given.and_then(|at| self.take_layer(at));
        if let Some(at) = self.own_layer(name) {
            self.layers[at].local = true;
        } else if !self.start_local(command, name, inherit) {
            return false;
        }
        match given {
            Some(own) => {
                let merged = self.merge(name, own).is_ok();
                self.variable(name).given = false;
                merged
            }
            None => true,
        }
    }

    fn start_local(&mut self, command: &str, name: &[u8], inherit: bool) -> bool {
        let old = self.variables.get(name);
        let fixed = old.is_some_and(|old| old.own.is_some_and(|own| own.is_fixed().0));
        let readonly = old.is_some_and(|old| old.readonly) && self.topmost(name).is_none();
        if readonly || fixed {
            let reason = if readonly {
                "readonly variable"
            } else {
                "variable may not be assigned value"
            };
            self.error_about(&[command.as_bytes(), b": ", name].concat(), reason);
            return false;
        }
        let inherit = inherit || self.toggles.is(Toggle::LocalInherit);
        let new = match old {
            Some(old) if inherit => Variable {
                readonly: false,
                reference: false,
                given: false,
                lasts: false,
                ..old.clone()
            },
            // Without a value it still goes to the environment.
            Some(old) => Variable {
                value: match &old.value {
                    Value::Text(text) if old.given => Value::Text(text.clone()),
                    _ => Value::Unset,
                },
                export: old.export,
                ..Variable::default()
            },
            None => Variable::default(),
        };
        self.cover(name, self.frames.len(), 0, true);
        if name == b"BASH_XTRACEFD" {
            // It can get its value next, which leaves the old file open.
            self.variables.insert(name.to_vec(), new);
            return true;
        }
        self.put_back(name.to_vec(), Some(new));
        if name == b"OPTIND" {
            if let Some(frame) = self.frames.last_mut() {
                frame.getopts = Some(self.getopts.clone());
            }
            self.getopts.1 = 0;
        }
        true
    }

    /// Remove the variable that a name stands for.
    pub fn remove_variable(&mut self, name: &[u8]) {
        let depth = self.frames.len();
        let Some(at) = self.topmost(name) else {
            return self.put_back(name.to_vec(), None);
        };
        let layer = &self.layers[at];
        let here = layer.depth == depth || self.toggles.is(Toggle::LocalUnset);
        if self.dash || layer.local && here {
            let old = self.variables.get(name);
            let unset = Variable {
                export: old.is_some_and(|old| old.export && (old.given || self.dash)),
                ..Variable::default()
            };
            self.put_back(name.to_vec(), Some(unset));
        } else {
            self.uncover(at);
        }
    }

    /// The names of the function's local variables.
    pub fn local_names(&self) -> Vec<Bytes> {
        let depth = self.frames.len();
        let own = self.layers.iter().rev();
        let own = own.take_while(|layer| layer.depth >= depth);
        let own = own.filter(|layer| layer.local && layer.command == 0);
        own.map(|layer| layer.name.clone()).collect()
    }

    /// Do something without the assignments before a command, which come back.
    pub fn without_given<T>(&mut self, command: u64, run: impl FnOnce(&mut Self) -> T) -> T {
        let given = self.take_given(command);
        let result = run(self);
        self.give_back(given);
        result
    }

    /// Take the assignments before a command away until `give_back`. The
    /// commands in a redirection can call functions, unset variables, and have
    /// assignments of their own, and none of that may meet these. Those before
    /// a call, which has not begun, have no number.
    pub fn take_given(&mut self, command: u64) -> Vec<Layer> {
        let depth = self.frames.len();
        let given = |layer: &&Layer| match command {
            0 => layer.depth > depth,
            _ => layer.command == command,
        };
        let count = self.layers.iter().rev().take_while(given).count();
        let mut taken = self.layers.split_off(self.layers.len() - count);
        for layer in taken.iter_mut().rev() {
            self.exchange(layer);
        }
        taken
    }

    pub fn give_back(&mut self, mut given: Vec<Layer>) {
        for layer in &mut given {
            self.exchange(layer);
        }
        self.layers.append(&mut given);
    }

    /// Swap the variable that has the name now with the one that is kept.
    fn exchange(&mut self, layer: &mut Layer) {
        layer.hidden = match layer.hidden.take() {
            Some(kept) => self.variables.insert(layer.name.clone(), kept),
            None => self.variables.remove(&layer.name),
        };
    }

    /// Do something with the variable that is outside every function.
    pub fn at_global<T>(&mut self, name: &[u8], run: impl FnOnce(&mut Self) -> T) -> T {
        let Some(at) = self.bottom(name) else {
            return run(self);
        };
        // Nothing hides it for as long as this takes. `local -n name=name` can
        // have it under another name.
        let mut layers = std::mem::take(&mut self.layers);
        let other = self.is_outside(name).then(|| outside(name));
        if let Some(other) = &other {
            layers[at].hidden = self.variables.remove(other);
        }
        let inner = self.variables.remove(name);
        if let Some(outer) = layers[at].hidden.take() {
            self.variables.insert(name.to_vec(), outer);
        }
        let result = run(self);
        let global = self.variables.remove(name);
        match (other, global) {
            (Some(other), Some(global)) => drop(self.variables.insert(other, global)),
            (_, global) => layers[at].hidden = global,
        }
        self.layers = layers;
        if let Some(inner) = inner {
            self.variables.insert(name.to_vec(), inner);
        }
        if name == b"GLOBIGNORE" {
            self.notice(name);
        }
        result
    }

    /// Give a name the variable that it had before, or none.
    #[inline(never)]
    pub fn put_back(&mut self, name: Bytes, variable: Option<Variable>) {
        if name == b"PATH" {
            self.hashed.clear();
        }
        if name == b"BASH_XTRACEFD" && self.bash {
            let text = variable.as_ref().and_then(Variable::text);
            self.move_trace(text.map(Vec::as_slice));
        }
        if name == b"POSIXLY_CORRECT" && self.bash {
            let on = variable.as_ref().and_then(Variable::text).is_some();
            if on != self.option(Opt::Posix) {
                options::turn_posix(self, on);
            }
        }
        let watched = matches!(
            &name[..],
            b"HISTSIZE" | b"HISTFILESIZE" | b"GLOBIGNORE" | b"BASH_COMPAT"
        );
        let own = watched.then(|| name.clone());
        match variable {
            Some(variable) => drop(self.variables.insert(name, variable)),
            None => drop(self.variables.remove(&name)),
        }
        if let Some(own) = own {
            self.notice(&own);
        }
    }

    /// The text of the exported variables. One that is not exported, or that
    /// has no value, lets the one below through, and an array does not.
    pub fn exported(&self) -> BTreeMap<&[u8], Bytes> {
        let mut found = BTreeMap::new();
        let blocks = |variable: &Variable| variable.is_array() && !variable.bare;
        for layer in self.layers.iter().filter(|_| !self.dash) {
            match &layer.hidden {
                Some(below) if blocks(below) => drop(found.remove(&layer.name[..])),
                Some(below) if below.export && below.own.is_none() => {
                    let text = below.text().cloned();
                    found.extend(text.map(|text| (&layer.name[..], text)));
                }
                _ => {}
            }
        }
        for (name, variable) in &self.variables {
            if blocks(variable) {
                found.remove(&name[..]);
            } else if variable.export {
                let text = match variable.own {
                    None => variable.text().cloned(),
                    Some(_) => self.value(name),
                };
                found.extend(text.map(|text| (&name[..], text)));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests;
