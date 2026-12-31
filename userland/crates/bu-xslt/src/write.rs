//! A result as bytes: as XML, as HTML, or as text, by section 16 of XSLT 1.0.
use crate::{names::*, sheet::*, tree::*, Fault, Meter};
use std::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    Utf8,
    Utf16,
    Latin1,
    Ascii,
}
impl Coding {
    pub fn of(name: &str) -> Option<Self> {
        Some(match &*name.to_ascii_lowercase() {
            "utf-8" | "utf8" => Self::Utf8,
            "utf-16" | "utf16" => Self::Utf16,
            "iso-8859-1" | "latin1" | "iso_8859-1" | "l1" => Self::Latin1,
            "us-ascii" | "ascii" => Self::Ascii,
            _ => return None,
        })
    }
    fn has(self, c: char) -> bool {
        match self {
            Self::Utf8 | Self::Utf16 => true,
            Self::Latin1 => u32::from(c) < 256,
            Self::Ascii => c.is_ascii(),
        }
    }
}

/// XML, or HTML if the first element is html, and nothing but space is in front of it.
pub fn usual_way(tree: &Tree, names: &Names) -> Way {
    for at in tree.children(0) {
        let item = tree.item(at);
        match item.kind {
            Kind::Element => {
                let (space, local) = names.parts(item.name);
                let is_html = space == EMPTY && names.text(local).eq_ignore_ascii_case("html");
                return if is_html { Way::Html } else { Way::Xml };
            }
            Kind::Text
                if !tree
                    .text(at)
                    .trim_matches([' ', '\n', '\t', '\r'])
                    .is_empty() =>
            {
                break
            }
            _ => (),
        }
    }
    Way::Xml
}

struct Out<'a> {
    bytes: Vec<u8>,
    coding: Coding,
    meter: &'a Meter,
    /// How much the meter knows.
    known: usize,
}
impl Out<'_> {
    /// Text as it is. What the coding does not have becomes a number where that is allowed.
    fn put(&mut self, text: &str, has_numbers: bool) -> Result<(), Fault> {
        match self.coding {
            Coding::Utf8 => self.bytes.extend_from_slice(text.as_bytes()),
            Coding::Utf16 => {
                for unit in text.encode_utf16() {
                    self.bytes.extend_from_slice(&unit.to_le_bytes());
                }
            }
            _ if text.is_ascii() => self.bytes.extend_from_slice(text.as_bytes()),
            coding => {
                for c in text.chars() {
                    if coding.has(c) {
                        self.bytes.push(u32::from(c) as u8);
                    } else if has_numbers {
                        self.bytes.extend(format!("&#{};", u32::from(c)).bytes());
                    } else {
                        return Err(Fault(format!(
                            "the encoding does not have the character U+{:04X}",
                            u32::from(c)
                        )));
                    }
                }
            }
        }
        if self.bytes.len() > self.known + (1 << 16) {
            self.meter.take(self.bytes.len() - self.known)?;
            self.meter.step()?;
            self.known = self.bytes.len();
        }
        Ok(())
    }
    fn mark(&mut self, text: &str) -> Result<(), Fault> {
        self.put(text, false)
    }
    /// Text with a word in place of some characters.
    fn escaped(&mut self, text: &str, word: impl Fn(u8) -> &'static str) -> Result<(), Fault> {
        let mut from = 0;
        for (at, byte) in text.bytes().enumerate() {
            if byte > b'>' {
                continue;
            }
            let word = word(byte);
            if !word.is_empty() {
                self.put(&text[from..at], true)?;
                self.mark(word)?;
                from = at + 1;
            }
        }
        self.put(&text[from..], true)
    }
    fn text(&mut self, text: &str) -> Result<(), Fault> {
        self.escaped(text, |byte| match byte {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'&' => "&amp;",
            b'\r' => "&#13;",
            _ => "",
        })
    }
    fn value(&mut self, text: &str) -> Result<(), Fault> {
        self.escaped(text, |byte| match byte {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'&' => "&amp;",
            b'"' => "&quot;",
            b'\n' => "&#10;",
            b'\t' => "&#9;",
            b'\r' => "&#13;",
            _ => "",
        })
    }
}

