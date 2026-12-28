//! A process that serves connections, many at once in one thread.
use crate::{
    access::verdict,
    cache,
    conf::*,
    conn::{Connection, Shared},
    inner::Inner,
    listen::{Address, Listener, Stream},
    log::{cause, report, Clock},
    quic::{self, open_letter, Line, Mail, Port, LARGEST},
    reads::Crews,
    serve::Link,
    signals::{self, Signals},
    status::{Errand, Stapler},
    tally::{Counter, Doing},
    upstream::{Group, Net, Whose, LOOKUP, UPSTREAM},
};
use bu_quic::Way;
use bu_sys::{
    events::{Event, Interest, Poller},
    udp::Inbox,
};
use std::{
    cell::{Cell, OnceCell},
    cmp::Reverse,
    collections::{hash_map::Entry, BinaryHeap, HashMap},
    io,
    net::SocketAddr,
    os::{fd::AsFd, unix::net::UnixDatagram},
    rc::Rc,
    time::{Duration, Instant},
};

/// Why a worker stops serving.
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// All connections are over, or time is up.
    Done,
    /// It was told to end at once.
    Stopped,
    /// A process without a master is to read its configuration again.
    Reload,
}

/// A place for a connection. The number of its turn is in the token, so that nothing meant for
/// one connection reaches the next one in its place.
#[derive(Default)]
struct Slot {
    turn: u32,
    connection: Option<Box<Connection>>,
}

pub struct Worker {
    config: Rc<Config>,
    /// The configurations of before that connections still have, with lines for their logs.
    before: Vec<Rc<Config>>,
    /// Which of the workers it is.
    number: usize,
    /// Its name in the list of processes, if it works for a master.
    title: Option<bu_sys::Title>,
    shared: Shared,
    crews: Rc<Crews>,
    slots: Vec<Slot>,
    free: Vec<u32>,
    open: usize,
    alarms: BinaryHeap<Reverse<(Instant, u64)>>,
    /// The number of connections so far.
    count: u64,
    is_accepting: bool,
    /// Whether it ends once its connections do.
    is_ending: bool,
    /// Requests that go on without a client, by their tokens, and how many there were. As they
    /// count for worker_connections like a client does, there are never more of them than that.
    alone: HashMap<u64, Inner>,
    turns: u64,
    /// How often it has waited for events.
    waits: u64,
    /// When to accept again after a failure.
    resume: Option<Instant>,
    /// When the last connections are broken off.
    last: Option<Instant>,
    /// The sockets for QUIC, by the numbers in their tokens. One without clients to come stays for
    /// as long as it has any.
    ports: HashMap<u32, Rc<Port>>,
    /// The connections over QUIC, by the IDs that their clients use.
    lines: HashMap<Vec<u8>, u64>,
    mail: Option<Mail>,
    inbox: Option<Inbox>,
    /// When it may say again that there is no place for a client.
    silence: Option<Instant>,
    /// The questions about certificates of this server that are on their way, by their tokens.
    errands: HashMap<u64, (Rc<Stapler>, Errand)>,
}

/// The bit of a token that is for a listener.
const LISTENER: u64 = 1 << 63;
/// The bit of one that is for a socket with datagrams, and the token of the box where those come
/// that other workers got.
const PORT: u64 = LISTENER | 1 << 32;
const BOX: u64 = LISTENER | 1 << 33;
/// The token of files that threads have read.
const READS: u64 = LISTENER | u32::MAX as u64;
/// The bit of one that is for a request without a client.
const ALONE: u64 = 1 << 61;
/// The bits of one that is for a question about a certificate of this server. As a number of a
/// request without a client, it would be out of reach.
const ERRAND: u64 = ALONE | 1 << 60;
/// How long nothing is accepted after a failure that only time can mend.
const PAUSE: Duration = Duration::from_millis(500);

