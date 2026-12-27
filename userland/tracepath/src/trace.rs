//! The walk along the path. Each probe is a datagram that dies one hop further
//! away than the last one, and that is as large as the path is known to take.
//! What comes back names the hop, or a smaller size (RFC 1191 and RFC 8201).
use std::{
    io::{self, Write},
    net::IpAddr,
    time::{Duration, Instant},
};

/// How long to wait for an answer to a probe.
const WAIT: Duration = Duration::from_secs(1);
/// How many probes a hop gets, not counting those that found a smaller size.
const PROBES: u8 = 3;
/// How often one probe can be too large for this system itself.
const SENDS: u8 = 10;

/// The length of the IP and UDP headers.
pub fn headers(six: bool) -> u32 {
    if six {
        48
    } else {
        28
    }
}

/// What a report says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The datagram went as far as it was meant to.
    Passed,
    /// No packet over this size can go on.
    TooLarge(u32),
    /// The destination has nobody at that port.
    Reached,
    /// The path ends here, for the reason in the mark.
    Ended(&'static str),
    /// Any other error, in the words of strerror(3).
    Other(&'static str),
}

/// What came back.
pub enum Answer {
    Report {
        what: What,
        /// The destination port of the datagram it is about.
        port: u16,
        from: IpAddr,
        /// The time to live it arrived with.
        left: Option<u8>,
    },
    /// This system does not send packets over this size on the way to the
    /// destination.
    Local(u32),
    /// A datagram from the destination.
    Data,
}

pub trait Path {
    fn six(&self) -> bool;
    /// Send a datagram of `size` bytes with its headers.
    fn send(&mut self, hops: u8, size: u32, port: u16) -> io::Result<()>;
    /// Take the next answer, or None if there is none by then.
    fn answer(&mut self, until: Instant) -> io::Result<Option<Answer>>;
}

/// How a probe ended.
#[derive(PartialEq)]
enum End {
    Silent,
    Answered,
    Reached,
    /// The path ends here, or something else answered.
    Ended,
    /// No probe can be sent.
    Over,
}

struct Sent {
    port: u16,
    hop: u8,
    at: Instant,
}

pub struct Trace<'a, P, N, W> {
    path: &'a mut P,
    name: N,
    out: W,
    size: u32,
    port: u32,
    sent: Vec<Sent>,
    /// The hops to the destination and back, by its last answer.
    reached: Option<(u8, Option<u8>)>,
}

/// How many hops an answer took, if it began with one of the usual times to
/// live: 64, 128, and 255.
fn hops_back(left: u8) -> u8 {
    match left {
        0..=64 => 65 - left,
        65..=128 => 129 - left,
        _ => (256 - u16::from(left)) as u8,
    }
}

impl<'a, P: Path, N: Fn(IpAddr) -> Vec<u8>, W: Write> Trace<'a, P, N, W> {
    pub fn new(path: &'a mut P, name: N, out: W) -> Self {
        Self {
            path,
            name,
            out,
            size: 0,
            port: 0,
            sent: Vec::new(),
            reached: None,
        }
    }

    pub fn run(mut self, size: u32, port: u32, most: u8) -> io::Result<()> {
        (self.size, self.port) = (size, port);
        for hop in 1..=most {
            let mut left = PROBES;
            let end = loop {
                let size = self.size;
                let end = self.probe(hop)?;
                if end == End::Over {
                    break end;
                }
                // The new size may take the next probe further.
                if self.size != size {
                    left = PROBES;
                    continue;
                }
                left -= 1;
                if end != End::Silent || left == 0 {
                    break end;
                }
            };
            match end {
                End::Answered => {}
                End::Silent => writeln!(self.out, "{hop:2}:  no reply")?,
                End::Reached | End::Ended | End::Over => return self.resume(),
            }
            self.out.flush()?;
        }
        writeln!(self.out, "     Too many hops: pmtu {}", self.size)?;
        self.resume()
    }

