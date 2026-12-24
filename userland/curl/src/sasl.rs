//! Logins over SASL (RFC 4422) for the mail protocols: which mechanism to use,
//! and what it says. Debian's curl has no SCRAM, so this one has none either.
use super::{login, options::Options, split, talk, trace, Error, Result};
use bu_http::{
    auth::base64,
    url::{decode, Url},
};
use bu_mac::{digest, hmac};

const DENIED: Error = (67, "Login denied");
/// The mechanisms that the reference knows, the best first. EXTERNAL counts
/// only when the user asks for it.
const NAMES: [&str; 11] = [
    "EXTERNAL",
    "GSSAPI",
    "SCRAM-SHA-256",
    "SCRAM-SHA-1",
    "DIGEST-MD5",
    "CRAM-MD5",
    "NTLM",
    "OAUTHBEARER",
    "XOAUTH2",
    "PLAIN",
    "LOGIN",
];
const BEARERS: [&str; 2] = ["OAUTHBEARER", "XOAUTH2"];

pub(crate) fn known(word: &[u8]) -> Option<&'static str> {
    NAMES.iter().find(|name| name.as_bytes() == word).copied()
}

/// What a server says to a step of a mechanism.
pub(crate) enum Turn {
    /// It goes on, with this text in Base64.
    More(Vec<u8>),
    Done,
    Denied,
}
/// The commands of a protocol that carry a mechanism.
pub(crate) trait Channel {
    fn begin(&mut self, mechanism: &str, first: Option<&[u8]>) -> Result<Turn>;
    fn answer(&mut self, text: &[u8]) -> Result<Turn>;
}

/// Who the user is, and how to prove it.
pub(crate) struct Login {
    user: Vec<u8>,
    password: Vec<u8>,
    /// Whether there is a user at all.
    pub(crate) given: bool,
    bearer: Option<Vec<u8>>,
    other: Vec<u8>,
    /// The mechanisms that the user leaves.
    allowed: Vec<&'static str>,
    /// What "AUTH=+X" names, which is no mechanism of SASL.
    pub(crate) own: Option<&'static str>,
    /// Whether anything but the login of `own` is allowed.
    pub(crate) sasl: bool,
    host: String,
    port: u16,
    service: &'static str,
}

/// The login of a URL without the options after a ";" in it, and those.
fn parts(login: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    let colon = login.iter().position(|b| *b == b':');
    let Some(at) = login.iter().position(|b| *b == b';') else {
        return (login.to_vec(), None);
    };
    match colon {
        Some(colon) if colon > at => {
            let rest = [&login[..at], &login[colon..]].concat();
            (rest, Some(login[at + 1..colon].to_vec()))
        }
        _ => (login[..at].to_vec(), Some(login[at + 1..].to_vec())),
    }
}
/// Take the options out of the login of a URL.
pub(crate) fn separate(url: &mut Url) -> Option<Vec<u8>> {
    let (login, options) = parts(url.login.as_deref()?);
    url.login = Some(login);
    options.map(|options| decode(&options))
}

