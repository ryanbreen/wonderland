//! Messages as journalctl(1) of systemd lays them out.
use crate::Entry;
use bu_json::Json;
use bu_time::{Timestamp, Zone};
use std::{
    borrow::Cow,
    io::{self, Write},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Format {
    #[default]
    Short,
    Full,
    Iso,
    IsoPrecise,
    Precise,
    Unix,
    Monotonic,
    Verbose,
    Json,
    JsonPretty,
    JsonSse,
    JsonSeq,
    Cat,
    WithUnit,
    Export,
}

pub const FORMATS: [(&str, Format); 15] = [
    ("short", Format::Short),
    ("short-full", Format::Full),
    ("short-iso", Format::Iso),
    ("short-iso-precise", Format::IsoPrecise),
    ("short-precise", Format::Precise),
    ("short-unix", Format::Unix),
    ("short-monotonic", Format::Monotonic),
    ("verbose", Format::Verbose),
    ("json", Format::Json),
    ("json-pretty", Format::JsonPretty),
    ("json-sse", Format::JsonSse),
    ("json-seq", Format::JsonSeq),
    ("cat", Format::Cat),
    ("with-unit", Format::WithUnit),
    ("export", Format::Export),
];
/// Formats of systemd's command that are not here, and what to use.
pub const REFUSED: [(&str, &str); 1] = [(
    "short-delta",
    "use short-monotonic, which has the same times",
)];
/// JSON has null for longer values, unless all is asked for.
const LONG: usize = 4096;

/// How to show messages.
pub struct Look {
    pub format: Format,
    pub zone: Zone,
    pub colors: bool,
    /// The bytes go to a terminal, which some would steer.
    pub terminal: bool,
    pub all: bool,
    /// Cut lines at this many columns.
    pub width: Option<usize>,
    pub host: bool,
    /// The only fields to show in the formats that have names for them.
    pub fields: Vec<String>,
    boot: Option<Rc<str>>,
    stamp: Option<(i64, String)>,
}

impl Look {
    pub fn new(format: Format, zone: Zone) -> Self {
        Self {
            format,
            zone,
            colors: false,
            terminal: false,
            all: false,
            width: None,
            host: true,
            fields: Vec::new(),
            boot: None,
            stamp: None,
        }
    }

    /// Whether the format says where another start of the system begins.
    fn separates(&self) -> bool {
        use Format::*;
        !matches!(
            self.format,
            Cat | Json | JsonPretty | JsonSse | JsonSeq | Export
        )
    }

    pub fn show(&mut self, out: &mut dyn Write, entry: &Entry) -> io::Result<()> {
        let boot = entry.boot.clone().or_else(|| self.boot.clone());
        if self.separates() && self.boot.is_some() && boot != self.boot {
            let line = format!("-- Boot {} --", boot.as_deref().unwrap_or_default());
            let (on, off) = if self.colors {
                ("\x1b[0;1;39m", "\x1b[0m")
            } else {
                ("", "")
            };
            writeln!(out, "{on}{line}{off}")?;
        }
        self.boot = boot;
        match self.format {
            Format::Cat => {
                let text = visible(&entry.text, self.terminal);
                self.paint(out, entry, &text)?;
                out.write_all(b"\n")
            }
            Format::Verbose => self.verbose(out, entry),
            Format::Export => self.export(out, entry),
            Format::Json => writeln!(out, "{}", self.json(entry, "")),
            Format::JsonPretty => writeln!(out, "{}", self.json(entry, "\n\t")),
            Format::JsonSse => writeln!(out, "data: {}\n", self.json(entry, "")),
            Format::JsonSeq => writeln!(out, "\x1e{}", self.json(entry, "")),
            _ => self.short(out, entry),
        }
    }

    fn time(&self, at: i64) -> String {
        let (sec, micros) = (at.div_euclid(1_000_000), at.rem_euclid(1_000_000));
        if self.format == Format::Unix {
            return format!("{sec}.{micros:06}");
        }
        let form = match self.format {
            Format::Short => "%b %d %H:%M:%S",
            Format::Precise => "%b %d %H:%M:%S.%6N",
            Format::Iso => "%Y-%m-%dT%H:%M:%S%:z",
            Format::IsoPrecise => "%Y-%m-%dT%H:%M:%S.%6N%:z",
            Format::Verbose => "%a %Y-%m-%d %H:%M:%S.%6N %Z",
            _ => "%a %Y-%m-%d %H:%M:%S %Z",
        };
        let time = Timestamp::new(sec, micros as u32 * 1000);
        time.and_then(|time| self.zone.format(time, form))
            .unwrap_or_else(|_| "-".into())
    }

    fn short(&mut self, out: &mut dyn Write, entry: &Entry) -> io::Result<()> {
        let second = entry.at.map(|at| at.div_euclid(1_000_000));
        let whole = matches!(
            self.format,
            Format::Short | Format::Full | Format::Iso | Format::WithUnit
        );
        let stamp = match (&self.stamp, second) {
            _ if self.format == Format::Monotonic => entry.since.map_or_else(
                || format!("[{:>12}]", "-"),
                |since| format!("[{:>5}.{:06}]", since / 1_000_000, since % 1_000_000),
            ),
            (Some((last, stamp)), Some(second)) if whole && *last == second => stamp.clone(),
            _ => {
                let width = if self.format == Format::Short { 15 } else { 1 };
                let stamp = entry
                    .at
                    .map_or_else(|| format!("{:<width$}", "-"), |at| self.time(at));
                self.stamp = second.map(|second| (second, stamp.clone()));
                stamp
            }
        };
        let mut line = stamp.into_bytes();
        if self.host && !entry.host.is_empty() {
            line.push(b' ');
            line.extend_from_slice(&bu_quote::shown(&entry.host, true));
        }
        line.push(b' ');
        match &entry.service {
            Some(service) if self.format == Format::WithUnit => {
                line.extend_from_slice(format!("{service}.service").as_bytes())
            }
            _ if entry.tag.is_empty() => line.extend_from_slice(b"unknown"),
            _ => line.extend_from_slice(&bu_quote::shown(&entry.tag, true)),
        }
        // The number that a message gives itself is only for one whose sender is not known.
        if let Some(pid) = entry.pid.or(entry.tag_pid) {
            line.extend_from_slice(format!("[{pid}]").as_bytes());
        }
        line.extend_from_slice(b": ");
        let text = if self.all {
            visible(&entry.text, self.terminal)
        } else {
            match plain(&entry.text) {
                Some(text) => text,
                None => {
                    out.write_all(&line)?;
                    return writeln!(out, "{}", blob(&entry.text));
                }
            }
        };
        let text = match self.width {
            Some(width) => cut(&text, width.saturating_sub(bu_table::width(&line)).max(2)),
            None => text,
        };
        out.write_all(&line)?;
        self.paint(out, entry, &text)?;
        out.write_all(b"\n")
    }

    /// The text in the color of its level.
    fn paint(&self, out: &mut dyn Write, entry: &Entry, text: &[u8]) -> io::Result<()> {
        let color = match entry.level {
            Some(0..=3) => "0;1;31",
            Some(4) => "0;1;38:5:185",
            Some(5) => "0;1;39",
            Some(7) => "0;38:5:245",
            _ => "",
        };
        if !self.colors || color.is_empty() || text.is_empty() {
            return out.write_all(text);
        }
        write!(out, "\x1b[{color}m")?;
        out.write_all(text)?;
        out.write_all(b"\x1b[0m")
    }

    fn chosen(&self, entry: &Entry) -> Vec<(&'static str, Vec<u8>)> {
        let mut fields = entry.fields();
        // As in systemd, those that say when and where stay.
        let always = |name: &str| name.starts_with("__") || name == "_BOOT_ID";
        let asked = |name: &str| self.fields.is_empty() || self.fields.iter().any(|f| f == name);
        fields.retain(|(name, _)| always(name) || asked(name));
        fields
    }

    fn verbose(&self, out: &mut dyn Write, entry: &Entry) -> io::Result<()> {
        let at = entry.at.map_or_else(|| "-".into(), |at| self.time(at));
        writeln!(out, "{at} [{}]", entry.cursor())?;
        for (name, value) in self.chosen(entry) {
            if name.starts_with("__") {
                continue;
            }
            write!(out, "    {name}=")?;
            match plain(&value) {
                _ if self.all => out.write_all(&visible(&value, self.terminal))?,
                Some(text) => out.write_all(&text)?,
                None => out.write_all(blob(&value).as_bytes())?,
            }
            out.write_all(b"\n")?;
        }
        Ok(())
    }

    /// By "Journal Export Format" of systemd.io: a field with a control character has its length
    /// before it, and an empty line ends the message.
    fn export(&self, out: &mut dyn Write, entry: &Entry) -> io::Result<()> {
        for (name, value) in self.chosen(entry) {
            let text = std::str::from_utf8(&value);
            if text.is_ok_and(|text| !text.contains(|c: char| c.is_control() && c != '\t')) {
                write!(out, "{name}=")?;
            } else {
                writeln!(out, "{name}")?;
                out.write_all(&(value.len() as u64).to_le_bytes())?;
            }
            out.write_all(&value)?;
            out.write_all(b"\n")?;
        }
        out.write_all(b"\n")
    }

    fn json(&self, entry: &Entry, line: &str) -> String {
        let colon = if line.is_empty() { ":" } else { " : " };
        let fields = self.chosen(entry).into_iter().map(|(name, value)| {
            let value = match std::str::from_utf8(&value) {
                _ if value.len() > LONG && !self.all => "null".into(),
                Ok(text) if text.chars().all(|c| printable(c) || c == '\n') => {
                    Json::from(text).to_string()
                }
                _ => {
                    let inner = if line.is_empty() {
                        String::new()
                    } else {
                        format!("{line}\t")
                    };
                    let numbers: Vec<_> = value.iter().map(|b| format!("{inner}{b}")).collect();
                    format!("[{}{line}]", numbers.join(","))
                }
            };
            format!("{line}\"{name}\"{colon}{value}")
        });
        let fields: Vec<_> = fields.collect();
        let end = if line.is_empty() { "" } else { "\n" };
        format!("{{{}{end}}}", fields.join(","))
    }
}

impl Entry {
    /// Whether it is of a service whose name `named` takes, or init says it about that one. What the message says of
    /// itself does not count: anybody can send one that begins with the name of a service.
    pub fn concerns(&self, named: &dyn Fn(&[u8]) -> bool) -> bool {
        match &self.service {
            Some(own) => named(own.as_bytes()),
            None if self.transport == crate::OUTPUT && &*self.tag == crate::INIT.as_bytes() => {
                // `cron started (PID 28)`, and `enabled cron`.
                let mut words = self.text.split(|&b| b == b' ' || b == b':').take(2);
                words.any(named)
            }
            None => false,
        }
    }

    /// What the logs say of the message, by the names that systemd's journal has for it.
    pub fn fields(&self) -> Vec<(&'static str, Vec<u8>)> {
        let mut fields = Vec::new();
        let mut add =
            |name, value: Option<String>| fields.extend(value.map(|v| (name, v.into_bytes())));
        add("__CURSOR", Some(self.cursor()));
        add("__REALTIME_TIMESTAMP", self.at.map(|at| at.to_string()));
        add(
            "__MONOTONIC_TIMESTAMP",
            self.since.map(|since| since.to_string()),
        );
        add("__SEQNUM", self.number.map(|number| number.to_string()));
        add("_BOOT_ID", self.boot.as_deref().map(Into::into));
        add("_TRANSPORT", Some(self.transport.into()));
        add("PRIORITY", self.level.map(|level| level.to_string()));
        add(
            "SYSLOG_FACILITY",
            self.facility.map(|facility| facility.to_string()),
        );
        add("SYSLOG_PID", self.tag_pid.map(|pid| pid.to_string()));
        add("_PID", self.pid.map(|pid| pid.to_string()));
        add("_UID", self.uid.map(|uid| uid.to_string()));
        add(
            "_SYSTEMD_UNIT",
            self.service
                .as_ref()
                .map(|service| format!("{service}.service")),
        );
        let named = [("_HOSTNAME", &self.host), ("SYSLOG_IDENTIFIER", &self.tag)];
        fields.extend(
            named
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(name, v)| (name, v.to_vec())),
        );
        fields.push(("MESSAGE", self.text.clone()));
        fields
    }
}

