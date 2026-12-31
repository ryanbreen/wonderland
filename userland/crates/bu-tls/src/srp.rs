//! A login by a name and a password in the handshake of TLS 1.2, which shows the
//! password to no one, and proves that the server knows it too (RFC 5054, with
//! the names of its section 2).
use super::client::Login;
#[cfg(test)]
use super::fixture::bytes;
use super::*;

/// The primes N of the first three groups of RFC 5054 appendix A, with 1024, 1536, and 2048 bits.
const PRIMES: [&str; 3] = [
    "eeaf0ab9adb38dd69c33f80afa8fc5e86072618775ff3c0b9ea2314c9c256576d674df7496ea81d3383b4813d692c6e0e0d5d8e250b98be48e495c1d6089dad15dc7d7b46154d6b6ce8ef4ad69b15d4982559b297bcf1885c529f566660e57ec68edbc3c05726cc02fd4cbf4976eaa9afd5138fe8376435b9fc61d2fc0eb06e3",
    "9def3cafb939277ab1f12a8617a47bbbdba51df499ac4c80beeea9614b19cc4d5f4f5f556e27cbde51c6a94be4607a291558903ba0d0f84380b655bb9a22e8dcdf028a7cec67f0d08134b1c8b97989149b609e0be3bab63d47548381dbc5b1fc764e3f4b53dd9da1158bfd3e2b9c8cf56edf019539349627db2fd53d24b7c48665772e437d6c7f8ce442734af7ccb7ae837c264ae3a9beb87f8a2fe9b8b5292e5a021fff5e91479e8ce7a28c2442c6f315180f93499a234dcf76e3fed135f9bb",
    "ac6bdb41324a9a9bf166de5e1389582faf72b6651987ee07fc3192943db56050a37329cbb4a099ed8193e0757767a13dd52312ab4b03310dcd7f48a9da04fd50e8083969edb767b0cf6095179a163ab3661a05fbd5faaae82918a9962f0b93b855f97993ec975eeaa80d740adbf4ff747359d041d5c33ea71d281e446b14773bca97b43a23fb801676bd207a436c6481f1d2b9078717461a5b9d32e688f87748544523b524b0d57d5ea77a2775d2ecfa032cfbdbf52fb3786160279004e57ae6af874e7303ce53299ccc041c7bc308d82a5698f3a8d0c38271ae35f8e9dbfbb694b5c803d89f7ae435de236d525f54759b65e372fcd68ef20fa7111f9e4aff73",
];
/// The prime N and the generator g of the group with this many bits. The larger ones have the
/// primes of RFC 3526.
fn group(bits: usize) -> Option<(Vec<u8>, u8)> {
    let own = |at: usize| {
        let digits = PRIMES[at].as_bytes().chunks(2);
        digits.map(|own| own.iter().fold(0, |n, b| n << 4 | (b & 15) + (b >> 6) * 9)).collect()
    };
    Some(match bits {
        1024 => (own(0), 2),
        1536 => (own(1), 2),
        2048 => (own(2), 2),
        3072 | 4096 | 6144 => (dh::older_prime(bits), 5),
        8192 => (dh::older_prime(bits), 19),
        _ => return None,
    })
}
/// Whether a group is one of these. Another one can be a trap (section 2.5.3).
fn known(prime: &[u8], base: &[u8]) -> bool {
    group(8 * prime.len()).is_some_and(|own| own.0 == prime && base == [own.1])
}
/// What a server keeps in the place of a password, v = g ^ x (section 2.4), as long as the prime of
/// the group with this many bits. It is none where there is no such group.
pub fn verifier(bits: usize, salt: &[u8], login: Login) -> Option<Vec<u8>> {
    let (prime, base) = group(bits)?;
    Some(dh::power(&prime, &[base], &private(salt, login)))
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
