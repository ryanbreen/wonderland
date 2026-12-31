//! Groups of numbers modulo a prime, and the private keys in them: for DSA (FIPS 186-4), and for
//! Diffie-Hellman as PKCS #3 and as X9.42 have it (RFC 3279 sections 2.3.2 and 2.3.3).
use super::{
    der::{integer, sequence, value, Der},
    dh::{self, inside},
    dsa,
    fresh::{bytes, has_factor, is_prime, likely, number, small_primes},
    hash, random,
};
use bu_num::Natural;
use std::io;

/// What a key in such a group is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dsa,
    /// PKCS #3, which does not write down the order of the generator.
    Exchange,
    /// X9.42, which does.
    Ordered,
}
impl Kind {
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::Dsa => b"\x2a\x86\x48\xce\x38\x04\x01",
            Self::Exchange => b"\x2a\x86\x48\x86\xf7\x0d\x01\x03\x01",
            Self::Ordered => b"\x2a\x86\x48\xce\x3e\x02\x01",
        }
    }
    pub fn of(oid: &[u8]) -> Option<Self> {
        let all = [Self::Dsa, Self::Exchange, Self::Ordered];
        all.into_iter().find(|own| own.oid() == oid)
    }
    /// The label of its parameters in PEM.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dsa => "DSA PARAMETERS",
            Self::Exchange => "DH PARAMETERS",
            Self::Ordered => "X9.42 DH PARAMETERS",
        }
    }
}

/// The groups that have a name (RFC 7919 appendix A, RFC 3526, and RFC 5114).
pub const NAMES: [&str; 14] = [
    "ffdhe2048",
    "ffdhe3072",
    "ffdhe4096",
    "ffdhe6144",
    "ffdhe8192",
    "modp_1536",
    "modp_2048",
    "modp_3072",
    "modp_4096",
    "modp_6144",
    "modp_8192",
    "dh_1024_160",
    "dh_2048_224",
    "dh_2048_256",
];
/// The prime, the generator, and its order, as sections 2.1 to 2.3 of RFC 5114 have them.
const ORDERED: [[&str; 3]; 3] = [
    [
        "b10b8f96a080e01dde92de5eae5d54ec52c99fbcfb06a3c69a6a9dca52d23b616073e28675a23d189838ef1e2ee652c013ecb4aea906112324975c3cd49b83bfaccbdd7d90c4bd7098488e9c219a73724effd6fae5644738faa31a4ff55bccc0a151af5f0dc8b4bd45bf37df365c1a65e68cfda76d4da708df1fb2bc2e4a4371",
        "a4d1cbd5c3fd34126765a442efb99905f8104dd258ac507fd6406cff14266d31266fea1e5c41564b777e690f5504f213160217b4b01b886a5e91547f9e2749f4d7fbd7d3b9a92ee1909d0d2263f80a76a6a24c087a091f531dbf0a0169b6a28ad662a4d18e73afa32d779d5918d08bc8858f4dcef97c2a24855e6eeb22b3b2e5",
        "f518aa8781a8df278aba4e7d64b7cb9d49462353",
    ],
    [
        "ad107e1e9123a9d0d660faa79559c51fa20d64e5683b9fd1b54b1597b61d0a75e6fa141df95a56dbaf9a3c407ba1df15eb3d688a309c180e1de6b85a1274a0a66d3f8152ad6ac2129037c9edefda4df8d91e8fef55b7394b7ad5b7d0b6c12207c9f98d11ed34dbf6c6ba0b2c8bbc27be6a00e0a0b9c49708b3bf8a317091883681286130bc8985db1602e714415d9330278273c7de31efdc7310f7121fd5a07415987d9adc0a486dcdf93acc44328387315d75e198c641a480cd86a1b9e587e8be60e69cc928b2b9c52172e413042e9b23f10b0e16e79763c9b53dcf4ba80a29e3fb73c16b8e75b97ef363e2ffa31f71cf9de5384e71b81c0ac4dffe0c10e64f",
        "ac4032ef4f2d9ae39df30b5c8ffdac506cdebe7b89998caf74866a08cfe4ffe3a6824a4e10b9a6f0dd921f01a70c4afaab739d7700c29f52c57db17c620a8652be5e9001a8d66ad7c17669101999024af4d027275ac1348bb8a762d0521bc98ae247150422ea1ed409939d54da7460cdb5f6c6b250717cbef180eb34118e98d119529a45d6f834566e3025e316a330efbb77a86f0c1ab15b051ae3d428c8f8acb70a8137150b8eeb10e183edd19963ddd9e263e4770589ef6aa21e7f5f2ff381b539cce3409d13cd566afbb48d6c019181e1bcfe94b30269edfe72fe9b6aa4bd7b5a0f1c71cfff4c19c418e1f6ec017981bc087f2a7065b384b890d3191f2bfa",
        "801c0d34c58d93fe997177101f80535a4738cebcbf389a99b36371eb",
    ],
    [
        "87a8e61db4b6663cffbbd19c651959998ceef608660dd0f25d2ceed4435e3b00e00df8f1d61957d4faf7df4561b2aa3016c3d91134096faa3bf4296d830e9a7c209e0c6497517abd5a8a9d306bcf67ed91f9e6725b4758c022e0b1ef4275bf7b6c5bfc11d45f9088b941f54eb1e59bb8bc39a0bf12307f5c4fdb70c581b23f76b63acae1caa6b7902d52526735488a0ef13c6d9a51bfa4ab3ad8347796524d8ef6a167b5a41825d967e144e5140564251ccacb83e6b486f6b3ca3f7971506026c0b857f689962856ded4010abd0be621c3a3960a54e710c375f26375d7014103a4b54330c198af126116d2276e11715f693877fad7ef09cadb094ae91e1a1597",
        "3fb32c9b73134d0b2e77506660edbd484ca7b18f21ef205407f4793a1a0ba12510dbc15077be463fff4fed4aac0bb555be3a6c1b0c6b47b1bc3773bf7e8c6f62901228f8c28cbb18a55ae31341000a650196f931c77a57f2ddf463e5e9ec144b777de62aaab8a8628ac376d282d6ed3864e67982428ebc831d14348f6f2f9193b5045af2767164e1dfc967c1fb3f2e55a4bd1bffe83b9c80d052b985d182ea0adb2a3b7313d3fe14c8484b1e052588b9b7d2bbd2df016199ecd06e1557cd0915b3353bbb64e0ec377fd028370df92b52c7891428cdc67eb6184b523d1db246c32f63078490f00ef8d647d148d47954515e2327cfef98c582664b4c0f6cc41659",
        "8cf83642a709a097b447997640129da299b1a47d1eb3750ba308b0fe64f5fbd3",
    ],
];
fn hex(text: &str) -> Vec<u8> {
    let own = text.as_bytes().chunks(2);
    let digit = |b: u8| char::from(b).to_digit(16).unwrap_or(0) as u8;
    own.map(|own| digit(own[0]) << 4 | digit(own[1])).collect()
}

