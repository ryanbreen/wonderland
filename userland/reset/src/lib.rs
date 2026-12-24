//! reset(1) and tset(1), which are one program under two names, and the
//! terminal settings that `tput init` and `tput reset` share with them.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_sys::{
    set_terminal_attributes,
    terminal::{cc, set_window_size, window_size, Termios, TCSADRAIN},
    terminal_attributes,
};
use bu_terminfo::Entry;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::ExitCode,
};
use stty::modes::{apply, CHARS, DISABLED};

const OPTIONS: &[Spec] = &[
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("query", Some('q'), Arg::Flag),
    Spec::new("quiet", Some('Q'), Arg::Flag),
    Spec::new("modes", Some('c'), Arg::Flag),
    Spec::new("window", Some('w'), Arg::Flag),
    Spec::new("no-init", Some('I'), Arg::Flag),
    Spec::new("report", Some('r'), Arg::Flag),
    Spec::new("shell", Some('s'), Arg::Flag),
    Spec::new("erase", Some('e'), Arg::Required),
    Spec::new("interrupt", Some('i'), Arg::Required),
    Spec::new("kill", Some('k'), Arg::Required),
    Spec::new("map", Some('m'), Arg::Required),
];

fn help(name: &str) -> String {
    let (after, modes) = match name {
        "reset" => (
            " after a program left it unusable",
            "\n            (either restores the modes)",
        ),
        _ => ("", ""),
    };
    format!(
        "Usage: {name} [OPTIONS] [TERM]
Set up the terminal{after}.
  -q, -     Only print the selected terminal type
  -I        Leave the terminal display alone
  -Q        Do not report the control keys
  -c, -w    Set only the modes and keys, or only the window size{modes}
  -e KEY    Set erase, -i KEY sets interrupt, -k KEY sets line kill
  -m MAP    Map [TYPE:]TERM, or [TYPE:]?TERM to ask (no line speeds)
  -r        Report the type on standard error
  -s        Print a shell command that sets TERM
  -V, --version  Print the release
  --help    Print usage
"
    )
}

/// The modes that reset(1) restores, as stty(1) names them. A system that
/// lacks one leaves it out.
const RESET: &str = "cread cs8 -parenb -parodd -cstopb -clocal
    -ignbrk brkint ignpar -parmrk -inpck -istrip -inlcr -igncr icrnl -iuclc ixon -ixany -ixoff
    imaxbel opost -olcuc onlcr -ocrnl -onocr -onlret nl0 cr0 tab0 bs0 vt0 ff0
    isig icanon echo echoe echok -echonl -noflsh -xcase -tostop -echoprt echoctl echoke";
/// The modes that both programs set.
const MODES: &str = "icrnl onlcr echo echoe echok";

fn set_modes(attrs: &mut Termios, words: &str) {
    for word in words.split_ascii_whitespace() {
        apply(attrs, word);
    }
}
fn unset(key: u8) -> bool {
    key == DISABLED || key == 0
}
/// Restore the modes, and each key that has no value.
fn sane(attrs: &mut Termios) {
    for &(name, slot, default) in CHARS {
        if !matches!(name, "min" | "time") && unset(attrs.c_cc[slot]) {
            attrs.c_cc[slot] = default;
        }
    }
    set_modes(attrs, RESET);
}

/// The keys that tset can set and report, with their defaults.
const KEYS: [(&str, &str, usize, u8); 3] = [
    ("erase", "Erase", cc::VERASE, 0x7f),
    ("kill", "Kill", cc::VKILL, 0x15),
    ("interrupt", "Interrupt", cc::VINTR, 0x03),
];

fn attribute_error(error: &io::Error) -> (u8, String) {
    match error.raw_os_error() {
        Some(bu_sys::errno::ENXIO) => (
            10,
            "terminal attributes: No such device or address\n".into(),
        ),
        _ => {
            let reason = bu_diag::file_error(error);
            (1, format!("terminal attributes: {reason}"))
        }
    }
}

/// The first of standard error, output, and input that is a terminal, or the
/// controlling terminal, with its settings.
fn terminal() -> Result<(File, Termios), (u8, String)> {
    let streams = [
        io::stderr().as_fd().try_clone_to_owned(),
        io::stdout().as_fd().try_clone_to_owned(),
        io::stdin().as_fd().try_clone_to_owned(),
    ];
    for stream in streams.into_iter().flatten() {
        if let Ok(attrs) = terminal_attributes(stream.as_fd()) {
            return Ok((stream.into(), attrs));
        }
    }
    let tty = File::options().read(true).write(true).open("/dev/tty");
    let tty = tty.map_err(|e| attribute_error(&e))?;
    let attrs = terminal_attributes(tty.as_fd()).map_err(|e| attribute_error(&e))?;
    Ok((tty, attrs))
}

fn change(tty: &File, old: &Termios, attrs: &Termios) -> Result<(), (u8, String)> {
    if (old.c_iflag, old.c_oflag, old.c_cflag, old.c_lflag, old.c_cc)
        == (attrs.c_iflag, attrs.c_oflag, attrs.c_cflag, attrs.c_lflag, attrs.c_cc)
    {
        return Ok(());
    }
    set_terminal_attributes(tty.as_fd(), TCSADRAIN, attrs).map_err(|e| attribute_error(&e))
}