impl Worker {
    pub fn new(
        config: Rc<Config>,
        number: usize,
        line: usize,
        title: Option<bu_sys::Title>,
        mail: Option<Mail>,
    ) -> io::Result<Self> {
        let poller = match config.main.uses_poll {
            Some(true) => Poller::with_poll()?,
            _ => Poller::new()?,
        };
        let mut worker = Self {
            number,
            title,
            shared: Shared {
                clock: Rc::new(Clock::new(config.zone.clone())),
                room: vec![0; 1 << 16],
                spare: Vec::new(),
                net: Rc::new(Net::new(poller)),
                counter: Counter {
                    tally: Rc::clone(&config.memory.tally),
                    line,
                },
            },
            crews: Rc::new(Crews::new()?),
            before: Vec::new(),
            slots: Vec::new(),
            free: Vec::new(),
            open: 0,
            alarms: BinaryHeap::new(),
            count: 0,
            is_accepting: false,
            is_ending: false,
            alone: HashMap::new(),
            turns: 0,
            waits: 0,
            resume: None,
            last: None,
            ports: HashMap::new(),
            lines: HashMap::new(),
            mail,
            inbox: None,
            silence: None,
            errands: HashMap::new(),
            config,
        };
        let bell = worker.crews.bell.as_fd();
        let mut poller = worker.shared.net.poller.borrow_mut();
        poller.add(bell, READS, Interest::Read)?;
        let own = |own: &UnixDatagram| poller.add(own.as_fd(), BOX, Interest::Read);
        worker
            .mail
            .as_ref()
            .and_then(|mail| mail.with(own))
            .transpose()?;
        drop(poller);
        worker.open_ports()?;
        worker.make_buffer();
        worker.look_after_caches();
        worker.accept_again()?;
        Ok(worker)
    }
    /// Take as large a buffer as the configuration asks for, if it asks for more.
    fn make_buffer(&mut self) {
        let servers = 0..self.config.servers.len();
        let sizes = servers.map(|server| self.config.settings(server).http2_recv_buffer_size);
        let size = sizes.max().unwrap_or(0).max(1 << 16);
        if size > self.shared.room.len() {
            self.shared.room = vec![0; size];
        }
    }
    fn log(&self, level: Level, text: &str) {
        let logs = self.config.main.error_log.as_deref();
        let logs = logs.map_or(&[][..], |logs| logs);
        report(
            &self.config.logs,
            &self.shared.clock,
            logs,
            level,
            None,
            text,
        );
    }

    fn look_after_caches(&self) {
        let caches = &self.config.memory.caches;
        if !caches.is_empty() {
            if let Err(error) = cache::look_after(caches) {
                let text = format!("pthread_create() failed ({})", cause(&error));
                self.log(Level::Alert, &text);
            }
        }
    }
    /// Whether there is no place for another connection.
    fn is_full(&self) -> bool {
        let taken = self.open + self.alone.len() + self.config.listeners.len();
        taken >= self.config.main.connections.unwrap_or(512)
    }
    /// Go on with the requests that lost their client just now.
    fn take_alone(&mut self) {
        loop {
            let new = self.shared.net.alone.take();
            if new.is_empty() {
                return;
            }
            for mut inner in new {
                // Each one counts as the connection that it came from did.
                if self.is_full() {
                    continue;
                }
                self.turns = (self.turns + 1) % ALONE;
                let token = ALONE | self.turns;
                inner.give(token);
                self.alone.insert(token, inner);
                self.go_on(token);
            }
        }
    }

    /// The present configuration, and those of before that are still in use.
    fn configs(&self) -> impl Iterator<Item = &Rc<Config>> {
        std::iter::once(&self.config).chain(&self.before)
    }
    /// The other servers of them all.
    fn groups(&self) -> impl Iterator<Item = &Rc<Group>> {
        self.configs().flat_map(|config| &config.groups)
    }
    /// Write what waits for the logs.
    fn flush(&self) {
        self.configs().for_each(|config| config.logs.flush(None));
    }

