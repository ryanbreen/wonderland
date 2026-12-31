//! A daemon as the client sees it: how it is reached, and what both sides say ahead of the ordinary protocol
//! (docs/rsync-protocol.md). All that it says is as little trusted as what comes later.
use crate::{
    debug::{self, tell},
    access::SUMS,
    begin, far,
    far::Place,
    link::{self, From, In, Out, To},
    options::{Options, Result},
    say::{Quit, Say, Shown},
    trust,
};
use bu_inet::{endpoints_of, lookup_reason, Family};
use bu_rsync::wire::Source;
use bu_sys::{
    accounts::session::Secret,
    signal,
    socket::{self, Setting},
};
use std::{
    fs::File,
    io::{self, Read},
    net::SocketAddr,
    os::fd::{AsFd, OwnedFd},
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub const PORT: u16 = 873;
/// The longest line that a daemon can say, and the longest one of a proxy.
pub const LINE: usize = 5118;
const PROXY_LINE: usize = 1022;
/// The longest password in a file, and the most of --early-input.
pub const PASSWORD: usize = 511;
pub const EARLY: usize = 5120;

fn refused(text: impl Into<String>) -> Quit {
    Quit::saying(5, "main.c(1954)", text)
}
fn no_socket(text: impl Into<String>) -> Quit {
    Quit::saying(10, "clientserver.c(165)", text)
}
pub fn reason(e: &io::Error) -> String {
    format!("{} ({})", bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0))
}
/// A variable, also an empty one.
pub fn variable(name: &str) -> Option<Vec<u8>> {
    std::env::var_os(name).map(OsStringExt::into_vec)
}
/// The user in front of the last `@`, and the host.
pub fn user(host: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match host.iter().rposition(|b| *b == b'@') {
        Some(at) => (Some(&host[..at]), &host[at + 1..]),
        None => (None, host),
    }
}

/// The way to a daemon.
pub struct Way {
    /// The remote shell, if that is what connects.
    pub child: Option<Child>,
    /// What is said to a proxy first.
    proxy: Option<Vec<u8>>,
    password: Option<Secret>,
}
/// Reach the daemon at PLACE: by a remote shell, by the program of RSYNC_CONNECT_PROG, or by the network.
pub fn reach(o: &Options, place: &Place, role: &str, say: &Say) -> Result<(Way, To, From)> {
    // No program that this one starts needs it.
    let password = bu_sys::accounts::session::take_variable(c"RSYNC_PASSWORD");
    let mut way = Way { child: None, proxy: None, password };
    if place.path.starts_with(b"/") {
        return Err(refused("ERROR: The remote path must start with a module name not a /"));
    }
    if o.rsh.is_some() {
        let words = ["--server", "--daemon", "."].map(|word| word.as_bytes().to_vec()).to_vec();
        let (child, to, from) = far::start(o, place, &far::Arguments { first: words, rest: Vec::new() }, role, say)?;
        way.child = Some(child);
        return Ok((way, to, from));
    }
    let (_, host) = user(&place.host);
    let port = match (place.port, o.port) {
        (Some(0) | None, 0) => PORT,
        (Some(0) | None, port) | (Some(port), _) => port,
    };
    let talk = |text: String| if o.debug.has(debug::CONNECT, 1) { say.show(format!("{text}\n").as_bytes()) };
    if let Some(program) = variable("RSYNC_CONNECT_PROG") {
        talk(format!("Using RSYNC_CONNECT_PROG instead of opening tcp connection to {} port {port}", Shown(host)));
        let program = command(&program, host)?;
        talk(format!("Running socket program: \"{}\"", Shown(&program)));
        say.flush();
        let (to, from) = run(&program).map_err(|e| no_socket(format!("rsync: [{role}] Failed to exec: {}", reason(&e))))?;
        return Ok((way, to, from));
    }
    talk(format!("opening tcp connection to {} port {port}", Shown(host)));
    let proxy = variable("RSYNC_PROXY").filter(|proxy| !proxy.is_empty()).map(Secret);
    let Some(proxy) = proxy else {
        let (to, from) = connect(o, host, port, role, say)?;
        return Ok((way, to, from));
    };
    let (login, at) = user(&proxy.0);
    let wrong = |with: &str| no_socket(format!("invalid proxy specification: should be {with}HOST:PORT"));
    let Some(colon) = at.iter().rposition(|b| *b == b':') else { return Err(wrong(if login.is_some() { "USER:PASS@" } else { "" })) };
    let (proxy_host, proxy_port) = (&at[..colon], &at[colon + 1..]);
    let Some(proxy_port) = std::str::from_utf8(proxy_port).ok().and_then(|port| port.parse().ok()) else { return Err(wrong("")) };
    talk(format!("connection via http proxy {} port {proxy_port}", Shown(proxy_host)));
    // The address of a host with colons of its own needs brackets here.
    let name = if host.contains(&b':') { [b"[", host, b"]"].concat() } else { host.to_vec() };
    if name.iter().any(|b| b.is_ascii_control() || *b == b' ') {
        return Err(no_socket("the name of the host cannot be told to a proxy"));
    }
    let mut said = [b"CONNECT ", &name[..], format!(":{port} HTTP/1.0\r\n").as_bytes()].concat();
    if let Some(login) = login {
        if !login.contains(&b':') {
            return Err(wrong("USER:PASS@"));
        }
        said.extend_from_slice(format!("Proxy-Authorization: Basic {}\r\n", bu_dns::text::base64(login)).as_bytes());
    }
    said.extend_from_slice(b"\r\n");
    way.proxy = Some(said);
    let (to, from) = connect(o, proxy_host, proxy_port, role, say)?;
    Ok((way, to, from))
}

