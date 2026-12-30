//! The colors of the parts of a box, and how NEWT_COLORS changes them.
use bu_boxes::{feed, grid, Style};
use std::{ffi::OsString, fs::File, os::unix::ffi::OsStrExt};

/// The parts that a setting can name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Root,
    RootText,
    Border,
    Window,
    Shadow,
    Title,
    Button,
    ActButton,
    CompactButton,
    CheckBox,
    ActCheckBox,
    Entry,
    ListBox,
    ActListBox,
    ActSelListBox,
    TextBox,
    EmptyScale,
    FullScale,
    /// These belong to parts that whiptail does not draw.
    Unused,
}

const PARTS: [(&str, Part); 23] = [
    ("root", Part::Root),
    ("roottext", Part::RootText),
    ("border", Part::Border),
    ("window", Part::Window),
    ("shadow", Part::Shadow),
    ("title", Part::Title),
    ("button", Part::Button),
    ("actbutton", Part::ActButton),
    ("compactbutton", Part::CompactButton),
    ("checkbox", Part::CheckBox),
    ("actcheckbox", Part::ActCheckBox),
    ("entry", Part::Entry),
    ("listbox", Part::ListBox),
    ("actlistbox", Part::ActListBox),
    ("actsellistbox", Part::ActSelListBox),
    ("textbox", Part::TextBox),
    ("emptyscale", Part::EmptyScale),
    ("fullscale", Part::FullScale),
    ("label", Part::Unused),
    ("acttextbox", Part::Unused),
    ("helpline", Part::Unused),
    ("disentry", Part::Unused),
    ("sellistbox", Part::Unused),
];

const COLORS: [&str; 16] = [
    "black",
    "red",
    "green",
    "brown",
    "blue",
    "magenta",
    "cyan",
    "lightgray",
    "gray",
    "brightred",
    "brightgreen",
    "yellow",
    "brightblue",
    "brightmagenta",
    "brightcyan",
    "white",
];

pub struct Look {
    styles: [Style; Part::Unused as usize + 1],
    /// Whether a box throws a shadow. Without colors it would not be seen.
    pub shadows: bool,
}

impl Look {
    pub fn style(&self, part: Part) -> Style {
        self.styles[part as usize]
    }

    /// The text over a scale stays white and bold.
    pub fn over(&self, part: Part) -> Style {
        match self.shadows {
            true => Style {
                fore: Some(grid::WHITE),
                ..self.style(part).bold()
            },
            false => self.style(part),
        }
    }

    pub fn new(colored: bool) -> Self {
        let mut look = Self {
            styles: [Style::PLAIN; Part::Unused as usize + 1],
            shadows: colored,
        };
        use grid::{BLACK, BLUE, RED, WHITE};
        let mut set = |part, style| look.styles[part as usize] = style;
        if !colored {
            for part in [
                Part::Button,
                Part::ActButton,
                Part::ActCheckBox,
                Part::ActListBox,
            ] {
                set(part, Style::PLAIN.reversed());
            }
            set(Part::ActSelListBox, Style::PLAIN.reversed().bold());
            let scale = Style {
                underline: true,
                ..Style::PLAIN
            };
            set(Part::EmptyScale, scale);
            set(Part::FullScale, scale.reversed());
            return look;
        }
        for (part, fore, back) in [
            (Part::Root, WHITE, BLUE),
            (Part::RootText, WHITE, BLUE),
            (Part::Border, BLACK, WHITE),
            (Part::Window, BLACK, WHITE),
            (Part::Shadow, WHITE, BLACK),
            (Part::Title, RED, WHITE),
            (Part::Button, WHITE, RED),
            (Part::ActButton, RED, WHITE),
            (Part::CompactButton, BLACK, WHITE),
            (Part::CheckBox, WHITE, BLUE),
            (Part::ActCheckBox, WHITE, RED),
            (Part::Entry, WHITE, BLUE),
            (Part::ListBox, BLACK, WHITE),
            (Part::ActListBox, WHITE, BLUE),
            (Part::ActSelListBox, WHITE, RED),
            (Part::TextBox, BLACK, WHITE),
            (Part::EmptyScale, WHITE, BLUE),
            (Part::FullScale, WHITE, RED),
        ] {
            set(part, Style::new(fore, back));
        }
        look
    }

    /// Take the settings from the environment: NEWT_COLORS, or the file that NEWT_COLORS_FILE
    /// names.
    pub fn of_environment(&mut self) {
        if !self.shadows {
            return;
        }
        let read = |name| std::env::var_os(name).filter(|value: &OsString| !value.is_empty());
        if let Some(text) = read("NEWT_COLORS") {
            self.change(text.as_bytes());
        } else if let Some(path) = read("NEWT_COLORS_FILE") {
            if let Ok(text) = File::open(path).and_then(feed::whole) {
                self.change(&text);
            }
        }
    }

    /// Settings such as `root=white,blue`, with blanks, line feeds, `:`, or `;` between them.
    fn change(&mut self, text: &[u8]) {
        let words = text.split(|b| b.is_ascii_whitespace() || matches!(b, b':' | b';'));
        for word in words {
            let text = String::from_utf8_lossy(word);
            let Some((name, colors)) = text.split_once('=') else {
                continue;
            };
            let Some((fore, back)) = colors.split_once(',') else {
                continue;
            };
            let part = PARTS.iter().find(|(part, _)| *part == name);
            if let Some(&(_, part)) = part {
                self.styles[part as usize] = match (color(fore), color(back)) {
                    (Some(fore), Some(back)) => Style {
                        fore,
                        back,
                        ..Style::PLAIN
                    },
                    _ => Style::new(grid::WHITE, grid::BLACK),
                };
            }
        }
    }
}

/// A color by its name, or None inside for the color that the terminal has by itself.
fn color(name: &str) -> Option<Option<u8>> {
    if name == "default" {
        return Some(None);
    }
    if let Some(at) = COLORS.iter().position(|&color| color == name) {
        return Some(Some(at as u8));
    }
    let number = name.strip_prefix("color")?.parse().ok()?;
    Some(Some(number))
}
