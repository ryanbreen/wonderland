//! What the fixture says about its own certificate, which it signs itself
//! (OCSP, RFC 6960).
use super::{bytes, der, proof, GX, GY};

/// An answer about the status of the fixture's certificate.
#[derive(Clone, Copy, PartialEq)]
pub enum Staple {
    Good,
    /// Because someone else has the key.
    Revoked,
    Unknown,
    /// The service has no time for this.
    Later,
    /// About another certificate.
    Other,
    /// From a long time ago.
    Stale,
    /// With a wrong signature.
    Forged,
    Broken,
}
impl Staple {
    pub(super) fn answer(self) -> Vec<u8> {
        match self {
            Self::Later => return vec![48, 3, 10, 1, 3],
            Self::Broken => return b"no answer".to_vec(),
            _ => {}
        }
        let sha1 = |text: &[u8]| {
            let mut hash = bu_hash::new("sha1", None).unwrap();
            hash.update(text);
            hash.finish()
        };
        let time = |year: &str| format!("{year}0101000000Z").into_bytes();
        let point = [&[4], &bytes(GX)[..], &bytes(GY)].concat();
        let key = der(4, &[&sha1(&point)]);
        let id = der(
            48,
            &[
                &bytes("300906052b0e03021a0500"),
                &der(4, &[&sha1(&bytes("300c310a300806035504030c0154"))]),
                &key,
                &[2, 1, if self == Self::Other { 2 } else { 1 }],
            ],
        );
        let state = match self {
            Self::Revoked => der(0xa1, &[&der(24, &[&time("2021")]), &[0xa0, 3, 10, 1, 1]]),
            Self::Unknown => vec![0x82, 0],
            _ => vec![0x80, 0],
        };
        let until = time(if self == Self::Stale { "2021" } else { "2049" });
        let until = der(0xa0, &[&der(24, &[&until])]);
        let answer = der(48, &[&id, &state, &der(24, &[&time("2020")]), &until]);
        let signed = der(
            48,
            &[
                &der(0xa2, &[&key]),
                &der(24, &[&time("2020")]),
                &der(48, &[&answer]),
            ],
        );
        let forged: &[u8] = if self == Self::Forged {
            b"other"
        } else {
            &signed
        };
        let basic = der(
            48,
            &[
                &signed,
                &bytes("300a06082a8648ce3d040302"),
                &der(3, &[&[0], &proof(forged)]),
            ],
        );
        let basic = der(48, &[&bytes("06092b0601050507300101"), &der(4, &[&basic])]);
        der(48, &[&[10, 1, 0], &der(0xa0, &[&basic])])
    }
}
