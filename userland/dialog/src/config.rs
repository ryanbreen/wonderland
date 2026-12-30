//! The file that DIALOGRC names: the colors of the parts of a box, and some defaults.
use bu_boxes::{feed, Key, Style};
use std::{
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    os::unix::fs::{fchown, MetadataExt},
    path::{Path, PathBuf},
};

/// The parts of a box that have a color. Their order is that of `PARTS`. A file can set the
/// border of an inputbox, but in Debian's dialog, too, its frame has the color of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
pub enum Part {
    Screen,
    Shadow,
    Dialog,
    Title,
    Border,
    ButtonActive,
    ButtonInactive,
    ButtonKeyActive,
    ButtonKeyInactive,
    ButtonLabelActive,
    ButtonLabelInactive,
    InputBox,
    InputBoxBorder,
    SearchBox,
    SearchBoxTitle,
    SearchBoxBorder,
    PositionIndicator,
    MenuBox,
    MenuBoxBorder,
    Item,
    ItemSelected,
    Tag,
    TagSelected,
    TagKey,
    TagKeySelected,
    Check,
    CheckSelected,
    UpArrow,
    DownArrow,
    ItemHelp,
    FormActiveText,
    FormText,
    FormReadOnly,
    Gauge,
    Border2,
    InputBoxBorder2,
    SearchBoxBorder2,
    MenuBoxBorder2,
}

/// The name of each part in the file, and what it has when the file does not say it.
const PARTS: [(&str, &str); 38] = [
    ("screen_color", "(CYAN,BLUE,ON)"),
    ("shadow_color", "(BLACK,BLACK,ON)"),
    ("dialog_color", "(BLACK,WHITE,OFF)"),
    ("title_color", "(BLUE,WHITE,ON)"),
    ("border_color", "(WHITE,WHITE,ON)"),
    ("button_active_color", "(WHITE,BLUE,ON)"),
    ("button_inactive_color", "dialog_color"),
    ("button_key_active_color", "button_active_color"),
    ("button_key_inactive_color", "(RED,WHITE,OFF)"),
    ("button_label_active_color", "(YELLOW,BLUE,ON)"),
    ("button_label_inactive_color", "(BLACK,WHITE,ON)"),
    ("inputbox_color", "dialog_color"),
    ("inputbox_border_color", "dialog_color"),
    ("searchbox_color", "dialog_color"),
    ("searchbox_title_color", "title_color"),
    ("searchbox_border_color", "border_color"),
    ("position_indicator_color", "title_color"),
    ("menubox_color", "dialog_color"),
    ("menubox_border_color", "border_color"),
    ("item_color", "dialog_color"),
    ("item_selected_color", "button_active_color"),
    ("tag_color", "title_color"),
    ("tag_selected_color", "button_label_active_color"),
    ("tag_key_color", "button_key_inactive_color"),
    ("tag_key_selected_color", "(RED,BLUE,ON)"),
    ("check_color", "dialog_color"),
    ("check_selected_color", "button_active_color"),
    ("uarrow_color", "(GREEN,WHITE,ON)"),
    ("darrow_color", "uarrow_color"),
    ("itemhelp_color", "(WHITE,BLACK,OFF)"),
    ("form_active_text_color", "button_active_color"),
    ("form_text_color", "(WHITE,CYAN,ON)"),
    ("form_item_readonly_color", "(CYAN,WHITE,ON)"),
    ("gauge_color", "title_color"),
    ("border2_color", "dialog_color"),
    ("inputbox_border2_color", "dialog_color"),
    ("searchbox_border2_color", "dialog_color"),
    ("menubox_border2_color", "dialog_color"),
];

const COLORS: [&str; 8] = [
    "BLACK", "RED", "GREEN", "YELLOW", "BLUE", "MAGENTA", "CYAN", "WHITE",
];

/// What a key can be bound to, with the names of dialog(1).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Does {
    /// The same as this key, which is bound to it anyway.
    Like(Key),
    /// End the box with the button that is active.
    Leave,
    HelpFile,
    FormNext,
    FormPrevious,
}

/// A widget, or `*`, the key, and what it does.
pub type Binding = (String, Key, Does);

