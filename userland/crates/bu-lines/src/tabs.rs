//! The commands for tab pages: Vim's reference manual, tabpage.txt. The screen editor has the
//! pages, and here is which of them a command means.
use super::{
    address::number,
    buffers::{Each, Leaving},
    maps::{Side, TabCommand, WindowCommand},
    more::More,
    Editor, Input, Result, ADDRESS,
};
use std::io::Write;

pub(crate) const BAD_NUMBER: &str = "Not the number of a tab page";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tabs {
    /// A page for another file, or for a new text.
    New,
    /// A page for a file that the option path leads to.
    Find,
    /// A command whose window comes in a page of its own.
    Placed,
    Next,
    Previous,
    First,
    Last,
    Close,
    Only,
    Move,
    List,
    /// Run a command in each page.
    Each,
}

impl Editor {
    /// The page that an argument names: N, $, #, or + or - with a distance.
    fn page_of(&mut self, args: &[u8], least: usize) -> Result<usize> {
        let (here, last) = (self.tab.max(1), self.tabs.max(1));
        let mut s = args;
        let sign = match s.first() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => 0,
        };
        s = &s[usize::from(sign != 0)..];
        let found = match (sign, s) {
            (0, b"$") => Some(last),
            (0, b"#") => Some(self.last_tab),
            _ => match number(&mut s)? {
                _ if !s.is_empty() => None,
                Some(n) if sign == 0 => Some(n),
                by if sign != 0 => {
                    let by = isize::try_from(by.unwrap_or(1)).map_err(|_| ADDRESS)?;
                    here.checked_add_signed(sign * by)
                }
                _ => None,
            },
        };
        let found = found.filter(|page| (least..=last).contains(page));
        found.ok_or_else(|| self.blame(args, BAD_NUMBER))
    }

    pub(crate) fn tab_command(
        &mut self,
        what: Tabs,
        range: Option<(usize, usize)>,
        force: bool,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (here, last) = (self.tab.max(1), self.tabs.max(1));
        let given = range.map(|(_, at)| at);
        if given.is_some_and(|at| at > last) && what != Tabs::Previous {
            return Err(ADDRESS);
        }
        let command = match what {
            Tabs::New | Tabs::Find | Tabs::Placed => {
                let name = match what {
                    Tabs::Find => self.name_in_path(args, 1)?,
                    _ => args.to_vec(),
                };
                let args = &name[..];
                let before = self.shape;
                self.shape.0 = Side::Page(given.unwrap_or(here));
                let result = match what {
                    Tabs::New | Tabs::Find => {
                        let new = More::SplitNew { across: false };
                        self.more(new, false, None, args, input, out)
                    }
                    _ if args.is_empty() => Ok(()),
                    _ => {
                        let named = super::modifiers::Modifier::Paged.named(false, given);
                        self.with_modifier(named, |editor| {
                            editor.keeps_mods = true;
                            editor.execute(args, input, out)
                        })
                    }
                };
                self.shape = before;
                return result;
            }
            Tabs::Each => {
                let each = Each {
                    list: None,
                    begun: false,
                    pages: true,
                    range: range.map_or((1, last), |(low, high)| (low.max(1), high.max(1))),
                    how: Leaving::default(),
                    command: args.to_vec(),
                };
                return self.in_each(each, input, out);
            }
            Tabs::Next => TabCommand::Go(match (args, given) {
                (b"", None) => here % last + 1,
                (b"", Some(at)) => at.max(1),
                _ => self.page_of(args, 1)?,
            }),
            Tabs::Previous => {
                let mut s = args;
                let back = match number(&mut s)? {
                    _ if !s.is_empty() => None,
                    None => Some(given.unwrap_or(1)),
                    back => back,
                };
                let back = back.filter(|&back| back > 0);
                let back = back.ok_or_else(|| self.blame(args, BAD_NUMBER))?;
                TabCommand::Go((here - 1 + last - back % last) % last + 1)
            }
            Tabs::First => TabCommand::Go(1),
            Tabs::Last => TabCommand::Go(last),
            Tabs::Close | Tabs::Only => {
                let page = match args {
                    b"" => given.unwrap_or(here).max(1),
                    _ => self.page_of(args, 1)?,
                };
                match what {
                    Tabs::Close => TabCommand::Close { page, force },
                    _ => TabCommand::Only { page, force },
                }
            }
            Tabs::Move => TabCommand::Move(match args {
                b"" => given.unwrap_or(last),
                [b'-', ..] => self.page_of(args, 1)? - 1,
                _ => self.page_of(args, 0)?,
            }),
            Tabs::List => TabCommand::List,
        };
        self.window_command(WindowCommand::Tab(command), out)?;
        Ok(())
    }
}
