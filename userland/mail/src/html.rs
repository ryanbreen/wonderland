//! HTML as plain text, for a message that has nothing else. Each byte is looked at once.
use bu_locale::wcwidth;

/// The names of the characters from U+00A0 to U+00FF, in their order (HTML 4.01, section 24.2).
const LATIN: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 \
sup3 acute micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring \
AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash \
Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil egrave eacute ecirc euml \
igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml yacute thorn \
yuml";
const NAMES: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("ndash", '–'),
    ("mdash", '—'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("bdquo", '„'),
    ("lsaquo", '‹'),
    ("rsaquo", '›'),
    ("bull", '•'),
    ("hellip", '…'),
    ("euro", '€'),
    ("trade", '™'),
    ("larr", '←'),
    ("rarr", '→'),
    ("uarr", '↑'),
    ("darr", '↓'),
    ("minus", '−'),
    ("infin", '∞'),
    ("ne", '≠'),
    ("le", '≤'),
    ("ge", '≥'),
    ("ensp", '\u{2002}'),
    ("emsp", '\u{2003}'),
    ("thinsp", '\u{2009}'),
    ("zwnj", '\u{200c}'),
    ("zwj", '\u{200d}'),
];

#[derive(Default)]
struct Page {
    out: String,
    columns: usize,
    /// How wide the last line is, and where its last blank is and how wide it was there.
    width: usize,
    blank: Option<(usize, usize)>,
    /// Line ends and a blank that come before the next text.
    ends: usize,
    has_blank: bool,
    /// How many `pre` it is in, where blanks and line ends count.
    pre: usize,
    /// Where the link goes that it is in, and where its text starts.
    link: Option<(String, usize)>,
}
impl Page {
    fn put(&mut self, c: char) {
        let is_break = c.is_ascii_whitespace();
        if self.pre == 0 && is_break {
            self.has_blank = true;
            return;
        }
        if self.pre > 0 && c == '\n' {
            self.ends += 1;
            return;
        }
        let ends = if self.out.is_empty() { 0 } else { std::mem::take(&mut self.ends) };
        if ends > 0 {
            self.out.extend(std::iter::repeat_n('\n', ends));
            (self.width, self.blank) = (0, None);
        } else if self.has_blank && self.width > 0 {
            self.blank = Some((self.out.len(), self.width));
            self.out.push(' ');
            self.width += 1;
        }
        (self.ends, self.has_blank) = (0, false);
        self.out.push(c);
        self.width += usize::try_from(wcwidth(c)).unwrap_or(0);
        if self.width > self.columns && self.pre == 0 {
            if let Some((at, before)) = self.blank.take() {
                self.out.replace_range(at..=at, "\n");
                self.width -= before + 1;
            }
        }
    }
    fn text(&mut self, text: &str) {
        text.chars().for_each(|c| self.put(c));
    }
    /// Let the next text begin a line, or a paragraph.
    fn end_line(&mut self, ends: usize) {
        self.ends = self.ends.max(ends);
        self.has_blank = false;
    }
    fn tag(&mut self, name: &str, is_end: bool, rest: &str) {
        match name {
            "br" => {
                self.ends = (self.ends + 1).min(2);
                self.has_blank = false;
            }
            "pre" => {
                self.end_line(2);
                self.pre = if is_end { self.pre.saturating_sub(1) } else { self.pre + 1 };
            }
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "dl" | "table" | "blockquote" | "hr" => self.end_line(2),
            "li" if !is_end => {
                self.end_line(1);
                self.text("* ");
            }
            "div" | "tr" | "li" | "dt" | "dd" | "section" | "article" | "header" | "footer" | "address" => self.end_line(1),
            "td" | "th" => self.has_blank = true,
            "img" => {
                let told = attribute(rest, "alt").unwrap_or_default();
                if !told.trim().is_empty() {
                    self.text(&format!("[{}]", told.trim()));
                }
            }
            "a" => {
                if let Some((address, start)) = self.link.take() {
                    let shown = self.out.get(start..).unwrap_or_default().trim();
                    let bare = address.strip_prefix("mailto:").unwrap_or(&address);
                    if !shown.is_empty() && shown != bare {
                        self.text(&format!(" <{address}>"));
                    }
                }
                if !is_end {
                    let goes = |address: &String| ["http:", "https:", "mailto:", "ftp:"].iter().any(|start| address.starts_with(start));
                    self.link = attribute(rest, "href").filter(goes).map(|address| (address, self.out.len()));
                }
            }
            _ => (),
        }
    }
}

