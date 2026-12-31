//! The options of the mail server, which are those lines of the configuration that begin with O.
use crate::shown;
use std::{net::IpAddr, path::PathBuf, time::Duration};

/// A port where the server waits for others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub address: IpAddr,
    pub number: u16,
    /// TLS from the first byte, as on port 465.
    pub tls: bool,
    /// Whether STARTTLS is on offer.
    pub upgrade: bool,
    /// Whether the server goes on when this port cannot be had.
    pub optional: bool,
}

/// What the server does not answer (PrivacyOptions), and what it does not tell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Privacy {
    /// Whether MAIL has to wait for HELO or EHLO.
    pub hello: bool,
    pub no_verify: bool,
    pub no_expand: bool,
    pub no_receipts: bool,
    pub no_body: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub ports: Vec<Port>,
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
    /// The largest message, or 0 for any.
    pub largest: u64,
    pub recipients: usize,
    /// How many connections there can be at once, and how many from one address.
    pub children: usize,
    pub each: usize,
    /// How many connections there can be in a second, or 0 for any.
    pub rate: usize,
    /// After how many wrong recipients each further one waits.
    pub wrong: usize,
    pub hops: usize,
    /// When the sender hears that a message still waits, and when it goes back.
    pub warn: Option<i64>,
    pub patience: i64,
    /// How long the server waits for a command, and for the next part of a message.
    pub command: Duration,
    pub block: Duration,
    pub privacy: Privacy,
    pub free: u64,
    pub pid: PathBuf,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            ports: Vec::new(),
            certificate: None,
            key: None,
            largest: 100 << 20,
            recipients: 1000,
            children: 40,
            each: 10,
            rate: 0,
            wrong: 3,
            hops: 25,
            warn: Some(4 * 3600),
            patience: 5 * 86400,
            command: Duration::from_secs(300),
            block: Duration::from_secs(180),
            privacy: Privacy {
                hello: true,
                no_expand: true,
                ..Privacy::default()
            },
            free: 100,
            pid: "/run/sendmail.pid".into(),
        }
    }
}

/// The ports without a line that names one. Other hosts reach none of them.
fn usual() -> Port {
    Port {
        name: "MTA".into(),
        address: IpAddr::from([127, 0, 0, 1]),
        number: 25,
        tls: false,
        upgrade: true,
        optional: false,
    }
}

impl Rules {
    pub fn doors(&self) -> Vec<Port> {
        if self.ports.is_empty() {
            vec![usual()]
        } else {
            self.ports.clone()
        }
    }