    fn resume(&mut self) -> io::Result<()> {
        write!(self.out, "     Resume: pmtu {} ", self.size)?;
        if let Some((hops, back)) = self.reached {
            write!(self.out, "hops {hops} ")?;
            if let Some(back) = back {
                write!(self.out, "back {back} ")?;
            }
        }
        writeln!(self.out)?;
        self.out.flush()
    }

    fn probe(&mut self, hop: u8) -> io::Result<End> {
        let mut tries = 0;
        let start = loop {
            let at = Instant::now();
            tries += 1;
            // The port tells which probe an answer is about.
            let port = u16::try_from(self.port).ok().filter(|port| *port != 0);
            let sent = match port {
                Some(port) if self.size > headers(self.path.six()) => {
                    self.path.send(hop, self.size, port)
                }
                _ => Err(io::ErrorKind::InvalidInput.into()),
            };
            if let (Ok(()), Some(port)) = (&sent, port) {
                self.port += 1;
                self.sent.push(Sent { port, hop, at });
                break at;
            }
            let mut smaller = false;
            while let Some(answer) = self.path.answer(at)? {
                let Answer::Local(size) = answer else {
                    match self.show(hop, answer)? {
                        end @ (End::Ended | End::Reached) => return Ok(end),
                        _ => continue,
                    }
                };
                write!(self.out, "{hop:2}?: {:<32} ", "[LOCALHOST]")?;
                if self.path.six() {
                    write!(self.out, "{:7.3}ms ", at.elapsed().as_secs_f64() * 1000.)?;
                }
                writeln!(self.out, "pmtu {size}")?;
                smaller |= size < self.size;
                self.size = size;
            }
            if !smaller || tries == SENDS {
                writeln!(self.out, "{hop:2}:  send failed")?;
                return Ok(End::Over);
            }
        };
        self.out.flush()?;
        // Everything that waits belongs to this probe or to an earlier one.
        let mut end = End::Silent;
        let mut until = start + WAIT;
        while let Some(answer) = self.path.answer(until)? {
            match self.show(hop, answer)? {
                last @ (End::Ended | End::Reached) => return Ok(last),
                End::Silent => continue,
                next => end = next,
            }
            until = start;
        }
        Ok(end)
    }

    /// Print the line for an answer, which may be about an earlier probe.
    fn show(&mut self, hop: u8, answer: Answer) -> io::Result<End> {
        let (what, port, from, left) = match answer {
            Answer::Report {
                what,
                port,
                from,
                left,
            } => (what, port, from, left),
            Answer::Data => {
                writeln!(self.out, "{hop:2}?: reply received 8)")?;
                return Ok(End::Ended);
            }
            Answer::Local(size) => {
                self.size = size;
                return Ok(End::Answered);
            }
        };
        let Some(sent) = self.sent.iter().rev().find(|sent| sent.port == port) else {
            return Ok(End::Silent);
        };
        let (hop, elapsed) = (sent.hop, sent.at.elapsed().as_secs_f64() * 1000.);
        let name = (self.name)(from);
        write!(self.out, "{hop:2}:  ")?;
        self.out.write_all(&name)?;
        write!(
            self.out,
            "{:1$}{elapsed:7.3}ms ",
            "",
            52usize.saturating_sub(name.len()).max(1)
        )?;
        let back = left.map(hops_back);
        match what {
            What::Passed => {
                if let Some(back) = back.filter(|back| *back != hop) {
                    write!(self.out, "asymm {back:2} ")?;
                }
                writeln!(self.out)?;
                return Ok(End::Answered);
            }
            What::TooLarge(size) => {
                writeln!(self.out, "pmtu {size}")?;
                self.size = size;
                return Ok(End::Answered);
            }
            What::Reached => {
                writeln!(self.out, "reached")?;
                self.reached = Some((hop, back));
                return Ok(End::Reached);
            }
            What::Ended(mark) => writeln!(self.out, "{mark}")?,
            What::Other(words) => {
                writeln!(self.out)?;
                self.out.flush()?;
                let _ = writeln!(io::stderr(), "tracepath: NET ERROR: {words}");
            }
        }
        Ok(End::Ended)
    }
}
