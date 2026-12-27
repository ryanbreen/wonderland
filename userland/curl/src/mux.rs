//! Connections of HTTP/2 and HTTP/3, over which many transfers go at a time.
//! Each one has a stream of its own, a time limit of its own, and its errors to
//! itself.
//!
//! No thread belongs to a connection. A transfer that waits for something looks
//! after all of them until its own is there, and then the next one that waits
//! takes over.
use super::*;
use crate::ahead::Ahead;
use crate::body::{Body, Cursor, PIECE};
use crate::connect::{Connection, Place, Wire};
use crate::quic::Probe;
use crate::transfer::held;
use crate::{meter, trace};
use bu_http::h2::{self, Got};
use bu_http::Pace;
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::os::{
    fd::{AsFd, BorrowedFd},
    unix::net::UnixStream,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// The protocol of a connection.
pub(crate) enum Core {
    Two(Box<h2::Mux<Wire>>),
    Three(Box<bu_http3::Mux<Probe>>),
}
impl Core {
    fn turn(&mut self) -> io::Result<bool> {
        match self {
            Self::Two(mux) => mux.turn(),
            Self::Three(mux) => mux.turn(Duration::ZERO),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Two(mux) => mux.flush(),
            Self::Three(mux) => mux.flush(),
        }
    }
    /// Whether what this side sent before still waits for the network.
    fn waits(&mut self) -> bool {
        match self {
            Self::Two(mux) => mux.below().waits(),
            // It has its own limits.
            Self::Three(_) => false,
        }
    }
    /// Whether the server said how many streams it takes. QUIC says that in its
    /// handshake.
    fn settled(&self) -> bool {
        match self {
            Self::Two(mux) => mux.settled(),
            Self::Three(_) => true,
        }
    }
    fn lasts(&self) -> bool {
        match self {
            Self::Two(mux) => mux.lasts(),
            Self::Three(mux) => mux.lasts() && mux.fresh(),
        }
    }
    fn open(&self) -> bool {
        match self {
            Self::Two(mux) => mux.open(),
            Self::Three(mux) => mux.open(),
        }
    }
    /// The most streams at a time, as far as the server allows them by now.
    fn most(&self) -> usize {
        match self {
            Self::Two(mux) => mux.most(),
            Self::Three(mux) => mux.most(),
        }
    }
    fn retire(&mut self) {
        match self {
            Self::Two(mux) => mux.retire(),
            Self::Three(mux) => mux.retire(),
        }
    }
    fn wake(&self) -> Option<Instant> {
        match self {
            Self::Two(_) => None,
            Self::Three(mux) => mux.wake(),
        }
    }
    fn ask(
        &mut self,
        request: &[u8],
        (secure, body): (bool, bool),
        tell: impl FnOnce(u64),
    ) -> io::Result<u64> {
        match self {
            Self::Two(mux) => mux
                .ask(request, secure, body, |id| tell(id.into()))
                .map(u64::from),
            Self::Three(mux) => mux.ask(request, body, tell),
        }
    }
    fn room(&self, id: u64) -> Option<usize> {
        match self {
            Self::Two(mux) => mux.room(id as u32),
            Self::Three(mux) => mux.room(id),
        }
    }
    fn part(&mut self, id: u64, data: &[u8]) {
        match self {
            Self::Two(mux) => mux.part(id as u32, data),
            Self::Three(mux) => mux.part(id, data),
        }
    }
    fn finish(&mut self, id: u64) {
        match self {
            Self::Two(mux) => mux.finish(id as u32),
            Self::Three(mux) => mux.finish(id),
        }
    }
    fn ready(&self, id: u64) -> bool {
        match self {
            Self::Two(mux) => mux.ready(id as u32),
            Self::Three(mux) => mux.ready(id),
        }
    }
    fn heard(&self, id: u64) -> (bool, bool) {
        match self {
            Self::Two(mux) => mux.heard(id as u32),
            Self::Three(mux) => mux.heard(id),
        }
    }
    fn read(&mut self, id: u64, out: &mut Vec<u8>) -> io::Result<Got> {
        match self {
            Self::Two(mux) => mux.read(id as u32, out),
            Self::Three(mux) => mux.read(id, out),
        }
    }
    fn unread(&self) -> usize {
        match self {
            Self::Two(mux) => mux.unread(),
            // The bytes of a stream stay in the connection until someone reads them.
            Self::Three(_) => 0,
        }
    }
    fn trailer(&mut self, id: u64) -> Vec<u8> {
        match self {
            Self::Two(mux) => mux.trailer(id as u32),
            Self::Three(mux) => mux.trailer(id),
        }
    }
    fn leave(&mut self, id: u64) {
        match self {
            Self::Two(mux) => mux.leave(id as u32),
            Self::Three(mux) => mux.leave(id),
        }
    }
}

/// What a transfer waits for.
#[derive(Clone, Copy)]
enum Want {
    /// Room for one more stream.
    Open,
    /// The next part of the reply.
    Reply(u64),
    /// That, or room for a part of the body.
    Both(u64),
    /// Room alone, as the reply is over.
    Room(u64),
    /// Word that the server needs no more of the body.
    End(u64),
}
/// A thread that waits for the one that looks after the connection.
struct Waiter {
    want: Want,
    bell: Arc<Condvar>,
    /// Someone woke it, and it will look, or tell another to.
    rung: bool,
}
impl Waiter {
    fn ring(&mut self) {
        if !std::mem::replace(&mut self.rung, true) {
            self.bell.notify_one();
        }
    }
}
struct State {
    core: Core,
    /// The handshake still waits for the first request.
    ahead: Option<Arc<Ahead>>,
    /// Why the connection ended. What arrived before that is there to read.
    lost: Option<io::Error>,
    /// Over HTTP/2, something could not go out. The next turn makes that `lost`.
    failed: bool,
    /// A thread looks after the connection, and waits for the network.
    driven: bool,
    /// That thread waits for room too, or was told to.
    writes: bool,
    /// The threads that wait for that one.
    waiting: BTreeMap<u64, Waiter>,
    /// How many there were.
    count: u64,
}
impl State {
    fn stirs(&mut self, want: Want) -> bool {
        let core = &mut self.core;
        self.lost.is_some()
            || match want {
                Want::Open => core.open() && !core.waits() || !core.lasts(),
                Want::Reply(id) => core.ready(id),
                Want::Both(id) => core.ready(id) || core.room(id) != Some(0) && !core.waits(),
                Want::Room(id) => match core.room(id) {
                    Some(room) => room > 0 && !core.waits(),
                    None => true,
                },
                Want::End(id) => core.room(id).is_none(),
            }
    }
    /// Wake everyone for whom there is something.
    fn wake(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting);
        for waiter in waiting.values_mut().filter(|waiter| !waiter.rung) {
            if self.stirs(waiter.want) {
                waiter.ring();
            }
        }
        self.waiting = waiting;
    }

    /// How many streams there can be, as far as this side can tell.
    fn most(&self) -> usize {
        match self.lost.is_none() && self.core.lasts() {
            true => self.core.most(),
            false => 0,
        }
    }
    /// Let the network have what this side made.
    fn flush(&mut self) {
        if self.lost.is_some() || self.ahead.is_some() {
            return;
        }
        let result = self.core.flush();
        // Over HTTP/2, the next turn has the error, as what the server said
        // before that is still to be read.
        match (result, &self.core) {
            (Err(error), Core::Three(_)) => self.lost = Some(error),
            (Err(_), Core::Two(_)) => self.failed = true,
            _ => {}
        }
    }
}

