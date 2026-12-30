//! Lists of revoked certificates (RFC 5280 section 5), from a file that the
//! user names.
use super::{signature_algorithm, Certificate, Der};
use bu_cipher::pem::{decode, texts};

/// The lists of a file.
pub struct Revocations(Vec<Vec<u8>>);
impl Revocations {
    /// Read the lists of a PEM file. None when it holds none, or one that is
    /// broken.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut lists = Vec::new();
        for (label, body) in texts(text) {
            if label == b"X509 CRL" {
                let raw = decode(body)?;
                List::parse(&raw)?;
                lists.push(raw);
            }
        }
        (!lists.is_empty()).then_some(Self(lists))
    }
    /// Those of these lists, each in DER, that can be read. None without any.
    pub fn of(lists: Vec<Vec<u8>>) -> Option<Self> {
        let lists: Vec<_> = lists
            .into_iter()
            .filter(|raw| List::parse(raw).is_some())
            .collect();
        (!lists.is_empty()).then_some(Self(lists))
    }
    /// Whether the lists of `issuer` leave out this certificate, which it
    /// signed. A failure is one of the numbers of `path::text`.
    pub(super) fn check(
        &self,
        own: &Certificate,
        issuer: &Certificate,
        now: i64,
    ) -> Result<(), u8> {
        let lists = self.0.iter().filter_map(|raw| List::parse(raw));
        let lists = lists.filter(|list| list.issuer == own.issuer && !list.delta);
        let mut answer = None;
        for list in lists {
            match list.check(own, issuer, now) {
                // One list that has it is enough.
                Err(23) => return Err(23),
                Ok(()) => answer = Some(Ok(())),
                Err(why) => answer = answer.or(Some(Err(why))),
            }
        }
        answer.unwrap_or(Err(3))
    }
    /// Whether any list has this certificate, by its issuer and its number. The
    /// dates of a list and who signed it do not matter, as in GnuTLS.
    pub(super) fn has(&self, own: &Certificate) -> bool {
        let lists = self.0.iter().filter_map(|raw| List::parse(raw));
        lists
            .filter(|list| list.issuer == own.issuer)
            .any(|list| list.names(own) != Some(false))
    }
}

/// What a list covers (section 5.2.5).
#[derive(Default)]
struct Scope<'a> {
    /// The names of the point that distributes it, and no other part of it.
    point: Option<&'a [u8]>,
    users: bool,
    authorities: bool,
    /// Only some reasons, other issuers, or no certificates of public keys.
    partial: bool,
}
struct List<'a> {
    signed: &'a [u8],
    algorithm: &'a [u8],
    signature: &'a [u8],
    issuer: &'a [u8],
    from: i64,
    until: Option<i64>,
    entries: &'a [u8],
    scope: Scope<'a>,
    /// Only what changed since another list.
    delta: bool,
    /// A critical extension that is unknown here.
    strange: bool,
}
impl<'a> List<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        let (signed, body) = seq.element(48)?;
        let algorithm = seq.seq()?.0;
        let signature = seq.aligned_bits()?;
        seq.end()?;
        let mut body = Der(body);
        if body.peek() == Some(2) {
            body.integer()?;
        }
        if body.seq()?.0 != algorithm {
            return None;
        }
        let mut list = Self {
            signed,
            algorithm,
            signature,
            issuer: body.element(48)?.0,
            from: body.time()?,
            until: None,
            entries: &[],
            scope: Scope::default(),
            delta: false,
            strange: false,
        };
        if matches!(body.peek(), Some(23 | 24)) {
            list.until = Some(body.time()?);
        }
        if body.peek() == Some(48) {
            list.entries = body.seq()?.0;
        }
        if body.peek() == Some(0xa0) {
            list.extensions(Der::sequence(body.read(0xa0)?)?)?;
        }
        body.end()?;
        Some(list)
    }
    fn extensions(&mut self, mut entries: Der<'a>) -> Option<()> {
        while entries.peek().is_some() {
            let mut ext = entries.seq()?;
            let oid = ext.oid()?;
            let critical = ext.flag()?;
            let value = ext.read(4)?;
            ext.end()?;
            match oid {
                [85, 29, 27] => self.delta = true,
                [85, 29, 28] => self.scope = scope(value)?,
                _ => self.strange |= critical,
            }
        }
        Some(())
    }
    fn check(&self, own: &Certificate, issuer: &Certificate, now: i64) -> Result<(), u8> {
        let scope = &self.scope;
        let point = scope.point.is_none_or(|point| {
            let mut shared = Der(point);
            let mut any = false;
            while let Some((name, _)) = shared.peek().and_then(|tag| shared.element(tag)) {
                any |= own.points().contains(&name);
            }
            any
        });
        if scope.partial
            || (if own.ca {
                scope.users
            } else {
                scope.authorities
            })
            || !point
        {
            return Err(44);
        }
        if self.strange {
            return Err(36);
        }
        if issuer.usage & 2 == 0 {
            return Err(35);
        }
        if self.from > now {
            return Err(11);
        }
        if self.until.is_some_and(|until| until < now) {
            return Err(12);
        }
        let algorithm = signature_algorithm(Der(self.algorithm)).ok_or(8)?;
        if !issuer.key.verifies(algorithm, self.signed, self.signature) {
            return Err(8);
        }
        match self.names(own).ok_or(8)? {
            true => Err(23),
            false => Ok(()),
        }
    }
    /// Whether the entries have this certificate, and None if they are broken.
    fn names(&self, own: &Certificate) -> Option<bool> {
        let mut entries = Der(self.entries);
        while entries.peek().is_some() {
            if entries.seq()?.read(2)? == own.serial {
                return Some(true);
            }
        }
        Some(false)
    }
}
fn scope(value: &[u8]) -> Option<Scope<'_>> {
    let mut seq = Der::sequence(value)?;
    let mut scope = Scope::default();
    while let Some(tag) = seq.peek() {
        let value = seq.read(tag)?;
        let on = || (value.len() == 1).then_some(value != [0]);
        match tag {
            0xa0 => {
                let mut name = Der(value);
                // A name relative to the issuer is not one to look for.
                scope.point = Some(name.read(0xa0).unwrap_or_default());
            }
            0x81 => scope.users = on()?,
            0x82 => scope.authorities = on()?,
            0x84 | 0x85 => scope.partial |= on()?,
            _ => scope.partial = true,
        }
    }
    Some(scope)
}
impl<'a> Certificate<'a> {
    /// The names of the points that have the lists about it (section
    /// 4.2.1.13).
    fn points(&self) -> Vec<&'a [u8]> {
        let mut found = Vec::new();
        let mut points = Der(self.points.unwrap_or_default());
        while let Some(mut point) = points.seq() {
            let names = point.read(0xa0).and_then(|name| Der(name).read(0xa0));
            let mut names = Der(names.unwrap_or_default());
            while let Some((name, _)) = names.peek().and_then(|tag| names.element(tag)) {
                found.push(name);
            }
        }
        found
    }
}
