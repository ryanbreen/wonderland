//! Turning a page's source into text for a terminal, a file, or a pager.
use crate::find::Page;
use bu_groff::{
    filters::{self, Context},
    groff, macros,
};
use bu_man::{encoding, soelim::Expander};
use bu_roff::{Device, Reach, Settings, Terminal, Warnings};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    slice,
};

/// Where the output's characters come from: an nroff device, and another
/// character set to turn its text into.
#[derive(Clone, Debug, Default)]
pub struct Encoding {
    pub device: Device,
    pub convert: Option<String>,
}

impl Encoding {
    /// `-E`: a device, or a character set as iconv(1) knows it.
    pub fn named(name: &str) -> Option<Self> {
        let device = match name.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Device::Utf8,
            "latin1" | "iso-8859-1" => Device::Latin1,
            "ascii" | "us-ascii" | "ansi_x3.4-1968" => Device::Ascii,
            _ => {
                bu_locale::charset::Charset::parse(encoding::base(name))?;
                return Some(Self {
                    device: Device::Utf8,
                    convert: Some(name.to_owned()),
                });
            }
        };
        Some(Self {
            device,
            convert: None,
        })
    }

    /// What less(1) calls it, in LESSCHARSET.
    pub fn less(&self) -> &'static str {
        let named = self.convert.as_deref().map(str::to_ascii_lowercase);
        match (self.device, named.as_deref()) {
            (_, Some("koi8-r")) => "koi8-r",
            (Device::Latin1, _) => "latin1",
            (_, Some(name)) if name.starts_with("iso-8859") => "iso8859",
            _ => "utf-8",
        }
    }

    /// The locale's character set.
    pub fn of_locale() -> Self {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(std::env::var_os)
            .find(|v| !v.is_empty())
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        locale
            .split_once('.')
            .and_then(|(_, set)| Self::named(set.split('@').next().unwrap_or_default()))
            .unwrap_or(Self {
                device: Device::Ascii,
                convert: None,
            })
    }
}

pub struct Format {
    /// Columns to a line. Without one, the text is as nroff(1) writes it.
    pub width: Option<usize>,
    pub encoding: Encoding,
    pub hyphenate: bool,
    pub justify: bool,
    /// Leave out bold and underlined text and links.
    pub plain: bool,
    /// Which problems that the formatter finds with a page to report, if any.
    pub warnings: Option<Warnings>,
    /// The preprocessors to run whatever the page asks for, as letters.
    pub filters: Option<String>,
    /// What -T calls the device, if that is no terminal.
    pub device: Option<String>,
    /// Stop before the device's driver.
    pub intermediate: bool,
}

/// Why a page cannot be shown.
#[derive(Debug)]
pub enum Trouble {
    Read(io::Error),
    Page(&'static str),
}

/// The rest of a `.so` request. roff(7) also takes `'` for the dot, and blanks
/// before and after the name.
fn so_request(line: &[u8]) -> Option<&[u8]> {
    let line = line.strip_prefix(b".").or(line.strip_prefix(b"'"))?;
    let rest = line.trim_ascii_start().strip_prefix(b"so")?;
    (rest.is_empty() || rest[0].is_ascii_whitespace()).then_some(rest)
}

/// Put the pages that `.so` names in place of it. A page that is another name
/// for one, such as umask(1) for builtin(1), holds nothing else.
fn include(
    page: &Page,
    text: Vec<u8>,
    roots: &[PathBuf],
    reach: Reach,
) -> Result<Vec<u8>, Trouble> {
    let mut found = false;
    let lines: Vec<_> = text
        .split(|&b| b == b'\n')
        .map(|line| match so_request(line) {
            Some(rest) => {
                found = true;
                [b".so", rest].concat()
            }
            None => line.to_vec(),
        })
        .collect();
    if !found {
        return Ok(text);
    }
    let expander = Expander {
        command: "man",
        // A file that was given itself has names that work where it was given.
        here: page.extension.is_empty(),
        reach,
        hierarchies: [slice::from_ref(&page.root), roots].concat(),
        root: Some(page.root.clone()),
    };
    let mut out = Vec::new();
    match expander.expand(page.file.as_os_str(), &lines.join(&b'\n'), &mut out) {
        Ok(()) => Ok(out),
        Err(endless) => Err(Trouble::Page(endless.reason())),
    }
}

/// A page's source with the pages it includes, from what its file has. They
/// come from its own hierarchy, or else from the others in `roots`.
pub fn source(
    found: &Page,
    text: io::Result<Vec<u8>>,
    roots: &[PathBuf],
    reach: Reach,
) -> Result<Vec<u8>, Trouble> {
    let mut text = text.map_err(Trouble::Read)?;
    // The mark of an editor says only that the text is in UTF-8, which is tried first anyway.
    // Before the first line, it would hide what that one asks for.
    if text.starts_with(b"\xef\xbb\xbf") {
        text.drain(..3);
    }
    include(found, text, roots, reach)
}

/// The preprocessors that a page asks for with a first line such as `'\" te`.
pub fn requested(source: &[u8]) -> String {
    let line = source.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = line.strip_prefix(b"'\\\" ").unwrap_or_default();
    // An editor's settings, such as `-*- coding: UTF-8 -*-`, are no request.
    let settings = line.windows(3).position(|mark| mark == b"-*-");
    let mut words = line[..settings.unwrap_or(line.len())].split(u8::is_ascii_whitespace);
    let letters = words.find(|word| !word.is_empty()).unwrap_or_default();
    String::from_utf8_lossy(letters).into_owned()
}

/// The first of the preprocessors that is not here. Without it, some of a page is shown as
/// its source.
pub fn missing(letters: &str) -> Option<&'static str> {
    letters.chars().find_map(|letter| match letter {
        'g' => Some("grap"),
        'r' => Some("refer"),
        'v' => Some("vgrind"),
        _ => None,
    })
}

