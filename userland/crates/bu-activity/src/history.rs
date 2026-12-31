//! Local binary stream. Header records the daily date and optional activities.
//! Each sample is length-delimited, including paths and comments.
use super::*;
use args::Args;
use std::{
    fmt,
    fs::OpenOptions,
    io::{Read, Seek},
    os::fd::AsFd,
    time::{Duration, Instant},
};
const MAGIC: &[u8; 8] = b"BUSA\x01\0\0\0";
const LIMIT: usize = 16 * 1024 * 1024;
/// How long to wait for another collector that holds a file.
const WAIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 10 });
const DISK: u8 = 1;
const INT: u8 = 2;
const SNMP: u8 = 4;
const IPV6: u8 = 8;
const POWER: u8 = 16;
/// The filesystems.
const VOLUMES: u8 = 32;
pub(super) const EVERY: u8 = 63;
/// Names cannot hold NUL, so the four system names are NUL-separated.
const SYSTEM: &[u8] = b"system";
/// How many seconds local time was ahead of UTC, in decimal.
const OFFSET: &[u8] = b"offset";
/// The short name of the time zone, such as EST.
const ZONE: &[u8] = b"zone";
/// A restart's CPU count, in decimal.
const CPUS: &[u8] = b"cpus";
/// The names of the disks that are hardware, a line each.
pub(super) const PHYSICAL: &[u8] = b"physical";

