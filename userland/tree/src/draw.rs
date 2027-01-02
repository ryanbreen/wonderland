//! The listing as text, HTML, JSON, and XML.
use crate::{
    node::{Contents, Meta, Node, Reader, DIRECTORY, KIND, LINK},
    options::{Format, Lines, Options},
    text::{class, group, permissions, user, Text},
};
use std::{
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
};

pub struct Tree<'a> {
    options: &'a Options,
    text: Text<'a>,
    pub reader: Reader<'a>,
    /// For each open level, whether its entry was the last one.
    open: Vec<bool>,
    directories: usize,
    files: usize,
    size: u64,
    /// The scheme, host, and folder that hyperlinks start with.
    place: Vec<u8>,
}

const HEADER: &str = " <style type=\"text/css\">
  body { font-family: monospace, sans-serif; color: black; }
  p { margin: 0; padding: 0; }
  a { text-decoration: none; }
  a:hover { text-decoration: underline; background-color: yellow; }
  .NORM { color: black; }
  .FIFO { color: purple; }
  .CHAR, .BLOCK { color: olive; }
  .DIR { color: blue; }
  .LINK { color: teal; }
  .SOCK { color: fuchsia; }
  .EXEC { color: green; }
 </style>
</head>
";

impl<'a> Tree<'a> {
    pub fn new(options: &'a Options, tty: bool) -> Self {
        Self {
            options,
            text: Text::new(options, tty),
            reader: Reader::new(options),
            open: Vec::new(),
            directories: 0,
            files: 0,
            size: 0,
            place: if options.hyperlink {
                place(options)
            } else {
                Vec::new()
            },
        }
    }

    pub fn list(&mut self, out: &mut dyn Write, roots: &[&Path]) -> io::Result<()> {
        self.start(out)?;
        for (at, root) in roots.iter().enumerate() {
            let (node, contents) = self.reader.root(root)?;
            let read = self.options.listed()
                || !matches!(&contents, Contents::Entries(list) if list.is_empty());
            if self.nothing(&node) {
                // It counts as neither.
            } else if node.directory() || node.ready.is_some() || self.options.listed() {
                let error = matches!(&contents, Contents::Problem(p) if p.starts_with("error"));
                self.directories += usize::from(read && !error);
            } else {
                self.files += 1;
            }
            self.size += node.meta.size;
            match self.options.format {
                Format::Text | Format::Html => self.line(out, node, contents, true)?,
                Format::Json => {
                    self.json(out, node, contents)?;
                    if at + 1 != roots.len() {
                        out.write_all(b",")?;
                    }
                    self.end(out)?;
                }
                Format::Xml => self.xml(out, node, contents)?,
            }
        }
        self.finish(out)
    }

    /// Whether this is a root and there is nothing by its name, so that nothing is known of it.
    fn nothing(&self, node: &Node) -> bool {
        self.open.is_empty() && node.meta.mode == 0
    }

    fn count(&mut self, node: &Node) {
        if node.directory() {
            self.directories += 1;
        } else {
            self.files += 1;
        }
    }

