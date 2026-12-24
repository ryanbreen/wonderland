//! Delivery to the other hosts. Each host has a thread of its own, so that a name
//! that does not resolve, or a slow name server, never holds up the local files.
use std::{
    collections::VecDeque,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const PORT: u16 = 514;
/// The messages that wait for a host's address before new ones are dropped.
const WAITING: usize = 1024;
/// The time between two attempts to find a host's address.
const AGAIN: Duration = Duration::from_secs(30);

pub struct Forward {
    name: Vec<u8>,
    queue: SyncSender<Vec<u8>>,
    worker: JoinHandle<()>,
    full: bool,
}

fn say(name: &[u8], what: &str) {
    eprintln!(
        "syslogd: {}: {what}",
        String::from_utf8_lossy(name).escape_debug()
    );
}

/// The host's address, IPv4 first as the usual one for this service, and a socket
/// of the same family.
fn open(name: &[u8]) -> io::Result<(UdpSocket, SocketAddr)> {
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

impl Forward {
    pub fn new(name: &[u8]) -> Self {
        let (queue, messages) = sync_channel::<Vec<u8>>(WAITING);
        let host = name.to_vec();
        let worker = std::thread::spawn(move || {
            let mut waiting = VecDeque::new();
            let mut target = None;
            let mut next = Instant::now();
            let mut told = false;
            loop {
                let mut closed = false;
                if waiting.is_empty() {
                    match messages.recv() {
                        Ok(message) => waiting.push_back(message),
                        Err(_) => return,
                    }
                } else {
                    match messages.recv_timeout(next.saturating_duration_since(Instant::now())) {
                        Ok(message) if waiting.len() < WAITING => waiting.push_back(message),
                        Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => closed = true,
                    }
                }
                if target.is_none() && Instant::now() >= next {
                    match open(&host) {
                        Ok(found) => target = Some(found),
                        Err(e) => {
                            next = Instant::now() + AGAIN;
                            if !std::mem::replace(&mut told, true) {
                                say(&host, &bu_diag::file_error(&e));
                            }
                        }
                    }
                }
                if let Some((socket, address)) = &target {
                    for message in waiting.drain(..) {
                        if let Err(e) = socket.send_to(&message, address) {
                            say(&host, &bu_diag::file_error(&e));
                        }
                    }
                }
                if closed {
                    return;
                }
            }
        });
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
            self.queue.try_send(message.to_vec()),
            Err(TrySendError::Full(_))
        );
        if full && !self.full {
            say(&self.name, "too many messages wait for this host; dropping");
        }
        self.full = full;
    }
    /// Send what waits, unless the host's address is not known.
    pub fn finish(self) {
        drop(self.queue);
        let _ = self.worker.join();
    }
}
