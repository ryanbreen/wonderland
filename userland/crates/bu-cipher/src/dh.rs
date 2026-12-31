//! Diffie-Hellman in a finite field, in the groups of RFC 7919, in those of RFC 2409 and RFC 3526,
//! and in those that a server chooses. The time depends on the size alone.
use super::num::{Field, Num};
use std::cell::RefCell;

/// The first bits of the number e, as many as the largest of the primes takes.
const E: &str = "adf85458a2bb4a9aafdc5620273d3cf1d8b9c583ce2d3695a9e13641146433fbcc939dce249b3ef97d2fe363630c75d8f681b202aec4617ad3df1ed5d5fd65612433f51f5f066ed0856365553ded1af3b557135e7f57c935984f0c70e0e68b77e2a689daf3efe8721df158a136ade73530acca4f483a797abc0ab182b324fb61d108a94bb2c8e3fbb96adab760d7f4681d4f42a3de394df4ae56ede76372bb190b07a7c8ee0a6d709e02fce1cdf7e2ecc03404cd28342f619172fe9ce98583ff8e4f1232eef28183c3fe3b1b4c6fad733bb5fcbc2ec22005c58ef1837d1683b2c6f34a26c1b2effa886b4238611fcfdcde355b3b6519035bbc34f4def99c023861b46fc9d6e6c9077ad91d2691f7f7ee598cb0fac186d91caefe130985139270b4130c93bc437944f4fd4452e2d74dd364f2e21e71f54bff5cae82ab9c9df69ee86d2bc522363a0dabc521979b0deada1dbf9a42d5c4484e0abcd06bfa53ddef3c1b20ee3fd59d7c25e41d2b669e1ef16e6f52c3164df4fb7930e9e4e58857b6ac7d5f42d69f6d187763cf1d5503400487f55ba57e31cc7a7135c886efb4318aed6a1e012d9e6832a907600a918130c46dc778f971ad0038092999a333cb8b7a1a1db93d7140003c2a4ecea9f98d0acc0a8291cdcec97dcf8ec9b55a7f88a46b4db5a851f44182e1c68a007e5e0dd9020bfd64b645036c7a4e677d2c38532a3a23ba4442caf53ea63bb454329b7624c8917bdd64b1c0fd4cb38e8c334c701c3acdad0657fccfec719b1f5c3e4e46041f388147fb4cfdb477a52471f7a9a96910b855322edb6340d8a00ef092350511e30abec1fff9e3a26e7fb29f8c183023c3587e38da0077d9b4763e4e4b94b2bbc194c6651e77caf992eeaac0232a281bf6b3a739c1226116820ae8db5847a67cbef9c9091b462d538cd72b03746ae77f5e62292c311562a846505dc82db854338ae49f5235c95b91178ccf2dd5cacef403ec9d1810c6272b045b3b71f9dc6b80d63fdd4a8e9adb1e6962a69526d43161c1a41d570d7938dad4a40e329ccff46aaa36ad004cf600c8381e425a31d951ae64fdb23fcec9509d43687feb69edd1cc5e0b8cc3bdf64b10ef86b63142a3ab8829555b2f747c932665cb2c0f1cc01bd70229388839d2af05e454504ac78b7582822846c0ba35c35f5c59160cc046fd8251541fc68c9c86b022bb7099876a460e7451a8a93109703fee1c217e6c3826e52c51aa691e0e423cfc99e9e31650c1217b624816cdad9a95f9d5b8019488d9c0a0a1fe3075a577e23183f81d4a3f2fa4571efc8ce0ba8a4fe8b6855dfe72b0a66eded2fbabfbe58a30fafabe1c5d71a87e2f741ef8c1fe86fea6bbfde530677f0d97d11d49f7a8443d0822e506a9f4614e011e2a94838ff88cd68c8bb7c51eef6d";