    /// Serve until something ends it.
    pub fn run(&mut self, signals: &mut Signals) -> io::Result<End> {
        let mut events = Vec::new();
        loop {
            let limit = self.limit();
            let mut poller = self.shared.net.poller.borrow_mut();
            poller.wait(&mut events, limit, signals.welcome)?;
            drop(poller);
            self.waits += 1;
            if let Some(end) = self.obey(signals) {
                if matches!(end, End::Stopped) {
                    self.drop_all();
                }
                self.flush();
                return Ok(end);
            }
            for event in &events {
                self.serve(event);
            }
            self.renew_staples();
            self.take_alone();
            self.ring();
            self.take_alone();
            if self.is_ending
                && (self.open == 0 && self.alone.is_empty()
                    || self.last.is_some_and(|last| last <= Instant::now()))
            {
                self.break_off();
                return Ok(End::Done);
            }
        }
    }
    /// How long there is nothing to do without an event.
    fn limit(&self) -> Option<Duration> {
        let alarm = self.alarms.peek().map(|Reverse((when, _))| *when);
        let logs = self.configs().filter_map(|config| config.logs.due()).min();
        let kept = self.groups().filter_map(|group| group.due()).min();
        let lookup = self.shared.net.due();
        let alone = self.alone.values().filter_map(Inner::wake).min();
        let errand = self.errands.values().map(|own| own.1.wake()).min();
        let times = [
            alarm,
            self.resume,
            self.last,
            logs,
            kept,
            lookup,
            alone,
            errand,
        ];
        let next = times.into_iter().flatten().min();
        let next = next.map(|next| next.saturating_duration_since(Instant::now()));
        // The keys of old tickets go in time even where no client comes.
        let keys = self.configs().filter_map(|own| own.memory.keys.as_ref());
        next.into_iter().chain(keys.map(|keys| keys.go_on())).min()
    }
    /// Leave the connections as they are, at once. No client may take its part of an answer for
    /// all of it.
    fn drop_all(&mut self) {
        for slot in &mut self.slots {
            if let Some(connection) = &mut slot.connection {
                connection.stream.break_off();
            }
        }
    }
    /// Do what the signals say.
    fn obey(&mut self, signals: &mut Signals) -> Option<End> {
        // The log of the master has said it already where the signal came from there.
        let mut take = |this: &Self, number, what: &str| {
            let text = signals.take(number);
            if let Some(text) = text
                .as_ref()
                .filter(|_| this.title.is_none() || !Signals::is_from_parent(number))
            {
                this.log(Level::Notice, &format!("{text}, {what}"));
            }
            text.is_some()
        };
        if take(self, signals::STOP, "exiting") | take(self, signals::INTERRUPT, "exiting") {
            return Some(End::Stopped);
        }
        let ends = take(self, signals::QUIT, "shutting down");
        if ends || self.title.is_some() && take(self, signals::PAUSE, "shutting down") {
            self.quit();
        }
        if take(self, signals::REOPEN, "reopening logs") {
            self.reopen();
        }
        if take(
            self,
            signals::RELOAD,
            if self.title.is_some() {
                "ignoring"
            } else {
                "reconfiguring"
            },
        ) && self.title.is_none()
            && !self.is_ending
        {
            return Some(End::Reload);
        }
        None
    }
    fn reopen(&mut self) {
        self.log(Level::Notice, "reopening logs");
        for config in self.configs() {
            if let Err(text) = config.logs.open(None) {
                self.log(Level::Emerg, &text);
            }
        }
    }
    /// Take no more connections, and end once those that are here do.
    fn quit(&mut self) {
        if std::mem::replace(&mut self.is_ending, true) {
            return;
        }
        if let Some(title) = &self.title {
            self.log(Level::Notice, "gracefully shutting down");
            title.set("teapot: worker process is shutting down");
        }
        self.stop_accepting();
        self.config.listeners.iter().for_each(Listener::close);
        for port in self.ports.values() {
            port.is_ending.set(true);
        }
        // What comes to those of others is theirs, or finds its way back here.
        let passed = |port: &Port| {
            self.mail
                .as_ref()
                .is_some_and(|own| own.is_passed(port.number))
        };
        let passed: Vec<u32> = self
            .ports
            .iter()
            .filter(|(_, port)| passed(port))
            .map(|own| *own.0)
            .collect();
        passed.into_iter().for_each(|id| self.close_port(id));
        self.last = self.config.main.shutdown.map(|time| Instant::now() + time);
        self.let_go();
    }
    /// End the connections that wait for another request, and each other one behind its answer.
    fn let_go(&mut self) {
        for index in 0..self.slots.len() {
            let Some(connection) = &mut self.slots[index].connection else {
                continue;
            };
            if connection.leave() {
                self.close(index);
            }
        }
    }
    /// End what is left when time is up.
    fn break_off(&mut self) {
        for index in 0..self.slots.len() {
            if let Some(connection) = &mut self.slots[index].connection {
                connection.close_exchange();
                self.close(index);
            }
        }
        // Their files on the way to a cache go too.
        self.alone.clear();
        drop(self.shared.net.alone.take());
        self.flush();
    }
    /// Serve new connections by another configuration. A request that is here keeps the one of
    /// before, and its connection ends with it. If this fails, nothing changes.
    pub fn change(&mut self, config: Rc<Config>) -> io::Result<()> {
        self.watch(&config)?;
        self.stop_accepting();
        self.let_go();
        self.before
            .push(std::mem::replace(&mut self.config, config));
        self.make_buffer();
        self.look_after_caches();
        self.is_accepting = true;
        self.resume = None;
        let old: Vec<(u32, Rc<Port>)> = self
            .ports
            .iter()
            .map(|(id, own)| (*id, Rc::clone(own)))
            .collect();
        for (id, port) in old {
            let mut new = self.config.listeners.iter().filter(|own| own.is_quic());
            // The present ones have its socket too, and one poller takes it once.
            match new.any(|own| *own.address() == Address::Net(port.address)) {
                true => self.close_port(id),
                false => port.is_ending.set(true),
            }
        }
        self.open_ports()
    }

