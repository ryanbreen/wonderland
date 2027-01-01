//! The client's half of ACME (RFC 8555), with the times to renew of RFC 9773.
use crate::cert::Certificate;
use crate::keys::Signer;
use crate::web::{Answer, Web};
use crate::{clock, stop, talk::Talk, Failure};
use bu_cipher::pem;
use bu_json::Json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How often a request that the server turned down for its nonce is sent.
const TRIES: usize = 3;
/// A server that asks for no more patience than this gets it.
const SHORT: Duration = Duration::from_secs(60);

/// Why a server did not do what it was asked (RFC 8555 section 6.7).
#[derive(Clone, Debug, Default)]
pub struct Problem {
    pub status: u16,
    /// The kind without its prefix, such as "rateLimited".
    pub kind: String,
    pub detail: String,
    /// What it says about each name.
    pub parts: Vec<(String, String)>,
    /// How long to wait before the next try.
    pub wait: Option<Duration>,
}
impl Problem {
    fn read(answer: &Answer) -> Self {
        let json = Json::parse(&String::from_utf8_lossy(&answer.body)).unwrap_or(Json::Null);
        let mut problem = Self::from(&json);
        if problem.detail.is_empty() {
            problem.detail = format!("The server answered with status {}", answer.status);
        }
        problem.status = answer.status;
        problem.wait = wait(answer);
        problem
    }
    fn from(json: &Json) -> Self {
        let kind = text(json, "type").unwrap_or_default();
        let kind = kind.rsplit(':').next().unwrap_or_default().to_string();
        let mut detail = text(json, "detail").unwrap_or_default();
        if detail.is_empty() {
            detail = text(json, "title").unwrap_or_default();
        }
        let parts = list(json, "subproblems").iter().map(|part| {
            let name = at(part, "identifier").and_then(|name| text(name, "value"));
            (
                name.unwrap_or_default(),
                text(part, "detail").unwrap_or_default(),
            )
        });
        Self {
            status: 0,
            kind,
            detail: clean(&detail),
            parts: parts
                .map(|(name, detail)| (clean(&name), clean(&detail)))
                .collect(),
            wait: None,
        }
    }
    /// The problem, and what to do about it.
    pub fn text(&self) -> String {
        let mut out = self.detail.clone();
        for (name, detail) in &self.parts {
            // The first line often has the only one already.
            if !detail.is_empty() && !out.contains(detail.as_str()) {
                out += &format!("\n  {name}: {detail}");
            }
        }
        if let Some(wait) = self.wait.filter(|wait| !wait.is_zero()) {
            let time = clock::format(
                clock::now() + wait.as_secs() as i64,
                "%Y-%m-%d %H:%M:%S UTC",
            );
            out += &format!(
                "\nTry again after {time}, which is in {}.",
                clock::length(wait)
            );
        }
        let hint = match self.kind.as_str() {
            "rateLimited" => {
                "The server limits how many certificates, orders, and failed challenges it takes \
                 in a time. Try things with --dry-run, which has limits of its own."
            }
            "caa" => {
                "The CAA records of the domain do not let this authority make certificates for \
                 it. Add one that names the authority."
            }
            "dns" => {
                "Check that the name has an A or AAAA record with the address of this machine."
            }
            "rejectedIdentifier" => {
                "The authority makes no certificates for such a name. It has to be a public name \
                 that you control."
            }
            "externalAccountRequired" => {
                "This authority wants you to have an account with it first. Give the identifier \
                 and the key that it gave you with --eab-kid and --eab-hmac-key."
            }
            "userActionRequired" => {
                "The terms of the authority have changed, or it wants something else from you: \
                 see its web site."
            }
            "badCSR" => "The authority does not take such a request, or such a key.",
            "serverInternal" => "The trouble is with the server. Try again later.",
            _ => return out,
        };
        out + "\n" + hint
    }
}
/// Text from a server without what a terminal would act on.
pub fn clean(text: &str) -> String {
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    text.chars().map(plain).collect()
}
fn wait(answer: &Answer) -> Option<Duration> {
    let value = answer.header("Retry-After")?;
    let seconds = match value.trim().parse::<u64>() {
        Ok(seconds) => seconds,
        Err(_) => {
            let time = bu_http::date::parse(value.as_bytes())?;
            u64::try_from(time - clock::now()).unwrap_or(0)
        }
    };
    Some(Duration::from_secs(seconds.min(366 * 86400)))
}

