//! Answer a 401 challenge (RFC 9110 section 11) with Digest (RFC 7616) or
//! Basic (RFC 7617). A login belongs to the origin the user named. Another
//! scheme, host, or port does not get it.
use crate::{
    url::{self, split, Url},
    Response,
};
use std::{
    ffi::OsString,
    io::{self, Result},
    os::unix::ffi::OsStrExt,
};

/// Not transport trouble: the server wants a login we cannot give it.
#[derive(Debug)]
pub struct Denied(&'static str);
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Denied {}
pub fn denied(reason: &'static str) -> io::Error {
    io::Error::other(Denied(reason))
}
pub fn is_denied(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<Denied>())
}

#[derive(Clone, PartialEq)]
pub struct Login {
    pub user: Vec<u8>,
    pub password: Vec<u8>,
}
impl Login {
    /// The URL wins over options, one part at a time. A login needs both
    /// parts.
    pub fn new(
        url: Option<&[u8]>,
        user: Option<&OsString>,
        password: Option<&OsString>,
    ) -> Result<Option<Self>> {
        let (name, secret) = match url {
            Some(login) => {
                let (name, secret) = split(login, b':');
                (
                    Some(url::decode(name)).filter(|v| !v.is_empty()),
                    login.contains(&b':').then(|| url::decode(secret)),
                )
            }
            None => (None, None),
        };
        let option = |v: &OsString| v.as_bytes().to_vec();
        let (Some(user), Some(password)) = (
            name.or_else(|| user.map(option)),
            secret.or_else(|| password.map(option)),
        ) else {
            return Ok(None);
        };
        // RFC 7617 section 2, and a quoted-string cannot carry one either.
        if user.iter().chain(&password).any(u8::is_ascii_control) {
            return Err(io::Error::other(
                "user name or password contains a control character",
            ));
        }
        Ok(Some(Self { user, password }))
    }
}

#[derive(Debug)]
struct Challenge {
    scheme: Vec<u8>,
    /// What Negotiate and NTLM carry in place of parameters.
    token: Vec<u8>,
    params: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Challenge {
    fn get(&self, name: &[u8]) -> Option<&[u8]> {
        self.params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_slice())
    }
    fn flag(&self, name: &[u8]) -> bool {
        self.get(name)
            .is_some_and(|v| v.eq_ignore_ascii_case(b"true"))
    }
}

fn word<'a>(s: &mut &'a [u8]) -> &'a [u8] {
    let n = s
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
        .count();
    let (word, rest) = s.split_at(n);
    *s = rest;
    word
}
fn value(s: &mut &[u8]) -> Option<Vec<u8>> {
    let Some(mut rest) = s.strip_prefix(b"\"") else {
        let word = word(s);
        return (!word.is_empty()).then(|| word.to_vec());
    };
    let mut out = Vec::new();
    loop {
        let (&byte, tail) = rest.split_first()?;
        rest = tail;
        match byte {
            b'"' => break,
            b'\\' => {
                let (&next, tail) = rest.split_first()?;
                rest = tail;
                out.push(next);
            }
            _ => out.push(byte),
        }
    }
    *s = rest;
    Some(out)
}

/// RFC 9110 section 11.6.1: one field can hold several challenges, each with
/// its own comma-separated parameters. Keep what precedes a syntax error.
fn parse(mut s: &[u8], out: &mut Vec<Challenge>) {
    let own = out.len();
    loop {
        while let Some((b',' | b' ' | b'\t', rest)) = s.split_first() {
            s = rest;
        }
        let name = word(&mut s);
        if name.is_empty() {
            return;
        }
        if let Some(rest) = s.trim_ascii_start().strip_prefix(b"=") {
            s = rest.trim_ascii_start();
            let (Some(value), Some(last)) = (value(&mut s), out[own..].last_mut()) else {
                return;
            };
            last.params.push((name.to_vec(), value));
            continue;
        }
        out.push(Challenge {
            scheme: name.to_vec(),
            token: Vec::new(),
            params: Vec::new(),
        });
        // A scheme such as Negotiate carries one token68 in place of parameters.
        let rest = s.trim_ascii_start();
        let end = rest.iter().position(|b| *b == b',').unwrap_or(rest.len());
        let token = rest[..end].trim_ascii_end();
        let body = token.iter().rposition(|b| *b != b'=').map_or(0, |n| n + 1);
        if token[..body]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(b))
        {
            s = &rest[end..];
            if let Some(last) = out.last_mut() {
                last.token = token.to_vec();
            }
        }
    }
}

