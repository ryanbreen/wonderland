//! What a login may do, as the options in front of a key in an authorized_keys file say
//! (sshd(8), AUTHORIZED_KEYS FILE FORMAT), and the places of a forwarding that these options
//! and PermitOpen and PermitListen name.
use crate::{file::Connection, patterns};
use bu_ssh::certificate::{value, Certificate};
use bu_ssh::config::{port_number, shown};
use bu_ssh::{
    granted,
    tunnel::{unit, ANY},
    Proof,
};
use std::net::IpAddr;

/// HOST:PORT, where a `*` stands for any host or port.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    host: Vec<u8>,
    /// None for any port.
    port: Option<u16>,
}
impl Place {
    /// The place in a text. For a listener the port can stand alone.
    pub fn read(text: &[u8], listens: bool) -> Option<Self> {
        let (host, port) = match text.iter().rposition(|b| *b == b':') {
            Some(at) => (&text[..at], &text[at + 1..]),
            None if listens => (&b"*"[..], text),
            None => return None,
        };
        let host = match host.strip_prefix(b"[") {
            Some(inner) => inner.strip_suffix(b"]")?,
            None if host.contains(&b':') || host.is_empty() => return None,
            None => host,
        };
        let port = match port {
            b"*" => None,
            port => Some(port_number(port)?),
        };
        Some(Self {
            host: host.to_vec(),
            port,
        })
    }
    /// Whether a connection may go to this host and port, as the client names them.
    fn leads(&self, host: &[u8], port: u16) -> bool {
        (self.host == b"*" || self.host == host) && self.port.is_none_or(|own| own == port)
    }
    /// Whether a listener may have this address, as the client names it.
    fn hears(&self, host: &[u8], port: u16) -> bool {
        patterns::list(&self.host, host) && self.port.is_none_or(|own| own == port)
    }
}
/// Whether the values of PermitOpen or PermitListen have a place for this one.
pub fn permits(values: Option<&Vec<Vec<u8>>>, listens: bool, host: &[u8], port: u16) -> bool {
    let Some(values) = values else { return true };
    values.iter().any(|value| {
        value == b"any"
            || Place::read(value, listens).is_some_and(|place| place.fits(listens, host, port))
    })
}
impl Place {
    fn fits(&self, listens: bool, host: &[u8], port: u16) -> bool {
        match listens {
            true => self.hears(host, port),
            false => self.leads(host, port),
        }
    }
}

