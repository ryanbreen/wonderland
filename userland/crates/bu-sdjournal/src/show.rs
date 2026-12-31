//! Messages as journalctl(1) lays them out, in each of its forms.
use crate::{hex, Entry, Field, Id, Names};
use bu_journal::{plain, visible};
use bu_json::Json;
use bu_time::{Timestamp, Zone};
use std::{
    borrow::Cow,
    io::{self, Write},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Short,
    Full,
    Iso,
    IsoPrecise,
    Precise,
    Monotonic,
    Delta,
    Unix,
    Verbose,
    Export,
    Json,
    JsonPretty,
    JsonSse,
    JsonSeq,
    Cat,
    WithUnit,
}

pub const FORMS: [(&str, Form); 16] = [
    ("short", Form::Short),
    ("short-full", Form::Full),
    ("short-iso", Form::Iso),
    ("short-iso-precise", Form::IsoPrecise),
    ("short-precise", Form::Precise),
    ("short-monotonic", Form::Monotonic),
    ("short-delta", Form::Delta),
    ("short-unix", Form::Unix),
    ("verbose", Form::Verbose),
    ("export", Form::Export),
    ("json", Form::Json),
    ("json-pretty", Form::JsonPretty),
    ("json-sse", Form::JsonSse),
    ("json-seq", Form::JsonSeq),
    ("cat", Form::Cat),
    ("with-unit", Form::WithUnit),
];

/// JSON has null for longer fields, unless all is asked for.
const LONG: usize = 4096;
/// A message that is cut has so many lines.
const LINES: usize = 3;

const BOLD: &str = "\x1b[0;1;39m";
const GREEN: &str = "\x1b[0;32m";
const GRAY: &str = "\x1b[0;38:5:245m";
const UNDER: &str = "\x1b[0;4m";
const OFF: &str = "\x1b[0m";

/// What a message says of itself, and an explanation to put behind it.
pub type Explain<'a> = dyn Fn(&dyn Fn(&str) -> Option<String>) -> Option<String> + 'a;

/// How to show messages.
pub struct Look<'a> {
    pub form: Form,
    pub zone: Zone,
    pub colors: bool,
    /// The bytes go to a terminal, which some would steer.
    pub terminal: bool,
    pub all: bool,
    /// Cut lines at this many columns.
    pub width: Option<usize>,
    pub host: bool,
    /// Only the first line of each message.
    pub first_line: bool,
    /// The only fields to show in the forms that have names for them, and in `cat`.
    pub fields: Vec<String>,
    pub explain: Option<Box<Explain<'a>>>,
    /// The part of a text that somebody looks for.
    pub mark: Option<Box<dyn Fn(&[u8]) -> Option<(usize, usize)> + 'a>>,
    last: Option<Last>,
    boot: Option<Id>,
    stamp: Option<(u64, String)>,
}
#[derive(Clone, Copy)]
struct Last {
    boot: Id,
    mono: u64,
    real: u64,
}

/// The fields that a line of the short forms needs, and those of a line with units or colors.
const SHORT: [&str; 7] = [
    "MESSAGE",
    "SYSLOG_IDENTIFIER",
    "_COMM",
    "_PID",
    "SYSLOG_PID",
    "_HOSTNAME",
    "_SOURCE_REALTIME_TIMESTAMP",
];
const UNITS: [&str; 2] = ["_SYSTEMD_UNIT", "_SYSTEMD_USER_UNIT"];
const COLORED: [&str; 3] = ["PRIORITY", "DOCUMENTATION", "CONFIG_FILE"];

/// The value of a field. Of several, the last one counts.
pub fn value<'f>(fields: &'f [Rc<Field>], name: &str) -> Option<&'f [u8]> {
    let mut found = fields.iter().rev();
    let field = found.find(|field| field.name() == name.as_bytes())?;
    Some(field.value())
}
fn number(fields: &[Rc<Field>], name: &str) -> Option<u64> {
    std::str::from_utf8(value(fields, name)?).ok()?.parse().ok()
}

