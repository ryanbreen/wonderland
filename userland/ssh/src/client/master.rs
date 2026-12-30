//! The master of a connection that other processes of ssh share: it takes their requests, and hands
//! the messages of their channels on. And what is different for a process that shares one.
use super::{
    let_go, log, seconds, Client, Fork, Main, Pipe, Place, Relay, Result, Road, Share, Stop,
    Wanted, Way, CROWDED, FULL, WRONG,
};
use crate::{
    ask::confirm,
    forward::{Terms, TO_TCP, TO_UNIX},
    mux::{greeting, Guest},
    options::Plan,
    reach::Peer,
    share::{self, question, unpacked, DENIED},
    trust::{Book, Trusted},
};
use bu_ssh::{
    config::shown,
    number::{CLOSE, GLOBAL, GLOBAL_NO, GLOBAL_YES, NO, OPEN, OPENED, OPEN_NO, WINDOW},
    wire::{Fields, Put},
    Error,
};
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

/// What a request comes to: more for a yes, or why not.
type Answer = std::result::Result<Vec<u8>, String>;

impl<'a> Client<'a> {
    /// Do what is wanted by way of a master. What comes back is the same as from `run`.
    pub fn shared(plan: &'a Plan, pipe: Pipe) -> Option<u8> {
        if plan.settings.word("sessiontype") == b"none" && plan.straight.is_none() {
            // The master does all that is left to do.
            return Some(0);
        }
        let mut peer = Peer::unknown();
        Client::over(plan, pipe, &mut peer).run()
    }
    /// Do the same for a client of OpenSSH, which has given this process its files.
    pub fn for_guest(plan: &'a Plan, pipe: Pipe, guest: Guest) {
        let mut peer = Peer::unknown();
        let mut this = Client::over(plan, pipe, &mut peer);
        this.terminal.let_be();
        this.guest = Some(guest);
        this.run();
    }
    fn over(plan: &'a Plan, pipe: Pipe, peer: &'a mut Peer) -> Self {
        // The master has checked the host, and asks the server whether it is there.
        let trusted = Trusted {
            sure: true,
            updates: false,
        };
        let road = Road::Shared(pipe);
        let mut this = Client::new(plan, Book::default(), trusted, peer, road);
        (this.agent, this.renew) = (None, None);
        this.pulse = super::Pulse::new(0, 0, this.began);
        this
    }
    /// Say how it ended.
    pub(super) fn finish_shared(&mut self, stop: Stop, host: &str) -> u8 {
        let status = match stop {
            Stop::Parent => 0,
            Stop::Exit(status) => status,
            Stop::Lost(_) => {
                self.drain();
                255
            }
            _ => 255,
        };
        self.terminal.leave();
        if let (Some(guest), Stop::Exit(_), Some(status)) = (&mut self.guest, &stop, self.status) {
            if self.plan.straight.is_none() {
                guest.ended(status);
            }
        }
        if self.typed && !matches!(stop, Stop::Parent) {
            log::info(&format!("Shared connection to {host} closed."));
        }
        status
    }

    /// Leave the connection to a process in the background, which stays when this one ends. This
    /// one shares it from now on.
    pub(super) fn stay(&mut self) -> Result<()> {
        let (own, other) = UnixStream::pair()?;
        // A session of the user can come and go. This one is no reason to ask.
        let mut other = Pipe::new(other)?;
        other.agent = self.agent.is_some();
        other.display = self.display();
        if self.fork()? {
            self.ears.clear();
            self.terminal.leave();
            return Err(Stop::Share(other));
        }
        drop(other);
        let_go()?;
        self.typed = false;
        self.unused = seconds(self.plan.settings.number("controlpersist"));
        self.take(Share {
            pipe: Pipe::new(own)?,
            greeted: true,
            allowed: true,
        });
        Ok(())
    }
    fn take(&mut self, share: Share) -> u32 {
        let id = self.next;
        self.next = id.wrapping_add(1);
        self.shares.insert(id, share);
        id
    }
    /// Whether another process has a channel.
    pub(super) fn is_shared(&self) -> bool {
        self.relays.values().any(|relay| relay.share.is_some())
    }
    /// End the connection if nobody has a use for it.
    pub(super) fn unused(&mut self, shared: bool) -> Result<()> {
        let idle = !shared && self.channels.is_empty() && self.shares.is_empty();
        if self.main != Main::None || !idle {
            self.idle = None;
            return Ok(());
        }
        let now = Instant::now();
        let since = *self.idle.get_or_insert(now);
        let late = |limit: Duration| now.duration_since(since) >= limit;
        if self.last_call || self.unused.is_some_and(late) {
            return Err(Stop::Exit(0));
        }
        Ok(())
    }