/// The same for the number pi.
const PI: &str = "c90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7edee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf0598da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3be39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf6955817183995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e208e24fa074e5ab3143db5bfce0fd108e4b82d120a92108011a723c12a787e6d788719a10bdba5b2699c327186af4e23c1a946834b6150bda2583e9ca2ad44ce8dbbbc2db04de8ef92e8efc141fbecaa6287c59474e6bc05d99b2964fa090c3a2233ba186515be7ed1f612970cee2d7afb81bdd762170481cd0069127d5b05aa993b4ea988d8fddc186ffb7dc90a6c08f4df435c93402849236c3fab4d27c7026c1d4dcb2602646dec9751e763dba37bdf8ff9406ad9e530ee5db382f413001aeb06a53ed9027d831179727b0865a8918da3edbebcf9b14ed44ce6cbaced4bb1bdb7f1447e6cc254b332051512bd7af426fb8f401378cd2bf5983ca01c64b92ecf032ea15d1721d03f482d7ce6e74fef6d55e702f46980c82b5a84031900b1c9e59e7c97fbec7e8f323a97a7e36cc88be0f1d45b7ff585ac54bd407b22b4154aacc8f6d7ebf48e1d814cc5ed20f8037e0a79715eef29be32806a1d58bb7c5da76f550aa3d8a1fbff0eb19ccb1a313d55cda56c9ec2ef29632387fe8d76e3c0468043e8f663f4860ee12bf2d5b0b7474d6e694f91e6dbe115974a3926f12fee5e438777cb6a932df8cd8bec4d073b931ba3bc832b68d9dd300741fa7bf8afc47ed2576f6936ba424663aab639c5ae4f5683423b4742bf1c978238f16cbe39d652de3fdb8befc848ad922222e04a4037c0713eb57a81a23f0c73473fc646cea306b4bcbc8862f8385ddfa9d4b7fa2c087e879683303ed5bdd3a062b3cf5b3a278a66d2a13f83f44f82ddf310ee074ab6a364597e899a0255dc164f31cc50846851df9ab48195ded7ea1b1d510bd7ee74d73faf36bc31ecfa268359046f4eb879f924009438b481c6cd7889a002ed5ee382bc9190da6fc026e479558e4475677e9aa9e3050e2765694dfc81f56e880b96e7160c980dd98a573ea";