pub struct Config {
    pub aspect: usize,
    pub tab_len: usize,
    pub visit_items: bool,
    pub scrollbar: bool,
    pub shadow: bool,
    pub colors: bool,
    pub separate_widget: Vec<u8>,
    pub bindings: Vec<Binding>,
    parts: [Style; PARTS.len()],
}

impl Default for Config {
    fn default() -> Self {
        let mut config = Self {
            aspect: 0,
            tab_len: 0,
            visit_items: false,
            scrollbar: false,
            shadow: true,
            colors: true,
            separate_widget: Vec::new(),
            bindings: Vec::new(),
            parts: [Style::PLAIN; PARTS.len()],
        };
        // A color can stand before the one that it names.
        for _ in 0..3 {
            for (i, (_, value)) in PARTS.iter().enumerate() {
                config.parts[i] = config.style_of(value).unwrap_or_default();
            }
        }
        config
    }
}

impl Config {
    /// The first of the files that is there.
    pub fn read() -> Result<Self, String> {
        let named = std::env::var_os("DIALOGRC").filter(|name| !name.is_empty());
        let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".dialogrc"));
        let mut paths = vec![named.map(PathBuf::from), home, Some("/etc/dialogrc".into())];
        for path in paths.drain(..).flatten() {
            if let Ok(text) = fs::File::open(&path).and_then(feed::whole) {
                let text = String::from_utf8_lossy(&text);
                return Self::parse(&text).map_err(|(line, message)| {
                    let name = bu_boxes::text::visible(path.as_os_str().as_encoded_bytes());
                    format!("{name}:{line}: {message}")
                });
            }
        }
        Ok(Self::default())
    }

    fn parse(text: &str) -> Result<Self, (usize, String)> {
        let mut config = Self::default();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if !line.is_empty() && !line.starts_with('#') {
                config.line(line).map_err(|message| (i + 1, message))?;
            }
        }
        Ok(config)
    }

    fn line(&mut self, line: &str) -> Result<(), String> {
        if let Some(rest) = line
            .strip_prefix("bindkey")
            .filter(|r| r.starts_with([' ', '\t']))
        {
            return self.bind(rest);
        }
        let (name, value) = line
            .split_once('=')
            .ok_or("neither a setting nor bindkey")?;
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
        let number = || {
            value
                .parse()
                .map_err(|_| format!("invalid number '{value}'"))
        };
        let switch = || match &*value.to_ascii_uppercase() {
            "ON" => Ok(true),
            "OFF" => Ok(false),
            _ => Err(format!("'{value}' is neither ON nor OFF")),
        };
        match &*name {
            "aspect" => self.aspect = number()?,
            "tab_len" => self.tab_len = number()?.min(1000),
            "visit_items" => self.visit_items = switch()?,
            "use_scrollbar" => self.scrollbar = switch()?,
            "use_shadow" => self.shadow = switch()?,
            "use_colors" => self.colors = switch()?,
            "separate_widget" => {
                let inside = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
                let inside = inside.ok_or("a text stands in double quotes")?;
                self.separate_widget = inside.as_bytes().to_vec();
            }
            _ => {
                let at = PARTS.iter().position(|p| p.0 == name);
                let at = at.ok_or_else(|| format!("unknown setting '{name}'"))?;
                self.parts[at] = self
                    .style_of(value)
                    .ok_or_else(|| format!("invalid color '{value}'"))?;
            }
        }
        Ok(())
    }

    /// `(foreground,background,bold,underline,reverse)`, of which the last two can be missing,
    /// or the name of another part.
    fn style_of(&self, value: &str) -> Option<Style> {
        let Some(inside) = value.strip_prefix('(') else {
            let name = value.to_ascii_lowercase();
            return Some(self.parts[PARTS.iter().position(|p| p.0 == name)?]);
        };
        let mut words = inside
            .strip_suffix(')')?
            .split(',')
            .map(|w| w.trim().to_ascii_uppercase());
        let mut color = || {
            let word = words.next()?;
            COLORS.iter().position(|c| *c == word)
        };
        let mut style = Style::new(color()? as u8, color()? as u8);
        for on in [&mut style.bold, &mut style.underline, &mut style.reverse] {
            *on = match words.next().as_deref() {
                Some("ON") => true,
                Some("OFF") | None => false,
                Some(_) => return None,
            };
        }
        words.next().is_none().then_some(style)
    }

    fn bind(&mut self, rest: &str) -> Result<(), String> {
        let words: Vec<_> = rest.split_whitespace().collect();
        let &[widget, key, does] = &words[..] else {
            return Err("bindkey has a widget, a key, and what it does".to_owned());
        };
        let key = key_of(key).ok_or_else(|| format!("unknown key '{key}' of bindkey"))?;
        let does = does_of(does)
            .ok_or_else(|| format!("'{does}' is not supported as the action of bindkey"))?;
        self.bindings.push((widget.to_ascii_lowercase(), key, does));
        Ok(())
    }

    /// What a key does in a widget, if the file says it. The widget goes before `*`, and the
    /// last line before the others.
    pub fn bound(&self, widget: &str, key: &Key) -> Option<&Does> {
        let find = |name: &str| self.bindings.iter().rfind(|b| b.0 == name && b.1 == *key);
        find(widget).or_else(|| find("*")).map(|b| &b.2)
    }

    pub fn style(&self, part: Part) -> Style {
        self.parts[part as usize]
    }

    /// What `--create-rc` writes: all that this was read from, but for its remarks.
    pub fn sample(&self) -> String {
        let switch = |on: bool| if on { "ON" } else { "OFF" };
        let mut text = format!(
            "# Settings of dialog, written by 'dialog --create-rc'. DIALOGRC names this file.\n\
             # A color is (foreground,background,bold), then underline and reverse if wanted,\n\
             # or the name of a color above it.\n\
             # The names of the colors: {}.\n\n\
             # Columns for each row of a box that finds its own size. 0 is the default.\n\
             aspect = {}\n\n\
             # What stands between the answers of two boxes. An empty text is a tab.\n\
             separate_widget = \"{}\"\n\n\
             # The columns of a tab in a text box. 0 is the default.\n\
             tab_len = {}\n\n\
             # Let Tab stop at the list too.\n\
             visit_items = {}\n\n\
             # Show how far a list is scrolled.\n\
             use_scrollbar = {}\n\n\
             # Let boxes throw shadows.\n\
             use_shadow = {}\n\n\
             # Use colors where the terminal has them.\n\
             use_colors = {}\n\n",
            COLORS.join(", "),
            self.aspect,
            String::from_utf8_lossy(&self.separate_widget),
            self.tab_len,
            switch(self.visit_items),
            switch(self.scrollbar),
            switch(self.shadow),
            switch(self.colors),
        );
        for (i, (name, value)) in PARTS.iter().enumerate() {
            let style = self.parts[i];
            // A name stays a name while it still says the same.
            if self.style_of(value) == Some(style) {
                let _ = writeln!(text, "{name} = {value}");
                continue;
            }
            let color = |c: Option<u8>| COLORS[usize::from(c.unwrap_or(0) & 7)];
            let _ = writeln!(
                text,
                "{name} = ({},{},{},{},{})",
                color(style.fore),
                color(style.back),
                switch(style.bold),
                switch(style.underline),
                switch(style.reverse)
            );
        }
        text.push_str(
            "\n# What a key does in a box, or in all of them, which '*' stands for:\n\
             # bindkey BOX KEY ACTION\n",
        );
        for all in [false, true] {
            for (widget, key, does) in self.bindings.iter().filter(|b| (b.0 == "*") == all) {
                let does = ACTIONS.iter().find(|a| a.1() == *does);
                if let (Some(key), Some((does, _))) = (name_of(key), does) {
                    let _ = writeln!(text, "bindkey {widget} {key} {does}");
                }
            }
        }
        text
    }

    /// The colors of a terminal that has none.
    pub fn without_colors(&mut self) {
        let window = Style::PLAIN.reversed();
        self.parts = [window; PARTS.len()];
        let bold = Style::PLAIN.bold();
        let underlined = Style {
            underline: true,
            ..Style::PLAIN
        };
        for (part, style) in [
            (Part::Screen, Style::PLAIN),
            (Part::Shadow, Style::PLAIN),
            (Part::ItemHelp, Style::PLAIN),
            (Part::ButtonActive, bold),
            (Part::ButtonKeyActive, underlined),
            (Part::ButtonLabelActive, Style::PLAIN),
            (Part::ButtonInactive, Style::PLAIN),
            (Part::ButtonKeyInactive, underlined),
            (Part::ButtonLabelInactive, Style::PLAIN),
            (Part::ItemSelected, Style::PLAIN),
            (Part::TagKey, Style::PLAIN),
            (Part::TagKeySelected, bold),
            (Part::FormText, Style::PLAIN),
            (Part::FormReadOnly, Style::PLAIN),
            (Part::FormActiveText, bold.reversed()),
        ] {
            self.parts[part as usize] = style;
        }
        self.shadow = false;
    }
}

