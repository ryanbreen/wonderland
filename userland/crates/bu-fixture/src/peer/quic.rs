//! A web server over HTTP/3 that tells how each request reached it. It has one
//! client at a time, and serves until the case is over. The path of a request
//! chooses what else happens to it.
use super::check;
use bu_http3::fixture::{Request, Server};
use bu_http3::{code, NAME};
use bu_quic::server::Host;
use bu_quic::Wire;
use bu_tls::fixture::Site;
use std::{
    io::{self, ErrorKind},
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

/// The way to the first client that sends something.
struct Line {
    socket: UdpSocket,
    client: Option<SocketAddr>,
    over: Arc<AtomicBool>,
}
impl Wire for Line {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        let client = self.client.ok_or(ErrorKind::NotConnected)?;
        // A client that is gone does not need it.
        _ = self.socket.send_to(datagram, client);
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        const LOOK: Duration = Duration::from_millis(10);
        let start = Instant::now();
        loop {
            if self.over.load(Relaxed) {
                return Err(ErrorKind::ConnectionAborted.into());
            }
            let rest = wait.saturating_sub(start.elapsed());
            let look = rest.clamp(Duration::from_millis(1), LOOK);
            self.socket.set_read_timeout(Some(look))?;
            match self.socket.recv_from(buffer) {
                Ok((count, from)) if *self.client.get_or_insert(from) == from => {
                    return Ok(Some(count));
                }
                Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Err(e);
                }
                _ if rest.is_zero() => return Ok(None),
                _ => {}
            }
        }
    }
}

pub(super) fn serve(socket: UdpSocket, id: &str, over: Arc<AtomicBool>) -> io::Result<()> {
    let mut host = Host::for_tests();
    match id {
        "h3-retry" => host.retries = true,
        // It speaks none that the client does.
        "h3-versions" => host.version = 0x6b33_43cf,
        "h3-paced" => host.limits.idle = Duration::from_secs(1),
        _ => {}
    }
    let mut site = Site::default();
    site.protocols = if id == "h3-protocol" {
        &[]
    } else {
        &[NAME]
    };
    site.asks = id.starts_with("h3-certificate");
    let mut count = 0;
    while !over.load(Relaxed) {
        let line = Line {
            socket: socket.try_clone()?,
            client: None,
            over: over.clone(),
        };
        // A client can leave at any time, and one that trusts no one does.
        let Ok(mut server) = Server::accept(line, &site, &host) else {
            continue;
        };
        count += 1;
        let mut way = format!("connection {count}");
        if server.end.tls.known() {
            way += ", certificate shown";
        }
        let _ = talk(&mut server, &host, &way);
    }
    Ok(())
}