#[derive(Debug)]
pub(super) enum FileError {
    Missing(PathBuf),
    Invalid(PathBuf),
    /// The file ends within a record.
    Torn,
    /// The file has none of the reports.
    Absent(PathBuf),
    /// Nothing can be added to the file as it is.
    Fixed(PathBuf),
    /// A daily file that nothing can be added to, and why: it keeps its place from today's.
    Blocked(PathBuf, Box<io::Error>),
    /// The file is of another machine, whose name, system, and hardware these are.
    Elsewhere(PathBuf, String),
    /// Another collector holds the file.
    Busy(PathBuf),
    /// The file has the form of another version.
    Old(PathBuf, u16, [u8; 4]),
    /// No program can bring the file into the form of now.
    Strange,
}
impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("activity file error")
    }
}
impl std::error::Error for FileError {}
impl FileError {
    pub fn of(e: &io::Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }
    /// Tells of a sample that is left out because another collector holds the file, if that is
    /// the error.
    pub fn busy(e: &io::Error) -> bool {
        let busy = Self::of(e).filter(|e| matches!(e, Self::Busy(_)));
        busy.map(Self::print).is_some()
    }
    pub(super) fn print(&self) -> ExitCode {
        let (start, path, end, status) = match self {
            Self::Missing(path) => ("Cannot open ", Some(path), ": No such file or directory", 2),
            Self::Invalid(path) => ("Invalid system activity file: ", Some(path), "", 3),
            Self::Torn => ("End of system activity file unexpected", None, "", 2),
            Self::Absent(path) => {
                let start = "Requested activities not available in file ";
                (start, Some(path), "", 1)
            }
            Self::Fixed(path) => ("Cannot append data to that file (", Some(path), ")", 1),
            Self::Strange => ("Cannot convert the format of this file", None, "", 2),
            Self::Blocked(path, why) => {
                let status = match Self::of(why) {
                    Some(why) => why.print(),
                    None => {
                        bu_sys::eprintln!("{why}");
                        ExitCode::from(1)
                    }
                };
                let path = path.display();
                bu_sys::eprintln!(
                    "{path}: no sample can go into this file. Move it away, or begin it anew \
                     with the option -F of sadc, which takes away what is in it."
                );
                return status;
            }
            Self::Elsewhere(path, system) => {
                let path = path.display();
                bu_sys::eprintln!(
                    "{path}: the file is of another machine ({system}), and takes no sample of \
                     this one"
                );
                return ExitCode::from(1);
            }
            Self::Busy(path) => {
                let path = path.display();
                bu_sys::eprintln!(
                    "{path}: another collector holds the file, so this sample is not added"
                );
                return ExitCode::from(1);
            }
            Self::Old(path, form, version) => {
                let _ = Self::Invalid(path.clone()).print();
                let (path, version) = (path.display(), sysstat::numbers(*version));
                bu_sys::eprintln!(
                    "The form {form:#x} of sysstat {version} is not that of now.\n\
                     This makes a file that can be read:\n\n    sadf -c {path} > {path}.new"
                );
                return ExitCode::from(3);
            }
        };
        let path = path.map_or(&b""[..], |path| path.as_os_str().as_bytes());
        let line = [start.as_bytes(), path, end.as_bytes(), b"\n"].concat();
        let _ = io::stderr().lock().write_all(&line);
        ExitCode::from(status)
    }
}
fn failure(path: &Path, corrupt: bool) -> io::Error {
    io::Error::other(match corrupt {
        true => FileError::Invalid(path.into()),
        false => FileError::Missing(path.into()),
    })
}
/// Keeps how many bytes were read.
struct Counted<R> {
    file: R,
    at: u64,
}
impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.file.read(buf)?;
        self.at += n as u64;
        Ok(n)
    }
}
/// How far a file was read before, so that a collector that adds many samples reads each of
/// them once.
#[derive(Default)]
pub(super) struct Known {
    /// The device and the number of the file.
    file: [u64; 2],
    /// The end of its last whole record.
    end: u64,
    /// Whether it was told that the host has another name now.
    renamed: bool,
}
/// The end of the last whole record of a file. What follows it is a part of a record, however
/// long, as a system that stopped or a full disk leaves, or room that was never written.
/// Anything else is an error: whole records may follow the damage.
fn end(file: &mut fs::File, path: &Path, known: u64) -> Result<u64> {
    let len = file.metadata()?.len();
    file.rewind()?;
    let mut r = Counted {
        file: io::BufReader::new(&mut *file),
        at: 0,
    };
    let damaged = |_| failure(path, true);
    let mut other = None;
    if sysstat::begins(io::BufRead::fill_buf(&mut r.file)?) {
        other = Some(sysstat::Reader::new(&mut r).map_err(damaged)?);
    } else {
        read_header(&mut r).map_err(damaged)?;
    }
    let mut at = r.at;
    if (at..=len).contains(&known) {
        r.file.seek(io::SeekFrom::Start(known))?;
        (at, r.at) = (known, known);
    }
    loop {
        let next = match &mut other {
            Some(reader) => reader.next(&mut r).map(|record| record.is_some()),
            None => Record::read(&mut r).map(|record| record.is_some()),
        };
        let e = match next {
            Ok(false) => return Ok(at),
            Ok(true) => {
                at = r.at;
                continue;
            }
            Err(e) => e,
        };
        let torn = e.kind() == io::ErrorKind::UnexpectedEof
            || matches!(FileError::of(&e), Some(FileError::Torn));
        if torn {
            return Ok(at);
        }
        if e.kind() != io::ErrorKind::InvalidData {
            return Err(e);
        }
        r.file.seek(io::SeekFrom::Start(at))?;
        let mut rest = io::BufReader::new(r.file);
        loop {
            let part = io::BufRead::fill_buf(&mut rest)?;
            if part.is_empty() {
                return Ok(at);
            }
            if part.iter().any(|&b| b != 0) {
                return Err(failure(path, true));
            }
            let n = part.len();
            io::BufRead::consume(&mut rest, n);
        }
    }
}
/// Takes away what stands behind the last whole record of a file, where nothing that follows
/// could be read. The caller holds the lock, so nobody is about to write the rest of it.
fn mend(file: &mut fs::File, path: &Path, known: &mut Known) -> Result<()> {
    let about = file.metadata()?;
    let id = [
        std::os::unix::fs::MetadataExt::dev(&about),
        std::os::unix::fs::MetadataExt::ino(&about),
    ];
    if known.file != id {
        *known = Known {
            file: id,
            ..Known::default()
        };
    }
    loop {
        let len = file.metadata()?.len();
        // Another collector may have begun the file anew, and then no record ends there.
        known.end = match end(file, path, known.end) {
            Ok(at) if at >= len => at,
            Err(e) if known.end == 0 => return Err(e),
            _ => end(file, path, 0)?,
        };
        let rest = len.saturating_sub(known.end);
        if rest == 0 {
            return Ok(());
        }
        if file.metadata()?.len() == len {
            let path = path.display();
            bu_sys::eprintln!(
                "{path}: the last record is not whole: its {rest} bytes are taken away"
            );
            return file.set_len(known.end);
        }
    }
}
/// Whether a table of interrupts has far more places than counters. A line has one for each
/// processor, but for a few such as ERR, and no system has more than some thousands. The
/// report has all places, so a small file with many would take any amount of memory.
fn sparse(table: &[u8]) -> bool {
    let mut rows = lines(table);
    let cpus = rows.next().map_or(0, |head| words(head).count());
    let short = |row: &&[u8]| {
        let counts = words(row).skip(1).take(cpus);
        counts.filter(|n| parse::<u64>(n).is_ok()).count() < cpus
    };
    cpus > 8192 || rows.filter(short).count() > 8
}
#[derive(Clone)]
pub(super) struct Record {
    pub time: u64,
    pub fields: BTreeMap<Vec<u8>, Vec<u8>>,
    pub past: Past,
}
/// What the readings before a record say of its counters. No file has it.
#[derive(Clone, Default)]
pub(super) struct Past {
    /// How many times each counter of a disk or an interface went around at 32 bits.
    pub wraps: BTreeMap<(&'static str, Vec<u8>), Vec<u64>>,
    /// The last interrupts of the processors that are off line, by their names.
    pub interrupts: BTreeMap<u32, BTreeMap<Vec<u8>, u64>>,
}
fn take<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut buf = [0; N];
    r.read_exact(&mut buf)?;
    Ok(buf)
}
/// The last counters of the processors that are off line. No file has it.
pub(super) const GONE: &[u8] = b"gone";
impl Record {
    /// Keeps the counters of the processors that were in `old` and are not here, for when
    /// they come back.
    pub fn follow(&mut self, old: &Self) {
        let id = |line: &&[u8]| words(line).next().map(<[u8]>::to_vec);
        let here: BTreeSet<_> = lines(self.get(b"stat"))
            .filter_map(|line| id(&line))
            .collect();
        let before = lines(old.get(b"stat")).filter(|line| line.starts_with(b"cpu"));
        let gone = lines(old.get(GONE))
            .chain(before)
            .filter(|line| id(line).is_some_and(|id| !here.contains(&id)))
            .collect::<Vec<_>>()
            .join(&b'\n');
        if !gone.is_empty() {
            self.fields.insert(GONE.to_vec(), gone);
        }
        self.past = activity::past(old, self);
    }
    pub fn new(time: u64) -> Self {
        Self {
            time,
            fields: BTreeMap::new(),
            past: Past::default(),
        }
    }
    pub fn get(&self, key: &[u8]) -> &[u8] {
        self.fields.get(key).map_or(&[], Vec::as_slice)
    }
    /// The system that took the sample, which a replay reports instead of
    /// the system reading the file. Samples written before this field
    /// existed return no system.
    pub fn system(&self) -> Option<System> {
        let mut parts = self.fields.get(SYSTEM)?.split(|&b| b == 0);
        let system = [(); 4].map(|_| parts.next().map(<[u8]>::to_vec));
        match (system, parts.next()) {
            ([Some(os), Some(host), Some(release), Some(arch)], None) => {
                Some([os, host, release, arch])
            }
            _ => None,
        }
    }
    /// Samples hold counters and comments hold text. Any other record marks
    /// a restart, including the empty ones written before restarts held
    /// their system and CPU count.
    pub fn is_restart(&self) -> bool {
        !self.fields.contains_key(b"stat".as_slice())
            && !self.fields.contains_key(b"comment".as_slice())
    }
    /// The CPU count a restart recorded, if it holds one. Restarts written
    /// before they held a count, and those from hosts without one, do not.
    pub fn cpus(&self) -> Option<usize> {
        std::str::from_utf8(self.fields.get(CPUS)?)
            .ok()?
            .parse()
            .ok()
    }
    /// A restart names the system and its CPU count, so a report can show
    /// them with no sample after it, as the reference's restart records do.
    /// A host with no proc(5) stat file records no count, and a
    /// report then omits the count from that restart's line.
    pub fn restart(time: u64) -> Result<Self> {
        let mut rec = Self::new(time);
        rec.fields.insert(SYSTEM.to_vec(), live_system()?.join(&0));
        rec.place()?;
        match root().read("stat") {
            Ok(_) => rec.count(&root())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(rec)
    }
    /// Keeps how many processors there are.
    fn count(&mut self, p: &Proc) -> Result<()> {
        let cpus = source::processors(p)?.to_string();
        self.fields.insert(CPUS.to_vec(), cpus.into_bytes());
        Ok(())
    }
    /// Takes what this record does not say of its system from another of the same file.
    pub fn complete(&mut self, other: &Self, cpus: Option<usize>) {
        for key in [SYSTEM, OFFSET, ZONE] {
            if let (false, Some(value)) = (self.fields.contains_key(key), other.fields.get(key)) {
                self.fields.insert(key.to_vec(), value.clone());
            }
        }
        if let (None, Some(cpus)) = (self.fields.get(CPUS), cpus) {
            self.fields
                .insert(CPUS.to_vec(), cpus.to_string().into_bytes());
        }
    }
    /// The sources of the reports that hold `flags` of sadc -S, and of those that need none.
    fn sources(flags: u8) -> BTreeSet<&'static str> {
        let kept = |source: &&str| match group(source) {
            // Only the files of another program have it.
            _ if *source == "io" => false,
            0 => true,
            bit => flags & bit != 0,
        };
        let all = activity::ACTIVITIES.iter().flat_map(|a| a.sources).copied();
        all.filter(kept).collect()
    }
    pub fn sample(p: &Proc, time: u64, sources: &BTreeSet<&'static str>) -> Result<Self> {
        let mut rec = Self::new(time);
        rec.fields.insert(SYSTEM.to_vec(), live_system()?.join(&0));
        rec.place()?;
        for file in ["stat", "uptime"] {
            rec.fields.insert(file.as_bytes().to_vec(), p.read(file)?);
        }
        rec.count(p)?;
        for source in sources.iter().filter(|source| **source != "stat") {
            if let Some(data) = activity::gather(p, source) {
                rec.fields.insert(source.as_bytes().to_vec(), data);
            }
        }
        Ok(rec)
    }
    /// Keeps which system the record is of, how far its clock was ahead of UTC and in which
    /// zone, and how many processors it has.
    pub fn is_from(&mut self, system: &[u8], ahead: i64, zone: &[u8], cpus: u32) {
        let [ahead, cpus] = [ahead, cpus.into()].map(|n: i64| n.to_string().into_bytes());
        let about = [system.to_vec(), ahead, zone.to_vec(), cpus];
        for (key, value) in [SYSTEM, OFFSET, ZONE, CPUS].into_iter().zip(about) {
            self.fields.insert(key.to_vec(), value);
        }
    }
    /// Keeps the zone of the clock here.
    fn place(&mut self) -> Result<()> {
        self.fields.insert(OFFSET.to_vec(), offset(self.time)?);
        self.fields
            .insert(ZONE.to_vec(), stamp(self.time, "%Z")?.into());
        Ok(())
    }
    /// The short name of the time zone where the record was taken.
    pub fn zone(&self) -> Option<String> {
        String::from_utf8(self.fields.get(ZONE)?.clone()).ok()
    }
    /// How many seconds local time was ahead of UTC where the record was taken.
    pub fn offset(&self) -> Option<i64> {
        parse(self.fields.get(OFFSET)?).ok()
    }
    /// The seconds since boot, in the hundredths that proc(5) has.
    pub fn uptime(&self) -> Result<f64> {
        let time = parse::<f64>(words(self.get(b"uptime")).next().ok_or_else(invalid)?)?;
        if time.is_finite() && time > 0. {
            Ok((time * 100.).round() / 100.)
        } else {
            Err(invalid())
        }
    }
    /// The seconds since another reading, of the same boot.
    pub fn since(&self, old: &Self) -> Result<f64> {
        let hundredths = ((self.uptime()? - old.uptime()?) * 100.).round();
        Ok(hundredths.max(1.) / 100.)
    }
    pub fn write(&self, w: &mut impl Write) -> Result<()> {
        let mut data = self.time.to_le_bytes().to_vec();
        for (key, v) in &self.fields {
            if key.len() > 255 || v.len() > LIMIT {
                return Err(invalid());
            }
            data.push(key.len() as u8);
            data.extend_from_slice(&(v.len() as u32).to_le_bytes());
            data.extend_from_slice(key);
            data.extend_from_slice(v);
        }
        if data.len() > LIMIT {
            return Err(invalid());
        }
        w.write_all(&(data.len() as u32).to_le_bytes())?;
        w.write_all(&data)
    }
    pub fn read(r: &mut impl Read) -> Result<Option<Self>> {
        let mut size = [0; 4];
        if r.read(&mut size[..1])? == 0 {
            return Ok(None);
        }
        let torn = |e: io::Error| match e.kind() {
            io::ErrorKind::UnexpectedEof => io::Error::other(FileError::Torn),
            _ => e,
        };
        r.read_exact(&mut size[1..]).map_err(torn)?;
        let n = u32::from_le_bytes(size) as usize;
        if !(8..=LIMIT).contains(&n) {
            return Err(invalid());
        }
        let mut buf = vec![0; n];
        r.read_exact(&mut buf).map_err(torn)?;
        let mut s = &buf[..];
        let mut rec = Self::new(u64::from_le_bytes(take(&mut s)?));
        while !s.is_empty() {
            let k = take::<1>(&mut s)?[0] as usize;
            let v = u32::from_le_bytes(take(&mut s).map_err(|_| invalid())?) as usize;
            if k == 0 || k + v > s.len() {
                return Err(invalid());
            }
            if rec
                .fields
                .insert(s[..k].to_vec(), s[k..k + v].to_vec())
                .is_some()
            {
                return Err(invalid());
            }
            s = &s[k + v..]
        }
        // A sample has a time since boot, and every record a time that a clock can show.
        if !rec.is_restart() && !rec.fields.contains_key(b"comment".as_slice()) {
            rec.uptime()?;
        }
        export::at(rec.time, "%T")?;
        if sparse(rec.get(b"interrupts")) || !store::Sample::new(&rec, false).bounded() {
            return Err(invalid());
        }
        Ok(Some(rec))
    }
}
/// How many seconds local time is ahead of UTC, in decimal.
fn offset(time: u64) -> Result<Vec<u8>> {
    // Such as +0530.
    let text = stamp(time, "%z")?;
    let (sign, digits) = text.split_at(1);
    let n: i64 = parse(digits.as_bytes())?;
    let seconds = (n / 100 * 60 + n % 100) * 60;
    Ok(if sign == "-" { -seconds } else { seconds }
        .to_string()
        .into_bytes())
}
pub(super) fn dir() -> PathBuf {
    env::var_os("SA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/log/sysstat".into())
}
/// The clock here, `days` calendar days ago, in seconds that count as those of UTC do. A day
/// when the clocks change has not 24 hours.
pub(super) fn local(time: u64, days: u32) -> Result<u64> {
    let ahead = parse::<i64>(&offset(time)?)?;
    let local = time.checked_add_signed(ahead);
    local
        .and_then(|local| local.checked_sub(u64::from(days) * 86400))
        .ok_or_else(bad)
}
/// The daily file of a time of `local`.
pub(super) fn daily(dir: &Path, local: u64, long: bool) -> Result<PathBuf> {
    let day = export::at(local, if long { "%Y%m%d" } else { "%d" })?;
    Ok(dir.join(format!("sa{day}")))
}
/// The seconds from 1970 to the start of a day such as 20261231.
fn midnight(day: &[u8]) -> Option<u64> {
    let part = |range: std::ops::Range<usize>| parse::<i64>(day.get(range)?).ok();
    let (year, month, day) = (part(0..4)?, part(4..6)?, part(6..8)?);
    let whole = (1..=12).contains(&month) && (1..=31).contains(&day);
    let days = whole.then(|| sysstat::days(year, month, day))?;
    u64::try_from(days).ok()?.checked_mul(86400)
}
fn read_header(r: &mut impl Read) -> Result<([u8; 8], u8)> {
    if &take::<8>(r)? != MAGIC {
        return Err(invalid());
    }
    let day = take::<8>(r)?;
    let flags = take::<1>(r)?[0];
    if !day.iter().all(u8::is_ascii_digit) || flags > EVERY {
        return Err(invalid());
    }
    Ok((day, flags))
}
/// The records of a file, of this program or of sysstat.
pub(super) struct Samples {
    file: io::BufReader<fs::File>,
    other: Option<sysstat::Reader>,
    path: PathBuf,
    /// The sources that the samples of a file of this program are to have.
    pub sources: BTreeSet<&'static str>,
    /// The day that the start of such a file has, as the seconds to its midnight.
    day: u64,
}
impl Samples {
    pub fn open(path: &Path) -> Result<Self> {
        let file = fs::File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => failure(path, false),
            _ => e,
        })?;
        let mut samples = Self {
            file: io::BufReader::new(file),
            other: None,
            path: path.into(),
            sources: BTreeSet::new(),
            day: 0,
        };
        let file = &mut samples.file;
        let start = io::BufRead::fill_buf(file)?;
        if sysstat::begins(start) {
            if let Some((form, version)) = old::version(start) {
                return Err(io::Error::other(FileError::Old(path.into(), form, version)));
            }
            let reader = sysstat::Reader::new(file);
            samples.other = Some(reader.map_err(|e| match e.kind() {
                io::ErrorKind::Other => io::Error::other(format!("{}: {e}", path.display())),
                _ => failure(path, true),
            })?);
        } else {
            let (day, flags) = read_header(file).map_err(|_| failure(path, true))?;
            samples.sources = Record::sources(flags);
            samples.day = midnight(&day).ok_or_else(|| failure(path, true))?;
        }
        Ok(samples)
    }
    /// What sadf -H says of the file before and after its host and its time, and a record of
    /// its start if it has one.
    pub fn about(&self) -> ([String; 2], Option<Record>) {
        if let Some(other) = &self.other {
            return (other.about(&self.path), Some(other.start()));
        }
        let path = self.path.display();
        let start = format!(
            "System activity data file: {path}\nFile created by sar/sadc from Wonderland\n"
        );
        let mut end = String::from("List of reports:\n");
        for activity in activity::ACTIVITIES {
            if activity
                .sources
                .iter()
                .any(|source| self.sources.contains(source))
            {
                end += &format!("{:<9} {}\n", activity.option, activity.kind);
            }
        }
        ([start, end], None)
    }
    /// What sadf -r -O debug says of a report: how many items the sample has of it, and how
    /// many the file.
    pub fn composition(&self, kind: &str, now: &store::Sample) -> String {
        let of = if kind == "swap" { "memory" } else { kind };
        let (items, parts) = now.items(of);
        let here = items.len() / parts;
        let there = self.other.as_ref().and_then(|other| other.count(of));
        let there = there.unwrap_or(here);
        let most = here.max(there);
        let name = sysstat::name(of);
        format!("# name; {name}; nr_curr; {here}; nr_alloc; {most}; nr_ini; {there}")
    }
    pub fn read(&mut self) -> Result<Option<Record>> {
        let Some(other) = &mut self.other else {
            return Record::read(&mut self.file);
        };
        let record = other.read(&mut self.file);
        record.map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => io::Error::other(FileError::Torn),
            _ => e,
        })
    }
    /// Whether the file has one of the reports, where `first` is what its first sample has.
    pub fn have(&self, first: &BTreeSet<Vec<u8>>, list: &[&activity::Activity]) -> Result<bool> {
        if let Some(other) = &self.other {
            return Ok(list.iter().any(|activity| other.has(activity.kind)));
        }
        let sources = || list.iter().flat_map(|activity| activity.sources);
        if sources().any(|source| first.contains(source.as_bytes())) {
            return Ok(true);
        }
        // What the first sample lacks can come later, as when the kernel loads a module.
        let mut again = Self::open(&self.path)?;
        // Damage is for the report to tell of.
        while let Some(r) = again.read().unwrap_or(None) {
            if sources().any(|source| r.fields.contains_key(source.as_bytes())) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Whether the samples can have a report. In a file of sysstat two reports can be from
    /// one source, and each is there or not, whatever the other is.
    pub fn may_have(&self, activity: &activity::Activity) -> bool {
        let other = self.other.as_ref();
        other.is_none_or(|other| other.has(activity.kind))
    }
    /// Those of the reports that the file has in a form that is not known.
    pub fn unknown(&self, list: &[&activity::Activity]) -> Vec<&'static str> {
        let unknown = self.other.iter().flat_map(sysstat::Reader::unknown);
        let asked = |kind: &&str| list.iter().any(|activity| activity.kind == *kind);
        unknown.copied().filter(asked).collect()
    }
}
/// Writes a file in the form of now, where its form is another. Files of the older versions of
/// sysstat change, and so do ours, which only have what sysstat has a place for.
pub(super) fn convert(path: &Path, hertz: u64, w: &mut impl Write) -> Result<bool> {
    let failed = |e: io::Error| match e.kind() {
        io::ErrorKind::UnexpectedEof => io::Error::other(FileError::Torn),
        io::ErrorKind::InvalidData => failure(path, true),
        _ => e,
    };
    let file = Samples::open(path);
    let error = file.as_ref().err().and_then(FileError::of);
    if let Some(FileError::Old(..)) = error {
        let mut file = io::BufReader::new(fs::File::open(path)?);
        return old::convert(&mut file, hertz, w)
            .map_err(failed)
            .map(|_| true);
    }
    let mut file = file?;
    if file.other.is_some() {
        return Ok(false);
    }
    // The first sample says which reports there are, and it can follow other records.
    let mut first = vec![];
    let is_sample = |rec: &Record| rec.fields.contains_key(b"stat".as_slice());
    while !first.last().is_some_and(is_sample) {
        match file.read().map_err(failed)? {
            Some(rec) => first.push(rec),
            None => break,
        }
    }
    let Some((sample, before)) = first.split_last_mut().filter(|(last, _)| is_sample(last)) else {
        return Err(io::Error::other("the file has no sample to convert"));
    };
    if !store::fits(sample) {
        let why = "the file is not from Linux, whose counters the form of sysstat has";
        return Err(io::Error::other(why));
    }
    // Older comments and restarts do not say which system they are from.
    let known = sample.clone();
    for rec in before.iter_mut() {
        rec.complete(&known, known.cpus());
    }
    let partitions = file.sources.contains("filesystems");
    let table = store::Table::new(sample, &every(), partitions);
    w.write_all(&table.start(before.first().unwrap_or(sample), sample, file.day)?)?;
    for rec in &first {
        w.write_all(&table.record(rec, partitions)?)?;
    }
    while let Some(mut rec) = file.read().map_err(failed)? {
        rec.complete(&known, known.cpus());
        w.write_all(&table.record(&rec, partitions)?)?;
    }
    Ok(true)
}
fn write_header(w: &mut impl Write, date: &str, flags: u8) -> Result<()> {
    w.write_all(MAGIC)?;
    w.write_all(date.as_bytes())?;
    w.write_all(&[flags])
}
/// The group of sadc -S that a source belongs to, or 0 if every sample has it.
fn group(source: &str) -> u8 {
    match source {
        "diskstats" | "physical" | "fc" => DISK,
        "interrupts" => INT,
        "net/snmp" => SNMP,
        "net/snmp6" | "net/sockstat6" => IPV6,
        "mhz" | "freq" | "fan" | "temp" | "in" | "battery" | "usb" => POWER,
        "filesystems" => VOLUMES,
        _ => 0,
    }
}
/// The group of sadc -S that a report belongs to, or 0 if every file has it.
fn group_of(activity: &activity::Activity) -> u8 {
    match activity.kind {
        // The sum of what the disks did is not about each of them.
        "io" => 0,
        _ => {
            let sources = activity.sources.iter();
            sources.fold(0, |all, source| all | group(source))
        }
    }
}
fn every() -> BTreeSet<&'static str> {
    activity::ACTIVITIES.iter().map(|a| a.kind).collect()
}
/// The sources of these reports, but for what only the files of another program have.
pub(super) fn sources(kinds: &BTreeSet<&'static str>) -> BTreeSet<&'static str> {
    let list = activity::ACTIVITIES.iter();
    let list = list.filter(|a| kinds.contains(a.kind));
    list.flat_map(|a| a.sources)
        .copied()
        .filter(|source| *source != "io")
        .collect()
}
/// What sadc -S asks for.
pub(super) struct Wanted {
    /// Its groups.
    pub flags: u8,
    /// All reports, those among them that every file has.
    pub kinds: BTreeSet<&'static str>,
}
impl Wanted {
    pub fn new(o: &Args) -> Result<Self> {
        let mut flags = 0;
        let mut single = BTreeSet::new();
        if let Some(keys) = o.value(b'S') {
            if keys.is_empty() {
                return Err(bad());
            }
            for key in keys.split(|&x| x == b',').filter(|key| !key.is_empty()) {
                flags |= match key {
                    b"ALL" => EVERY - VOLUMES,
                    b"XALL" => EVERY,
                    b"DISK" => DISK,
                    b"XDISK" => DISK | VOLUMES,
                    b"POWER" => POWER,
                    b"INT" => INT,
                    b"SNMP" => SNMP,
                    b"IPV6" => IPV6,
                    // A single report, by the name that the original has for it.
                    name => {
                        single.insert(sysstat::kind(name).ok_or_else(bad)?);
                        0
                    }
                };
            }
        }
        let list = activity::ACTIVITIES.iter();
        let mut kinds: BTreeSet<_> = list
            .clone()
            .filter(|a| group_of(a) == 0 || group_of(a) & flags != 0)
            .map(|a| a.kind)
            .collect();
        // Our own form has only groups.
        let named = list.filter(|a| single.contains(a.kind));
        flags |= named.fold(0, |all, a| all | group_of(a));
        kinds.extend(single);
        Ok(Self { flags, kinds })
    }
    pub fn everything() -> Self {
        Self {
            flags: EVERY,
            kinds: every(),
        }
    }
    /// Whether the partitions are among the disks.
    fn partitions(&self) -> bool {
        self.flags & VOLUMES != 0
    }
}
/// The form of a file, with what its samples have.
pub(super) enum Form {
    /// Ours, with the groups of sadc -S.
    Own(u8),
    /// That of sysstat.
    Shared(store::Table),
}
impl Form {
    /// The form of a new file, and its start. `sample` says what the system counts where the
    /// file does not begin with one.
    fn new(
        rec: &Record,
        sample: Option<&Record>,
        wanted: &Wanted,
        local: u64,
    ) -> Result<(Self, Vec<u8>)> {
        let sample = sample.unwrap_or(rec);
        if !store::fits(sample) {
            let mut start = vec![];
            write_header(&mut start, &export::at(local, "%Y%m%d")?, wanted.flags)?;
            return Ok((Self::Own(wanted.flags), start));
        }
        let table = store::Table::new(sample, &wanted.kinds, wanted.partitions());
        let start = table.start(rec, sample, local)?;
        Ok((Self::Shared(table), start))
    }
    /// The form of a file that is there, with the machine that it is of. `daily` is the time of
    /// a daily file, whose name comes again with another month: there is no form where the file
    /// is of an older one, whatever its own is.
    pub fn read(
        file: &mut impl Read,
        path: &Path,
        daily: Option<u64>,
    ) -> Result<Option<(Self, Option<System>)>> {
        let mut file = io::BufReader::new(file);
        let start = io::BufRead::fill_buf(&mut file)?;
        // A collector of sysstat gives the file of yesterday the day on which it begins it.
        let days = daily.map(|local| [local, local.saturating_add(86400)]);
        let days = days.map(|days| days.map(|local| export::at(local, "%Y%m%d")));
        let past = |date: &str| {
            days.as_ref().is_some_and(|[day, next]| {
                let same = day.as_ref().is_ok_and(|day| day[..6] == date[..6]);
                !same && next.as_ref().ok().is_none_or(|next| next != date)
            })
        };
        if let Some((form, version)) = old::version(start).filter(|_| sysstat::begins(start)) {
            if old::date(start).is_some_and(|date| past(&date)) {
                return Ok(None);
            }
            return Err(io::Error::other(FileError::Old(path.into(), form, version)));
        }
        if !sysstat::begins(start) {
            let (day, flags) = read_header(&mut file)?;
            if past(&String::from_utf8_lossy(&day)) {
                return Ok(None);
            }
            // Damage is for what follows to tell of.
            let first = Record::read(&mut file).unwrap_or(None);
            let system = first.and_then(|record| record.system());
            return Ok(Some((Self::Own(flags), system)));
        }
        let reader = sysstat::Reader::new(&mut file)?;
        if past(&reader.date) {
            return Ok(None);
        }
        let system = reader.start().system();
        let table = reader.reports().and_then(store::Table::of);
        let table = table.ok_or_else(|| io::Error::other(FileError::Fixed(path.into())))?;
        Ok(Some((Self::Shared(table), system)))
    }
    /// The sources that a sample for it needs.
    fn sources(&self) -> BTreeSet<&'static str> {
        match self {
            Self::Own(flags) => Record::sources(*flags),
            Self::Shared(table) => sources(&table.kinds()),
        }
    }
    pub fn record(&self, rec: &Record, wanted: &Wanted) -> Result<Vec<u8>> {
        match self {
            Self::Shared(table) => table.record(rec, wanted.partitions()),
            Self::Own(flags) => {
                // The first sample was taken before the form was known.
                let mut rec = rec.clone();
                let own = Record::sources(*flags);
                let all = sources(&every());
                let more: Vec<_> = all.difference(&own).collect();
                rec.fields
                    .retain(|name, _| !more.iter().any(|source| source.as_bytes() == name));
                let mut bytes = vec![];
                rec.write(&mut bytes)?;
                Ok(bytes)
            }
        }
    }
}
/// Whether a file ends within its own start, so that it has no record.
fn begun(file: &mut fs::File) -> Result<bool> {
    file.rewind()?;
    let mut start = vec![];
    file.take(store::START).read_to_end(&mut start)?;
    let form = [&sysstat::MAGIC[..], &sysstat::FORMAT.to_le_bytes()].concat();
    let same = |form: &[u8]| form.iter().zip(&start).all(|(a, b)| a == b);
    let short = |whole: u64| (start.len() as u64) < whole;
    if same(&form) {
        let whole = |start: &[u8]| {
            let size = sysstat::u32_at(start, 8).into();
            let reports = u64::from(sysstat::u32_at(start, 76 + 20));
            short(76u64.saturating_add(size).saturating_add(36 * reports))
        };
        return Ok(short(store::START) && (short(100) || whole(&start)));
    }
    Ok(same(MAGIC) && short(17))
}
/// Where the names of a system have those that make it another machine. A new kernel has
/// another release, processors come and go, and a machine can get another host name.
const MACHINE: [usize; 2] = [0, 3];
const HOST: [usize; 1] = [1];
/// Whether a file has other names than a record at some of these places.
fn differs(file: &System, record: &Record, places: &[usize]) -> bool {
    // A file of sysstat has room for so much of a name.
    let short = |name: &[u8]| name[..name.len().min(64)].to_vec();
    let record = record.system();
    record.is_some_and(|here| places.iter().any(|&n| short(&here[n]) != short(&file[n])))
}
/// Adds a record to a file. `build` takes it, with the sources that it is given. For a new
/// file it also says what the system counts, if the record does not.
pub(super) fn append(
    path: &Path,
    daily: bool,
    local: u64,
    o: &Args,
    wanted: &Wanted,
    known: &mut Known,
    build: impl Fn(&BTreeSet<&'static str>, bool) -> Result<(Record, Option<Record>)>,
) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    // A file that keeps its place from the samples of today, unless it may be taken away.
    let refused = |e: io::Error| match () {
        _ if o.has(b'F') => Ok(None),
        _ if daily => Err(io::Error::other(FileError::Blocked(path.into(), e.into()))),
        _ => Err(e),
    };
    // The form of the file, unless it is to begin again.
    let begin = |file: &mut fs::File| {
        if file.metadata()?.len() == 0 || begun(file)? {
            return Ok(None);
        }
        file.rewind()?;
        match Form::read(file, path, daily.then_some(local)) {
            Ok(form) => Ok(form),
            Err(e) if e.kind() == io::ErrorKind::Other => refused(e),
            Err(_) => refused(failure(path, true)),
        }
    };
    // Only who holds the lock writes, cuts, or begins the file anew. So a part of a record is
    // one that nobody goes on with.
    let since = Instant::now();
    while let Err(e) = bu_sys::lock_exclusive(file.as_fd()) {
        if o.has(b'L') {
            return Err(e);
        }
        if e.kind() != io::ErrorKind::WouldBlock {
            let text = format!("{}: cannot lock the file: {e}", path.display());
            return Err(io::Error::new(e.kind(), text));
        }
        if since.elapsed() >= WAIT {
            return Err(io::Error::other(FileError::Busy(path.into())));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut anew = false;
    let (replace, bytes) = loop {
        let before = file.metadata()?.len();
        let mut there = begin(&mut file)?.filter(|_| !anew);
        if there.is_some() {
            if let Err(e) = mend(&mut file, path, known) {
                match FileError::of(&e) {
                    Some(FileError::Invalid(_)) => there = refused(e)?,
                    _ => return Err(e),
                }
            }
        }
        if let Some((form, system)) = there {
            let (rec, _) = build(&form.sources(), false)?;
            if let Some(system) = system {
                let [os, host, _, machine] = system
                    .each_ref()
                    .map(|name| String::from_utf8_lossy(&clean(name)).into_owned());
                if differs(&system, &rec, &MACHINE) {
                    let system = [host, os, machine].join(", ");
                    let error = FileError::Elsewhere(path.into(), system);
                    refused(io::Error::other(error))?;
                    anew = true;
                    continue;
                }
                if differs(&system, &rec, &HOST) && !known.renamed {
                    known.renamed = true;
                    let path = path.display();
                    bu_sys::eprintln!(
                        "{path}: the file has the old host name {host}, and samples are still \
                         added to it"
                    );
                }
            }
            // Such a file has no way to say that another system has no count.
            if matches!(form, Form::Shared(_)) && !store::fits(&rec) {
                return Err(io::Error::other(FileError::Fixed(path.into())));
            }
            let bytes = form.record(&rec, wanted).map_err(|e| match e.kind() {
                io::ErrorKind::InvalidData => io::Error::other(FileError::Fixed(path.into())),
                _ => e,
            })?;
            break (false, bytes);
        }
        let (rec, sample) = build(&sources(&wanted.kinds), true)?;
        // A program that asks for no lock may have begun the file meanwhile.
        if file.metadata()?.len() == before {
            let (form, mut bytes) = Form::new(&rec, sample.as_ref(), wanted, local)?;
            bytes.extend(form.record(&rec, wanted)?);
            break (true, bytes);
        }
    };
    if replace {
        if file.metadata()?.len() > 0 && begun(&mut file)? {
            let path = path.display();
            bu_sys::eprintln!("{path}: the file ends within its start, and begins anew");
        }
        file.set_len(0)?;
        *known = Known::default();
    }
    let start = file.metadata()?.len();
    let mut done = 0;
    while done < bytes.len() {
        let e = match file.write(&bytes[done..]) {
            Ok(0) => io::ErrorKind::WriteZero.into(),
            Ok(n) => {
                done += n;
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => e,
        };
        // A part of a record, such as a full disk leaves, would hide all that follow it. If a
        // program that asks for no lock has written meanwhile, the end is not ours to cut.
        if done > 0 && file.metadata()?.len() == start + done as u64 {
            file.set_len(start)?;
        }
        return Err(e);
    }
    if o.has(b'f') {
        file.sync_data()?
    }
    Ok(())
}
/// sadc(8). sa1 gives the folder of the daily files, and whether the file is that of yesterday.
pub(super) fn collect(o: &Args, daily: Option<(PathBuf, bool)>, w: &mut impl Write) -> Result<()> {
    if o.operands.len() > usize::from(daily.is_none())
        || (!o.numbers.is_empty() && o.interval() == 0)
    {
        return Err(bad());
    }
    let wanted = Wanted::new(o)?;
    let mut form = None;
    let yesterday = daily.as_ref().is_some_and(|(_, yesterday)| *yesterday);
    let mut is_daily = daily.is_some();
    let dest = daily.map(|(dir, _)| dir).or_else(|| {
        let name = o.operands.first()?;
        is_daily = name == "-" || Path::new(name).is_dir();
        Some(if name == "-" {
            dir()
        } else {
            PathBuf::from(name)
        })
    });
    let marker = o.numbers.is_empty();
    let mut known = Known::default();
    for i in 0..o.count() {
        if i > 0 {
            wait(o.interval())?
        }
        let now = seconds()?;
        let day = local(now, yesterday.into())?;
        let build = |sources: &_, first: bool| {
            let sample = || Record::sample(&root(), now, sources);
            if !marker {
                return Ok((sample()?, None));
            }
            // A file may begin with a comment, which then says whose file it is.
            let mut rec = Record::restart(now)?;
            if let Some(v) = o.value(b'C') {
                rec.fields.insert(b"comment".to_vec(), v.to_vec());
            }
            Ok((rec, first.then(sample).transpose()?))
        };
        if let Some(ref dst) = dest {
            let path = if is_daily {
                self::daily(dst, day, o.has(b'D'))?
            } else {
                dst.clone()
            };
            if let Err(e) = append(&path, is_daily, day, o, &wanted, &mut known, build) {
                let left_out = o.has(b'L')
                    && !marker
                    && e.kind() == io::ErrorKind::WouldBlock
                    && path.metadata()?.len() > 17;
                // The next sample may find the file free.
                let goes_on = i + 1 < o.count() && FileError::busy(&e);
                if !left_out && !goes_on {
                    return Err(e);
                }
            }
        } else {
            let need = match &form {
                Some(form) => Form::sources(form),
                None => sources(&wanted.kinds),
            };
            let (rec, sample) = build(&need, form.is_none())?;
            if form.is_none() {
                let (new, start) = Form::new(&rec, sample.as_ref(), &wanted, day)?;
                w.write_all(&start)?;
                form = Some(new);
            }
            if let Some(form) = &form {
                w.write_all(&form.record(&rec, &wanted)?)?;
            }
            w.flush()?
        }
    }
    Ok(())
}
