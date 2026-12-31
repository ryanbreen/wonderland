//! less(1) ^O: the links in a text (OSC 8), how to go from one to the next, and
//! what opens one.
use super::{
    display::Display,
    filter,
    input::Source,
    layout::{Layout, Page},
    options::Options,
    plain,
};
use std::{
    ffi::OsStr,
    io::{self, Read},
    ops::Range,
    os::unix::ffi::OsStrExt,
    process::{Command, Stdio},
};

/// A link in a line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Link {
    /// Its text, without the sequences around it.
    pub text: Range<usize>,
    pub uri: Vec<u8>,
    /// What other links can name it by.
    id: Option<Vec<u8>>,
}

/// The links in a line that have any text.
pub(crate) fn of(line: &[u8]) -> Vec<Link> {
    let mut found: Vec<Link> = Vec::new();
    let mut open: Option<Link> = None;
    let mut at = 0;
    let end = line.strip_suffix(b"\n").unwrap_or(line).len();
    while let Some(next) = line[at..].iter().position(|&c| c == 27).map(|n| at + n) {
        at = next + 1;
        let Some(link) = plain::link(&line[next..]) else {
            continue;
        };
        at = next + link.len;
        close(open.take(), next, &mut found);
        if !link.uri.is_empty() {
            let mut parameters = link.parameters.split(|&c| c == b':');
            let id = parameters.find_map(|p| p.strip_prefix(b"id="));
            open = Some(Link {
                text: at..at,
                uri: link.uri.to_vec(),
                id: id.map(<[u8]>::to_vec),
            });
        }
    }
    close(open, end, &mut found);
    found
}

fn close(open: Option<Link>, end: usize, found: &mut Vec<Link>) {
    if let Some(link) = open.filter(|link| link.text.start < end) {
        found.push(Link {
            text: link.text.start..end,
            ..link
        });
    }
}

/// The link that ^O goes on from, and the line that has it.
#[derive(Clone, Debug)]
pub(crate) struct Selected {
    pub line: usize,
    pub text: Range<usize>,
    pub uri: Vec<u8>,
}

impl Selected {
    pub fn new(line: usize, link: Link) -> Self {
        Self {
            line,
            text: link.text,
            uri: link.uri,
        }
    }

    pub fn place(&self) -> usize {
        self.line + self.text.start
    }
}

/// Where a search for links is, and what can end it.
pub(crate) struct Hunt<'a> {
    pub opt: &'a Options,
    pub src: &'a mut Source,
    pub display: &'a Display,
}

impl Hunt<'_> {
    fn links(&mut self, line: usize) -> io::Result<Vec<Link>> {
        let end = self.src.next(line, false)?;
        Ok(of(&self.src.text(line, end)?))
    }

    /// The first link from a line on for which `is` holds, or up to a line.
    fn forward(
        &mut self,
        mut line: usize,
        end: usize,
        mut is: impl FnMut(usize, &Link) -> bool,
    ) -> io::Result<Option<Selected>> {
        loop {
            line = filter::forward(self.opt, self.src, line)?;
            if line >= end.min(self.src.len) || self.display.tty.stopping() {
                return Ok(None);
            }
            for link in self.links(line)? {
                if is(line, &link) {
                    return Ok(Some(Selected::new(line, link)));
                }
            }
            line = self.src.next(line, false)?;
        }
    }

    /// The same up, from the lines that end at `end`.
    fn backward(
        &mut self,
        mut end: usize,
        floor: usize,
        mut is: impl FnMut(usize, &Link) -> bool,
    ) -> io::Result<Option<Selected>> {
        loop {
            end = filter::backward(self.opt, self.src, end, floor)?;
            if end <= floor || self.display.tty.stopping() {
                return Ok(None);
            }
            let line = self.src.prev(end, false)?;
            for link in self.links(line)?.into_iter().rev() {
                if is(line, &link) {
                    return Ok(Some(Selected::new(line, link)));
                }
            }
            end = line;
        }
    }

    /// The link that is `count` links after the selected one, or before it. The others
    /// in its line come first. Then the search goes on from the line that -j names.
    /// Without a selected link, it starts with what is on the screen.
    pub fn step(
        &mut self,
        page: &Page,
        body: usize,
        selected: Option<&Selected>,
        forward: bool,
        mut count: usize,
    ) -> io::Result<Option<Selected>> {
        let mut found = |_: usize, _: &Link| {
            count -= 1;
            count == 0
        };
        let (Some(first), Some(last)) = (page.offsets.first(), page.offsets.last()) else {
            return Ok(None);
        };
        let Some(selected) = selected else {
            if forward {
                return self.forward((*first).max(body), usize::MAX, found);
            }
            let end = self.src.next(*last, false)?;
            return self.backward(end, body, found);
        };
        let mut beside = self.links(selected.line)?;
        if forward {
            beside.retain(|link| link.text.start > selected.text.start);
        } else {
            beside.retain(|link| link.text.start < selected.text.start);
            beside.reverse();
        }
        for link in beside {
            if found(selected.line, &link) {
                return Ok(Some(Selected::new(selected.line, link)));
            }
        }
        let row = self.opt.target(page.rows.len());
        let from = *page.offsets.get(row).unwrap_or(last);
        let found = |line: usize, link: &Link| line != selected.line && found(line, link);
        if forward {
            let from = self.src.next(from, false)?;
            self.forward(from, usize::MAX, found)
        } else {
            self.backward(from, body, found)
        }
    }

    /// The link with a name, from the selected one on, and whether that is above it.
    pub fn named(
        &mut self,
        id: &[u8],
        selected: &Selected,
        body: usize,
    ) -> io::Result<Option<(Selected, bool)>> {
        let is = |_: usize, link: &Link| link.id.as_deref() == Some(id);
        let below = self.src.next(selected.line, false)?;
        if let Some(found) = self.forward(below, usize::MAX, is)? {
            return Ok(Some((found, false)));
        }
        let found = self.forward(body, below, is)?;
        Ok(found.map(|found| (found, true)))
    }
}

