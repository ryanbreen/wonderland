//! The logins that wtmpdb keeps in a database, in the form in which its last shows them.
use super::{Form, View};
use bu_sqlite::{Database, Value};
use bu_utmp as db;
use std::{
    borrow::Cow,
    ffi::OsStr,
    io::{self, Write},
    net::ToSocketAddrs,
    os::unix::ffi::OsStrExt,
    path::Path,
    time::Duration,
};

/// Where Debian 13 keeps it.
pub const DATABASE: &str = "/var/log/wtmp.db";
const SECOND: i64 = 1_000_000;

/// A row. The times are in microseconds.
struct Login {
    boot: bool,
    user: Vec<u8>,
    start: i64,
    end: Option<i64>,
    tty: Vec<u8>,
    host: Vec<u8>,
    service: Vec<u8>,
}
impl Login {
    fn new(row: Vec<Value>) -> Self {
        let mut row = row.into_iter();
        let mut next = || row.next().unwrap_or(Value::Null);
        let boot = next().integer() == Some(1);
        let (user, start, end) = (next().into_text(), next().integer(), next().integer());
        let tty = match next() {
            Value::Text(tty) => tty,
            _ => b"?".into(),
        };
        let (host, service) = (next().into_text(), next().into_text());
        Self { boot, user, start: start.unwrap_or(0), end, tty, host, service }
    }
}

/// What is known of the end of a session.
enum End {
    At(i64),
    Crash,
    GoesOn(&'static str),
}

/// What was written of the JSON.
#[derive(Default)]
pub struct Object {
    entries: usize,
    /// When the first of the databases begins.
    start: Option<i64>,
}

pub struct Shown<'a> {
    pub operands: &'a [&'a OsStr],
    pub limit: i64,
    pub json: bool,
    pub service: bool,
    pub system: bool,
    pub wide: bool,
    pub hostlast: bool,
    pub nohost: bool,
    pub ip: bool,
    pub dns: bool,
}

/// Text for a terminal: whole characters, and none that control it.
fn plain(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            c if c.is_ascii_control() => plain.extend(['*', char::from(c as u8 ^ 64)]),
            c if c.is_control() => plain.push(char::REPLACEMENT_CHARACTER),
            c => plain.push(c),
        }
    }
    plain
}
/// A field of a width in bytes, as the original counts it, without a part of a character.
fn field(out: &mut String, text: &str, wide: bool, width: usize) {
    let most = if wide { text.len() } else { text.len().min(width) };
    let end = (0..=most).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
    out.push_str(&text[..end]);
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(end) + 1));
}
/// A string of JSON.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

impl Form {
    /// The zone has no colon here, and a blank follows the time in a line.
    fn date(self, zone: &bu_time::Zone, time: i64, short: &str) -> String {
        let form = match self {
            Form::None => return String::new(),
            Form::Short => short,
            Form::Full => "%a %b %e %T %Y",
            Form::Iso => "%Y-%m-%dT%H:%M:%S%z",
        };
        db::date(zone, time.div_euclid(SECOND), form).to_string()
    }
}

impl View {
    fn remote(&mut self, host: &[u8], how: &Shown<'_>) -> String {
        let text = plain(host);
        if how.ip {
            if let Some(address) = (&*text, 0).to_socket_addrs().ok().and_then(|mut list| list.next()) {
                return address.ip().to_string();
            }
        } else if how.dns {
            if let Ok(ip) = text.parse() {
                let look_up = || bu_dns::name_of(ip, Duration::from_secs(5));
                if let Some(name) = self.names.entry(ip).or_insert_with(look_up) {
                    return plain(name);
                }
            }
        }
        text
    }

    /// Show the logins of a database. Its name stands before when they begin.
    pub fn database(&mut self, path: &Path, name: &[u8], how: &Shown<'_>, out: &mut impl Write) -> io::Result<()> {
        let mut logins = Vec::new();
        let mut first = i64::MAX;
        let columns = ["Type", "User", "Login", "Logout", "TTY", "RemoteHost", "Service"];
        let (since, until) = (self.since.map(|t| t * SECOND), self.until.map(|t| t * SECOND));
        let present = self.present.map(|t| t * SECOND);
        let base = Database::open(path)?;
        let is_empty = path.metadata()?.len() == 0;
        let found = base.rows("wtmp", &columns, |row| {
            let login = Login::new(row);
            first = first.min(login.start);
            let there = |at| login.start <= at && login.end.is_none_or(|end| at <= end);
            let wanted = |operand: &&OsStr| operand.as_bytes() == login.user || operand.as_bytes() == login.tty;
            if since.is_none_or(|since| login.start >= since)
                && until.is_none_or(|until| login.start <= until)
                && present.is_none_or(there)
                && (how.operands.is_empty() || how.operands.iter().any(wanted))
            {
                logins.push(login);
            }
            Ok(())
        })?;
        if !found && !is_empty {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the database has no table of logins"));
        }
        let name = plain(name);
        if how.json && self.object.is_none() {
            write!(out, "{{\n   \"entries\": [")?;
            self.object = Some(Object::default());
        }
        if first == i64::MAX {
            return if how.json { Ok(()) } else { writeln!(out, "{name} has no entries") };
        }
        logins.sort_by_key(|login| std::cmp::Reverse(login.start));
        let mut boot = None;
        let mut shown = 0;
        for login in &logins {
            let end = match login.end {
                Some(end) => End::At(end),
                None if boot.is_some() => End::Crash,
                None if login.boot => End::GoesOn("still running"),
                None => End::GoesOn("still logged in"),
            };
            let host = match () {
                _ if how.nohost => String::new(),
                // That of a boot is the version of the kernel.
                _ if login.boot || login.host.is_empty() => plain(&login.host),
                _ => self.remote(&login.host, how),
            };
            let user = plain(&login.user);
            let tty = if login.boot { "system boot".into() } else { plain(&login.tty) };
            self.show(out, how, [&user, &tty, &host], &login.service, login.start, end)?;
            if login.boot {
                if let (Some(down), Some(up), true) = (login.end, boot, how.system) {
                    self.show(out, how, ["shutdown", "system down", &host], &login.service, down, End::At(up))?;
                }
                boot = Some(login.start);
            }
            shown += 1;
            if shown == how.limit {
                first = login.start;
                break;
            }
        }
        if let Some(object) = &mut self.object {
            object.start = Some(object.start.map_or(first, |start| start.min(first)));
            return Ok(());
        }
        let first = self.begins(first);
        if first.is_empty() {
            return Ok(());
        }
        writeln!(out, "\n{name} begins {first}")
    }

