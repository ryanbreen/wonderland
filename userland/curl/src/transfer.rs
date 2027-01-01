//! One transfer: its tries, its requests over HTTP, and what becomes of the
//! reply.
use super::{
    address::{self, Parts},
    body::{self, Body},
    connect, console, dict,
    door::{Door, Pass, Way, Ways},
    file,
    flow::{self, Flow},
    ftp, gopher, imap, ldap, login, message,
    meter::{self, Board, Look},
    mqtt,
    options::{Options, Output},
    output::{self, How, Sink, FULL},
    plan::Job,
    pop3,
    quic::Tended,
    reason,
    report::{unfolded, Report},
    request::{self, Ask},
    route, rtmp, rtsp,
    sample::{Case, Depth, Sample},
    services::{authority, Services},
    sign, smb, smtp, split, ssh,
    store::{self, Strict},
    telnet,
    tls::{self, Sessions},
    trace, ws, Error, Payload, Result, BAD,
};
use crate::connect::{
    failure, Again, Found, Line, Load, Place, Pool, Speech, HALT, OLDER, VERSIONS,
};
use crate::mux::Trunks;
use bu_http::{
    auth::Login,
    cookies::{Dialect, Jar},
    date, h2,
    url::{Scheme, Url},
    Malformed, Paced, Response, Undecoded,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant, SystemTime},
};

const DEFAULT_REDIRECTS: usize = 50;
/// A transfer that took too long. `fetch` writes the text with the numbers.
pub(crate) const TIME: Error = (28, "Operation timed out");
const RANGE: Error = (
    33,
    "HTTP server does not seem to support byte ranges. Cannot resume.",
);
/// The original asks for the wrong part of the body then.
const HEADED: Error = (
    36,
    "The file starts with the headers of -i, so its size does not tell where to resume",
);
pub(crate) const LARGE: Error = (63, "Maximum file size exceeded");
const GONE: Error = (
    65,
    "No other try is possible, as what went out before cannot be read again",
);
const STOPPED: Error = (
    42,
    "Transfer aborted due to critical error in another transfer",
);
pub(crate) const UNREAD: Error = (26, "Failed to open/read local data from file/application");

/// Seconds that can have a fraction, down to a millisecond. Zero is no limit. As in the
/// reference, what follows the number does not count.
pub(crate) fn duration(opt: Option<&[u8]>) -> Result<Option<Duration>> {
    let read = |text: &[u8]| {
        let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
        let mut end = digits(text);
        if text.get(end) == Some(&b'.') {
            end += 1 + digits(&text[end + 1..]);
        }
        let seconds = std::str::from_utf8(&text[..end]).ok()?.parse().ok()?;
        let whole = Duration::try_from_secs_f64(seconds).ok()?;
        u64::try_from(whole.as_millis()).ok()
    };
    let time = opt.map(|text| read(text).ok_or(BAD)).transpose()?;
    Ok(time.filter(|ms| *ms > 0).map(Duration::from_millis))
}
const CUT: Error = (18, "transfer closed with outstanding read data remaining");
pub(crate) fn transport(e: io::Error) -> Error {
    if let Some(large) = e.get_ref().and_then(|e| e.downcast_ref::<Large>()) {
        return message(LARGE.0, large.to_string());
    }
    if let Some(broken) = body::short(&e).or_else(|| super::shown::broken(&e)) {
        return broken;
    }
    if bu_http::Cut::is(&e) {
        return CUT;
    }
    if let Some(broken) = Malformed::of(&e) {
        return match broken {
            Malformed::Start => (1, "Unsupported HTTP/1 subversion in response"),
            Malformed::Version => (1, "Unsupported HTTP version in response"),
            Malformed::Later(own) => {
                message(8, format!("Version mismatch (from HTTP/1 to HTTP/{own})"))
            }
            Malformed::Status => (1, "Unsupported response code in HTTP response"),
            Malformed::Tail => (8, "Invalid status line"),
            Malformed::Long => (100, "A value or data field grew larger than allowed"),
            Malformed::Large(size) => message(
                56,
                format!("Too large response headers: {size} > {}", bu_http::HEADER),
            ),
            Malformed::Rows => message(
                100,
                format!("Too many response headers, {} is max", bu_http::ROWS),
            ),
            Malformed::Digits => (56, "chunk hex-length longer than 16"),
            Malformed::Beyond(size) => message(
                56,
                format!("invalid chunk size: '{}'", String::from_utf8_lossy(&size)),
            ),
            Malformed::Trailer => (43, "Invalid response header"),
            Malformed::Size(byte) => message(
                56,
                format!("chunk hex-length char not a hex digit: 0x{byte:x}"),
            ),
            Malformed::Chunk => (56, "Malformed encoding found in chunked-encoding"),
            Malformed::Colon => (8, "Header without colon"),
            Malformed::Null => (8, "Nul byte in header"),
            Malformed::Length => (8, "Invalid Content-Length: value"),
        };
    }
    if let Some(coded) = undecoded(&e) {
        let status = match coded {
            Undecoded::More => 23,
            Undecoded::Cut => 18,
            _ => 61,
        };
        return message(status, coded.to_string());
    }
    if let Some(slow) = connect::slow(&e) {
        return slow;
    }
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => TIME,
        io::ErrorKind::UnexpectedEof => (18, "partial file"),
        io::ErrorKind::ConnectionReset => (56, "Recv failure: Connection reset by peer"),
        // With --tcp-fastopen, the connection begins with the first data.
        io::ErrorKind::ConnectionRefused => (56, "Recv failure: Connection refused"),
        _ => (56, "failure receiving data"),
    }
}
/// What was wrong with the codings of a reply.
fn undecoded(e: &io::Error) -> Option<&Undecoded> {
    e.get_ref()?.downcast_ref()
}
pub(crate) fn sending(e: io::Error) -> Error {
    if let Some(broken) = body::short(&e).or_else(|| super::shown::broken(&e)) {
        return broken;
    }
    let refused = e.kind() == io::ErrorKind::ConnectionRefused;
    match transport(e) {
        error if refused || error.0 == TIME.0 => error,
        _ => (55, "Failed sending data"),
    }
}
/// The reference writes the escapes of a -G query in small letters.
pub(crate) fn lower_escapes(query: &mut [u8]) {
    for i in 0..query.len().saturating_sub(2) {
        if query[i] == b'%' && query[i + 1..i + 3].iter().all(u8::is_ascii_hexdigit) {
            query[i + 1..i + 3].make_ascii_lowercase();
        }
    }
}
pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

type Names = HashMap<(Vec<u8>, u16), Found>;
/// What all the transfers of the command share.
#[derive(Default)]
pub(crate) struct Shared {
    jar: Mutex<Option<Jar>>,
    strict: Mutex<Option<Strict>>,
    services: Mutex<Services>,
    names: Mutex<Names>,
    /// The files that `load` has read.
    loaded: Mutex<HashSet<(&'static str, Vec<u8>)>>,
    connections: AtomicU64,
    pub(crate) sessions: Arc<Sessions>,
    /// The connections of HTTP/2 and HTTP/3.
    pub(crate) trunks: Arc<Trunks>,
    /// An upload cannot be read, which ends the command.
    pub(crate) over: AtomicBool,
    /// Whether a transfer began, and whether one was left out.
    pub(crate) began: AtomicBool,
    pub(crate) skipped: AtomicBool,
    /// The transfers for --libcurl.
    pub(crate) sample: Sample,
}
pub(crate) fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Shared {
    /// What a request that is not a transfer of the user shares with them.
    pub(crate) fn beside(other: &Self) -> Self {
        Self {
            sessions: other.sessions.clone(),
            ..Self::default()
        }
    }
    pub(crate) fn names(&self) -> MutexGuard<'_, Names> {
        held(&self.names)
    }
    /// The number of a new connection.
    pub(crate) fn connection(&self) -> u64 {
        self.connections.fetch_add(1, Relaxed)
    }
    /// Read the files of -b, --hsts, and --alt-svc. A missing one is empty, as it is
    /// before the first run. Several operations around --next can name one file, which counts
    /// only once, since the servers have said more by the second time.
    pub(crate) fn load(&self, opts: &Options) {
        let first = |kind, name: &[u8]| {
            // Another spelling of the name is the same file.
            let path = std::fs::canonicalize(OsStr::from_bytes(name)).ok();
            let path = path.map_or(name.to_vec(), |path| path.into_os_string().into_vec());
            held(&self.loaded).insert((kind, path))
        };
        let mut jar = held(&self.jar);
        for name in opts.all("cookie").filter(|c| !c.contains(&b'=')) {
            let jar = jar.get_or_insert_with(|| Jar::new(Dialect::Curl));
            // The cookies that end with the session, which have the time 0, can be left for
            // an operation without -j. Those of a server are newer by then.
            let lasting = first("cookie", name);
            let session = !opts.has("junk-session-cookies") && first("session cookie", name);
            if !lasting && !session {
                continue;
            }
            let text = read(name).ok();
            let text = text.as_ref().and_then(|(text, _)| text.whole().ok());
            let text = text.unwrap_or_default();
            let ends = |line: &&[u8]| Jar::ends(line);
            let lines = text.split_inclusive(|b| *b == b'\n');
            let kept = lines.filter(|line| if ends(line) { session } else { lasting });
            let kept: Vec<_> = kept.collect();
            match lasting {
                true => jar.load(&kept.concat(), now()),
                false => jar.add(&kept.concat(), now()),
            }
        }
        if opts.has("cookie-jar") {
            jar.get_or_insert_with(|| Jar::new(Dialect::Curl));
        }
        for name in opts.all("hsts") {
            let mut strict = held(&self.strict);
            let strict = strict.get_or_insert_default();
            if first("hsts", name) {
                strict.load(&std::fs::read(OsStr::from_bytes(name)).unwrap_or_default());
            }
        }
        if let Some(name) = opts.get("alt-svc").filter(|name| first("alt-svc", name)) {
            let text = std::fs::read(OsStr::from_bytes(name)).unwrap_or_default();
            held(&self.services).load(&text);
        }
    }
    /// Write the files of -c, --hsts, and --alt-svc after each transfer, as one that takes long
    /// or never ends can follow. A failure is only a warning, and one is enough.
    pub(crate) fn save(&self, opts: &Options) {
        let unsaved = |what: &str, name: &[u8], done: io::Result<()>| {
            if let Err(error) = done {
                if held(&self.loaded).insert(("unsaved", name.to_vec())) {
                    unsaved(what, name, &error);
                }
            }
        };
        if let (Some(name), Some(jar)) = (opts.get("cookie-jar"), &*held(&self.jar)) {
            let mut text = b"# Netscape HTTP Cookie File\n\
                  # https://curl.se/docs/http-cookies.html\n\
                  # This file was generated by curl (Wonderland)! Edit at your own risk.\n\n"
                .to_vec();
            text.extend(jar.lines(true, now()));
            let done = if name == b"-" {
                output::Page::now().write_all(&text)
            } else {
                store::replace(name, &text)
            };
            unsaved("cookies in ", name, done);
        }
        if let Some(strict) = &*held(&self.strict) {
            for name in opts.all("hsts").filter(|name| !name.is_empty()) {
                let done = store::replace(name, strict.text(now()).as_ref());
                unsaved("", name, done);
            }
        }
        if let Some(name) = opts.get("alt-svc").filter(|name| !name.is_empty()) {
            // As above, no one else can write a newer text before this one is in the file.
            let services = held(&self.services);
            let done = store::replace(name, services.text(now()).as_ref());
            unsaved("", name, done);
        }
    }
}
fn unsaved(what: &str, name: &[u8], error: &io::Error) {
    let (name, why) = (String::from_utf8_lossy(name), reason(error));
    console::warn(&format!("failed to save {what}{name}: {why}"));
}

