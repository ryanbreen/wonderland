//! The rigid disk block of the Amiga: big-endian numbers, in one of the first sixteen sectors.
//! It leads to a list of blocks, one for each partition, in the cylinders that are kept for
//! such blocks. File systems and drivers can have blocks there, too, and those stay as they are.
//! Every block has a checksum that makes the sum of its 32-bit words zero.
use super::*;

const DISK: &[u8] = b"RDSK";
const PART: &[u8] = b"PART";
/// The sectors where the block of the disk can be.
const PLACES: usize = 16;
/// The words that a block counts in its checksum, as everybody makes them.
const WORDS: usize = 64;
/// The end of a list.
const NONE: usize = u32::MAX as usize;
/// The most sectors that a table can keep for its blocks, and the fewest of a new one.
const MOST: usize = 8192;
const LEAST: usize = 384;
pub(super) const SLOTS: usize = 128;
/// The bytes of a name.
const NAME: usize = 30;
/// Where the numbers of a partition are in its block, and how many there are at least.
const NUMBERS: usize = 128;
const COUNT: usize = 16;

fn word(b: &[u8], n: usize) -> usize {
    be32(b, 4 * n)
}

fn sum(b: &[u8], words: usize) -> usize {
    (0..words).fold(0_u32, |all, n| all.wrapping_add(word(b, n) as u32)) as usize
}

/// Whether a block has this mark, and the right checksum.
fn is_good(b: &[u8], mark: &[u8]) -> bool {
    let words = word(b, 1);
    &b[..4] == mark && (WORDS / 2..=b.len() / 4).contains(&words) && sum(b, words) == 0
}
fn seal(b: &mut [u8]) {
    set32(b, 8, 0);
    let check = (sum(b, word(b, 1)) as u32).wrapping_neg();
    set32(b, 8, check as usize);
}

/// The sector of the block of the disk.
pub(super) fn place(f: &mut File, sector: usize, sectors: usize) -> Result<Option<usize>> {
    Ok(places(f, sector, sectors)?.first().copied())
}

/// Every sector with such a block, of which the first one counts.
pub(super) fn places(f: &mut File, sector: usize, sectors: usize) -> Result<Vec<usize>> {
    let mut found = Vec::new();
    for at in 0..PLACES.min(sectors) {
        let b = read(f, at * sector, 512)?;
        if &b[..4] == DISK && (WORDS / 2..=sector / 4).contains(&word(&b, 1)) {
            found.push(at);
        }
    }
    Ok(found)
}

pub(super) fn begin(t: &mut Table) -> Result<()> {
    let [_, heads, track] = t.own.shape;
    let cylinder = t.own.cylinder();
    let kept = LEAST.div_ceil(cylinder);
    let cylinders = t.own.shape[0].min(u32::MAX as usize);
    if cylinders <= kept || kept * cylinder > t.sectors {
        return Err(invalid());
    }
    let area = (kept * cylinder).min(MOST);
    let place = 2;
    let mut body = vec![0; area * t.sector];
    let b = &mut body[place * t.sector..][..t.sector];
    b[..4].copy_from_slice(DISK);
    let words = [
        (1, WORDS),
        (4, t.sector),
        (6, NONE),
        (7, NONE),
        (8, NONE),
        (9, NONE),
        (10, NONE),
        (16, cylinders),
        (17, track),
        (18, heads),
        (20, cylinders),
        (24, cylinders),
        (25, cylinders),
        (33, area - 1),
        (34, kept),
        (35, cylinders - 1),
        (36, cylinder),
        (38, place),
    ];
    for (n, value) in words {
        set32(b, 4 * n, value);
    }
    seal(b);
    t.own.body = body;
    t.own.label = place;
    t.first = kept * cylinder;
    t.last = cylinders * cylinder - 1;
    Ok(())
}

