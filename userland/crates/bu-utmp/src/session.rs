//! The records a session leaves, as utmp(5) describes them: getty marks its
//! line LOGIN, login and sshd mark it USER, and the next getty (or sshd)
//! marks it DEAD. A refused authentication goes to btmp.
use super::*;

/// A terminal line and the host its user came from.
pub struct Origin<'a> {
    /// The name under /dev, such as `tty1` or `pts/0`.
    pub line: &'a [u8],
    pub host: &'a [u8],
    pub address: [u8; 16],
}
impl<'a> Origin<'a> {
    pub fn local(line: &'a [u8]) -> Self {
        Self {
            line,
            host: b"",
            address: [0; 16],
        }
    }
    fn record(&self, kind: i16, pid: u32, user: &[u8]) -> Record {
        let part = |field: &[u8], size: usize| field[..field.len().min(size)].to_vec();
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Record {
            kind,
            pid: pid as i32,
            line: part(self.line, 32),
            id: id(self.line),
            user: part(user, 32),
            host: part(self.host, 256),
            session: pid.into(),
            seconds: time.as_secs() as i64,
            micros: time.subsec_micros().into(),
            address: self.address,
            ..Record::default()
        }
    }
}

/// The four-byte slot of a line: the end of its name, which is what differs.
fn id(line: &[u8]) -> [u8; 4] {
    let tail = &line[line.len().saturating_sub(4)..];
    let mut id = [0; 4];
    id[..tail.len()].copy_from_slice(tail);
    id
}

/// The identifier of a session in the databases of FreeBSD, the end of the name of its
/// terminal.
#[cfg(target_os = "freebsd")]
fn mark(line: &[u8]) -> &[u8] {
    &line[line.len().saturating_sub(8)..]
}

