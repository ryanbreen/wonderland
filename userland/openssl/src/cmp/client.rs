//! A transaction from the side of the client (RFC 9810 sections 5.2 and 5.3, and RFC 9483).
use super::{
    guard::{digest_of, digits, holder, named, random, shown, verdict, way_up, Party},
    message::{self as cmp, directory, info, Infos, Kind, Message, Response, Status},
    mock::Mock,
    paths,
    plan::{Plan, Task, Wish},
    web::Web,
    Saver, Talk, WARNING,
};
use crate::{
    args::{Args, Format},
    cms::{
        sealed::{self, Envelope, Recipient},
        signed::{self, Signed},
    },
    config::Config,
    fail, files, keys,
    trust::Trust,
    Result,
};
use bu_cipher::{
    der::{value, Der},
    private::Private,
};
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{Listing, View};
use std::{
    thread,
    time::{Duration, Instant},
};

/// What ends a transaction: a line about it, or several.
type Step<T> = std::result::Result<T, String>;
fn stuck<T>(text: impl Into<String>) -> Step<T> {
    Err(text.into())
}
/// An answer can have certificates and lists, and not the memory of the machine.
pub const LARGEST: usize = 1 << 24;
/// A server that wants to be asked again later than this will not be.
const LONGEST: u64 = 1 << 31;
/// The least time between two questions whether there is more. A server that never lets a client
/// wait would keep both busy.
const PAUSE: Duration = Duration::from_secs(1);

/// The number of a request, which is the only one of its message.
const FIRST: &[u8] = &[0];
/// The one of a request that has no number (RFC 9810 section 5.3.22).
const NONE: &[u8] = &[255];

/// How messages go to the server and back.
enum Road {
    Web(Web),
    Mock(Box<Mock>),
    Nowhere,
}
/// The files that take the place of messages, or that get them. Each is used once.
#[derive(Default)]
struct Files {
    requests: Vec<String>,
    answers: Vec<String>,
    to: Vec<String>,
    from: Vec<String>,
}
struct Transaction<'a> {
    own: &'a Args,
    plan: &'a Plan,
    road: &'a mut Road,
    files: Files,
    id: Vec<u8>,
    /// The nonce of the last answer.
    nonce: Option<Vec<u8>>,
    end: Option<Instant>,
    each: Option<Duration>,
    /// When the next question may go out whether there is more.
    next: Option<Instant>,
    /// The certificates of authorities that came along, and all of the last answer.
    authorities: Vec<Vec<u8>>,
    extra: Vec<Vec<u8>>,
}
/// What came of it, for the files.
#[derive(Default)]
struct Outcome {
    certificate: Option<Vec<u8>>,
    key: Option<Private>,
    infos: Infos,
    status: Option<Status>,
}

/// So many seconds from the number of an option, of which none and less are no limit.
fn seconds(own: &Args, option: &str) -> Option<Duration> {
    let number = own.number(option)?;
    let number = u64::try_from(number).ok().filter(|own| *own > 0)?;
    Some(Duration::from_secs(number.min(1 << 40)))
}
/// Whether the end comes first.
fn sooner(one: Option<Instant>, other: Option<Instant>) -> Option<Instant> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

