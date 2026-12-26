//! Diffie-Hellman in a finite field, in the groups of RFC 7919, in one of RFC 3526, and in
//! those that a server chooses. The time depends on the size alone.
use super::num::{Field, Num};

/// The first bits of the number e, as many as the largest of the primes takes.
const E: &str = "adf85458a2bb4a9aafdc5620273d3cf1d8b9c583ce2d3695a9e13641146433fbcc939dce249b3ef97d2fe363630c75d8f681b202aec4617ad3df1ed5d5fd65612433f51f5f066ed0856365553ded1af3b557135e7f57c935984f0c70e0e68b77e2a689daf3efe8721df158a136ade73530acca4f483a797abc0ab182b324fb61d108a94bb2c8e3fbb96adab760d7f4681d4f42a3de394df4ae56ede76372bb190b07a7c8ee0a6d709e02fce1cdf7e2ecc03404cd28342f619172fe9ce98583ff8e4f1232eef28183c3fe3b1b4c6fad733bb5fcbc2ec22005c58ef1837d1683b2c6f34a26c1b2effa886b4238611fcfdcde355b3b6519035bbc34f4def99c023861b46fc9d6e6c9077ad91d2691f7f7ee598cb0fac186d91caefe130985139270b4130c93bc437944f4fd4452e2d74dd364f2e21e71f54bff5cae82ab9c9df69ee86d2bc522363a0dabc521979b0deada1dbf9a42d5c4484e0abcd06bfa53ddef3c1b20ee3fd59d7c25e41d2b669e1ef16e6f52c3164df4fb7930e9e4e58857b6ac7d5f42d69f6d187763cf1d5503400487f55ba57e31cc7a7135c886efb4318aed6a1e012d9e6832a907600a918130c46dc778f971ad0038092999a333cb8b7a1a1db93d7140003c2a4ecea9f98d0acc0a8291cdcec97dcf8ec9b55a7f88a46b4db5a851f44182e1c68a007e5e0dd9020bfd64b645036c7a4e677d2c38532a3a23ba4442caf53ea63bb454329b7624c8917bdd64b1c0fd4cb38e8c334c701c3acdad0657fccfec719b1f5c3e4e46041f388147fb4cfdb477a52471f7a9a96910b855322edb6340d8a00ef092350511e30abec1fff9e3a26e7fb29f8c183023c3587e38da0077d9b4763e4e4b94b2bbc194c6651e77caf992eeaac0232a281bf6b3a739c1226116820ae8db5847a67cbef9c9091b462d538cd72b03746ae77f5e62292c311562a846505dc82db854338ae49f5235c95b91178ccf2dd5cacef403ec9d1810c6272b045b3b71f9dc6b80d63fdd4a8e9adb1e6962a69526d43161c1a41d570d7938dad4a40e329ccff46aaa36ad004cf600c8381e425a31d951ae64fdb23fcec9509d43687feb69edd1cc5e0b8cc3bdf64b10ef86b63142a3ab8829555b2f747c932665cb2c0f1cc01bd70229388839d2af05e454504ac78b7582822846c0ba35c35f5c59160cc046fd8251541fc68c9c86b022bb7099876a460e7451a8a93109703fee1c217e6c3826e52c51aa691e0e423cfc99e9e31650c1217b624816cdad9a95f9d5b8019488d9c0a0a1fe3075a577e23183f81d4a3f2fa4571efc8ce0ba8a4fe8b6855dfe72b0a66eded2fbabfbe58a30fafabe1c5d71a87e2f741ef8c1fe86fea6bbfde530677f0d97d11d49f7a8443d0822e506a9f4614e011e2a94838ff88cd68c8bb7c51eef6d";

/// The same for the number pi, for a prime of 2048 bits.
const PI: &str = "c90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7edee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf0598da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3be39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf6955817183995497cea956ae515d2261898fa051015728e5a8aaac42d";