/// The parameters of keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub kind: Kind,
    /// The prime, as each of the numbers in big-endian bytes without zeros in front.
    pub p: Vec<u8>,
    /// The order of the generator, or nothing if no one said it.
    pub q: Vec<u8>,
    pub g: Vec<u8>,
    /// How many bits a private number has, if the parameters say it.
    pub length: Option<u32>,
    /// What the numbers follow from.
    pub proof: Option<Proof>,
}
/// What makes the same primes again (FIPS 186-4 appendix A.1.1.3). X9.42 has a place for the first
/// two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    pub seed: Vec<u8>,
    pub counter: u32,
    /// What the generator follows from: an index, and otherwise a small number.
    pub index: Option<u8>,
    pub base: Option<u32>,
}
/// Why numbers do not work as a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    Size,
    Prime,
    /// The prime is none of which half of what is one less is another prime.
    Safe,
    Order,
    Generator,
}
/// The most bits of a prime that a key here can have.
pub const MOST: usize = 10_000;
/// The fewest bits of the order of a generator, as DSA has always had them (FIPS 186-4 section 4.2).
const LEAST_ORDER: usize = 160;

/// The bits of a number without zeros in front.
pub fn bits(own: &[u8]) -> usize {
    8 * own.len() - own.first().map_or(0, |b| b.leading_zeros() as usize)
}
/// How many bits of a symmetric key such a prime is worth, or the modulus of an RSA key, by the
/// formula and the table of the FIPS 140 implementation guidance.
pub fn strength(bits: usize) -> usize {
    match bits {
        3072 => 128,
        7680 => 192,
        15360 => 256,
        ..8 => 0,
        _ => {
            let two = std::f64::consts::LN_2;
            let size = bits as f64 * two;
            let own = 1.923 * (size * size.ln() * size.ln()).cbrt() - 4.69;
            ((own / two + 0.5) as usize + 4) & !7
        }
    }
}
/// How many bits a private number for a safe prime of this size has: twice the strength, in the
/// steps that RFC 7919 appendix A takes.
fn private_bits(bits: usize) -> usize {
    (2 * strength(bits)).next_multiple_of(25)
}
impl Group {
    fn new(kind: Kind, p: Vec<u8>, q: Vec<u8>, g: Vec<u8>) -> Self {
        Self {
            kind,
            p,
            q,
            g,
            length: None,
            proof: None,
        }
    }
    /// The group with one of the names.
    pub fn named(kind: Kind, name: &str) -> Option<Self> {
        let at = NAMES.iter().position(|own| *own == name)?;
        if let Some([p, g, q]) = at.checked_sub(11).and_then(|at| ORDERED.get(at)) {
            return Some(Self::new(kind, hex(p), hex(q), hex(g)));
        }
        let size = name[name.len() - 4..].parse().ok()?;
        let p = match at {
            ..=4 => dh::prime(size),
            _ => dh::older_prime(size),
        };
        let half = bytes(&number(&p).shr(1));
        Some(Self::new(kind, p, half, vec![2]))
    }
    /// The name that a group has.
    pub fn name(&self) -> Option<&'static str> {
        let size = bits(&self.p);
        let mut fitting = NAMES.iter().filter(|name| {
            let own = name.split('_').nth(1).unwrap_or(&name[name.len() - 4..]);
            own.parse() == Ok(size)
        });
        let is = |name: &&&str| {
            Self::named(self.kind, name).is_some_and(|own| {
                own.p == self.p && own.g == self.g && (self.q.is_empty() || own.q == self.q)
            })
        };
        fitting.find(is).copied()
    }
    pub fn bits(&self) -> usize {
        bits(&self.p)
    }
    /// The parameters as this kind writes them.
    pub fn read(kind: Kind, raw: &[u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let mut next = || {
            own.integer()
                .filter(|own| !own.is_empty())
                .map(<[u8]>::to_vec)
        };
        let (p, second) = (next()?, next()?);
        let mut group = match kind {
            Kind::Dsa => Self::new(kind, p, second, next()?),
            Kind::Ordered => {
                let q = next()?;
                Self::new(kind, p, q, second)
            }
            Kind::Exchange => Self::new(kind, p, Vec::new(), second),
        };
        match kind {
            Kind::Dsa => {}
            Kind::Exchange if own.0.is_empty() => {}
            Kind::Exchange => group.length = Some(own.number()?),
            Kind::Ordered => {
                // The factor between the two primes can stand here too.
                if own.peek() == Some(2) {
                    own.integer()?;
                }
                if own.peek().is_some() {
                    let mut own = own.seq()?;
                    group.proof = Some(Proof {
                        seed: own.aligned_bits()?.to_vec(),
                        counter: own.number()?,
                        index: None,
                        base: None,
                    });
                    own.end()?;
                }
            }
        }
        own.end()?;
        group.is_sized().then_some(group)
    }
    pub fn der(&self) -> Vec<u8> {
        let [p, q, g] = [&self.p, &self.q, &self.g].map(|own| integer(own));
        match self.kind {
            Kind::Dsa => sequence(&[&p, &q, &g]),
            Kind::Ordered => {
                let proof = self.proof.as_ref().map(|own| {
                    let seed = value(3, &[&[0], &own.seed[..]].concat());
                    sequence(&[&seed, &integer(&own.counter.to_be_bytes())])
                });
                sequence(&[&p, &g, &q, &proof.unwrap_or_default()])
            }
            Kind::Exchange => {
                let length = self.length.map(|own| integer(&own.to_be_bytes()));
                sequence(&[&p, &g, &length.unwrap_or_default()])
            }
        }
    }
    /// Whether the numbers have sizes that the arithmetic takes, with the prime above the others.
    fn is_sized(&self) -> bool {
        let below = |own: &[u8]| (own.len(), own) < (self.p.len(), &self.p[..]);
        let order = match self.kind {
            Kind::Exchange => self.q.is_empty() || below(&self.q),
            _ => bits(&self.q) > 1 && below(&self.q),
        };
        (3..=MOST).contains(&self.bits()) && below(&self.g) && order
    }
    /// Whether they can be primes. Only then do they work.
    fn is_odd(&self) -> bool {
        let odd = |own: &[u8]| own.last().is_some_and(|b| b & 1 == 1);
        odd(&self.p) && (self.q.is_empty() || odd(&self.q))
    }
    /// Look for what is wrong with a group. Without an order it needs a safe prime. This takes
    /// long for a large prime.
    pub fn flaw(&self) -> Option<Flaw> {
        self.unfit().or_else(|| {
            let half = || bytes(&number(&self.p).shr(1));
            let is_safe =
                !self.q.is_empty() || self.name().is_some() || is_prime(&half()) == Some(true);
            (!is_safe).then_some(Flaw::Safe)
        })
    }
    /// What is wrong with a group so that no key can be made in it. Without an order that is less
    /// than the above: nothing tells how many numbers the generator makes, but for one whose order
    /// has no large factor.
    pub fn unfit(&self) -> Option<Flaw> {
        if self.name().is_some() {
            return None;
        }
        let least = 512;
        if !(least..=MOST).contains(&self.bits()) {
            return Some(Flaw::Size);
        }
        let prime = |own: &[u8]| is_prime(own) == Some(true);
        if !prime(&self.p) {
            return Some(Flaw::Prime);
        }
        if !inside(&self.p, &self.g) {
            return Some(Flaw::Generator);
        }
        let less = number(&self.p).sub(&Natural::from(1u64));
        if self.q.is_empty() {
            let small = bytes(&smooth(&less));
            let last = dh::public_power(&self.p, &self.g, &small);
            return (number(&last) == Natural::from(1u64)).then_some(Flaw::Generator);
        }
        // Finding a private number takes as many steps as the root of the order.
        if bits(&self.q) < LEAST_ORDER {
            return Some(Flaw::Order);
        }
        if !prime(&self.q) || !less.div_rem(&number(&self.q)).1.is_zero() {
            return Some(Flaw::Order);
        }
        let last = dh::public_power(&self.p, &self.g, &self.q);
        (number(&last) != Natural::from(1u64)).then_some(Flaw::Generator)
    }
    /// A group with a new safe prime of 512 to 10000 bits. The generator 2, 3, or 5 is a square
    /// there, so its order is the other prime. That of any other one is that prime or twice as
    /// much. `tell` hears of each candidate.
    pub fn safe(bits: usize, generator: u32, tell: &mut dyn FnMut(char)) -> io::Result<Self> {
        // What half of the prime has to be, modulo the step: then the whole one is no multiple of
        // 3, and has the generator as a square (by quadratic reciprocity).
        let (step, rest) = match generator {
            2 => (12, 11),
            5 => (30, 29),
            _ => (6, 5),
        };
        if !(512..=MOST).contains(&bits) || generator < 2 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let p = safe_prime(bits, step, rest, tell)?;
        let mut own = Self::new(
            Kind::Exchange,
            p,
            Vec::new(),
            bytes(&u64::from(generator).into()),
        );
        own.length = Some(private_bits(bits) as u32);
        Ok(own)
    }
    /// A group with a new prime, and with another one that is the order of its generator
    /// (FIPS 186-4 appendix A.1.1.2). None for sizes that do not go together, and for a seed that
    /// gives no primes.
    pub fn ordered(
        kind: Kind,
        bits: usize,
        order: usize,
        how: &Making,
        tell: &mut dyn FnMut(char),
    ) -> io::Result<Option<Self>> {
        if !(512..=MOST).contains(&bits) || !matches!(order, 160 | 224 | 256) {
            return Ok(None);
        }
        let bits = bits.next_multiple_of(64);
        // A shorter hash does not fill the order.
        let hash_bits = how.hash.filter(|own| *own >= order).unwrap_or(order);
        let (p, q, seed, counter) = loop {
            let seed = match &how.seed {
                Some(own) if 8 * own.len() < order => return Ok(None),
                Some(own) => own.clone(),
                None => random::<32>()?[..order / 8].to_vec(),
            };
            if let Some((p, q, counter)) = primes(bits, order, hash_bits, &seed, tell) {
                break (p, q, seed, counter);
            }
            if how.seed.is_some() {
                return Ok(None);
            }
        };
        let one = Natural::from(1u64);
        let cofactor = bytes(&number(&p).sub(&one).div_rem(&number(&q)).0);
        // Appendix A.2.3 with an index, and A.2.1 without one.
        let mut count = 1u32;
        let g = loop {
            count += 1;
            let base = match how.index {
                Some(index) => {
                    let own = ((count - 1) as u16).to_be_bytes();
                    let own = [&seed[..], b"ggen", &[index], &own].concat();
                    bytes(&number(&hash(hash_bits, &own)).div_rem(&number(&p)).1)
                }
                None => bytes(&Natural::from(u64::from(count))),
            };
            let own = bytes(&number(&dh::public_power(&p, &base, &cofactor)));
            if own != [1] && !own.is_empty() {
                break own;
            }
        };
        let mut own = Self::new(kind, p, q, g);
        own.proof = Some(Proof {
            seed,
            counter,
            index: how.index,
            base: how.index.is_none().then_some(count),
        });
        Ok(Some(own))
    }
}
/// The part of an even number whose prime factors are all below 2^13.
fn smooth(own: &Natural) -> Natural {
    let mut rest = own.clone();
    let mut out = Natural::from(1u64);
    let small = small_primes().into_iter().flat_map(|(_, own)| own);
    for prime in [2].into_iter().chain(small).map(Natural::from) {
        loop {
            let (next, over) = rest.div_rem(&prime);
            if !over.is_zero() {
                break;
            }
            (rest, out) = (next, out.mul(&prime));
        }
    }
    out
}
/// How a group is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Making {
    /// The bits of the hash, which are otherwise those of the order.
    pub hash: Option<usize>,
    /// What everything follows from.
    pub seed: Option<Vec<u8>>,
    /// With this the generator follows from the seed too.
    pub index: Option<u8>,
}
/// The two primes that a seed gives.
fn primes(
    bits: usize,
    order: usize,
    hash_bits: usize,
    seed: &[u8],
    tell: &mut dyn FnMut(char),
) -> Option<(Vec<u8>, Vec<u8>, u32)> {
    let one = Natural::from(1u64);
    tell('.');
    let low = |own: Natural, bits: usize| own.div_rem(&one.shl(bits)).1;
    let odd = |own: Natural| own.combine(&one, |a, b| a | b);
    let q = low(number(&hash(hash_bits, seed)), order - 1).add(&one.shl(order - 1));
    let q = odd(q);
    if is_prime(&bytes(&q)) != Some(true) {
        return None;
    }
    tell('+');
    let blocks = bits.div_ceil(hash_bits);
    let small = small_primes();
    let mut at = seed.to_vec();
    let twice = q.shl(1);
    for counter in 0..4 * bits as u32 {
        // The hashes of what follows the seed, the last of which stand in front.
        let mut raw = Vec::new();
        for _ in 0..blocks {
            for byte in at.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
            raw.splice(..0, hash(hash_bits, &at));
        }
        let x = low(number(&raw), bits - 1).add(&one.shl(bits - 1));
        let rest = x.div_rem(&twice).1;
        let p = x.add(&one).sub(&rest);
        if p.bits() != bits || has_factor(p.limbs(), &small) {
            continue;
        }
        tell('.');
        if is_prime(&bytes(&p)) == Some(true) {
            tell('*');
            return Some((bytes(&p), bytes(&q), counter));
        }
    }
    None
}