    fn start(&self, out: &mut dyn Write) -> io::Result<()> {
        let charset = self.text.charset.as_ref().map(|c| markup(c.as_bytes()));
        match self.options.format {
            Format::Text => Ok(()),
            Format::Json => {
                out.write_all(b"[")?;
                self.end(out)
            }
            Format::Xml => {
                out.write_all(b"<?xml version=\"1.0\"")?;
                if let Some(charset) = charset {
                    out.write_all(&[b" encoding=\"", &charset[..], b"\""].concat())?;
                }
                out.write_all(b"?>")?;
                self.end(out)?;
                out.write_all(b"<tree>")?;
                self.end(out)
            }
            Format::Html => {
                if let Some(intro) = &self.options.intro {
                    return out.write_all(&fs::read(intro)?);
                }
                out.write_all(b"<!DOCTYPE html>\n<html>\n<head>\n")?;
                if let Some(charset) = charset {
                    let kind = b" <meta http-equiv=\"Content-Type\" content=\"text/html; charset=";
                    out.write_all(&[&kind[..], &charset, b"\">\n"].concat())?;
                }
                let title = self.options.title.as_deref().map(OsStrExt::as_bytes);
                let title = markup(title.unwrap_or(b"Directory Tree"));
                out.write_all(b" <meta name=\"GENERATOR\" content=\"Wonderland tree\">\n")?;
                out.write_all(&[b" <title>", &title[..], b"</title>\n"].concat())?;
                out.write_all(HEADER.as_bytes())?;
                out.write_all(&[b"<body>\n\t<h1>", &title[..], b"</h1><p>\n"].concat())
            }
        }
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        let o = self.options;
        match o.format {
            Format::Text | Format::Html => {
                if o.format == Format::Html {
                    out.write_all(b"<br><br><p>\n")?;
                }
                if !o.no_report {
                    let size = self.text.size(self.size);
                    out.write_all(b"\n")?;
                    match o.scale {
                        _ if !o.usage => {}
                        Some(_) => write!(out, " {size:>4} used in ")?,
                        None => write!(out, " {size:>11} bytes used in ")?,
                    }
                    let n = self.directories;
                    write!(out, "{n} director{}", if n == 1 { "y" } else { "ies" })?;
                    if !o.directories {
                        let n = self.files;
                        write!(out, ", {n} file{}", if n == 1 { "" } else { "s" })?;
                    }
                    out.write_all(b"\n")?;
                }
                if o.format == Format::Text {
                    return Ok(());
                }
                out.write_all(b"\n</p>\n")?;
                match &o.outro {
                    Some(outro) => out.write_all(&fs::read(outro)?),
                    None => out.write_all(b"</body>\n</html>\n"),
                }
            }
            Format::Json => {
                if !o.no_report {
                    out.write_all(b",")?;
                    self.end(out)?;
                    self.pad(out, 1)?;
                    out.write_all(b"{\"type\":\"report\"")?;
                    if o.usage {
                        write!(out, ",\"size\":{}", self.size)?;
                    }
                    write!(out, ",\"directories\":{}", self.directories)?;
                    if !o.directories {
                        write!(out, ",\"files\":{}", self.files)?;
                    }
                    out.write_all(b"}")?;
                }
                self.end(out)?;
                out.write_all(b"]\n")
            }
            Format::Xml => {
                if !o.no_report {
                    self.pad(out, 1)?;
                    out.write_all(b"<report>")?;
                    self.end(out)?;
                    let mut row = |name: &str, n: u64| {
                        self.pad(out, 2)?;
                        write!(out, "<{name}>{n}</{name}>")?;
                        self.end(out)
                    };
                    if o.usage {
                        row("size", self.size)?;
                    }
                    row("directories", self.directories as u64)?;
                    if !o.directories {
                        row("files", self.files as u64)?;
                    }
                    self.pad(out, 1)?;
                    out.write_all(b"</report>")?;
                    self.end(out)?;
                }
                out.write_all(b"</tree>\n")
            }
        }
    }

    /// The end of a line of JSON or XML, which -i leaves out.
    fn end(&self, out: &mut dyn Write) -> io::Result<()> {
        if self.options.no_indent {
            Ok(())
        } else {
            out.write_all(b"\n")
        }
    }
    fn pad(&self, out: &mut dyn Write, depth: usize) -> io::Result<()> {
        if self.options.no_indent {
            return Ok(());
        }
        bu_io::pad(&mut { out }, b' ', depth * 2)
    }

