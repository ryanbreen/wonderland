//! Whoever knocks at the socket, and what ends the agent.
use crate::store::{now, Job, Reply, Store, MOST};
use bu_ssh::{agent::message::FAILURE, ask::Question, bound::Path, door::Door, hard::Problem, log};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    shell::{self, Limit},
    signal::{Signal, SignalSet, SIGHUP, SIGINT, SIGTERM, SIGUSR1},
};
use std::{
    convert::Infallible,
    io::{self, ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc::{channel, Receiver, TryRecvError},
    thread,
    time::Duration,
};

/// How often the agent looks whether the command still runs.
const LOOK: Duration = Duration::from_secs(2);
/// The same for a program that has the user's answer, and has not ended yet.
const SOON: Duration = Duration::from_millis(20);

/// What a caller waits for while others get their answers.
enum Wait {
    Nothing,
    /// The user has to say something. One question is on the screen at a time.
    User(String, Option<Question>),
    /// The same for a security key, which wants a touch or a PIN from the user.
    Hard(Box<Job>),
    Works(Work),
    /// The answer goes out at this time. Without one, the message is looked at again then.
    Until(Duration, Option<Vec<u8>>),
}

/// A security key at work.
struct Work {
    shown: Vec<u8>,
    /// This ends when there is a result.
    end: UnixStream,
    result: Receiver<Result<Vec<u8>, Problem>>,
}
impl Work {
    fn new(job: Job) -> io::Result<Self> {
        let shown = job.shown.clone();
        let (end, other) = UnixStream::pair()?;
        let (tell, result) = channel();
        thread::Builder::new().spawn(move || {
            let _ = tell.send(job.work());
            drop(other);
        })?;
        Ok(Self { shown, end, result })
    }
}

/// Someone at the socket, who gets an answer to one message after the other.
struct Caller {
    socket: UnixStream,
    size: [u8; 4],
    /// How much of the size, and then of the message, is there.
    got: usize,
    message: Vec<u8>,
    answer: Vec<u8>,
    wait: Wait,
    /// The way that this one came.
    path: Path,
}
impl Drop for Caller {
    fn drop(&mut self) {
        // It can be a part of a key.
        bu_sys::wipe(&mut self.message);
    }
}
impl Caller {
    fn new(socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            size: [0; 4],
            got: 0,
            message: Vec::new(),
            answer: Vec::new(),
            wait: Wait::Nothing,
            path: Path::default(),
        })
    }
    fn waits(&self) -> bool {
        !matches!(self.wait, Wait::Nothing)
    }
    fn is_asked(&self) -> bool {
        matches!(self.wait, Wait::User(_, Some(_)) | Wait::Works(_))
    }
    fn take(&mut self, reply: Reply) {
        self.wait = match reply {
            Reply::Ask(prompt) => Wait::User(prompt, None),
            Reply::Hard(job) => Wait::Hard(job),
            Reply::Late(time, answer) if time > now() => Wait::Until(time, answer),
            Reply::Late(time, None) => Wait::Until(time, None),
            Reply::Now(answer) | Reply::Late(_, Some(answer)) => {
                bu_sys::wipe(&mut self.message);
                self.message = Vec::new();
                self.got = 0;
                self.answer = [&(answer.len() as u32).to_be_bytes()[..], &answer].concat();
                Wait::Nothing
            }
        };
    }
    /// Go on if the wait is over, and say whether there can be more.
    fn outlives(&mut self, store: &mut Store) -> bool {
        let mut allowed = None;
        if let Wait::Works(work) = &self.wait {
            let done = match work.result.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => Err(Problem::Missing),
                Ok(done) => done,
            };
            let reply = store.signed(&work.shown, done);
            self.take(reply);
            return self.stays(store);
        }
        match &mut self.wait {
            Wait::Until(time, _) if *time > now() => return true,
            Wait::User(_, None) | Wait::Hard(_) | Wait::Works(_) | Wait::Nothing => return true,
            Wait::User(_, Some(question)) => match question.allowed() {
                None => return true,
                answer => allowed = answer,
            },
            Wait::Until(..) => {}
        }
        let reply = match std::mem::replace(&mut self.wait, Wait::Nothing) {
            Wait::Until(_, Some(answer)) => Reply::Now(answer),
            _ => store.answer(&mut self.path, &self.message, allowed),
        };
        self.take(reply);
        self.stays(store)
    }
    /// Go on as far as that needs no waiting, and say whether there can be more.
    fn stays(&mut self, store: &mut Store) -> bool {
        let Err(error) = self.talk(store);
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
    }
    fn talk(&mut self, store: &mut Store) -> io::Result<Infallible> {
        loop {
            if self.waits() {
                return Err(ErrorKind::WouldBlock.into());
            }
            while !self.answer.is_empty() {
                let sent = self.socket.write(&self.answer)?;
                self.answer.drain(..sent);
            }
            let size = self.size.len();
            let part = match self.got.checked_sub(size) {
                None => &mut self.size[self.got..],
                Some(got) => &mut self.message[got..],
            };
            match self.socket.read(part)? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                read => self.got += read,
            }
            if self.got == size {
                let size = u32::from_be_bytes(self.size) as usize;
                if !(1..=MOST).contains(&size) {
                    return Err(ErrorKind::InvalidData.into());
                }
                // It has its whole size at once, so that no copy of a key stays behind.
                self.message = vec![0; size];
            } else if self.got == size + self.message.len() && self.got > size {
                let reply = store.answer(&mut self.path, &self.message, None);
                self.take(reply);
            }
        }
    }
}