fn connect(o: &Options, host: &[u8], port: u16, role: &str, say: &Say) -> Result<(To, From)> {
    let until = Instant::now() + Duration::from_secs(o.contimeout);
    let family = match o.family {
        4 => Family::V4,
        6 => Family::V6,
        _ => Family::Any,
    };
    let addresses = endpoints_of(host, port, family)
        .map_err(|e| no_socket(format!("rsync: getaddrinfo: {} {port}: {}", Shown(host), lookup_reason(&e))))?;
    let own = match &o.address {
        None => None,
        Some(name) => Some(endpoints_of(name, 0, family).map_err(|e| {
            no_socket(format!("rsync: getaddrinfo {}: {}", Shown(name), lookup_reason(&e)))
        })?),
    };
    if own.iter().any(|own| !own.iter().any(|own| addresses.iter().any(|address| own.is_ipv4() == address.is_ipv4()))) {
        let name = o.address.as_deref().unwrap_or_default();
        return Err(no_socket(format!("rsync: getaddrinfo {}: Address family for hostname not supported", Shown(name))));
    }
    let open = |address: SocketAddr| -> io::Result<OwnedFd> {
        let fd = socket::create(address, socket::Kind::Stream)?;
        // Whatever is written waits for an answer, or is much.
        let _ = socket::set(fd.as_fd(), Setting::NoDelay, 1);
        socket_options(fd.as_fd(), o.sockopts.as_deref().unwrap_or_default(), role, say);
        if let Some(own) = &own {
            let own = own.iter().find(|own| own.is_ipv4() == address.is_ipv4());
            let own = own.ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?;
            socket::set_local(fd.as_fd(), *own).map_err(|e| io::Error::new(io::ErrorKind::AddrNotAvailable, e))?;
        }
        let left = (o.contimeout > 0).then(|| until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)));
        socket::set_remote(fd.as_fd(), address, left)?;
        Ok(fd)
    };
    let mut said = Vec::new();
    for address in addresses {
        match open(address) {
            Ok(fd) => {
                tell!(o, say, CONNECT 2, "Connected to {} ({})", Shown(host), address.ip());
                let file = File::from(fd);
                let from = file.try_clone().map_err(|e| no_socket(reason(&e)))?;
                return Ok((To::own(file, true).map_err(|e| no_socket(reason(&e)))?, From::File(from)));
            }
            Err(_) if o.contimeout > 0 && Instant::now() >= until => return Err(Quit::new(35, "socket.c(429)")),
            Err(e) if own.is_some() && e.raw_os_error().is_none() => {}
            Err(e) => said.push(format!("rsync: [{role}] failed to connect to {} ({}): {}", Shown(host), address.ip(), reason(&e))),
        }
    }
    Err(no_socket(said.join("\n")))
}