/// The token of a scheme in the challenges of a reply, which is empty for a
/// bare one. None tells that the server does not offer the scheme.
pub fn offered(reply: &Response, field: &'static [u8], scheme: &[u8]) -> Option<Vec<u8>> {
    let mut challenges = Vec::new();
    for field in reply.headers(field) {
        parse(field, &mut challenges);
    }
    let mut own = challenges.into_iter();
    let own = own.find(|c| c.scheme.eq_ignore_ascii_case(scheme));
    own.map(|c| c.token)
}

struct Digest {
    /// The bu-hash name, and the spelling the server used.
    hash: &'static str,
    algorithm: Option<Vec<u8>>,
    session: bool,
    qop: Option<&'static str>,
    realm: Vec<u8>,
    nonce: Vec<u8>,
    opaque: Option<Vec<u8>>,
    hide_user: bool,
    cnonce: Vec<u8>,
    count: u32,
}
enum Method {
    Basic,
    Digest(Digest),
}
impl Method {
    /// RFC 7616 section 3.4.3: with this quality of protection, the response
    /// covers the body too.
    fn hashes_body(&self) -> bool {
        matches!(self, Self::Digest(digest) if digest.qop == Some("auth-int"))
    }
}

fn hex(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|b| format!("{b:02x}").into_bytes())
        .collect()
}
fn quoted(out: &mut Vec<u8>, key: &str, value: &[u8]) {
    out.extend(format!(", {key}=\"").bytes());
    for &b in value {
        if matches!(b, b'"' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out.push(b'"');
}

impl Digest {
    /// Fails for a challenge this client has to skip (RFC 7616 section 3.3).
    fn new(c: &Challenge) -> Option<Self> {
        let algorithm = c.get(b"algorithm");
        let name = algorithm.unwrap_or(b"MD5").to_ascii_uppercase();
        let base = name.strip_suffix(b"-SESS");
        let qop = match c.get(b"qop") {
            None => None,
            Some(list) => {
                let offers = |want: &str| {
                    list.split(|b| *b == b',')
                        .any(|v| v.trim_ascii().eq_ignore_ascii_case(want.as_bytes()))
                };
                Some(*["auth", "auth-int"].iter().find(|want| offers(want))?)
            }
        };
        // These go back to the server in a field, which cannot hold such characters.
        let back = [b"realm".as_slice(), b"nonce", b"opaque", b"algorithm"];
        let mut back = back.iter().filter_map(|name| c.get(name)).flatten();
        if back.any(u8::is_ascii_control) {
            return None;
        }
        Some(Self {
            hash: match base.unwrap_or(&name) {
                b"MD5" => "md5",
                b"SHA-256" => "sha256",
                b"SHA-512-256" => "sha512-256",
                _ => return None,
            },
            algorithm: algorithm.map(<[u8]>::to_vec),
            session: base.is_some(),
            qop,
            realm: c.get(b"realm")?.to_vec(),
            nonce: c.get(b"nonce")?.to_vec(),
            opaque: c.get(b"opaque").map(<[u8]>::to_vec),
            hide_user: c.flag(b"userhash"),
            cnonce: Vec::new(),
            count: 0,
        })
    }
    fn hash(&self, parts: &[&[u8]]) -> Vec<u8> {
        let mut digest = bu_hash::new(self.hash, None).expect("fixed digest name");
        digest.update(&parts.join(&b':'));
        hex(&digest.finish())
    }
    /// RFC 7616 sections 3.4.1 to 3.4.4. Without qop the response has the
    /// older form of RFC 2617 section 3.2.2.1.
    fn field(&mut self, login: &Login, method: &[u8], target: &[u8], body: &[u8]) -> Vec<u8> {
        self.count += 1;
        let count = format!("{:08x}", self.count);
        let mut secret = self.hash(&[&login.user, &self.realm, &login.password]);
        if self.session {
            secret = self.hash(&[&secret, &self.nonce, &self.cnonce]);
        }
        let request = if self.qop == Some("auth-int") {
            self.hash(&[method, target, &self.hash(&[body])])
        } else {
            self.hash(&[method, target])
        };
        let response = match self.qop {
            Some(qop) => self.hash(&[
                &secret,
                &self.nonce,
                count.as_bytes(),
                &self.cnonce,
                qop.as_bytes(),
                &request,
            ]),
            None => self.hash(&[&secret, &self.nonce, &request]),
        };
        let mut fields = Vec::new();
        if self.hide_user {
            let user = self.hash(&[&login.user, &self.realm]);
            quoted(&mut fields, "username", &user);
            fields.extend(b", userhash=true");
        } else {
            quoted(&mut fields, "username", &login.user);
        }
        quoted(&mut fields, "realm", &self.realm);
        quoted(&mut fields, "nonce", &self.nonce);
        quoted(&mut fields, "uri", target);
        quoted(&mut fields, "response", &response);
        if let Some(algorithm) = &self.algorithm {
            fields.extend(b", algorithm=");
            fields.extend(algorithm);
        }
        if let Some(opaque) = &self.opaque {
            quoted(&mut fields, "opaque", opaque);
        }
        if let Some(qop) = self.qop {
            fields.extend(format!(", qop={qop}, nc={count}").bytes());
        }
        if self.qop.is_some() || self.session {
            quoted(&mut fields, "cnonce", &self.cnonce);
        }
        // The first field needs no comma.
        [b"Digest", &fields[1..]].concat()
    }
}

/// The value of an Authorization or a Proxy-Authorization field for a login
/// written USER:PASSWORD.
pub fn basic_field(login: &[u8]) -> Vec<u8> {
    [b"Basic ", &base64(login)[..]].concat()
}
/// The encoding of RFC 4648 section 4.
pub fn base64(input: &[u8]) -> Vec<u8> {
    const CODE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for chunk in input.chunks(3) {
        let mut word = [0; 3];
        word[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, word[0], word[1], word[2]]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                CODE[(bits >> (18 - 6 * i) & 63) as usize]
            } else {
                b'='
            });
        }
    }
    out
}

