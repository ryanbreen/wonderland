//! utmp(5) files are fixed-width byte records. The time and session
//! widths differ between the arm64 ABI and the x86 compatibility ABI.
#![forbid(unsafe_code)]
use std::{
    cmp::Ordering,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, PermissionsExt},
        },
    },
    path::Path,
    time::{Duration, Instant},
};

pub mod cli;
pub mod logind;
pub mod message;
pub mod session;
pub const LIVE: &str = "/run/utmp";
pub const HISTORY: &str = "/var/log/wtmp";
/// Where `log` finds the history of this system.
pub const LOG: &str = if cfg!(target_os = "freebsd") { "/var/log/utx.log" } else { HISTORY };
pub const FAILED: &str = "/var/log/btmp";
pub const LASTLOG: &str = "/var/log/lastlog";
pub const RUN_LEVEL: i16 = 1;
pub const BOOT: i16 = 2;
pub const NEW_TIME: i16 = 3;
pub const OLD_TIME: i16 = 4;
pub const INIT: i16 = 5;
pub const LOGIN: i16 = 6;
pub const USER: i16 = 7;
pub const DEAD: i16 = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Compat,
    Wide,
}
impl Layout {
    pub fn native() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Wide
        } else {
            Self::Compat
        }
    }
    pub fn size(self) -> usize {
        match self {
            Self::Compat => 384,
            Self::Wide => 400,
        }
    }
    fn word(self) -> usize {
        match self {
            Self::Compat => 4,
            Self::Wide => 8,
        }
    }
    // The smallest block containing whole records of both widths.
    pub const BLOCK: usize = 9600;

    pub fn for_file(file: &mut File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        match (len.is_multiple_of(384), len.is_multiple_of(400)) {
            (true, false) => Ok(Self::Compat),
            (false, true) => Ok(Self::Wide),
            (true, true) if len == 0 => Ok(Self::native()),
            (true, true) => {
                let mut sample = [0; Self::BLOCK];
                file.read_exact(&mut sample)?;
                file.rewind()?;
                Self::detect(&sample)
            }
            _ => Err(invalid()),
        }
    }
    pub fn detect(data: &[u8]) -> io::Result<Self> {
        let mut choices = [
            Self::native(),
            if Self::native() == Self::Wide {
                Self::Compat
            } else {
                Self::Wide
            },
        ];
        // At common multiples prefer the stride whose type fields are plausible.
        choices.sort_by_key(|layout| {
            data.chunks_exact(layout.size())
                .filter(|r| r[0] > 9 || r[1] != 0)
                .count()
        });
        choices
            .into_iter()
            .find(|l| data.len().is_multiple_of(l.size()))
            .ok_or_else(invalid)
    }
    /// The width to read a log at, which can end within a record.
    pub fn of_log(file: &mut File) -> io::Result<Self> {
        let mut sample = Vec::new();
        file.take(Self::BLOCK as u64).read_to_end(&mut sample)?;
        file.rewind()?;
        Ok(Self::guess(&sample))
    }
    /// The width to read any data at, a file with a partial record at its end
    /// included: the one at which more records begin with a type utmp(5)
    /// names. The length decides only between equals, since a partial record
    /// can bring it to a multiple of the other width.
    pub fn guess(data: &[u8]) -> Self {
        let typed = |layout: Self| {
            data.chunks(layout.size())
                .filter(|r| matches!(r, [1..=9, 0, ..]))
                .count()
        };
        match typed(Self::Wide).cmp(&typed(Self::Compat)) {
            Ordering::Greater => Self::Wide,
            Ordering::Less => Self::Compat,
            Ordering::Equal => Self::detect(data).unwrap_or(Self::native()),
        }
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid login record")
}
fn field(data: &[u8]) -> Vec<u8> {
    data.split(|&b| b == 0).next().unwrap_or_default().to_vec()
}
fn put(dst: &mut [u8], src: &[u8]) -> io::Result<()> {
    dst.get_mut(..src.len())
        .ok_or_else(invalid)?
        .copy_from_slice(src);
    Ok(())
}
fn word(b: &[u8]) -> i64 {
    if b.len() == 4 {
        i32::from_le_bytes(b.try_into().unwrap()).into()
    } else {
        i64::from_le_bytes(b.try_into().unwrap())
    }
}
fn store_word(b: &mut [u8], n: i64) -> io::Result<()> {
    if b.len() == 4 {
        put(b, &i32::try_from(n).map_err(|_| invalid())?.to_le_bytes())
    } else {
        put(b, &n.to_le_bytes())
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: i16,
    pub pid: i32,
    pub line: Vec<u8>,
    pub id: [u8; 4],
    pub user: Vec<u8>,
    pub host: Vec<u8>,
    pub termination: i16,
    pub exit: i16,
    pub session: i64,
    pub seconds: i64,
    pub micros: i64,
    pub address: [u8; 16],
}
impl Record {
    pub fn decode(b: &[u8], layout: Layout) -> Self {
        let w = layout.word();
        let addr = 336 + 3 * w;
        Self {
            kind: i16::from_le_bytes(b[..2].try_into().unwrap()),
            pid: i32::from_le_bytes(b[4..8].try_into().unwrap()),
            line: field(&b[8..40]),
            id: b[40..44].try_into().unwrap(),
            user: field(&b[44..76]),
            host: field(&b[76..332]),
            termination: i16::from_le_bytes(b[332..334].try_into().unwrap()),
            exit: i16::from_le_bytes(b[334..336].try_into().unwrap()),
            session: word(&b[336..336 + w]),
            seconds: word(&b[336 + w..336 + 2 * w]),
            micros: word(&b[336 + 2 * w..addr]),
            address: b[addr..addr + 16].try_into().unwrap(),
        }
    }
    pub fn encode(&self, layout: Layout) -> io::Result<Vec<u8>> {
        let mut b = vec![0; layout.size()];
        put(&mut b, &self.kind.to_le_bytes())?;
        put(&mut b[4..], &self.pid.to_le_bytes())?;
        put(&mut b[8..40], &self.line)?;
        put(&mut b[40..44], &self.id)?;
        put(&mut b[44..76], &self.user)?;
        put(&mut b[76..332], &self.host)?;
        put(&mut b[332..], &self.termination.to_le_bytes())?;
        put(&mut b[334..], &self.exit.to_le_bytes())?;
        let w = layout.word();
        for (part, n) in b[336..]
            .chunks_exact_mut(w)
            .zip([self.session, self.seconds, self.micros])
        {
            store_word(part, n)?;
        }
        put(&mut b[336 + 3 * w..], &self.address)?;
        Ok(b)
    }
    pub fn active(&self) -> bool {
        self.kind == USER && !self.user.is_empty()
    }
    pub fn ip(&self) -> std::net::IpAddr {
        if self.address[4..].iter().all(|&x| x == 0) {
            std::net::Ipv4Addr::new(
                self.address[0],
                self.address[1],
                self.address[2],
                self.address[3],
            )
            .into()
        } else {
            self.address.into()
        }
    }
    pub fn tty(&self) -> Option<fs::Metadata> {
        let name = Path::new(OsStr::from_bytes(&self.line));
        if name.as_os_str().is_empty()
            || name
                .components()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
        {
            return None;
        }
        fs::metadata(Path::new("/dev").join(name)).ok()
    }
}
pub fn read(data: &[u8]) -> io::Result<Vec<Record>> {
    let layout = Layout::detect(data)?;
    Ok(data
        .chunks_exact(layout.size())
        .map(|b| Record::decode(b, layout))
        .collect())
}
/// The terminals of the sessions that a log of FreeBSD has begun and not ended, by their
/// identifiers. The end of a session can be in the next log.
pub type Terminals = std::collections::HashMap<Vec<u8>, Vec<u8>>;
/// A log of utmp(5) records.
pub struct Log {
    pub file: File,
    /// The records come from FreeBSD's log, and each has the identifier of its session.
    identified: bool,
}
impl Log {
    /// What the start of a session has in common with its end: the terminal, or the identifier
    /// of a session without one, behind a byte that no name of a terminal has.
    pub fn key(&self, record: &Record) -> Vec<u8> {
        if self.identified && record.line.is_empty() {
            return [&[0][..], &record.session.to_le_bytes()].concat();
        }
        record.line.clone()
    }
}
/// Open a log of utmp(5) records. FreeBSD has a form of its own for its log, utx.log, which only
/// getutxent(3) reads, so the records of a file with that name are written out in this one.
pub fn log(file: impl AsRef<Path>, terminals: &mut Terminals) -> io::Result<Log> {
    let file = file.as_ref();
    #[cfg(target_os = "freebsd")]
    if file.file_name().is_some_and(|name| name.as_bytes().starts_with(b"utx.log")) {
        use bu_sys::utmpx::{database, unnamed_file, Database};
        let path = std::ffi::CString::new(file.as_os_str().as_bytes())?;
        let mut text = Vec::new();
        for record in written_out(database(Database::Log, Some(&path))?, terminals) {
            text.extend(record.encode(Layout::Wide)?);
        }
        let mut out = unnamed_file()?;
        out.write_all(&text)?;
        out.rewind()?;
        return Ok(Log { file: out, identified: true });
    }
    let _ = terminals;
    Ok(Log { file: File::open(file)?, identified: false })
}
/// The end of a session has no terminal there, but the same mark as its start. A boot and a
/// shutdown have the names that Linux gives them.
#[cfg(target_os = "freebsd")]
fn written_out(rows: Vec<bu_sys::utmpx::Session>, terminals: &mut Terminals) -> Vec<Record> {
    let record = |row: bu_sys::utmpx::Session| {
        let (line, user) = match row.kind {
            BOOT => (b"~".to_vec(), b"reboot".to_vec()),
            RUN_LEVEL => (b"~".to_vec(), b"shutdown".to_vec()),
            DEAD => (terminals.remove(&row.id).unwrap_or_default(), Vec::new()),
            USER => {
                terminals.insert(row.id.clone(), row.line.clone());
                (row.line, row.user)
            }
            _ => (row.line, row.user),
        };
        Record {
            kind: row.kind,
            seconds: row.seconds,
            pid: row.pid,
            session: row.id.try_into().map_or(0, i64::from_le_bytes),
            address: address(&row.host),
            host: row.host,
            line,
            user,
            ..Default::default()
        }
    };
    rows.into_iter().map(record).collect()
}
/// The address that a host is named by, as utmp(5) writes it, or zeros for a name.
#[cfg(target_os = "freebsd")]
fn address(host: &[u8]) -> [u8; 16] {
    let mut address = [0; 16];
    // A link-local address can have its interface behind it.
    let host = host.split(|&b| b == b'%').next().unwrap_or_default();
    match std::str::from_utf8(host).ok().and_then(|host| host.parse().ok()) {
        Some(std::net::IpAddr::V4(ip)) => address[..4].copy_from_slice(&ip.octets()),
        Some(std::net::IpAddr::V6(ip)) => address = ip.octets(),
        None => {}
    }
    address
}

pub fn current(file: Option<&OsStr>) -> io::Result<Vec<Record>> {
    if let Some(path) = file {
        return read(&fs::read(path)?);
    }
    Ok(Live::read()?.records())
}

/// The login records of the running system.
#[derive(Default)]
struct Live {
    written: Vec<Record>,
    /// logind's sessions, where they are the source.
    sessions: Option<Vec<logind::Session>>,
    boot: Option<Record>,
}
impl Live {
    fn read() -> io::Result<Self> {
        #[cfg(any(target_os = "freebsd", target_os = "macos"))]
        return Ok(Self {
            written: bu_sys::utmpx::sessions()?
                .into_iter()
                .map(|s| Record {
                    kind: s.kind,
                    seconds: s.seconds,
                    pid: s.pid,
                    user: s.user,
                    line: s.line,
                    host: s.host,
                    ..Default::default()
                })
                .collect(),
            ..Self::default()
        });
        #[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
        {
            let written = match fs::read(LIVE) {
                Ok(b) => read(&b)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(e),
            };
            if cfg!(target_os = "linux") {
                Ok(Self::choose(written, || logind::read(Path::new(logind::SESSIONS)), logind::boot))
            } else {
                Ok(Self { written, ..Self::default() })
            }
        }
    }
    /// Whoever keeps utmp(5) records the boot in it: init, or a systemd that was built
    /// with utmp. Without that record, as on Debian 13, the kernel says when the system
    /// booted, and logind says who is logged in, if it is there.
    #[cfg_attr(any(target_os = "freebsd", target_os = "macos"), allow(dead_code))]
    fn choose(
        written: Vec<Record>,
        sessions: impl FnOnce() -> Option<Vec<logind::Session>>,
        boot: impl FnOnce() -> Option<Record>,
    ) -> Self {
        if written.iter().any(|r| r.kind == BOOT) {
            return Self { written, ..Self::default() };
        }
        Self { written, sessions: sessions(), boot: boot() }
    }
    fn records(self) -> Vec<Record> {
        let rows = match self.sessions {
            Some(found) => found.iter().flat_map(logind::Session::records).collect(),
            None => self.written,
        };
        self.boot.into_iter().chain(rows).collect()
    }
    fn logins(self) -> Logins {
        let records: Vec<_> = self
            .sessions
            .iter()
            .flatten()
            .filter(|s| s.login())
            .map(logind::Session::record)
            .collect();
        let all = self.sessions.iter().flatten().count();
        if !records.is_empty() {
            return Logins { records, registered: true, sessions: all };
        }
        let records: Vec<_> = self.written.into_iter().filter(Record::active).collect();
        Logins { registered: false, sessions: all.max(records.len()), records }
    }
}

/// The logins that w, uptime, and top count.
pub struct Logins {
    pub records: Vec<Record>,
    /// The records are logind's. Their process is the one that registered the session,
    /// which is not always on the terminal.
    pub registered: bool,
    /// Every session, those of login screens and service managers included, as agetty
    /// counts them.
    pub sessions: usize,
}
pub fn logins() -> io::Result<Logins> {
    Ok(Live::read()?.logins())
}
/// The database who and users list: the live one, without the sessions of logind whose
/// process is gone, or a named FILE read as the reference reads it in the pinned image.
/// The name /var/run/utmp stands for the live database, whether or not that file exists. A missing FILE (absent-file), a
/// directory (directory-file), and a FILE its caller cannot read
/// (unreadable-file) list no sessions. A FILE is read as whole records, so a
/// partial record at its end is dropped (partial-record) and a FILE shorter
/// than one record lists no sessions (short-file). Any other error reading FILE is
/// reported with its name.
pub fn listing(file: Option<&OsStr>) -> io::Result<Vec<Record>> {
    match file {
        Some(path) if cfg!(target_os = "linux") && path == "/var/run/utmp" => current(None),
        Some(path) => named(path, fs::read(path)),
        None => {
            let live = Live::read()?;
            let registered = live.sessions.is_some();
            let mut records = live.records();
            records.retain(|r| !registered || r.pid <= 0 || !gone(r.pid));
            Ok(records)
        }
    }
}
fn gone(pid: i32) -> bool {
    bu_sys::signal::kill(pid, 0)
        .is_err_and(|e| e.raw_os_error() == Some(bu_sys::errno::ESRCH))
}
fn named(path: &OsStr, data: io::Result<Vec<u8>>) -> io::Result<Vec<Record>> {
    use io::ErrorKind::{IsADirectory, NotFound, PermissionDenied};
    let data = match data {
        Ok(data) => data,
        Err(e) if matches!(e.kind(), NotFound | PermissionDenied | IsADirectory) => {
            return Ok(Vec::new());
        }
        Err(e) => {
            return Err(cli::fail(
                [path.as_bytes(), b": ", bu_diag::file_error(&e).as_bytes()].concat(),
            ));
        }
    };
    let layout = Layout::guess(&data);
    Ok(data
        .chunks_exact(layout.size())
        .map(|b| Record::decode(b, layout))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Debian 13's w and uptime count what utmp(5) holds when logind lists no login, and
    /// its who lists nothing then. A boot record says that somebody keeps utmp(5).
    #[test]
    fn utmp_is_the_source_where_somebody_keeps_it() {
        let row = |kind, user: &[u8]| Record { kind, user: user.to_vec(), ..Default::default() };
        let session = || {
            Some(vec![logind::Session::parse(b"USER=zoe\nCLASS=user\nTTY=tty2\nREALTIME=5000001\n")])
        };
        let boot = || Some(row(BOOT, b"reboot"));
        let names = |rows: Vec<Record>| rows.into_iter().map(|r| r.user).collect::<Vec<_>>();
        let kept = || vec![row(BOOT, b"reboot"), row(USER, b"ann")];
        assert_eq!(names(Live::choose(kept(), session, boot).records()), [b"reboot".as_slice(), b"ann"]);
        assert!(!Live::choose(kept(), session, boot).logins().registered);
        let stray = || vec![row(USER, b"ann")];
        assert_eq!(names(Live::choose(stray(), session, boot).records()), [b"reboot".as_slice(), b"zoe"]);
        let logins = Live::choose(stray(), session, boot).logins();
        assert!(logins.registered && logins.records[0].seconds == 5 && logins.records[0].micros == 1);
        assert_eq!(names(Live::choose(stray(), || Some(Vec::new()), boot).records()), [b"reboot"]);
        assert_eq!(names(Live::choose(stray(), || Some(Vec::new()), boot).logins().records), [b"ann"]);
        assert_eq!(names(Live::choose(stray(), || None, boot).records()), [b"reboot".as_slice(), b"ann"]);
    }

    fn user(name: &[u8]) -> Vec<u8> {
        Record {
            kind: USER,
            user: name.to_vec(),
            ..Default::default()
        }
        .encode(Layout::native())
        .unwrap()
    }

    #[test]
    fn named_file_keeps_whole_records_and_drops_a_partial_tail() {
        let mut data = user(b"zeta");
        data.push(0);
        let rows = named(OsStr::new("partial"), Ok(data)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user, b"zeta");
        assert!(named(OsStr::new("short"), Ok(vec![7])).unwrap().is_empty());
    }

    /// The log of a FreeBSD system, whose ends of sessions name no terminal.
    #[cfg(target_os = "freebsd")]
    #[test]
    fn an_end_has_the_terminal_of_its_start() {
        let row = |kind, id: &[u8], line: &[u8], user: &[u8]| bu_sys::utmpx::Session {
            kind,
            id: id.to_vec(),
            line: line.to_vec(),
            user: user.to_vec(),
            host: Vec::new(),
            seconds: 5,
            pid: 1,
        };
        let rows = vec![
            row(BOOT, b"", b"", b""),
            row(USER, b"a", b"pts/0", b"ann"),
            row(USER, b"b", b"ttyv0", b"zoe"),
            row(DEAD, b"a", b"", b""),
            row(RUN_LEVEL, b"", b"", b""),
        ];
        let lines: Vec<_> = written_out(rows, &mut Terminals::new()).into_iter().map(|r| (r.line, r.user)).collect();
        let expected = [("~", "reboot"), ("pts/0", "ann"), ("ttyv0", "zoe"), ("pts/0", ""), ("~", "shutdown")];
        assert_eq!(lines, expected.map(|(line, user)| (line.into(), user.into())));
    }

    /// A log goes on in the next one, and two sessions without a terminal stay apart.
    #[cfg(target_os = "freebsd")]
    #[test]
    fn a_session_is_known_by_its_mark() -> io::Result<()> {
        let row = |kind, id: &[u8; 8], line: &[u8], host: &[u8]| bu_sys::utmpx::Session {
            kind,
            id: id.to_vec(),
            line: line.to_vec(),
            user: b"ann".to_vec(),
            host: host.to_vec(),
            seconds: 5,
            pid: 1,
        };
        let mut terminals = Terminals::new();
        let mut keys = |rows| -> io::Result<Vec<_>> {
            let log = Log { file: File::open("/dev/null")?, identified: true };
            Ok(written_out(rows, &mut terminals).iter().map(|r| (log.key(r), r.ip().to_string())).collect())
        };
        let first = keys(vec![
            row(USER, b"pts/0\0\0\0", b"pts/0", b"192.0.2.7"),
            row(USER, b"ftp1\0\0\0\0", b"", b"2001:db8::7"),
            row(USER, b"ftp2\0\0\0\0", b"", b"fe80::7%em0"),
            row(USER, b"ftp3\0\0\0\0", b"", b"host.example"),
        ])?;
        let next = keys(vec![
            row(DEAD, b"ftp2\0\0\0\0", b"", b""),
            row(DEAD, b"pts/0\0\0\0", b"", b""),
            row(DEAD, b"ftp1\0\0\0\0", b"", b""),
        ])?;
        let addresses: Vec<_> = first.iter().map(|(_, ip)| ip.as_str()).collect();
        assert_eq!(addresses, ["192.0.2.7", "2001:db8::7", "fe80::7", "0.0.0.0"]);
        assert_eq!(first[0].0, b"pts/0");
        assert!(first[1].0 != first[2].0);
        assert_eq!([&next[0].0, &next[1].0, &next[2].0], [&first[2].0, &first[0].0, &first[1].0]);
        Ok(())
    }

    /// Accounts have never logged in where there is no database, not where it cannot be read.
    #[cfg(target_os = "freebsd")]
    #[test]
    fn a_broken_database_of_last_logins_is_an_error() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("lastlogin-{}", std::process::id()));
        let file = root.join("var/log/utx.lastlogin");
        fs::create_dir_all(root.join("var/log"))?;
        let none = NativeLogins::open(&root).map(|logins| logins.of(1, b"ann"));
        fs::write(&file, b"no record")?;
        let broken = NativeLogins::open(&root).map(|_| ());
        // This device opens for everyone, and then every read(2) of it fails (devstat(3)).
        fs::remove_file(&file)?;
        std::os::unix::fs::symlink("/dev/devstat", &file)?;
        let unread = NativeLogins::open(&root).map(|_| ());
        fs::remove_file(&file)?;
        fs::write(&file, b"")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000))?;
        let closed = NativeLogins::open(&root).map(|_| ());
        fs::remove_dir_all(&root)?;
        assert_eq!(none?, LastLogin::default());
        assert!(broken.is_err() && unread.is_err() && closed.is_err());
        // The other databases are read in the same way.
        let log = root.join("utx.log");
        fs::create_dir_all(&log)?;
        let folder = super::log(&log, &mut Terminals::new()).map(|_| ());
        fs::remove_dir_all(&root)?;
        assert_eq!(folder.map_err(|e| e.kind()), Err(io::ErrorKind::IsADirectory));
        Ok(())
    }

    #[test]
    fn a_partial_file_is_read_at_the_width_its_records_have() {
        for layout in [Layout::Compat, Layout::Wide] {
            let row = Record { kind: USER, user: b"zeta".to_vec(), seconds: 5, ..Default::default() };
            let data = row.encode(layout).unwrap().repeat(3);
            // The tail can also bring the length to a multiple of the other
            // width: 1152 is three records of 384 bytes, and 800 two of 400.
            for (whole, tail) in [(2, 100), (2, 352), (1, 368), (2, 32), (1, 16)] {
                let cut = &data[..layout.size() * whole + tail];
                assert!(Layout::guess(cut) == layout, "{whole} records and {tail} bytes");
            }
        }
    }

    #[test]
    fn named_file_reads_captured_errors_as_empty_and_reports_others() {
        use io::ErrorKind::*;
        for kind in [NotFound, PermissionDenied, IsADirectory] {
            assert!(named(OsStr::new("f"), Err(kind.into())).unwrap().is_empty());
        }
        let e = named(
            OsStr::from_bytes(b"bad\xff"),
            Err(io::Error::from_raw_os_error(bu_sys::errno::EIO)),
        )
        .unwrap_err();
        let d = e
            .get_ref()
            .and_then(|i| i.downcast_ref::<cli::Diagnostic>())
            .expect("a diagnostic naming the file");
        assert_eq!(d.text, b"bad\xff: Input/output error");
    }
}
fn writable(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).mode(0o600);
    // A file that is there keeps the mode that the administrator gave it.
    match options.create_new(true).open(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return options.create_new(false).create(true).open(path);
        }
        new => {
            let f = new?;
            // utmp(5) and wtmp(5) are public. btmp(5) holds what people typed
            // at a login prompt. The caller's umask does not count.
            let private = path.file_name() == Path::new(FAILED).file_name();
            let mode = if private { 0o600 } else { 0o644 };
            f.set_permissions(fs::Permissions::from_mode(mode))?;
            Ok(f)
        }
    }
}

