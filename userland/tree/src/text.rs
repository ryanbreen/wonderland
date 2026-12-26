//! How names, sizes, colors, and the lines between entries are written.
use crate::{
    node::{Meta, Node, DIRECTORY, KIND, LINK},
    options::{Lines, Names, Options},
};
use bu_walk::matches_bytes;
use std::{ffi::OsString, io::Write, os::unix::ffi::OsStrExt};

pub struct Indent {
    pub pass: &'static [u8],
    pub branch: &'static [u8],
    pub last: &'static [u8],
}
impl Indent {
    const fn new(pass: &'static [u8], branch: &'static [u8], last: &'static [u8]) -> Self {
        Self { pass, branch, last }
    }
}

/// The groups of character sets that have lines of their own.
#[rustfmt::skip]
const CHARSETS: &[(&[&str], Indent)] = &[
    (
        &["UTF-8", "utf8"],
        Indent::new("│\u{a0}\u{a0} ".as_bytes(), "├── ".as_bytes(), "└── ".as_bytes()),
    ),
    (
        &[
            "ISO-8859-1", "ISO-8859-1:1987", "ISO_8859-1", "latin1", "l1", "IBM819", "CP819",
            "csISOLatin1", "ISO-8859-3", "ISO_8859-3:1988", "ISO_8859-3", "latin3", "ls",
            "csISOLatin3", "ISO-8859-7", "ISO_8859-7:1987", "ISO_8859-7", "ELOT_928", "ECMA-118",
            "greek", "greek8", "csISOLatinGreek", "ISO-8859-8", "ISO_8859-8:1988", "iso-ir-138",
            "ISO_8859-8", "hebrew", "csISOLatinHebrew", "ISO-8859-9", "ISO_8859-9:1989",
            "iso-ir-148", "ISO_8859-9", "latin5", "l5", "csISOLatin5",
        ],
        Indent::new(b"|   ", b"|-- ", b"&middot;-- "),
    ),
    (
        &["Shift_JIS", "MS_Kanji", "csShiftJIS"],
        Indent::new(b"\x84\xa0  ", b"\x84\xa5 ", b"\x84\xa4 "),
    ),
    (
        &["EUC-JP", "Extended_UNIX_Code_Packed_Format_for_Japanese", "csEUCPkdFmtJapanese"],
        Indent::new(b"\xa8\xa2  ", b"\xa8\xa7 ", b"\xa8\xa6 "),
    ),
    (&["EUC-KR", "csEUCKR"], Indent::new(b"\xa6\xa2  ", b"\xa6\xa7 ", b"\xa6\xa6 ")),
    (
        &["ISO-2022-JP", "csISO2022JP", "ISO-2022-JP-2", "csISO2022JP2"],
        Indent::new(b"\x1b$B(\"\x1b(B  ", b"\x1b$B('\x1b(B ", b"\x1b$B(&\x1b(B "),
    ),
    (
        &[
            "IBM437", "cp437", "437", "csPC8CodePage437", "IBM852", "cp852", "852", "csPCp852",
            "IBM863", "cp863", "863", "csIBM863", "IBM855", "cp855", "855", "csIBM855", "IBM865",
            "cp865", "865", "csIBM865", "IBM866", "cp866", "866", "csIBM866", "IBM850", "cp850",
            "850", "csPC850Multilingual", "IBM00858", "CCSID00858", "CP00858",
            "PC-Multilingual-850+euro", "IBM869", "cp869", "869", "cp-gr", "csIBM869",
        ],
        CONSOLE,
    ),
    (&["GB2312", "csGB2312"], Indent::new(b"\xa9\xa6  ", b"\xa9\xc0 ", b"\xa9\xb8 ")),
    (&["Big5", "csBig5"], Indent::new(b"\xa2\x78  ", b"\xa2\x75 ", b"\xa2\x7c ")),
    (
        &["KOI8-R", "csKOI8R", "KOI8-U"],
        Indent::new(b"\x81   ", b"\x86\x80\x80 ", b"\x84\x80\x80 "),
    ),
];
const PLAIN: Indent = Indent::new(b"|   ", b"|-- ", b"`-- ");
const CONSOLE: Indent = Indent::new(b"\xb3   ", b"\xc3\xc4\xc4 ", b"\xc0\xc4\xc4 ");
const ANSI: Indent = Indent::new(b"x   ", b"tqq ", b"mqq ");

/// Whether the locale is a UTF-8 one, which decides how names are written.
fn utf8_locale() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .is_some_and(|v| {
            let v = v.to_string_lossy().to_ascii_lowercase();
            v.contains("utf-8") || v.contains("utf8")
        })
}