/// The prime of RFC 7919 appendix A with this many bits. The number e fills it.
pub(crate) fn prime(bits: usize) -> Vec<u8> {
    let add = match bits {
        2048 => 560_316,
        3072 => 2_625_351,
        4096 => 5_736_041,
        6144 => 15_705_020,
        _ => 10_965_728,
    };
    filled(E, bits, add)
}
/// The prime of RFC 3526 with this many bits, or that of RFC 2409 section 6.2. The number pi fills
/// it.
pub fn older_prime(bits: usize) -> Vec<u8> {
    let add = match bits {
        1024 => 129_093,
        1536 => 741_804,
        2048 => 124_476,
        3072 => 1_690_314,
        4096 => 240_904,
        6144 => 929_484,
        _ => 4_743_158,
    };
    filled(PI, bits, add)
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
            0..=32 => $name::<4>($modulus $(, $arg)*),
            33..=64 => $name::<8>($modulus $(, $arg)*),
            65..=128 => $name::<16>($modulus $(, $arg)*),
            129..=192 => $name::<24>($modulus $(, $arg)*),
            193..=256 => $name::<32>($modulus $(, $arg)*),
            257..=384 => $name::<48>($modulus $(, $arg)*),
            385..=512 => $name::<64>($modulus $(, $arg)*),
            513..=768 => $name::<96>($modulus $(, $arg)*),
            769..=1024 => $name::<128>($modulus $(, $arg)*),
            _ => $name::<256>($modulus $(, $arg)*),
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
/// What turns numbers into the form of a field whose modulus is public. That of the last one is
/// kept, as many signatures by one key can follow each other.
fn encoder<const N: usize>(f: &Field<N>) -> Num<N> {
    thread_local!(static LAST: RefCell<[Vec<u64>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) });
    LAST.with_borrow_mut(|[modulus, own]| {
        if let (true, Ok(own)) = (*modulus == f.m.0, own[..].try_into()) {
            return Num(own);
        }
        let new = f.encoder();
        (*modulus, *own) = (f.m.0.to_vec(), new.0.to_vec());
        new
    })
}
/// The same where all of it is public, and the exponent is above zero and no longer than the
/// modulus.
pub fn public_power(modulus: &[u8], base: &[u8], exponent: &[u8]) -> Vec<u8> {
    fn sized<const N: usize>(modulus: &[u8], base: &[u8], exponent: &[u8]) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(modulus));
        let base = f.mul(Num::read(base), encoder(&f));
        let x = match exponent.len() {
            0..=8 => f.small_power(base, exponent.iter().fold(0, |n, b| n << 8 | u64::from(*b))),
            _ => f.power(base, Num::read(exponent)),
        };
        let mut out = vec![0; 8 * N];
        f.decode(x).write(&mut out);
        out.split_off(8 * N - modulus.len())
    }
    fitted!(sized(modulus, base, exponent))
}
/// The product of two such powers, whose exponents are no longer than the modulus.
pub fn public_powers(modulus: &[u8], sides: [(&[u8], &[u8]); 2]) -> Vec<u8> {
    fn sized<const N: usize>(modulus: &[u8], sides: [(&[u8], &[u8]); 2]) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(modulus));
        let encoder = encoder(&f);
        let sides = sides.map(|(own, exponent)| (f.mul(Num::read(own), encoder), Num::read(exponent)));
        let mut out = vec![0; 8 * N];
        f.decode(f.powers(sides)).write(&mut out);
        out.split_off(8 * N - modulus.len())
    }
    fitted!(sized(modulus, sides))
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
/// a * b modulo a public odd number that is above each of them.
pub fn product(modulus: &[u8], a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut less = less_times(modulus, &[], a, b);
    let own = less_times(modulus, &[], &less, &[1]);
    bu_sys::wipe(&mut less);
    own
}