struct Last(Connection);
impl Drop for Last {
    fn drop(&mut self) {
        self.0.push();
    }
}
/// A connection that transfers share.
pub(crate) struct Hub {
    state: Mutex<State>,
    /// The threads that wait for that.
    knocks: AtomicUsize,
    /// The socket below, to wait for. As the last of these, it sends what the
    /// others said at their end.
    socket: Last,
    /// Wakes the thread that waits for the network. Only transfers at the same
    /// time need it.
    bell: Option<(UnixStream, UnixStream)>,
    /// The server said how many streams it takes.
    settled: AtomicBool,
    /// What `State::most` said last, which the list asks for each transfer.
    most: AtomicUsize,
    three: bool,
    /// The list, which has the connection, and ends it with itself.
    trunks: Weak<Trunks>,
}
/// How many bytes can wait for threads that wake up. One that looked for more behind that found a
/// little each time, and rang for it.
const AHEAD: usize = 1 << 19;
/// How many times one thread reads from the network at most before the others look.
const STEPS: usize = 32;
/// How long to wait where no one tells that there is more.
const LOOK: Duration = Duration::from_millis(10);
impl Hub {
    fn new(
        core: Core,
        socket: Connection,
        ahead: Option<Arc<Ahead>>,
        trunks: &Arc<Trunks>,
    ) -> Self {
        let bell = || {
            let (ring, hear) = UnixStream::pair().ok()?;
            ring.set_nonblocking(true).ok()?;
            hear.set_nonblocking(true).ok()?;
            Some((ring, hear))
        };
        let bell = trunks.many.load(Relaxed).then(bell).flatten();
        let settled = AtomicBool::new(core.settled() && ahead.is_none());
        let state = State {
            core,
            ahead,
            lost: None,
            failed: false,
            driven: false,
            writes: false,
            waiting: BTreeMap::new(),
            count: 0,
        };
        Self {
            most: AtomicUsize::new(state.most()),
            three: matches!(state.core, Core::Three(_)),
            state: Mutex::new(state),
            knocks: AtomicUsize::new(0),
            socket: Last(socket),
            bell,
            settled,
            trunks: Arc::downgrade(trunks),
        }
    }
    /// Take what arrived, and wake everyone for whom something did. The result
    /// tells whether there can be more at once.
    fn turn(&self, state: &mut State) -> bool {
        // What is there already comes in one go, as waking a thread for each small part of
        // it takes longer than the part does.
        let mut more = self.step(state);
        for _ in 1..STEPS {
            if !more || state.waiting.is_empty() || state.core.unread() > AHEAD {
                break;
            }
            more = self.step(state);
        }
        state.wake();
        more
    }
    fn step(&self, state: &mut State) -> bool {
        if state.lost.is_some() {
            return false;
        }
        let result = match &state.ahead {
            // The body of the request is not all there.
            Some(ahead) if ahead.waits() => state.core.flush().map(|()| false),
            Some(_) => {
                // This does the handshake.
                let below = match &mut state.core {
                    Core::Two(mux) => mux.flush().and_then(|()| mux.below().flush()),
                    Core::Three(_) => Ok(()),
                };
                state.ahead = None;
                self.socket.0.share();
                below.and_then(|()| state.core.turn())
            }
            None => state.core.turn(),
        };
        self.socket.0.push();
        let more = result.unwrap_or_else(|error| {
            state.lost = Some(error);
            false
        });
        self.most.store(state.most(), Relaxed);
        more
    }
    /// Look until there is something, and let the network go on meanwhile. The
    /// time limits are those of `view`.
    fn until<T>(
        &self,
        view: &Connection,
        want: Want,
        look: impl FnMut(&mut State) -> Option<io::Result<T>>,
    ) -> io::Result<T> {
        self.until_fed(view, want, None, look)
    }
    /// The same, and `look` looks at a source of the body too.
    fn until_fed<T>(
        &self,
        view: &Connection,
        want: Want,
        source: Option<BorrowedFd>,
        mut look: impl FnMut(&mut State) -> Option<io::Result<T>>,
    ) -> io::Result<T> {
        let mut state = self.lock();
        let result = loop {
            if let Some(result) = look(&mut state) {
                break result;
            }
            if let Some(lost) = &state.lost {
                break Err(again(lost));
            }
            let time = match view.patience() {
                Ok(time) => time,
                Err(error) => break Err(error),
            };
            // Whoever looks after the connection does not know the source.
            let nap = time.into_iter().chain(source.map(|_| LOOK)).min();
            if state.driven {
                // A look can give the socket something, as one through a tunnel
                // of HTTP/2 does. That goes out only if someone sees to it.
                if !state.writes && self.socket.0.queued() {
                    state.writes = true;
                    self.ring();
                }
                state = Self::park(state, want, nap);
                continue;
            }
            // Let the others take what is there, as more would only cost memory. One of
            // them looks after the connection next, or tells another to.
            let come = self.knocks.load(Relaxed) > 0 || state.waiting.values().any(|w| w.rung);
            if come && state.core.unread() > AHEAD {
                state = Self::park(state, want, nap);
                continue;
            }
            let more = self.turn(&mut state);
            state = self.settle(state);
            if more || state.lost.is_some() || state.stirs(want) {
                continue;
            }
            if state.driven {
                continue;
            }
            state.driven = true;
            // If the last look sent all of it, that look knew.
            let writes = self.socket.0.queued();
            state.writes = writes;
            let wake = state.core.wake();
            drop(state);
            let result = self.rest(writes, source, time, wake);
            state = held(&self.state);
            state.driven = false;
            if let Err(error) = result {
                state.lost.get_or_insert(error);
            }
        };
        let mut state = self.settle(state);
        self.pass(&mut state, self.socket.0.queued());
        result
    }
    /// The state, for a thread that calls `pass` when it is done.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.knocks.fetch_add(1, Relaxed);
        let state = held(&self.state);
        self.knocks.fetch_sub(1, Relaxed);
        state
    }
    /// Wait for the thread that looks after the connection.
    fn park(mut state: MutexGuard<State>, want: Want, time: Option<Duration>) -> MutexGuard<State> {
        let bell = Arc::new(Condvar::new());
        let ticket = state.count;
        state.count += 1;
        let waiter = Waiter {
            want,
            bell: bell.clone(),
            rung: false,
        };
        state.waiting.insert(ticket, waiter);
        let mut state = match time {
            Some(time) => {
                let woken = bell.wait_timeout(state, time);
                woken.unwrap_or_else(PoisonError::into_inner).0
            }
            None => bell.wait(state).unwrap_or_else(PoisonError::into_inner),
        };
        state.waiting.remove(&ticket);
        state
    }
    /// Let one of those that wait look after the connection. `queued` tells that
    /// something waits for the network.
    fn pass(&self, state: &mut State, queued: bool) {
        if state.driven {
            // It may have more to wait for by now, or nothing.
            let ends = state.failed || state.lost.is_some();
            if ends || queued || state.core.wake().is_some() {
                self.ring();
            }
        } else if let Some(waiter) = state.waiting.values_mut().next() {
            waiter.ring();
        }
    }
    fn ring(&self) {
        if let Some((ring, _)) = &self.bell {
            // One that is full rings already.
            let _ = (&*ring).write(&[0]);
        }
    }
    /// Tell everyone once the server said how many streams it takes.
    fn settle<'a>(&'a self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let now = state.lost.is_some() || state.ahead.is_none() && state.core.settled();
        if !now || self.settled.swap(true, Relaxed) {
            return state;
        }
        // No one may wait for the list with a connection in hand.
        drop(state);
        if let Some(trunks) = self.trunks.upgrade() {
            trunks.tell();
        }
        held(&self.state)
    }
    /// Wait for the network.
    fn rest(
        &self,
        writes: bool,
        source: Option<BorrowedFd>,
        time: Option<Duration>,
        wake: Option<Instant>,
    ) -> io::Result<()> {
        let now = Instant::now();
        let wake = wake.map(|wake| wake.saturating_duration_since(now));
        // Without a bell, no one tells that there is more to wait for.
        let many = |trunks: Arc<Trunks>| trunks.many.load(Relaxed);
        let many = self.bell.is_none() && self.trunks.upgrade().is_some_and(many);
        let look = many.then_some(LOOK);
        let time = time.into_iter().chain(wake).chain(look).min();
        let bell = self.bell.as_ref().map(|(_, hear)| hear);
        if self
            .socket
            .0
            .stir(writes, bell.map(AsFd::as_fd), source, time)?
        {
            if let Some(mut bell) = bell {
                while matches!(bell.read(&mut [0; 64]), Ok(64)) {}
            }
        }
        Ok(())
    }
    /// Do this at once, and let the network have what it made.
    fn now<T>(&self, act: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.lock();
        let result = act(&mut state);
        state.flush();
        self.most.store(state.most(), Relaxed);
        self.pass(&mut state, false);
        // The others go on while the system copies it.
        drop(state);
        if self.socket.0.push() {
            let mut state = held(&self.state);
            state.wake();
            // The one that looks after the connection can wait for room too, and
            // has not heard that there is some.
            self.pass(&mut state, true);
        }
        result
    }
    /// Answer the server while a transfer is busy with what it has.
    pub(crate) fn tend(&self) {
        let mut state = held(&self.state);
        if !state.driven {
            self.turn(&mut state);
            state = self.settle(state);
        }
        self.pass(&mut state, self.socket.0.queued());
    }
    /// Whether another transfer can come, as far as this side can tell, and
    /// whether that is so while `users` are there.
    fn fits(&self, users: usize) -> (bool, bool) {
        // A server that never stops sending may not hold the others up.
        const TURNS: usize = 100;
        if users == 0 {
            let mut state = held(&self.state);
            // The connection can have ended since anyone looked at it.
            self.socket.0.doubt(true);
            for _ in 0..TURNS {
                if !self.turn(&mut state) {
                    break;
                }
            }
            self.socket.0.doubt(false);
        }
        let most = self.most.load(Relaxed);
        (most > 0, users < most)
    }
    /// Take no more transfers.
    fn retire(&self) {
        held(&self.state).core.retire();
        self.most.store(0, Relaxed);
    }
}
/// The error of a connection for one more of its transfers.
fn again(error: &io::Error) -> io::Error {
    if let Some(fault) = h2::Fault::of(error) {
        return fault.into();
    }
    if let Some(fault) = bu_http3::Fault::of(error) {
        return fault.into();
    }
    if let Some(fault) = bu_quic::Fault::of(error) {
        return fault.into();
    }
    if let Some(fault) = bu_tls::Fault::of(error) {
        return fault.into();
    }
    match error.raw_os_error() {
        Some(code) => io::Error::from_raw_os_error(code),
        None if error.get_ref().is_some() => io::Error::new(error.kind(), error.to_string()),
        None => error.kind().into(),
    }
}

