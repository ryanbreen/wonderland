//! A connection, and the way between it and the terminal.
use crate::{
    commands::Next,
    environ::Environ,
    keys,
    options::*,
    session::{Session, Wish},
    terminal::{say, settings, Event, Input, Signals},
};
use bu_sys::{
    signal::{kill, sigaction, Sigaction, SIGINT, SIGQUIT, SIGTSTP},
    socket::{
        ahead_of_urgent, create, send_urgent, set, set_bytes, set_local, set_remote, Kind, Setting,
    },
};
use std::{
    io::{self, Read, Write},
    net::{Ipv6Addr, SocketAddr, TcpStream},
    os::fd::AsFd,
    time::Duration,
};

const TELNET: u16 = 23;
/// With this much for a server that does not read, telnet reads nothing more from it.
const FULL: usize = 64 * 1024;
/// More than a system usually holds for a program that has not read it yet.
const HELD: u64 = 8 * 1024 * 1024;

/// What an open connection has.
pub struct Link {
    stream: TcpStream,
    pub signals: Signals,
}

/// How to open a connection.
#[derive(Clone, Default)]
pub struct Way {
    /// IPv4 or IPv6 only.
    pub four: Option<bool>,
    pub local: Option<Vec<u8>>,
    /// The name to log in with.
    pub user: Option<Vec<u8>>,
}

pub struct Client {
    pub session: Session,
    pub input: Input,
    pub link: Option<Link>,
    /// The host as the user wrote it.
    pub host: Vec<u8>,
    /// The host came with the command line, so the program ends with its connection.
    pub single: bool,
    pub way: Way,
    /// What the command line says of that. It counts for each connection.
    pub given: Way,
    /// The variables without those for one connection only: its name to log in with, and
    /// what ~/.telnetrc has for its host.
    pub own: Environ,
    /// Options to ask for at the start: binary input and output.
    pub binary: [bool; 2],
    /// The user has not seen the start of the next command.
    pub hidden: bool,
    /// The input has ended, so the session does as well.
    pub ending: bool,
    /// How many bytes came from the server.
    pub received: u64,
}

/// Why a session stopped.
enum End {
    Prompt,
    Leave,
    /// The server closed the connection, or the terminal is gone.
    Lost,
    Signal(i32),
}

/// The text of an error, as the C library of the reference has it.
fn lookup(error: &io::Error) -> &'static str {
    let text = bu_diag::file_error(error);
    match text.contains("Try again") || text.contains("Temporary failure") {
        true => "Temporary failure in name resolution",
        false => "Name or service not known",
    }
}

impl Client {
    pub fn connected(&self) -> bool {
        self.link.is_some()
    }

    fn failed(&self, host: &[u8], port: &[u8], reason: &str) -> io::Result<Next> {
        let mut text = b"Server lookup failure:  ".to_vec();
        text.extend([host, b":", port, b", ", reason.as_bytes(), b"\n"].concat());
        say(&text)?;
        Ok(Next::Stay)
    }

