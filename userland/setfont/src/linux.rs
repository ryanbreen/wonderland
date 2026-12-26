//! setfont(8) for the consoles of Linux: fonts go through KDFONTOP and the maps
//! through the requests of ioctl_console(2). bu-confont finds the files and
//! loads the maps. The order of the work, the words, and the exit statuses are
//! those of kbd's setfont.
use crate::font::{self, Bad, Font};
use bu_confont::{screen, unimap, Report, DATA, FONT, NO_INPUT};
use bu_keyboard::front::Front;
use bu_sys::console::{self, Access};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

// sysexits(3)'s EX_USAGE, EX_OSERR, and EX_CANTCREAT.
const USAGE: u8 = 64;
const REFUSED: u8 = 71;
const NOT_SAVED: u8 = 73;

/// The most rows and columns of a font that -d doubles.
const DOUBLED: (u32, u32) = (32, 64);

const FRONT: Front = Front {
    name: "setfont",
    version: env!("CARGO_PKG_VERSION"),
    help: "Usage: setfont [OPTION]... [FONT]...
Load the console's font from FONT: a file, or the name of one in
/usr/share/consolefonts, with or without its ending. With several, join them.
With no FONT and nothing to save or map, load the default font.

  -o, --output-font=FILE        save the font in use to FILE first
  -O, --output-fullfont=FILE    save it with its Unicode map
  -om, --output-consolemap=FILE
                                save the screen map in use to FILE first
  -ou, --output-unicodemap=FILE
                                save the Unicode map in use to FILE first
  -m, --consolemap=MAP          load a screen map, or none
  -u, --unicodemap=MAP          load a Unicode map, or none
  -N, --default8x=N             use the font with N rows of a code page file,
                                or default8xN as the default font
  -hN, --font-height=N          give each character N rows, 1 to 32
  -d, --double                  double the font's width and height
  -f, --force                   load a Unicode map even if it is empty
  -R, --reset                   load the kernel's own font
  -C, --console=DEVICE          use this console
  -v, --verbose                 say what is done; twice, show the font's table
  -h, --help                    show this help
  -V, --version                 show the version",
};

/// What the command line asks for.
#[derive(Debug, Default, Eq, PartialEq)]
struct Work {
    console: Option<OsString>,
    fonts: Vec<OsString>,
    font_file: Option<OsString>,
    full_file: Option<OsString>,
    screen_file: Option<OsString>,
    unicode_file: Option<OsString>,
    screen_map: Option<OsString>,
    unicode_map: Option<OsString>,
    size: Option<u32>,
    height: Option<u32>,
    double: bool,
    force: bool,
    reset: bool,
    verbose: u8,
}

#[derive(Debug, Eq, PartialEq)]
enum Stop {
    Help,
    Version,
    Usage(String),
}

/// Each option, and whether it has a value.
const OPTIONS: &[(&str, &str, bool)] = &[
    ("-o", "--output-font", true),
    ("-O", "--output-fullfont", true),
    ("-om", "--output-consolemap", true),
    ("-ou", "--output-unicodemap", true),
    ("-m", "--consolemap", true),
    ("-u", "--unicodemap", true),
    ("", "--default8x", true),
    ("", "--font-height", true),
    ("-C", "--console", true),
    ("-d", "--double", false),
    ("-f", "--force", false),
    ("-R", "--reset", false),
    ("-v", "--verbose", false),
    ("-h", "--help", false),
    ("-V", "--version", false),
];

/// The rows that an option names.
fn rows(text: &[u8]) -> Option<u32> {
    let number: u32 = std::str::from_utf8(text).ok()?.parse().ok()?;
    (1..=32).contains(&number).then_some(number)
}

