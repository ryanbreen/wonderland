//! stub_status: how many connections and requests there are at all workers together.
use crate::serve::{Exchange, Outcome, Reply};
use bu_sys::Common;
use std::{io, rc::Rc, sync::atomic::Ordering::SeqCst};

/// What a connection does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    /// It waits for a request.
    Waits,
    /// The head of a request is on its way in.
    Reads,
    Writes,
}
/// The numbers of the counts, behind those of `Doing`.
const ACCEPTED: usize = 3;
const REQUESTS: usize = 4;
/// The words of a worker. No other one writes to the same line of a cache.
const LINE: usize = 16;
/// How many processes have a line of their own. Any more share the last one.
const LINES: usize = 1024;

/// What the workers count, in memory that they share.
pub struct Tally(Common);
impl Tally {
    pub fn new() -> io::Result<Self> {
        Common::new(LINE * LINES).map(Self)
    }
    fn sum(&self, number: usize) -> u64 {
        let words = self.0.iter().skip(number).step_by(LINE);
        words.map(|word| word.load(SeqCst)).sum()
    }
    /// Forget the connections of a worker that is gone.
    pub fn clear(&self, line: usize) {
        for word in &self.0[line * LINE..][..ACCEPTED] {
            word.store(0, SeqCst);
        }
    }
}
/// The first line that is not among these.
pub fn free_line(taken: impl Iterator<Item = usize>) -> usize {
    let taken: Vec<usize> = taken.collect();
    let mut lines = 0..LINES - 1;
    lines
        .find(|line| !taken.contains(line))
        .unwrap_or(LINES - 1)
}

/// The counts of one worker.
pub struct Counter {
    pub tally: Rc<Tally>,
    pub line: usize,
}
impl Counter {
    fn add(&self, number: usize) {
        self.tally.0[self.line * LINE + number].fetch_add(1, SeqCst);
    }
    pub fn request(&self) {
        self.add(REQUESTS);
    }
    /// A connection is there, and waits.
    pub fn accept(&self) {
        self.add(ACCEPTED);
        self.add(Doing::Waits as usize);
    }
    /// A connection does something else now, or is over.
    pub fn change(&self, before: Doing, now: Option<Doing>) {
        if now == Some(before) {
            return;
        }
        if let Some(now) = now {
            self.add(now as usize);
        }
        self.tally.0[self.line * LINE + before as usize].fetch_sub(1, SeqCst);
    }
}

impl Exchange {
    /// The connections that wait, read, and write. The one of this request writes, though its
    /// worker counts it only behind the answer.
    fn connections(&self) -> [u64; 3] {
        let tally = &self.config.memory.tally;
        let mut counts =
            [Doing::Waits, Doing::Reads, Doing::Writes].map(|own| tally.sum(own as usize));
        let own = &mut counts[self.link.doing.get() as usize];
        *own = own.saturating_sub(1);
        counts[Doing::Writes as usize] += 1;
        counts
    }
    /// The value of one of the variables: a kind of connections, or all.
    pub fn connected(&self, doing: Option<Doing>) -> u64 {
        let counts = self.connections();
        doing.map_or(counts.iter().sum(), |doing| counts[doing as usize])
    }
    /// The page of stub_status.
    pub fn tally(&self) -> Outcome {
        if self.method != b"GET" && !self.is_head() {
            return Outcome::Status(405);
        }
        let [waiting, reading, writing] = self.connections();
        let active = waiting + reading + writing;
        let tally = &self.config.memory.tally;
        let (accepted, requests) = (tally.sum(ACCEPTED), tally.sum(REQUESTS));
        let text = format!(
            "Active connections: {active} \nserver accepts handled requests\n {accepted} \
             {accepted} {requests} \nReading: {reading} Writing: {writing} Waiting: {waiting} \n"
        );
        Outcome::Reply(Reply::text(200, Some(b"text/plain".into()), text.into()))
    }
}
