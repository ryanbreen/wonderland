//! The macros for links that groff_www(7) describes, as terminals show them.
use super::{
    input::{text, Item, Text},
    request::plain,
    Name, Troff,
};

/// How `.LINKSTYLE` says an address is shown.
#[derive(Debug)]
pub(crate) struct Links {
    color: String,
    font: String,
    open: Vec<Item>,
    close: Vec<Item>,
}

impl Default for Links {
    fn default() -> Self {
        Self {
            color: "blue".into(),
            font: "R".into(),
            open: text("\\[la]"),
            close: text("\\[ra]"),
        }
    }
}

/// These run a macro that is defined as a page's own would be, because pages
/// add requests of theirs to it. A line that a link ends is not adjusted.
const MACROS: [(&str, &str); 3] = [("URL", "an-url"), ("MTO", "an-mto"), ("FTP", "an-mto")];

impl Troff<'_> {
    pub(crate) fn load_www(&mut self) {
        for (name, inner) in MACROS {
            let body = format!(".ad l\n.{inner} \\$@\n.ad b\n");
            self.define(name, text(&body));
        }
        for name in ["an-url", "an-mto", "LINKSTYLE"] {
            self.names.insert(name.into(), Name::Man(name));
        }
    }

    pub(crate) fn www_macro(&mut self, name: &str, args: &[Text]) {
        let part = |i: usize| args.get(i).map_or(&[][..], |a| a);
        if name == "LINKSTYLE" {
            let links = &mut self.www;
            links.color = plain(part(0));
            links.font = plain(part(1));
            links.open = part(2).to_vec();
            links.close = part(3).to_vec();
            return;
        }
        let Links {
            color,
            font,
            open,
            close,
        } = &self.www;
        let mut address = [&text("\\%")[..], open].concat();
        for (i, item) in part(0).iter().enumerate() {
            address.push(item.clone());
            // An address may continue on the next line after a slash.
            let slash = Item::Char('/');
            if name == "an-url" && *item == slash && part(0).get(i + 1) != Some(&slash) {
                address.extend(text("\\:"));
            }
        }
        address.extend(close.iter().cloned());
        if self.is_web() {
            let start = if name == "an-url" { "" } else { "mailto:" };
            let link = text(&format!(
                "\\X\u{1}tty: link {start}{}\u{1}",
                super::man::target(part(0))
            ));
            let shown = if part(1).is_empty() { part(0) } else { part(1) };
            let end = text("\\X\u{1}tty: link\u{1}");
            return self.insert(&[&link, shown, &end, part(2)], "");
        }
        let marked = |shown: &[Item]| {
            let start = text(&format!("\\m[{color}]\\f[{font}]"));
            [&start, shown, &text("\\f[]\\m[]")].concat()
        };
        let mut line = match (part(1), name) {
            ([], "an-url") => marked(&address),
            ([], _) => marked(part(0)),
            (shown, _) => [marked(shown), text(" "), address].concat(),
        };
        line.extend(part(2).iter().cloned());
        self.insert(&[&line], "");
    }
}
