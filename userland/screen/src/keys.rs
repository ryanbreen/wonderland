//! What is typed: sequences that stand for commands, the command character with its classes of keys, and all the
//! rest, which goes to what lies on top in the region with the focus.
use crate::{
    encoding::{self, Encoding},
    model::{Action, Context, Id, Over, Session, Timer},
    parse,
};
use bu_mux::terminal::Terminal;
use bu_terminfo::Entry;
use std::{collections::BTreeMap, time::Duration};

/// A key of the terminal by its name in termcap, or the bytes themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Named(String),
    Bytes(Vec<u8>),
}

/// A line of a table of `bindkey`.
#[derive(Clone, Debug)]
pub struct Mapped {
    pub key: Key,
    /// For a terminal whose program set the application mode of the cursor keys or of the keypad.
    pub application: bool,
    /// However long it takes to type it.
    pub patient: bool,
    pub action: Action,
}

pub const USER: usize = 0;
pub const USUAL: usize = 1;
pub const COPY: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Skip {
    #[default]
    Nothing,
    User,
    All,
}

#[derive(Default)]
pub struct Keys {
    /// The class of keys that the next one is looked up in: an empty one after the command character.
    pub class: Option<String>,
    /// What was typed, and could be the start of something.
    pending: Vec<u8>,
    number: u64,
    /// The first bytes of a character that did not come whole, for a window that gets it in another encoding.
    part: Vec<u8>,
    /// The timer for the rest of an escape sequence that the reader waits for.
    escape: u64,
    skip: Skip,
    /// The lines of the tables with what the keys of this terminal send, and the bytes that one of them begins with.
    known: Vec<(Vec<u8>, usize, usize)>,
    starts: Vec<bool>,
    version: Option<u64>,
}

/// Names of keys in termcap, and in terminfo.
#[rustfmt::skip]
const NAMES: &[(&str, &str)] = &[
    ("Km", "kmous"), ("k0", "kf0"), ("k1", "kf1"), ("k2", "kf2"), ("k3", "kf3"), ("k4", "kf4"), ("k5", "kf5"), ("k6", "kf6"), ("k7", "kf7"), ("k8", "kf8"), ("k9", "kf9"), ("k;", "kf10"),
    ("F1", "kf11"), ("F2", "kf12"), ("F3", "kf13"), ("F4", "kf14"), ("F5", "kf15"), ("F6", "kf16"), ("F7", "kf17"), ("F8", "kf18"), ("F9", "kf19"), ("FA", "kf20"), ("FB", "kf21"), ("FC", "kf22"),
    ("FD", "kf23"), ("FE", "kf24"), ("kB", "kcbt"), ("kF", "kind"), ("kR", "kri"), ("kh", "khome"), ("kH", "kll"), ("@7", "kend"), ("kN", "knp"), ("kP", "kpp"), ("kI", "kich1"), ("kD", "kdch1"),
    ("ku", "kcuu1"), ("kd", "kcud1"), ("kr", "kcuf1"), ("kl", "kcub1"), ("kb", "kbs"), ("%1", "khlp"), ("%i", "kRIT"), ("#4", "kLFT"), ("#2", "kHOM"), ("*7", "kEND"), ("*4", "kDC"), ("K1", "ka1"),
    ("K2", "kb2"), ("K3", "ka3"), ("K4", "kc1"), ("K5", "kc3"), ("f0", ""), ("f1", ""), ("f2", ""), ("f3", ""), ("f4", ""), ("f5", ""), ("f6", ""), ("f7", ""), ("f8", ""), ("f9", ""),
    ("f+", ""), ("f-", ""), ("f*", ""), ("f/", ""), ("fq", ""), ("f.", ""), ("f,", ""), ("fe", ""),
];

pub fn is_name(name: &str) -> bool {
    NAMES.iter().any(|(known, _)| *known == name)
}