/// Read the command line. A word is one option, as kbd reads it: -om is not -o
/// with the value m, and options are not joined.
fn parse(args: &[OsString]) -> Result<Work, Stop> {
    let mut work = Work::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        if bytes == b"--" {
            work.fonts.extend(words.by_ref().cloned());
            break;
        }
        if !bytes.starts_with(b"-") {
            work.fonts.push(word.clone());
            continue;
        }
        let shown = word.to_string_lossy();
        let height = |text: &[u8]| {
            rows(text).ok_or_else(|| {
                let text = String::from_utf8_lossy(text);
                Stop::Usage(format!("bad option '{shown}': not a number '{text}'"))
            })
        };
        if bytes[1..].starts_with(b"h") && bytes.len() > 2 {
            work.height = Some(height(&bytes[2..])?);
            continue;
        }
        if let Some(size) = rows(&bytes[1..]) {
            work.size = Some(size);
            continue;
        }
        let long = bytes.starts_with(b"--");
        let equals = bytes.iter().position(|b| *b == b'=').filter(|_| long);
        let name = &bytes[..equals.unwrap_or(bytes.len())];
        let option = OPTIONS
            .iter()
            .find(|(short, full, _)| [*short, *full].map(str::as_bytes).contains(&name));
        let known = if long || bytes == b"-" {
            "invalid"
        } else {
            "unrecognized"
        };
        let unknown = || Stop::Usage(format!("{known} option '{shown}'"));
        let &(_, name, valued) = option.ok_or_else(unknown)?;
        let value = match (valued, equals) {
            (true, Some(at)) if at + 1 < bytes.len() => {
                OsStr::from_bytes(&bytes[at + 1..]).to_owned()
            }
            (true, None) if words.len() > 0 => words.next().cloned().unwrap_or_default(),
            (true, _) => {
                let name = shown.trim_start_matches('-').trim_end_matches('=');
                let message = format!("option '{name}' requires an argument");
                return Err(Stop::Usage(message));
            }
            (false, Some(_)) => return Err(unknown()),
            (false, None) => OsString::new(),
        };
        match name {
            "--output-font" => work.font_file = Some(value),
            "--output-fullfont" => work.full_file = Some(value),
            "--output-consolemap" => work.screen_file = Some(value),
            "--output-unicodemap" => work.unicode_file = Some(value),
            "--consolemap" => work.screen_map = Some(value),
            "--unicodemap" => work.unicode_map = Some(value),
            "--default8x" => work.size = Some(height(value.as_bytes())?),
            "--font-height" => work.height = Some(height(value.as_bytes())?),
            "--console" => work.console = Some(value),
            "--double" => work.double = true,
            "--force" => work.force = true,
            "--reset" => work.reset = true,
            "--verbose" => work.verbose = work.verbose.saturating_add(1),
            "--help" => return Err(Stop::Help),
            _ => return Err(Stop::Version),
        }
    }
    if work.reset && !work.fonts.is_empty() {
        let both = "Cannot both restore from character ROM and from file. Font unchanged.";
        return Err(Stop::Usage(both.to_owned()));
    }
    Ok(work)
}

/// The value of an option that `none` turns off.
fn wanted(map: &Option<OsString>) -> Option<&OsStr> {
    map.as_deref().filter(|name| *name != "none")
}

impl Work {
    /// Whether there is nothing to do but to load the default font.
    fn default_font(&self) -> bool {
        let files = [
            &self.font_file,
            &self.full_file,
            &self.screen_file,
            &self.unicode_file,
        ];
        self.fonts.is_empty()
            && !self.reset
            && files.iter().all(|file| file.is_none())
            && wanted(&self.screen_map).is_none()
            && wanted(&self.unicode_map).is_none()
    }

