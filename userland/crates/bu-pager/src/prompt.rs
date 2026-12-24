//! less(1) PROMPTS. Evaluate nested conditionals iteratively, so the
//! depth of an environment-supplied prompt cannot exhaust the stack.
use super::{layout::Page, Options, Source};
use std::{env, io, os::unix::ffi::OsStrExt};

pub struct PromptInfo<'a> {
    pub opt: &'a Options,
    pub page: &'a Page,
    pub index: usize,
    pub first: bool,
    pub shift: usize,
    pub height: usize,
}
impl PromptInfo<'_> {
    fn value(&self, src: &mut Source, kind: u8, which: u8) -> io::Result<Option<Vec<u8>>> {
        let name = self.opt.files[self.index].as_bytes();
        let numeric = |n: usize| Some(n.to_string().into_bytes());
        let line = match which {
            b'b' => self.page.offsets.len().saturating_sub(1),
            b'B' => self.page.offsets.len(),
            b'j' => self.opt.target(self.height),
            b'm' => self.height / 2,
            _ => 0,
        };
        let at = self
            .page
            .offsets
            .get(line)
            .copied()
            .unwrap_or(self.page.next.byte);
        let known = !src.pipe || src.eof;
        Ok(match kind {
            b'f' if name != b"-" => Some(name.to_vec()),
            b'F' if name != b"-" => name.rsplit(|&b| b == b'/').next().map(<[u8]>::to_vec),
            b'g' if name != b"-" => {
                let mut out = Vec::new();
                for &b in name {
                    if b" \t\n\\'\"$;|&<>()*?[]{}!~\x60".contains(&b) {
                        out.push(b'\\')
                    }
                    out.push(b)
                }
                Some(out)
            }
            b'E' => Some(
                env::var_os("VISUAL")
                    .or_else(|| env::var_os("EDITOR"))
                    .unwrap_or_else(|| "vi".into())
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
            b'x' => self
                .opt
                .files
                .get(self.index + 1)
                .map(|s| s.as_bytes().to_vec()),
            b'c' => numeric(self.shift),
            b'b' => numeric(at),
            b's' | b'B' if known => numeric(src.len),
            b'p' if known && src.len != 0 => {
                // medium capture rounds the fraction to the nearest percent.
                numeric(((at as u128 * 100 + src.len as u128 / 2) / src.len as u128) as usize)
            }
            b'L' if !self.opt.no_lines => {
                // Before the end of a pipe there is no count.
                src.count_lines()?;
                src.total.and_then(numeric)
            }
            b'D' => src.total.and_then(|n| numeric(n.div_ceil(self.height))),
            b'l' | b'd' | b'P' if !self.opt.no_lines => {
                let Some(n) = src.number(at)? else {
                    return Ok(None);
                };
                match kind {
                    b'd' => numeric(n.div_ceil(self.height)),
                    b'P' => src
                        .total
                        .filter(|&v| v > 0)
                        .and_then(|v| numeric(n.saturating_mul(100) / v)),
                    _ => numeric(n),
                }
            }
            _ => None,
        })
    }

    fn expand(&self, src: &mut Source, form: &[u8]) -> io::Result<Vec<u8>> {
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
                                b'a' => !out.is_empty(),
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
                            out.extend(value)
                        } else {
                            out.push(b'?')
                        }
                    }
                }
                _ if show => out.push(c),
                _ => (),
            }
        }
        Ok(out)
    }

    pub fn label(&self, src: &mut Source, kind: u8) -> io::Result<Vec<u8>> {
        if kind == b'w' && !self.opt.prompts.contains_key(&kind) {
            let key = self.opt.intr;
            let mut msg = b"Waiting for data... (".to_vec();
            if key.is_ascii_control() {
                msg.extend([b'^', key ^ 64])
            } else {
                msg.push(key)
            }
            msg.extend_from_slice(b" or interrupt to abort)");
            return Ok(msg);
        }
        self.expand(src, self.opt.prompt(kind))
    }
}