impl Login {
    /// The login of the options or of the URL. `own` are the logins that the
    /// protocol has without SASL, for "AUTH=+X".
    pub(crate) fn read(
        opts: &Options,
        url: &Url,
        options: Option<&[u8]>,
        service: &'static str,
        own: &[&'static str],
    ) -> Result<Self> {
        let found = login::find(opts, url)?;
        let given = found.is_some();
        let (user, password) = found.unwrap_or_default();
        if user.contains(&0) || password.contains(&0) {
            return Err(talk::URL);
        }
        let bearer = opts.get("oauth2-bearer").map(<[u8]>::to_vec);
        let usual: Vec<_> = if bearer.is_some() {
            BEARERS.to_vec()
        } else {
            NAMES[1..].to_vec()
        };
        let mut login = Self {
            user,
            password,
            given,
            bearer,
            other: opts.get("sasl-authzid").unwrap_or_default().to_vec(),
            allowed: usual.clone(),
            own: None,
            sasl: true,
            host: String::from_utf8_lossy(&url.host).into_owned(),
            port: url.port,
            service,
        };
        let text = opts.get("login-options").or(options).unwrap_or_default();
        let mut first = true;
        for option in text.split(|b| *b == b';').filter(|o| !o.is_empty()) {
            let (name, value) = split(option, b'=');
            if !name.eq_ignore_ascii_case(b"AUTH") {
                return Err(talk::URL);
            }
            if std::mem::take(&mut first) {
                login.allowed.clear();
                login.sasl = false;
            }
            let plus = value.strip_prefix(b"+");
            let plus = plus.and_then(|word| own.iter().find(|own| own.as_bytes() == word));
            if let Some(plus) = plus {
                login.own = Some(plus);
                continue;
            }
            login.sasl = true;
            match known(value) {
                _ if value == b"*" => login.allowed.extend(&usual),
                Some(name) => login.allowed.push(name),
                None => return Err(talk::URL),
            }
        }
        Ok(login)
    }
    /// Whether there is something to prove.
    pub(crate) fn wanted(&self) -> bool {
        self.given || self.allowed.contains(&"EXTERNAL")
    }

    /// Prove who the user is with the best mechanism of those that the server
    /// offers. `early` is the most bytes that a mechanism can say in its first
    /// command.
    pub(crate) fn prove(
        &self,
        offered: &[&'static str],
        early: Option<usize>,
        channel: &mut impl Channel,
    ) -> Result<()> {
        let both = |name: &&str| self.allowed.contains(name) && offered.contains(name);
        let mut cancelled = false;
        for name in NAMES.iter().copied().filter(both) {
            if self.lacks(name).is_some() {
                continue;
            }
            if self.attempt(name, early, channel)? {
                return Ok(());
            }
            cancelled = true;
        }
        if cancelled {
            return Err(talk::failed(67, "Authentication cancelled".into()));
        }
        let mut shared = NAMES.iter().copied().filter(both).peekable();
        if offered.is_empty() {
            trace::info("SASL: no auth mechanism was offered or recognized");
        } else if shared.peek().is_none() {
            trace::info("SASL: no overlap between offered and configured auth mechanisms");
        } else {
            trace::info("SASL: no auth mechanism offered could be selected");
            for (name, why) in shared.filter_map(|name| Some((name, self.lacks(name)?))) {
                let why = why.replace("NAME", name);
                trace::info(&format!("SASL: {why}"));
            }
        }
        Err(DENIED)
    }
    /// Why a mechanism cannot serve this login.
    fn lacks(&self, name: &str) -> Option<&'static str> {
        match name {
            "EXTERNAL" if !self.password.is_empty() => Some("auth NAME not chosen with password"),
            "GSSAPI" | "NTLM" | "SCRAM-SHA-1" | "SCRAM-SHA-256" => Some("NAME not builtin"),
            name if BEARERS.contains(&name) && self.bearer.is_none() => {
                Some("NAME is missing CURLOPT_XOAUTH2_BEARER")
            }
            _ => None,
        }
    }
    /// What a mechanism says before the server does.
    fn first(&self, name: &str) -> Option<Vec<u8>> {
        let (user, password) = (&self.user[..], &self.password[..]);
        let bearer = self.bearer.as_deref().unwrap_or_default();
        Some(match name {
            "EXTERNAL" | "LOGIN" => user.to_vec(),
            "PLAIN" => [&self.other[..], user, password].join(&0),
            // RFC 7628 section 3.1. A name in the header has "=2C" for a comma
            // and "=3D" for an equals sign (RFC 5801 section 4).
            "OAUTHBEARER" => {
                let mut out = b"n,a=".to_vec();
                for &byte in user {
                    match byte {
                        b',' => out.extend(b"=2C"),
                        b'=' => out.extend(b"=3D"),
                        _ => out.push(byte),
                    }
                }
                let place = format!(",\x01host={}\x01port={}\x01", self.host, self.port);
                [&out, place.as_bytes(), b"auth=Bearer ", bearer, b"\x01\x01"].concat()
            }
            "XOAUTH2" => [b"user=", user, b"\x01auth=Bearer ", bearer, b"\x01\x01"].concat(),
            _ => return None,
        })
    }
    /// Try one mechanism. The result is false if this side gave it up.
    fn attempt(
        &self,
        name: &'static str,
        early: Option<usize>,
        channel: &mut impl Channel,
    ) -> Result<bool> {
        // An empty first text is "=" (RFC 4954 section 4), and so is an empty
        // user of EXTERNAL.
        let coded = |text: &[u8]| match text {
            b"" => b"=".to_vec(),
            text => base64(text),
        };
        let first = self.first(name);
        let short = early.zip(first.as_deref().map(coded));
        let short = short.filter(|(most, text)| name.len() + text.len() <= *most);
        let mut turn = channel.begin(name, short.as_ref().map(|(_, text)| &text[..]))?;
        if short.is_none() {
            let Turn::More(text) = turn else {
                return Err(DENIED);
            };
            let answer = match first {
                Some(first) if name == "EXTERNAL" => Some(coded(&first)),
                Some(first) => Some(base64(&first)),
                None => unbase64(text.trim_ascii())
                    .and_then(|text| match name {
                        "CRAM-MD5" => Some(self.cram(&text)),
                        _ => self.digest(&text),
                    })
                    .map(|text| base64(&text)),
            };
            let Some(answer) = answer else {
                // RFC 4954 section 4: "*" cancels.
                channel.answer(b"*")?;
                return Ok(false);
            };
            turn = channel.answer(&answer)?;
        }
        // Some mechanisms say a second thing.
        let second = match name {
            "LOGIN" => Some(base64(&self.password)),
            "DIGEST-MD5" => Some(Vec::new()),
            _ => None,
        };
        if let Some(second) = second {
            let Turn::More(_) = turn else {
                return Err(DENIED);
            };
            turn = channel.answer(&second)?;
        }
        match turn {
            Turn::Done => return Ok(true),
            // The server explains why, and wants to hear that it was heard
            // (RFC 7628 section 3.2.3).
            Turn::More(_) if name == "OAUTHBEARER" => drop(channel.answer(&base64(b"\x01"))?),
            _ => {}
        }
        Err(DENIED)
    }
    /// RFC 2195.
    fn cram(&self, challenge: &[u8]) -> Vec<u8> {
        let proof = hmac("md5", &self.password, &[challenge]);
        [&self.user[..], b" ", hex(&proof).as_bytes()].concat()
    }
    /// RFC 2831 section 2.1.2, or None when the challenge asks for something
    /// else.
    fn digest(&self, challenge: &[u8]) -> Option<Vec<u8>> {
        let mut own = [0; 16];
        if bu_sys::random_bytes(&mut own).ok() != Some(own.len()) {
            return None;
        }
        self.proof(challenge, hex(&own).as_bytes())
    }
    fn proof(&self, challenge: &[u8], own: &[u8]) -> Option<Vec<u8>> {
        let nonce = directive(challenge, b"nonce")?;
        let realm = directive(challenge, b"realm").unwrap_or_default();
        let algorithm = directive(challenge, b"algorithm")?;
        let kinds = directive(challenge, b"qop")?;
        let mut kinds = kinds.split(|b| *b == b',').map(<[u8]>::trim_ascii);
        if !algorithm.eq_ignore_ascii_case(b"md5-sess")
            || !kinds.any(|kind| kind.eq_ignore_ascii_case(b"auth"))
        {
            return None;
        }
        let uri = format!("{}/{}", self.service, self.host);
        let md5 = |parts: &[&[u8]]| digest("md5", parts);
        let secret = md5(&[&self.user, b":", &realm, b":", &self.password]);
        let one = hex(&md5(&[&secret, b":", &nonce, b":", own]));
        let two = hex(&md5(&[b"AUTHENTICATE:", uri.as_bytes()]));
        let all = [
            one.as_bytes(),
            b":",
            &nonce,
            b":00000001:",
            own,
            b":auth:",
            two.as_bytes(),
        ];
        let response = hex(&md5(&all));
        let quoted = |text: &[u8]| {
            let mut out = Vec::new();
            for &byte in text {
                if matches!(byte, b'"' | b'\\') {
                    out.push(b'\\');
                }
                out.push(byte);
            }
            out
        };
        Some(
            [
                b"username=\"",
                &quoted(&self.user)[..],
                b"\",realm=\"",
                &quoted(&realm),
                b"\",nonce=\"",
                &quoted(&nonce),
                b"\",cnonce=\"",
                own,
                b"\",nc=\"00000001\",digest-uri=\"",
                uri.as_bytes(),
                b"\",response=",
                response.as_bytes(),
                b",qop=auth",
            ]
            .concat(),
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// The value of a directive such as realm="x", without its quotes.
fn directive(mut text: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    loop {
        text = text.trim_ascii_start();
        text = text.strip_prefix(b",").unwrap_or(text).trim_ascii_start();
        let end = text.iter().position(|b| *b == b'=')?;
        let hit = text[..end].trim_ascii().eq_ignore_ascii_case(name);
        text = text[end + 1..].trim_ascii_start();
        let mut value = Vec::new();
        if let Some(mut inner) = text.strip_prefix(b"\"") {
            loop {
                let (&byte, rest) = inner.split_first()?;
                inner = rest;
                match byte {
                    b'"' => break,
                    b'\\' => {
                        let (&byte, rest) = inner.split_first()?;
                        inner = rest;
                        value.push(byte);
                    }
                    _ => value.push(byte),
                }
            }
            text = inner;
        } else {
            let end = text.iter().position(|b| *b == b',');
            let (word, rest) = text.split_at(end.unwrap_or(text.len()));
            value = word.trim_ascii().to_vec();
            text = rest;
        }
        if hit {
            return Some(value);
        }
    }
}
/// The bytes behind some Base64 (RFC 4648 section 4), all of it or nothing.
pub(crate) fn unbase64(text: &[u8]) -> Option<Vec<u8>> {
    if text.len() % 4 != 0 {
        return None;
    }
    let pad = text.iter().rev().take_while(|b| **b == b'=').count();
    if pad > 2 {
        return None;
    }
    let mut out = Vec::new();
    let mut word = 0_u32;
    for (at, &byte) in text[..text.len() - pad].iter().enumerate() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        word = word << 6 | u32::from(value);
        if at % 4 == 3 {
            out.extend(&word.to_be_bytes()[1..]);
            word = 0;
        }
    }
    match pad {
        1 => out.extend(&(word << 6).to_be_bytes()[1..3]),
        2 => out.push((word >> 4) as u8),
        _ => {}
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(user: &str, password: &str, service: &'static str, host: &str) -> Login {
        Login {
            user: user.into(),
            password: password.into(),
            given: true,
            bearer: None,
            other: Vec::new(),
            allowed: Vec::new(),
            own: None,
            sasl: true,
            host: host.into(),
            port: 0,
            service,
        }
    }
    /// The examples of RFC 2195 section 2 and of RFC 2831 section 4.
    #[test]
    fn published_proofs() {
        let tim = login("tim", "tanstaaftanstaaf", "imap", "postoffice.reston.mci.net");
        assert_eq!(
            tim.cram(b"<1896.697170952@postoffice.reston.mci.net>"),
            b"tim b913a602c7eda7a495b4e6e7334d3890"
        );
        let chris = login("chris", "secret", "imap", "elwood.innosoft.com");
        let challenge = b"realm=\"elwood.innosoft.com\",nonce=\"OA6MG9tEQGm2hh\",qop=\"auth\",\
                          algorithm=md5-sess,charset=utf-8";
        let proof = chris.proof(challenge, b"OA6MHXh6VqTrRk").unwrap();
        let proof = String::from_utf8(proof).unwrap();
        assert!(
            proof.contains("response=d388dad90d4bbd760a152321f2143af7,"),
            "{proof}"
        );
        for other in [
            "nonce=\"x\",algorithm=md5-sess",
            "nonce=\"x\",qop=\"auth-int\",algorithm=md5-sess",
            "nonce=\"x\",qop=auth,algorithm=other",
            "qop=auth,algorithm=md5-sess",
            "nonce=\"x",
            "",
        ] {
            assert!(chris.proof(other.as_bytes(), b"x").is_none(), "{other}");
        }
    }
    #[test]
    fn directives_and_base64() {
        let text = b"a=\"x, \\\"b=1\" , b = 2,c=";
        assert_eq!(directive(text, b"a").unwrap(), b"x, \"b=1");
        assert_eq!(directive(text, b"b").unwrap(), b"2");
        assert_eq!(directive(text, b"c").unwrap(), b"");
        for text in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(unbase64(&base64(text.as_bytes())).unwrap(), text.as_bytes());
        }
        for text in ["Zg", "====", "Z===", "Zg=a", "Zm9*"] {
            assert!(unbase64(text.as_bytes()).is_none(), "{text}");
        }
    }
    #[test]
    fn options_in_a_login() {
        for (text, login, options) in [
            ("a:b", "a:b", None),
            ("a;AUTH=X:b", "a:b", Some("AUTH=X")),
            ("a:b;AUTH=X", "a:b", Some("AUTH=X")),
            ("a;AUTH=X", "a", Some("AUTH=X")),
        ] {
            let found = parts(text.as_bytes());
            assert_eq!(found.0, login.as_bytes());
            assert_eq!(found.1.as_deref(), options.map(str::as_bytes));
        }
    }
}