/// Those that begin and end a line.
const BLOCK: &str = " address area base blockquote body caption center col colgroup dd dir div dl dt fieldset form frame frameset h1 h2 h3 h4 h5 h6 head hr html isindex legend li link menu meta noframes noscript ol optgroup option p param pre style table tbody td tfoot th thead title tr ul ";
const VOID: &str =
    " area base basefont br col embed frame hr img input isindex link meta param source track wbr ";
const YES: &str = " checked compact declare defer disabled ismap multiple nohref noresize noshade nowrap readonly selected ";
const ADDRESS: &str = " href src action cite background codebase data longdesc profile usemap ";

/// What HTML knows about a name, as an element and as an attribute.
mod known {
    pub const HTML: u16 = 1;
    pub const BLOCK: u16 = 1 << 1;
    pub const VOID: u16 = 1 << 2;
    pub const CLOSE: u16 = 1 << 3;
    pub const HEAD: u16 = 1 << 4;
    pub const META: u16 = 1 << 5;
    pub const CODE: u16 = 1 << 6;
    pub const ANCHOR: u16 = 1 << 7;
    pub const YES: u16 = 1 << 8;
    pub const ADDRESS: u16 = 1 << 9;
    pub const NAME: u16 = 1 << 10;
}

struct Writer<'a> {
    /// The names that were looked up.
    seen: RefCell<Quick<Name, u16>>,
    tree: &'a Tree,
    names: &'a Names,
    output: &'a Output,
    out: Out<'a>,
    way: Way,
    /// XML that a browser from before XHTML can read too.
    is_xhtml: bool,
    coding: &'a str,
}
/// The coding that xsl:output asks for, or the usual one if it is not known here.
pub fn coding_of(output: &Output) -> Option<&str> {
    let name = output.encoding.as_deref()?;
    Some(Coding::of(name).map_or("UTF-8", |_| name))
}
pub fn write(
    tree: &Tree,
    names: &Names,
    output: &Output,
    way: Way,
    meter: &Meter,
) -> Result<Vec<u8>, Fault> {
    let coding = coding_of(output);
    if tree.items.len() == 1 {
        return Ok(Vec::new());
    }
    let public = output.public.as_deref().unwrap_or("");
    let mut writer = Writer {
        seen: RefCell::default(),
        tree,
        names,
        output,
        out: Out {
            bytes: Vec::with_capacity(tree.text(0).len() * 2),
            coding: coding.and_then(Coding::of).unwrap_or(Coding::Utf8),
            meter,
            known: 0,
        },
        way,
        is_xhtml: way == Way::Xml && public.starts_with("-//W3C//DTD XHTML "),
        coding: coding.unwrap_or("UTF-8"),
    };
    if writer.out.coding == Coding::Utf16 {
        writer.out.bytes.extend([0xff, 0xfe]);
    }
    match way {
        Way::Text => writer.out.mark(tree.text(0))?,
        _ => writer.document()?,
    }
    Ok(writer.out.bytes)
}
impl Writer<'_> {
    fn document(&mut self) -> Result<(), Fault> {
        let tree = self.tree;
        if self.way == Way::Xml && self.output.omits != Some(true) {
            let version = self.output.version.as_deref().unwrap_or("1.0");
            self.out.mark(&format!("<?xml version=\"{version}\""))?;
            if self.output.encoding.is_some() {
                self.out.mark(&format!(" encoding=\"{}\"", self.coding))?;
            }
            match self.output.standalone {
                Some(true) => self.out.mark(" standalone=\"yes\"")?,
                Some(false) => self.out.mark(" standalone=\"no\"")?,
                None => (),
            }
            self.out.mark("?>\n")?;
        }
        let mut has_element = false;
        let mut needs_end = false;
        for at in tree.children(0) {
            let kind = tree.item(at).kind;
            if kind == Kind::Element && !has_element {
                has_element = true;
                self.kind_of_document(at)?;
            }
            self.node(at)?;
            needs_end = !matches!(kind, Kind::Comment | Kind::Instruction);
            if !needs_end {
                self.out.mark("\n")?;
            }
        }
        match needs_end {
            true => self.out.mark("\n"),
            false => Ok(()),
        }
    }
    /// The declaration of the document type.
    fn kind_of_document(&mut self, at: u32) -> Result<(), Fault> {
        let (public, system) = (self.output.public.as_deref(), self.output.system.as_deref());
        let is_html = self.way == Way::Html;
        let quoted = |text: &str| match text.contains('"') {
            true => format!("'{text}'"),
            false => format!("\"{text}\""),
        };
        let what = match (public, system) {
            (None, Some("about:legacy-compat")) if is_html => String::new(),
            (Some(public), Some(system)) => {
                format!(" PUBLIC {} {}", quoted(public), quoted(system))
            }
            (Some(public), None) if is_html => format!(" PUBLIC {}", quoted(public)),
            (None, Some(system)) => format!(" SYSTEM {}", quoted(system)),
            _ => return Ok(()),
        };
        let name = if is_html {
            "html".into()
        } else {
            self.name(at)
        };
        self.out.mark(&format!("<!DOCTYPE {name}{what}>\n"))
    }
    fn name(&self, at: u32) -> String {
        let item = self.tree.item(at);
        let local = self.names.local(item.name);
        match item.prefix {
            EMPTY => local.into(),
            prefix => format!("{}:{local}", self.names.text(prefix)),
        }
    }
    /// What is known about an element of HTML, which has no namespace, or of XHTML.
    fn html(&self, at: u32) -> u16 {
        let item = self.tree.item(at);
        if item.kind != Kind::Element || self.way == Way::Xml && !self.is_xhtml {
            return 0;
        }
        self.about(item.name)
    }
    fn about(&self, name: Name) -> u16 {
        if let Some(known) = self.seen.borrow().get(&name) {
            return *known;
        }
        let (space, local) = self.names.parts(name);
        let is_html = match self.way {
            Way::Html => space == EMPTY,
            _ => self.names.text(space) == "http://www.w3.org/1999/xhtml",
        };
        let word = self.names.text(local).to_ascii_lowercase();
        let is_name = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let mut out = u16::from(is_html) * known::HTML;
        if is_html && is_name {
            for (list, flag) in [
                (BLOCK, known::BLOCK),
                (VOID, known::VOID),
                (" head ", known::HEAD),
                (" meta ", known::META),
                (" script style ", known::CODE),
                (" a ", known::ANCHOR),
                (YES, known::YES),
                (ADDRESS, known::ADDRESS),
                (" name ", known::NAME),
            ] {
                if list.contains(&format!(" {word} ")) {
                    out |= flag;
                }
            }
            if word.starts_with('p') {
                out |= known::CLOSE;
            }
        }
        self.seen.borrow_mut().insert(name, out);
        out
    }
    /// A node with all that is in it.
    fn node(&mut self, first: u32) -> Result<(), Fault> {
        let tree = self.tree;
        // The elements that are open, and whether what is in each of them gets lines of its own.
        let mut open: Vec<(u32, bool)> = Vec::new();
        let mut at = first;
        let end = tree.end(first);
        let has_lines = self.output.indent.unwrap_or(self.way == Way::Html);
        let is_xml = self.way == Way::Xml;
        loop {
            self.out.meter.step()?;
            while let Some((element, lines)) = open.last().copied() {
                if at < tree.end(element) {
                    break;
                }
                open.pop();
                if is_xml && lines {
                    self.line(open.len())?;
                } else if !is_xml && lines && self.breaks_at_end(element) {
                    self.out.mark("\n")?;
                }
                let name = self.name(element);
                self.out.mark(&format!("</{name}>"))?;
                if !is_xml && has_lines {
                    self.break_behind(element)?;
                }
            }
            if at >= end {
                return Ok(());
            }
            if self.is_coding(at) {
                at = tree.end(at);
                continue;
            }
            let item = tree.item(at);
            let lines = open.last().map_or(has_lines, |(_, lines)| *lines);
            if is_xml && lines && !open.is_empty() {
                self.line(open.len())?;
            }
            match item.kind {
                Kind::Element => {
                    let inside = tree.inside(at);
                    let name = self.name(at);
                    self.start(at, &name)?;
                    let own = self.html(at);
                    let is_head = own & known::HEAD != 0;
                    let is_void = own & known::VOID != 0;
                    let is_empty = inside == item.end;
                    if is_void && is_empty {
                        self.out.mark(if is_xml { " />" } else { ">" })?;
                        if !is_xml && has_lines {
                            self.break_behind(at)?;
                        }
                    } else if is_empty && is_xml && !self.is_xhtml {
                        self.out.mark("/>")?;
                    } else {
                        self.out.mark(">")?;
                        let keeps = lines && is_xml && self.keeps(at);
                        let has_text = is_xml
                            && lines
                            && tree.children(at).any(|at| tree.item(at).kind == Kind::Text);
                        let lines = lines && !has_text && !keeps;
                        let has_more = !is_xml && self.breaks_at_start(at, is_head);
                        if lines && has_more {
                            self.out.mark("\n")?;
                        }
                        if is_head {
                            if is_xml && lines {
                                self.line(open.len() + 1)?;
                            }
                            self.head(lines && !is_xml && !is_empty)?;
                        }
                        open.push((at, lines && !(is_xml && is_empty && !is_head)));
                    }
                    at = inside;
                    continue;
                }
                Kind::Text => {
                    let text = tree.text(at);
                    let parent = open.last().map(|(parent, _)| *parent);
                    let is_whole = parent
                        .is_some_and(|parent| self.output.whole.contains(&tree.item(parent).name));
                    let html = parent.map_or(0, |parent| self.html(parent));
                    let is_code = !is_xml && html & known::CODE != 0;
                    if item.is_raw || is_code {
                        self.out.put(text, !is_code)?;
                    } else if is_whole && is_xml {
                        self.whole(text)?;
                    } else {
                        self.out.text(text)?;
                    }
                }
                Kind::Comment => {
                    self.out.mark("<!--")?;
                    self.out.mark(tree.text(at))?;
                    self.out.mark("-->")?;
                }
                _ => {
                    self.out.mark("<?")?;
                    self.out.mark(self.names.local(item.name))?;
                    if !tree.text(at).is_empty() {
                        self.out.mark(" ")?;
                        self.out.mark(tree.text(at))?;
                    }
                    self.out.mark(if is_xml { "?>" } else { ">" })?;
                }
            }
            at = tree.end(at);
        }
    }
    fn line(&mut self, depth: usize) -> Result<(), Fault> {
        self.out.mark("\n")?;
        // Nobody reads what is further to the right.
        self.out.mark(&"  ".repeat(depth.min(50)))
    }
    fn keeps(&self, at: u32) -> bool {
        let space = self.names.known_word("space");
        let space = space.and_then(|space| self.names.known_name(XML_SPACE, space));
        space.is_some_and(|space| self.tree.attribute(at, space) == Some("preserve"))
    }
    /// Text as CDATA sections. What the coding does not have stands between two of them.
    fn whole(&mut self, text: &str) -> Result<(), Fault> {
        let coding = self.out.coding;
        self.out.mark("<![CDATA[")?;
        let mut from = 0;
        for (at, c) in text.char_indices() {
            if !coding.has(c) {
                self.out.mark(&text[from..at])?;
                self.out.mark(&format!("]]>&#{};<![CDATA[", u32::from(c)))?;
                from = at + c.len_utf8();
            } else if c == '>' && text[..at].ends_with("]]") {
                self.out.mark(&text[from..at])?;
                self.out.mark("]]><![CDATA[")?;
                from = at;
            }
        }
        self.out.mark(&text[from..])?;
        self.out.mark("]]>")
    }
    /// A start tag without its end: the name, the namespaces that are new here, and the
    /// attributes.
    fn start(&mut self, at: u32, name: &str) -> Result<(), Fault> {
        let (tree, names) = (self.tree, self.names);
        self.out.mark("<")?;
        self.out.mark(name)?;
        let item = tree.item(at);
        let outer = tree.item(item.parent).scope;
        let mut own: Vec<(Word, Word)> = Vec::new();
        let mut scope = item.scope;
        while scope != outer && scope != NONE {
            let declared = &tree.scopes[scope as usize];
            if !own.iter().any(|(prefix, _)| *prefix == declared.prefix) {
                own.push((declared.prefix, declared.uri));
            }
            scope = declared.outer;
        }
        for (prefix, uri) in own.iter().rev() {
            if tree.uri(outer, *prefix) == Some(*uri) {
                continue;
            }
            match *prefix {
                EMPTY => self.out.mark(" xmlns=\"")?,
                prefix => self
                    .out
                    .mark(&format!(" xmlns:{}=\"", names.text(prefix)))?,
            }
            self.out.value(names.text(*uri))?;
            self.out.mark("\"")?;
        }
        let is_html = self.way == Way::Html && self.html(at) != 0;
        let is_anchor = is_html && self.html(at) & known::ANCHOR != 0;
        for at in tree.attributes(at) {
            let own = tree.item(at);
            self.out.mark(" ")?;
            if own.prefix != EMPTY {
                self.out.mark(names.text(own.prefix))?;
                self.out.mark(":")?;
            }
            let local = names.local(own.name);
            self.out.mark(local)?;
            if is_html && own.prefix == EMPTY {
                let about = self.about(own.name);
                if about & known::YES != 0 {
                    continue;
                }
                let is_address =
                    about & known::ADDRESS != 0 || is_anchor && about & known::NAME != 0;
                self.out.mark("=\"")?;
                self.html_value(tree.text(at), is_address)?;
            } else {
                self.out.mark("=\"")?;
                self.out.value(tree.text(at))?;
            }
            self.out.mark("\"")?;
        }
        Ok(())
    }
    fn html_value(&mut self, text: &str, is_address: bool) -> Result<(), Fault> {
        let is_plain = |byte: u8| byte.is_ascii() && byte > b' ';
        if is_address && !text.bytes().all(is_plain) {
            let text = text.trim_matches([' ', '\n', '\t', '\r']);
            let mut out = String::new();
            for byte in text.bytes() {
                match is_plain(byte) {
                    true => out.push(char::from(byte)),
                    false => out.push_str(&format!("%{byte:02X}")),
                }
            }
            return self.html_value(&out, false);
        }
        // An & in front of a { is left as it is.
        let mut rest = text;
        while let Some(at) = rest.find("&{") {
            self.html_text(&rest[..at])?;
            self.out.mark("&")?;
            rest = &rest[at + 1..];
        }
        self.html_text(rest)
    }
    fn html_text(&mut self, text: &str) -> Result<(), Fault> {
        self.out.escaped(text, |byte| match byte {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'&' => "&amp;",
            b'"' => "&quot;",
            _ => "",
        })
    }
    /// The coding in the head of a page, in place of what another element says about it.
    fn head(&mut self, has_line: bool) -> Result<(), Fault> {
        let end = if self.way == Way::Xml { " />" } else { ">" };
        let coding = self.coding;
        self.out.mark(&format!(
            "<meta http-equiv=\"Content-Type\" content=\"text/html; charset={coding}\"{end}"
        ))?;
        match has_line {
            true => self.out.mark("\n"),
            false => Ok(()),
        }
    }

    /// Whether an element in the head of a page says what the coding is.
    fn is_coding(&self, at: u32) -> bool {
        let parent = self.tree.item(at).parent;
        parent != NONE
            && self.html(at) & known::META != 0
            && self.html(parent) & known::HEAD != 0
            && self.tree.attributes(at).any(|at| {
                self.names
                    .local(self.tree.item(at).name)
                    .eq_ignore_ascii_case("http-equiv")
                    && self.tree.text(at).eq_ignore_ascii_case("content-type")
            })
    }

    // Lines in HTML.

    fn is_block(&self, at: u32) -> bool {
        self.html(at) & known::BLOCK != 0
    }
    fn is_text(&self, at: u32) -> bool {
        self.tree.item(at).kind == Kind::Text
    }
    /// Whether a break inside this element could show.
    fn is_close(&self, at: u32) -> bool {
        self.html(at) & known::CLOSE != 0
    }
    fn breaks_at_start(&self, at: u32, is_head: bool) -> bool {
        let (first, end) = (self.tree.inside(at), self.tree.end(at));
        let has_more = first < end && (is_head || self.tree.end(first) < end);
        has_more && self.is_block(at) && !self.is_text(first) && !self.is_close(at)
    }
    fn breaks_at_end(&self, at: u32) -> bool {
        let (first, end) = (self.tree.inside(at), self.tree.end(at));
        if first == end || !self.is_block(at) || self.is_close(at) {
            return false;
        }
        let is_head = self.html(at) & known::HEAD != 0;
        let mut last = end - 1;
        while self.tree.item(last).parent != at {
            last = self.tree.item(last).parent;
        }
        (last != first || is_head) && !self.is_text(last)
    }
    fn break_behind(&mut self, at: u32) -> Result<(), Fault> {
        let parent = self.tree.item(at).parent;
        let next = self.tree.end(at);
        let has_next = next < self.tree.end(parent);
        if parent != 0
            && has_next
            && self.is_block(at)
            && !self.is_text(next)
            && !self.is_close(parent)
        {
            return self.out.mark("\n");
        }
        Ok(())
    }
}