pub fn at<'a>(json: &'a Json, name: &str) -> Option<&'a Json> {
    match json {
        Json::Object(fields) => fields.get(name),
        _ => None,
    }
}
pub fn text(json: &Json, name: &str) -> Option<String> {
    match at(json, name) {
        Some(Json::String(text)) => Some(text.clone()),
        _ => None,
    }
}
pub fn list<'a>(json: &'a Json, name: &str) -> &'a [Json] {
    match at(json, name) {
        Some(Json::Array(items)) => items,
        _ => &[],
    }
}
fn read(answer: &Answer) -> Result<Json, Failure> {
    Json::parse(&String::from_utf8_lossy(&answer.body))
        .map_err(|error| Failure::Unexpected(format!("The server's answer is no JSON: {error}")))
}

pub struct Directory {
    json: Json,
    pub terms: Option<String>,
    /// Whether an account has to belong to one that the authority knows.
    pub external: bool,
    pub profiles: BTreeMap<String, String>,
}
impl Directory {
    /// Whether the server says when to renew.
    pub fn renews(&self) -> bool {
        text(&self.json, "renewalInfo").is_some()
    }
    fn url(&self, name: &str) -> Result<String, Failure> {
        text(&self.json, name).ok_or_else(|| {
            Failure::Unexpected(format!("The server's directory has no address for {name}"))
        })
    }
}

#[derive(Debug)]
pub struct Order {
    pub url: String,
    pub status: String,
    pub authorizations: Vec<String>,
    finalize: String,
    certificate: Option<String>,
    problem: Option<Problem>,
}
#[derive(Debug)]
pub struct Authorization {
    pub url: String,
    pub name: String,
    pub status: String,
    pub challenges: Vec<Challenge>,
}
#[derive(Debug)]
pub struct Challenge {
    pub url: String,
    pub kind: String,
    pub token: String,
    pub problem: Option<Problem>,
}

pub struct Acme<'a> {
    pub web: Web<'a>,
    talk: &'a Talk,
    pub directory: Directory,
    pub signer: Option<Signer>,
    /// The address of the account.
    pub account: Option<String>,
    nonce: Option<String>,
}
impl<'a> Acme<'a> {
    pub fn new(talk: &'a Talk, mut web: Web<'a>, server: &str) -> Result<Self, Failure> {
        let answer = web.ask("GET", server, None)?;
        if answer.status != 200 {
            return Err(Failure::Server(Box::new(Problem::read(&answer))));
        }
        let json = read(&answer)?;
        let meta = at(&json, "meta").cloned().unwrap_or(Json::Null);
        let mut profiles = BTreeMap::new();
        if let Some(Json::Object(own)) = at(&meta, "profiles") {
            for (name, about) in own {
                if let Json::String(about) = about {
                    profiles.insert(name.clone(), about.clone());
                }
            }
        }
        let directory = Directory {
            terms: text(&meta, "termsOfService").map(|terms| clean(&terms)),
            external: matches!(at(&meta, "externalAccountRequired"), Some(Json::Bool(true))),
            profiles,
            json,
        };
        Ok(Self {
            web,
            talk,
            directory,
            signer: None,
            account: None,
            nonce: None,
        })
    }