/// The number that a character of that encoding stands for.
fn base64_value(character: u8) -> Option<u32> {
    let value = match character {
        b'A'..=b'Z' => character - b'A',
        b'a'..=b'z' => character - b'a' + 26,
        b'0'..=b'9' => character - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(value.into())
}
/// What `base64` made this text from: groups of four characters, of which the last can end
/// in one or two `=`. There is no answer for any other text, or for none.
pub fn unbase64(text: &[u8]) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 4 != 0 {
        return None;
    }
    let padded = text.strip_suffix(b"==").or(text.strip_suffix(b"="));
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for group in padded.unwrap_or(text).chunks(4) {
        let mut bits = 0;
        for &character in group {
            bits = bits << 6 | base64_value(character)?;
        }
        let bits: u32 = bits << (6 * (4 - group.len()));
        // Four characters are three bytes, three are two, and two are one.
        out.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
    }
    Some(out)
}

/// The best way to answer the challenges in these fields, and whether only
/// the nonce of the last answer was stale.
fn choose<'a>(
    login: &Login,
    fields: impl Iterator<Item = &'a [u8]>,
    allow_basic: bool,
) -> Result<(Method, bool)> {
    let mut challenges = Vec::new();
    for field in fields {
        parse(field, &mut challenges);
    }
    let digest = challenges
        .iter()
        .filter(|c| c.scheme.eq_ignore_ascii_case(b"Digest"))
        .find_map(|c| Some((Digest::new(c)?, c.flag(b"stale"))));
    if let Some((mut digest, stale)) = digest {
        let mut nonce = [0; 16];
        if bu_sys::random_bytes(&mut nonce)? != nonce.len() {
            return Err(io::Error::other("short random read"));
        }
        digest.cnonce = hex(&nonce);
        return Ok((Method::Digest(digest), stale));
    }
    let basic = |c: &Challenge| c.scheme.eq_ignore_ascii_case(b"Basic");
    if !allow_basic || !challenges.iter().any(basic) {
        return Err(denied(
            "the server offers no authentication scheme this client supports",
        ));
    }
    // RFC 7617 section 2: the first colon ends the user name.
    if login.user.contains(&b':') {
        return Err(denied("a user name with a colon cannot be sent as Basic"));
    }
    Ok((Method::Basic, false))
}

