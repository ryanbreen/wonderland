//! Whoever knocks at the sockets, and what ends the agent.
use crate::{
    ask::{Client, Mode},
    session, Agent, Way,
};
use bu_assuan::{fault::AGENT, place, talk::Talk};
use bu_ssh::door::number_of;
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    privilege,
    shell::{self, Limit},
    signal::{Signal, SignalSet, SIGHUP, SIGINT, SIGTERM, SIGUSR1},
    watch::Watch,
};
use std::{
    io::{self, ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{atomic::Ordering, Arc, PoisonError},
    thread,
    time::Duration,
};

/// How often the agent looks whether its socket, its folder, and the command are still there, where
/// no system tells it.
const LOOK: Duration = Duration::from_secs(2);
/// The same where the system does: a folder that moves away as a whole is not told.
const SELDOM: Duration = Duration::from_secs(60);
/// The same for commands that it waits for before it ends.
const SOON: Duration = Duration::from_millis(50);
/// What rings the bell besides the signals, by numbers that none of these has.
pub const WAKE: u8 = 0;
pub const END: u8 = 255;

/// Who comes through a socket.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Own,
    /// A program on another machine, or one that the user trusts less.
    Far,
    Ssh,
}

/// What wakes the agent up: one byte for each thing that happened.
pub struct Bell(UnixStream);
impl Bell {
    pub fn ring(&self, number: u8) {
        // With no room for another one, it is awake.
        let _ = (&self.0).write(&[number]);
    }
}
/// Signals ring the bell from here on.
fn bell() -> io::Result<(UnixStream, Bell)> {
    let mut all = SignalSet::default();
    let mut mask = 0;
    for number in [SIGHUP, SIGINT, SIGTERM, SIGUSR1] {
        all.insert(Signal::from_number(number).ok_or(ErrorKind::Unsupported)?);
        mask |= bu_sys::signal::sigmask(number);
    }
    // To put a terminal back is no reason to stop, where the agent runs in the background of one.
    all.insert(Signal::TTOU);
    all.block()?;
    let (inside, outside) = UnixStream::pair()?;
    inside.set_nonblocking(true)?;
    outside.set_nonblocking(true)?;
    let own = Bell(outside.try_clone()?);
    let outside = Bell(outside);
    thread::Builder::new().spawn(move || loop {
        match bu_sys::launch::wait_signal(mask, None) {
            Ok(Some(number)) => outside.ring(number as u8),
            Err(e) if e.kind() != ErrorKind::Interrupted => return,
            _ => {}
        }
    })?;
    Ok((inside, own))
}

/// Whoever is counted until this goes.
struct Counted(Arc<Agent>);
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::SeqCst);
        // There is room for another one.
        self.0.wake();
    }
}
fn talk(agent: &Agent, kind: Kind, mut socket: UnixStream) -> io::Result<()> {
    // Some systems hand down that the door does not wait.
    socket.set_nonblocking(false)?;
    let front = agent.front();
    let mut client = Client {
        talk: None,
        socket: Some(socket.try_clone()?),
        front,
        mode: Mode::Ask,
        notify: false,
        far: kind == Kind::Far,
    };
    if kind == Kind::Ssh {
        return agent.ssh(&mut client, &mut socket);
    }
    let (from, to) = (Box::new(socket.try_clone()?), Box::new(socket));
    client.talk = Some(Talk::new(from, to, AGENT));
    session::serve(agent, &mut client)
}

