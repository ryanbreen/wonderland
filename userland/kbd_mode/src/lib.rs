//! kbd_mode(1). The mode values are ioctl_kd(2)'s, and Breenix's console takes them.
#![forbid(unsafe_code)]
use bu_keyboard::*;
use std::{
    ffi::OsStr,
    io::{self, Write},
    process::ExitCode,
};

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    command(
        "kbd_mode",
        env!("CARGO_PKG_VERSION"),
        argv,
        "Usage: kbd_mode [-C DEVICE] [-f] [-a|-u|-k|-s|-d]
Report the current keyboard mode, or choose single-byte (-a), UTF-8 (-u),
keycodes (-k), scan bytes (-s), or disabled (-d). Use -f for raw or disabled input.",
        &[
            ("ascii", b'a'),
            ("unicode", b'u'),
            ("keycode", b'k'),
            ("scancode", b's'),
            ("disable", b'd'),
            ("force", b'f'),
        ],
        run,
    )
}

/// The console to act on. Reading the mode and choosing a text mode search
/// for one, as the other keyboard commands do. Raw or disabled input leaves
/// a console unusable, so that takes standard input or the -C device alone.
fn keyboard<T>(
    console: Option<&OsStr>,
    text: bool,
    stdin: impl FnOnce() -> io::Result<T>,
    search: impl FnOnce(Option<&OsStr>) -> io::Result<T>,
) -> io::Result<T> {
    if text || console.is_some() {
        search(console)
    } else {
        stdin()
    }
}

fn run(args: Args) -> io::Result<()> {
    // The words are the original's, except for the last: it calls a disabled
    // keyboard's mode unknown.
    let modes = [
        (b's', K_RAW, "in raw (scancode) mode"),
        (b'a', K_XLATE, "in xlate (8-bit) mode"),
        (b'k', K_MEDIUMRAW, "in mediumraw (keycode) mode"),
        (b'u', K_UNICODE, "in Unicode (UTF-8) mode"),
        (b'd', K_OFF, "disabled"),
    ];
    let target = args
        .single(b"sakud")?
        .and_then(|flag| modes.iter().find(|m| m.0 == flag))
        .map(|m| m.1);
    let text = target.is_none_or(|t| matches!(t, K_XLATE | K_UNICODE));
    let device = keyboard(
        args.console.as_deref(),
        text,
        keyboard_stdin,
        bu_keyboard::keyboard,
    )?;
    let current = device.mode()?;
    let Some(target) = target else {
        let state = modes
            .iter()
            .find(|m| m.1 == current)
            .map_or("in an unknown mode", |m| m.2);
        return writeln!(bu_sys::stdout(), "The keyboard is {state}");
    };
    if target == current {
        return Ok(());
    }
    if !args.has(b'f') && !text {
        return Err(error("use -f to leave text input"));
    }
    device.set_mode(target)
}

#[test]
fn redirected_stdin_makes_no_other_terminal_raw() {
    // `kbd_mode -f -s </dev/null` must fail, not change the keyboard of
    // the controlling terminal or of the foreground console.
    let search = |path: Option<&OsStr>| Ok(path.map(OsStr::to_owned));
    let none = keyboard(None, false, || Err(error("not a keyboard")), search);
    assert_eq!(none.unwrap_err().to_string(), "not a keyboard");
    let named = OsStr::new("/dev/tty3");
    for text in [true, false] {
        let found = keyboard(Some(named), text, || Err(error("unused")), search);
        assert_eq!(found.unwrap().unwrap(), named);
    }
    // A query, -a, and -u look for the console.
    let found = keyboard(None, true, || Err(error("unused")), search);
    assert_eq!(found.unwrap(), None);
}
