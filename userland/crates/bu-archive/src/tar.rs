//! POSIX pax, ustar and pax interchange formats (offsets, type flags,
//! octal fields, checksum, and length-prefixed records). GNU tar manual,
//! Tar Internals, Large or Negative Values, and Storing Sparse Files
//! (base 256, long links, old GNU extension blocks, and sparse pax).
use super::*;
pub(super) mod acls;
pub(super) mod blocking;
pub(super) mod compare;
pub(super) mod dumpdir;
pub(super) mod edit;
mod idmap;
pub(super) mod incremental;
mod keywords;
pub(crate) mod metadata;
mod remove;
pub(crate) mod sparse;
pub(super) mod volume;
pub(crate) mod write;
pub(super) mod xattrs;
pub use write::header;

// Internal operation tags for the two long-only operations.
pub(super) const DELETE: u8 = 1;
pub(super) const TEST_LABEL: u8 = 2;

pub(crate) type Block = [u8; 512];
pub(crate) fn field(b: &[u8]) -> &[u8] {
    &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]
}
/// The number of eight octal digits, which are joined two, four, and eight at a time.
fn eight(digits: u64) -> Option<i64> {
    let n = digits ^ 0x3030_3030_3030_3030;
    if n & !0x0707_0707_0707_0707 != 0 {
        return None;
    }
    let n = (n | n >> 5) & 0x003f_003f_003f_003f;
    let n = (n | n >> 10) & 0x0000_0fff_0000_0fff;
    Some(((n | n >> 20) & 0xff_ffff) as i64)
}
/// The number in a field of eight or twelve bytes, which nearly always has zeros in front and
/// one zero byte or blank behind.
fn usual(b: &[u8]) -> Option<i64> {
    let (number, [0 | b' ']) = b.split_at_checked(b.len().checked_sub(1)?)? else {
        return None;
    };
    match *number {
        [a, b, c, d, e, f, g] => eight(u64::from_be_bytes([b'0', a, b, c, d, e, f, g])),
        [ref high @ .., a, b, c] => {
            let high = eight(u64::from_be_bytes(high.try_into().ok()?))?;
            let zero = b'0';
            Some(high << 9 | eight(u64::from_be_bytes([zero, zero, zero, zero, zero, a, b, c]))?)
        }
        _ => None,
    }
}
fn value(b: &[u8]) -> Result<i64> {
    if let Some(n) = usual(b) {
        return Ok(n);
    }
    // Some old programs have a zero byte in front.
    let b = match b {
        [0, rest @ ..] => rest,
        b => b,
    };
    // The first byte only says that the others are a number in base 256, and its sign.
    if let [first @ (128 | 255), rest @ ..] = b {
        let mut n = if *first == 255 { -1i128 } else { 0 };
        for &c in rest {
            n = n * 256 + c as i128
        }
        return n.try_into().map_err(|_| bad("base-256 overflow"));
    }
    let s = field(b).trim_ascii_start();
    let mut n = 0;
    for (i, &c) in s.iter().enumerate() {
        match c {
            // No number of up to 20 octal digits is too large.
            b'0'..=b'7' if i < 20 => n = n << 3 | i64::from(c - b'0'),
            // What follows the blank that ends a number is not part of it.
            _ if c.is_ascii_whitespace() => break,
            _ => {
                let end = s.iter().position(u8::is_ascii_whitespace);
                return number(digits(&s[..end.unwrap_or(s.len())], 8)?);
            }
        }
    }
    Ok(n)
}
/// What its magic says that a header is. Any other one has no names, and no long name.
fn format(h: &Block) -> &'static str {
    match &h[257..265] {
        b"ustar  \0" => "gnu",
        [b'u', b's', b't', b'a', b'r', 0, ..] => "ustar",
        _ => "v7",
    }
}
/// Put a value that can be read in the place of each number of a header that cannot, and
/// name those in the original's words. Without a size, the header is of no use.
fn mend(h: &mut Block, o: &Options, failure: &mut Option<io::Error>) -> bool {
    // A name that is known here stands for the number.
    let known = |h: &Block, at: usize, table: Table| {
        let name = field(&h[at..at + 32]);
        !o.numeric
            && format(h) != "v7"
            && !name.is_empty()
            && matches!(table.find_id(name), Ok(Some(_)))
    };
    let mut whole = true;
    for (range, kind) in [
        (100..108, "mode_t"),
        (136..148, "time_t"),
        (108..116, "uid_t"),
        (116..124, "gid_t"),
        (124..136, "off_t"),
    ] {
        let dest = &h[range.clone()];
        let fits = match kind {
            "time_t" => value(dest).is_ok(),
            "uid_t" | "gid_t" => unsigned(dest).and_then(number::<u32>).is_ok(),
            _ => unsigned(dest).is_ok(),
        };
        if fits {
            continue;
        }
        let told = match kind {
            "uid_t" => !known(h, 265, Table::Users),
            "gid_t" => !known(h, 297, Table::Groups),
            _ => true,
        };
        if told {
            let text = b" where numeric ";
            let shown = reporting::in_marks(&reporting::named(field(dest)));
            let end = [text, kind.as_bytes(), b" value expected\n"].concat();
            report(&[b"tar: Archive contains ", &shown, &end]);
            failure.get_or_insert_with(|| bad(FAILED));
        }
        let dest = &mut h[range];
        dest.fill(0);
        match kind {
            // One second before 1970, and the owner that stands for no owner.
            "time_t" => dest.fill(255),
            "uid_t" | "gid_t" => {
                dest[0] = 128;
                dest[4..].fill(255);
            }
            // The original gives every right to everyone. Only the owner gets any here.
            "mode_t" => dest[..7].copy_from_slice(b"0000600"),
            "off_t" => whole = false,
            _ => {}
        }
    }
    whole
}
pub(crate) fn unsigned(b: &[u8]) -> Result<u64> {
    value(b)?.try_into().map_err(|_| bad("negative tar field"))
}
pub(crate) fn block(r: &mut impl Read) -> Result<Block> {
    let mut h = [0; 512];
    r.read_exact(&mut h)?;
    Ok(h)
}
pub(crate) fn checksum(h: &Block) -> u64 {
    // Each of the four parts of a word adds 128 bytes, which 16 bits hold.
    const PARTS: u64 = 0x00ff_00ff_00ff_00ff;
    let words = h.chunks_exact(8).map(|word| u64::from_ne_bytes(word.try_into().unwrap()));
    let parts: u64 = words.map(|w| (w & PARTS) + (w >> 8 & PARTS)).sum();
    let all: u64 = (0..4).map(|part| parts >> (16 * part) & 0xffff).sum();
    all + 8 * 32 - h[148..156].iter().map(|&b| u64::from(b)).sum::<u64>()
}
// POSIX pax requires an unsigned sum. GNU tar's "Checksumming"
// compatibility rule also reads historical signed-char checksums.
pub(crate) fn valid(h: &Block) -> bool {
    let Ok(stored) = unsigned(&h[148..156]) else {
        return false;
    };
    let sum = checksum(h);
    stored == sum || {
        let high = h[..148]
            .iter()
            .chain(&h[156..])
            .filter(|&&b| b >= 128)
            .count() as u64;
        sum.checked_sub(256 * high) == Some(stored)
    }
}