/// What a partition's block says: its first sector, its sectors, its type, and its name. This is
/// nothing for one that counts in other blocks or cylinders than the disk.
fn decode(b: &[u8], sector: usize, cylinder: usize) -> Option<Partition> {
    let number = |n: usize| be32(b, NUMBERS + 4 * n);
    let same = number(0) >= COUNT && number(1) * 4 == sector && number(3).checked_mul(number(5)) == Some(cylinder);
    let [low, high] = [number(9), number(10)];
    if !same || high < low || number(4) != 1 {
        return None;
    }
    let mut p = partition(low * cylinder, (high - low + 1) * cylinder, format!("{:08x}", number(16)));
    let length = usize::from(b[36]).min(NAME + 1);
    p.name = String::from_utf8_lossy(&b[37..37 + length]).into_owned();
    p.attributes = word(b, 5);
    Some(p)
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    let place = place(f, t.sector, t.sectors)?.ok_or_else(invalid)?;
    let b = read(f, place * t.sector, t.sector)?;
    t.own.label = place;
    t.own.shape = [16, 18, 17].map(|n| word(&b, n));
    t.own.body = read(f, 0, (place + 1) * t.sector)?;
    let cylinder = t.own.shape[1].checked_mul(t.own.shape[2]).filter(|n| (1..1 << 32).contains(n));
    let [low, high, first, last] = [32, 33, 34, 35].map(|n| word(&b, n));
    let ends = cylinder.map(|size| (size, first * size, (last + 1).saturating_mul(size).min(t.sectors)));
    let fits = |(size, first, end): &(usize, usize, usize)| {
        word(&b, 36) == *size && low <= place && place <= high && high < (*first).min(MOST) && first < end
    };
    let good = is_good(&b, DISK) && word(&b, 4) == t.sector;
    let Some((cylinder, first, end)) = ends.filter(fits).filter(|_| good) else {
        t.hidden = Some("the rigid disk block does not hold together; it can only be replaced by a new table, not changed");
        return Ok(());
    };
    [t.first, t.last] = [first, end - 1];
    t.own.body = read(f, 0, (high + 1) * t.sector)?;
    let mut next = word(&b, 7);
    while next != NONE {
        let (at, i) = (next, t.own.blocks.len());
        let is_new = low <= at && at <= high && at != place && !t.own.blocks.contains(&at) && i < SLOTS;
        let block = is_new.then(|| &t.own.body[at * t.sector..][..t.sector]).filter(|b| is_good(b, PART));
        let Some((b, p)) = block.and_then(|b| Some((b, decode(b, t.sector, cylinder)?))) else {
            t.hidden = Some("the list of partitions behind the rigid disk block does not hold together, or counts in other cylinders than the disk; the table can only be replaced by a new one, not changed");
            break;
        };
        next = word(b, 4);
        t.slots[i] = Some(p);
        t.own.blocks.push(at);
    }
    Ok(())
}

/// The sectors of the blocks of the partitions that BODY has, in the order of their list.
pub(super) fn chain(t: &Table, body: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut next = word(&body[t.own.label * t.sector..], 7);
    while next != NONE {
        found.push(next);
        next = word(&body[next * t.sector..], 4);
    }
    found
}

/// The order of these changed sectors: blocks that no list leads to yet, then those that are in
/// the list and stay, with the block of the disk, and then those that are gone.
pub(super) fn order(t: &Table, body: &[u8], sectors: Step) -> Vec<Step> {
    let new = chain(t, body);
    let mut steps = vec![Step::new(); 3];
    for piece in sectors {
        let at = piece.0 / t.sector;
        let i = match (new.contains(&at), t.own.blocks.contains(&at)) {
            (true, false) => 0,
            (false, true) => 2,
            _ => 1,
        };
        steps[i].push(piece);
    }
    steps
}

pub(super) fn write(t: &Table) -> Result<Vec<u8>> {
    let mut body = t.own.body.clone();
    let size = t.sector;
    let cylinder = t.own.cylinder();
    let [_, heads, track] = t.own.shape;
    let start = |body: &[u8], at: usize| decode(&body[at * size..][..size], size, cylinder).map(|p| p.start);
    // A partition keeps its block, with all that is not known here.
    let mut old = t.own.blocks.clone();
    let mut places = Vec::new();
    for (_, p) in t.parts() {
        let own = old.iter().position(|at| start(&body, *at) == Some(p.start));
        places.push(own.map(|i| old.remove(i)));
    }
    for at in old {
        body[at * size..][..size].fill(0);
    }
    let mut free: Vec<_> = (t.own.label + 1..body.len() / size)
        .filter(|at| body[at * size..][..size].iter().all(|b| *b == 0))
        .rev()
        .collect();
    let mut chain = Vec::new();
    for ((i, p), place) in t.parts().zip(places) {
        let at = match place {
            Some(at) => at,
            None => {
                let full = || Error::other("the table has no room for the block of another partition");
                let at = free.pop().ok_or_else(full)?;
                let b = &mut body[at * size..][..size];
                b[..4].copy_from_slice(PART);
                set32(b, 4, WORDS);
                // The names of new disks count from here, too.
                let name = if p.name.is_empty() { format!("dh{}", i - 1) } else { p.name.clone() };
                set_name(b, &name);
                let numbers = [19, size / 4, 0, heads, 1, track, 2, 0, 0, 0, 0, 30, 0, 0x7fff_ffff, NONE, 0, 0];
                for (n, value) in numbers.into_iter().enumerate() {
                    set32(b, NUMBERS + 4 * n, value);
                }
                at
            }
        };
        let b = &mut body[at * size..][..size];
        if decode(b, size, cylinder).is_some_and(|old| old.name != p.name && !p.name.is_empty()) {
            set_name(b, &p.name);
        }
        set32(b, 20, p.attributes);
        let kind = u32::from_str_radix(&p.kind, 16).map_err(|_| invalid())? as usize;
        for (n, value) in [(9, p.start / cylinder), (10, (p.start + p.size) / cylinder - 1), (16, kind)] {
            set32(b, NUMBERS + 4 * n, value);
        }
        chain.push(at);
    }
    for (n, at) in chain.iter().enumerate() {
        let b = &mut body[at * size..][..size];
        set32(b, 16, chain.get(n + 1).copied().unwrap_or(NONE));
        seal(b);
    }
    let used = |at: &usize| body[at * size..][..size].iter().any(|b| *b != 0);
    let highest = (t.own.label..body.len() / size).rfind(used).unwrap_or(t.own.label);
    let b = &mut body[t.own.label * size..][..size];
    set32(b, 28, chain.first().copied().unwrap_or(NONE));
    // Who made the table may count blocks here that are not known to this.
    set32(b, 152, highest.max(be32(b, 152)));
    seal(b);
    Ok(body)
}