/// A prime of so many bits that is one more than twice another one, which leaves `rest` when it is
/// divided by `step`.
pub fn safe_prime(
    bits: usize,
    step: u64,
    rest: u64,
    tell: &mut dyn FnMut(char),
) -> io::Result<Vec<u8>> {
    const WINDOW: usize = 1 << 16;
    let one = Natural::from(1u64);
    let small: Vec<u64> = {
        let mut sieve = vec![true; 1 << 16];
        for n in 2..256 {
            if sieve[n] {
                (n * n..1 << 16).step_by(n).for_each(|at| sieve[at] = false);
            }
        }
        let primes = (2..1u64 << 16).filter(|n| sieve[*n as usize]);
        primes.filter(|n| step % n != 0).collect()
    };
    loop {
        let mut raw = Vec::new();
        while raw.len() < bits.div_ceil(8) {
            raw.extend(random::<64>()?);
        }
        let highest = Natural::from(3u64).shl(bits - 3);
        let start = number(&raw).div_rem(&one.shl(bits - 3)).1.add(&highest);
        let start = start.sub(&start.div_rem(&Natural::from(step)).1);
        let start = start.add(&Natural::from(rest));
        // Strike out each candidate that a small prime divides, or whose double and one it does.
        let mut open = vec![true; WINDOW];
        for &prime in &small {
            let first = start.limbs().iter().rev().fold(0, |rest, limb| {
                let high = (rest << 32 | limb >> 32) % prime;
                (high << 32 | limb & 0xffff_ffff) % prime
            });
            // By Fermat's theorem this is the inverse of the step.
            let (mut inverse, mut base, mut power) = (1, step % prime, prime - 2);
            while power > 0 {
                if power & 1 == 1 {
                    inverse = inverse * base % prime;
                }
                base = base * base % prime;
                power >>= 1;
            }
            for wanted in [0, (prime - 1) / 2] {
                let at = (wanted + prime - first) % prime * inverse % prime;
                let strikes = (at as usize..WINDOW).step_by(prime as usize);
                strikes.for_each(|at| open[at] = false);
            }
        }
        for at in (0..WINDOW).filter(|at| open[*at]) {
            let half = start.add(&Natural::from(at as u64 * step));
            let whole = half.shl(1).add(&one);
            if whole.bits() != bits {
                break;
            }
            tell('.');
            // Nearly all of them fail at the first power, so the slow test comes last.
            let [half, whole] = [half, whole].map(|own| bytes(&own));
            if !likely(&half) {
                continue;
            }
            tell('+');
            if likely(&whole) && is_prime(&half) == Some(true) && is_prime(&whole) == Some(true) {
                tell('*');
                return Ok(whole);
            }
        }
    }
}