/// The paths that a daemon sees in PATH: another one begins at each space with the name of the module and a slash behind.
pub fn apart<'a>(path: &'a [u8], module: &[u8]) -> Vec<&'a [u8]> {
    let next = [b" ", module, b"/"].concat();
    let (mut parts, mut from) = (Vec::new(), 0);
    for at in 0..path.len() {
        if path[at..].starts_with(&next) {
            parts.push(&path[from..at]);
            from = at + 1;
        }
    }
    parts.push(&path[from..]);
    parts
}

/// What RSYNC_CONNECT_PROG says, with the host for `%H`.
fn command(program: &[u8], host: &[u8]) -> Result<Vec<u8>> {
    if !host.iter().all(|b| b.is_ascii_alphanumeric() || b"-._:%".contains(b)) {
        return Err(no_socket("unsafe host characters for RSYNC_CONNECT_PROG"));
    }
    let mut command = Vec::new();
    let mut rest = program;
    while let Some(b) = rest.first() {
        let known = match rest {
            [b'%', b'H', ..] => Some([b"'", host, b"'"].concat()),
            [b'%', b'%', ..] => Some(b"%".to_vec()),
            _ => None,
        };
        rest = &rest[if known.is_some() { 2 } else { 1 }..];
        command.extend(known.unwrap_or_else(|| vec![*b]));
    }
    Ok(command)
}
/// Run it. It ends when it sees that nobody listens, and its status says nothing.
fn run(command: &[u8]) -> io::Result<(To, From)> {
    let shell = variable("RSYNC_SHELL").filter(|shell| !shell.is_empty()).unwrap_or_else(|| b"sh".to_vec());
    let mut child = Command::new(bu_sys::os_str(&shell));
    child.arg("-c").arg(bu_sys::os_str(command)).stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = child.spawn()?;
    let ends = child.stdin.take().map(OwnedFd::from).zip(child.stdout.take().map(OwnedFd::from));
    let (to, from) = ends.ok_or(io::ErrorKind::BrokenPipe)?;
    Ok((To::own(to.into(), false)?, From::File(from.into())))
}

/// What a name of --sockopts stands for.
#[derive(Clone, Copy)]
enum Known {
    /// It is on without a value.
    Named(Setting),
    /// The number on Linux and Breenix, and on the others.
    Plain(i32, i32),
    /// A kind of service, which takes no value.
    Service(i32),
}
const KNOWN: &[(&str, Known)] = &[
    ("SO_KEEPALIVE", Known::Named(Setting::KeepAlive)),
    ("SO_REUSEADDR", Known::Named(Setting::ReuseAddress)),
    ("SO_BROADCAST", Known::Named(Setting::Broadcast)),
    ("TCP_NODELAY", Known::Named(Setting::NoDelay)),
    ("IPTOS_LOWDELAY", Known::Service(0x10)),
    ("IPTOS_THROUGHPUT", Known::Service(0x08)),
    ("SO_SNDBUF", Known::Named(Setting::SendBuffer)),
    ("SO_RCVBUF", Known::Named(Setting::ReceiveBuffer)),
    ("SO_SNDLOWAT", Known::Plain(19, 0x1003)),
    ("SO_RCVLOWAT", Known::Plain(18, 0x1004)),
    ("SO_SNDTIMEO", Known::Plain(21, 0x1005)),
    ("SO_RCVTIMEO", Known::Plain(20, 0x1006)),
];
/// Set the options of --sockopts. What is wrong with one is said, and is no error.
pub fn socket_options(fd: std::os::fd::BorrowedFd<'_>, wanted: &[u8], role: &str, say: &Say) {
    for option in wanted.split(|b| b", \t".contains(b)).filter(|option| !option.is_empty()) {
        let (name, value) = match option.iter().position(|b| *b == b'=') {
            Some(at) => (&option[..at], Some(&option[at + 1..])),
            None => (option, None),
        };
        let Some((_, known)) = KNOWN.iter().find(|(one, _)| one.as_bytes() == name) else {
            say.error(format!("Unknown socket option {}\n", Shown(name)).as_bytes());
            continue;
        };
        let number = value.map(|value| std::str::from_utf8(value).ok().and_then(|value| value.parse().ok()).unwrap_or(0));
        let result = match *known {
            Known::Named(setting) => socket::set(fd, setting, number.unwrap_or(1)),
            Known::Plain(here, there) => {
                let (level, option) = if cfg!(any(target_os = "linux", target_os = "breenix")) { (1, here) } else { (0xffff, there) };
                socket::set_bytes(fd, level, option, &number.unwrap_or(1).to_ne_bytes())
            }
            Known::Service(_) if value.is_some() => {
                say.error(format!("syntax error -- {} does not take a value\n", Shown(name)).as_bytes());
                continue;
            }
            Known::Service(kind) => socket::set(fd, Setting::TypeOfService, kind),
        };
        if let Err(e) = result {
            say.error(format!("rsync: [{role}] failed to set socket option {}: {}\n", Shown(name), reason(&e)).as_bytes());
        }
    }
}

