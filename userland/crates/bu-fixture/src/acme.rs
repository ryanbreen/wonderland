//! A small authority with the protocol of RFC 8555, over HTTP without TLS. It checks each
//! signature, nonce, and address that a client sends, and issues certificates with the
//! public key of the TLS fixture. All of its dates are fixed.
//!
//! The first word of a name says what happens to it: `sure` needs no challenge, `old`
//! gives a certificate that ended long ago, `stale` refuses the first nonce, `limit` has
//! had too many certificates, `never` is not served here, `slow` takes a while, and `brief`
//! gives an answer that ends too early. The client has to prove any other with http-01 or with
//! dns-01, and a wildcard with dns-01.
use bu_cipher::{
    der::{sequence, value, Der},
    hash, pem,
    private::Private,
    signature::{Algorithm, Key},
};
use bu_json::Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    sync::Mutex,
    time::Duration,
};

/// The modulus of the key of the account in the fixtures of waxseal's suite. Its private
/// parts stand there too, so it is nobody's secret.
const KNOWN: &str = concat!(
    "npxeNbGbO1gP7kI_6PgFlITHkt-uFxsJhKLWekzhiOaqtRzvGURWFVgA63__GxGsqvgJn8yTEe4OBs0U",
    "3FFNAqqnUJkVpo_57pyNQ6y2loERNhzwAO9_SxOVS7LwfuxsPDqKS92yZ_Z4BRAAY5S0FxUQ0k8GTIoP",
    "9iZVTaqh0klYetBEJTbVxCTnTSX4DteOv-uFzcu4bmj2IquhJFBeiYjTCjiyxSdh64z51vs-ICu-E7oc",
    "6eC9OtSTZjqvVm0BNkPvtzLql1-F_Wn1sOT4WGlCbcTAUzmulVbqr-JWhdQegzY4knxLDGlHiHWdzj52",
    "axVKCATYb6QSL98LP_GBgQ",
);

/// Gives what a host has at a path, for a check of http-01.
pub type Fetch = dyn Fn(&str, &str) -> io::Result<Vec<u8>> + Send + Sync;

/// Gives the texts of a name of the DNS, for a check of dns-01.
pub type Lookup = dyn Fn(&str) -> io::Result<Vec<String>> + Send + Sync;

pub struct Authority {
    /// The address of the server, such as http://127.0.0.1:1234.
    base: String,
    fetch: Box<Fetch>,
    lookup: Box<Lookup>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    nonces: BTreeSet<String>,
    given: usize,
    refused: bool,
    /// The modulus of the key of each account, and whether the account is still there.
    accounts: Vec<Account>,
    orders: Vec<Order>,
    proofs: Vec<Proof>,
    /// Certificates in DER, and whether each was revoked.
    issued: Vec<(Vec<u8>, bool)>,
}

struct Account {
    n: String,
    contact: Json,
    valid: bool,
}

struct Order {
    names: Vec<String>,
    proofs: Vec<usize>,
    certificate: Option<usize>,
    polls: usize,
}

struct Proof {
    name: String,
    token: String,
    status: &'static str,
    /// The challenge that the client answered.
    kind: Option<&'static str>,
    error: Option<Json>,
}

struct Request {
    method: String,
    path: String,
    kind: String,
    body: Vec<u8>,
}

struct Answer {
    status: u16,
    fields: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn json(status: u16, body: Json) -> Self {
        let kind = match status {
            200..=299 => "application/json",
            _ => "application/problem+json",
        };
        Self {
            status,
            fields: vec![("Content-Type", kind.into())],
            body: body.to_string().into_bytes(),
        }
    }
    fn with(mut self, name: &'static str, value: String) -> Self {
        self.fields.push((name, value));
        self
    }
}

fn problem(status: u16, kind: &str, detail: &str) -> Answer {
    Answer::json(status, error(status, kind, detail))
}

fn error(status: u16, kind: &str, detail: &str) -> Json {
    Json::object([
        ("type", format!("urn:ietf:params:acme:error:{kind}").into()),
        ("detail", detail.into()),
        ("status", Json::number(status)),
    ])
}

