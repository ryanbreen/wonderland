//! `openssl s_time` (openssl-s_time(1ssl)): how many connections a server takes in some seconds, new
//! ones, and then those that go on with a session.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Number, Rest, Row, SOURCES},
    fail, fault,
    files::Out,
    s_client,
    tls::{self, Terms},
    trust::{self, Trust},
    Result,
};
use bu_tls::{x509::Purpose, Client, Session, Settings, Trust as Trusts, Watch};
use std::{
    cell::RefCell,
    ffi::OsString,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const OPTIONS: &[Row] = &[
    (
        "connect",
        Any("HOST:PORT"),
        "the server, which is localhost:4433 without this",
    ),
    ("new", Flag, "time new connections alone"),
    ("reuse", Flag, "time alone those that go on with a session"),
    (
        "time",
        Count,
        "for how many seconds each kind is timed, which is 30 without this",
    ),
    (
        "www",
        Any("PAGE"),
        "ask for this page on each connection, and read it",
    ),
    (
        "verify",
        Number,
        "look at the certificate, with so many authorities between the ends, and go on",
    ),
    ("cert", Any("FILE"), "the certificate of this side"),
    (
        "key",
        Any("FILE"),
        "its private key, which can be in the file of -cert",
    ),
    ("certform", Form, "the format of the certificate"),
    ("keyform", Form, "the format of the key"),
    ("pass", Any("SOURCE"), "where the password of the key is"),
    ("cafile", Any("FILE"), "the same as -CAfile"),
    ("nameopt", Any("LIST"), "how names are shown"),
];

/// The longest name of a page.
const PAGE: usize = 8192;
/// The last session that the server gave.
#[derive(Default)]
struct Kept(Mutex<Option<Session>>);
impl Watch for Kept {
    fn session(&self, session: Session) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(session);
    }
}