/// The prime of RFC 7919 appendix A with this many bits. The number e fills it.
fn prime(bits: usize) -> Vec<u8> {
    let add = match bits {
        2048 => 560_316,
        3072 => 2_625_351,
        4096 => 5_736_041,
        6144 => 15_705_020,
        _ => 10_965_728,
    };
    filled(E, bits, add)
}
/// A prime of the digits of a number, but for 64 ones on each side, and for a small number that
/// makes it prime.
fn filled(digits: &str, bits: usize, add: u32) -> Vec<u8> {
    let byte = |i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).unwrap_or(0);
    let mut middle: Vec<u8> = (0..bits / 8 - 16).map(byte).collect();
    // The ones at the end take one from here.
    let mut carry = add - 1;
    for byte in middle.iter_mut().rev() {
        carry += u32::from(*byte);
        *byte = carry as u8;
        carry >>= 8;
    }
    [&[255; 8], &middle[..], &[255; 8]].concat()
}

/// Call a function with as many limbs as this modulus takes.
macro_rules! fitted {
    ($name:ident($modulus:expr $(, $arg:expr)*)) => {
        match $modulus.len() {
            0..=256 => $name::<32>($modulus $(, $arg)*),
            257..=384 => $name::<48>($modulus $(, $arg)*),
            385..=512 => $name::<64>($modulus $(, $arg)*),
            513..=768 => $name::<96>($modulus $(, $arg)*),
            _ => $name::<128>($modulus $(, $arg)*),
        }
    };
}
/// A power of a number modulo an odd one, which is public.
pub fn power(modulus: &[u8], base: &[u8], exponent: &[u8]) -> Vec<u8> {
    fn sized<const N: usize>(modulus: &[u8], base: &[u8], exponent: &[u8]) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(modulus));
        let bits = exponent
            .iter()
            .flat_map(|b| (0..8).rev().map(move |i| u64::from(b >> i & 1)));
        let x = f.secret_power(f.encode(Num::read(base)), bits);
        let mut out = vec![0; 8 * N];
        f.decode(x).write(&mut out);
        out.split_off(8 * N - modulus.len())
    }
    fitted!(sized(modulus, base, exponent))
}
/// The same where all of it is public, and the exponent is small, but above zero.
pub fn small_power(modulus: &[u8], base: &[u8], exponent: u64) -> Vec<u8> {
    fn sized<const N: usize>(modulus: &[u8], base: &[u8], exponent: u64) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(modulus));
        let x = f.small_power(f.encode(Num::read(base)), exponent);
        let mut out = vec![0; 8 * N];
        f.decode(x).write(&mut out);
        out.split_off(8 * N - modulus.len())
    }
    fitted!(sized(modulus, base, exponent))
}
/// a - b * c modulo a public odd number that is above each of them.
pub fn less_times(modulus: &[u8], a: &[u8], b: &[u8], c: &[u8]) -> Vec<u8> {
    fn sized<const N: usize>(modulus: &[u8], a: &[u8], b: &[u8], c: &[u8]) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(modulus));
        let product = f.mul(f.encode(Num::read(b)), Num::read(c));
        let mut out = vec![0; 8 * N];
        f.sub(Num::read(a), product).write(&mut out);
        out.split_off(8 * N - modulus.len())
    }
    fitted!(sized(modulus, a, b, c))
}