pub struct Text<'a> {
    options: &'a Options,
    pub charset: Option<OsString>,
    pub indent: &'static Indent,
    utf8: bool,
    pub colors: Option<Colors>,
    zone: Option<bu_time::Zone>,
    times: Option<bu_nls::Times>,
    now: i64,
}

impl<'a> Text<'a> {
    pub fn new(options: &'a Options, tty: bool) -> Self {
        let utf8 = utf8_locale();
        let charset = options
            .charset
            .clone()
            .or_else(|| std::env::var_os("TREE_CHARSET").filter(|v| !v.is_empty()))
            .or_else(|| utf8.then(|| "UTF-8".into()));
        let indent = match (options.lines, &charset) {
            (Lines::Ansi, _) => &ANSI,
            (Lines::Console, _) => &CONSOLE,
            (_, Some(name)) => CHARSETS
                .iter()
                .find(|(names, _)| names.iter().any(|n| name.eq_ignore_ascii_case(n)))
                .map_or(&PLAIN, |(_, indent)| indent),
            _ => &PLAIN,
        };
        Self {
            options,
            charset,
            indent,
            utf8,
            colors: Colors::choose(options, tty),
            zone: options.date.then(|| {
                let zone = std::env::var("TZ").ok();
                bu_time::Zone::load(zone.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
            }),
            times: options.time_format.as_ref().map(|_| bu_nls::Times::current()),
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |t| t.as_secs() as i64),
        }
    }

    /// A name with what a terminal would act on written as escapes.
    pub fn name(&self, name: &[u8]) -> Vec<u8> {
        let o = self.options;
        let mut out = Vec::with_capacity(name.len() + 2);
        if o.quote {
            out.push(b'"');
        }
        if o.names == Names::Raw {
            out.extend_from_slice(name);
        } else if let (true, Ok(name)) = (self.utf8, std::str::from_utf8(name)) {
            for c in name.chars() {
                match (c.is_control(), o.names) {
                    (false, _) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                    (true, Names::Question) => out.push(b'?'),
                    (true, _) => octal(&mut out, u32::from(c)),
                }
            }
        } else {
            // A name that is not UTF-8 is shown by its bytes in every locale.
            for &b in name {
                match b {
                    7..=13 => out.extend_from_slice(&[b'\\', b"abtnvfr"[usize::from(b - 7)]]),
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'"' if o.quote => out.extend_from_slice(b"\\\""),
                    b' ' if !o.quote => out.extend_from_slice(b"\\ "),
                    b' '..=b'~' => out.push(b),
                    0x80.. if self.utf8 && o.names == Names::Question => out.push(b),
                    _ if o.names == Names::Question => out.push(b'?'),
                    _ => octal(&mut out, b.into()),
                }
            }
        }
        if o.quote {
            out.push(b'"');
        }
        out
    }

    pub fn size(&self, size: u64) -> String {
        match self.options.scale {
            None => size.to_string(),
            Some(base) => scaled(size, base),
        }
    }

    /// The parts of what stands in brackets before a name.
    pub fn facts(&self, meta: &Meta) -> Vec<u8> {
        let o = self.options;
        let mut out = Vec::new();
        let mut add = |text: std::fmt::Arguments| {
            if !out.is_empty() {
                out.push(b' ');
            }
            // Writing to a vector cannot fail.
            let _ = out.write_fmt(text);
        };
        if o.inode {
            add(format_args!("{:7}", meta.ino));
        }
        if o.device {
            add(format_args!("{:3}", meta.dev));
        }
        if o.mode {
            add(format_args!("{}", permissions(meta.mode)));
        }
        if o.user {
            add(format_args!("{:<8.32}", user(meta.uid)));
        }
        if o.group {
            add(format_args!("{:<8.32}", group(meta.gid)));
        }
        match (o.size, o.scale) {
            (true, None) => add(format_args!("{:11}", meta.size)),
            (true, _) => add(format_args!("{:>4}", self.size(meta.size))),
            _ => {}
        }
        if o.date {
            add(format_args!(""));
            out.extend(self.time(meta));
        }
        if o.inode || o.device || o.mode || o.user || o.group || o.size || o.date {
            [b"[", &out[..], b"]"].concat()
        } else {
            out
        }
    }

