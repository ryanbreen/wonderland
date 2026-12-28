//! Clients that show a certificate, as ngx_http_ssl_module has them: who gets in, and what an
//! application hears of them.
use crate::{
    conf::Settings,
    listen,
    log::since_epoch,
    tls::{self, Fault},
};
use bu_cipher::pem;
use bu_tls::{
    server::{Agreed, Caller, Callers, Keeps},
    Card,
};
use std::{collections::HashMap, rc::Rc};

/// What ssl_verify_client says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demand {
    Off,
    On,
    Optional,
    /// One that no one vouches for is good enough.
    Unknown,
}

/// What decides about the clients of a server: files, how deep a chain can go, and whether one that
/// no one vouches for may come back with its session.
type Terms = ([Option<Vec<u8>>; 3], usize, bool);
fn terms(settings: &Settings) -> Terms {
    let files = [
        &settings.ssl_client_certificate,
        &settings.ssl_trusted_certificate,
        &settings.ssl_crl,
    ];
    let any = settings.ssl_verify_client == Demand::Unknown;
    (files.map(Clone::clone), settings.ssl_verify_depth, any)
}

/// Those that were made, so that two servers with the same files share them.
#[derive(Default)]
pub struct Made(HashMap<(Terms, Keeps), Rc<Callers>>);
impl Made {
    /// Whose clients a server takes, or nothing where it asks for no certificate.
    pub fn find(&mut self, settings: &Settings) -> Result<Option<Rc<Callers>>, Fault> {
        let demand = settings.ssl_verify_client;
        let is_off = demand == Demand::Off;
        let keeps = match demand {
            Demand::Off | Demand::On => Keeps::Good,
            Demand::Optional => Keeps::Silent,
            Demand::Unknown => Keeps::Unknown,
        };
        let key = (terms(settings), keeps);
        let ([shown, trusted, lists], depth, any) = &key.0;
        if !is_off && !any && shown.is_none() {
            return tls::fail("no ssl_client_certificate for ssl_verify_client".into());
        }
        if let Some(own) = self.0.get(&key).filter(|_| !is_off) {
            return Ok(Some(Rc::clone(own)));
        }
        // Without a demand, nobody looks at the first file.
        let shown = match shown.as_ref().filter(|_| !is_off) {
            Some(path) => tls::authorities("client certificates", path)?,
            None => Vec::new(),
        };
        let trusted = match trusted {
            Some(path) => tls::authorities("trusted certificates", path)?,
            None => Vec::new(),
        };
        let revoked = match lists {
            Some(path) => Some(tls::revoked(path)?.0),
            None => None,
        };
        if is_off {
            return Ok(None);
        }
        let own = Callers::new(&shown, &trusted, revoked.as_deref(), *depth, keeps);
        let Some(own) = own.map(Rc::new) else {
            return tls::fail("the revoked certificates are not usable".into());
        };
        self.0.insert(key, Rc::clone(&own));
        Ok(Some(own))
    }
}

/// Why a client does not get in: a code, and what the log says.
pub struct Refusal(pub u16, pub String);

/// Whether the client of a connection may ask a server with these settings, at an address with
/// these servers. HOST is the name that the request has, and FIRST the settings of the server that
/// the handshake was about.
pub fn admit(
    agreed: &Agreed,
    site: &listen::Site,
    host: &[u8],
    settings: &Settings,
    first: &Settings,
) -> Result<(), Refusal> {
    let demand = settings.ssl_verify_client;
    if demand == Demand::Off {
        return Ok(());
    }
    // What the client showed was for another server, whose own demands may be less.
    let name = agreed.name.as_deref().filter(|_| site.servers.len() > 1);
    let name = name.filter(|name| site.names.find(name, name).is_some());
    let is_other = match name {
        Some(name) => name != host,
        // The original lets a client in here that another server would have turned away.
        None => agreed.caller.is_some() && terms(settings) != terms(first),
    };
    if is_other {
        let text = "client attempted to request the server name different from the one that was \
                    negotiated";
        return Err(Refusal(421, text.into()));
    }
    match &agreed.caller {
        Some(caller) if caller.is_good() => Ok(()),
        Some(caller) if demand == Demand::Unknown && caller.is_unknown() => Ok(()),
        Some(caller) => Err(Refusal(
            495,
            format!(
                "client SSL certificate verify error: ({}:{})",
                caller.verdict,
                caller.text()
            ),
        )),
        None if demand == Demand::On => Err(Refusal(
            496,
            "client sent no required SSL certificate".into(),
        )),
        None => Ok(()),
    }
}

/// A variable about the client.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detail {
    Certificate,
    Escaped,
    Raw,
    Fingerprint,
    Issuer,
    OldIssuer,
    Subject,
    OldSubject,
    Serial,
    Start,
    End,
    Remain,
    Verified,
}
impl Detail {
    pub fn of(self, caller: Option<&Caller>) -> Option<Vec<u8>> {
        let Some(caller) = caller else {
            return (self == Self::Verified).then(|| b"NONE".into());
        };
        let raw = &caller.certificate;
        let text = || pem::encode("CERTIFICATE", raw);
        let card = || Card::read(raw);
        Some(match self {
            Self::Verified if caller.is_good() => b"SUCCESS".into(),
            Self::Verified => format!("FAILED:{}", caller.text()).into(),
            Self::Raw => text().into(),
            // Each line but the first begins with a tab, for the old way to break the line of a
            // field.
            Self::Certificate => text().trim_end().replace('\n', "\n\t").into(),
            Self::Escaped => {
                let mut out = Vec::new();
                for byte in text().bytes() {
                    match byte {
                        b'-' | b'.' | b'_' | b'~' => out.push(byte),
                        byte if byte.is_ascii_alphanumeric() => out.push(byte),
                        byte => out.extend(format!("%{byte:02X}").bytes()),
                    }
                }
                out
            }
            Self::Fingerprint => {
                let mut digest = bu_hash::new("sha1", None)?;
                digest.update(raw);
                let digits = digest.finish().into_iter();
                let digits: String = digits.map(|byte| format!("{byte:02x}")).collect();
                digits.into()
            }
            Self::Issuer => card()?.issuer,
            Self::OldIssuer => card()?.old_issuer,
            Self::Subject => card()?.subject,
            Self::OldSubject => card()?.old_subject,
            Self::Serial => card()?.serial.into(),
            Self::Start => card()?.start.into(),
            Self::End => card()?.end.into(),
            Self::Remain => {
                let left = card()?.until - since_epoch().as_secs() as i64;
                (left / 86400).max(0).to_string().into()
            }
        })
        .filter(|value: &Vec<u8>| !value.is_empty())
    }
}