    /// One line of text or HTML, and those below it.
    fn line(
        &mut self,
        out: &mut dyn Write,
        node: Node,
        contents: Contents,
        root: bool,
    ) -> io::Result<()> {
        let html = self.options.format == Format::Html;
        if html && !self.options.no_indent {
            out.write_all(b"\t")?;
        }
        let mut facts = match self.nothing(&node) {
            true => Vec::new(),
            false => self.text.facts(&node.meta),
        };
        if !facts.is_empty() {
            if html {
                facts.extend_from_slice(b"  ");
                let words: Vec<_> = facts.split(|&b| b == b' ').collect();
                facts = words.join(&b"&nbsp;"[..]);
            }
            facts.extend_from_slice(if html { b"&nbsp;&nbsp;" } else { b"  " });
        }
        if self.options.meta_first {
            out.write_all(&facts)?;
        }
        self.lines(out)?;
        if !self.options.meta_first {
            out.write_all(&facts)?;
        }
        if html {
            self.anchor(out, &node, root)?;
        } else {
            self.label(out, &node, root)?;
        }
        if let Contents::Problem(problem) = &contents {
            write!(out, "  [{problem}]")?;
        }
        out.write_all(if html { b"<br>\n" } else { b"\n" })?;
        let Contents::Entries(list) = contents else {
            return Ok(());
        };
        let count = list.len();
        for (at, mut child) in list.into_iter().enumerate() {
            self.count(&child);
            self.open.push(at + 1 == count);
            let below = self.reader.open(&mut child, self.open.len());
            self.line(out, child, below, false)?;
            self.open.pop();
        }
        Ok(())
    }

    fn lines(&self, out: &mut dyn Write) -> io::Result<()> {
        let o = self.options;
        let Some((&last, above)) = self.open.split_last() else {
            return Ok(());
        };
        if o.no_indent {
            return Ok(());
        }
        let ansi = o.lines == Lines::Ansi;
        if ansi {
            out.write_all(b"\x1b(0")?;
        }
        let indent = self.text.indent;
        for &ended in above {
            out.write_all(match (ended, o.format) {
                (false, _) => indent.pass,
                (true, Format::Html) => b"&nbsp;&nbsp;&nbsp; ",
                (true, _) => b"    ",
            })?;
        }
        out.write_all(if last { indent.last } else { indent.branch })?;
        if ansi {
            out.write_all(b"\x1b(B")?;
        }
        Ok(())
    }

