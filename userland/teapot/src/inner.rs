//! Requests that this server makes for itself beside the one of a client: the one of
//! auth_request, those of mirror, those that get answers for a cache, and those whose answers
//! are parts of the body.
use crate::{
    access::challenge,
    cache::Claim,
    caching::is_ours,
    conf::Level,
    conn::write_logs,
    proxy::Pass,
    relay::{Pulled, Relay},
    reply::{self, Output},
    request::Length,
    serve::{Body, Exchange, Link, Outcome, Pending, Reply},
    slice::Slice,
    ssi::Stub,
    upstream::Net,
};
use std::{collections::VecDeque, io, mem::swap, rc::Rc, time::Instant};

/// How far such a request is.
enum At {
    /// It was made then, and did not begin.
    Start(Instant),
    /// It waits for limit_req.
    Held(Instant),
    /// Another server has it.
    Fetch,
    /// Its answer goes by into a cache, and nobody else gets it.
    Body,
    /// More of that is here, and others have their turn first.
    Turn(Instant),
    /// Its answer is here, or the beginning of it, and goes into the body of the other request.
    Give(Output),
    /// The same for a slice, whose head only this server needs.
    Cut(Body),
    /// Nothing of its answer is for the client.
    Wrong,
    Over,
}
pub struct Inner {
    x: Box<Exchange>,
    at: At,
    /// Whether it is over only once a cache has all of its answer.
    has_body: bool,
    /// Whether it is the rest of a request that has its line in the log.
    is_quiet: bool,
    /// Where it goes on without its client, if it is one for a cache.
    net: Option<Rc<Net>>,
    left: Option<Left>,
    /// The text for one that fails, or that has none of its own.
    stub: Option<Stub>,
}
/// How much of an answer that nobody gets goes by at once.
const TURN: u64 = 1 << 20;

/// Counts a request that goes on without its client for the connection that it came from.
struct Left(Rc<Link>);
impl Left {
    fn new(link: &Rc<Link>) -> Self {
        link.left.set(link.left.get() + 1);
        Self(Rc::clone(link))
    }
}
impl Drop for Left {
    fn drop(&mut self) {
        self.0.left.set(self.0.left.get() - 1);
    }
}

/// What a request has beside it.
#[derive(Default)]
pub struct Beside {
    first: Option<First>,
    /// The one whose answer is the next part of the body.
    part: Option<Inner>,
    /// Those whose answers are in a page, in their order there.
    included: VecDeque<Box<Inner>>,
    /// Those that it does not wait for. Its connection does.
    others: Vec<Inner>,
}
impl Beside {
    /// Have those for a cache go on without the client of a connection. The others end here.
    fn let_go(&mut self, link: &Rc<Link>) {
        self.leave_parts();
        for mut inner in std::mem::take(&mut self.others) {
            if let Some(net) = inner.net.clone() {
                inner.left = Some(Left::new(link));
                net.alone.borrow_mut().push(inner);
            }
        }
    }
    /// Give up a part. What of it goes to a cache still does.
    fn leave(&mut self, mut part: Inner) {
        part.end();
        if let Some(mut own) = part.x.beside.take() {
            own.leave_parts();
            self.others.extend(own.others);
        }
    }
    fn leave_parts(&mut self) {
        let part = self.part.take();
        let included = std::mem::take(&mut self.included)
            .into_iter()
            .map(|part| *part);
        for part in part.into_iter().chain(included) {
            self.leave(part);
        }
    }
}
/// What a request waits for before it goes on in its location.
enum First {
    /// The answer of auth_request, and the code of an access rule that it can lift.
    Leave(Inner, Option<u16>),
    /// Its body, which mirrors get as well.
    Body,
    /// Its body, which becomes a file.
    Upload,
}

