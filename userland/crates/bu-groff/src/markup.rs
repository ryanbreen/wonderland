//! The markup that the preprocessors hand to the driver of web pages. A document can write
//! the same commands, so the driver never copies it: it reads which elements it names, and
//! writes them anew, from the names here, from words and numbers, and from text without
//! any markup. There are no scripts, no handlers of events, and no styles that fetch
//! something.

const ELEMENTS: &[&str] = &[
    "div",
    "p",
    "span",
    "img",
    "table",
    "tr",
    "td",
    "math",
    "mrow",
    "mi",
    "mn",
    "mo",
    "mtext",
    "msqrt",
    "mfrac",
    "msub",
    "msup",
    "msubsup",
    "munder",
    "mover",
    "munderover",
    "mtable",
    "mtr",
    "mtd",
    "mstyle",
    "mpadded",
    "svg",
    "path",
    "ellipse",
    "text",
];

/// Attributes whose values are numbers, words, and lists of them.
const PLAIN: &[&str] = &[
    "colspan",
    "rowspan",
    "display",
    "accent",
    "columnalign",
    "mathvariant",
    "mathsize",
    "lspace",
    "voffset",
    "width",
    "height",
    "viewBox",
    "role",
    "d",
    "stroke-linecap",
    "cx",
    "cy",
    "rx",
    "ry",
    "x",
    "y",
    "text-anchor",
    "transform",
];

/// Attributes that are text for a reader.
const WORDS: &[&str] = &["alt", "aria-label"];

const STYLES: &[&str] = &[
    "margin",
    "margin-left",
    "margin-right",
    "padding",
    "padding-left",
    "text-align",
    "vertical-align",
    "float",
    "width",
    "font-size",
    "border",
    "border-top",
    "border-bottom",
    "border-left",
    "border-right",
];

/// The language of pictures.
const PICTURES: &str = "http://www.w3.org/2000/svg";

fn known(list: &[&'static str], name: &str) -> Option<&'static str> {
    list.iter().copied().find(|known| *known == name)
}

/// Whether a value has only letters, digits, and some other characters.
fn is_plain(value: &str, more: &str) -> bool {
    let is = |c: char| c.is_ascii_alphanumeric() || more.contains(c);
    value.chars().all(is)
}

/// Whether a style has only properties that say how something looks. Without parentheses
/// there is no function, such as that for an address.
pub fn is_style(style: &str) -> bool {
    let fine = |part: &str| match part.split_once(':') {
        Some((name, value)) => known(STYLES, name.trim()).is_some() && is_plain(value, " .%#-"),
        None => part.trim().is_empty(),
    };
    style.split(';').all(fine)
}

/// Write text, in which a reference to a character stays one.
fn write_text(text: &str, out: &mut String) {
    for (i, part) in text.split('&').enumerate() {
        if i > 0 {
            let name = part.split_once(';').map_or("", |(name, _)| name);
            let is = !name.is_empty() && is_plain(name, "#");
            out.push_str(if is { "&" } else { "&amp;" });
        }
        out.push_str(&part.replace('>', "&gt;"));
    }
}

/// Write an attribute anew. The value ends with `quote`, so it has none.
fn write_attribute(
    name: &str,
    value: &str,
    quote: char,
    stranger: bool,
    out: &mut String,
) -> Option<()> {
    let (name, value) = if let Some(name) = known(PLAIN, name) {
        (
            name,
            is_plain(value, " .,:+-()%").then(|| value.to_owned())?,
        )
    } else if let Some(name) = known(WORDS, name) {
        (name, value.replace('&', "&amp;"))
    } else {
        match name {
            "xmlns" if value == PICTURES => ("xmlns", PICTURES.to_owned()),
            "style" if is_style(value) => ("style", value.to_owned()),
            // No picture is in a file that man(1) made, so a stranger's page has none.
            "src" if !stranger => ("src", value.replace('&', "&amp;")),
            _ => return None,
        }
    };
    for part in [" ", name, "="] {
        out.push_str(part);
    }
    out.push(quote);
    out.push_str(&value);
    out.push(quote);
    Some(())
}

/// Write the attributes up to the end of the element, and give what follows it.
fn write_attributes<'a>(mut rest: &'a str, stranger: bool, out: &mut String) -> Option<&'a str> {
    loop {
        let after = rest.trim_start_matches(' ');
        if let Some(after) = after.strip_prefix('>') {
            return Some(after);
        }
        if after.len() == rest.len() {
            return None;
        }
        let (name, value) = after.split_once('=')?;
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, next) = value[1..].split_once(quote)?;
        if value.contains(['<', '>']) {
            return None;
        }
        write_attribute(name, value, quote, stranger, out)?;
        rest = next;
    }
}

/// The same markup, written anew, or none if it is not of the kind that the preprocessors
/// write.
pub fn anew(text: &str, stranger: bool) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        write_text(&rest[..at], &mut out);
        let tag = &rest[at + 1..];
        let (start, tag) = match tag.strip_prefix('/') {
            Some(tag) => ("</", tag),
            None => ("<", tag),
        };
        let end = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        out.push_str(start);
        out.push_str(known(ELEMENTS, &tag[..end])?);
        rest = match start {
            "</" => tag[end..].strip_prefix('>')?,
            _ => write_attributes(&tag[end..], stranger, &mut out)?,
        };
        out.push('>');
    }
    write_text(rest, &mut out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_preprocessors_write_is_known() {
        for text in [
            "<math display=\"block\"><mover accent='true'><mi>a</mi><mo>&macr;</mo></mover></math>",
            "<td colspan=\"2\" style=\"padding:0 .5em;border-top:3px double\">",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-1 -1 74 38\" role=\"img\" \
             aria-label=\"A picture, 1 by 2 points\">",
            "<path stroke-linecap=\"round\" d=\"M1,2L-3,4.5Z\">",
            "<text x=\"1\" y=\"2\" transform=\"rotate(-45 3,4)\">",
            "<div style=\"text-align:center;margin:.5em 0\"><span style=\"float:right\">1</span>",
            "a &#92; b &lt; c&#x3B1;",
        ] {
            assert_eq!(anew(text, true).as_deref(), Some(text));
        }
        for text in [
            "<script>x</script>",
            "<math><mi onclick='x()'>a</mi></math>",
            "<td style=\"background:url(//example.com)\">",
            "<td style=\"position:fixed\">",
            "<td style=\"padding:0\" onclick=\"x\">",
            "<svg/onload=x>",
            "<mi",
            "<img src=\"x\" onerror=\"y\">",
            "<!-- x",
        ] {
            assert_eq!(anew(text, true), None);
        }
        // A browser reads a reference in an address as its character.
        for address in [
            "x.png",
            "/etc/passwd",
            "https://example.com/x.png",
            "&#104;ttps://example.com/x.png",
            "&#47;&#47;example.com/x.png",
        ] {
            assert_eq!(
                anew(&format!("<img src=\"{address}\" alt=\"\">"), true),
                None
            );
        }
    }

    #[test]
    fn text_is_written_without_markup() {
        for (text, written) in [
            ("a & b > c &x; &#; &y", "a &amp; b &gt; c &x; &#; &amp;y"),
            ("<p alt='&#34; \"'>", "<p alt='&amp;#34; \"'>"),
            ("<img src=\"a&b.png\">", "<img src=\"a&amp;b.png\">"),
        ] {
            assert_eq!(anew(text, false).as_deref(), Some(written));
        }
    }
}