pub(crate) fn old_map(h: &Block, r: &mut impl Read) -> Result<Vec<(u64, u64)>> {
    let mut map = vec![];
    let mut extension;
    let mut rows = &h[386..482];
    let mut more = h[482];
    let mut blocks = 0;
    loop {
        for pair in rows.chunks_exact(24) {
            if pair[12] != 0 {
                map.push((unsigned(&pair[..12])?, unsigned(&pair[12..])?))
            }
        }
        if more == 0 {
            return Ok(map);
        }
        blocks += 1;
        if blocks > MAX_SPANS / 21 {
            return Err(bad("too many sparse extensions"));
        }
        extension = block(r)?;
        rows = &extension[..504];
        more = extension[504];
    }
}

#[derive(Default, Clone)]
pub struct Pax {
    xattrs: Option<Vec<xattrs::Attribute>>,
    labels: acls::Labels,
    dumpdir: Option<Vec<u8>>,
    extended: bool,
    atime: Option<(i64, i64)>,
    ctime: Option<(i64, i64)>,
    label: Option<Vec<u8>>,
    volume_name: Option<Vec<u8>>,
    volume_size: Option<u64>,
    volume_offset: Option<u64>,
    pub(crate) path: Option<Vec<u8>>,
    pub(crate) link: Option<Vec<u8>>,
    uid: Option<u32>,
    gid: Option<u32>,
    user: Option<Vec<u8>>,
    group: Option<Vec<u8>>,
    size: Option<u64>,
    time: Option<(i64, i64)>,
    real: Option<u64>,
    count: Option<u64>,
    map: Vec<u64>,
    major: Option<u64>,
    /// What cannot be read, in the original's words. Each member that the
    /// header covers reports it, and is read without it.
    faults: Vec<Vec<u8>>,
    /// Whether a keyword says that this is a sparse file.
    sparse: bool,
    /// One of the faults is about the map of a sparse file.
    torn: bool,
}

/// Why the value of a keyword cannot be used.
enum Wrong {
    Form,
    /// The value is a number, but not in this range.
    Range(String),
    /// It stands where no such value is asked for.
    Excess,
}

