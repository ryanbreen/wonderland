//! split_clients: the same value for the same client, and each one for its share of all.

/// The shares in their order. Each goes up to so many of 10000.
#[derive(Default)]
pub struct Shares {
    parts: Vec<(u32, Vec<u8>)>,
    total: u32,
}
const ALL: u32 = 10_000;

/// A share such as 0.5%, in parts of 10000.
fn share(word: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(word.strip_suffix(b"%")?).ok()?;
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if part.len() > 2 || !is_number(whole) || !is_number(part) {
        return None;
    }
    format!("0{whole}{part:0<2}").parse().ok()
}

impl Shares {
    /// Put one more behind the others. A star is for all that is left.
    pub fn add(&mut self, word: &[u8], value: Vec<u8>) -> Result<(), String> {
        if word == b"*" {
            self.total = self.total.max(ALL);
            self.parts.push((self.total, value));
            return Ok(());
        }
        let size = share(word).filter(|size| *size > 0).ok_or_else(|| {
            let word = String::from_utf8_lossy(word);
            format!("invalid percent value \"{word}\"")
        })?;
        self.total = self.total.saturating_add(size);
        self.parts.push((self.total, value));
        Ok(())
    }
    /// Look at all of them together.
    pub fn check(&self) -> Result<(), String> {
        match self.total > ALL {
            true => Err("percent total is greater than 100%".into()),
            false => Ok(()),
        }
    }
    /// The value for a key, or nothing for those that are left over.
    pub fn of(&self, key: &[u8]) -> Vec<u8> {
        let place = ((crate::upstream::mixed(&[key]) >> 32) * u64::from(ALL)) >> 32;
        let mut parts = self.parts.iter();
        let own = parts.find(|(end, _)| place < u64::from(*end));
        own.map_or(Vec::new(), |(_, value)| value.clone())
    }
}

#[test]
fn shares_of_clients() {
    let of = |word: &str| share(word.as_bytes());
    assert_eq!(of("0.5%"), Some(50));
    assert_eq!(
        (of("33.33%"), of("5.%"), of(".05%")),
        (Some(3333), Some(500), Some(5))
    );
    assert_eq!(
        (of("1.234%"), of("x%"), of("5"), of("-1%")),
        (None, None, None, None)
    );

    let mut shares = Shares::default();
    shares.add(b"10%", b"a".to_vec()).unwrap();
    shares.add(b"0.5%", b"b".to_vec()).unwrap();
    shares.add(b"60%", b"c".to_vec()).unwrap();
    // Neighbors among addresses are as good as any others.
    let keys = (0..40_000u32).map(|number| number.to_be_bytes());
    let mut counts = [0; 4];
    for key in keys {
        let own = shares.of(&key);
        counts[own.first().map_or(3, |byte| usize::from(byte - b'a'))] += 1;
        assert_eq!(own, shares.of(&key));
    }
    for (count, right) in counts.into_iter().zip([4000, 200, 24_000, 11_800]) {
        let near = right / 10 + 40;
        assert!((right - near..=right + near).contains(&count), "{counts:?}");
    }
}
