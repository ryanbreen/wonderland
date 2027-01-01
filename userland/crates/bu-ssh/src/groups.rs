//! The groups of a server for a key exchange in which it chooses one (RFC 4419), from a file as
//! moduli(5) describes it. Each one that it gives out was tested here first, whatever the file says
//! of the tests before: its modulus is a safe prime. As each element but the first and the last has
//! a large order then, either half of the numbers or all of them, such a one is a right generator.
use super::{kex, log};
use bu_cipher::{dh, fresh::is_safe_prime, random};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    thread,
};

/// The sizes of a modulus in bits. Smaller ones are not safe enough, whoever asks for them.
const LEAST: u32 = 2048;
const MOST: u32 = 8192;

/// A group of the file, and the number of its line.
struct Group {
    line: usize,
    modulus: Vec<u8>,
    base: Vec<u8>,
}
impl Group {
    /// The group of a line, and its size.
    fn read(number: usize, line: &[u8]) -> Option<(u32, Self)> {
        let words = line.split(|b| *b == b' ').filter(|word| !word.is_empty());
        let words: Vec<_> = words.collect();
        let [_, kind, tests, _, size, base, modulus] = words[..] else {
            return None;
        };
        let value = |word: &[u8]| std::str::from_utf8(word).ok()?.parse::<u32>().ok();
        // A safe prime that had the slow tests, and did not fail one.
        let tests = value(tests)?;
        if kind != b"2" || tests & 4 == 0 || tests & 1 != 0 {
            return None;
        }
        // A group has the size of its number less one.
        let size = value(size)?.checked_add(1)?;
        let own = Self {
            line: number,
            modulus: bytes(modulus)?,
            base: bytes(base)?,
        };
        let fits = 8 * own.modulus.len() == size as usize && own.modulus[0] & 128 != 0;
        (fits && (LEAST..=MOST).contains(&size)).then_some((size, own))
    }
    fn is_sound(&self) -> bool {
        dh::inside(&self.modulus, &self.base) && is_safe_prime(&self.modulus)
    }
}
fn bytes(hex: &[u8]) -> Option<Vec<u8>> {
    let digits = hex.iter().map(|b| Some(char::from(*b).to_digit(16)? as u8));
    let digits = digits.collect::<Option<Vec<_>>>()?;
    let pairs = digits.rchunks(2).rev();
    Some(
        pairs
            .map(|two| two.iter().fold(0, |n, d| n << 4 | d))
            .collect(),
    )
}

/// The groups of one size: the one that is in use, or those that one is still to be chosen from.
#[derive(Default)]
struct Size {
    left: Vec<Group>,
    chosen: Option<Group>,
}
impl Size {
    /// Choose one by chance, and test it. One that fails is told, and the next one comes.
    fn choose(&mut self, file: &Path) {
        while self.chosen.is_none() && !self.left.is_empty() {
            let number = random().map_or(0, u64::from_ne_bytes);
            let at = (number % self.left.len() as u64) as usize;
            let group = self.left.swap_remove(at);
            if group.is_sound() {
                self.left = Vec::new();
                self.chosen = Some(group);
            } else {
                let (file, line) = (file.display(), group.line);
                log::error(&format!(
                    "{file} line {line}: no safe prime with a generator, and not used"
                ));
            }
        }
    }
}

