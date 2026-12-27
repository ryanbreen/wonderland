//! The path from a certificate to an authority that is trusted here (RFC 5280
//! section 6), and what is wrong when there is none. The numbers are those that
//! verify(1ssl) lists, as programs print them.
use super::revoked::Revocations;
use super::{signature_algorithm, Algorithm, Certificate, Der};

pub(crate) const FINE: u8 = 0;
/// The uses of a server's key, of which one is enough, whatever the suite: to
/// sign, to take a secret, or to agree on one.
const SERVER: u8 = SIGNER | 32 | 8;
const SIGNER: u8 = 128;

/// What a number says.
pub(crate) fn text(code: u8) -> &'static str {
    match code {
        FINE => "ok",
        2 => "unable to get issuer certificate",
        3 => "unable to get certificate CRL",
        7 => "certificate signature failure",
        8 => "CRL signature failure",
        9 => "certificate is not yet valid",
        10 => "certificate has expired",
        11 => "CRL is not yet valid",
        12 => "CRL has expired",
        18 => "self-signed certificate",
        19 => "self-signed certificate in certificate chain",
        20 => "unable to get local issuer certificate",
        22 => "certificate chain too long",
        23 => "certificate revoked",
        25 => "path length constraint exceeded",
        26 => "unsuitable certificate purpose",
        34 => "unhandled critical extension",
        35 => "key usage does not include CRL signing",
        36 => "unhandled critical CRL extension",
        44 => "different CRL scope",
        66 => "EE certificate key too weak",
        67 => "CA certificate key too weak",
        79 => "invalid CA certificate",
        _ => "unspecified certificate verification error",
    }
}

/// The alert that tells a server about it (RFC 8446 section 6.2).
pub(crate) fn refusal(code: u8) -> u8 {
    match code {
        7 | 8 => 51,
        9 | 11 | 66 | 67 => 42,
        10 | 12 => 45,
        23 => 44,
        26 => 43,
        34 | 36 | 44 => 46,
        _ => 48,
    }
}

impl Certificate<'_> {
    pub(super) fn valid(&self, now: i64) -> bool {
        self.server && !self.strange && self.start <= now && now <= self.end
    }
    /// Whether its key is shorter than what counts here.
    fn weak(&self) -> bool {
        !self.short && self.key.weak()
    }
    /// Whether the key of `issuer` signed this one.
    pub(super) fn signed_by(&self, issuer: &Self) -> bool {
        let algorithm = signature_algorithm(Der(self.algorithm)).filter(|own| {
            let half = matches!(own, Algorithm::Ec(224) | Algorithm::Pkcs1(224));
            !(issuer.weak() || half && self.strict)
        });
        algorithm.is_some_and(|own| issuer.key.made(own, self.signed, self.signature))
    }
    fn issued_by(&self, issuer: &Self, now: i64, depth: u32, budget: &mut usize) -> bool {
        if self.issuer != issuer.subject
            || !issuer.ca
            || issuer.usage & 4 == 0
            || !issuer.valid(now)
            || issuer.limit < depth
            || *budget == 0
        {
            return false;
        }
        *budget -= 1;
        self.signed_by(issuer)
    }
}

fn parsed(raw: &[Vec<u8>], short: bool, strict: bool) -> Vec<Certificate<'_>> {
    let own = raw.iter().filter_map(|raw| one(raw, short, strict));
    own.collect()
}
/// A certificate for which a key of 1024 bits is enough, or not, and a signature
/// with SHA-224 is not, or is.
fn one(raw: &[u8], short: bool, strict: bool) -> Option<Certificate<'_>> {
    Some(Certificate {
        short,
        strict,
        ..Certificate::parse(raw)?
    })
}

/// Whether a chain, whose first certificate is that of the server, leads to one
/// of the anchors, and the certificates on the way. The number tells what is
/// wrong. `strict` is what `Trust::Noted` says, which looks at the dates of the
/// server's certificate on its own, and `signs` tells whether the server has to
/// sign with its key.
#[allow(clippy::too_many_arguments)]
pub(super) fn judge(
    chain: &[Vec<u8>],
    anchors: &[Vec<u8>],
    lists: Option<&Revocations>,
    now: i64,
    short: bool,
    strict: bool,
    signs: bool,
) -> Result<Vec<Vec<u8>>, u8> {
    let certificates = parsed(chain.get(1..).unwrap_or_default(), short, strict);
    let leaf = chain.first().and_then(|raw| one(raw, short, strict));
    let mut leaf = leaf.ok_or(20)?;
    if strict {
        (leaf.start, leaf.end) = (i64::MIN, i64::MAX);
    }
    let roots = parsed(anchors, short, strict);
    if strict && signs && leaf.usage & SIGNER == 0 {
        return Err(26);
    }
    let named = !strict && anchors.contains(&chain[0]);
    // Lists of revoked certificates have to go all the way up, to an authority
    // that answers for itself.
    let trust = Trust {
        roots: &roots,
        named,
        whole: lists.is_some() && !strict,
    };
    let found = path(&leaf, &certificates, &trust, now);
    let path = found.ok_or_else(|| trouble(&leaf, &certificates, &trust, now))?;
    if let Some(lists) = lists {
        for pair in path.windows(2) {
            if strict {
                match lists.has(pair[0]) {
                    true => return Err(23),
                    false => continue,
                }
            }
            lists.check(pair[0], pair[1], now)?;
        }
    }
    Ok(path.iter().map(|own| own.raw.to_vec()).collect())
}
/// The certificates of a chain from that of the server as far up as their names
/// lead, for someone who trusts no one.
pub(super) fn line(chain: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut line: Vec<&Vec<u8>> = chain.iter().take(1).collect();
    let mut next = line.first().and_then(|raw| Certificate::parse(raw));
    while let Some(own) = next.filter(|own| own.issuer != own.subject) {
        let named = |raw: &&Vec<u8>| {
            Certificate::parse(raw).is_some_and(|other| other.subject == own.issuer)
        };
        let found = chain.iter().skip(1).find(named);
        let Some(raw) = found.filter(|raw| !line.contains(raw)) else {
            break;
        };
        line.push(raw);
        next = Certificate::parse(raw);
    }
    line.into_iter().cloned().collect()
}