    fn fresh_nonce(&mut self) -> Result<String, Failure> {
        if let Some(nonce) = self.nonce.take() {
            return Ok(nonce);
        }
        let url = self.directory.url("newNonce")?;
        let answer = self.web.ask("HEAD", &url, None)?;
        if answer.status / 100 != 2 {
            return Err(Failure::Server(Box::new(Problem::read(&answer))));
        }
        nonce(&answer).ok_or_else(|| Failure::Unexpected("The server gave no nonce".into()))
    }
    /// Send a signed request. No payload reads what is there (section 6.3).
    fn post(&mut self, url: &str, payload: Option<&Json>) -> Result<Answer, Failure> {
        self.post_as(url, payload, None)
    }
    /// The same, signed with another key than the account's.
    fn post_as(
        &mut self,
        url: &str,
        payload: Option<&Json>,
        other: Option<&Signer>,
    ) -> Result<Answer, Failure> {
        let payload = payload.map(Json::to_string).unwrap_or_default();
        self.talk.debug(&format!("JWS payload:\n{payload}"));
        let (mut nonces, mut waits) = (0, 0);
        loop {
            let nonce_used = self.fresh_nonce()?;
            let (signer, kid) = match other {
                Some(other) => (other, None),
                None => (
                    self.signer.as_ref().ok_or(Failure::Told)?,
                    self.account.as_deref(),
                ),
            };
            let body = signer
                .sign(kid, &nonce_used, url, &payload)
                .map_err(|error| Failure::io("signature", &error))?;
            let answer = self.web.ask("POST", url, Some(&body))?;
            self.nonce = nonce(&answer);
            if answer.status / 100 == 2 {
                return Ok(answer);
            }
            let problem = Problem::read(&answer);
            // A nonce can grow old at any time (section 6.5).
            if problem.kind == "badNonce" && nonces + 1 < TRIES {
                nonces += 1;
                continue;
            }
            // A busy server says so and when to come back.
            let short = problem.wait.filter(|wait| *wait <= SHORT);
            if let (503, Some(wait), 0..=2) = (answer.status, short, waits) {
                waits += 1;
                self.talk.info(&format!(
                    "The server is busy. Trying again in {}.",
                    clock::length(wait)
                ));
                stop::sleep(wait.max(Duration::from_secs(1)))?;
                continue;
            }
            return Err(Failure::Server(Box::new(problem)));
        }
    }

    /// Make an account, or find the one that has this key. The result is its address.
    pub fn register(
        &mut self,
        contacts: &[String],
        agreed: bool,
        external: Option<(&str, &[u8])>,
    ) -> Result<String, Failure> {
        let url = self.directory.url("newAccount")?;
        let mut fields = BTreeMap::new();
        if !contacts.is_empty() {
            fields.insert("contact".into(), mailto(contacts));
        }
        if agreed {
            fields.insert("termsOfServiceAgreed".into(), Json::Bool(true));
        }
        if let Some((kid, secret)) = external {
            let signer = self.signer.as_ref().ok_or(Failure::Told)?;
            let proof = crate::keys::bind(signer, kid, secret, &url).ok_or(Failure::Told)?;
            fields.insert("externalAccountBinding".into(), proof);
        }
        let answer = self.post(&url, Some(&Json::Object(fields)))?;
        let place = answer.header("Location");
        let place = place.ok_or_else(|| {
            Failure::Unexpected("The server gave no address for the account".into())
        })?;
        self.account = Some(place.clone());
        Ok(place)
    }
    fn own(&self) -> Result<String, Failure> {
        self.account.clone().ok_or(Failure::Told)
    }
    pub fn set_contacts(&mut self, contacts: &[String]) -> Result<(), Failure> {
        let own = self.own()?;
        self.post(&own, Some(&Json::object([("contact", mailto(contacts))])))?;
        Ok(())
    }
    /// The addresses that the server has.
    pub fn contacts(&mut self) -> Result<Vec<String>, Failure> {
        let own = self.own()?;
        let json = read(&self.post(&own, None)?)?;
        let words = list(&json, "contact")
            .iter()
            .filter_map(|contact| match contact {
                Json::String(contact) => {
                    Some(clean(contact.strip_prefix("mailto:").unwrap_or(contact)))
                }
                _ => None,
            });
        Ok(words.collect())
    }
    /// End the account, or an authorization, for good.
    pub fn deactivate(&mut self, url: &str) -> Result<(), Failure> {
        self.post(url, Some(&Json::object([("status", "deactivated".into())])))?;
        Ok(())
    }