/// The bytes of a file, or of standard input for "-" and ".", and whether their
/// count is known before they are read. That of a pipe is not. The original sends
/// a directory as an empty body.
fn read(name: &[u8]) -> io::Result<(Body, bool)> {
    let named = !matches!(name, b"-" | b".");
    let file = match named {
        true => File::open(OsStr::from_bytes(name))?,
        false => io::stdin().as_fd().try_clone_to_owned()?.into(),
    };
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    match named && meta.is_file() {
        true => Ok((Body::of(file)?, true)),
        false => Ok((Body::flowing(Flow::new(file)), false)),
    }
}

/// Whether a transfer shows how far it is.
pub(crate) fn metered(job: &Job) -> bool {
    let named = match job.output {
        Some(Output::File(name)) => name != b"-",
        Some(Output::Remote) => true,
        None => false,
    };
    let quiet = console::silenced() || job.plan.opts.lacks("progress-meter");
    !quiet && (named || job.upload.is_some() || !io::stdout().is_terminal())
}

/// Make one transfer, trying again as --retry allows. The result is its
/// status, and the user knows about any error.
pub(crate) fn fetch(job: &Job, shared: &Shared, pool: &mut Pool, board: Option<&Board>) -> u8 {
    let opts = &job.plan.opts;
    trace::transfer(job.id);
    if HALT.is.load(Relaxed) {
        console::complain(STOPPED);
        return STOPPED.0;
    }
    let mut left = opts.number("retry").unwrap_or(0);
    let fixed = opts.number("retry-delay").filter(|n| *n > 0);
    let limit = opts.number("retry-max-time").filter(|n| *n > 0);
    let limit = limit.map(Duration::from_secs);
    let start = Instant::now();
    // Whether there is time for another try, and whether the server asks for a longer pause.
    let chance = |wait: Option<u64>| {
        // Whole milliseconds, as the reference counts them.
        let spent = Duration::from_millis(start.elapsed().as_millis() as u64);
        let asked = wait.map(|wait| spent.as_secs().saturating_add(wait));
        let late = asked.zip(limit);
        let late = late.is_some_and(|(at, limit)| at > limit.as_secs());
        (limit.is_none_or(|limit| spent < limit), late)
    };
    let mut pause = 1;
    let address = address::complete(opts, &job.url, job.upload.as_deref());
    let address = address.as_deref().map_err(|error| *error);
    let given = address.unwrap_or(&job.url);
    let mut info = Report::new(given);
    (info.number, info.id, info.since) = (job.number, job.id, job.since);
    let sample = |offset, depth, skips| {
        if let (Some(_), Ok(url)) = (opts.get("libcurl"), address) {
            let mut case = Case::new(&job.plan, url, job.upload.as_deref());
            (case.offset, case.depth) = (offset, depth);
            if skips {
                // The command did not look at the file of -T.
                case.size = 0;
            }
            case.metered = board.is_none() && metered(job);
            shared.sample.add(job.id, case);
        }
    };
    if !store::keeps_tag(opts) {
        shared.skipped.store(true, Relaxed);
        return 0;
    }
    let place = |offset| match offset {
        _ if job.upload.is_some() && opts.get("continue-at") == Some(b"-") => -1,
        Some(offset) => i64::try_from(offset).unwrap_or(i64::MAX),
        None => 0,
    };
    let ready = prepare(job).and_then(|ready| Ok((ready, job.body()?)));
    let (upload, mut sink, body) = match ready {
        Ok((Ready::Go(upload, sink), body)) => (upload, sink, body),
        Ok((Ready::Skip(name, offset), _)) => {
            sample(place(offset), Depth::Set, true);
            info.file = Some(name.into_encoded_bytes());
            if let Some(format) = &opts.format {
                let _ = info.write(format);
            }
            return 0;
        }
        Err(error) => {
            let unread = error == UNREAD && job.upload.is_some();
            let depth = match error {
                UNREAD if !unread => Depth::Began,
                UNREAD => Depth::Set,
                _ => Depth::Linked,
            };
            sample(0, depth, false);
            console::complain(error);
            shared.over.store(true, Relaxed);
            info.failure = Some(error);
            if let Some(format) = &opts.format {
                let _ = info.write(format);
            }
            return error.0;
        }
    };
    shared.began.store(true, Relaxed);
    let offset = match sink.how {
        How::Resume(offset) => Some(offset),
        _ => None,
    };
    sample(place(offset), Depth::Set, false);
    let body = upload.as_ref().or(body);
    let own = body.map_or(Ok(None), |body| converted(job, body, offset.unwrap_or(0)));
    let own = match own {
        Ok(own) => own,
        Err(error) => {
            console::complain(error);
            return error.0;
        }
    };
    let body = own.as_ref().or(body);
    if let Some(board) = board {
        meter::join(board);
    }
    trace::shown(sink.shown());
    loop {
        let mut this = Try {
            job,
            address,
            opts,
            shared,
            pool,
            sink: &mut sink,
            info: &mut info,
            body,
            put: upload.is_some(),
            alone: board.is_none(),
            deadline: None,
            away: false,
            more: &|wait| left > 0 && chance(wait) == (true, false),
        };
        shared.sample.run(job.id);
        let mut result = this.run();
        info.total = info.start.elapsed();
        if let Err(error) = &mut result {
            *error = match HALT.is.load(Relaxed) {
                true => STOPPED,
                false => timed(*error, &info),
            };
            // The reference tells no reason for these.
            let mute = [
                "",
                connect::LOST.1,
                ftp::LEVEL.1,
                tls::UNKNOWN.1,
                file::UNSENT.1,
                ssh::DENIED.1,
                ssh::UNTRUSTED.1,
                super::quic::SOCKET.1,
            ];
            let told = !mute.contains(&error.1) && *error != super::shown::RESET;
            let heard = std::mem::take(&mut info.heard);
            if error.0 != 0 && told && !info.ended && !heard {
                trace::info(error.1);
            }
            // The last row of the meter comes ahead of what becomes of the connection.
            if info.reached {
                meter::last();
            }
            if let Some(own) = info.connection.filter(|_| !info.ended) {
                let word = match error.0 {
                    5 | 6 => "shutting down",
                    _ if *error == file::UNSENT => "shutting down",
                    _ => "closing",
                };
                // As the reference tells it, a file that is not there has no connection.
                let id = match info.scheme {
                    Some("file") if error.0 == 37 => "-1".to_string(),
                    _ => own.to_string(),
                };
                // Over HTTP/2 and 3, the end of a stream leaves its connection as it is.
                match shared.trunks.state(own) {
                    Some((_, true)) => {}
                    Some((name, _)) => {
                        let name = String::from_utf8_lossy(&name);
                        trace::info(&format!("Connection #{id} to host {name} left intact"));
                    }
                    None => trace::info(&format!("{word} connection #{id}")),
                }
            }
        }
        let bar = meter::end(info.reached);
        let released = sink.release();
        let result = result.and(released);
        info.failure = result.err();
        if let Err(error) = result {
            console::complain(error);
        }
        if bar {
            console::say(b"\n");
        }
        // Another try would only meet the same end.
        let why = Some(()).filter(|()| left > 0 && info.failure != Some(STOPPED));
        let again = why.is_some() && transient(opts, &info).is_some();
        if let Some(method) = info.taken.as_ref().filter(|_| again) {
            // The original sends it again, and an order could be there twice then.
            let method = String::from_utf8_lossy(method);
            console::warn(&format!(
                "A server has accepted the {method} request, so there is no other try."
            ));
            break;
        }
        let spent = || body.is_some_and(|body| body.bytes.flow().is_some_and(Flow::spent));
        if why.is_some() && transient(opts, &info).is_some() && spent() {
            // The original sends an empty body then, which can replace the file at the server.
            console::complain(GONE);
            info.failure = Some(GONE);
            break;
        }
        if let Some(why) = why.and_then(|()| transient(opts, &info)) {
            // The server can ask for a longer pause, but not for a shorter one.
            let seconds = fixed.unwrap_or(pause).max(info.wait.unwrap_or(0));
            let wait = Duration::from_secs(seconds);
            let (in_time, late) = chance(info.wait);
            if in_time && late {
                console::warn(
                    "The Retry-After: time would make this command line exceed the \
                     maximum allowed time for retries.",
                );
            } else if in_time {
                let plural = if seconds == 1 { "" } else { "s" };
                let word = if left == 1 { "retry" } else { "retries" };
                console::warn(&format!(
                    "Problem {why}. Will retry in {seconds} second{plural}. {left} {word} left."
                ));
                if !HALT.pause(wait) {
                    console::complain(STOPPED);
                    info.failure = Some(STOPPED);
                    break;
                }
                // Each pause is twice the last, up to ten minutes.
                pause = (pause * 2).min(600);
                left -= 1;
                if let Err(error) = sink.again() {
                    console::complain(error);
                    info.failure = Some(error);
                    break;
                }
                let mut next = Report::new(given);
                (next.number, next.id) = (job.number, job.id);
                next.retries = info.retries + 1;
                info = next;
                continue;
            }
        }
        break;
    }
    if let Some(tag) = info.tag.as_ref().filter(|_| info.failure.is_none()) {
        if let Err(error) = store::save_tag(opts, tag) {
            console::complain(error);
            info.failure = Some(error);
        }
    }
    // A file closes before anyone looks at it.
    let name = sink.close();
    if let Some(name) = &name {
        if info.failure.is_some() && opts.has("remove-on-error") && sink.made() {
            match std::fs::remove_file(name) {
                Ok(()) => console::note(&format!("Removed output file: {}", name.display())),
                Err(_) => console::warn(&format!("Failed removing: {}", name.display())),
            }
        } else {
            keep_time(opts, name, &info);
            if opts.has("xattr") && info.failure.is_none() {
                attributes(name, &info);
            }
        }
    }
    let shown = sink.name.as_ref().map(|name| name.as_bytes().to_vec());
    info.file = shown.filter(|_| sink.name.is_some());
    if let Some(format) = &opts.format {
        let _ = info.write(format);
    }
    info.failure.map_or(0, |(code, _)| code)
}

