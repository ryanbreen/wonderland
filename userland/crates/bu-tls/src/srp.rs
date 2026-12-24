//! A login by a name and a password in the handshake of TLS 1.2, which shows the
//! password to no one, and proves that the server knows it too (RFC 5054, with
//! the names of its section 2).
use super::client::Login;
#[cfg(test)]
use super::fixture::bytes;
use super::*;

/// The groups of RFC 5054 appendix A, by the SHA-256 hash of the prime N, and
/// the generator g. Another one can be a trap (section 2.5.3).
const GROUPS: [(&str, u8); 7] = [
    (
        "494b6a801b379f37c9ee25d5db7cd70ffcfe53d01b7c9e4470eaca46bda24b39",
        2,
    ),
    (
        "72af4a20e501a893b7dc85f4efac51845ab21c102d1e73f7000ec662df7e2069",
        2,
    ),
    (
        "91b71d6b40d439954568d412e883de5186f9381e25aef36e7a4607722f7e15ca",
        2,
    ),
    (
        "48cf8b092fbce4359d9871abf74f98e25b6163379eaa15cd9087e800c6d1c55c",
        5,
    ),
    (
        "4ee95187682bcb230ad26a95205f6920e84708f6251b3894329b09ec23919e33",
        5,
    ),
    (
        "d1bfe6d0925ce7e4da262b62861514a7755e35831e429f343e7b864848657efd",
        5,
    ),
    (
        "39ab4feab950a3128fb71accb9fc3965d857012e081998a85996e3ea8b3c3bcf",
        19,
    ),
];
fn known(prime: &[u8], base: &[u8]) -> bool {
    let hash: String = hash(256, prime)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    GROUPS.iter().any(|(own, g)| *own == hash && base == [*g])
}

/// What the server sends: N, g, the salt, and its public value B.
pub(super) type Offer<'a> = [&'a [u8]; 4];
/// The client's public value, and the secret.
pub(super) fn answer(offer: &Offer, login: Login) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let [prime, base, _, theirs] = offer;
    if !known(prime, base) {
        return Err(Fault::Group.into());
    }
    // Section 2.5.4: a B of zero would give the secret away.
    ensure(dh::inside(prime, theirs))?;
    Ok(client(offer, login, &random()?))
}
fn client([n, g, salt, b]: &Offer, login: Login, a: &[u8; 32]) -> (Vec<u8>, Vec<u8>) {
    let own = dh::power(n, g, a);
    let x = private(salt, login);
    let u = both(n, &own, b);
    // The secret is (B - (k * g^x)) ^ (a + (u * x)) (section 2.6).
    let verifier = dh::power(n, g, &x);
    let base = dh::less_times(n, b, &multiplier(n, g), &verifier);
    let shared = dh::power(n, &base, &plus_times(a, &u, &x));
    (own, premaster::bare(shared))
}
/// x, from the salt and the login (section 2.4).
fn private(salt: &[u8], (name, password): Login) -> Vec<u8> {
    let inner = hash(160, &[name, &b":"[..], password].concat());
    hash(160, &[salt, &inner].concat())
}
/// A number as long as the prime (section 2.1).
fn padded(prime: &[u8], number: &[u8]) -> Vec<u8> {
    let zeros = prime.len().saturating_sub(number.len());
    [&vec![0; zeros][..], number].concat()
}
/// k = SHA1(N | PAD(g)) (section 2.5.3).
fn multiplier(prime: &[u8], base: &[u8]) -> Vec<u8> {
    hash(160, &[prime, &padded(prime, base)].concat())
}
/// u = SHA1(PAD(A) | PAD(B)) (section 2.6).
fn both(prime: &[u8], client: &[u8], server: &[u8]) -> Vec<u8> {
    hash(
        160,
        &[client, server].map(|own| padded(prime, own)).concat(),
    )
}
/// a + u * x, in time that does not depend on them.
fn plus_times(a: &[u8; 32], u: &[u8], x: &[u8]) -> Vec<u8> {
    let mut sums = [0u32; 41];
    for (sum, own) in sums.iter_mut().zip(a.iter().rev()) {
        *sum = u32::from(*own);
    }
    for (i, u) in u.iter().rev().enumerate() {
        for (j, x) in x.iter().rev().enumerate() {
            sums[i + j] += u32::from(*u) * u32::from(*x);
        }
    }
    let mut carry = 0;
    let mut out = sums.map(|sum| {
        carry += sum;
        let byte = carry as u8;
        carry >>= 8;
        byte
    });
    out.reverse();
    out.to_vec()
}