/// The options of a key.
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub command: Option<Vec<u8>>,
    from: Option<Vec<u8>>,
    /// Up to when the key is good, as 14 digits, and whether that is in UTC.
    until: Option<(String, bool)>,
    pub terminal: bool,
    pub forwards: bool,
    pub agent: bool,
    /// Whether programs may reach the client's display.
    pub display: bool,
    /// Whether ~/.ssh/rc runs.
    pub rc: bool,
    /// The variables for a session, as NAME=VALUE.
    pub variables: Vec<Vec<u8>>,
    opens: Vec<Place>,
    listens: Vec<Place>,
    /// The number of the only device for a tunnel.
    tunnel: Option<u32>,
    /// Another key of the same login, whose limits hold too.
    also: Option<Box<Grant>>,
    /// The key is not one to log in with, but one that signs certificates, and those with one of
    /// these names are good.
    pub authority: bool,
    pub principals: Option<Vec<u8>>,
    /// What a security key has to prove with its signature: that somebody touched it, and that it
    /// knew who that was. A touch is wanted unless something says that none is needed.
    pub touch: bool,
    pub verify: bool,
}
impl Default for Grant {
    fn default() -> Self {
        Self {
            command: None,
            from: None,
            until: None,
            terminal: true,
            forwards: true,
            agent: true,
            display: true,
            rc: true,
            variables: Vec::new(),
            opens: Vec::new(),
            listens: Vec::new(),
            tunnel: None,
            also: None,
            authority: false,
            principals: None,
            touch: true,
            verify: false,
        }
    }
}
impl Grant {
    /// One with nothing beside the certificate, which alone says whether its key has to be touched.
    pub fn of_certificate() -> Self {
        Self {
            touch: false,
            ..Self::default()
        }
    }
    /// Whether a forwarding may go to this place, or listen there.
    pub fn permits(&self, listens: bool, host: &[u8], port: u16) -> bool {
        let places = if listens { &self.listens } else { &self.opens };
        let fits = |place: &Place| place.fits(listens, host, port);
        let also = self.also.as_ref();
        self.forwards
            && (places.is_empty() || places.iter().any(fits))
            && also.is_none_or(|also| also.permits(listens, host, port))
    }
    /// The number of the device for a tunnel, where a client wants this one. None is for no tunnel. A
    /// key that may not forward ports gets one only with a number of its own, or "any".
    pub fn tunnel(&self, wanted: u32) -> Option<u32> {
        let own = match self.tunnel.or(self.forwards.then_some(ANY))? {
            ANY => wanted,
            own if [ANY, own].contains(&wanted) => own,
            _ => return None,
        };
        match &self.also {
            Some(also) => also.tunnel(own),
            None => Some(own),
        }
    }
    /// Whether nothing limits the places that a forwarding may go to, or listen on.
    pub fn anywhere(&self, listens: bool) -> bool {
        let places = if listens { &self.listens } else { &self.opens };
        let also = self.also.as_ref();
        self.forwards && places.is_empty() && also.is_none_or(|also| also.anywhere(listens))
    }
    /// What a login may do that took this key and then another one: what both let it. Two commands
    /// that differ let it nothing.
    pub fn along(mut self, other: Self) -> Result<Self, String> {
        self.command = match (self.command.take(), &other.command) {
            (Some(own), Some(other)) if own != *other => return Err("two forced commands".into()),
            (own, other) => own.or_else(|| other.clone()),
        };
        self.terminal &= other.terminal;
        self.agent &= other.agent;
        self.display &= other.display;
        self.rc &= other.rc;
        for entry in &other.variables {
            self.variable(entry.clone());
        }
        self.also = Some(Box::new(other));
        Ok(self)
    }
    /// Take a variable. Of several with one name the first counts.
    fn variable(&mut self, entry: Vec<u8>) {
        let name = |entry: &[u8]| entry.split(|b| *b == b'=').next().map(<[u8]>::to_vec);
        if !self.variables.iter().any(|old| name(old) == name(&entry)) {
            self.variables.push(entry);
        }
    }
    /// Leave nothing but the session and its terminal.
    pub fn close(&mut self) {
        (self.forwards, self.agent, self.display) = (false, false, false);
        (self.tunnel, self.also) = (None, None);
    }
    /// Why the key is not good for this client now. `now` tells the time as 14 digits, in UTC or
    /// in the zone of the system.
    pub fn refusal(
        &self,
        from: &Connection,
        now: impl FnOnce(bool) -> String,
    ) -> Option<&'static str> {
        if let Some(list) = &self.from {
            if !patterns::client(list, from.host(), from.address) {
                return Some("the key is not for this address");
            }
        }
        let (until, utc) = self.until.as_ref()?;
        (now(*utc) >= *until).then_some("the key has expired")
    }
    /// What is left of this with a certificate, which has limits of its own and only gives what it
    /// names. An error says why nothing is.
    pub fn within(
        mut self,
        certificate: &Certificate,
        from: Option<IpAddr>,
    ) -> Result<Self, String> {
        for (at, (name, data)) in certificate.limits.iter().enumerate() {
            let wrong =
                |what: &str| format!("the certificate has {what} the limit {}", shown(name));
            // Those before this one are known, so there are few of them.
            if certificate.limits[..at].iter().any(|(old, _)| old == name) {
                return Err(wrong("more than once"));
            }
            let value = || value(data).ok_or_else(|| wrong("malformed data for"));
            match *name {
                b"force-command" => match (&self.command, value()?) {
                    (Some(own), forced) if own != forced => {
                        return Err("two forced commands".into())
                    }
                    (_, forced) => self.command = Some(forced.to_vec()),
                },
                b"source-address" => {
                    let list = value()?;
                    if !from.is_some_and(|from| patterns::networks(list, from)) {
                        return Err("the certificate is not for this address".into());
                    }
                }
                b"verify-required" if data.is_empty() => self.verify = true,
                b"verify-required" => return Err(wrong("malformed data for")),
                name => {
                    let name = shown(name);
                    return Err(format!("the certificate has the unknown limit {name}"));
                }
            }
        }
        // The permissions of OpenSSH have no data. Any other extension means nothing here.
        let ours: [&[u8]; 6] = [
            b"permit-pty",
            b"permit-port-forwarding",
            b"permit-agent-forwarding",
            b"permit-user-rc",
            b"permit-X11-forwarding",
            b"no-touch-required",
        ];
        let extensions = &certificate.extensions;
        let mut wrong = extensions
            .iter()
            .filter(|(name, data)| !data.is_empty() && ours.contains(name));
        if let Some((name, _)) = wrong.next() {
            let name = shown(name);
            return Err(format!("the certificate has malformed data for {name}"));
        }
        let gives = |name: &[u8]| extensions.iter().any(|(own, _)| *own == name);
        self.terminal &= gives(b"permit-pty");
        self.forwards &= gives(b"permit-port-forwarding");
        self.tunnel = self.tunnel.filter(|_| gives(b"permit-port-forwarding"));
        self.agent &= gives(b"permit-agent-forwarding");
        self.display &= gives(b"permit-X11-forwarding");
        self.rc &= gives(b"permit-user-rc");
        self.touch |= !gives(b"no-touch-required");
        Ok(self)
    }
    /// Why the signature is not enough, by what the security key says of its user in it. `wanted`
    /// is what PubkeyAuthOptions has for all keys. One that no security key made has no proof, and
    /// needs none.
    pub fn unproven(&self, proof: Option<Proof>, wanted: &[Vec<u8>]) -> Option<String> {
        let proof = proof?;
        let all = |name: &[u8]| wanted.iter().any(|own| own == name);
        let mut why = Vec::new();
        if (self.touch || all(b"touch-required")) && !proof.touched {
            why.push("user presence (authenticator touch) requirement not met");
        }
        if (self.verify || all(b"verify-required")) && !proof.verified {
            why.push("user verification requirement not met");
        }
        (!why.is_empty()).then(|| why.join("; "))
    }
    /// The options at the start of a line. None when one of them is unknown or wrong: a key
    /// whose limits are not known is no key.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut this = Self::default();
        for (name, value) in granted::options(text).ok()? {
            let name = name.to_ascii_lowercase();
            match (&name[..], value) {
                (b"restrict", None) => {
                    (this.terminal, this.forwards) = (false, false);
                    (this.agent, this.display, this.rc) = (false, false, false);
                }
                (b"pty", None) => this.terminal = true,
                (b"no-pty", None) => this.terminal = false,
                (b"port-forwarding", None) => this.forwards = true,
                (b"no-port-forwarding", None) => this.forwards = false,
                (b"agent-forwarding", None) => this.agent = true,
                (b"no-agent-forwarding", None) => this.agent = false,
                (b"x11-forwarding", None) => this.display = true,
                (b"no-x11-forwarding", None) => this.display = false,
                (b"user-rc", None) => this.rc = true,
                (b"no-user-rc", None) => this.rc = false,
                (b"cert-authority", None) => this.authority = true,
                (b"no-touch-required", None) => this.touch = false,
                (b"verify-required", None) => this.verify = true,
                (b"command", Some(value)) if this.command.is_none() => this.command = Some(value),
                (b"from", Some(value))
                    if this.from.is_none() && patterns::networks_hold(&value) =>
                {
                    this.from = Some(value);
                }
                (b"expiry-time", Some(value)) => {
                    let until = time(&value)?;
                    // The earliest of several counts.
                    this.until = Some(match this.until.take() {
                        Some(old) if old < until => old,
                        _ => until,
                    });
                }
                (b"permitopen", Some(value)) => this.opens.push(Place::read(&value, false)?),
                (b"permitlisten", Some(value)) => this.listens.push(Place::read(&value, true)?),
                (b"environment", Some(value)) => {
                    let end = value.iter().position(|b| *b == b'=')?;
                    let plain = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
                    if end == 0 || !value[..end].iter().all(plain) {
                        return None;
                    }
                    this.variable(value);
                }
                (b"principals", Some(value)) if this.principals.is_none() => {
                    this.principals = Some(value);
                }
                (b"tunnel", Some(value)) => {
                    let any = (value == b"any").then_some(ANY);
                    this.tunnel = Some(any.or_else(|| unit(&value))?);
                }
                _ => return None,
            }
        }
        Some(this)
    }
}
/// A date, or a date and a time, and whether it is in UTC.
fn time(text: &[u8]) -> Option<(String, bool)> {
    let text = std::str::from_utf8(text).ok()?;
    let digits = text.strip_suffix(['Z', 'z']);
    let (digits, utc) = (digits.unwrap_or(text), digits.is_some());
    let fits = matches!(digits.len(), 8 | 12 | 14) && digits.bytes().all(|b| b.is_ascii_digit());
    fits.then(|| (format!("{digits:0<14}"), utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(text: &str) -> Grant {
        Grant::read(text.as_bytes()).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn options_limit_what_a_key_is_good_for() {
        let one =
            grant(r#"Command="echo \"a, b\" c",no-pty,permitopen="[::1]:80",permitopen="h:*""#);
        assert_eq!(one.command.as_deref(), Some(&b"echo \"a, b\" c"[..]));
        assert!(!one.terminal && one.agent && one.permits(true, b"localhost", 9));
        assert!(one.permits(false, b"::1", 80) && one.permits(false, b"h", 7));
        assert!(!one.permits(false, b"::1", 81) && !one.permits(false, b"H", 7));
        let two = grant("restrict,pty,permitlisten=\"8080\"");
        assert!(two.terminal && !two.agent && !two.rc && !two.permits(false, b"h", 1));
        let three = grant(r#"environment="A=1",environment="B=x=y",environment="A=2",no-user-rc"#);
        assert_eq!(three.variables, [&b"A=1"[..], b"B=x=y"]);
        assert!(!three.rc && grant("restrict,user-rc").rc);
        assert!(three.display && !two.display && !grant("no-X11-forwarding").display);
        assert!(grant("restrict,X11-forwarding").display);
        let both = grant("pty").along(grant("no-X11-forwarding"));
        assert!(!both.unwrap().display);
    }

    /// As the original decides, in the lines, the certificates, and PubkeyAuthOptions.
    #[test]
    fn a_security_key_proves_what_the_configuration_wants() {
        let authority = [0; 40];
        let certificate = |limits: &[&'static [u8]], extensions: &[&'static [u8]]| {
            let mut own = Certificate::new(b"key", &authority);
            let bare = |all: &[&'static [u8]]| all.iter().map(|name| (*name, &b""[..])).collect();
            (own.limits, own.extensions) = (bare(limits), bare(extensions));
            own
        };
        // Whether one without a touch, one with it, and one with a known user get in.
        let takes = |own: &Grant, wanted: &[&[u8]]| {
            let wanted: Vec<_> = wanted.iter().map(|own| own.to_vec()).collect();
            [(false, false), (true, false), (true, true)].map(|(touched, verified)| {
                own.unproven(Some(Proof { touched, verified }), &wanted)
                    .is_none()
            })
        };
        let (soft, usual, strict) = ([true; 3], [false, true, true], [false, false, true]);
        let read = |line: &str| match line {
            "" => Grant::default(),
            line => grant(line),
        };
        for (line, want) in [
            ("", usual),
            ("no-touch-required", soft),
            ("verify-required", strict),
            ("no-touch-required,verify-required", strict),
        ] {
            assert_eq!(takes(&read(line), &[]), want, "{line}");
            assert_eq!(takes(&read(line), &[b"none"]), want, "{line}");
            assert!(!takes(&read(line), &[b"touch-required"])[0], "{line}");
            assert_eq!(takes(&read(line), &[b"verify-required"]), strict, "{line}");
            // Other keys have nothing to prove.
            assert!(read(line)
                .unproven(None, &[b"verify-required".to_vec()])
                .is_none());
        }
        let none = certificate(&[], &[]);
        let light = certificate(&[], &[b"no-touch-required"]);
        let heavy = certificate(&[b"verify-required"], &[b"no-touch-required"]);
        for (own, line, want) in [
            // The authority in a line has to allow it as well as the certificate.
            (&none, Some("no-touch-required"), usual),
            (&light, Some(""), usual),
            (&light, Some("no-touch-required"), soft),
            (&light, Some("verify-required"), strict),
            (&heavy, Some("no-touch-required"), strict),
            (&none, None, usual),
            (&light, None, soft),
            (&heavy, None, strict),
        ] {
            let base = line.map_or_else(Grant::of_certificate, read);
            let left = base.within(own, None).unwrap();
            assert_eq!(takes(&left, &[]), want, "{line:?}");
        }
    }

    #[test]
    fn listeners_go_by_a_pattern_of_the_host() {
        let grant = grant(r#"permitlisten="8080",permitlisten="local*:90""#);
        assert!(grant.permits(true, b"0.0.0.0", 8080) && grant.permits(true, b"localhost", 90));
        assert!(!grant.permits(true, b"localhost", 91) && !grant.permits(true, b"::1", 90));
    }

    #[test]
    fn a_tunnel_has_the_device_of_the_key() {
        for (line, any, five) in [
            ("pty", Some(ANY), Some(5)),
            ("tunnel=\"5\"", Some(5), Some(5)),
            ("tunnel=\"6\"", Some(6), None),
            ("tunnel=\"5\",tunnel=\"6\"", Some(6), None),
            ("restrict", None, None),
            ("no-port-forwarding", None, None),
            ("restrict,port-forwarding", Some(ANY), Some(5)),
            ("restrict,tunnel=\"5\"", Some(5), Some(5)),
            ("restrict,tunnel=\"any\"", Some(ANY), Some(5)),
        ] {
            let own = grant(line);
            assert_eq!((own.tunnel(ANY), own.tunnel(5)), (any, five), "{line}");
            // With a certificate, both have a say.
            let both = |other| grant(line).along(grant(other)).unwrap().tunnel(ANY);
            assert_eq!(both("restrict"), None, "{line}");
            assert_eq!(both("tunnel=\"5\""), any.and(five), "{line}");
        }
        let mut none = grant("tunnel=\"5\"");
        none.close();
        assert_eq!(none.tunnel(5), None);
    }

    // A key with an option that is not known is no key: the option could be a limit.
    #[test]
    fn unknown_options_and_wrong_ones_leave_the_key_out() {
        for text in [
            "",
            "no-shell",
            "command",
            "command=x",
            "command=\"x",
            "pty=\"1\"",
            "pty,",
            "restrict pty",
            "from=\"10.0.0.0/33\"",
            "expiry-time=\"2026\"",
            "permitopen=\"80\"",
            "command=\"a\",command=\"b\"",
            "tunnel=\"\"",
            "tunnel=\"0:1\"",
            "tunnel=\"2147483646\"",
            "environment=\"A\"",
            "environment=\"=x\"",
            "environment=\"A-B=x\"",
        ] {
            assert_eq!(Grant::read(text.as_bytes()), None, "{text}");
        }
    }

    #[test]
    fn a_key_is_good_for_its_addresses_and_until_its_time() {
        let now = |_| "20261225120000".to_owned();
        let nobody = Connection::default();
        let at = |text: &str| Connection {
            address: Some(text.parse().unwrap()),
            name: b"h.example".to_vec().into(),
            ..Connection::default()
        };
        let from = grant("from=\"10.0.0.0/8,!10.1.1.1,H.*\"");
        for (address, good) in [("10.2.0.1", true), ("10.1.1.1", false), ("11.0.0.1", true)] {
            assert_eq!(from.refusal(&at(address), now).is_none(), good, "{address}");
        }
        assert!(from.refusal(&nobody, now).is_some());
        for (time, good) in [
            ("20261226", true),
            ("20261225", false),
            ("202612251201Z", true),
            ("20261225115959", false),
        ] {
            let grant = grant(&format!("expiry-time=\"{time}\""));
            assert_eq!(grant.refusal(&nobody, now).is_none(), good, "{time}");
        }
    }
}