    /// The name to show: the whole path at the top and with -f.
    fn shown<'n>(&self, node: &'n Node, root: bool) -> &'n [u8] {
        if !self.options.full {
            return &node.name;
        }
        let path = node.path.as_os_str().as_bytes();
        match path.iter().rposition(|&b| b != b'/') {
            Some(end) if root => &path[..=end],
            _ => path,
        }
    }

    fn label(&self, out: &mut dyn Write, node: &Node, root: bool) -> io::Result<()> {
        let mut shown = self.text.name(self.shown(node, root));
        if let Some(colors) = &self.text.colors {
            shown = colors.entry(node, shown);
        }
        out.write_all(&self.linked(node, shown))?;
        let target = node.target.as_ref().filter(|_| !root);
        if let Some(target) = target {
            let mut shown = self.text.name(&target.text);
            if let Some(colors) = &self.text.colors {
                shown = colors.target(&target.text, target.meta.as_ref(), shown);
            }
            out.write_all(b" -> ")?;
            out.write_all(&self.linked(node, shown))?;
        }
        if self.options.classify {
            let mode = match target {
                Some(target) => target.meta.as_ref().map_or(0, |m| m.mode),
                None => node.meta.mode,
            };
            out.write_all(class(mode).as_slice())?;
        }
        Ok(())
    }

    /// The text as a terminal hyperlink to the entry.
    fn linked(&self, node: &Node, shown: Vec<u8>) -> Vec<u8> {
        if !self.options.hyperlink {
            return shown;
        }
        let path = std::path::absolute(&node.path).unwrap_or_else(|_| node.path.clone());
        let mut path = percent(path.as_os_str().as_bytes());
        if self.open.is_empty() && !path.ends_with(b"/") {
            path.push(b'/');
        }
        let start = [b"\x1b]8;;", &self.place[..], &path, b"\x1b\\"].concat();
        [&start[..], &shown, b"\x1b]8;;\x1b\\"].concat()
    }

    fn anchor(&self, out: &mut dyn Write, node: &Node, root: bool) -> io::Result<()> {
        out.write_all(b"<a")?;
        if self.text.colors.is_some() {
            let followed = node.target.as_ref().and_then(|t| t.meta.as_ref());
            let mode = followed.unwrap_or(&node.meta).mode;
            let class = match mode & KIND {
                DIRECTORY => "DIR",
                0o010000 => "FIFO",
                0o020000 => "CHAR",
                0o060000 => "BLOCK",
                0o140000 => "SOCK",
                0o100000 if mode & 0o111 != 0 => "EXEC",
                _ => "NORM",
            };
            write!(out, " class=\"{class}\"")?;
        }
        if !self.options.no_links && node.meta.mode != 0 {
            let base = &self.options.base;
            let mut link = match base.strip_prefix(b"-") {
                Some(base) => {
                    let slash: &[u8] = if root { b"" } else { b"/" };
                    [&markup(base), slash, &percent(&node.inside)].concat()
                }
                None => {
                    let path = node.path.as_os_str().as_bytes();
                    let path = path.strip_suffix(b"/").filter(|p| !p.is_empty());
                    let path = path.unwrap_or(node.path.as_os_str().as_bytes());
                    [markup(base), percent(path)].concat()
                }
            };
            if node.directory() && !link.ends_with(b"/") || link.is_empty() {
                link.push(b'/');
            }
            out.write_all(&[b" href=\"", &link[..], b"\""].concat())?;
        }
        out.write_all(b">")?;
        out.write_all(&markup(self.shown(node, root)))?;
        out.write_all(b"</a>")
    }

    /// What is known of an entry, as pairs for JSON and XML. Numbers are
    /// those without quotes in JSON.
    fn pairs(&self, node: &Node) -> Vec<(&'static str, Vec<u8>, bool)> {
        let o = self.options;
        let meta: &Meta = &node.meta;
        let mut pairs = vec![(
            "name",
            self.shown(node, self.open.is_empty()).to_vec(),
            false,
        )];
        if let Some(target) = node.target.as_ref().filter(|_| !self.open.is_empty()) {
            pairs.push(("target", target.text.clone(), false));
        }
        if self.nothing(node) {
            return pairs;
        }
        let mut add = |name, value: String, number| pairs.push((name, value.into_bytes(), number));
        if o.inode {
            add("inode", meta.ino.to_string(), true);
        }
        if o.device {
            add("dev", meta.dev.to_string(), true);
        }
        if o.mode {
            add("mode", format!("{:04o}", meta.mode & 0o7777), false);
            add("prot", permissions(meta.mode), false);
        }
        if o.user {
            add("user", user(meta.uid), false);
        }
        if o.group {
            add("group", group(meta.gid), false);
        }
        if o.size {
            // XML has the number itself, also with -h and --si.
            let plain = o.scale.is_none() || o.format == Format::Xml;
            let size = match plain {
                true => meta.size.to_string(),
                false => self.text.size(meta.size),
            };
            add("size", size, plain);
        }
        if o.date {
            pairs.push(("time", self.text.time(meta), false));
        }
        pairs
    }

    fn kind(&self, node: &Node) -> &'static str {
        match node.meta.mode & KIND {
            DIRECTORY => "directory",
            LINK => "link",
            0o010000 => "fifo",
            0o140000 => "socket",
            0o020000 => "char",
            0o060000 => "block",
            0o150000 => "door",
            0 if !self.options.listed() => "unknown",
            _ => "file",
        }
    }

    fn json(&mut self, out: &mut dyn Write, node: Node, contents: Contents) -> io::Result<()> {
        let depth = self.open.len() + 1;
        self.pad(out, depth)?;
        for part in ["{\"type\":\"", self.kind(&node), "\""] {
            out.write_all(part.as_bytes())?;
        }
        for (name, value, number) in self.pairs(&node) {
            for part in [",\"", name, "\":"] {
                out.write_all(part.as_bytes())?;
            }
            if number {
                out.write_all(&value)?;
            } else {
                out.write_all(&quoted(&value))?;
            }
        }
        match contents {
            Contents::Closed => {}
            Contents::Problem(problem) => {
                write!(out, ",\"contents\":[{{\"error\": \"{problem}\"}}")?;
                if depth == 1 {
                    self.end(out)?;
                }
                self.pad(out, depth)?;
                out.write_all(b"]")?;
            }
            Contents::Entries(list) if list.is_empty() => {}
            Contents::Entries(list) => {
                out.write_all(b",\"contents\":[")?;
                self.end(out)?;
                let count = list.len();
                for (at, mut child) in list.into_iter().enumerate() {
                    self.count(&child);
                    self.open.push(at + 1 == count);
                    let below = self.reader.open(&mut child, self.open.len());
                    self.json(out, child, below)?;
                    self.open.pop();
                    if at + 1 != count {
                        out.write_all(b",")?;
                    }
                    self.end(out)?;
                }
                self.pad(out, depth)?;
                out.write_all(b"]")?;
            }
        }
        out.write_all(b"}")
    }

    fn xml(&mut self, out: &mut dyn Write, node: Node, contents: Contents) -> io::Result<()> {
        let depth = self.open.len() + 1;
        let kind = self.kind(&node);
        self.pad(out, depth)?;
        write!(out, "<{kind}")?;
        for (name, value, _) in self.pairs(&node) {
            out.write_all(&[b" ", name.as_bytes(), b"=\"", &markup(&value), b"\""].concat())?;
        }
        out.write_all(b">")?;
        match contents {
            Contents::Closed => {}
            Contents::Problem(problem) => {
                write!(out, "<error>{problem}</error>")?;
                if depth == 1 {
                    self.end(out)?;
                }
                self.pad(out, depth)?;
            }
            Contents::Entries(list) if list.is_empty() && depth != 1 => {}
            Contents::Entries(list) => {
                out.write_all(b"\n")?;
                for (at, mut child) in list.into_iter().enumerate() {
                    self.count(&child);
                    self.open.push(at == 0);
                    let below = self.reader.open(&mut child, self.open.len());
                    self.xml(out, child, below)?;
                    self.open.pop();
                }
                self.pad(out, depth)?;
            }
        }
        write!(out, "</{kind}>")?;
        self.end(out)
    }
}

