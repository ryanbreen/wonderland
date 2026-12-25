//! util-linux wall(1).
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use bu_opt::{
    Arg::{Flag, Required},
    Spec,
};
use bu_utmp::{self as db, message as tty};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

/// The longest message from a file or standard input. Each byte of it can
/// become a row of 81 bytes, and the rows stay in memory until the end.
const LIMIT: u64 = 64 * 1024;

const HELP: &str = "[OPTION]... [MESSAGE... | FILE]
Send a notice to logged-in terminals. With no operands, read standard input.
  -n, --nobanner       Omit the sender heading when running as root
  -g, --group GROUP    Address members of a group by name or number
  -t, --timeout SEC    Limit each terminal write to SEC seconds (default 300)
  -h, -V               Show help or the release, respectively";

fn bounded(input: impl Read) -> io::Result<Vec<u8>> {
    let mut body = vec![];
    input.take(LIMIT + 1).read_to_end(&mut body)?;
    if body.len() as u64 > LIMIT {
        return Err(io::Error::other("the message is longer than 64 KiB"));
    }
    Ok(body)
}

fn message(words: &[&OsStr], elevated: bool, input: impl Read) -> io::Result<Vec<u8>> {
    match words {
        [] => bounded(input),
        [word] if Path::new(word).is_file() => {
            if elevated {
                return Err(io::Error::other(
                    "cannot read a file with elevated privileges",
                ));
            }
            bounded(File::open(word)?)
        }
        _ => Ok(words
            .iter()
            .map(|s| s.as_bytes())
            .collect::<Vec<_>>()
            .join(&b' ')),
    }
}

fn finish_row(out: &mut Vec<u8>, columns: usize) {
    out.resize(out.len() + 79 - columns, b' ');
    out.extend_from_slice(b"\r\n");
}

fn row(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut columns = 0;
    for (offset, unit) in bytes.unit_indices() {
        if unit.scalar() == Some('\t') {
            let next = (columns + 8) & !7;
            if next > 79 {
                finish_row(out, columns);
                columns = 0;
            } else {
                out.resize(out.len() + next - columns, b' ');
                columns = next;
            }
            continue;
        }
        let width = unit
            .scalar()
            .map(bu_locale::wcwidth)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(1);
        if columns + width > 79 {
            finish_row(out, columns);
            columns = 0;
        }
        out.extend_from_slice(&bytes[offset..offset + unit.width()]);
        columns += width;
    }
    finish_row(out, columns);
}

fn render(body: &[u8], quiet: bool, root: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if !quiet || !root {
        let (sender, line) = tty::sender();
        let date = db::date(&db::zone(), db::now(), "%a %b %e %H:%M:%S %Y");
        let title = [
            b"Broadcast message from ".as_slice(),
            &sender,
            b" (",
            &line,
            b") (",
            date.as_bytes(),
            b"):",
        ]
        .concat();
        // An empty row covers what stood on the line, and the bells end the heading.
        out.push(b'\r');
        row(&mut out, b"");
        row(&mut out, &title);
        let end = out.len() - 2;
        out.splice(end..end, *b"\x07\x07");
    }
    row(&mut out, b"");
    for line in body.split_inclusive(|&c| c == b'\n') {
        let text = tty::printable(line.strip_suffix(b"\n").unwrap_or(line));
        row(&mut out, &text);
    }
    row(&mut out, b"");
    out
}

fn group(text: &OsStr) -> Option<u32> {
    let name = text.as_bytes();
    bu_sys::identity::parse::id(name).or_else(|| bu_sys::accounts::Table::Groups.id_of(name))
}

fn member(user: &[u8], gid: u32) -> bool {
    bu_sys::accounts::user(user).is_some_and(|user| user.group_ids().contains(&gid))
}

fn writable(file: &impl AsFd, remaining: Duration) -> io::Result<bool> {
    #[cfg(not(target_os = "breenix"))]
    {
        let ms = remaining
            .as_nanos()
            .div_ceil(1_000_000)
            .min(i32::MAX as u128);
        bu_sys::terminal::poll_output(file.as_fd(), ms as i32)
    }
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::{
            io::{poll_events::POLLOUT, poll_ns, PollFd},
            Fd,
        };
        use std::os::fd::AsRawFd;
        let mut fds = [PollFd::new(
            Fd::from_raw(file.as_fd().as_raw_fd() as u64),
            POLLOUT,
        )];
        poll_ns(&mut fds, Some(remaining.as_nanos() as u64))
            .map_err(|libbreenix::error::Error::Os(e)| io::Error::from_raw_os_error(e as i32))?;
        Ok(fds[0].revents & POLLOUT != 0)
    }
}

/// Make one write that does not wait, and return the bytes still to send.
fn send_now<'a>(file: &mut impl Write, bytes: &'a [u8]) -> io::Result<&'a [u8]> {
    match file.write(bytes) {
        Ok(0) if !bytes.is_empty() => Err(io::ErrorKind::WriteZero.into()),
        Ok(n) => Ok(&bytes[n..]),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(bytes),
        Err(e) => Err(e),
    }
}