/// What is left of a body when the reply begins.
struct Rest {
    body: Cursor,
    pace: Pace,
}
/// The place of one transfer on a connection, with one request after another.
/// It reads like a reply of HTTP/1.1.
pub(crate) struct Handle {
    hub: Arc<Hub>,
    /// The number of the connection.
    trunk: u64,
    /// The limits of the transfer.
    view: Connection,
    three: bool,
    /// The stream of the last request.
    id: Option<u64>,
    rest: Option<Rest>,
    /// The server wanted no more of the body before its end.
    cut: bool,
    /// How much of the body went out, and how much of that no one heard of.
    fed: u64,
    news: u64,
    out: Vec<u8>,
    at: usize,
}
/// How much of a body goes out in one step, so that the server works while the
/// next one is encrypted. What is little more goes with it.
const PART: usize = 1 << 14;
impl Handle {
    pub(crate) fn protocol(&self) -> &'static str {
        if self.three {
            "HTTP/3"
        } else {
            "HTTP/2"
        }
    }
    pub(crate) fn three(&self) -> bool {
        self.three
    }
    /// The first request went out before the connection changed to HTTP/2.
    pub(crate) fn first(mut self) -> Self {
        self.id = Some(1);
        self
    }
    pub(crate) fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
    pub(crate) fn view(&self) -> &Connection {
        &self.view
    }
    /// Send the header of a request. `body` tells whether a body follows, and
    /// `tell` hears the number of its stream.
    pub(crate) fn ask(
        &mut self,
        request: &[u8],
        secure: bool,
        body: bool,
        tell: impl Fn(u64),
    ) -> io::Result<()> {
        self.quit();
        (self.rest, self.cut) = (None, false);
        (self.fed, self.news) = (0, 0);
        self.out.clear();
        self.at = 0;
        let id = self.hub.until(&self.view, Want::Open, |state| {
            if state.lost.is_some() {
                return None;
            }
            if !state.core.lasts() {
                // Nothing went out, so another connection can have it.
                return Some(Err(h2::Fault::Refused(0).into()));
            }
            // As with a part of a body, what went before is out first.
            let open = state.core.open() && !state.core.waits();
            open.then(|| state.core.ask(request, (secure, body), &tell))
        })?;
        self.id = Some(id);
        self.hub.now(|_| ());
        Ok(())
    }
    /// Send the body, up to its end or to the start of the reply, and tell
    /// whether that was all of it. A server can want to send a part of the reply
    /// before it takes more of the body, so the rest goes out as the reply is
    /// read.
    pub(crate) fn send(&mut self, body: Body, mut pace: Pace) -> io::Result<bool> {
        let Some(id) = self.id else {
            return Ok(false);
        };
        let mut body = Cursor::new(body);
        while !body.over() {
            if let Some(flow) = body.awaits() {
                let look = |state: &mut State| {
                    let core = &state.core;
                    let heard = core.ready(id) || core.heard(id).1 || core.room(id).is_none();
                    match state.lost.is_none() || heard {
                        true if heard => Some(Ok(false)),
                        true => flow.ready().then_some(Ok(true)),
                        false => None,
                    }
                };
                let (want, source) = (Want::Reply(id), Some(flow.fd()));
                if !self.hub.until_fed(&self.view, want, source, look)? {
                    break;
                }
                let bytes = body.next(PIECE)?;
                if !bytes.is_empty() {
                    trace::sent(bytes);
                }
                continue;
            }
            let room = self.hub.until(&self.view, Want::Both(id), |state| {
                let core = &mut state.core;
                match core.room(id) {
                    _ if core.ready(id) || core.heard(id).1 => Some(Ok(0)),
                    _ if state.lost.is_some() => None,
                    Some(0) => None,
                    Some(room) => (!core.waits()).then_some(Ok(room)),
                    None => Some(Ok(0)),
                }
            })?;
            if room == 0 {
                break;
            }
            let count = pace.write(body.next(room)?, |data| Ok(self.part(id, data)))?;
            body.consume(count);
        }
        if body.over() {
            self.hub.now(|state| state.core.finish(id));
            if body.left().is_none() {
                let count = self.fed;
                trace::info(&format!("upload completely sent off: {count} bytes"));
            }
            return Ok(true);
        }
        self.rest = Some(Rest { body, pace });
        Ok(false)
    }
    /// Send as much as there is room for now, and see what arrived.
    fn part(&mut self, id: u64, data: &[u8]) -> usize {
        let size = self.hub.now(|state| {
            let core = &mut state.core;
            let room = if core.waits() { None } else { core.room(id) };
            let mut size = room.unwrap_or(0).min(data.len());
            if size >= PART + PART / 2 {
                size = PART;
            }
            if size > 0 {
                core.part(id, &data[..size]);
            }
            size
        });
        self.hub.tend();
        // The next wait has the error of one that is too slow.
        let _ = self.view.tally(size as u64);
        meter::sent(size);
        self.fed += size as u64;
        self.news += size as u64;
        size
    }
    /// Send some of what is left of the body.
    fn feed(&mut self, id: u64) -> io::Result<()> {
        let Some(mut rest) = self.rest.take() else {
            return Ok(());
        };
        if let Some(flow) = rest.body.awaits() {
            if !flow.ready() {
                match self.hub.now(|state| state.core.room(id).is_some()) {
                    true => self.rest = Some(rest),
                    false => self.cut = true,
                }
                return Ok(());
            }
            let bytes = rest.body.next(PIECE)?;
            if !bytes.is_empty() {
                trace::sent(bytes);
            }
        }
        let wants = self.hub.now(|state| {
            let core = &mut state.core;
            let goes = state.lost.is_none() && !core.waits();
            core.room(id).map(|room| if goes { room } else { 0 })
        });
        match wants {
            // The server needs no more of it.
            None => {
                self.cut = true;
                return Ok(());
            }
            Some(0) => {}
            Some(room) => {
                let Rest { body, pace } = &mut rest;
                let count = pace.write(body.next(room)?, |data| Ok(self.part(id, data)))?;
                body.consume(count);
            }
        }
        if !rest.body.over() {
            self.rest = Some(rest);
        } else {
            self.hub.now(|state| state.core.finish(id));
            let count = self.fed;
            trace::info(&format!("upload completely sent off: {count} bytes"));
        }
        Ok(())
    }
    /// The reply is complete, but the server can still want the rest of the body.
    /// Wait until it does, or says that it needs no more.
    fn wait(&mut self, id: u64) -> io::Result<()> {
        let want = Want::Room(id);
        let look = |state: &mut State| {
            // A connection that is lost takes nothing more, which is an error
            // unless the server said that it needs no more.
            let over = state.core.room(id).is_none();
            (over || state.lost.is_none() && state.stirs(want)).then_some(Ok(()))
        };
        self.hub.until(&self.view, want, look)
    }
    /// Send no more of the body. The result is how much of it went out, if that
    /// is not all.
    pub(crate) fn stop(&mut self) -> Option<u64> {
        let rest = self.rest.take().is_some();
        (std::mem::take(&mut self.cut) || rest).then_some(self.fed)
    }
    /// Tell that the server wanted no more of the body.
    pub(crate) fn told(&mut self) {
        if std::mem::take(&mut self.cut) {
            let count = self.fed;
            trace::info(&format!("abort upload after having sent {count} bytes"));
        }
    }
    /// How many bytes of the body went out since the last call.
    pub(crate) fn fed(&mut self) -> u64 {
        std::mem::take(&mut self.news)
    }
    /// Whether the request is not the first one of the connection.
    pub(crate) fn later(&self) -> bool {
        self.id.is_some_and(|id| id > 1)
    }
    /// Whether any part of the reply arrived.
    pub(crate) fn begun(&self) -> bool {
        let state = held(&self.hub.state);
        self.id.is_some_and(|id| state.core.heard(id).0)
    }
    /// The fields after the body of the reply.
    pub(crate) fn trailer(&mut self) -> Vec<u8> {
        let mut state = held(&self.hub.state);
        let id = self.id;
        id.map_or_else(Vec::new, |id| state.core.trailer(id))
    }
    /// Take no more transfers on this connection.
    pub(crate) fn retire(&self) {
        self.hub.retire();
    }
    /// Give the stream up. One that is over is only forgotten.
    fn quit(&mut self) {
        if let Some(id) = self.id.take() {
            self.hub.now(|state| state.core.leave(id));
        }
    }
}
impl Read for Handle {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Handle {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while let Some(id) = self.id.filter(|_| self.at == self.out.len()) {
            self.at = 0;
            self.out.clear();
            // The body and the reply take turns, as a server can stop reading
            // until someone takes its reply.
            self.feed(id)?;
            let body = self.rest.is_some();
            let flow = self.rest.as_ref().and_then(|rest| rest.body.awaits());
            let want = if body && flow.is_none() {
                Want::Both(id)
            } else {
                Want::Reply(id)
            };
            let out = &mut self.out;
            let look = |state: &mut State| match state.core.read(id, out) {
                Ok(Got::Nothing) => {
                    let ready = match flow {
                        Some(flow) => flow.ready() || state.core.room(id).is_none(),
                        None => state.stirs(want),
                    };
                    let feeds = body && state.lost.is_none() && ready;
                    feeds.then_some(Ok(Got::Nothing))
                }
                Ok(got) => {
                    state.flush();
                    Some(Ok(got))
                }
                Err(error) => Some(Err(error)),
            };
            let source = flow.map(|flow| flow.fd());
            let got = self.hub.until_fed(&self.view, want, source, look)?;
            if got == Got::End {
                let Some(rest) = &self.rest else {
                    break;
                };
                // More can come at any time.
                if let Some(flow) = rest.body.awaits() {
                    let look = |state: &mut State| {
                        let over = flow.ready() || state.core.room(id).is_none();
                        over.then_some(Ok(()))
                    };
                    let (want, source) = (Want::End(id), Some(flow.fd()));
                    self.hub.until_fed(&self.view, want, source, look)?;
                    continue;
                }
                self.wait(id)?;
                continue;
            }
            self.view.tally(self.out.len() as u64)?;
        }
        Ok(&self.out[self.at..])
    }
    fn consume(&mut self, n: usize) {
        self.at += n;
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.quit();
        if let Some(trunks) = self.hub.trunks.upgrade() {
            trunks.release(self.trunk);
        }
    }
}

