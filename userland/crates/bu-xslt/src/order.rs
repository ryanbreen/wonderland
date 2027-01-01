//! Lists in order, with a look at the clock while they get there: how long a list is, and how much
//! of two keys is the same, is up to whoever wrote the document.
use crate::Fault;

/// Merge a list whose pieces of so many are in order each, until all of it is. IS_BEHIND says of
/// two, of which the first one was in front so far, that they have to change places; those that
/// are the same stay as they were.
pub fn merge<T: Copy>(
    mut list: Vec<T>,
    mut size: usize,
    mut is_behind: impl FnMut(&T, &T) -> Result<bool, Fault>,
) -> Result<Vec<T>, Fault> {
    let mut out = Vec::with_capacity(if size < list.len() { list.len() } else { 0 });
    while size < list.len() {
        for both in list.chunks(2 * size) {
            let (mut one, mut other) = both.split_at(size.min(both.len()));
            // Often there is nothing to do.
            let is_done = match (one.last(), other.first()) {
                (Some(last), Some(first)) => !is_behind(last, first)?,
                _ => true,
            };
            while let (Some(first), Some(second), false) = (one.first(), other.first(), is_done) {
                if is_behind(first, second)? {
                    out.push(*second);
                    other = &other[1..];
                } else {
                    out.push(*first);
                    one = &one[1..];
                }
            }
            out.extend_from_slice(one);
            out.extend_from_slice(other);
        }
        std::mem::swap(&mut list, &mut out);
        out.clear();
        size *= 2;
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_sorts_as_the_library_does() {
        let mut random = bu_damage::Random(5);
        for count in [0, 1, 2, 3, 31, 64, 65, 1000] {
            for (most, size) in [(4, 1), (1 << 20, 1), (50, 16)] {
                let mut list: Vec<(usize, usize)> =
                    (0..count).map(|at| (random.below(most), at)).collect();
                for piece in list.chunks_mut(size) {
                    piece.sort_by_key(|own| own.0);
                }
                let mut right = list.clone();
                right.sort_by_key(|own| own.0);
                assert_eq!(
                    merge(list, size, |one, other| Ok(one.0 > other.0)),
                    Ok(right)
                );
            }
        }
    }
    /// The first comparison that has no time left is the last one.
    #[test]
    fn it_ends_when_a_comparison_fails() {
        let mut left = 1000;
        let made = merge((0..1 << 16).rev().collect(), 1, |one: &i32, other| {
            left -= 1;
            match left {
                0 => Err(Fault::new("late")),
                _ => Ok(one > other),
            }
        });
        assert_eq!((made, left), (Err(Fault::new("late")), 0));
    }
}