    /// Set an option. The answer is false when the server has none of this name.
    pub fn set(&mut self, name: &[u8], value: &[u8]) -> Result<bool, String> {
        let text = || String::from_utf8_lossy(value).into_owned();
        let wrong = || format!("option {}: a wrong value {}", shown(name), shown(value));
        let number = || text().parse::<u64>().map_err(|_| wrong());
        let count = || Ok::<_, String>(usize::try_from(number()?).unwrap_or(usize::MAX));
        // For these, no limit is 0.
        let most = || Ok::<_, String>(match count()? { 0 => usize::MAX, most => most });
        let seconds = |unit| crate::options::seconds(value, unit).ok_or_else(wrong);
        let path = || (!value.is_empty()).then(|| PathBuf::from(text()));
        match name.to_ascii_lowercase().as_slice() {
            b"daemonportoptions" => self.ports.push(port(value).map_err(|why| {
                format!("option DaemonPortOptions: {why}")
            })?),
            b"servercertfile" => self.certificate = path(),
            b"serverkeyfile" => self.key = path(),
            b"maxmessagesize" => self.largest = number()?,
            b"maxrecipientspermessage" => self.recipients = most()?,
            b"maxdaemonchildren" => self.children = most()?,
            b"connectionratethrottle" => self.rate = count()?,
            b"badrcptthrottle" => self.wrong = most()?,
            b"maxhopcount" => self.hops = count()?,
            b"minfreeblocks" => self.free = number()?,
            b"pidfile" => self.pid = path().ok_or_else(wrong)?,
            b"timeout.queuewarn" => {
                self.warn = Some(seconds(3600)?).filter(|seconds| *seconds > 0);
            }
            b"timeout.queuereturn" => {
                self.patience = match value.to_ascii_lowercase().as_slice() {
                    b"now" => 0,
                    _ => seconds(86400)?,
                };
            }
            b"timeout.command" => self.command = span(seconds(60)?),
            b"timeout.datablock" => self.block = span(seconds(60)?),
            b"privacyoptions" => self.privacy = privacy(value)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// A wait of no time would end each connection, and one without an end is none.
fn span(seconds: i64) -> Duration {
    Duration::from_secs(seconds.clamp(1, 86400).unsigned_abs())
}

fn words(value: &[u8]) -> impl Iterator<Item = String> + '_ {
    let word = |part: &[u8]| String::from_utf8_lossy(part.trim_ascii()).into_owned();
    value.split(|&b| b == b',').map(word).filter(|word| !word.is_empty())
}

fn privacy(value: &[u8]) -> Result<Privacy, String> {
    let mut set = Privacy::default();
    for word in words(value) {
        match word.to_ascii_lowercase().as_str() {
            "needmailhelo" => set.hello = true,
            "novrfy" => set.no_verify = true,
            "noexpn" => set.no_expand = true,
            "goaway" => {
                (set.hello, set.no_verify, set.no_expand) = (true, true, true);
            }
            "noreceipts" => set.no_receipts = true,
            "nobodyreturn" => set.no_body = true,
            // What these ask for holds here in any case.
            "public" | "needexpnhelo" | "needvrfyhelo" | "noverb" | "noetrn" | "authwarnings"
            | "restrictmailq" | "restrictqrun" | "restrictexpand" | "noactualrecipient" => {}
            _ => return Err(format!("option PrivacyOptions: {} is not known", word.escape_debug())),
        }
    }
    Ok(set)
}

/// The value of one DaemonPortOptions.
fn port(value: &[u8]) -> Result<Port, String> {
    let mut port = Port {
        name: "MTA".into(),
        address: IpAddr::from([0, 0, 0, 0]),
        ..usual()
    };
    let mut named = None;
    let mut six = false;
    for word in words(value) {
        let (key, value) = word.split_once('=').unwrap_or((&word, ""));
        let value = value.trim();
        let odd = || format!("{} is not supported", word.escape_debug());
        // The original looks at the first letter alone. Whole names tell what was meant.
        match key.trim().to_ascii_lowercase().as_str() {
            "name" | "n" => port.name = value.replace(char::is_control, "?"),
            "port" | "p" => {
                let known = match value {
                    "smtp" => Some(25),
                    "submission" => Some(587),
                    "smtps" | "submissions" => Some(465),
                    name => bu_inet::service(name.as_bytes(), b"tcp").ok(),
                };
                port.number = known.ok_or_else(odd)?;
            }
            "addr" | "address" | "a" => {
                let value = value.strip_prefix("IPv6:").unwrap_or(value);
                named = Some(bu_inet::parse_ip(value.as_bytes()).ok_or_else(odd)?);
            }
            "family" | "f" => match value.to_ascii_lowercase().as_str() {
                "inet" => six = false,
                "inet6" => six = true,
                _ => return Err(odd()),
            },
            "modifier" | "modifiers" | "m" => {
                for letter in value.chars() {
                    match letter {
                        's' => port.tls = true,
                        'S' => port.upgrade = false,
                        'O' => port.optional = true,
                        // There is no AUTH and no ETRN, addresses are not made whole by DNS, and
                        // what goes out does not depend on where a message came in.
                        'A' | 'E' | 'C' => {}
                        _ => return Err(format!("the modifier {} is not supported", letter.escape_debug())),
                    }
                }
            }
            // The system has its own size for these.
            "listen" | "l" => {}
            _ => return Err(odd()),
        }
    }
    port.address = match named {
        Some(address) => address,
        None if six => IpAddr::from([0u16; 8]),
        None => port.address,
    };
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_ports() {
        let mut rules = Rules::default();
        assert_eq!(rules.doors(), [usual()]);
        assert!(rules.doors()[0].address.is_loopback());
        let lines = [
            "Family=inet, Name=OUT, Port=smtp",
            "Port=465, Family=inet6, M=sE",
            "Addr=192.0.2.1,Port=2525,Modifier=SO",
        ];
        for line in lines {
            assert_eq!(rules.set(b"DaemonPortOptions", line.as_bytes()), Ok(true));
        }
        let [one, two, three] = &rules.doors()[..] else {
            panic!("three ports");
        };
        assert_eq!((one.address.to_string().as_str(), one.number), ("0.0.0.0", 25));
        assert_eq!((two.address.to_string().as_str(), two.number, two.tls), ("::", 465, true));
        assert!(three.optional && !three.upgrade && three.number == 2525);
        // A port that would need logins must not open without them.
        for wrong in ["Port=587, M=Ea", "Port=x!", "Addr=nowhere", "Family=unix", "X=1"] {
            assert!(rules.set(b"daemonportoptions", wrong.as_bytes()).is_err(), "{wrong}");
        }
        for (name, value) in [
            ("MaxMessageSize", "5000"),
            ("Timeout.queuewarn", "4h"),
            ("Timeout.queuereturn", "2"),
            ("Timeout.command", "1m30s"),
            ("MaxDaemonChildren", "0"),
            ("PrivacyOptions", "goaway, noreceipts"),
        ] {
            assert_eq!(rules.set(name.as_bytes(), value.as_bytes()), Ok(true), "{name}");
        }
        assert_eq!((rules.largest, rules.warn, rules.patience), (5000, Some(14400), 172_800));
        assert_eq!((rules.command.as_secs(), rules.children), (90, usize::MAX));
        assert!(rules.privacy.no_verify && rules.privacy.no_receipts);
        assert_eq!(rules.set(b"HoldExpensive", b"True"), Ok(false));
        assert!(rules.set(b"MaxMessageSize", b"big").is_err());
        assert!(rules.set(b"PrivacyOptions", b"nosuch").is_err());
    }
}