/// A connection in the list.
struct Trunk {
    place: Place,
    id: u64,
    name: Vec<u8>,
    hub: Arc<Hub>,
    users: usize,
    made: Instant,
    /// NTLM logged it in at the proxy that made the tunnel.
    bound: bool,
}
#[derive(Default)]
struct Rows {
    open: Vec<Trunk>,
    /// Where a transfer connects to now, and others wait for it.
    making: Vec<Place>,
    /// Where no one needs to wait, because the connection there was one of
    /// HTTP/1.1 or did not come to be.
    alone: Vec<Place>,
    /// How many transfers wait for news of these.
    waiting: usize,
}
/// The connections that transfers share.
#[derive(Default)]
pub(crate) struct Trunks {
    rows: Mutex<Rows>,
    news: Condvar,
    /// There are transfers at the same time.
    many: AtomicBool,
    /// None of them waits for the connection of another.
    hurries: AtomicBool,
}
/// What a transfer that needs a connection gets.
pub(crate) enum Found {
    Line(Box<Line>),
    /// It has to make one, and others may wait for that.
    Make(Option<Maker>),
}
/// A place on a connection that others made.
pub(crate) struct Line {
    pub(crate) handle: Handle,
    pub(crate) id: u64,
    pub(crate) name: Vec<u8>,
    /// No one else is on it, and it had earlier transfers.
    pub(crate) idle: bool,
}
/// Ends the wait of the others, whatever became of the connection.
pub(crate) struct Maker(Arc<Trunks>, Place);
impl Drop for Maker {
    fn drop(&mut self) {
        let mut rows = held(&self.0.rows);
        if let Some(at) = rows.making.iter().position(|place| *place == self.1) {
            rows.making.remove(at);
        }
        if !rows.open.iter().any(|trunk| trunk.place == self.1) {
            rows.alone.push(self.1.clone());
        }
        self.0.publish(&rows);
    }
}
impl Trunks {
    /// Get ready for transfers at the same time. With `hurries`, none of them
    /// waits to see whether it can use the connection of another.
    pub(crate) fn prepare(&self, hurries: bool) {
        self.many.store(true, Relaxed);
        self.hurries.store(hurries, Relaxed);
    }
    /// Whether a transfer whose turn came at this time leaves a connection to
    /// others. With --parallel-immediate, the ones that start at the same time
    /// have a connection each, however fast the first of these is there.
    fn avoids(&self, since: Instant, trunk: &Trunk) -> bool {
        self.hurries.load(Relaxed) && trunk.users > 0 && trunk.made > since
    }
    /// Whether someone makes a connection that others can share.
    pub(crate) fn makes(&self) -> bool {
        !held(&self.rows).making.is_empty()
    }
    /// Whether transfers wait for the connection of another.
    pub(crate) fn shares(&self) -> bool {
        self.many.load(Relaxed) && !self.hurries.load(Relaxed)
    }
    /// A connection to a place, or the task to make one. With `shares`, the
    /// first one there can turn out to have room for others, which wait for it
    /// for as long as `patience` allows. The turn of the transfer came at `since`.
    pub(crate) fn find(
        self: &Arc<Self>,
        place: &Place,
        since: Instant,
        ntlm: bool,
        shares: bool,
        patience: impl Fn() -> Result<Duration>,
    ) -> Result<Found> {
        let mut rows = held(&self.rows);
        let mut told = false;
        loop {
            let mut soon = rows.making.contains(place);
            let mut at = 0;
            while at < rows.open.len() {
                let trunk = &mut rows.open[at];
                let other = trunk.place != *place || trunk.bound && !ntlm;
                if other || self.avoids(since, trunk) {
                    at += 1;
                    continue;
                }
                if !trunk.hub.settled.load(Relaxed) {
                    soon = true;
                    at += 1;
                    continue;
                }
                let users = trunk.users;
                match trunk.hub.fits(users) {
                    (_, true) => {
                        trunk.users += 1;
                        let line = Line {
                            handle: Handle::new(trunk, trunk.hub.socket.0.view()),
                            id: trunk.id,
                            name: trunk.name.clone(),
                            idle: users == 0,
                        };
                        if told {
                            trace::info("Multiplexed connection found");
                        }
                        return Ok(Found::Line(Box::new(line)));
                    }
                    (false, _) if users == 0 => drop(rows.open.remove(at)),
                    _ => at += 1,
                }
            }
            if !shares {
                return Ok(Found::Make(None));
            }
            if !soon {
                if rows.alone.contains(place) {
                    return Ok(Found::Make(None));
                }
                rows.making.push(place.clone());
                return Ok(Found::Make(Some(Maker(self.clone(), place.clone()))));
            }
            let time = patience()?;
            if !told {
                trace::info("Waiting on connection to negotiate possible multiplexing.");
                told = true;
            }
            rows.waiting += 1;
            let woken = self.news.wait_timeout(rows, time);
            rows = woken.unwrap_or_else(PoisonError::into_inner).0;
            rows.waiting -= 1;
        }
    }
    /// Put a new connection on the list, with its first transfer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        self: &Arc<Self>,
        place: &Place,
        (id, name): (u64, &[u8]),
        core: Core,
        socket: &Connection,
        ahead: Option<Arc<Ahead>>,
        bound: bool,
    ) -> Handle {
        let hub = Hub::new(core, socket.clone(), ahead, self);
        let trunk = Trunk {
            place: place.clone(),
            id,
            name: name.to_vec(),
            hub: Arc::new(hub),
            users: 1,
            made: Instant::now(),
            bound,
        };
        let handle = Handle::new(&trunk, socket.clone());
        held(&self.rows).open.push(trunk);
        handle
    }
    /// Whether there is a connection to a place.
    pub(crate) fn has(&self, place: &Place) -> bool {
        held(&self.rows).open.iter().any(|t| t.place == *place)
    }
    /// The name of the server of a connection that is still open, and whether a
    /// transfer uses it.
    pub(crate) fn state(&self, id: u64) -> Option<(Vec<u8>, bool)> {
        let rows = held(&self.rows);
        let trunk = rows.open.iter().find(|trunk| trunk.id == id)?;
        Some((trunk.name.clone(), trunk.users > 0))
    }
    /// Let everyone who waits look at the list again.
    fn tell(&self) {
        self.publish(&held(&self.rows));
    }
    fn publish(&self, rows: &Rows) {
        if rows.waiting > 0 {
            self.news.notify_all();
        }
    }
    /// A transfer leaves a connection, which stays for the next one unless it
    /// takes no more. Until the server said how many streams it takes, others
    /// wait for that, and no one is left to hear it.
    fn release(&self, id: u64) {
        const MOST: usize = 5;
        let mut gone = Vec::new();
        let mut rows = held(&self.rows);
        if let Some(at) = rows.open.iter().position(|trunk| trunk.id == id) {
            let mut trunk = rows.open.remove(at);
            trunk.users -= 1;
            let stays = || trunk.hub.settled.load(Relaxed) && trunk.hub.fits(1).0;
            if trunk.users > 0 || stays() {
                // The newest is last.
                rows.open.push(trunk);
            } else {
                gone.push(trunk);
            }
        }
        let idle = |trunk: &Trunk| trunk.users == 0;
        while rows.open.iter().filter(|trunk| idle(trunk)).count() > MOST {
            if let Some(at) = rows.open.iter().position(idle) {
                gone.push(rows.open.remove(at));
            }
        }
        self.publish(&rows);
        // Its end can take a moment, and no one has to wait for that.
        drop(rows);
        drop(gone);
    }
}
impl Handle {
    fn new(trunk: &Trunk, view: Connection) -> Self {
        Self {
            hub: trunk.hub.clone(),
            trunk: trunk.id,
            view,
            three: trunk.hub.three,
            id: None,
            rest: None,
            cut: false,
            fed: 0,
            news: 0,
            out: Vec::new(),
            at: 0,
        }
    }
}

