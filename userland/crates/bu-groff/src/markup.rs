//! The markup that the preprocessors hand to the driver of web pages. A document can write
//! the same commands, so the driver takes only what they need: no scripts, no handlers of
//! events, and no styles that fetch something.

const ELEMENTS: &str = "div p span img table tr td math mrow mi mn mo mtext msqrt mfrac msub \
    msup msubsup munder mover munderover mtable mtr mtd mstyle mpadded svg path ellipse text";

/// Attributes whose values are numbers, words, and lists of them.
const PLAIN: &str = "colspan rowspan display accent columnalign mathvariant mathsize lspace \
    voffset width height viewBox role d stroke-linecap cx cy rx ry x y text-anchor transform";

/// The language of pictures.
const PICTURES: &str = "http://www.w3.org/2000/svg";

fn is_in(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|known| known == name)
}

/// Whether a picture's address is a file near the page.
fn is_near(address: &str) -> bool {
    crate::source::scheme(address).is_none()
        && !address.starts_with(['/', '\\'])
        && !address.split(['/', '\\']).any(|part| part == "..")
}

fn is_value(name: &str, value: &str, stranger: bool) -> bool {
    let all = |more: &str| {
        let known = |c: char| c.is_ascii_alphanumeric() || more.contains(c);
        value.chars().all(known)
    };
    match name {
        "xmlns" => value == PICTURES,
        // Without parentheses there is no function, such as that for an address.
        "style" => all(" .:;%#-"),
        "src" => !stranger || is_near(value),
        "alt" | "aria-label" => true,
        name => is_in(PLAIN, name) && all(" .,:+-()%"),
    }
}

/// Read attributes up to the end of the element, and give what follows it.
fn attributes(mut rest: &str, stranger: bool) -> Option<&str> {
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
        if value.contains(['<', '>']) || !is_value(name, value, stranger) {
            return None;
        }
        rest = next;
    }
}

/// Whether markup is of the kind that the preprocessors write.
pub fn is_known(text: &str, stranger: bool) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let tag = &rest[at + 1..];
        let (closing, tag) = match tag.strip_prefix('/') {
            Some(tag) => (true, tag),
            None => (false, tag),
        };
        let end = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        if !is_in(ELEMENTS, &tag[..end]) {
            return false;
        }
        let after = match closing {
            true => tag[end..].strip_prefix('>'),
            false => attributes(&tag[end..], stranger),
        };
        match after {
            Some(after) => rest = after,
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_preprocessors_write_is_known() {
        for text in [
            "<math display=\"block\"><mover accent='true'><mi>a</mi><mo>&macr;</mo></mover></math>",
            "<td colspan=\"2\" style=\"padding:0 .5em;border-top:3px double\">",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-1 -1 74 38\" role=\"img\">",
            "<path stroke-linecap=\"round\" d=\"M1,2L-3,4.5Z\">",
            "<text x=\"1\" y=\"2\" transform=\"rotate(-45 3,4)\">",
            "<p style=\"text-align:center\"><img src=\"a/b.png\" alt=\"\"></p>",
            "a > b &lt; c",
        ] {
            assert!(is_known(text, true), "{text}");
        }
        for text in [
            "<script>x</script>",
            "<math><mi onclick='x()'>a</mi></math>",
            "<td style=\"background:url(//example.com)\">",
            "<td style=\"padding:0\" onclick=\"x\">",
            "<svg/onload=x>",
            "<mi",
            "<img src=\"x\" onerror=\"y\">",
            "<img src=\"/etc/passwd\" alt=\"\">",
            "<img src=\"https://example.com/x.png\" alt=\"\">",
            "<!-- x",
        ] {
            assert!(!is_known(text, true), "{text}");
        }
    }
}
