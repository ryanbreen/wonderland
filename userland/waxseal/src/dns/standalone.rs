//! A name server of our own (RFC 1035) that knows nothing but the answers. An NS record of
//! `_acme-challenge.NAME` leads the authority to it.
use super::{Plugin, Provider};
use crate::{stop, Failure, Run};
use bu_dns::talk::{Clock, Stream, Timed};
use bu_dns::wire::{self, Message, NS, OPT, SOA};
use bu_sys::socket::{self, Kind, Setting};
use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{Builder, JoinHandle};
use std::time::Duration;

const TXT: u16 = 16;
const ANY: u16 = 255;
/// How long a client can take for its questions.
const SLOW: Duration = Duration::from_secs(10);
/// Clients on TCP at a time.
const MOST: usize = 64;
/// The longest answer that goes over UDP, whatever the client says that it can take. This
/// much gets through without being cut into parts.
const WIDEST: usize = 1232;

/// What each name has, by the name as messages have it, in small letters.
type Texts = RwLock<BTreeMap<Vec<u8>, Vec<String>>>;
struct Server {
    texts: Arc<Texts>,
    ends: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let options = run.options;
    let port = options.number(&plugin.key("port")).unwrap_or(53) as u16;
    let mut addresses = Vec::new();
    for (option, usual) in [("address", "0.0.0.0"), ("ipv6_address", "::")] {
        let text = options.text(&plugin.key(option)).unwrap_or(usual);
        let address = text.parse().map_err(|_| {
            let option = option.replace('_', "-");
            Failure::Plain(format!("--dns-standalone-{option} {text}: not an address"))
        })?;
        addresses.push(SocketAddr::new(address, port));
    }
    Ok(Box::new(Server::start(run, &addresses)?))
}
impl Server {
    fn start(run: &Run, addresses: &[SocketAddr]) -> Result<Self, Failure> {
        let mut open = Vec::new();
        let mut trouble = None;
        for address in addresses {
            match listen(*address) {
                Ok(own) => open.push(own),
                Err(error) => {
                    let reason = bu_sys::errno::reason(&error);
                    run.talk.debug(&format!("{address}: {reason}"));
                    // An address in use says more than one that this machine lacks.
                    if trouble.is_none() || error.kind() == io::ErrorKind::AddrInUse {
                        trouble = Some((*address, error));
                    }
                }
            }
        }
        let busy = |error: &io::Error| error.kind() == io::ErrorKind::AddrInUse;
        if let Some((place, error)) = trouble.filter(|(_, own)| open.is_empty() || busy(own)) {
            let more = if busy(&error) {
                ". A name server that runs here has it. Stop that one for the time of the \
                 challenge, or give waxseal an address of its own with --dns-standalone-address"
            } else {
                ""
            };
            return Err(Failure::Plain(format!(
                "Could not bind {place} for the name server: {}{more}",
                bu_sys::errno::reason(&error)
            )));
        }
        let mut own = Self {
            texts: Arc::default(),
            ends: Arc::default(),
            threads: Vec::new(),
        };
        for (datagrams, connections) in open {
            let (texts, ends) = (own.texts.clone(), own.ends.clone());
            own.spawn(move || answer_datagrams(&datagrams, &texts, &ends))?;
            let (texts, ends) = (own.texts.clone(), own.ends.clone());
            own.spawn(move || answer_connections(&connections, &texts, &ends))?;
        }
        Ok(own)
    }
    fn spawn(&mut self, work: impl FnOnce() + Send + 'static) -> Result<(), Failure> {
        let thread = Builder::new().spawn(work);
        self.threads
            .push(thread.map_err(|error| Failure::io("the name server", &error))?);
        Ok(())
    }
    fn change(&self, name: &str, act: impl FnOnce(&mut Vec<String>)) -> Result<(), Failure> {
        let own = wire::name(name.as_bytes(), &[0])
            .map_err(|_| Failure::Plain(format!("{name} is no name of the DNS")))?;
        if let Ok(mut texts) = self.texts.write() {
            act(texts.entry(own.to_ascii_lowercase()).or_default());
        }
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
impl Provider for Server {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.change(name, |own| own.push(text.into()))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.change(name, |own| own.retain(|own| own != text))
    }
}

fn listen(address: SocketAddr) -> io::Result<(UdpSocket, TcpListener)> {
    let open = |kind| {
        let own = socket::create(address, kind)?;
        if address.is_ipv6() {
            socket::set(own.as_fd(), Setting::OnlySix, 1)?;
        }
        Ok::<_, io::Error>(own)
    };
    let datagrams = open(Kind::Datagram)?;
    socket::set_local(datagrams.as_fd(), address)?;
    let connections = open(Kind::Stream)?;
    socket::set(connections.as_fd(), Setting::ReuseAddress, 1)?;
    socket::set_local(connections.as_fd(), address)?;
    socket::set_listening(connections.as_fd(), 128)?;
    let (datagrams, connections) = (UdpSocket::from(datagrams), TcpListener::from(connections));
    datagrams.set_nonblocking(true)?;
    connections.set_nonblocking(true)?;
    Ok((datagrams, connections))
}
/// Wait a little for a client. False if nobody came.
fn waits(socket: &impl AsFd) -> bool {
    let wait = Some(Duration::from_millis(200));
    bu_inet::ready_either(socket, None, wait).is_ok_and(|(ready, _)| ready)
}
fn answer_datagrams(socket: &UdpSocket, texts: &Texts, ends: &AtomicBool) {
    let mut packet = [0; 4096];
    while !ends.load(Ordering::Relaxed) && !stop::asked() {
        if !waits(socket) {
            continue;
        }
        let Ok((length, client)) = socket.recv_from(&mut packet) else {
            continue;
        };
        if let Some(reply) = answer(&packet[..length], texts, true) {
            let _ = socket.send_to(&reply, client);
        }
    }
}
fn answer_connections(listener: &TcpListener, texts: &Arc<Texts>, ends: &AtomicBool) {
    let count = Arc::new(AtomicUsize::new(0));
    while !ends.load(Ordering::Relaxed) && !stop::asked() {
        if !waits(listener) {
            continue;
        }
        let Ok((stream, _)) = listener.accept() else {
            continue;
        };
        if count.load(Ordering::Relaxed) >= MOST {
            continue;
        }
        count.fetch_add(1, Ordering::Relaxed);
        let (texts, own) = (texts.clone(), count.clone());
        let serve = move || {
            let _ = serve(stream, &texts);
            own.fetch_sub(1, Ordering::Relaxed);
        };
        if Builder::new().spawn(serve).is_err() {
            count.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
/// Answer the questions of one connection until its time is over.
fn serve(stream: TcpStream, texts: &Texts) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    let clock = Clock::default();
    clock.start(Some(SLOW));
    let mut stream = Stream(Timed(stream, clock));
    loop {
        let query = stream.message()?;
        let Some(reply) = answer(&query, texts, false) else {
            return Ok(());
        };
        stream.send(&reply)?;
    }
}

/// The reply to a message. None for one that is no question at all, as an answer to an
/// answer could go on forever.
fn answer(query: &[u8], texts: &Texts, datagram: bool) -> Option<Vec<u8>> {
    let read = Message::read(query);
    if query.len() < 12 || read.flags & 0x8000 != 0 {
        return None;
    }
    // Opcode and RD stay. AA says that nobody knows more.
    let head = |code: u16, counts: [u16; 4]| {
        let flags = 0x8000 | read.flags & 0x7900 | code;
        let flags = if code == 0 { flags | 0x0400 } else { flags };
        let mut out = read.id.to_be_bytes().to_vec();
        out.extend(flags.to_be_bytes());
        out.extend(counts.iter().flat_map(|count| count.to_be_bytes()));
        out
    };
    let extra = u16::from(read.opt.is_some());
    // What we say about EDNS (RFC 6891): how much we take, and no options.
    let end = |mut out: Vec<u8>| {
        if extra == 1 {
            out.push(0);
            out.extend(OPT.to_be_bytes());
            out.extend((WIDEST as u16).to_be_bytes());
            out.extend([0; 6]);
        }
        Some(out)
    };
    const BROKEN: u16 = 1;
    const UNKNOWN: u16 = 4;
    const REFUSED: u16 = 5;
    if read.opcode() != 0 {
        return end(head(UNKNOWN, [0, 0, 0, extra]));
    }
    let [question] = &read.questions[..] else {
        return end(head(BROKEN, [0, 0, 0, extra]));
    };
    let mut asked = question.name.clone();
    asked.extend(question.ty.to_be_bytes());
    asked.extend(question.class.to_be_bytes());
    let found = texts
        .read()
        .ok()
        .and_then(|texts| texts.get(&question.name.to_ascii_lowercase()).cloned());
    let Some(found) = found.filter(|_| question.class == 1) else {
        let mut out = head(REFUSED, [1, 0, 0, extra]);
        out.extend(asked);
        return end(out);
    };
    // Each record has the name of the question, which starts after the 12 bytes of the head.
    let record = |ty: u16, data: &[u8]| {
        let mut out = vec![0xc0, 12];
        out.extend(ty.to_be_bytes());
        out.extend([0, 1, 0, 0, 0, 0]);
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
        out
    };
    // We are the zone's only server, under the zone's own name.
    let zone = || {
        let mut data = vec![0xc0, 12, 0xc0, 12];
        for number in [1u32, 60, 60, 60, 0] {
            data.extend(number.to_be_bytes());
        }
        record(SOA, &data)
    };
    let mut answers: Vec<Vec<u8>> = match question.ty {
        TXT | ANY => found
            .iter()
            .map(|text| record(TXT, &[&[text.len() as u8], text.as_bytes()].concat()))
            .collect(),
        SOA => vec![zone()],
        NS => vec![record(NS, &[0xc0, 12])],
        _ => Vec::new(),
    };
    // Nothing of this type: the record of the zone says so (RFC 2308).
    let nothing = if answers.is_empty() {
        zone()
    } else {
        Vec::new()
    };
    let room = match &read.opt {
        _ if !datagram => usize::from(u16::MAX),
        Some(opt) => usize::from(opt.class).clamp(512, WIDEST),
        None => 512,
    };
    let size: usize = answers.iter().map(Vec::len).sum();
    let cut = 12 + asked.len() + size + nothing.len() + 11 > room;
    if cut {
        // The client asks again over TCP.
        answers.clear();
    }
    let mut out = head(
        0,
        [
            1,
            answers.len() as u16,
            u16::from(!nothing.is_empty()),
            extra,
        ],
    );
    if cut {
        out[2] |= 2;
    }
    out.extend(asked);
    out.extend(answers.concat());
    out.extend(nothing);
    end(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(count: usize) -> Texts {
        let name = wire::name(b"_acme-challenge.a.test", &[0]).unwrap();
        let all = (0..count).map(|n| format!("{n:043}")).collect();
        RwLock::new(BTreeMap::from([(name, all)]))
    }
    fn ask(name: &str, ty: u16, texts: &Texts, datagram: bool) -> Message {
        let query = bu_dns::query(7, name.as_bytes(), ty, false, true).unwrap();
        let reply = Message::read(&answer(&query, texts, datagram).unwrap());
        assert!(reply.broken.is_none() && reply.id == 7 && reply.opt.is_some());
        reply
    }
    #[test]
    fn answers() {
        let own = texts(2);
        let name = "_aCME-challenge.A.test";
        let both = ask(name, TXT, &own, true);
        assert_eq!((both.flags, both.counts), (0x8400, [1, 2, 0, 1]));
        assert_eq!(both.sections[0][1].data[..5], *b"\x2b0000");
        // The question comes back in its own letters.
        assert_eq!(
            wire::name_text(&both.questions[0].name),
            "_aCME-challenge.A.test."
        );
        let other = ask(name, 28, &own, true);
        assert_eq!((other.flags, other.counts), (0x8400, [1, 0, 1, 1]));
        for name in ["a.test", "b._acme-challenge.a.test"] {
            assert_eq!(ask(name, TXT, &own, true).flags, 0x8005, "{name}");
        }
    }
    #[test]
    fn long_answers_go_over_tcp() {
        let own = texts(40);
        let name = "_acme-challenge.a.test";
        let cut = ask(name, TXT, &own, true);
        assert_eq!((cut.flags, cut.counts), (0x8600, [1, 0, 0, 1]));
        assert_eq!(ask(name, TXT, &own, false).counts, [1, 40, 0, 1]);
    }
    /// Whatever comes, there is an answer or none, and never an answer to an answer.
    #[test]
    fn damaged_questions() {
        let own = texts(2);
        let good = bu_dns::query(7, b"_acme-challenge.a.test", TXT, false, true).unwrap();
        let mut seed = 1u32;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for _ in 0..20_000 {
            let mut bad = good.clone();
            for _ in 0..random() % 6 {
                let at = random() % bad.len();
                bad[at] = random() as u8;
            }
            bad.truncate(1 + random() % bad.len());
            if let Some(reply) = answer(&bad, &own, true) {
                assert!(reply.len() <= WIDEST);
                assert!(answer(&reply, &own, true).is_none());
            }
        }
    }
}
