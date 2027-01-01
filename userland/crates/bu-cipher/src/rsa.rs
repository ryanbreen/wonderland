//! RSA signatures and decryption with a private key (RFC 8017), with its primes where they are
//! there. The time depends only on the size of the key.
use super::{
    ct_eq,
    dh::{power, public_power},
    hash, hmac,
    num::{product, Field, Num},
    random,
    signature::{mask, sound},
};
use std::io;

/// A modulus and the two exponents, as big-endian bytes.
pub struct Private {
    n: Vec<u8>,
    e: u32,
    /// As long as the modulus.
    d: Vec<u8>,
    /// The primes, the inverse of the second modulo the first, and the exponent for each. Each is
    /// as long as half the modulus. A key of another shape has no exponents here, and signs
    /// without the primes.
    halves: Option<[Vec<u8>; 5]>,
    /// The exponent for each prime as the file has them, which nothing but a check uses.
    pub(crate) exponents: Option<[Vec<u8>; 2]>,
}
/// The numbers of a key as big-endian bytes, the last three as `Private::with` has them.
pub struct Parts<'a> {
    pub n: &'a [u8],
    pub e: u32,
    pub d: &'a [u8],
    pub p: &'a [u8],
    pub q: &'a [u8],
    pub inverse: &'a [u8],
}
impl Drop for Private {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.d);
        let halves = self.halves.iter_mut().flatten();
        let halves = halves.chain(self.exponents.iter_mut().flatten());
        halves.for_each(|half| bu_sys::wipe(half));
    }
}

