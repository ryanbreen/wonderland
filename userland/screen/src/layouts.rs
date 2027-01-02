//! Arrangements of regions with a name, and what changes the regions of a display.
use crate::{
    model::{Action, Context, Id, Session},
    prompt::Ask,
    regions::{Layout, Saved, Size, To},
};
use bu_mux::text;

/// What `resize` says about a size.
fn size(word: &str) -> Option<Size> {
    match word {
        "=" => return Some(Size::Equal),
        "max" | "_" => return Some(Size::Most),
        "min" | "0" => return Some(Size::Least),
        _ => {}
    }
    let (digits, share) = match word.strip_suffix('%') {
        Some(digits) => (digits, true),
        None => (word, false),
    };
    let count = crate::parse::number(digits.trim_start_matches(['+', '-']))
        .filter(|_| digits.trim_start_matches(['+', '-']).len() + 1 >= digits.len())?;
    let signed = isize::try_from(count).ok()?;
    Some(match (digits.as_bytes()[0], share) {
        (b'+', false) => Size::More(signed),
        (b'-', false) => Size::More(-signed),
        (b'+', true) => Size::MoreShare(signed),
        (b'-', true) => Size::MoreShare(-signed),
        (_, true) => Size::Share(count as usize),
        _ => Size::Is(count as usize),
    })
}

impl Session {
    /// Remember the arrangement of a display that leaves it, if it has a name and is to be remembered.
    pub fn keep_layout(&mut self, id: Id) {
        let Some(display) = self.displays.get(&id).filter(|display| !display.ending) else {
            return;
        };
        let Some(number) = display.layout_number else {
            return;
        };
        self.layout_last = Some(number);
        if !self.settings.autosave {
            return;
        }
        if let Some(Some(saved)) = self.layouts.get_mut(number) {
            *saved = display.layout.save(&saved.title.clone());
        }
    }

    fn layout_named(&self, name: &str) -> Option<usize> {
        let there = |number: &usize| self.layouts.get(*number).is_some_and(Option::is_some);
        crate::parse::number(name)
            .map(|number| number as usize)
            .filter(there)
            .or_else(|| {
                self.layouts
                    .iter()
                    .position(|saved| saved.as_ref().is_some_and(|saved| saved.title == name))
            })
            .or_else(|| {
                self.layouts.iter().position(|saved| {
                    saved
                        .as_ref()
                        .is_some_and(|saved| !name.is_empty() && saved.title.starts_with(name))
                })
            })
    }

    /// Give a display another arrangement.
    fn take_layout(&mut self, id: Id, number: usize) {
        self.keep_layout(id);
        let Some(saved) = self.layouts.get(number).cloned().flatten() else {
            return;
        };
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let before: Vec<Id> = display
            .layout
            .regions
            .values()
            .filter_map(|region| region.window)
            .collect();
        let user = display.user;
        let mut layout = Layout::of(&saved);
        for region in layout.regions.values_mut() {
            region.window = region
                .window
                .filter(|window| self.windows.contains_key(window));
        }
        (display.layout, display.layout_number, display.scrolled) = (layout, Some(number), None);
        self.layout_last = Some(number);
        if let Some(window) = display.window() {
            self.current = Some(window);
        }
        for window in before {
            self.window_left(window, user);
        }
        self.arrange(id);
        self.redraw_all();
    }