/// PID 1 must keep serving requests while another process holds the lock.
const NO_WAIT: Duration = Duration::ZERO;
/// Writers hold the lock for one record, so this is long enough for them. A
/// limit is needed because whoever can read a file can hold its lock, and that
/// must not stop logins.
const LOGIN_WAIT: Duration = Duration::from_secs(2);

/// Open a record file and lock it, or fail with `WouldBlock` after `wait`.
fn locked(path: &Path, wait: Duration) -> io::Result<File> {
    let f = writable(path)?;
    let deadline = Instant::now() + wait;
    loop {
        match bu_sys::lock_exclusive(f.as_fd()) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            done => return done.map(|()| f),
        }
    }
}
pub fn append(path: &Path, record: &Record) -> io::Result<()> {
    append_within(path, record, NO_WAIT)
}
fn append_within(path: &Path, record: &Record, wait: Duration) -> io::Result<()> {
    let mut f = locked(path, wait)?;
    let len = f.seek(SeekFrom::End(0))?;
    let layout = Layout::native();
    if !len.is_multiple_of(layout.size() as u64) {
        return Err(invalid());
    }
    let written = f.write_all(&record.encode(layout)?);
    if written.is_err() {
        // A short write on a full disk would misalign the records after it.
        f.set_len(len)?;
    }
    written
}
/// Replace the slot for this four-byte id, or create it under the same lock.
pub fn update(path: &Path, record: &Record) -> io::Result<()> {
    update_within(path, record, NO_WAIT)
}
fn update_within(path: &Path, record: &Record, wait: Duration) -> io::Result<()> {
    let mut file = locked(path, wait)?;
    let layout = Layout::for_file(&mut file)?;
    let mut slot = vec![0; layout.size()];
    for _ in 0..file.metadata()?.len() / layout.size() as u64 {
        file.read_exact(&mut slot)?;
        if slot[40..44] == record.id {
            file.seek(SeekFrom::Current(-(layout.size() as i64)))?;
            break;
        }
    }
    file.write_all(&record.encode(layout)?)
}

