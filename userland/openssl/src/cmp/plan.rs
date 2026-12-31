//! What the options ask for: who asks whom, for which certificate, and with which proof.
use super::{
    algorithms, certificates, first,
    guard::{verdict, way_up_to_root, Party, Way},
    message::{self as cmp, info, Infos, Kind, Template},
    name, one, password, private, stop, unset, words, Talk,
};
use crate::{
    args::Args,
    config::Config,
    crl,
    ext::{self, Context},
    fault, generate, keys, make,
    trust::Trust,
    Result,
};
use bu_cipher::{
    der::{self, sequence, value, Der},
    private::Private,
};
use bu_tls::x509::{named, short, Listing, Request, View};

/// What the certificate should say.
pub struct Wish {
    /// Its key as SubjectPublicKeyInfo.
    pub info: Vec<u8>,
    /// The private one, where it is there.
    pub key: Option<Private>,
    pub proof: i64,
    /// The server makes the key.
    pub central: bool,
    /// CertRequest.
    request: Vec<u8>,
}
pub enum Task {
    /// A certificate, for which this is asked.
    Enroll(Wish),
    /// The same with a request of the older kind.
    Request(Wish),
    /// RevReqContent.
    Revoke(Vec<u8>),
    /// GenMsgContent.
    Ask(Infos),
}
pub struct Plan {
    pub kind: Kind,
    pub task: Task,
    pub party: Party,
    pub way: Way,
    pub from: Vec<u8>,
    pub to: Vec<u8>,
    pub infos: Infos,
    /// The authorities for the new certificate.
    pub authorities: Option<Trust>,
    /// Those that lead to a root, as they were given.
    pub between: Vec<Vec<u8>>,
}

const EMPTY: &[u8] = &[48, 0];
/// An option for a name, where a slash alone stands for one without any part.
fn given(own: &Args, option: &str, what: &str) -> Result<Option<Vec<u8>>> {
    name(own, option, what)
}
/// The commands that ask for a new certificate with a template.
fn enrolls(kind: Kind) -> bool {
    matches!(kind, Kind::IR | Kind::CR | Kind::KUR)
}

