//! The names of the hosts that send messages. They are looked up on other threads, so
//! that a slow name server delays only the messages of the host that it is asked about.
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::IpAddr,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant},
};

/// The time that a name server gets for an answer, and how long an answer holds.
const PATIENCE: Duration = Duration::from_secs(5);
const FRESH: Duration = Duration::from_secs(600);
/// Anybody can send a message with any address. These bound what that costs. A message
/// beyond them has the address in the place of the name.
const LOOKUPS: usize = 16;
const WAITING: usize = 1024;
const KNOWN: usize = 4096;

type LookUp = fn(IpAddr) -> Option<Vec<u8>>;
type Answer = (IpAddr, Vec<u8>);

pub struct Names<T> {
    look_up: LookUp,
    known: HashMap<IpAddr, (Vec<u8>, Instant)>,
    /// The messages of the hosts that are being looked up.
    waiting: HashMap<IpAddr, Vec<T>>,
    count: usize,
    answers: (Sender<Answer>, Receiver<Answer>),
    /// A byte arrives here with each answer.
    bell: (UnixStream, UnixStream),
    list: Vec<Vec<u8>>,
    domains: Vec<Vec<u8>>,
}

fn look_up(ip: IpAddr) -> Option<Vec<u8>> {
    if !ip.is_loopback() {
        return bu_dns::name_of(ip, PATIENCE);
    }
    // No name server knows the loopback addresses.
    bu_inet::hosts_name(ip).or_else(|| match ip.to_string().as_str() {
        "127.0.0.1" | "::1" => Some(b"localhost".to_vec()),
        _ => None,
    })
}

impl<T> Names<T> {
    /// A name in the list is cut to its first part, and so is one in the domains.
    pub fn new(list: Vec<Vec<u8>>, domains: Vec<Vec<u8>>) -> io::Result<Self> {
        Self::with(list, domains, look_up)
    }

    fn with(list: Vec<Vec<u8>>, domains: Vec<Vec<u8>>, look_up: LookUp) -> io::Result<Self> {
        let bell = UnixStream::pair()?;
        bell.0.set_nonblocking(true)?;
        bell.1.set_nonblocking(true)?;
        Ok(Self {
            look_up,
            known: HashMap::new(),
            waiting: HashMap::new(),
            count: 0,
            answers: channel(),
            bell,
            list,
            domains,
        })
    }

    pub fn bell(&self) -> BorrowedFd<'_> {
        self.bell.0.as_fd()
    }

    fn short(&self, name: Vec<u8>) -> Vec<u8> {
        let Some(dot) = name.iter().position(|&b| b == b'.') else {
            return name;
        };
        let domain = &name[dot + 1..];
        let cut = self.list.iter().any(|n| n.eq_ignore_ascii_case(&name))
            || self.domains.iter().any(|d| d.eq_ignore_ascii_case(domain));
        if cut {
            name[..dot].to_vec()
        } else {
            name
        }
    }

    /// The host's name and the message, or nothing while the host is looked up.
    pub fn of(&mut self, ip: IpAddr, message: T) -> Option<(Vec<u8>, T)> {
        let ip = ip.to_canonical();
        if let Some(waiting) = self.waiting.get_mut(&ip) {
            if self.count >= WAITING {
                return Some((ip.to_string().into_bytes(), message));
            }
            waiting.push(message);
            self.count += 1;
            return None;
        }
        if let Some((name, since)) = self.known.get(&ip) {
            if since.elapsed() < FRESH {
                return Some((name.clone(), message));
            }
        }
        if self.waiting.len() < LOOKUPS && self.count < WAITING {
            let (tell, look_up) = (self.answers.0.clone(), self.look_up);
            if let Ok(mut bell) = self.bell.1.try_clone() {
                let ask = move || {
                    let name = look_up(ip).unwrap_or_else(|| ip.to_string().into_bytes());
                    let _ = tell.send((ip, name));
                    let _ = bell.write(b".");
                };
                if std::thread::Builder::new().spawn(ask).is_ok() {
                    self.waiting.insert(ip, vec![message]);
                    self.count += 1;
                    return None;
                }
            }
        }
        Some((ip.to_string().into_bytes(), message))
    }

    /// The messages whose hosts have a name now.
    pub fn answered(&mut self) -> Vec<(Vec<u8>, T)> {
        let mut bytes = [0; 64];
        while (&self.bell.0).read(&mut bytes).is_ok_and(|n| n > 0) {}
        let mut ready = Vec::new();
        while let Ok((ip, name)) = self.answers.1.try_recv() {
            let name = self.short(name);
            let messages = self.waiting.remove(&ip).unwrap_or_default();
            self.count -= messages.len();
            ready.extend(messages.into_iter().map(|message| (name.clone(), message)));
            if self.known.len() >= KNOWN {
                self.known.clear();
            }
            self.known.insert(ip, (name, Instant::now()));
        }
        ready
    }

    /// The messages whose hosts have no name yet, at the end.
    pub fn rest(&mut self) -> Vec<(Vec<u8>, T)> {
        let mut ready = self.answered();
        for (ip, messages) in self.waiting.drain() {
            let name = ip.to_string().into_bytes();
            ready.extend(messages.into_iter().map(|message| (name.clone(), message)));
        }
        self.count = 0;
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SLOW: Mutex<()> = Mutex::new(());
    fn look_up(ip: IpAddr) -> Option<Vec<u8>> {
        match ip.to_string().as_str() {
            "192.0.2.1" => {
                drop(SLOW.lock());
                Some(b"slow.example.org".to_vec())
            }
            "192.0.2.2" => Some(b"quick.example.com".to_vec()),
            _ => None,
        }
    }

    #[test]
    fn a_slow_name_holds_up_only_its_host() {
        let ip = |n: u8| IpAddr::from([192, 0, 2, n]);
        let domain = vec![b"example.org".to_vec()];
        let mut names = Names::with(Vec::new(), domain, look_up).unwrap();
        let wait = |names: &mut Names<u8>| {
            bu_sys::terminal::poll_inputs(&[names.bell()], 10_000).unwrap();
            names.answered()
        };
        let held = SLOW.lock().unwrap();
        assert!(names.of(ip(1), 1).is_none());
        assert!(names.of(ip(2), 2).is_none());
        assert_eq!(wait(&mut names), [(b"quick.example.com".to_vec(), 2)]);
        assert!(names.of(ip(2), 3).is_some());
        assert!(names.of(ip(1), 4).is_none());
        drop(held);
        let slow = b"slow".to_vec();
        assert_eq!(wait(&mut names), [(slow.clone(), 1), (slow.clone(), 4)]);
        assert_eq!(names.of(ip(1), 5), Some((slow, 5)));
        assert!(names.of(ip(3), 6).is_none());
        assert_eq!(names.rest(), [(b"192.0.2.3".to_vec(), 6)]);
        // An IPv4 address that an IPv6 socket gives is the same host.
        let mapped = IpAddr::from([0, 0, 0, 0, 0, 0xffff, 0xc000, 0x201]);
        assert!(names.of(mapped, 7).is_some());
    }
}