    fn run(&self, screen: &File, report: &mut Report<'_>) -> Result<(), u8> {
        // A font cannot be changed while the console shows graphics, and
        // a system that sets its font at boot must not fail for that.
        let mode = console::display_mode(screen).map_err(|e| {
            report.refused("KDGETMODE", &e);
            1
        })?;
        if mode != 0 {
            return Ok(());
        }
        if let Some(file) = &self.full_file {
            save(screen, file, true, report)?;
        }
        if let Some(file) = &self.font_file {
            save(screen, file, false, report)?;
        }
        if let Some(file) = &self.screen_file {
            screen::save(screen, file, report)?;
        }
        if let Some(file) = &self.unicode_file {
            unimap::save(screen, file, report)?;
        }
        if let Some(map) = wanted(&self.screen_map) {
            screen::load(screen, map, report)?;
            use_map(screen).map_err(|e| {
                report.say(format_args!("console: {}", bu_diag::file_error(&e)));
                1
            })?;
        }
        if self.reset {
            let keep = self.unicode_map.as_deref() == Some(OsStr::new("none"));
            reset(screen, keep, report)?;
        } else if self.default_font() {
            let path = default(self.size).ok_or_else(|| {
                report.say(format_args!("Unable to find file: default"));
                NO_INPUT
            })?;
            let name = path.as_os_str().to_owned();
            self.load(screen, &[(name, path)], report)?;
        } else if !self.fonts.is_empty() {
            let mut files = Vec::new();
            for name in &self.fonts {
                let path = FONT.find(name).ok_or_else(|| {
                    let name = name.to_string_lossy();
                    report.say(format_args!("Unable to find file: {name}"));
                    NO_INPUT
                })?;
                files.push((name.clone(), path));
            }
            self.load(screen, &files, report)?;
        }
        match wanted(&self.unicode_map) {
            Some(map) => unimap::load(screen, map, self.force, report),
            None => Ok(()),
        }
    }

    /// Load a font from one file, or from several joined.
    fn load(
        &self,
        screen: &File,
        files: &[(OsString, PathBuf)],
        report: &mut Report<'_>,
    ) -> Result<(), u8> {
        let several = files.len() > 1;
        let mut whole: Option<Font> = None;
        for (name, path) in files {
            let shown = path.to_string_lossy();
            if self.verbose > 1 && !several {
                let name = name.to_string_lossy();
                report.note(format_args!("Reading font file {name}"));
            }
            let font = self.read(name, path, report)?;
            if several {
                let size = font.shape.size;
                let trouble = match &whole {
                    _ if font.table.is_none() => Some(format!("be psf fonts - {shown} isn't")),
                    Some(whole) if whole.shape.size.height != size.height => {
                        Some("have the same height".to_owned())
                    }
                    Some(whole) if whole.shape.size.width != size.width => {
                        Some("have the same width".to_owned())
                    }
                    _ => None,
                };
                if let Some(trouble) = trouble {
                    report.say(format_args!(
                        "When loading several fonts, all must {trouble}"
                    ));
                    return Err(DATA);
                }
                report.note(format_args!(
                    "Read {}-char {}x{} font from file {shown}",
                    size.count, size.width, size.height
                ));
            }
            match &mut whole {
                Some(whole) => whole.join(font),
                None => whole = Some(font),
            }
        }
        let Some(font) = whole else { return Ok(()) };
        let from = match files {
            [(_, path)] => format!(" from file {}", path.to_string_lossy()),
            _ => String::new(),
        };
        self.show(screen, font, &from, report)
    }

    fn read(&self, name: &OsStr, path: &Path, report: &mut Report<'_>) -> Result<Font, u8> {
        let data = bu_confont::read(path, name).map_err(|e| {
            let (path, reason) = (path.to_string_lossy(), bu_diag::file_error(&e));
            report.say(format_args!("Unable to read file: {path}: {reason}"));
            NO_INPUT
        })?;
        if font::restorefont(&data) {
            report.note(format_args!(
                "Hmm - a font from restorefont? Using the first half."
            ));
        }
        font::read(&data, self.size).map_err(|Bad { lines, usage }| {
            // What to type instead is said without the command's name.
            if usage {
                for line in lines {
                    let _ = writeln!(report.out, "{line}");
                }
                return USAGE;
            }
            for line in lines {
                report.say(format_args!("{line}"));
            }
            DATA
        })
    }

