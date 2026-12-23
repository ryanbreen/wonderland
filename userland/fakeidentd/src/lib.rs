//! fakeidentd: give every ident query the same answer. The replies follow
//! RFC 1413, and the options and texts follow the help and the output of the
//! capture image's BusyBox, run as a black box.
#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Parsed, Spec};
use bu_service::server;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::ExitCode,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const HELP: &str = "Usage: fakeidentd [-fiw] [-b ADDRESS] [NAME]
Answer every ident (RFC 1413) query with the user name NAME (nobody).
  -b ADDRESS  take connections on this ADDRESS or ADDRESS:PORT (port 113)
  -f          stay in the foreground, and say on standard error where it listens
  -i          answer one query on standard input and output, for inetd
  -w          take connections from the listening socket on standard input,
              for inetd's wait mode
";
const TABLE: &[Spec] = &[
    Spec::short_value("bind", 'b'),
    Spec::short_only("foreground", 'f'),
    Spec::short_only("inetd", 'i'),
    Spec::short_only("wait", 'w'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const PORT: u16 = 113;
/// RFC 1413 allows 1000 characters in a reply. A query needs far fewer.
const LINE: usize = 512;
/// A client has this long to send its query and take the answer.
const PATIENCE: Duration = Duration::from_secs(30);
/// How many clients may do so at once.
const CLIENTS: usize = 64;

/// The first line without its end, or all of the input when it has no end.
fn read_query(mut input: impl Read, until: Instant) -> io::Result<Vec<u8>> {
    let mut query = Vec::new();
    let mut byte = [0];
    while query.len() < LINE && Instant::now() < until {
        match input.read(&mut byte) {
            Ok(0) => break,
            Ok(_) if matches!(byte[0], b'\r' | b'\n') => break,
            Ok(_) => query.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(e) => return Err(e),
        }
    }
    Ok(query)
}

fn answer(query: &[u8], name: &[u8]) -> Vec<u8> {
    [query, b" : USERID : UNIX : ", name, b"\r\n"].concat()
}

fn serve(mut stream: TcpStream, name: &[u8]) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let query = read_query(&stream, Instant::now() + PATIENCE)?;
    stream.write_all(&answer(&query, name))?;
    server::close(&stream);
    Ok(())
}

fn listen(listener: TcpListener, name: Vec<u8>) -> ! {
    let name = Arc::new(name);
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(_) => {
                // Mostly a client that has gone, but maybe a full table.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if active.fetch_add(1, Ordering::Relaxed) >= CLIENTS {
            active.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (name, done) = (Arc::clone(&name), Arc::clone(&active));
        let started = std::thread::Builder::new().spawn(move || {
            let _ = serve(stream, &name);
            done.fetch_sub(1, Ordering::Relaxed);
        });
        if started.is_err() {
            active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

fn run(parsed: &Parsed, args: &[OsString], detached: bool) -> Result<ExitCode, String> {
    let has = |key| parsed.options.iter().any(|o| o.name == key);
    let name = parsed
        .operands
        .first()
        .map_or(&b"nobody"[..], |name| name.as_bytes());
    let name = name.to_vec();
    if has("inetd") {
        let until = Instant::now() + PATIENCE;
        let query = read_query(io::stdin().lock(), until).map_err(|e| file_error(&e))?;
        let mut out = io::stdout();
        let sent = out
            .write_all(&answer(&query, &name))
            .and_then(|()| out.flush());
        return sent.map(|()| ExitCode::SUCCESS).map_err(|e| file_error(&e));
    }
    if has("wait") {
        let socket = io::stdin().as_fd().try_clone_to_owned();
        listen(TcpListener::from(socket.map_err(|e| file_error(&e))?), name)
    }
    let bind = parsed.options.iter().rev().find(|o| o.name == "bind");
    let text = bind.and_then(|o| o.value).unwrap_or(OsStr::new("0"));
    // The port is Wonderland's own addition to the address.
    let colons = text.as_bytes().iter().filter(|&&b| b == b':').count();
    let addr = match colons {
        1 => server::address_and_port(text, b"tcp"),
        _ => server::address(text, PORT),
    }?;
    if !has("foreground") && !detached {
        return server::detach("fakeidentd", args).map_err(|e| file_error(&e));
    }
    let listener = TcpListener::bind(addr).map_err(server::bound)?;
    if detached {
        server::ready().map_err(|e| file_error(&e))?;
    } else {
        let addr = listener.local_addr().map_err(server::bound)?;
        let _ = io::stderr().write_all(format!("fakeidentd: listening on {addr}\n").as_bytes());
    }
    listen(listener, name)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fakeidentd");
    let args: Vec<_> = argv.skip(1).collect();
    let (detached, args) = server::arguments(&args);
    let parsed = match bu_opt::getopt_native(TABLE, args) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    if let Some(extra) = parsed.operands.get(1) {
        return diag.usage(format_args!("extra operand '{}'", extra.display()), 1);
    }
    match run(&parsed, args, detached) {
        Ok(status) => status,
        Err(message) => diag.error(message, 1),
    }
}