/// The server's side, for tests.
#[cfg(any(test, feature = "fixture"))]
pub(super) struct Host {
    verifier: Vec<u8>,
    secret: [u8; 32],
    pub(super) public: Vec<u8>,
}
#[cfg(any(test, feature = "fixture"))]
impl Host {
    /// The prime of the smallest group.
    pub(super) const SMALL: &str = "eeaf0ab9adb38dd69c33f80afa8fc5e86072618775ff3c0b9ea2314c9c256576d674df7496ea81d3383b4813d692c6e0e0d5d8e250b98be48e495c1d6089dad15dc7d7b46154d6b6ce8ef4ad69b15d4982559b297bcf1885c529f566660e57ec68edbc3c05726cc02fd4cbf4976eaa9afd5138fe8376435b9fc61d2fc0eb06e3";
    pub(super) const SALT: [u8; 16] = [
        0xbe, 0xb2, 0x53, 0x79, 0xd1, 0xa8, 0x58, 0x1e, 0xb5, 0xa7, 0x27, 0x67, 0x3a, 0x24, 0x41,
        0xee,
    ];
    pub(super) fn new(prime: &[u8], login: Login, secret: [u8; 32]) -> Self {
        let verifier = dh::power(prime, &[2], &private(&Self::SALT, login));
        // B = k*v + g^b, which is g^b - k*(N - v).
        let minus = dh::less_times(prime, &[0], &[1], &verifier);
        let public = dh::power(prime, &[2], &secret);
        let public = dh::less_times(prime, &public, &multiplier(prime, &[2]), &minus);
        Self {
            verifier,
            secret,
            public,
        }
    }
    /// (A * v^u) ^ b
    pub(super) fn shared(&self, prime: &[u8], client: &[u8]) -> Option<Vec<u8>> {
        if !dh::inside(prime, client) {
            return None;
        }
        let u = both(prime, client, &self.public);
        let power = dh::power(prime, &self.verifier, &u);
        let minus = dh::less_times(prime, &[0], &[1], &power);
        let base = dh::less_times(prime, &[0], client, &minus);
        Some(premaster::bare(dh::power(prime, &base, &self.secret)))
    }
}
#[test]
fn vectors_of_rfc_5054() {
    let prime = bytes(Host::SMALL);
    let login: Login = (b"alice", b"password123");
    let secret = |hex| <[u8; 32]>::try_from(bytes(hex)).unwrap();
    let a = secret("60975527035CF2AD1989806F0407210BC81EDC04E2762A56AFD529DDDA2D4393");
    let b = secret("E487CB59D31AC550471E81F00F6928E01DDA08E974A004F49E61F5D105284D20");
    let host = Host::new(&prime, login, b);
    let public = bytes(
        "BD0C61512C692C0CB6D041FA01BB152D4916A1E77AF46AE105393011BAF38964DC46A0670DD125B95A981652\
        236F99D9B681CBF87837EC996C6DA04453728610D0C6DDB58B318885D7D82C7F8DEB75CE7BD4FBAA37089E6F\
        9C6059F388838E7A00030B331EB76840910440B1B27AAEAEEB4012B7D7665238A8E3FB004B117B58",
    );
    assert_eq!(host.public, public);
    let offer: Offer = [&prime, &[2], &Host::SALT, &public];
    let (own, shared) = client(&offer, login, &a);
    assert_eq!(
        own,
        bytes(
            "61D5E490F6F1B79547B0704C436F523DD0E560F0C64115BB72557EC44352E8903211C04692272D8B2D1A\
            5358A2CF1B6E0BFCF99F921530EC8E39356179EAE45E42BA92AEACED825171E1E8B9AF6D9C03E1327F44\
            BE087EF06530E69F66615261EEF54073CA11CF5858F0EDFDFE15EFEAB349EF5D76988A3672FAC47B0769\
            447B"
        )
    );
    let want = bytes(
        "B0DC82BABCF30674AE450C0287745E7990A3381F63B387AAF271A10D233861E359B48220F7C4693C9AE12B0A\
        6F67809F0876E2D013800D6C41BB59B6D5979B5C00A172B4A2A5903A0BDCAF8A709585EB2AFAFA8F3499B200\
        210DCC1F10EB33943CD67FC88A2F39A4BE5BEC4EC0A3212DC346D7E474B29EDE8A469FFECA686E5A",
    );
    assert_eq!(shared, want);
    assert_eq!(host.shared(&prime, &own), Some(want));
    // Nothing that a server could use against the client.
    let zero = vec![0; 128];
    let mut other = prime.clone();
    other[127] ^= 2;
    let bad: [Offer; 5] = [
        [&prime, &[2], &[], &[]],
        [&prime, &[2], &[], &zero],
        [&prime, &[2], &[], &prime],
        [&prime, &[5], &[], &public],
        [&other, &[2], &[], &public],
    ];
    for offer in bad {
        assert!(answer(&offer, login).is_err());
    }
    assert!(answer(&offer, login).is_ok());
}