impl<'a> Look<'a> {
    pub fn new(form: Form, zone: Zone) -> Self {
        Self {
            form,
            zone,
            colors: false,
            terminal: false,
            all: false,
            width: None,
            host: true,
            first_line: false,
            fields: Vec::new(),
            explain: None,
            mark: None,
            last: None,
            boot: None,
            stamp: None,
        }
    }

    fn json(&self) -> bool {
        use Form::*;
        matches!(self.form, Json | JsonPretty | JsonSse | JsonSeq)
    }

    /// Whether the form says in words what is not a message.
    pub fn talks(&self) -> bool {
        !self.json() && !matches!(self.form, Form::Cat | Form::Export)
    }

    /// The fields that are needed to show a message, and some more.
    pub fn needs(&self, more: &[&str]) -> Rc<Names> {
        let chosen = self.fields.iter().map(String::as_str);
        let mut names = more.to_vec();
        if self.json() || matches!(self.form, Form::Verbose | Form::Export) {
            if self.fields.is_empty() {
                return Names::all();
            }
            names.extend(["_BOOT_ID", "_SOURCE_REALTIME_TIMESTAMP"]);
            names.extend(chosen);
        } else if self.explain.is_some() {
            // The text of an explanation can name any field.
            return Names::all();
        } else if self.form == Form::Cat {
            names.extend(self.colors.then_some("PRIORITY"));
            names.extend(chosen);
            names.extend(self.fields.is_empty().then_some("MESSAGE"));
        } else {
            names.extend(SHORT);
            names.extend(UNITS.iter().filter(|_| self.form == Form::WithUnit));
            names.extend(COLORED.iter().filter(|_| self.colors));
        }
        Names::some(names.into_iter().map(str::to_owned).collect())
    }

    fn time(&self, at: u64, form: Form) -> String {
        let (sec, micros) = (at / 1_000_000, at % 1_000_000);
        if form == Form::Unix {
            return format!("{sec}.{micros:06}");
        }
        let form = match form {
            Form::Short => "%b %d %H:%M:%S",
            Form::Precise => "%b %d %H:%M:%S.%6N",
            Form::Iso => "%Y-%m-%dT%H:%M:%S%:z",
            Form::IsoPrecise => "%Y-%m-%dT%H:%M:%S.%6N%:z",
            Form::Verbose => "%a %Y-%m-%d %H:%M:%S.%6N %Z",
            _ => "%a %Y-%m-%d %H:%M:%S %Z",
        };
        let time = Timestamp::new(sec as i64, micros as u32 * 1000);
        time.and_then(|time| self.zone.format(time, form))
            .unwrap_or_else(|_| "-".into())
    }

    /// A line between the messages of two starts of the system. One that is left out counts too.
    pub fn boot(&mut self, out: &mut dyn Write, entry: &Entry) -> io::Result<()> {
        if self.talks() && self.boot.is_some_and(|boot| boot != entry.boot) {
            let (on, off) = if self.colors { (BOLD, OFF) } else { ("", "") };
            writeln!(out, "{on}-- Boot {} --{off}", hex(&entry.boot))?;
        }
        self.boot = Some(entry.boot);
        Ok(())
    }

