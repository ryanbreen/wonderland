//! Decryption with ElGamal in the field of a prime (RFC 9580 section 12.4), for old messages. The
//! time depends on the sizes alone.
use super::dh;

/// `b` divided by `a` to the power of the private number, modulo the prime, as long as the prime.
/// All numbers are big-endian bytes without zeros in front. None if these cannot be such numbers.
pub fn decrypt(p: &[u8], x: &[u8], a: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    let odd = p.last().is_some_and(|b| b & 1 == 1) && p[0] != 0;
    if !(96..=2048).contains(&p.len()) || !odd || x.len() > p.len() || x.is_empty() {
        return None;
    }
    if !(dh::inside(p, a) && dh::inside(p, b)) {
        return None;
    }
    // By Fermat's theorem, the power with the exponent p - 1 - x is the inverse.
    let mut exponent = vec![0; p.len()];
    let mut borrow = 0;
    let own = x.iter().rev().chain(std::iter::repeat(&0));
    for (at, (out, x)) in exponent.iter_mut().rev().zip(own).enumerate() {
        let less = i16::from(p[p.len() - 1 - at]) - i16::from(at == 0) - i16::from(*x) - borrow;
        *out = less as u8;
        borrow = less >> 8 & 1;
    }
    let mut inverse = (borrow == 0).then(|| dh::power(p, a, &exponent))?;
    let out = dh::product(p, &inverse, b);
    bu_sys::wipe(&mut exponent);
    bu_sys::wipe(&mut inverse);
    super::clear_stack();
    Some(out)
}

/// A small message there and back, in the group of RFC 3526 with 2048 bits.
#[test]
fn opens_what_was_sealed() {
    let own = dh::Secret::numbered(14).unwrap();
    let [p, g] = own.field();
    let x = [0x5a; 40];
    let y = dh::power(p, g, &x);
    let k = [0x77; 40];
    let mut text = vec![0; 256];
    text[1..].fill(0x33);
    let (a, b) = (
        dh::power(p, g, &k),
        dh::product(p, &dh::power(p, &y, &k), &text),
    );
    assert_eq!(decrypt(p, &x, &a, &b).unwrap(), text);
    assert!(decrypt(p, &[], &a, &b).is_none() && decrypt(p, &x, &[1], &b).is_none());
}