/// The login for an HTTP proxy that has to ask for it. One answer serves for
/// the requests to every server.
pub struct Gate {
    login: Login,
    method: Option<Method>,
}
impl Gate {
    pub fn new(login: Login) -> Self {
        Self {
            login,
            method: None,
        }
    }
    /// Take up the challenge of a 407 reply.
    pub fn challenge(&mut self, reply: &Response, allow_basic: bool) -> Result<()> {
        let fields = reply.headers(b"Proxy-Authenticate");
        self.method = Some(choose(&self.login, fields, allow_basic)?.0);
        Ok(())
    }
    /// Answer with Basic, whatever else the proxy offers.
    pub fn start_basic(&mut self) {
        self.method = Some(Method::Basic);
    }
    /// Whether the next value depends on the body of the request.
    pub fn hashes_body(&self) -> bool {
        self.method.as_ref().is_some_and(Method::hashes_body)
    }
    /// The Proxy-Authorization value, once the proxy has asked.
    pub fn field(&mut self, verb: &[u8], target: &[u8], body: &[u8]) -> Option<Vec<u8>> {
        let login = &self.login;
        Some(match self.method.as_mut()? {
            Method::Basic => basic_field(&[&login.user[..], &login.password].join(&b':')),
            Method::Digest(digest) => digest.field(login, verb, target, body),
        })
    }
}

