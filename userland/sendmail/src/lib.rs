//! One synchronous SMTP submission (RFC 5321), and the report to the sender
//! when the relay refuses a recipient (RFC 3464).
#![forbid(unsafe_code)]
mod message;
mod relay;
use message::{addresses, invalid};
use relay::{data_line, Relay, Reply};
use std::{
    cell::Cell,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufWriter, Seek, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    process::ExitCode,
    time::SystemTime,
};

const HELP: &str = "Usage: sendmail [-t] [-f ADDRESS] [-F NAME] [-B TYPE] [-bm] [-i] [-oOPTION]
                [RECIPIENT ...]
Submit standard input to SMTPHOST on SMTPPORT (default local relay, port 25).
  -t     include recipients from To, Cc, and Bcc fields
  -f, -r  select the return address for the envelope
  -F     give the sender's full name, for a message without a From field
  -B     send the body as 8BITMIME (default) or cut it to 7BIT
  -bm    submit one message, as without it
  -i, -oi  read through EOF, even across a single-dot line
  -oeX   on a refusal, mail a report (m, p, or w), do so and end with status 0
         (e), or only set the status (q)
  -odb, -odi, -om  deliver at once, as without them
Blind addresses are removed from the message. Body lines split at 998 bytes,
headers up to 64 KiB, and the envelope up to 1024 recipients.";

