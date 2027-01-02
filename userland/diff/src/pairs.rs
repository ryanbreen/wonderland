//! The names that two directories share, and a quick look at the files behind them.
use bu_collate::Collation;
use bu_sys::{Child, Entry};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// The indices of a name in the lists of two directories.
pub type Pair = [Option<usize>; 2];

/// Pair the names of two directories, in the order of the locale. With FOLD, names that differ only in
/// case are a pair too, where neither has one that is the same.
pub fn pairs(lists: &mut [Vec<Child>; 2], fold: bool, collation: &Collation) -> Vec<Pair> {
    let compare = |a: &Child, b: &Child| {
        let (a, b) = (a.name.as_encoded_bytes(), b.name.as_encoded_bytes());
        let by_locale = match fold {
            true => std::cmp::Ordering::Equal,
            false => collation.compare(a, b),
        };
        by_locale.then_with(|| a.cmp(b))
    };
    for list in lists.iter_mut() {
        list.sort_unstable_by(compare);
    }
    let [left, right] = &*lists;
    if fold {
        let [left, right] = [left, right].map(|list| {
            list.iter()
                .map(|child| child.name.as_os_str())
                .collect::<Vec<_>>()
        });
        return folded(&left, &right);
    }
    let mut pairs = Vec::with_capacity(left.len().max(right.len()));
    let (mut i, mut j) = (0, 0);
    loop {
        let order = match (left.get(i), right.get(j)) {
            (None, None) => return pairs,
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(l), Some(r)) => compare(l, r),
        };
        let (l, r) = (order.is_le().then_some(i), order.is_ge().then_some(j));
        i += usize::from(l.is_some());
        j += usize::from(r.is_some());
        pairs.push([l, r]);
    }
}

fn folded(left: &[&OsStr], right: &[&OsStr]) -> Vec<Pair> {
    let lower = |name: &OsStr| match name.to_str() {
        Some(text) => OsString::from(text.to_lowercase()),
        None => name.to_ascii_lowercase(),
    };
    let mut groups = BTreeMap::<OsString, [Vec<usize>; 2]>::new();
    for (side, list) in [left, right].into_iter().enumerate() {
        for (i, name) in list.iter().enumerate() {
            groups.entry(lower(name)).or_default()[side].push(i);
        }
    }
    let mut pairs = Vec::new();
    for [mut ls, mut rs] in groups.into_values() {
        ls.retain(|&l| {
            let same = rs.iter().position(|&r| left[l] == right[r]);
            pairs.extend(same.map(|at| [Some(l), Some(rs.remove(at))]));
            same.is_none()
        });
        let (mut ls, mut rs) = (ls.into_iter(), rs.into_iter());
        loop {
            let pair = [ls.next(), rs.next()];
            if pair == [None; 2] {
                break;
            }
            pairs.push(pair);
        }
    }
    pairs
}

/// Debian's diff paired these. A directory of the usual file system of macOS cannot hold them.
#[test]
fn names_pair_with_the_same_case_first() {
    let list = |names: &'static str| names.split(' ').map(OsStr::new).collect::<Vec<_>>();
    for (left, right, wanted) in [
        ("A a", "a", "a=a A="),
        ("a", "A a", "a=a =A"),
        ("A a", "A a", "A=A a=a"),
        ("A Ab a aB", "AB a ab", "a=a A= Ab=AB aB=ab"),
        ("A", "a", "A=a"),
    ] {
        let (left, right) = (list(left), list(right));
        let name = |list: &[&OsStr], at: Option<usize>| {
            at.map_or(String::new(), |at| list[at].to_string_lossy().into())
        };
        let pairs = folded(&left, &right);
        let pairs = pairs
            .iter()
            .map(|&[l, r]| format!("{}={}", name(&left, l), name(&right, r)));
        assert_eq!(pairs.collect::<Vec<_>>().join(" "), wanted);
    }
}

/// Whether the size of a file counts as what it says. Files that the kernel makes up have a
/// size of 0, or that of a page of memory. The original takes the latter for true.
pub fn is_sized(m: &Metadata) -> bool {
    m.is_file() && m.len() > 0
}

/// The size of a block of a file.
const ROOM: usize = 64 * 1024;

/// Room for a block of each file, which all pairs use.
#[derive(Default)]
pub struct Rooms([Vec<u8>; 2]);

impl Rooms {
    /// Whether two regular files are the same, byte for byte. There is no answer if one is not
    /// a regular file after all, or gives an error: then it takes a closer look. With SIZES,
    /// two sizes that differ are an answer.
    pub fn same(&mut self, pair: [Entry; 2], sizes: bool) -> Option<bool> {
        let open = |at: Entry| {
            let file = at.open_read(false, false).ok()?;
            let m = file.metadata().ok().filter(|m| m.is_file())?;
            Some((file, m))
        };
        let [left, right] = pair;
        let (mut left, a) = open(left)?;
        let (mut right, b) = open(right)?;
        if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
            return Some(true);
        }
        let known = is_sized(&a) && is_sized(&b);
        if known && a.len() != b.len() {
            return sizes.then_some(false);
        }
        let [x, y] = &mut self.0;
        x.resize(ROOM, 0);
        y.resize(ROOM, 0);
        let mut rest = if known { a.len() } else { u64::MAX };
        while rest > 0 {
            let want = rest.min(ROOM as u64) as usize;
            let n = fill(&mut left, &mut x[..want]).ok()?;
            let m = fill(&mut right, &mut y[..want]).ok()?;
            if !bu_bytes::same(&x[..n], &y[..m]) {
                return Some(false);
            }
            if n < want {
                break;
            }
            rest -= want as u64;
        }
        Some(true)
    }
}

/// Read a small file of a known size whole, with one call.
pub fn small(path: &Path, size: u64) -> io::Result<Option<Vec<u8>>> {
    if size == 0 || size > ROOM as u64 {
        return Ok(None);
    }
    let at = Entry {
        parent: None,
        name: path,
    };
    let mut file = at.open_read(true, false)?;
    // One byte more than the size shows the end.
    let mut data = vec![0; size as usize + 1];
    let n = file.read(&mut data)?;
    data.truncate(n);
    if n as u64 != size {
        file.read_to_end(&mut data)?;
    }
    Ok(Some(data))
}

/// Fill ROOM, or as much of it as there is before the end of the file.
fn fill(file: &mut File, room: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < room.len() {
        match file.read(&mut room[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// The entry of a child of an open directory.
pub fn entry<'a>(dir: &'a File, child: &'a Child) -> Entry<'a> {
    Entry {
        parent: Some(dir),
        name: Path::new(&child.name),
    }
}
