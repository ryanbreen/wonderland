//! Delivery to the other hosts. Each host has a thread of its own, so that a name
//! that does not resolve, or a slow name server, never holds up the local files.
use std::{
    collections::VecDeque,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

const PORT: u16 = 514;
/// The messages that wait for a host's address before new ones are dropped.
const WAITING: usize = 1024;
/// The time between two lookups of a host. An address that was found can change too.
const AGAIN: Duration = Duration::from_secs(30);
/// How long messages wait for a new address before they go to the old one.
const PATIENCE: Duration = Duration::from_secs(1);

/// A socket, and the address to send to.
type Target = (UdpSocket, SocketAddr);
type LookUp = fn(&[u8]) -> io::Result<Target>;

pub struct Forward {
    name: Vec<u8>,
    queue: SyncSender<Option<Vec<u8>>>,
    worker: JoinHandle<()>,
    full: bool,
}

fn say(name: &[u8], what: &str) {
    bu_sys::eprintln!(
        "syslogd: {}: {what}",
        String::from_utf8_lossy(name).escape_debug()
    );
}

/// The host's address, IPv4 first as the usual one for this service, and a socket
/// of the same family.
fn open(name: &[u8]) -> io::Result<Target> {
    let name = std::str::from_utf8(name)
        .ok()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid host name"))?;
    let found: Vec<_> = (name, PORT).to_socket_addrs()?.collect();
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address for the host");
    for wanted in [true, false] {
        for address in found.iter().filter(|a| a.is_ipv4() == wanted) {
            let any: IpAddr = if wanted {
                Ipv4Addr::UNSPECIFIED.into()
            } else {
                Ipv6Addr::UNSPECIFIED.into()
            };
            match UdpSocket::bind((any, 0)) {
                Ok(socket) => return Ok((socket, *address)),
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}

/// Look a host up on a thread of its own, so that a slow answer can be left waiting.
fn ask(look_up: LookUp, name: &[u8]) -> Receiver<io::Result<Target>> {
    let (tell, answer) = sync_channel(1);
    let (name, failed) = (name.to_vec(), tell.clone());
    let started = Builder::new().spawn(move || {
        let _ = tell.send(look_up(&name));
    });
    if let Err(e) = started {
        let _ = failed.send(Err(e));
    }
    answer
}

/// Send the queue's messages to the host until the queue is closed. `None` asks for
/// the address anew.
fn work(host: &[u8], queue: &Receiver<Option<Vec<u8>>>, look_up: LookUp) {
    let mut waiting = VecDeque::new();
    let mut target: Option<Target> = None;
    let mut asked = None;
    let mut next = Instant::now();
    let mut told = false;
    loop {
        let got = if waiting.is_empty() {
            queue.recv().map_err(RecvTimeoutError::from)
        } else {
            queue.recv_timeout(next.saturating_duration_since(Instant::now()))
        };
        let closed = matches!(got, Err(RecvTimeoutError::Disconnected));
        match got {
            Ok(Some(message)) if waiting.len() < WAITING => waiting.push_back(message),
            Ok(None) => (next, told) = (Instant::now(), false),
            _ => {}
        }
        if asked.is_none() && Instant::now() >= next {
            asked = Some((Instant::now(), ask(look_up, host)));
        }
        if let Some((since, answer)) = &asked {
            // Messages do not wait long for a new address while there is an old one.
            let limit = match target {
                Some(_) => PATIENCE.saturating_sub(since.elapsed()),
                None => Duration::MAX,
            };
            let found = match answer.recv_timeout(limit) {
                Ok(found) => Some(found),
                Err(RecvTimeoutError::Timeout) => None,
                Err(e) => Some(Err(io::Error::other(e))),
            };
            if let Some(found) = found {
                (asked, next) = (None, Instant::now() + AGAIN);
                match found {
                    Ok(found) => target = Some(found),
                    Err(e) if target.is_none() && !told => {
                        told = true;
                        say(host, &bu_diag::file_error(&e));
                    }
                    Err(_) => {}
                }
            }
        }
        if let Some((socket, address)) = &target {
            for message in waiting.drain(..) {
                if let Err(e) = socket.send_to(&message, address) {
                    say(host, &bu_diag::file_error(&e));
                }
            }
        }
        if closed {
            return;
        }
    }
}

impl Forward {
    pub fn new(name: &[u8]) -> Self {
        Self::with(name, open)
    }
    fn with(name: &[u8], look_up: LookUp) -> Self {
        let (queue, messages) = sync_channel(WAITING);
        let host = name.to_vec();
        let worker = std::thread::spawn(move || work(&host, &messages, look_up));
        Self {
            name: name.to_vec(),
            queue,
            worker,
            full: false,
        }
    }
    pub fn name(&self) -> &[u8] {
        &self.name
    }
    /// Hand a message over without waiting.
    pub fn send(&mut self, message: &[u8]) {
        let full = matches!(
            self.queue.try_send(Some(message.to_vec())),
            Err(TrySendError::Full(_))
        );
        if full && !self.full {
            say(&self.name, "too many messages wait for this host; dropping");
        }
        self.full = full;
    }
    /// Look the host up again soon. What waits for its address keeps waiting. A full
    /// queue means that a lookup is under way.
    pub fn renew(&self) {
        let _ = self.queue.try_send(None);
    }
    /// Send what waits, unless the host's address is not known, for no longer than this.
    pub fn finish(self, limit: Duration) {
        drop(self.queue);
        let end = Instant::now() + limit;
        while !self.worker.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ADDRESS: Mutex<Option<SocketAddr>> = Mutex::new(None);
    fn look_up(_: &[u8]) -> io::Result<Target> {
        let address = *ADDRESS.lock().unwrap();
        let address = address.ok_or(io::ErrorKind::NotFound)?;
        Ok((UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?, address))
    }

    #[test]
    fn messages_outlive_a_reload_and_follow_the_host() {
        let host = || {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let limit = Some(Duration::from_secs(10));
            socket.set_read_timeout(limit).unwrap();
            socket
        };
        let next = |socket: &UdpSocket| {
            let mut buf = [0; 16];
            let n = socket.recv(&mut buf).unwrap();
            buf[..n].to_vec()
        };
        let (first, second) = (host(), host());
        let mut forward = Forward::with(b"host", look_up);
        forward.send(b"one");
        forward.renew();
        forward.send(b"two");
        std::thread::sleep(Duration::from_millis(50));
        *ADDRESS.lock().unwrap() = first.local_addr().ok();
        forward.renew();
        assert_eq!([next(&first), next(&first)], [b"one", b"two"]);
        *ADDRESS.lock().unwrap() = second.local_addr().ok();
        forward.renew();
        forward.send(b"three");
        assert_eq!(next(&second), b"three");
        // Without an answer the old address stays.
        *ADDRESS.lock().unwrap() = None;
        forward.renew();
        forward.send(b"four");
        assert_eq!(next(&second), b"four");
        forward.finish(Duration::from_secs(10));
    }
}