    pub fn layout(&mut self, context: &Context, words: &[String]) {
        let name = words.get(1);
        if words.len() > 2 {
            return self.complain(context, &format!("layout {}: too many arguments", words[0]));
        }
        let word = words[0].as_str();
        // These need no display.
        match word {
            "show" => {
                let mine = context
                    .display
                    .and_then(|id| self.displays.get(&id))
                    .and_then(|display| display.layout_number);
                let all: Vec<String> = self
                    .layouts
                    .iter()
                    .enumerate()
                    .filter_map(|(number, saved)| {
                        Some(format!(
                            "{number}{} {}",
                            if mine == Some(number) { "*" } else { "" },
                            saved.as_ref()?.title
                        ))
                    })
                    .collect();
                return self.say(
                    context,
                    if all.is_empty() {
                        "No layouts defined".to_owned()
                    } else {
                        all.join("  ")
                    }
                    .as_str(),
                );
            }
            "autosave" => {
                if name.is_none()
                    && context
                        .display
                        .and_then(|id| self.displays.get(&id))
                        .is_some_and(|display| display.layout_number.is_none())
                {
                    return self.say(context, "not on a layout");
                }
                match name.map(|word| crate::parse::switch(word)) {
                    Some(Some(on)) => self.settings.autosave = on,
                    Some(None) => {
                        return self
                            .complain(context, "layout: invalid argument. Give 'on' or 'off'")
                    }
                    None => {}
                }
                return self.say(
                    context,
                    if self.settings.autosave {
                        "autosave is on"
                    } else {
                        "autosave is off"
                    },
                );
            }
            "attach" => {
                let Some(name) = name else {
                    let to = self
                        .settings
                        .layout_attach
                        .and_then(|number| self.layouts.get(number)?.as_ref())
                        .map_or("last layout".to_owned(), |saved| {
                            format!("layout {}", saved.title)
                        });
                    return self.say(context, &format!("will attach to {to}"));
                };
                if name == ":last" {
                    self.settings.layout_attach = None;
                    return;
                }
                match self.layout_named(name) {
                    Some(number) => self.settings.layout_attach = Some(number),
                    None => self.say(context, &format!("unknown layout '{name}'")),
                }
                return;
            }
            "new" | "remove" | "next" | "prev" | "select" | "title" | "number" | "save"
            | "dump" => {}
            _ => return self.say(context, "unknown layout subcommand"),
        }
        let Some(id) = context.display.filter(|id| self.displays.contains_key(id)) else {
            // A name is all that the arrangement of a detached session can have.
            if word == "new" {
                let title = name.map_or("layout", String::as_str).to_owned();
                self.add_layout(Layout::new(self.current).save(&title));
                return;
            }
            return self.complain(context, &format!("layout {word}: display required"));
        };
        let mine = self
            .displays
            .get(&id)
            .and_then(|display| display.layout_number)
            .filter(|&number| self.layouts.get(number).is_some_and(Option::is_some));
        match word {
            "new" => {
                self.keep_layout(id);
                let title = name.map_or("layout", String::as_str).to_owned();
                let number = self.add_layout(Layout::new(None).save(&title));
                if let Some(display) = self.displays.get_mut(&id) {
                    display.layout_number = None;
                }
                self.take_layout(id, number);
            }
            "remove" => {
                let number = match name {
                    Some(name) => match self.layout_named(name) {
                        Some(number) => Some(number),
                        None => return self.say(context, &format!("unknown layout '{name}'")),
                    },
                    None => mine,
                };
                let Some(number) = number else { return };
                self.layouts[number] = None;
                if self.settings.layout_attach == Some(number) {
                    self.settings.layout_attach = None;
                }
                if self.layout_last == Some(number) {
                    self.layout_last = None;
                }
                let next = self.layouts.iter().position(Option::is_some);
                let left: Vec<Id> = self
                    .displays
                    .values()
                    .filter(|display| display.layout_number == Some(number))
                    .map(|display| display.id)
                    .collect();
                for id in left {
                    if let Some(display) = self.displays.get_mut(&id) {
                        display.layout_number = None;
                    }
                    if let Some(next) = next {
                        self.take_layout(id, next);
                    }
                }
            }
            "next" | "prev" => {
                let all: Vec<usize> = (0..self.layouts.len())
                    .filter(|&number| self.layouts[number].is_some())
                    .collect();
                if all.is_empty() {
                    return self.say(context, "no layout defined");
                }
                let at = mine.and_then(|mine| all.iter().position(|&number| number == mine));
                let to = match (at, word) {
                    (Some(at), "next") => (at + 1) % all.len(),
                    (Some(at), _) => (at + all.len() - 1) % all.len(),
                    (None, "next") => 0,
                    (None, _) => all.len() - 1,
                };
                if Some(all[to]) != mine {
                    self.take_layout(id, all[to]);
                }
            }
            "select" => match name {
                None => self.ask(
                    id,
                    "Switch to layout: ",
                    Ask::Filled(Action {
                        name: "layout",
                        words: vec!["select".to_owned()],
                    }),
                    "",
                ),
                Some(name) => match self.layout_named(name) {
                    Some(number) if Some(number) == mine => {
                        let title = self.layouts[number]
                            .as_ref()
                            .map_or("", |saved| &saved.title)
                            .to_owned();
                        self.say(context, &format!("This IS layout {number} ({title})."));
                    }
                    Some(number) => self.take_layout(id, number),
                    None => self.say(context, "No such layout"),
                },
            },
            "save" => {
                let number = match name {
                    Some(name) => self.layout_named(name),
                    None => mine,
                };
                let Some(display) = self.displays.get(&id) else {
                    return;
                };
                match number {
                    Some(number) => {
                        let title = self.layouts[number]
                            .as_ref()
                            .map(|saved| saved.title.clone())
                            .unwrap_or_default();
                        self.layouts[number] = Some(display.layout.save(&title));
                    }
                    // A new name is one for what is there now.
                    None => {
                        if let Some(name) = name {
                            let saved = display.layout.save(name);
                            let number = self.add_layout(saved);
                            if mine.is_none() {
                                if let Some(display) = self.displays.get_mut(&id) {
                                    display.layout_number = Some(number);
                                }
                            }
                        } else {
                            self.say(context, "not on a layout");
                        }
                    }
                }
            }
            "dump" => {
                let file = name.map_or("layout-dump", String::as_str).to_owned();
                let commands = self
                    .displays
                    .get(&id)
                    .map(|display| display.layout.commands())
                    .unwrap_or_default();
                let path = std::path::Path::new(&bu_sys::os_string(text::to_bytes(&self.folder)))
                    .join(bu_sys::os_string(text::to_bytes(&file)));
                let message =
                    match crate::buffers::write_file(&path, true, false, commands.as_bytes()) {
                        Ok(()) => format!("Layout dumped to \"{file}\""),
                        Err(error) => {
                            format!("Error dumping layout: {}", bu_diag::file_error(&error))
                        }
                    };
                self.say(context, &message);
            }
            // The title or the number.
            _ => {
                let Some(own) = mine else {
                    return self.say(context, "not on a layout");
                };
                let title = self.layouts[own]
                    .as_ref()
                    .map(|saved| saved.title.clone())
                    .unwrap_or_default();
                match (word, name) {
                    ("title", None) => {
                        self.say(context, &format!("current layout is {own} ({title})"))
                    }
                    ("title", Some(name)) => {
                        if let Some(saved) = &mut self.layouts[own] {
                            saved.title.clone_from(name);
                        }
                        self.redraw_all();
                    }
                    (_, None) => self.say(context, &format!("This is layout {own} ({title}).")),
                    (_, Some(name)) => {
                        let Some(number) = crate::parse::number(name)
                            .filter(|&number| number < 100)
                            .map(|number| number as usize)
                        else {
                            return self.complain(
                                context,
                                "layout: invalid argument. Give numeric argument.",
                            );
                        };
                        if self.layouts.len() <= number {
                            self.layouts.resize(number + 1, None);
                        }
                        self.layouts.swap(own, number);
                        let renamed = |at: usize| {
                            if at == own {
                                number
                            } else if at == number {
                                own
                            } else {
                                at
                            }
                        };
                        for display in self.displays.values_mut() {
                            display.layout_number = display.layout_number.map(renamed);
                        }
                        for at in [&mut self.layout_last, &mut self.settings.layout_attach] {
                            *at = at.map(renamed);
                        }
                    }
                }
            }
        }
    }