fn whole<T: TryFrom<u64>>(v: &[u8], max: u64) -> std::result::Result<T, Wrong> {
    let digits_of = v.strip_prefix(b"-").unwrap_or(v);
    if digits_of.is_empty() || !digits_of.iter().all(u8::is_ascii_digit) {
        return Err(Wrong::Form);
    }
    digits(v, 10)
        .ok()
        .filter(|&n| n <= max)
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| Wrong::Range(format!("0..{max}")))
}

/// The numbers of GNU tar's own keywords, which have no message for a range.
fn plain(v: &[u8]) -> std::result::Result<u64, Wrong> {
    whole(v, u64::MAX).map_err(|_| Wrong::Form)
}

fn stamp(v: &[u8]) -> std::result::Result<(i64, i64), Wrong> {
    let mut parts = v.strip_prefix(b"-").unwrap_or(v).splitn(2, |&c| c == b'.');
    let sec = parts.next().unwrap_or_default();
    let fraction = parts.next().unwrap_or_default();
    if sec.is_empty() || !sec.iter().chain(fraction).all(u8::is_ascii_digit) {
        return Err(Wrong::Form);
    }
    timestamp(v).map_err(|_| Wrong::Range(format!("{}..{}", i64::MIN, i64::MAX)))
}

fn set<T>(
    slot: &mut Option<T>,
    value: std::result::Result<T, Wrong>,
) -> std::result::Result<(), Wrong> {
    *slot = Some(value?);
    Ok(())
}

/// Split the first record off an extended header, or say in the original's
/// words what is wrong with it. None is the end of the records.
fn record<'a>(b: &mut &'a [u8]) -> std::result::Result<Option<(&'a [u8], &'a [u8])>, Vec<u8>> {
    let malformed = |what: &str| format!("Malformed extended header: {what}").into_bytes();
    let blank = |c: &&u8| matches!(c, b' ' | b'\t');
    if matches!(b.first(), None | Some(0)) {
        return Ok(None);
    }
    let start = b.iter().take_while(blank).count();
    let count = b[start..].iter().take_while(|c| c.is_ascii_digit()).count();
    let (length, rest) = b[start..].split_at(count);
    if length.is_empty() {
        return Err(malformed("missing length"));
    }
    let Some(len) = digits(length, 10)
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= b.len())
    else {
        return Err([b"Extended header length ", length, b" is out of range"].concat());
    };
    let gap = rest.iter().take_while(blank).count();
    if gap == 0 {
        return Err(malformed("missing blank after length"));
    }
    let row = b.get(start + count + gap..len).unwrap_or_default();
    // A keyword ends at a NUL too, and then it has no value.
    let eq = row.iter().position(|&c| matches!(c, b'=' | 0));
    let Some(eq) = eq.filter(|&at| row[at] == b'=') else {
        return Err(malformed("missing equal sign"));
    };
    let Some(value) = row[eq + 1..].strip_suffix(b"\n") else {
        return Err(malformed("missing newline"));
    };
    *b = &b[len..];
    Ok(Some((&row[..eq], value)))
}

/// Whether a keyword for sparse files comes in records of which the first is malformed. After
/// such a record, the next one starts on a new line. The text of a value does not count.
fn names_sparse(mut b: &[u8]) -> bool {
    while !b.is_empty() {
        let key = match record(&mut b) {
            Ok(None) => return false,
            Ok(Some((key, _))) => key,
            Err(_) => {
                let end = b.iter().position(|&c| c == b'\n');
                let (row, rest) = b.split_at(end.map_or(b.len(), |n| n + 1));
                b = rest;
                let length = |c: &&u8| matches!(c, b' ' | b'\t' | b'0'..=b'9');
                &row[row.iter().take_while(length).count()..]
            }
        };
        if key.starts_with(SPARSE) {
            return true;
        }
    }
    false
}
const SPARSE: &[u8] = b"GNU.sparse.";