/// What `tput init`, and with `reset` what `tput reset`, does to the settings.
pub fn initialize(reset: bool) -> Result<(), (u8, String)> {
    let (tty, old) = terminal()?;
    let mut attrs = old;
    if reset {
        sane(&mut attrs);
    }
    for (_, _, slot, default) in KEYS {
        if unset(attrs.c_cc[slot]) {
            attrs.c_cc[slot] = default
        }
    }
    set_modes(&mut attrs, MODES);
    change(&tty, &old, &attrs)
}

/// The columns and rows of the first standard stream that is a terminal.
pub fn dimensions() -> Option<(u16, u16)> {
    [
        io::stdout().as_fd(),
        io::stderr().as_fd(),
        io::stdin().as_fd(),
    ]
    .into_iter()
    .find_map(|fd| window_size(fd).ok().map(|ws| (ws.ws_col, ws.ws_row)))
}

/// A key as `a`, `^X`, or `^?`. An empty one stands for the backspace key, and
/// only the first character of a longer one counts.
fn key(s: &[u8]) -> u8 {
    match s {
        [] => 8,
        [b'^', b'?', ..] => 127,
        [b'^', c, ..] => c & 31,
        [c, ..] => *c,
    }
}
fn show_key(key: u8, backspace: Option<&[u8]>) -> Vec<u8> {
    match key {
        127 => b"delete".to_vec(),
        _ if backspace == Some(&[key]) => b"backspace".to_vec(),
        0..32 => {
            let letter = char::from(key + 64);
            format!("control-{letter} (^{letter})").into_bytes()
        }
        _ => vec![key],
    }
}

/// The old commands let -e, -i, and -k stand without a key.
fn with_keys(args: Vec<OsString>) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        let default = match arg.as_bytes() {
            [b'-', first, .., last] if *first != b'-' && b"eik".contains(last) => Some(*last),
            [b'-', last] if b"eik".contains(last) => Some(*last),
            _ => None,
        };
        // `-m` and the keys themselves take the rest of their word.
        let takes = |bytes: &[u8]| bytes[1..bytes.len() - 1].iter().any(|c| b"eikm".contains(c));
        let default = default.filter(|_| !takes(arg.as_bytes()));
        let end = arg == "--";
        out.push(arg);
        if end {
            out.extend(args);
            break;
        }
        let Some(last) = default else { continue };
        match args.next_if(|next| !next.as_bytes().starts_with(b"-")) {
            Some(value) => out.push(value),
            None => out.push(
                match last {
                    b'e' => "^H",
                    b'i' => "^C",
                    _ => "^U",
                }
                .into(),
            ),
        }
    }
    out
}

