//! Delivery to the other hosts. Each host has a thread of its own, so that a name
//! that does not resolve, or a slow name server, never holds up the local files.
use std::{
    collections::VecDeque,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex, PoisonError,
    },
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

const PORT: u16 = 514;
/// The messages that wait for a host's address before new ones are dropped.
const WAITING: usize = 1024;
/// The bytes of those messages, as a long record can be as large as many short ones.
const ROOM: usize = 1024 * 1024;
/// The time between two lookups of a host. An address that was found can change too.
const AGAIN: Duration = Duration::from_secs(30);
/// How long messages wait for a new address before they go to the old one.
const PATIENCE: Duration = Duration::from_secs(1);
/// The time between two tries to send where the socket has no room.
const PAUSE: Duration = Duration::from_millis(5);

/// A socket, and the address to send to.
type Target = (UdpSocket, SocketAddr);
type LookUp = fn(&[u8]) -> io::Result<Target>;

pub struct Forward {
    name: Vec<u8>,
    queue: SyncSender<Option<Vec<u8>>>,
    worker: JoinHandle<()>,
    state: Arc<State>,
}

/// What the thread and its owner know of a host.
#[derive(Default)]
struct State {
    /// The messages that are not sent yet, and their bytes.
    count: AtomicUsize,
    held: AtomicUsize,
    /// The messages that were not sent and never will be, since the last report of them.
    lost: AtomicUsize,
    /// The last message could not be sent.
    failing: AtomicBool,
    /// What went wrong with the host, for the log.
    told: Mutex<Vec<String>>,
    /// The owner has told how many messages were not sent, so none goes out any more. The
    /// thread holds it while it sends one and counts it, but never while it waits, because
    /// the owner writes the local files too.
    over: Mutex<bool>,
}
impl State {
    fn say(&self, name: &[u8], what: &str) {
        let text = format!("{}: {what}", String::from_utf8_lossy(name).escape_debug());
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        told.push(text);
    }
    fn say_lost(&self, name: &[u8], count: usize) {
        let were = if count == 1 { " was" } else { "s were" };
        self.say(name, &format!("{count} message{were} not sent"));
    }
    fn gone(&self, message: &[u8]) {
        self.held.fetch_sub(message.len(), Ordering::Relaxed);
        self.count.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The host's address, IPv4 first as the usual one for this service, and a socket
/// of the same family.
fn open(name: &[u8]) -> io::Result<Target> {
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid host name",
        ));
    }
    let found = bu_inet::endpoints(name, PORT)?;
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
fn work(host: &[u8], queue: &Receiver<Option<Vec<u8>>>, state: &State, look_up: LookUp) {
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
            Ok(Some(message)) => waiting.push_back(message),
            // An answer from before this can be out of date.
            Ok(None) => (asked, next, told) = (None, Instant::now(), false),
            Err(_) => {}
        }
        if closed && waiting.is_empty() {
            return;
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
                    Ok(found) => {
                        // Without this a send waits for room in the socket.
                        if let Err(e) = found.0.set_nonblocking(true) {
                            state.say(host, &bu_diag::file_error(&e));
                        }
                        target = Some(found);
                    }
                    Err(e) if target.is_none() && !told => {
                        told = true;
                        state.say(host, &bu_diag::file_error(&e));
                    }
                    Err(_) => {}
                }
            }
        }
        if let Some((socket, address)) = &target {
            while let Some(message) = waiting.front() {
                // Its owner may give up during a lookup that takes long.
                let over = state.over.lock().unwrap_or_else(PoisonError::into_inner);
                if *over {
                    return;
                }
                let sent = socket.send_to(message, address);
                if matches!(&sent, Err(e) if e.kind() == io::ErrorKind::WouldBlock) {
                    drop(over);
                    std::thread::sleep(PAUSE);
                    continue;
                }
                let failed = state.failing.swap(sent.is_err(), Ordering::Relaxed);
                if let Err(e) = sent {
                    state.lost.fetch_add(1, Ordering::Relaxed);
                    if !failed {
                        state.say(host, &bu_diag::file_error(&e));
                    }
                }
                state.gone(message);
                waiting.pop_front();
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
        let state = Arc::new(State::default());
        let shared = Arc::clone(&state);
        let worker = std::thread::spawn(move || work(&host, &messages, &shared, look_up));
        Self {
            name: name.to_vec(),
            queue,
            worker,
            state,
        }
    }
    pub fn name(&self) -> &[u8] {
        &self.name
    }
    /// Hand a message over without waiting.
    pub fn send(&mut self, message: &[u8]) {
        let (state, size) = (&self.state, message.len());
        let bytes = state.held.fetch_add(size, Ordering::Relaxed) + size;
        let count = state.count.fetch_add(1, Ordering::Relaxed);
        let full = count >= WAITING
            || bytes > ROOM
            || matches!(
                self.queue.try_send(Some(message.to_vec())),
                Err(TrySendError::Full(_))
            );
        if full {
            state.gone(message);
            if state.lost.fetch_add(1, Ordering::Relaxed) == 0 {
                let what = "too many messages wait for this host; dropping";
                state.say(&self.name, what);
            }
        }
    }
    /// What went wrong with this host since the last time. How many messages are lost is told once
    /// others go out again.
    pub fn news(&self) -> Vec<String> {
        let state = &self.state;
        let idle = state.count.load(Ordering::Relaxed) == 0;
        if idle && !state.failing.load(Ordering::Relaxed) {
            match state.lost.swap(0, Ordering::Relaxed) {
                0 => {}
                lost => state.say_lost(&self.name, lost),
            }
        }
        let mut told = state.told.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut told)
    }
    /// Look the host up again soon. What waits for its address keeps waiting. A full
    /// queue means that a lookup is under way.
    pub fn renew(&self) {
        let _ = self.queue.try_send(None);
    }
    /// Send what waits, unless the host's address is not known, for no longer than this. The
    /// result is what went wrong, and what it counts as not sent never is.
    pub fn finish(self, limit: Duration) -> Vec<String> {
        drop(self.queue);
        let end = Instant::now() + limit;
        while !self.worker.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = &self.state;
        *state.over.lock().unwrap_or_else(PoisonError::into_inner) = true;
        let left = state.count.load(Ordering::Relaxed) + state.lost.load(Ordering::Relaxed);
        if left > 0 {
            state.say_lost(&self.name, left);
        }
        let mut told = state.told.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut told)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ADDRESS: Mutex<Option<SocketAddr>> = Mutex::new(None);
    fn look_up(_: &[u8]) -> io::Result<Target> {
        let address = *ADDRESS.lock().unwrap();
        let address = address.ok_or(io::ErrorKind::NotFound)?;
        Ok((UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?, address))
    }

    static ASKED: AtomicUsize = AtomicUsize::new(0);
    static ANSWERS: Mutex<()> = Mutex::new(());
    fn count(_: &[u8]) -> io::Result<Target> {
        ASKED.fetch_add(1, Ordering::Relaxed);
        drop(ANSWERS.lock());
        Err(io::ErrorKind::NotFound.into())
    }

    #[test]
    fn a_host_costs_no_more_than_its_messages_need() {
        let limit = Duration::from_secs(10);
        let asked = |number| {
            let end = Instant::now() + limit;
            while ASKED.load(Ordering::Relaxed) < number && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(ASKED.load(Ordering::Relaxed), number);
        };
        // A queue that got nothing asks for no address.
        Forward::with(b"host", count).finish(limit);
        asked(0);
        // A reload asks again, whether or not an answer from before it came.
        let forward = Forward::with(b"host", count);
        forward.renew();
        asked(1);
        std::thread::sleep(Duration::from_millis(20));
        forward.renew();
        asked(2);
        forward.finish(limit);
        // Long messages leave no room before there are many.
        let held = ANSWERS.lock().unwrap();
        let mut forward = Forward::with(b"host", count);
        for _ in 0..100 {
            forward.send(&[b'x'; 60_000]);
        }
        let state = Arc::clone(&forward.state);
        let load = |number: &AtomicUsize| number.load(Ordering::Relaxed);
        let fit = ROOM / 60_000;
        assert_eq!(
            (load(&state.held), load(&state.lost)),
            (fit * 60_000, 100 - fit)
        );
        forward.send(b"short");
        assert_eq!(
            (load(&state.count), load(&state.lost)),
            (fit + 1, 100 - fit)
        );
        drop(held);
        forward.finish(limit);
    }

    static HOST: Mutex<Option<SocketAddr>> = Mutex::new(None);
    fn found(_: &[u8]) -> io::Result<Target> {
        let address = *HOST.lock().unwrap();
        let address = address.ok_or(io::ErrorKind::NotFound)?;
        Ok((UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?, address))
    }

    /// The log hears of each message that a host does not get.
    #[test]
    fn what_is_lost_is_told() {
        let limit = Duration::from_secs(10);
        // Wait until the thread has said so many things.
        let news = |forward: &Forward, count| {
            let (mut told, end) = (Vec::new(), Instant::now() + limit);
            while told.len() < count && Instant::now() < end {
                told.extend(forward.news());
                std::thread::sleep(Duration::from_millis(1));
            }
            told
        };
        let mut forward = Forward::with(b"host", found);
        for _ in 0..2000 {
            forward.send(b"text");
        }
        let mut told = news(&forward, 2);
        told.sort();
        let full = "host: too many messages wait for this host; dropping";
        assert!(told.len() == 2 && told[1] == full, "{told:?}");
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        *HOST.lock().unwrap() = socket.local_addr().ok();
        forward.renew();
        assert_eq!(news(&forward, 1), ["host: 976 messages were not sent"]);
        // No datagram is as long as this.
        forward.send(&[b'x'; 70_000]);
        assert_eq!(news(&forward, 1).len(), 1);
        forward.send(b"text");
        assert_eq!(news(&forward, 1), ["host: 1 message was not sent"]);
        assert!(forward.finish(limit).is_empty());
        // What waits when the program ends goes nowhere.
        *HOST.lock().unwrap() = None;
        let mut forward = Forward::with(b"host", found);
        forward.send(b"text");
        forward.send(b"text");
        let told = forward.finish(limit);
        assert_eq!(told.last().unwrap(), "host: 2 messages were not sent");
    }

    static LATE: Mutex<Option<SocketAddr>> = Mutex::new(None);
    fn late(_: &[u8]) -> io::Result<Target> {
        let address = LATE.lock().unwrap().ok_or(io::ErrorKind::NotFound)?;
        Ok((UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?, address))
    }

    #[test]
    fn what_was_told_as_lost_is_not_sent_later() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        // The answer of the name server takes until the host is named no more.
        let mut answer = LATE.lock().unwrap();
        let mut forward = Forward::with(b"host", late);
        forward.send(b"text");
        let state = Arc::clone(&forward.state);
        let told = forward.finish(Duration::from_millis(20));
        assert_eq!(told, ["host: 1 message was not sent"]);
        *answer = socket.local_addr().ok();
        drop(answer);
        // The thread has its own share of the state until it ends.
        let end = Instant::now() + Duration::from_secs(10);
        while Arc::strong_count(&state) > 1 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(Arc::strong_count(&state), 1);
        let got = socket.recv(&mut [0; 16]).unwrap_err();
        assert_eq!(got.kind(), io::ErrorKind::WouldBlock);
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
