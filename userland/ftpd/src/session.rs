//! What a client asks, before its login and after it. After it, this runs only
//! in a process that has taken the account's identity.
//! RFC 959 section 4, RFC 1639, RFC 2389, RFC 2428, and RFC 3659.
use super::{
    commands::{self, Takes, COMMANDS, SITE},
    control::{deadline, Control},
    names::{path, untilde, Place},
    transfer::{self, Channel, Kind},
    Log, Options,
};
use bu_time::{Timestamp, Zone};
use std::{
    env,
    fs::{self, Metadata},
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
    time::Duration,
};

pub(crate) const SOFTWARE: &str = concat!("Wonderland ", env!("CARGO_PKG_VERSION"));

/// How far the login is.
#[derive(Clone, PartialEq)]
pub(crate) enum Who {
    Nobody,
    /// A name came, and no password yet.
    Named,
    User(String),
    Guest,
}

/// Why the talk is over, or needs its caller.
pub(crate) enum Event {
    Quit,
    /// The client went away without a word.
    Gone,
    /// USER with this name, and the whole line.
    User(Vec<u8>, Vec<u8>),
    Pass(Vec<u8>),
}

pub(crate) struct Session {
    pub control: Control,
    pub options: Options,
    pub log: Log,
    pub who: Who,
    pub place: Place,
    pub host: Vec<u8>,
    pub peer: SocketAddr,
    pub peer_name: Vec<u8>,
    pub(crate) zone: Zone,
    pub(crate) kind: Kind,
    pub(crate) channel: Option<Channel>,
    pub(crate) epsv_only: bool,
    pub(crate) restart: Option<u64>,
    rename: Option<Vec<u8>>,
    pub idle: Duration,
    /// The facts of MLST and MLSD: type, size, and modify.
    facts: [bool; 3],
}

pub(crate) type Reply = Vec<u8>;

/// A reply of one line.
pub(crate) fn say(code: &str, parts: &[&[u8]]) -> Reply {
    [code.as_bytes(), b" ", &parts.concat(), b"\r\n"].concat()
}
/// A reply that names a file and an error.
pub(crate) fn refuse(code: &str, name: &[u8], error: &io::Error) -> Reply {
    say(
        code,
        &[name, b": ", bu_diag::file_error(error).as_bytes(), b"."],
    )
}

/// The address of a peer of ours, without the IPv6 form of an IPv4 one.
pub(crate) fn plain(address: SocketAddr) -> SocketAddr {
    match address.ip().to_canonical() {
        ip @ IpAddr::V4(_) => SocketAddr::new(ip, address.port()),
        IpAddr::V6(_) => address,
    }
}

pub(crate) fn split(line: &[u8]) -> (&[u8], Option<&[u8]>) {
    match line.iter().position(|&b| b == b' ') {
        Some(at) => (&line[..at], Some(&line[at + 1..])),
        None => (line, None),
    }
}

pub(crate) fn decimal<T: std::str::FromStr>(digits: &[u8]) -> Option<T> {
    let plain = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits)
        .ok()
        .filter(|_| plain)?
        .parse()
        .ok()
}
fn octal(digits: &[u8]) -> Option<u32> {
    let plain = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    let digits = std::str::from_utf8(digits).ok().filter(|_| plain)?;
    u32::from_str_radix(digits, 8)
        .ok()
        .filter(|mode| *mode <= 0o777)
}

fn stamp(meta: &Metadata) -> String {
    Timestamp::new(meta.mtime(), 0)
        .and_then(|time| Zone::utc().format(time, "%Y%m%d%H%M%S"))
        .unwrap_or_else(|_| "19700101000000".into())
}