    fn accept_again(&mut self) -> io::Result<()> {
        self.resume = None;
        if !self.is_accepting {
            let config = Rc::clone(&self.config);
            self.watch(&config)?;
            self.is_accepting = true;
        }
        Ok(())
    }
    fn stop_accepting(&mut self) {
        if std::mem::replace(&mut self.is_accepting, false) {
            let config = Rc::clone(&self.config);
            self.leave(&config.listeners);
        }
    }
    /// Wait for clients at all sockets of a configuration, or at none.
    fn watch(&mut self, config: &Config) -> io::Result<()> {
        for (index, listener) in config.listeners.iter().enumerate() {
            if listener.is_quic() {
                continue;
            }
            let interest = match listener.is_shared() {
                true => Interest::Accept,
                false => Interest::Read,
            };
            let added = listener.with(self.number, |socket| {
                let token = LISTENER | index as u64;
                let mut poller = self.shared.net.poller.borrow_mut();
                poller.add(socket.fd(), token, interest)
            });
            if let Err(error) = added {
                self.leave(&config.listeners[..index]);
                return Err(error);
            }
        }
        Ok(())
    }
    fn leave(&mut self, listeners: &[Listener]) {
        for listener in listeners.iter().filter(|listener| !listener.is_quic()) {
            let _ = listener.with(self.number, |socket| {
                self.shared.net.poller.borrow_mut().remove(socket.fd())
            });
        }
    }

    /// Ask about the certificates of this server that clients want to know more of.
    fn renew_staples(&mut self) {
        let mut said = Vec::new();
        let configs: Vec<_> = self.configs().map(Rc::clone).collect();
        for config in configs {
            if !config.staplers.bell.take() {
                continue;
            }
            for stapler in &config.staplers.all {
                let mut numbers = 0..;
                let free = numbers.find(|number| !self.errands.contains_key(&(ERRAND | number)));
                let token = ERRAND | free.unwrap_or(0);
                if let Some(errand) = stapler.ask(&self.shared.net, token, &mut said) {
                    self.errands.insert(token, (Rc::clone(stapler), errand));
                    self.go_on(token);
                }
            }
        }
        for (level, text) in said {
            self.log(level, &text);
        }
    }
    fn go_on_errand(&mut self, token: u64) {
        let mut said = Vec::new();
        if let Entry::Occupied(mut own) = self.errands.entry(token) {
            let (stapler, errand) = own.get_mut();
            if stapler.go(errand, &self.shared.net, &mut said) {
                own.remove();
            }
        }
        for (level, text) in said {
            self.log(level, &text);
        }
    }

