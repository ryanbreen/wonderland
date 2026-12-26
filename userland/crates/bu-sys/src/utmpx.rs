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
}

extern "C" {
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
    // SAFETY: [A1 A16] getlastlogx(3) fills the caller's struct lastlogx, whose layout in utmpx.h
    // this is, and returns null when there is no record.
    let found = unsafe { !getlastlogx(uid, &mut record).is_null() };
    let field = |s: &[u8]| s.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    found.then(|| (record.seconds, field(&record.line), field(&record.host)))
}

pub struct Session {
    pub kind: i16,
    pub seconds: i64,
    pub pid: i32,
    pub line: Vec<u8>,
    pub user: Vec<u8>,
    pub host: Vec<u8>,
}

pub fn sessions() -> Vec<Session> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut result = Vec::new();
    let field = |s: &[u8]| s.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    // SAFETY: [A1 A16 I22] This is the only user of the process-wide cursor. Hold the lock through
    // endutxent and copy each field before advancing it.
    unsafe {
        setutxent();
        while let Some(row) = getutxent().as_ref() {
            #[cfg(target_os = "freebsd")]
            // getutxent(3) discards unused fields. Only user records in
            // the active database carry a name (init entries are ignored).
            let kind = match row.kind {
                _ if row.user[0] != 0 => 7,
                1 => 2,
                2 => 4,
                3 => 3,
                _ => continue,
            };
            #[cfg(target_os = "macos")]
            let kind = row.kind;
            result.push(Session {
                kind,
                seconds: row.seconds,
                pid: row.pid,
                line: field(&row.line),
                user: field(&row.user),
                host: field(&row.host),
            });
        }
        endutxent();
    }
    result
}
