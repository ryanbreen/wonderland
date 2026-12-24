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
        "ansi" => extra!["clear" => b"\x1b[H\x1b[J"],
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
        "xterm" | "xterm-color" => ("xterm terminal emulator (X Window System)", 8),
        "screen" | "tmux" => ("VT 100/ANSI X3.64 virtual terminal", 8),
        "screen-256color" | "tmux-256color" => {
            ("VT 100/ANSI X3.64 virtual terminal with 256 colors", 256)
        }
        "linux" => ("Linux console", 8),
        "ansi" => ("ansi/pc-term compatible with color", 8),
        "vt100" => ("DEC VT100 (w/advanced video)", 0),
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

pub fn template<'a>(term: &str, code: &str, default: &'a [u8]) -> Option<&'a [u8]> {
    let native = entry(term)?;
    if term == "dumb" || (matches!(code, "setaf" | "setab" | "op") && native.colors == 0) {
        return None;
    }
    Some(match (term, code) {
        ("vt100", "clear") => b"\x1b[H\x1b[J",
        ("vt100" | "ansi", "civis" | "cnorm") => return None,
        ("screen" | "screen-256color", "sgr0") => b"\x1b[m\x0f",
        _ => default,
    })
}
