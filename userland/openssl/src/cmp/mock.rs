//! A server that a client can be tried with. It gives the certificates that its options name, and
//! issues none.
use super::{
    algorithms, certificates, first,
    guard::{digest_of, Doubt, Party, Way},
    message::{self as cmp, directory, info, Infos, Kind, Message, Proof, Response, Status},
    one, password, private, stop, unset, Talk,
};
use crate::{
    args::Args,
    cms::{
        sealed::{self, For},
        signed::{self, Hand, Manner},
    },
    crl, digests, errstr, make,
    trust::Trust,
    Result,
};
use bu_cipher::{
    der::{sequence, value, Der},
    private::Private,
};
use bu_tls::x509::{short, Listing, Request, View};

pub struct Mock {
    pub party: Party,
    name: Vec<u8>,
    /// The certificate that it gives, and a key for one who has none.
    certificate: Option<Vec<u8>>,
    key: Option<Private>,
    list: Option<Vec<u8>>,
    authorities: Vec<Vec<u8>>,
    /// A new root, the same signed by the old one, and the old one signed by the new one.
    roots: [Option<Vec<u8>>; 3],
    status: Status,
    polls: i64,
    after: u32,
    grants: bool,
    errs: bool,
    /// Protect no answer, and no refusal.
    bare: [bool; 2],
    /// Take requests without protection, and the word of a registration authority.
    lenient: bool,
    believes: bool,
    /// The transaction, and the nonce of the last answer in it.
    id: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    /// A request that is answered later, and how often the client still has to ask.
    waits: Option<(Message, i64)>,
    /// The certificate that is not confirmed yet.
    given: Option<Vec<u8>>,
    /// Whether a refusal was said, which can need no protection.
    refused: bool,
}
type Answer = std::result::Result<(Kind, Vec<u8>, Infos), Doubt>;
/// The number of a request, which one of the older kind does not have.
fn number(own: &Message) -> Vec<u8> {
    let asked = cmp::wanted(&own.body).filter(|_| own.kind != Kind::P10CR);
    asked.map_or(vec![255], |own| own.id.to_vec())
}
fn doubt<T>(text: &'static str) -> std::result::Result<T, Doubt> {
    Err(Doubt(text, None))
}
/// The part of the library whose reasons these are.
const PART: u64 = 58;

