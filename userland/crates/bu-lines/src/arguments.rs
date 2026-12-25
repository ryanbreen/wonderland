//! Changes to the argument list: Vim's reference manual, editing.txt, argument-list.
use super::{address::number, commands::words, names::matches, Editor, Result, ADDRESS};
use std::{collections::HashSet, io::Write};

/// What a command does with the argument list.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arguments {
    /// Go to a file of the list by its number.
    Go,
    Add,
    /// Add files, and open the first of them.
    Edit,
    Delete,
    /// Keep the first of each name.
    Unique,
}

impl Editor {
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