/// A server that says nothing, and to which nothing goes any more once this is set.
#[cfg(test)]
struct Fails(Arc<AtomicBool>);
#[cfg(test)]
impl Read for Fails {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
#[cfg(test)]
impl Write for Fails {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.0.load(Relaxed) {
            true => Err(io::ErrorKind::BrokenPipe.into()),
            false => Ok(bytes.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[cfg(test)]
impl crate::connect::Stream for Fails {
    fn quiet(&mut self) -> bool {
        true
    }
    fn waits(&mut self) -> bool {
        false
    }
}
#[cfg(test)]
fn idle(fails: Arc<AtomicBool>) -> (Hub, Connection, Arc<Trunks>) {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let socket = Connection::udp(socket, Some(end));
    let trunks = Arc::new(Trunks::default());
    trunks.prepare(false);
    let core = Core::Two(Box::new(h2::Mux::new(Box::new(Fails(fails)) as Wire)));
    let hub = Hub::new(core, socket.clone(), None, &trunks);
    (hub, socket, trunks)
}

#[cfg(test)]
fn ask(state: &mut State) -> u64 {
    let request = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
    state.core.ask(request, (false, false), |_| ()).unwrap()
}

/// The thread that looks after the connection waits for room, which another one
/// makes while the server says nothing.
#[test]
fn room_wakes_the_one_that_looks_after_the_connection() {
    let (hub, socket, _trunks) = idle(Arc::default());
    let id = hub.now(ask);
    let room = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| {
            hub.until(&socket, Want::Reply(id), |_| {
                room.load(Relaxed).then_some(Ok(()))
            })
        });
        while !held(&hub.state).driven {
            std::thread::yield_now();
        }
        room.store(true, Relaxed);
        socket.crowd();
        hub.now(|_| ());
        waits.join().unwrap().unwrap();
    });
}

/// A transfer waits, and what is there for the network has no one that sends it.
/// The one that looks after the connection does so.
#[test]
fn what_waits_for_the_network_wakes_the_one_that_sends_it() {
    let (near, mut far) = UnixStream::pair().unwrap();
    let limit = Some(Duration::from_secs(20));
    far.set_read_timeout(limit).unwrap();
    let socket = Connection::shared(near, limit.map(|limit| Instant::now() + limit));
    let trunks = Arc::new(Trunks::default());
    trunks.prepare(false);
    let core = Core::Two(Box::new(h2::Mux::new(Box::new(socket.clone()) as Wire)));
    let hub = Hub::new(core, socket.clone(), None, &trunks);
    let id = hub.now(ask);
    let over = AtomicBool::new(false);
    let wait = |want| {
        let look = |_: &mut State| over.load(Relaxed).then_some(Ok(()));
        hub.until(&socket, want, look).unwrap();
    };
    const COUNT: usize = 50;
    std::thread::scope(|scope| {
        scope.spawn(|| wait(Want::Reply(id)));
        while !held(&hub.state).driven {
            std::thread::yield_now();
        }
        let mut state = held(&hub.state);
        let long = "a".repeat(20_000);
        let request = format!("GET / HTTP/1.1\r\nHost: a\r\nLong: {long}\r\n\r\n");
        for _ in 1..COUNT {
            let own = (false, false);
            state.core.ask(request.as_bytes(), own, |_| ()).unwrap();
        }
        state.flush();
        assert!(!state.stirs(Want::Open));
        drop(state);
        scope.spawn(|| {
            let look = |state: &mut State| state.stirs(Want::Open).then_some(Ok(()));
            hub.until(&socket, Want::Open, look).unwrap();
        });
        let mut seen = 0;
        far.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
        while seen < COUNT {
            seen += usize::from(h2::Frame::read(&mut far).unwrap().kind == h2::HEADERS);
        }
        over.store(true, Relaxed);
        // Any frame ends the wait.
        let mut out = Vec::new();
        h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
        far.write_all(&out).unwrap();
    });
}

/// Another transfer has much to read, so one that sends its input as it comes lets it
/// go first. No one else sees that there is new input meanwhile.
#[test]
fn a_transfer_that_lets_others_go_first_sees_its_input() {
    let (near, mut far) = UnixStream::pair().unwrap();
    let limit = Duration::from_secs(5);
    let socket = Connection::shared(near, Some(Instant::now() + limit));
    let trunks = Arc::new(Trunks::default());
    trunks.prepare(false);
    let core = Core::Two(Box::new(h2::Mux::new(Box::new(socket.clone()) as Wire)));
    let hub = Hub::new(core, socket.clone(), None, &trunks);
    let (reads, sends) = (hub.now(ask), hub.now(ask));
    let mut out = Vec::new();
    h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
    // The end of the header, and `:status: 200`.
    h2::frame(&mut out, h2::HEADERS, 4, reads as u32, &[0x88]);
    const PARTS: usize = (AHEAD >> 14) + 1;
    for _ in 0..PARTS {
        h2::frame(&mut out, h2::DATA, 0, reads as u32, &[0; 1 << 14]);
    }
    std::thread::scope(|scope| {
        scope.spawn(|| {
            far.set_write_timeout(Some(limit)).unwrap();
            far.write_all(&out).unwrap();
        });
        let look = |state: &mut State| (state.core.unread() >= PARTS << 14).then_some(Ok(()));
        hub.until(&socket, Want::Reply(reads), look).unwrap();
        // The other transfer is on its way here.
        hub.knocks.fetch_add(1, Relaxed);
        let mut input = false;
        let look = |_: &mut State| std::mem::replace(&mut input, true).then_some(Ok(()));
        let source = std::fs::File::open("/dev/null").unwrap();
        let source = Some(source.as_fd());
        let began = Instant::now();
        let result = hub.until_fed(&socket, Want::Reply(sends), source, look);
        result.unwrap();
        assert!(began.elapsed() < limit / 2);
    });
}

/// The server says nothing, and no byte waits for the network when a write
/// fails. The transfer that waits must hear of it all the same.
#[test]
fn a_write_that_fails_wakes_the_one_that_waits() {
    let fails = Arc::new(AtomicBool::new(false));
    let (hub, socket, _trunks) = idle(fails.clone());
    let id = hub.now(ask);
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| {
            hub.until(&socket, Want::Reply(id), |state| {
                match state.core.read(id, &mut Vec::new()) {
                    Ok(Got::Nothing) => None,
                    got => Some(got),
                }
            })
        });
        while !held(&hub.state).driven {
            std::thread::yield_now();
        }
        fails.store(true, Relaxed);
        hub.now(ask);
        let error = waits.join().unwrap().map(|_| ()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    });
}

/// With --parallel-immediate, a transfer that starts late, as its thread was not
/// there sooner, still has a connection of its own. One whose turn comes later
/// can go along with another.
#[test]
fn transfers_that_begin_together_have_their_own_connections() {
    let (near, _far) = UnixStream::pair().unwrap();
    let socket = Connection::shared(near, None);
    let trunks = Arc::new(Trunks::default());
    trunks.prepare(true);
    let place = Place::plain();
    let began = Instant::now();
    let core = Core::Two(Box::new(h2::Mux::new(Box::new(socket.clone()) as Wire)));
    let own = trunks.add(&place, (0, b""), core, &socket, None, false);
    own.hub.settled.store(true, Relaxed);
    let shares = |since| {
        let found = trunks.find(&place, since, false, false, || Err(BAD));
        matches!(found, Ok(Found::Line(_)))
    };
    assert!(!shares(began));
    assert!(shares(Instant::now()));
}