impl Mock {
    pub fn read(own: &Args, talk: Talk) -> Result<Self> {
        let talk_of_client = talk;
        let (digest, mac) = algorithms(own).map_err(unset)?;
        let what = "certificate of the mock server";
        let certificate = first(own, "srv_cert", "srv_keypass", what)?;
        let key = private(
            own,
            "srv_key",
            "srv_keypass",
            "private key for mock server cert",
        )?;
        if certificate.is_empty() && !own.has("srv_ref") {
            return stop("must give -srv_ref for mock server if no -srv_cert given");
        }
        let secret = match own.has("srv_secret") {
            true => password(own, "srv_secret", "PBMAC secret of mock server")?,
            false => {
                talk_of_client.warn(
                    "server will not be able to handle PBM-protected requests since -srv_secret \
                     is not given",
                );
                None
            }
        };
        let mut between = certificates(own, "srv_untrusted", "untrusted certificates")?;
        between.extend(certificate.iter().skip(1).cloned());
        let trust = match own.has("srv_trusted") {
            true => {
                let what = "certificates trusted by mock server";
                let all = certificates(own, "srv_trusted", what)?;
                Some(Trust::over(own, all, Vec::new(), Vec::new())?.unnamed())
            }
            false => {
                talk_of_client.warn(
                    "mock server will not be able to handle signature-protected requests since \
                     -srv_trusted is not given",
                );
                None
            }
        };
        let certificate = certificate.into_iter().next();
        let name = certificate.as_ref().and_then(|raw| View::read(raw));
        let name = name.map_or(vec![48, 0], |own| own.subject.to_vec());
        let mut chain = Vec::new();
        let mut hand = None;
        if let (Some(raw), Some(key)) = (certificate, key) {
            if !crate::cms::is_pair(&key, &raw) {
                return stop("key values mismatch\nCMP error: cert and key do not match");
            }
            chain = super::guard::way_up_to_root(&raw, &between);
            hand = Some((raw, key));
        }
        if hand.is_none() && secret.is_none() {
            return stop("must give -srv_secret, or -srv_cert and -srv_key, for mock server");
        }
        let [expected, given] = [
            (
                "ref_cert",
                "reference cert to be expected by the mock server",
            ),
            (
                "rsp_cert",
                "cert the mock server returns on certificate requests",
            ),
        ]
        .map(|(option, what)| one(own, option, what));
        let certificate = expected?.or(given?);
        if certificate.is_none() {
            talk_of_client.warn("no -rsp_cert given for mock server");
        }
        let key = private(
            own,
            "rsp_key",
            "rsp_keypass",
            "private key to be returned by the mock server",
        )?;
        let list = match own.value("rsp_crl") {
            None => None,
            Some(path) => {
                let what = "CRL to be returned by the mock server";
                crl::lists(Some(path), None, what, false)?.pop()
            }
        };
        let roots = [
            ("rsp_newwithnew", "NewWithNew cert the mock server returns"),
            ("rsp_newwithold", "NewWithOld cert the mock server returns"),
            ("rsp_oldwithnew", "OldWithNew cert the mock server returns"),
        ];
        let [new, between_roots, back] = roots.map(|(option, what)| one(own, option, what));
        let extra = certificates(
            own,
            "rsp_extracerts",
            "extra certificates for the mock server",
        )?;
        let range = |option: &str, most: i64| match own.number(option) {
            Some(own) if !(0..=most).contains(&own) => stop(format_args!(
                "-{option} out of range, should be >= 0 and <= {most}"
            )),
            own => Ok(own.unwrap_or_default()),
        };
        let bit = range("failure", cmp::BITS as i64 - 1)?;
        let bits = range("failurebits", (1 << cmp::BITS) - 1)?;
        let failure = match (own.has("failure"), own.has("failurebits")) {
            (both, true) => {
                if both {
                    talk_of_client.warn("-failurebits overrides -failure");
                }
                Some(bits as u32)
            }
            (true, false) => Some(1 << bit),
            _ => None,
        };
        let status = Status {
            code: range("pkistatus", 255)? as u32,
            texts: own
                .text("statusstring")
                .iter()
                .map(|own| own.to_string())
                .collect(),
            failure: failure.filter(|own| *own != 0),
        };
        let polls = range("poll_count", 1 << 31)?;
        let after = match own.has("check_after") {
            true => range("check_after", (1 << 31) - 1)? as u32,
            false => 1,
        };
        Ok(Self {
            party: Party {
                talk: Talk {
                    serves: true,
                    ..talk
                },
                hand,
                chain,
                extra,
                secret,
                reference: own.text("srv_ref").map(|own| own.as_bytes().to_vec()),
                digest,
                mac,
                trust,
                pinned: None,
                expected: None,
                lenient: false,
                keeps: !own.has("no_cache_extracerts"),
                known: between.into(),
                sure: None.into(),
            },
            name,
            certificate,
            key,
            list,
            authorities: certificates(own, "rsp_capubs", "caPubs for the mock server")?,
            roots: [new?, between_roots?, back?],
            status,
            polls,
            after,
            grants: own.has("grant_implicitconf"),
            errs: own.has("send_error"),
            bare: [own.has("send_unprotected"), own.has("send_unprot_err")],
            lenient: own.has("accept_unprotected"),
            believes: own.has("accept_raverified"),
            id: None,
            nonce: None,
            waits: None,
            given: None,
            refused: false,
        })
    }

