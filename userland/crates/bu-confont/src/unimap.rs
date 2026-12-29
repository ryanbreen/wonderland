//! The console's Unicode map, the table from characters to the positions of
//! their glyphs in the font, with GIO_UNIMAP and PIO_UNIMAP
//! (ioctl_console(2)). bu-psf reads the map's text; what kbd does with each
//! form is recorded in loadunimap's suite/README.md.
use crate::{Report, DATA, NO_INPUT, UNICODE};
use bu_psf::text::{parse, Dialect};
use bu_sys::console;
use std::{collections::BTreeMap, ffi::OsStr, fmt::Write as _, fs::File, io};

/// The positions a console font has at most.
const POSITIONS: u32 = console::GLYPHS_MAX as u32;

/// The console requests. A pair is a character and a position.
pub trait Screen {
    fn map(&self) -> io::Result<Vec<[u16; 2]>>;
    fn load(&self, pairs: &[[u16; 2]]) -> io::Result<()>;
}

impl Screen for File {
    fn map(&self) -> io::Result<Vec<[u16; 2]>> {
        console::unicode_map(self)
    }
    fn load(&self, pairs: &[[u16; 2]]) -> io::Result<()> {
        console::set_unicode_map(self, pairs)
    }
}

/// A map as text that load() reads.
fn text(pairs: &[[u16; 2]]) -> String {
    let mut out = String::new();
    for [character, position] in pairs {
        let _ = writeln!(out, "0x{position:02x}\tU+{character:04x}");
    }
    out
}

/// Say, for -v, how many characters a map that was read has.
pub fn note_size(pairs: &[[u16; 2]], report: &mut Report<'_>) {
    let plural = if pairs.len() == 1 { "y" } else { "ies" };
    report.note(format_args!("# {} entr{plural}", pairs.len()));
}

/// Save the map in use to `path`.
pub fn save(screen: &impl Screen, path: &OsStr, report: &mut Report<'_>) -> Result<(), u8> {
    let pairs = screen.map().map_err(|e| {
        report.refused("GIO_UNIMAP", &e);
        1
    })?;
    note_size(&pairs, report);
    report.save(path, text(&pairs).as_bytes(), DATA)?;
    if pairs.is_empty() {
        // The reference is silent, and its file looks like a map that was saved.
        let shown = path.to_string_lossy();
        report.say(format_args!(
            "the console has no Unicode map of its own, so {shown} is empty"
        ));
    }
    report.note(format_args!(
        "Saved unicode map on `{}'",
        path.to_string_lossy()
    ));
    Ok(())
}

/// Read the map `name`, a file or one of those that come with the system, for
/// a font of `positions` glyphs. A map that names no character is not to be
/// loaded, and None, unless `empty` says otherwise.
pub fn read(
    name: &OsStr,
    positions: u32,
    empty: bool,
    report: &mut Report<'_>,
) -> Result<Option<Vec<[u16; 2]>>, u8> {
    let path = UNICODE.find(name);
    let found = path.ok_or_else(|| io::ErrorKind::NotFound.into());
    let (path, bytes) = found
        .and_then(|path| crate::read(&path, name).map(|bytes| (path, bytes)))
        .map_err(|e: io::Error| {
            let (name, reason) = (name.to_string_lossy(), bu_diag::file_error(&e));
            report.say(format_args!("unable to find unimap: {name}: {reason}"));
            NO_INPUT
        })?;
    let shown = path.to_string_lossy();
    report.note(format_args!("Loading unicode map from file {shown}"));
    let entries = parse(&bytes, positions, Dialect::Map, |rest| {
        let rest = String::from_utf8_lossy(rest);
        report.say(format_args!("{shown}: trailing junk ({rest}) ignored"));
    });
    let entries = entries.map_err(|fault| {
        report.say(format_args!("{shown}: {fault}"));
        DATA
    })?;
    // Each character has one position, and the last line that names it wins.
    let pairs: BTreeMap<u16, u16> = entries
        .into_iter()
        .map(|(position, entry)| (entry[0] as u16, position as u16))
        .collect();
    if pairs.is_empty() && !empty {
        report.say(format_args!("not loading empty unimap"));
        return Ok(None);
    }
    Ok(Some(pairs.into_iter().map(|(c, p)| [c, p]).collect()))
}

/// Give the console a map.
pub fn set(screen: &impl Screen, pairs: &[[u16; 2]], report: &mut Report<'_>) -> Result<(), u8> {
    screen.load(pairs).map_err(|e| {
        report.refused("PIO_UNIMAP", &e);
        1
    })
}

/// Read the map `name` and give it to the console.
pub fn load(
    screen: &impl Screen,
    name: &OsStr,
    empty: bool,
    report: &mut Report<'_>,
) -> Result<(), u8> {
    let pairs = read(name, POSITIONS, empty, report)?;
    pairs.map_or(Ok(()), |pairs| set(screen, &pairs, report))
}