/// What programs in windows get for keys, first usually, and then in application mode.
#[rustfmt::skip]
const USUAL_KEYS: &[(&str, &str)] = &[
    ("Km", "\x1b[<"), ("k0", "\x1b[10~"), ("k1", "\x1bOP"), ("k2", "\x1bOQ"), ("k3", "\x1bOR"), ("k4", "\x1bOS"), ("k5", "\x1b[15~"), ("k6", "\x1b[17~"), ("k7", "\x1b[18~"),
    ("k8", "\x1b[19~"), ("k9", "\x1b[20~"), ("k;", "\x1b[21~"), ("F1", "\x1b[23~"), ("F2", "\x1b[24~"), ("kh", "\x1b[1~"), ("kH", "\x1b[4~"), ("@7", "\x1b[4~"), ("kN", "\x1b[6~"), ("kP", "\x1b[5~"),
    ("kI", "\x1b[2~"), ("kD", "\x1b[3~"), ("ku", "\x1b[A"), ("kd", "\x1b[B"), ("kr", "\x1b[C"), ("kl", "\x1b[D"), ("f0", "0"), ("f1", "1"), ("f2", "2"), ("f3", "3"), ("f4", "4"), ("f5", "5"),
    ("f6", "6"), ("f7", "7"), ("f8", "8"), ("f9", "9"), ("f+", "+"), ("f-", "-"), ("f*", "*"), ("f/", "/"), ("fq", "="), ("f.", "."), ("f,", ","), ("fe", "\r"),
];
#[rustfmt::skip]
const APPLICATION_KEYS: &[(&str, &str)] = &[
    ("ku", "\x1bOA"), ("kd", "\x1bOB"), ("kr", "\x1bOC"), ("kl", "\x1bOD"), ("f0", "\x1bOp"), ("f1", "\x1bOq"), ("f2", "\x1bOr"), ("f3", "\x1bOs"), ("f4", "\x1bOt"), ("f5", "\x1bOu"), ("f6", "\x1bOv"),
    ("f7", "\x1bOw"), ("f8", "\x1bOx"), ("f9", "\x1bOy"), ("f+", "\x1bOk"), ("f-", "\x1bOm"), ("f*", "\x1bOj"), ("f/", "\x1bOo"), ("fq", "\x1bOX"), ("f.", "\x1bOn"), ("f,", "\x1bOl"), ("fe", "\x1bOM"),
];
/// What xterm sends for keys where that is not what programs in windows get.
#[rustfmt::skip]
const XTERM_KEYS: &[(&str, &str)] = &[
    ("ku", "\x1bOA"), ("kd", "\x1bOB"), ("kr", "\x1bOC"), ("kl", "\x1bOD"), ("kh", "\x1bOH"), ("@7", "\x1bOF"), ("kB", "\x1b[Z"), ("kF", "\x1b[1;2B"), ("kR", "\x1b[1;2A"), ("%i", "\x1b[1;2C"), ("#4", "\x1b[1;2D"),
];
/// In copy mode a key is one of its movements. These bytes are no characters, and so nobody types them.
#[rustfmt::skip]
const COPY_KEYS: &[(&str, u8)] = &[
    ("Km", 0x92), ("kF", 0x04), ("kR", 0x15), ("kh", 0x81), ("kH", 0x85), ("@7", 0x85), ("kN", 0x06), ("kP", 0x02), ("ku", 0x90), ("kd", 0x8e), ("kr", 0x86), ("kl", 0x82),
];

fn stuff(text: &str) -> Action {
    Action {
        name: "stuff",
        words: vec![text.to_owned()],
    }
}

pub fn usual_maps() -> [Vec<Mapped>; 3] {
    let line = |name: &str, application, text: &str| Mapped {
        key: Key::Named(name.to_owned()),
        application,
        patient: false,
        action: stuff(text),
    };
    let usual = USUAL_KEYS
        .iter()
        .map(|(name, text)| line(name, false, text))
        .chain(
            APPLICATION_KEYS
                .iter()
                .map(|(name, text)| line(name, true, text)),
        )
        .collect();
    [
        Vec::new(),
        usual,
        COPY_KEYS
            .iter()
            .map(|(name, byte)| line(name, false, &bu_mux::text::from_bytes(&[*byte])))
            .collect(),
    ]
}

