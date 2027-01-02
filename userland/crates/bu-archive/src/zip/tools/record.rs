//! ZIP records, PKWARE APPNOTE §§4.3.7–16 and 4.5.3.
use super::options::{Ends, Method};
use super::report::{Dots, Progress};
use super::update::NOT_FOUND;
use super::volumes::{Source, Volumes, MARKER};
use super::*;
use crate::zip::{
    crypt::{Sealed, ENCRYPTED, HEADER},
    directory::DESCRIPTOR,
};
use std::io::SeekFrom;

const LIMIT: u64 = u32::MAX as u64;

/// The output archive could not be created. Displays as the cause alone.
#[derive(Debug)]
pub(super) struct Create(pub io::Error);
impl std::fmt::Display for Create {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Create {}

/// A file that opened could not be read, though nothing is wrong with the archive.
#[derive(Debug)]
struct Unread {
    cause: io::Error,
    /// The archive has no byte of the entry yet.
    early: bool,
}
impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.cause.fmt(f)
    }
}
impl std::error::Error for Unread {}
/// Marks the errors of an input file.
struct Reading<'a>(&'a File);
impl Read for Reading<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.0.read(buf).map_err(|cause| {
            let early = false;
            io::Error::new(cause.kind(), Unread { cause, early })
        })
    }
}

pub(super) enum Input {
    Original,
    File(PathBuf),
    Stdin,
    Bytes(Vec<u8>),
    /// A folder has taken the place of the file, or the reverse. The old entry stays.
    Other,
}

/// What happens to an entry, as its line says. `Keep` says nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Verb {
    Keep,
    Add,
    Update,
    Freshen,
    Delete,
    Copy,
}

pub(super) struct Item {
    pub entry: Member,
    pub verb: Verb,
    /// The file system object behind a new entry, for messages and -m.
    pub path: Option<PathBuf>,
    /// That object as it was when it was read.
    pub read: Option<fs::Metadata>,
    /// What had the name itself just before that: the object, or a link to it.
    pub named: Option<fs::Metadata>,
    /// An operand names this entry, so -c asks for its comment.
    pub picked: bool,
    /// One does, but its file is gone, or older than -t asks for.
    pub lost: bool,
    /// The entry that this one replaces, kept if the file can't be read.
    pub old: Option<Box<Item>>,
    pub ends: Option<Ends>,
    pub method: Method,
    /// The extra field of a new local header.
    pub local: Vec<u8>,
    /// Bytes in the file when it was found.
    pub length: u64,
    input: Input,
    level: u8,
}

#[derive(Default)]
pub(super) struct Archive {
    pub items: Vec<Item>,
    pub comment: Vec<u8>,
    pub source: Option<Source>,
    /// Bytes in front of the first entry, such as a self-extractor.
    pub stub: u64,
    pub progress: Option<Progress>,
    /// Encrypt new files with this.
    pub password: Option<Vec<u8>>,
    pub form: Form,
}

/// The form of new entries that the command line asks for.
#[derive(Clone, Copy, Default)]
pub(super) struct Form {
    /// Put the sizes and the CRC behind the data, as a stream has them.
    pub descriptors: bool,
    /// Whether to use ZIP64 fields; `None` uses them where a size needs them.
    pub zip64: Option<bool>,
}

pub(super) enum Output<'a> {
    File(&'a mut File),
    Stream(&'a mut dyn Write),
    /// Entries go through a scratch file, so their headers are final and
    /// can be kept whole when a volume fills up.
    Volumes(&'a mut Volumes, &'a mut File),
}

/// What a saved archive takes the place of.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Onto {
    /// Nothing. A file of that name stays, and the save fails.
    Nothing,
    /// Another file, if there is one.
    Another,
    /// The file that the archive was read from, whose permissions it keeps.
    Itself,
}

impl Output<'_> {
    fn writer(&mut self) -> &mut dyn Write {
        match self {
            Self::File(f) => *f,
            Self::Stream(w) => *w,
            Self::Volumes(v, _) => *v,
        }
    }
}

fn short(v: usize) -> Result<[u8; 2]> {
    Ok(u16::try_from(v)
        .map_err(|_| bad("ZIP field too long"))?
        .to_le_bytes())
}
fn long(v: u64) -> [u8; 4] {
    (v.min(LIMIT) as u32).to_le_bytes()
}

// Offsets and sizes in an existing ZIP64 field describe the old layout.
// Preserve all other fields, including timestamps and unknown extensions.
fn without_zip64(mut fields: &[u8]) -> Result<Vec<u8>> {
    let mut kept = Vec::new();
    while !fields.is_empty() {
        let [id, high, lo, hi, ..] = *fields else {
            return Err(bad("short ZIP extra field"));
        };
        let len = 4 + usize::from(u16::from_le_bytes([lo, hi]));
        let (field, rest) = fields
            .split_at_checked(len)
            .ok_or_else(|| bad("short ZIP extra field"))?;
        if [id, high] != [1, 0] {
            kept.extend(field);
        }
        fields = rest;
    }
    Ok(kept)
}
/// The extra fields of an old local header that a copy keeps.
fn kept_fields(e: &Member, source: &mut Source) -> Result<Vec<u8>> {
    source.seek(SeekFrom::Start(e.local_extra.0))?;
    let mut fields = vec![0; e.local_extra.1 as usize];
    source.read_exact(&mut fields)?;
    without_zip64(&fields)
}