    /// Put a font on the console, and its Unicode map.
    fn show(
        &self,
        screen: &File,
        mut font: Font,
        from: &str,
        report: &mut Report<'_>,
    ) -> Result<(), u8> {
        let mut height = self.height.unwrap_or(font.shape.size.height);
        if self.double {
            let (size, (width, tall)) = (font.shape.size, DOUBLED);
            if size.width > width || size.height > tall {
                report.say(format_args!(
                    "Cannot double {}x{} font (limit is {width}x{tall})",
                    size.width, size.height
                ));
            } else {
                font.shape = font::double(&font.shape);
                height *= 2;
            }
        }
        if !font.blank(32) {
            // An erased screen is filled with this glyph.
            report.say(format_args!("font position 32 is nonblank"));
            report.say(format_args!("background will look funny"));
        }
        let size = font.shape.size;
        let cell = if height == size.height {
            String::new()
        } else {
            format!(" ({height})")
        };
        report.note(format_args!(
            "Loading {}-char {}x{}{cell} font{from}",
            size.count, size.width, size.height
        ));
        if size.count > console::FONT_MAX.count {
            report.say(format_args!(
                "the font has {} characters, and the console takes {} at most",
                size.count,
                console::FONT_MAX.count
            ));
            return Err(REFUSED);
        }
        console::set_bitmap(screen, &font.shape, height).map_err(|e| {
            report.refused("KDFONTOP", &e);
            REFUSED
        })?;
        // A font without a header says nothing of its characters, so the map
        // in use stays. A PSF font without a table empties it, as with kbd's
        // setfont.
        if font.table.is_none() || self.unicode_map.is_some() {
            return Ok(());
        }
        report.note(format_args!("Loading Unicode mapping table..."));
        if self.verbose > 1 {
            let _ = bu_diag::stdout(|out| table(&font, out));
        }
        map(screen, &font.pairs(), report)
    }
}

/// Print what each glyph stands for.
fn table(font: &Font, out: &mut dyn Write) -> io::Result<()> {
    for (position, entries) in font.table.iter().flatten().enumerate() {
        let entries = entries.iter().map(|entry| match entry[..] {
            [character] => format!(" {character:04x},"),
            _ => {
                let characters = entry.iter().map(|c| format!("{c:04x} "));
                format!(" seq: < {}>,", characters.collect::<String>())
            }
        });
        writeln!(out, "char {position:03x}:{}", entries.collect::<String>())?;
    }
    Ok(())
}

fn map(screen: &File, pairs: &[[u16; 2]], report: &mut Report<'_>) -> Result<(), u8> {
    console::set_unicode_map(screen, pairs).map_err(|e| {
        report.refused("PIO_UNIMAP", &e);
        1
    })
}

/// The file with the default font: default, or default8xN. One in the current
/// folder, where somebody else may have left it, is not the system's.
fn default(size: Option<u32>) -> Option<PathBuf> {
    let sized = format!("default8x{}", size.unwrap_or(16));
    let find = |name: &str| FONT.installed(OsStr::new(name));
    find("default").or_else(|| find(&sized))
}

/// Save the font in use, with its Unicode map if `full`.
fn save(screen: &File, path: &OsStr, full: bool, report: &mut Report<'_>) -> Result<(), u8> {
    let font = console::bitmap(screen).map_err(|e| {
        report.refused("KDFONTOP", &e);
        REFUSED
    })?;
    let map = match full {
        true => Some(console::unicode_map(screen).map_err(|e| {
            report.refused("GIO_UNIMAP", &e);
            1
        })?),
        false => None,
    };
    report.save(path, &font::write(&font, map.as_deref()), NOT_SAVED)?;
    let size = font.size;
    report.note(format_args!(
        "Saved {}-char {}x{} font file on {}",
        size.count,
        size.width,
        size.height,
        path.to_string_lossy()
    ));
    if let Some(map) = map {
        unimap::note_size(&map, report);
        report.note(format_args!("Appended Unicode map"));
    }
    Ok(())
}

