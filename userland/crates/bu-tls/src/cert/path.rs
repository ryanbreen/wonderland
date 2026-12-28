//! The path from a certificate to an authority that is trusted here (RFC 5280
//! section 6), and what is wrong when there is none. The numbers are those that
//! verify(1ssl) lists, as programs print them.
use super::revoked::Revocations;
use super::{signature_algorithm, Algorithm, Certificate, Der};

pub(crate) const FINE: u8 = 0;
/// The uses of a server's key, of which one is enough, whatever the suite: to
/// sign, to take a secret, or to agree on one.
const SERVER: u8 = SIGNER | 32 | 8;
/// Those of a client's key.
const CLIENT: u8 = SIGNER | 8;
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
        21 => "unable to verify the first certificate",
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
        self.fits && !self.strange && self.start <= now && now <= self.end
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

/// What counts for a chain.
#[derive(Clone, Copy, Default)]
pub(crate) struct Rules {
    pub(crate) now: i64,
    /// A key of 1024 bits is enough.
    pub(crate) short: bool,
    /// As `Trust::Noted` has it: the dates of the first certificate are looked at elsewhere, and
    /// a signature with SHA-224 is not enough.
    pub(crate) strict: bool,
    /// The server has to sign with its key.
    pub(crate) signs: bool,
    /// The chain is that of a client.
    pub(crate) client: bool,
}

fn parsed<'a>(raw: &'a [Vec<u8>], rules: &Rules) -> Vec<Certificate<'a>> {
    let own = raw.iter().filter_map(|raw| one(raw, rules));
    own.collect()
}
fn one<'a>(raw: &'a [u8], rules: &Rules) -> Option<Certificate<'a>> {
    let own = Certificate::parse(raw)?;
    Some(Certificate {
        short: rules.short,
        strict: rules.strict,
        fits: match rules.client {
            true => own.asks_in,
            false => own.fits,
        },
        ..own
    })
}

/// Whether a chain, whose first certificate is that of the peer, leads to one
/// of the anchors, and the certificates on the way. The number tells what is
/// wrong.
pub(super) fn judge(
    chain: &[Vec<u8>],
    anchors: &[Vec<u8>],
    lists: Option<&Revocations>,
    rules: &Rules,
) -> Result<Vec<Vec<u8>>, u8> {
    let &Rules { now, strict, .. } = rules;
    let certificates = parsed(chain.get(1..).unwrap_or_default(), rules);
    let leaf = chain.first().and_then(|raw| one(raw, rules));
    let mut leaf = leaf.ok_or(20)?;
    if strict {
        (leaf.start, leaf.end) = (i64::MIN, i64::MAX);
    }
    let roots = parsed(anchors, rules);
    if strict && rules.signs && leaf.usage & SIGNER == 0 {
        return Err(26);
    }
    let named = !strict && anchors.contains(&chain[0]);
    // Lists of revoked certificates have to go all the way up, to an authority
    // that answers for itself, and so does the way from a client.
    let trust = Trust {
        roots: &roots,
        named,
        whole: lists.is_some() && !strict || rules.client,
        client: rules.client,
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
    pub(super) client: bool,
}
impl Trust<'_, '_> {
    /// Whether the first certificate can be that of such a peer, by the uses of its key.
    fn takes(&self, leaf: &Certificate) -> bool {
        leaf.usage & if self.client { CLIENT } else { SERVER } != 0
    }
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
    if intermediates.len() > 15 || !trust.takes(leaf) || !leaf.valid(now) || leaf.weak() {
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
pub(super) fn trouble<'a, 'b>(
    leaf: &'b Certificate<'a>,
    intermediates: &'b [Certificate<'a>],
    trust: &Trust<'a, 'b>,
    now: i64,
) -> u8 {
    if leaf.weak() {
        return 66;
    }
    let mut line = vec![leaf];
    let lacks = climb(&mut line, intermediates, trust);
    // A server can take a client for which no one vouches, so what else is wrong with that one
    // counts for more. Of a certificate that stands alone, only its dates do.
    match lacks {
        None => faults(&line, trust, now).unwrap_or(7),
        Some(code) if !trust.client => code,
        Some(code) if line.len() > 1 => faults(&line, trust, now).unwrap_or(code),
        Some(code) => dates(&line, now).unwrap_or(if code == 20 { 21 } else { code }),
    }
}
/// What is wrong within a line, whoever is at its end.
fn faults(line: &[&Certificate], trust: &Trust, now: i64) -> Option<u8> {
    let issuers = &line[1..];
    if line.iter().any(|c| c.strange) {
        return Some(34);
    }
    if issuers.iter().any(|c| !c.ca || c.usage & 4 == 0) {
        return Some(79);
    }
    if line.iter().any(|c| !c.fits) || !trust.takes(line[0]) {
        return Some(26);
    }
    if issuers.iter().zip(0..).any(|(c, depth)| c.limit < depth) {
        return Some(25);
    }
    if issuers.iter().any(|c| c.weak()) {
        return Some(67);
    }
    dates(line, now)
}
/// What is wrong with the dates of a line, from its end on.
fn dates(line: &[&Certificate], now: i64) -> Option<u8> {
    line.iter().rev().find_map(|c| match () {
        _ if c.start > now => Some(9),
        _ if c.end < now => Some(10),
        _ => None,
    })
}
/// Follow the names up from the first one of a line, and tell whether an authority is missing.
fn climb<'a, 'b>(
    line: &mut Vec<&'b Certificate<'a>>,
    intermediates: &'b [Certificate<'a>],
    trust: &Trust<'a, 'b>,
) -> Option<u8> {
    // Whether the last one is trusted.
    let mut known = trust.named;
    loop {
        let last = line[line.len() - 1];
        if known && trust.ends(last) {
            return None;
        }
        let root = trust.roots.iter().find(|root| root.subject == last.issuer);
        if let Some(root) = root.filter(|_| line.len() < 16) {
            line.push(root);
            known = true;
            continue;
        }
        if last.issuer == last.subject {
            return Some(if line.len() == 1 { 18 } else { 19 });
        }
        let mut more = intermediates.iter();
        match more.find(|c| c.subject == last.issuer) {
            Some(next) if line.len() < 16 => {
                line.push(next);
                known = false;
            }
            // The issuer of an authority that is trusted, or any other.
            _ => return Some(if known && line.len() > 1 { 2 } else { 20 }),
        }
    }
}