/// The keys after the command character.
pub fn usual_binds(escape: (u8, u8)) -> BTreeMap<u8, Action> {
    #[rustfmt::skip]
    const KEYS: &[(&str, &str)] = &[
        ("^@", "next"), ("^H", "prev"), ("^A", "other"), ("^B", "break"), ("^C", "screen"), ("^D", "detach"), ("^F", "flow"), ("^G", "vbell"), ("^I", "focus"), ("^K", "kill"), ("^L", "redisplay"), ("^M", "lastmsg"), ("^N", "next"),
        ("^P", "prev"), ("^Q", "xon"), ("^R", "wrap"), ("^S", "xoff"), ("^T", "time"), ("^V", "digraph"), ("^W", "windows"), ("^X", "lockscreen"), ("^Z", "suspend"), ("^[", "copy"), ("^\\", "quit"),
        ("^]", "paste ."), ("\\040", "next"), ("\"", "windowlist -b"), ("'", "select"), ("*", "displays"), (",", "license"), ("-", "select -"), (".", "dumptermcap"), (":", "colon"), ("<", "readbuf"),
        ("=", "removebuf"), (">", "writebuf"), ("?", "help"), ("A", "title"), ("B", "pow_break"), ("C", "clear"), ("D", "pow_detach"), ("F", "fit"), ("H", "log"), ("M", "monitor"), ("N", "number"),
        ("Q", "only"), ("S", "split"), ("W", "width"), ("X", "remove"), ("Z", "reset"), ("[", "copy"), ("]", "paste ."), ("_", "silence"), ("a", "meta"), ("b", "break"), ("c", "screen"),
        ("d", "detach"), ("f", "flow"), ("h", "hardcopy"), ("i", "info"), ("k", "kill"), ("l", "redisplay"), ("m", "lastmsg"), ("n", "next"), ("p", "prev"), ("q", "xon"), ("r", "wrap"), ("s", "xoff"),
        ("t", "time"), ("v", "version"), ("w", "windows"), ("x", "lockscreen"), ("z", "suspend"), ("{", "history"), ("|", "split -v"), ("}", "history"), ("^?", "prev"),
    ];
    let mut out: BTreeMap<u8, Action> = KEYS
        .iter()
        .filter_map(|(key, line)| {
            let mut words = line.split(' ').map(str::to_owned);
            Some((
                parse::one_key(key)?,
                Action {
                    name: crate::table::find(&words.next()?)?.0,
                    words: words.collect(),
                },
            ))
        })
        .collect();
    for digit in b'0'..=b'9' {
        out.insert(
            digit,
            Action {
                name: "select",
                words: vec![char::from(digit).to_string()],
            },
        );
    }
    move_escape(&mut out, (1, b'a'), escape);
    out
}

/// The command character shows the other window, and the one that stands for it types it. What these keys did before is gone.
pub fn move_escape(binds: &mut BTreeMap<u8, Action>, from: (u8, u8), to: (u8, u8)) {
    for key in [from.0, from.1] {
        binds.remove(&key);
    }
    for (key, name) in [(to.0, "other"), (to.1, "meta")] {
        binds.insert(
            key,
            Action {
                name,
                words: Vec::new(),
            },
        );
    }
}

/// What a key of the terminal sends.
pub fn sent(terminal: &Terminal, name: &str) -> Option<Vec<u8>> {
    for part in &terminal.overrides {
        if let Some((key, value)) = part.split_once('=') {
            if key == name {
                return Some(crate::windows::unescaped(value));
            }
        }
        if part.strip_suffix('@') == Some(name) {
            return None;
        }
    }
    let known = NAMES.iter().find(|(known, _)| *known == name)?.1;
    let said = terminal
        .entry
        .as_ref()
        .and_then(|entry: &Entry| entry.text(known))
        .map(<[u8]>::to_vec);
    // A machine without descriptions of terminals has only short ones of our own, and most terminals do as xterm does.
    let usual = || {
        [XTERM_KEYS, USUAL_KEYS]
            .concat()
            .iter()
            .find(|(key, _)| *key == name && !known.is_empty())
            .map(|(_, text)| text.as_bytes().to_vec())
    };
    said.or_else(usual).filter(|text| !text.is_empty())
}

enum Found {
    Nothing,
    Start(bool),
    Is(usize, Action),
}

