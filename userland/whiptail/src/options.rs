//! The command line of whiptail(1).
use std::{ffi::OsString, os::unix::ffi::OsStrExt, os::unix::ffi::OsStringExt};

pub const HELP: &str = "\
Usage: whiptail [OPTION]... BOX TEXT HEIGHT WIDTH [ARGUMENT]...
Show a box on the terminal. The answer is the exit status, and a text on standard error.

Boxes:
  --msgbox TEXT HEIGHT WIDTH              a message, until Ok
  --infobox TEXT HEIGHT WIDTH             a message, without waiting
  --yesno TEXT HEIGHT WIDTH               a question for Yes or No
  --inputbox TEXT HEIGHT WIDTH [INIT]     a line of text
  --passwordbox TEXT HEIGHT WIDTH [INIT]  the same, with a star for each character
  --textbox FILE HEIGHT WIDTH             what a file says
  --menu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...
                                          one of several items
  --checklist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...
                                          any of several items. STATUS is on or off
  --radiolist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...
                                          one of several items that has a mark
  --gauge TEXT HEIGHT WIDTH PERCENT       how far a job is, from standard input

A height or a width of 0 is chosen so that the text fits.

Options:
      --backtitle TEXT      show a text in the first row of the screen
      --title TEXT          show a text in the frame of the box
      --topleft             put the box into the upper left corner
      --scrolltext          let the text scroll, with a bar at its right
      --clear               clear the screen at the end
      --fb, --fullbuttons   draw buttons with frames
      --ok-button TEXT      the text of the button Ok
      --cancel-button TEXT  the text of the button Cancel
      --yes-button TEXT     the text of the button Yes
      --no-button TEXT      the text of the button No
      --nocancel            leave the button Cancel out
      --defaultno           start on the button No
      --default-item TAG    start a menu on this item
      --notags              do not show the tags
      --noitem              do not show items. Only a menu still has them
                            on the command line
      --separate-output     write each tag of a checklist on its own line
      --output-fd FD        write the answer to this descriptor
  -h, --help                show this help and exit
  -v, --version             show the version and exit

Exit status: 0 for Ok and Yes, 1 for Cancel, No, and a mistake in an option, and 255 for Escape
and an error.
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Message,
    Info,
    YesNo,
    Input,
    Password,
    File,
    Menu,
    Checklist,
    Radiolist,
    Gauge,
}

const KINDS: [(&str, Kind, &str); 10] = [
    ("msgbox", Kind::Message, "TEXT HEIGHT WIDTH"),
    ("infobox", Kind::Info, "TEXT HEIGHT WIDTH"),
    ("yesno", Kind::YesNo, "TEXT HEIGHT WIDTH"),
    ("inputbox", Kind::Input, "TEXT HEIGHT WIDTH [INIT]"),
    ("passwordbox", Kind::Password, "TEXT HEIGHT WIDTH [INIT]"),
    ("textbox", Kind::File, "FILE HEIGHT WIDTH"),
    (
        "menu",
        Kind::Menu,
        "TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...",
    ),
    (
        "checklist",
        Kind::Checklist,
        "TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...",
    ),
    (
        "radiolist",
        Kind::Radiolist,
        "TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...",
    ),
    ("gauge", Kind::Gauge, "TEXT HEIGHT WIDTH PERCENT"),
];

pub struct Item {
    pub tag: Vec<u8>,
    pub text: Vec<u8>,
    pub on: bool,
}

pub struct Wanted {
    pub kind: Kind,
    /// The text, or the name of the file.
    pub text: Vec<u8>,
    pub height: usize,
    pub width: usize,
    pub list_height: usize,
    pub items: Vec<Item>,
    pub init: Vec<u8>,
    pub percent: usize,
    pub backtitle: Vec<u8>,
    pub title: Vec<u8>,
    pub yes: Vec<u8>,
    pub no: Vec<u8>,
    pub ok: Vec<u8>,
    pub cancel: Vec<u8>,
    pub no_cancel: bool,
    pub default_no: bool,
    pub default_item: Option<Vec<u8>>,
    pub full_buttons: bool,
    pub no_tags: bool,
    pub no_items: bool,
    pub separate: bool,
    pub scroll: bool,
    pub top_left: bool,
    pub clear: bool,
    pub output: i32,
}

pub enum Run {
    Help,
    Version,
    Box(Box<Wanted>),
}

/// A message, and the exit status for it.
pub type Mistake = (String, u8);