    pub fn order(
        &mut self,
        names: &[String],
        profile: Option<&str>,
        replaces: Option<&str>,
    ) -> Result<Order, Failure> {
        let url = self.directory.url("newOrder")?;
        let names = names
            .iter()
            .map(|name| Json::object([("type", "dns".into()), ("value", name.as_str().into())]));
        let mut fields = BTreeMap::from([("identifiers".into(), Json::Array(names.collect()))]);
        if let Some(profile) = profile {
            fields.insert("profile".into(), profile.into());
        }
        if let Some(replaces) = replaces {
            fields.insert("replaces".into(), replaces.into());
        }
        let answer = self.post(&url, Some(&Json::Object(fields.clone())));
        let answer = match answer {
            // The hint is of use only once, and only to a server that knows it (RFC 9773
            // section 5).
            Err(Failure::Server(problem)) if replaces.is_some() => {
                self.talk.debug(&format!(
                    "Ordering without \"replaces\": {}",
                    problem.detail
                ));
                fields.remove("replaces");
                self.post(&url, Some(&Json::Object(fields)))?
            }
            answer => answer?,
        };
        let place = answer.header("Location");
        let place = place.ok_or_else(|| {
            Failure::Unexpected("The server gave no address for the order".into())
        })?;
        order(&read(&answer)?, place)
    }
    pub fn authorization(
        &mut self,
        url: &str,
    ) -> Result<(Authorization, Option<Duration>), Failure> {
        let answer = self.post(url, None)?;
        let json = read(&answer)?;
        let name = at(&json, "identifier").and_then(|name| text(name, "value"));
        let star = matches!(at(&json, "wildcard"), Some(Json::Bool(true)));
        let name = clean(&name.unwrap_or_default());
        let challenges = list(&json, "challenges").iter().map(|own| Challenge {
            url: text(own, "url").unwrap_or_default(),
            kind: text(own, "type").unwrap_or_default(),
            token: text(own, "token").unwrap_or_default(),
            problem: at(own, "error").map(Problem::from),
        });
        let found = Authorization {
            url: url.into(),
            name: if star { format!("*.{name}") } else { name },
            status: text(&json, "status").unwrap_or_default(),
            challenges: challenges.collect(),
        };
        Ok((found, wait(&answer)))
    }
    /// Tell the server that the answer to a challenge is in place.
    pub fn ready(&mut self, challenge: &Challenge) -> Result<(), Failure> {
        self.post(&challenge.url, Some(&Json::object([])))?;
        Ok(())
    }
    /// Ask for the certificate, and wait until it is there. The result is its address.
    pub fn finish(&mut self, order: Order, csr: &[u8], end: Instant) -> Result<String, Failure> {
        let place = order.url;
        let csr = Json::object([("csr", pem::encode_url(csr).into())]);
        let mut answer = self.post(&order.finalize, Some(&csr))?;
        let mut pace = Pace::new();
        loop {
            let now = self::order(&read(&answer)?, place.clone())?;
            match (now.status.as_str(), now.certificate) {
                ("valid", Some(certificate)) => return Ok(certificate),
                ("invalid", _) => {
                    let problem = now.problem.unwrap_or_else(|| Problem {
                        detail: "The server gave the order up".into(),
                        ..Problem::default()
                    });
                    return Err(Failure::Server(Box::new(problem)));
                }
                _ => pace.wait(
                    wait(&answer),
                    end,
                    "The server did not make the certificate in time",
                )?,
            }
            answer = self.post(&place, None)?;
        }
    }
    /// A certificate with its chain, and the addresses of its other chains.
    pub fn certificate(&mut self, url: &str) -> Result<(String, Vec<String>), Failure> {
        let answer = self.post(url, None)?;
        let others = answer.links("alternate");
        let chain = String::from_utf8(answer.body)
            .map_err(|_| Failure::Unexpected("The server's certificate is no text".into()))?;
        Ok((chain, others))
    }
    /// End a certificate before its time. Its own key can sign that, in place of the
    /// account's (section 7.6).
    pub fn revoke(
        &mut self,
        raw: &[u8],
        reason: usize,
        key: Option<&Signer>,
    ) -> Result<(), Failure> {
        let url = self.directory.url("revokeCert")?;
        let fields = Json::object([
            ("certificate", pem::encode_url(raw).into()),
            ("reason", Json::number(reason)),
        ]);
        self.post_as(&url, Some(&fields), key)?;
        Ok(())
    }