enum Ready<'a> {
    /// Send this, and write there.
    Go(Option<Payload>, Sink<'a>),
    /// The file is there already, as --skip-existing wants. The number is the place
    /// where -C starts.
    Skip(OsString, Option<u64>),
}
fn prepare(job: &Job) -> Result<Ready<'_>> {
    let opts = &job.plan.opts;
    let mut resume = None;
    let name = match job.output {
        Some(Output::File(template)) => Some(job.name(template)).filter(|name| name != b"-"),
        Some(Output::Remote) => Some(remote(opts, &job.url)),
        None => None,
    };
    let own = job.output == Some(Output::Remote) && opts.has("remote-header-name");
    let within = |name: Vec<u8>| within(opts, &name);
    let name = name.map(within);
    if let Some(value) = opts.get("continue-at") {
        let length = || {
            let meta = std::fs::metadata(name.as_ref()?).ok()?;
            meta.is_file().then_some(meta.len())
        };
        resume = Some(match value {
            b"-" if job.upload.is_some() => 0,
            b"-" => length().unwrap_or(0),
            _ => opts.number("continue-at").unwrap_or(0),
        });
        let posts = [
            ("--data", opts.data.is_some() && !opts.has("get")),
            ("--form", opts.has("form") || opts.has("form-string")),
        ];
        let posts = posts.iter().find(|(_, given)| *given);
        if let Some((name, _)) = posts.filter(|_| resume > Some(0) && value != b"-") {
            console::detail(&format!("cannot mix --continue-at with {name}"));
            return Err((2, "Failed initialization"));
        }
    }
    if let Some(name) = name.as_ref().filter(|_| opts.has("skip-existing")) {
        if std::path::Path::new(name).exists() {
            let text = name.to_string_lossy();
            console::note(&format!("skips transfer, \"{text}\" exists locally"));
            return Ok(Ready::Skip(name.clone(), resume));
        }
    }
    let mut upload = None;
    if let Some(name) = &job.upload {
        // A conversation takes standard input as it comes.
        let live = telnet::talks(opts, &job.url) && telnet::typed(name);
        let found = match live {
            true => Ok((Vec::new().into(), false)),
            false => read(name),
        };
        let Ok((bytes, sized)) = found else {
            let name = String::from_utf8_lossy(name);
            console::say(format!("curl: cannot open '{name}'\n").as_bytes());
            console::hint();
            return Err(UNREAD);
        };
        upload = Some(Payload {
            bytes,
            kind: None,
            sized,
            asks: !sized,
        });
    }
    let how = match resume {
        Some(offset) => How::Resume(offset),
        None if opts.lacks("clobber") => How::New { next: true },
        None => How::Replace,
    };
    let guard = job.output.is_none();
    let mut sink = Sink::new(opts, name, guard, how);
    sink.waits = own;
    sink.exact = opts.get("continue-at") == Some(b"-") && upload.is_none();
    let begins = |name: &OsString| {
        let mut start = Vec::new();
        let file = File::open(name).ok()?;
        file.take(5).read_to_end(&mut start).ok()?;
        Some(bu_http::starts(&start))
    };
    sink.headed = resume > Some(0)
        && sink.exact
        && opts.has("include")
        && sink.name.as_ref().and_then(begins) == Some(true);
    Ok(Ready::Go(upload, sink))
}
/// What --crlf and -B make of a body, or None if it goes out as it is. FTP and
/// TFTP have a way of their own for -B, and telnet takes every byte.
fn converted(job: &Job, body: &Payload, place: u64) -> Result<Option<Payload>> {
    let opts = &job.plan.opts;
    let text = opts.has("crlf");
    let scheme = Parts::read(Some(opts), &job.url).scheme;
    let web = [
        &b"http"[..],
        b"https",
        b"imap",
        b"imaps",
        b"scp",
        b"sftp",
        b"smtp",
        b"smtps",
    ];
    // A proxy that reads an address of FTP gets a request of HTTP for it.
    let read = || {
        let (_, url) = address::read(opts, &job.url).ok()?;
        Some(route::path(opts, &url).ok()?.reader().is_some())
    };
    let read = scheme == b"ftp" && read() == Some(true);
    let converts = if read || web.contains(&&scheme[..]) {
        text || opts.has("use-ascii")
    } else {
        text && job.upload.is_some() && scheme != b"telnet"
    };
    if !converts || body.bytes.is_empty() {
        return Ok(None);
    }
    if let Some(flow) = body.bytes.flow() {
        return Ok(Some(Payload {
            bytes: Body::flowing(flow.text()),
            kind: None,
            sized: false,
            asks: body.asks,
        }));
    }
    // -C counts the bytes of the file.
    let bytes = body.bytes.whole()?;
    let (before, rest) = bytes.split_at(bytes.len().min(place as usize));
    Ok(Some(Payload {
        bytes: [before, &flow::lines(rest, &mut 0)].concat().into(),
        kind: body.kind.clone(),
        sized: false,
        asks: body.asks,
    }))
}
fn within(opts: &Options, name: &[u8]) -> OsString {
    let name = OsStr::from_bytes(name);
    match opts.get("output-dir") {
        // A name that starts with a slash is below the directory too.
        Some(dir) => [OsStr::from_bytes(dir), "/".as_ref(), name]
            .into_iter()
            .collect(),
        None => name.to_owned(),
    }
}
/// The last part of the path of a URL, which names the file for -O.
fn remote(opts: &Options, text: &[u8]) -> Vec<u8> {
    let parts = Parts::read(Some(opts), text);
    let clean = match address::read(opts, text) {
        Ok((_, url)) if !opts.has("path-as-is") => url.path().to_vec(),
        _ => parts.path,
    };
    let last = |path: &[u8]| {
        let mut parts = path.rsplit(|b| matches!(b, b'/' | b'\\'));
        parts.find(|part| !part.is_empty()).map(<[u8]>::to_vec)
    };
    let part = last(&clean);
    match part.filter(|part| !matches!(&part[..], b"." | b"..")) {
        Some(part) => {
            // Letters outside ASCII are escapes in the request, but not in the name.
            let typed = last(split(split(text, b'#').0, b'?').0);
            let same = |typed: &Vec<u8>| bu_http::url::typed(typed) == part;
            typed.filter(same).unwrap_or(part)
        }
        None => {
            console::warn("No remote file name, uses \"curl_response\"");
            b"curl_response".to_vec()
        }
    }
}

/// Put the numbers into the text of a transfer that took too long.
fn timed(error: Error, info: &Report) -> Error {
    if error != TIME {
        return error;
    }
    let spent = info.start.elapsed().as_millis();
    if !info.reached {
        return message(
            28,
            format!("Resolving timed out after {spent} milliseconds"),
        );
    }
    let connects = !matches!(info.scheme, Some("tftp" | "file"));
    // The first connection is not there before its TLS is.
    let secure = matches!(
        info.scheme,
        Some(
            "https"
                | "ftps"
                | "gophers"
                | "imaps"
                | "ldaps"
                | "pop3s"
                | "rtmps"
                | "smbs"
                | "smtps"
                | "wss"
        )
    ) && !info.proxied;
    let half = info.connects == 1 && secure && info.secure.is_zero();
    let waits = (info.connects == 0 || half) && !info.waited;
    if connects && waits && info.asked == 0 {
        return message(
            28,
            format!("Connection timed out after {spent} milliseconds"),
        );
    }
    let size = match info.expected {
        Some(all) => format!("{} out of {all}", info.size),
        None => info.size.to_string(),
    };
    message(
        28,
        format!("Operation timed out after {spent} milliseconds with {size} bytes received"),
    )
}

/// Whether a web server that answers this can have another answer later.
fn busy(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 522 | 524)
}

/// Why another try could go better, or None when it could not.
fn transient(opts: &Options, info: &Report) -> Option<&'static str> {
    let ftp = matches!(info.scheme, Some("ftp" | "ftps"));
    let http = matches!(info.scheme, Some("http" | "https"));
    let code = info.failure.map(|(code, _)| code);
    match (code, info.status) {
        // A name server that did not know the name now can know it in a moment.
        (Some(5 | 6 | 28), _) => Some(": timeout"),
        (Some(7), _) if info.refused && opts.has("retry-connrefused") => {
            Some(": connection refused")
        }
        (_, status) if http && busy(status) => Some(": HTTP error"),
        (Some(_), 400..=499) if ftp => Some(": FTP error"),
        (Some(_), _) if opts.has("retry-all-errors") => Some("(retrying all errors)"),
        _ => None,
    }
}