impl Session {
    /// Look up what the keys of a terminal send, if the tables have changed.
    fn learn_keys(&mut self, id: Id) {
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.keys.version != Some(self.maps_version))
        else {
            return;
        };
        display.keys.known.clear();
        display.keys.starts = vec![false; 256];
        for (table, lines) in self.maps.iter().enumerate() {
            for (at, line) in lines.iter().enumerate() {
                let bytes = match &line.key {
                    Key::Bytes(bytes) => bytes.clone(),
                    // The mouse is no key.
                    Key::Named(name) if name == "Km" => continue,
                    Key::Named(name) => match sent(&display.terminal, name) {
                        Some(bytes) => bytes,
                        None => continue,
                    },
                };
                let Some(&first) = bytes.first() else {
                    continue;
                };
                display.keys.starts[usize::from(first)] = true;
                display.keys.known.push((bytes, table, at));
            }
        }
        display.keys.version = Some(self.maps_version);
    }

    /// The longest line of the tables that what was typed begins with. More could come if it is the start of one.
    fn mapped(&self, id: Id, typed: &[u8], over: bool) -> Found {
        let Some(display) = self
            .displays
            .get(&id)
            .filter(|display| display.keys.starts.get(usize::from(typed[0])) == Some(&true))
        else {
            return Found::Nothing;
        };
        let window = self.window(display.window());
        let copies = matches!(display.region().over.last(), Some(Over::Copy(_)));
        let tables: &[usize] = match display.keys.skip {
            Skip::Nothing if copies => &[COPY, USER, USUAL],
            Skip::Nothing => &[USER, USUAL],
            Skip::User => &[USUAL],
            Skip::All => &[],
        };
        let mut found = Found::Nothing;
        let mut start = None;
        for &table in tables {
            for (bytes, _, at) in display
                .keys
                .known
                .iter()
                .filter(|(bytes, own, _)| *own == table && bytes[0] == typed[0])
            {
                let line = &self.maps[table][*at];
                if line.application {
                    let of_keypad = matches!(&line.key, Key::Named(name) if name.starts_with('f'));
                    if !window.is_some_and(|window| {
                        if of_keypad {
                            window.vt.keypad_mode()
                        } else {
                            window.vt.application_cursor_keys()
                        }
                    }) {
                        continue;
                    }
                }
                if typed.starts_with(bytes) {
                    let longer = match found {
                        Found::Is(length, _) => {
                            bytes.len() > length || bytes.len() == length && line.application
                        }
                        _ => true,
                    };
                    if longer {
                        found = Found::Is(bytes.len(), line.action.clone());
                    }
                } else if bytes.starts_with(typed) && !(over && !line.patient) {
                    start = Some(start.unwrap_or(false) | line.patient);
                }
            }
            if matches!(found, Found::Is(..)) {
                break;
            }
        }
        match start {
            Some(patient) if !over || !matches!(found, Found::Is(..)) => Found::Start(patient),
            _ => found,
        }
    }

    /// The time for more of a sequence is over.
    pub fn keys_expired(&mut self, id: Id, number: u64) {
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.keys.number == number)
        else {
            return;
        };
        let typed = std::mem::take(&mut display.keys.pending);
        self.decode(id, typed, true);
    }

    /// Bytes from the terminal of a display.
    pub fn typed(&mut self, id: Id, bytes: &[u8]) {
        if self.asleep.is_some() {
            self.wake();
        }
        // The first key only brings the windows back.
        let bytes = if self.unblank(id) {
            self.refit(id);
            bytes.get(1..).unwrap_or_default()
        } else {
            bytes
        };
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        display.typed_at = std::time::Instant::now();
        let encoding = display.encoding;
        let bytes = display.reader.read(encoding, bytes).into_owned();
        let waits = display.reader.is_in_sequence();
        let number = if waits { self.counted() } else { 0 };
        if let Some(display) = self.displays.get_mut(&id) {
            display.keys.escape = number;
        }
        if waits {
            self.after(
                Duration::from_millis(self.settings.maptimeout),
                Timer::Escape(id, number),
            );
        }
        self.take_typed(id, &bytes, false);
    }

    /// The time for the rest of an escape sequence is over: it was the key alone.
    pub fn escape_expired(&mut self, id: Id, number: u64) {
        let Some(display) = self
            .displays
            .get_mut(&id)
            .filter(|display| display.keys.escape == number)
        else {
            return;
        };
        let bytes = display.reader.give_up();
        self.take_typed(id, &bytes, true);
    }

    /// Characters are given on whole, unless the window has them in UTF-8 too: its program reads bytes.
    fn whole(&mut self, id: Id, bytes: &[u8]) -> Vec<u8> {
        let Some(display) = self.displays.get_mut(&id) else {
            return Vec::new();
        };
        let mut typed = std::mem::take(&mut display.keys.part);
        typed.extend_from_slice(bytes);
        let has_over = display.over().is_some();
        let window = display
            .window()
            .and_then(|window| self.windows.get(&window));
        if !has_over && window.is_none_or(|window| window.encoding == Encoding::UTF8) {
            return typed;
        }
        display.keys.part = typed.split_off(typed.len() - encoding::unfinished(&typed));
        if has_over {
            typed
        } else {
            encoding::legible(&typed)
        }
    }

    /// What was typed, in UTF-8. With `over`, nothing more of it will come.
    pub fn take_typed(&mut self, id: Id, bytes: &[u8], over: bool) {
        // No key does anything else before the password was right.
        if self
            .displays
            .get(&id)
            .is_some_and(|display| display.pending.is_some())
        {
            return self.type_password(id, bytes);
        }
        let bytes = self.whole(id, bytes);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let mut typed = std::mem::take(&mut display.keys.pending);
        typed.extend_from_slice(&bytes);
        self.pass_message(id);
        self.decode(id, typed, over);
        // Those that waited behind the one that was there come now.
        if self
            .displays
            .get(&id)
            .is_some_and(|display| display.message.is_none())
        {
            if let Some(next) = self
                .displays
                .get_mut(&id)
                .and_then(|display| display.later.pop_front())
            {
                self.tell(id, &next);
            }
        }
        if self.settings.idle.is_some() {
            self.watch_idle(id);
        }
    }

    fn decode(&mut self, id: Id, typed: Vec<u8>, over: bool) {
        self.learn_keys(id);
        let mut rest = &typed[..];
        let mut over = over;
        let mut plain = Vec::new();
        while !rest.is_empty() {
            let Some(display) = self.displays.get(&id).filter(|display| !display.ending) else {
                return;
            };
            let user = &self.users[display.user];
            let class = display.keys.class.clone();
            if class.is_none()
                && rest[0] != user.escape.0
                && rest[0] != 0x1b
                && !display.keys.starts[usize::from(rest[0])]
            {
                plain.push(rest[0]);
                rest = &rest[1..];
                over = false;
                continue;
            }
            if class.is_none() && display.mouse_now != 0 && rest.starts_with(b"\x1b[") {
                match crate::mouse::take(rest) {
                    crate::mouse::Taken::Event(event, length) => {
                        self.feed(id, &std::mem::take(&mut plain));
                        rest = &rest[length..];
                        self.mouse(id, event);
                        continue;
                    }
                    crate::mouse::Taken::Part if !over && rest.len() > 2 => {
                        self.feed(id, &plain);
                        return self.wait_for_more(id, rest, false);
                    }
                    _ => {}
                }
            }
            // The focus goes back with Shift and Tab.
            if class.as_deref() == Some("") {
                if let Some(back) =
                    sent(&display.terminal, "kB").filter(|back| rest.starts_with(back))
                {
                    rest = &rest[back.len()..];
                    if let Some(display) = self.displays.get_mut(&id) {
                        display.keys.class = None;
                    }
                    let context = self.context_of(id);
                    self.run(&context, "focus", &["prev".to_owned()]);
                    continue;
                }
            }
            // A key that sends several bytes, such as an arrow, is no command, and its last ones are not typed.
            if let Some(length) = class.as_ref().and(sequence(rest)) {
                rest = &rest[length..];
                if let Some(display) = self.displays.get_mut(&id) {
                    display.keys.class = None;
                }
                continue;
            }
            let key = rest[0];
            if class.is_none() {
                match self.mapped(id, rest, std::mem::take(&mut over)) {
                    Found::Nothing => {}
                    Found::Start(patient) => {
                        self.feed(id, &plain);
                        return self.wait_for_more(id, rest, patient);
                    }
                    Found::Is(length, action) => {
                        self.feed(id, &std::mem::take(&mut plain));
                        rest = &rest[length..];
                        if let Some(display) = self.displays.get_mut(&id) {
                            display.keys.skip = Skip::Nothing;
                        }
                        let context = self.context_of(id);
                        // A key that stands for a text goes to what is on top.
                        if action.name == "stuff" && action.words.len() == 1 {
                            self.feed(id, &bu_mux::text::to_bytes(&action.words[0]));
                        } else {
                            self.act(&context, &action);
                        }
                        continue;
                    }
                }
            }
            rest = &rest[1..];
            let (first, _) = user.escape;
            let Some(display) = self.displays.get_mut(&id) else {
                return;
            };
            display.keys.skip = Skip::Nothing;
            match class {
                None if key == first => {
                    self.feed(id, &std::mem::take(&mut plain));
                    if let Some(display) = self.displays.get_mut(&id) {
                        display.keys.class = Some(String::new());
                    }
                }
                None => plain.push(key),
                Some(class) => {
                    display.keys.class = None;
                    self.command_key(id, &class, key);
                }
            }
        }
        self.feed(id, &plain);
    }

    fn wait_for_more(&mut self, id: Id, rest: &[u8], patient: bool) {
        let number = self.counted();
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        (display.keys.pending, display.keys.number) = (rest.to_vec(), number);
        if !patient {
            self.after(
                Duration::from_millis(self.settings.maptimeout),
                Timer::Keys(id, number),
            );
        }
    }

    fn command_key(&mut self, id: Id, class: &str, key: u8) {
        let Some(display) = self.displays.get(&id) else {
            return;
        };
        let (first, literal) = self.users[display.user].escape;
        let own = |name: &str, key: Option<&Action>| {
            key.is_none_or(|action| action.name == name && action.words.is_empty())
        };
        let bound = self.binds.get(class).and_then(|keys| keys.get(&key));
        let action = match bound {
            // Users can have other command characters than the one in the table.
            bound if class.is_empty() && key == first && own("other", bound) => Some(Action {
                name: "other",
                words: Vec::new(),
            }),
            bound if class.is_empty() && key == literal && own("meta", bound) => Some(Action {
                name: "meta",
                words: Vec::new(),
            }),
            bound => bound.cloned(),
        };
        if let Some(action) = action {
            self.age_message(id);
            let context = self.context_of(id);
            self.act(&context, &action);
        }
    }

    pub fn act(&mut self, context: &Context, action: &Action) {
        self.run(context, action.name, &action.words);
    }

    /// The next key is looked up only in the usual table, or in none.
    pub fn skip_maps(&mut self, id: Id, all: bool) {
        if let Some(display) = self.displays.get_mut(&id) {
            display.keys.skip = if all { Skip::All } else { Skip::User };
        }
    }

    /// Give what was typed to what is on top: a prompt, a list, copy mode, or the program in the window.
    pub fn feed(&mut self, id: Id, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            self.age_message(id);
            let Some(display) = self.displays.get_mut(&id).filter(|display| !display.ending) else {
                return;
            };
            let window = display.window();
            let Some(over) = display.over() else {
                return self.type_to_window(id, window, rest);
            };
            let key = rest[0];
            match over {
                Over::Prompt(_) => rest = &rest[self.prompt_key(id, rest) - 1..],
                Over::Pages(_) => self.pages_key(id, key),
                Over::Windows(_) => rest = &rest[self.windows_key(id, rest) - 1..],
                Over::Displays(_) => rest = &rest[self.displays_key(id, rest) - 1..],
                Over::Copy(_) => self.copy_key(id, key),
            }
            rest = &rest[1..];
        }
    }

    /// How a list of keys says what a line of a table is.
    pub fn describe_key(key: &Mapped) -> String {
        let name = match &key.key {
            Key::Named(name) => format!(":{name}:"),
            Key::Bytes(bytes) => parse::shown(&bu_mux::text::from_bytes(bytes)),
        };
        format!(
            "{name:<14} {} {} {}",
            match (key.application, key.patient) {
                (true, _) => "[A]",
                (_, true) => "[T]",
                _ => "   ",
            },
            "->",
            describe(&key.action)
        )
    }
}

/// How long the sequence of a key is that the text begins with: ESC `O` and a letter, or ESC `[`, a number, and `~`.
fn sequence(typed: &[u8]) -> Option<usize> {
    match typed {
        [0x1b, b'O', b'A'..=b'z', ..] => Some(3),
        [0x1b, b'[', rest @ ..] => rest
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .filter(|&at| at > 0 && rest[at] == b'~')
            .map(|at| at + 3),
        _ => None,
    }
}

/// A command as the lists show it.
pub fn describe(action: &Action) -> String {
    let words: Vec<String> = action
        .words
        .iter()
        .map(|word| {
            let shown = parse::shown(word);
            if shown.is_empty() || shown.contains(' ') {
                format!("\"{shown}\"")
            } else {
                shown
            }
        })
        .collect();
    [vec![action.name.to_owned()], words].concat().join(" ")
}
