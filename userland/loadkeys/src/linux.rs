//! Load a keymap with the requests of ioctl_console(2).
use crate::{read, Failure, Request, FRONT};
use bu_keyboard::{keyboard, Console, K_UNICODE, K_XLATE};
use bu_keymap::{Keymap, NO_MAP};
use bu_sys::{console, Signal, SignalSet};
use std::{fmt::Write, io, process::ExitCode};

pub const HELP: &str = "Usage: loadkeys [OPTION]... [MAP]...
Load the keymap of each MAP, a file in the form of keymaps(5) or the name of
one in /usr/share/keymaps. With no MAP, or with -, read standard input.

  -a, --ascii           load an 8-bit keymap, whatever the keyboard's mode
  -b, --bkeymap         write a binary keymap for BusyBox, and load nothing
  -c, --clearcompose    clear the compose table first
  -C, --console=DEVICE  use this console
  -d, --default         load the keymap called defkeymap
  -m, --mktable         write the keymap as C source, and load nothing
  -p, --parse           check the keymap, and load nothing
  -q, --quiet           undo an earlier -v
  -s, --clearstrings    clear the function key strings first
  -u, --unicode         load a Unicode keymap, whatever the keyboard's mode
  -v, --verbose         print each change
  -h, --help            show this help
  -V, --version         show the version";

/// The outer error is a console that cannot be reached, already reported.
pub fn run(request: &Request<'_>) -> Result<Result<(), Failure>, ExitCode> {
    // A check needs no console, unless the line names one.
    if request.has("parse") && request.device.is_none() {
        let mode = keyboard(None).and_then(|console| console.mode());
        return Ok(read(request, unicode(request, mode.unwrap_or(K_UNICODE))).map(drop));
    }
    let console = FRONT.console(request.device)?;
    Ok(load(request, &console))
}

/// Whether the keymap is for a keyboard in Unicode mode.
fn unicode(request: &Request<'_>, mode: u8) -> bool {
    match (request.has("unicode"), request.has("ascii")) {
        (true, _) => true,
        (_, true) => false,
        _ => mode == K_UNICODE,
    }
}

fn failed(what: impl std::fmt::Display, error: &io::Error) -> Failure {
    format!("{what}: {}", bu_diag::file_error(error)).into_bytes()
}

fn load(request: &Request<'_>, console: &Console) -> Result<(), Failure> {
    let mode = console
        .mode()
        .map_err(|e| failed("cannot read the keyboard's mode", &e))?;
    let unicode = unicode(request, mode);
    // The kernel takes characters only in Unicode mode, and 8-bit actions in
    // every mode.
    let change = unicode && mode != K_UNICODE;
    if change && mode != K_XLATE && request.device.is_none() {
        // A desktop turns its console's keyboard off. In another mode, what is
        // typed in its windows would reach that console's terminal too.
        return Err(b"this console's keyboard belongs to a desktop or another program, and a Unicode keymap would turn it on for a moment (-C names a console)".to_vec());
    }
    if change {
        bu_sys::eprintln!("loadkeys: the keyboard is not in Unicode mode, which this keymap needs (kbd_mode -u sets it)");
    } else if !unicode && mode == K_UNICODE {
        bu_sys::eprintln!("loadkeys: the keyboard is in Unicode mode, and this keymap is not for it (kbd_mode -a ends it)");
    }
    let keymap = read(request, unicode)?;
    if request.has("parse") {
        return Ok(());
    }
    let mut said = String::new();
    let mut set = || keys(&keymap, console, request.verbose(), &mut said);
    let keys = match change {
        true => in_unicode_mode(console, mode, set),
        false => set(),
    };
    bu_sys::eprint!("{said}");
    let keys = keys?;
    let strings = strings(request, &keymap, console)?;
    let compose = compose(request, &keymap, console, unicode)?;
    if request.verbose() {
        let count = |n: usize, what: &str| match n {
            1 => format!("1 {what}"),
            _ => format!("{n} {what}s"),
        };
        bu_sys::eprintln!("\nChanged {}", count(keys, "key"));
        bu_sys::eprintln!("Changed {}", count(strings, "string"));
        match compose {
            Some(n) => bu_sys::eprintln!("Loaded {}", count(n, "compose definition")),
            None => bu_sys::eprintln!("(No change in compose definitions)"),
        }
    }
    Ok(())
}