impl Inner {
    /// The rest of a request whose answer goes to a cache, where the client needs no more of it, or
    /// is gone.
    pub fn rest(x: &Exchange, net: Rc<Net>, upstream: Box<Relay>, has_head: bool) -> Self {
        let mut own = x.again();
        (own.is_inner, own.is_alone) = (x.is_inner, true);
        (own.upstream, own.toward) = (Some(upstream), x.toward.clone());
        (own.proxy_host, own.proxy_port) = (x.proxy_host.clone(), x.proxy_port.clone());
        (own.kept, own.attempts) = (x.kept, x.attempts.clone());
        own.known.clone_from(&x.known);
        Self {
            x: own,
            at: if has_head { At::Body } else { At::Fetch },
            has_body: true,
            is_quiet: true,
            net: Some(net),
            left: None,
            stub: None,
        }
    }
    /// A request that gets a new answer for a cache, while the client gets the old one.
    pub fn update(x: &Exchange, net: &Rc<Net>, pass: &Rc<Pass>, claim: Claim) -> Option<Self> {
        let mut own = x.again();
        (own.update, own.is_update) = (Some(claim), true);
        if x.request.body != Length::Nothing && x.is_uploaded {
            own.have_upload(x.request.body, x.upload.copy().ok()?, x.uploaded);
        }
        let is_on = matches!(own.proxy(pass), Outcome::Upstream);
        is_on.then_some(Self {
            x: own,
            at: At::Fetch,
            has_body: true,
            is_quiet: false,
            net: Some(Rc::clone(net)),
            left: None,
            stub: None,
        })
    }
    /// Have events reach it with another token.
    pub fn give(&mut self, owner: u64) {
        if let Some(upstream) = &mut self.x.upstream {
            upstream.give(owner);
        }
    }
    /// Go on beside the request of a client.
    fn go(&mut self, x: &mut Exchange, net: &Rc<Net>, owner: u64) -> bool {
        // One for a cache has all that it needs, since it can outlive the other.
        let is_lent = self.net.is_none();
        if is_lent {
            self.lend(x);
        }
        let is_over = self.step(net, owner);
        if let At::Give(output) = &mut self.at {
            // What a page asks for need not wait for the client.
            output.read_ahead(&mut self.x);
        }
        self.x.go_parts(net, owner);
        if is_lent {
            self.lend(x);
        }
        // What is left of an answer may go to a cache too.
        if let Some(own) = &mut self.x.beside {
            let others = std::mem::take(&mut own.others);
            if !others.is_empty() {
                x.beside().others.extend(others);
            }
        }
        is_over
    }
    /// Go on without a client, and have what is left of an answer do so as well.
    pub fn go_alone(&mut self, net: &Rc<Net>, owner: u64) -> bool {
        let is_over = self.step(net, owner);
        if let Some(mut own) = self.x.beside.take() {
            own.let_go(&self.x.link);
        }
        is_over
    }
    /// Go on as far as it goes. True means that it is over.
    fn step(&mut self, net: &Rc<Net>, owner: u64) -> bool {
        let mut left = TURN;
        while !matches!(self.at, At::Over) {
            let result = match self.at {
                At::Start(_) if self.x.slice.is_some() => self.x.go_again(),
                At::Start(_) => self.x.answer(),
                At::Held(until) if until > Instant::now() => break,
                At::Held(_) => self.x.go_on(),
                At::Fetch => match self.x.fetch(net, owner) {
                    // Nobody gets a page in place of the answer.
                    Some(outcome) if self.is_quiet => {
                        if matches!(outcome, Outcome::Reply(_)) && self.x.is_storing() {
                            self.at = At::Body;
                            continue;
                        }
                        self.end();
                        break;
                    }
                    Some(outcome) => self.x.finish(outcome),
                    None => break,
                },
                At::Turn(_) => {
                    self.at = At::Body;
                    continue;
                }
                // Without a cache, the beginning of an answer is enough.
                At::Body if !self.x.is_storing() => {
                    self.end();
                    break;
                }
                At::Body => match self.x.pull() {
                    Pulled::Some => {
                        left = left.saturating_sub(self.x.pass_over());
                        if left > 0 {
                            continue;
                        }
                        self.at = At::Turn(Instant::now());
                        break;
                    }
                    Pulled::Dry => break,
                    Pulled::End | Pulled::Broken => {
                        self.end();
                        break;
                    }
                },
                At::Give(_) | At::Cut(_) | At::Wrong | At::Over => break,
            };
            self.take(result);
        }
        matches!(self.at, At::Over)
    }
    /// Give it what it shares with the request of the client, or take that back: what `set` gives a
    /// value, and what a request has only once.
    fn lend(&mut self, x: &mut Exchange) {
        swap(&mut self.x.own, &mut x.own);
        swap(&mut self.x.id, &mut x.id);
        swap(&mut self.x.ids, &mut x.ids);
        swap(&mut self.x.request_limit, &mut x.request_limit);
        swap(&mut self.x.connection_limit, &mut x.connection_limit);
        swap(&mut self.x.pages, &mut x.pages);
    }
    fn take(&mut self, result: Result<Reply, Pending>) {
        let x = &mut self.x;
        if let (Ok(reply), Some(slice), true) = (&result, x.slice.clone(), x.is_part) {
            let status = reply.status;
            return self.take_slice(*slice, status, result);
        }
        let result = result.and_then(|reply| reply::finish(x, reply, true));
        let fails = result.is_ok() && !(200..300).contains(&x.status);
        if let Some(stub) = self.stub.take_if(|_| fails) {
            x.end_upstream();
            self.at = At::Give(Output::of_stub(stub));
            return;
        }
        self.at = match result {
            Err(Pending::Time(time)) => At::Held(Instant::now() + time),
            Err(Pending::Upstream) => At::Fetch,
            Ok(output) if x.is_part => output.map_or(At::Wrong, At::Give),
            Ok(_) if self.has_body && x.is_storing() => At::Body,
            Ok(_) => return self.end(),
        };
    }
    /// Look whether an answer is the slice that was asked for.
    fn take_slice(&mut self, mut slice: Slice, status: u16, reply: Result<Reply, Pending>) {
        let checked = slice.check(&self.x, status);
        self.at = match (checked, reply) {
            (Ok(()), Ok(reply)) => At::Cut(reply.body),
            (Err(text), _) => {
                let text = format!("{text} while reading response header from upstream");
                self.x.log(Level::Error, &text);
                At::Wrong
            }
            _ => At::Wrong,
        };
    }
    /// Append at most so many bytes of what is here of its answer.
    fn read(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        match &mut self.at {
            At::Give(output) => {
                let pulled = output.give(&mut self.x, out, most);
                if !matches!(pulled, Ok(Pulled::Some | Pulled::End)) {
                    return pulled;
                }
                match self.stub.take() {
                    Some(stub) if matches!(pulled, Ok(Pulled::End)) => {
                        *output = Output::of_stub(stub);
                        output.give(&mut self.x, out, most)
                    }
                    _ => pulled,
                }
            }
            At::Cut(body) => body.read(&mut self.x, out, most),
            At::Wrong => Ok(Pulled::Broken),
            At::Over => Ok(Pulled::End),
            _ => Ok(Pulled::Dry),
        }
    }
    fn end(&mut self) {
        self.at = At::Over;
        self.x.is_complete = true;
        self.x.end_upstream();
        if self.x.settings().log_subrequest && !self.is_quiet {
            write_logs(&mut self.x);
        }
    }
    pub fn wake(&self) -> Option<Instant> {
        match self.at {
            At::Held(until) | At::Turn(until) => Some(until),
            // It begins once its turn comes, with no news of anyone.
            At::Start(since) if self.x.is_part => Some(since),
            _ => self.x.wake(),
        }
    }
}