    /// Let those in who want to share the connection.
    pub(super) fn admit(&mut self) {
        let Some(door) = &self.door else { return };
        let Ok(next) = share::next(door) else { return };
        let Some(pipe) = next else {
            log::error("Another user wants to share the connection, and may not");
            return;
        };
        self.take(Share {
            pipe,
            greeted: false,
            allowed: false,
        });
    }
    /// Read what a process says, if there is room for it, and write what is left for it.
    pub(super) fn hear(&mut self, id: u32, room: bool) -> Result<()> {
        let Some(share) = self.shares.get_mut(&id) else {
            return Ok(());
        };
        let mut done = share.pipe.push();
        if room && done.is_ok() {
            done = share.pipe.fill().map(drop);
        }
        match done {
            Ok(()) => Ok(()),
            Err(_) => {
                // It can end with its last messages on their way.
                self.requests_of(id)?;
                self.dismiss(id)
            }
        }
    }
    /// Forget a process, and close what it has open.
    fn dismiss(&mut self, id: u32) -> Result<()> {
        self.shares.remove(&id);
        for relay in self.relays.values_mut() {
            if relay.share != Some(id) {
                continue;
            }
            relay.share = None;
            if let Some(theirs) = relay.theirs.filter(|_| !relay.closed) {
                relay.closed = true;
                self.line.say(&message(CLOSE, theirs))?;
            }
        }
        self.relays.retain(|_, relay| !relay.is_over());
        Ok(())
    }
    /// Do what the messages of all processes ask for.
    pub(super) fn requests(&mut self) -> Result<()> {
        for id in self.shares.keys().copied().collect::<Vec<_>>() {
            self.requests_of(id)?;
            if let Some(share) = self.shares.get_mut(&id) {
                if share.pipe.push().is_err() {
                    self.dismiss(id)?;
                }
            }
        }
        Ok(())
    }
    fn requests_of(&mut self, id: u32) -> Result<()> {
        while self.line.waiting() < CROWDED {
            let Some(share) = self.shares.get_mut(&id) else {
                return Ok(());
            };
            let message = match share.pipe.come() {
                Ok(None) => return Ok(()),
                Ok(Some(message)) if !share.greeted => match greeting(&message) {
                    Some(true) => {
                        share.greeted = true;
                        share.pipe.greet();
                        continue;
                    }
                    Some(false) => return self.welcome(id),
                    None => return self.dismiss(id),
                },
                Ok(Some(message)) => message,
                Err(_) => return self.dismiss(id),
            };
            match self.request(id, &message) {
                Err(Stop::Lost(Error::Foreign)) => return self.dismiss(id),
                done => done?,
            }
        }
        Ok(())
    }
    /// Let a client of OpenSSH in: a process of its own stands between it and this one, and shares
    /// the connection as any other does.
    fn welcome(&mut self, id: u32) -> Result<()> {
        let Some(share) = self.shares.remove(&id) else {
            return Ok(());
        };
        let end = share.pipe.into_end()?;
        let (own, other) = UnixStream::pair()?;
        let master = std::process::id();
        // Nothing here has more than one thread.
        match bu_sys::shell::fork()? {
            Fork::Parent(process) => {
                self.kin.push(process);
                let pipe = Pipe::new(own)?;
                let (greeted, allowed) = (true, false);
                let share = Share {
                    pipe,
                    greeted,
                    allowed,
                };
                self.shares.insert(id, share);
                Ok(())
            }
            Fork::Child => {
                let guest = Guest::new(end, master);
                // All of this belongs to the master.
                self.peer.forget();
                if let Some(door) = &mut self.door {
                    door.forget();
                }
                self.terminal.let_be();
                std::mem::take(&mut self.displays)
                    .into_iter()
                    .for_each(std::mem::forget);
                Err(Stop::Guest(Box::new(guest), Pipe::new(other)?))
            }
        }
    }
    /// One message of a process. `Foreign` is for one that makes no sense.
    fn request(&mut self, id: u32, message: &[u8]) -> Result<()> {
        let mut fields = Fields(&message[1..]);
        let odd = |_| Error::Foreign;
        match message[0] {
            GLOBAL => {
                let kind = fields.string().map_err(odd)?.to_vec();
                fields.byte().map_err(odd)?;
                let answer = self.asked(id, &kind, fields)?;
                if let Some(answer) = &answer {
                    self.answer(id, answer);
                }
                if kind == b"exit" && answer.is_some_and(|answer| answer.is_ok()) {
                    if let Some(share) = self.shares.get_mut(&id) {
                        let _ = share.pipe.flush();
                    }
                    return Err(Stop::Exit(255));
                }
                Ok(())
            }
            OPEN => {
                let kind = fields.string().map_err(odd)?;
                let number = fields.number().map_err(odd)?;
                let known = [&b"session"[..], TO_TCP.as_bytes(), TO_UNIX.as_bytes()];
                let allowed = self.shares.get(&id).is_some_and(|share| share.allowed);
                if !allowed || !known.contains(&kind) {
                    return Err(Error::Foreign.into());
                }
                let own = self.free();
                self.relays.insert(
                    own,
                    Relay {
                        share: Some(id),
                        number,
                        theirs: None,
                        name: format!("{} (shared)", shown(kind)),
                        closed: false,
                        left_alone: false,
                    },
                );
                let mut out = vec![OPEN];
                out.string(kind);
                out.number(own);
                out.extend(fields.0);
                Ok(self.line.say(&out)?)
            }
            number @ WINDOW..=NO => {
                let own = fields.number().map_err(odd)?;
                let relay = self.relays.get_mut(&own);
                let relay = relay.filter(|relay| relay.share == Some(id) && !relay.closed);
                // Its own channels are all that a process can reach.
                let relay = relay.ok_or(Error::Foreign)?;
                let theirs = relay.theirs.ok_or(Error::Foreign)?;
                relay.closed = number == CLOSE;
                let mut out = self::message(number, theirs);
                out.extend(fields.0);
                self.line.say(&out)?;
                if relay.is_over() {
                    self.relays.remove(&own);
                }
                Ok(())
            }
            _ => Err(Error::Foreign.into()),
        }
    }
    fn answer(&mut self, id: u32, answer: &Answer) {
        if let Some(share) = self.shares.get_mut(&id) {
            share.pipe.say(&match answer {
                Ok(more) => [&[GLOBAL_YES], &more[..]].concat(),
                Err(why) => [&[GLOBAL_NO], why.as_bytes()].concat(),
            });
        }
    }
    /// The server listens for a process, at this port if it chose one, or not.
    pub(super) fn answer_far(&mut self, id: u32, answer: std::result::Result<Option<u32>, &str>) {
        let answer = answer.map_err(String::from).map(|port| {
            let mut more = Vec::new();
            if let Some(port) = port {
                more.number(port);
            }
            more
        });
        self.answer(id, &answer);
    }
    /// A request to this process itself. No answer comes back while the server has yet to give its
    /// own.
    fn asked(&mut self, id: u32, kind: &[u8], mut fields: Fields) -> Result<Option<Answer>> {
        let odd = |_| Error::Foreign;
        let asks = matches!(
            self.plan.settings.word("controlmaster"),
            b"ask" | b"autoask"
        );
        let host = self.plan.settings.text("hostname").into_owned();
        let allows = |question: &str| !asks || confirm(question);
        let denied = || Ok(Some(Err(DENIED.into())));
        let (mut loose, mut shows) = (false, false);
        if kind == b"session" {
            (loose, shows) = (fields.flag().map_err(odd)?, fields.flag().map_err(odd)?);
        }
        if !self.trusted.sure && !loose && matches!(kind, b"session" | b"forward" | b"straight") {
            return Ok(Some(Err("the key of the host is not the known one".into())));
        }
        match kind {
            b"session" | b"straight" => {
                let question = match kind {
                    b"straight" => {
                        let to = shown(fields.string().map_err(odd)?);
                        let port = fields.number().map_err(odd)?;
                        format!("Allow forward to [{to}]:{port}? ")
                    }
                    _ => format!("Allow shared connection to {host}? "),
                };
                if !allows(&question) {
                    return denied();
                }
                if let Some(share) = self.shares.get_mut(&id) {
                    share.allowed = true;
                }
                let mut answer = vec![self.agent.is_some().into()];
                if shows {
                    answer.extend(self.display().unwrap_or_default());
                }
                return Ok(Some(Ok(answer)));
            }
            b"forward" => {
                let one = unpacked(&mut fields).map_err(odd)?;
                let theirs = Terms::unpack(&mut fields).map_err(odd)?;
                if !allows(&question(&one, &host)) {
                    return denied();
                }
                let terms = Terms::of(&self.plan.settings, &one).and(theirs);
                if one.way == Way::Remote {
                    let any = matches!(one.from, Place::Port(_, 0));
                    let same = |far: &&mut super::Far| {
                        far.up && far.from == one.from && far.to == one.to && far.terms.fits(&terms)
                    };
                    if let Some(far) = self.far.iter_mut().find(same).filter(|_| !any) {
                        far.maker = far.maker.filter(|maker| *maker == id);
                        return Ok(Some(Ok(Vec::new())));
                    }
                    self.ask_far(&one, terms, Some(id))?;
                    return Ok(None);
                }
                let mut there = false;
                for ear in self.ears.values_mut() {
                    if ear.from == one.from && ear.to == one.to && ear.terms.fits(&terms) {
                        ear.maker = ear.maker.filter(|maker| *maker == id);
                        there = true;
                    }
                }
                if !there && !self.listen(&one, terms, Some(id)) {
                    return Ok(Some(Err("Port forwarding failed".into())));
                }
            }
            b"cancel" => {
                let one = unpacked(&mut fields).map_err(odd)?;
                if !self.cancel(one.way, &one.from, Some(&one.to))? {
                    return Ok(Some(Err("port not forwarded".into())));
                }
            }
            b"back" => {
                self.ears.retain(|_, ear| ear.maker != Some(id));
                let made = |far: &super::Far| far.up && far.maker == Some(id);
                let mut asked = false;
                while let Some(at) = self.far.iter().position(made) {
                    if asked {
                        self.wanted.push_back(Wanted::Nothing);
                    }
                    self.end_far(at)?;
                    asked = true;
                }
                if asked {
                    // The ports are free once the server has answered the last of them.
                    self.wanted.push_back(Wanted::Back(id));
                    return Ok(None);
                }
            }
            b"stop" => {
                let question =
                    format!("Disable further multiplexing on shared connection to {host}? ");
                if !allows(&question) {
                    return denied();
                }
                self.door = None;
                self.last_call = true;
            }
            b"exit" if !allows(&format!("Terminate shared connection to {host}? ")) => {
                return denied()
            }
            // Whoever gets the answer finds no socket any more.
            b"exit" => self.door = None,
            b"renew" => self.renew()?,
            b"list" => return Ok(Some(Ok(self.list().into_bytes()))),
            _ => return Err(Error::Foreign.into()),
        }
        Ok(Some(Ok(Vec::new())))
    }
    /// What ~# shows.
    pub(super) fn list(&self) -> String {
        let own = self.channels.iter().map(|(own, one)| (*own, &one.name));
        let relays = self.relays.iter().map(|(own, one)| (*own, &one.name));
        let mut all: Vec<_> = own.chain(relays).collect();
        all.sort_unstable();
        let lines = all.iter().map(|(own, name)| format!("  #{own} {name}\r\n"));
        let lines: String = lines.collect();
        format!("The following connections are open:\r\n{lines}")
    }