impl Private {
    /// A key of 1024 to 8192 bits.
    pub fn new(n: &[u8], e: u32, d: &[u8]) -> Option<Self> {
        let usual = (128..=1024).contains(&n.len()) && n[0] > 0 && n[n.len() - 1] & 1 == 1;
        let small = d.len() < n.len() || d.len() == n.len() && d < n;
        (usual && small).then(|| Self {
            n: n.to_vec(),
            e,
            d: [&vec![0; n.len() - d.len()][..], d].concat(),
            halves: None,
            exponents: None,
        })
    }
    /// The same key with its two primes, and the inverse of the second one modulo the first one,
    /// which make a signature four times as fast. A key of another shape signs without them.
    pub fn with(mut self, p: &[u8], q: &[u8], inverse: &[u8]) -> Self {
        let size = self.n.len() / 2;
        let usual =
            |prime: &[u8]| prime.len() == size && prime[0] & 128 != 0 && prime[size - 1] & 1 == 1;
        let known = [128, 192, 256].contains(&size) && self.n.len() == 2 * size;
        let quick = known && usual(p) && usual(q) && inverse.len() <= size && self.e > 1;
        let [one, two] = [p, q].map(|prime| match size {
            _ if !quick => Vec::new(),
            128 => shortened::<16>(prime, &self.d),
            192 => shortened::<24>(prime, &self.d),
            _ => shortened::<32>(prime, &self.d),
        });
        let zeros = vec![0; p.len().saturating_sub(inverse.len())];
        let inverse = [&zeros[..], inverse].concat();
        self.halves = Some([p.to_vec(), q.to_vec(), inverse, one, two]);
        self
    }
    /// All of its numbers, if the primes are there.
    pub fn parts(&self) -> Option<Parts<'_>> {
        let [p, q, inverse, ..] = self.halves.as_ref()?;
        Some(Parts {
            n: &self.n,
            e: self.e,
            d: &self.d,
            p,
            q,
            inverse,
        })
    }
    /// The halves of a key whose shape lets them sign.
    fn quick(&self) -> Option<&[Vec<u8>; 5]> {
        self.halves.as_ref().filter(|own| !own[3].is_empty())
    }
    pub fn bits(&self) -> usize {
        8 * self.n.len() - self.n[0].leading_zeros() as usize
    }
    pub fn public(&self) -> (&[u8], u32) {
        (&self.n, self.e)
    }
    /// The signature of an encoded message below the modulus.
    pub fn sign(&self, encoded: &[u8]) -> Vec<u8> {
        let own = self.quick().filter(|_| encoded.len() == self.n.len());
        let quick = own.map(|own| match own[0].len() {
            128 => joined::<16>(own, encoded),
            192 => joined::<24>(own, encoded),
            _ => joined::<32>(own, encoded),
        });
        // Who gets a signature that is right modulo one prime alone can compute that prime. So one
        // that a fault of the machine or a wrong number in the file changed never leaves here.
        let right = |own: &Vec<u8>| public_power(&self.n, own, &self.e.to_be_bytes()) == encoded;
        let quick = quick.filter(right);
        quick.unwrap_or_else(|| power(&self.n, encoded, &self.d))
    }
    /// What is in a message that is encrypted with padding of type 2 (RFC 8017 section 7.2.2).
    /// Every fault looks the same.
    pub fn decrypt(&self, message: &[u8]) -> Option<Vec<u8>> {
        let zeros = message.iter().take_while(|b| **b == 0).count();
        let message = &message[zeros..];
        let size = self.n.len();
        if (message.len(), message) >= (size, &self.n) {
            return None;
        }
        let mut whole = self.sign(&[&vec![0; size - message.len()][..], message].concat());
        // Where the first zero behind the first two bytes is, found without a branch.
        let (mut end, mut found) = (0, 0);
        for (i, b) in whole.iter().enumerate().skip(2) {
            let zero = usize::from(std::hint::black_box(*b) == 0) & (1 - found);
            end |= i * zero;
            found |= zero;
        }
        let right = (whole[0] == 0) & (whole[1] == 2) & (found == 1) & (end >= 10);
        let own = right.then(|| whole[end + 1..].to_vec());
        bu_sys::wipe(&mut whole);
        own
    }
}
impl Private {
    /// The same as `decrypt`, but a wrong padding gives a text that no one without the key can
    /// tell from a right one: the same text for the same message, made of that and the key
    /// (draft-irtf-cfrg-rsa-guidance-06 section 7.2). None for a message that is longer than the
    /// modulus, or not below it.
    pub fn decrypt_quietly(&self, message: &[u8]) -> Option<Vec<u8>> {
        let size = self.n.len();
        let mut whole = self.raw(message)?;
        let mut sealed = vec![0; size - message.len()];
        sealed.extend(message);
        let mut secret = hash(256, &self.d);
        let mut key = hmac(256, &secret, &sealed);
        let sizes = stream(&key, b"length", 256);
        let mut other = stream(&key, b"message", size);
        let most = size - 11;
        let bits = (1 << (usize::BITS - most.leading_zeros())) - 1;
        // Everything from here on is found without a branch: the length of the other text, where
        // the first zero behind the first two bytes is, and which text it is.
        let above =
            |a: usize, b: usize| std::hint::black_box(b.wrapping_sub(a) >> (usize::BITS - 1));
        let choose = |one: usize, a: usize, b: usize| {
            let mask = one.wrapping_neg();
            (a & mask) | (b & !mask)
        };
        let length = sizes.chunks_exact(2).fold(0, |length, own| {
            let own = usize::from(u16::from_be_bytes([own[0], own[1]])) & bits;
            choose(above(own, most), length, own)
        });
        let (mut end, mut found) = (0, 0);
        for (i, b) in whole.iter().enumerate().skip(2) {
            let zero = usize::from(std::hint::black_box(*b) == 0) & (1 - found);
            end |= i * zero;
            found |= zero;
        }
        let right = usize::from(whole[0] == 0)
            & usize::from(whole[1] == 2)
            & found
            & (1 - above(10, end));
        let start = choose(right, end + 1, size - length);
        let mask = (right as u8).wrapping_neg();
        let both = whole.iter().zip(&other).map(|(a, b)| a & mask | b & !mask);
        let mut both: Vec<u8> = both.collect();
        let own = both[start..].to_vec();
        [&mut whole, &mut secret, &mut key, &mut other, &mut both]
            .into_iter()
            .for_each(|own| bu_sys::wipe(own));
        Some(own)
    }
    /// The power itself, in as many bytes as the modulus has. None for a message that is longer
    /// than that, or not below it.
    pub fn raw(&self, message: &[u8]) -> Option<Vec<u8>> {
        let mut whole = vec![0; self.n.len().checked_sub(message.len())?];
        whole.extend(message);
        (whole < self.n).then(|| self.sign(&whole))
    }
}
/// The bytes that a key and a label give (section 7.1 of that draft).
fn stream(key: &[u8], label: &[u8], size: usize) -> Vec<u8> {
    let bits = (8 * size as u32).to_be_bytes();
    let mut out = Vec::with_capacity(size + 32);
    for count in 0u16.. {
        if out.len() >= size {
            break;
        }
        out.extend(hmac(256, key, &[&count.to_be_bytes(), label, &bits[2..]].concat()));
    }
    out.truncate(size);
    out
}
/// The power that `Private::raw` takes back, of a number that is as long as the modulus and below
/// it.
pub fn seal_raw(n: &[u8], e: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    let fits = sound(n, e) && message.len() == n.len() && message < n;
    fits.then(|| public_power(n, message, e))
}
/// RSASVE of SP 800-56B section 7.2.1: a random number for the owner of the key, sealed and as it
/// is. None if the numbers are not those of a key.
pub fn encap(n: &[u8], e: &[u8]) -> io::Result<Option<[Vec<u8>; 2]>> {
    if !sound(n, e) {
        return Ok(None);
    }
    let mut own = vec![0; n.len()];
    let spare = n[0].leading_zeros();
    loop {
        for part in own.chunks_mut(256) {
            part.copy_from_slice(&random::<256>()?[..part.len()]);
        }
        own[0] &= 0xff >> spare;
        // Zero, one, and the modulus less one say nothing of the key, and no one draws them.
        let (last, front) = own.split_last().expect("a modulus is that long");
        let small = *last < 2 && front.iter().all(|b| *b == 0);
        if own[..] < *n && !small {
            break;
        }
    }
    let sealed = public_power(n, &own, e);
    Ok(Some([sealed, own]))
}
impl Private {
    /// The number that `encap` sealed (section 7.2.1.3).
    pub fn decap(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (last, front) = sealed.split_last()?;
        let small = *last < 2 && front.iter().all(|b| *b == 0);
        // The modulus is odd, so that the number below it is the same but for the last bit.
        let (end, start) = self.n.split_last()?;
        let large = front == start && *last == end - 1;
        let fits = sealed.len() == self.n.len() && !small && !large;
        fits.then(|| self.raw(sealed))?
    }
}
/// How RSAES-OAEP pads (RFC 8017 section 7.1): the bits of its hash, and of the one that makes its
/// masks, as `hash` takes them, and a label.
#[derive(Clone, Copy)]
pub struct Oaep<'a> {
    pub hash: usize,
    pub mask: usize,
    pub label: &'a [u8],
}
/// Encrypt a message with padding of type 2 (section 7.2.1) for a public key, whose numbers are
/// big-endian bytes without zeros in front. None if they are not those of a key, or if the message
/// is too long for it.
pub fn seal(n: &[u8], e: &[u8], message: &[u8]) -> io::Result<Option<Vec<u8>>> {
    if !sound(n, e) || message.len() + 11 > n.len() {
        return Ok(None);
    }
    let fill = n.len() - 3 - message.len();
    let mut whole = Vec::with_capacity(n.len());
    whole.extend([0, 2]);
    while whole.len() < 2 + fill {
        let more = random::<64>()?;
        let left = 2 + fill - whole.len();
        whole.extend(more.iter().filter(|b| **b != 0).take(left));
    }
    whole.push(0);
    whole.extend(message);
    let sealed = public_power(n, &whole, e);
    bu_sys::wipe(&mut whole);
    Ok(Some(sealed))
}
/// The same with RSAES-OAEP.
pub fn seal_oaep(n: &[u8], e: &[u8], message: &[u8], how: Oaep) -> io::Result<Option<Vec<u8>>> {
    let size = how.hash / 8;
    if !sound(n, e) || message.len() + 2 * size + 2 > n.len() {
        return Ok(None);
    }
    let mut whole = vec![0; n.len()];
    let (seed, block) = whole[1..].split_at_mut(size);
    seed.copy_from_slice(&random::<64>()?[..size]);
    block[..size].copy_from_slice(&hash(how.hash, how.label));
    let start = block.len() - message.len();
    block[start - 1] = 1;
    block[start..].copy_from_slice(message);
    mask(how.mask, seed, block);
    mask(how.mask, block, seed);
    let sealed = public_power(n, &whole, e);
    bu_sys::wipe(&mut whole);
    Ok(Some(sealed))
}
impl Private {
    /// What is in a message that is encrypted with RSAES-OAEP (section 7.1.2). Every fault looks
    /// the same.
    pub fn open_oaep(&self, message: &[u8], how: Oaep) -> Option<Vec<u8>> {
        let (length, size) = (self.n.len(), how.hash / 8);
        if message.len() != length || message >= &self.n || length < 2 * size + 2 {
            return None;
        }
        let mut whole = self.sign(message);
        let (first, rest) = whole.split_at_mut(1);
        let (seed, block) = rest.split_at_mut(size);
        mask(how.mask, block, seed);
        mask(how.mask, seed, block);
        let label = ct_eq(&block[..size], &hash(how.hash, how.label));
        // Where the one behind the zeros is, and whether anything else stands there, found
        // without a branch.
        let (mut at, mut found, mut other) = (0, 0, 0);
        for (i, b) in block.iter().enumerate().skip(size) {
            let b = std::hint::black_box(*b);
            let one = usize::from(b == 1) & (1 - found);
            other |= usize::from(b != 0) & (1 - found) & (1 - one);
            at |= i * one;
            found |= one;
        }
        let right = (first[0] == 0) & label & (found == 1) & (other == 0);
        let own = right.then(|| block[at + 1..].to_vec());
        bu_sys::wipe(&mut whole);
        own
    }
}
/// The exponent modulo one less than a prime.
fn shortened<const N: usize>(prime: &[u8], d: &[u8]) -> Vec<u8> {
    // Nothing but additions has an even modulus.
    let f = Field::<N>::new(Num::read(prime).sub(Num::ONE).0);
    let mut out = vec![0; 8 * N];
    f.whole(d.iter().copied()).write(&mut out);
    out
}
/// The signature from those modulo each prime (section 5.1.2), whose primes take all bits of
/// their limbs. Nothing here depends on a secret but the numbers.
fn joined<const N: usize>(own: &[Vec<u8>; 5], encoded: &[u8]) -> Vec<u8> {
    let [p, q, inverse, short, other] = own;
    let (high, low) = encoded.split_at(encoded.len() / 2);
    let modulo = |prime: &[u8], exponent: &[u8]| {
        let f = Field::<N>::new(Num::read(prime));
        let high = f.encode(Num::read(high));
        let own = f.add(high, Num::read(low).reduce(0, f.m));
        let exponent = Num::<N>::read(exponent);
        let own = f.decode(f.secret_power(f.encode(own), exponent.bits()));
        (f, own)
    };
    let ((f, one), (g, two)) = (modulo(p, short), modulo(q, other));
    let apart = f.sub(one, two.reduce(0, f.m));
    let times = f.mul(f.encode(apart), Num::read(inverse));
    let (low, high) = product(times, g.m, two);
    let mut out = vec![0; 16 * N];
    let (one, two) = out.split_at_mut(8 * N);
    high.write(one);
    low.write(two);
    out
}