/// What one terminal has not accepted yet, and when its time is over.
struct Rest<'a, T> {
    file: T,
    bytes: &'a [u8],
    deadline: Instant,
}
impl<T: Write + AsFd> Rest<'_, T> {
    fn send(mut self) -> io::Result<()> {
        while !self.bytes.is_empty() {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || !writable(&self.file, remaining)? {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.bytes = send_now(&mut self.file, self.bytes)?;
        }
        Ok(())
    }
}

/// Send the rest to each terminal at the same time, then close it.
fn finish<T: Write + AsFd + Send>(rests: Vec<Rest<'_, T>>, errors: &mut Vec<io::Error>) {
    std::thread::scope(|scope| {
        let waits: Vec<_> = rests
            .into_iter()
            .map(|rest| scope.spawn(move || rest.send()))
            .collect();
        for wait in waits {
            errors.extend(wait.join().expect("a write does not panic").err());
        }
    });
}

/// Give each terminal one write as it opens, so a slow one does not delay the
/// next. Only those with bytes left stay open. When no descriptor is free,
/// finish them before opening more.
fn broadcast<T: Write + AsFd + Send>(
    records: &[db::Record],
    mut open: impl FnMut(&db::Record) -> io::Result<T>,
    bytes: &[u8],
    timeout: Duration,
) -> Vec<io::Error> {
    let full = |e: &io::Error| e.raw_os_error() == Some(bu_sys::errno::EMFILE);
    let mut errors = vec![];
    let mut rests = vec![];
    for record in records {
        let mut opened = open(record);
        if !rests.is_empty() && opened.as_ref().is_err_and(full) {
            finish(std::mem::take(&mut rests), &mut errors);
            opened = open(record);
        }
        let mut file = match opened {
            Ok(file) => file,
            Err(e) => {
                errors.extend(Some(e).filter(full));
                continue;
            }
        };
        let deadline = Instant::now() + timeout;
        match send_now(&mut file, bytes) {
            Ok([]) => (),
            Ok(bytes) => rests.push(Rest {
                file,
                bytes,
                deadline,
            }),
            Err(e) => errors.push(e),
        }
    }
    finish(rests, &mut errors);
    errors
}

/// Send these bytes as they are to every terminal that somebody has logged in on. A
/// terminal that does not take them is passed over after `timeout`.
pub fn send(bytes: &[u8], timeout: Duration) -> io::Result<()> {
    let mut records = db::current(None)?;
    records.retain(db::Record::active);
    broadcast(&records, writer, bytes, timeout);
    Ok(())
}

fn writer(record: &db::Record) -> io::Result<File> {
    tty::terminal(record, true).map(|(file, _)| file)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let (uid, euid) = bu_sys::user_ids();
    let elevated = uid != 0 && (uid != euid || bu_sys::real_gid() != bu_sys::effective_gid());
    run(
        &argv.skip(1).collect::<Vec<_>>(),
        io::stdin(),
        uid == 0,
        elevated,
        || db::current(None),
    )
}

fn run(
    args: &[OsString],
    input: impl Read,
    root: bool,
    elevated: bool,
    records: impl FnOnce() -> io::Result<Vec<db::Record>>,
) -> ExitCode {
    let mut status = ExitCode::SUCCESS;
    let result = db::cli::command(
        "wall",
        env!("CARGO_PKG_VERSION"),
        args,
        &[
            Spec::new("nobanner", Some('n'), Flag),
            Spec::new("timeout", Some('t'), Required),
            Spec::new("group", Some('g'), Required),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        HELP,
        |args| {
            let mut quiet = false;
            let mut seconds = 300;
            let mut groups = vec![];
            for opt in args.options {
                let value = opt.value.unwrap_or_default();
                match opt.name {
                    "nobanner" => quiet = true,
                    "timeout" => {
                        let Some(n) = db::cli::number::<u32>(value).ok().filter(|n| *n > 0) else {
                            bu_sys::messages().write_all(
                                &[
                                    b"wall: invalid timeout argument: ".as_slice(),
                                    value.as_bytes(),
                                    b"\n",
                                ]
                                .concat(),
                            )?;
                            status = ExitCode::FAILURE;
                            return Ok(());
                        };
                        seconds = n;
                    }
                    "group" => {
                        groups.push(group(value).ok_or_else(|| io::Error::other("unknown group"))?)
                    }
                    _ => unreachable!(),
                }
            }
            let body = message(&args.operands, elevated, input)?;
            let bytes = render(&body, quiet, root);
            let mut records = records()?;
            records.retain(|r| {
                r.active() && (groups.is_empty() || groups.iter().any(|&g| member(&r.user, g)))
            });
            let timeout = Duration::from_secs(seconds.into());
            for e in broadcast(&records, writer, &bytes, timeout) {
                writeln!(bu_sys::messages(), "wall: {}", bu_sys::errno::reason(&e))?;
            }
            Ok(())
        },
    );
    if result == ExitCode::SUCCESS {
        status
    } else {
        result
    }
}