/// The text for a terminal, with an escape for each control character but a tab. Anything else gets
/// the bytes as they are.
pub fn visible(text: &[u8], terminal: bool) -> Cow<'_, [u8]> {
    let parts = text
        .split(|&b| b == b'\t')
        .map(|part| bu_quote::shown(part, terminal));
    match terminal {
        true => parts.collect::<Vec<_>>().join(&b'\t').into(),
        false => text.into(),
    }
}

fn blob(text: &[u8]) -> String {
    let shaped = stripped(text.strip_suffix(b"\r").unwrap_or(text));
    format!("[{}B blob data]", shaped.len())
}

fn printable(c: char) -> bool {
    let nonchar = c as u32 & 0xfffe == 0xfffe || matches!(c, '\u{fdd0}'..='\u{fdef}');
    c == '\t' || !(c.is_control() || nonchar)
}

/// A message without its colors and links and with blanks for tabs, or None if there is more in it
/// that a terminal would not show as it is.
pub fn plain(text: &[u8]) -> Option<Cow<'_, [u8]>> {
    let text = stripped(text.strip_suffix(b"\r").unwrap_or(text));
    let good = std::str::from_utf8(&text).is_ok_and(|text| text.chars().all(printable));
    if !good || !text.contains(&b'\t') {
        return good.then_some(text);
    }
    let spaced = text
        .split(|&b| b == b'\t')
        .collect::<Vec<_>>()
        .join(&b"        "[..]);
    Some(spaced.into())
}