    /// When a database begins, in the form of the last line.
    fn begins(&self, first: i64) -> String {
        let form = if self.form == Form::Short && !self.chosen { Form::Full } else { self.form };
        form.date(&self.zone, first, "%a %b %e %H:%M")
    }

    /// End the JSON, if any was begun.
    pub fn close(&mut self, out: &mut impl Write) -> io::Result<()> {
        let Some(object) = self.object.take() else {
            return Ok(());
        };
        let start = object.start.map(|first| self.begins(first)).filter(|start| !start.is_empty());
        match start {
            Some(start) => writeln!(out, "\n   ],\n   \"start\": {}\n}}", quoted(&start)),
            None => writeln!(out, "\n   ]\n}}"),
        }
    }

    fn show(
        &mut self,
        out: &mut impl Write,
        how: &Shown<'_>,
        [user, tty, host]: [&str; 3],
        service: &[u8],
        start: i64,
        end: End,
    ) -> io::Result<()> {
        let from = self.form.date(&self.zone, start, "%a %b %e %H:%M");
        let (until, length) = match end {
            End::At(end) => {
                let minutes = end.saturating_sub(start).max(0) / (60 * SECOND);
                let days = match minutes / 1440 {
                    0 => String::new(),
                    days => format!("{days}+"),
                };
                let length = format!("{days}{:02}:{:02}", minutes / 60 % 24, minutes % 60);
                (Cow::from(self.form.date(&self.zone, end, "%H:%M")), length)
            }
            End::Crash => ("crash".into(), String::new()),
            End::GoesOn(state) => (state.into(), String::new()),
        };
        let service = plain(service);
        if how.json {
            let mut fields = vec![("user", user), ("tty", tty)];
            if !how.nohost {
                fields.push(("hostname", host));
            }
            if how.service {
                fields.push(("service", &service));
            }
            fields.extend([("login", from.as_str()), ("logout", &until)]);
            if !length.is_empty() {
                fields.push(("length", &length));
            }
            let fields: Vec<_> = fields.iter().map(|(name, value)| format!("\"{name}\": {}", quoted(value))).collect();
            let object = self.object.get_or_insert_default();
            let comma = if object.entries == 0 { "" } else { "," };
            object.entries += 1;
            return write!(out, "{comma}\n     {{ {}\n     }}", fields.join(",\n       "));
        }
        let mut line = String::new();
        // A restart of the programs without the kernel, whose name does not fit.
        let user = if user == "soft-reboot" && !how.wide { "s-reboot" } else { user };
        field(&mut line, user, how.wide, 8);
        field(&mut line, tty, false, 12);
        if !how.nohost && !how.hostlast {
            field(&mut line, host, how.wide, 16);
        }
        if how.service {
            field(&mut line, &service, false, 12);
        }
        let blank = if self.form == Form::Iso { " " } else { "" };
        let width = match self.form {
            Form::None => 0,
            Form::Short => 5,
            Form::Full => 24,
            Form::Iso => 25,
        };
        line.push_str(&from);
        line.push_str(blank);
        line.push_str(" - ");
        let place = line.len() + width;
        // Without times, the state of a session is not shown either.
        if self.form != Form::None {
            line.push_str(&until);
        }
        if length.is_empty() {
            line.extend(std::iter::repeat_n(' ', (place + 1).saturating_sub(line.len())));
        } else {
            line.push_str(blank);
            line.push_str(if length.contains('+') { " (" } else { "  (" });
            line.push_str(&length);
            line.push(')');
        }
        if how.hostlast {
            line.extend(std::iter::repeat_n(' ', (place + 14).saturating_sub(line.len())));
            line.push_str(host);
        }
        writeln!(out, "{line}")
    }
}