fn timestamp(s: &[u8]) -> Result<(i64, i64)> {
    let neg = s.starts_with(b"-");
    let mut parts = s.strip_prefix(b"-").unwrap_or(s).splitn(2, |&c| c == b'.');
    let sec = i128::from(digits(parts.next().unwrap_or_default(), 10)?);
    let frac = parts.next().unwrap_or_default();
    if !frac.iter().all(u8::is_ascii_digit) {
        return Err(bad("invalid pax timestamp"));
    }
    let mut nano = 0i64;
    for i in 0..9 {
        nano = nano * 10 + i64::from(frac.get(i).copied().unwrap_or(b'0') - b'0')
    }
    let sec = if neg && nano != 0 {
        nano = 1_000_000_000 - nano;
        -sec - 1
    } else if neg {
        -sec
    } else {
        sec
    };
    Ok((sec.try_into().map_err(|_| bad("pax time overflow"))?, nano))
}
/// Say what is wrong with an extended header. The archive is read on without it.
fn told_fault(fault: &[u8]) -> io::Error {
    report(&[b"tar: ", &reporting::named(fault), b"\n"]);
    bad(FAILED)
}
impl Pax {
    pub(crate) fn parse(
        &mut self,
        mut b: &[u8],
        rules: Option<&keywords::Keywords>,
        member: Option<&Options>,
    ) -> Result<()> {
        self.extended = true;
        loop {
            let (key, v) = match record(&mut b) {
                Ok(Some(row)) => row,
                Ok(None) => return Ok(()),
                Err(fault) => {
                    // The rest of the header is lost. A header for all
                    // members says so once, and one for a member with it.
                    if member.is_none() {
                        self.torn |= names_sparse(b);
                        return Err(told_fault(&fault));
                    }
                    self.torn |= b.windows(SPARSE.len()).any(|text| text == SPARSE);
                    self.faults.push(fault);
                    return Ok(());
                }
            };
            if rules.is_some_and(|r| r.deleted(key)) {
                continue;
            }
            let read = match key {
                b"GNU.dumpdir" => set(&mut self.dumpdir, Ok(v.to_vec())),
                b"GNU.volume.label" => set(&mut self.label, Ok(v.to_vec())),
                b"GNU.volume.filename" => set(&mut self.volume_name, Ok(v.to_vec())),
                b"GNU.volume.size" => set(&mut self.volume_size, plain(v)),
                b"GNU.volume.offset" => set(&mut self.volume_offset, plain(v)),
                b"path" | b"GNU.sparse.name" => {
                    self.path = (!v.is_empty()).then(|| v.to_vec());
                    Ok(())
                }
                b"linkpath" => {
                    self.link = (!v.is_empty()).then(|| v.to_vec());
                    Ok(())
                }
                b"uname" => set(&mut self.user, Ok(v.to_vec())),
                b"gname" => set(&mut self.group, Ok(v.to_vec())),
                b"uid" => set(&mut self.uid, whole(v, u32::MAX.into())),
                b"gid" => set(&mut self.gid, whole(v, u32::MAX.into())),
                b"mtime" => set(&mut self.time, stamp(v)),
                b"atime" => set(&mut self.atime, stamp(v)),
                b"ctime" => set(&mut self.ctime, stamp(v)),
                b"size" => set(&mut self.size, whole(v, i64::MAX as u64)),
                b"GNU.sparse.size" | b"GNU.sparse.realsize" => set(&mut self.real, plain(v)),
                b"GNU.sparse.numblocks" => set(&mut self.count, plain(v)),
                b"GNU.sparse.major" => set(&mut self.major, plain(v)),
                // Their number comes first, and says how many of them there are.
                b"GNU.sparse.map" | b"GNU.sparse.offset" | b"GNU.sparse.numbytes"
                    if self.count.is_none() =>
                {
                    Err(Wrong::Excess)
                }
                b"GNU.sparse.map" | b"GNU.sparse.offset" | b"GNU.sparse.numbytes" => {
                    self.extents(v)
                }
                b"GNU.sparse.minor" | b"comment" | b"charset" => Ok(()),
                key => {
                    if let Some(o) = member {
                        self.labels.store(&o.labels, key, v);
                        let known = key.starts_with(xattrs::PREFIX)
                            || matches!(
                                key,
                                b"SCHILY.acl.access"
                                    | b"SCHILY.acl.default"
                                    | b"RHT.security.selinux"
                            );
                        if !known && o.warn("unknown-keyword", true) {
                            report(&[
                                b"tar: Ignoring unknown extended header keyword '",
                                &reporting::named(key),
                                b"'\n",
                            ]);
                        }
                    }
                    let policy = member.map(|o| &o.xattrs).filter(|p| p.enabled);
                    if let (Some(policy), Some(name)) = (policy, key.strip_prefix(xattrs::PREFIX)) {
                        // Even a fully filtered set replaces old attributes on overwrite.
                        let records = self.xattrs.get_or_insert_with(Vec::new);
                        if let Some(attr) = policy.decode(name, v)? {
                            records.push(attr);
                        }
                    }
                    Ok(())
                }
            };
            let sparse = key.starts_with(SPARSE);
            self.sparse |= sparse;
            self.torn |= read.is_err() && sparse;
            match read {
                Ok(()) => {}
                Err(Wrong::Form) => self
                    .faults
                    .push([b"Malformed extended header: invalid ", key, b"=", v].concat()),
                Err(Wrong::Excess) => self
                    .faults
                    .push([b"Malformed extended header: excess ", key, b"=", v].concat()),
                Err(Wrong::Range(range)) => self.faults.push(
                    [
                        b"Extended header ",
                        key,
                        b"=",
                        v,
                        b" is out of range ",
                        range.as_bytes(),
                    ]
                    .concat(),
                ),
            }
        }
    }
    fn extents(&mut self, v: &[u8]) -> std::result::Result<(), Wrong> {
        for field in v.split(|&c| c == b',') {
            if self.map.len() >= MAX_SPANS * 2 {
                return Err(Wrong::Form);
            }
            self.map.push(plain(field)?)
        }
        Ok(())
    }
    pub(crate) fn apply(self, e: &mut Entry, r: &mut impl Read) -> Result<()> {
        if let Some(name) = self.path {
            e.name = name
        }
        if let Some(link) = self.link {
            e.link = link
        }
        if let Some(user) = self.user {
            e.accounts[0] = Some(std::mem::replace(&mut e.user, user));
        }
        if let Some(group) = self.group {
            e.accounts[1] = Some(std::mem::replace(&mut e.group, group));
        }
        // The number of a pax record counts for more than any name.
        if let Some(uid) = self.uid {
            e.uid = uid;
            e.accounts[0] = Some(Vec::new());
        }
        if let Some(gid) = self.gid {
            e.gid = gid;
            e.accounts[1] = Some(Vec::new());
        }
        e.precise_time = self.time.is_some();
        e.mtime = self.time.unwrap_or(e.mtime);
        e.stored = self.size.unwrap_or(e.stored);
        e.size = e.stored;
        // A map without the size of the whole file is as bad as none.
        if self.torn || self.sparse && self.real.is_none() {
            return Err(bad("invalid sparse map"));
        }
        if let Some(real) = self.real {
            e.size = real;
            e.spans = Some(match self.major.unwrap_or(0) {
                0 => {
                    if self.map.len() % 2 != 0
                        || self.count.is_some_and(|n| n != self.map.len() as u64 / 2)
                    {
                        return Err(bad("invalid pax sparse count"));
                    }
                    self.map.chunks_exact(2).map(|v| (v[0], v[1])).collect()
                }
                1 => pax_map(r, &mut e.stored)?,
                _ => return Err(bad("unknown pax sparse version")),
            })
        }
        Ok(())
    }
}