/// A private key.
pub struct Own {
    pub group: Group,
    x: Vec<u8>,
}
impl Drop for Own {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.x);
    }
}
impl Own {
    /// A key with a number that is there. None if it can be none of this group.
    pub fn of(group: Group, x: &[u8]) -> Option<Self> {
        let zeros = x.iter().take_while(|b| **b == 0).count();
        let x = &x[zeros..];
        let below = |most: &[u8]| (x.len(), x) < (most.len(), most);
        let most = match group.q.is_empty() {
            true => &group.p,
            false => &group.q,
        };
        let good = group.is_sized() && group.is_odd() && !x.is_empty() && below(most);
        good.then(|| Self {
            x: x.to_vec(),
            group,
        })
    }
    /// A new one. Its number has `length` bits if that is told, which has to be twice the strength
    /// of the group at least. The key says so then, and otherwise it does not. There is none in a
    /// group that does not hold, which can come from anyone's file.
    pub fn new(mut group: Group, length: Option<u32>) -> io::Result<Option<Self>> {
        let size = group.bits();
        let least = 2 * strength(size);
        let fits = |own: u32| (least..size).contains(&(own as usize));
        if !group.is_sized() || !group.is_odd() || size < 512 || !length.is_none_or(fits) {
            return Ok(None);
        }
        if group.unfit().is_some() {
            return Ok(None);
        }
        let told = std::mem::replace(&mut group.length, length).map(|own| own as usize);
        group.proof = None;
        let exact = length.is_some();
        let long = group.q.is_empty() || bits(&group.q) + 1 >= size;
        let most = match (group.kind, length) {
            (Kind::Dsa, _) => bits(&group.q),
            (_, Some(own)) => own as usize,
            _ if long => told.unwrap_or(0).clamp(private_bits(size), size - 1),
            _ => bits(&group.q),
        };
        // The number for X9.42 and DSA is below the order (FIPS 186-4 appendix B.1.2).
        loop {
            let mut raw = Vec::new();
            while 8 * raw.len() < most {
                raw.extend(random::<64>()?);
            }
            raw.truncate(most.div_ceil(8));
            raw[0] &= 255 >> (8 * raw.len() - most);
            if exact && group.kind != Kind::Dsa {
                raw[0] |= 1 << ((most - 1) % 8);
            }
            let own = Self::of(group.clone(), &raw);
            bu_sys::wipe(&mut raw);
            if own.is_some() {
                return Ok(own);
            }
        }
    }
    pub fn secret(&self) -> &[u8] {
        &self.x
    }
    /// The number that belongs to it, without zeros in front.
    pub fn public(&self) -> Vec<u8> {
        let own = dh::power(&self.group.p, &self.group.g, &self.x);
        super::clear_stack();
        bytes(&number(&own))
    }
    /// What it has in common with another key of the group, as long as the prime.
    pub fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        let p = &self.group.p;
        if !inside(p, peer) || !self.group.has(peer) {
            return None;
        }
        let own = dh::power(p, peer, &self.x);
        super::clear_stack();
        Some(own)
    }
    /// The two numbers of a signature with DSA.
    pub fn sign(&self, digest: &[u8]) -> io::Result<Option<[Vec<u8>; 2]>> {
        let Group { p, q, g, .. } = &self.group;
        // The number that belongs to the key takes no part in it.
        dsa::Key { p, q, g, y: g }.sign(&self.x, digest)
    }
    /// The key as only DSA has a form for it: five numbers behind a version.
    pub(crate) fn older(&self) -> Vec<u8> {
        let Group { p, q, g, .. } = &self.group;
        let y = self.public();
        let mut parts = [&[0], &p[..], q, g, &y, &self.x].map(integer);
        let own = sequence(&parts.each_ref().map(|own| &own[..]));
        bu_sys::wipe(&mut parts[5]);
        own
    }
}
impl Group {
    pub(crate) fn identifier(&self) -> [Vec<u8>; 2] {
        [value(6, self.kind.oid()), self.der()]
    }
    /// Whether a public number is in the part of the group that the generator makes, as far as that
    /// is known.
    fn has(&self, y: &[u8]) -> bool {
        let (p, q) = (number(&self.p), number(&self.q));
        if q.shl(1).add(&Natural::from(1u64)) == p {
            return dh::is_square(&self.p, y);
        }
        self.q.is_empty() || number(&dh::public_power(&self.p, y, &self.q)) == Natural::from(1u64)
    }
    /// The parameters and the number of a public key, from the two parts of its
    /// SubjectPublicKeyInfo.
    pub fn public(kind: Kind, parameters: &[u8], key: &[u8]) -> Option<(Self, Vec<u8>)> {
        let group = Self::read(kind, parameters)?;
        let mut own = Der(key);
        let y = own.integer().filter(|own| inside(&group.p, own))?.to_vec();
        own.end()?;
        Some((group, y))
    }
    /// Whether a public number is one of a key: in range, and in the right part of the group.
    pub fn holds(&self, y: &[u8]) -> bool {
        self.is_odd() && inside(&self.p, y) && self.has(y)
    }
}
/// DSA's own form of a private key.
pub(crate) fn older(raw: &[u8]) -> Option<Own> {
    let mut own = Der::sequence(raw)?;
    if own.read(2)? != [0] {
        return None;
    }
    let mut next = || own.integer().map(<[u8]>::to_vec);
    let group = Group::new(Kind::Dsa, next()?, next()?, next()?);
    let (_, mut x) = (next()?, next()?);
    own.end()?;
    let key = Own::of(group, &x);
    bu_sys::wipe(&mut x);
    key
}

