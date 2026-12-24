//! The key exchanges, by their groups: curves (RFC 8422 and RFC 8734), fields
//! (RFC 7919), and ML-KEM, alone or next to a curve
//! (draft-ietf-tls-ecdhe-mlkem).
use super::x25519::{x25519, x25519_basepoint};
use super::*;

pub(super) const P256: u16 = 23;
#[cfg(any(test, feature = "fixture"))]
pub(super) const P384: u16 = 24;
pub(super) const X25519: u16 = 29;
/// ML-KEM-768 next to X25519.
pub(super) const HYBRID: u16 = 0x11ec;

/// What the client offers unless told otherwise. TLS 1.2 takes the curves.
pub(super) const USUAL: [u16; 8] = [HYBRID, X25519, P256, 30, 24, 25, 0x100, 0x101];
/// Whether TLS 1.2 has this group for its key exchange with curves.
fn older(group: u16) -> bool {
    matches!(group, 23..=25 | 29 | 30)
}

/// The groups to offer, the preferred one first.
pub(super) fn offered(settings: &Settings) -> Vec<u16> {
    let own = match settings.groups {
        [] => &USUAL,
        own => own,
    };
    let modern = settings.newest == Version::Tls13;
    let fits = |group: &u16| names::usable(*group) && (modern || older(*group));
    own.iter().copied().filter(fits).collect()
}
/// The groups that the first message has a share for: those that the caller
/// names, or the first one. A curve goes along with its hybrid by default.
pub(super) fn shared(settings: &Settings, offered: &[u16]) -> Vec<u16> {
    if settings.groups.is_empty() {
        return vec![HYBRID, X25519];
    }
    let mut own = settings.shares.to_vec();
    own.retain(|group| offered.contains(group));
    if own.is_empty() {
        own.extend(offered.first());
    }
    own
}

/// One side's half of an exchange.
enum Half {
    X25519([u8; 32]),
    X448(Box<[u8; 56]>),
    Curve(ec::Name, Box<dyn ec::Scalar>),
    Field(dh::Secret),
    Lattice(Box<mlkem::Private>),
    /// Two of them, in the order that both their shares and their secrets have.
    Both(Box<[Half; 2]>),
}
fn unknown() -> io::Error {
    invalid("unsupported group")
}
impl Half {
    fn new(group: u16) -> io::Result<Self> {
        let curve = |name: ec::Name| Ok::<_, io::Error>(Self::Curve(name, name.secret(&random()?)));
        let lattice = |rank| {
            Ok::<_, io::Error>(Self::Lattice(Box::new(mlkem::Private::new(
                rank,
                &random()?,
            ))))
        };
        Ok(match group {
            X25519 => Self::X25519(random()?),
            30 => Self::X448(Box::new(random()?)),
            P256 => curve(ec::Name::P256)?,
            24 => curve(ec::Name::P384)?,
            25 => curve(ec::Name::P521)?,
            31 => curve(ec::Name::Brainpool256)?,
            32 => curve(ec::Name::Brainpool384)?,
            33 => curve(ec::Name::Brainpool512)?,
            0x100 => Self::Field(dh::Secret::named(2048)?),
            0x101 => Self::Field(dh::Secret::named(3072)?),
            0x102 => Self::Field(dh::Secret::named(4096)?),
            0x103 => Self::Field(dh::Secret::named(6144)?),
            0x104 => Self::Field(dh::Secret::named(8192)?),
            0x200..=0x202 => lattice(usize::from(group - 0x200) + 2)?,
            0x11eb => Self::Both(Box::new([Self::new(P256)?, lattice(3)?])),
            HYBRID => Self::Both(Box::new([lattice(3)?, Self::new(X25519)?])),
            0x11ed => Self::Both(Box::new([Self::new(24)?, lattice(4)?])),
            _ => return Err(unknown()),
        })
    }
    fn public(&self) -> Vec<u8> {
        match self {
            Self::X25519(own) => x25519_basepoint(own).to_vec(),
            Self::X448(own) => x448::base(own).to_vec(),
            Self::Curve(_, own) => own.public(),
            Self::Field(own) => own.public(),
            Self::Lattice(own) => own.public().to_vec(),
            Self::Both(both) => [both[0].public(), both[1].public()].concat(),
        }
    }
    /// The bytes of the other side's half.
    fn size(&self) -> usize {
        match self {
            Self::Lattice(own) => own.size(),
            Self::Curve(name, _) => 1 + 2 * name.size(),
            other => other.public().len(),
        }
    }
    /// The secret that both sides have now, or None for a half that is no good.
    fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::X25519(own) => {
                // RFC 8446 section 7.4.2 and RFC 8422 section 5.11 want this
                // check. A point of the other curves has an order of its own.
                let shared = x25519(own, peer.try_into().ok()?);
                (!ct_eq(&shared, &[0; 32])).then(|| shared.to_vec())
            }
            Self::X448(own) => {
                let shared = x448::x448(own, peer.try_into().ok()?);
                (!ct_eq(&shared, &[0; 56])).then(|| shared.to_vec())
            }
            Self::Curve(_, own) => own.shared(peer),
            Self::Field(own) => own.shared(peer).filter(|own| own.len() == peer.len()),
            Self::Lattice(own) => own.open(peer).map(|shared| shared.to_vec()),
            Self::Both(both) => {
                let (first, second) = peer.split_at_checked(both[0].size())?;
                Some([both[0].shared(first)?, both[1].shared(second)?].concat())
            }
        }
    }
}

