//! Native LP64 getutxent(3) records. Only the documented prefix is used.
use std::sync::Mutex;

#[cfg(target_os = "macos")]
#[repr(C)]
struct Entry {
    user: [u8; 256],
    id: [u8; 4],
    line: [u8; 32],
    pid: i32,
    kind: i16,
    seconds: i64,
    micros: i32,
    padding: i32,
    host: [u8; 256],
}
#[cfg(target_os = "freebsd")]
#[repr(C)]
struct Entry {
    kind: i16,
    seconds: i64,
    micros: i64,
    id: [u8; 8],
    pid: i32,
    user: [u8; 32],
    line: [u8; 16],
    host: [u8; 128],
    spare: [u8; 64],
}

extern "C" {
    #[cfg(target_os = "macos")]
    fn setutxent();
    fn getutxent() -> *const Entry;
    fn endutxent();
}
/// The last login of an account: its time in seconds, terminal, and host. macOS
/// keeps them where only getlastlogx(3) reads them.
#[cfg(target_os = "macos")]
pub fn last_login(uid: u32) -> Option<(i64, Vec<u8>, Vec<u8>)> {
    #[repr(C)]
    struct Record {
        seconds: i64,
        micros: i32,
        padding: i32,
        line: [u8; 32],
        host: [u8; 256],
    }
    extern "C" {
        fn getlastlogx(uid: u32, record: *mut Record) -> *mut Record;
    }
    let mut record = Record { seconds: 0, micros: 0, padding: 0, line: [0; 32], host: [0; 256] };
    // SAFETY: getlastlogx(3) fills the caller's struct lastlogx, whose layout in
    // utmpx.h this is, and returns null when there is no record.
    let found = unsafe { !getlastlogx(uid, &mut record).is_null() };
    let field = |s: &[u8]| s.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    found.then(|| (record.seconds, field(&record.line), field(&record.host)))
}

pub struct Session {
    pub kind: i16,
    pub seconds: i64,
    pub pid: i32,
    pub id: Vec<u8>,
    pub line: Vec<u8>,
    pub user: Vec<u8>,
    pub host: Vec<u8>,
}

/// The kind of a record as utmp(5) numbers it on Linux. FreeBSD's number for an end is 7,
/// and for a shutdown 8, which is a change of the run level on Linux.
fn kind(row: &Entry) -> Option<i16> {
    #[cfg(target_os = "freebsd")]
    return match row.kind {
        // getutxent(3) discards unused fields. Only user records carry a name
        // (init entries are ignored).
        _ if row.user[0] != 0 => Some(7),
        1 => Some(2),
        2 => Some(4),
        3 => Some(3),
        7 => Some(8),
        8 => Some(1),
        _ => None,
    };
    #[cfg(target_os = "macos")]
    Some(row.kind)
}

/// Read the database that this opens. getutxent(3) of FreeBSD returns null at the end and for
/// an error. In a probe on 15.2, errno stayed 0 at the end alone.
fn read(open: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<Vec<Session>> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut result = Vec::new();
    let field = |s: &[u8]| s.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    open()?;
    // SAFETY: Nothing else here uses the process-wide cursor. Hold the lock through
    // endutxent and copy each field before advancing it.
    let end = unsafe {
        loop {
            crate::errno::clear();
            let Some(row) = getutxent().as_ref() else { break std::io::Error::last_os_error() };
            let Some(kind) = kind(row) else { continue };
            result.push(Session {
                kind,
                seconds: row.seconds,
                pid: row.pid,
                id: row.id.to_vec(),
                line: field(&row.line),
                user: field(&row.user),
                host: field(&row.host),
            });
        }
    };
    // SAFETY: the call takes nothing, and the lock is held.
    unsafe { endutxent() };
    if cfg!(target_os = "freebsd") && end.raw_os_error() != Some(0) {
        return Err(end);
    }
    Ok(result)
}

/// The records of the running system.
#[cfg(target_os = "macos")]
pub fn sessions() -> std::io::Result<Vec<Session>> {
    read(|| {
        // SAFETY: the call takes nothing, and `read` holds the lock on its cursor.
        unsafe { setutxent() };
        Ok(())
    })
}

/// The records of the running system. A system without the file has none.
#[cfg(target_os = "freebsd")]
pub fn sessions() -> std::io::Result<Vec<Session>> {
    let mut rows = match database(Database::Active, None) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        found => found?,
    };
    // The database keeps the end of a session until another one begins.
    rows.retain(|row| row.kind != 8);
    Ok(rows)
}

/// The databases of getutxent(3) that setutxdb(3) opens.
#[cfg(target_os = "freebsd")]
#[derive(Clone, Copy)]
pub enum Database {
    /// Who is logged in.
    Active = 0,
    /// The last login of each user.
    LastLogin = 1,
    /// Every event, the oldest first.
    Log = 2,
}

/// The records of a database: the system's own, or one in this file.
#[cfg(target_os = "freebsd")]
pub fn database(which: Database, file: Option<&std::ffi::CStr>) -> std::io::Result<Vec<Session>> {
    // SAFETY: the signature follows setutxdb(3).
    unsafe extern "C" {
        fn setutxdb(which: i32, file: *const std::ffi::c_char) -> i32;
    }
    read(|| {
        let file = file.map_or(std::ptr::null(), std::ffi::CStr::as_ptr);
        // SAFETY: the name is null or ends with a NUL, and `read` holds the lock.
        if unsafe { setutxdb(which as i32, file) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })
}

/// Record the start of a session with pututxline(3), which writes it to all three databases,
/// or without a user the end of the one with this identifier. Whether there was one to end is
/// the answer.
#[cfg(target_os = "freebsd")]
pub fn record(id: &[u8], pid: i32, user: Option<&[u8]>, line: &[u8], host: &[u8]) -> std::io::Result<bool> {
    // SAFETY: the signature follows pututxline(3).
    unsafe extern "C" {
        fn pututxline(record: *const Entry) -> *const Entry;
    }
    fn put<const N: usize>(text: &[u8], most: usize) -> [u8; N] {
        let mut field = [0; N];
        let size = text.len().min(most);
        field[..size].copy_from_slice(&text[..size]);
        field
    }
    const USER_PROCESS: i16 = 4;
    const DEAD_PROCESS: i16 = 7;
    const ESRCH: i32 = 3;
    let entry = Entry {
        kind: if user.is_some() { USER_PROCESS } else { DEAD_PROCESS },
        seconds: 0,
        micros: 0,
        id: put(id, 8),
        pid,
        // A name keeps a NUL at its end.
        user: put(user.unwrap_or_default(), 31),
        line: put(line, 15),
        host: put(host, 127),
        spare: [0; 64],
    };
    // SAFETY: the call reads the live record, whose layout is that of utmpx.h. The record that
    // it returns is not read.
    if unsafe { !pututxline(&entry).is_null() } {
        return Ok(true);
    }
    match std::io::Error::last_os_error() {
        error if user.is_none() && error.raw_os_error() == Some(ESRCH) => Ok(false),
        error => Err(error),
    }
}

/// A file in memory that no folder names (memfd_create(2)), closed on exec.
#[cfg(target_os = "freebsd")]
pub fn unnamed_file() -> std::io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: the signature follows memfd_create(2).
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
    }
    // SAFETY: the name ends with a NUL. The flag is MFD_CLOEXEC.
    let fd = unsafe { memfd_create(c"utmp".as_ptr(), 1) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the call returned this new descriptor, so this is its only owner.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}