impl Session {
    pub fn new(control: Control, options: Options, log: Log) -> io::Result<Self> {
        let peer = plain(control.stream.peer_addr()?);
        let peer_name =
            bu_inet::hosts_name(peer.ip()).unwrap_or_else(|| peer.ip().to_string().into_bytes());
        let host = bu_sys::system_fields().map(|[_, name, ..]| name.into_encoded_bytes());
        let zone = env::var("TZ").ok();
        Ok(Self {
            control,
            log,
            who: Who::Nobody,
            place: Place {
                home: "/".into(),
                confined: false,
            },
            host: host.unwrap_or_default(),
            peer,
            peer_name,
            zone: Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc()),
            kind: Kind::Ascii,
            channel: None,
            epsv_only: false,
            restart: None,
            rename: None,
            idle: options.idle,
            facts: [true; 3],
            options,
        })
    }

    pub fn reply(&self, reply: &[u8]) -> io::Result<()> {
        if self.options.debug {
            for line in reply.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                self.log.debug(&[b"<--- ", line].concat());
            }
        }
        self.control.reply(reply)
    }

    /// Serve the client until it asks for something that is the caller's to do.
    /// `limit` is a time for the whole talk, and not only for a silence.
    pub fn talk(&mut self, limit: Option<std::time::Instant>) -> io::Result<Event> {
        loop {
            let until = match (limit, deadline(self.idle)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let line = match self.control.next(until)? {
                None => return Ok(Event::Gone),
                Some(None) => {
                    self.reply(b"500 No command is like this.\r\n")?;
                    continue;
                }
                Some(Some(line)) => line,
            };
            let (verb, text) = split(&line);
            // Neither a log nor a reply repeats a password, even one that was
            // sent in a wrong way.
            let start = line.trim_ascii_start().get(..4);
            let secret = start.is_some_and(|start| start.eq_ignore_ascii_case(b"PASS"));
            let shown = if secret { b"PASS ???" } else { &line[..] };
            if self.options.debug {
                self.log.debug(&[b"command: ", shown].concat());
            }
            let Some(entry) = commands::find(COMMANDS, verb) else {
                self.reply(&say("500", &[b"'", shown, b"': command not recognized"]))?;
                continue;
            };
            if !entry.done {
                let name = entry.name.as_bytes();
                self.reply(&say("502", &[name, b" command not implemented."]))?;
                continue;
            }
            let given = text.filter(|text| !text.is_empty() || entry.name == "PASS");
            let fits = match entry.takes {
                Takes::Nothing => text.is_none(),
                Takes::Text => given.is_some(),
                Takes::Maybe => true,
            };
            if !fits {
                self.reply(&say("500", &[b"'", &line, b"': syntax error"]))?;
                continue;
            }
            let text = given.unwrap_or_default();
            match entry.name {
                "QUIT" => return Ok(Event::Quit),
                "USER" => return Ok(Event::User(text.to_vec(), line.clone())),
                "PASS" => return Ok(Event::Pass(text.to_vec())),
                _ => (),
            }
            let restart = self.restart.take();
            let rename = self.rename.take();
            let public = entry.early && (entry.name != "STAT" || text.is_empty())
                || entry.name == "SITE" && split(text).0.eq_ignore_ascii_case(b"HELP");
            let answer = if public || matches!(self.who, Who::User(_) | Who::Guest) {
                self.serve(entry.name, text, restart, rename)?
            } else {
                say("530", &[b"Please login with USER and PASS."])
            };
            if self.control.failed {
                return Ok(Event::Gone);
            }
            self.reply(&answer)?;
        }
    }

    /// A name for the log, from the root of the session on.
    pub(crate) fn whole(&self, name: &[u8]) -> Vec<u8> {
        let here = env::current_dir().unwrap_or_default();
        here.join(path(name)).into_os_string().into_encoded_bytes()
    }
    /// Log what was done to a file, when -l was given twice.
    pub(crate) fn note(&self, what: &str, name: &[u8], after: &[u8]) {
        if self.options.logging > 1 {
            self.log
                .info(&[what.as_bytes(), b" ", &self.whole(name), after].concat());
        }
    }

    fn serve(
        &mut self,
        verb: &'static str,
        text: &[u8],
        restart: Option<u64>,
        rename: Option<Vec<u8>>,
    ) -> io::Result<Reply> {
        let own = untilde(text, &self.place);
        let file = path(&own);
        Ok(match verb {
            "TYPE" => self.set_type(text),
            "MODE" if text.eq_ignore_ascii_case(b"S") => say("200", &[b"MODE S ok."]),
            "MODE" => say("502", &[b"Unimplemented MODE type."]),
            "STRU" if text.eq_ignore_ascii_case(b"F") => say("200", &[b"STRU F ok."]),
            "STRU" => say("504", &[b"Unimplemented STRU type."]),
            "ALLO" => say("202", &[b"ALLO command ignored."]),
            "NOOP" => say("200", &[b"NOOP command successful."]),
            "SYST" => {
                let mut text = b"UNIX Type: L8".to_vec();
                if let (false, Ok(fields)) = (self.options.quiet, bu_sys::system_fields()) {
                    text.extend(b" Version: ");
                    text.extend(fields[0].as_encoded_bytes());
                    text.push(b' ');
                    text.extend(fields[2].as_encoded_bytes());
                }
                say("215", &[&text])
            }
            "HELP" => {
                let (first, rest) = split(text);
                if first.eq_ignore_ascii_case(b"SITE") {
                    commands::help(SITE, "SITE ", rest)
                } else {
                    commands::help(COMMANDS, "", Some(text))
                }
            }
            "FEAT" => format!(
                "211- Supported extensions:\r\n MDTM\r\n SIZE\r\n REST STREAM\r\n EPRT\r\n EPSV\r\n \
                 LPRT\r\n LPSV\r\n MLST {}\r\n211 End\r\n",
                self.show_facts("*")
            )
            .into_bytes(),
            "OPTS" => self.set_options(text),
            "REST" => match decimal(text) {
                Some(at) => {
                    self.restart = Some(at);
                    let at = at.to_string();
                    let next = b". Send STORE or RETRIEVE to initiate transfer.";
                    say("350", &[b"Restarting at ", at.as_bytes(), next])
                }
                None => say("501", &[b"The offset has to be a number."]),
            },
            "ABOR" => {
                self.channel = None;
                say("225", &[b"ABOR command successful."])
            }
            "STAT" if text.is_empty() => self.status()?,
            "STAT" => {
                self.reply(&[b"211- status of ", text, b":\r\n"].concat())?;
                let mut lost = None;
                let mut out = io::BufWriter::with_capacity(
                    65536,
                    Between {
                        session: self,
                        part: Vec::new(),
                        lost: &mut lost,
                    },
                );
                let listed = super::listing::Ls::new(true, &self.zone, &self.place)
                    .run(text, &mut out)
                    .and_then(|()| out.flush());
                drop(out);
                let mut last = Vec::new();
                match (lost, listed) {
                    (Some(e), _) => return Err(e),
                    (None, Err(e)) => last.extend(refuse("  ", text, &e)),
                    (None, Ok(())) => (),
                }
                last.extend(b"211 End of Status\r\n");
                last
            }
            "SITE" => self.site(text),
            "PWD" | "XPWD" => match env::current_dir() {
                Ok(here) => quoted(here.as_os_str().as_bytes(), b" is current directory."),
                Err(e) => refuse("550", b"PWD", &e),
            },
            "CWD" | "XCWD" | "CDUP" | "XCUP" => {
                let to = match verb {
                    "CDUP" | "XCUP" => Path::new(".."),
                    _ if text.is_empty() => &self.place.home,
                    _ => file,
                };
                match env::set_current_dir(to) {
                    Ok(()) => say("250", &[b"CWD command successful."]),
                    Err(e) => refuse("550", &own, &e),
                }
            }
            "MKD" | "XMKD" => {
                self.note("mkdir", &own, b"");
                match fs::create_dir(file) {
                    Ok(()) => quoted(&self.whole(&own), b" new directory created."),
                    Err(e) => refuse("550", text, &e),
                }
            }
            "RMD" | "XRMD" => {
                self.note("rmdir", &own, b"");
                match fs::remove_dir(file) {
                    Ok(()) => say("250", &[b"RMD command successful."]),
                    Err(e) => refuse("550", text, &e),
                }
            }
            "DELE" => {
                self.note("delete", &own, b"");
                let done = match fs::symlink_metadata(file) {
                    Ok(meta) if meta.is_dir() => fs::remove_dir(file),
                    Ok(_) => fs::remove_file(file),
                    Err(e) => Err(e),
                };
                match done {
                    Ok(()) => say("250", &[b"DELE command successful."]),
                    Err(e) => refuse("550", text, &e),
                }
            }
            "RNFR" => match fs::symlink_metadata(file) {
                Ok(_) => {
                    self.rename = Some(own);
                    say("350", &[b"File exists, ready for destination name"])
                }
                Err(e) => refuse("550", text, &e),
            },
            "RNTO" => {
                let Some(from) = rename else {
                    return Ok(say("503", &[b"Bad sequence of commands."]));
                };
                self.note("rename", &from, &[b" ", &self.whole(&own)[..]].concat());
                match fs::rename(path(&from), file) {
                    Ok(()) => say("250", &[b"RNTO command successful."]),
                    Err(e) => refuse("550", b"rename", &e),
                }
            }
            "SIZE" | "MDTM" => match fs::metadata(file) {
                Err(e) => refuse("550", text, &e),
                Ok(meta) if !meta.is_file() => say("550", &[text, b": not a plain file."]),
                Ok(meta) if verb == "MDTM" => say("213", &[stamp(&meta).as_bytes()]),
                Ok(meta) => match transfer::size(file, &meta, self.kind) {
                    Ok(size) => say("213", &[size.to_string().as_bytes()]),
                    Err(e) => refuse("550", text, &e),
                },
            },
            "MLST" => {
                let file = if text.is_empty() { Path::new(".") } else { file };
                match fs::metadata(file).or_else(|_| fs::symlink_metadata(file)) {
                    Ok(meta) => {
                        let name = self.whole(file.as_os_str().as_bytes());
                        let mut reply = b"250- Listing\r\n ".to_vec();
                        self.describe(&meta, &name, &mut reply);
                        reply.extend(b"250 End\r\n");
                        reply
                    }
                    Err(e) => refuse("550", text, &e),
                }
            }
            "PORT" | "EPRT" | "LPRT" | "PASV" | "LPSV" if self.epsv_only => {
                say("501", &[b"Only EPSV is allowed after EPSV ALL."])
            }
            "PORT" | "EPRT" | "LPRT" => self.active(verb, text),
            "PASV" | "LPSV" | "EPSV" => self.passive(verb, text),
            "RETR" => self.retrieve(text, &own, restart)?,
            "STOR" | "STOU" | "APPE" => self.store(verb, text, &own, restart)?,
            "LIST" | "NLST" | "MLSD" => self.list(verb, text)?,
            _ => say("502", &[verb.as_bytes(), b" command not implemented."]),
        })
    }

    fn set_type(&mut self, text: &[u8]) -> Reply {
        let upper = text.to_ascii_uppercase();
        let (kind, detail) = split(&upper);
        let detail = detail.unwrap_or_default();
        match (kind, detail) {
            (b"A", b"" | b"N") => {
                self.kind = Kind::Ascii;
                say("200", &[b"Type set to A."])
            }
            (b"A", _) => say("504", &[b"Form must be N."]),
            (b"I", b"") => {
                self.kind = Kind::Image;
                say("200", &[b"Type set to I."])
            }
            (b"L", b"8") => {
                self.kind = Kind::Local;
                say("200", &[b"Type set to L (byte size 8)."])
            }
            (b"L", _) => say("504", &[b"Byte size must be 8."]),
            _ => say("504", &[b"Type ", &upper, b" not implemented."]),
        }
    }

    fn show_facts(&self, mark: &str) -> String {
        ["Type", "Size", "Modify"]
            .iter()
            .zip(self.facts)
            .map(|(name, on)| format!("{name}{};", if on { mark } else { "" }))
            .collect()
    }

    /// RFC 3659 §7.9: a client can choose its facts, and nothing else.
    fn set_options(&mut self, text: &[u8]) -> Reply {
        let (name, wanted) = split(text);
        if !name.eq_ignore_ascii_case(b"MLST") {
            return say("501", &[b"No options are available."]);
        }
        let wanted = wanted.unwrap_or_default().to_ascii_lowercase();
        let has = |name: &[u8]| wanted.split(|&b| b == b';').any(|fact| fact == name);
        self.facts = [has(b"type"), has(b"size"), has(b"modify")];
        let chosen = ["Type;", "Size;", "Modify;"];
        let chosen = chosen.iter().zip(self.facts).filter(|(_, on)| *on);
        let chosen = chosen.map(|(name, _)| *name).collect::<String>();
        say(
            "200",
            &[format!("MLST OPTS {chosen}").trim_end().as_bytes()],
        )
    }

    /// The line of MLST and MLSD for one file.
    pub(crate) fn describe(&self, meta: &Metadata, name: &[u8], out: &mut Vec<u8>) {
        let [kind, size, modify] = self.facts;
        let mut facts = String::new();
        if kind {
            facts += if meta.is_dir() {
                "Type=dir;"
            } else {
                "Type=file;"
            };
        }
        if size && !meta.is_dir() {
            facts += &format!("Size={};", meta.len());
        }
        if modify {
            facts += &format!("Modify={};", stamp(meta));
        }
        out.extend(facts.as_bytes());
        out.push(b' ');
        out.extend(name);
        out.extend(b"\r\n");
    }

    fn site(&mut self, text: &[u8]) -> Reply {
        let (verb, rest) = split(text);
        let rest = rest.unwrap_or_default();
        let Some(entry) = commands::find(SITE, verb) else {
            return say("500", &[b"'SITE ", text, b"': command not recognized"]);
        };
        match entry.name {
            "HELP" => commands::help(SITE, "SITE ", Some(rest)),
            "UMASK" if rest.is_empty() => {
                let mask = format!("Current UMASK is {:03o}", self.options.umask);
                say("200", &[mask.as_bytes()])
            }
            "UMASK" => match octal(rest) {
                None => say("501", &[b"Bad UMASK value"]),
                Some(mask) => {
                    bu_sys::replace_umask(mask);
                    let old = std::mem::replace(&mut self.options.umask, mask);
                    let set = format!("UMASK set to {mask:03o} (was {old:03o})");
                    say("200", &[set.as_bytes()])
                }
            },
            "IDLE" => {
                let most = self.options.longest.as_secs();
                let set = if rest.is_empty() {
                    let now = self.idle.as_secs();
                    format!("Current IDLE time limit is {now} seconds; max {most}")
                } else if let Some(limit) = decimal(rest).filter(|n| (30..=most).contains(n)) {
                    self.idle = Duration::from_secs(limit);
                    format!("Maximum IDLE time set to {limit} seconds")
                } else {
                    let limits = format!("must be between 30 and {most} seconds");
                    return say("501", &[b"Maximum IDLE time ", limits.as_bytes()]);
                };
                say("200", &[set.as_bytes()])
            }
            _ => {
                let (mode, name) = split(rest);
                let Some(name) = name.filter(|name| !name.is_empty()) else {
                    return say("500", &[b"'SITE ", text, b"': syntax error"]);
                };
                let Some(mode) = octal(mode) else {
                    return say("501", &[b"CHMOD: Mode value must be between 0 and 0777"]);
                };
                let own = untilde(name, &self.place);
                match fs::set_permissions(path(&own), fs::Permissions::from_mode(mode)) {
                    Ok(()) => say("200", &[b"CHMOD command successful."]),
                    Err(e) => refuse("550", name, &e),
                }
            }
        }
    }

    fn status(&self) -> io::Result<Reply> {
        let mut out = b"211- ".to_vec();
        out.extend(&self.host);
        out.extend(b" FTP server status:\r\n");
        if !self.options.quiet {
            write!(out, "     ftpd ({SOFTWARE})\r\n")?;
        }
        let ip = self.peer.ip().to_string();
        out.extend(b"     Connected to ");
        out.extend(&self.peer_name);
        if self.peer_name != ip.as_bytes() {
            write!(out, " ({ip})")?;
        }
        write!(
            out,
            "\r\n     Session timeout is {} seconds\r\n     ",
            self.idle.as_secs()
        )?;
        match &self.who {
            Who::Nobody => out.extend(b"Waiting for user name"),
            Who::Named => out.extend(b"Waiting for password"),
            Who::User(name) => write!(out, "Logged in as {name}")?,
            Who::Guest => out.extend(b"Logged in anonymously"),
        }
        let kind = match self.kind {
            Kind::Ascii => "ASCII, FORM: Nonprint",
            Kind::Image => "Image",
            Kind::Local => "Local 8",
        };
        write!(
            out,
            "\r\n     TYPE: {kind}; STRUcture: File; transfer MODE: Stream\r\n     "
        )?;
        match &self.channel {
            None => out.extend(b"No data connection"),
            Some(Channel::Active(to)) => match to {
                SocketAddr::V4(to) => write!(out, "PORT ({})", transfer::numbers((*to).into()))?,
                SocketAddr::V6(to) => write!(out, "EPRT (|2|{}|{}|)", to.ip(), to.port())?,
            },
            Some(Channel::Passive(listener)) => match listener.local_addr()? {
                at @ SocketAddr::V4(_) => {
                    write!(out, "in Passive mode ({})", transfer::numbers(at))?
                }
                at => write!(out, "in Passive mode (|||{}|)", at.port())?,
            },
        }
        out.extend(b"\r\n211 End of status\r\n");
        Ok(out)
    }
}

