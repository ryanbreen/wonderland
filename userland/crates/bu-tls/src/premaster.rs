//! How the two sides of TLS up to 1.2 come to a secret (RFC 5246 sections 7.4.3 and
//! 7.4.7, and RFC 8422 sections 5.4 and 5.7).
use super::exchange::Secrets;
use super::*;

/// The server's half, which it signs.
pub(super) enum Theirs<'a> {
    Curve(u16, &'a [u8]),
    /// The modulus, the base, and the power of it.
    Field([&'a [u8]; 3]),
    Password(srp::Offer<'a>),
}
impl<'a> Theirs<'a> {
    pub(super) fn read(by: By, body: &mut &'a [u8]) -> io::Result<Self> {
        if by == By::Field {
            let mut next = || vector(body, 2);
            return Ok(Self::Field([next()?, next()?, next()?]));
        }
        if matches!(by, By::Password | By::PasswordRsa) {
            let group = [vector(body, 2)?, vector(body, 2)?];
            let salt = vector(body, 1)?;
            return Ok(Self::Password([group[0], group[1], salt, vector(body, 2)?]));
        }
        ensure(number(body, 1)? == 3)?;
        Ok(Self::Curve(number(body, 2)? as u16, vector(body, 1)?))
    }
    /// The group, or 0 for a field.
    pub(super) fn group(&self) -> u16 {
        match self {
            Self::Curve(group, _) => *group,
            Self::Field(_) | Self::Password(_) => 0,
        }
    }
    /// The bits of a field, or 0 for a curve.
    pub(super) fn field(&self) -> usize {
        match self {
            Self::Field([modulus, ..]) => {
                let zeros = modulus.first().map_or(0, |b| b.leading_zeros() as usize);
                modulus.len() * 8 - zeros
            }
            _ => 0,
        }
    }
    /// What the client answers, and the secret.
    pub(super) fn answer(&self, settings: &Settings) -> io::Result<(Vec<u8>, Vec<u8>)> {
        match *self {
            Self::Curve(group, key) => {
                let own = Secrets::new(&[group])?;
                Ok((sized(1, &own.public(group)?), own.shared(group, key)?))
            }
            Self::Field([modulus, base, key]) => {
                if self.field() < if settings.short { 1024 } else { 2048 } {
                    return Err(Fault::Field.into());
                }
                let bad = || invalid("invalid Diffie-Hellman parameters");
                let own = dh::Secret::new(modulus, base)?.ok_or_else(bad)?;
                let shared = own.shared(key).ok_or_else(bad)?;
                Ok((sized(2, &own.public()), bare(shared)))
            }
            Self::Password(offer) => {
                let login = settings.login.ok_or_else(|| invalid("no login"))?;
                let (own, shared) = srp::answer(&offer, login)?;
                // It goes without zeros in front (RFC 5054 section 2.1).
                Ok((sized(2, &bare(own)), shared))
            }
        }
    }
}
/// The secret of a field has no zeros in front (RFC 5246 section 8.1.2).
pub(super) fn bare(mut shared: Vec<u8>) -> Vec<u8> {
    let zeros = shared.iter().take_while(|b| **b == 0).count();
    shared.split_off(zeros)
}

/// A secret of the client's choice, encrypted with the RSA key of the server's
/// certificate (RFC 5246 section 7.4.7.1, and RFC 8017 section 7.2.1). So whoever
/// gets that key can read the connection later. `version` is the one that the client asked
/// for.
pub(super) fn chosen(chain: &[Vec<u8>], version: [u8; 2]) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut secret = version.to_vec();
    secret.extend(random::<46>()?);
    let (modulus, exponent) =
        cert::rsa_key(chain).ok_or_else(|| invalid("the server has no RSA key for a secret"))?;
    let room = modulus.len() - 3 - secret.len();
    let mut padding = Vec::new();
    while padding.len() < room {
        padding.extend(random::<128>()?.iter().filter(|b| **b != 0));
    }
    let text = [&[0, 2], &padding[..room], &[0], &secret].concat();
    let sealed = dh::power(modulus, &text, exponent);
    Ok((sized(2, &sealed), secret))
}