fn back_tab() -> Key {
    Key::Modified(Box::new(Key::Byte(b'\t')), 1)
}

/// The keys that have a name.
fn named() -> [(&'static str, Key); 15] {
    [
        ("TAB", Key::Byte(b'\t')),
        ("BTAB", back_tab()),
        ("UP", Key::Up),
        ("DOWN", Key::Down),
        ("LEFT", Key::Left),
        ("RIGHT", Key::Right),
        ("HOME", Key::Home),
        ("END", Key::End),
        ("LL", Key::End),
        ("PPAGE", Key::PageUp),
        ("NPAGE", Key::PageDown),
        ("DC", Key::Delete),
        ("IC", Key::Insert),
        ("ENTER", Key::Enter),
        ("BACKSPACE", Key::Backspace),
    ]
}

/// How the file writes a key. `key_of` reads it again.
fn name_of(key: &Key) -> Option<String> {
    if let Some((name, _)) = named().into_iter().find(|n| n.1 == *key) {
        return Some(name.to_owned());
    }
    Some(match key {
        Key::Escape => "^[".to_owned(),
        Key::Function(n) => format!("F{n}"),
        Key::Byte(byte @ 0..=0x1f) => format!("^{}", char::from(byte | 0x40)),
        Key::Byte(byte) if byte.is_ascii_graphic() => char::from(*byte).to_string(),
        Key::Byte(byte) => format!("\\{byte:03o}"),
        _ => return None,
    })
}

fn key_of(name: &str) -> Option<Key> {
    if let Some((_, key)) = named().into_iter().find(|n| n.0 == name) {
        return Some(key);
    }
    let bytes = name.as_bytes();
    Some(match (name, bytes) {
        // The C notation, whose control characters mean the keys that send them.
        (_, [b'\\', letter]) => of_byte(match letter {
            b'b' => 8,
            b'f' => 12,
            b'n' => b'\n',
            b'r' => b'\r',
            b's' => b' ',
            b't' => b'\t',
            b'^' | b'?' | b'\\' => *letter,
            _ => return None,
        }),
        (_, [b'\\', digits @ ..]) if digits.len() == 3 => {
            of_byte(u8::from_str_radix(&name[1..], 8).ok()?)
        }
        (_, [b'^', b'?']) => Key::Backspace,
        (_, [b'^', letter @ b'@'..=b'_']) => of_byte(letter & 0x1f),
        (_, [b'~', b'?']) => Key::Byte(0xff),
        (_, [b'~', letter @ b'@'..=b'_']) => Key::Byte(letter & 0x1f | 0x80),
        (_, [byte]) => of_byte(*byte),
        _ => {
            let number = name.strip_prefix('F')?;
            Key::Function(number.parse().ok().filter(|n| (1..=63).contains(n))?)
        }
    })
}

fn of_byte(byte: u8) -> Key {
    match byte {
        b'\r' => Key::Enter,
        0x1b => Key::Escape,
        0x7f => Key::Backspace,
        _ => Key::Byte(byte),
    }
}

type Action = (&'static str, fn() -> Does);

/// What a key can do has a name too.
const ACTIONS: [Action; 6] = [
    ("LEAVE", || Does::Leave),
    ("HELPFILE", || Does::HelpFile),
    ("FIELD_NEXT", || Does::Like(Key::Byte(b'\t'))),
    ("FIELD_PREV", || Does::Like(back_tab())),
    ("FORM_NEXT", || Does::FormNext),
    ("FORM_PREV", || Does::FormPrevious),
];

fn does_of(name: &str) -> Option<Does> {
    let action = ACTIONS.iter().find(|a| name.eq_ignore_ascii_case(a.0));
    action.map(|a| a.1())
}

pub fn write_sample(config: &Config, name: OsString) -> Result<(), String> {
    replace(Path::new(&name), config.sample().as_bytes())
        .map_err(|e| format!("{}: {}", name.to_string_lossy(), bu_diag::file_error(&e)))
}

/// Write a file beside the one that is there, and give it the name when it is whole. Until then,
/// and if something fails, the old one stays as it is. So does a link that leads to it.
fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    let is_link = fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    let before = fs::metadata(path).ok();
    // A terminal or a pipe has nothing to lose, and neither has a link to a file that is not.
    if before.as_ref().map_or(is_link, |m| !m.is_file()) {
        return fs::write(path, text);
    }
    // Who may not write the old one may not replace it either, also in a folder of their own.
    if before.is_some() {
        fs::File::options().write(true).open(path)?;
    }
    let path = match is_link {
        true => fs::canonicalize(path)?,
        false => path.to_owned(),
    };
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}", std::process::id()));
    let mode = if before.is_some() { 0o600 } else { 0o666 };
    let (guard, mut file) = bu_sys::ScratchFile::create_with_mode(path.with_file_name(name), mode)?;
    file.write_all(text)?;
    if let Some(before) = before {
        let now = file.metadata()?;
        if (now.uid(), now.gid()) != (before.uid(), before.gid()) {
            fchown(&file, Some(before.uid()), Some(before.gid()))?;
        }
        file.set_permissions(before.permissions())?;
    }
    file.sync_all()?;
    drop(file);
    fs::rename(guard.path(), &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_says_the_same() {
        let text = "aspect = 3\nshadow_color = (RED,GREEN,ON,ON)\ntitle_color = shadow_color\n\
                    use_shadow = off\nbindkey * ^F HELPFILE\nbindkey menu F5 leave\n";
        let first = Config::parse(text).expect("settings");
        let second = Config::parse(&first.sample()).expect("its sample");
        assert_eq!(first.sample(), second.sample());
        assert_eq!(
            first.style(Part::Title),
            Style {
                underline: true,
                ..Style::new(1, 2).bold()
            }
        );
        assert_eq!(first.bound("yesno", &Key::Byte(6)), Some(&Does::HelpFile));
        assert_eq!(first.bound("menu", &Key::Function(5)), Some(&Does::Leave));
        assert_eq!(first.bound("yesno", &Key::Function(5)), None);
        assert_eq!(first.bindings[..1], second.bindings[1..]);
    }

    #[test]
    fn a_key_has_the_name_that_it_is_read_by() {
        let bytes = (0..=u8::MAX).map(of_byte);
        let functions = (1..=63).map(Key::Function);
        let names = named().into_iter().map(|n| n.1);
        for key in bytes.chain(functions).chain(names) {
            let name = name_of(&key).expect("a name");
            assert!(!name.contains(char::is_whitespace), "{name:?}");
            assert_eq!(key_of(&name), Some(key), "{name}");
        }
    }

    #[test]
    fn a_new_file_takes_the_name_when_it_is_whole() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let top = std::env::temp_dir().join(format!("dialog-rc-{}", std::process::id()));
        fs::create_dir(&top).expect("a folder");
        let (file, link) = (top.join("rc"), top.join("link"));
        fs::write(&file, "old").expect("a file");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("its mode");
        symlink("rc", &link).expect("a link");
        let held = fs::File::open(&file).expect("the old file");
        replace(&link, b"new").expect("the new file");
        assert_eq!(feed::whole(held).ok(), Some(b"old".to_vec()));
        assert_eq!(fs::read(&file).ok(), Some(b"new".to_vec()));
        assert!(fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink()));
        let mode = fs::metadata(&file).map(|m| m.mode() & 0o777);
        assert_eq!(mode.ok(), Some(0o640));
        assert_eq!(fs::read_dir(&top).map(Iterator::count).ok(), Some(2));
        fs::remove_dir_all(&top).expect("the end");
    }

    #[test]
    fn mistakes_have_a_line() {
        for (text, line) in [
            ("nosuch = 3", 1),
            ("\ntab_len = x", 2),
            ("# a\n\nbindkey a", 3),
        ] {
            assert_eq!(Config::parse(text).err().map(|e| e.0), Some(line));
        }
    }
}