/// Lines of a list on their way into the middle of a reply.
struct Between<'a> {
    session: &'a Session,
    /// The start of a line whose end has not come.
    part: Vec<u8>,
    /// Why the client is gone.
    lost: &'a mut Option<io::Error>,
}
impl Write for Between<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // After an error, the buffer in front of this must not try again.
        if self.lost.is_some() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.part.extend(bytes);
        let whole = self.part.iter().rposition(|&b| b == b'\n');
        let rest = self.part.split_off(whole.map_or(0, |at| at + 1));
        let mut shown = Vec::with_capacity(self.part.len() + self.part.len() / 16);
        for line in self.part.split_inclusive(|&b| b == b'\n') {
            // RFC 959 §4.2. A line in between cannot start with a code.
            if line[0].is_ascii_digit() {
                shown.push(b' ');
            }
            shown.extend(line.strip_suffix(b"\n").unwrap_or(line));
            shown.extend(b"\r\n");
        }
        self.part = rest;
        if let Err(e) = self.session.reply(&shown) {
            *self.lost = Some(e);
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// RFC 959 appendix II: a quotation mark in the name of a directory is doubled.
fn quoted(name: &[u8], after: &[u8]) -> Reply {
    let mut shown = Vec::new();
    for &b in name {
        match b {
            b'"' => shown.extend(b"\"\""),
            // A line end would end the reply, so the name cannot be given as it is.
            b'\n' | b'\r' => shown.push(b'?'),
            _ => shown.push(b),
        }
    }
    say("257", &[b"\"", &shown, b"\"", after])
}