/// Close the rows whose process is gone.
pub fn sweep(live: &Path, history: &Path, gone: impl Fn(i32) -> bool) -> io::Result<()> {
    close(live, history, NO_WAIT, |row| {
        matches!(row.kind, INIT | LOGIN | USER) && row.pid > 0 && gone(row.pid)
    })
}

/// Hold the login writers' lock across the check and the replacement. This
/// prevents replacing a new login based on an obsolete PID, and recording one
/// logout twice.
fn close(
    live: &Path,
    history: &Path,
    wait: Duration,
    over: impl Fn(&Record) -> bool,
) -> io::Result<()> {
    let mut file = locked(live, wait)?;
    let layout = Layout::for_file(&mut file)?;
    let mut slot = vec![0; layout.size()];
    for _ in 0..file.metadata()?.len() / layout.size() as u64 {
        file.read_exact(&mut slot)?;
        let mut row = Record::decode(&slot, layout);
        if over(&row) {
            row.kind = DEAD;
            row.user.clear();
            row.host.clear();
            row.address = [0; 16];
            row.seconds = now();
            row.micros = 0;
            // Leave the live slot retryable if history is locked.
            append_within(history, &row, wait)?;
            file.seek(SeekFrom::Current(-(layout.size() as i64)))?;
            file.write_all(&row.encode(layout)?)?;
        }
    }
    Ok(())
}

