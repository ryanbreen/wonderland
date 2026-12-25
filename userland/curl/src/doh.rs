//! DNS over HTTPS (RFC 8484), for --doh-url: ask a web server for the addresses
//! of a name. The two questions go out side by side, each from a thread of its
//! own, so that no meter counts them and the trace of the transfer stays about
//! the transfer.
use super::{
    connect::{Line, Load, Place, Speech},
    login, message,
    options::Options,
    report::Report,
    request::field,
    route, trace,
    transfer::{Shared, TIME},
    Error, Result,
};
use bu_http::url::{Scheme, Url};
use std::{
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::mpsc,
    thread,
    time::Instant,
};

const FAILED: Error = (6, "Could not resolve hostname");
/// The numbers of the two types of record that name an address (RFC 1035 and
/// RFC 3596).
const A: u16 = 1;
const AAAA: u16 = 28;
/// The media type of a message of DNS.
const KIND: &[u8] = b"application/dns-message";
/// A message of DNS has at most this many bytes.
const MOST: u64 = 65535;

/// What a request to the server takes from the options. The rest is about the
/// transfer: its logins, its certificate, its proxy, and its forms of TLS.
const KEPT: &[&str] = &["cacert", "capath", "crlfile", "interface", "resolve"];

/// Whether a name stands for this machine, so that no server is asked about it
/// (RFC 6761).
pub(crate) fn local(name: &[u8]) -> bool {
    let name = name.strip_suffix(b".").unwrap_or(name);
    let own = b".localhost";
    let end = &name[name.len().saturating_sub(own.len())..];
    name.eq_ignore_ascii_case(&own[1..]) || end.eq_ignore_ascii_case(own)
}
/// The addresses of this machine for the names that stand for it, or else what
/// the system says.
pub(crate) fn system(name: &[u8], port: u16) -> std::io::Result<Vec<SocketAddr>> {
    if local(name) {
        let own: [IpAddr; 2] = [Ipv6Addr::LOCALHOST.into(), Ipv4Addr::LOCALHOST.into()];
        return Ok(own.map(|ip| SocketAddr::new(ip, port)).into());
    }
    bu_inet::endpoints(name, port)
}
/// The same by the end of a time. The system can look for longer, but nobody waits then, and
/// the result is None.
pub(crate) fn within(
    name: &[u8],
    port: u16,
    end: Option<Instant>,
) -> Option<std::io::Result<Vec<SocketAddr>>> {
    let Some(end) = end.filter(|_| !local(name) && bu_inet::parse_ip(name).is_none()) else {
        return Some(system(name, port));
    };
    let (tell, hear) = mpsc::channel();
    let own = name.to_vec();
    let look = move || drop(tell.send(system(&own, port)));
    if thread::Builder::new().spawn(look).is_err() {
        return Some(system(name, port));
    }
    hear.recv_timeout(end.saturating_duration_since(Instant::now()))
        .ok()
}
/// The server of --doh-url.
pub(crate) fn server(opts: &Options) -> Option<&'static [u8]> {
    opts.get("doh-url").filter(|url| !url.is_empty())
}

/// Ask for the addresses of a name that `kinds` allows: IPv4 and IPv6. The result also tells
/// which of the two got no answer.
pub(crate) fn lookup(
    opts: &Options,
    shared: &Shared,
    server: &'static [u8],
    (name, port): (&[u8], u16),
    kinds: (bool, bool),
    end: Option<Instant>,
) -> Result<(Vec<SocketAddr>, (bool, bool))> {
    let kinds = [(kinds.0, A, "A"), (kinds.1, AAAA, "AAAA")];
    let asked = kinds.into_iter().filter(|(on, ..)| *on);
    let asked: Vec<_> = asked
        .map(|(_, ty, kind)| {
            let opts = own(opts);
            let shared = Shared::beside(shared);
            let owner = name.to_vec();
            let (send, receive) = mpsc::channel();
            let run = move || {
                trace::mute();
                let _ = send.send(ask(&opts, &shared, server, &owner, ty, end));
            };
            // Without a thread, the channel closes, and the lookup fails.
            let _ = thread::Builder::new().spawn(run);
            (ty, kind, receive)
        })
        .collect();
    let mut found = Vec::new();
    let mut missed = (false, false);
    for (ty, kind, receive) in asked {
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        let answer = match left {
            Some(left) => receive.recv_timeout(left).ok(),
            None => receive.recv().ok(),
        };
        let why = match answer {
            Some(Ok(addresses)) => {
                found.extend(addresses.into_iter().map(|ip| SocketAddr::new(ip, port)));
                continue;
            }
            // The start of the connection failed, and that of the transfer would.
            Some(Err(error @ (45, _))) => return Err(error),
            Some(Err((_, why))) => why,
            None => "No answer",
        };
        match ty {
            A => missed.0 = true,
            _ => missed.1 = true,
        }
        let name = String::from_utf8_lossy(name);
        trace::info(&format!("DoH: {why} type {kind} for {name}"));
    }
    found.sort_by_key(SocketAddr::is_ipv4);
    let late = end.is_some_and(|end| end <= Instant::now());
    match found.is_empty() {
        true if late => Err(TIME),
        true => Err(FAILED),
        false => Ok((found, missed)),
    }
}