fn place(o: &Options) -> Vec<u8> {
    let scheme = o.scheme.as_deref().map(OsStrExt::as_bytes);
    let host = match &o.authority {
        Some(name) => name.clone(),
        None => bu_sys::system_fields()
            .map(|[_, name, ..]| name)
            .unwrap_or_default(),
    };
    [scheme.unwrap_or(b"file://"), host.as_bytes()].concat()
}

/// Text for HTML and XML, whose names are written as they are otherwise.
fn markup(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &b in text {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            _ => out.push(b),
        }
    }
    out
}

/// A path for a link. Whatever could end the attribute is encoded too.
fn percent(path: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(path.len());
    for &b in path {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b);
        } else {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        }
    }
    out
}

fn quoted(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &b in text {
        match b {
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            8 => out.extend_from_slice(b"\\b"),
            9 => out.extend_from_slice(b"\\t"),
            10 => out.extend_from_slice(b"\\n"),
            12 => out.extend_from_slice(b"\\f"),
            13 => out.extend_from_slice(b"\\r"),
            0..=31 => out.extend_from_slice(format!("\\u{b:04x}").as_bytes()),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_their_quotes() {
        assert_eq!(quoted(b"a\"\\\t\x01"), b"\"a\\\"\\\\\\t\\u0001\"");
        assert_eq!(percent(b"a\" onclick=x/b"), b"a%22%20onclick%3Dx/b");
        assert_eq!(markup(b"<a&\">"), b"&lt;a&amp;&quot;&gt;");
    }
}