    /// The answer to a message. One that nothing can be made of gets an error.
    pub fn answer(&mut self, asked: &Message) -> Vec<u8> {
        let talk = self.party.talk;
        talk.debug(&format!("received {}", asked.kind.name()));
        self.refused = false;
        let made = self.taken(asked);
        let (kind, body, infos) = made.unwrap_or_else(|own| self.refusal(&own));
        talk.debug(&format!("sending {}", kind.name()));
        if kind == Kind::CONFIRMED || self.is_over(kind, &infos) {
            // Nothing more belongs to this transaction.
            (self.waits, self.given, self.id) = (None, None, None);
        }
        let no = kind == Kind::ERROR || self.refused;
        let bare = self.bare[0] || self.bare[1] && no;
        self.protected(asked, kind, body, infos, bare)
            .unwrap_or_else(|own| {
                talk.error(&own.text);
                let doubt = Doubt("error creating error", None);
                let (kind, body, infos) = self.refusal(&doubt);
                // It has no protection, as that is what failed.
                self.protected(asked, kind, body, infos, true)
                    .unwrap_or_default()
            })
    }
    fn is_over(&self, kind: Kind, infos: &Infos) -> bool {
        let confirmed = infos.iter().any(|own| own.0 == info(cmp::IMPLICIT));
        let last = matches!(kind, Kind(12 | 22) | Kind::ERROR);
        self.waits.is_none() && (confirmed || last && self.given.is_none())
    }
    fn protected(
        &mut self,
        asked: &Message,
        kind: Kind,
        body: Vec<u8>,
        infos: Infos,
        bare: bool,
    ) -> Result<Vec<u8>> {
        // The client can check what is protected in the way that it chose itself.
        let way = match Way::of(asked) {
            _ if bare => Way::Bare,
            Way::Password if self.party.secret.is_some() => Way::Password,
            Way::Signature | Way::Bare if self.party.hand.is_some() => Way::Signature,
            _ => self.party.way(),
        };
        let to = directory(&asked.head.from).unwrap_or(&[48, 0]).to_vec();
        let mut head = self.party.head(&self.name, &to, infos)?;
        head.version = asked.head.version.clamp(2, 3);
        head.transaction.clone_from(&asked.head.transaction);
        head.answers.clone_from(&asked.head.nonce);
        if kind != Kind::ERROR {
            head.to_key.clone_from(&asked.head.from_key);
        }
        self.nonce.clone_from(&head.nonce);
        Ok(self.party.make(head, kind, body, way)?.der())
    }
    /// An error with the reason for it.
    fn refusal(&self, own: &Doubt) -> (Kind, Vec<u8>, Infos) {
        let code = errstr::number_of(PART, own.0).unwrap_or(PART << 23);
        let mut details = vec!["CMP routines", own.0];
        details.extend(own.1.as_deref());
        let status = Status::rejection(cmp::BAD_REQUEST, own.0);
        (
            Kind::ERROR,
            cmp::failure(&status, code, &details),
            Vec::new(),
        )
    }
    /// Look at a message, and do what it asks.
    fn taken(&mut self, own: &Message) -> Answer {
        let talk = self.party.talk;
        let said = |own: Doubt| {
            let more = own.1.as_ref().map(|own| format!(":{own}"));
            talk.error(&format!("{}{}", own.0, more.unwrap_or_default()));
            Err(own)
        };
        if directory(&own.head.from).is_none() {
            return said(Doubt("sender generalname type not supported", None));
        }
        if own.protection.is_none() && self.lenient {
            talk.warn("ignoring missing protection of request message");
        } else if own.protection.is_none() {
            return said(Doubt("missing protection", None));
        } else {
            // This says itself what is wrong.
            self.party.check(own)?;
        }
        self.done(own).or_else(said)
    }
    fn done(&mut self, own: &Message) -> Answer {
        let talk = self.party.talk;
        if !(2..=3).contains(&own.head.version) {
            return doubt("unexpected pvno");
        }
        if own.kind.begins() {
            if self.id.is_some() && self.id != own.head.transaction {
                talk.warn(&format!(
                    "Assuming new transaction due to received body type {}",
                    own.kind.name()
                ));
            }
            if own.head.transaction.is_none() {
                return doubt("transactionid unmatched");
            }
            (self.waits, self.given) = (None, None);
            self.id.clone_from(&own.head.transaction);
        } else {
            if self.id.is_none() && own.kind == Kind::CONFIRM {
                return doubt("error unexpected certconf");
            }
            if self.id.is_none() && own.kind == Kind::POLL {
                return doubt("unexpected pollreq");
            }
            if own.head.transaction != self.id {
                return doubt("transactionid unmatched");
            }
            if own.head.answers != self.nonce {
                return doubt("recipnonce unmatched");
            }
        }
        if self.errs && own.kind != Kind::ERROR {
            return doubt("error processing message");
        }
        if own.kind == Kind::POLL {
            return self.asked_again(own);
        }
        if self.polls > 0 && own.kind != Kind::ERROR {
            self.waits = Some((own.clone(), self.polls));
            let waiting = Status::new(cmp::WAITING);
            return Ok(match own.kind {
                Kind::IR | Kind::CR | Kind::KUR => {
                    let one = Response {
                        id: number(own),
                        status: waiting,
                        ..Response::default()
                    };
                    (own.kind.answer(), cmp::response(&[], &one), Vec::new())
                }
                _ => (Kind::ERROR, cmp::failure(&waiting, 0, &[]), Vec::new()),
            });
        }
        self.finished(own)
    }
    fn asked_again(&mut self, own: &Message) -> Answer {
        let Some((id, None)) = cmp::read_poll(&own.body) else {
            return doubt("unexpected pollreq");
        };
        let Some((waits, left)) = &mut self.waits else {
            return doubt("unexpected pollreq");
        };
        *left -= 1;
        if *left > 0 {
            let body = cmp::poll(&id, Some(self.after));
            return Ok((Kind::POLLED, body, Vec::new()));
        }
        let mut first = waits.clone();
        self.waits = None;
        first.head.nonce.clone_from(&own.head.nonce);
        self.finished(&first)
    }
    fn finished(&mut self, own: &Message) -> Answer {
        match own.kind {
            Kind::IR | Kind::CR | Kind::KUR | Kind::P10CR => self.enrolled(own),
            Kind::RR => self.revoked(own),
            Kind::GENM => self.told(own),
            Kind::CONFIRM => self.confirmed(own),
            Kind::ERROR => {
                self.party.talk.info("the client reports an error");
                Ok((Kind::CONFIRMED, vec![5, 0], Vec::new()))
            }
            _ => doubt("unexpected pkibody"),
        }
    }
    fn enrolled(&mut self, own: &Message) -> Answer {
        let talk = self.party.talk;
        let older = own.kind == Kind::P10CR;
        let proven = match older {
            true => match Request::read(&own.body) {
                Some(asked) => match asked.signed.made_by(asked.info) {
                    Some(true) => Ok(false),
                    _ => Err("popo verification failed"),
                },
                None => return doubt("missing p10csr"),
            },
            false => match cmp::wanted(&own.body) {
                Some(asked) => self.proven(&asked),
                None => return doubt("certreqmsg not found"),
            },
        };
        let mut one = Response {
            id: number(own),
            status: self.status.clone(),
            ..Response::default()
        };
        let central = match proven {
            Ok(own) => own,
            Err(why) => {
                talk.error(why);
                one.status = Status::rejection(cmp::BAD_PROOF, why);
                self.refused = true;
                return Ok((own.kind.answer(), cmp::response(&[], &one), Vec::new()));
            }
        };
        let gives = !matches!(one.status.code, cmp::REJECTION | cmp::WAITING);
        self.refused = one.status.code == cmp::REJECTION;
        let mut authorities = &[][..];
        if let Some(raw) = self.certificate.as_ref().filter(|_| gives) {
            one.certificate = Some(value(0xa0, raw));
            if central {
                one.key = Some(self.locked()?);
            }
            authorities = &self.authorities;
            self.given = Some(raw.clone());
        }
        let mut infos = Infos::new();
        if gives && self.grants && own.head.has(cmp::IMPLICIT) {
            infos.push((info(cmp::IMPLICIT), vec![5, 0]));
            self.given = None;
        }
        Ok((own.kind.answer(), cmp::response(authorities, &one), infos))
    }
    /// Whether the client has the key that it wants a certificate for. True inside is one that
    /// wants the key too.
    fn proven(&self, own: &cmp::Wanted) -> std::result::Result<bool, &'static str> {
        let key = own.template.key;
        let bits = key.and_then(|raw| {
            let mut own = Der(raw);
            own.seq()?;
            own.aligned_bits()
        });
        match own.proof {
            None if bits.is_none_or(<[u8]>::is_empty) => Ok(true),
            None => Err("popo missing"),
            Some(Proof::Verified) if self.believes => Ok(false),
            Some(Proof::Verified) => Err("popo raverified not accepted"),
            Some(Proof::Signed(signed)) => {
                if own.template.subject.is_none() {
                    return Err("popo missing subject");
                }
                let info = value(48, key.ok_or("popo missing public key")?);
                match signed.made_by(&info) {
                    Some(true) => Ok(false),
                    _ => Err("popo verification failed"),
                }
            }
            Some(Proof::Other) => Err("unsupported popo method"),
        }
    }
    /// The private key for the client, signed by this server and locked for whoever asked.
    fn locked(&self) -> std::result::Result<Vec<u8>, Doubt> {
        let Some(key) = &self.key else {
            return doubt("missing central gen key");
        };
        let failed = |_| Doubt("error creating certrep", None);
        let raw = key.older().map(|own| own.1).or(key.info());
        let raw = bu_sys::accounts::session::Secret(raw.unwrap_or_default());
        let Some((certificate, own)) = &self.party.hand else {
            return doubt("error creating certrep");
        };
        let copy = own.info().and_then(|own| Private::der(&own));
        let hand = Hand {
            certificate: certificate.clone(),
            key: copy.ok_or(Doubt("error creating certrep", None))?,
            digest: self.party.digest,
            how: make::How::default(),
        };
        let hashed = hand.digest.of(&[&raw.0]);
        let signer = hand
            .sign(signed::DATA, &hashed, &Manner::default())
            .map_err(failed)?;
        let digest = signed::told_digest(hand.digest, false).map_err(failed)?;
        let all = [certificate.clone()];
        let (before, behind) = signed::around(signed::DATA, &[digest], &all, &[], &[signer], false);
        let inside = sequence(&[&value(6, signed::DATA), &value(0xa0, &value(4, &raw.0))]);
        let whole = sequence(&[&before, &inside, &behind]);
        let sure = self.party.sure.borrow();
        let to = match (&*sure, &self.party.secret) {
            (Some(own), _) => For::Holder {
                certificate: own.clone(),
                keyid: false,
                manner: sealed::Manner::default(),
            },
            (None, Some(own)) => For::Password(bu_sys::accounts::session::Secret(own.0.clone())),
            _ => return doubt("missing private key"),
        };
        let usual = sealed::Cipher::USUAL;
        let own = sealed::seal(whole, signed::DATA, usual, None, &[to], false).map_err(failed)?;
        let content = sequence(&[&own.info, &value(0x80, &own.content)]);
        let parts = [own.before, content, own.behind].concat();
        Ok(value(0xa0, &parts))
    }
    fn confirmed(&mut self, own: &Message) -> Answer {
        let talk = self.party.talk;
        let Some(given) = self.given.take() else {
            return doubt("error unexpected certconf");
        };
        let Some((hash, status, named)) = cmp::read_confirmation(&own.body) else {
            return doubt("error unexpected certconf");
        };
        let digest = match named {
            Some(oid) => digests::named(&short(&oid)),
            None => digest_of(&given).map(|own| own.0),
        };
        if digest.is_none_or(|own| own.of(&[&given]) != hash) {
            return doubt("certhash unmatched");
        }
        if status.code != cmp::ACCEPTED {
            let own = Status::new(status.code).show();
            let own = own.split(';').next().unwrap_or_default();
            talk.info(&format!("certificate rejected by client with {own}"));
        }
        Ok((Kind::CONFIRMED, vec![5, 0], Vec::new()))
    }
    fn revoked(&mut self, own: &Message) -> Answer {
        let read = || {
            let mut one = Der::sequence(&own.body)?.seq()?;
            cmp::Template::read(one.seq()?)
        };
        let Some(template) = read() else {
            return doubt("unexpected pkibody");
        };
        self.refused = self.status.code == cmp::REJECTION;
        let which = template.issuer.zip(template.serial);
        let body = cmp::revoked(&self.status, which);
        Ok((own.kind.answer(), body, Vec::new()))
    }
    fn told(&mut self, own: &Message) -> Answer {
        let Some(all) = cmp::read_infos(&own.body) else {
            return doubt("unexpected pkibody");
        };
        let mut out = Infos::new();
        for (oid, what) in all {
            let last = oid.last().copied().filter(|last| oid == info(*last));
            out.push(match last {
                Some(cmp::CA_CERTIFICATES) => {
                    let all = match &self.authorities[..] {
                        [] => Vec::new(),
                        own => value(48, &own.concat()),
                    };
                    (oid, all)
                }
                Some(cmp::ROOT) => (info(cmp::ROOT_UPDATE), self.renewed(&what)),
                Some(cmp::LIST_STATUS) => (info(cmp::LISTS), self.newer(&what)),
                _ => (oid, what),
            });
        }
        Ok((own.kind.answer(), cmp::infos(&out), Vec::new()))
    }
    /// RootCaKeyUpdateContent, if this server has a new root with the name of the old one.
    fn renewed(&self, old: &[u8]) -> Vec<u8> {
        let [Some(new), between, back] = &self.roots else {
            return Vec::new();
        };
        let name = |raw: &[u8]| View::read(raw).map(|own| own.subject.to_vec());
        if !old.is_empty() && name(old) != name(new) {
            return Vec::new();
        }
        let other = |tag, own: &Option<Vec<u8>>| {
            let own = own.as_ref().map(|own| value(tag, own));
            own.unwrap_or_default()
        };
        sequence(&[new, &other(0xa0, between), &other(0xa1, back)])
    }
    /// The list of revoked certificates, if it is newer than the one that the client has.
    fn newer(&self, asked: &[u8]) -> Vec<u8> {
        let time = || {
            let mut own = Der::sequence(asked)?.seq()?;
            let source = own.peek()?;
            own.read(source)?;
            own.time()
        };
        let list = self.list.as_deref();
        let from = list
            .and_then(Listing::read)
            .and_then(|own| Der(own.from).time());
        match (list, from) {
            (Some(raw), Some(from)) if time().is_none_or(|own| from > own) => sequence(&[raw]),
            _ => Vec::new(),
        }
    }
    pub fn talk(&self) -> Talk {
        self.party.talk
    }
    /// What an answer is for a server on a network, if the message can be read at all.
    pub fn answer_raw(&mut self, raw: &[u8]) -> Option<Vec<u8>> {
        Some(self.answer(&Message::read(raw)?))
    }
}