/// The formatted text of a page, which is in the set `assumed` if it is not in UTF-8
/// and does not say what it is in. `language` is that of its folder. The second value is
/// false when a preprocessor has failed.
pub fn format(
    source: &[u8],
    assumed: &str,
    language: Option<(String, String)>,
    reach: Reach,
    how: &Format,
) -> Result<(Vec<u8>, bool), Trouble> {
    let device = how.encoding.device;
    let asked = how.filters.clone().unwrap_or_else(|| requested(source));
    let mut letters: String = asked.chars().filter(|c| matches!(c, 'e' | 'p')).collect();
    if !device.is_terminal() || letters.contains('e') {
        letters.push('t');
    }
    let mut settings = Settings {
        device,
        macros: macros::of(device),
        intermediate: how.intermediate || how.device.is_some(),
        plain: how.plain,
        // As nroff(1) has it, for pagers that color overstruck text.
        terminal: Terminal {
            overstrike: std::env::var_os("GROFF_NO_SGR").is_some(),
            ..Terminal::default()
        },
        man: true,
        mandoc: true,
        reach: reach.clone(),
        // Those of the other devices, and those with equations, are from tbl.
        tables: device.is_terminal() && !letters.contains('e'),
        warnings: how.warnings.clone().unwrap_or_default(),
        ..Settings::default()
    };
    if let Some(columns) = how.width {
        for register in ["LL", "LT"] {
            let width = format!("{columns}n");
            settings.registers.push((register.into(), width));
        }
    }
    if let Some((language, hyphens)) = language {
        settings.locales.push(language);
        settings.hyphens = Some(hyphens);
    }
    if !how.hyphenate {
        settings.registers.push(("HY".into(), "0".into()));
    }
    if !how.justify {
        settings.strings.push(("AD".into(), "l".into()));
    }
    let mut problems: Box<dyn Write> = if how.warnings.is_some() {
        Box::new(bu_sys::messages().lock())
    } else {
        Box::new(io::sink())
    };
    // The formatter has the page from man, and its messages say so.
    let name = "<standard input>";
    let mut text = encoding::detect(source, assumed);
    let mut fine = true;
    if !letters.is_empty() {
        let context = Context {
            device,
            reach: reach.clone(),
            ..Context::default()
        };
        (text, fine) = filters::apply(&letters, &context, name, &text, &mut problems);
    }
    let (text, complete) = bu_roff::nroff(&settings, &[(name.into(), text)], &mut problems);
    if !complete {
        return Err(Trouble::Page("the formatter stopped before its end"));
    }
    if text.trim_ascii().is_empty() {
        return Err(Trouble::Page("this page has no text to show"));
    }
    if let Some(name) = how.device.as_deref().filter(|_| !how.intermediate) {
        return groff::document(name, text, &reach, &mut problems)
            .map(|text| (text, fine))
            .ok_or(Trouble::Page("it cannot be turned into a document"));
    }
    match &how.encoding.convert {
        None => Ok((text, fine)),
        Some(set) => encoding::convert(
            &text,
            &["UTF-8"],
            set,
            encoding::Missing::Approximate,
            |_| (),
        )
        .map(|text| (text, fine))
        .map_err(|_| Trouble::Page("its text cannot be converted to that character set")),
    }
}

/// Leave one blank line of each run of them, as the reference does.
pub fn squeeze(mut text: Vec<u8>) -> Vec<u8> {
    let (mut from, mut to) = (0, 0);
    let mut blank = false;
    while from < text.len() {
        let rest = &text[from..];
        let end = rest.iter().position(|&b| b == b'\n');
        let length = end.map_or(rest.len(), |end| end + 1);
        let empty = rest[..length].trim_ascii().is_empty();
        if !(empty && blank) {
            text.copy_within(from..from + length, to);
            to += length;
        }
        blank = empty;
        from += length;
    }
    text.truncate(to);
    text
}

/// Whether a path names a file that is not a directory.
pub fn local(file: &Path) -> io::Result<()> {
    if fs::metadata(file)?.is_dir() {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    Ok(())
}