/// Sparse lastlog table indexed by uid. Widths verified with lastlog -u.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct LastLogin {
    pub seconds: i64,
    pub line: Vec<u8>,
    pub host: Vec<u8>,
}
impl LastLogin {
    fn width(len: u64) -> usize {
        match (len.is_multiple_of(292), len.is_multiple_of(296)) {
            (true, false) => 4,
            (false, true) => 8,
            _ => Layout::native().word(),
        }
    }
    pub fn load(file: &mut File, uid: u32) -> io::Result<Self> {
        let len = file.metadata()?.len();
        let w = Self::width(len);
        let mut b = vec![0; w + 288];
        let at = u64::from(uid) * b.len() as u64;
        if len <= at {
            return Ok(Self::default());
        }
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut b)?;
        Ok(Self {
            seconds: word(&b[..w]),
            line: field(&b[w..w + 32]),
            host: field(&b[w + 32..]),
        })
    }
    pub fn store(&self, path: &Path, uid: u32) -> io::Result<()> {
        let mut file = locked(path, LOGIN_WAIT)?;
        let w = Self::width(file.metadata()?.len());
        let mut b = vec![0; w + 288];
        store_word(&mut b[..w], self.seconds)?;
        put(&mut b[w..w + 32], &self.line)?;
        put(&mut b[w + 32..], &self.host)?;
        file.seek(SeekFrom::Start(u64::from(uid) * b.len() as u64))?;
        file.write_all(&b)
    }
}