impl Exchange {
    /// A request for a path of this server, with the head of this one and without its body.
    fn inner(&self, path: &[u8]) -> Box<Self> {
        let clock = Rc::clone(&self.clock);
        let (config, link) = (Rc::clone(&self.config), Rc::clone(&self.link));
        let mut x = Self::new(config, clock, link, Rc::clone(&self.request), self.server);
        (x.number, x.real, x.started) = (self.number, self.real, self.started);
        (x.path, x.args) = (path.into(), None);
        x.holds.clone_from(&self.holds);
        x.asked_method = match self.is_inner {
            true => self.asked_method.clone(),
            false => self.method.clone(),
        };
        x.drop_body();
        x.begin_inner();
        Box::new(x)
    }
    /// The same request once more, without its body, and with all that its variables have.
    fn again(&self) -> Box<Self> {
        let mut x = self.inner(&self.path);
        (x.node, x.method, x.args) = (self.node, self.method.clone(), self.args.clone());
        (x.own, x.groups, x.id) = (self.own.clone(), self.groups.clone(), self.id);
        (x.slice, x.ids) = (self.slice.clone(), self.ids.clone());
        (x.is_rewritten, x.rate) = (self.is_rewritten, self.rate);
        x.request_limit = self.request_limit;
        x.connection_limit = self.connection_limit;
        x
    }
    fn beside(&mut self) -> &mut Beside {
        self.beside.get_or_insert_default()
    }
    pub fn has_beside(&self) -> bool {
        let is_busy = |beside: &Beside| beside.first.is_some() || !beside.others.is_empty();
        self.beside.as_deref().is_some_and(is_busy)
    }
    /// Have a request for a cache go on beside this one.
    pub fn add_beside(&mut self, inner: Inner) {
        self.beside().others.push(inner);
    }
    /// The client is gone, and what is on its way to a cache goes on without it.
    pub fn let_go(&mut self) {
        if let Some(beside) = self.beside.as_mut().filter(|_| !self.is_inner) {
            beside.let_go(&self.link);
        }
    }
    /// Go on without a body that is too large, or that found no room. Nothing waits for it.
    pub fn lose_body(&mut self, code: u16) -> Outcome {
        self.end_upstream();
        if let Some(beside) = &mut self.beside {
            beside.first = None;
        }
        self.drop_body();
        Outcome::Status(code)
    }
    /// Whether auth_request has not said yet that the request may go on.
    pub fn is_asking(&self) -> bool {
        self.question().is_some()
    }
    /// The request of auth_request, while it is not over.
    pub fn question(&self) -> Option<&Self> {
        match self.beside.as_deref()?.first.as_ref()? {
            First::Leave(inner, _) => Some(&inner.x),
            First::Body | First::Upload => None,
        }
    }
    /// Whether its body has to be here first.
    pub fn is_gathering(&self) -> bool {
        let first = self.beside.as_deref().and_then(|own| own.first.as_ref());
        matches!(first, Some(First::Body | First::Upload))
    }
    /// Go on once the body is here, for a method that writes it to a file.
    pub fn await_upload(&mut self) -> Outcome {
        self.beside().first = Some(First::Upload);
        let names = self.config.memory.names.clone();
        self.upload.keep_name(names);
        match self.make_room() {
            Ok(()) => Outcome::Upstream,
            Err(code) => self.lose_body(code),
        }
    }
    /// When one of those beside it has to go on.
    pub fn wake_beside(&self) -> Option<Instant> {
        let beside = self.beside.as_deref()?;
        let first = match &beside.first {
            Some(First::Leave(inner, _)) => inner.wake(),
            _ => None,
        };
        let part = beside.part.as_ref().and_then(Inner::wake);
        let included = beside.included.iter().map(|part| &**part);
        let all = beside.others.iter().chain(included);
        all.filter_map(Inner::wake).chain(first).chain(part).min()
    }
    pub fn has_part(&self) -> bool {
        let has_part = |own: &Beside| own.part.is_some() || !own.included.is_empty();
        self.beside.as_deref().is_some_and(has_part)
    }
    /// Begin a request for a path of this server, whose answer is the next part of the body.
    pub fn begin_part(&mut self, path: &[u8]) {
        let x = self.inner_part(path);
        self.have_part(x);
    }
    fn inner_part(&self, path: &[u8]) -> Box<Self> {
        let mut x = self.inner(path);
        (x.method, x.is_part) = (b"GET".to_vec(), true);
        // What the client says of its copy, of a range, and of codings is about the whole answer.
        let is_of_whole = |name: &[u8]| is_ours(name) || name == b"accept-encoding";
        Rc::make_mut(&mut x.request).drop_fields(is_of_whole);
        x
    }
    /// Begin a request whose answer has a place in a page, or the stub where that fails.
    pub fn include(&mut self, path: &[u8], args: Option<Vec<u8>>, stub: Option<Stub>) {
        let mut x = self.inner_part(path);
        (x.args, x.depth) = (args, self.depth + 1);
        self.beside().included.push_back(Box::new(Inner {
            x,
            at: At::Start(Instant::now()),
            has_body: true,
            is_quiet: false,
            net: None,
            left: None,
            stub,
        }));
    }
    /// How many of these are not over.
    pub fn included(&self) -> usize {
        self.beside.as_deref().map_or(0, |own| own.included.len())
    }
    /// Whether some of these have not begun, which they do before the client waits for them.
    pub fn has_new(&self) -> bool {
        let is_new = |part: &Inner| matches!(part.at, At::Start(_));
        let own = self.beside.as_deref();
        own.is_some_and(|own| own.included.iter().any(|part| is_new(part)))
    }
    /// Append at most so many bytes of the answer of the first of them, whose code is here too. It
    /// is over after its end, and after a fault.
    pub fn read_included(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<(Pulled, u16)> {
        let part = self
            .beside
            .as_mut()
            .and_then(|own| own.included.pop_front());
        let Some(mut part) = part else {
            return Ok((Pulled::End, 0));
        };
        part.lend(self);
        let result = part.read(out, most);
        part.lend(self);
        let status = part.x.status;
        let pulled = result.unwrap_or_else(|error| {
            self.log_broken(&error);
            Pulled::Broken
        });
        match pulled {
            Pulled::End | Pulled::Broken => self.beside().leave(*part),
            Pulled::Some | Pulled::Dry => self.beside().included.push_front(part),
        }
        Ok((pulled, status))
    }
    /// Begin the request for another slice of the same answer.
    pub fn begin_slice(&mut self, slice: Slice) {
        let mut x = self.again();
        x.slice = Some(Box::new(slice));
        x.status = self.status;
        if self.request.body != Length::Nothing && self.is_uploaded {
            match self.upload.copy() {
                Ok(upload) => x.have_upload(self.request.body, upload, self.uploaded),
                Err(error) => {
                    let text = format!("dup() failed ({})", crate::log::cause(&error));
                    self.log(Level::Alert, &text);
                }
            }
        }
        self.have_part(x);
    }
    fn have_part(&mut self, mut x: Box<Self>) {
        x.is_part = true;
        self.beside().part = Some(Inner {
            x,
            at: At::Start(Instant::now()),
            has_body: true,
            is_quiet: false,
            net: None,
            left: None,
            stub: None,
        });
    }
    /// Append at most so many bytes of what is here of the part that is under way, which is over
    /// after its end, and after a fault.
    pub fn read_part(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        let part = self.beside.as_mut().and_then(|own| own.part.take());
        let Some(mut part) = part else {
            return Ok(Pulled::End);
        };
        part.lend(self);
        let result = part.read(out, most);
        part.lend(self);
        self.beside().part = Some(part);
        if matches!(result, Ok(Pulled::End | Pulled::Broken) | Err(_)) {
            self.end_part();
        }
        result
    }
    pub fn end_part(&mut self) {
        if let Some(beside) = &mut self.beside {
            if let Some(part) = beside.part.take() {
                beside.leave(part);
            }
        }
    }
    /// Take what a server has of it while the client has no room.
    pub fn absorb_part(&mut self) {
        if let Some(part) = self.beside.as_mut().and_then(|own| own.part.as_mut()) {
            part.x.absorb();
        }
        self.absorb_included(0);
    }
    /// The same for those in a page, without so many of the first ones.
    pub fn absorb_included(&mut self, skipped: usize) {
        let own = self.beside.as_mut().map(|own| &mut own.included);
        for part in own.into_iter().flatten().skip(skipped) {
            if matches!(part.at, At::Give(_)) {
                part.x.absorb();
            }
        }
    }
    /// What the server of auth_request was asked for when the client went away.
    pub fn doing_beside(&self) -> &'static str {
        self.question().map_or("", Self::doing)
    }