    pub fn time(&self, meta: &Meta) -> Vec<u8> {
        const SIX_MONTHS: i64 = 6 * 31 * 24 * 60 * 60;
        let (seconds, nanos) = if self.options.changed {
            meta.changed
        } else {
            meta.modified
        };
        let recent = seconds <= self.now && seconds + SIX_MONTHS >= self.now;
        // Without a format, the names of the months are the English ones.
        let short = if recent { "%b %e %H:%M" } else { "%b %e  %Y" };
        self.zone
            .as_ref()
            .and_then(|zone| {
                let time = bu_time::Timestamp::new(seconds, nanos as u32).ok()?;
                match (&self.options.time_format, &self.times) {
                    (Some(format), Some(times)) => zone.strftime(time, format, times).ok(),
                    _ => zone.format(time, short).ok().map(String::into_bytes),
                }
            })
            .unwrap_or_else(|| seconds.to_string().into_bytes())
    }
}

/// The letters of ls -l. A name from a list has no kind to show.
pub fn permissions(mode: u32) -> String {
    let text = bu_sys::mode_string(mode);
    match mode & KIND {
        0 => text.replacen('?', "-", 1),
        _ => text,
    }
}
pub fn user(uid: u32) -> String {
    bu_sys::owner_name(uid).map_or_else(|| uid.to_string(), |n| n.to_string_lossy().into_owned())
}
pub fn group(gid: u32) -> String {
    bu_sys::group_name(gid).map_or_else(|| gid.to_string(), |n| n.to_string_lossy().into_owned())
}

fn octal(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(format!("\\{n:03o}").as_bytes());
}

/// Up to four digits as they are, then one unit up. One decimal is kept
/// below ten, where the reference counts 9.95 or so as ten already.
fn scaled(size: u64, base: u64) -> String {
    if size < base {
        return size.to_string();
    }
    let units = if base == 1000 { "kMGTPE" } else { "KMGTPE" };
    let mut rest = size;
    let mut unit = 0;
    while rest / base >= base && unit + 1 < units.len() {
        rest /= base;
        unit += 1;
    }
    let decimals = usize::from((rest + 52) / base < 10);
    let shown = rest as f64 / base as f64;
    format!("{shown:.decimals$}{}", &units[unit..=unit])
}

/// The character that -F puts after a name.
pub fn class(mode: u32) -> Option<u8> {
    match mode & KIND {
        DIRECTORY => Some(b'/'),
        0o140000 => Some(b'='),
        0o010000 => Some(b'|'),
        0o150000 => Some(b'>'),
        LINK => Some(b'@'),
        0o100000 if mode & 0o111 != 0 => Some(b'*'),
        _ => None,
    }
}

/// Colors as LS_COLORS gives them, by kind and by name.
pub struct Colors {
    kinds: Vec<(Vec<u8>, Vec<u8>)>,
    names: Vec<(Vec<u8>, Vec<u8>)>,
}

#[rustfmt::skip]
const DEFAULT: &str = "no=00:fi=00:di=01;34:ln=01;36:pi=40;33:so=01;35:bd=40;33;01:cd=40;33;01:\
    or=40;31;01:ex=01;32:*.bat=01;32:*.btm=01;32:*.cmd=01;32:*.com=01;32:*.exe=01;32:\
    *.arj=01;31:*.bz2=01;31:*.deb=01;31:*.gz=01;31:*.lzh=01;31:*.rpm=01;31:*.tar=01;31:\
    *.taz=01;31:*.tbz=01;31:*.tbz2=01;31:*.tgz=01;31:*.z=01;31:\
    *.Z=01;31:*.zip=01;31:*.zoo=01;31:*.asf=01;35:*.avi=01;35:*.bmp=01;35:*.flac=01;35:\
    *.gif=01;35:*.jpg=01;35:*.jpeg=01;35:*.m2v=01;35:*.mov=01;35:*.mp3=01;35:\
    *.mpeg=01;35:*.mpg=01;35:*.ogg=01;35:*.ppm=01;35:*.rm=01;35:*.tga=01;35:*.tif=01;35:\
    *.wav=01;35:*.wmv=01;35:*.xbm=01;35:*.xpm=01;35";

impl Colors {
    fn choose(o: &Options, tty: bool) -> Option<Self> {
        let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let given = set("TREE_COLORS").or_else(|| set("LS_COLORS"));
        let forced = o.color || std::env::var_os("CLICOLOR_FORCE").is_some();
        let wanted = tty
            && !o.no_color
            && std::env::var_os("NO_COLOR").is_none()
            && (given.is_some() || std::env::var_os("CLICOLOR").is_some());
        if !(o.color || !o.no_color && forced || wanted) {
            return None;
        }
        // A terminal without a type gets no colors, whatever is asked for.
        std::env::var_os("TERM")?;
        Some(match given {
            Some(text) => Self::parse(text.as_bytes()),
            None => Self::parse(DEFAULT.as_bytes()),
        })
    }