fn pax_map(r: &mut impl Read, size: &mut u64) -> Result<Vec<(u64, u64)>> {
    let mut line = [0; 20];
    let mut used = 0;
    let mut read = || -> Result<u64> {
        for i in 0..=line.len() {
            if used >= *size {
                return Err(bad("truncated sparse map"));
            }
            let mut c = [0];
            r.read_exact(&mut c)?;
            used += 1;
            if c[0] == b'\n' {
                return digits(&line[..i], 10);
            }
            if i == line.len() {
                break;
            }
            line[i] = c[0]
        }
        Err(bad("sparse number too long"))
    };
    let n = read()?;
    if n > MAX_SPANS as u64 {
        return Err(bad("too many sparse extents"));
    }
    let mut spans = Vec::new();
    for _ in 0..n {
        spans.push((read()?, read()?))
    }
    let extra = pad(used, 512);
    *size = size
        .checked_sub(used + extra)
        .ok_or_else(|| bad("invalid sparse size"))?;
    skip(r, extra)?;
    Ok(spans)
}
/// Before POSIX, a slash at the end of its name was all that made a member a directory.
fn plain_kind(name: &[u8]) -> u32 {
    if name.ends_with(b"/") {
        DIR
    } else {
        FILE
    }
}
/// The member that a header describes, before other headers add to it.
pub(crate) fn entry(h: &Block) -> Result<Entry> {
    let mut name = field(&h[..100]).to_vec();
    if &h[257..263] == b"ustar\0" && h[345] != 0 {
        name = [field(&h[345..500]), b"/", &name].concat()
    }
    let flag = h[156];
    let kind = match flag {
        0 | b'0' => plain_kind(&name),
        b'2' => SYM,
        b'3' => CHAR,
        b'4' => BLOCK,
        b'5' | b'D' => DIR,
        b'6' => FIFO,
        _ => FILE,
    };
    let size = unsigned(&h[124..136])?;
    let tar_format = format(h);
    let account = |at: usize| match tar_format {
        "v7" => Vec::new(),
        _ => field(&h[at..at + 32]).to_vec(),
    };
    Ok(Entry {
        tar_format,
        name,
        mode: kind | (unsigned(&h[100..108])? as u32 & 0o7777),
        uid: number(unsigned(&h[108..116])?)?,
        gid: number(unsigned(&h[116..124])?)?,
        user: account(265),
        group: account(297),
        mtime: (value(&h[136..148])?, 0),
        hard: flag == b'1',
        link: field(&h[157..257]).to_vec(),
        rdev: if matches!(kind, CHAR | BLOCK) {
            cpio::dev(unsigned(&h[329..337])?, unsigned(&h[337..345])?)
        } else {
            0
        },
        size,
        stored: size,
        ..Entry::default()
    })
}
pub fn next(
    r: &mut Input<impl Read>,
    global: &mut Pax,
    failure: &mut Option<io::Error>,
    o: &Options,
) -> Result<Option<Entry>> {
    scan(r, global, failure, o, |_| {})
}

