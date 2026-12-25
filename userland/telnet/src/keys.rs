//! The keys with a meaning, and the special characters of linemode (RFC 1184).
#[cfg(not(target_os = "breenix"))]
use bu_sys::terminal::cc::VREPRINT;
use bu_sys::{
    screen::{DISABLED, VDISCARD},
    terminal::cc,
    Termios,
};

/// Breenix has this key at the place that Linux gives it, but no name for it.
#[cfg(target_os = "breenix")]
const VREPRINT: usize = 12;

pub const UNSUPPORTED: u8 = 0;
pub const VARIABLE: u8 = 2;
pub const DEFAULT: u8 = 3;
pub const LEVEL: u8 = 3;
pub const ACK: u8 = 128;
const FLUSH_IN: u8 = 64;
const FLUSH_OUT: u8 = 32;

/// The numbers of the functions in RFC 1184, section 4.
pub const INTERRUPT: usize = 3;
pub const OUTPUT: usize = 4;
pub const THERE: usize = 5;
pub const QUIT: usize = 7;
pub const END: usize = 8;
pub const SUSPEND: usize = 9;
pub const ERASE: usize = 10;
pub const KILL: usize = 11;
pub const WORD: usize = 12;
pub const REPRINT: usize = 13;
pub const NEXT: usize = 14;
pub const START: usize = 15;
pub const STOP: usize = 16;
pub const FORWARD: usize = 17;
pub const FORWARD2: usize = 18;

pub const FUNCTIONS: [&str; 19] = [
    "0", "SYNCH", "BRK", "IP", "AO", "AYT", "EOR", "ABORT", "EOF", "SUSP", "EC", "EL", "EW", "RP",
    "LNEXT", "XON", "XOFF", "FORW1", "FORW2",
];

/// Break and the end of a record have no key here.
pub fn supported(function: usize) -> bool {
    (1..=18).contains(&function) && !matches!(function, 2 | 6)
}

/// Which key of the terminal has the function.
fn slot(function: usize) -> Option<usize> {
    Some(match function {
        INTERRUPT => cc::VINTR,
        OUTPUT => VDISCARD,
        QUIT => cc::VQUIT,
        END => cc::VEOF,
        SUSPEND => cc::VSUSP,
        ERASE => cc::VERASE,
        KILL => cc::VKILL,
        WORD => cc::VWERASE,
        REPRINT => VREPRINT,
        NEXT => cc::VLNEXT,
        START => cc::VSTART,
        STOP => cc::VSTOP,
        FORWARD => cc::VEOL,
        FORWARD2 => cc::VEOL2,
        _ => return None,
    })
}

/// A key, with 0 for none, and what the server knows of it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Key {
    pub value: u8,
    pub flags: u8,
}

pub struct Keys {
    /// By the number of the function.
    pub functions: [Key; 19],
    /// The key for the question "Are You There". It shows at the start, and has an effect
    /// only when the user or the server sets it.
    pub there: bool,
    /// The two above without what a server changed.
    own: ([Key; 19], bool),
    pub echo: u8,
    pub escape: u8,
    pub rlogin: u8,
}
impl Keys {
    pub fn new(terminal: Option<&Termios>) -> Self {
        let mut keys = Self {
            functions: [Key::default(); 19],
            there: false,
            own: Default::default(),
            echo: 5,
            escape: 29,
            rlogin: 0,
        };
        keys.reset(terminal);
        keys
    }
    /// Take the keys of the terminal.
    pub fn reset(&mut self, terminal: Option<&Termios>) {
        self.functions = [Key::default(); 19];
        for function in 1..19 {
            let value = slot(function).and_then(|at| Some(terminal?.c_cc[at]));
            self.set(function, value.filter(|&v| v != DISABLED).unwrap_or(0));
        }
        self.functions[THERE].value = 20;
        self.there = false;
        self.own = (self.functions, self.there);
    }
    /// Forget the keys of a server.
    pub fn restore(&mut self) {
        (self.functions, self.there) = self.own;
    }
    /// The key of a user. A function without one is not supported.
    pub fn set(&mut self, function: usize, value: u8) {
        let flush = match function {
            INTERRUPT | QUIT => FLUSH_IN | FLUSH_OUT,
            SUSPEND => FLUSH_IN,
            _ => 0,
        };
        let flags = if value == 0 { 0 } else { VARIABLE | flush };
        self.functions[function] = Key { value, flags };
        if function == THERE {
            self.there = value != 0;
            self.own.1 = self.there;
        }
        self.own.0[function] = self.functions[function];
    }
    /// Three bytes for the server.
    pub fn triplet(&self, function: usize) -> [u8; 3] {
        let key = self.functions[function];
        if function == THERE && !self.there {
            return [function as u8, UNSUPPORTED, 0];
        }
        [function as u8, key.flags & !ACK, key.value]
    }
    pub fn is(&self, function: usize, byte: u8) -> bool {
        byte != 0 && self.functions[function].value == byte
    }
    /// Give the terminal the keys. The last two end a line, so that it does not wait for
    /// Enter: those that the user chose, the one that leads to the commands, and the one for
    /// the echo, if ECHO says that it has its meaning.
    pub fn apply(&self, terminal: &mut Termios, echo: bool) {
        let leave = if self.rlogin == 0 {
            self.escape
        } else {
            self.rlogin
        };
        for function in 1..19 {
            if let Some(at) = slot(function) {
                let value = self.functions[function].value;
                // A server cannot take the way to the commands from the user.
                let taken = value == leave && self.own.0[function].value != value;
                terminal.c_cc[at] = if value == 0 || taken { DISABLED } else { value };
            }
        }
        let chosen = [FORWARD, FORWARD2].map(|function| self.functions[function].value);
        let ends = chosen.into_iter().chain([leave]);
        let mut ends = ends
            .chain(echo.then_some(self.echo))
            .filter(|&key| key != 0);
        terminal.c_cc[cc::VEOL] = ends.next().unwrap_or(DISABLED);
        terminal.c_cc[cc::VEOL2] = ends.next().unwrap_or(DISABLED);
    }
}