    fn add_layout(&mut self, saved: Saved) -> usize {
        let number = self
            .layouts
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.layouts.len());
        if number == self.layouts.len() {
            self.layouts.push(Some(saved));
        } else {
            self.layouts[number] = Some(saved);
        }
        self.layout_last = Some(number);
        number
    }

    /// Another region has the focus.
    pub fn focus_changed(&mut self, id: Id) {
        let (w, h) = self.settings.focus_least;
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        for (least, across) in [(w, true), (h, false)] {
            let region = display.region();
            // A region has its line or its caption besides.
            let now = if across { region.w } else { region.h };
            if least > now {
                display.layout.resize(
                    Some(across),
                    false,
                    if least == usize::MAX {
                        Size::Most
                    } else {
                        Size::Is(least + 1)
                    },
                );
                display.layout.arrange();
            }
        }
        self.arrange(id);
    }

    pub fn move_focus(&mut self, context: &Context, id: Id, word: &str) {
        let to = match word {
            "next" => To::Next,
            "prev" => To::Prev,
            "up" => To::Up,
            "down" => To::Down,
            "left" => To::Left,
            "right" => To::Right,
            "top" => To::Top,
            "bottom" => To::Bottom,
            _ => {
                return self.complain(
                    context,
                    "usage: focus [next|prev|up|down|left|right|top|bottom]",
                )
            }
        };
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let before = display.layout.focus;
        display.layout.focus = display.layout.towards(to);
        if display.layout.focus != before {
            self.focus_changed(id);
        }
    }

    pub fn split(&mut self, context: &Context, id: Id, words: &[String]) {
        let across = match words.first().map(String::as_str) {
            None => false,
            Some("-v") => true,
            Some(_) => return self.complain(context, "split: only -v is an option"),
        };
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        // The first split brings captions with it, which take a row.
        display.layout.captions = true;
        display.layout.arrange();
        if let Err(message) = display.layout.split(!across) {
            self.say(context, message);
        }
        self.arrange(id);
    }

    pub fn close_region(&mut self, id: Id, others: bool) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let user = display.user;
        let before: Vec<Id> = display
            .layout
            .regions
            .values()
            .filter_map(|region| region.window)
            .collect();
        if others {
            display.layout.only();
        } else if !display.layout.remove() {
            return;
        }
        display.scrolled = None;
        for window in before {
            self.window_left(window, user);
        }
        self.focus_changed(id);
        self.redraw_all();
    }

    pub fn resize(&mut self, context: &Context, id: Id, words: &[String]) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        if display.layout.regions.len() == 1 {
            return self.say(context, "resize: need more than one region");
        }
        let (options, rest): (Vec<&String>, Vec<&String>) = words
            .iter()
            .partition(|word| matches!(word.as_str(), "-h" | "-v" | "-b" | "-l" | "-p"));
        let way = options.last().map_or("-l", |word| word.as_str());
        let Some(word) = rest.first() else {
            let label = match way {
                "-h" => "resize # columns: ",
                "-b" => "resize # both: ",
                _ => "resize # lines: ",
            };
            return self.ask(
                id,
                label,
                Ask::Filled(Action {
                    name: "resize",
                    words: words.to_vec(),
                }),
                "",
            );
        };
        let Some(size) = size(word).filter(|_| rest.len() == 1) else {
            return self.complain(
                context,
                "usage: resize [-h] [-v] [-l] [num | +num | -num | = | max | min]",
            );
        };
        // A size has the line or the caption in it, and the least one has not.
        let least = self.settings.focus_least;
        let wider = |across: bool| match size {
            Size::Is(count) => Size::Is(
                count.max(
                    if across { least.0 } else { least.1 }
                        .saturating_add(1)
                        .min(10_000),
                ),
            ),
            size => size,
        };
        match way {
            "-h" => display.layout.resize(Some(true), false, wider(true)),
            "-v" => display.layout.resize(Some(false), false, wider(false)),
            "-b" => {
                display.layout.resize(Some(true), false, wider(true));
                display.layout.resize(Some(false), false, wider(false));
            }
            way => display.layout.resize(None, way == "-p", wider(false)),
        }
        self.arrange(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (word, wanted) in [
            ("5", Some(Size::Is(5))),
            ("+5", Some(Size::More(5))),
            ("-5", Some(Size::More(-5))),
            ("20%", Some(Size::Share(20))),
            ("-20%", Some(Size::MoreShare(-20))),
            ("=", Some(Size::Equal)),
            ("_", Some(Size::Most)),
            ("0", Some(Size::Least)),
            ("x", None),
            ("+-5", None),
            ("", None),
        ] {
            assert_eq!(size(word), wanted, "{word}");
        }
    }
}