/// Have the console use the screen map that was loaded: console_codes(4),
/// ESC ( K. The console was opened for its requests alone.
fn use_map(screen: &File) -> io::Result<()> {
    let path = format!("/proc/self/fd/{}", screen.as_raw_fd());
    let mut out = console::open(Path::new(&path), Access::Write, false)?;
    out.write_all(b"\x1b(K")
}

/// The characters of code page 437, whose order the kernel's own fonts have.
const PAGE_437: &str = "\0☺☻♥♦♣♠•◘○◙♂♀♪♫☼►◄↕‼¶§▬↨↑↓→←∟↔▲▼\
\x20!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_\
`abcdefghijklmnopqrstuvwxyz{|}~⌂\
ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

/// Load the kernel's own font, and a map for it unless the one in use is to
/// stay. The kernel leaves the map of the last font in place, which is wrong
/// for this one.
fn reset(screen: &File, keep: bool, report: &mut Report<'_>) -> Result<(), u8> {
    console::set_default_font(screen).map_err(|e| {
        report.refused("KDFONTOP", &e);
        REFUSED
    })?;
    if keep {
        return Ok(());
    }
    let characters = PAGE_437.chars().zip(0u16..).skip(1);
    let pairs: Vec<[u16; 2]> = characters.map(|(c, i)| [c as u16, i]).collect();
    map(screen, &pairs, report)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let work = match parse(&args) {
        Ok(work) => work,
        Err(Stop::Help) => {
            return FRONT.printed(bu_diag::stdout(|out| writeln!(out, "{}", FRONT.help)))
        }
        Err(Stop::Version) => {
            return FRONT.printed(bu_diag::print_version(FRONT.name, FRONT.version))
        }
        Err(Stop::Usage(message)) => {
            FRONT.error(message, USAGE);
            return FRONT.usage();
        }
    };
    let screen = match FRONT.console(work.console.as_deref()) {
        Ok(screen) => screen,
        Err(status) => return status,
    };
    let mut report = Report {
        name: FRONT.name,
        verbose: work.verbose > 0,
        out: &mut bu_sys::messages().lock(),
    };
    let done = work.run(&screen.0, &mut report);
    ExitCode::from(done.err().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &str) -> Result<Work, Stop> {
        let words: Vec<OsString> = words.split(' ').map(OsString::from).collect();
        parse(&words)
    }

    #[test]
    fn a_word_is_one_option() {
        let work = line("-om a -o m x -16 -h8 -ou -v --font-height=9 -- -d").unwrap();
        assert_eq!(work.screen_file, Some("a".into()));
        assert_eq!(work.font_file, Some("m".into()));
        assert_eq!(work.unicode_file, Some("-v".into()));
        assert_eq!((work.size, work.height), (Some(16), Some(9)));
        assert_eq!(work.fonts, ["x", "-d"]);
        assert!(!work.double && work.verbose == 0);
        for refused in ["-fv", "-unone", "-", "--rese", "-0", "-33", "-h33", "-hx"] {
            assert!(matches!(line(refused), Err(Stop::Usage(_))), "{refused}");
        }
        for refused in ["-m", "--reset=x", "--default8x=x", "-R a"] {
            assert!(matches!(line(refused), Err(Stop::Usage(_))), "{refused}");
        }
        assert_eq!(line("-h --bogus"), Err(Stop::Help));
    }

    #[test]
    fn the_default_font_is_for_a_line_that_asks_for_nothing_else() {
        for words in ["-v", "-16", "-h8 -d", "-m none -u none"] {
            assert!(line(words).unwrap().default_font(), "{words}");
        }
        for words in ["a", "-R", "-16 -o a", "-ou a", "-m a", "-u a"] {
            assert!(!line(words).unwrap().default_font(), "{words}");
        }
    }

    #[test]
    fn code_page_437_has_256_characters() {
        let characters: Vec<char> = PAGE_437.chars().collect();
        assert_eq!(characters.len(), 256);
        assert_eq!(characters[0x41], 'A');
        assert_eq!(characters[0x80], 'Ç');
        assert_eq!(characters[0xc4], '─');
        assert_eq!(characters[0xe1], 'ß');
    }
}