/// The local header, or with `place`, a volume and an offset in it, the central one.
fn header(e: &Member, wide: bool, place: Option<(u16, u64)>, extra: &[u8]) -> Result<Vec<u8>> {
    let offset = place.map(|p| p.1);
    let mut h = Vec::new();
    let mut ext = Vec::new();
    let large_offset = offset.is_some_and(|n| n >= LIMIT);
    let needed = if wide || large_offset {
        e.needed.max(45)
    } else {
        e.needed
    };
    if wide || large_offset {
        ext.extend([1, 0, 0, 0]);
        if wide {
            ext.extend(e.size.to_le_bytes());
            ext.extend(e.compressed.to_le_bytes());
        }
        if let Some(n) = offset.filter(|_| large_offset) {
            ext.extend(n.to_le_bytes());
        }
        ext[2] = (ext.len() - 4) as u8;
    }
    ext.extend(extra);
    if offset.is_some() {
        h.extend(b"PK\x01\x02");
        h.extend(e.creator.to_le_bytes());
    } else {
        h.extend(b"PK\x03\x04");
    }
    h.extend(needed.to_le_bytes());
    h.extend(e.flags.to_le_bytes());
    h.extend(e.method.to_le_bytes());
    h.extend(e.dos.to_le_bytes());
    h.extend(e.crc.to_le_bytes());
    h.extend(long(if wide { LIMIT } else { e.compressed }));
    h.extend(long(if wide { LIMIT } else { e.size }));
    h.extend(short(e.name.len())?);
    h.extend(short(ext.len())?);
    if let Some((volume, n)) = place {
        h.extend(short(e.comment.len())?);
        h.extend(volume.to_le_bytes());
        h.extend(e.attr.to_le_bytes());
        h.extend(e.external.to_le_bytes());
        h.extend(long(n));
    }
    h.extend(&e.name);
    h.extend(ext);
    if offset.is_some() {
        h.extend(&e.comment);
    }
    Ok(h)
}

/// Whether the end of an archive in one file needs ZIP64 records.
fn long_end(count: u64, start: u64, size: u64, wide: bool) -> bool {
    wide || count >= u16::MAX as u64 || start >= LIMIT || size >= LIMIT
}
/// What a copy of an entry takes in a new archive.
pub(super) struct Cost {
    /// The local header, the data, and what stands behind them.
    data: u64,
    /// The central header, with an offset of 32 bits.
    central: u64,
    wide: bool,
}
impl Cost {
    pub fn total(&self) -> u64 {
        self.data + self.central
    }
}
/// Entries that go to one new archive, in the order of the old one.
#[derive(Clone, Default)]
pub(super) struct Part {
    pub indices: Vec<usize>,
    data: u64,
    central: u64,
    wide: bool,
}
impl Part {
    /// The bytes so far, without the records at the end.
    pub fn size(&self) -> u64 {
        self.data + self.central
    }
    /// Add an entry if the archive then has at most `limit` bytes.
    pub fn take(&mut self, index: usize, costs: &[Cost], comment: usize, limit: u64) -> bool {
        let new = &costs[index];
        let (data, central) = (self.data + new.data, self.central + new.central);
        let wide = self.wide || new.wide;
        let count = self.indices.len() as u64 + 1;
        let size = |central| {
            let end = if long_end(count, data, central, wide) {
                56 + 20 + 22
            } else {
                22
            };
            data + central + end + comment as u64
        };
        if size(central) > limit {
            return false;
        }
        let at = self.indices.partition_point(|&i| i < index);
        // An offset of 64 bits adds 8 bytes to a central header, and 4 more if it has
        // no ZIP64 field yet. Only a limit this near needs to know how many there are.
        if data >= LIMIT && size(central + 12 * count) > limit {
            let (before, after) = self.indices.split_at(at);
            let (mut offset, mut longer) = (0, central);
            for &i in before.iter().chain([&index]).chain(after) {
                if offset >= LIMIT {
                    longer += if costs[i].wide { 8 } else { 12 };
                }
                offset += costs[i].data;
            }
            if size(longer) > limit {
                return false;
            }
        }
        self.indices.insert(at, index);
        (self.data, self.central, self.wide) = (data, central, wide);
        true
    }
}
/// The records at the end of an archive in one file.
fn finish(
    out: &mut dyn Write,
    count: u64,
    start: u64,
    size: u64,
    wide: bool,
    comment: &[u8],
) -> Result<()> {
    if long_end(count, start, size, wide) {
        out.write_all(b"PK\x06\x06")?;
        out.write_all(&44u64.to_le_bytes())?;
        out.write_all(&[45, 3, 45, 0])?;
        out.write_all(&[0; 8])?;
        for n in [count, count, size, start] {
            out.write_all(&n.to_le_bytes())?;
        }
        out.write_all(b"PK\x06\x07\0\0\0\0")?;
        out.write_all(&(start + size).to_le_bytes())?;
        out.write_all(&1u32.to_le_bytes())?;
    }
    out.write_all(b"PK\x05\x06\0\0\0\0")?;
    for _ in 0..2 {
        out.write_all(&(count.min(u16::MAX as u64) as u16).to_le_bytes())?;
    }
    out.write_all(&long(size))?;
    out.write_all(&long(start))?;
    out.write_all(&short(comment.len())?)?;
    out.write_all(comment)?;
    out.flush()
}

