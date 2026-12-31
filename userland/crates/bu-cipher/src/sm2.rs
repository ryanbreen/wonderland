//! Signatures and encryption with SM2 (draft-shen-sm2-ecdsa-02), with the hash SM3.
use super::{
    ct_eq, der,
    ec::{Name, Scalar},
    random,
};
use bu_sys::accounts::session::Secret as Hidden;
use std::io;

/// A hash of parts one after the other.
pub type Hash<'a> = &'a dyn Fn(&[&[u8]]) -> Vec<u8>;

/// The hash that SM2 has unless someone asks for another one.
pub fn sm3(parts: &[&[u8]]) -> Vec<u8> {
    let mut own = bu_hash::new("sm3", None).expect("SM3 is one of ours");
    parts.iter().for_each(|part| own.update(part));
    own.finish()
}

/// What goes ahead of a message that is signed: a digest of the signer's identifier, of the curve,
/// and of the public key (section 5.1.4.4). None for an identifier of 8191 bytes or more.
pub fn front(id: &[u8], point: &[u8]) -> Option<Vec<u8>> {
    of_curve(Name::Sm2.numbers(), id, point)
}
fn of_curve([_, a, b, generator, _]: [Vec<u8>; 5], id: &[u8], point: &[u8]) -> Option<Vec<u8>> {
    let bits = u16::try_from(8 * id.len()).ok().filter(|_| id.len() < 8191)?;
    let parts = [&bits.to_be_bytes()[..], id, &a, &b, &generator[1..], point.get(1..)?];
    Some(sm3(&parts))
}
/// The digest of a message that is signed without an identifier, as in a certificate.
pub fn digest(point: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    Some(sm3(&[&front(b"", point)?, message]))
}

/// The signature of a digest, in DER (section 5.2).
pub fn sign(key: &dyn Scalar, digest: &[u8]) -> io::Result<Option<Vec<u8>>> {
    if digest.len() != Name::Sm2.size() {
        return Ok(None);
    }
    // One number in 2^255 gives none.
    for _ in 0..8 {
        if let Some((r, s)) = key.sign_sm2(digest, &once()?.secret()) {
            return Ok(Some(der::sequence(&[&der::integer(&r), &der::integer(&s)])));
        }
    }
    Ok(None)
}
/// A key for one use.
fn once() -> io::Result<Box<dyn Scalar>> {
    let mut seed = random()?;
    let own = Name::Sm2.secret(&seed);
    bu_sys::wipe(&mut seed);
    Ok(own)
}

/// Both coordinates of the shared point, with the bytes that go over the text (section 7.4.3).
struct Shared(Vec<u8>, Vec<u8>, Vec<u8>);
impl Drop for Shared {
    fn drop(&mut self) {
        [&mut self.0, &mut self.1, &mut self.2].into_iter().for_each(|own| bu_sys::wipe(own));
    }
}
impl Shared {
    /// None if the other side is no point of the curve, or if those bytes are all zero.
    fn new(key: &dyn Scalar, peer: &[u8], size: usize, hash: Hash) -> Option<Self> {
        let whole = Hidden(key.product(peer)?);
        let (x, y) = whole.0[1..].split_at(Name::Sm2.size());
        let mut own = Self(x.to_vec(), y.to_vec(), Vec::with_capacity(size + 64));
        for count in 1u32.. {
            if own.2.len() >= size {
                break;
            }
            let part = hash(&[&own.0, &own.1, &count.to_be_bytes()]);
            own.2.extend(part);
        }
        own.2.truncate(size);
        own.2.iter().any(|byte| *byte != 0).then_some(own)
    }
    fn over(&self, text: &[u8]) -> Vec<u8> {
        text.iter().zip(&self.2).map(|(own, over)| own ^ over).collect()
    }
    fn check(&self, text: &[u8], hash: Hash) -> Vec<u8> {
        hash(&[&self.0, text, &self.1])
    }
}