    fn parse(text: &[u8]) -> Self {
        let mut colors = Self {
            kinds: Vec::new(),
            names: Vec::new(),
        };
        for item in text.split(|&b| b == b':') {
            let Some(at) = item.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (key, value) = (item[..at].to_vec(), item[at + 1..].to_vec());
            if key.starts_with(b"*") {
                colors.names.push((key, value));
            } else {
                colors.kinds.push((key, value));
            }
        }
        colors
    }

    fn kind(&self, key: &str) -> Option<&[u8]> {
        let found = self.kinds.iter().rfind(|(k, _)| k == key.as_bytes());
        found.map(|(_, value)| value.as_slice())
    }

    fn of(&self, mode: u32, name: &[u8]) -> Option<&[u8]> {
        let special = |bits: u32, key| (mode & bits == bits).then(|| self.kind(key)).flatten();
        match mode & KIND {
            DIRECTORY => special(0o1002, "tw")
                .or_else(|| special(0o2, "ow"))
                .or_else(|| special(0o1000, "st"))
                .or_else(|| self.kind("di")),
            LINK => self.kind("ln"),
            0o010000 => self.kind("pi"),
            0o140000 => self.kind("so"),
            0o060000 => self.kind("bd"),
            0o020000 => self.kind("cd"),
            0o150000 => self.kind("do"),
            _ => special(0o4000, "su")
                .or_else(|| special(0o2000, "sg"))
                .or_else(|| (mode & 0o111 != 0).then(|| self.kind("ex")).flatten())
                .or_else(|| {
                    let named = self
                        .names
                        .iter()
                        .rfind(|(pattern, _)| matches_bytes(pattern, name, false));
                    named.map(|(_, value)| value.as_slice())
                })
                .or_else(|| self.kind("fi")),
        }
    }

    fn paint(&self, color: Option<&[u8]>, name: Vec<u8>) -> Vec<u8> {
        let Some(color) = color else { return name };
        let start = self.kind("lc").unwrap_or(b"\x1b[");
        let end = self.kind("rc").unwrap_or(b"m");
        let reset = match self.kind("ec") {
            Some(code) => code.to_vec(),
            None => [start, self.kind("rs").unwrap_or(b"0"), end].concat(),
        };
        [start, color, end, &name, &reset].concat()
    }

    pub fn entry(&self, node: &Node, shown: Vec<u8>) -> Vec<u8> {
        let target = node.target.as_ref().map(|t| t.meta.as_ref());
        let color = match target {
            Some(None) => self.kind("or").or_else(|| self.kind("ln")),
            Some(Some(meta)) if self.kind("ln") == Some(b"target") => {
                self.of(meta.mode, &node.name)
            }
            _ => self.of(node.meta.mode, &node.name),
        };
        self.paint(color.filter(|c| *c != b"target"), shown)
    }

    pub fn target(&self, text: &[u8], meta: Option<&Meta>, shown: Vec<u8>) -> Vec<u8> {
        let color = match meta {
            None => self.kind("mi").or_else(|| self.kind("no")),
            Some(meta) => self.of(meta.mode, text),
        };
        self.paint(color, shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_sizes() {
        let iec = [
            (1000, "1000"),
            (1025, "1.0K"),
            (10185, "9.9K"),
            (10188, "10K"),
            (10752, "10K"),
            (105_000, "103K"),
            (1_048_575, "1024K"),
            (9_961_472, "9.5M"),
            (7 << 40, "7.0T"),
        ];
        for (size, shown) in iec {
            assert_eq!(scaled(size, 1024), shown, "{size}");
        }
        for (size, shown) in [(999, "999"), (1000, "1.0k"), (9945, "9.9k"), (9948, "10k")] {
            assert_eq!(scaled(size, 1000), shown, "{size}");
        }
        assert!(scaled(u64::MAX, 1000).ends_with('E'));
    }

    #[test]
    fn colors_by_kind_and_name() {
        let c = Colors::parse(b"di=34:ln=target:ex=32:*.c=36:*2.c=99:st=1:ow=2:bad");
        assert_eq!(c.of(0o100644, b"a.c"), Some(&b"36"[..]));
        assert_eq!(c.of(0o100644, b"a2.c"), Some(&b"99"[..]));
        assert_eq!(c.of(0o100755, b"a.c"), Some(&b"32"[..]));
        assert_eq!(c.of(0o041777, b"d"), Some(&b"2"[..]));
        assert_eq!(c.of(0o041755, b"d"), Some(&b"1"[..]));
        assert_eq!(c.of(0o100644, b"a"), None);
        assert_eq!(c.paint(Some(b"1"), b"x".to_vec()), b"\x1b[1mx\x1b[0m");
    }
}