pub fn read(words: impl Iterator<Item = OsString>) -> Result<Run, Mistake> {
    let mut words = words.map(OsString::into_vec);
    let mut wanted = Wanted {
        kind: Kind::Info,
        text: Vec::new(),
        height: 0,
        width: 0,
        list_height: 0,
        items: Vec::new(),
        init: Vec::new(),
        percent: 0,
        backtitle: Vec::new(),
        title: Vec::new(),
        yes: b"Yes".to_vec(),
        no: b"No".to_vec(),
        ok: b"Ok".to_vec(),
        cancel: b"Cancel".to_vec(),
        no_cancel: false,
        default_no: false,
        default_item: None,
        full_buttons: false,
        no_tags: false,
        no_items: false,
        separate: false,
        scroll: false,
        top_left: false,
        clear: false,
        output: 2,
    };
    let (mut kind, mut rest, mut only_text) = (None, Vec::new(), false);
    while let Some(word) = words.next() {
        if only_text || !word.starts_with(b"-") {
            rest.push(word);
            continue;
        }
        if word == b"--" {
            only_text = true;
            continue;
        }
        let shown = String::from_utf8_lossy(&word).into_owned();
        let Some(long) = word.strip_prefix(b"--") else {
            match word.get(1) {
                Some(b'h') => return Ok(Run::Help),
                Some(b'v') => return Ok(Run::Version),
                _ => return Err((format!("{shown}: unknown option"), 1)),
            }
        };
        let (name, given) = match long.iter().position(|&b| b == b'=') {
            Some(at) => (&long[..at], Some(long[at + 1..].to_vec())),
            None => (long, None),
        };
        let name = std::str::from_utf8(name).unwrap_or_default();
        let place = match name {
            "title" => Some(&mut wanted.title),
            "backtitle" => Some(&mut wanted.backtitle),
            "yes-button" => Some(&mut wanted.yes),
            "no-button" => Some(&mut wanted.no),
            "ok-button" => Some(&mut wanted.ok),
            "cancel-button" => Some(&mut wanted.cancel),
            "default-item" => Some(wanted.default_item.insert(Vec::new())),
            _ => None,
        };
        let missing = || (format!("{shown}: missing argument"), 1);
        if let Some(place) = place {
            *place = given.or_else(|| words.next()).ok_or_else(missing)?;
            continue;
        }
        if name == "output-fd" {
            let text = given.or_else(|| words.next()).ok_or_else(missing)?;
            let number = std::str::from_utf8(&text).ok().and_then(|t| t.parse().ok());
            wanted.output = number.filter(|&n| n >= 0).ok_or_else(|| {
                let text = String::from_utf8_lossy(&text);
                (format!("{text}: invalid numeric value"), 1)
            })?;
            continue;
        }
        let switch = match name {
            "clear" => Some(&mut wanted.clear),
            "defaultno" => Some(&mut wanted.default_no),
            "fb" | "fullbuttons" => Some(&mut wanted.full_buttons),
            "nocancel" => Some(&mut wanted.no_cancel),
            "noitem" => Some(&mut wanted.no_items),
            "notags" => Some(&mut wanted.no_tags),
            "separate-output" => Some(&mut wanted.separate),
            "scrolltext" => Some(&mut wanted.scroll),
            "topleft" => Some(&mut wanted.top_left),
            _ => None,
        };
        let entry = KINDS.iter().find(|(kind, ..)| *kind == name);
        if switch.is_none() && entry.is_none() && !matches!(name, "help" | "version") {
            return Err((format!("{shown}: unknown option"), 1));
        }
        if given.is_some() {
            return Err((format!("{shown}: option does not take an argument"), 1));
        }
        match (name, switch, entry) {
            ("help", ..) => return Ok(Run::Help),
            ("version", ..) => return Ok(Run::Version),
            (_, Some(switch), _) => *switch = true,
            (_, _, Some(entry)) if kind.is_some_and(|k: &(_, _, _)| k.1 != entry.1) => {
                return Err(("only one box can be shown".to_owned(), 255));
            }
            (_, _, entry) => kind = entry,
        }
    }
    let Some(&(name, kind, usage)) = kind else {
        return Err(("no box is named".to_owned(), 255));
    };
    wanted.kind = kind;
    fill(&mut wanted, rest)
        .map_err(|reason| (format!("--{name}: {reason}: it needs {usage}"), 255))?;
    Ok(Run::Box(Box::new(wanted)))
}

/// A number, with blanks before it at most.
fn number(text: Vec<u8>) -> Result<usize, String> {
    let parsed = std::str::from_utf8(&text)
        .ok()
        .and_then(|t| t.trim_start().parse().ok());
    parsed.ok_or_else(|| format!("{:?} is no number", String::from_utf8_lossy(&text)))
}

/// Whether a status says that an item is on.
fn is_on(status: &[u8]) -> bool {
    [&b"on"[..], b"yes", b"1"]
        .iter()
        .any(|on| status.eq_ignore_ascii_case(on))
}

fn fill(wanted: &mut Wanted, rest: Vec<Vec<u8>>) -> Result<(), String> {
    let mut rest = rest.into_iter();
    let mut next = || rest.next().ok_or_else(|| "too few arguments".to_owned());
    wanted.text = next()?;
    wanted.height = number(next()?)?;
    wanted.width = number(next()?)?;
    match wanted.kind {
        Kind::Input | Kind::Password => wanted.init = rest.next().unwrap_or_default(),
        Kind::Gauge => wanted.percent = number(next()?)?.min(100),
        Kind::Menu | Kind::Checklist | Kind::Radiolist => {
            wanted.list_height = number(next()?)?;
            let with_status = wanted.kind != Kind::Menu;
            while let Some(tag) = rest.next() {
                let mut part = |name| {
                    let shown = std::ffi::OsStr::from_bytes(&tag).to_string_lossy();
                    rest.next()
                        .ok_or_else(|| format!("the item {shown:?} has no {name}"))
                };
                // A menu names its items even where they are not shown.
                let text = match wanted.no_items && with_status {
                    true => Vec::new(),
                    false => part("text")?,
                };
                let on = with_status && is_on(&part_status(with_status, &mut part)?);
                wanted.items.push(Item { tag, text, on });
            }
        }
        _ => {}
    }
    Ok(())
}

fn part_status(
    wanted: bool,
    part: &mut impl FnMut(&'static str) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    match wanted {
        true => part("status"),
        false => Ok(Vec::new()),
    }
}
