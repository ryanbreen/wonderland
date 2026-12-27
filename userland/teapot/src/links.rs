//! Links that nobody can make up, and that can end: secure_link.
use crate::{log::since_epoch, serve::Exchange, units, vars::LINK};
use bu_hash::{Digest, Md5};
use bu_http::auth;

fn md5(parts: &[&[u8]]) -> [u8; 16] {
    let mut sum = Md5::new();
    parts.iter().for_each(|part| sum.update(part));
    sum.digest()
}
/// Whether two texts are the same. How long that takes says nothing of where they differ.
fn is_same(text: &[u8], right: &[u8]) -> bool {
    let differ = |sum, (a, b): (&u8, &u8)| sum | a ^ b;
    text.len() == right.len() && text.iter().zip(right).fold(0, differ) == 0
}
/// Whether a text is this sum in base64 for URLs, with or without its padding.
fn is_sum(text: &[u8], sum: &[u8; 16]) -> bool {
    let text = text.strip_suffix(b"==").unwrap_or(text);
    let right = auth::base64(sum).into_iter().map(|byte| match byte {
        b'+' => b'-',
        b'/' => b'_',
        byte => byte,
    });
    let right: Vec<u8> = right.take(22).collect();
    is_same(text, &right)
}
/// The link behind /PREFIX/SUM/ if the sum is that of the link and the word.
fn behind<'a>(target: &'a [u8], word: &[u8]) -> Option<&'a [u8]> {
    let mut parts = target.strip_prefix(b"/")?.splitn(3, |byte| *byte == b'/');
    let (_, sum, link) = (parts.next()?, parts.next()?, parts.next()?);
    let right = u128::from_be_bytes(md5(&[link, word]));
    let is_right = is_same(
        &sum.to_ascii_lowercase(),
        format!("{right:032x}").as_bytes(),
    );
    (!link.is_empty() && is_right).then_some(link)
}

impl Exchange {
    /// The value of $secure_link, which stays what it was first.
    pub fn secure_link(&mut self) -> Option<Vec<u8>> {
        if self.link_verdict.is_none() {
            // The texts of the directives can have the variable itself.
            self.link_verdict = Some(self.once(LINK, "secure_link", Self::weigh_link)?);
        }
        self.link_verdict.clone().flatten()
    }
    fn weigh_link(&mut self) -> Option<Vec<u8>> {
        let settings = self.settings();
        if let Some(word) = &settings.secure_link_secret {
            return behind(self.request.target(), word).map(<[u8]>::to_vec);
        }
        let (Some(link), Some(of)) = (&settings.secure_link, &settings.secure_link_md5) else {
            return None;
        };
        let given = self.expand(link);
        let mut parts = given.splitn(2, |byte| *byte == b',');
        let sum = parts.next().unwrap_or_default();
        let mut is_late = false;
        if let Some(end) = parts.next() {
            let time = units::number(end).filter(|time| *time > 0)?;
            is_late = time < since_epoch().as_secs();
            // The text of the sum can have it.
            self.link_end = Some(end.into());
        }
        let text = self.expand(of);
        let value = if is_late { b"0" } else { b"1" };
        is_sum(sum, &md5(&[&text])).then(|| value.into())
    }
}

#[test]
fn links_with_a_sum() {
    let hex = |text: &[u8]| format!("{:032x}", u128::from_be_bytes(md5(&[text])));
    let sum = hex(b"a/bword");
    let of = |target: String| behind(target.as_bytes(), b"word").map(<[u8]>::to_vec);
    let link = Some(b"a/b".to_vec());
    assert_eq!(of(format!("/p/{sum}/a/b")), link);
    assert_eq!(of(format!("/p/{}/a/b", sum.to_uppercase())), link);
    assert_eq!(of(format!("/p/{sum}/a/b?c")), None);
    assert_eq!(of(format!("/p/{sum}")), None);
    // The sum of nothing but the word is no link.
    assert_eq!(of(format!("/p/{}/", hex(b"word"))), None);

    // A sum of RFC 1321.
    let sum = md5(&[b"abcdefghijklmnopqrstuvwxyz"]);
    assert!(is_sum(b"w_zT12GS5AB9-0lsymfhOw", &sum));
    assert!(is_sum(b"w_zT12GS5AB9-0lsymfhOw==", &sum));
    assert!(!is_sum(b"w/zT12GS5AB9+0lsymfhOw==", &sum));
    assert!(!is_sum(b"w_zT12GS5AB9-0lsymfhO", &sum));
}