/// Give a saved file the time that the server gave, for -R.
fn keep_time(opts: &Options, path: &OsStr, info: &Report) {
    let time = info
        .modified
        .filter(|_| opts.has("remote-time"))
        .and_then(|at| u64::try_from(at).ok())
        .and_then(|at| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(at)));
    if let Some(time) = time {
        let kept = File::options().append(true).open(path);
        if let Err(error) = kept.and_then(|file| file.set_modified(time)) {
            let (name, why) = (path.to_string_lossy(), reason(&error));
            let at = info.modified.unwrap_or(0);
            console::warn(&format!("Failed to set filetime {at} on '{name}': {why}"));
        }
    }
}
/// Say in the file where it came from, for --xattr.
fn attributes(path: &OsStr, info: &Report) {
    let parts = Parts::read(None, &info.effective);
    let clean = Parts {
        login: None,
        ..parts.clone()
    };
    let query = clean.query.as_ref();
    let query = query.map_or(Vec::new(), |query| [b"?", &query[..]].concat());
    let origin = clean.whole(&[&clean.path[..], &query].concat());
    let pairs = [
        ("user.mime_type", info.content_type.clone()),
        ("user.creator", Some(b"curl".to_vec())),
        ("user.xdg.origin.url", Some(origin)),
        ("user.xdg.referrer.url", info.referer.clone()),
    ];
    for (name, value) in pairs {
        let Some(value) = value else {
            continue;
        };
        let file = File::open(path);
        let set = file.and_then(|file| bu_sys::xattr::set(&file, name.as_bytes(), &value));
        if let Err(error) = set {
            let why = reason(&error);
            console::warn(&format!("Error setting extended attribute '{name}': {why}"));
            return;
        }
    }
}

/// What happens after the header of a reply, as -v shows it there.
#[derive(Default)]
pub(crate) struct Fate {
    /// Another request follows, so the body does not matter.
    pub(crate) over: bool,
    /// The body goes by, as the connection stays.
    pub(crate) passes: bool,
    /// The connection ends with the reply.
    pub(crate) closes: bool,
    /// The request had a body, whose size is not always known.
    pub(crate) body: Option<Option<u64>>,
    /// The status ends the transfer.
    pub(crate) fails: bool,
    /// The file is complete already.
    pub(crate) here: bool,
}

/// Seconds, or a date (RFC 9110 section 10.2.3).
fn retry_after(value: &[u8]) -> Option<u64> {
    let seconds = std::str::from_utf8(value).ok().and_then(|n| n.parse().ok());
    let until = || u64::try_from(date::parse(value)? - now()).ok();
    seconds.or_else(until).filter(|n| *n > 0)
}
/// How long the header field is that gives a name to the file.
fn offered_by(headers: &[u8]) -> usize {
    let mut lines = headers.split_inclusive(|b| *b == b'\n');
    let line = lines.find(|line| {
        let name = split(line, b':').0;
        name.eq_ignore_ascii_case(b"content-disposition")
    });
    line.map_or(0, <[u8]>::len)
}
/// Whether a server says that a file has no more than its first part, which is
/// already here.
fn complete(reply: &Response, offset: u64) -> bool {
    if reply.status == 416 {
        // A longer file has bytes that the server should have sent (RFC 9110 section 15.5.17).
        return !reply.headers(b"Content-Range").any(|field| {
            let total = split(field, b'/').1.trim_ascii();
            let digits = !total.is_empty() && total.iter().all(u8::is_ascii_digit);
            let total = std::str::from_utf8(total).ok().and_then(|n| n.parse().ok());
            // One that has no room in 64 bits is above it too.
            digits && total.is_none_or(|total: u64| total > offset)
        });
    }
    // All of it comes again, or an error of the same length.
    reply.status != 206 && reply.length() == Some(offset)
}
pub(crate) fn check_range(reply: &Response, offset: u64) -> Result<()> {
    let mut fields = reply.headers(b"Content-Range");
    let (unit, span) = split(fields.next().ok_or(RANGE)?, b' ');
    let (bounds, total) = split(span, b'/');
    let (start, end) = split(bounds, b'-');
    let number = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(RANGE)
    };
    if fields.next().is_some() || !unit.eq_ignore_ascii_case(b"bytes") {
        return Err(RANGE);
    }
    if reply.status == 416 && bounds == b"*" && total.iter().all(u8::is_ascii_digit) {
        return (number(total)? == offset).then_some(()).ok_or(RANGE);
    }
    let end = number(end)?;
    if reply.status != 206
        || number(start)? != offset
        || end < offset
        || (total != b"*" && end >= number(total)?)
        || reply.length().is_some_and(|len| len != end - offset + 1)
    {
        return Err(RANGE);
    }
    Ok(())
}

/// The most requests after the first one, whether a redirect or a login needs
/// them.
pub(crate) fn hops(opts: &Options) -> u64 {
    match opts.get("max-redirs") {
        None => DEFAULT_REDIRECTS as u64,
        Some(b"-1") => u64::MAX,
        Some(_) => opts.number("max-redirs").unwrap_or(0),
    }
}

