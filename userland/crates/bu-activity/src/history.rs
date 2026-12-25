//! Local binary stream. Header records the daily date and optional activities.
//! Each sample is length-delimited, including paths and comments.
use super::*;
use args::Args;
use std::{fmt, fs::OpenOptions, io::Read, os::fd::AsFd};
const MAGIC: &[u8; 8] = b"BUSA\x01\0\0\0";
const LIMIT: usize = 16 * 1024 * 1024;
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
}
impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("activity file error")
    }
}
impl std::error::Error for FileError {}
impl FileError {
    pub(super) fn print(&self) -> ExitCode {
        let (start, path, end, status) = match self {
            Self::Missing(path) => ("Cannot open ", Some(path), ": No such file or directory", 2),
            Self::Invalid(path) => ("Invalid system activity file: ", Some(path), "", 3),
            Self::Torn => ("End of system activity file unexpected", None, "", 2),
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
    }
    pub fn new(time: u64) -> Self {
        Self {
            time,
            fields: BTreeMap::new(),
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
        let stat = match root().read("stat") {
            Ok(stat) => stat,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(rec),
            Err(e) => return Err(e),
        };
        let cpus = lines(&stat)
            .filter(|l| l.starts_with(b"cpu"))
            .count()
            .saturating_sub(1);
        rec.fields
            .insert(CPUS.to_vec(), cpus.to_string().into_bytes());
        Ok(rec)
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
        let kept = |source: &&str| {
            let bit = match *source {
                "diskstats" | "physical" => DISK,
                "interrupts" => INT,
                "net/snmp" => SNMP,
                "net/snmp6" | "net/sockstat6" => IPV6,
                "mhz" | "freq" | "fan" | "temp" | "in" | "battery" | "usb" => POWER,
                "filesystems" => VOLUMES,
                _ => return true,
            };
            flags & bit != 0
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
        for source in sources.iter().filter(|source| **source != "stat") {
            if let Some(data) = activity::gather(p, source) {
                rec.fields.insert(source.as_bytes().to_vec(), data);
            }
        }
        Ok(rec)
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
        if sparse(rec.get(b"interrupts")) {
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
pub(super) fn daily(dir: &Path, t: u64, long: bool) -> Result<PathBuf> {
    Ok(dir.join(format!(
        "sa{}",
        stamp(t, if long { "%Y%m%d" } else { "%d" })?
    )))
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
pub(super) fn open(path: &Path) -> Result<fs::File> {
    let mut f = fs::File::open(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            failure(path, false)
        } else {
            e
        }
    })?;
    read_header(&mut f).map_err(|_| failure(path, true))?;
    Ok(f)
}
fn write_header(w: &mut impl Write, date: &str, flags: u8) -> Result<()> {
    w.write_all(MAGIC)?;
    w.write_all(date.as_bytes())?;
    w.write_all(&[flags])
}
fn metrics(o: &Args) -> Result<u8> {
    let mut flags = 0;
    if let Some(keys) = o.value(b'S') {
        for key in keys.split(|&x| x == b',') {
            flags |= match key {
                b"ALL" => EVERY - VOLUMES,
                b"XALL" => EVERY,
                b"DISK" => DISK,
                b"XDISK" => DISK | VOLUMES,
                b"POWER" => POWER,
                b"INT" => INT,
                b"SNMP" => SNMP,
                b"IPV6" => IPV6,
                _ => return Err(bad()),
            };
        }
    }
    Ok(flags)
}
pub(super) fn append(
    path: &Path,
    daily: bool,
    date: u64,
    o: &Args,
    mut flags: u8,
    build: impl FnOnce(u8) -> Result<Record>,
) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    if o.has(b'L') {
        bu_sys::lock_exclusive(file.as_fd())?
    }
    let day = stamp(date, "%Y%m%d")?;
    let mut replace = file.metadata()?.len() == 0;
    if !replace {
        match read_header(&mut file) {
            Ok((prev, _)) if daily && prev[..6] != day.as_bytes()[..6] => replace = true,
            Ok((_, saved)) => flags = saved,
            Err(_) if o.has(b'F') => replace = true,
            Err(_) => return Err(failure(path, true)),
        }
    }
    let rec = build(flags)?;
    let mut bytes = vec![];
    if replace {
        write_header(&mut bytes, &day, flags)?
    }
    rec.write(&mut bytes)?;
    if replace {
        file.set_len(0)?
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
        // A part of a record, such as a full disk leaves, would hide all that follow it. If
        // another program has written meanwhile, the end is not ours to cut.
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
pub(super) fn collect(name: &str, o: &Args, w: &mut impl Write) -> Result<()> {
    let wrapper = name == "sa1";
    if o.operands.len() > usize::from(!wrapper)
        || (!o.numbers.is_empty() && o.interval() == 0)
        || [b'b', b's', b'r'].iter().filter(|&&f| o.has(f)).count() > 1
    {
        return Err(bad());
    }
    // The first cron invocation can be a boot marker. Select disk counters
    // then, since the header controls every subsequent append that day.
    let flags = if wrapper && !o.has(b'S') {
        DISK
    } else {
        metrics(o)?
    };
    let dest = if wrapper {
        Some(dir())
    } else {
        o.operands
            .first()
            .map(|v| if v == "-" { dir() } else { PathBuf::from(v) })
    };
    let is_daily = wrapper
        || o.operands.first().is_some_and(|s| s == "-")
        || dest.as_ref().is_some_and(|p| p.is_dir());
    let marker = o.numbers.is_empty() && (!wrapper || o.has(b'b') || o.has(b's') || o.has(b'C'));
    for i in 0..o.count() {
        if i > 0 {
            wait(o.interval())?
        }
        let now = seconds()?;
        let date = if o.has(b'r') {
            now.saturating_sub(86400)
        } else {
            now
        };
        let build = |bits| {
            if !marker {
                return Record::sample(&root(), now, &Record::sources(bits));
            }
            let Some(v) = o
                .value(b'C')
                .or_else(|| o.has(b's').then_some(b"Sleep mode".as_slice()))
            else {
                return Record::restart(now);
            };
            // A file may begin with a comment, which then says whose file it is.
            let mut rec = Record::restart(now)?;
            rec.fields.insert(b"comment".to_vec(), v.to_vec());
            Ok(rec)
        };
        if let Some(ref dst) = dest {
            let path = if is_daily {
                daily(dst, date, o.has(b'D'))?
            } else {
                dst.clone()
            };
            if let Err(e) = append(&path, is_daily, date, o, flags, build) {
                if !(o.has(b'L')
                    && !marker
                    && e.kind() == io::ErrorKind::WouldBlock
                    && path.metadata()?.len() > 17)
                {
                    return Err(e);
                }
            }
        } else {
            if i == 0 {
                write_header(w, &stamp(date, "%Y%m%d")?, flags)?
            }
            build(flags)?.write(w)?;
            w.flush()?
        }
    }
    Ok(())
}