pub fn run(own: &Args, config: &Config, talk: Talk, mock: Option<Mock>) -> Result<()> {
    let plan = Plan::read(own, config, talk)?;
    if own.has("reqin") && own.has("rspin") {
        talk.warn("-reqin is ignored since -rspin is present");
    }
    if own.has("reqin_new_tid") && !own.has("reqin") {
        talk.warn("-reqin_new_tid is ignored since -reqin is not present");
    }
    let mut road = match mock {
        Some(mock) => Road::Mock(Box::new(mock)),
        None if own.has("server") && !own.has("reqout_only") => {
            Road::Web(Web::read(own, talk, &plan.between).map_err(super::unset)?)
        }
        None => Road::Nowhere,
    };
    if !matches!(road, Road::Web(_)) {
        let options = ["tls_cert", "tls_key", "tls_keypass", "tls_extra"];
        let options = options.iter().chain(&["tls_trusted", "tls_host"]);
        if own.has("tls_used") {
            talk.warn(
                "ignoring -tls_used option since -server is not given or -use_mock_srv is given",
            );
        } else if options.into_iter().any(|option| own.has(option)) {
            talk.warn("ignoring TLS options(s) since -tls_used is not given");
        }
    }
    let few = match own.has("rspin") {
        true => " only if -rspin argument gives too few filenames",
        false => "",
    };
    match &road {
        _ if own.has("reqout_only") => {}
        Road::Web(web) => talk.info(&format!("will contact {}{few}", web.shown())),
        Road::Mock(_) => talk.info(&format!("will contact mock server{few}")),
        Road::Nowhere => talk.info(&format!("will contact no server{few}")),
    }
    for _ in 0..own.number("repeat").unwrap_or(1) {
        once(own, &plan, &mut road)?;
    }
    Ok(())
}
/// One transaction, and the files that come of it.
fn once(own: &Args, plan: &Plan, road: &mut Road) -> Result<()> {
    let total = seconds(own, "total_timeout");
    let mut files = Files {
        requests: paths(own, "reqin"),
        answers: paths(own, "rspin"),
        to: paths(own, "reqout"),
        from: paths(own, "rspout"),
    };
    if !files.answers.is_empty() {
        files.requests.clear();
    }
    let mut all = Transaction {
        own,
        plan,
        road,
        files,
        id: random()?,
        nonce: None,
        end: total.and_then(|own| Instant::now().checked_add(own)),
        each: seconds(own, "msg_timeout"),
        next: None,
        authorities: Vec::new(),
        extra: Vec::new(),
    };
    let talk = plan.party.talk;
    if own.has("reqout_only") {
        return all.first_alone();
    }
    talk.debug(&format!(
        "Starting new transaction with ID={}",
        digits(&all.id)
    ));
    *plan.party.sure.borrow_mut() = None;
    let mut outcome = Outcome::default();
    let done = all.run(&mut outcome);
    if let Road::Web(web) = &mut all.road {
        web.leave();
    }
    let (authorities, extra) = (all.authorities, all.extra);
    let saver = Saver { own, talk };
    // Who the server was is worth to know even if it refuses.
    let sure = plan.party.sure.borrow().clone();
    if done.is_ok() || sure.is_some() {
        saver.or_none("srvcertout", sure.as_ref(), "validated server")?;
    }
    if let Some(own) = &outcome.status {
        // A refusal says all of that already.
        if own.code != cmp::ACCEPTED && own.code != cmp::REJECTION && WARNING <= talk.level {
            let own = match own.is_known() {
                true => own.show(),
                false => "<unknown PKIStatus>".into(),
            };
            bu_sys::eprintln!("CMP warning: received {own}");
        }
    }
    if let Err(why) = done {
        for line in why.lines() {
            talk.error(line);
        }
        return match plan.kind {
            Kind::GENM => fail("CMP error: Did not receive response on genm or genp is not valid"),
            _ => fail(""),
        };
    }
    saver.certificates("extracertsout", &extra, "extra")?;
    if let Task::Ask(asked) = &plan.task {
        return Information { own, plan, saver }.save(asked, &outcome.infos);
    }
    let Some(new) = outcome.certificate else {
        return Ok(());
    };
    let mut others = extra;
    others.extend(authorities.iter().cloned());
    others.extend(plan.between.iter().cloned());
    others.extend(plan.party.known.borrow().iter().cloned());
    let mut chain = way_up(&new, &others);
    let is_root = |own: &Vec<u8>| View::read(own).is_some_and(|own| own.own_issuer());
    chain.remove(0);
    chain.retain(|own| !is_root(own));
    let both = own.value("chainout").is_some() && own.value("chainout") == own.value("certout");
    if both {
        chain.insert(0, new);
        saver.certificates("certout", &chain, "newly enrolled cert and chain")?;
    } else {
        if own.has("chainout") {
            saver.certificates("chainout", &chain, "chain")?;
        }
        saver.certificates("certout", &[new], "newly enrolled")?;
    }
    if own.has("cacertsout") {
        saver.certificates("cacertsout", &authorities, "CA")?;
    }
    if let (Some(key), Some(path)) = (&outcome.key, own.value("newkeyout")) {
        let shown = path.to_string_lossy();
        talk.info(&format!("saving centrally generated key to file '{shown}'"));
        let password = match own.has("newkeypass") {
            true => super::password(own, "newkeypass", "centrally generated key")?,
            false => None,
        };
        let mut save = keys::Save {
            cipher: match password {
                Some(_) => keys::cipher(&["aes-256-cbc".into()])?,
                None => None,
            },
            password,
            ..keys::Save::default()
        };
        let mut out = files::Out::open("cmp", Some(path))?;
        out.secret(&save.bytes(key)?.0);
        out.close()?;
    }
    Ok(())
}

