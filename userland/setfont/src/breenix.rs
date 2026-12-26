//! setfont(8) for Breenix's console, which has requests, limits, and a typeface
//! of its own, and a request that goes back to that.
use crate::{
    common::{self, wanted, Work, NOT_SAVED, REFUSED},
    format::{encode, load, refusal},
};
use bu_confont::{screen, unimap, Report};
use bu_keyboard::front::Front;
use bu_vt::{checked, font::Font};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::Write,
    process::ExitCode,
};

const FRONT: Front = Front {
    name: "setfont",
    version: env!("CARGO_PKG_VERSION"),
    help: "Usage: setfont [OPTION]... [FONT]
Load the console's font from FONT: a file, the name of one in
/usr/share/consolefonts, with or without its ending, breen-8x12, or
breen-8x16. With no FONT and nothing to save or map, go back to the console's
own typeface.

  -o, --output-font=FILE        save the font in use to FILE first
  -O, --output-fullfont=FILE    save it with its Unicode map
  -om, --output-consolemap=FILE
                                save the screen map in use to FILE first
  -ou, --output-unicodemap=FILE
                                save the Unicode map in use to FILE first
  -u, --unicodemap=MAP          load a Unicode map, or none for no map
  -hN, --font-height=N          give each character N rows, 1 to 32
  -f, --force                   load a Unicode map even if it is empty
  -R, --reset                   go back to the console's own typeface
  -C, --console=DEVICE          use this console
      --license                 show the license of the built-in fonts
  -h, --help                    show this help
  -V, --version                 show the version",
};

/// The positions that a Unicode map for `font` may name.
fn slots(font: &Font) -> u32 {
    match font.rows.len() {
        0 => 512,
        count => count as u32,
    }
}

/// The console to act on. /dev/tty0 is whichever console is shown at the time,
/// so take that one by its number: if another is shown meanwhile, the font and
/// the map still go to the same one.
fn console(device: Option<&OsStr>) -> File {
    let fd = bu_vt::control(device);
    if device.is_some_and(|path| path != "/dev/tty0") {
        return fd;
    }
    let n = checked(FRONT.name, "foreground", bu_vt::state(&fd)).0;
    let path = format!("/dev/tty{n}");
    checked(FRONT.name, &path, bu_vt::open(&path, false))
}

fn run(work: &Work, report: &mut Report<'_>) -> Result<(), u8> {
    if let Some(reason) = refusal(work) {
        report.say(format_args!("{reason}"));
        return Err(1);
    }
    let fd = console(work.console.as_deref());
    let old = Font::read(&fd).map_err(|e| {
        report.refused("GIO_FONTX", &e);
        REFUSED
    })?;
    for (file, full) in [(&work.full_file, true), (&work.font_file, false)] {
        if let Some(file) = file {
            let bytes = encode(&old, full).map_err(|(_, reason)| {
                report.say(format_args!("{reason}"));
                NOT_SAVED
            })?;
            report.save(file, &bytes, NOT_SAVED)?;
        }
    }
    if let Some(file) = &work.screen_file {
        screen::save(&fd, file, report)?;
    }
    if let Some(file) = &work.unicode_file {
        unimap::save(&fd, file, report)?;
    }
    let mut next = match work.fonts.first() {
        Some(name) => Some(load(name, report)?),
        None => (work.reset || work.default_font()).then(Font::default),
    };
    if let Some(height) = work.height {
        let font = next.as_mut().filter(|font| !font.rows.is_empty());
        let Some(font) = font else {
            report.say(format_args!("a height requires a bitmap font"));
            return Err(1);
        };
        font.height = height as u16;
    }
    // A map that is wrong is found before the font changes.
    let pairs = match wanted(&work.unicode_map) {
        Some(map) => {
            let positions = slots(next.as_ref().unwrap_or(&old));
            unimap::read(map, positions, work.force, report)?
        }
        None => None,
    };
    let Some(mut next) = next else {
        return pairs.map_or(Ok(()), |pairs| unimap::set(&fd, &pairs, report));
    };
    if work.unicode_map.is_some() {
        next.map = pairs.unwrap_or_default();
    }
    next.install(&fd).map_err(|e| {
        report.say(format_args!("console: {}", bu_diag::file_error(&e)));
        // PIO_FONTX can succeed before PIO_UNIMAP fails.
        let half = !next.map.is_empty()
            && Font::read(&fd).is_ok_and(|font| {
                font.rows == next.rows && font.height == next.height && font.map.is_empty()
            });
        if !half {
            return REFUSED;
        }
        if let Err(e) = old.install(&fd) {
            let reason = bu_diag::file_error(&e);
            report.say(format_args!(
                "cannot go back to the previous font: {reason}"
            ));
        }
        1
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    if args == ["--license"] {
        let license = include_bytes!("../fonts/LICENSE-DejaVu");
        return FRONT.printed(bu_diag::stdout(|out| out.write_all(license)));
    }
    let work = match common::start(&FRONT, &args) {
        Ok(work) => work,
        Err(status) => return status,
    };
    let mut report = Report {
        name: FRONT.name,
        verbose: false,
        out: &mut bu_sys::messages().lock(),
    };
    ExitCode::from(run(&work, &mut report).err().unwrap_or(0))
}
