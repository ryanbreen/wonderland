//! The terminals' capabilities, from console_codes(4), terminfo(5), and what
//! Breenix's terminal (libvt) takes. Names, defaults and compiled-entry indices from the
//! existing tput and reset descriptions and their Linux captures.
pub struct Entry {
    pub name: &'static str,
    pub colors: u16,
    pub rows: u16,
    /// Strings beyond those that `capability` lists, by terminfo name.
    pub extra: &'static [(&'static str, &'static [u8])],
}
impl Entry {
    /// Whether the terminal only prints lines, and cannot place text.
    pub fn is_dumb(&self) -> bool {
        self.name == DUMB
    }
}
const DUMB: &str = "80-column dumb tty";
/// The tab, return, and blink sequences that every terminal here but a dumb one
/// has in common.
macro_rules! extra {
    ($($name:literal => $text:literal),*) => {
        &[
            ("cr", b"\r"),
            ("hts", b"\x1bH"),
            ("tbc", b"\x1b[3g"),
            ("blink", b"\x1b[5m"),
            $(($name, $text)),*
        ]
    };
}
/// What starts and resets a terminal, and erases its display and scrollback.
fn extra(term: &str) -> &'static [(&'static str, &'static [u8])] {
    match term {
        "dumb" => &[("cr", b"\r")],
        "vt100" => extra!["clear" => b"\x1b[H\x1b[J",
            "rs2" => b"\x1b<\x1b>\x1b[?3;4;5l\x1b[?7;8h\x1b[r"],
        "cygwin" => &[("cr", b"\r"), ("clear", b"\x1b[H\x1b[J")],
        "xterm-color" => &[
            ("cr", b"\r"),
            ("hts", b"\x1bH"),
            ("tbc", b"\x1b[3g"),
            (
                "rs2",
                b"\x1b[m\x1b[?7h\x1b[4l\x1b>\x1b7\x1b[r\x1b[?1;3;4;6l\x1b8",
            ),
            (
                "is2",
                b"\x1b[m\x1b[?7h\x1b[4l\x1b>\x1b7\x1b[r\x1b[?1;3;4;6l\x1b8",
            ),
        ],
        "ansi" | "vt102" | "vt220" | "pcansi" => {
            extra!["clear" => b"\x1b[H\x1b[J"]
        }
        "rxvt" | "rxvt-unicode" => extra![],
        "linux" => extra!["clear" => b"\x1b[H\x1b[J", "E3" => b"\x1b[3J",
            "rs1" => b"\x1bc\x1b]R"],
        "screen" | "screen-256color" => extra!["clear" => b"\x1b[H\x1b[J",
            "is2" => b"\x1b)0", "rs2" => b"\x1bc\x1b[?1000l\x1b[?25h"],
        "tmux" | "tmux-256color" => extra!["clear" => b"\x1b[H\x1b[J", "E3" => b"\x1b[3J",
            "is2" => b"\x1b)0", "rs2" => b"\x1bc\x1b[?1000l\x1b[?25h"],
        "bterm" | "breenix" => extra!["E3" => b"\x1b[3J", "rs1" => b"\x1bc",
            "is2" => b"\x1b(B\x1b[m\x1b[?25h"],
        "xterm-256color" => extra!["E3" => b"\x1b[3J", "mgc" => b"\x1b[?69l",
            "rs1" => b"\x1bc\x1b]104\x07", "rs2" => b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>",
            "is2" => b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>"],
        _ => extra!["E3" => b"\x1b[3J", "mgc" => b"\x1b[?69l", "rs1" => b"\x1bc",
            "rs2" => b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>",
            "is2" => b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>"],
    }
}
pub fn entry(term: &str) -> Option<Entry> {
    let (name, colors) = match term {
        "bterm" => ("Breenix graphical terminal", 256),
        "breenix" => ("Breenix console", 256),
        "xterm-256color" => ("xterm with 256 colors", 256),
        "xterm-color" => ("generic color xterm", 8),
        "xterm" => ("xterm terminal emulator (X Window System)", 8),
        "tmux" => ("tmux terminal multiplexer", 8),
        "tmux-256color" => ("tmux with 256 colors", 256),
        "screen-256color" => ("GNU Screen with 256 colors", 256),
        "screen" => ("VT 100/ANSI X3.64 virtual terminal", 8),
        "linux" => ("Linux console", 8),
        "ansi" => ("ansi/pc-term compatible with color", 8),
        "vt100" => ("DEC VT100 (w/advanced video)", 0),
        "vt102" => ("DEC VT102", 0),
        "vt220" => ("DEC VT220", 0),
        "rxvt" => ("rxvt terminal emulator (X Window System)", 8),
        "rxvt-unicode" => ("rxvt-unicode terminal (X Window System)", 88),
        "cygwin" => ("ANSI emulation for Cygwin", 8),
        "pcansi" => ("ibm-pc terminal programs claiming to be ANSI", 8),
        "dumb" => (DUMB, 0),
        name if name.starts_with("xterm-") => ("xterm terminal emulator (X Window System)", 8),
        _ => return None,
    };
    Some(Entry {
        name,
        colors,
        rows: 24,
        extra: extra(term),
    })
}

/// Return the terminfo string index, parameter count and built-in template.
/// A compiled entry, when supplied by tput, uses only the first two fields.
pub fn capability(code: &str, clear: &'static [u8]) -> Option<(usize, usize, &'static [u8])> {
    let cap: (usize, usize, &[u8]) = match code {
        "clear" => (5, 0, clear),
        "bel" => (1, 0, b"\x07"),
        "cuf1" => (17, 0, b"\x1b[C"),
        "cuu1" => (19, 0, b"\x1b[A"),
        "dl1" => (22, 0, b"\x1b[M"),
        "smcup" => (28, 0, super::ENTER),
        "dim" => (30, 0, b"\x1b[2m"),
        "smso" => (35, 0, b"\x1b[7m"),
        "rmcup" => (40, 0, b"\x1b[?1049l\x1b[23;0;0t"),
        "rmso" => (43, 0, b"\x1b[27m"),
        "il1" => (53, 0, b"\x1b[L"),
        "cud" => (107, 1, b"\x1b[%p1%dB"),
        "cub" => (111, 1, b"\x1b[%p1%dD"),
        "cuf" => (112, 1, b"\x1b[%p1%dC"),
        "cuu" => (114, 1, b"\x1b[%p1%dA"),
        "rc" => (126, 0, b"\x1b8"),
        "sc" => (128, 0, b"\x1b7"),
        "el1" => (269, 0, b"\x1b[1K"),
        "op" => (297, 0, b"\x1b[39;49m"),
        "sitm" => (311, 0, b"\x1b[3m"),
        "bold" => (27, 0, b"\x1b[1m"),
        "sgr0" => (39, 0, super::RESET),
        "smul" => (36, 0, b"\x1b[4m"),
        "rmul" => (44, 0, b"\x1b[24m"),
        "rev" => (34, 0, b"\x1b[7m"),
        "el" => (6, 0, b"\x1b[K"),
        "ed" => (7, 0, b"\x1b[J"),
        "home" => (12, 0, b"\x1b[H"),
        "civis" => (13, 0, b"\x1b[?25l"),
        "cnorm" => (16, 0, b"\x1b[?12l\x1b[?25h"),
        "cup" => (10, 2, b"\x1b[%i%p1%d;%p2%dH"),
        "setaf" => (
            359,
            1,
            b"\x1b[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m",
        ),
        "setab" => (
            360,
            1,
            b"\x1b[%?%p1%{8}%<%t4%p1%d%e%p1%{16}%<%t10%p1%{8}%-%d%e48;5;%p1%d%;m",
        ),

        "csr" => (3, 2, b"\x1b[%i%p1%d;%p2%dr"),
        _ => return None,
    };
    Some(cap)
}

/// What `term` has for a capability of that list, whose text is xterm's.
pub fn template<'a>(term: &str, code: &str, default: &'a [u8]) -> Option<&'a [u8]> {
    let native = entry(term)?;
    if term == "dumb" || (matches!(code, "setaf" | "setab" | "op") && native.colors == 0) {
        return None;
    }
    let screen = matches!(term, "screen" | "screen-256color");
    let multiplexer = screen || matches!(term, "tmux" | "tmux-256color");
    Some(match (term, code) {
        ("vt100", "clear") => b"\x1b[H\x1b[J",
        // Terminals older than faint and slanted letters.
        (
            "vt100" | "vt102" | "vt220" | "ansi" | "pcansi" | "cygwin" | "rxvt" | "xterm-color",
            "dim" | "sitm",
        )
        | ("rxvt-unicode", "dim")
        | ("linux", "sitm") => return None,
        (_, "sitm") if screen => return None,
        // Those that end one kind of emphasis by ending all of them.
        ("vt100" | "vt102" | "ansi" | "pcansi" | "xterm-color", "rmul" | "rmso") => b"\x1b[m",
        ("vt100" | "vt102" | "linux" | "rxvt", "sgr0") => b"\x1b[m\x0f",
        (_, "sgr0") if multiplexer => b"\x1b[m\x0f",
        ("vt220" | "rxvt-unicode", "sgr0") => b"\x1b[m\x1b(B",
        ("ansi" | "pcansi" | "cygwin", "sgr0") => b"\x1b[0;10m",
        ("xterm-color", "sgr0") => b"\x1b[m",
        (_, "smso") if screen => b"\x1b[3m",
        (_, "rmso") if screen => b"\x1b[23m",
        (_, "cuu1") if multiplexer => b"\x1bM",
        ("vt100" | "vt102" | "ansi" | "pcansi" | "cygwin" | "xterm-color", "civis" | "cnorm") => {
            return None
        }
        ("linux", "civis") => b"\x1b[?25l\x1b[?1c",
        ("linux", "cnorm") => b"\x1b[?25h\x1b[?0c",
        ("vt220" | "rxvt", "cnorm") => b"\x1b[?25h",
        (_, "cnorm") if multiplexer => b"\x1b[34h\x1b[?25h",
        ("vt100" | "vt102" | "vt220" | "ansi" | "pcansi" | "linux", "smcup" | "rmcup") => {
            return None
        }
        ("cygwin" | "rxvt" | "xterm-color", "smcup") => b"\x1b7\x1b[?47h",
        ("cygwin" | "rxvt" | "xterm-color", "rmcup") => b"\x1b[2J\x1b[?47l\x1b8",
        ("rxvt-unicode", "smcup") => b"\x1b[?1049h",
        ("rxvt-unicode", "rmcup") => b"\x1b[r\x1b[?1049l",
        (_, "smcup") if multiplexer => b"\x1b[?1049h",
        (_, "rmcup") if multiplexer => b"\x1b[?1049l",
        ("pcansi", "cud" | "cub" | "cuf" | "cuu" | "rc" | "sc" | "el1" | "csr")
        | ("ansi", "rc" | "sc" | "csr")
        | ("vt100", "dl1" | "il1")
        | ("cygwin", "csr")
        | ("xterm-color", "el1") => return None,
        ("pcansi", "op") => b"\x1b[37;40m",
        ("xterm-color", "op") => b"\x1b[m",
        _ => default,
    })
}