fn usage(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

struct Options {
    extract: bool,
    ignore_dot: bool,
    seven: bool,
    /// The letter of -oe.
    errors: u8,
    sender: Option<Vec<u8>>,
    name: Vec<u8>,
    recipients: Vec<Vec<u8>>,
}

/// The host's name as this system's addresses have it: the full name that
/// /etc/hosts gives for it, or the name itself.
fn host() -> io::Result<Vec<u8>> {
    let name = bu_sys::system_fields()?[1].as_bytes().to_vec();
    if name.is_empty() {
        return Err(invalid());
    }
    if name.contains(&b'.') {
        return Ok(name);
    }
    let hosts = std::fs::read("/etc/hosts").unwrap_or_default();
    let full = hosts.split(|b| *b == b'\n').find_map(|line| {
        let names: Vec<_> = bu_inet::fields(line).skip(1).collect();
        let ours = names.iter().any(|n| n.eq_ignore_ascii_case(&name));
        names
            .into_iter()
            .find(|n| ours && n.contains(&b'.') && !n.starts_with(b"localhost"))
    });
    Ok(full.map_or(name, <[u8]>::to_vec))
}

fn qualify(address: Vec<u8>, host: &[u8]) -> Vec<u8> {
    if address.is_empty() || address.contains(&b'@') {
        address
    } else {
        [&address[..], b"@", host].concat()
    }
}

/// A display name (RFC 5322, 3.4), in quotes where it needs them.
fn phrase(name: &[u8]) -> Vec<u8> {
    let name: Vec<u8> = name
        .iter()
        .map(|b| if b.is_ascii_control() { b' ' } else { *b })
        .collect();
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b" !#$%&'*+-/=?^_`{|}~".contains(b);
    if name.iter().all(plain) {
        return name;
    }
    let mut quoted = vec![b'"'];
    for b in name {
        if matches!(b, b'"' | b'\\') {
            quoted.push(b'\\');
        }
        quoted.push(b);
    }
    quoted.push(b'"');
    quoted
}

fn date() -> io::Result<String> {
    let failed = |e: bu_time::Error| io::Error::other(format!("the date: {e:?}"));
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let time = bu_time::Timestamp::new(now.try_into().unwrap_or(0), 0).map_err(failed)?;
    let zone = std::env::var("TZ").ok();
    bu_time::Zone::load(zone.as_deref())
        .unwrap_or_else(|_| bu_time::Zone::utc())
        .format(time, "%a, %d %b %Y %H:%M:%S %z")
        .map_err(failed)
}

/// Seven bits of each byte. One that would then end the line, and so let the text
/// speak to the relay or add a field, becomes a question mark.
fn seven(line: &[u8]) -> Vec<u8> {
    line.iter()
        .map(|&b| match b & 0x7f {
            0 | b'\n' | b'\r' if !b.is_ascii() => b'?',
            low => low,
        })
        .collect()
}

/// A file without a name, for what the relay took and may still refuse.
fn nameless() -> io::Result<File> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = std::env::temp_dir().join(format!("sendmail.{}.{stamp:x}", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

/// The way to the relay, with a copy for the report. Without room for the copy the
/// message still goes out.
struct Copying<'a> {
    out: &'a mut dyn Write,
    copy: &'a mut Option<BufWriter<File>>,
}
impl Write for Copying<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.out.write_all(data)?;
        if let Some(copy) = self.copy {
            if copy.write_all(data).is_err() {
                *self.copy = None;
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// The report to the sender. The whole message follows it, or the header if the
/// relay took the rest and no copy could be kept.
struct Report<'a> {
    host: &'a [u8],
    sender: &'a [u8],
    refused: &'a [(Vec<u8>, Reply)],
    whole: bool,
}
impl Report<'_> {
    fn write(
        &self,
        out: &mut dyn Write,
        message: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let boundary = format!("=_{stamp:x}.{:x}", std::process::id());
        let mut line = |parts: &[&[u8]]| data_line(out, &parts.concat());
        let date = date()?;
        line(&[b"Date: ", date.as_bytes()])?;
        line(&[
            b"From: Mail Delivery System <MAILER-DAEMON@",
            self.host,
            b">",
        ])?;
        line(&[b"To: ", self.sender])?;
        line(&[b"Subject: Undelivered mail returned to sender"])?;
        line(&[b"Auto-Submitted: auto-replied"])?;
        line(&[b"MIME-Version: 1.0"])?;
        line(&[b"Content-Type: multipart/report; report-type=delivery-status;"])?;
        line(&[b"\tboundary=\"", boundary.as_bytes(), b"\""])?;
        line(&[b"Content-Transfer-Encoding: 8bit"])?;
        line(&[])?;
        line(&[b"--", boundary.as_bytes()])?;
        line(&[])?;
        line(&[b"Your message was not delivered to these addresses:"])?;
        for (address, reply) in self.refused {
            line(&[])?;
            line(&[address])?;
            line(&[b"    ", reply.to_string().as_bytes()])?;
        }
        line(&[])?;
        line(&[b"--", boundary.as_bytes()])?;
        line(&[b"Content-Type: message/delivery-status"])?;
        line(&[])?;
        line(&[b"Reporting-MTA: dns; ", self.host])?;
        for (address, reply) in self.refused {
            line(&[])?;
            line(&[b"Final-Recipient: rfc822; ", address])?;
            line(&[b"Action: failed"])?;
            line(&[b"Status: ", reply.status().as_bytes()])?;
            line(&[b"Diagnostic-Code: smtp; ", reply.to_string().as_bytes()])?;
        }
        line(&[])?;
        line(&[b"--", boundary.as_bytes()])?;
        line(&[if self.whole {
            b"Content-Type: message/rfc822".as_slice()
        } else {
            b"Content-Type: text/rfc822-headers"
        }])?;
        line(&[b"Content-Transfer-Encoding: 8bit"])?;
        line(&[])?;
        message(out)?;
        data_line(out, b"")?;
        data_line(out, format!("--{boundary}--").as_bytes())
    }
}

fn options(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<Options>> {
    let mut set = Options {
        extract: false,
        ignore_dot: false,
        seven: false,
        errors: b'p',
        sender: None,
        name: Vec::new(),
        recipients: Vec::new(),
    };
    let mut options = true;
    while let Some(word) = args.next() {
        let bytes = word.as_bytes();
        if !options || !bytes.starts_with(b"-") {
            addresses(bytes, &mut set.recipients)?;
            continue;
        }
        match bytes {
            b"--version" => {
                writeln!(
                    io::stdout(),
                    "{}",
                    bu_diag::version_line("sendmail", env!("CARGO_PKG_VERSION"))
                )?;
                return Ok(None);
            }
            b"--help" => {
                println!("{HELP}");
                return Ok(None);
            }
            b"--" => {
                options = false;
                continue;
            }
            _ => {}
        }
        for (i, &flag) in bytes.iter().enumerate().skip(1) {
            if matches!(flag, b'B' | b'F' | b'b' | b'f' | b'o' | b'r') {
                let value = if i + 1 == bytes.len() {
                    let missing = || {
                        usage(format!(
                            "option requires an argument -- {}",
                            char::from(flag)
                        ))
                    };
                    args.next().ok_or_else(missing)?.as_bytes().to_vec()
                } else {
                    bytes[i + 1..].to_vec()
                };
                set.take(flag, value)?;
                break;
            }
            match flag {
                b't' => set.extract = true,
                b'i' => set.ignore_dot = true,
                _ => return Err(usage(HELP.into())),
            }
        }
    }
    Ok(Some(set))
}

impl Options {
    fn take(&mut self, flag: u8, value: Vec<u8>) -> io::Result<()> {
        match (flag, value.as_slice()) {
            (b'F', _) => self.name = value,
            (b'f' | b'r', _) => self.sender = Some(value),
            (b'B', kind) if kind.eq_ignore_ascii_case(b"8BITMIME") => self.seven = false,
            (b'B', kind) if kind.eq_ignore_ascii_case(b"7BIT") => self.seven = true,
            (b'B', kind) => {
                let kind = String::from_utf8_lossy(kind);
                return Err(usage(format!("Illegal body type {kind}")));
            }
            (b'b', b"m") | (b'o', b"m" | b"db" | b"di") => {}
            (b'o', b"i") => self.ignore_dot = true,
            (b'o', [b'e', how @ (b'e' | b'm' | b'p' | b'q' | b'w')]) => self.errors = *how,
            _ => {
                return Err(usage(format!(
                    "option -{}{} is not supported",
                    char::from(flag),
                    String::from_utf8_lossy(&value)
                )))
            }
        }
        Ok(())
    }
}

fn run(args: impl Iterator<Item = OsString>) -> io::Result<u8> {
    let Some(set) = options(args)? else {
        return Ok(0);
    };
    let host = host()?;
    let user = || {
        let account = bu_sys::owner_name(bu_sys::user_ids().0).ok_or_else(invalid)?;
        if account.is_empty() {
            return Err(invalid());
        }
        Ok(account.as_bytes().to_vec())
    };
    let sender = match set.sender {
        Some(address) => address,
        None => user()?,
    };
    let mut paths = Vec::new();
    addresses(&sender, &mut paths)?;
    if paths.len() != 1 && !sender.is_empty() && sender != b"<>" {
        return Err(invalid());
    }
    let sender = qualify(paths.pop().unwrap_or_default(), &host);
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut message = message::parse(&mut input, set.recipients, set.extract, set.ignore_dot)?;
    if !message.has(b"from") {
        let from = if sender.is_empty() {
            &[&user()?[..], b"@", &host].concat()
        } else {
            &sender
        };
        let from = if set.name.is_empty() {
            [b"From: ", &from[..]].concat()
        } else {
            let name = if set.seven {
                seven(&set.name)
            } else {
                set.name
            };
            [b"From: ", &phrase(&name)[..], b" <", from, b">"].concat()
        };
        message.headers.insert(0, from);
    }
    if !message.has(b"date") {
        let field = format!("Date: {}", date()?);
        message.headers.insert(0, field.into_bytes());
    }
    let mut recipients: Vec<Vec<u8>> = Vec::new();
    for address in std::mem::take(&mut message.recipients) {
        let address = qualify(address, &host);
        if !recipients.contains(&address) {
            recipients.push(address);
        }
    }
    let line = |out: &mut dyn Write, line: &[u8]| {
        if set.seven {
            data_line(out, &seven(line))
        } else {
            data_line(out, line)
        }
    };
    let header = |out: &mut dyn Write| {
        message
            .headers
            .iter()
            .try_for_each(|field| line(out, field))
    };
    let read = Cell::new(false);
    let mut whole = |out: &mut dyn Write| -> io::Result<()> {
        read.set(true);
        header(out)?;
        data_line(out, b"")?;
        if let Some(first) = &message.first {
            for chunk in first.chunks(998) {
                line(out, chunk)?;
            }
        }
        if !message.done {
            let mut continued = message.continued;
            while let Some(bytes) = message::line(&mut input, set.ignore_dot, &mut continued, 998)?
            {
                line(out, &bytes)?;
            }
        }
        Ok(())
    };
    let mut relay = Relay::open()?;
    let mut copy = None;
    let refused = relay.submit(&sender, &recipients, |out| {
        if set.errors != b'q' && !sender.is_empty() {
            copy = nameless().ok().map(BufWriter::new);
        }
        let copy = &mut copy;
        whole(&mut Copying { out, copy })
    })?;
    let Some((_, last)) = refused.last() else {
        relay.quit();
        return Ok(0);
    };
    let status = match last.code {
        // Whichever came last, a later attempt can still reach somebody.
        _ if refused.iter().any(|(_, reply)| reply.later()) => 75,
        550 | 551 | 553 if !last.text.starts_with("5.7.") => 67,
        _ => 69,
    };
    if set.errors == b'q' {
        relay.quit();
        return Ok(status);
    }
    let mut copy = copy
        .and_then(|copy| copy.into_inner().ok())
        .and_then(|mut file| file.rewind().ok().map(|()| file));
    let report = Report {
        host: &host,
        sender: &sender,
        refused: &refused,
        whole: copy.is_some() || !read.get(),
    };
    let told = !sender.is_empty()
        && relay.reset().is_ok()
        && relay
            .submit(b"", std::slice::from_ref(&sender), |out| {
                report.write(out, |out| match &mut copy {
                    Some(copy) => io::copy(copy, out).map(drop),
                    None if report.whole => whole(out),
                    None => header(out),
                })
            })
            .is_ok_and(|left| left.is_empty());
    if told {
        relay.quit();
        if report.whole {
            return Ok(if set.errors == b'e' { 0 } else { status });
        }
    }
    for (address, reply) in &refused {
        eprintln!(
            "sendmail: {}: relay returned {reply}",
            String::from_utf8_lossy(address).escape_debug()
        );
    }
    Ok(status)
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    match run(argv.skip(1)) {
        Ok(status) => ExitCode::from(status),
        Err(e) => {
            eprintln!("sendmail: {}", bu_diag::file_error(&e));
            ExitCode::from(match e.kind() {
                io::ErrorKind::InvalidInput => 64,
                io::ErrorKind::Other => 69,
                _ => 75,
            })
        }
    }
}