fn get<'a>(json: &'a Json, key: &str) -> Option<&'a Json> {
    match json {
        Json::Object(fields) => fields.get(key),
        _ => None,
    }
}

fn text(json: &Json, key: &str) -> Option<String> {
    match get(json, key)? {
        Json::String(text) => Some(text.clone()),
        _ => None,
    }
}

fn says(json: &Json, key: &str) -> bool {
    matches!(get(json, key), Some(Json::Bool(true)))
}

impl Authority {
    pub fn new(port: u16, fetch: Box<Fetch>, lookup: Box<Lookup>) -> Self {
        let known = Account { n: KNOWN.into(), contact: Json::Array(Vec::new()), valid: true };
        Self {
            base: format!("http://{}:{port}", Ipv4Addr::LOCALHOST),
            fetch,
            lookup,
            state: Mutex::new(State { accounts: vec![known], ..State::default() }),
        }
    }

    /// Answer the requests of one connection.
    pub fn serve(&self, stream: TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut stream = stream;
        while let Some(request) = Request::read(&mut reader)? {
            let answer = self.answer(&request);
            let reason = match answer.status {
                200 => "OK",
                201 => "Created",
                204 => "No Content",
                404 => "Not Found",
                429 => "Too Many Requests",
                _ => "Bad Request",
            };
            let mut head = format!("HTTP/1.1 {} {reason}\r\n", answer.status);
            head += &format!("Replay-Nonce: {}\r\n", self.nonce());
            for (name, value) in &answer.fields {
                head += &format!("{name}: {value}\r\n");
            }
            if answer.status != 204 {
                head += &format!("Content-Length: {}\r\n", answer.body.len());
            }
            let mut out = (head + "\r\n").into_bytes();
            if request.method != "HEAD" {
                out.extend(&answer.body);
            }
            stream.write_all(&out)?;
        }
        Ok(())
    }

    fn nonce(&self) -> String {
        let mut state = self.state.lock().unwrap();
        state.given += 1;
        let nonce = pem::encode_url(&hash(256, &state.given.to_be_bytes())[..16]);
        state.nonces.insert(nonce.clone());
        nonce
    }