/// The options of a request to the server.
fn own(opts: &Options) -> Options {
    let mut own = Options::only(opts.uses(KEPT));
    for (name, stands) in [
        ("doh-insecure", "insecure"),
        ("doh-cert-status", "cert-status"),
    ] {
        if opts.has(name) {
            own.switch(stands);
        }
    }
    own
}

/// Ask one question, and give the addresses of the answer. The text of an error
/// says what is wrong with it.
fn ask(
    opts: &Options,
    shared: &Shared,
    server: &[u8],
    name: &[u8],
    ty: u16,
    end: Option<Instant>,
) -> Result<Vec<IpAddr>> {
    // An answer that the web server keeps for others has the number 0.
    let question = bu_dns::query(0, name, ty, true, false).map_err(|_| (6, "No name for"))?;
    let (status, reply) = fetch(opts, shared, server, &question, end)?;
    if status != 200 {
        return Err(message(6, format!("Status {status}")));
    }
    let answer = bu_dns::decode(&reply, 0, name, ty).map_err(|_| (6, "Bad answer"))?;
    match answer.flags & 15 {
        // A name that is not there has no address, and nor has one of other types.
        0 | 3 => {}
        _ => return Err((6, "Bad RCODE")),
    }
    // An alias comes before the name that it stands for (RFC 1034).
    let bare = |name: &[u8]| {
        let name = name.strip_suffix(b".").unwrap_or(name);
        name.to_ascii_lowercase()
    };
    let mut owner = bare(name);
    let mut found = Vec::new();
    for record in answer.records.iter().filter(|r| r.section == 0) {
        if bare(&record.name) != owner {
            continue;
        }
        const ALIAS: u16 = 5;
        if record.ty == ALIAS {
            owner = bare(&record.data);
        } else if record.ty == ty {
            found.extend(bu_inet::parse_ip(&record.data));
        }
    }
    Ok(found)
}

/// Send a question to the server, and give the status and the body of its reply.
fn fetch(
    opts: &Options,
    shared: &Shared,
    server: &[u8],
    question: &[u8],
    end: Option<Instant>,
) -> Result<(u16, Vec<u8>)> {
    let url = Url::parse(server).map_err(|_| (3, "Bad --doh-url"))?;
    if url.scheme != Scheme::Https {
        return Err((1, "No https:// in --doh-url,"));
    }
    let path = route::path(opts, &url)?;
    let place = Place::new(opts, &url, path, true)?;
    let mut info = Report::new(server);
    let mut headers = Vec::new();
    let mut line = Line::open(
        opts,
        shared,
        &url,
        place,
        Speech::Auto,
        end,
        &mut headers,
        &mut info,
    )?;
    line.settle(opts, end);
    let mut request = [b"POST ", &url.target[..], b" HTTP/1.1\r\n"].concat();
    field(&mut request, b"Host", &url.authority)?;
    if let Some((user, password)) = login::find(opts, &url)? {
        let value = bu_http::auth::basic_field(&[&user[..], b":", &password].concat());
        field(&mut request, b"Authorization", &value)?;
    }
    field(&mut request, b"Accept", b"*/*")?;
    field(&mut request, b"Content-Type", KIND)?;
    let length = question.len().to_string();
    field(&mut request, b"Content-Length", length.as_bytes())?;
    request.extend(b"\r\n");
    let question = question.to_vec().into();
    let load = Load {
        bytes: &question,
        chunked: false,
        patience: None,
    };
    let shape = (false, false);
    let reply = line.exchange(
        &request,
        Some(load),
        shape,
        (None, end),
        &mut headers,
        &mut info,
    );
    let reply = reply.map_err(|(_, error)| error)?;
    let status = reply.status;
    let mut body = Vec::new();
    let read = reply.body(&mut line).take(MOST).read_to_end(&mut body);
    read.map_err(super::connect::failure)?;
    Ok((status, body))
}