impl Plan {
    pub fn read(own: &Args, config: &Config, talk: Talk) -> Result<Self> {
        let Some(word) = own.text("cmd") else {
            return stop("no cmp command to execute").map_err(unset);
        };
        let kind = match &word[..] {
            "ir" => Kind::IR,
            "cr" => Kind::CR,
            "p10cr" => Kind::P10CR,
            "kur" => Kind::KUR,
            "rr" => Kind::RR,
            "genm" => Kind::GENM,
            word => return stop(format_args!("unknown cmp command '{word}'")).map_err(unset),
        };
        // These have to be numbers that mean something, whatever the rest is.
        let proof = own.number("popo");
        if proof.is_some_and(|own| !(-1..=2).contains(&own)) {
            let text = "CMP error: invalid popo spec. Valid values are -1 .. 2";
            return Err(fault(format!("{text}\ncmp: Use -help for summary.")));
        }
        let reason = own.number("revreason").unwrap_or(-1);
        if !(-1..=10).contains(&reason) || reason == 7 {
            let text = "CMP error: invalid revreason. Valid values are -1 .. 6, 8 .. 10";
            return Err(fault(format!("{text}\ncmp: Use -help for summary.")));
        }
        if let Some(days) = own.number("days").filter(|own| *own < 0) {
            return Err(own.wrong(&format!("Negative number \"{days}\" for option -days")));
        }
        let reader = Reader {
            own,
            config,
            talk,
            kind,
        };
        reader.plan(proof.unwrap_or(1), reason).map_err(unset)
    }
}
struct Reader<'a> {
    own: &'a Args,
    config: &'a Config,
    talk: Talk,
    kind: Kind,
}
impl Reader<'_> {
    fn plan(&self, proof: i64, reason: i64) -> Result<Plan> {
        let (own, talk, kind) = (self.own, self.talk, self.kind);
        let (digest, mac) = algorithms(own)?;
        let what = "CMP client certificate (optionally with chain)";
        let mut signer = first(own, "cert", "keypass", what)?.into_iter();
        let certificate = signer.next();
        let mut between = certificates(own, "untrusted", "untrusted certificates")?;
        between.extend(signer);
        let old = first(
            own,
            "oldcert",
            "keypass",
            "certificate to be updated or revoked",
        )?;
        let old = old.into_iter().next();
        let request = match own.value("csr") {
            None => None,
            Some(path) => {
                let raw = keys::request(Some(path), None);
                let raw = raw.or_else(|e| {
                    let (path, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
                    stop(format_args!("cannot read the request in {path}: {why}"))
                })?;
                let shown = path.to_string_lossy();
                Some(raw.ok_or(fault(format!("Could not find PKCS#10 CSR from {shown}")))?)
            }
        };
        let request = request.as_deref();
        let pinned = one(own, "srvcert", "directly trusted CMP server certificate")?;

        let subject = given(own, "subject", "subject name")?;
        let issuer = given(own, "issuer", "issuer name")?;
        let recipient = given(own, "recipient", "recipient name")?;
        let expected = given(own, "expect_sender", "expected sender name")?;
        let view = |raw: &Option<Vec<u8>>| -> Option<[Vec<u8>; 2]> {
            let own = View::read(raw.as_ref()?)?;
            Some([own.subject.to_vec(), own.issuer.to_vec()])
        };
        let (names, old_names) = (view(&certificate), view(&old));
        let asked = request.and_then(Request::read);
        let asked_name = asked.as_ref().map(|own| own.subject.to_vec());
        let from = names.as_ref().or(old_names.as_ref());
        let from = from.map(|own| own[0].clone()).or(asked_name.clone());
        let from = from.or(subject.clone());
        if from.is_none() && !own.has("ref") {
            return stop("must give -ref if no -cert and no -subject given");
        }
        let secret = match own.has("secret") {
            true => password(own, "secret", "PBMAC")?,
            false => None,
        };
        let bare = own.has("unprotected_requests");
        if secret.is_none() && !bare && !(own.has("key") && certificate.is_some()) {
            return stop("must give -key or -secret unless -unprotected_requests is used");
        }
        if secret.is_some() && own.has("cert") {
            talk.warn("-cert and -key not used for protection since -secret is given");
        }
        let key = private(
            own,
            "key",
            "keypass",
            "private key for CMP client certificate",
        )?;
        let mut trust = None;
        if own.has("trusted") {
            if pinned.is_some() {
                talk.warn("-trusted option is ignored since -srvcert option is present");
            } else {
                let what = "certificates trusted by client";
                let all = certificates(own, "trusted", what)?;
                trust = Some(Trust::over(own, all, Vec::new(), Vec::new())?.unnamed());
            }
        }
        if trust.is_none() && pinned.is_none() && secret.is_none() {
            talk.warn("will not authenticate server due to missing -secret, -trusted, or -srvcert");
        }
        let to = recipient
            .or(view(&pinned).map(|[own, _]| own))
            .or(issuer.clone())
            .or(old_names.as_ref().map(|own| own[1].clone()))
            .or(names.as_ref().map(|own| own[1].clone()));
        let names_none = subject.is_none() && request.is_none();
        if enrolls(kind) && names_none && old.is_none() && certificate.is_none() {
            talk.warn("no -subject given; no -csr or -oldcert or -cert available for fallback");
        }
        if to.is_none() {
            talk.warn(
                "missing -recipient, -srvcert, -issuer, -oldcert or -cert; recipient for any \
                 requests not covered by -reqin will be set to \"NULL-DN\"",
            );
        }
        let extra = certificates(own, "extracerts", "extra certificates for CMP")?;
        let mut party = Party {
            talk,
            chain: Vec::new(),
            extra,
            secret,
            reference: own.text("ref").map(|own| own.as_bytes().to_vec()),
            digest,
            mac,
            trust,
            expected: expected.or(view(&pinned).map(|[own, _]| own)),
            pinned,
            lenient: own.has("ignore_keyusage"),
            keeps: !own.has("no_cache_extracerts"),
            known: between.clone().into(),
            sure: None.into(),
            hand: None,
        };
        let way = match (bare, &party.secret) {
            (true, _) => Way::Bare,
            (_, Some(_)) => Way::Password,
            _ => Way::Signature,
        };
        if let (Way::Signature, Some(raw)) = (way, &certificate) {
            self.own_chain(&mut party, raw, &between)?;
        }
        let infos = self.infos()?;
        let parts = Parts {
            subject,
            issuer,
            old,
            certificate,
            request,
        };
        let task = self.task(&parts, key.as_ref(), proof, reason)?;
        if let (Way::Signature, Some(raw), Some(key)) = (way, parts.certificate, key) {
            if !crate::cms::is_pair(&key, &raw) {
                return stop("key values mismatch\nCMP error: cert and key do not match");
            }
            party.hand = Some((raw, key));
        }
        let what = "trusted certs for verifying newly enrolled cert";
        let authorities = certificates(own, "out_trusted", what)?;
        let authorities = own.has("out_trusted").then_some(authorities);
        let authorities = authorities.map(|all| Trust::over(own, all, Vec::new(), Vec::new()));
        Ok(Plan {
            kind,
            task,
            party,
            way,
            from: from.unwrap_or(EMPTY.into()),
            to: to.unwrap_or(EMPTY.into()),
            infos,
            authorities: authorities.transpose()?,
            between,
        })
    }
    /// What goes along with the signatures of this side.
    fn own_chain(&self, party: &mut Party, raw: &[u8], between: &[Vec<u8>]) -> Result<()> {
        let own = self.own;
        self.talk
            .debug("trying to build chain for own CMP signer cert");
        if own.has("own_trusted") {
            let what = "trusted certs for verifying own CMP signer cert";
            let all = certificates(own, "own_trusted", what)?;
            let trust = Trust::over(own, all, between.to_vec(), Vec::new())?.unnamed();
            if let Err(why) = verdict(&trust, raw) {
                self.talk
                    .error(&format!("certificate verification failed:{why}"));
                self.talk.error("failed building own chain");
                return Err(fault(""));
            }
        }
        party.chain = way_up_to_root(raw, between);
        self.talk
            .debug("success building chain for own CMP signer cert");
        Ok(())
    }
    /// What -geninfo and -profile put into the head of each request.
    fn infos(&self) -> Result<Infos> {
        let mut all = Vec::new();
        let text = self.own.text("geninfo").unwrap_or_default();
        for text in text.split(',').map(str::trim_start) {
            if text.is_empty() {
                continue;
            }
            let bad = |why: &str| stop(format_args!("{why} in -geninfo arg: {text}"));
            let mut parts = text.splitn(3, ':');
            let words = (parts.next(), parts.next(), parts.next());
            let (Some(oid), Some(kind), Some(what)) = words else {
                return bad("missing ':int:' or ':str:'");
            };
            let Some(raw) = named(oid) else {
                return bad("cannot parse OID");
            };
            self.is_unknown(&raw, oid, "Unknown OID in -geninfo arg");
            let what = match kind {
                "int" => match generate::number(what).map(|own| generate::integer(&own)) {
                    Some(own) => value(2, &own),
                    None => return bad("cannot parse the number"),
                },
                "str" => value(12, what.as_bytes()),
                _ => return bad("missing ':int:' or ':str:'"),
            };
            all.push((raw, what));
        }
        if let Some(own) = self.own.text("profile") {
            all.push((info(cmp::PROFILE), cmp::text(&[&own])));
        }
        Ok(all)
    }
    /// Say that an identifier has no name, as it can be a mistake.
    fn is_unknown(&self, raw: &[u8], text: &str, what: &str) {
        if short(raw).is_empty() || short(raw).starts_with(|c: char| c.is_ascii_digit()) {
            self.talk.warn(&format!("{what}: {text}"));
        }
    }
    fn task(&self, parts: &Parts, key: Option<&Private>, proof: i64, reason: i64) -> Result<Task> {
        let (own, talk, kind) = (self.own, self.talk, self.kind);
        let mut central = own.has("centralkeygen");
        self.unused(parts);
        if enrolls(kind) && central && own.has("popo") && proof >= 0 {
            return stop(format_args!(
                "-popo value {proof} is inconsistent with -centralkeygen"
            ));
        }
        if (enrolls(kind) || kind == Kind::P10CR) && !own.has("certout") && !own.has("reqout_only")
        {
            return stop("-certout not given, nowhere to save newly enrolled certificate");
        }
        match kind {
            Kind::P10CR => {
                let Some(raw) = parts.request else {
                    return stop("missing PKCS#10 CSR for p10cr");
                };
                let own = Request::read(raw).ok_or(fault(""))?;
                Ok(Task::Request(Wish {
                    info: own.info.to_vec(),
                    key: None,
                    proof: 1,
                    central: false,
                    request: raw.to_vec(),
                }))
            }
            Kind::RR => self.revocation(parts, reason).map(Task::Revoke),
            Kind::GENM => self.question().map(Task::Ask),
            _ => {
                if proof == -1 && !central {
                    talk.info("POPO is disabled, which implies -centralkeygen");
                    central = true;
                }
                if central && !own.has("newkeyout") {
                    return stop("-newkeyout not given, nowhere to save centrally generated key");
                }
                self.wish(parts, key, proof, central).map(Task::Enroll)
            }
        }
    }
    /// Say which options have nothing to do here.
    fn unused(&self, parts: &Parts) {
        let (own, talk, kind) = (self.own, self.talk, self.kind);
        let ignored = |options: &[&str], what: &str| {
            for option in options.iter().filter(|own_| own.has(own_)) {
                talk.warn(&format!("-{option} option is ignored {what}"));
            }
        };
        let asks = own.text("infotype").filter(|_| kind == Kind::GENM);
        let asks = asks.as_deref();
        if kind != Kind::GENM {
            ignored(&["infotype"], "for commands other than 'genm'");
        }
        if asks != Some("rootCaCert") {
            let options = ["oldwithold", "newwithnew", "newwithold", "oldwithnew"];
            let what = "unless -cmd 'genm' and -infotype rootCaCert is given";
            ignored(&options, what);
        }
        if asks != Some("certReqTemplate") {
            let what = "unless -cmd 'genm' and -infotype 'certReqTemplate' is given";
            ignored(&["template", "keyspec"], what);
        }
        let new = "for commands other than 'ir', 'cr', and 'kur'";
        if !enrolls(kind) {
            // Without another name for the sender the subject is that name.
            if own.has("ref") || parts.certificate.is_some() {
                let what = format!("{new} since sender is taken from -ref or -cert");
                ignored(&["subject"], &what);
            }
            if kind != Kind::RR {
                ignored(&["issuer"], &format!("{new} and 'rr'"));
            }
            let options = [
                "reqexts",
                "san_nodefault",
                "sans",
                "policies",
                "policy_oids",
                "centralkeygen",
                "newkeyout",
            ];
            ignored(&options, new);
        }
        if matches!(kind, Kind::RR | Kind::GENM) {
            let options = ["implicit_confirm", "disable_confirm", "certout", "chainout"];
            ignored(&options, &format!("{new}, and 'p10cr'"));
        }
        if kind != Kind::RR && own.has("serial") {
            talk.warn("Ignoring -serial for command other than 'rr'");
        }
        if !enrolls(kind) {
            let what = "for 'p10cr', 'rr', and 'genm' commands";
            ignored(&["newkey", "days", "popo", "out_trusted"], what);
        }
        if kind == Kind::GENM {
            ignored(&["csr", "oldcert"], "for 'genm' command");
        }
        if enrolls(kind) && own.has("san_nodefault") && own.has("sans") {
            talk.warn("-san_nodefault has no effect when -sans is used");
        }
        if enrolls(kind) && own.has("policy_oids_critical") && !own.has("policy_oids") {
            talk.warn("-policy_oids_critical has no effect unless -policy_oids is given");
        }
        if let (Kind::KUR, Some(subject)) = (kind, own.text("subject")) {
            let old = own.text("oldcert").or(own.text("cert"));
            if let Some(old) = old {
                talk.warn(&format!(
                    "given -subject '{subject}' overrides the subject of '{old}' for KUR"
                ));
            }
        }
    }
    fn wish(
        &self,
        parts: &Parts,
        key: Option<&Private>,
        proof: i64,
        central: bool,
    ) -> Result<Wish> {
        let own = self.own;
        let known = parts.old.as_ref().or(parts.certificate.as_ref());
        let known = known.and_then(|raw| View::read(raw));
        let asked = parts.request.and_then(Request::read);
        if self.kind == Kind::KUR && known.is_none() && asked.is_none() {
            return stop("missing -oldcert for certificate to be updated and no -csr given");
        }
        let (mut info, mut mine) = (None, None);
        if let Some(path) = own.value("newkey") {
            let what = "private key for cert to be enrolled";
            let password = password(own, "newkeypass", what)?;
            let form = own.told_form("keyform");
            let found = keys::first_private(Some(path), form, password.as_ref());
            match found.ok().and_then(Result::ok).flatten() {
                Some(own) => {
                    info = Some(own.public());
                    mine = Some(own);
                }
                None => {
                    let what = "private key or fallback public key for cert to be enrolled";
                    info = Some(keys::public(Some(path), form, password.as_ref(), what)?);
                }
            }
        }
        let copy = |key: &Private| key.info().and_then(|own| Private::der(&own));
        if info.is_none() && asked.is_some() && !central && proof > 0 {
            return stop(
                "no -newkey option given with private key for POPO, -csr option provides just \
                 public key, and -key option superseded by -csr",
            );
        }
        let info = info
            .or(asked.as_ref().map(|own| own.info.to_vec()))
            .or(known.as_ref().map(|own| own.info.to_vec()))
            .or(key.map(Private::public))
            .or_else(|| self.key_of_file());
        let info = match info {
            Some(own) => own,
            // Then the server says what kind of key it is.
            None if central => Vec::new(),
            None => return stop("missing -newkey (or -key) to be certified and no -csr given"),
        };
        if mine.is_none() {
            let fits = |key: &&Private| key.public() == keys::formed(&info, false);
            mine = key.filter(fits).and_then(copy);
        }
        if proof == 1 && !central && mine.is_none() {
            let why = match key {
                Some(_) => "key values mismatch",
                None => "missing private key for popo",
            };
            return stop(format_args!("{why}\nCMP error: error creating certreq"));
        }
        let (mut extensions, is_named, by_us) =
            self.extensions(asked.as_ref(), known.as_ref(), &info)?;
        // Other names that the options give take the place of a subject that they do not.
        let takes = self.kind == Kind::KUR || !is_named;
        let set = |own: &Option<Vec<u8>>| own.clone().map(|own| (own != EMPTY).then_some(own));
        let subject = match (set(&parts.subject), &asked, &known) {
            (Some(own), ..) => own,
            (None, Some(own), _) => Some(own.subject.to_vec()),
            (None, None, Some(own)) if takes => Some(own.subject.to_vec()),
            _ => None,
        };
        if subject.is_none() && by_us {
            // Then these are all that names the holder (RFC 5280 section 4.2.1.6).
            let mut all = extensions.iter_mut();
            if let Some(own) = all.find(|own| own.oid == ext::oid(17)) {
                own.critical = true;
            }
        }
        let issuer = match (set(&parts.issuer), &known) {
            (Some(own), _) => own,
            (None, Some(own)) => Some(own.issuer.to_vec()),
            _ => None,
        };
        let inside = Der(&info).read(48).unwrap_or_default();
        // Without a key the algorithm stands ahead of no bits (RFC 9483 section 4.1.6).
        let empty = match (central, Der(inside).element(48)) {
            (true, Some((algorithm, _))) => Some([algorithm, &[3, 1, 0]].concat()),
            _ => None,
        };
        let extensions = ext::der(&extensions);
        let template = Template {
            serial: None,
            issuer: issuer.as_deref(),
            subject: subject.as_deref(),
            key: Some(empty.as_deref().unwrap_or(inside)).filter(|own| !own.is_empty()),
            extensions: Der(&extensions).read(48).unwrap_or_default(),
        };
        let times = match own.number("days") {
            None | Some(0) => None,
            Some(days) => {
                let now = make::now();
                let until = days
                    .checked_mul(make::DAY)
                    .and_then(|own| now.checked_add(own));
                let Some(until) = until.filter(|own| *own < 253_402_300_800) else {
                    return stop("the validity ends behind the year 9999");
                };
                Some((now, until))
            }
        };
        let controls = match (self.kind, &known) {
            (Kind::KUR, Some(own)) => {
                let id = sequence(&[&cmp::general(own.issuer), &value(2, own.serial)]);
                sequence(&[&sequence(&[&value(6, cmp::OLD), &id])])
            }
            _ => Vec::new(),
        };
        let request = sequence(&[&der::integer(&[0]), &template.der(times), &controls]);
        Ok(Wish {
            info,
            key: mine,
            proof: if central { -1 } else { proof },
            central,
            request,
        })
    }
    /// The key in the first request of -reqin, where nothing else names one.
    fn key_of_file(&self) -> Option<Vec<u8>> {
        let path = super::paths(self.own, "reqin").into_iter().next()?;
        let raw = crate::files::read_most(Some(path.as_ref()), crate::web::BODY as u64).ok()?;
        let own = cmp::Message::read(&raw)?;
        let own = cmp::wanted(&own.body)?.template.key?;
        Some(value(48, own))
    }
    /// The extensions to ask for, whether the options give other names among them, and whether
    /// those names are not from a section or a request.
    fn extensions(
        &self,
        asked: Option<&Request>,
        known: Option<&View>,
        info: &[u8],
    ) -> Result<(Vec<ext::Own>, bool, bool)> {
        let own = self.own;
        let names = ext::oid(17);
        let mut all = Vec::new();
        if let Some(asked) = asked {
            let more = asked.extensions().unwrap_or_default();
            all.extend(more.iter().map(ext::Own::of));
        }
        let context = Context {
            info,
            ..Context::trial(self.config, false)
        };
        let section = |option: &str, what: &str| {
            let Some(name) = own.text(option) else {
                return Ok(Vec::new());
            };
            context.section(&name).or_else(|why| {
                stop(format_args!(
                    "cannot load {what} extension section '{name}'\n{why}"
                ))
            })
        };
        for more in section("reqexts", "certificate request")? {
            ext::add(&mut all, Some(more));
        }
        if own.has("policies") && own.has("policy_oids") {
            return stop("cannot have policies both via -policies and via -policy_oids");
        }
        for more in section("policies", "policy cert request")? {
            ext::add(&mut all, Some(more));
        }
        if let Some(text) = own.text("policy_oids") {
            let mut list = Vec::new();
            for word in words(&text) {
                let raw = named(word).filter(|_| word.starts_with(|c: char| c.is_ascii_digit()));
                let Some(raw) = raw else {
                    return stop(format_args!("Invalid -policy_oids arg '{word}'"));
                };
                self.is_unknown(&raw, word, "Unknown -policy_oids arg");
                list.extend(sequence(&[&value(6, &raw)]));
            }
            let critical = own.has("policy_oids_critical");
            let own = ext::Own::new(&ext::oid(32), critical, value(48, &list));
            ext::add(&mut all, Some(own));
        }
        let text = own.text("sans").unwrap_or_default();
        let mut list = words(&text);
        let critical = list.contains(&"critical");
        list.retain(|own| *own != "critical");
        let is_there = all.iter().any(|own| own.oid == names);
        let is_named = !list.is_empty() || (is_there && own.has("reqexts"));
        if !list.is_empty() {
            if is_there && own.has("reqexts") {
                return stop(
                    "Cannot have Subject Alternative Names both via -reqexts and via -sans",
                );
            }
            let one = |word: &&str| {
                if let Ok(own) = word.parse::<std::net::IpAddr>() {
                    let raw = match own {
                        std::net::IpAddr::V4(own) => own.octets().to_vec(),
                        std::net::IpAddr::V6(own) => own.octets().to_vec(),
                    };
                    return value(0x87, &raw);
                }
                let tag = match () {
                    () if word.contains('@') => 0x81,
                    () if word.contains(':') => 0x86,
                    () => 0x82,
                };
                value(tag, word.as_bytes())
            };
            if !text.is_ascii() {
                return stop("a name of -sans has a character that is not in ASCII");
            }
            let list: Vec<_> = list.iter().map(one).collect();
            let own = ext::Own::new(&names, critical, value(48, &list.concat()));
            ext::add(&mut all, Some(own));
        } else if !is_there && !own.has("san_nodefault") {
            let theirs = known.and_then(|own| own.extension(17));
            if let Some(own) = theirs {
                all.insert(0, ext::Own::new(&names, critical, own.to_vec()));
            }
        }
        Ok((all, is_named, !list.is_empty() || !is_there))
    }
    /// RevDetails (RFC 9810 section 5.3.9).
    fn revocation(&self, parts: &Parts, reason: i64) -> Result<Vec<u8>> {
        let own = self.own;
        let number = match own.text("serial") {
            None => None,
            Some(text) => match make::given_serial(&text) {
                Some(own) => Some(own),
                None => return stop(format_args!("cannot read serial number: '{text}'")),
            },
        };
        let old = parts.old.as_ref().and_then(|raw| View::read(raw));
        let asked = parts.request.and_then(Request::read);
        let mut template = Template::default();
        match (&parts.issuer, &number) {
            (Some(issuer), Some(serial)) => {
                for option in ["oldcert", "csr"].into_iter().filter(|own_| own.has(own_)) {
                    self.talk.warn(&format!(
                        "Ignoring -{option} since -issuer and -serial is given for command 'rr'"
                    ));
                }
                (template.issuer, template.serial) = (Some(&issuer[..]), Some(&serial[..]));
            }
            (None, None) => {
                match (&old, &asked) {
                    (Some(own), _) => {
                        if asked.is_some() {
                            let what = "ignoring -csr since certificate to be revoked is given";
                            self.talk.warn(what);
                        }
                        (template.issuer, template.serial) = (Some(own.issuer), Some(own.serial));
                    }
                    (None, Some(own)) => {
                        template.subject = Some(own.subject);
                        template.key = Der(own.info).read(48);
                    }
                    (None, None) => return stop(
                        "missing -oldcert or -issuer and -serial for certificate to be revoked \
                         and no -csr given",
                    ),
                }
            }
            _ => return stop("Must give both -issuer and -serial options or neither"),
        }
        let details = match u8::try_from(reason) {
            Ok(own) => ext::der(&[ext::Own::new(&ext::oid(21), false, vec![10, 1, own])]),
            Err(_) => Vec::new(),
        };
        Ok(sequence(&[&sequence(&[&template.der(None), &details])]))
    }
    /// What `genm` asks.
    fn question(&self) -> Result<Infos> {
        let own = self.own;
        let Some(name) = own.text("infotype") else {
            self.talk.warn("no -infotype option given for genm");
            return Ok(Vec::new());
        };
        let raw = named(&format!("id-it-{name}"));
        let Some(raw) = raw.filter(|raw| raw.len() == info(0).len()) else {
            return stop("unknown OID name in -infotype option");
        };
        let needs = |option: &str| match own.has(option) {
            true => Ok(()),
            false => stop(format_args!(
                "Missing -{option} option for -infotype {name}"
            )),
        };
        let what = match raw.last().copied() {
            Some(cmp::CA_CERTIFICATES) => {
                needs("cacertsout")?;
                Vec::new()
            }
            Some(cmp::TEMPLATE) => {
                needs("template")?;
                Vec::new()
            }
            Some(cmp::ROOT) => {
                needs("newwithnew")?;
                let old = one(own, "oldwithold", "OldWithOld certificate")?;
                if old.is_none() {
                    self.talk.warn(
                        "No -oldwithold given, will use all certs given with -trusted as trust \
                         anchors for verifying the newWithNew cert",
                    );
                }
                old.unwrap_or_default()
            }
            Some(cmp::LIST_STATUS) => {
                needs("crlout")?;
                self.status_of_list()?
            }
            _ => {
                self.talk.warn(&format!(
                    "No specific support for -infotype {name} available"
                ));
                Vec::new()
            }
        };
        Ok(vec![(raw, what)])
    }
    /// CRLStatusList (RFC 9810 section 5.3.19.17) with one source.
    fn status_of_list(&self) -> Result<Vec<u8>> {
        let own = self.own;
        let raw = match own.value("oldcrl") {
            None => None,
            Some(path) => crl::lists(Some(path), None, "CRL to be updated", false)?.pop(),
        };
        let old = raw.as_deref().and_then(Listing::read);
        let certificate = one(own, "crlcert", "certificate for CRL issuer data")?;
        let view = certificate.as_deref().and_then(View::read);
        let (points, issuer) = match (&view, &old) {
            (Some(own), _) => (own.extension(31), own.issuer),
            (None, Some(own)) => {
                let mut all = own.extensions.iter();
                let point = all.find(|own| own.oid == ext::oid(28));
                (point.map(|own| own.value), own.issuer)
            }
            _ => return stop("Missing -oldcrl and no -crlcert given for -infotype crlStatusList"),
        };
        // DistributionPointName of the first point, or of the list itself.
        let point = points.and_then(|raw| {
            let mut own = Der::sequence(raw)?;
            if view.is_some() {
                own = own.seq()?;
            }
            let own = own.read(0xa0)?;
            matches!(own.first(), Some(0xa0 | 0xa1)).then(|| value(0xa0, own))
        });
        let source = point.unwrap_or_else(|| value(0xa1, &sequence(&[&cmp::general(issuer)])));
        let from = old.map(|own| own.from).unwrap_or_default();
        Ok(sequence(&[&sequence(&[&source, from])]))
    }
}
/// What was read that several things come from.
struct Parts<'a> {
    subject: Option<Vec<u8>>,
    issuer: Option<Vec<u8>>,
    old: Option<Vec<u8>>,
    certificate: Option<Vec<u8>>,
    request: Option<&'a [u8]>,
}
impl Wish {
    /// CertReqMessages with the proof, or the request of the older kind.
    pub fn body(&self, party: &Party, kind: Kind) -> Result<Vec<u8>> {
        if kind == Kind::P10CR {
            return Ok(self.request.clone());
        }
        let proof = match self.proof {
            _ if self.central => Vec::new(),
            0 => vec![0x80, 0],
            2 => value(0xa2, &[0x81, 1, 0]),
            _ => {
                let key = self.key.as_ref().ok_or(fault(""))?;
                let how = make::How {
                    digest: Some(party.digest),
                    ..make::How::default()
                };
                let scheme = how.scheme(key)?;
                let algorithm = keys::algorithm(key, &how)?;
                let signature = keys::sign(key, algorithm, &self.request)?;
                let bits = value(3, &[&[0], &signature[..]].concat());
                value(0xa1, &[scheme, bits].concat())
            }
        };
        Ok(sequence(&[&sequence(&[&self.request, &proof])]))
    }
}