    /// A message of the server for a channel of another process.
    pub(super) fn relayed(&mut self, own: u32, message: &[u8]) -> Result<()> {
        let relay = self.relays.get_mut(&own).ok_or(WRONG)?;
        let number = message[0];
        let mut rest = Fields(&message[5..]);
        // Until the server has said yes or no, it has nothing else to say.
        if relay.theirs.is_none() != matches!(number, OPENED | OPEN_NO) {
            return Err(WRONG.into());
        }
        let mut out = self::message(number, relay.number);
        if number == OPENED {
            let theirs = rest.number()?;
            relay.theirs = Some(theirs);
            out.number(own);
            if relay.share.is_none() {
                relay.closed = true;
                self.line.say(&self::message(CLOSE, theirs))?;
            }
        }
        out.extend(rest.0);
        relay.left_alone |= matches!(number, CLOSE | OPEN_NO);
        relay.closed |= number == OPEN_NO;
        let share = relay.share;
        if relay.is_over() {
            self.relays.remove(&own);
        }
        let Some(share) = share else { return Ok(()) };
        if let Some(Share { pipe, .. }) = self.shares.get_mut(&share) {
            pipe.say(&out);
            // The window of a channel is smaller, so that only a server that ignores it gets here.
            if pipe.waiting() > FULL {
                self.dismiss(share)?;
            }
        }
        Ok(())
    }
}
impl Relay {
    /// Whether both sides have closed it.
    fn is_over(&self) -> bool {
        self.closed && self.left_alone
    }
}
#[test]
fn a_process_reaches_only_channels_of_its_own() {
    use crate::options::{self, Request};
    use bu_ssh::number::{DATA, EOF};
    let words = ["-q", "-F", "none", "web"].map(Into::into);
    let Ok(Request::Run(plan)) = options::read(words.into_iter()) else {
        panic!("no plan");
    };
    let pipes = || {
        let (one, other) = UnixStream::pair().unwrap();
        [one, other].map(|end| Pipe::new(end).unwrap())
    };
    // The server is no more than what reads and writes messages here.
    let ([own, mut server], mut peer) = (pipes(), Peer::unknown());
    let road = Road::Shared(own);
    let (book, trusted) = (Book::default(), Trusted::default());
    let mut master = Client::new(&plan, book, trusted, &mut peer, road);
    let mut others = Vec::new();
    for id in 0..2 {
        let [pipe, other] = pipes();
        let (greeted, allowed) = (true, true);
        #[rustfmt::skip]
        master.shares.insert(id, Share { pipe, greeted, allowed });
        others.push(other);
    }
    let said = |pipe: &mut Pipe| {
        pipe.fill().ok()?;
        pipe.come().ok()?
    };
    // It opens a session as its channel 7, for which the server has the number 40.
    let mut open = vec![OPEN];
    open.string(b"session");
    open.number(7);
    others[0].say(&open);
    others[0].push().unwrap();
    master.hear(0, true).ok().unwrap();
    master.requests().ok().unwrap();
    master.line.push().unwrap();
    let got = said(&mut server).unwrap();
    let own = Fields(&got[12..]).number().unwrap();
    assert_eq!((&got[..12], got.len()), (&open[..12], 16));
    let mut opened = message(OPENED, own);
    opened.number(40);
    master.relayed(own, &opened).ok().unwrap();
    master.requests().ok().unwrap();
    let mut want = message(OPENED, 7);
    want.number(own);
    assert_eq!(said(&mut others[0]), Some(want));

    // The other process is gone after it tried to use that channel, and nothing went out.
    others[1].say(&message(EOF, own));
    others[1].push().unwrap();
    master.hear(1, true).ok().unwrap();
    master.requests().ok().unwrap();
    assert!(!master.shares.contains_key(&1) && master.line.waiting() == 0);
    // The first one can go on, and the server closes its channel when it ends.
    others[0].say(&message(DATA, own));
    others[0].push().unwrap();
    drop(others);
    master.hear(0, true).ok().unwrap();
    // A program that another test starts at this moment has the end of the pipe too until it runs.
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while master.is_shared() && std::time::Instant::now() < end {
        master.hear(0, true).ok().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    master.line.push().unwrap();
    assert_eq!(said(&mut server), Some(message(DATA, 40)));
    assert_eq!(server.come().ok().flatten(), Some(message(CLOSE, 40)));
    assert!(!master.is_shared() && master.relays.len() == 1);
    master.relayed(own, &message(CLOSE, own)).ok().unwrap();
    assert!(master.relays.is_empty());
}
#[test]
fn an_answer_and_a_limit_are_for_the_one_who_asked() {
    use crate::{
        options::{self, Request},
        place::Forward,
        share::{packed, request},
    };
    let plan = |more: &str| {
        let words = ["-q", "-F", "none", "-o", more, "web"].map(Into::into);
        let Ok(Request::Run(plan)) = options::read(words.into_iter()) else {
            panic!("no plan");
        };
        plan
    };
    let (own, limited) = (
        plan("GatewayPorts=yes"),
        plan("PermitRemoteOpen=web:1 web:2"),
    );
    let pipes = || {
        let (one, other) = UnixStream::pair().unwrap();
        [one, other].map(|end| Pipe::new(end).unwrap())
    };
    let ([line, _server], mut peer) = (pipes(), Peer::unknown());
    let (book, sure) = (Book::default(), true);
    let trusted = Trusted {
        sure,
        updates: false,
    };
    let mut master = Client::new(&own, book, trusted, &mut peer, Road::Shared(line));
    let join = |master: &mut Client| {
        let [pipe, other] = pipes();
        let (greeted, allowed) = (true, false);
        #[rustfmt::skip]
        let id = master.take(Share { pipe, greeted, allowed });
        (id, other)
    };
    let far = Forward::read(Way::Remote, b"9001").unwrap();
    let ask = |master: &mut Client, id, other: &mut Pipe, plan: &Plan| {
        let mut more = packed(&far);
        Terms::of(&plan.settings, &far).pack(&mut more);
        other.say(&request("forward", &more));
        other.push().unwrap();
        master.hear(id, true).ok().unwrap();
        master.requests().ok().unwrap();
    };
    // One asks for SOCKS on the server, and is gone before the answer. The next one hears nothing.
    let (first, mut other) = join(&mut master);
    ask(&mut master, first, &mut other, &limited);
    drop(other);
    master.hear(first, true).ok().unwrap();
    let (second, mut other) = join(&mut master);
    let answered = |master: &mut Client| {
        let done = master.far_answered(&far.from, true, Fields(&[]));
        done.ok().unwrap();
        master.requests().ok().unwrap();
    };
    answered(&mut master);
    assert!(!other.fill().unwrap());
    // Programs there can go where the first one said, whatever the master itself allows.
    let to = |port| Place::Port(Some(b"web".to_vec()), port);
    let goes =
        |at: usize, master: &Client| [2, 3].map(|port| master.far[at].terms.allows(&to(port)));
    assert_eq!(goes(0, &master), [true, false]);
    // For one with other limits, that is not the same.
    ask(&mut master, second, &mut other, &own);
    assert_eq!((goes(1, &master), master.far[1].up), ([true; 2], false));
    answered(&mut master);
    assert!(other.fill().unwrap());
    assert_eq!(other.come().unwrap(), Some(vec![GLOBAL_YES]));

    // A port is for everybody if both say so.
    let near = Forward::read(Way::Local, b"9001:web:1").unwrap();
    let [own, other] = [&own, &limited].map(|plan| Terms::of(&plan.settings, &near));
    assert!(own.clone().and(own.clone()).fits(&own));
    assert!(own.clone().and(other.clone()).fits(&other) && !own.fits(&other));
    // To say that programs there can go anywhere is the same as to say nothing.
    let [none, any] = ["GatewayPorts=yes", "PermitRemoteOpen=any"]
        .map(|more| Terms::of(&plan(more).settings, &far));
    assert!(none.fits(&any) && any.fits(&none) && any.allows(&to(3)));
}

#[test]
fn what_a_process_began_ends_for_it_alone() {
    use crate::{
        options::{self, Request},
        place::Forward,
        share::{packed, request},
    };
    let words = ["-q", "-F", "none", "web"].map(Into::into);
    let Ok(Request::Run(plan)) = options::read(words.into_iter()) else {
        panic!("no plan");
    };
    let pipes = || {
        let (one, other) = UnixStream::pair().unwrap();
        [one, other].map(|end| Pipe::new(end).unwrap())
    };
    let ([line, _server], mut peer) = (pipes(), Peer::unknown());
    let (sure, updates) = (true, false);
    let trusted = Trusted { sure, updates };
    let (book, road) = (Book::default(), Road::Shared(line));
    let mut master = Client::new(&plan, book, trusted, &mut peer, road);
    let mut others = Vec::new();
    for _ in 0..2 {
        let [pipe, other] = pipes();
        let (greeted, allowed) = (true, false);
        #[rustfmt::skip]
        let id = master.take(Share { pipe, greeted, allowed });
        others.push((id, other));
    }
    let folder = crate::tests::folder("back");
    let near = |name: &str| {
        let words = format!("{}:web:1", folder.join(name).display());
        Forward::read(Way::Local, words.as_bytes()).unwrap()
    };
    let far = |words: &str| Forward::read(Way::Remote, words.as_bytes()).unwrap();
    let heard = |master: &mut Client, other: &mut Pipe| {
        master.requests().ok().unwrap();
        other.fill().unwrap();
        other.come().unwrap()
    };
    let said = |master: &mut Client, (id, other): &mut (u32, Pipe), message: &[u8]| {
        other.say(message);
        other.push().unwrap();
        master.hear(*id, true).ok().unwrap();
        heard(master, other)
    };
    let ask = |one: &Forward| {
        let mut more = packed(one);
        Terms::of(&plan.settings, one).pack(&mut more);
        request("forward", &more)
    };
    // The first one begins two forwardings here, of which the second one wants one too.
    let yes = Some(vec![GLOBAL_YES]);
    for (at, name) in [(0, "a"), (0, "b"), (0, "a"), (1, "b")] {
        assert_eq!(said(&mut master, &mut others[at], &ask(&near(name))), yes);
    }
    // And two on the server, one of them at a port that the server chooses.
    for (words, port) in [("9001:web:1", &[][..]), ("0:web:1", &[0, 0, 35, 42])] {
        assert_eq!(said(&mut master, &mut others[0], &ask(&far(words))), None);
        let answer = [&[GLOBAL_YES], port].concat();
        master.message(&answer).ok().unwrap();
        assert_eq!(heard(&mut master, &mut others[0].1), Some(answer));
    }
    // The second one has nothing of its own to take back.
    let back = request("back", &[]);
    assert_eq!(said(&mut master, &mut others[1], &back), yes);
    assert_eq!((master.ears.len(), master.far.len()), (2, 2));
    // The first one hears of it when the server has ended both.
    assert_eq!(said(&mut master, &mut others[0], &back), None);
    let left: Vec<_> = master.ears.values().map(|ear| ear.from.clone()).collect();
    assert!(left == [near("b").from] && master.far.is_empty());
    for want in [None, yes] {
        master.message(&[GLOBAL_YES]).ok().unwrap();
        assert_eq!(heard(&mut master, &mut others[0].1), want);
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// The start of a message about a channel.
fn message(number: u8, channel: u32) -> Vec<u8> {
    let mut message = vec![number];
    message.number(channel);
    message
}