/// Answer the requests of one client until one of them ends the connection.
fn talk(server: &mut Server<Line>, host: &Host, way: &str) -> io::Result<()> {
    server.settle(&[]);
    for count in 1.. {
        let request = server.request()?;
        let id = request.stream;
        let verb = String::from_utf8_lossy(request.field(":method").unwrap_or_default());
        let path = String::from_utf8_lossy(request.field(":path").unwrap_or_default());
        let text = format!("{way}, request {count}\n{}", shown(&request)?);
        // Those at the end of a connection or a stream come after a part of a
        // reply, or after /none of it.
        let start = |server: &mut Server<Line>| {
            if !path.starts_with("/none/") {
                server.header(id, &[(":status", "200")]);
                server.body(id, b"part\n")?;
            }
            settle_down(server)
        };
        let end = path.strip_prefix("/none").unwrap_or(&path);
        match end {
            "/reset" | "/refused" | "/older" => {
                start(server)?;
                let code = match end {
                    "/reset" => 0x102,
                    "/refused" => code::REJECTED,
                    _ => code::VERSION_FALLBACK,
                };
                server.end.connection.reset_stream(id, code);
                continue;
            }
            // The connection ends, with a good or a bad reason, or without one.
            "/leave" | "/fail" | "/forget" | "/lost" => {
                if end == "/lost" && count == 1 {
                    plain(server, id, "200", &text)?;
                    continue;
                }
                start(server)?;
                match end {
                    "/fail" => server.end.close(0x102, true),
                    "/forget" => server.end.wire.send(&host.reset(&server.end.connection))?,
                    _ => server.end.close(code::NO_ERROR, true),
                }
                return Ok(());
            }
            // No reply at all.
            "/silent" => {
                server.linger();
                return Ok(());
            }
            // A part of a reply, and then nothing more.
            "/stalled" => {
                server.header(id, &[(":status", "200")]);
                server.body(id, b"part\n")?;
                server.linger();
                return Ok(());
            }
            // The second part comes while the client is busy with the first.
            "/paced" => {
                server.header(id, &[(":status", "200")]);
                server.body(id, &[b'x'; 7999])?;
                server.body(id, b"\n")?;
                for _ in 0..20 {
                    settle_down(server)?;
                }
                server.body(id, b"rest\n")?;
                server.finish(id);
                continue;
            }
            // The connection takes no more requests after this one.
            "/last" => {
                let next = u8::try_from(id + 4).map_err(io::Error::other)?;
                let control = server.control;
                server.end.connection.write(control, &[7, 1, next]);
            }
            // New keys in the middle of a reply.
            "/keys" => {
                server.header(id, &[(":status", "200")]);
                for _ in 0..3 {
                    server.body(id, b"part\n")?;
                    settle_down(server)?;
                    server.end.connection.change_keys();
                }
                server.finish(id);
                continue;
            }
            "/interim" => server.header(id, &[(":status", "103"), ("link", "</a>")]),
            "/trailers" => {
                server.header(id, &[(":status", "200"), ("trailer", "after")]);
                server.body(id, text.as_bytes())?;
                server.header(id, &[("after", "all")]);
                server.finish(id);
                continue;
            }
            "/hop" => {
                server.header(id, &[(":status", "302"), ("location", "/end")]);
                server.finish(id);
                continue;
            }
            "/login" if request.field("authorization").is_none() => {
                let asks = ("www-authenticate", "Basic realm=\"r\"");
                server.header(id, &[(":status", "401"), asks, ("content-length", "0")]);
                server.finish(id);
                continue;
            }
            "/service" | "/clear" => {
                let services = match end {
                    "/clear" => "clear",
                    _ => "h3=\"localhost:29482\"; ma=600",
                };
                let service = ("alt-svc", services);
                server.header(id, &[(":status", "200"), service]);
                server.finish(id);
                continue;
            }
            "/big" => {
                server.header(id, &[(":status", "200")]);
                for part in vec![b'x'; 3_000_000].chunks(100_000) {
                    server.body(id, part)?;
                }
                server.finish(id);
                continue;
            }
            // Less than the reply says.
            "/short" => {
                server.header(id, &[(":status", "200"), ("content-length", "9")]);
                server.body(id, b"part\n")?;
                server.finish(id);
                continue;
            }
            _ => {}
        }
        if verb == "HEAD" {
            let length = text.len().to_string();
            server.header(id, &[(":status", "200"), ("content-length", &length)]);
            server.finish(id);
        } else {
            plain(server, id, "200", &text)?;
        }
    }
    Ok(())
}
fn plain(server: &mut Server<Line>, id: u64, status: &str, text: &str) -> io::Result<()> {
    let length = text.len().to_string();
    server.header(id, &[(":status", status), ("content-length", &length)]);
    server.body(id, text.as_bytes())?;
    server.finish(id);
    Ok(())
}
/// Let what is under way arrive, before something overtakes it.
fn settle_down(server: &mut Server<Line>) -> io::Result<()> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(50) {
        server.end.pump(Duration::from_millis(5))?;
    }
    Ok(())
}
/// The fields of a request, without what names the client, and its body.
fn shown(request: &Request) -> io::Result<String> {
    let mut out = String::new();
    for (name, value) in &request.fields {
        check(!name.is_empty())?;
        if name != b"user-agent" {
            let [name, value] = [name, value].map(|part| String::from_utf8_lossy(part));
            out += &format!("{name}: {value}\n");
        }
    }
    match request.body.len() {
        count @ 1000.. => out += &format!("\n{count} bytes\n"),
        _ => out += &format!("\n{}\n", String::from_utf8_lossy(&request.body)),
    }
    Ok(out)
}