/// The last logins that a system keeps outside lastlog(5).
#[derive(Default)]
pub struct NativeLogins {
    /// Those of FreeBSD, by the name of the account.
    #[cfg(target_os = "freebsd")]
    rows: std::collections::HashMap<Vec<u8>, LastLogin>,
    /// Whether macOS has them, which it does for its own accounts.
    #[cfg(target_os = "macos")]
    own: bool,
}
impl NativeLogins {
    /// Those of the system in this folder. One that has no such file has none.
    pub fn open(root: &Path) -> io::Result<Self> {
        #[cfg(target_os = "freebsd")]
        {
            use bu_sys::utmpx::{database, Database};
            let path = root.join("var/log/utx.lastlogin");
            let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
            let found = match database(Database::LastLogin, Some(&name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
                found => found.map_err(|e| cli::cannot_open(path.as_os_str(), &e))?,
            };
            let login = |s: bu_sys::utmpx::Session| {
                (s.user, LastLogin { seconds: s.seconds, line: s.line, host: s.host })
            };
            Ok(Self { rows: found.into_iter().map(login).collect() })
        }
        #[cfg(target_os = "macos")]
        return Ok(Self { own: root == Path::new("/") });
        #[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
        {
            let _ = root;
            Ok(Self::default())
        }
    }
    /// The last login of an account.
    pub fn of(&self, uid: u32, name: &[u8]) -> LastLogin {
        #[cfg(target_os = "freebsd")]
        if let Some(login) = self.rows.get(name) {
            return login.clone();
        }
        #[cfg(target_os = "macos")]
        if let Some((seconds, line, host)) = self.own.then(|| bu_sys::utmpx::last_login(uid)).flatten() {
            return LastLogin { seconds, line, host };
        }
        let _ = (uid, name);
        LastLogin::default()
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn zone() -> bu_time::Zone {
    bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
        .unwrap_or_else(|_| bu_time::Zone::utc())
}
pub fn date(zone: &bu_time::Zone, seconds: i64, fmt: &str) -> String {
    bu_time::Timestamp::new(seconds, 0)
        .and_then(|t| zone.format(t, fmt))
        .unwrap_or_else(|_| "?".into())
}
/// Pad raw login fields without interpreting their encoding.
pub fn column(out: &mut Vec<u8>, field: &[u8], width: usize) {
    out.extend_from_slice(field);
    out.resize(out.len() + width.saturating_sub(field.len()), b' ');
}

pub fn login_time_format() -> &'static str {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty());
    match locale.as_deref() {
        None | Some("C" | "POSIX") => "%b %e %H:%M",
        _ => "%Y-%m-%d %H:%M",
    }
}
