//! The small responder: it answers from the database of `openssl ca`.
use super::{
    data::{self, Id, Request, Response, Told, Who},
    issuers, pair, Result,
};
use crate::{
    args::Args,
    ca::{long_time, Book, Revoked},
    digests::{self, Kind},
    ext, fail, fault, files, keys, make,
    make::How,
    text,
};
use bu_cipher::private::Private;
use bu_tls::x509::View;
use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex, PoisonError},
};

/// What tells one state of a file from another.
type Stamp = (u64, u64, i64, i64);
type Known = HashMap<String, Option<Revoked>>;
/// The database, which is read once more when its file has changed.
struct Index {
    path: OsString,
    now: Mutex<(Option<Stamp>, Arc<Known>)>,
}
impl Index {
    fn stamp(&self) -> Option<Stamp> {
        let own = std::fs::metadata(&self.path).ok()?;
        Some((own.ino(), own.len(), own.mtime(), own.mtime_nsec()))
    }
    fn read(&self) -> Result<Known> {
        let shown = self.path.to_string_lossy();
        let stuck = |why: String| {
            fault(format!(
                "ocsp: {why}\nProblem with index file: {shown} (could not load/parse file)"
            ))
        };
        let raw = files::read(Some(&self.path)).map_err(|e| stuck(bu_diag::file_error(&e)))?;
        Book::known(&String::from_utf8_lossy(&raw)).map_err(stuck)
    }
    fn known(&self) -> Result<Arc<Known>> {
        let mut own = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let stamp = self.stamp();
        if stamp.is_none() || stamp != own.0 {
            *own = (None, Arc::new(self.read()?));
            own.0 = stamp;
        }
        Ok(Arc::clone(&own.1))
    }
}

pub struct Office {
    index: Index,
    issuers: Vec<Vec<u8>>,
    certificate: Vec<u8>,
    key: Private,
    how: How,
    /// What goes with the signature.
    others: Vec<Vec<u8>>,
    by_key: bool,
    is_bad: bool,
    digest: Option<Kind>,
    /// The seconds until there is more to know.
    span: Option<i64>,
}
impl Office {
    pub fn open(own: &Args) -> Result<Self> {
        let value = |name| own.value(name);
        let (Some(path), Some(_), Some(signer)) = (value("index"), value("CA"), value("rsigner"))
        else {
            return fail("Responder mode requires certificate, key, and CA.");
        };
        let index = Index {
            path: path.to_owned(),
            now: Mutex::new((None, Arc::default())),
        };
        index.known()?;
        let kind = |option: &str| match own.text(option) {
            None => Ok(None),
            Some(name) if digests::is(&name) => digests::chosen(&[name.into_owned()]),
            Some(name) => Err(own.wrong(&format!("Unknown option or message digest: {name}"))),
        };
        let (digest, signs) = (kind("rcid")?, kind("rmd")?);
        let how = How::read(signs, &own.all("rsigopt"))?;
        let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
        let names = [signer, value("rkey").unwrap_or(signer)];
        let (certificate, key) = pair(
            names,
            password.as_ref(),
            "responder",
            "Error signing the response",
        )?;
        let mut all = Vec::new();
        for (option, path) in &own.given {
            if *option == "CA" {
                all.extend(issuers(path, "CA certificates")?);
            }
        }
        let mut others = vec![certificate.clone()];
        if let Some(path) = value("rother") {
            others.extend(issuers(path, "responder other certificates")?);
        }
        if own.has("resp_no_certs") {
            others.clear();
        }
        let minutes = own.number("nmin").unwrap_or(0).saturating_mul(60);
        let days = own.number("ndays").unwrap_or(0).saturating_mul(make::DAY);
        Ok(Self {
            index,
            issuers: all,
            certificate,
            key,
            how,
            others,
            by_key: own.has("resp_key_id"),
            is_bad: own.has("badsig"),
            digest,
            span: Some(minutes.saturating_add(days)).filter(|own| *own > 0),
        })
    }
    /// The response to a request, whatever that is.
    pub fn answer(&self, raw: &[u8]) -> Result<Vec<u8>> {
        // The numbers are those of section 4.2.1.
        let Some(request) = Request::read(raw).filter(|own| !own.ids.is_empty()) else {
            return Ok(Response::failure(1));
        };
        let known = self.index.known()?;
        let views: Vec<_> = self
            .issuers
            .iter()
            .filter_map(|own| View::read(own))
            .collect();
        let told = |id: &Id| {
            let issuer = views.iter().find(|own| id.is_by(own));
            let entry = issuer.and_then(|_| known.get(&text::serial(id.serial)));
            let renamed = self.digest.zip(issuer);
            let renamed = renamed.and_then(|(kind, own)| Id::make(kind, own, id.serial));
            let revoked =
                entry.map(|own| own.as_ref().map(|own| (long_time(own.time), own.reason)));
            Told {
                id: renamed.unwrap_or_else(|| id.raw.to_vec()),
                known: revoked,
                extensions: entry
                    .and_then(Option::as_ref)
                    .map(Revoked::details)
                    .unwrap_or_default(),
            }
        };
        let all: Vec<_> = request.ids.iter().map(|own| told(&own.0)).collect();
        let own = View::read(&self.certificate);
        let name = own.as_ref().map_or(&[][..], |own| own.subject);
        let key = own.as_ref().map(|own| keys::identifier(own.info));
        let who = match &key {
            Some(key) if self.by_key => Who::Key(key),
            _ => Who::Name(name),
        };
        let nonce = request.nonce();
        let nonce = nonce.map(|own| ext::Own::new(data::NONCE, false, own.to_vec()));
        let now = make::now();
        let until = self.span.map(|span| long_time(now.saturating_add(span)));
        let nonce: Vec<_> = nonce.into_iter().collect();
        let text = Response::text(who, &long_time(now), until.as_deref(), &all, &nonce);
        let mut signed = self.how.sign(&self.key, text)?;
        if let Some(last) = signed.last_mut().filter(|_| self.is_bad) {
            *last ^= 1;
        }
        let basic = data::with_certificates(&signed, &self.others);
        Ok(Response::whole(&basic))
    }
}