/// The groups of a file. One of each size is chosen and tested once, and then stays.
pub struct Groups {
    file: PathBuf,
    sizes: BTreeMap<u32, Size>,
}
impl Groups {
    /// Those for a server with these exchanges. None if it needs none, or has no file.
    pub fn read<'a>(file: &Path, mut exchanges: impl Iterator<Item = &'a str>) -> Option<Self> {
        if !exchanges.any(|name| kex::theirs(name) || name.starts_with("gss-gex-")) {
            return None;
        }
        let text = match std::fs::read(file) {
            Ok(text) => text,
            Err(error) => {
                log::debug(&format!("{}: {}", file.display(), error));
                return None;
            }
        };
        let mut sizes = BTreeMap::<u32, Size>::new();
        let lines = text.split(|b| *b == b'\n').enumerate();
        for (at, line) in lines.filter(|(_, line)| !line.starts_with(b"#")) {
            if let Some((size, group)) = Group::read(at + 1, line) {
                sizes.entry(size).or_default().left.push(group);
            }
        }
        let file = file.into();
        Some(Self { file, sizes })
    }
    /// Choose all of them. The test of 8192 bits takes most of a second, too long for a login to
    /// wait.
    pub fn prepare(&mut self) {
        let Self { file, sizes } = self;
        thread::scope(|scope| {
            for size in sizes.values_mut() {
                scope.spawn(|| size.choose(file));
            }
        });
    }
    /// The modulus and the base for a client that names the least, the best, and the largest size:
    /// the smallest one that is large enough, and if there is none the largest. None if none fits.
    pub(crate) fn take(&mut self, [least, best, most]: [u32; 3]) -> Option<[&[u8]; 2]> {
        let size = loop {
            let fits = self
                .sizes
                .keys()
                .filter(|size| (least..=most).contains(size));
            let size = *fits.clone().find(|size| **size >= best).or(fits.last())?;
            let own = self.sizes.get_mut(&size)?;
            own.choose(&self.file);
            if own.chosen.is_some() {
                break size;
            }
            self.sizes.remove(&size);
        };
        let group = self.sizes[&size].chosen.as_ref()?;
        Some([&group.modulus, &group.base])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_tested_before_it_is_used() {
        let hex = |raw: &[u8]| raw.iter().map(|b| format!("{b:02X}")).collect::<String>();
        let prime = dh::older_prime(2048);
        let good = format!("20260101000000 2 6 100 2047 2 {}\n", hex(&prime));
        // Its size and its ends are right, and that is all.
        let mut other = prime.clone();
        other[100] ^= 1;
        let bad = good.replace(&hex(&prime), &hex(&other));
        // One element has the order two, which tells each secret but for a bit.
        let mut last = prime.clone();
        last[255] -= 1;
        let low = good.replace(" 2047 2 ", &format!(" 2047 {} ", hex(&last)));
        let small = dh::older_prime(1024);
        let small = format!("20260101000000 2 6 100 1023 2 {}\n", hex(&small));
        let file = std::env::temp_dir().join(format!("bu-ssh-groups-{}", std::process::id()));
        let read = |text: &str| {
            std::fs::write(&file, text).unwrap();
            let names = ["diffie-hellman-group-exchange-sha256"];
            Groups::read(&file, names.into_iter()).unwrap()
        };
        let found = |text: &str, sizes| read(text).take(sizes).map(|[own, _]| own == prime);
        let all = [2048, 2048, 8192];
        assert_eq!(found(&format!("# groups\n{good}"), all), Some(true));
        // Whichever comes first, the sound one is left.
        for _ in 0..4 {
            let text = format!("{bad}{low}{good}{bad}");
            assert_eq!(found(&text, all), Some(true));
        }
        assert_eq!(found(&format!("{bad}{low}"), all), None);
        // Whatever a client asks for, no small one.
        assert_eq!(found(&small, [512, 1024, 8192]), None);
        assert_eq!(
            found(&format!("{small}{good}"), [512, 1024, 8192]),
            Some(true)
        );
        // Not tested, tested with a bad end, and one that says another size.
        for (from, to) in [(" 2 6 ", " 2 2 "), (" 2 6 ", " 2 7 "), (" 2047 ", " 3071 ")] {
            assert_eq!(found(&good.replace(from, to), all), None);
        }
        assert_eq!(found("no words\n\n", all), None);
        let mut ready = read(&format!("{bad}{good}"));
        ready.prepare();
        assert!(ready
            .sizes
            .values()
            .all(|size| size.left.is_empty() && size.chosen.is_some()));
        assert!(Groups::read(&file, ["curve25519-sha256"].into_iter()).is_none());
        std::fs::remove_file(&file).unwrap();
    }
}
