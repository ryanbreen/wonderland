//! less(1) PROMPTS. Evaluate nested conditionals iteratively, so the
//! depth of an environment-supplied prompt cannot exhaust the stack.
use super::{
    command::{self, Part},
    layout::Page,
    Options, Source,
};
use std::{io, os::unix::ffi::OsStrExt};

/// A share as a percentage, where a half goes to the even neighbor.
fn percent(part: usize, all: usize) -> usize {
    let (part, all) = (part as u128 * 100, all as u128);
    let (whole, rest) = (part / all, part % all);
    (whole + u128::from(2 * rest + whole % 2 > all)) as usize
}

pub struct PromptInfo<'a> {
    pub opt: &'a Options,
    pub page: &'a Page,
    pub index: usize,
    pub first: bool,
    pub shift: usize,
    pub height: usize,
    /// Where the link leads that is about to be opened.
    pub uri: Option<&'a [u8]>,
}
impl PromptInfo<'_> {
    fn value(&self, src: &mut Source, kind: u8, which: u8) -> io::Result<Option<Vec<u8>>> {
        let name = self.opt.files[self.index].as_bytes();
        let numeric = |n: usize| Some(n.to_string().into_bytes());
        let line = match which {
            b'b' => self.height.saturating_sub(1),
            b'B' => usize::MAX,
            b'j' => self.opt.target(self.height),
            b'm' => self.height / 2,
            _ => 0,
        };
        let at = self
            .page
            .starts
            .get(line)
            .copied()
            .unwrap_or(self.page.below);
        let known = !src.pipe || src.eof;
        let height = self.height.saturating_sub(self.page.header).max(1);
        Ok(match kind {
            b'f' | b'g' if name != b"-" => Some(name.to_vec()),
            b'F' if name != b"-" => name.rsplit(|&b| b == b'/').next().map(<[u8]>::to_vec),
            b'E' => Some(
                self.opt
                    .env("VISUAL")
                    .or_else(|| self.opt.env("EDITOR"))
                    .unwrap_or_else(|| usual_editor().into())
                    .as_bytes()
                    .to_vec(),
            ),
            b'T' => Some(if self.opt.tag.is_some() {
                b"tag".to_vec()
            } else {
                b"file".to_vec()
            }),
            b'i' => numeric(self.index + 1),
            b'm' => numeric(self.opt.files.len()),
            // The places of a tag are no list of files.
            b'x' if self.opt.tag.is_some() => None,
            b'x' => self
                .opt
                .files
                .get(self.index + 1)
                .map(|s| s.as_bytes().to_vec()),
            b'o' => self.uri.map(<[u8]>::to_vec),
            b'c' => numeric(self.shift),
            b'b' => numeric(at),
            b's' | b'B' if known => numeric(src.len),
            b'p' if known && src.len != 0 => numeric(percent(at, src.len)),
            b'L' if !self.opt.no_lines => {
                // Before the end of a pipe there is no count.
                src.count_lines()?;
                src.total.and_then(numeric)
            }
            b'D' if known && !self.opt.no_lines => {
                src.count_lines()?;
                src.total.and_then(|n| numeric(n.div_ceil(height)))
            }
            b'l' | b'd' | b'P' if !self.opt.no_lines && src.len > 0 => {
                // Below the end stands the last line.
                let line = src.prev(at.saturating_add(1).min(src.len), false)?;
                let mut n = src.number(line)?;
                if n.is_none() {
                    src.count_lines()?;
                    n = src.number(line)?;
                }
                let Some(n) = n else {
                    return Ok(None);
                };
                match kind {
                    b'd' => numeric(n.div_ceil(height)),
                    b'P' if known => {
                        src.count_lines()?;
                        // The place where the line starts, among all that
                        // lines start at and the end.
                        src.total.and_then(|total| numeric(percent(n, total + 1)))
                    }
                    b'P' => None,
                    _ => numeric(n),
                }
            }
            _ => None,
        })
    }

    pub fn expand(&self, src: &mut Source, form: &[u8]) -> io::Result<Vec<u8>> {
        Ok(command::text(&self.parts(src, form)?))
    }

    /// What a form stands for, with the names of files apart from the text.
    pub fn parts(&self, src: &mut Source, form: &[u8]) -> io::Result<Vec<Part>> {
        let mut done = Vec::new();
        let mut out = Vec::new();
        let mut parents = Vec::new();
        let mut show = true;
        let mut bytes = form.iter().copied().peekable();
        while let Some(c) = bytes.next() {
            match c {
                b'\\' => {
                    let b = bytes.next().unwrap_or(c);
                    if show {
                        out.push(b)
                    }
                }
                // Outside a conditional, a colon skips to the next period.
                b':' if parents.is_empty() => {
                    parents.push(true);
                    show = false
                }
                b':' => show = parents.last() == Some(&true) && !show,
                b'.' => show = parents.pop().unwrap_or(true),
                b'?' | b'%' => {
                    let Some(k) = bytes.next() else { break };
                    let pos = if b"bdlpP".contains(&k) {
                        bytes.next_if(|b| b"tmbBj".contains(b)).unwrap_or(b't')
                    } else {
                        0
                    };
                    if c == b'?' {
                        parents.push(show);
                        show = show
                            && match k {
                                b'e' => self.page.end,
                                b'n' => self.first,
                                b'a' => !(out.is_empty() && done.is_empty()),
                                b'm' => self.opt.files.len() > 1,
                                b'c' => self.shift != 0,
                                _ => self.value(src, k, pos)?.is_some(),
                            };
                    } else if show {
                        if k == b't' {
                            while out.last() == Some(&b' ') {
                                out.pop();
                            }
                        } else if let Some(value) = self.value(src, k, pos)? {
                            if b"fFgx".contains(&k) {
                                done.push(Part::Text(std::mem::take(&mut out)));
                                done.push(Part::Name(value, k == b'g'));
                            } else if k == b'o' {
                                done.push(Part::Text(std::mem::take(&mut out)));
                                done.push(Part::Word(value));
                            } else {
                                out.extend(value)
                            }
                        } else if b"bBcDdEfFgilLmopPsTx".contains(&k) {
                            out.push(b'?')
                        }
                    }
                }
                _ if show => out.push(c),
                _ => (),
            }
        }
        done.push(Part::Text(out));
        Ok(done)
    }

    pub fn label(&self, src: &mut Source, kind: u8) -> io::Result<Vec<u8>> {
        if kind == b'w' && !self.opt.prompts.contains_key(&kind) {
            return Ok(waiting(self.opt));
        }
        self.expand(src, self.opt.prompt(kind))
    }
}

/// Debian's name for the editor that the system prefers, where it is there, and vi elsewhere.
fn usual_editor() -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let there = std::env::split_paths(&path).any(|folder| {
        let file = std::fs::metadata(folder.join("editor"));
        file.is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    });
    if there {
        "editor"
    } else {
        "vi"
    }
}

/// What less says while more is to come from a pipe or a file.
pub(crate) fn waiting(opt: &Options) -> Vec<u8> {
    let key = opt.intr;
    let mut msg = b"Waiting for data... (".to_vec();
    if key.is_ascii_control() {
        msg.extend([b'^', key ^ 64])
    } else {
        msg.push(key)
    }
    msg.extend_from_slice(b" or interrupt to abort)");
    msg
}