/// The text of a page, in lines of no more than so many columns.
pub fn text(html: &str, columns: usize) -> String {
    let mut page = Page { columns: columns.max(20), ..Page::default() };
    let (mut rest, mut has_tags) = (html, true);
    while let Some(c) = rest.chars().next() {
        let more = &rest[c.len_utf8()..];
        if c == '&' {
            let (found, length) = reference(more);
            page.put(found);
            rest = &more[length..];
            continue;
        }
        let is_tag = c == '<' && more.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        if !is_tag || !has_tags {
            page.put(c);
            rest = more;
            continue;
        }
        let end = if more.starts_with("!--") { more.find("-->").map(|at| at + 2) } else { tag_end(more) };
        let Some(end) = end else {
            // Without an end it is text, and so is every other one after it.
            has_tags = false;
            continue;
        };
        rest = &more[end + 1..];
        let (is_end, tag) = more[..end].strip_prefix('/').map_or((false, &more[..end]), |tag| (true, tag));
        let size = tag.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tag.len());
        let name = tag[..size].to_ascii_lowercase();
        if !is_end && matches!(&name[..], "script" | "style" | "title" | "template") {
            rest = after(rest, &name);
            continue;
        }
        page.tag(&name, is_end, &tag[size..]);
    }
    page.out
}
/// The place of the `>` that ends a tag. One in a quoted value does not.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    tag.bytes().position(|c| {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None => return c == b'>',
            _ => (),
        }
        false
    })
}
/// What comes after the end tag of an element whose text is not for readers.
fn after<'a>(text: &'a str, name: &str) -> &'a str {
    let mut rest = text;
    while let Some(at) = rest.find("</") {
        rest = &rest[at + 2..];
        if rest.get(..name.len()).is_some_and(|found| found.eq_ignore_ascii_case(name)) {
            return rest.find('>').map_or("", |at| &rest[at + 1..]);
        }
    }
    ""
}
/// The value of an attribute, with its references read.
fn attribute(tag: &str, wanted: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '=').unwrap_or(rest.len());
        let name = &rest[..end];
        rest = rest[end..].trim_ascii_start();
        let mut value = "";
        if let Some(more) = rest.strip_prefix('=') {
            let more = more.trim_ascii_start();
            let quote = more.chars().next().filter(|c| matches!(c, '"' | '\''));
            let body = quote.map_or(more, |_| &more[1..]);
            let end = body.find(|c: char| quote.map_or(c.is_ascii_whitespace(), |quote| c == quote)).unwrap_or(body.len());
            value = &body[..end];
            rest = body[end..].strip_prefix(['"', '\'']).unwrap_or(&body[end..]);
        } else if name.is_empty() {
            return None;
        }
        if name.eq_ignore_ascii_case(wanted) {
            let mut out = String::new();
            while let Some(at) = value.find('&') {
                out.push_str(&value[..at]);
                let (c, length) = reference(&value[at + 1..]);
                out.push(c);
                value = &value[at + 1 + length..];
            }
            return Some(out + value);
        }
    }
}
/// What `&NAME;` or `&#NUMBER;` stands for, without the `&`, and how long it is. What is none is only a `&`.
fn reference(text: &str) -> (char, usize) {
    let none = ('&', 0);
    let Some(end) = text.bytes().take(12).position(|c| c == b';') else { return none };
    let name = &text[..end];
    let found = match name.strip_prefix('#') {
        Some(number) => {
            let number = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            number.ok().and_then(char::from_u32).filter(|c| *c != '\0')
        }
        None => {
            let latin = || (0xa0..=0xff).zip(LATIN.split_ascii_whitespace()).find(|(_, known)| *known == name);
            let own = NAMES.iter().find(|(known, _)| *known == name).map(|(_, c)| *c);
            own.or_else(|| latin().map(|(c, _)| char::from(c)))
        }
    };
    found.map_or(none, |c| (c, end + 1))
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn a_page_is_read_as_text() {
        let page = "<html><head><title>no</title><style>p > a { x: y }</style></head><body>\n<h1>Hello&nbsp;Ann</h1>
<!-- not > this --><p>One &amp; two &lt;b&gt; caf&eacute; &#8364;&#x41; &unknown; a &b.</p>
<ul><li>first<li><b>second</b> one</ul>
<pre>a  b\n  c</pre>line<br>next<BR/><script>if (a < b) { '</p>' }</script>
<p>See <a title='a > b' href=\"https://example.org/?a=1&amp;b=2\">the page</a>, <a href='mailto:a@example.org'>a@example.org</a>,
<a href=\"javascript:x\">nothing</a> and 1 < 2.</p><img src=x alt=' A map '><table><tr><td>1<td>2</tr><tr><td>3</table>";
        let wanted = "Hello\u{a0}Ann\n\nOne & two <b> café €A &unknown; a &b.\n\n* first\n* second one\n\na  b\n  c\n\nline\nnext\n
See the page <https://example.org/?a=1&b=2>, a@example.org, nothing and 1 < 2.\n\n[A map]\n\n1 2\n3";
        assert_eq!(text(page, 80), wanted);
        assert_eq!(text("aaa bbb ccc ddd eee fff\nggg hhh", 20), "aaa bbb ccc ddd eee\nfff ggg hhh");
        assert_eq!(text("a <b", 20), "a <b");
        assert_eq!(text("a <i <b> \"x", 20), "a \"x");
    }
}