/// A private exponent in a group.
pub struct Secret {
    modulus: Vec<u8>,
    base: Vec<u8>,
    exponent: Vec<u8>,
}
impl Secret {
    /// In a group of RFC 7919, all of which have the base 2.
    pub fn named(bits: usize) -> std::io::Result<Self> {
        let own = Self::new(&prime(bits), &[2])?;
        let kind = std::io::ErrorKind::InvalidData;
        own.ok_or_else(|| std::io::Error::new(kind, "unsupported group"))
    }
    /// In the group of RFC 3526 section 3, which has 2048 bits and the base 2.
    pub fn fourteenth() -> std::io::Result<Self> {
        let own = Self::new(&filled(PI, 2048, 124_476), &[2])?;
        let kind = std::io::ErrorKind::InvalidData;
        own.ok_or_else(|| std::io::Error::new(kind, "unsupported group"))
    }
    /// In a group that someone else chose, or None if that cannot be sound: the
    /// modulus has 1024 to 8192 bits, and the base is between 1 and the last
    /// element.
    pub fn new(modulus: &[u8], base: &[u8]) -> std::io::Result<Option<Self>> {
        let fits = (128..=1024).contains(&modulus.len())
            && modulus[0] & 128 != 0
            && modulus[modulus.len() - 1] & 1 == 1;
        if !fits || !inside(modulus, base) {
            return Ok(None);
        }
        // Twice the strength of each size, as section 5.2 asks for at least.
        let size = match modulus.len() {
            0..=256 => 32,
            257..=384 => 40,
            385..=768 => 48,
            _ => 56,
        };
        let mut exponent = super::random::<56>()?.to_vec();
        exponent.truncate(size);
        exponent[0] |= 128;
        Ok(Some(Self {
            modulus: modulus.to_vec(),
            base: base.to_vec(),
            exponent,
        }))
    }
    /// The modulus and the base.
    pub fn field(&self) -> [&[u8]; 2] {
        [&self.modulus, &self.base]
    }
    /// The public half, as long as the modulus.
    pub fn public(&self) -> Vec<u8> {
        power(&self.modulus, &self.base, &self.exponent)
    }
    /// The shared secret, as long as the modulus.
    pub fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        inside(&self.modulus, peer).then(|| power(&self.modulus, peer, &self.exponent))
    }
}
/// Whether a public number is above 1 and below the modulus less one (RFC 7919
/// section 5.1).
pub fn inside(modulus: &[u8], x: &[u8]) -> bool {
    let zeros = x.iter().take_while(|b| **b == 0).count();
    let x = &x[zeros..];
    let mut last = modulus.to_vec();
    if let Some(end) = last.last_mut() {
        *end &= 254;
    }
    let small = x.len() < last.len() || x.len() == last.len() && *x < last[..];
    small && x != [1] && !x.is_empty()
}

#[test]
fn primes_of_rfc_7919() {
    let hex = |raw: Vec<u8>| raw.iter().map(|b| format!("{b:02x}")).collect::<String>();
    // The hashes of the primes as openssl dhparam(1ssl) writes them.
    for (bits, hash) in [
        (
            2048,
            "9cd3b7f336872f46c09428d1bbc19877a4d440512cda8d1c1cf0cd6e33698966",
        ),
        (
            3072,
            "0eaf67db3a839156d5013494a5318a772b5697d270d721f37f092efc69ea5a17",
        ),
        (
            4096,
            "4648414224ac881b3d0dc59b466f96d06a558278776807797ecf1f66ff397b3e",
        ),
        (
            6144,
            "227ac9066b3ddd9e193670cda2388fa884f65ba0cf98b742d1fe77a6687c79c7",
        ),
        (
            8192,
            "770b14efaf6f049929c523113b3fa99a8d11dab1b18af3609590122075d19833",
        ),
    ] {
        assert_eq!(hex(super::hash(256, &prime(bits))), hash);
    }
    // This one as Python computes it from the formula in RFC 3526.
    assert_eq!(
        hex(super::hash(256, Secret::fourteenth().unwrap().field()[0])),
        "d66436f79bbd6b2e38c0ffbd079be904d2641415e2e67140e09448be9a60890e"
    );
    let (a, b) = (Secret::named(3072).unwrap(), Secret::named(3072).unwrap());
    let shared = a.shared(&b.public()).unwrap();
    assert_eq!(b.shared(&a.public()), Some(shared));
    let mut last = prime(3072);
    last[383] = 254;
    for bad in [&[][..], &[0], &[0, 1], &last, &prime(3072), &[1; 385]] {
        assert_eq!(a.shared(bad), None);
    }
    assert!(Secret::new(&[255; 127], &[2]).unwrap().is_none());
    for (bits, e) in [
        (2048, 65537u64),
        (2048, 0x1_0000_0003),
        (3072, 3),
        (4096, 65537),
        (6144, 17),
        (8192, 5),
    ] {
        let (m, x) = (prime(bits), [&[7][..], &[0xa5; 200]].concat());
        assert!(small_power(&m, &x, e) == power(&m, &x, &e.to_be_bytes()));
    }
    // Fermat's theorem, for a modulus with other bits on top.
    assert_eq!(power(&[7], &[3], &[6]), [1]);
}