    /// Shows a message, and says whether there was anything to show.
    pub fn show(
        &mut self,
        out: &mut dyn Write,
        entry: &Entry,
        fields: &[Rc<Field>],
    ) -> io::Result<bool> {
        let shown = match self.form {
            Form::Cat => self.cat(out, fields)?,
            Form::Verbose => {
                self.verbose(out, entry, fields)?;
                true
            }
            Form::Export => {
                self.export(out, entry, fields)?;
                true
            }
            Form::Json => {
                writeln!(out, "{}", self.object(entry, fields, ""))?;
                true
            }
            Form::JsonPretty => {
                writeln!(out, "{}", self.object(entry, fields, "\n\t"))?;
                true
            }
            Form::JsonSse => {
                writeln!(out, "data: {}\n", self.object(entry, fields, ""))?;
                true
            }
            Form::JsonSeq => {
                writeln!(out, "\x1e{}", self.object(entry, fields, ""))?;
                true
            }
            _ => self.short(out, entry, fields)?,
        };
        if shown && self.talks() {
            let get = |name: &str| {
                value(fields, name).map(|value| String::from_utf8_lossy(value).into_owned())
            };
            if let Some(text) = self.explain.as_ref().and_then(|explain| explain(&get)) {
                let bars = if bu_table::ascii_only() {
                    "--"
                } else {
                    "░░"
                };
                for line in text.lines() {
                    let line = visible(line.as_bytes(), self.terminal);
                    let line = String::from_utf8_lossy(&line);
                    if self.colors {
                        writeln!(out, "{GRAY}{bars}{OFF} {GREEN}{line}{OFF}")?;
                    } else {
                        writeln!(out, "{bars} {line}")?;
                    }
                }
            }
        }
        Ok(shown)
    }

    /// When the sender says that it was, or when it came.
    fn when(entry: &Entry, fields: &[Rc<Field>]) -> u64 {
        // A time that no clock can have had counts for nothing.
        let source = number(fields, "_SOURCE_REALTIME_TIMESTAMP");
        source
            .filter(|&at| at > 0 && at < 1 << 55)
            .unwrap_or(entry.real)
    }

    fn stamp(&mut self, entry: &Entry, fields: &[Rc<Field>]) -> String {
        let at = Self::when(entry, fields);
        if matches!(self.form, Form::Monotonic | Form::Delta) {
            // What the sender's clock says counts for this one too.
            let late = entry.real.checked_sub(at).unwrap_or(0);
            let mono = entry.mono.checked_sub(late).unwrap_or(entry.mono);
            let two = |at: u64| (at / 1_000_000, at % 1_000_000);
            let (sec, micros) = two(mono);
            let now = Last {
                boot: entry.boot,
                mono,
                real: at,
            };
            let last = self.last.replace(now);
            if self.form == Form::Monotonic {
                return format!("[{sec:>5}.{micros:06}]");
            }
            let Some(last) = last else {
                return format!("[{sec:>5}.{micros:06}{:16}]", "");
            };
            let same = last.boot == entry.boot;
            let gone = if same {
                mono.saturating_sub(last.mono)
            } else {
                at.saturating_sub(last.real)
            };
            let sign = if same { ' ' } else { '*' };
            let (whole, part) = two(gone);
            return format!("[{sec:>5}.{micros:06} <{whole:>5}.{part:06}{sign}>]");
        }
        let whole = matches!(
            self.form,
            Form::Short | Form::Full | Form::Iso | Form::WithUnit
        );
        if let (true, Some((second, stamp))) = (whole, &self.stamp) {
            if *second == at / 1_000_000 {
                return stamp.clone();
            }
        }
        let stamp = self.time(at, self.form);
        self.stamp = Some((at / 1_000_000, stamp.clone()));
        stamp
    }