/// A key as the user writes it: a character, ^ with a letter, or off.
pub fn parse(text: &[u8]) -> u8 {
    match text {
        b"off" | b"" | b"^" => 0,
        b"^?" => 127,
        [b'^', letter, ..] => letter & 31,
        [byte, ..] => *byte,
    }
}

pub fn show(key: u8) -> String {
    match key {
        0 => "off".into(),
        1..=31 => format!("^{}", char::from(key | 64)),
        127 => "^?".into(),
        128.. => format!("\\{key:o}"),
        _ => char::from(key).into(),
    }
}

/// Three bytes of a server, in words.
pub fn describe(triplet: &[u8]) -> String {
    let &[function, flags, value] = triplet else {
        return String::new();
    };
    let name = FUNCTIONS
        .get(usize::from(function))
        .map_or_else(|| function.to_string(), |name| name.to_string());
    let mut text = format!(
        " {name} {}",
        ["NOSUPPORT", "CANTCHANGE", "VARIABLE", "DEFAULT"][usize::from(flags & LEVEL)]
    );
    for (flag, name) in [(ACK, "ACK"), (FLUSH_IN, "FLUSHIN"), (FLUSH_OUT, "FLUSHOUT")] {
        if flags & flag != 0 {
            text += "|";
            text += name;
        }
    }
    text + &format!(" {value};")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_in_words() {
        for (text, key, shown) in [
            ("^]", 29, "^]"),
            ("^x", 24, "^X"),
            ("^?", 127, "^?"),
            ("x", b'x', "x"),
            ("ab", b'a', "a"),
            ("off", 0, "off"),
            ("^@", 0, "off"),
            ("\u{e9}", 0xc3, "\\303"),
        ] {
            assert_eq!(parse(text.as_bytes()), key, "{text}");
            assert_eq!(show(key), shown);
        }
    }

    #[test]
    fn two_keys_end_a_line_before_the_escape_does() {
        let mut keys = Keys::new(None);
        let ends = |keys: &Keys, echo| {
            let mut terminal = Termios::default();
            keys.apply(&mut terminal, echo);
            [terminal.c_cc[cc::VEOL], terminal.c_cc[cc::VEOL2]]
        };
        assert_eq!(ends(&keys, false), [29, DISABLED]);
        assert_eq!(ends(&keys, true), [29, 5]);
        keys.set(FORWARD2, b'y');
        assert_eq!(ends(&keys, true), [b'y', 29]);
    }

    #[test]
    fn a_server_can_not_take_the_escape() {
        let mut keys = Keys::new(None);
        let erase = |keys: &Keys| {
            let mut terminal = Termios::default();
            keys.apply(&mut terminal, true);
            terminal.c_cc[cc::VERASE]
        };
        keys.set(ERASE, 8);
        keys.functions[ERASE].value = 29;
        assert_eq!(erase(&keys), DISABLED);
        keys.functions[ERASE].value = 7;
        assert_eq!(erase(&keys), 7);
        keys.restore();
        assert_eq!(erase(&keys), 8);
    }
}