/// The login for one starting URL, and the challenge it last answered.
pub struct Auth {
    origin: Url,
    login: Option<Login>,
    /// Requests at or below this directory carry credentials unasked
    /// (RFC 7617 section 2.2).
    session: Option<(Vec<u8>, Method)>,
}
impl Auth {
    pub fn new(origin: Url, login: Option<Login>) -> Self {
        Self {
            origin,
            login,
            session: None,
        }
    }
    /// Whether a URL belongs to the origin that the login is for.
    pub fn covers(&self, url: &Url) -> bool {
        self.origin.allows(url, false)
    }
    /// The login for a URL, for a scheme that the caller speaks.
    pub fn login(&self, url: &Url) -> Option<&Login> {
        self.login.as_ref().filter(|_| self.covers(url))
    }
    /// Send no field unasked any more.
    pub fn forget(&mut self) {
        self.session = None;
    }
    /// The Authorization value for a request, if a session applies to it.
    pub fn field(&mut self, url: &Url, head: bool) -> Option<Vec<u8>> {
        self.request_field(url, if head { b"HEAD" } else { b"GET" }, &[])
    }
    pub fn start_basic(&mut self) -> Result<()> {
        if self.login.as_ref().is_some_and(|l| l.user.contains(&b':')) {
            return Err(denied("invalid Basic user name"));
        }
        self.send_basic();
        Ok(())
    }
    /// As [`Auth::start_basic`], with any user name. The server cannot tell a
    /// colon in the name from the one after it.
    pub fn send_basic(&mut self) {
        self.session = Some((Vec::new(), Method::Basic));
    }
    /// Whether the next value depends on the body of the request.
    pub fn hashes_body(&self) -> bool {
        self.session.as_ref().is_some_and(|own| own.1.hashes_body())
    }
    pub fn request_field(&mut self, url: &Url, verb: &[u8], body: &[u8]) -> Option<Vec<u8>> {
        if !self.covers(url) {
            return None;
        }
        let login = self.login.as_ref()?;
        let (scope, method) = self.session.as_mut()?;
        if !url.path().starts_with(scope) {
            return None;
        }
        Some(match method {
            Method::Basic => basic_field(&[&login.user[..], &login.password].join(&b':')),
            Method::Digest(digest) => digest.field(login, verb, &url.target, body),
        })
    }
    /// Take up the challenge of a 401 reply. `answers` counts the challenges
    /// this request already answered. Only a stale nonce earns another try.
    pub fn answer(&mut self, url: &Url, reply: &Response, answers: usize) -> Result<()> {
        self.challenge(url, reply, answers, true)
    }
    pub fn challenge(
        &mut self,
        url: &Url,
        reply: &Response,
        answers: usize,
        allow_basic: bool,
    ) -> Result<()> {
        self.session = None;
        let Some(login) = &self.login else {
            return Err(denied("the server requires a user name and password"));
        };
        if !self.covers(url) {
            return Err(denied(
                "another server asks for a login; not sending it the one you gave",
            ));
        }
        let fields = reply.headers(b"WWW-Authenticate");
        let (method, stale) = choose(login, fields, allow_basic)?;
        if answers > usize::from(stale) {
            return Err(denied("the server refused the user name and password"));
        }
        self.session = Some((url.dir().to_vec(), method));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_comes_back() {
        for text in ["f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(unbase64(&base64(text.as_bytes())).unwrap(), text.as_bytes());
        }
        let every: Vec<u8> = (0..=255).collect();
        assert_eq!(unbase64(&base64(&every)).unwrap(), every);
        for text in [
            "", "Zg", "====", "Z===", "Zg=a", "Zm9*", "Zg==Zg==", "Zm9v\n", "Zm 9", "Zm-_", "=",
            "Zm9vZg=",
        ] {
            assert!(unbase64(text.as_bytes()).is_none(), "{text}");
        }
    }

    fn login(user: &[u8], password: &[u8]) -> Login {
        Login {
            user: user.to_vec(),
            password: password.to_vec(),
        }
    }
    fn challenges(field: &[u8]) -> Vec<Challenge> {
        let mut out = Vec::new();
        parse(field, &mut out);
        out
    }
    fn response(field: &[u8]) -> Vec<u8> {
        let at = field.windows(10).position(|w| w == b"response=\"").unwrap();
        split(&field[at + 10..], b'"').0.to_vec()
    }

    #[test]
    fn rfc7617_examples() {
        assert_eq!(
            basic_field(b"Aladdin:open sesame"),
            b"Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(basic_field(b"test:123\xc2\xa3"), b"Basic dGVzdDoxMjPCow==");
        // The same bytes from a Latin-1 terminal pass through unchanged.
        assert_eq!(basic_field(b"a:\xa3"), b"Basic YTqj");
    }

    #[test]
    fn only_auth_int_covers_the_body() {
        let login = login(b"u", b"p");
        for (qop, covers) in [
            ("auth", false),
            ("auth-int", true),
            ("auth-int,auth", false),
        ] {
            let field = format!("Digest realm=\"r\", nonce=\"n\", qop=\"{qop}\"");
            let (method, _) = choose(&login, [field.as_bytes()].into_iter(), false).unwrap();
            assert_eq!(method.hashes_body(), covers, "{qop}");
        }
    }

    // RFC 7616 section 3.9.1, both algorithms.
    #[test]
    fn rfc7616_example() {
        for (algorithm, expected) in [
            ("MD5", "8ca523f5e9506fed4657c9700eebdbec"),
            (
                "SHA-256",
                "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1",
            ),
        ] {
            let field = format!(
                "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", \
                 algorithm={algorithm}, \
                 nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
                 opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""
            );
            let mut digest = Digest::new(&challenges(field.as_bytes())[0]).unwrap();
            digest.cnonce = b"f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ".to_vec();
            let sent = digest.field(
                &login(b"Mufasa", b"Circle of Life"),
                b"GET",
                b"/dir/index.html",
                b"",
            );
            assert_eq!(response(&sent), expected.as_bytes());
            assert!(sent.ends_with(
                b"qop=auth, nc=00000001, cnonce=\"f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ\""
            ));
        }
    }

    // RFC 9110 section 11.6.1, then token68 and malformed neighbors.
    #[test]
    fn challenge_lists() {
        let list = challenges(
            b"Basic realm=\"simple\", Newauth realm=\"apps\", type=1, title=\"Login to \\\"apps\\\"\"",
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].get(b"Realm"), Some(b"simple".as_slice()));
        assert_eq!(list[1].get(b"title"), Some(b"Login to \"apps\"".as_slice()));
        let list = challenges(b"Negotiate a/b+c==, , NTLM, Digest nonce=\"a,b\", realm=r");
        assert_eq!(list.len(), 3);
        assert_eq!(
            (&list[0].token[..], &list[1].token[..]),
            (&b"a/b+c=="[..], &b""[..])
        );
        assert_eq!(list[2].get(b"nonce"), Some(b"a,b".as_slice()));
        assert_eq!(list[2].get(b"realm"), Some(b"r".as_slice()));
        assert_eq!(challenges(b"Basic realm=\"open").len(), 1);
        assert!(challenges(b"realm=x").is_empty());
    }

    #[test]
    fn quoting_cannot_add_parameters() {
        let c = challenges(b"Digest realm=\"a\\\"b\\\\\", nonce=n");
        let mut digest = Digest::new(&c[0]).unwrap();
        let sent = digest.field(&login(b"u\", uri=\"x\xff", b"p"), b"GET", b"/", b"");
        assert!(sent.starts_with(b"Digest username=\"u\\\", uri=\\\"x\xff\", realm=\"a\\\"b\\\\\""));
        assert!(Login::new(Some(b"u:p%0d%0aX"), None, None).is_err());
    }
}