/// The text without the sequences that color it or make links of it.
fn stripped(text: &[u8]) -> Cow<'_, [u8]> {
    if !text.contains(&0x1b) {
        return text.into();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        match sequence(&text[at..]) {
            0 => {
                out.push(text[at]);
                at += 1;
            }
            length => at += length,
        }
    }
    out.into()
}

/// The length of the CSI sequence of a color, or of an OSC sequence, that the text begins with.
fn sequence(text: &[u8]) -> usize {
    if let Some(rest) = text.strip_prefix(b"\x1b[") {
        let count = rest
            .iter()
            .take_while(|b| b"0123456789;:".contains(b))
            .count();
        return if rest.get(count) == Some(&b'm') {
            count + 3
        } else {
            0
        };
    }
    let Some(rest) = text.strip_prefix(b"\x1b]") else {
        return 0;
    };
    for (index, &byte) in rest.iter().enumerate() {
        match byte {
            7 => return index + 3,
            0x1b if rest.get(index + 1) == Some(&b'\\') => return index + 4,
            0..0x20 => return 0,
            _ => {}
        }
    }
    0
}

/// The text in so many columns, with a sign that there is more.
fn cut(text: &[u8], width: usize) -> Cow<'_, [u8]> {
    if bu_table::width(text) <= width {
        return text.into();
    }
    let text = String::from_utf8_lossy(text);
    let (mut out, mut used) = (String::new(), 0);
    for c in text.chars() {
        used += bu_table::width(c.encode_utf8(&mut [0; 4]).as_bytes());
        if used >= width {
            break;
        }
        out.push(c);
    }
    (out + "…").into_bytes().into()
}