/// Do `work` with the keyboard in Unicode mode, and set `mode` again. No signal
/// may end the command in between.
fn in_unicode_mode<T>(
    console: &Console,
    mode: u8,
    work: impl FnOnce() -> Result<T, Failure>,
) -> Result<T, Failure> {
    let cannot = |e: io::Error| failed("cannot set the keyboard's mode", &e);
    let mut all = SignalSet::default();
    (1..32)
        .filter_map(Signal::from_number)
        .for_each(|signal| all.insert(signal));
    let held = all.block().map_err(cannot)?;
    let done = console.set_mode(K_UNICODE).map_err(cannot).and_then(|()| {
        let done = work();
        console.set_mode(mode).map_err(cannot).and(done)
    });
    held.restore().map_err(cannot)?;
    done
}

/// Set the action of each key, and take away the maps that a `keymaps` line
/// leaves out. The number of keys set. What there is to say goes to `said`, as
/// a write can wait or end the command.
fn keys(
    keymap: &Keymap,
    console: &Console,
    verbose: bool,
    said: &mut String,
) -> Result<usize, Failure> {
    let mut changed = 0;
    for (&(map, key), &code) in &keymap.keys {
        match console.bind(map, key, code) {
            Ok(()) => {
                changed += 1;
                if verbose {
                    let _ = writeln!(said, "keycode {key}, table {map} = {code}");
                }
            }
            // One action that this kernel does not have leaves the rest, and
            // the status, as they are with kbd 2.7.1.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                let _ = writeln!(
                    said,
                    "loadkeys: the kernel does not take the action 0x{code:04x} for keycode {key} in map {map}"
                );
            }
            Err(e) => return Err(failed(format!("cannot set keycode {key} in map {map}"), &e)),
        }
    }
    if keymap.listed {
        // The plain map cannot go.
        for map in (1..=255).filter(|map| !keymap.maps.contains(map)) {
            if console.entry(map, 0).is_ok_and(|code| code != NO_MAP) {
                let removed = console.bind(map, 0, NO_MAP);
                removed.map_err(|e| failed(format!("cannot remove map {map}"), &e))?;
            }
        }
    }
    Ok(changed)
}

/// Set the function key strings, and with -s clear the ones without a line.
fn strings(request: &Request<'_>, keymap: &Keymap, console: &Console) -> Result<usize, Failure> {
    let mut changed = 0;
    for function in 0..=255 {
        let text = match keymap.strings.get(&function) {
            Some(text) => &text[..],
            None if request.has("clearstrings") => b"",
            None => continue,
        };
        let set = console.set_string(function, text);
        set.map_err(|e| failed(format!("cannot set function string {function}"), &e))?;
        changed += 1;
    }
    Ok(changed)
}

/// Replace the compose table if the keymap or -c does, and give its size.
fn compose(
    request: &Request<'_>,
    keymap: &Keymap,
    console: &Console,
    unicode: bool,
) -> Result<Option<usize>, Failure> {
    let table = match &keymap.compose {
        Some(table) => &table[..],
        None if request.has("clearcompose") => &[],
        None => return Ok(None),
    };
    let set = match unicode {
        true => console::set_unicode_accents(&console.0, table),
        false => {
            let table: Vec<_> = table.iter().map(|line| line.map(|c| c as u8)).collect();
            console.set_accents(&table)
        }
    };
    set.map_err(|e| failed("cannot load the compose table", &e))?;
    Ok(Some(table.len()))
}