impl Transaction<'_> {
    fn talk(&self) -> Talk {
        self.plan.party.talk
    }
    /// What is asked, as the body of the first message.
    fn question(&self) -> Result<Vec<u8>> {
        let plan = self.plan;
        match &plan.task {
            Task::Enroll(wish) | Task::Request(wish) => wish.body(&plan.party, plan.kind),
            Task::Revoke(own) => Ok(own.clone()),
            Task::Ask(own) => Ok(cmp::infos(own)),
        }
    }
    fn first_alone(&mut self) -> Result<()> {
        let body = self.question()?;
        let message = self.message(self.plan.kind, body)?;
        let mut out = files::Out::open("cmp", self.own.value("reqout_only"))?;
        out.add(message.der());
        out.close()
    }
    fn message(&self, kind: Kind, body: Vec<u8>) -> Result<Message> {
        let plan = self.plan;
        let mut infos = plan.infos.clone();
        let enrolls = matches!(plan.task, Task::Enroll(_) | Task::Request(_));
        if enrolls && kind == plan.kind && self.own.has("implicit_confirm") {
            infos.push((info(cmp::IMPLICIT), vec![5, 0]));
        }
        let mut head = plan.party.head(&plan.from, &plan.to, infos)?;
        head.transaction = Some(self.id.clone());
        head.answers = self.nonce.clone();
        if kind == Kind::CONFIRM && names_digest(&body) {
            // The newer field needs the newer version (RFC 9810 section 7).
            head.version = 3;
        }
        plan.party.make(head, kind, body, plan.way)
    }
    fn run(&mut self, outcome: &mut Outcome) -> Step<()> {
        let plan = self.plan;
        let body = self.question().map_err(|own| {
            let line = if own.text.is_empty() { "" } else { "\n" };
            format!("{}{line}error creating certreq", own.text)
        })?;
        let answer = self.exchange(plan.kind, body, FIRST)?;
        match &plan.task {
            Task::Enroll(wish) | Task::Request(wish) => self.enrolled(&answer, wish, outcome),
            Task::Revoke(asked) => self.revoked(&answer, asked, outcome),
            Task::Ask(_) => {
                self.extra.clone_from(&answer.extra);
                match cmp::read_infos(&answer.body) {
                    Some(own) => {
                        outcome.infos = own;
                        Ok(())
                    }
                    None => stuck("invalid genp"),
                }
            }
        }
    }

    /// Send a message, and look at what comes back.
    fn ask(&mut self, kind: Kind, body: Vec<u8>) -> Step<Message> {
        let talk = self.talk();
        let failed = |own: crate::Fault| format!("{}\nerror protecting message", own.text);
        let mut message = self.message(kind, body).map_err(failed)?;
        talk.info(&format!("sending {}", kind.name()));
        let expected = match kind {
            Kind::POLL => Kind::POLLED,
            own => own.answer(),
        };
        let lost = |why: String| {
            let (sent, wanted) = (kind.name(), expected.name());
            let line = if why.is_empty() { "" } else { "\n" };
            let end = format!("transfer error:request sent: {sent}, expected response: {wanted}");
            format!("{why}{line}{end}")
        };
        if !self.files.to.is_empty() {
            written(&self.files.to.remove(0), &message.der()).map_err(|own| lost(own.text))?;
        }
        let offline = !self.files.answers.is_empty();
        let answer = if offline {
            let path = self.files.answers.remove(0);
            talk.info(&format!("actually using {path}"));
            from_file(&path).map_err(lost)?
        } else {
            if !self.files.requests.is_empty() {
                let path = self.files.requests.remove(0);
                talk.info(&format!("actually sending {path}"));
                let own = from_file(&path).map_err(lost)?;
                message = self.renewed(own).map_err(failed)?;
            }
            let end = self.each.and_then(|own| Instant::now().checked_add(own));
            let end = sooner(end, self.end);
            let raw = match &mut *self.road {
                Road::Web(web) => web.carry(&message.der(), end).map_err(lost)?,
                Road::Mock(mock) => mock.answer(&message),
                Road::Nowhere => {
                    bu_sys::eprintln!(
                        "CMP error: missing -server or -use_mock_srv option, or too few -rspin \
                         filename arguments"
                    );
                    return Err(lost(String::new()));
                }
            };
            Message::read(&raw).ok_or_else(|| lost("the answer is damaged".into()))?
        };
        if !self.files.from.is_empty() {
            written(&self.files.from.remove(0), &answer.der()).map_err(|own| lost(own.text))?;
        }
        let waits = match failure(&answer) {
            Some((own, ..)) if own.code == cmp::WAITING => " (waiting)",
            _ => "",
        };
        talk.info(&format!("received {}{waits}", answer.kind.name()));
        self.check(&message, &answer, offline)?;
        self.nonce.clone_from(&answer.head.nonce);
        if answer.kind != Kind::POLLED && answer.kind != Kind::CONFIRMED {
            self.extra.clone_from(&answer.extra);
        }
        if answer.kind == Kind::ERROR && waits.is_empty() {
            return stuck(refusal(&answer));
        }
        let asks = kind == Kind::POLL || answer.kind == Kind::ERROR;
        if !asks && answer.kind != expected {
            let (own, wanted) = (answer.kind.name(), expected.name());
            return stuck(format!(
                "unexpected pkibody:message type is {own}, and not {wanted}"
            ));
        }
        Ok(answer)
    }
    /// A request from a file, which belongs into this transaction from now on.
    fn renewed(&mut self, mut own: Message) -> Result<Message> {
        let mut changed = false;
        match &own.head.transaction {
            Some(id) if !self.own.has("reqin_new_tid") => self.id.clone_from(id),
            _ => {
                own.head.transaction = Some(self.id.clone());
                changed = true;
            }
        }
        if !own.kind.begins() && own.head.answers != self.nonce {
            own.head.answers.clone_from(&self.nonce);
            changed = true;
        }
        if changed {
            self.plan.party.protect(&mut own, self.plan.way)?;
        }
        Ok(own)
    }
    /// Whether an answer is one to this request, and comes from the server.
    fn check(&self, asked: &Message, answer: &Message, offline: bool) -> Step<()> {
        let (party, talk) = (&self.plan.party, self.talk());
        let head = &answer.head;
        let Some(from) = directory(&head.from) else {
            return stuck("sender generalname type not supported");
        };
        if let Some(wanted) = party.expected.as_ref().filter(|own| *own != from) {
            let own = shown(from);
            talk.info(&format!(" actual name in sender DN field = {own}"));
            talk.info(&format!(
                " does not match expected sender = {}",
                shown(wanted)
            ));
            return stuck(format!("unexpected sender:{own}"));
        }
        let lenient = self.own.has("unprotected_errors");
        let negative = lenient.then(|| negative(answer)).flatten();
        match negative {
            Some(what) if answer.protection.is_none() => {
                talk.warn(&format!("ignoring missing protection of {what}"));
            }
            what => {
                let found = party.check(answer);
                match (found, what) {
                    (Err(_), Some(what)) => {
                        talk.warn(&format!("ignoring invalid protection of {what}"));
                    }
                    // Its lines were said already.
                    (Err(_), None) => return stuck(""),
                    _ => {}
                }
            }
        }
        if !(2..=3).contains(&head.version) {
            return stuck("unexpected pvno");
        }
        // One of an earlier transaction has the identifier and the nonce of that.
        if !offline {
            if head.transaction != asked.head.transaction {
                return stuck("transactionid unmatched");
            }
            // Without a protection it was not worth to change the nonce, and some leave it out then.
            if head.answers != asked.head.nonce {
                return stuck("recipnonce unmatched");
            }
        }
        Ok(())
    }
    /// Send a request, and wait as often as the server asks for that.
    fn exchange(&mut self, kind: Kind, body: Vec<u8>, id: &[u8]) -> Step<Message> {
        let talk = self.talk();
        let mut answer = self.ask(kind, body)?;
        let mut asks = false;
        while let Some(id) = awaited(&answer, id) {
            if !asks {
                talk.info("received 'waiting' PKIStatus, starting to poll for response");
                asks = true;
            }
            let failed = |own: String| {
                let line = if own.is_empty() { "" } else { "\n" };
                format!("{own}{line}polling failed")
            };
            answer = self.poll(&id).map_err(failed)?;
        }
        if asks {
            talk.info("received final response after polling");
            let good = answer.kind == kind.answer();
            if !good {
                let own = answer.kind.name();
                return stuck(format!("unexpected pkibody:message type is {own}"));
            }
        }
        Ok(answer)
    }
    /// Ask whether there is more by now, until there is.
    fn poll(&mut self, id: &[u8]) -> Step<Message> {
        loop {
            if let Some(next) = self.next {
                if self.end.is_some_and(|end| next >= end) {
                    return stuck("total timeout");
                }
                thread::sleep(next.saturating_duration_since(Instant::now()));
            }
            // This holds for an answer of any kind, which can ask to wait too.
            self.next = Instant::now().checked_add(PAUSE);
            let answer = self.ask(Kind::POLL, cmp::poll(id, None))?;
            if answer.kind != Kind::POLLED {
                return Ok(answer);
            }
            let Some((theirs, Some(after))) = cmp::read_poll(&answer.body) else {
                return stuck("bad checkafter in pollrep");
            };
            if theirs != id {
                return stuck("bad request id");
            }
            if after > LONGEST {
                return stuck("checkafter out of range");
            }
            self.talk().info(&format!(
                "received polling response; checkAfter = {after} seconds"
            ));
            let wait = Duration::from_secs(after).max(PAUSE);
            self.next = Instant::now().checked_add(wait);
        }
    }

    fn enrolled(&mut self, answer: &Message, wish: &Wish, outcome: &mut Outcome) -> Step<()> {
        let talk = self.talk();
        let own = self.own;
        let what = "cannot extract certificate from response";
        let Some((authorities, all)) = cmp::responses(&answer.body) else {
            return stuck("pkibody error:the answer is damaged");
        };
        let [one] = &all[..] else {
            return stuck(match all.is_empty() {
                true => "certresponse not found",
                false => "multiple responses not supported",
            });
        };
        let id = self.id_of_request();
        if one.id != id {
            return stuck("bad request id");
        }
        let status = &one.status;
        outcome.status = Some(status.clone());
        let show = status.show();
        match status.code {
            cmp::ACCEPTED => {}
            cmp::WITH_CHANGES => talk.warn("received \"grantedWithMods\" for certificate"),
            cmp::REJECTION => {
                talk.error("received \"rejection\" status rather than cert");
                return stuck(format!("request rejected by server:{show}; {what}"));
            }
            cmp::REVOCATION_SOON => {
                talk.warn("received \"revocationWarning\" - a revocation of the cert is imminent")
            }
            cmp::REVOKED => talk.warn(
                "received \"revocationNotification\" - a revocation of the cert has occurred",
            ),
            cmp::KEY_UPDATED => {
                return stuck(format!("encountered keyupdatewarning:{show}; {what}"));
            }
            own => {
                talk.error(&format!(
                    "received unsupported PKIStatus {own} for certificate"
                ));
                return stuck(format!("error parsing pkistatus:{show}; {what}"));
            }
        }
        let new = one
            .certificate
            .as_deref()
            .map(|raw| self.unpacked(raw, wish));
        let Some(new) = new.transpose()? else {
            return stuck(format!("certificate not found:; {what}"));
        };
        let mut info = wish.info.clone();
        if wish.central {
            let Some(raw) = &one.key else {
                return stuck("missing central gen key");
            };
            let failed = |own: String| format!("{own}\nfailed extracting central gen key");
            let key = self.made_there(raw, answer).map_err(failed)?;
            info = key.public();
            outcome.key = Some(key);
        } else if one.key.is_some() {
            return stuck("unexpected central gen key");
        }
        let mut others = answer.extra.clone();
        others.extend(authorities.iter().cloned());
        others.extend(self.plan.between.iter().cloned());
        let refused = self.refused(&new, &info, &others);
        let implicit = own.has("implicit_confirm") && answer.head.has(cmp::IMPLICIT);
        let extra = self.extra.clone();
        if implicit || own.has("disable_confirm") {
            if refused.is_some() {
                // There is no message that could say so.
                talk.warn("the server does not learn that the certificate is not accepted");
            }
        } else {
            self.confirm(&new, &id, refused)?;
        }
        self.extra = extra;
        if let Some(why) = refused {
            let name = holder(&new);
            return stuck(format!(
                "certificate not accepted:rejecting newly enrolled cert with subject: {name}; {why}"
            ));
        }
        (self.authorities, outcome.certificate) = (authorities, Some(new));
        Ok(())
    }
    fn id_of_request(&self) -> Vec<u8> {
        match self.plan.kind {
            Kind::P10CR => NONE,
            _ => FIRST,
        }
        .to_vec()
    }
    /// The certificate of an answer, which can be locked for the key that it is for.
    fn unpacked(&self, raw: &[u8], wish: &Wish) -> Step<Vec<u8>> {
        let mut own = Der(raw);
        if let Some(own) = own.read(0xa0) {
            return match View::read(own) {
                Some(_) => Ok(own.to_vec()),
                None => stuck("unknown cert type"),
            };
        }
        let sealed = Der(raw).read(0xa1).unwrap_or_default();
        let opened = opened(sealed, wish.key.as_ref(), None, None);
        let own = opened.filter(|own| View::read(&own.0).is_some());
        match own {
            Some(own) => Ok(own.0.clone()),
            None => stuck("the certificate that came is locked for another key"),
        }
    }
    /// Why the new certificate is not taken, if it is not.
    fn refused(&self, new: &[u8], info: &[u8], others: &[Vec<u8>]) -> Option<&'static str> {
        let talk = self.talk();
        let name = holder(new);
        let own = View::read(new)?;
        if keys::formed(own.info, false) != keys::formed(info, false) {
            talk.error(&format!(
                "rejecting newly enrolled cert with subject: {name}"
            ));
            talk.error("key values mismatch");
            return Some("public key in new certificate does not match our enrollment key");
        }
        talk.debug("trying to build chain for newly enrolled cert");
        if let Some(trust) = &self.plan.authorities {
            if let Err(why) = verdict(&trust.with(others), new) {
                talk.error("failed to validate newly enrolled cert");
                talk.error(&format!(
                    "rejecting newly enrolled cert with subject: {name}"
                ));
                talk.error(&format!("certificate verification failed:{why}"));
                return Some("CMP client did not accept it");
            }
        }
        talk.debug("success building chain for newly enrolled cert");
        None
    }
    /// Say that the certificate came, and whether it is taken (RFC 9810 section 5.3.18).
    fn confirm(&mut self, new: &[u8], id: &[u8], refused: Option<&str>) -> Step<()> {
        let Some((digest, says)) = digest_of(new) else {
            return stuck("error creating certconf");
        };
        let own = signed::identifier(digest, false).ok().filter(|_| says);
        let status = match refused {
            None => Status::new(cmp::ACCEPTED),
            Some(why) => Status::rejection(cmp::INCORRECT, why),
        };
        let body = cmp::confirmation(&digest.of(&[new]), id, &status, own);
        self.exchange(Kind::CONFIRM, body, NONE).map(|_| ())
    }
    /// The private key that the server made (RFC 9483 section 4.1.6): locked for this side, and
    /// signed by one who may make keys.
    fn made_there(&self, raw: &[u8], answer: &Message) -> Step<Private> {
        let party = &self.plan.party;
        let (certificate, key) = match &party.hand {
            Some((own, key)) => (Some(&own[..]), Some(key)),
            None => (None, None),
        };
        let inside = Der(raw).read(0xa0).unwrap_or_default();
        let opened = opened(inside, key, certificate, party.secret.as_ref());
        let Some(content) = opened else {
            return stuck("the key that came is locked for someone else");
        };
        let mut others: Vec<Vec<u8>> = answer.extra.clone();
        others.extend(party.known.borrow().iter().cloned());
        signed_key(&content.0, &others, party)
    }

    fn revoked(&mut self, answer: &Message, asked: &[u8], outcome: &mut Outcome) -> Step<()> {
        let talk = self.talk();
        let Some((status, which)) = cmp::read_revoked(&answer.body) else {
            return stuck("pkistatusinfo not found");
        };
        outcome.status = Some(status.clone());
        let word = match status.code {
            cmp::ACCEPTED => "accepted",
            cmp::WITH_CHANGES => "grantedWithMods",
            cmp::REVOCATION_SOON => "revocationWarning",
            cmp::REVOKED => "revocationNotification",
            cmp::REJECTION => {
                return stuck(format!("request rejected by server:{}", status.show()))
            }
            _ if status.is_known() => {
                outcome.status = None;
                return stuck(format!("unexpected pkistatus:{}", status.show()));
            }
            _ => {
                return stuck(format!(
                    "unknown pkistatus\nerror parsing pkistatus:{}",
                    status.show()
                ))
            }
        };
        let line = format!("revocation accepted (PKIStatus={word})");
        match status.code {
            cmp::ACCEPTED | cmp::WITH_CHANGES => talk.info(&line),
            _ => talk.warn(&line),
        }
        // It has to be about the certificate that was meant.
        if let Some((issuer, serial)) = which {
            let mut own = Der::sequence(asked).and_then(|mut own| own.seq());
            let own = own.as_mut().and_then(|own| own.seq());
            let own = own.and_then(cmp::Template::read).unwrap_or_default();
            if own.serial.is_some_and(|own| own != serial) {
                return stuck("wrong serial in rp");
            }
            if own.issuer.is_some() && own.issuer != directory(&issuer) {
                return stuck("wrong certid in rp");
            }
        }
        Ok(())
    }
}
/// Whether CertStatus names its digest.
fn names_digest(raw: &[u8]) -> bool {
    let read = || {
        let mut own = Der::sequence(raw)?.seq()?;
        while let Some(tag) = own.peek() {
            if tag == 0xa0 {
                return Some(());
            }
            own.read(tag)?;
        }
        None
    };
    read().is_some()
}
fn written(path: &str, raw: &[u8]) -> Result<()> {
    let mut out = files::Out::open("cmp", Some(path.as_ref()))?;
    out.add(raw);
    out.close()
}
fn from_file(path: &str) -> Step<Message> {
    let bad = |why: String| format!("cannot read PKIMessage from file '{path}'{why}");
    let raw = files::read_most(Some(path.as_ref()), LARGEST as u64)
        .map_err(|e| bad(format!("\n{}", bu_diag::file_error(&e))))?;
    Message::read(&raw).ok_or_else(|| bad(String::new()))
}
/// What an error says.
fn failure(own: &Message) -> Option<(Status, Option<Vec<u8>>, Vec<String>)> {
    match own.kind {
        Kind::ERROR => cmp::read_failure(&own.body),
        _ => None,
    }
}
pub fn refusal(own: &Message) -> String {
    let Some((status, code, details)) = failure(own) else {
        return "received error:it is damaged".into();
    };
    let mut out = format!("received error:{}", status.show());
    if let Some(code) = code {
        let digits: String = code.iter().map(|own| format!("{own:02X}")).collect();
        out += &format!("; errorCode: {digits:0>8}");
    }
    if !details.is_empty() {
        out += &format!("; errorDetails: {}", details.join(", "));
    }
    out
}
/// What a message is called that says no, and may come without protection if an option allows it.
pub fn negative(own: &Message) -> Option<&'static str> {
    match own.kind {
        Kind::ERROR => Some("error response"),
        Kind::CONFIRMED => Some("PKI Confirmation message"),
        Kind(1 | 3 | 8) => {
            let all = cmp::responses(&own.body)?.1;
            let no = |own: &Response| own.status.code == cmp::REJECTION;
            (!all.is_empty() && all.iter().all(no))
                .then_some("CertRepMessage with rejection status")
        }
        Kind(12) => {
            let status = cmp::read_revoked(&own.body)?.0;
            (status.code == cmp::REJECTION)
                .then_some("revocation response message with rejection status")
        }
        _ => None,
    }
}
/// The number to ask with if the server is not ready.
pub fn awaited(own: &Message, id: &[u8]) -> Option<Vec<u8>> {
    match own.kind {
        Kind::ERROR => {
            let status = failure(own)?.0;
            (status.code == cmp::WAITING).then(|| NONE.to_vec())
        }
        Kind(1 | 3 | 8) => {
            let all = cmp::responses(&own.body)?.1;
            let one = all.into_iter().next()?;
            (one.status.code == cmp::WAITING).then(|| match one.id == NONE {
                true => NONE.to_vec(),
                false => id.to_vec(),
            })
        }
        _ => None,
    }
}
/// What is inside of an EnvelopedData for the holder of a key or of a password, from what is inside
/// of its sequence.
pub fn opened(
    raw: &[u8],
    key: Option<&Private>,
    certificate: Option<&[u8]>,
    secret: Option<&Secret>,
) -> Option<Secret> {
    let whole = value(48, raw);
    let own = Envelope::read(sealed::ENVELOPED, &whole)?;
    let found = own.recipients.iter().find_map(|one| match (one, key) {
        (Recipient::Transport(name, how, own), Some(Private::Rsa(key))) => {
            if certificate.is_some_and(|raw| !name.is(raw)) {
                return None;
            }
            sealed::transported(key, *how, own)
        }
        (Recipient::Agree(own), Some(key @ Private::Curve(..))) => {
            sealed::agreed(own, key, certificate, &[])
        }
        (Recipient::Password(derive, how, own), _) => {
            sealed::by_password(*derive, *how, own, &secret?.0)
        }
        _ => None,
    })?;
    own.sealed.open(&found.0).map(Secret)
}
/// id-kp-cmKGA (RFC 9480 section 2.2), which one who makes keys for others has.
const MAKES_KEYS: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x03\x20";
/// id-ct-KP-aKeyPackage (RFC 5958), whose content is a list of keys.
const PACKAGE: &[u8] = b"\x60\x86\x48\x01\x65\x02\x01\x02\x4e\x05";
/// The key in a SignedData, once its signature holds and someone vouches for the signer.
pub fn signed_key(raw: &[u8], known: &[Vec<u8>], party: &Party) -> Step<Private> {
    let damaged = || "error verifying encryptedkey".to_string();
    // Some put a ContentInfo around it.
    let inside = match signed::kind(raw) {
        Some((kind, Some(inside))) if kind == signed::SIGNED => inside,
        _ => raw,
    };
    let own = Signed::read(inside).ok_or_else(damaged)?;
    let content = own.content.ok_or_else(damaged)?;
    let mut others: Vec<_> = own.certificates.iter().map(|own| own.to_vec()).collect();
    others.extend(known.iter().cloned());
    let mut why = "no signer that is known".to_string();
    for signer in &own.signers {
        let digest = signed::digest(signer.digest).ok_or_else(damaged)?;
        let hashed = digest.of(&[content]);
        // Only content that is plain data can come without attributes that name its kind
        // (RFC 5652 section 5.3).
        if signer.signed.is_none() && own.kind != signed::DATA || !signer.is_of(own.kind, &hashed) {
            why = "the key is not the one that was signed".into();
            continue;
        }
        let fits = |raw: &&Vec<u8>| signer.who.is(raw) && signer.is_made_by(raw, &hashed);
        let Some(raw) = others.iter().find(fits) else {
            continue;
        };
        let Some(trust) = &party.trust else {
            why = "missing trust store".into();
            continue;
        };
        match verdict(&trust.with(&others), raw) {
            Ok(_) if makes_keys(raw) => {
                let raw = match own.kind {
                    PACKAGE => Der::sequence(content).and_then(|mut own| own.element(48)),
                    _ => Some((content, &[][..])),
                };
                let key = raw.and_then(|own| Private::der(own.0));
                return key.ok_or_else(|| "unsupported key type".into());
            }
            Ok(_) => why = "unsuitable certificate purpose".into(),
            Err(own) => why = own,
        }
    }
    stuck(format!(
        "certificate verify error:Verify error: {why}\n{}",
        damaged()
    ))
}
fn makes_keys(raw: &[u8]) -> bool {
    let read = || {
        let own = View::read(raw)?;
        let mut all = Der::sequence(own.extension(37)?)?;
        while all.peek().is_some() {
            if all.oid()? == MAKES_KEYS {
                return Some(());
            }
        }
        None
    };
    read().is_some()
}