/// A line of up to MOST bytes, without its end and without carriage returns. A longer one comes with one byte more. None is the end of the stream.
pub fn line(from: &mut In, most: usize) -> Result<Option<Vec<u8>>> {
    let line = from.get(|r| {
        let mut line = Vec::new();
        loop {
            match r.byte()? {
                b'\n' => break,
                b'\r' => continue,
                b => line.push(b),
            }
            if line.len() > most {
                return Ok(line);
            }
        }
        Ok(line)
    });
    match line {
        Ok(line) => Ok(Some(line)),
        Err(quit) if quit.place == link::LOST => Ok(None),
        Err(mut quit) => {
            quit.said = quit.said.replace("read error", "safe_read failed to read 1 bytes");
            Err(quit)
        }
    }
}
/// Ask the proxy for the connection.
fn through(proxy: &[u8], out: &Out, from: &mut In) -> Result<()> {
    out.put(|w| w.bytes(proxy));
    let gone = || no_socket("rsync: the proxy closed the connection");
    let answer = line(from, PROXY_LINE)?.ok_or_else(gone)?;
    if answer.len() > PROXY_LINE {
        return Err(no_socket("proxy response line too long"));
    }
    let status = answer.strip_prefix(b"HTTP/").and_then(|rest| rest.split(|b| *b == b' ').find(|part| !part.is_empty() && !part.contains(&b'.')));
    let status = status.filter(|_| answer.contains(&b' '));
    if status.is_none_or(|status| !status.starts_with(b"2")) {
        return Err(no_socket(format!("bad response from proxy -- {}", Shown(&answer))));
    }
    loop {
        match line(from, PROXY_LINE)?.ok_or_else(gone)? {
            header if header.is_empty() => return Ok(()),
            header if header.len() > PROXY_LINE => return Err(no_socket("proxy response header line too long")),
            _ => {}
        }
    }
}

/// What is wrong with a greeting.
pub enum Wrong {
    Nothing,
    Lacks(&'static str),
}
/// The version in the greeting of the other side, and the sums that it has for passwords.
pub fn hello(line: &[u8]) -> std::result::Result<(i32, Option<&[u8]>), Wrong> {
    let rest = line.strip_prefix(b"@RSYNCD: ").unwrap_or_default();
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return Err(Wrong::Nothing);
    }
    let number = std::str::from_utf8(&rest[..digits]).ok().and_then(|digits| digits.parse().ok()).unwrap_or(i32::MAX);
    let part = rest[digits..].strip_prefix(b".").is_some_and(|part| part.first().is_some_and(u8::is_ascii_digit));
    let sums = rest.iter().position(|b| *b == b' ').map(|at| &rest[at + 1..]);
    match () {
        () if number >= 30 && !part => Err(Wrong::Lacks("subprotocol value")),
        () if number >= 32 && sums.is_none() => Err(Wrong::Lacks("digest name list")),
        () => Ok((number, sums)),
    }
}
/// The same for a client.
fn greeting(line: &[u8]) -> Result<(i32, Option<&[u8]>)> {
    hello(line).map_err(|wrong| refused(match wrong {
        Wrong::Nothing => format!("rsync: server sent \"{}\" rather than greeting", Shown(line)),
        Wrong::Lacks(what) => format!("rsync: the server omitted the {what}: {}", Shown(line)),
    }))
}