/// Whom a path can end with.
pub(super) struct Trust<'a, 'b> {
    pub(super) roots: &'b [Certificate<'a>],
    /// The certificate of the server is one of them.
    pub(super) named: bool,
    /// Only an authority that vouches for itself ends a path. Any other one
    /// leads on.
    pub(super) whole: bool,
}
impl Trust<'_, '_> {
    fn ends(&self, own: &Certificate) -> bool {
        !self.whole || own.issuer == own.subject
    }
}

// A bounded search for a path from the leaf to a local trust anchor.
// Server-supplied certificates can be in arbitrary order after the leaf.
// Names must match byte-for-byte. A peer's self-signature confers no trust.
pub(super) fn path<'a, 'b>(
    leaf: &'b Certificate<'a>,
    intermediates: &'b [Certificate<'a>],
    trust: &Trust<'a, 'b>,
    now: i64,
) -> Option<Vec<&'b Certificate<'a>>> {
    if intermediates.len() > 15 || leaf.usage & SERVER == 0 || !leaf.valid(now) || leaf.weak() {
        return None;
    }
    if trust.named && trust.ends(leaf) {
        return Some(vec![leaf]);
    }
    // Those that are trusted come first.
    let more = trust.roots.iter().filter(|own| !trust.ends(own));
    let parents: Vec<_> = more.chain(intermediates).collect();
    // Each step has the certificate, its depth, and the step before it.
    let mut steps = vec![(leaf, 0, 0)];
    let mut seen = vec![false; parents.len()];
    let mut budget = 48;
    let mut at = 0;
    while let Some(&(child, depth, _)) = steps.get(at) {
        let mut roots = trust.roots.iter().filter(|own| trust.ends(own));
        if let Some(root) = roots.find(|root| child.issued_by(root, now, depth, &mut budget)) {
            let mut path = vec![root];
            while at > 0 {
                path.push(steps[at].0);
                at = steps[at].2;
            }
            path.push(leaf);
            path.reverse();
            return Some(path);
        }
        for (parent, seen) in parents.iter().zip(&mut seen) {
            if !*seen && child.issued_by(parent, now, depth, &mut budget) {
                *seen = true;
                let own = u32::from(parent.subject != parent.issuer);
                steps.push((parent, depth + own, at));
            }
        }
        at += 1;
    }
    None
}

/// What keeps a chain from being trusted, but for a weak key: follow the names
/// up, and tell what comes first of an authority that is missing, a wrong use, and a wrong date.
pub(super) fn trouble(
    leaf: &Certificate,
    intermediates: &[Certificate],
    trust: &Trust,
    now: i64,
) -> u8 {
    if leaf.weak() {
        return 66;
    }
    let mut line = vec![leaf];
    // Whether the last one is trusted.
    let mut known = trust.named;
    loop {
        let last = line[line.len() - 1];
        if known && trust.ends(last) {
            break;
        }
        let root = trust.roots.iter().find(|root| root.subject == last.issuer);
        if let Some(root) = root.filter(|_| line.len() < 16) {
            line.push(root);
            known = true;
            continue;
        }
        if last.issuer == last.subject {
            return if line.len() == 1 { 18 } else { 19 };
        }
        let mut more = intermediates.iter();
        match more.find(|c| c.subject == last.issuer) {
            Some(next) if line.len() < 16 => {
                line.push(next);
                known = false;
            }
            // The issuer of an authority that is trusted, or any other.
            _ => return if known && line.len() > 1 { 2 } else { 20 },
        }
    }
    let issuers = &line[1..];
    if line.iter().any(|c| c.strange) {
        return 34;
    }
    if issuers.iter().any(|c| !c.ca || c.usage & 4 == 0) {
        return 79;
    }
    if line.iter().any(|c| !c.server) || leaf.usage & SERVER == 0 {
        return 26;
    }
    if issuers.iter().zip(0..).any(|(c, depth)| c.limit < depth) {
        return 25;
    }
    if issuers.iter().any(|c| c.weak()) {
        return 67;
    }
    for c in line.iter().rev() {
        if c.start > now {
            return 9;
        }
        if c.end < now {
            return 10;
        }
    }
    7
}