    /// Ask auth_request, which can lift the code that access rules or a password have.
    pub fn ask_leave(&mut self, path: &[u8], denied: Option<u16>) -> Outcome {
        let mut x = self.inner(path);
        x.method = b"GET".to_vec();
        let inner = Inner {
            x,
            at: At::Start(Instant::now()),
            has_body: false,
            is_quiet: false,
            net: None,
            left: None,
            stub: None,
        };
        self.beside().first = Some(First::Leave(inner, denied));
        Outcome::Upstream
    }
    /// Begin the mirrors of the location. False means that they need the body first. The error is
    /// a code.
    pub fn mirror(&mut self) -> Result<bool, u16> {
        let settings = self.settings();
        let has_body = settings.mirror_request_body && self.request.body != Length::Nothing;
        if has_body && !self.is_uploaded {
            self.beside().first = Some(First::Body);
            // What came while auth_request had its say can be more than has room.
            return self.make_room().map(|()| false);
        }
        for path in settings.mirror.iter() {
            let mut x = self.inner(path);
            (x.method, x.args) = (self.method.clone(), self.args.clone());
            if has_body {
                let upload = match self.upload.copy() {
                    Ok(upload) => upload,
                    Err(error) => {
                        let text = format!("dup() failed ({})", crate::log::cause(&error));
                        self.log(Level::Alert, &text);
                        continue;
                    }
                };
                x.have_upload(self.request.body, upload, self.uploaded);
            }
            self.beside().others.push(Inner {
                x,
                at: At::Start(Instant::now()),
                has_body: true,
                is_quiet: false,
                net: None,
                left: None,
                stub: None,
            });
        }
        Ok(true)
    }
    /// Go on with what the request waits for. Nothing means that it waits for none of this.
    pub fn go_first(&mut self, net: &Rc<Net>, owner: u64) -> Option<Option<Outcome>> {
        match self.beside.as_mut()?.first.take()? {
            First::Leave(mut inner, denied) => {
                if !inner.go(self, net, owner) {
                    self.beside().first = Some(First::Leave(inner, denied));
                    return Some(None);
                }
                Some(Some(match self.leave(inner, denied) {
                    Ok(()) => self.behind_access(),
                    Err(code) => self.close(code),
                }))
            }
            First::Body if self.is_uploaded => {
                Some(Some(match self.file_body().and_then(|()| self.mirror()) {
                    Ok(_) => self.behind_mirrors(),
                    Err(code) => self.lose_body(code),
                }))
            }
            First::Upload if self.is_uploaded => Some(Some(match self.file_body() {
                Ok(()) => self.behind_mirrors(),
                Err(code) => self.lose_body(code),
            })),
            first => {
                self.beside().first = Some(first);
                Some(None)
            }
        }
    }
    /// What the answer of auth_request means.
    fn leave(&mut self, mut inner: Inner, denied: Option<u16>) -> Result<(), u16> {
        let settings = self.settings();
        for (to, value) in settings.auth_request_set.iter() {
            inner.lend(self);
            let value = inner.x.expand(value);
            inner.lend(self);
            self.set(to, value);
        }
        let code = match inner.x.status {
            200..=299 => {
                self.realm = None;
                return Ok(());
            }
            code @ (401 | 403) => code,
            code => {
                // The client can still try a password.
                if let Some(realm) = self.realm.take() {
                    self.carried.push(challenge(&realm));
                }
                let text =
                    format!("auth request unexpected status: {code} while sending to client");
                self.log(Level::Error, &text);
                return Err(500);
            }
        };
        if code == 401 {
            let is_asked =
                |(name, _): &&(Vec<u8>, _)| name.eq_ignore_ascii_case(b"www-authenticate");
            let fields = inner.x.upstream_fields.iter().filter(is_asked).cloned();
            self.carried.extend(fields);
        }
        Err(match (code, denied) {
            (401, _) | (_, Some(401)) => 401,
            (_, None) => code,
            _ => {
                self.log(Level::Error, "access forbidden by rule");
                403
            }
        })
    }
    /// Go on with those that have parts of the body.
    fn go_parts(&mut self, net: &Rc<Net>, owner: u64) {
        if let Some(mut part) = self.beside.as_mut().and_then(|own| own.part.take()) {
            part.go(self, net, owner);
            self.beside().part = Some(part);
        }
        if self.included() != 0 {
            let mut parts = std::mem::take(&mut self.beside().included);
            for part in &mut parts {
                part.go(self, net, owner);
            }
            self.beside().included = parts;
        }
    }
    /// Go on with the requests that this one does not wait for, and with those that have parts of
    /// the body.
    pub fn go_beside(&mut self, net: &Rc<Net>, owner: u64) {
        self.go_parts(net, owner);
        let mut others = Vec::new();
        // One of them can leave another here, which has to begin as well.
        while let Some(beside) = self.beside.as_mut().filter(|own| !own.others.is_empty()) {
            let mut new = std::mem::take(&mut beside.others);
            new.retain_mut(|inner| !inner.go(self, net, owner));
            others.append(&mut new);
        }
        if !others.is_empty() {
            self.beside().others = others;
        }
    }
}
