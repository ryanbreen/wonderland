//! The expansion of references to variables and functions.
use crate::{
    functions::Function,
    text::{closing, is_space, replace_words, Pattern, Str},
    Make, Res,
};
use std::rc::Rc;

/// How deep references may stand in one another. A program that ran out of stack would end
/// without a word.
pub const DEEPEST: usize = 4000;

impl Make {
    pub fn expand(&mut self, text: &[u8]) -> Res<Vec<u8>> {
        let mut out = Vec::with_capacity(text.len());
        self.expand_into(text, &mut out)?;
        Ok(out)
    }

    pub fn expand_into(&mut self, text: &[u8], out: &mut Vec<u8>) -> Res<()> {
        let mut rest = text;
        while let Some(at) = bu_bytes::find_byte(rest, b'$') {
            out.extend_from_slice(&rest[..at]);
            rest = &rest[at + 1..];
            let Some(&letter) = rest.first() else {
                out.push(b'$');
                return Ok(());
            };
            rest = &rest[1..];
            match letter {
                b'$' => out.push(b'$'),
                b'(' | b'{' => {
                    let used = self.expand_reference(rest, letter, out)?;
                    rest = &rest[used..];
                }
                letter if is_space(letter) => {}
                letter => self.expand_named(&[letter], out)?,
            }
        }
        out.extend_from_slice(rest);
        Ok(())
    }

    /// Expand what stands behind a `$(`, and say how much of the text it is.
    fn expand_reference(&mut self, text: &[u8], open: u8, out: &mut Vec<u8>) -> Res<usize> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(self.fail("references are nested too deeply"));
        }
        if let Some((function, start)) = Function::at(text) {
            let used = self.expand_function(function, text, start, open, out)?;
            self.depth -= 1;
            return Ok(used);
        }
        // Only a name with a reference inside has pairs of its own.
        let close = if open == b'(' { b')' } else { b'}' };
        let first = bu_bytes::find_byte(text, close).filter(|&at| bu_bytes::find_byte(&text[..at], b'$').is_none());
        let Some(end) = first.or_else(|| closing(text, open)) else {
            if bu_bytes::find_byte(text, close).is_none() {
                return Err(self.fail("unterminated variable reference"));
            }
            // In $($(A) only the inner one has its end. It and the rest of the text count for nothing.
            self.depth -= 1;
            return Ok(text.len());
        };
        let inside = &text[..end];
        if bu_bytes::find_byte(inside, b'$').is_some() {
            let inside = self.expand(inside)?;
            self.expand_name_or_change(&inside, out)?;
        } else {
            self.expand_name_or_change(inside, out)?;
        }
        self.depth -= 1;
        Ok(end + 1)
    }

    /// `NAME` or `NAME:FROM=TO`.
    fn expand_name_or_change(&mut self, inside: &[u8], out: &mut Vec<u8>) -> Res<()> {
        let colon = bu_bytes::find_byte(inside, b':');
        let change = colon.and_then(|colon| {
            let rest = &inside[colon + 1..];
            let equal = change_equal(rest)?;
            Some((&inside[..colon], &rest[..equal], &rest[equal + 1..]))
        });
        let Some((name, from, to)) = change else {
            return self.expand_named(inside, out);
        };
        let mut value = Vec::new();
        self.expand_named(name, &mut value)?;
        let mut pattern = Pattern::new(from);
        let to = if pattern.is_plain() {
            pattern = Pattern { before: Vec::new(), after: Some(from.to_vec()) };
            Pattern { before: Vec::new(), after: Some(to.to_vec()) }
        } else {
            Pattern::new(to)
        };
        replace_words(&value, &pattern, &to, out);
        Ok(())
    }

    fn expand_named(&mut self, name: &[u8], out: &mut Vec<u8>) -> Res<()> {
        match self.find(name) {
            Some((value, false)) => {
                out.extend_from_slice(&value);
                Ok(())
            }
            Some((value, true)) => self.expand_variable(name, &value, false, out),
            None => {
                self.warn_undefined(name);
                Ok(())
            }
        }
    }

    /// Expand the value of a variable. Only `call` may do so while that goes on already.
    pub fn expand_variable(&mut self, name: &[u8], value: &Str, called: bool, out: &mut Vec<u8>) -> Res<()> {
        if bu_bytes::find_byte(value, b'$').is_none() {
            out.extend_from_slice(value);
            return Ok(());
        }
        // What goes wrong inside is where the value stands.
        let place = self.place_of(name).filter(|place| !place.file.is_empty());
        let outer = place.map(|place| self.value_place.replace(place));
        let this = Rc::as_ptr(value).cast::<u8>();
        if !called && self.active.iter().rev().any(|&(other, calls)| other == this && !calls) {
            if self.shells > 0 {
                // For the environment of a `$(shell)` it has the value that came with make's own.
                if let Some((_, value)) = self.first_environment.iter().find(|(other, _)| **other == *name) {
                    out.extend_from_slice(value);
                }
                if let Some(outer) = outer {
                    self.value_place = outer;
                }
                return Ok(());
            }
            let mut text = b"Recursive variable '".to_vec();
            text.extend_from_slice(name);
            text.extend_from_slice(b"' references itself (eventually)");
            return Err(self.fail_bytes(text));
        }
        self.active.push((this, called));
        let value = value.clone();
        let done = self.expand_into(&value, out);
        self.active.pop();
        if let (Ok(()), Some(outer)) = (&done, outer) {
            self.value_place = outer;
        }
        done
    }

    pub fn warn_undefined(&mut self, name: &[u8]) {
        if !self.options.warn_undefined || is_quiet(name) {
            return;
        }
        // `$(@D)` is the directory of `$@`.
        let name = match name {
            [letter, b'D' | b'F'] if b"@%*<^+?".contains(letter) => &name[..1],
            _ => name,
        };
        let mut text = b"warning: undefined variable '".to_vec();
        text.extend_from_slice(name);
        text.push(b'\'');
        self.say_here(&text);
    }
}

/// The `=` of a change of endings. One behind a backslash belongs to the ending.
fn change_equal(text: &[u8]) -> Option<usize> {
    bu_bytes::find_byte(text, b'=')
}

/// Names that a makefile may ask for though nothing gave them a value.
fn is_quiet(name: &[u8]) -> bool {
    match name {
        b"MAKECMDGOALS" | b"MAKE_RESTARTS" | b"MAKE_TERMOUT" | b"MAKE_TERMERR" | b"MAKEOVERRIDES" | b".DEFAULT_GOAL" | b"-*-command-variables-*-" | b"VPATH" => {
            true
        }
        _ => false,
    }
}