/// Say to the daemon what is wanted of PATHS, and hear what it says ahead of the protocol. Gives its version and the
/// arguments that go in the stream with --secluded-args. Nothing follows if it only had to list its modules.
pub fn greet(
    o: &mut Options, place: &Place, pull: bool, paths: &[Vec<u8>], way: &mut Way, out: &Out, from: &mut In, role: &str, say: &Say,
) -> Result<Option<(i32, Vec<Vec<u8>>)>> {
    if way.password.is_some() {
        guard();
    }
    if way.child.is_none() {
        begin::tell_charset(o, role, say);
    }
    if let Some(proxy) = way.proxy.take().map(Secret) {
        through(&proxy.0, out, from)?;
    }
    let module = place.path.split(|b| *b == b'/').next().unwrap_or_default();
    if module.contains(&b'\n') {
        return Err(refused("rsync: the name of a module cannot have a line break"));
    }
    let mine = o.protocol.unwrap_or(begin::NEWEST);
    out.put(|w| w.bytes(format!("@RSYNCD: {mine}.0 {SUMS}\n").as_bytes()));
    let first = match line(from, 1 << 16) {
        Err(quit) if quit.place == link::RESET => None,
        first => first?,
    };
    let first = first.ok_or_else(|| refused("rsync: did not see server greeting"))?;
    let (theirs, sums) = greeting(&first)?;
    if let Some(early) = early(o, role)? {
        out.put(|w| {
            w.bytes(format!("#early_input={}\n", early.len()).as_bytes());
            w.bytes(&early);
        });
    }
    out.put(|w| {
        w.bytes(module);
        w.byte(b'\n');
    });
    let shared = mine.min(theirs);
    // No shell looks at the paths. The options are quoted as for one.
    o.protocol = Some(shared.max(0));
    // A daemon has its own character set, whatever a client says.
    if let Some(name) = &mut o.iconv {
        name.truncate(name.iter().position(|b| *b == b',').unwrap_or(name.len()));
    }
    let raw = o.secluded == Some(true) || o.old_args > 1;
    let mut args = far::arguments(o, pull, &[], |text, _| if raw { text.to_vec() } else { far::quote(text, false) });
    let paths = paths.iter().enumerate().filter(|(n, path)| *n == 0 || !path.is_empty());
    args.rest.extend(paths.map(|(_, path)| match path {
        path if path.is_empty() || path == module => [&path[..], b"/"].concat(),
        path if o.old_args > 0 => path.clone(),
        // One path stays one with this pattern of a space.
        path => apart(path, module).join(&b"[ ]"[..]),
    }));
    let secluded = o.secluded == Some(true);
    if !secluded {
        args.first.append(&mut args.rest);
    }
    if o.debug.has(debug::CMD, 1) {
        let line = |what: &str, args: &[Vec<u8>]| {
            let count = format!("  ({} args)\n", args.len());
            say.show(&[what.as_bytes(), &far::listed(args, say)[..], count.as_bytes()].concat());
        };
        line("sending daemon args:", &args.first);
        if secluded {
            line("protected args:", &args.rest);
        }
    }
    let end = if shared < 30 { b'\n' } else { 0 };
    if args.first.iter().any(|arg| arg.is_empty() || arg.contains(&end)) {
        return Err(refused("rsync: an argument cannot be told to this server"));
    }
    let mut asked = false;
    loop {
        let line = line(from, LINE)?.filter(|line| line.len() <= LINE && !line.contains(&0));
        let line = line.ok_or_else(|| refused("rsync: didn't get server startup line"))?;
        match &line[..] {
            b"@RSYNCD: OK" => break,
            b"@RSYNCD: EXIT" => return Ok(None),
            _ => {}
        }
        if let Some(challenge) = line.strip_prefix(b"@RSYNCD: AUTHREQD ") {
            if asked {
                return Err(refused("rsync: the server asks for the password twice"));
            }
            asked = true;
            let answer = answer(o, place, way.password.take(), challenge, sums, shared, role, say)?;
            out.put(|w| w.bytes(&answer));
            continue;
        }
        let text = [&say.name(&line)[..], b"\n"].concat();
        if line.starts_with(b"@ERROR") {
            say.error(&text);
            return Err(Quit::new(5, "main.c(1954)"));
        }
        if !o.no_motd {
            say.show(&text);
        }
    }
    way.password = None;

    out.put(|w| {
        for arg in &args.first {
            w.bytes(arg);
            w.byte(end);
        }
        w.byte(end);
    });
    from.restart();
    Ok(Some((theirs, args.rest)))
}
fn early(o: &Options, role: &str) -> Result<Option<Vec<u8>>> {
    let Some(name) = &o.early_input else { return Ok(None) };
    let mut bytes = Vec::new();
    let read = trust::open(name, trust::Want::File).and_then(|file| file.take(EARLY as u64 + 1).read_to_end(&mut bytes));
    read.map_err(|e| refused(format!("rsync: [{role}] failed to open {}: {}", Shown(name), reason(&e))))?;
    if bytes.len() > EARLY {
        return Err(refused(format!("{} is > {EARLY} bytes.", Shown(name))));
    }
    Ok(Some(bytes).filter(|bytes| !bytes.is_empty()))
}