    fn at(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn answer(&self, request: &Request) -> Answer {
        let bare = Answer { status: 200, fields: Vec::new(), body: Vec::new() };
        match (&request.method[..], &request.path[..]) {
            ("GET", "/dir") => {
                let at = |path| Json::from(self.at(path));
                let meta = Json::object([("termsOfService", at("/terms"))]);
                Answer::json(
                    200,
                    Json::object([
                        ("newNonce", at("/nonce")),
                        ("newAccount", at("/account")),
                        ("newOrder", at("/order")),
                        ("revokeCert", at("/revoke")),
                        ("keyChange", at("/key")),
                        ("meta", meta),
                    ]),
                )
            }
            ("HEAD", "/nonce") => bare,
            ("GET", "/nonce") => Answer { status: 204, ..bare },
            ("POST", path) => match self.signed(request) {
                Ok((account, n, payload)) => self.post(path, account, &n, &payload),
                Err(answer) => answer,
            },
            _ => problem(404, "malformed", "There is nothing at this address"),
        }
    }

    /// The account that sent a message, the modulus of its key, and the content.
    fn signed(&self, request: &Request) -> Result<(Option<usize>, String, Json), Answer> {
        let bad = |why: &str| problem(400, "malformed", why);
        if request.kind != "application/jose+json" {
            return Err(problem(415, "malformed", "The body is not application/jose+json"));
        }
        let body = std::str::from_utf8(&request.body).ok();
        let body = body.and_then(|body| Json::parse(body).ok());
        let body = body.ok_or_else(|| bad("The body is not JSON"))?;
        let part = |key| text(&body, key).ok_or_else(|| bad("A part of the message is missing"));
        let (header, payload, signature) = (part("protected")?, part("payload")?, part("signature")?);
        let open = |part: &str| {
            let raw = pem::decode_url(part)?;
            Json::parse(std::str::from_utf8(&raw).ok()?).ok()
        };
        let head = open(&header).ok_or_else(|| bad("The header is not JSON"))?;
        if text(&head, "alg").as_deref() != Some("RS256") {
            return Err(problem(400, "badSignatureAlgorithm", "Only RS256 is known here"));
        }
        if text(&head, "url") != Some(self.at(&request.path)) {
            return Err(bad("The header names another address"));
        }
        let mut state = self.state.lock().unwrap();
        let nonce = text(&head, "nonce").unwrap_or_default();
        if !state.nonces.remove(&nonce) {
            return Err(problem(400, "badNonce", "This nonce is not good"));
        }
        let (account, n) = match (get(&head, "jwk"), text(&head, "kid")) {
            (Some(key), None) if matches!(&request.path[..], "/account" | "/revoke") => {
                if text(key, "kty").as_deref() != Some("RSA") {
                    return Err(problem(400, "badPublicKey", "Only RSA keys are known here"));
                }
                let n = text(key, "n").ok_or_else(|| bad("The key has no modulus"))?;
                (state.accounts.iter().position(|account| account.n == n), n)
            }
            (None, Some(kid)) => {
                let found = kid.strip_prefix(&self.at("/account/"));
                let number = found.and_then(|n| n.parse().ok()).and_then(|n: usize| n.checked_sub(1));
                match number.and_then(|at| Some((at, state.accounts.get(at)?))) {
                    Some((at, account)) if account.valid => (Some(at), account.n.clone()),
                    Some(_) => return Err(problem(403, "unauthorized", "This account is closed")),
                    None => {
                        let detail = "No account has this address";
                        return Err(problem(400, "accountDoesNotExist", detail));
                    }
                }
            }
            _ => return Err(bad("The header has to name one key")),
        };
        let modulus = pem::decode_url(&n).unwrap_or_default();
        let signature = pem::decode_url(&signature).unwrap_or_default();
        let message = format!("{header}.{payload}");
        // The exponent of every key that the clients make.
        if !Key::Rsa(&modulus, &[1, 0, 1]).verifies(Algorithm::Pkcs1(256), message.as_bytes(), &signature) {
            return Err(bad("The signature is wrong"));
        }
        let content = if payload.is_empty() { Some(Json::Null) } else { open(&payload) };
        let content = content.ok_or_else(|| bad("The payload is not JSON"))?;
        if let (Some(names), false) = (get(&content, "identifiers"), state.refused) {
            if names.to_string().contains("\"stale.") {
                state.refused = true;
                return Err(problem(400, "badNonce", "This nonce went stale"));
            }
        }
        Ok((account, n, content))
    }

    fn post(&self, path: &str, account: Option<usize>, n: &str, payload: &Json) -> Answer {
        let mut parts = path[1..].splitn(2, '/');
        let kind = parts.next().unwrap_or_default();
        let number = parts.next().and_then(|n| n.parse::<usize>().ok()?.checked_sub(1));
        let mut guard = self.state.lock().unwrap();
        let state = &mut *guard;
        let missing = || problem(404, "malformed", "There is nothing at this address");
        match (kind, number) {
            ("account", None) => self.register(state, account, n, payload),
            ("account", Some(at)) if account == Some(at) => {
                let own = &mut state.accounts[at];
                if text(payload, "status").as_deref() == Some("deactivated") {
                    own.valid = false;
                }
                if let Some(contact) = get(payload, "contact") {
                    own.contact = contact.clone();
                }
                Answer::json(200, own.json())
            }
            ("order", None) => self.order(state, payload),
            ("order", Some(at)) if at < state.orders.len() => {
                state.orders[at].polls += 1;
                let slow = state.orders[at].names[0].starts_with("slow.");
                let answer = self.show(state, at, slow && state.orders[at].polls < 2);
                if slow { answer.with("Retry-After", "1".into()) } else { answer }
            }
            ("authz", Some(at)) if at < state.proofs.len() => {
                if text(payload, "status").as_deref() == Some("deactivated") {
                    state.proofs[at].status = "deactivated";
                }
                Answer::json(200, self.proof(&state.proofs[at], at))
            }
            ("challenge" | "record", Some(at)) if at < state.proofs.len() => {
                let kind = if kind == "record" { "dns-01" } else { "http-01" };
                if state.proofs[at].status == "pending" {
                    self.check(&mut state.proofs[at], n, kind);
                }
                let up = format!("<{}>;rel=\"up\"", self.at(&format!("/authz/{}", at + 1)));
                Answer::json(200, self.challenge(&state.proofs[at], at, kind)).with("Link", up)
            }
            ("finalize", Some(at)) if at < state.orders.len() => {
                if state.orders[at].proofs.iter().any(|&p| state.proofs[p].status != "valid") {
                    return problem(403, "orderNotReady", "A name of this order is not proven");
                }
                let csr = text(payload, "csr").and_then(|csr| pem::decode_url(&csr));
                let names = &state.orders[at].names;
                let Some(made) = csr.and_then(|csr| issue(&csr, names, state.issued.len())) else {
                    return problem(400, "badCSR", "The request does not fit the order");
                };
                state.orders[at].certificate = Some(state.issued.len());
                state.issued.push((made, false));
                let slow = state.orders[at].names[0].starts_with("slow.");
                self.show(state, at, slow)
            }
            ("certificate", Some(at)) if at < state.issued.len() => {
                let mut chain = pem::encode("CERTIFICATE", &state.issued[at].0);
                chain += &pem::encode("CERTIFICATE", &bu_tls::fixture::identity());
                let owner = state.orders.iter().find(|order| order.certificate == Some(at));
                if owner.is_some_and(|order| order.names[0].starts_with("brief.")) {
                    chain.truncate(400);
                }
                Answer {
                    status: 200,
                    fields: vec![("Content-Type", "application/pem-certificate-chain".into())],
                    body: chain.into_bytes(),
                }
            }
            ("revoke", None) => {
                let raw = text(payload, "certificate").and_then(|raw| pem::decode_url(&raw));
                match state.issued.iter_mut().find(|(own, _)| Some(own) == raw.as_ref()) {
                    Some((_, true)) => problem(400, "alreadyRevoked", "It is revoked already"),
                    Some((_, revoked)) => {
                        *revoked = true;
                        Answer { status: 200, fields: Vec::new(), body: Vec::new() }
                    }
                    // A certificate of a fixture, which an earlier server made.
                    None if account.is_some() && raw.is_some() => {
                        Answer { status: 200, fields: Vec::new(), body: Vec::new() }
                    }
                    None => problem(404, "malformed", "No such certificate"),
                }
            }
            _ => missing(),
        }
    }

    fn register(&self, state: &mut State, known: Option<usize>, n: &str, wish: &Json) -> Answer {
        let at = |at: usize| self.at(&format!("/account/{}", at + 1));
        if let Some(known) = known {
            return Answer::json(200, state.accounts[known].json()).with("Location", at(known));
        }
        if says(wish, "onlyReturnExisting") {
            return problem(400, "accountDoesNotExist", "No account has this key");
        }
        if !says(wish, "termsOfServiceAgreed") {
            return problem(403, "userActionRequired", "The terms were not agreed to");
        }
        let contact = get(wish, "contact").cloned().unwrap_or(Json::Array(Vec::new()));
        if contact.to_string().contains("@example.") {
            return problem(400, "invalidContact", "Nobody reads mail at an example");
        }
        state.accounts.push(Account { n: n.into(), contact, valid: true });
        let new = state.accounts.len() - 1;
        Answer::json(201, state.accounts[new].json()).with("Location", at(new))
    }

    fn order(&self, state: &mut State, wish: &Json) -> Answer {
        let Some(Json::Array(wished)) = get(wish, "identifiers") else {
            return problem(400, "malformed", "The order has no names");
        };
        let names: Vec<_> = wished.iter().filter_map(|name| text(name, "value")).collect();
        for name in &names {
            if name.starts_with("limit.") {
                let detail = "Too many certificates for this name, retry after 2026-12-27 06:00:00 UTC";
                return problem(429, "rateLimited", detail).with("Retry-After", "3600".into());
            }
            if name.starts_with("never.") {
                return problem(400, "rejectedIdentifier", "The policy forbids this name");
            }
        }
        let first = state.proofs.len();
        for name in &names {
            let token = pem::encode_url(&hash(256, format!("{} {name}", state.proofs.len()).as_bytes()));
            let sure = ["sure.", "old.", "stale.", "slow.", "brief."];
            let sure = sure.iter().any(|word| name.starts_with(word));
            state.proofs.push(Proof {
                name: name.clone(),
                token,
                status: if sure { "valid" } else { "pending" },
                kind: None,
                error: None,
            });
        }
        state.orders.push(Order {
            proofs: (first..first + names.len()).collect(),
            names,
            certificate: None,
            polls: 0,
        });
        let at = state.orders.len() - 1;
        let mut answer = self.show(state, at, false);
        answer.status = 201;
        answer.with("Location", self.at(&format!("/order/{}", at + 1)))
    }

    fn show(&self, state: &State, at: usize, waits: bool) -> Answer {
        let order = &state.orders[at];
        let statuses: Vec<_> = order.proofs.iter().map(|&p| state.proofs[p].status).collect();
        let status = if waits {
            "processing"
        } else if order.certificate.is_some() {
            "valid"
        } else if statuses.iter().all(|&s| s == "valid") {
            "ready"
        } else if statuses.iter().all(|&s| s == "valid" || s == "pending") {
            "pending"
        } else {
            "invalid"
        };
        let name = |name: &String| {
            Json::object([("type", "dns".into()), ("value", name.as_str().into())])
        };
        let proofs = order.proofs.iter().map(|p| self.at(&format!("/authz/{}", p + 1)).into());
        let mut fields = BTreeMap::from([
            ("status".to_owned(), status.into()),
            ("expires".into(), "2049-12-31T00:00:00Z".into()),
            ("identifiers".into(), Json::Array(order.names.iter().map(name).collect())),
            ("authorizations".into(), Json::Array(proofs.collect())),
            ("finalize".into(), self.at(&format!("/finalize/{}", at + 1)).into()),
        ]);
        if let (Some(made), false) = (order.certificate, waits) {
            let made = self.at(&format!("/certificate/{}", made + 1));
            fields.insert("certificate".into(), made.into());
        }
        Answer::json(200, Json::Object(fields))
    }

    fn proof(&self, proof: &Proof, at: usize) -> Json {
        let bare = proof.name.strip_prefix("*.");
        let name = bare.unwrap_or(&proof.name);
        let name = Json::object([("type", "dns".into()), ("value", name.into())]);
        // What was not tried is no part of a proof that has ended.
        let mut kinds = vec!["dns-01", "http-01"];
        kinds.retain(|kind| proof.kind.is_none_or(|own| own == *kind));
        kinds.retain(|kind| bare.is_none() || *kind == "dns-01");
        let challenges = kinds.iter().map(|kind| self.challenge(proof, at, kind));
        let mut fields = BTreeMap::from([
            ("identifier".to_owned(), name),
            ("status".into(), proof.status.into()),
            ("expires".into(), "2049-12-31T00:00:00Z".into()),
            ("challenges".into(), Json::Array(challenges.collect())),
        ]);
        if bare.is_some() {
            fields.insert("wildcard".into(), Json::Bool(true));
        }
        Json::Object(fields)
    }

    fn challenge(&self, proof: &Proof, at: usize, kind: &str) -> Json {
        let status = if proof.status == "deactivated" { "valid" } else { proof.status };
        let place = if kind == "dns-01" { "record" } else { "challenge" };
        let mut fields = BTreeMap::from([
            ("type".to_owned(), kind.into()),
            ("url".into(), self.at(&format!("/{place}/{}", at + 1)).into()),
            ("status".into(), status.into()),
            ("token".into(), proof.token.as_str().into()),
        ]);
        if let Some(error) = &proof.error {
            fields.insert("error".into(), error.clone());
        }
        Json::Object(fields)
    }

    /// RFC 8555 section 8.3: the key authorization stands at an address that the token names.
    /// Section 8.4: its hash is one of the texts below the name.
    fn check(&self, proof: &mut Proof, n: &str, how: &'static str) {
        proof.kind = Some(how);
        let key = format!(r#"{{"e":"AQAB","kty":"RSA","n":"{n}"}}"#);
        let expected = format!("{}.{}", proof.token, pem::encode_url(&hash(256, key.as_bytes())));
        let found = if how == "dns-01" {
            let name = proof.name.strip_prefix("*.").unwrap_or(&proof.name);
            let expected = pem::encode_url(&hash(256, expected.as_bytes()));
            (self.lookup)(&format!("_acme-challenge.{name}")).map(|all| all.contains(&expected))
        } else {
            let path = format!("/.well-known/acme-challenge/{}", proof.token);
            let found = (self.fetch)(&proof.name, &path);
            found.map(|found| found.trim_ascii_end() == expected.as_bytes())
        };
        let (kind, detail) = match found {
            Ok(true) => {
                proof.status = "valid";
                return;
            }
            Ok(false) => ("unauthorized", "The answer to the challenge was a different one"),
            Err(_) => ("connection", "Nobody answered the challenge"),
        };
        proof.status = "invalid";
        proof.error = Some(error(403, kind, detail));
    }
}

impl Account {
    fn json(&self) -> Json {
        let status = if self.valid { "valid" } else { "deactivated" };
        Json::object([("status", status.into()), ("contact", self.contact.clone())])
    }
}

impl Request {
    fn read(reader: &mut impl BufRead) -> io::Result<Option<Self>> {
        let mut line = String::new();
        if reader.take(8192).read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let mut words = line.split_whitespace().map(str::to_owned);
        let mut word = || words.next().ok_or(io::ErrorKind::InvalidData);
        let (method, path) = (word()?, word()?);
        let (mut kind, mut size) = (String::new(), 0);
        loop {
            line.clear();
            reader.take(8192).read_line(&mut line)?;
            let Some((name, value)) = line.trim_end().split_once(':') else {
                break;
            };
            match &name.to_ascii_lowercase()[..] {
                "content-type" => kind = value.trim().into(),
                "content-length" => size = value.trim().parse().map_err(io::Error::other)?,
                _ => {}
            }
        }
        if size > 1 << 20 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; size];
        reader.read_exact(&mut body)?;
        Ok(Some(Self { method, path, kind, body }))
    }
}

/// A certificate for a request (RFC 2986), if the request is right and has just these names.
fn issue(csr: &[u8], names: &[String], number: usize) -> Option<Vec<u8>> {
    let mut whole = Der::sequence(csr)?;
    let (info, body) = whole.element(48)?;
    let mut body = Der(body);
    body.integer()?;
    body.read(48)?;
    let (spki, _) = body.element(48)?;
    let mut fields = Vec::new();
    for name in names {
        fields.extend(value(0x82, name.as_bytes()));
    }
    let names_field = value(48, &fields);
    // The names stand in the request as they will in the certificate, in any order.
    let mut sorted: Vec<_> = names.iter().map(|name| value(0x82, name.as_bytes())).collect();
    sorted.retain(|name| !info.windows(name.len()).any(|part| part == name));
    if !sorted.is_empty() {
        return None;
    }
    let old = names[0].starts_with("old.");
    let end: &[u8] = if old { b"200331000000Z" } else { b"491231000000Z" };
    let dates = sequence(&[&value(23, b"200101000000Z"), &value(23, end)]);
    // The subject of the fixture of bu-tls, which signs this.
    let issuer = [0x30, 0x0c, 0x31, 0x0a, 0x30, 0x08, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x01, b'T'];
    let algorithm = [0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
    let extension = |last: u8, body: &[u8]| {
        sequence(&[&[6, 3, 0x55, 0x1d, last], &value(4, body)])
    };
    let extensions = sequence(&[
        &extension(17, &names_field),
        &extension(35, &sequence(&[&value(0x80, &[1; 20])])),
    ]);
    let common = sequence(&[&[6, 3, 0x55, 4, 3], &value(12, names[0].as_bytes())]);
    let serial = 0x1000 + number as u16;
    let whole = sequence(&[
        &[0xa0, 3, 2, 1, 2],
        &value(2, &serial.to_be_bytes()),
        &algorithm,
        &issuer,
        &dates,
        &sequence(&[&value(49, &common)]),
        spki,
        &value(0xa3, &extensions),
    ]);
    let key = Private::der(&bu_tls::fixture::key())?;
    let signature = key.sign(Algorithm::Ec(256), &whole).ok()??;
    Some(sequence(&[&whole, &algorithm, &value(3, &[&[0], &signature[..]].concat())]))
}