/// A text that only the owner of the key can read, as a SEQUENCE of the point, the check, and the
/// text (section 7.2). None for an empty text, and for a key that is no point of the curve.
pub fn seal(point: &[u8], text: &[u8], hash: Hash) -> io::Result<Option<Vec<u8>>> {
    // A single byte has a bad number once in 256 times.
    for _ in 0..64 {
        if let Some(own) = sealed(&*once()?, point, text, hash) {
            return Ok(Some(own));
        }
    }
    Ok(None)
}
fn sealed(once: &dyn Scalar, point: &[u8], text: &[u8], hash: Hash) -> Option<Vec<u8>> {
    let shared = Shared::new(once, point, text.len(), hash)?;
    let half = once.public();
    let (x, y) = half[1..].split_at(half.len() / 2);
    Some(der::sequence(&[
        &der::integer(x),
        &der::integer(y),
        &der::value(4, &shared.check(text, hash)),
        &der::value(4, &shared.over(text)),
    ]))
}
/// The text again (section 7.3). None if the key, the hash, or the bytes are others.
pub fn open(key: &dyn Scalar, raw: &[u8], hash: Hash) -> Option<Vec<u8>> {
    let mut seq = der::Der::sequence(raw)?;
    let size = Name::Sm2.size();
    let mut half = vec![4];
    for _ in 0..2 {
        let own = seq.integer()?;
        half.resize(half.len() + size.checked_sub(own.len())?, 0);
        half.extend(own);
    }
    let (check, over) = (seq.read(4)?, seq.read(4)?);
    seq.end()?;
    let shared = Shared::new(key, &half, over.len(), hash)?;
    let mut text = shared.over(over);
    if !ct_eq(&shared.check(&text, hash), check) {
        bu_sys::wipe(&mut text);
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{super::bytes, *};
    use crate::ec::{example, example_verifies};

    /// Appendix A.2, example 1.
    #[test]
    fn signature_of_the_draft() {
        let secret = bytes("128b2fa8bd433c6c068c8d803dff79792a519a55171b1b650c23661d15897263");
        let nonce = bytes("6cb28d99385c175c94f94e934817663fc176d925dd72b727260dbaae1fb2f96f");
        let (key, numbers) = example(&secret);
        let point = key.public();
        let front = of_curve(numbers, b"ALICE123@YAHOO.COM", &point).unwrap();
        let want = bytes("f4a38489e32b45b6f876e3ac2168ca392362dc8f23459c1d1146fc3dbfb7bc9a");
        assert_eq!(front, want);
        let digest = sm3(&[&front, b"message digest"]);
        let (r, s) = key.sign_sm2(&digest, &Hidden(nonce)).unwrap();
        assert_eq!(r, bytes("40f1ec59f793d9f49e09dcef49130d4194f79fb1eed2caa55bacdb49c4e755d1"));
        assert_eq!(s, bytes("6fc6dac32c5d5cf10c77dfb20f7c2eb667a457872fb09ec56327a67ec7deebe7"));
        assert!(example_verifies(&point, &digest, &r, &s));
        assert!(!example_verifies(&point, &digest, &s, &r));
        assert!(!example_verifies(&point, &want, &r, &s));
    }
    /// Appendix C.2, example 1.
    #[test]
    fn encryption_of_the_draft() {
        let secret = bytes("1649ab77a00637bd5e2efe283fbf353534aa7f7cb89463f208ddbc2920bb0da0");
        let nonce = bytes("4c62eefd6ecfc2b95b92fd6c3d9575148afa17425546d49018e5388d49dd7b4f");
        let (key, once) = (example(&secret).0, example(&nonce).0);
        let own = sealed(&*once, &key.public(), b"encryption standard", &sm3).unwrap();
        let want = der::sequence(&[
            &der::integer(&bytes("245c26fb68b1ddddb12c4b6bf9f2b6d5fe60a383b0d18d1c4144abf17f6252e7")),
            &der::integer(&bytes("76cb9264c2a7e88e52b19903fdc47378f605e36811f5c07423a24b84400f01b8")),
            &der::value(4, &bytes("9c3d7360c30156fab7c80a0276712da9d8094a634b766d3a285e07480653426d")),
            &der::value(4, &bytes("650053a89b41c418b0c3aad00d886c00286467")),
        ]);
        assert_eq!(own, want);
        assert_eq!(open(&*key, &own, &sm3).unwrap(), b"encryption standard");
    }
    /// Texts of any size come back, and nothing that was changed on the way does.
    #[test]
    fn texts_there_and_back() {
        let key = Name::Sm2.secret(&[3; 80]);
        let sha = |parts: &[&[u8]]| crate::hash(256, &parts.concat());
        for size in [1, 32, 33, 1000] {
            let text = vec![7; size];
            let own = seal(&key.public(), &text, &sm3).unwrap().unwrap();
            assert_eq!(open(&*key, &own, &sm3), Some(text));
            assert_eq!(open(&*key, &own, &sha), None);
        }
        assert_eq!(seal(&key.public(), b"", &sm3).unwrap(), None);
        assert_eq!(seal(&[4; 65], b"text", &sm3).unwrap(), None);
    }
}