#[test]
fn primes_change_no_signature() {
    let texts = super::pem::texts(include_bytes!("../tests/data/rsa.pem"));
    assert_eq!(texts.len(), 3);
    for (_, text) in texts {
        let raw = super::pem::decode(text).unwrap();
        let mut seq = super::der::Der::sequence(&raw).unwrap();
        seq.read(2).unwrap();
        let mut next = || seq.integer().unwrap();
        let (n, e, d, p, q) = (next(), next(), next(), next(), next());
        let (_, _, inverse) = (next(), next(), next());
        assert_eq!(e, [1, 0, 1]);
        let key = || Private::new(n, 65537, d).unwrap();
        let mut largest = n.to_vec();
        *largest.last_mut().unwrap() -= 1;
        let mut low = vec![0; n.len()];
        low[n.len() - 1] = 2;
        let mut encoded = vec![0xff; n.len()];
        encoded[0] = 0;
        let all = [encoded, largest, low, [&[0; 3], p, &q[3..]].concat()];
        let some = if p.len() == 128 { 4 } else { 1 };
        for (i, encoded) in all.into_iter().take(some).enumerate() {
            let plain = key().sign(&encoded);
            let own = key().with(p, q, inverse);
            let halves = own.halves.as_ref().unwrap();
            let quick = match p.len() {
                128 => joined::<16>(halves, &encoded),
                192 => joined::<24>(halves, &encoded),
                _ => joined::<32>(halves, &encoded),
            };
            assert!(quick == plain && own.sign(&encoded) == plain);
            assert!(public_power(n, &plain, &[1, 0, 1]) == encoded);
            if i != 1 {
                continue;
            }
            // A wrong number gives a right signature too.
            let mut wrong = p.to_vec();
            wrong[9] ^= 4;
            for own in [key().with(&wrong, q, inverse), key().with(q, p, inverse)] {
                assert!(own.quick().is_some() && own.sign(&encoded) == plain);
            }
        }
        assert!(key().with(&p[1..], q, inverse).quick().is_none());
        let own = key().with(p, q, inverse);
        let padded = |kind: u8, fill: usize| {
            let mut whole = vec![7; n.len()];
            (whole[0], whole[1], whole[2 + fill]) = (0, kind, 0);
            own.decrypt(&public_power(n, &whole, &[1, 0, 1]))
        };
        assert_eq!(padded(2, 8), Some(vec![7; n.len() - 11]));
        assert!(padded(2, 7).is_none() && padded(1, 8).is_none() && own.decrypt(n).is_none());
        let text = [&[1, 0, 1][..], &[9; 21]].concat();
        let sealed = seal(n, &[1, 0, 1], &text).unwrap().unwrap();
        assert_eq!(own.decrypt(&sealed), Some(text.clone()));
        assert_eq!(seal(n, &[1, 0, 1], &vec![1; n.len() - 10]).unwrap(), None);
        for (hash, mask, label) in [(160, 160, &b""[..]), (256, 512, b"label")] {
            let how = Oaep { hash, mask, label };
            for text in [&text[..], &[], &vec![0; n.len() - 2 * hash / 8 - 2]] {
                let sealed = seal_oaep(n, &[1, 0, 1], text, how).unwrap().unwrap();
                assert_eq!(own.open_oaep(&sealed, how).as_deref(), Some(text));
                let other = Oaep { label: b"x", ..how };
                assert!(own.open_oaep(&sealed, other).is_none());
                assert!(own.open_oaep(&sealed[1..], how).is_none());
            }
            let long = vec![0; n.len() - 2 * hash / 8 - 1];
            assert!(seal_oaep(n, &[1, 0, 1], &long, how).unwrap().is_none());
        }
        let [sealed, secret] = encap(n, &[1, 0, 1]).unwrap().unwrap();
        assert_eq!(own.decap(&sealed), Some(secret));
        let (mut one, mut last) = (vec![0; n.len()], n.to_vec());
        one[n.len() - 1] = 1;
        last[n.len() - 1] -= 1;
        assert!([&one[..], &last, n].iter().all(|sealed| own.decap(sealed).is_none()));
        assert!(own.raw(n).is_none() && own.raw(&[&[0], n].concat()).is_none());
        assert_eq!(seal_raw(n, &[1, 0, 1], n), None);
    }
}

/// The cases of draft-irtf-cfrg-rsa-guidance-06 appendix B.1.
#[test]
fn wrong_padding_gives_a_text() {
    let text = include_str!("../tests/data/rsa-guidance.txt");
    let (key, cases) = text.split_at(text.rfind("-----\n").unwrap() + 6);
    let key = crate::private::Private::read(key.as_bytes(), &mut || None);
    let Ok(crate::private::Private::Rsa(key)) = &key else {
        panic!("no key");
    };
    for (i, case) in cases.lines().enumerate() {
        let (sealed, want) = case.split_once(' ').unwrap();
        let sealed = crate::bytes(sealed);
        assert_eq!(key.decrypt_quietly(&sealed), Some(crate::bytes(want)), "{i}");
        assert_eq!(key.decrypt(&sealed).is_some(), i < 3, "{i}");
    }
    assert!(key.decrypt_quietly(&[255; 256]).is_none());
    assert!(key.decrypt_quietly(&[0; 257]).is_none());
    assert_eq!(key.decrypt_quietly(&[5]), key.decrypt_quietly(&[0, 5]));
}
