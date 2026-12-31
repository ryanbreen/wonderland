//! What the formatter tells the driver of web pages beside the text: how lines are
//! arranged, and what is a heading, a tag of a list, or a column of a table. They are
//! commands of the form `x X devtag:.NAME VALUE`.
use super::{layout::Node, Troff};

/// How the lines are arranged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lines {
    fill: bool,
    center: bool,
    right: bool,
    /// Where the lines after the first one begin.
    indent: i64,
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            fill: true,
            center: false,
            right: false,
            indent: 0,
        }
    }
}

impl Troff<'_> {
    /// Say what differs in the line that comes next.
    pub(crate) fn describe_line(&mut self) {
        if !self.is_web() {
            return;
        }
        let env = &self.env;
        let aligned = |kind| env.fill && env.adjust && env.alignment == kind;
        let now = Lines {
            fill: env.fill,
            center: env.center > 0 || aligned('c'),
            right: env.right > 0 || aligned('r'),
            indent: env.indent,
        };
        let old = std::mem::replace(&mut self.page.web, now);
        for (name, old, now) in [
            ("fi", i64::from(old.fill), i64::from(now.fill)),
            ("ce", i64::from(old.center), i64::from(now.center)),
            ("rj", i64::from(old.right), i64::from(now.right)),
            ("in", old.indent, now.indent),
        ] {
            if old != now {
                self.out_line(&format!("x X devtag:.{name} {now}"));
            }
        }
    }

    /// Mark a place in the line for the driver.
    pub(crate) fn web_tag(&mut self, tag: &str) {
        if self.is_web() {
            let node = Node::Special(format!("devtag:.{tag}"), self.env.style());
            self.append(node);
        }
    }
}