/// The live and historical record files below `root`.
pub struct Store<'a>(pub &'a Path);
impl Store<'_> {
    fn path(&self, file: &str) -> std::path::PathBuf {
        self.0.join(file.trim_start_matches('/'))
    }

    /// A getty waits for a name on this line. The previous session there is over.
    pub fn waiting(&self, origin: &Origin<'_>, pid: u32) -> io::Result<()> {
        self.ended(origin)?;
        // The databases of FreeBSD have sessions only.
        if self.is_native() {
            return Ok(());
        }
        let record = origin.record(LOGIN, pid, b"LOGIN");
        update_within(&self.path(LIVE), &record, LOGIN_WAIT)
    }

    /// Whether this is the running system, and the records are those of getutxent(3) of
    /// FreeBSD. They have no failed logins, and the last login of a user is one of them.
    fn is_native(&self) -> bool {
        cfg!(target_os = "freebsd") && self.0 == Path::new("/")
    }

    /// Record a login. Whoever wants the one before asks `last_login` first.
    pub fn started(&self, origin: &Origin<'_>, pid: u32, user: &[u8]) -> io::Result<()> {
        #[cfg(target_os = "freebsd")]
        if self.is_native() {
            // A session without a terminal, such as one of ftpd(8), has no line there.
            let file = Path::new("/dev").join(OsStr::from_bytes(origin.line));
            let line = if file.exists() { origin.line } else { b"" };
            return bu_sys::utmpx::record(mark(origin.line), pid as i32, Some(user), line, origin.host).map(drop);
        }
        let record = origin.record(USER, pid, user);
        // A busy live file does not keep the login out of the history.
        let live = update_within(&self.path(LIVE), &record, LOGIN_WAIT);
        append_within(&self.path(HISTORY), &record, LOGIN_WAIT).and(live)
    }

    /// Record the logout, if the line still shows a session. init may have
    /// recorded it already, when it reaped the session.
    pub fn ended(&self, origin: &Origin<'_>) -> io::Result<()> {
        #[cfg(target_os = "freebsd")]
        if self.is_native() {
            return bu_sys::utmpx::record(mark(origin.line), std::process::id() as i32, None, b"", b"").map(drop);
        }
        let here = |row: &Record| row.kind == USER && row.line == origin.line;
        close(&self.path(LIVE), &self.path(HISTORY), LOGIN_WAIT, here)
    }

    /// The live rows of this line, for `put_back` when a login in a shell there has ended.
    pub fn rows(&self, origin: &Origin<'_>) -> Vec<Record> {
        let live = fs::read(self.path(LIVE)).and_then(|data| read(&data));
        let is_here = |row: &Record| row.line == origin.line || row.id == id(origin.line);
        live.unwrap_or_default().into_iter().filter(|row| !self.is_native() && is_here(row)).collect()
    }
    /// The same rows again.
    pub fn put_back(&self, rows: &[Record]) -> io::Result<()> {
        rows.iter().try_for_each(|row| update_within(&self.path(LIVE), row, LOGIN_WAIT))
    }

    pub fn refused(&self, origin: &Origin<'_>, pid: u32, user: &[u8]) -> io::Result<()> {
        if self.is_native() {
            return Ok(());
        }
        append_within(
            &self.path(FAILED),
            &origin.record(LOGIN, pid, user),
            LOGIN_WAIT,
        )
    }

    /// The account's last login, replaced by this one, which FreeBSD leaves to `started`.
    pub fn last_login(&self, origin: &Origin<'_>, uid: u32, user: &[u8]) -> io::Result<LastLogin> {
        if self.is_native() {
            return Ok(NativeLogins::open(self.0)?.of(uid, user));
        }
        let path = self.path(LASTLOG);
        let previous = match File::open(&path) {
            Ok(mut file) => LastLogin::load(&mut file, uid)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => LastLogin::default(),
            Err(e) => return Err(e),
        };
        let record = origin.record(USER, 0, b"");
        LastLogin {
            seconds: record.seconds,
            line: record.line,
            host: record.host,
        }
        .store(&path, uid)?;
        Ok(previous)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever can read utmp can lock it. That delays a login for a limited
    /// time, and the login is still in the history.
    #[test]
    fn a_held_lock_neither_stops_a_login_nor_hides_it() {
        let dir = std::env::temp_dir().join(format!("bu-utmp-held-{}", std::process::id()));
        fs::create_dir_all(dir.join("run")).unwrap();
        fs::create_dir_all(dir.join("var/log")).unwrap();
        let store = Store(&dir);
        let line = Origin::local(b"tty2");
        store.started(&line, 7, b"ua").unwrap();
        let held = File::open(dir.join("run/utmp")).unwrap();
        bu_sys::lock_exclusive(held.as_fd()).unwrap();
        let busy = store.started(&line, 8, b"ub").unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
        let history = read(&fs::read(dir.join("var/log/wtmp")).unwrap()).unwrap();
        assert_eq!(history.last().unwrap().user, b"ub");

        // A writer that waits gets the lock when its holder is done.
        std::thread::scope(|scope| {
            let login = scope.spawn(|| store.started(&line, 9, b"uc"));
            std::thread::sleep(Duration::from_millis(50));
            drop(held);
            login.join().unwrap().unwrap();
        });

        // init closes the row first, so the next getty adds no second logout.
        sweep(&dir.join("run/utmp"), &dir.join("var/log/wtmp"), |pid| {
            pid == 9
        })
        .unwrap();
        store.ended(&line).unwrap();
        let history = read(&fs::read(dir.join("var/log/wtmp")).unwrap()).unwrap();
        let logouts = history.iter().filter(|row| row.kind == DEAD).count();
        assert_eq!(logouts, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_session_is_opened_closed_and_listed() {
        let dir = std::env::temp_dir().join(format!("bu-utmp-session-{}", std::process::id()));
        fs::create_dir_all(dir.join("run")).unwrap();
        fs::create_dir_all(dir.join("var/log")).unwrap();
        let store = Store(&dir);
        let line = Origin::local(b"pts/12");
        store.waiting(&line, 7).unwrap();
        store.started(&line, 7, b"ua").unwrap();
        store.started(&Origin::local(b"pts/2"), 8, b"ub").unwrap();
        // The next getty closes ua's session once, and leaves ub's alone.
        store.waiting(&line, 9).unwrap();
        store.ended(&line).unwrap();
        let load = |file: &str| read(&fs::read(dir.join(&file[1..])).unwrap()).unwrap();
        let live: Vec<_> = load(LIVE).iter().map(|r| (r.kind, r.pid)).collect();
        assert_eq!(live, [(LOGIN, 9), (USER, 8)]);
        let history: Vec<_> = load(HISTORY)
            .into_iter()
            .map(|r| (r.kind, r.pid, r.user))
            .collect();
        let want = [(USER, 7, &b"ua"[..]), (USER, 8, b"ub"), (DEAD, 7, b"")];
        assert_eq!(history, want.map(|(k, p, u)| (k, p, u.to_vec())));

        assert_eq!(store.last_login(&line, 3, b"ua").unwrap(), LastLogin::default());
        assert_eq!(store.last_login(&line, 3, b"ua").unwrap().line, b"pts/12");
        store.refused(&line, 9, &[b'x'; 40]).unwrap();
        assert_eq!(load(FAILED)[0].user, [b'x'; 32]);
        // People read who and last. Only root reads what was typed at a prompt.
        let mode = |file: &str| {
            let meta = fs::metadata(dir.join(&file[1..])).unwrap();
            meta.permissions().mode() & 0o777
        };
        let modes = [LIVE, HISTORY, LASTLOG, FAILED].map(mode);
        assert_eq!(modes, [0o644, 0o644, 0o644, 0o600]);
        // logrotate makes an empty file with the mode that its rules name.
        let failed = dir.join(&FAILED[1..]);
        fs::write(&failed, "").unwrap();
        fs::set_permissions(&failed, fs::Permissions::from_mode(0o660)).unwrap();
        store.refused(&line, 9, b"ua").unwrap();
        assert_eq!((load(FAILED).len(), mode(FAILED)), (1, 0o660));
        fs::remove_dir_all(dir).unwrap();
    }
}