/// Answer until something ends that, such as the end of the process of `parent`, which started this
/// one.
pub fn serve(agent: &Arc<Agent>, mut ways: Vec<Way>, parent: Option<u32>) -> io::Result<()> {
    let (mut bell, own) = bell()?;
    *agent.bell.lock().unwrap_or_else(PoisonError::into_inner) = Some(own);
    // Each one takes a few files, and so does the program that asks the user.
    let files = shell::limit(Limit::Files)?[0].unwrap_or(1024);
    let room = (files.saturating_sub(32) / 4).clamp(1, 256) as usize;
    let first = ways.first().map(|own| own.path.clone());
    let first = first.filter(|own| !own.as_os_str().is_empty());
    let number = first.as_ref().and_then(|own| number_of(own));
    let mut watch = first
        .as_ref()
        .and_then(|own| Watch::new(own.parent()?).ok());
    // The end of the command comes as a signal.
    let told = parent.is_none() || privilege::set_death_signal(SIGTERM).is_ok();
    let mut ends = 0;
    loop {
        if parent.is_some_and(|parent| shell::parent_id() != parent) {
            return Ok(());
        }
        if ends > 0 && agent.works.load(Ordering::SeqCst) == 0 || ends > 2 {
            return Ok(());
        }
        let watches = !agent.settings().has("disable-check-own-socket");
        if let Some(path) = first.as_ref().filter(|_| ends == 0) {
            let why = if watches && number_of(path) != number {
                "socket file has been removed"
            } else if !agent.home.path.is_dir() {
                "home folder has been removed"
            } else {
                ""
            };
            if !why.is_empty() {
                agent.log(format_args!("{why} - shutting down"));
                ends = 1;
                ways.clear();
                continue;
            }
        }
        let mut cache = agent.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let left = cache.expire(crate::now());
        drop(cache);
        let look = match () {
            () if ends > 0 => SOON,
            () if told && watch.is_some() => SELDOM,
            () => LOOK,
        };
        let left = [left, agent.cards.expire(), Some(look)];
        let left = left.into_iter().flatten().min();
        let has_room = agent.clients.load(Ordering::SeqCst) < room;
        let mut ready = vec![Ready::new(bell.as_fd(), true, false)];
        ready.extend(
            ways.iter()
                .map(|own| Ready::new(own.door.as_fd(), has_room, false)),
        );
        ready.extend(watch.iter().map(|own| Ready::new(own.as_fd(), true, false)));
        match wait_ready(&mut ready, left) {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            done => done?,
        };
        let ready: Vec<bool> = ready.iter().map(|one| one.ready).collect();
        // What happened to the folder is seen in it, at the start of the next round.
        if ready.last() == Some(&true) && watch.as_mut().is_some_and(|own| own.next().is_err()) {
            watch = None;
        }
        let mut all = [0; 64];
        let read = match bell.read(&mut all) {
            Ok(0) => return Err(io::Error::other("signals no longer arrive")),
            Ok(read) => read,
            Err(_) => 0,
        };
        for number in &all[..read] {
            match (*number, i32::from(*number)) {
                (WAKE, _) => {}
                (END, _) => ends += 1,
                (_, SIGHUP) => agent.reload(),
                (_, SIGUSR1) => state(agent),
                (_, SIGTERM) => {
                    let what = match ends {
                        0 => "shutting down ...",
                        1 => "still commands in progress",
                        _ => "shutdown forced",
                    };
                    agent.log(format_args!("SIGTERM received - {what}"));
                    ends += 1;
                }
                _ => {
                    agent.log("SIGINT received - immediate shutdown");
                    return Ok(());
                }
            }
        }
        if ends > 0 {
            // Nobody else comes in, and the next agent has the place.
            ways.clear();
        }
        for (own, _) in ways
            .iter()
            .zip(&ready[1..])
            .filter(|own| *own.1 && has_room)
        {
            let socket = match own.door.next() {
                Ok(Some(socket)) => socket,
                Ok(None) => {
                    agent.log("someone who is another user knocked");
                    continue;
                }
                Err(_) => continue,
            };
            agent.clients.fetch_add(1, Ordering::SeqCst);
            let counted = Counted(Arc::clone(agent));
            let kind = own.kind;
            let started = thread::Builder::new().spawn(move || {
                // Whoever goes away in the middle is no fault of the agent.
                let _ = talk(&counted.0, kind, socket);
                bu_cipher::clear_stack();
            });
            if let Err(e) = started {
                agent.log(format_args!("cannot answer: {}", bu_diag::file_error(&e)));
            }
        }
    }
}
/// What a person wants to know who looks for a fault.
fn state(agent: &Agent) {
    let cache = agent.cache.lock().unwrap_or_else(PoisonError::into_inner);
    let (count, locked) = cache.state();
    drop(cache);
    let clients = agent.clients.load(Ordering::SeqCst);
    let how = if locked { "locked" } else { "unlocked" };
    agent.log(format_args!(
        "SIGUSR1 received - {clients} connections, {count} secrets in {how} memory, socket '{}'",
        agent.sockets.path(place::AGENT).display()
    ));
}