    fn short(
        &mut self,
        out: &mut dyn Write,
        entry: &Entry,
        fields: &[Rc<Field>],
    ) -> io::Result<bool> {
        let Some(text) = value(fields, "MESSAGE") else {
            return Ok(false);
        };
        let mut line = self.stamp(entry, fields).into_bytes();
        // A name that a terminal would not show as it is counts as none.
        let good = |name: &str| {
            let name = value(fields, name).filter(|name| !name.is_empty())?;
            let text = std::str::from_utf8(name).ok()?;
            let odd = text.chars().any(char::is_control);
            let fits = !odd || self.all && !self.terminal;
            (fits && name.len() < 64).then_some(name)
        };
        if let Some(host) = good("_HOSTNAME").filter(|_| self.host) {
            line.push(b' ');
            line.extend_from_slice(host);
        }
        line.push(b' ');
        let units = [good("_SYSTEMD_UNIT"), good("_SYSTEMD_USER_UNIT")];
        if self.form == Form::WithUnit && units != [None, None] {
            let units: Vec<_> = units.into_iter().flatten().collect();
            line.extend_from_slice(&units.join(&b'/'));
        } else {
            let name = good("SYSLOG_IDENTIFIER").or_else(|| good("_COMM"));
            line.extend_from_slice(name.unwrap_or(b"unknown"));
        }
        if let Some(pid) = good("_PID").or_else(|| good("SYSLOG_PID")) {
            line.push(b'[');
            line.extend_from_slice(pid);
            line.push(b']');
        }
        line.extend_from_slice(b": ");
        out.write_all(&line)?;
        let indent = bu_table::width(&line);
        if self.colors {
            for name in ["DOCUMENTATION", "CONFIG_FILE"] {
                let link = good(name).and_then(|link| std::str::from_utf8(link).ok());
                if let Some(link) = link {
                    let file = if link.starts_with('/') { "file://" } else { "" };
                    write!(out, "\x1b]8;;{file}{link}\x1b\\[🡕]\x1b]8;;\x1b\\ ")?;
                }
            }
        }
        self.text(out, text, indent, color(fields))?;
        Ok(true)
    }

    /// The text of a message, each line below the first one.
    fn text(&self, out: &mut dyn Write, text: &[u8], indent: usize, color: &str) -> io::Result<()> {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let text = match text.iter().position(|&b| b == b'\n') {
            Some(end) if self.first_line => &text[..end],
            _ => text,
        };
        let clean: Vec<Cow<[u8]>> = if self.all {
            let lines = text.split(|&b| b == b'\n');
            lines.map(|line| visible(line, self.terminal)).collect()
        } else {
            let lines: Option<_> = text.split(|&b| b == b'\n').map(plain).collect();
            match lines {
                Some(lines) => lines,
                None => return writeln!(out, "[{}B blob data]", text.len()),
            }
        };
        let mark = self.mark.as_ref().filter(|_| self.colors);
        let room = self.width.map(|width| width.saturating_sub(indent).max(2));
        let count = clean.len();
        for (index, line) in clean.iter().enumerate() {
            if index > 0 {
                write!(out, "{:indent$}", "")?;
            }
            let more = self.width.is_some() && count > 1 && index + 1 == LINES;
            let line = match room {
                Some(room) if more => cut(line, room.saturating_sub(3), 100),
                Some(room) => cut(line, room, 90),
                None => line.clone(),
            };
            let span = mark.and_then(|mark| mark(&line)).filter(|(a, b)| a < b);
            let color = if self.colors { color } else { "" };
            match span {
                Some((start, end)) => {
                    write!(out, "{color}")?;
                    out.write_all(&line[..start])?;
                    // A mark that is not the color of the line.
                    let red = [level(b"3"), level(b"4")].contains(&color);
                    write!(out, "{}", if red { BOLD } else { "\x1b[0;1;31m" })?;
                    out.write_all(&line[start..end])?;
                    write!(out, "{OFF}{color}")?;
                    out.write_all(&line[end..])?;
                }
                None => {
                    if !line.is_empty() {
                        write!(out, "{color}")?;
                    }
                    out.write_all(&line)?;
                }
            }
            if more {
                write!(out, "...")?;
            }
            let ends = span.is_some() || !color.is_empty() && !line.is_empty();
            writeln!(out, "{}", if ends { OFF } else { "" })?;
            if more {
                break;
            }
        }
        Ok(())
    }

