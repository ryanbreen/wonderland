//! Clients that show a certificate, as ngx_http_ssl_module has them: who gets in, and what an
//! application hears of them.
use crate::{
    conf::Settings,
    log::since_epoch,
    tls::{self, Fault},
};
use bu_cipher::pem;
use bu_tls::{
    server::{Agreed, Asks, Caller, Callers, Keeps},
    Card,
};
use std::{collections::HashMap, rc::Rc};

/// What ssl_verify_client says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Demand {
    Off,
    On,
    Optional,
    /// One that no one vouches for is good enough.
    Unknown,
}

/// All that a server says of the certificates of its clients: whether it wants one, the files, and
/// how deep a chain can go, and what a responder has to know.
type Terms = (Demand, [Option<Vec<u8>>; 3], usize, Asks);

/// What came of the terms of servers, so that nobody reads the same files for each of them.
#[derive(Default)]
pub struct Made(HashMap<Terms, Option<Rc<Callers>>>);
impl Made {
    /// Whose clients a server with these settings takes, or nothing where it asks for no
    /// certificate.
    pub fn find(&mut self, settings: &Settings) -> Result<Option<Rc<Callers>>, Fault> {
        let files = [
            &settings.ssl_client_certificate,
            &settings.ssl_trusted_certificate,
            &settings.ssl_crl,
        ];
        let demand = settings.ssl_verify_client;
        let (depth, asks) = (settings.ssl_verify_depth, settings.ssl_ocsp);
        let key = (demand, files.map(Clone::clone), depth, asks);
        if let Some(own) = self.0.get(&key) {
            return Ok(own.clone());
        }
        let own = Self::make(&key)?;
        self.0.insert(key, own.clone());
        Ok(own)
    }
    fn make(
        (demand, [shown, trusted, lists], depth, asks): &Terms,
    ) -> Result<Option<Rc<Callers>>, Fault> {
        let is_off = *demand == Demand::Off;
        if matches!(demand, Demand::On | Demand::Optional) && shown.is_none() {
            return tls::fail("no ssl_client_certificate for ssl_verify_client".into());
        }
        if *demand == Demand::Unknown && *asks != Asks::None {
            let text = "\"ssl_ocsp\" is incompatible with \"ssl_verify_client optional_no_ca\"";
            return tls::fail(text.into());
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
        let keeps = match demand {
            Demand::Off => return Ok(None),
            Demand::On => Keeps::Good,
            Demand::Optional => Keeps::Silent,
            Demand::Unknown => Keeps::Unknown,
        };
        match Callers::new(&shown, &trusted, revoked.as_deref(), *depth, keeps) {
            Some(own) => Ok(Some(Rc::new(own.look_up(*asks)))),
            None => tls::fail("the revoked certificates are not usable".into()),
        }
    }
}

/// Why a client does not get in: a code, and what the log says.
pub struct Refusal(pub u16, pub String);

/// Whether the client of a connection may ask a server that says DEMAND. OTHER is what another
/// server says, if the handshake was about that one: a client with or without a certificate is for
/// that one alone, as soon as either of the two asks for certificates.
pub fn admit(agreed: &Agreed, demand: Demand, other: Option<Demand>) -> Result<(), Refusal> {
    if other.is_some_and(|other| [demand, other] != [Demand::Off; 2]) {
        let text = "client attempted to request the server name different from the one that was \
                    negotiated";
        return Err(Refusal(421, text.into()));
    }
    match &agreed.caller {
        _ if demand == Demand::Off => Ok(()),
        Some(caller) if caller.is_good() => Ok(()),
        Some(caller) if demand == Demand::Unknown && caller.is_unknown() => Ok(()),
        Some(caller) => {
            let what = match caller.refusal {
                Some(text) => text.into(),
                None => format!("({}:{})", caller.verdict, caller.text()),
            };
            let text = format!("client SSL certificate verify error: {what}");
            Err(Refusal(495, text))
        }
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