/// The seed gives the group that `openssl genpkey` of Debian makes of it.
#[test]
fn groups_from_a_seed() {
    let made = |bits, order, hash, seed, index| {
        let mut raw = vec![0; 32];
        raw[31] = seed;
        let how = Making {
            hash,
            seed: Some(raw),
            index,
        };
        let own = Group::ordered(Kind::Dsa, bits, order, &how, &mut |_| {}).unwrap();
        own.map(|own| super::hash(256, &own.der()))
    };
    for (bits, order, hash, seed, index, sum) in [
        (
            1024,
            160,
            None,
            46,
            None,
            "d654fbc9338562b15b4162fffb790190b893c44faac8d22cdff3f4801f978095",
        ),
        (
            1024,
            160,
            None,
            46,
            Some(1),
            "39f98e3e9e5ac66dd25dd5943c53a757eb2105bc8e131f41eb718e946d4c7c45",
        ),
        (
            1024,
            160,
            Some(256),
            10,
            Some(1),
            "c1f57135a236fbafa50898e4aeb79aedbabf49834b714804e4a2f13e299c299d",
        ),
        (
            2048,
            224,
            None,
            40,
            Some(1),
            "f474005beac4eeb36b85afbdaa62747c6035528ddcdbaf79f8ab792d2fb147a8",
        ),
        (
            2048,
            256,
            None,
            1,
            Some(7),
            "0f3cb5e2cf33b85bcae8f6be785275238c08ad3ecebcc24e08666825a3ab724e",
        ),
    ] {
        assert_eq!(made(bits, order, hash, seed, index), Some(hex(sum)));
    }
    assert_eq!(made(1024, 160, None, 45, None), None);
}
#[test]
fn groups_with_names() {
    for name in NAMES {
        let own = Group::named(Kind::Ordered, name).unwrap();
        assert_eq!(own.name(), Some(name));
        let again = Group::read(Kind::Ordered, &own.der()).unwrap();
        assert_eq!(again, own);
        let short = Group::read(Kind::Exchange, &{
            let mut own = own.clone();
            own.kind = Kind::Exchange;
            own.der()
        });
        let short = short.unwrap();
        assert!(short.q.is_empty() && short.name() == Some(name));
        if own.bits() > 2048 {
            continue;
        }
        let one = dh::public_power(&own.p, &own.g, &own.q);
        assert!(own.holds(&own.g) && number(&one) == Natural::from(1u64));
        let keys = [(); 2].map(|()| Own::new(own.clone(), None).unwrap().unwrap());
        let [first, second] = [0, 1].map(|at| keys[at].shared(&keys[1 - at].public()));
        assert!(first.is_some() && first == second);
        // A number that the generator does not make.
        let last = bytes(&number(&own.p).sub(&Natural::from(2u64)));
        assert!(own.name() == Some("dh_1024_160") || !own.holds(&last) || own.q.len() > 32);
    }
}
#[test]
fn new_groups() {
    let mut heard = String::new();
    let tell = &mut |c| heard.push(c);
    for generator in [2, 3, 5] {
        let own = Group::safe(512, generator, tell).unwrap();
        assert_eq!((own.bits(), own.flaw()), (512, None));
        let half = bytes(&number(&own.p).shr(1));
        let one = dh::public_power(&own.p, &own.g, &half);
        assert_eq!(number(&one), Natural::from(1u64));
    }
    assert!(heard.ends_with("+*"));
    // From fixed seeds, since one changed bit of a prime can give another prime.
    let [own, other] = [(46, 160), (10, 256)].map(|(seed, hash)| {
        let mut raw = vec![0; 32];
        raw[31] = seed;
        let how = Making {
            hash: Some(hash),
            seed: Some(raw),
            index: Some(1),
        };
        let own = Group::ordered(Kind::Dsa, 1024, 160, &how, &mut |_| {});
        own.unwrap().unwrap()
    });
    assert_eq!((own.bits(), bits(&own.q), own.flaw()), (1024, 160, None));
    let key = Own::new(own.clone(), None).unwrap().unwrap();
    let again = older(&key.older()).unwrap();
    assert_eq!(again.secret(), key.secret());
    let [r, s] = key.sign(&[7; 32]).unwrap().unwrap();
    let (Group { p, q, g, .. }, y) = (&own, key.public());
    let public = dsa::Key { p, q, g, y: &y };
    assert!(public.verify(&[7; 32], &r, &s) && !public.verify(&[8; 32], &r, &s));

    let flaws = |change: fn(&mut Group)| {
        let mut own = own.clone();
        change(&mut own);
        own.flaw()
    };
    assert_eq!(flaws(|own| own.p[60] ^= 1), Some(Flaw::Prime));
    assert_eq!(flaws(|own| own.q[9] ^= 1), Some(Flaw::Order));
    assert_eq!(flaws(|own| own.g[9] ^= 1), Some(Flaw::Generator));
    assert_eq!(flaws(|own| own.q.clear()), Some(Flaw::Safe));
    assert_eq!(flaws(|own| own.g = vec![1]), Some(Flaw::Generator));

    // No key comes out of a group with one of them.
    let last = |p: &[u8]| bytes(&number(p).sub(&Natural::from(1u64)));
    let changes: [&dyn Fn(&mut Group); 8] = [
        &|own| own.p[60] ^= 1,
        &|own| own.q[9] ^= 2,
        &|own| own.q = other.q.clone(),
        &|own| own.g = vec![0],
        &|own| own.g = vec![1],
        &|own| own.g = last(&own.p),
        &|own| own.g = vec![2],
        &|own| own.g = other.g.clone(),
    ];
    for kind in [Kind::Dsa, Kind::Ordered] {
        let own = Group {
            kind,
            ..own.clone()
        };
        assert!(Own::new(own.clone(), None).unwrap().is_some());
        for (at, change) in changes.iter().enumerate() {
            let mut own = own.clone();
            change(&mut own);
            assert!(Own::new(own, None).unwrap().is_none(), "{kind:?} {at}");
        }
    }
    // Without an order the prime does not have to be a safe one.
    let own = Group::new(Kind::Exchange, own.p.clone(), Vec::new(), vec![2]);
    assert_eq!((own.flaw(), own.unfit()), (Some(Flaw::Safe), None));
    assert!(Own::new(own.clone(), None).unwrap().is_some());
    for at in [0, 1, 3, 4, 5] {
        let mut own = own.clone();
        if at == 1 {
            own.p[90] ^= 4;
        } else {
            changes[at](&mut own);
        }
        assert!(Own::new(own, None).unwrap().is_none(), "{at}");
    }
}
/// A generator that makes only a few numbers, with its order beside it and without.
#[test]
fn groups_that_are_too_small() {
    // The prime less one is a multiple of 2, 3, 5, 7, 11, 13, and 8191, and of a large prime.
    let one = Natural::from(1u64);
    let small = [2, 3, 5, 7, 11, 13, 8191u64];
    let factor = small.iter().fold(one.clone(), |all, own| all.mul(&(*own).into()));
    let own = Making {
        seed: Some([vec![0; 31], vec![40]].concat()),
        index: Some(1),
        ..Making::default()
    };
    let known = Group::ordered(Kind::Dsa, 2048, 224, &own, &mut |_| {});
    let large = number(&known.unwrap().unwrap().q);
    let mut times = one.shl(600);
    let p = loop {
        times = times.add(&one);
        let p = large.mul(&factor).mul(&times).add(&one);
        if is_prime(&bytes(&p)) == Some(true) {
            break p;
        }
    };
    let less = p.sub(&one);
    // What makes only as many numbers as `order` says.
    let made = |order: &Natural| {
        let most = bytes(&less.div_rem(order).0);
        let mut all = (2..200u8).map(|base| dh::public_power(&bytes(&p), &[base], &most));
        bytes(&number(&all.find(|own| number(own) != one).unwrap()))
    };
    let new = |q: Vec<u8>, g: Vec<u8>| {
        [Kind::Dsa, Kind::Ordered, Kind::Exchange].map(|kind| {
            let own = Group::new(kind, bytes(&p), q.clone(), g.clone());
            Own::new(own, None).unwrap().is_some()
        })
    };
    assert_eq!(new(bytes(&large), made(&large)), [true; 3]);
    assert!(new(Vec::new(), made(&large))[2]);
    for order in [3, 5, 7, 8191, 15, 3 * 13 * 8191, 2 * 7u64].map(Natural::from) {
        assert_eq!(new(bytes(&order), made(&order)), [false; 3]);
        assert!(!new(Vec::new(), made(&order))[2]);
    }
}
