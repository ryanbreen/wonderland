//! Changes to the argument list: Vim's reference manual, editing.txt, argument-list.
use super::{address::number, commands::words, names::matches, Editor, Input, Result, ADDRESS};
use std::{collections::HashSet, io::Write};

/// What a command does with the argument list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Arguments {
    /// Go to a file of the list by its number.
    Go,
    Add,
    /// Add files, and open the first of them.
    Edit,
    Delete,
    /// Keep the first of each name.
    Unique,
    /// Take a list that this window has for itself, or the one that windows share.
    Own,
    Shared,
}

impl Editor {
    /// The number of the argument list, and which of its files the window has.
    pub fn argument_at(&self) -> (usize, usize) {
        (self.argument_list, self.index)
    }
    pub(crate) fn argument_list(&self) -> usize {
        self.argument_list
    }
    pub(crate) fn argument_names(&self) -> &[Vec<u8>] {
        &self.arguments
    }
    /// Take the argument list of another window.
    pub fn enter_arguments(&mut self, (list, index): (usize, usize)) {
        self.index = index;
        if list != self.argument_list {
            let next = self.argument_lists.remove(&list).unwrap_or_default();
            let own = std::mem::replace(&mut self.arguments, next);
            let from = std::mem::replace(&mut self.argument_list, list);
            self.argument_lists.insert(from, own);
        }
        self.index = self.index.min(self.arguments.len().saturating_sub(1));
    }
    /// The files of the list with a number.
    pub(crate) fn names_of_list(&self, list: usize) -> &[Vec<u8>] {
        match list == self.argument_list {
            true => &self.arguments,
            false => self.argument_lists.get(&list).map_or(&[], |names| names),
        }
    }
    /// :arglocal and :argglobal, which go on as :args does with names.
    fn choose_arguments(&mut self, own: bool) {
        let place = self.argument_at();
        if !own {
            return self.enter_arguments((0, place.1));
        }
        let shared = self.names_of_list(0).to_vec();
        let last = self.argument_lists.keys().next_back().copied();
        let list = last.unwrap_or(0).max(self.argument_list) + 1;
        self.argument_lists.insert(list, shared);
        self.enter_arguments((list, place.1));
    }

    pub(crate) fn change_arguments(
        &mut self,
        what: Arguments,
        range: Option<(usize, usize)>,
        args: &[u8],
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let count = self.arguments.len();
        let past = range.filter(|&(_, high)| high > count);
        match what {
            Arguments::Go => {
                let mut rest = args;
                let number = number(&mut rest)?;
                if !rest.is_empty() {
                    return Err(self.blame(args, "Trailing characters"));
                }
                let wanted = number.or(range.map(|r| r.1)).unwrap_or(self.index + 1);
                self.go_to_argument(wanted.saturating_sub(1), force, out)
            }
            Arguments::Own | Arguments::Shared => {
                let place = self.argument_at();
                self.choose_arguments(what == Arguments::Own);
                if args.is_empty() {
                    return Ok(());
                }
                let mut nothing = std::io::empty();
                let mut line = [b"args", &b"!"[..usize::from(force)], b" "].concat();
                line.extend(args);
                let result = self.execute(&line, &mut Input::typed(&mut nothing), out);
                if result.is_err() {
                    self.enter_arguments(place);
                }
                result
            }
            // Measured: there can be nothing to delete.
            Arguments::Delete if args.is_empty() && count == 0 => match range {
                None => Err("E610: No argument to delete"),
                Some((_, 0..=1)) => Ok(()),
                Some(_) => Err(ADDRESS),
            },
            _ if past.is_some() => Err(ADDRESS),
            Arguments::Add | Arguments::Edit => {
                let mut new = self.filenames(args)?;
                if new.is_empty() {
                    match what {
                        Arguments::Edit => return Err("Argument required"),
                        // A text without a name has none to add.
                        _ if self.name.is_empty() => return Ok(()),
                        _ => new.push(self.name.clone()),
                    }
                }
                let at = range.map_or(self.index + 1, |r| r.1).min(count);
                if count > 0 && at <= self.index {
                    self.index += new.len();
                }
                let first = new[0].clone();
                self.arguments.splice(at..at, new);
                self.list_arguments();
                match what {
                    Arguments::Edit => {
                        self.go_to_file(at, &first, force, out)?;
                        self.go_on_from(at);
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
            Arguments::Delete if args.is_empty() => {
                let (low, high) = range.unwrap_or((self.index + 1, self.index + 1));
                if high > count {
                    return Err(ADDRESS);
                }
                // Measured: 0 is the first one.
                let (low, high) = (low.max(1), high.max(1));
                self.keep_arguments(|at, _| !(low..=high).contains(&(at + 1)));
                Ok(())
            }
            Arguments::Delete if range.is_some() => Err("Invalid argument"),
            Arguments::Delete => {
                for word in words(args) {
                    let pattern = self.pattern_of(word)?;
                    let named =
                        |name: &[u8]| word == b"##" || matches(&pattern.text, &pattern.wild, name);
                    if !self.arguments.iter().any(|name| named(name)) {
                        return Err(self.blame(word, "No such argument"));
                    }
                    self.keep_arguments(|_, name| !named(name));
                }
                Ok(())
            }
            Arguments::Unique => {
                let mut seen = HashSet::new();
                if let Some(name) = self.arguments.get(self.index) {
                    // The current one becomes the first of its name.
                    let first = self.arguments.iter().position(|other| other == name);
                    self.index = first.unwrap_or(self.index);
                }
                self.keep_arguments(|_, name| seen.insert(name.to_vec()));
                Ok(())
            }
        }
    }

    /// Take names out of the list. The current one stays where it is, or the one after it
    /// takes its place.
    fn keep_arguments(&mut self, mut keep: impl FnMut(usize, &[u8]) -> bool) {
        let (here, mut at) = (self.index, 0);
        self.arguments.retain(|name| {
            let keep = keep(at, name);
            self.index -= usize::from(!keep && at < here);
            at += 1;
            keep
        });
        self.index = self.index.min(self.arguments.len().saturating_sub(1));
    }
}
