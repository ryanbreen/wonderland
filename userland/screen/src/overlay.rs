//! Pages of text over a window: the keys and what they do, and the notice at the start.
use crate::{
    keys::{describe, Mapped},
    model::{Id, Over, Session},
    parse,
};
use bu_mux::text;
use std::collections::BTreeMap;

pub enum Body {
    /// Commands with the keys for them, in columns, and then the keys whose commands have words.
    Keys {
        above: String,
        commands: Vec<(String, String)>,
        others: Vec<String>,
    },
    /// A heading and lines.
    Lines(&'static str, Vec<String>),
    /// Paragraphs, which are laid out in the width there is.
    Notice(Vec<String>),
}

pub struct Pages {
    pub body: Body,
    pub at: usize,
}

/// Where a line begins that stands in the middle.
pub fn middle(width: usize, line: &str) -> usize {
    width.saturating_sub(text::width(line) + 1) / 2
}

pub fn centered(width: usize, line: &str) -> String {
    format!("{}{line}", " ".repeat(middle(width, line)))
}

/// Lay a paragraph out.
fn wrapped(line: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in line.split(' ') {
        let last = &out[out.len() - 1];
        if !last.is_empty() && text::width(last) + 1 + text::width(word) >= width {
            out.push(String::new());
        }
        if let Some(last) = out.last_mut() {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    out
}

impl Pages {
    /// The rows of the page that is shown, and how many pages there are.
    pub fn rows(&self, w: usize, h: usize) -> (Vec<String>, usize) {
        let mut pages: Vec<Vec<String>> = Vec::new();
        let room = h.saturating_sub(5).max(1);
        match &self.body {
            Body::Keys {
                above,
                commands,
                others,
            } => {
                // One table goes over all pages, with the same space between its columns and beside them.
                let columns = (w / 23).max(1);
                let space = " ".repeat(w.saturating_sub(23 * columns + 1) / (columns + 1));
                let each = commands.len().div_ceil(columns);
                let mut page = vec![centered(w, above), String::new()];
                for y in 0..each {
                    if page.len() == room {
                        pages.push(std::mem::take(&mut page));
                    }
                    let row: String = commands
                        .iter()
                        .skip(y)
                        .step_by(each)
                        .map(|(name, keys)| format!("{space}{name:<11} {keys:<11}"))
                        .collect();
                    page.push(row.trim_end().to_owned());
                }
                // The other keys begin on the same page only when half of it is free.
                if page.len() + 2 > h / 2 {
                    pages.push(std::mem::take(&mut page));
                } else {
                    page.push(String::new());
                }
                for line in others {
                    if page.len() == room {
                        pages.push(std::mem::take(&mut page));
                    }
                    page.push(line.clone());
                }
                pages.push(page);
            }
            Body::Lines(_, lines) => pages.extend(lines.chunks(room).map(<[String]>::to_vec)),
            Body::Notice(paragraphs) => {
                let lines: Vec<String> = paragraphs
                    .iter()
                    .flat_map(|line| wrapped(line, w))
                    .collect();
                pages.extend(
                    lines
                        .chunks(h.saturating_sub(3).max(1))
                        .map(<[String]>::to_vec),
                );
            }
        }
        if pages.is_empty() {
            pages.push(Vec::new());
        }
        let count = pages.len();
        let at = self.at.min(count - 1);
        let heading = match &self.body {
            Body::Keys { .. } => Some("Screen"),
            Body::Lines(heading, _) => Some(*heading),
            Body::Notice(_) => None,
        };
        let mut rows = Vec::new();
        if let Some(heading) = heading {
            rows.extend([
                centered(
                    w,
                    &format!("{heading} key bindings, page {} of {count}.", at + 1),
                ),
                String::new(),
            ]);
        }
        rows.append(&mut pages[at]);
        rows.truncate(h.saturating_sub(2));
        rows.resize(h.saturating_sub(2), String::new());
        rows.push(centered(
            w,
            if at + 1 < count {
                "[Press Space for next page; Return to end.]"
            } else {
                "[Press Space or Return to end.]"
            },
        ));
        (rows, count)
    }
}

impl Session {
    fn show_pages(&mut self, id: Id, body: Body) {
        self.take_message(id);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let region = display.region();
        if region.w < 26 || region.h < 9 {
            return self.tell(id, "Window size too small for help page");
        }
        display
            .region_mut()
            .over
            .push(Over::Pages(Pages { body, at: 0 }));
        display.dirty = true;
    }

    /// `help`, for the command character or for a class of keys.
    pub fn show_help(&mut self, id: Id, class: &str) {
        let Some(display) = self.displays.get(&id) else {
            return;
        };
        let (first, literal) = self.users[display.user].escape;
        let above = if class.is_empty() {
            format!(
                "Command key:  {}   Literal {}:  {}",
                parse::name(first),
                parse::name(first),
                parse::name(literal)
            )
        } else {
            format!("Command class: '{class}'")
        };
        let mut commands: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut others = Vec::new();
        for (&key, action) in self.binds.get(class).into_iter().flatten() {
            if action.words.is_empty() {
                commands
                    .entry(action.name.to_owned())
                    .or_default()
                    .push(parse::name(key));
            } else {
                others.push(format!("{:<4} {}", parse::name(key), describe(action)));
            }
        }
        if class.is_empty() {
            others.push(":kB: focus prev".to_owned());
        }
        let commands = commands
            .into_iter()
            .map(|(name, keys)| (name, keys.join(" ")))
            .collect();
        self.show_pages(
            id,
            Body::Keys {
                above,
                commands,
                others,
            },
        );
    }

    pub fn show_maps(&mut self, id: Id, table: usize) {
        let lines = self.maps[table]
            .iter()
            .map(|line: &Mapped| Self::describe_key(line))
            .collect();
        self.show_pages(
            id,
            Body::Lines(["User", "Default", "Edit mode"][table], lines),
        );
    }

    /// What this is, and what one may do with it.
    pub fn show_notice(&mut self, id: Id) {
        let lines = [
            "", &crate::front::version(), "", "A window manager for terminals: one terminal has many windows, and programs in them stay while it is away.", "",
            "Press ^A ? for the keys, ^A c for a new window, ^A d to detach, and ^A QUIT to end all. screen -r comes back to a detached session.", "",
            "This is free software under the MIT license or the Apache License, version 2.0, at your option. There is NO WARRANTY, to the extent permitted by law.", "",
            "The manual page screen(1) has all commands, and what this screen does not do. startup_message off in ~/.screenrc turns this page off.",
        ];
        let (first, _) = self.users[0].escape;
        let quit = self
            .binds
            .get("")
            .into_iter()
            .flatten()
            .find(|(_, action)| action.name == "quit")
            .map_or(":quit".to_owned(), |(&key, _)| parse::name(key));
        let lines = lines
            .iter()
            .map(|line| {
                line.replace("^A", &parse::name(first))
                    .replace("QUIT", &quit)
            })
            .collect();
        self.show_pages(id, Body::Notice(lines));
    }

    pub fn pages_key(&mut self, id: Id, key: u8) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let region = display.region_mut();
        let (w, h) = (region.w, region.h);
        let Some(Over::Pages(pages)) = region.over.last_mut() else {
            return;
        };
        match key {
            b' ' if pages.at + 1 < pages.rows(w, h).1 => pages.at += 1,
            b' ' | b'\r' | b'\n' | 27 | 7 => {
                region.over.pop();
            }
            _ => return,
        }
        display.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_have_a_heading_and_an_end() {
        let commands = (0..51).map(|n| (format!("c{n}"), "k".to_owned())).collect();
        let pages = Pages {
            body: Body::Keys {
                above: "Command key:  ^A   Literal ^A:  a".to_owned(),
                commands,
                others: vec!["x".to_owned(); 3],
            },
            at: 0,
        };
        let (rows, count) = pages.rows(80, 24);
        assert_eq!((rows.len(), count), (23, 2));
        assert_eq!(
            rows[0],
            format!("{}Screen key bindings, page 1 of 2.", " ".repeat(23))
        );
        assert_eq!(
            rows[4],
            "  c0          k            c17         k            c34         k"
        );
        assert_eq!(
            rows[22],
            format!(
                "{}[Press Space for next page; Return to end.]",
                " ".repeat(18)
            )
        );
        assert_eq!(wrapped("one two three", 9), ["one two", "three"]);
    }
}