// Raw DEFLATE has no checksum of its own. Account for just the bytes
// consumed and emitted, even on short reads and partial writes.
struct Checked<'a, R> {
    reader: R,
    crc: u32,
    size: u64,
    dots: Option<&'a mut Dots>,
}
impl<R: Read> Read for Checked<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.reader.read(buf)?;
        self.crc = bu_crc::crc32(self.crc, &buf[..n]);
        self.size += n as u64;
        if let Some(dots) = &mut self.dots {
            dots.tick(self.size, n == 0 && !buf.is_empty())?;
        }
        Ok(n)
    }
}
struct Counted<'a> {
    out: &'a mut dyn Write,
    size: u64,
}
impl Write for Counted<'_> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let n = self.out.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}
fn payload(
    e: &mut Member,
    reader: impl Read,
    out: &mut dyn Write,
    level: u8,
    dots: Option<&mut Dots>,
) -> Result<()> {
    let mut input = Checked {
        reader,
        crc: 0,
        size: 0,
        dots,
    };
    let mut dest = Counted { out, size: 0 };
    match e.method {
        8 => {
            bu_flate::encode(&mut input, &mut dest, bu_flate::Format::Raw, level, None, 0)?;
        }
        12 => bu_bzip2::encode(&mut input, &mut dest, level)?,
        _ => {
            io::copy(&mut input, &mut dest)?;
        }
    }
    e.size = input.size;
    e.crc = input.crc;
    e.compressed = dest.size;
    Ok(())
}
/// Set the fields that depend on the method that was used in the end.
fn settle(e: &mut Member, level: u8, text: bool) {
    e.attr = u16::from(e.method == 8 && text);
    // §4.4.4: bits 1 and 2 tell how hard DEFLATE tried.
    e.flags |= match (e.method, level) {
        (8, 8 | 9) => 2,
        (8, 1 | 2) => 4,
        _ => 0,
    };
}
fn store(e: &mut Member) {
    e.method = 0;
    e.needed = 10;
    e.flags &= super::update::UTF8;
}

/// Text has a character that is neither a control nor only a separator, and
/// no control but the common ones. This is the rule of zlib's txtvsbin.txt.
fn is_text(data: &[u8]) -> bool {
    let binary = |b: &u8| matches!(b, 0..=6 | 14..=25 | 28..=31);
    let plain = |b: &u8| matches!(b, 9 | 10 | 13 | 32..);
    data.iter().any(plain) && !data.iter().any(binary)
}
/// How much of a file decides whether it holds text.
const SAMPLE: u64 = 32 << 10;

/// Convert the line ends of a text file on its way in.
struct Lines<R> {
    input: R,
    ends: Ends,
    /// A CR was read and may belong to a CR LF.
    held: bool,
    ready: Vec<u8>,
    at: usize,
}
impl<R: Read> Read for Lines<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        while self.at == self.ready.len() {
            let mut data = [0; 16 << 10];
            let n = self.input.read(&mut data)?;
            self.ready.clear();
            self.at = 0;
            if n == 0 {
                if !std::mem::take(&mut self.held) {
                    return Ok(0);
                }
                self.ready.push(b'\r');
            }
            for &b in &data[..n] {
                match self.ends {
                    Ends::CrLf if b == b'\n' => self.ready.extend(b"\r\n"),
                    Ends::CrLf => self.ready.push(b),
                    Ends::Lf => {
                        if std::mem::take(&mut self.held) && b != b'\n' {
                            self.ready.push(b'\r');
                        }
                        if b == b'\r' {
                            self.held = true;
                        } else {
                            self.ready.push(b);
                        }
                    }
                }
            }
        }
        let n = buf.len().min(self.ready.len() - self.at);
        buf[..n].copy_from_slice(&self.ready[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}
fn converted<'a>(input: impl Read + 'a, ends: Option<Ends>) -> Box<dyn Read + 'a> {
    match ends {
        None => Box::new(input),
        Some(ends) => Box::new(Lines {
            input,
            ends,
            held: false,
            ready: Vec::new(),
            at: 0,
        }),
    }
}

// bu-flate falls back to stored blocks, so allow for block headers
// before committing to a local header near the classic size boundary.
fn reserve_wide(size: u64) -> bool {
    size.saturating_add(size.div_ceil(65535) * 6) >= LIMIT
}

/// A shorter input is packed in memory. A single block plus lookahead is
/// enough to choose store.
const SHORT: u64 = 65536;