// Report archive-wide headers separately so deletion can retain
// a volume label or a default needed by a later member.
fn scan(
    r: &mut Input<impl Read>,
    global: &mut Pax,
    failure: &mut Option<io::Error>,
    o: &Options,
    mut preserve: impl FnMut(std::ops::Range<u64>),
) -> Result<Option<Entry>> {
    // POSIX pax extended header precedence. A later global record
    // changes defaults. Apply this member's local keys last.
    let rules = &o.metadata.pax;
    let ended = || {
        if matches!(o.op, b'r' | b'u' | b'A') {
            o.progress.found_end(o.blocking.size as u64);
        }
    };
    if r.pos == 0 && !rules.global.is_empty() {
        global.parse(&rules.global, None, None)?;
    }
    let mut extensions = Vec::new();
    let mut long_header = None;
    let mut budget = EXT_LIMIT;
    loop {
        let start = r.pos;
        o.volume.header.set(true);
        let mut h = match block(r) {
            Err(e)
                if e.kind() == io::ErrorKind::UnexpectedEof
                    && r.pos == start
                    && budget == EXT_LIMIT =>
            {
                ended();
                o.marker(start / 512, "End of File")?;
                // GNU tar 1.35, eof capture. EOF at a member boundary
                // differs from a short header, payload, or extension.
                if start == 0 {
                    return Err(e);
                }
                return Ok(None);
            }
            result => result?,
        };
        if start == 0 && !matches!(h[156], b'V' | b'g') {
            o.volume.check(None)?;
        }
        if h == [0; 512] {
            if !extensions.is_empty() {
                return Err(bad("incomplete tar end marker"));
            }
            let position = r.pos;
            o.marker(position / 512 - 1, "Block of NULs")?;
            if o.blocking.ignore_zeros {
                continue;
            }
            ended();
            match block(r) {
                Ok(next) if next == [0; 512] => {}
                Ok(_) => o.lone_zero(position / 512),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && r.pos == position => {
                    o.lone_zero(position / 512)
                }
                Err(e) => return Err(e),
            }
            return Ok(None);
        }
        if !valid(&h) || !mend(&mut h, o, failure) {
            o.block_number(r.pos / 512)?;
            // An archive that is about to change must be one.
            if r.pos == 512 && !matches!(o.op, b't' | b'x' | b'd') {
                return Err(bad(
                    "This does not look like a tar archive\ntar: Skipping to next header",
                ));
            }
            if r.pos == 512 {
                bu_sys::eprintln!("tar: This does not look like a tar archive");
            }
            bu_sys::eprintln!("tar: Skipping to next header");
            failure.get_or_insert_with(|| bad(FAILED));
            // The size and per-member extensions belong to a lost header.
            // Scan aligned blocks without trusting that size or seeking.
            extensions.clear();
            long_header = None;
            budget = EXT_LIMIT;
            loop {
                let start = r.pos;
                h = match block(r) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && r.pos == start => {
                        o.marker(start / 512, "End of File")?;
                        return Ok(None);
                    }
                    result => result?,
                };
                if h == [0; 512] {
                    o.marker(start / 512, "Block of NULs")?;
                    if o.blocking.ignore_zeros {
                        continue;
                    }
                    h = block(r)?;
                    if h == [0; 512] {
                        return Ok(None);
                    }
                }
                if valid(&h) && mend(&mut h, o, failure) {
                    break;
                }
            }
        }
        o.volume.header.set(false);
        let size = unsigned(&h[124..136])?;
        // Solaris writes X for the pax type x.
        let flag = if h[156] == b'X' { b'x' } else { h[156] };
        if matches!(flag, b'L' | b'K' | b'g' | b'x' | b'V') {
            let start = r.pos - 512;
            let payload = bytes(r, size, budget)?;
            budget = budget
                .checked_sub(payload.len() + 512)
                .ok_or_else(|| bad("excess tar metadata"))?;
            skip(r, pad(size, 512))?;
            if matches!(flag, b'g' | b'V') {
                preserve(start..r.pos);
            } else if matches!(flag, b'L' | b'K') {
                // GNU tar 1.35 counts from the first long-name or long-link
                // header. A pax extension does not move the displayed block.
                long_header.get_or_insert(start / 512);
            }
            match flag {
                b'g' => {
                    // This header takes the place of the last one, all of it.
                    *global = Pax::default();
                    if !rules.global.is_empty() {
                        global.parse(&rules.global, None, None)?;
                    }
                    // Only per-member headers supply xattrs (x-global) and labels.
                    if let Err(error) = global.parse(&payload, Some(rules), None) {
                        if !told(&error) {
                            return Err(error);
                        }
                        failure.get_or_insert(error);
                    }
                    // The original reads the records of such a header from the last one.
                    global.faults.reverse();
                    if global.dumpdir.is_some() {
                        return Err(bad("global dumpdir is unsafe"));
                    }
                }
                b'V' => global.label = Some(field(&h[..100]).to_vec()),
                _ => extensions.push((flag, payload)),
            }
            if start == 0 && matches!(flag, b'g' | b'V') {
                volume::first(o, &h, global.label.as_deref())?;
            }
            continue;
        }
        let plain = !global.extended && global.label.is_none();
        let mut local = if plain { Pax::default() } else { global.clone() };
        for (kind, payload) in extensions {
            match kind {
                b'L' => local.path = Some(field(&payload).to_vec()),
                b'K' => local.link = Some(field(&payload).to_vec()),
                _ => local.parse(&payload, Some(rules), Some(o))?,
            }
        }
        if !rules.local.is_empty() {
            local.parse(&rules.local, None, None)?;
        }
        let mut e = Entry {
            has_xattrs: local.xattrs.is_some(),
            xattrs: local.xattrs.take().unwrap_or_default(),
            labels: std::mem::take(&mut local.labels),
            atime: local.atime,
            ctime: local.ctime,
            header_block: long_header.unwrap_or(r.pos / 512 - 1),
            ..entry(&h)?
        };
        if local.extended {
            e.tar_format = "posix";
        }
        if !matches!(flag, 0 | b'0'..=b'6' | b'D' | b'S') {
            e.letter = Some(flag);
        }
        if flag == b'M' {
            e.offset = unsigned(&h[369..381])?;
            if e.offset.checked_add(size).is_none() {
                return Err(bad("invalid continuation"));
            }
        }
        e.dumpdir = local.dumpdir.take();
        for fault in std::mem::take(&mut local.faults) {
            failure.get_or_insert(told_fault(&fault));
        }
        // The header has only the first bytes of a long name, which can end in a slash.
        if let (0 | b'0', Some(name)) = (flag, &local.path) {
            e.mode = plain_kind(name) | (e.mode & !TYPE);
        }
        let start = r.pos;
        let stored = local.size.unwrap_or(e.stored);
        let result = local.apply(&mut e, r).and_then(|()| e.sparse_map());
        if let Err(error) = result {
            // Without its map, a sparse file cannot be put together. Leave it
            // out, and read the members after it.
            let end = start
                .checked_add(stored)
                .and_then(|n| n.checked_add(pad(stored, 512)))
                .filter(|&end| error.kind() == io::ErrorKind::InvalidData && r.pos <= end);
            let Some(end) = end else {
                return Err(error);
            };
            failure.get_or_insert(edit::operand_error(
                &e.name,
                "malformed sparse archive member",
            )?);
            skip(r, end - r.pos)?;
            extensions = Vec::new();
            long_header = None;
            budget = EXT_LIMIT;
            continue;
        }
        // Only a file has data, whatever size the header of another member gives.
        if flag != b'D' && (e.hard || e.kind() != FILE) {
            e.stored = 0;
            if e.hard {
                e.size = 0;
            }
        }
        if flag == b'D' {
            o.volume.member(r.pos, &e)?;
            if e.dumpdir.is_some() || e.spans.is_some() {
                return Err(bad("conflicting dumpdir metadata"));
            }
            // A GNU inventory is a member body. Only restore and detailed
            // incremental listings need its records.
            if o.incremental && (o.op == b'x' || o.op == b't' && o.display.detailed) {
                e.dumpdir = Some(dumpdir::read(r, e.stored)?);
            } else {
                skip(r, e.stored)?;
            }
            skip(r, pad(e.stored, 512))?;
            e.stored = 0;
        }
        if let Some(data) = &e.dumpdir {
            if e.kind() != DIR || e.spans.is_some() || e.stored != 0 {
                return Err(bad("invalid dumpdir member"));
            }
            dumpdir::validate(data)?;
        }
        if flag == b'S' {
            e.size = unsigned(&h[483..495])?;
            e.spans = Some(old_map(&h, r)?)
        }
        o.volume.member(r.pos, &e)?;
        return Ok(Some(e));
    }
}

