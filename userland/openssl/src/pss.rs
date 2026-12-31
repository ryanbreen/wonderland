//! What options and keys tell about signatures with RSASSA-PSS: the digest of the mask, and the
//! size of the salt (openssl-pkeyutl(1ssl) and RFC 4055).
use super::{
    digests::{self, Kind},
    Result,
};
use bu_cipher::{pss::Terms, signature::room};
use std::fmt::Write as _;

/// The salt that is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Length {
    /// What the key names, or else as `Short`. A check takes any where the key names none.
    #[default]
    Unsaid,
    /// As long as the digest.
    Digest,
    /// The longest that there is room for.
    Most,
    /// The same to sign, and any to check.
    Auto,
    /// As long as the digest, or the longest if there is less room, and any to check.
    Short,
    Of(usize),
}
/// What the options say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub salt: Length,
    pub mask: Option<Kind>,
}
impl Wish {
    /// Take an option. None for a value that is none, and for another option.
    pub fn take(&mut self, name: &str, value: &str) -> Option<()> {
        match name {
            "rsa_pss_saltlen" => {
                self.salt = match value {
                    "digest" | "-1" => Length::Digest,
                    "auto" | "-2" => Length::Auto,
                    "max" | "-3" => Length::Most,
                    "auto-digestmax" | "-4" => Length::Short,
                    own => Length::Of(own.parse().ok()?),
                }
            }
            "rsa_mgf1_md" => self.mask = Some(digests::named(value).filter(|own| own.is_signed())?),
            _ => return None,
        }
        Some(())
    }
    /// The numbers of a new signature with a digest of so many bits, from a key with a modulus of
    /// so many. None if there is no room for them, or if the key does not allow them.
    pub fn terms(self, hash: usize, modulus: usize, only: Option<Terms>) -> Option<Terms> {
        let most = room(modulus, hash)?;
        let own = Terms {
            hash,
            mask: match (self.mask, only) {
                (Some(own), _) => own.bits,
                (None, Some(only)) => only.mask,
                (None, None) => hash,
            },
            salt: match (self.salt, only) {
                (Length::Unsaid, Some(only)) => only.salt,
                (Length::Unsaid | Length::Short, _) => most.min(hash / 8),
                (Length::Digest, _) => hash / 8,
                (Length::Most | Length::Auto, _) => most,
                (Length::Of(own), _) => own,
            },
        };
        (own.salt <= most && only.is_none_or(|only| only.allow(own))).then_some(own)
    }
    /// Whether a key with these limits allows what an option asked for.
    pub fn fits(self, only: Terms, signs: bool) -> bool {
        let salt = match self.salt {
            Length::Unsaid | Length::Most => true,
            // Which size it has would be up to whoever checks.
            Length::Auto | Length::Short => !signs,
            Length::Digest => only.hash / 8 >= only.salt,
            Length::Of(own) => own >= only.salt,
        };
        salt && self.mask.is_none_or(|own| own.bits == only.mask)
    }
}
/// What a key for RSASSA-PSS alone limits, as text.
pub fn text(only: Option<Terms>) -> String {
    let Some(only) = only else {
        return "No PSS parameter restrictions\n".into();
    };
    let digest = |bits| match bits {
        160 => "SHA1 (default)".into(),
        bits => format!("SHA2-{bits}"),
    };
    let usual = if only.salt == 20 { " (default)" } else { "" };
    let mut out = String::from("PSS parameter restrictions:\n");
    let _ = writeln!(out, "  Hash Algorithm: {}", digest(only.hash));
    let _ = writeln!(out, "  Mask Algorithm: MGF1 with {}", digest(only.mask));
    let _ = writeln!(out, "  Minimum Salt Length: {}{usual}", only.salt);
    out + "  Trailer Field: 0x1 (default)\n"
}
/// Take an option for a new key, such as rsa_pss_keygen_md:sha256.
pub fn limit(own: &mut Option<Terms>, name: &str, value: &str) -> Option<()> {
    let digest = || {
        let own = digests::named(value).filter(|own| own.is_signed() && own.bits != 128);
        own.map(|own| own.bits)
    };
    let mut terms = own.unwrap_or(Terms::LEFT_OUT);
    match name {
        "rsa_pss_keygen_md" => terms.hash = digest()?,
        "rsa_pss_keygen_mgf1_md" => terms.mask = digest()?,
        "rsa_pss_keygen_saltlen" => terms.salt = value.parse::<u16>().ok()?.into(),
        _ => return None,
    }
    *own = Some(terms);
    Some(())
}
/// The digest of a signature when none is told: that of the key, or SHA-256.
pub fn digest(only: Option<Terms>) -> Result<Kind> {
    let bits = only.map_or(256, |own| own.hash);
    let own = digests::ALL.into_iter();
    let own = own
        .filter(|own| own.is_signed())
        .find(|own| own.bits == bits);
    own.ok_or_else(|| super::fault("The digest of this key is not built"))
}

/// A salt as the options and the key have it, for a modulus of 1024 bits.
#[test]
fn sizes_of_salts() {
    let only = Terms {
        mask: 160,
        salt: 40,
        ..Terms::usual(256)
    };
    for (value, free, bound, signs) in [
        ("", Some(32), Some(40), true),
        ("digest", Some(32), None, false),
        ("-3", Some(94), Some(94), true),
        ("auto", Some(94), Some(94), false),
        ("-4", Some(32), None, false),
        ("40", Some(40), Some(40), true),
        ("39", Some(39), None, false),
        ("95", None, None, true),
    ] {
        let mut own = Wish::default();
        assert!(value.is_empty() || own.take("rsa_pss_saltlen", value).is_some());
        let salt = |only| own.terms(256, 1024, only).map(|own| own.salt);
        assert_eq!([salt(None), salt(Some(only))], [free, bound], "{value}");
        assert_eq!(own.fits(only, true), signs, "{value}");
    }
    assert!(Wish::default().take("rsa_pss_saltlen", "x").is_none());
}