/// What came for `genm`.
struct Information<'a> {
    own: &'a Args,
    plan: &'a Plan,
    saver: Saver<'a>,
}
impl Information<'_> {
    fn save(&self, asked: &Infos, all: &Infos) -> Result<()> {
        let talk = self.saver.talk;
        let bad = |what: &str| fail(format!("CMP error: {what}"));
        let Some((wanted, given)) = asked.first() else {
            return self.listed(all);
        };
        // The first number of a kind answers another one for these two (section 5.3.19).
        let answers = match wanted.last().copied() {
            Some(cmp::ROOT) => info(cmp::ROOT_UPDATE),
            Some(cmp::LIST_STATUS) => info(cmp::LISTS),
            Some(cmp::CA_CERTIFICATES | cmp::TEMPLATE) => wanted.clone(),
            _ => return self.listed(all),
        };
        let Some((_, raw)) = all.iter().find(|own| own.0 == answers) else {
            return bad("getting genp\nCMP error: invalid genp");
        };
        let mut inside = Der(raw);
        let is_empty = raw.is_empty() || inside.peek() == Some(5);
        match wanted.last().copied() {
            Some(cmp::CA_CERTIFICATES) => {
                if is_empty {
                    talk.warn("no CA certificates provided by server");
                    return Ok(());
                }
                match cmp::certificates(&mut inside) {
                    Some(all) => self.saver.certificates("cacertsout", &all, "CA"),
                    None => bad("invalid genp"),
                }
            }
            Some(cmp::TEMPLATE) => {
                if is_empty {
                    talk.info("no certificate request template available");
                    self.saver.removed("template")?;
                    return self.saver.removed("keyspec");
                }
                let mut parts = Der::sequence(raw);
                let mut next = || {
                    let own = parts.as_mut()?;
                    own.peek().and_then(|_| own.element(48))
                };
                let Some((template, _)) = next() else {
                    return bad("invalid genp");
                };
                let path = self.own.text("template").unwrap_or_default();
                talk.info(&format!(
                    "received certificate request template, saving to file '{path}'"
                ));
                self.saver.raw("template", template)?;
                match next() {
                    Some((own, _)) => self.saver.raw("keyspec", own),
                    None => self.saver.removed("keyspec"),
                }
            }
            Some(cmp::LIST_STATUS) => {
                if is_empty {
                    talk.info("no CRL update available");
                    return self.saver.removed("crlout");
                }
                let own = Der::sequence(raw).and_then(|mut own| own.element(48));
                let own = own.filter(|own| Listing::read(own.0).is_some());
                let (Some((own, _)), Some(path)) = (own, self.own.value("crlout")) else {
                    return bad("invalid genp");
                };
                let shown = path.to_string_lossy();
                talk.info(&format!(
                    "received CRL from genp of type 'crls', saving to file '{shown}'"
                ));
                let der = self.own.told_form("crlform") != Some(Format::Pem);
                let mut out = files::Out::open("cmp", Some(path))?;
                keys::put(&mut out, der, "X509 CRL", own);
                out.close()
            }
            _ => {
                let [new, between, back] = if is_empty {
                    talk.info("no root CA certificate update available");
                    [None, None, None]
                } else {
                    match self.root(raw, given) {
                        Ok(own) => own,
                        Err(why) => return bad(&format!("invalid rootcakeyupdate:{why}")),
                    }
                };
                let all = [
                    ("newwithnew", new, "NewWithNew"),
                    ("newwithold", between, "NewWithOld"),
                    ("oldwithnew", back, "OldWithNew"),
                ];
                for (option, own, what) in all {
                    let what = format!("{what} cert from genp");
                    self.saver.or_none(option, own.as_ref(), &what)?;
                }
                Ok(())
            }
        }
    }
    /// RootCaKeyUpdateContent (section 5.3.19.15), whose new root counts as much as the old one.
    fn root(&self, raw: &[u8], old: &[u8]) -> Step<[Option<Vec<u8>>; 3]> {
        let damaged = || "it is damaged".to_string();
        let mut own = Der::sequence(raw).ok_or_else(damaged)?;
        let new = own.element(48).ok_or_else(damaged)?.0;
        let mut next = |tag| match own.peek() {
            Some(next) if next == tag => own.read(tag).map(Some),
            _ => Some(None),
        };
        let between = next(0xa0).ok_or_else(damaged)?;
        let back = next(0xa1).ok_or_else(damaged)?;
        own.end().ok_or_else(damaged)?;
        let failed =
            "failed to validate newWithNew certificate received in genp with given certificate as \
             trust anchor";
        let over = |all: Vec<Vec<u8>>| -> Step<Trust> {
            let own = Trust::over(self.own, all, Vec::new(), Vec::new());
            own.map(Trust::unnamed).map_err(|own| own.text)
        };
        let trust = match (old, &self.plan.party.trust) {
            (&[], Some(own)) => own.with(&[]),
            (&[], None) => return stuck("there is no trust anchor"),
            (old, _) => over(vec![old.to_vec()])?,
        };
        let renewed = over(vec![new.to_vec()])?;
        let is_same = |one: &[u8], other: &[u8]| {
            let (one, other) = (View::read(one), View::read(other));
            one.zip(other)
                .is_some_and(|(one, other)| one.subject == other.subject && one.info == other.info)
        };
        // The old key signed the new one in one of them, and in the other it is the root itself.
        let holds = match between {
            Some(own) => is_same(own, new) && verdict(&trust, own).is_ok(),
            None => verdict(&trust, new).is_ok(),
        };
        if !holds || verdict(&renewed, new).is_err() {
            return stuck(failed);
        }
        if let Some(back) = back {
            if old.is_empty() {
                self.saver.talk.warn(
                    "oldWithNew certificate received in genp for verifying oldWithOld, but \
                     oldWithOld was not provided",
                );
            } else if !is_same(back, old) || verdict(&renewed, back).is_err() {
                return stuck(
                    "failed to validate oldWithOld certificate with the newWithNew certificate \
                     received in genp as trust anchor",
                );
            }
        }
        Ok([Some(new), between, back].map(|own| own.map(<[u8]>::to_vec)))
    }
    /// What came in answer to something that has no meaning here.
    fn listed(&self, all: &Infos) -> Result<()> {
        let talk = self.saver.talk;
        if all.is_empty() {
            talk.info("genp does not contain any ITAV");
        }
        for (at, (oid, _)) in all.iter().enumerate() {
            let (at, name) = (at + 1, named(oid));
            talk.info(&format!("ITAV #{at} from genp infoType={name}"));
        }
        Ok(())
    }
}