/// The link at a place on the screen.
pub(crate) fn at(
    layout: &Layout<'_, '_>,
    src: &mut Source,
    page: &Page,
    row: usize,
    column: usize,
) -> io::Result<Option<Selected>> {
    let (Some(&line), Some(&start)) = (page.offsets.get(row), page.starts.get(row)) else {
        return Ok(None);
    };
    let end = src.next(line, false)?;
    let text = src.text(line, end)?;
    let place = layout.byte_at(&text, start.saturating_sub(line), column);
    let link = of(&text)
        .into_iter()
        .find(|link| place.is_some_and(|p| link.text.contains(&p)));
    Ok(link.map(|link| Selected::new(line, link)))
}

/// What opens a link.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Opener {
    /// A command for the shell.
    Run(Vec<u8>),
    /// The text of a command for less itself: a file to show.
    File(Vec<u8>),
    /// A handler, which writes the opener.
    Ask(Vec<u8>),
    Refused(Vec<u8>),
}

/// The part of an address before the first colon.
fn scheme(uri: &[u8]) -> &[u8] {
    let end = uri.iter().position(|&c| c == b':').unwrap_or(0);
    &uri[..end]
}

/// What the variables say about a link, or what less does by itself with one to a
/// file or a manual page.
pub(crate) fn opener(opt: &Options, uri: &[u8]) -> Opener {
    if uri.iter().any(|c| b"'\"".contains(c)) {
        let why = b"Cannot open link containing dangerous characters";
        return Opener::Refused(why.to_vec());
    }
    let scheme = scheme(uri);
    let variable = |name: &[u8]| {
        let name = [b"LESS_OSC8_", name].concat();
        let value = opt.env(std::str::from_utf8(&name).ok()?)?;
        Some(value.as_bytes().to_vec()).filter(|value| !value.is_empty())
    };
    let own = variable(scheme);
    let off = own.as_deref() == Some(b"-");
    let rest = uri.get(scheme.len() + 1..).unwrap_or_default();
    match (own, scheme) {
        (Some(handler), _) if !off => return Opener::Ask(handler),
        (_, b"man") if !off => return manual(rest),
        (_, b"file") if !off => return file(rest),
        _ => (),
    }
    match variable(b"ANY").filter(|handler| handler != b"-") {
        Some(handler) => Opener::Ask(handler),
        None => {
            let scheme = super::layout::printable(scheme);
            Opener::Refused([b"No handler for \"", scheme.as_slice(), b"\" link type"].concat())
        }
    }
}