/// No file with the memory of this process is written, and no other process of this user reads it.
pub fn guard() {
    let _ = bu_sys::shell::set_limit(bu_sys::shell::Limit::Core, [Some(0); 2]);
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    let _ = bu_sys::privilege::set_dumpable(false);
}
/// The line that answers a CHALLENGE.
#[allow(clippy::too_many_arguments)]
fn answer(
    o: &Options, place: &Place, password: Option<Secret>, challenge: &[u8], sums: Option<&[u8]>, shared: i32, role: &str, say: &Say,
) -> Result<Vec<u8>> {
    let sum = match sums {
        None if shared < 30 => "",
        None => "md5",
        Some(sums) => SUMS.split(' ').find(|name| sums.split(|b| *b == b' ').any(|one| one == name.as_bytes())).ok_or_else(|| {
            let text = format!("Failed to negotiate a daemon auth checksum choice.\nServer list: {}\nClient list: {SUMS}", Shown(sums));
            Quit::saying(4, "compat.c(406)", text)
        })?,
    };
    let of_system = || variable("USER").or_else(|| variable("LOGNAME"));
    let name = user(&place.host).0.map(<[u8]>::to_vec).or_else(of_system).filter(|name| !name.is_empty());
    let name = name.unwrap_or_else(|| b"nobody".to_vec());
    if name.contains(&b'\n') {
        return Err(refused("rsync: the name of the user cannot have a line break"));
    }
    guard();
    let password = match (&o.password_file, password) {
        (Some(file), _) => from_file(file, role)?,
        (None, Some(password)) => password,
        (None, None) => ask(say)?,
    };
    Ok([&name[..], b" ", digest(sum, &password.0, challenge).as_bytes(), b"\n"].concat())
}
/// The sum of a password and a challenge, by its name, or, without one, as it was before protocol 30.
pub fn digest(name: &str, password: &[u8], challenge: &[u8]) -> String {
    let old = name.is_empty();
    let sum = |parts: [&[u8]; 3]| -> Vec<u8> {
        // All at once, so that there is no other copy.
        let mut text = Secret(Vec::with_capacity(parts.iter().map(|part| part.len()).sum()));
        parts.iter().for_each(|part| text.0.extend_from_slice(part));
        match bu_hash::new(name, None) {
            Some(mut sum) => {
                sum.update(&text.0);
                sum.finish()
            }
            None => bu_ntlm::md4(&text.0).to_vec(),
        }
    };
    let result = sum([if old { &[0; 4] } else { b"" }, password, challenge]);
    // Another sum takes the memory that the first one had its last block in.
    sum([b"", b"", &[0; 63]]);
    bu_dns::text::base64(&result).trim_end_matches('=').to_owned()
}
/// The first line of --password-file that is not empty.
fn from_file(name: &[u8], role: &str) -> Result<Secret> {
    let wrong = |place, text: String| Quit::saying(1, place, text);
    let mut bytes = Secret(Vec::with_capacity(PASSWORD + 1));
    let file = match name {
        b"-" => io::stdin().as_fd().try_clone_to_owned().map(File::from),
        name => trust::open(name, trust::Want::File),
    };
    let cannot = |e| wrong("authenticate.c(247)", format!("rsync: [{role}] could not open password file {}: {}", Shown(name), reason(&e)));
    let file = file.map_err(cannot)?;
    if name != b"-" {
        let status = file.metadata().map_err(cannot)?;
        if status.mode() & 0o6 != 0 {
            return Err(wrong("authenticate.c(261)", "ERROR: password file must not be other-accessible".into()));
        }
        if bu_sys::user_ids().1 == 0 && status.uid() != 0 {
            return Err(wrong("authenticate.c(265)", "ERROR: password file must be owned by root when running as root".into()));
        }
    }
    let read = file.take(PASSWORD as u64).read_to_end(&mut bytes.0);
    let line = bytes.0.split(|b| matches!(b, b'\n' | b'\r' | 0)).find(|line| !line.is_empty()).filter(|_| read.is_ok());
    let line = line.ok_or_else(|| wrong("authenticate.c(279)", format!("ERROR: failed to read a password from {}", Shown(name))))?;
    Ok(Secret(line.to_vec()))
}
/// Ask the user at the terminal, or, without one, standard input.
fn ask(say: &Say) -> Result<Secret> {
    use bu_login::input::{Input, Stop};
    const SIGNALS: [i32; 3] = [signal::SIGINT, signal::SIGTERM, signal::SIGHUP];
    say.flush();
    let terminal = File::options().read(true).write(true).open("/dev/tty");
    let (stdin, stderr) = (io::stdin(), io::stderr());
    let input = match &terminal {
        Ok(terminal) => Input::new(terminal.as_fd(), None, &SIGNALS),
        Err(_) => Input::with_output(stdin.as_fd(), stderr.as_fd(), None, &SIGNALS),
    };
    match input.secret(b"Password: ") {
        Ok(password) => Ok(password),
        Err(Stop::End) => Ok(Secret(Vec::new())),
        Err(Stop::Signal(_)) => Err(Quit::new(20, "rsync.c(874)")),
        Err(_) => Err(refused("rsync: the password could not be read")),
    }
}