/// Ask for a type, and offer the one in brackets.
fn ask(offered: Option<&OsStr>) -> io::Result<Option<OsString>> {
    let mut err = io::stderr().lock();
    err.write_all(b"Terminal type? ")?;
    if let Some(offered) = offered {
        err.write_all(&[b"[", offered.as_bytes(), b"] "].concat())?;
    }
    let mut line = Vec::new();
    let count = bu_sys::stdin().and_then(|input| {
        let mut input = io::BufReader::with_capacity(1, input);
        input.read_until(b'\n', &mut line)
    });
    let name = line.trim_ascii();
    Ok(match (count, offered) {
        (Ok(1..), _) if !name.is_empty() => Some(OsStr::from_bytes(name).to_owned()),
        (_, Some(offered)) => Some(offered.to_owned()),
        _ => {
            err.write_all(b"\n")?;
            None
        }
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run("reset", env!("CARGO_PKG_VERSION"), argv)
}

/// Run as `name`, which is `reset` or `tset`.
pub fn run(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics(name);
    let reset = name == "reset";
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args = with_keys(argv.skip(1).collect());
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let has = |name| parsed.options.iter().any(|o| o.name == name);
    if has("help") {
        return diag.report_help(&help(name), 0);
    }
    if has("version") {
        return diag.report_version(version, 0);
    }
    let mut query = has("query");
    let mut explicit = None;
    for operand in &parsed.operands {
        if *operand == "-" {
            query = true
        } else if explicit.replace(*operand).is_some() {
            return diag.usage("too many terminal names", 1);
        }
    }
    let (tty, old) = match terminal() {
        Ok(terminal) => terminal,
        Err((status, reason)) => return diag.error(reason, status),
    };
    let unknown = if cfg!(target_os = "breenix") {
        "breenix"
    } else {
        "unknown"
    };
    let from = env::var_os("TERM").unwrap_or_else(|| unknown.into());
    let mut term = match explicit {
        Some(term) => term.to_owned(),
        None => {
            let mut chosen = None;
            for map in parsed.options.iter().filter(|o| o.name == "map") {
                let map = map.value.unwrap_or_default().as_bytes();
                let colon = map.iter().position(|&c| c == b':');
                let (kind, to) = colon.map_or((&b""[..], map), |at| (&map[..at], &map[at + 1..]));
                if kind.iter().any(|c| b"<>=!@".contains(c)) {
                    let _ = io::stderr().lock().write_all(
                        &[name.as_bytes(), b": line speeds are not supported: ", map, b"\n"]
                            .concat(),
                    );
                    return 1.into();
                }
                if chosen.is_none() && (kind.is_empty() || kind == from.as_bytes()) {
                    chosen = Some(OsStr::from_bytes(to));
                }
            }
            let asked = chosen.and_then(|to| to.as_bytes().strip_prefix(b"?"));
            match (asked, chosen) {
                (Some(offered), _) => match ask(Some(OsStr::from_bytes(offered))) {
                    Ok(Some(term)) => term,
                    _ => return 1.into(),
                },
                (None, Some(to)) => to.to_owned(),
                (None, None) => from,
            }
        }
    };
    let entry = loop {
        match Entry::load(&term) {
            Ok(entry) => break entry,
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return diag.error(bu_diag::file_error(&e), 1)
            }
            Err(_) => (),
        }
        let text = [name.as_bytes(), b": unknown terminal type ", term.as_bytes(), b"\n"];
        let _ = io::stderr().lock().write_all(&text.concat());
        match ask(None) {
            Ok(Some(name)) => term = name,
            _ => return 1.into(),
        }
    };
    if query {
        let line = [term.as_bytes(), b"\n"].concat();
        return diag.finish(bu_diag::stdout(|out| out.write_all(&line)), 0);
    }

    let (modes, window) = (
        has("modes") || !has("window"),
        has("window") || !has("modes"),
    );
    let mut attrs = old;
    if reset {
        sane(&mut attrs);
    }
    if window {
        let mut size = window_size(tty.as_fd()).unwrap_or_default();
        if size.ws_col == 0 || size.ws_row == 0 {
            let number = |key| entry.number(key).and_then(|n| u16::try_from(n).ok());
            if size.ws_row == 0 {
                size.ws_row = number("lines").unwrap_or(24);
            }
            if size.ws_col == 0 {
                size.ws_col = number("cols").unwrap_or(80);
            }
            if let Err(e) = set_window_size(tty.as_fd(), &size) {
                return diag.error(attribute_error(&e).1, 1);
            }
        }
    }
    if modes {
        for (option, _, slot, default) in KEYS {
            let given = parsed.options.iter().rev().find(|o| o.name == option);
            if let Some(value) = given.and_then(|o| o.value) {
                attrs.c_cc[slot] = key(value.as_bytes());
            } else if unset(attrs.c_cc[slot]) {
                attrs.c_cc[slot] = default;
            }
        }
        set_modes(&mut attrs, MODES);
    }
    if let Err((status, reason)) = change(&tty, &old, &attrs) {
        return diag.error(reason, status);
    }
    let mut text = Vec::new();
    if modes && !has("no-init") {
        text = entry.initialization(reset);
        if !text.is_empty() {
            text.push(b'\r');
        }
    }
    if has("report") {
        text.extend([b"Terminal type is ", term.as_bytes(), b".\n"].concat());
    }
    if !has("quiet") {
        let backspace = entry.text("kbs");
        for (_, shown, slot, default) in KEYS {
            let (was, now) = (old.c_cc[slot], attrs.c_cc[slot]);
            if was == now && now == default {
                continue;
            }
            text.extend(shown.bytes());
            if now == DISABLED {
                text.extend(b" is undef.\n");
                continue;
            }
            text.extend(if was == now { &b" is "[..] } else { b" set to " });
            text.extend(show_key(now, backspace));
            text.extend(b".\n");
        }
    }
    // The strings go to the terminal even while a shell evaluates the output.
    if let Err(e) = bu_sys::stderr().and_then(|mut err| err.write_all(&text)) {
        return diag.error(e, 1);
    }
    let result = bu_diag::stdout(|out| {
        if !has("shell") {
            return Ok(());
        }
        let shell = env::var_os("SHELL").unwrap_or_default();
        if shell.as_bytes().ends_with(b"csh") {
            out.write_all(b"set noglob;\nsetenv TERM ")?;
            out.write_all(term.as_bytes())?;
            out.write_all(b";\nunset noglob;\n")
        } else {
            out.write_all(b"TERM=")?;
            out.write_all(term.as_bytes())?;
            out.write_all(b";\n")
        }
    });
    diag.finish(result, 0)
}

#[test]
fn keys_and_their_defaults() {
    let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    for (given, expected) in [
        (&["-e"][..], &["-e", "^H"][..]),
        (&["-Qe", "-i", "^X"], &["-Qe", "^H", "-i", "^X"]),
        (&["-ea", "-k", "vt100"], &["-ea", "-k", "vt100"]),
        (&["-me", "x"], &["-me", "x"]),
        (&["--", "-e"], &["--", "-e"]),
    ] {
        assert_eq!(with_keys(args(given)), args(expected));
    }
    assert_eq!([&b"^?"[..], b"^a", b"^", b"abc", b""].map(key), [127, 1, b'^', b'a', 8]);
}