    fn cat(&self, out: &mut dyn Write, fields: &[Rc<Field>]) -> io::Result<bool> {
        let message = ["MESSAGE".to_owned()];
        let names = if self.fields.is_empty() {
            &message[..]
        } else {
            &self.fields
        };
        let mut any = false;
        for name in names {
            let own = |field: &&Rc<Field>| field.name() == name.as_bytes();
            // One of each is shown, and here it is the first.
            if let Some(field) = fields.iter().find(own) {
                let mut text = field.value();
                if let Some(end) = text.iter().position(|&b| b == b'\n') {
                    if self.first_line {
                        text = &text[..end];
                    }
                }
                let color = if self.colors { color(fields) } else { "" };
                let lines: Vec<_> = text.split(|&b| b == b'\n').collect();
                let lines = lines.iter().map(|line| visible(line, self.terminal));
                write!(out, "{color}")?;
                out.write_all(&lines.collect::<Vec<_>>().join(&b'\n'))?;
                writeln!(out, "{}", if color.is_empty() { "" } else { OFF })?;
                any = true;
            }
        }
        Ok(any)
    }

    /// The fields that are asked for.
    fn chosen<'f>(&'f self, fields: &'f [Rc<Field>]) -> impl Iterator<Item = &'f Rc<Field>> {
        fields.iter().filter(|field| {
            let named = |name: &String| name.as_bytes() == field.name();
            self.fields.is_empty() || self.fields.iter().any(named)
        })
    }

    fn verbose(&self, out: &mut dyn Write, entry: &Entry, fields: &[Rc<Field>]) -> io::Result<()> {
        let paint = |color: &'static str| if self.colors { color } else { "" };
        let off = paint(OFF);
        writeln!(
            out,
            "{}{}{off} {}[{}]{off}",
            paint(UNDER),
            self.time(Self::when(entry, fields), Form::Verbose),
            paint(GRAY),
            entry.cursor()
        )?;
        let boot = Field::new([b"_BOOT_ID=", hex(&entry.boot).as_bytes()].concat()).map(Rc::new);
        let named = |field: &&Rc<Field>| field.name() == b"_BOOT_ID";
        let boot = boot.filter(|_| self.fields.is_empty() && !fields.iter().any(|f| named(&f)));
        let rest = self.chosen(fields);
        let skip = boot.is_some();
        let rest = rest.filter(|field| !(skip && named(field)));
        for field in boot.iter().chain(rest) {
            let name = String::from_utf8_lossy(field.name());
            let color = match &*name {
                "MESSAGE" | "MESSAGE_ID" if name == "MESSAGE" => paint(BOLD),
                name if name.starts_with('_') => paint(GREEN),
                _ => "",
            };
            write!(out, "    {color}{name}=")?;
            let value = field.value();
            let value = value.strip_suffix(b"\n").unwrap_or(value);
            let lines: Vec<_> = value.split(|&b| b == b'\n').collect();
            let clean = |b: u8| b != 0x1b && b != b'\r';
            let good = |line: &&[u8]| line.iter().all(|&b| clean(b)) && plain(line).is_some();
            if self.all || lines.iter().all(good) {
                for (index, line) in lines.iter().enumerate() {
                    if index > 0 {
                        write!(out, "\n{:width$}", "", width = 5 + name.len())?;
                    }
                    out.write_all(&visible(line, self.terminal))?;
                }
            } else {
                write!(out, "[{}B blob data]", value.len())?;
            }
            write!(out, "\n{}", if color.is_empty() { "" } else { OFF })?;
        }
        Ok(())
    }