// GNU tar manual, Tape Files and Tar Internals. Inspect the volume
// header only, even if the first member has an enormous body.
pub(super) fn test_label(o: &Options, r: &mut impl Read) -> Result<ExitCode> {
    let h = block(r)?;
    let label = if h == [0; 512] {
        None
    } else if !valid(&h) {
        return Err(bad("This does not look like a tar archive"));
    } else {
        match h[156] {
            b'V' => Some(field(&h[..100]).to_vec()),
            b'g' => {
                let mut global = Pax::default();
                global.parse(&bytes(r, unsigned(&h[124..136])?, EXT_LIMIT)?, None, None)?;
                global.label
            }
            _ => None,
        }
    };
    o.volume.check(label.as_deref())?;
    if let Some(name) = &label {
        if o.verbose || o.files.is_empty() {
            let mut out = Stdout::text(true);
            out.write_all(name)?;
            out.write_all(b"\n")?;
        }
    }
    let asked = |p: &selection::Operand| match &label {
        Some(label) => p.wild() == Some(true) && p.selects(label) || p.name() == label,
        None => false,
    };
    if o.files.is_empty() || o.files.iter().any(asked) {
        return Ok(ExitCode::SUCCESS);
    }
    if o.verbose {
        bu_sys::eprintln!("tar: Archive label mismatch");
    }
    if o.files
        .iter()
        .any(selection::Operand::looks_wild)
    {
        bu_sys::eprintln!("tar: Pattern matching characters used in file names");
        bu_sys::eprintln!("tar: Use --wildcards to enable pattern matching, or --no-wildcards to suppress this warning");
    }
    Ok(ExitCode::FAILURE)
}