/// How to pack one entry.
struct Job<'a> {
    level: u8,
    ends: Option<Ends>,
    local: &'a [u8],
    progress: Option<&'a mut Progress>,
    password: Option<&'a [u8]>,
    form: Form,
}
impl Job<'_> {
    /// Judge the start of the data, and drop the conversion of a binary file.
    fn judge(&mut self, sample: &[u8]) -> Result<bool> {
        let text = is_text(sample);
        if !text && !sample.is_empty() {
            if let (Some(ends), Some(p)) = (self.ends, &mut self.progress) {
                let option: &[u8] = if ends == Ends::Lf { b"-ll" } else { b"-l" };
                p.interrupt(&[b"has binary so ", option, b" ignored"])?;
            }
            self.ends = None;
        }
        Ok(text)
    }
    fn dots(&mut self) -> Option<&mut Dots> {
        self.progress.as_mut().and_then(|p| p.dots())
    }
}

fn file_entry(
    e: &mut Member,
    mut input: File,
    out: &mut File,
    mut job: Job<'_>,
) -> Result<(u64, bool)> {
    let mut sample = Vec::new();
    Reading(&input).take(SAMPLE).read_to_end(&mut sample)?;
    let text = job.judge(&sample)?;
    input.rewind()?;
    let size = input.metadata()?.len();
    let growth = if job.ends == Some(Ends::CrLf) { 2 } else { 1 };
    let wide = job.form.zip64 == Some(true) || reserve_wide(size.saturating_mul(growth));
    let start = out.stream_position()?;
    let local = header(e, wide, None, job.local)?;
    out.write_all(&local)?;
    let (ends, level) = (job.ends, job.level);
    payload(e, converted(Reading(&input), ends), out, level, job.dots())?;
    // Deflate is judged by its text even when storing wins in the end.
    let attr = e.method == 8 && text;
    if e.method != 0 && e.compressed >= e.size {
        // A regular file can be rewound when compression didn't pay off. The
        // entry has the size and the CRC of what this second reading found.
        input.rewind()?;
        out.seek(SeekFrom::Start(start + local.len() as u64))?;
        store(e);
        payload(e, converted(Reading(&input), ends), out, level, None)?;
        out.set_len(start + local.len() as u64 + e.compressed)?;
    }
    settle(e, level, text);
    e.attr = u16::from(attr);
    if !wide && e.size.max(e.compressed) >= LIMIT {
        return Err(bad("file grew beyond classic ZIP size"));
    }
    let end = start + local.len() as u64 + e.compressed;
    out.seek(SeekFrom::Start(start))?;
    out.write_all(&header(e, wide, None, job.local)?)?;
    out.seek(SeekFrom::Start(end))?;
    Ok((end - start, wide))
}