    /// Connect to a server, and read the commands that the user has for it.
    pub fn open(&mut self, host: &[u8], given: Option<&[u8]>) -> io::Result<Next> {
        // A dash asks for the usual conversation at another port, which a port alone does not.
        let word = given.unwrap_or(b"telnet");
        let (word, asked) = match word.strip_prefix(b"-") {
            Some(rest) => (rest, true),
            None => (word, false),
        };
        let number = std::str::from_utf8(word)
            .ok()
            .and_then(|w| w.parse::<u64>().ok());
        if let Some(number) = number.filter(|n| *n == 0 || *n > 65535) {
            say(format!("Port number {number} is out of range.\n").as_bytes())?;
            return Ok(Next::Stay);
        }
        if number.is_none() && word.first().is_some_and(u8::is_ascii_digit) {
            say(&[b"Invalid port name '", word, b"'.\n"].concat())?;
            return Ok(Next::Stay);
        }
        let port = match bu_inet::service(word, b"tcp") {
            Ok(port) => port,
            Err(_) if word == b"telnet" => TELNET,
            Err(_) => {
                return self.failed(host, word, "Servname not supported for ai_socktype");
            }
        };
        let mut addresses = match bu_inet::endpoints(host, port) {
            Ok(addresses) => addresses,
            Err(e) => return self.failed(host, word, lookup(&e)),
        };
        // A name for this machine itself means IPv6 first, whichever way the file has them.
        let own = |address: &SocketAddr| address.ip() == Ipv6Addr::LOCALHOST;
        addresses.sort_by_key(|address| !own(address));
        let four = self.way.four;
        let wanted = |address: &SocketAddr| four.is_none_or(|four| address.is_ipv4() == four);
        let family = "Address family for hostname not supported";
        // The name of this machine can have an address of each kind.
        let mut locals = Vec::new();
        if let Some(name) = &self.way.local {
            let found = bu_inet::endpoints(name, 0).map_err(|e| lookup(&e));
            let reason = match found {
                Ok(found) => {
                    locals.extend(found.into_iter().filter(wanted));
                    family
                }
                Err(reason) => reason,
            };
            if locals.is_empty() {
                let reason = reason.as_bytes();
                say(&[b"Could not resolve ", &name[..], b": ", reason, b"\n"].concat())?;
                return Ok(Next::Stay);
            }
        }
        let from = |address: &SocketAddr| {
            let same = |local: &&SocketAddr| local.is_ipv4() == address.is_ipv4();
            locals.iter().find(same).copied()
        };
        addresses.retain(|to| wanted(to) && (locals.is_empty() || from(to).is_some()));
        if addresses.is_empty() {
            return self.failed(host, word, family);
        }
        let Some(stream) = self.connect(&addresses, from)? else {
            return Ok(Next::Stay);
        };
        // The mark that a server sends ahead of its text stays in its place (RFC 854).
        let (level, option) = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
            (0xffff, 0x100)
        } else {
            (1, 10)
        };
        match set_bytes(stream.as_fd(), level, option, &1i32.to_ne_bytes()) {
            // ENOPROTOOPT: Breenix has no SO_OOBINLINE, and no other place for the mark.
            Err(e) if level == 1 && e.raw_os_error() == Some(92) => {}
            set => set?,
        }
        stream.set_nonblocking(true)?;
        self.host = host.to_vec();
        self.session.restart();
        self.introduce();
        self.link = Some(Link {
            stream,
            signals: Signals::new()?,
        });
        if !self.session.toggles.skip {
            match self.startup()? {
                Next::Exit => return Ok(Next::Exit),
                _ if self.link.is_none() => return Ok(Next::Stay),
                _ => {}
            }
        }
        if asked || given.is_none() {
            self.session.greet(self.binary)?;
        }
        let shown = keys::show(self.session.keys.escape);
        let text = [b"Connected to ", host, b".\nEscape character is '"].concat();
        say(&[&text, shown.as_bytes(), b"'.\n"].concat())?;
        // The lines of the greeting go before the mode for them.
        Ok(Next::Resume)
    }

    fn connect(
        &mut self,
        addresses: &[SocketAddr],
        from: impl Fn(&SocketAddr) -> Option<SocketAddr>,
    ) -> io::Result<Option<TcpStream>> {
        for (at, &address) in addresses.iter().enumerate() {
            say(format!("Trying {}...\n", bu_inet::presentation(address.ip())).as_bytes())?;
            let fd = create(address, Kind::Stream)?;
            self.debug(fd.as_fd());
            if let Some(local) = from(&address) {
                if let Err(e) = set_local(fd.as_fd(), local) {
                    bu_sys::eprintln!("telnet: bind: {}", bu_inet::reason(&e));
                    return Ok(None);
                }
            }
            let reason = match set_remote(fd.as_fd(), address, None) {
                Ok(()) => return Ok(Some(TcpStream::from(fd))),
                Err(e) => bu_inet::reason(&e),
            };
            if at + 1 < addresses.len() {
                bu_sys::eprintln!("Connection failed: {reason}");
            } else {
                bu_sys::eprintln!("telnet: Unable to connect to remote host: {reason}");
            }
        }
        Ok(None)
    }
    fn debug(&self, fd: std::os::fd::BorrowedFd<'_>) {
        if self.session.toggles.debug {
            if let Err(e) = set(fd, Setting::Debug, 1) {
                bu_sys::eprintln!("setsockopt (SO_DEBUG): {}", bu_inet::reason(&e));
            }
        }
    }
    /// The user turned the records of the system on.
    pub fn debug_now(&self) {
        if let Some(link) = &self.link {
            self.debug(link.stream.as_fd());
        }
    }

    pub fn close(&mut self) -> io::Result<()> {
        // What the user sent goes first.
        let _ = self.send(true);
        self.link = None;
        self.session.variables = self.own.clone();
        say(b"Connection closed.\n")
    }

    /// Send what waits for the server. The rest goes later, unless this waits.
    fn send(&mut self, wait: bool) -> io::Result<()> {
        let Some(link) = &self.link else {
            return Ok(());
        };
        let session = &mut self.session;
        if wait {
            link.stream.set_nonblocking(false)?;
            link.stream
                .set_write_timeout(Some(Duration::from_secs(1)))?;
        }
        while !session.out.is_empty() {
            // The mark is two bytes. The first one goes as urgent, so that the urgent pointer
            // of TCP names the second one, the last byte that hurries (RFC 1122, 4.2.2.4).
            let sent = match session.urgent.first().copied() {
                Some(0) => send_urgent(link.stream.as_fd(), &session.out[..1]).map(|()| 1),
                limit => (&link.stream).write(&session.out[..limit.unwrap_or(session.out.len())]),
            };
            let count = match sent {
                Ok(count) => count,
                // A signal that ends the program ends the wait.
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    if link.signals.ended() {
                        return Ok(());
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            };
            let gone: Vec<_> = session.out.drain(..count).collect();
            session.urgent.retain(|&start| start >= count);
            session.urgent.iter_mut().for_each(|start| *start -= count);
            if session.trace.network {
                session.trace.dump('>', &gone)?;
            }
        }
        Ok(())
    }

    /// Until the program ends.
    pub fn run(&mut self, mut next: Next) -> io::Result<()> {
        loop {
            if self.connected() && next == Next::Resume {
                let end = self.converse();
                self.input.apply(None);
                match end? {
                    End::Prompt => {
                        self.session.refresh();
                        say(b"\n")?;
                    }
                    End::Leave => {
                        say(b"\n")?;
                        self.close()?;
                        if self.single {
                            return Ok(());
                        }
                    }
                    End::Lost => {
                        self.link = None;
                        bu_sys::stdout().flush()?;
                        return bu_sys::messages()
                            .write_all(b"Connection closed by foreign host.\n");
                    }
                    End::Signal(signal) => {
                        self.link = None;
                        // The program ends as it would without the terminal to set back.
                        sigaction(signal, Some(&Sigaction::default_action()), None)?;
                        return kill(std::process::id() as i32, signal);
                    }
                }
            }
            next = self.prompt()?;
            if next == Next::Exit {
                return Ok(());
            }
        }
    }

    /// Pass text on in both directions until something ends that.
    fn converse(&mut self) -> io::Result<End> {
        let mut bytes = vec![0; 64 * 1024];
        self.session.begin();
        self.session.size = self.input.size();
        loop {
            if !self.settle() {
                return Ok(End::Lost);
            }
            if self.send(false).is_err() {
                return Ok(End::Lost);
            }
            bu_sys::stdout().flush()?;
            if let Some(end) = self.signals()? {
                return Ok(end);
            }
            let Some(link) = &self.link else {
                return Ok(End::Lost);
            };
            // While the server does not read, a file waits. The keys of a user do not, as one
            // of them leads out of here.
            let idle = self.session.out.is_empty();
            let room = self.session.out.len() < FULL;
            let input = (idle || self.input.terminal.is_some()).then(|| self.input.fd());
            let kept = input.is_some() && self.input.waits();
            let now = Some(Duration::ZERO);
            let ready = if kept {
                bu_inet::ready_either(&link.stream, None, now).map(|(remote, _)| (remote, true))
            } else if idle {
                bu_inet::ready_either(&link.stream, input, None)
            } else {
                let stream = link.stream.as_fd();
                let readers: Vec<_> = room.then_some(stream).into_iter().chain(input).collect();
                bu_sys::terminal::poll_any(&readers, &[stream], -1)
                    .and_then(|()| bu_inet::ready_either(&stream, input, now))
            };
            let (remote, local) = match ready {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                ready => ready?,
            };
            // A signal came before the rest of the keys.
            if let Some(end) = self.signals()? {
                return Ok(end);
            }
            if remote && room {
                if let Some(end) = self.remote(&mut bytes)? {
                    return Ok(end);
                }
            }
            if local {
                let count = match self.input.read(&mut bytes) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Ok(End::Lost),
                    Ok(count) => count,
                };
                if let Some(end) = self.keys(&bytes[..count])? {
                    return Ok(end);
                }
            }
        }
    }
    /// Set the terminal for a new mode. This is false when the terminal is gone.
    fn settle(&mut self) -> bool {
        if !std::mem::take(&mut self.session.changed) {
            return true;
        }
        let session = &self.session;
        let new = session.terminal.as_ref();
        let new = new.map(|old| settings(old, session.mode(), &session.keys, !session.linemode()));
        self.input.apply(new.as_ref())
    }
    /// Show what the server sent.
    fn remote(&mut self, bytes: &mut [u8]) -> io::Result<Option<End>> {
        let Some(link) = &mut self.link else {
            return Ok(Some(End::Lost));
        };
        // A server that hurries a mark says that no text ahead of it matters (RFC 854).
        let stale = ahead_of_urgent(link.stream.as_fd())?;
        let count = match link.stream.read(bytes) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(None);
            }
            Ok(0) | Err(_) => return Ok(Some(End::Lost)),
            Ok(count) => count,
        };
        self.received += count as u64;
        if self.session.trace.network {
            self.session.trace.dump('<', &bytes[..count])?;
        }
        let mut text = self.session.receive(&bytes[..count])?;
        if stale {
            text.clear();
        }
        // The echo goes off before a question for a password shows.
        if !self.settle() {
            return Ok(Some(End::Lost));
        }
        if let Some(end) = self.show(&text)? {
            return Ok(Some(end));
        }
        if self.session.trace.terminal {
            self.session.trace.dump('>', &text)?;
        }
        Ok(None)
    }
    /// Write text. Signals count while the output waits for its reader.
    fn show(&mut self, mut text: &[u8]) -> io::Result<Option<End>> {
        bu_sys::stdout().flush()?;
        while !text.is_empty() {
            match bu_sys::Stdout.write(text) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                // A signal can cut it short as well.
                Ok(count) => text = &text[count..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
            if let Some(end) = self.signals()? {
                return Ok(Some(end));
            }
        }
        Ok(None)
    }
    fn keys(&mut self, keys: &[u8]) -> io::Result<Option<End>> {
        if self.session.trace.terminal && !keys.is_empty() {
            self.session.trace.dump('<', keys)?;
        }
        if keys.is_empty() {
            if self.input.terminal.is_none() {
                return self.finish().map(Some);
            }
            // The key for the end does this, and so does a terminal that is gone.
            if bu_sys::terminal_attributes(self.input.fd()).is_err() {
                return Ok(Some(End::Lost));
            }
            return self.session.end_key().map(|()| None);
        }
        let echo = self.session.mode().echo;
        let (used, wish) = self.session.typed(keys)?;
        Ok(match wish {
            None => None,
            Some(Wish::Leave) => Some(End::Leave),
            Some(Wish::Suspend) => {
                self.suspend()?;
                None
            }
            Some(Wish::Prompt) => {
                self.input.keep(&keys[used..]);
                // Only a terminal that echoes has shown the rest.
                self.hidden = self.input.terminal.is_none() || !echo;
                Some(End::Prompt)
            }
        })
    }
    /// The end of the input closes the connection, after what the server has already sent.
    /// A greeting that is on its way gets this long to arrive, as without that it is chance
    /// whether it shows. A server that never stops gets no more than it can have sent by now.
    fn finish(&mut self) -> io::Result<End> {
        self.ending = true;
        self.session.finish_keys();
        let mut grace = Duration::from_millis(20);
        let mut bytes = vec![0; 64 * 1024];
        let last = self.received + HELD;
        loop {
            let sent = self.send(true).is_ok() && self.session.out.is_empty();
            if let Some(end) = self.signals()? {
                return Ok(end);
            }
            let Some(link) = self.link.as_ref().filter(|_| sent && self.received < last) else {
                return Ok(End::Lost);
            };
            let time = Some(std::mem::take(&mut grace));
            match bu_inet::ready(&link.stream, false, time) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
                Ok((false, _)) => return Ok(End::Lost),
                Ok(_) => {}
            }
            if let Some(end) = self.remote(&mut bytes)? {
                return Ok(end);
            }
        }
    }
    /// Act on the signals that came.
    fn signals(&mut self) -> io::Result<Option<End>> {
        while let Some(event) = self.link.as_mut().and_then(|link| link.signals.next()) {
            let trap = self.session.mode().trap;
            match event {
                // Nobody is there to talk to the server.
                Event::Interrupt if self.ending => return Ok(Some(End::Signal(SIGINT))),
                Event::Quit if self.ending => return Ok(Some(End::Signal(SIGQUIT))),
                Event::Interrupt if trap => self.session.interrupt(IP)?,
                Event::Quit if trap => self.session.quit_key()?,
                Event::Suspend if trap => self.session.interrupt(SUSP)?,
                Event::Interrupt => return Ok(Some(End::Leave)),
                Event::Quit => {}
                Event::Suspend => self.suspend()?,
                Event::Resized => {
                    self.session.size = self.input.size();
                    self.session.send_size()?;
                }
                Event::End(signal) => return Ok(Some(End::Signal(signal))),
            }
            if self.send(false).is_err() {
                return Ok(Some(End::Lost));
            }
        }
        Ok(None)
    }
    /// Stop, as the shell expects it from all programs of a job, and go on later.
    pub fn suspend(&mut self) -> io::Result<()> {
        self.input.apply(None);
        let mut old = Sigaction::default();
        sigaction(SIGTSTP, Some(&Sigaction::default_action()), Some(&mut old))?;
        kill(0, SIGTSTP)?;
        sigaction(SIGTSTP, Some(&old), None)?;
        let size = self.input.size();
        if self.session.size != size {
            self.session.size = size;
            self.session.send_size()?;
        }
        self.session.changed = true;
        Ok(())
    }
    /// The signal of the user at the prompt. Another one ends the program.
    pub fn interrupted(&mut self) -> io::Result<()> {
        while let Some(event) = self.link.as_mut().and_then(|link| link.signals.next()) {
            match event {
                Event::End(signal) => {
                    sigaction(signal, Some(&Sigaction::default_action()), None)?;
                    kill(std::process::id() as i32, signal)?;
                }
                Event::Suspend => self.suspend()?,
                Event::Resized => {
                    self.session.size = self.input.size();
                    self.session.send_size()?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