/// One try of a transfer.
pub(crate) struct Try<'a, 'o> {
    pub(crate) job: &'a Job,
    /// The URL with all that the options add to it.
    address: Result<&'a [u8]>,
    pub(crate) opts: &'a Options,
    pub(crate) shared: &'a Shared,
    pub(crate) pool: &'a mut Pool,
    pub(crate) sink: &'a mut Sink<'o>,
    pub(crate) info: &'a mut Report,
    pub(crate) body: Option<&'a Payload>,
    /// Whether the body is an upload.
    pub(crate) put: bool,
    /// Whether the transfer has a meter of its own.
    alone: bool,
    pub(crate) deadline: Option<Instant>,
    /// A redirect led to another server than the one that the user named.
    pub(crate) away: bool,
    /// Whether another try follows this one, when the server asks for this pause.
    more: &'a dyn Fn(Option<u64>) -> bool,
}
impl Try<'_, '_> {
    /// The user and the password for a server.
    pub(crate) fn login(&self, url: &Url) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        match self.away {
            true => login::other(self.opts, url),
            false => login::find(self.opts, url),
        }
    }
    /// Whether the server gets what the user says about the first one, such as a
    /// token.
    pub(crate) fn trusted(&self) -> bool {
        !self.away || self.opts.has("location-trusted")
    }
    fn run(&mut self) -> Result<()> {
        let opts = self.opts;
        self.info.start = Instant::now();
        self.info.hop = self.info.start;
        let limit = duration(opts.get("max-time"))?;
        self.deadline = limit.and_then(|limit| self.info.start.checked_add(limit));
        if let Some(flow) = self.body.and_then(|body| body.bytes.flow()) {
            flow.limit(self.deadline);
        }
        if self.sink.headed {
            return Err(HEADED);
        }
        let text = self.address?;
        let parts = Parts::read(Some(opts), text);
        if parts.scheme == b"file" {
            route::permitted(opts, "file", false)?;
            self.info.scheme = Some("file");
            return file::fetch(self, &parts);
        }
        if parts.login.is_some() && opts.has("disallow-username-in-url") {
            let text = "URL rejected: Credentials was passed in the URL when prohibited";
            return Err((67, text));
        }
        let (parts, url) = address::read(opts, text)?;
        let name = String::from_utf8_lossy(&parts.scheme);
        let known = address::known(name.as_bytes()).map_or("http", |(name, _)| name);
        route::permitted(opts, known, false)?;
        self.info.scheme = Some(known);
        self.info.effective = parts.whole(&url.target);
        self.info.url = Some(url.clone());
        self.begin();
        connect::announce(opts);
        if known != "http" && known != "https" {
            // A .netrc file that is not there counts before any connection.
            self.login(&url)?;
        }
        match known {
            "http" | "https" => {
                self.job.plan.web.store(true, Relaxed);
                self.http(&parts, url)
            }
            _ => self.other(known, &url),
        }
    }
    /// Transfer with a protocol that is not HTTP.
    fn other(&mut self, name: &'static str, url: &Url) -> Result<()> {
        let opts = self.opts;
        // A server that cannot begin in the middle sends all of it. FTP, SFTP, and SMB
        // can, the original leaves nothing out with scp, and the others hold a
        // conversation, which has no start to leave out.
        let whole = !matches!(
            name,
            "ftp"
                | "ftps"
                | "ldap"
                | "ldaps"
                | "mqtt"
                | "rtsp"
                | "scp"
                | "sftp"
                | "smb"
                | "smbs"
                | "telnet"
                | "ws"
                | "wss"
        );
        self.sink.skip = match self.sink.how {
            How::Resume(offset) if whole && !self.put => offset,
            _ => 0,
        };
        match name {
            "dict" => dict::dict(self, url),
            "gopher" | "gophers" => gopher::gopher(self, url, name),
            "telnet" => telnet::telnet(self, url),
            "tftp" => ftp::tftp(self, url),
            "ftp" if route::path(opts, url)?.reader().is_some() => {
                let parts = Parts::read(Some(opts), &self.info.effective);
                self.http(&parts, url.clone())
            }
            "ftp" | "ftps" => ftp::ftp(self, url, name),
            "imap" | "imaps" => imap::imap(self, url, name),
            "ldap" | "ldaps" => ldap::ldap(self, url, name),
            "mqtt" => mqtt::mqtt(self, url),
            "pop3" | "pop3s" => pop3::pop3(self, url, name),
            "rtmp" | "rtmps" => rtmp::rtmp(self, url, name),
            "rtsp" => rtsp::rtsp(self, url),
            "scp" | "sftp" => ssh::ssh(self, url, name),
            "smb" | "smbs" => smb::smb(self, url, name),
            "ws" | "wss" => ws::ws(self, url, name),
            _ => smtp::smtp(self, url, name),
        }
    }
    /// Start the meter.
    pub(crate) fn begin(&mut self) {
        if !self.alone || !metered(self.job) {
            return;
        }
        let asks = self.put && self.opts.get("continue-at") == Some(b"-");
        let place = match self.sink.how {
            // The server knows the place.
            How::Resume(_) if asks => Some("-1".to_string()),
            How::Resume(offset @ 1..) => Some(offset.to_string()),
            _ => None,
        };
        let titled = self.info.retries == 0;
        if let Some(offset) = place.filter(|_| titled) {
            let text = format!("** Resuming transfer from byte position {offset}\n");
            console::say(text.as_bytes());
        }
        let look = match self.opts.has("progress-bar") {
            true => Look::Bar,
            false => Look::Table,
        };
        meter::begin(look, titled);
    }
    /// Whether --hsts turns a URL into one over HTTPS.
    fn secured(&self, url: &mut Url) -> bool {
        let strict = held(&self.shared.strict);
        let covers = strict.as_ref().is_some_and(|s| s.covers(&url.host, now()));
        if url.scheme != Scheme::Http || !covers {
            return false;
        }
        url.scheme = Scheme::Https;
        if let Some(bare) = url.authority.strip_suffix(b":80") {
            url.authority = bare.to_vec();
        }
        if url.port == 80 {
            url.port = 443;
        }
        true
    }

    /// Transfer with HTTP. That is also how a proxy gets a request for ftp, and
    /// then nothing here is about the web: no cookies, and no redirects.
    fn http(&mut self, parts: &Parts, mut url: Url) -> Result<()> {
        let opts = self.opts;
        let web = url.scheme != Scheme::Ftp;
        if self.secured(&mut url) {
            let shown = [b"https://", &url.authority[..], &url.target].concat();
            let shown = String::from_utf8_lossy(&shown).into_owned();
            trace::info(&format!(
                "Switched from HTTP to HTTPS due to HSTS => {shown}"
            ));
            self.info.effective = shown.into_bytes();
        }
        let origin = url.clone();
        let mut trusted = self.trusted();
        let mut near = trusted;
        let head = opts.has("head");
        let include = head || opts.has("include");
        let limit = hops(opts);
        let login = match self.away {
            true => login::strange(opts, &origin)?,
            false => login::login(opts, &origin)?,
        };
        if !web {
            url.login = login.as_ref().map(login::written);
        }
        let bearer = opts.has("oauth2-bearer");
        // A signature takes the place of every login.
        let signs = opts.has("aws-sigv4");
        // The login for the server of this request.
        let mut known = login.clone();
        let asked = |known: &Option<Login>| known.clone().filter(|_| !signs);
        let end = self.deadline;
        let mut door = Door::server(opts, &origin, asked(&known), trusted).until(end);
        // The login of a proxy that has to ask.
        let mut gate: Option<Door> = None;
        let mut speech = match web {
            true => Speech::read(opts),
            false => Speech::One,
        };
        let mut refusals = 0;
        // The kept connections that ended without a reply.
        let mut deaths = 0;
        let mut asks = true;
        let mut moves = false;
        let since = self.job.plan.since.filter(|_| web);
        let tag = request::tag(opts);
        let offset = match self.sink.how {
            How::Resume(offset) => offset,
            _ => 0,
        };
        let mut put = self.put;
        // An upload starts at the offset of -C.
        let all = self.body.map_or(0, |body| body.bytes.len());
        let own = match self.body {
            Some(body) if self.put && offset > 0 => Some(Payload {
                bytes: body.bytes.after(offset),
                kind: None,
                sized: body.sized,
                asks: body.asks,
            }),
            _ => None,
        };
        let mut body = own.as_ref().or(self.body);
        let (mut referer, auto) = match opts.get("referer") {
            Some(text) => match text.strip_suffix(b";auto") {
                Some(text) => (Some(text.to_vec()), true),
                None => (Some(text.to_vec()), false),
            },
            None => (None, false),
        };
        let mut waiting = Vec::new();
        loop {
            if HALT.is.load(Relaxed) {
                return Err(STOPPED);
            }
            self.info.url = Some(url.clone());
            self.info.scheme = Some(match web {
                true => address::word(url.scheme),
                false => "http",
            });
            let verb = opts.get("request").unwrap_or(if head {
                b"HEAD"
            } else if put {
                b"PUT"
            } else if body.is_some() {
                b"POST"
            } else {
                b"GET"
            });
            self.info.method = verb.to_vec();
            self.info.referer = referer.clone().filter(|text| !text.is_empty());
            let tls = url.scheme == Scheme::Https;
            let path = route::path(opts, &url)?;
            self.info.proxied = !path.proxies.is_empty();
            let mut place = Place::new(opts, &url, path, origin.allows(&url, false))?;
            // An HTTP/2 connection to the server itself goes on.
            let settled = self.shared.trunks.has(&place);
            let old = opts.last(&VERSIONS) == Some("http1.0");
            let turns = tls && opts.has("alt-svc") && !settled && !old;
            let mut spoken = speech;
            if turns && route::chosen(opts, &url)?.is_none() {
                let speech = match door.binds(&url) {
                    true => Speech::Old,
                    false => speech,
                };
                let instead = held(&self.shared.services).find(&url, speech, now());
                if let Some((instead, speech)) = instead {
                    place.turn(instead);
                    spoken = speech;
                }
            }
            let proxied = place.path.reader().is_some();
            let mut early = Vec::new();
            let kept = {
                let whose = door.owner(&url);
                let ntlm = Ways::proxy(opts).has(Way::Ntlm);
                self.pool.take(&place, whose.as_ref(), ntlm)
            };
            gate = gate.or_else(|| Some(place.path.reader()?.door(opts)?.until(end)));
            let binds = door.binds(&url) || gate.as_ref().is_some_and(|gate| gate.binds(&url));
            // Others can have such a connection for the same place.
            let (kept, maker) = match kept {
                None => {
                    let to = (&url, &place, spoken);
                    let ntlm = Ways::proxy(opts).has(Way::Ntlm);
                    Line::join(opts, self.shared, to, ntlm, self.deadline, self.info)?
                }
                kept => (kept, None),
            };
            if let Some(line) = kept.as_ref().filter(|line| binds && !line.old()) {
                trace::connection(line.id);
                trace::info("Forcing HTTP/1.1 for NTLM");
                speech = Speech::Old;
                kept.into_iter()
                    .for_each(|line| line.leave(false, self.pool));
                continue;
            }
            if binds {
                (speech, spoken) = (Speech::Old, Speech::Old);
            }
            let reused = kept.is_some();
            let mut line = match kept {
                Some(line) => {
                    trace::connection(line.id);
                    self.info.connection = Some(line.id);
                    let word = address::word(url.scheme);
                    let host = String::from_utf8_lossy(&line.name);
                    let kind = if self.info.proxied { "proxy" } else { "host" };
                    trace::info(&format!(
                        "Re-using existing {word}: connection with {kind} {host}"
                    ));
                    line
                }
                None => {
                    let opened = Line::open(
                        opts,
                        self.shared,
                        &url,
                        place,
                        spoken,
                        self.deadline,
                        &mut early,
                        self.info,
                    );
                    if opened.is_err() && !opts.has("suppress-connect-headers") {
                        // What a proxy said tells the reason.
                        self.early(&early, include)?;
                    }
                    opened?
                }
            };
            drop(maker);
            self.info.reached = true;
            line.settle(opts, self.deadline);
            (self.info.remote, self.info.local) = line.ends();
            if opts.has("suppress-connect-headers") {
                early.clear();
            }
            let cookies = {
                let jar = held(&self.shared.jar);
                let jar = jar.as_ref();
                let jar = jar.filter(|_| web && store::keeps_cookies(opts));
                jar.and_then(|jar| jar.field(&url, now()))
            };
            let tunneled = line.place.path.tunneled && !line.place.path.proxies.is_empty();
            let opens = door.opens(&line.login, &url);
            let gate = &mut gate.as_mut().filter(|_| proxied);
            let enters = gate.as_ref().is_some_and(|g| g.opens(&line.entry, &url));
            // A request that only opens a handshake has an empty body.
            let nothing = body.filter(|_| opens || enters);
            let nothing = nothing.map(|body| Payload {
                bytes: Vec::new().into(),
                kind: body.kind.clone().filter(|k| !k.starts_with(b"multipart/")),
                sized: true,
                asks: false,
            });
            let sends = nothing.as_ref().or(body);
            if let Some(body) = sends {
                let known = put && offset > 0 && body.bytes.flow().is_none();
                if known && offset >= all && nothing.is_none() {
                    let place = format!("Unable to resume from offset {offset}");
                    let done = (18, "File already completely uploaded");
                    if all > 0 {
                        trace::info(done.1);
                    }
                    trace::info(&place);
                    // Nothing went out over the connection.
                    line.leave(true, self.pool);
                    self.info.ended = true;
                    return Err(if all > 0 { done } else { message(26, place) });
                }
                let ready = body.bytes.begin();
                // That is told already.
                self.info.heard |= ready.is_err();
                ready?;
            }
            let covers = door.hashes() || gate.as_ref().is_some_and(|gate| gate.hashes());
            let bytes = request::hashed(sends, covers)?;
            // The digest covers the path alone, as the reference makes it.
            let what = (verb, &url.target[..], &bytes[..]);
            let entry = match gate {
                Some(gate) => gate.pass(&mut line.entry, &url, what)?,
                None => Pass::default(),
            };
            // As the reference does it, a token stands for a login without a
            // name and a secret.
            let none = (&b""[..], &b""[..]);
            let signer = known.as_ref().map(|own| (&own.user[..], &own.password[..]));
            let signer = signer.or((bearer && trusted).then_some(none));
            let goes = |name: &[u8], value: &[u8]| {
                request::goes(name, (trusted, near), tunneled)
                    && (line.old() || !h2::stays(name, value))
            };
            let place = (&url, &goes as &dyn Fn(&[u8], &[u8]) -> bool);
            let pass = match signer.filter(|_| signs) {
                Some(login) => sign::pass(opts, place, login, verb, sends, tag.as_deref(), now())?,
                None if signs => Pass::default(),
                None => door.pass(&mut line.login, &url, what)?,
            };
            if door.binds(&url) || door.signs(&url) {
                line.owner = door.owner(&url);
            }
            let ask = Ask {
                login: pass,
                entry,
                url: &url,
                trusted,
                near,
                proxy: line.place.path.reader(),
                tunneled,
                socket: None,
                upgrade: speech == Speech::Two && !tls && line.old() && !proxied,
                framed: !line.old(),
                verb,
                body: sends,
                withheld: nothing.is_some(),
                asks,
                offset,
                all,
                cookies,
                since,
                tag: tag.as_deref(),
                referer: referer.as_deref().filter(|text| !text.is_empty()),
                used: line.place.path.instead.as_ref().map(authority),
            };
            let (req, chunked) = request::build(opts, &ask)?;
            if trace::on() {
                self.identify(&req, known.is_some() && !door.waived());
            }
            let load = sends.map(|body| Load {
                bytes: &body.bytes,
                chunked,
                patience: request::expects(&req).then(|| request::patience(opts)),
            });
            if let Some(body) = sends.filter(|_| !chunked) {
                meter::upload(body.bytes.known());
            }
            let limits = (opts.size("limit-rate"), self.deadline);
            let mut headers = Vec::new();
            let shape = (head, opts.has("http0.9"));
            let reply = line.exchange(&req, load, shape, limits, &mut headers, self.info);
            let mut reply = match reply {
                Ok(reply) => reply,
                // As the reference does it, whatever the request asks for: once
                // when a kept connection ends, and up to five times when an
                // HTTP/2 server did not take the request.
                Err((Again::Silent, error)) if (reused || line.later()) && error != TIME => {
                    if deaths == 5 {
                        return Err((55, "Connection died, tried 5 times before giving up"));
                    }
                    deaths += 1;
                    trace::info(&format!(
                        "Connection died, retrying a fresh connect (retry count: {deaths})"
                    ));
                    line.leave(false, self.pool);
                    self.pool.0.clear();
                    continue;
                }
                Err((Again::Refused, _)) => {
                    if refusals == 5 {
                        return Err((56, "Connection died, tried 5 times before giving up"));
                    }
                    refusals += 1;
                    line.retire();
                    continue;
                }
                Err((Again::Moved, _)) => {
                    line.retire();
                    continue;
                }
                Err((_, (_, text))) if text.ends_with(OLDER) && speech != Speech::Old => {
                    speech = Speech::Old;
                    self.pool.0.clear();
                    continue;
                }
                Err((_, error)) => {
                    if !headers.is_empty() {
                        self.begun(&headers, &early, include)?;
                    }
                    return Err(error);
                }
            };
            let status = reply.status;
            self.note(&reply, &headers);
            self.info.wait = reply.header(b"retry-after").and_then(retry_after);
            if let Some(jar) = &mut *held(&self.shared.jar) {
                if store::keeps_cookies(opts) {
                    jar.store(&url, &reply, now(), |_| {});
                }
            }
            if tls && !opts.has("insecure") {
                if let Some(strict) = &mut *held(&self.shared.strict) {
                    strict.note(&url, &reply, now());
                }
            }
            if tls && opts.has("alt-svc") {
                held(&self.shared.services).note(&url, &reply, now());
            }
            if let Some(file) = &mut *held(&self.job.plan.dump) {
                let written = file
                    .write_all(&early)
                    .and_then(|()| file.write_all(&headers));
                let first = if early.is_empty() { &headers } else { &early };
                let written = written.and_then(|()| file.flush());
                written.map_err(|_| output::undumped(first))?;
            }
            let follows = web && (opts.has("location") || opts.has("location-trusted"));
            let moved = (300..400).contains(&status);
            let location = reply
                .header(b"location")
                .filter(|to| moved && !to.is_empty());
            let next = location.map(|location| address::onward(&url, location));
            if let Some(Ok(next)) = next.as_ref().filter(|_| !follows) {
                self.info.elsewhere = Some(target(next, location));
            }
            let next = next.filter(|_| follows);
            let mut again = false;
            let mut proven = Ok(());
            match status {
                401 if !signs => again = door.refused(&mut line.login, &url, &reply, reply.lasts()),
                _ => {
                    line.login.passed();
                    proven = proven.and(door.proven(&url, &reply));
                }
            }
            match (status, &mut *gate) {
                (407, Some(gate)) => {
                    again = gate.refused(&mut line.entry, &url, &reply, reply.lasts())
                }
                (_, gate) => {
                    line.entry.passed();
                    if let Some(gate) = gate {
                        proven = proven.and(gate.proven(&url, &reply));
                    }
                }
            }
            let gates = gate.as_mut().and_then(|gate| gate.failed.take());
            self.info.wrong = door.failed.take().or(gates);
            proven?;
            let refused = status == 417 && asks && request::expects(&req);
            // No one asks for the login, so the body is still to be sent.
            // Behind a proxy, the reference forgets it, so an empty one goes
            // out only once there.
            let unsent = nothing.is_some() && status < 300;
            if unsent && opens {
                door.waive();
            }
            if let Some(gate) = gate.as_mut().filter(|_| unsent && enters) {
                gate.waive();
            }
            let empty = body.is_some_and(|body| body.bytes.is_empty());
            let again = again || refused || unsent && (opens || !empty);
            let over = next.is_some() || again;
            let passes = over && (reply.lasts() && !line.stopped() || !line.old());
            let begun = offset > 0 && !put && !head;
            let here = begun && complete(&reply, offset);
            let fate = Fate {
                over,
                passes,
                closes: line.old() && !reply.lasts(),
                body: body.map(|body| body.bytes.known().filter(|_| !chunked)),
                fails: !over && status >= 400 && opts.has("fail") && !(here && status == 416),
                here: here && status == 416 && !over,
            };
            self.tell(&headers, &fate);
            if include {
                let text = [&early[..], &self.styled(&headers)].concat();
                // A file keeps what it holds until the last reply is there and
                // no error, and -J names the file only then.
                if self.sink.name.is_some() || self.sink.waits {
                    if waiting.len() + text.len() > DEFAULT_REDIRECTS * 65536 {
                        return Err((56, "redirect headers too large"));
                    }
                    waiting.extend(text);
                } else {
                    self.put(&text)?;
                }
            }
            // The next request can name this one as the page that it is from.
            let from = |moves: bool| {
                let own = Parts {
                    login: None,
                    fragment: None,
                    ..parts.clone()
                };
                match moves {
                    true => shown(&url),
                    false => own.whole(&url.target),
                }
            };
            if (again || next.is_some()) && self.info.hops == limit {
                self.info.elsewhere = next.and_then(|next| Some(target(&next.ok()?, location)));
                self.info.size = line.skip(reply, false).map_or(0, |(_, size)| size);
                return Err(message(47, format!("Maximum ({limit}) redirects followed")));
            }
            if again {
                asks = asks && !refused;
                if auto {
                    referer = Some(from(moves));
                }
                // The handshake is about the connection.
                let gate = gate.as_ref();
                let needed = door.binds(&url) || gate.is_some_and(|gate| gate.binds(&url));
                self.over(line, reply, body, needed)?;
                continue;
            }
            // A POST turns into a GET, and an upload does after a 303.
            let keeps = |put: bool| match status {
                301 => put || opts.has("post301"),
                302 => put || opts.has("post302"),
                303 => !put && opts.has("post303"),
                _ => true,
            };
            if let Some(name) = reply
                .header(b"location")
                .filter(|_| next.is_some())
                .and_then(address::absolute)
                .filter(|name| !matches!(&name[..], b"http" | b"https"))
            {
                let location = reply.header(b"location").unwrap_or_default().to_vec();
                let Some((name, _)) = address::known(&name) else {
                    let text =
                        "The redirect target URL could not be parsed: Unsupported URL scheme";
                    return Err((1, text));
                };
                let (parts, next) = match name {
                    "file" => (Parts::read(Some(opts), &location), url.clone()),
                    _ => {
                        address::beginning(&location)?;
                        address::read(opts, &location)?
                    }
                };
                // What drops the body for a web server does so here, now or at
                // an earlier redirect.
                if body.is_none() || !keeps(put) {
                    self.body = None;
                    self.put = false;
                }
                self.info.referer = auto.then(|| from(moves)).or(referer);
                self.info.effective = match name {
                    "file" => parts.whole(&parts.path),
                    _ => parts.whole(&next.target),
                };
                self.over(line, reply, self.body, false)?;
                route::permitted(opts, name, true)?;
                // Another protocol is another server, wherever it is.
                self.away = true;
                self.info.uploaded = 0;
                self.info.scheme = Some(name);
                self.info.expected = None;
                self.info.url = Some(next.clone());
                self.sink.before = waiting;
                if name == "file" {
                    return file::fetch(self, &parts);
                }
                return self.other(name, &next);
            }
            if let Some(next) = next {
                let mut next = next?;
                route::permitted(opts, address::word(next.scheme), true)?;
                self.secured(&mut next);
                trusted = opts.has("location-trusted") || origin.allows(&next, false);
                // Many a server sends its visitors to TLS, where the cookies are safer.
                let safer = origin.scheme == Scheme::Http && next.scheme == Scheme::Https;
                near = trusted || origin.host == next.host && safer && !self.away;
                if !url.allows(&next, false) {
                    known = if origin.allows(&next, false) {
                        login.clone()
                    } else {
                        login::beyond(opts, &next)?
                    };
                    door = Door::server(opts, &next, asked(&known), trusted).until(end);
                }
                if auto {
                    referer = Some(from(moves));
                }
                moves = true;
                url = next;
                self.info.effective = target(&url, location);
                if !keeps(put) {
                    body = None;
                    put = false;
                }
                door.turn();
                if let Some(gate) = gate {
                    gate.turn();
                }
                self.over(line, reply, body, false)?;
                continue;
            }

            let lasts = reply.lasts() || !line.old();
            let http_error = || {
                let text = format!("The requested URL returned error: {status}");
                Err(message(22, text))
            };
            // The body is there, so the connection stays, and only the end says it.
            let with_body = |info: &mut Report| {
                info.ended = true;
                http_error()
            };
            // The server of the page after a 303 cannot tell where an upload
            // goes on.
            if self.put && !put && !head && opts.get("continue-at") == Some(b"-") {
                return Err(RANGE);
            }
            if fate.fails {
                // The header goes to the file all the same. With -i, a file that holds something
                // stays instead, and with -I one that the next try can still bring.
                let last = !(busy(status) && (self.more)(self.info.wait));
                if !waiting.is_empty() && (head && last || !begun && !self.sink.harms()) {
                    self.put(&waiting)?;
                    self.sink.finish()?;
                }
                return http_error();
            }
            let offered = reply.disposition().filter(|_| self.sink.waits);
            if begun && offered.is_some() {
                // The first part is not in a file that only gets its name now.
                return Err(output::refused(offered_by(&headers)));
            }
            if here {
                self.sink.same()?;
                if status == 416 {
                    // What the server says about it counts, but goes nowhere.
                    if opts.has("ignore-content-length") {
                        reply.to_end();
                    }
                    self.copy(reply, &mut line, false)?;
                    let lasts = line.finish(lasts);
                    line.tally(self.info);
                    let lasts = lasts?;
                    line.over();
                    line.leave(lasts, self.pool);
                } else {
                    trace::info("The entire document is already downloaded");
                    self.info.expected = None;
                    let many = !line.old();
                    line.leave(many, self.pool);
                }
                self.sink.finish()?;
                return match status >= 400 && opts.has("fail-with-body") {
                    true => with_body(self.info),
                    false => Ok(()),
                };
            }
            if begun {
                check_range(&reply, offset)?;
            }
            let most = opts.size("max-filesize");
            if most
                .zip(self.info.expected)
                .is_some_and(|(most, length)| length > most)
            {
                return Err(LARGE);
            }
            let part = offset > 0 || opts.has("range");
            let old = since.is_some_and(|since| since.unwanted(status, self.info.modified, part));
            let unwanted = old || status == 304 && tag.is_some();
            // The next try can find that nothing changed, and the file is all there is then.
            let asked = since.is_some() || tag.is_some();
            if asked && busy(status) && (self.more)(self.info.wait) && self.sink.harms() {
                self.copy(reply, &mut line, false)?;
                let lasts = line.finish(lasts);
                line.tally(self.info);
                let lasts = lasts?;
                line.over();
                line.leave(lasts, self.pool);
                // The body can take so long that there is no next try.
                return match opts.has("fail-with-body") {
                    true => with_body(self.info),
                    false => Ok(()),
                };
            }
            // A server can ignore the date, or not know it for this resource. What a script asks
            // for with %{http_code} is the same either way. A 412 is an answer about the date.
            let ignored = old && !matches!(status, 304 | 412);
            if ignored {
                self.info.status = 304;
            }
            // A server also says that nothing changed to a header of the user.
            let nothing = unwanted || status == 304;
            if (200..400).contains(&status) {
                self.info.tag = store::take_tag(opts, &reply)?;
            }
            // -J takes the name the server gives, but replaces no file for it by itself.
            if self.sink.waits {
                self.sink.waits = false;
                if let Some(name) = offered {
                    // Some servers use the other quotation marks.
                    let inside = name.strip_prefix(b"'").and_then(|n| n.strip_suffix(b"'"));
                    let name = inside.filter(|n| !n.is_empty()).unwrap_or(&name);
                    self.sink.rename(within(opts, name));
                    if head || !nothing || !self.sink.harms() {
                        let opened = self.sink.open(offered_by(&headers));
                        opened.map_err(|_| self.sink.cause(FULL))?;
                    }
                }
            }
            if !waiting.is_empty() && (head || !nothing || !self.sink.harms()) {
                self.put(&waiting)?;
            }
            if unwanted && !head {
                trace::info("The requested document is not new enough");
                if ignored {
                    trace::info("Simulate an HTTP 304 response");
                }
                let many = !line.old();
                if !many {
                    // What is left of an upload still goes out.
                    let sent = line.finish(lasts);
                    line.tally(self.info);
                    sent?;
                }
                line.leave(many, self.pool);
                return if status >= 400 && opts.has("fail-with-body") {
                    with_body(self.info)
                } else {
                    // Leave the file that this one would have replaced.
                    Ok(())
                };
            }
            if head {
                self.sink.finish()?;
                if status == 101 && line.old() {
                    // The server speaks another protocol until the connection ends, so
                    // no other request can use it.
                    self.info.expected = None;
                    io::copy(&mut line, &mut io::sink()).map_err(failure)?;
                    return Err((52, "Empty reply from server"));
                }
                line.over();
                line.leave(lasts, self.pool);
            } else {
                if opts.has("ignore-content-length") {
                    reply.to_end();
                }
                let trailer = reply.trailer.clone();
                self.copy(reply, &mut line, true)?;
                let lasts = line.finish(lasts);
                line.tally(self.info);
                let lasts = lasts?;
                let mut trailer = trailer.take();
                trailer.extend(line.trailer());
                if !trailer.is_empty() && !opts.has("raw") {
                    trailer
                        .split_inclusive(|b| *b == b'\n')
                        .for_each(trace::answered);
                    if include {
                        self.put(&self.styled(&trailer))?;
                    }
                    if let Some(file) = &mut *held(&self.job.plan.dump) {
                        let written = file.write_all(&trailer);
                        written.map_err(|_| output::undumped(&trailer))?;
                    }
                }
                line.over();
                if !nothing {
                    self.sink.finish()?;
                }
                meter::last();
                line.leave(lasts, self.pool);
            }
            return if status >= 400 && opts.has("fail-with-body") {
                with_body(self.info)
            } else {
                Ok(())
            };
        }
    }

    /// Tell who the request says the user is.
    pub(crate) fn identify(&self, header: &[u8], known: bool) {
        let user = || {
            let own = self.info.url.as_ref();
            let own = own.and_then(|url| login::find(self.opts, url).ok()?);
            own.map_or(Vec::new(), |(user, _)| user)
        };
        for (name, whose) in [
            (&b"Authorization"[..], "Server"),
            (b"Proxy-Authorization", "Proxy"),
        ] {
            let value = header.split(|b| *b == b'\n').skip(1).find_map(|line| {
                let (own, value) = split(line, b':');
                own.eq_ignore_ascii_case(name).then(|| value.trim_ascii())
            });
            let digest = || Ways::server(self.opts).only() == Some(Way::Digest);
            // Digest is the way from the start, with an answer or without.
            let own = value.or((whose == "Server" && known && digest()).then_some(b"Digest"));
            let Some(value) = own else {
                continue;
            };
            let kind = String::from_utf8_lossy(split(value, b' ').0);
            let user = match (whose, &*kind) {
                ("Proxy", "Basic") | ("Server", "Basic") => {
                    let login = bu_http::auth::unbase64(split(value, b' ').1).unwrap_or_default();
                    split(&login, b':').0.to_vec()
                }
                ("Server", "Digest") if known => user(),
                ("Proxy", "Digest") => {
                    let own = self.opts.get("proxy-user").unwrap_or_default();
                    split(own, b':').0.to_vec()
                }
                ("Server", "Bearer") if self.opts.has("oauth2-bearer") => Vec::new(),
                // The user wrote the field.
                _ => continue,
            };
            let user = String::from_utf8_lossy(&user);
            trace::info(&format!("{whose} auth using {kind} with user '{user}'"));
        }
    }
    /// Take what a reply says about itself.
    pub(crate) fn note(&mut self, reply: &Response, headers: &[u8]) {
        let info = &mut *self.info;
        // As in the reference, a reply of HTTP/0.9 has neither.
        let old = reply.version == "0.9";
        info.status = if old { 0 } else { reply.status };
        let safe: [&[u8]; 4] = [b"GET", b"HEAD", b"OPTIONS", b"TRACE"];
        if (200..400).contains(&info.status) && !safe.contains(&&info.method[..]) {
            info.taken = Some(info.method.clone());
        }
        info.version = if old { "0" } else { reply.version };
        info.content_type = reply.header(b"content-type").map(<[u8]>::to_vec);
        info.modified = reply.header(b"last-modified").and_then(date::parse);
        info.answered += headers.len() as u64;
        info.elsewhere = None;
        info.expected = reply
            .length()
            .filter(|_| !self.opts.has("ignore-content-length"));
        // An earlier reply such as 100 ends at an empty line too.
        let start = connect::behind(headers.strip_suffix(b"\n").unwrap_or(headers));
        info.header = unfolded(&headers[start..]);
        let named = |line: &[u8]| {
            let (name, value) = split(line, b':');
            let own = name.eq_ignore_ascii_case(b"content-length");
            let value = std::str::from_utf8(value.trim_ascii()).ok();
            value.filter(|_| own)?.parse().ok()
        };
        let known = info.header.split(|b| *b == b'\n').find_map(named);
        let failing = info.status >= 400 && self.opts.has("fail");
        meter::expect(known.or(info.expected).filter(|_| !failing));
    }
    /// Show the interim replies of a server that said nothing more, or the start of a header
    /// that breaks off, as they are all that there is.
    fn begun(&mut self, headers: &[u8], early: &[u8], include: bool) -> Result<()> {
        let info = &mut *self.info;
        let last = connect::behind(&headers[..headers.len() - 1]);
        info.header = headers[last..].to_vec();
        let (version, status) = split(&info.header, b' ');
        info.version = match version {
            b"HTTP/3" => "3",
            b"HTTP/2" => "2",
            b"HTTP/1.0" => "1",
            _ => "1.1",
        };
        let status = status.get(..3);
        let status = status.and_then(|text| std::str::from_utf8(text).ok()?.parse().ok());
        info.status = status.unwrap_or(0);
        if let Some(Ok(own)) = bu_http::arrived(&info.header) {
            (info.version, info.status) = own;
        }
        info.answered += headers.len() as u64;
        self.tell(headers, &Fate::default());
        self.early(&[early, headers].concat(), include)
    }
    /// The same for what a proxy said when it opened no tunnel. Unlike in the reference, a
    /// file keeps what it holds, as this is not what the user asked for.
    fn early(&mut self, headers: &[u8], include: bool) -> Result<()> {
        if let Some(file) = &mut *held(&self.job.plan.dump) {
            let written = file.write_all(headers);
            written.map_err(|_| output::undumped(headers))?;
        }
        match include && !headers.is_empty() && !self.sink.waits && !self.sink.harms() {
            true => self.put(&self.styled(headers)),
            false => Ok(()),
        }
    }
    /// Show the header of a reply.
    pub(crate) fn tell(&mut self, headers: &[u8], fate: &Fate) {
        let wrong = self.info.wrong.take();
        if !trace::on() {
            return;
        }
        let old = self.info.version == "1" && !self.info.header.is_empty();
        let stopped = self.info.stopped;
        // What the next request means for the upload shows where the header asks for one: at
        // its Location, or at its end when it is about the login.
        let turns = || {
            let Some(size) = fate.body.filter(|_| fate.over) else {
                return;
            };
            let keeps = matches!(self.info.status, 307 | 308);
            if stopped.map_or(keeps, |bytes| bytes > 0) {
                trace::info("Need to rewind upload for next request");
            }
            if let Some(bytes) = stopped.filter(|_| !fate.closes) {
                let left = size.map(|size| size.saturating_sub(bytes).to_string());
                let left = left.unwrap_or("unknown amount of".into());
                trace::info(&format!("close instead of sending {left} more bytes"));
            }
        };
        let mut turned = false;
        let mut left = headers.len() - self.info.told;
        for line in headers[self.info.told..].split_inclusive(|b| *b == b'\n') {
            left -= line.len();
            let first = bu_http::starts(line);
            if first && old {
                trace::info("HTTP 1.0, assume close after body");
            }
            let (name, value) = split(line, b':');
            let value = value.trim_ascii_start();
            let asks = name.eq_ignore_ascii_case(b"www-authenticate")
                || name.eq_ignore_ascii_case(b"proxy-authenticate");
            // One field can have several challenges, and the note comes for each. The original
            // also counts the name of the login behind a comma in quotes.
            for part in value.split(|b| *b == b',').filter(|_| asks) {
                let part = part.trim_ascii();
                let same = |way: &&str| {
                    let word = part.get(..way.len());
                    word.is_some_and(|word| word.eq_ignore_ascii_case(way.as_bytes()))
                        && !part.get(way.len()).is_some_and(u8::is_ascii_alphanumeric)
                };
                super::door::complain(wrong.filter(same));
            }
            let moves = name.eq_ignore_ascii_case(b"location") && self.info.status < 400;
            if !turned && self.info.status != 417 && (moves || left == 0) {
                turned = true;
                turns();
            }
            let sent = |bytes: u64| match bytes {
                0 => "abort upload".to_string(),
                _ => format!("abort upload after having sent {bytes} bytes"),
            };
            match stopped.filter(|_| left == 0) {
                Some(0) if self.info.status == 417 => {
                    trace::info("Got HTTP failure 417 while waiting for a 100");
                    trace::info(&sent(0));
                }
                Some(1..) if fate.over => trace::info("Keep sending data to get tossed away"),
                Some(bytes) if !fate.over && !fate.closes && !fate.fails => {
                    trace::info("HTTP error before end of send, stop sending");
                    trace::info(&sent(bytes));
                }
                _ => {}
            }
            if fate.fails && left == 0 {
                let status = self.info.status;
                trace::info(&format!("The requested URL returned error: {status}"));
                self.info.heard = true;
            }
            if fate.here && left == 0 && self.info.expected.is_some() {
                trace::info("setting size while ignoring");
            }
            if fate.passes && line == b"\r\n" {
                trace::info("Ignoring the response-body");
                if self.info.expected.is_some() {
                    trace::info("setting size while ignoring");
                }
            }
            trace::answered(line);
            if let Some(bytes @ 1..) = stopped.filter(|_| left == 0 && fate.closes) {
                if !fate.over && !fate.fails {
                    trace::info("we are done reading and this is set to close, stop send");
                    trace::info(&sent(bytes));
                }
            }
        }
    }
    /// A header as a terminal shows it, with the names in bold.
    pub(crate) fn styled(&self, headers: &[u8]) -> Vec<u8> {
        if !self.sink.shown() || self.opts.lacks("styled-output") {
            return headers.to_vec();
        }
        let mut out = Vec::new();
        for line in headers.split_inclusive(|b| *b == b'\n') {
            let (name, value) = split(line, b':');
            if value.is_empty() || bu_http::starts(line) || line.starts_with(b"RTSP/") {
                out.extend(line);
            } else {
                out.extend([b"\x1b[1m", name, b"\x1b[0m:", value].concat());
            }
        }
        out
    }
    /// Write to the output.
    pub(crate) fn put(&mut self, text: &[u8]) -> Result<()> {
        let written = self.sink.write_all(text);
        written.map_err(|_| self.sink.cause(FULL))
    }
    /// End a request whose reply leads to another one with this body. `needed`
    /// tells that it has to use this connection.
    fn over(
        &mut self,
        mut line: Line,
        reply: Response,
        body: Option<&Payload>,
        needed: bool,
    ) -> Result<()> {
        let (lasts, _) = line.skip(reply, needed)?;
        line.tally(self.info);
        meter::turn();
        line.leave(lasts, self.pool);
        let ready = body.map_or(Ok(()), |body| body.bytes.begin());
        let shown = String::from_utf8_lossy(&self.info.effective);
        trace::info(&format!("Issue another request to this URL: '{shown}'"));
        if ready.is_err() {
            // That is told, and the connection is another transfer's now.
            self.info.ended = true;
        }
        ready?;
        self.info.hops += 1;
        self.info.redirect = self.info.start.elapsed();
        self.info.hop = Instant::now();
        Ok(())
    }
    /// Take the body of a reply. One that is not `wanted` goes nowhere.
    fn copy(&mut self, reply: Response, line: &mut Line, wanted: bool) -> Result<()> {
        let opts = self.opts;
        line.body();
        let length = reply.length();
        let raw = opts.has("raw");
        let decoded = opts.has("compressed") && !raw && wanted;
        let (kept, consumed) = (RefCell::default(), Cell::new(0));
        let rate = opts.size("limit-rate");
        let three = line.three().filter(|_| rate.is_some());
        let mut tap = Tap {
            line: &mut *line,
            kept: raw.then_some(&kept),
            count: &consumed,
            metered: decoded,
        };
        let written = Cell::new(0);
        let mut nowhere = io::sink();
        let out: &mut dyn Write = match wanted {
            true => &mut *self.sink,
            false => &mut nowhere,
        };
        let mut counted = Counted::new(out, opts, &written);
        counted.most = counted.most.filter(|_| wanted);
        counted.metered = !raw && !decoded;
        let tended = Tended {
            out: counted,
            three,
        };
        let mut paced = Paced::new(tended, rate, self.deadline)
            .since(self.info.start)
            .whole();
        let result = if raw {
            let mut body = reply.body(&mut tap);
            let mut held = vec![0; 1 << 16];
            loop {
                let n = match body.read(&mut held) {
                    Ok(n) => n,
                    Err(error) => break Err(error),
                };
                let text = kept.take();
                meter::got(text.len());
                if let Err(error) = paced.write_all(&text) {
                    break Err(error);
                }
                if n == 0 {
                    break Ok(consumed.get());
                }
            }
        } else {
            reply.copy_decoded(&mut tap, &mut paced, decoded, opts.has("tr-encoding"))
        };
        line.tally(self.info);
        let consumed = consumed.get();
        self.info.size = match &result {
            Ok(size) => *size,
            Err(e) if undecoded(e).is_some_and(|e| *e != Undecoded::Cut) => 0,
            Err(_) => length.map_or(written.get(), |all| consumed.min(all)),
        };
        result.map(drop).map_err(|error| {
            if HALT.is.load(Relaxed) {
                return STOPPED;
            }
            let cut = error.kind() == io::ErrorKind::UnexpectedEof;
            if cut {
                trace::got(b"");
            }
            let cause = self.sink.cause((0, ""));
            if cause.0 != 0 {
                return cause;
            }
            match length {
                Some(all) if cut => {
                    let left = all.saturating_sub(consumed);
                    message(18, format!("end of response with {left} bytes missing"))
                }
                None if cut => CUT,
                _ => failure(error),
            }
        })
    }
}
fn shown(url: &Url) -> Vec<u8> {
    let word = address::word(url.scheme).as_bytes();
    [word, b"://", &url.authority, &url.target].concat()
}
/// The URL that a Location gives, with the fragment there.
fn target(url: &Url, location: Option<&[u8]>) -> Vec<u8> {
    let location = address::coded(location.unwrap_or_default().trim_ascii());
    let (_, fragment) = split(&location, b'#');
    match fragment {
        [] => shown(url),
        _ => [&shown(url)[..], b"#", fragment].concat(),
    }
}