use selection::Requests as Selection;

/// The quick way to read a number gives what the general one gives, or leaves it to that one.
#[test]
fn usual_numbers_are_read_alike() {
    let plain = |b: &[u8]| {
        let digits = &b[..b.len() - 1];
        let all = digits.iter().all(|c| (b'0'..=b'7').contains(c));
        let ends = matches!(b[b.len() - 1], 0 | b' ');
        let n = digits.iter().fold(0, |n, &c| n << 3 | i64::from(c & 7));
        (all && ends).then_some(n)
    };
    let mut seed = 1u64;
    for len in [8, 12] {
        for round in 0..2000 {
            let mut field: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    b'0' + (seed >> 61) as u8
                })
                .collect();
            field[len - 1] = [0, b' ', b'0'][round % 3];
            if round % 5 == 0 {
                field[round % len] = (seed >> 40) as u8;
            }
            assert_eq!(usual(&field), plain(&field), "{field:?}");
        }
    }
    assert_eq!(usual(b""), None);
    assert_eq!(usual(b"644 "), None);
}

/// Only two first bytes stand for a number in base 256. Another high one is damage.
#[test]
fn numbers_in_base_256() {
    let read = |b: &[u8]| value(b).ok();
    assert_eq!(read(b"\x80\0\0\0\0\0\x01\x02"), Some(258));
    assert_eq!(read(&[255; 8]), Some(-1));
    assert_eq!(read(b"\0000644\0"), Some(0o644));
    assert_eq!(read(&[0; 8]), Some(0));
    for bad in [&b"\x8b000777\0"[..], b"\xc0\0\0\0\0\0\0\x05", b"\0\x0f7001\0\0"] {
        assert_eq!(read(bad), None, "{bad:?}");
    }
}

/// A name that nobody here has does not stand for an owner's number, and a header with another magic
/// has no names.
#[test]
fn owners_without_a_number() {
    let whole = |magic: &[u8; 8], name: &[u8], number: &[u8; 8]| {
        let mut h = [0; 512];
        for at in [100, 116, 124, 136] {
            h[at..at + 8].copy_from_slice(b"0000000\0");
        }
        h[108..116].copy_from_slice(number);
        h[257..265].copy_from_slice(magic);
        h[265..265 + name.len()].copy_from_slice(name);
        let mut failure = None;
        assert!(mend(&mut h, &Options::default(), &mut failure));
        failure.is_none()
    };
    assert!(whole(b"ustar\x0000", b"nobody-has-it", b"0000007\0"));
    for (magic, name, good) in [
        (b"ustar\x0000", &b"root"[..], true),
        (b"ustar  \0", b"root", true),
        (b"ustar\x0000", b"nobody-has-it", false),
        (b"ustar\x0000", b"", false),
        (b"ustar \0\0", b"root", false),
        (b"ustaroot", b"root", false),
    ] {
        assert_eq!(whole(magic, name, b"0000a00\0"), good, "{magic:?}");
    }
}

/// Damaged records are named, and not passed over.
#[test]
fn damaged_records_are_faults() {
    for (record, fault) in [
        (&b"23 GNU.sparse.offset=5\n"[..], "excess GNU.sparse.offset=5"),
        (b"22 GNU.sparse.map=0,5\n", "excess GNU.sparse.map=0,5"),
        (b"11 pa\0th=f\n", "missing equal sign"),
    ] {
        let mut pax = Pax::default();
        pax.parse(record, None, Some(&Options::default())).unwrap();
        let text = String::from_utf8_lossy(&pax.faults.concat()).into_owned();
        assert!(text.contains(fault), "{text}");
    }
}
