//! Read the tables with the requests of ioctl_console(2).
use bu_keyboard::{
    front::{last, Front, CONSOLE, HELP, VERSION},
    Console, K_UNICODE,
};
use bu_keymap::{
    symbols::{symbols, Encoding, HOLE},
    text::{Maps, Shape, Writer},
    KEYS, MODIFIERS, NO_MAP,
};
use bu_opt::{Arg, Spec};
use bu_sys::console;
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const FRONT: Front = Front {
    name: "dumpkeys",
    version: env!("CARGO_PKG_VERSION"),
    help: "Usage: dumpkeys [OPTION]...
Write the console's keymap, function key strings, and compose table in the
form of keymaps(5), which loadkeys reads.

  -1, --separate-lines  write one line for each key in each map
  -c, --charset=NAME    name characters 128 to 255 by this character set
  -C, --console=DEVICE  use this console
  -d, --compose-only    write only the compose table
  -f, --full-table      write one line for each key, with a column for each map
  -i, --short-info      write what the kernel's keyboard driver holds
  -k, --keys-only       write only the keymap
  -l, -s, --long-info   write that, and each symbol with its number
  -n, --numeric         write numbers in place of symbols
  -S, --shape=N         write the short lines (2), the full table (4), or
                        separate lines (8)
  -t, --funcs-only      write only the function key strings
  -v, --verbose         accepted, and changes nothing
  -h, --help            show this help
  -V, --version         show the version",
};
const OPTIONS: &[Spec] = &[
    Spec::new("separate-lines", Some('1'), Arg::Flag),
    Spec::new("charset", Some('c'), Arg::Required),
    Spec::new("compose-only", Some('d'), Arg::Flag),
    Spec::new("full-table", Some('f'), Arg::Flag),
    Spec::new("short-info", Some('i'), Arg::Flag),
    Spec::new("keys-only", Some('k'), Arg::Flag),
    Spec::new("long-info", Some('l'), Arg::Flag),
    Spec::short_only("long-info", 's'),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("shape", Some('S'), Arg::Required),
    Spec::new("funcs-only", Some('t'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    CONSOLE,
    HELP,
    VERSION,
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match FRONT.options(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    if !parsed.operands.is_empty() {
        return FRONT.usage();
    }
    let has = |name: &str| parsed.options.iter().any(|o| o.name == name);
    let mut encoding = Encoding::default();
    let charset = last(&parsed, "charset");
    if let Some(name) = charset {
        if !encoding.set_charset(name.as_encoded_bytes()) {
            FRONT.error(format!("unknown character set '{}'", name.display()), 0);
            return FRONT.usage();
        }
    }
    // Two of these leave nothing, as each one leaves out what the others ask for.
    let only: Vec<_> = ["keys-only", "funcs-only", "compose-only"]
        .into_iter()
        .filter(|name| has(name))
        .collect();
    let wants = |name: &str| only.iter().all(|o| *o == name);
    let shape = parsed.options.iter().rev().find_map(|o| match o.name {
        "full-table" => Some(Shape::Columns),
        "separate-lines" => Some(Shape::Lines),
        "shape" => Some(match o.value.and_then(|v| v.to_str()) {
            Some("4") => Shape::Columns,
            Some("8") => Shape::Lines,
            _ => Shape::Short,
        }),
        _ => None,
    });
    let console = match FRONT.console(last(&parsed, "console")) {
        Ok(console) => console,
        Err(status) => return status,
    };
    let result = bu_diag::stdout(|out| {
        encoding.unicode = console.mode()? == K_UNICODE;
        if has("short-info") || has("long-info") {
            info(out, &console)?;
            return if has("long-info") {
                long_info(out)
            } else {
                Ok(())
            };
        }
        let writer = Writer {
            encoding,
            numeric: has("numeric"),
            shape: shape.unwrap_or_default(),
        };
        if let Some(name) = charset {
            writeln!(out, "charset \"{}\"", name.display())?;
        }
        if wants("keys-only") {
            writer.keys(out, &maps(&console)?)?;
        }
        if wants("funcs-only") {
            let strings = (0..=255).map(|function| Ok((function, console.string(function)?)));
            writer.strings(out, &strings.collect::<io::Result<_>>()?)?;
        }
        if wants("compose-only") {
            writer.compose(out, &compose(&console, encoding.unicode)?)?;
        }
        Ok(())
    });
    FRONT.printed(result)
}

fn maps(console: &Console) -> io::Result<Maps> {
    let mut maps = Maps::new();
    for map in 0..=255 {
        if console.entry(map, 0)? == NO_MAP {
            continue;
        }
        let mut keys = [HOLE; KEYS];
        for (key, code) in (0..=255).zip(&mut keys).skip(1) {
            *code = console.entry(map, key)?;
        }
        maps.insert(map, keys);
    }
    Ok(maps)
}

fn compose(console: &Console, unicode: bool) -> io::Result<Vec<[u32; 3]>> {
    if unicode {
        return console::unicode_accents(&console.0);
    }
    let table = console.accents()?;
    Ok(table.into_iter().map(|line| line.map(u32::from)).collect())
}

/// What the driver takes: -i.
fn info(out: &mut impl Write, console: &Console) -> io::Result<()> {
    let present = (0..=255).filter(|map| console.entry(*map, 0).is_ok_and(|c| c != NO_MAP));
    // The driver makes room for each map that a loaded keymap adds.
    let allocated = (0..=255).filter(|map| console.entry(*map, 0).is_ok_and(|c| c == ALLOCATED));
    writeln!(out, "keycode range supported by kernel:           1 - 255")?;
    writeln!(out, "max number of actions bindable to a key:         256")?;
    writeln!(
        out,
        "number of keymaps in actual use:                 {}",
        present.count()
    )?;
    writeln!(out, "of which {} dynamically allocated", allocated.count())?;
    writeln!(out, "ranges of action codes supported by kernel:")?;
    for (first, last) in actions(console)? {
        writeln!(out, "\t0x{first:04x} - 0x{last:04x}")?;
    }
    writeln!(out, "number of function keys supported by kernel: 256")?;
    writeln!(
        out,
        "max nr of compose definitions: {}",
        console::ACCENTS_MAX
    )?;
    let compose = compose(console, console.mode()? == K_UNICODE)?;
    writeln!(
        out,
        "nr of compose definitions in actual use: {}",
        compose.len()
    )
}

/// The first entry of a map that the driver allocated.
const ALLOCATED: u16 = 0x027e;

/// The first and last number of each type of action that the driver takes. It
/// checks what is written to the plain map's entry 0, which is no key, and
/// keeps none of it.
fn actions(console: &Console) -> io::Result<Vec<(u16, u16)>> {
    let mut ranges = Vec::new();
    for first in (0..0x0f00u16).step_by(0x100) {
        let taken = (first..first + 0x100).take_while(|code| console.bind(0, 0, *code).is_ok());
        match taken.last() {
            Some(last) => ranges.push((first, last)),
            // Without the right to load a keymap, none of them is taken.
            None if first == 0 => {
                console.bind(0, 0, first)?;
            }
            None => (),
        }
    }
    Ok(ranges)
}

/// What -l adds: every symbol and modifier that loadkeys and dumpkeys know.
fn long_info(out: &mut impl Write) -> io::Result<()> {
    let table = symbols();
    writeln!(
        out,
        "Symbols recognized by dumpkeys:\n(numeric value, symbol)\n"
    )?;
    for (code, name) in &table.actions {
        writeln!(out, "0x{code:04x}\t{name}")?;
    }
    writeln!(out, "\nThe following synonyms are recognized:\n")?;
    for (synonym, name) in &table.synonyms {
        writeln!(out, "{synonym:<15} for {name}")?;
    }
    writeln!(out, "\nRecognized modifier names and their column numbers:")?;
    for (name, weight) in MODIFIERS {
        writeln!(out, "{name}\t\t{weight:3}")?;
    }
    Ok(())
}