/// `man:NAME(SECTION)`
fn manual(rest: &[u8]) -> Opener {
    let mut parts = rest.splitn(2, |&c| c == b'(');
    let name = parts.next().unwrap_or_default().trim_ascii();
    let section = parts.next().unwrap_or_default();
    let section = section
        .split(|&c| c == b')')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    // Either would be an option.
    if [name, section]
        .iter()
        .any(|part| part.is_empty() || part[0] == b'-')
    {
        return Opener::Run(b"echo Invalid man link".to_vec());
    }
    Opener::Run([b"man '", section, b"' '", name, b"'"].concat())
}

/// `file://HOST/PATH`, for this host
fn file(rest: &[u8]) -> Opener {
    let place = rest.strip_prefix(b"//").unwrap_or_default();
    let Some(slash) = place.iter().position(|&c| c == b'/') else {
        return Opener::Run(b"echo Invalid file link".to_vec());
    };
    let (host, path) = place.split_at(slash);
    if !(host.is_empty() || host == b"localhost") {
        return Opener::Run([b"echo 'Cannot open remote file on ", host, b"'"].concat());
    }
    // An address has codes for some characters. A name can look like one that has.
    let there = OsStr::from_bytes(path);
    if !std::path::Path::new(there).exists() {
        return Opener::File(decoded(path));
    }
    Opener::File(path.to_vec())
}

/// RFC 3986, 2.1
fn decoded(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(&c) = text.get(at) {
        let digits = text
            .get(at + 1..at + 3)
            .and_then(|d| std::str::from_utf8(d).ok());
        let digits = digits.filter(|d| c == b'%' && d.bytes().all(|d| d.is_ascii_hexdigit()));
        match digits
            .and_then(|d| u8::from_str_radix(d, 16).ok())
            .filter(|&c| c != 0)
        {
            Some(code) => {
                out.push(code);
                at += 3;
            }
            None => {
                out.push(c);
                at += 1;
            }
        }
    }
    out
}

/// Run a handler and read the first line that it writes: what opens the link.
pub(crate) fn ask(display: &mut Display, opt: &Options, handler: &[u8]) -> io::Result<Opener> {
    let shell = opt.env("SHELL").filter(|shell| !shell.is_empty());
    let mut command = Command::new(shell.unwrap_or_else(|| "/bin/sh".into()));
    command.arg("-c").arg(OsStr::from_bytes(handler));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut text = Vec::new();
    let done = display.stoppable(|| {
        let mut child = command.spawn()?;
        if let Some(out) = child.stdout.take() {
            out.take(1 << 16).read_to_end(&mut text)?;
        }
        child.wait().map(drop)
    });
    if let Err(e) = done {
        return Ok(Opener::Refused(bu_diag::file_error(&e).into_bytes()));
    }
    let line = text.split(|&c| c == b'\n').next().unwrap_or_default();
    let name = line
        .strip_prefix(b":e")
        .filter(|name| name.starts_with(b" ") || name.starts_with(b"\t"));
    Ok(match name.map(<[u8]>::trim_ascii) {
        Some(name) if !name.is_empty() => Opener::File(name.to_vec()),
        _ => Opener::Run(line.to_vec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_of_a_line() {
        let line =
            b"a \x1b]8;id=x:y=z;h:1\x1b\\one\x1b]8;;\x07 \x1b]8;;h:2\x07\x1b]8;;h:3\x07three\n";
        let links = of(line);
        assert_eq!(links.len(), 2);
        assert_eq!(&line[links[0].text.clone()], b"one");
        assert_eq!(links[0].id.as_deref(), Some(&b"x"[..]));
        assert_eq!(
            (&line[links[1].text.clone()], &links[1].uri[..]),
            (&b"three"[..], &b"h:3"[..])
        );
        // A line that is cut anywhere has only links that are whole.
        for (start, end) in (0..line.len()).flat_map(|s| (s..line.len()).map(move |e| (s, e))) {
            let piece = &line[start..end];
            assert!(of(piece)
                .iter()
                .all(|link| link.text.end <= piece.len() && link.uri.len() == 3));
        }
    }

    #[test]
    fn what_opens_a_link_is_no_command_of_its_own() {
        assert_eq!(manual(b"ls (1p)"), Opener::Run(b"man '1p' 'ls'".to_vec()));
        assert_eq!(
            manual(b"-Psh(1)"),
            Opener::Run(b"echo Invalid man link".to_vec())
        );
        assert_eq!(file(b"///no/a%20b%2"), Opener::File(b"/no/a b%2".to_vec()));
        assert_eq!(file(b"no"), Opener::Run(b"echo Invalid file link".to_vec()));
    }
}