/// The client's halves, by their groups.
#[derive(Default)]
pub(super) struct Secrets(Vec<(u16, Half)>);
impl Secrets {
    pub(super) fn new(groups: &[u16]) -> io::Result<Self> {
        let mut own = Self::default();
        groups.iter().try_for_each(|group| own.add(*group))?;
        Ok(own)
    }
    #[cfg(test)]
    pub(super) fn with_p256(key: Box<dyn ec::Scalar>) -> Self {
        Self(vec![(P256, Half::Curve(ec::Name::P256, key))])
    }
    /// Make one more half, for a group that has none.
    pub(super) fn add(&mut self, group: u16) -> io::Result<()> {
        if !self.has(group) {
            self.0.push((group, Half::new(group)?));
        }
        Ok(())
    }
    /// Leave the half for this group alone.
    pub(super) fn only(&mut self, group: u16) {
        self.0.retain(|(own, _)| *own == group);
    }
    pub(super) fn has(&self, group: u16) -> bool {
        self.0.iter().any(|(own, _)| *own == group)
    }
    fn half(&self, group: u16) -> io::Result<&Half> {
        let own = self.0.iter().find(|(own, _)| *own == group);
        own.map(|(_, half)| half).ok_or_else(unknown)
    }
    pub(super) fn public(&self, group: u16) -> io::Result<Vec<u8>> {
        Ok(self.half(group)?.public())
    }
    pub(super) fn shared(&self, group: u16, key: &[u8]) -> io::Result<Vec<u8>> {
        let shared = self.half(group)?.shared(key);
        shared.ok_or_else(|| invalid("invalid key share"))
    }
    /// The key shares of a first message (RFC 8446 section 4.2.8).
    pub(super) fn shares(&self) -> Vec<u8> {
        let share = |(group, half): &(u16, Half)| extension(*group, &half.public());
        self.0.iter().flat_map(share).collect()
    }
}

/// A server's half and the secret, for the half of a client.
#[cfg(any(test, feature = "fixture"))]
pub(super) fn answer(group: u16, peer: &[u8]) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let bad = || invalid("invalid key share");
    let seal = |rank, peer: &[u8]| {
        let (secret, half) = mlkem::seal(rank, peer, &random()?).ok_or_else(bad)?;
        io::Result::Ok((half, secret.to_vec()))
    };
    let two = |first: (Vec<u8>, Vec<u8>), second: (Vec<u8>, Vec<u8>)| {
        ([first.0, second.0].concat(), [first.1, second.1].concat())
    };
    let part = |at: usize| peer.split_at_checked(at).ok_or_else(bad);
    Ok(match group {
        0x200..=0x202 => seal(usize::from(group - 0x200) + 2, peer)?,
        0x11eb => {
            let (curve, lattice) = part(65)?;
            two(answer(P256, curve)?, seal(3, lattice)?)
        }
        HYBRID => {
            let (lattice, curve) = part(1184)?;
            two(seal(3, lattice)?, answer(X25519, curve)?)
        }
        0x11ed => {
            let (curve, lattice) = part(97)?;
            two(answer(P384, curve)?, seal(4, lattice)?)
        }
        _ => {
            let own = Half::new(group)?;
            (own.public(), own.shared(peer).ok_or_else(bad)?)
        }
    })
}

#[test]
fn both_sides_agree() {
    for (_, group) in names::GROUPS {
        // The largest fields are slow without optimization.
        if matches!(group, 0x102..=0x104) {
            continue;
        }
        let Ok(own) = Secrets::new(&[group]) else {
            assert!(!names::usable(group), "{group:x}");
            continue;
        };
        let mine = own.public(group).unwrap();
        let (theirs, secret) = answer(group, &mine).unwrap();
        assert_eq!(own.shared(group, &theirs).unwrap(), secret, "{group:x}");
        assert!(own.shared(group, &theirs[1..]).is_err());
        assert!(own.shared(group, &[&theirs[..], &[0]].concat()).is_err());
        assert!(answer(group, &mine[1..]).is_err());
    }
}