fn stream_entry(
    e: &mut Member,
    mut input: impl Read,
    size: Option<u64>,
    out: &mut dyn Write,
    mut job: Job<'_>,
) -> Result<(u64, bool)> {
    // A short input gets its complete local header without seeking.
    let room = size.unwrap_or(SHORT).min(SHORT) as usize + 64;
    let mut prefix = Vec::with_capacity(room);
    let start = input.by_ref().take(SHORT).read_to_end(&mut prefix);
    start.map_err(|e| match e.downcast::<Unread>() {
        Ok(Unread { cause, .. }) => {
            let early = true;
            io::Error::new(cause.kind(), Unread { cause, early })
        }
        Err(e) => e,
    })?;
    let text = e.kind == FILE && job.judge(&prefix[..prefix.len().min(SAMPLE as usize)])?;
    let (ends, level) = (job.ends, job.level);
    let attr = u16::from(e.method == 8 && text);
    if (prefix.len() as u64) < SHORT {
        let mut packed = Vec::with_capacity(prefix.len() + 64);
        if ends.is_some() {
            let mut data = Vec::new();
            converted(prefix.as_slice(), ends).read_to_end(&mut data)?;
            prefix = data;
        }
        let plain = prefix.len() as u64;
        payload(e, prefix.as_slice(), &mut packed, level, job.dots())?;
        // A stream learns too late that compression did not pay off. The
        // target of a link is always stored.
        let streamed = job.form.descriptors && e.kind != DIR;
        if e.kind == SYM || e.compressed >= plain && !streamed {
            store(e);
            e.compressed = plain;
            packed = prefix;
        }
        settle(e, level, text);
        e.attr = attr;
        if streamed {
            e.flags |= DESCRIPTOR;
        }
        if let Some(password) = job.password {
            e.flags |= ENCRYPTED | DESCRIPTOR;
            e.needed = e.needed.max(20);
            let mut sealed = Vec::new();
            Sealed::new(&mut sealed, password, e.check())?.write_all(&packed)?;
            (packed, e.compressed) = (sealed, e.compressed + HEADER);
        }
        let wide = job.form.zip64 == Some(true);
        let known = (e.crc, e.compressed);
        if streamed && job.password.is_none() {
            e.crc = 0;
            if e.method != 0 {
                e.compressed = 0;
            }
        }
        let mut record = header(e, wide, None, job.local)?;
        (e.crc, e.compressed) = known;
        record.append(&mut packed);

        out.write_all(&record)?;
        let mut len = record.len() as u64;
        if e.flags & DESCRIPTOR != 0 {
            len += descriptor(e, wide, out)?;
        }
        return Ok((len, wide));
    }
    // A conversion changes the size, which is then unknown until the end.
    let size = size.filter(|_| ends.is_none());
    let wide = match (size, job.form.zip64) {
        (_, Some(true)) => true,
        (None, chosen) => chosen.is_none(),
        (Some(size), _) => reserve_wide(size),
    };
    settle(e, level, text);
    e.flags |= DESCRIPTOR;
    e.needed = e.needed.max(20);
    // Stored data has no end marker. A pipe reader needs the length
    // up front to locate the descriptor.
    if let (0, Some(len)) = (e.method, size) {
        e.size = len;
        e.compressed = len + job.password.map_or(0, |_| HEADER);
    }
    if job.password.is_some() {
        e.flags |= ENCRYPTED;
    }
    let local = header(e, wide, None, job.local)?;
    out.write_all(&local)?;
    // The header of stored data names its length, so what a file gained since then
    // stays out.
    let most = size.filter(|_| e.method == 0).unwrap_or(u64::MAX);
    let data = converted(prefix.as_slice().chain(input).take(most), ends);
    if let Some(password) = job.password {
        let mut sealed = Sealed::new(&mut *out, password, e.check())?;
        payload(e, data, &mut sealed, level, job.dots())?;
        e.compressed += HEADER;
    } else {
        payload(e, data, out, level, job.dots())?;
    }
    if e.method == 0 && size.is_some_and(|len| len != e.size) {
        let cause = bad("the file became shorter while it was read");
        let early = false;
        return Err(io::Error::other(Unread { cause, early }));
    }
    if !wide && e.size.max(e.compressed) >= LIMIT {
        return Err(bad("file grew beyond classic ZIP size"));
    }
    let tail = descriptor(e, wide, out)?;
    Ok((local.len() as u64 + e.compressed + tail, wide))
}
/// Whether a copy keeps its descriptor: the check of a password depends on the
/// flag.
fn sealed(e: &Member) -> bool {
    e.flags & (ENCRYPTED | DESCRIPTOR) == ENCRYPTED | DESCRIPTOR
}
/// §4.3.9, the sizes and the CRC behind the data. Returns its length.
fn descriptor(e: &Member, wide: bool, out: &mut dyn Write) -> Result<u64> {
    out.write_all(MARKER)?;
    out.write_all(&e.crc.to_le_bytes())?;
    for n in [e.compressed, e.size] {
        if wide {
            out.write_all(&n.to_le_bytes())?;
        } else {
            out.write_all(&long(n))?;
        }
    }
    Ok(if wide { 24 } else { 16 })
}
/// §4.4.6: a date from 1980 to 2107, and a time in steps of two seconds. An
/// odd second goes up, so that the entry is not older than its file.
fn dos(t: i64) -> Result<u32> {
    let fields = |t: i64| -> Option<Vec<i64>> {
        let date = zone()
            .format(Timestamp::new(t, 0).ok()?, "%Y %m %d %H %M %S")
            .ok()?;
        date.split_whitespace().map(|s| s.parse().ok()).collect()
    };
    let read = |t: i64| match fields(t).as_deref() {
        Some(&[year, month, day, hour, minute, second]) => Ok((
            year,
            [month << 21, day << 16, hour << 11, minute << 5, second / 2],
        )),
        _ => Err(bad("bad timestamp")),
    };
    let (mut year, mut rest) = read(t.saturating_add(t & 1))?;
    if year > 2107 {
        (year, rest) = read(t)?;
    } else if year < 1980 {
        return Ok(1 << 21 | 1 << 16);
    }
    let value = rest.iter().sum::<i64>() | (year.min(2107) - 1980) << 25;
    u32::try_from(value).map_err(|_| bad("bad timestamp"))
}
impl Item {
    pub fn is_new(&self) -> bool {
        !matches!(self.input, Input::Original)
    }
    pub fn new(name: Vec<u8>, input: Input, mode: u32, time: i64, level: u8) -> Result<Self> {
        if name.is_empty() || name.len() > PATH_LIMIT {
            return Err(bad("invalid member name"));
        }
        let kind = mode & TYPE;
        let entry = Member {
            name,
            creator: 0x31e,
            needed: if level > 0 { 20 } else { 10 },
            attr: 0,
            // The MS-DOS bits for a directory, and for what its owner cannot write.
            external: mode << 16 | u32::from(kind == DIR) << 4 | u32::from(mode & 0o200 == 0),
            extra: vec![],
            local_extra: (0, 0),
            comment: vec![],
            flags: 0,
            method: if level > 0 { 8 } else { 0 },
            aes: None,
            offset: 0,
            compressed: 0,
            size: 0,
            crc: 0,
            kind,
            modified: Some(time),
            dos: dos(time)?,
        };
        Ok(Self {
            entry,
            input,
            level,
            method: if level > 0 {
                Method::Deflate
            } else {
                Method::Store
            },
            verb: Verb::Add,
            path: None,
            read: None,
            named: None,
            picked: true,
            lost: false,
            old: None,
            ends: None,
            local: Vec::new(),
            length: 0,
        })
    }
    pub fn original(entry: Member) -> Self {
        Self {
            entry,
            input: Input::Original,
            level: 0,
            method: Method::Store,
            verb: Verb::Keep,
            path: None,
            read: None,
            named: None,
            picked: false,
            lost: false,
            old: None,
            ends: None,
            local: Vec::new(),
            length: 0,
        }
    }
    pub fn set_method(&mut self, method: Method) {
        self.method = method;
        (self.entry.method, self.entry.needed) = match method {
            Method::Store => (0, 10),
            Method::Deflate => (8, 20),
            Method::Bzip2 => (12, 46),
        };
    }
    /// Info-ZIP fields, §4.6: the local header has both times, and the
    /// directory only the time of the last change.
    pub fn owner_and_times(&mut self, meta: &fs::Metadata) {
        let owner = [
            &b"ux\x0b\x00\x01\x04"[..],
            &meta.uid().to_le_bytes(),
            &[4],
            &meta.gid().to_le_bytes(),
        ]
        .concat();
        // From 2038 on, the date that every entry has says what the 32 bits mean.
        let fits = |time: &i64| (i32::MIN.into()..1 << 32).contains(time);
        let times = [meta.mtime(), meta.atime()];
        if times.iter().all(fits) {
            let [changed, read] = times.map(|time| (time as u32).to_le_bytes());
            self.local.extend(b"UT\x09\x00\x03");
            self.local.extend(changed);
            self.local.extend(read);
            self.entry.extra.extend(b"UT\x05\x00\x03");
            self.entry.extra.extend(changed);
        }
        self.local.extend(&owner);
        self.entry.extra.extend(&owner);
    }
    pub fn method(&self) -> Method {
        self.method
    }
    pub fn input_size(&self) -> u64 {
        if self.is_new() {
            self.length
        } else {
            self.entry.size
        }
    }
    pub fn cost(&self, source: &mut Source) -> Result<Cost> {
        let e = &self.entry;
        let wide = e.size.max(e.compressed) >= LIMIT;
        let tail = match (sealed(e), wide) {
            (false, _) => 0,
            (true, false) => 16,
            (true, true) => 24,
        };
        let local = header(e, wide, None, &kept_fields(e, source)?)?;
        let central = header(e, wide, Some((0, 0)), &without_zip64(&e.extra)?)?;
        Ok(Cost {
            data: local.len() as u64 + e.compressed + tail,
            central: central.len() as u64,
            wide,
        })
    }
    fn emit(
        &mut self,
        file: Option<File>,
        source: Option<&mut Source>,
        out: &mut Output<'_>,
        progress: Option<&mut Progress>,
        password: Option<&[u8]>,
        form: Form,
    ) -> Result<(u64, bool)> {
        let e = &mut self.entry;
        // A directory has no data to hide.
        let password = password.filter(|_| e.kind != DIR);
        let job = Job {
            level: self.level,
            ends: self.ends,
            local: &self.local,
            progress,
            password,
            form,
        };
        match &self.input {
            Input::File(_) => {
                let input = file.ok_or_else(|| bad("missing input file"))?;
                let meta = match self.read.take() {
                    Some(meta) => meta,
                    None => input.metadata()?,
                };
                let meta = self.read.insert(meta);
                match out {
                    // A short file is packed in memory and written once.
                    Output::File(f)
                        if meta.is_file()
                            && meta.len() >= SHORT
                            && password.is_none()
                            && !form.descriptors =>
                    {
                        file_entry(e, input, f, job)
                    }
                    _ => {
                        let size = Some(meta.len()).filter(|_| meta.is_file());
                        stream_entry(e, Reading(&input), size, out.writer(), job)
                    }
                }
            }
            Input::Stdin => stream_entry(e, io::stdin().lock(), None, out.writer(), job),
            Input::Bytes(bytes) => stream_entry(
                e,
                bytes.as_slice(),
                Some(bytes.len() as u64),
                out.writer(),
                job,
            ),
            Input::Other => Err(bad("no input for this entry")),
            Input::Original => {
                let f = source.ok_or_else(|| bad("missing original archive"))?;
                let fields = kept_fields(e, f)?;
                let wide = e.size.max(e.compressed) >= LIMIT;
                let sealed = sealed(e);
                if !sealed {
                    e.flags &= !DESCRIPTOR;
                }
                let local = header(e, wide, None, &fields)?;
                out.writer().write_all(&local)?;
                f.seek(SeekFrom::Start(e.offset))?;
                if io::copy(&mut f.take(e.compressed), out.writer())? != e.compressed {
                    return Err(bad("short ZIP member"));
                }
                let tail = match sealed {
                    true => descriptor(e, wide, out.writer())?,
                    false => 0,
                };
                Ok((local.len() as u64 + e.compressed + tail, wide))
            }
        }
    }
}
/// Read one line of a comment from standard input.
pub(super) fn answer() -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    if io::stdin().lock().read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(Some(line))
}
impl Archive {
    pub fn open(source: Source) -> Result<Self> {
        Self::open_with(source, false).map(|(archive, _, _)| archive)
    }
    /// With `loose`, accept a directory whose offsets are all off by the same
    /// distance, and entries whose headers disagree on the CRC. The distance
    /// and the indices of those entries come back.
    pub fn open_with(mut source: Source, loose: bool) -> Result<(Self, u64, Vec<usize>)> {
        let starts = source.starts();
        let dir = directory::Directory::read_with(
            &mut source,
            &mut Work {
                steps: 0,
                limit: u64::MAX,
            },
            &starts,
            loose,
        )?;
        // The marker of a split archive is written anew where it belongs.
        let mut stub = dir.stub;
        if stub == MARKER.len() as u64 {
            source.rewind()?;
            if bytes(&mut source, stub, MARKER.len())? == MARKER {
                stub = 0;
            }
        }
        let archive = Self {
            items: dir.entries.into_iter().map(Item::original).collect(),
            comment: dir.comment,
            source: Some(source),
            stub,
            progress: None,
            password: None,
            form: Form::default(),
        };
        Ok((archive, dir.shift, dir.mismatched))
    }
    /// Write the items at `indices` that aren't deleted. The status is 18
    /// when a file couldn't be read.
    pub fn write(&mut self, out: Output<'_>, indices: &[usize]) -> Result<u8> {
        // What says why the writing failed needs the report too.
        let mut progress = self.progress.take();
        let status = self.write_items(out, indices, &mut progress);
        self.progress = progress;
        status
    }
    fn write_items(
        &mut self,
        mut out: Output<'_>,
        indices: &[usize],
        progress: &mut Option<Progress>,
    ) -> Result<u8> {
        let mut offset = self.stub;
        if let (Some(source), 1..) = (&mut self.source, self.stub) {
            source.rewind()?;
            if io::copy(&mut source.take(self.stub), out.writer())? != self.stub {
                return Err(bad("short archive"));
            }
        }
        let step = |progress: &mut Option<Progress>, text: &[u8]| match progress {
            Some(p) => p.report.step(&[text]),
            None => Ok(()),
        };
        let mut written: Vec<(usize, (u16, u64), bool)> = Vec::new();
        // The new entries stand behind those that the archive had.
        let added = |item: &Item| item.verb == Verb::Add;
        let added = indices.iter().position(|&i| added(&self.items[i]));
        let added = added.unwrap_or(indices.len());
        if added > 0 {
            step(progress, b"Going through old zip file")?;
        }
        for (at, &index) in indices.iter().enumerate() {
            if at == added {
                step(progress, b"Zipping up new entries")?;
            }
            let item = &mut self.items[index];
            let volume = match &out {
                Output::Volumes(v, _) => v.place().0,
                _ => 0,
            };
            if let Some(p) = progress {
                p.begin(item, volume)?;
                if item.verb == Verb::Delete {
                    p.finish(item)?;
                    continue;
                }
            }
            let password = self.password.as_deref();
            let form = self.form;
            let start = match &mut out {
                Output::File(f) => f.stream_position()?,
                _ => 0,
            };
            let made = loop {
                if matches!(item.input, Input::Other) {
                    if let (Some(old), Some(p)) = (item.old.take(), &mut *progress) {
                        p.replaced(item)?;
                        *item = *old;
                        continue;
                    }
                }
                let mut file = None;
                let opened = if let Input::File(path) = &item.input {
                    item.named = fs::symlink_metadata(path).ok();
                    File::open(path).and_then(|f| {
                        item.read = Some(f.metadata()?);
                        file = Some(f);
                        Ok(())
                    })
                } else {
                    Ok(())
                };
                let (cause, begun) = match opened {
                    Err(cause) => (cause, false),
                    Ok(()) => {
                        let source = self.source.as_mut();
                        let made = if let Output::Volumes(_, scratch) = &mut out {
                            scratch.set_len(0)?;
                            scratch.rewind()?;
                            let mut whole = Output::File(scratch);
                            item.emit(file, source, &mut whole, progress.as_mut(), password, form)
                        } else {
                            item.emit(file, source, &mut out, progress.as_mut(), password, form)
                        };
                        match made.map_err(io::Error::downcast::<Unread>) {
                            Ok(made) => break Some(made),
                            Err(Err(e)) => return Err(e),
                            Err(Ok(Unread { cause, early })) => (cause, !early),
                        }
                    }
                };
                let Some(p) = progress else {
                    return Err(cause);
                };
                if p.strict || begun && matches!(out, Output::Stream(_)) {
                    let file = item.path.as_deref().unwrap_or(path(&item.entry.name));
                    let file = file.as_os_str().as_bytes();
                    return Err(p.report.fail_file(&cause, NOT_FOUND, file, 18));
                }
                // Take back what the archive has of the entry.
                if let Output::File(f) = &mut out {
                    f.set_len(start)?;
                    f.seek(SeekFrom::Start(start))?;
                }
                p.unreadable(item, cause)?;
                item.path = None;
                match item.old.take() {
                    Some(old) => *item = *old,
                    None => break None,
                }
            };
            let Some((len, wide)) = made else {
                item.verb = Verb::Delete;
                continue;
            };
            let place = match &mut out {
                Output::Volumes(volumes, scratch) => {
                    // The header has to stand in one volume.
                    scratch.seek(SeekFrom::Start(26))?;
                    let sizes = bytes(*scratch, 4, 4)?;
                    let fields = u64::from(u16::from_le_bytes([sizes[0], sizes[1]]))
                        + u64::from(u16::from_le_bytes([sizes[2], sizes[3]]));
                    volumes.reserve(30 + fields)?;
                    volumes.filled.clear();
                    let place = volumes.place();
                    scratch.rewind()?;
                    io::copy(*scratch, *volumes)?;
                    if let Some(p) = progress {
                        // The volume with the local header counts as open
                        // until the entry is complete.
                        if !volumes.filled.is_empty() {
                            volumes.filled.rotate_left(1);
                        }
                        p.closed(&volumes.filled)?;
                    }
                    place
                }
                _ => (0, offset),
            };
            offset += len;
            if let Some(p) = progress {
                p.finish(item)?;
                p.written(&item.entry);
            }
            written.push((index, place, wide));
        }
        if added == indices.len() {
            step(progress, b"Zipping up new entries")?;
        }
        let mut status = 0;
        if let Some(p) = progress {
            status = p.end(written.len())?;
            p.report.step(&[b"Get comment if any"])?;
            // An input on stdin has been read by the time -c and -z read it.
            self.ask(p)?;
            p.report.step(&[b"Writing central directory"])?;
            p.report.step(&[b"Writing end of central directory"])?;
        }
        let mut central = Vec::new();
        for &(index, place, wide) in &written {
            let e = &self.items[index].entry;
            central.push(header(e, wide, Some(place), &without_zip64(&e.extra)?)?);
        }
        let zip64 = written.iter().any(|w| w.2);
        let size = central.iter().map(|c| c.len() as u64).sum();
        let count = written.len() as u64;
        let Output::Volumes(volumes, _) = &mut out else {
            let w = out.writer();
            for entry in &central {
                w.write_all(entry)?;
            }
            finish(w, count, offset, size, zip64, &self.comment)?;
            return Ok(status);
        };
        if zip64 || size >= LIMIT || count >= u16::MAX as u64 {
            return Err(bad("split archives can't hold ZIP64 records"));
        }
        let mut start = None;
        let (mut last, mut here) = (0, 0u16);
        for entry in &central {
            volumes.reserve(entry.len() as u64)?;
            let place = volumes.place();
            start.get_or_insert(place);
            if place.0 != last {
                (last, here) = (place.0, 0);
            }
            here += 1;
            volumes.write_all(entry)?;
        }
        volumes.reserve(22 + self.comment.len() as u64)?;
        let (this, _) = volumes.place();
        let (first, at) = start.unwrap_or(volumes.place());
        let mut end = b"PK\x05\x06".to_vec();
        end.extend(this.to_le_bytes());
        end.extend(first.to_le_bytes());
        end.extend(if this == last { here } else { 0 }.to_le_bytes());
        end.extend((count as u16).to_le_bytes());
        end.extend(long(size));
        end.extend(long(at));
        end.extend(short(self.comment.len())?);
        end.extend(&self.comment);
        volumes.write_all(&end)?;
        volumes.flush()?;
        Ok(status)
    }
    /// Read the comments that -c and -z ask for.
    fn ask(&mut self, p: &mut Progress) -> Result<()> {
        if p.ask_entries {
            for item in self
                .items
                .iter_mut()
                .filter(|i| i.picked && i.verb != Verb::Delete)
            {
                p.report
                    .say(&[b"Enter comment for ", &item.entry.name, b":\n"])?;
                let comment = answer()?.unwrap_or_default();
                if !comment.is_empty() {
                    short(comment.len())?;
                    item.entry.comment = comment;
                }
            }
        }
        if p.ask_archive {
            if !self.comment.is_empty() {
                p.report
                    .say(&[b"current zip file comment is:\n", &self.comment, b"\n"])?;
            }
            p.report
                .say(&[b"enter new zip file comment (end with .):\n"])?;
            let mut lines = Vec::new();
            while let Some(line) = answer()?.filter(|l| l != b".") {
                lines.push(line);
            }
            self.comment = lines.join(&b"\r\n"[..]);
            short(self.comment.len())?;
        }
        Ok(())
    }
    pub fn save(&mut self, dest: &Path, indices: &[usize], onto: Onto) -> Result<()> {
        if dest == Path::new("-") {
            return self
                .write(Output::Stream(&mut bu_sys::stdout()), indices)
                .map(drop);
        }
        let temp = dest.with_file_name(format!(".zip-{}", std::process::id()));
        if temp == dest {
            return Err(bad("reserved temporary path"));
        }
        let (guard, mut f) =
            bu_sys::ScratchFile::create_with_mode(temp, if onto == Onto::Itself { 0o600 } else { 0o666 })
                .map_err(|e| io::Error::new(e.kind(), Create(e)))?;
        self.write(Output::File(&mut f), indices)?;
        if onto == Onto::Itself {
            if let Some(source) = &self.source {
                f.set_permissions(source.metadata()?.permissions())?
            }
        }
        f.sync_all()?;
        drop(f);
        if onto == Onto::Nothing {
            fs::hard_link(guard.path(), dest)
        } else {
            fs::rename(guard.path(), dest)
        }
    }
}
