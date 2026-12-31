//! EdDSA over edwards25519 and edwards448 (RFC 8032), without a context.
use super::{ed25519, ed448};

/// The two curves that certificates use (RFC 8410).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    Ed25519,
    Ed448,
}
impl Name {
    pub fn of(oid: &[u8]) -> Option<Self> {
        [Self::Ed25519, Self::Ed448]
            .into_iter()
            .find(|name| name.oid() == oid)
    }
    /// The object identifier (RFC 8410 section 3).
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::Ed25519 => &[43, 101, 112],
            Self::Ed448 => &[43, 101, 113],
        }
    }
    /// The bytes of a key, private or public.
    pub fn size(self) -> usize {
        match self {
            Self::Ed25519 => 32,
            Self::Ed448 => 57,
        }
    }
    pub fn verify(self, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
        let found = match self {
            Self::Ed25519 => ed25519::verify(key, message, signature),
            Self::Ed448 => ed448::verify(key, message, signature),
        };
        found.is_some()
    }
    pub fn public(self, seed: &[u8]) -> Vec<u8> {
        match self {
            Self::Ed25519 => ed25519::public(seed),
            Self::Ed448 => ed448::public(seed),
        }
    }
    pub fn sign(self, seed: &[u8], message: &[u8]) -> Vec<u8> {
        match self {
            Self::Ed25519 => ed25519::sign(seed, message),
            Self::Ed448 => ed448::sign(seed, message),
        }
    }
}

/// Without the check of the key, the base point and 1 would be the signature of
/// every message under the first of these keys.
#[test]
fn keys_of_small_order() {
    for (name, base) in [(Name::Ed25519, "5866666666666666666666666666666666666666666666666666666666666666"), (Name::Ed448, "14fa30f25b790898adc8d74e2c13bdfdc4397ce61cffd33ad7c2a0051e9c78874098a36c7373ea4b62c7c9563720768824bcb66e71463f6900")] {
        let mut one = vec![0; name.size()];
        one[0] = 1;
        let signature = [super::bytes(base), one.clone()].concat();
        // -1 is the modulus less one.
        let mut two = vec![255; name.size()];
        match name {
            Name::Ed25519 => (two[0], two[31]) = (0xec, 0x7f),
            Name::Ed448 => (two[0], two[28], two[56]) = (0xfe, 0xfe, 0),
        }
        // The square root of -1 or 1 is a point of order 4 on both curves.
        let four = vec![0; name.size()];
        for key in [&one, &two, &four] {
            for message in 0..8u8 {
                assert!(!name.verify(key, &[message], &signature));
            }
        }
    }
}
#[test]
fn examples_of_rfc_8032() {
    let hex = |s: &str| -> Vec<u8> {
        let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
        (0..s.len()).step_by(2).map(byte).collect()
    };
    for (name, seed, public, message, signature) in [
        // Section 7.1, tests 1 and 3.
        (
            Name::Ed25519,
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            Name::Ed25519,
            "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            "af82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
        // Section 7.4, the first two.
        (
            Name::Ed448,
            "6c82a562cb808d10d632be89c8513ebf6c929f34ddfa8c9f63c9960ef6e348a3528c8a3fcc2f044e39a3fc5b94492f8f032e7549a20098f95b",
            "5fd7449b59b461fd2ce787ec616ad46a1da1342485a70e1f8a0ea75d80e96778edf124769b46c7061bd6783df1e50f6cd1fa1abeafe8256180",
            "",
            "533a37f6bbe457251f023c0d88f976ae2dfb504a843e34d2074fd823d41a591f2b233f034f628281f2fd7a22ddd47d7828c59bd0a21bfd3980ff0d2028d4b18a9df63e006c5d1c2d345b925d8dc00b4104852db99ac5c7cdda8530a113a0f4dbb61149f05a7363268c71d95808ff2e652600",
        ),
        (
            Name::Ed448,
            "c4eab05d357007c632f3dbb48489924d552b08fe0c353a0d4a1f00acda2c463afbea67c5e8d2877c5e3bc397a659949ef8021e954e0a12274e",
            "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c0866aea01eb00742802b8438ea4cb82169c235160627b4c3a9480",
            "03",
            "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779805e0dbcc0aae1cbcee1afb2e027df36bc04dcecbf154336c19f0af7e0a6472905e799f1953d2a0ff3348ab21aa4adafd1d234441cf807c03a00",
        ),
    ] {
        let [seed, public, message] = [seed, public, message].map(hex);
        let mut signature = hex(signature);
        assert_eq!(name.public(&seed), public);
        assert_eq!(name.sign(&seed, &message), signature);
        assert!(name.verify(&public, &message, &signature));
        assert!(!name.verify(&public, b"other", &signature));
        let size = name.size();
        signature[size] ^= 1;
        assert!(!name.verify(&public, &message, &signature));
        signature[size] ^= 1;
        signature[size..].fill(255);
        assert!(!name.verify(&public, &message, &signature));
        assert!(!name.verify(&public[1..], &message, &signature));
    }
}