    /// Log what the lookups had to say.
    fn say_lookups(&self) {
        for text in self.shared.net.said.take() {
            self.log(Level::Error, &text);
        }
    }
    fn serve(&mut self, event: &Event) {
        self.shared.net.begin_turn();
        if event.token & LOOKUP == LOOKUP {
            let clients = self.shared.net.hear(event);
            self.say_lookups();
            for token in clients {
                self.go_on(token);
            }
            return;
        }
        if event.token == READS {
            for token in self.crews.done() {
                self.go_on(token);
            }
            return;
        }
        if event.token == BOX {
            return self.empty_box();
        }
        if event.token & PORT == PORT {
            return self.hear_port(event.token as u32);
        }
        if event.token & LISTENER != 0 {
            if self.is_accepting {
                self.accept((event.token & !LISTENER) as usize);
            }
            return;
        }
        if event.token & UPSTREAM != 0 {
            match self.shared.net.notice(event) {
                Whose::Nobody => (),
                Whose::Kept => self.groups().for_each(|group| group.sweep()),
                Whose::Client(token) => self.go_on(token),
            }
            return;
        }
        let Some(index) = self.index(event.token) else {
            return;
        };
        let Some(connection) = &mut self.slots[index].connection else {
            return;
        };
        let next = match connection.interest {
            // Another event of this turn came first, and this one is for what was watched until
            // then. An end is news again in the next turn.
            Interest::Nothing if connection.changed == self.waits => return,
            // All that can come then is the end of the connection.
            Interest::Nothing => {
                connection.close_exchange();
                None
            }
            _ => connection.go(event.readable, &mut self.shared),
        };
        self.settle(index, next);
    }
    /// There is news of the server that has a request of this connection.
    fn go_on(&mut self, token: u64) {
        self.shared.net.begin_turn();
        if token & ERRAND == ERRAND {
            return self.go_on_errand(token);
        }
        if token & ALONE != 0 {
            if let Entry::Occupied(mut own) = self.alone.entry(token) {
                if own.get_mut().go_alone(&self.shared.net, token) {
                    own.remove();
                }
            }
            return;
        }
        let Some(index) = self.index(token) else {
            return;
        };
        if let Some(connection) = &mut self.slots[index].connection {
            let next = connection.hear_upstream(&mut self.shared);
            self.settle(index, next);
        }
    }
    fn accept(&mut self, number: usize) {
        let config = Rc::clone(&self.config);
        let listener = &config.listeners[number];
        loop {
            if self.is_full() && !self.make_room() {
                self.say_full();
                return self.pause();
            }
            match listener.accept(self.number) {
                Ok((stream, peer)) => {
                    // Where the listener is for all addresses, only the connection knows its own.
                    let local = match (listener.address(), &stream) {
                        (Address::Net(address), Stream::Net(stream))
                            if address.ip().is_unspecified() =>
                        {
                            stream.local_addr().ok()
                        }
                        _ => None,
                    };
                    self.begin(number, stream, None, (peer, local));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                // The client was gone already.
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => (),
                Err(error) => {
                    self.log(Level::Crit, &format!("accept() failed ({})", cause(&error)));
                    return self.pause();
                }
            }
            if config.main.multi_accept != Some(true) {
                return;
            }
        }
    }
    fn say_full(&self) {
        let most = self.config.main.connections.unwrap_or(512);
        let text = format!("{most} worker_connections are not enough");
        self.log(Level::Alert, &text);
    }
    fn pause(&mut self) {
        self.stop_accepting();
        self.resume = Some(Instant::now() + PAUSE);
    }
    /// Close the connection that has waited longest for another request.
    fn make_room(&mut self) -> bool {
        let connections = self.slots.iter().enumerate().filter_map(|(index, slot)| {
            let connection = slot
                .connection
                .as_ref()
                .filter(|connection| connection.is_kept())?;
            Some((connection.deadline, index))
        });
        let oldest = connections.min();
        if let Some((_, index)) = oldest {
            if let Some(connection) = &mut self.slots[index].connection {
                connection.leave();
            }
            self.close(index);
        }
        oldest.is_some()
    }
    /// Take a connection. The answer is its token.
    fn begin(
        &mut self,
        number: usize,
        stream: Stream,
        line: Option<Box<Line>>,
        (peer, local): (Option<SocketAddr>, Option<SocketAddr>),
    ) -> Option<u64> {
        let listener = &self.config.listeners[number];
        let site = listener.site(|| local.map(|local| local.ip()));
        self.count += 1;
        let link = Link {
            number: self.count,
            peer: Cell::new(peer),
            local,
            address: listener.sites[site].address.clone(),
            started: Instant::now(),
            requests: Cell::new(0),
            pipelined: Cell::new(false),
            doing: Cell::new(Doing::Waits),
            left: Cell::new(0),
            origin: OnceCell::new(),
            is_plain: Cell::new(false),
            agreed: OnceCell::new(),
            is_early: Cell::new(false),
            token: Cell::new(0),
            crews: Rc::clone(&self.crews),
            is_debugged: match &self.config.main.debugged[..] {
                [] => false,
                rules => verdict(rules, peer.map(|peer| peer.ip())) == Some(true),
            },
        };
        let config = Rc::clone(&self.config);
        let mut connection = Connection::new(stream, line, link, config, (number, site));
        let index = self
            .free
            .pop()
            .map_or(self.slots.len(), |index| index as usize);
        if index == self.slots.len() {
            self.slots.push(Slot::default());
        }
        let token = self.token(index);
        connection.token = token;
        connection.link.token.set(token);
        let mut poller = self.shared.net.poller.borrow_mut();
        let added = match connection.stream.is_quic() {
            true => Ok(()),
            false => poller.add(connection.stream.fd(), token, connection.interest),
        };
        drop(poller);
        if let Err(error) = added {
            self.log(
                Level::Alert,
                &format!("epoll_ctl() failed ({})", cause(&error)),
            );
            self.free.push(index as u32);
            return None;
        }
        self.open += 1;
        self.shared.counter.accept();
        self.slots[index].connection = Some(Box::new(connection));
        self.settle(index, Some(Interest::Read));
        Some(token)
    }

    /// Look after the sockets for QUIC.
    fn open_ports(&mut self) -> io::Result<()> {
        for port in quic::ports(&self.config, self.number, self.mail.as_ref()) {
            // One that is shared has news for all, as nobody can tell whose a datagram is.
            let mut ids = 0..;
            let Some(id) = ids.find(|id| !self.ports.contains_key(id)) else {
                break;
            };
            let mut poller = self.shared.net.poller.borrow_mut();
            poller.add(port.socket.as_fd(), PORT | u64::from(id), Interest::Read)?;
            drop(poller);
            self.ports.insert(id, port);
        }
        Ok(())
    }
    fn close_port(&mut self, id: u32) {
        if let Some(port) = self.ports.remove(&id) {
            let _ = (self.shared.net.poller.borrow_mut()).remove(port.socket.as_fd());
        }
    }
    /// Give up the sockets that wait for no client, and whose last one is gone.
    fn sweep_ports(&mut self) {
        let is_done = |port: &Rc<Port>| port.is_ending.get() && Rc::strong_count(port) == 1;
        let done: Vec<u32> = self
            .ports
            .iter()
            .filter(|(_, port)| is_done(port))
            .map(|own| *own.0)
            .collect();
        done.into_iter().for_each(|id| self.close_port(id));
    }
    /// Take the datagrams that came to a socket.
    fn hear_port(&mut self, id: u32) {
        /// How often it takes as many as there are, before others have their turn.
        const TURNS: usize = 4;
        let Some(port) = self.ports.get(&id).map(Rc::clone) else {
            return;
        };
        let mut inbox = self.inbox.take().unwrap_or_else(|| Inbox::new(LARGEST + 1));
        let mut touched = Vec::new();
        for _ in 0..TURNS {
            // What went wrong is over, or shows again.
            let count = inbox.receive(&port.socket).unwrap_or(0);
            for at in 0..count {
                let (datagram, peer, local) = inbox.get(at);
                let is_new = match self.find(datagram) {
                    Some(token) => {
                        self.give(token, Way { peer, local }, datagram, &mut touched);
                        false
                    }
                    None => !port.pass_on(&mut self.mail, Way { peer, local }, datagram),
                };
                if is_new {
                    self.meet(&port, Way { peer, local }, datagram, &mut touched);
                }
            }
            if !inbox.is_full() {
                break;
            }
        }
        self.inbox = Some(inbox);
        self.go_on_lines(touched);
    }
    /// Take the datagrams that other workers got.
    fn empty_box(&mut self) {
        /// How many it takes before others have their turn.
        const TURN: usize = 128;
        let mut touched = Vec::new();
        let mut room = [0; 2 * LARGEST];
        for _ in 0..TURN {
            let read = |own: &UnixDatagram| own.recv(&mut room);
            let Some(Ok(size)) = self.mail.as_ref().and_then(|mail| mail.with(read)) else {
                break;
            };
            let Some((address, way, datagram)) = open_letter(&mut room[..size]) else {
                continue;
            };
            if let Some(token) = self.find(datagram) {
                self.give(token, way, datagram, &mut touched);
                continue;
            }
            // Whoever sent it here knew no better, so it goes no further.
            let port = self.ports.values().find(|port| port.address == address);
            if let Some(port) = port.map(Rc::clone) {
                self.meet(&port, way, datagram, &mut touched);
            }
        }
        self.go_on_lines(touched);
    }
    /// The connection that a datagram is for.
    fn find(&self, datagram: &[u8]) -> Option<u64> {
        let id = bu_quic::server::target(datagram)?;
        self.lines.get(id).copied()
    }
    fn give(&mut self, token: u64, way: Way, datagram: &mut [u8], touched: &mut Vec<u64>) {
        let Some(index) = self.index(token) else {
            return;
        };
        let connection = self.slots[index].connection.as_mut();
        if let Some(line) = connection.and_then(|connection| connection.line()) {
            line.receive(way, datagram);
            if !touched.contains(&token) {
                touched.push(token);
            }
        }
    }
    /// Take a datagram that no connection has.
    fn meet(&mut self, port: &Rc<Port>, way: Way, datagram: &mut [u8], touched: &mut Vec<u64>) {
        if bu_quic::server::begins(datagram) && self.is_full() && !self.make_room() {
            let now = Instant::now();
            if self.silence.is_none_or(|silence| silence <= now) {
                self.silence = Some(now + PAUSE);
                self.say_full();
            }
            return;
        }
        match port.meet(way, datagram) {
            Ok(quic::Next::Nothing) => (),
            Ok(quic::Next::Accept(line)) => {
                let local = way.local.unwrap_or(port.address.ip());
                let places = (Some(way.peer), Some((local, port.address.port()).into()));
                let stream = Stream::Quic(Rc::clone(port));
                touched.extend(self.begin(port.number, stream, Some(line), places));
            }
            Err(error) => {
                let text = format!("a connection over QUIC failed ({})", cause(&error));
                self.log(Level::Alert, &text);
            }
        }
    }
    /// Go on with the connections that got something.
    fn go_on_lines(&mut self, touched: Vec<u64>) {
        for token in touched {
            self.shared.net.begin_turn();
            let Some(index) = self.index(token) else {
                continue;
            };
            if let Some(connection) = &mut self.slots[index].connection {
                let next = connection.go(true, &mut self.shared);
                self.settle(index, next);
            }
        }
    }

    fn token(&self, index: usize) -> u64 {
        u64::from(self.slots[index].turn) << 32 | index as u64
    }
    /// The place that a token is for, unless its connection is over.
    fn index(&self, token: u64) -> Option<usize> {
        let index = token as u32 as usize;
        let slot = self.slots.get(index)?;
        (self.token(index) == token && slot.connection.is_some()).then_some(index)
    }
    /// Watch a connection for what it needs next, or end it.
    fn settle(&mut self, index: usize, next: Option<Interest>) {
        let token = self.token(index);
        let Some(connection) = &mut self.slots[index].connection else {
            return;
        };
        let Some(interest) = next else {
            return self.close(index);
        };
        let doing = connection.doing();
        let before = connection.link.doing.replace(doing);
        self.shared.counter.change(before, Some(doing));
        // The end of a client that is gone would be news without an end.
        let is_watched = !connection.is_gone || interest != Interest::Nothing;
        if let Some(line) = connection.line() {
            for name in line.gone.drain(..) {
                self.lines.remove(&name);
            }
            for name in line.made.drain(..) {
                self.lines.insert(name, token);
            }
        } else if interest != connection.interest || is_watched != connection.is_watched {
            (connection.interest, connection.changed) = (interest, self.waits);
            let before = std::mem::replace(&mut connection.is_watched, is_watched);
            let (mut poller, fd) = (self.shared.net.poller.borrow_mut(), connection.stream.fd());
            let result = match (before, is_watched) {
                (true, false) => poller.remove(fd),
                (false, true) => poller.add(fd, token, interest),
                (true, true) => poller.change(fd, token, interest),
                (false, false) => Ok(()),
            };
            drop(poller);
            if result.is_err() {
                return self.close(index);
            }
        }
        // Most deadlines move on before they pass, so that one alarm at a time is enough.
        if connection
            .alarm
            .is_none_or(|alarm| connection.deadline < alarm)
        {
            connection.alarm = Some(connection.deadline);
            self.alarms.push(Reverse((connection.deadline, token)));
        }
    }
    fn close(&mut self, index: usize) {
        let slot = &mut self.slots[index];
        if let Some(mut connection) = slot.connection.take() {
            let doing = connection.link.doing.get();
            self.shared.counter.change(doing, None);
            match connection.line() {
                Some(line) => {
                    for name in line.names().iter().chain(&line.gone) {
                        self.lines.remove(name);
                    }
                }
                None => {
                    let fd = connection.stream.fd();
                    let _ = self.shared.net.poller.borrow_mut().remove(fd);
                }
            }
            slot.turn = (slot.turn + 1) & 0x1fff_ffff;
            self.free.push(index as u32);
            self.open -= 1;
        }
        // Alarms for connections that are over are only in the way.
        if self.alarms.len() > 1024 + 4 * self.open {
            let slots = &self.slots;
            self.alarms.retain(|Reverse((_, token))| {
                slots
                    .get(*token as u32 as usize)
                    .is_some_and(|slot| u64::from(slot.turn) == token >> 32)
            });
        }
    }
    /// Look after everything whose time has come.
    fn ring(&mut self) {
        let now = Instant::now();
        // One that is due again at once has its turn after the events of the others.
        let mut due = Vec::new();
        while let Some(&Reverse(alarm)) = self.alarms.peek() {
            if alarm.0 > now {
                break;
            }
            self.alarms.pop();
            due.push(alarm);
        }
        for (when, token) in due {
            let Some(index) = self.index(token) else {
                continue;
            };
            let Some(connection) = &mut self.slots[index].connection else {
                continue;
            };
            if connection.alarm != Some(when) {
                continue;
            }
            connection.alarm = None;
            self.shared.net.begin_turn();
            let next = match connection.deadline <= now {
                true => connection.expire(&mut self.shared),
                false => Some(connection.interest),
            };
            self.settle(index, next);
        }
        let is_late = |(token, inner): (&u64, &Inner)| {
            inner
                .wake()
                .is_some_and(|wake| wake <= now)
                .then_some(*token)
        };
        let late: Vec<u64> = self.alone.iter().filter_map(is_late).collect();
        late.into_iter().for_each(|token| self.go_on(token));
        let is_late = |own: &(&u64, &(_, Errand))| own.1 .1.wake() <= now;
        let late: Vec<u64> = self
            .errands
            .iter()
            .filter(is_late)
            .map(|own| *own.0)
            .collect();
        late.into_iter().for_each(|token| self.go_on(token));
        self.shared.net.ring(now);
        self.say_lookups();
        for group in self.groups() {
            if group.due().is_some_and(|due| due <= now) {
                group.sweep();
            }
        }
        for config in self.configs() {
            if config.logs.due().is_some_and(|due| due <= now) {
                config.logs.flush(Some(now));
            }
        }
        self.sweep_ports();
        self.before.retain(|config| {
            let is_used = Rc::strong_count(config) > 1;
            if !is_used {
                config.logs.flush(None);
            }
            is_used
        });
        if self.resume.is_some_and(|resume| resume <= now) {
            if let Err(error) = self.accept_again() {
                self.log(
                    Level::Alert,
                    &format!("epoll_ctl() failed ({})", cause(&error)),
                );
                self.pause();
            }
        }
    }
}