/// Whether a public number is a square modulo a prime, which its Jacobi symbol tells (as in
/// Cohen, "A Course in Computational Algebraic Number Theory", section 1.4). Where the prime is
/// one more than twice another, the squares are the numbers of that order, and 1.
pub fn is_square(modulus: &[u8], x: &[u8]) -> bool {
    let limbs = |raw: &[u8]| -> Vec<u64> {
        let limb = |part: &[u8]| part.iter().fold(0, |n, b| n << 8 | u64::from(*b));
        raw.rchunks(8).map(limb).collect()
    };
    let (mut n, mut a) = (limbs(modulus), limbs(x));
    if a.len() > n.len() {
        return false;
    }
    a.resize(n.len(), 0);
    let mut sign = true;
    // Two leaves the number with the symbol of two, for each time that it goes.
    let twos = |n: u64, count: u32| count % 2 == 1 && matches!(n % 8, 3 | 5);
    loop {
        // Take all of the twos away, whole limbs of them first, which are an even number.
        let whole = a.iter().take_while(|limb| **limb == 0).count();
        if whole == a.len() {
            return sign && n[0] == 1 && n[1..].iter().all(|limb| *limb == 0);
        }
        a.rotate_left(whole);
        let by = a[0].trailing_zeros();
        sign ^= twos(n[0], by);
        for i in 0..if by > 0 { a.len() } else { 0 } {
            let above = a.get(i + 1).map_or(0, |limb| limb << (64 - by));
            a[i] = a[i] >> by | above;
        }
        // Both are odd. Take the smaller one from the other, and the twos of the difference away
        // in the same go, until these are a whole limb.
        while a[0] != 0 {
            // Both have as many limbs, and those above are zero in both.
            while n.len() > 1 && n.last() == Some(&0) && a.last() == Some(&0) {
                n.pop();
                a.pop();
            }
            if a.iter().rev().lt(n.iter().rev()) {
                std::mem::swap(&mut a, &mut n);
                sign ^= a[0] % 4 == 3 && n[0] % 4 == 3;
            }
            let (mut last, mut borrow) = a[0].overflowing_sub(n[0]);
            let by = last.trailing_zeros() % 64;
            sign ^= twos(n[0], by);
            for i in 1..a.len() {
                let (own, one) = a[i].overflowing_sub(n[i]);
                let (own, two) = own.overflowing_sub(borrow.into());
                a[i - 1] = (u128::from(own) << 64 | u128::from(last)).wrapping_shr(by) as u64;
                (last, borrow) = (own, one | two);
            }
            let top = a.len() - 1;
            a[top] = last >> by;
        }
    }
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
    /// In the group of RFC 2409 section 6.2 or RFC 3526 with this number. All have the base 2.
    pub fn numbered(group: u32) -> std::io::Result<Self> {
        let bits = match group {
            2 => 1024,
            14 => 2048,
            16 => 4096,
            _ => 8192,
        };
        let own = Self::new(&older_prime(bits), &[2])?;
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
    // These as Python computes them from the formulas in RFC 2409 and RFC 3526.
    for (group, sum) in [
        (
            2,
            "3f35a3f5f6c4376a744acad409bb22f8d897f949d2311d885adaa890981b67a0",
        ),
        (
            14,
            "d66436f79bbd6b2e38c0ffbd079be904d2641415e2e67140e09448be9a60890e",
        ),
        (
            16,
            "4ee95187682bcb230ad26a95205f6920e84708f6251b3894329b09ec23919e33",
        ),
        (
            18,
            "39ab4feab950a3128fb71accb9fc3965d857012e081998a85996e3ea8b3c3bcf",
        ),
    ] {
        let own = Secret::numbered(group).unwrap();
        assert_eq!(hex(super::hash(256, own.field()[0])), sum);
    }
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
        (2048, &[1, 0, 1][..]),
        (2048, &[1, 0, 0, 0, 3]),
        (2048, &[0x93; 256]),
        (3072, &[3]),
        (4096, &[9, 0, 0, 0, 0, 0, 0, 0, 7]),
        (6144, &[17]),
        (8192, &[5]),
    ] {
        let (m, x) = (prime(bits), [&[7][..], &[0xa5; 200]].concat());
        assert!(public_power(&m, &x, e) == power(&m, &x, e));
    }
    // The two ways to tell a square agree, by Euler's criterion. So they do where whole limbs of
    // a difference are zero.
    let p = prime(2048);
    let mut half = p.clone();
    for i in (0..half.len()).rev() {
        half[i] = p[i] >> 1 | if i > 0 { p[i - 1] << 7 } else { 0 };
    }
    let mut one = vec![0; 256];
    one[255] = 1;
    let mut squares = 0;
    for i in 1..40u8 {
        let mut near = p.clone();
        near[usize::from(i) * 5] ^= 1;
        let far = [&vec![i; usize::from(i)][..], &[i.wrapping_mul(77); 90]].concat();
        for x in [near, far] {
            let is_one = public_power(&p, &x, &half) == one;
            assert_eq!(is_square(&p, &x), is_one, "{i}");
            squares += i32::from(is_one);
        }
    }
    assert!((20..60).contains(&squares));
    for a in 1..23u8 {
        assert_eq!(is_square(&[23], &[a]), (1..23u32).any(|b| b * b % 23 == a.into()));
    }
    assert!(!is_square(&[23], &[23]) && !is_square(&[23], &[0]) && !is_square(&[15], &[5]));
    // Fermat's theorem, for a modulus with other bits on top.
    assert_eq!(power(&[7], &[3], &[6]), [1]);
}