/// The bytes of a body as they arrive, with their framing.
struct Tap<'a> {
    line: &'a mut Line,
    kept: Option<&'a RefCell<Vec<u8>>>,
    count: &'a Cell<u64>,
    metered: bool,
}
impl Read for Tap<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let waiting = self.fill_buf()?;
        let n = waiting.len().min(buf.len());
        buf[..n].copy_from_slice(&waiting[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Tap<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        HALT.check()?;
        self.line.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        // The bytes are still there, so this waits for nothing.
        if let Some((kept, Ok(waiting))) = self.kept.map(|kept| (kept, self.line.fill_buf())) {
            kept.borrow_mut().extend(&waiting[..n.min(waiting.len())]);
        }
        if self.metered {
            meter::got(n);
        }
        self.count.set(self.count.get() + n as u64);
        self.line.consume(n);
    }
}
/// The error of a body beyond --max-filesize, with that limit.
#[derive(Debug)]
struct Large(u64);
impl std::fmt::Display for Large {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let most = self.0;
        write!(
            f,
            "Exceeded the maximum allowed file size ({most}) with {most} bytes"
        )
    }
}
impl std::error::Error for Large {}
/// Counts the bytes of a body as they go out, and ends one that is larger than
/// --max-filesize. The body of every protocol goes through this, as a server
/// need not say how much it sends.
pub(crate) struct Counted<'a, W> {
    out: W,
    /// Whether the meter hears of the bytes here.
    metered: bool,
    most: Option<u64>,
    count: &'a Cell<u64>,
}
impl<'a, W: Write> Counted<'a, W> {
    pub(crate) fn new(out: W, opts: &Options, count: &'a Cell<u64>) -> Self {
        Self {
            out,
            metered: false,
            most: opts.size("max-filesize"),
            count,
        }
    }
}
impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let count = self.count.get();
        let room = self.most.map(|most| most.saturating_sub(count));
        let over = room.filter(|room| *room < data.len() as u64);
        let fits = &data[..over.map_or(data.len(), |room| room as usize)];
        self.out.write_all(fits)?;
        self.count.set(count + fits.len() as u64);
        if self.metered {
            meter::got(fits.len());
        }
        match self.most.filter(|_| over.is_some()) {
            Some(most) => Err(io::Error::other(Large(most))),
            None => Ok(data.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