fn set_name(b: &mut [u8], name: &str) {
    let length = name.len().min(NAME);
    b[36..36 + NAME + 2].fill(0);
    b[36] = length as u8;
    b[37..37 + length].copy_from_slice(&name.as_bytes()[..length]);
}

pub(super) fn validate(t: &Table) -> Result<()> {
    let cylinder = t.own.cylinder();
    for (i, p) in t.parts() {
        if p.start % cylinder != 0 || p.size % cylinder != 0 {
            return Err(Error::other(format!("partition {i} does not have whole cylinders")));
        }
        if p.name.len() > NAME || p.name.contains('\0') {
            return Err(Error::other(format!("partition {i} has a name that is too long")));
        }
    }
    write(t).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// The table that parted 3.6 made with two partitions, on a disk of 4 heads and 32 sectors.
    #[test]
    fn a_table_is_the_one_that_parted_makes() {
        let mut f = image("amiga", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Amiga, 512).unwrap();
        t.shape([4, 32]).unwrap();
        let named = |name: &str, p| Partition { name: name.into(), ..p };
        t.slots[0] = Some(named("one", partition(20480, 18432, "4c4e5800".into())));
        t.slots[1] = Some(named("two", partition(38912, 20480, "53575000".into())));
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 6 * 512).unwrap();
        assert_eq!((word(&m[3 * 512..], 2), word(&m[3 * 512..], 4)), (0xe000_e45e, 4));
        assert_eq!((word(&m[1024..], 2), word(&m[1024..], 7), word(&m[1024..], 38)), (0xadbb_69cd, 3, 4));
        // The block of a file system stays, and is not taken for a new partition.
        put(&mut f, 5, 0, b"FSHD");
        put(&mut f, 3, 200, b"x");
        assert!(Table::load_of(&mut f, 512, &[Scheme::Amiga]).unwrap().unwrap().changeable().is_err());
        put(&mut f, 3, 200, &[0]);
        let mut t = Table::load_of(&mut f, 512, &[Scheme::Amiga]).unwrap().unwrap();
        t.slots[0] = None;
        t.slots[2] = Some(partition(384, 1280, "4c4e5800".into()));
        t.slots[3] = Some(partition(1664, 128, "4c4e5800".into()));
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 5 * 512, 4).unwrap(), b"FSHD");
        let t = Table::load_of(&mut f, 512, &[Scheme::Amiga]).unwrap().unwrap();
        let parts: Vec<_> = t.parts().map(|(i, p)| (i, p.start, p.size, p.name.as_str())).collect();
        assert_eq!(parts, [(1, 38912, 20480, "two"), (2, 384, 1280, "dh2"), (3, 1664, 128, "dh3")]);
        // A new table of a PC leaves no mark of it.
        Table::new(409600, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        assert!(Table::load_of(&mut f, 512, &[Scheme::Amiga]).unwrap().unwrap().is_dos());
    }

    #[test]
    fn damage_is_survived() {
        shake("amiga-damage", Scheme::Amiga, |t| {
            t.slots[0] = Some(partition(16065, 16065, "4c4e5800".into()));
            t.slots[1] = Some(partition(48195, 32130, "444f5301".into()));
        });
    }
}