/// Put the next question on the screen, unless one is there. Where none can be, that is a no.
fn ask(callers: &mut Vec<Caller>, store: &mut Store) {
    while !callers.iter().any(Caller::is_asked) {
        let mut asks = callers.iter();
        let Some(at) = asks.position(|one| matches!(one.wait, Wait::User(_, None) | Wait::Hard(_)))
        else {
            return;
        };
        let caller = &mut callers[at];
        let reply = match std::mem::replace(&mut caller.wait, Wait::Nothing) {
            Wait::Hard(job) => match Work::new(*job) {
                Ok(work) => {
                    caller.wait = Wait::Works(work);
                    return;
                }
                Err(error) => {
                    log::error(&format!("sign: {}", bu_diag::file_error(&error)));
                    Reply::Now(vec![FAILURE])
                }
            },
            Wait::User(prompt, _) => {
                let question = Question::new(&prompt);
                if question.is_some() {
                    caller.wait = Wait::User(prompt, question);
                    return;
                }
                store.answer(&mut caller.path, &caller.message, Some(false))
            }
            _ => return,
        };
        caller.take(reply);
        if !caller.stays(store) {
            callers.remove(at);
        }
    }
}

/// Signals come through a socket from here on, one byte for each.
fn bell() -> io::Result<UnixStream> {
    let mut all = SignalSet::default();
    let mut mask = 0;
    for number in [SIGHUP, SIGINT, SIGTERM, SIGUSR1] {
        all.insert(Signal::from_number(number).ok_or(ErrorKind::Unsupported)?);
        mask |= bu_sys::signal::sigmask(number);
    }
    all.block()?;
    let (inside, mut outside) = UnixStream::pair()?;
    inside.set_nonblocking(true)?;
    thread::Builder::new().spawn(move || loop {
        let number = match bu_sys::launch::wait_signal(mask, None) {
            Ok(Some(number)) => number as u8,
            Err(error) if error.kind() != ErrorKind::Interrupted => return,
            _ => continue,
        };
        if outside.write_all(&[number]).is_err() {
            return;
        }
    })?;
    Ok(inside)
}

/// Answer until a signal ends that, or until the process of `parent`, which started this one, is
/// gone. This gives the status of the program.
pub fn serve(door: &Door, store: &mut Store, parent: Option<u32>) -> io::Result<u8> {
    let mut bell = bell()?;
    // Some are left for the program that asks the user, and for others.
    let files = shell::limit(Limit::Files)?[0].unwrap_or(1024);
    let room = files.saturating_sub(24).clamp(1, 1024) as usize;
    let mut callers: Vec<Caller> = Vec::new();
    loop {
        if parent.is_some_and(|parent| shell::parent_id() != parent) {
            return Ok(0);
        }
        callers.retain_mut(|caller| caller.outlives(store));
        ask(&mut callers, store);
        let mut left: Vec<Duration> = store.expire().into_iter().collect();
        left.extend(parent.map(|_| LOOK));
        let mut ready = vec![Ready::new(bell.as_fd(), true, false)];
        ready.push(Ready::new(door.as_fd(), callers.len() < room, false));
        ready.extend(callers.iter().filter(|one| !one.waits()).map(|caller| {
            let writes = !caller.answer.is_empty();
            Ready::new(caller.socket.as_fd(), !writes, writes)
        }));
        for caller in &callers {
            match &caller.wait {
                Wait::Nothing | Wait::User(_, None) | Wait::Hard(_) => {}
                Wait::Works(work) => ready.push(Ready::new(work.end.as_fd(), true, false)),
                Wait::User(_, Some(question)) => match question.input() {
                    Some(input) => ready.push(Ready::new(input, true, false)),
                    None => left.push(SOON),
                },
                Wait::Until(time, _) => left.push(time.saturating_sub(now())),
            }
        }
        let left = left.into_iter().min();
        match wait_ready(&mut ready, left) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            done => done?,
        };
        let ready: Vec<bool> = ready.iter().map(|one| one.ready).collect();
        let mut number = [0];
        while let Ok(read) = bell.read(&mut number) {
            if read == 0 {
                return Err(io::Error::other("signals no longer arrive"));
            }
            let number = number[0];
            if i32::from(number) != SIGUSR1 {
                log::error(&format!("exiting on signal {number}"));
                return Ok(2);
            }
            log::error(&format!("signal {number} received; removing all keys"));
            store.clear();
        }
        let mut at = 1;
        callers.retain_mut(|caller| {
            // The start of the loop looks after those that wait for something else.
            if caller.waits() {
                return true;
            }
            at += 1;
            !ready[at] || caller.stays(store)
        });
        while ready[1] && callers.len() < room {
            match door.next() {
                Ok(None) => log::error("someone who is another user knocked"),
                Ok(Some(socket)) => callers.extend(Caller::new(socket).ok()),
                Err(_) => break,
            }
        }
    }
}
