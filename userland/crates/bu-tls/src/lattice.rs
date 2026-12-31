//! Signatures with ML-DSA in TLS 1.3 (draft-ietf-tls-mldsa-06, and RFC 9881 for certificates). No
//! older version has them.
use super::cert::{Algorithm, Key};
use bu_cipher::{mldsa::Kind, quantum::Set};

/// The schemes of section 3, the preferred ones first.
pub(crate) const SCHEMES: [u16; 3] = [0x905, 0x906, 0x904];

fn kind(scheme: u16) -> Option<Kind> {
    Some(match scheme {
        0x904 => Kind::MlDsa44,
        0x905 => Kind::MlDsa65,
        0x906 => Kind::MlDsa87,
        _ => return None,
    })
}
/// Whether a scheme is one of these.
pub(crate) fn has(scheme: u16) -> bool {
    kind(scheme).is_some()
}
/// What such a scheme means for a key. Each goes with the keys of its own set alone, and signs
/// without a context.
pub(crate) fn fitting(scheme: u16, key: &Key) -> Option<Algorithm> {
    let set = Set::Lattice(kind(scheme)?);
    matches!(key, Key::Quantum(own, _) if *own == set).then_some(Algorithm::Quantum(set))
}
/// The name that programs show for the kind of the signature.
pub(crate) fn name(scheme: u16) -> Option<&'static str> {
    Some(match kind(scheme)? {
        Kind::MlDsa44 => "id-ml-dsa-44",
        Kind::MlDsa65 => "id-ml-dsa-65",
        Kind::MlDsa87 => "id-ml-dsa-87",
    })
}