struct Timer<'a> {
    settings: Settings<'a>,
    kept: &'a Kept,
    places: Vec<SocketAddr>,
    host: &'a str,
    request: Option<Vec<u8>>,
}
impl Timer<'_> {
    /// Make one connection. The answer is whether it went on with a session, and how much came.
    fn connect(&self, session: Option<&Session>) -> io::Result<(bool, u64)> {
        let stream = TcpStream::connect(&self.places[..])?;
        stream.set_nodelay(true)?;
        let settings = Settings {
            session,
            ..self.settings
        };
        let mut client = Client::connect(stream, self.host.as_bytes(), &settings)?;
        if let Some(own) = client.session() {
            self.kept.session(own.clone());
        }
        let mut count = 0;
        if let Some(request) = &self.request {
            client.write_all(request)?;
            let mut buffer = [0; 1 << 14];
            loop {
                match client.read(&mut buffer)? {
                    0 => break,
                    size => count += size as u64,
                }
            }
        }
        Ok((client.resumed(), count))
    }
    /// Time connections of one kind for so long.
    fn time(&self, out: &mut Out, span: Duration, reuse: bool) -> io::Result<()> {
        let used = || bu_sys::shell::times().map_or(0.0, |own| own[0]);
        let last = || {
            let own = self.kept.0.lock().unwrap_or_else(PoisonError::into_inner);
            own.clone()
        };
        if reuse {
            self.connect(None)?;
        }
        let (before, start) = (used(), Instant::now());
        let (mut count, mut bytes) = (0u64, 0);
        while start.elapsed() < span {
            let session = last().filter(|_| reuse);
            let (resumed, size) = self.connect(session.as_ref())?;
            count += 1;
            bytes += size;
            out.add(if resumed { "r" } else { "*" });
            let _ = out.finished();
        }
        let user = used() - before;
        let rate = if user > 0.0 { count as f64 / user } else { 0.0 };
        out.line(format!(
            "\n\n{count} connections in {user:.2}s; {rate:.2} connections/user sec, bytes read {bytes}"
        ));
        let seconds = start.elapsed().as_secs() + 1;
        let each = bytes.checked_div(count).unwrap_or_default();
        out.line(format!(
            "{count} connections in {seconds} real seconds, {each} bytes read per connection"
        ));
        Ok(())
    }
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, tls::OPTIONS, trust::STORES, SOURCES];
    let mut own = match Args::read("s_time", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Time how many connections with TLS a server takes. Each one shows as a \
                         star, or as\nr if it went on with a session.";
            return super::help("s_time [OPTION]...", about, tables);
        }
    };
    for (option, _) in &mut own.given {
        if *option == "cafile" {
            *option = "CAfile";
        }
    }
    let text = own.text("connect").unwrap_or("localhost:4433".into());
    let to = s_client::target(&text).filter(|own| !own.0.is_empty());
    let to = to.and_then(|own| Some((s_client::port(&own.1)?, own.0)));
    let (number, host) = to.ok_or_else(|| fault(format!("s_time: {text} is not HOST:PORT")))?;
    let request = match own.text("www") {
        Some(page) if page.len() > PAGE => return fail("s_time: -www option is too long"),
        Some(page) if page.contains(['\r', '\n']) => {
            return fail("s_time: A page has no line breaks");
        }
        Some(page) => Some(format!("GET {page} HTTP/1.0\r\n\r\n").into_bytes()),
        None => None,
    };
    let look = trust::look(&own)?;
    let terms = Terms::read(&own)?;
    let identity = tls::identity(&own, "client", [own.value("cert"), own.value("key"), None])?;
    let mut trust = Trust::simple(&own, None)?;
    trust.purpose = Some(Purpose::Server);
    let looks = own.number("verify");
    if let Some(depth) = looks {
        trust.depth = usize::try_from(depth).ok();
        bu_sys::eprintln!("s_time: verify depth is {depth}");
    }
    let trust = RefCell::new(trust);
    // What is wrong is told once, and no connection fails for it.
    let told = RefCell::new(None);
    let examine = |chain: &[Vec<u8>]| {
        let mut own = told.borrow_mut();
        if looks.is_none() || own.is_some() {
            return Ok(());
        }
        let mut trust = trust.borrow_mut();
        trust.others = chain.iter().skip(1).cloned().collect();
        let answer = chain.first().and_then(|raw| trust.examine(raw));
        let talk = tls::Talk {
            look,
            quiet: true,
            stops: false,
        };
        *own = Some(answer.map_or(1, |own| tls::tell(&own, talk)));
        Ok(())
    };
    let kept = Arc::new(Kept::default());
    let watch: Arc<dyn Watch> = kept.clone();
    let timer = Timer {
        settings: Settings {
            trust: Trusts::Shown(&examine),
            identity: identity.as_ref(),
            oldest: terms.oldest(),
            newest: terms.newest(),
            suites: &terms.suites,
            short: terms.level < 2,
            unnamed: true,
            silent: true,
            tickets: true,
            watch: Some(&watch),
            ..Settings::default()
        },
        kept: &kept,
        places: s_client::addresses("s_time", &host, number, bu_inet::Family::Any)?,
        host: &host,
        request,
    };

    let seconds = own.number("time").unwrap_or(30);
    let span = Duration::from_secs(u64::try_from(seconds).unwrap_or_default());
    let both = own.has("new") == own.has("reuse");
    let mut out = Out::standard();
    let wrong = |e: io::Error| fault(format!("ERROR\ns_time: {host}: {}", s_client::why(&e)));
    if both || own.has("new") {
        out.line(format!(
            "Collecting connection statistics for {seconds} seconds"
        ));
        timer.time(&mut out, span, false).map_err(wrong)?;
    }
    if both || own.has("reuse") {
        out.line("\n\nNow timing with session id reuse.");
        timer.time(&mut out, span, true).map_err(wrong)?;
    }
    out.close()
}
