//! Files with a name like that of a new one, for --fuzzy.
use crate::attrs::Look;

/// The regular files of a folder.
pub struct Names(Vec<One>);
struct One {
    name: Vec<u8>,
    size: i64,
    time: i64,
}
impl Names {
    pub fn new(files: impl Iterator<Item = (Vec<u8>, Look)>) -> Self {
        let takes = |look: &Look| look.is_file() && look.size > 0;
        Self(files.filter(|(_, look)| takes(look)).map(|(name, look)| One { name, size: look.size, time: look.time }).collect())
    }
    /// The one that has this size and time, or else that with the name that is most like NAME.
    pub fn like(&self, name: &[u8], size: i64, time: i64, takes: impl Fn(&[u8]) -> bool) -> Option<(usize, &[u8])> {
        if let Some(one) = self.0.iter().find(|one| (one.size, one.time) == (size, time) && takes(&one.name)) {
            return Some((0, &one.name));
        }
        let mut best: Option<(usize, &[u8])> = None;
        for one in self.0.iter().filter(|one| ending(&one.name) == ending(name) && takes(&one.name)) {
            let most = best.map_or(usize::MAX, |(far, _)| far);
            if let Some(far) = distance(name, &one.name, most) {
                best = Some((far, &one.name));
            }
        }
        best.map(|(far, name)| (far + 1, name))
    }
}
/// What is behind the last point, without the words that say that a file is an old one.
fn ending(mut name: &[u8]) -> &[u8] {
    loop {
        name = name.strip_suffix(b"~").unwrap_or(name);
        let Some(at) = name.iter().rposition(|b| *b == b'.').filter(|at| *at > 0) else { return b"" };
        let end = &name[at..];
        if !matches!(end, b".old" | b".bak" | b".orig" | b".new") {
            return end;
        }
        name = &name[..at];
    }
}
/// How many bytes have to be put in, taken out, or changed to come from A to B, if these are fewer than MOST.
fn distance(a: &[u8], b: &[u8], most: usize) -> Option<usize> {
    let same = std::iter::zip(a, b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[same..], &b[same..]);
    if a.len().abs_diff(b.len()) >= most {
        return None;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (at, one) in a.iter().enumerate() {
        let mut before = std::mem::replace(&mut row[0], at + 1);
        for (n, other) in b.iter().enumerate() {
            let changed = before + usize::from(one != other);
            before = row[n + 1];
            row[n + 1] = changed.min(before + 1).min(row[n] + 1);
        }
        if row.iter().all(|far| *far >= most) {
            return None;
        }
    }
    row.last().copied().filter(|far| *far < most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_that_is_most_alike_is_found() {
        let file = |name: &str, size: i64| (name.as_bytes().to_vec(), Look { mode: 0o100644, size, time: size, ..Look::default() });
        let names = Names::new([file("lib-1.2.zip", 5), file("lib-1.9.tar", 6), file("lob-7.tar", 7), file("x", 0)].into_iter());
        let like = |name: &str, size: i64| names.like(name.as_bytes(), size, size, |_| true).map(|(_, name)| name);
        assert_eq!(like("lib-1.3.tar", 1), Some(&b"lib-1.9.tar"[..]));
        assert_eq!(like("other", 7), Some(&b"lob-7.tar"[..]));
        assert_eq!(like("other", 1), None);
        assert_eq!(distance(b"kitten", b"sitting", 9), Some(3));
        assert_eq!(distance(b"kitten", b"sitting", 3), None);
    }
}