    /// The fields that say where and when a message is.
    fn address(entry: &Entry) -> [(&'static str, String); 6] {
        [
            ("__CURSOR", entry.cursor()),
            ("__REALTIME_TIMESTAMP", entry.real.to_string()),
            ("__MONOTONIC_TIMESTAMP", entry.mono.to_string()),
            ("__SEQNUM", entry.number.to_string()),
            ("__SEQNUM_ID", hex(&entry.sequence)),
            ("_BOOT_ID", hex(&entry.boot)),
        ]
    }

    fn export(&self, out: &mut dyn Write, entry: &Entry, fields: &[Rc<Field>]) -> io::Result<()> {
        for (name, value) in Self::address(entry) {
            writeln!(out, "{name}={value}")?;
        }
        for field in self.chosen(fields) {
            if field.name() == b"_BOOT_ID" {
                continue;
            }
            let value = field.value();
            let text = std::str::from_utf8(value);
            if text.is_ok_and(|text| text.chars().all(|c| c == '\t' || !c.is_control())) {
                out.write_all(field.whole())?;
            } else {
                out.write_all(field.name())?;
                out.write_all(b"\n")?;
                out.write_all(&(value.len() as u64).to_le_bytes())?;
                out.write_all(value)?;
            }
            out.write_all(b"\n")?;
        }
        out.write_all(b"\n")
    }

    fn object(&self, entry: &Entry, fields: &[Rc<Field>], line: &str) -> String {
        let paint = |text: String| match self.colors {
            true => {
                let inner = text.trim_matches('"');
                format!("\"{GREEN}{inner}{OFF}\"")
            }
            false => text,
        };
        let one = |value: &[u8], length: usize, line: &str| match std::str::from_utf8(value) {
            _ if length > LONG && !self.all => "null".into(),
            Ok(text)
                if text
                    .chars()
                    .all(|c| matches!(c, '\t' | '\n') || !c.is_control()) =>
            {
                paint(Json::from(text).to_string())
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
        let mut all: Vec<(&[u8], Vec<(&[u8], usize)>)> = Vec::new();
        let address = Self::address(entry);
        for (name, value) in &address {
            all.push((name.as_bytes(), vec![(value.as_bytes(), 0)]));
        }
        for field in self.chosen(fields) {
            if field.name() == b"_BOOT_ID" {
                continue;
            }
            let value = (field.value(), field.whole().len());
            match all.iter_mut().find(|(name, _)| *name == field.name()) {
                Some((_, values)) => values.push(value),
                None => all.push((field.name(), vec![value])),
            }
        }
        let colon = if line.is_empty() { ":" } else { " : " };
        let all = all.iter().map(|(name, values)| {
            let name = paint(Json::from(&*String::from_utf8_lossy(name)).to_string());
            let value = match &values[..] {
                [(value, length)] => one(value, *length, line),
                values => {
                    let inner = if line.is_empty() {
                        String::new()
                    } else {
                        format!("{line}\t")
                    };
                    let values = values.iter();
                    let values =
                        values.map(|(v, length)| format!("{inner}{}", one(v, *length, &inner)));
                    format!("[{}{line}]", values.collect::<Vec<_>>().join(","))
                }
            };
            format!("{line}{name}{colon}{value}")
        });
        let all = all.collect::<Vec<_>>().join(",");
        format!("{{{all}{}}}", if line.is_empty() { "" } else { "\n" })
    }
}

/// The color of a message's level.
fn color(fields: &[Rc<Field>]) -> &'static str {
    value(fields, "PRIORITY").map_or("", level)
}
fn level(level: &[u8]) -> &'static str {
    match level {
        [b'0'..=b'3'] => "\x1b[0;1;31m",
        b"4" => "\x1b[0;1;38:5:185m",
        b"5" => BOLD,
        b"7" => GRAY,
        _ => "",
    }
}

/// The text in so many columns, with a sign where something is left out: `percent` of them come
/// before it.
fn cut(text: &[u8], width: usize, percent: usize) -> Cow<'_, [u8]> {
    if bu_table::width(text) <= width {
        return text.into();
    }
    let text = String::from_utf8_lossy(text);
    let wide = |c: char| bu_table::width(c.encode_utf8(&mut [0; 4]).as_bytes());
    let room = width.saturating_sub(1);
    let before = room * percent / 100;
    let take = |chars: &mut dyn Iterator<Item = char>, room: usize| {
        let mut used = 0;
        let mut found = Vec::new();
        for c in chars {
            if used + wide(c) > room {
                break;
            }
            used += wide(c);
            found.push(c);
        }
        (found, used)
    };
    let (start, used) = take(&mut text.chars(), before);
    let (end, _) = take(&mut text.chars().rev(), room - used);
    let end: String = end.into_iter().rev().collect();
    let start: String = start.into_iter().collect();
    format!("{start}…{end}").into_bytes().into()
}