    /// When the server would like this certificate to be renewed (RFC 9773 section 4), in
    /// seconds since 1970. None if it does not say.
    pub fn window(&mut self, certificate: &Certificate) -> Result<Option<(i64, i64)>, Failure> {
        let (Ok(url), Some(own)) = (self.directory.url("renewalInfo"), certificate.identifier())
        else {
            return Ok(None);
        };
        let answer = self
            .web
            .ask("GET", &format!("{}/{own}", url.trim_end_matches('/')), None)?;
        if answer.status != 200 {
            return Err(Failure::Server(Box::new(Problem::read(&answer))));
        }
        let json = read(&answer)?;
        let window = at(&json, "suggestedWindow");
        let time = |name: &str| clock::parse(&text(window?, name)?);
        if let Some(page) = text(&json, "explanationURL") {
            self.talk.info(&format!(
                "The server explains its time to renew at {}",
                clean(&page)
            ));
        }
        let (Some(start), Some(end)) = (time("start"), time("end")) else {
            return Ok(None);
        };
        Ok((start < end).then_some((start, end)))
    }
}
fn nonce(answer: &Answer) -> Option<String> {
    let digits = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let nonce = answer.header("Replay-Nonce")?;
    (!nonce.is_empty() && nonce.chars().all(digits)).then_some(nonce)
}
fn mailto(contacts: &[String]) -> Json {
    Json::Array(
        contacts
            .iter()
            .map(|own| format!("mailto:{own}").into())
            .collect(),
    )
}
fn order(json: &Json, url: String) -> Result<Order, Failure> {
    let own = list(json, "authorizations")
        .iter()
        .filter_map(|url| match url {
            Json::String(url) => Some(url.clone()),
            _ => None,
        });
    let finalize = text(json, "finalize");
    Ok(Order {
        url,
        status: text(json, "status").unwrap_or_default(),
        authorizations: own.collect(),
        finalize: finalize
            .ok_or_else(|| Failure::Unexpected("The server's order is no order".into()))?,
        certificate: text(json, "certificate"),
        problem: at(json, "error").map(Problem::from),
    })
}

/// How long to wait between two looks at something that the server works on.
pub struct Pace(Duration);
impl Pace {
    pub fn new() -> Self {
        Self(Duration::from_millis(250))
    }
    /// `asked` is what the server wants. If that is more than what is left, there is one more
    /// look at the end.
    pub fn wait(
        &mut self,
        asked: Option<Duration>,
        end: Instant,
        late: &str,
    ) -> Result<(), Failure> {
        let left = end.saturating_duration_since(Instant::now());
        let time = asked.unwrap_or(self.0).max(Duration::from_millis(250));
        if left.is_zero() {
            return Err(Failure::Unexpected(late.into()));
        }
        self.0 = (self.0 * 2).min(Duration::from_secs(5));
        stop::sleep(time.min(left))
    }
}