#[cfg(test)]
mod tests {
    use super::{digest, greeting};
    /// What rsync 3.5.0 answers for the password `pass` and this challenge.
    #[test]
    fn answers_and_greetings() {
        for (sum, wanted) in ANSWERS {
            assert_eq!(digest(sum, b"pass", b"chAllenge"), *wanted, "{sum}");
        }
        assert_eq!(greeting(b"@RSYNCD: 32.0 md5 md4").unwrap(), (32, Some(&b"md5 md4"[..])));
        assert_eq!(greeting(b"@RSYNCD: 29").unwrap(), (29, None));
        for wrong in ["@RSYNCD: 30", "@RSYNCD: 32.0", "@rsyncd: 32.0 md5", "@RSYNCD: x", "hello"] {
            assert_eq!(greeting(wrong.as_bytes()).unwrap_err().code, 5, "{wrong}");
        }
    }
    const ANSWERS: &[(&str, &str)] = &[
        ("sha512", "IKxE6cbh2zrwyKrwySpPHJI4RbiiyN2asju1ADrdiUmVPplnAKKxPRujcw/Gzz6DAm77e9gWma0sYoEkvMdhWQ"),
        ("sha256", "yqKvTQEw+rd86rNpKLPnJcXhNtKCSuYDtAAejSDJjJ4"), ("sha1", "tj78blBsXxUbj3qufo61ktUorU8"),
        ("md5", "9ouJDsbm4jka7ncs/VGJ5g"), ("", "IUDL1hDlNId5GQG6/UlqnA"),
    ];
}
