//! The System V and POSIX IPC objects of the system, and the limits on them,
//! as the cells of a table.
use super::{Kind, NAME};
use bu_proc::Proc;
use bu_sys::OpenFlags;
use bu_sys::sysinfo::{ipc_ctl, ipc_entries, ipc_key, semaphore_status, Ipc, Query};
use bu_table::{Column, Table};
use bu_time::{Timestamp, Zone};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// The cells of one object: a column's name and the value to show.
pub type Object = Vec<(&'static str, Vec<u8>)>;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Times {
    /// The time today, the day this year, or the day and its year.
    #[default]
    Short,
    Full,
    Iso,
}

/// How to show the values, and the names behind the numbers.
pub struct View {
    root: PathBuf,
    proc: Proc,
    users: bu_proc::Names,
    groups: bu_proc::Names,
    zone: Zone,
    now: i64,
    pub times: Times,
    /// Show sizes in bytes.
    pub bytes: bool,
    /// Show permissions as an octal number.
    pub numeric: bool,
}

/// Who owns and who made an object, and its mode.
struct Access {
    uid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
}

/// What semid_ds has after its times. x86-64 pads each of them.
const PADDED: bool = cfg!(target_arch = "x86_64");
const CHANGED: usize = if PADDED { 8 } else { 7 };
const COUNT: usize = if PADDED { 10 } else { 8 };

impl View {
    pub fn new(root: &Path) -> Self {
        let proc = Proc::new(root);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
        Self {
            root: root.into(),
            users: proc.names(false),
            groups: proc.names(true),
            proc,
            zone: Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()),
            now,
            times: Times::Short,
            bytes: false,
            numeric: false,
        }
    }

    pub fn size(&self, bytes: u64) -> Vec<u8> {
        if self.bytes {
            return bytes.to_string().into_bytes();
        }
        let mut value = bytes as f64;
        let mut units = "BKMGTPE".chars();
        let mut unit = units.next();
        while let Some(next) = units.next().filter(|_| value >= 1024.) {
            value /= 1024.;
            unit = Some(next);
        }
        let number = format!("{value:.1}");
        format!("{}{}", number.strip_suffix(".0").unwrap_or(&number), unit.unwrap_or('B')).into_bytes()
    }

    /// A time in seconds, which is zero for what has not happened.
    fn time(&self, seconds: u64) -> Vec<u8> {
        if seconds == 0 {
            return Vec::new();
        }
        let show = |seconds: i64, format| {
            Timestamp::new(seconds, 0).and_then(|time| self.zone.format(time, format)).unwrap_or_default()
        };
        let same = |format| show(seconds as i64, format) == show(self.now, format);
        let format = match self.times {
            Times::Full => "%a %b %e %H:%M:%S %Y",
            Times::Iso => "%Y-%m-%dT%H:%M:%S%:z",
            Times::Short if same("%Y-%j") => "%H:%M",
            Times::Short if same("%Y") => "%b%d",
            Times::Short => "%Y-%b%d",
        };
        show(seconds as i64, format).into_bytes()
    }

    fn mode(&self, mode: u32) -> Vec<u8> {
        if self.numeric {
            return format!("0{:o}", mode & 0o777).into_bytes();
        }
        let letters = b"rwxrwxrwx".iter().enumerate();
        letters.map(|(i, &letter)| if mode & (0o400 >> i) == 0 { b'-' } else { letter }).collect()
    }

    fn command(&self, pid: u32) -> Vec<u8> {
        if pid == 0 {
            return Vec::new();
        }
        self.proc.cmdline(pid).unwrap_or_default().join(&b' ')
    }

    fn access(&self, access: &Access) -> Object {
        let Access { uid, cuid, cgid, mode } = *access;
        let number = |id: u32| id.to_string().into_bytes();
        vec![
            ("OWNER", self.users.get(uid).unwrap_or_else(|| number(uid))),
            ("PERMS", self.mode(mode)),
            ("CUID", number(cuid)),
            ("CUSER", self.users.get(cuid).unwrap_or_default()),
            ("CGID", number(cgid)),
            ("CGROUP", self.groups.get(cgid).unwrap_or_default()),
        ]
    }

    /// A System V object from its shmid_ds, msqid_ds, or semid_ds. ipc_perm
    /// has the first six words.
    pub fn record(&self, kind: Ipc, id: i32, r: &[u64; 16]) -> Object {
        let number = |value: u64| value.to_string().into_bytes();
        let (low, high) = (|word: u64| u64::from(word as u32), |word: u64| word >> 32);
        let mode = high(r[2]) as u32;
        let access = Access { uid: high(r[0]) as u32, cuid: high(r[1]) as u32, cgid: low(r[2]) as u32, mode };
        let mut object = self.access(&access);
        let gid = low(r[1]);
        object.extend([
            ("KEY", format!("0x{:08x}", ipc_key(r)).into_bytes()),
            ("ID", id.to_string().into_bytes()),
            ("UID", number(high(r[0]))),
            ("USER", self.users.get(access.uid).unwrap_or_default()),
            ("GID", number(gid)),
            ("GROUP", self.groups.get(gid as u32).unwrap_or_default()),
        ]);
        match kind {
            Ipc::Memory => {
                // shmctl(2): SHM_DEST and SHM_LOCKED.
                let states = [(0o1000, "dest"), (0o2000, "locked")];
                let states: Vec<_> = states.iter().filter(|(bit, _)| mode & bit != 0).map(|(_, name)| *name).collect();
                object.extend([
                    ("SIZE", self.size(r[6])),
                    ("ATTACH", self.time(r[7])),
                    ("DETACH", self.time(r[8])),
                    ("CTIME", self.time(r[9])),
                    ("CPID", number(low(r[10]))),
                    ("LPID", number(high(r[10]))),
                    ("NATTCH", number(r[11])),
                    ("STATUS", states.join(",").into_bytes()),
                    ("COMMAND", self.command(r[10] as u32)),
                ]);
            }
            Ipc::Queue => object.extend([
                ("SEND", self.time(r[6])),
                ("RECV", self.time(r[7])),
                ("CTIME", self.time(r[8])),
                ("USEDBYTES", self.size(r[9])),
                ("MSGS", number(r[10])),
                ("LSPID", number(low(r[12]))),
                ("LRPID", number(high(r[12]))),
            ]),
            Ipc::Semaphore => object.extend([
                ("OTIME", self.time(r[6])),
                ("CTIME", self.time(r[CHANGED])),
                ("NSEMS", number(r[COUNT])),
            ]),
        }
        object
    }

    /// The objects of a kind, in the kernel's order. A POSIX object is a file
    /// of the directory where shm_overview(7), sem_overview(7), and
    /// mq_overview(7) say that Linux shows it. None is for a directory that
    /// does not open: a message then said so.
    pub fn objects(&self, kind: Kind) -> io::Result<Option<Vec<Object>>> {
        let system_v = |kind| -> io::Result<_> {
            let found = ipc_entries(kind)?;
            Ok(Some(found.iter().map(|(id, r)| self.record(kind, *id, r)).collect()))
        };
        let directory = self.root.join(match kind {
            Kind::Memory => return system_v(Ipc::Memory),
            Kind::Queues => return system_v(Ipc::Queue),
            Kind::Sets => return system_v(Ipc::Semaphore),
            Kind::PosixQueues => "dev/mqueue",
            _ => "dev/shm",
        });
        let Ok(files) = fs::read_dir(&directory) else {
            match kind {
                // Only Linux has a file system to mount there.
                Kind::PosixQueues if !cfg!(any(target_os = "freebsd", target_os = "macos")) => bu_sys::eprintln!(
                    "{NAME}: /dev/mqueue does not seem to be mounted. \
                     Use 'mount -t mqueue none /dev/mqueue' to mount it."
                ),
                Kind::PosixQueues => bu_sys::eprintln!("{NAME}: cannot open /dev/mqueue"),
                _ => bu_sys::eprintln!("{NAME}: cannot open /dev/shm"),
            }
            return Ok(None);
        };
        Ok(Some(files.filter_map(|file| self.posix(kind, &file.ok()?)).collect()))
    }

    /// A POSIX object from its file, or None for one of another kind, one
    /// that the caller may not read, or one that is gone.
    fn posix(&self, kind: Kind, entry: &fs::DirEntry) -> Option<Object> {
        let file = entry.file_name().into_encoded_bytes();
        let semaphore = file.strip_prefix(b"sem.");
        // Anybody can put a named pipe or a link in /dev/shm. To open a pipe waits, or
        // lets its writer go on and fail, and a link could lead to somebody's file, so
        // neither is opened. A file can also give way to one of them after this look, so
        // what counts is what was opened.
        let open = || {
            if kind == Kind::PosixSemaphores && semaphore.is_none() || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let flags = (OpenFlags::NONBLOCK | OpenFlags::NOFOLLOW) as i32;
            File::options().read(true).custom_flags(flags).open(entry.path()).ok()
        };
        // The original lists all kinds of files as shared memory, which is not opened.
        let opened = if kind == Kind::PosixMemory { None } else { Some(open()?) };
        let status = opened.as_ref().map_or_else(|| fs::metadata(entry.path()), File::metadata).ok()?;
        if opened.is_some() && !status.is_file() {
            return None;
        }
        let access = Access { uid: status.uid(), cuid: status.uid(), cgid: status.gid(), mode: status.mode() };
        let mut object = self.access(&access);
        object.push(("MTIME", self.time(status.mtime() as u64)));
        let name = match kind {
            Kind::PosixMemory if semaphore.is_none() => {
                object.push(("SIZE", self.size(status.len())));
                file
            }
            Kind::PosixSemaphores => {
                // sem_t starts with its value. A C library may keep a flag in
                // the bit above SEM_VALUE_MAX.
                let mut start = Vec::new();
                opened?.take(4).read_to_end(&mut start).ok()?;
                start.resize(4, 0);
                let value = u32::from_ne_bytes(start.try_into().ok()?) & 0x7fff_ffff;
                object.push(("SVAL", value.to_string().into_bytes()));
                semaphore?.to_vec()
            }
            Kind::PosixQueues => {
                let mut queue = opened?;
                let mut text = String::new();
                queue.read_to_string(&mut text).ok()?;
                let used = text.strip_prefix("QSIZE:")?.split_whitespace().next()?.parse().ok()?;
                object.push(("USEDBYTES", self.size(used)));
                let messages = bu_sys::sysinfo::queued_messages(&queue).ok();
                object.push(("MSGS", messages.map(|n| n.to_string().into_bytes()).unwrap_or_default()));
                [b"/", file.as_slice()].concat()
            }
            _ => return None,
        };
        object.push(("NAME", name));
        Some(object)
    }

    /// The limits on objects of `kind`, or on all of them.
    pub fn limits(&self, kind: Option<Kind>) -> io::Result<Vec<Object>> {
        let mut rows = Vec::new();
        let mut row = |resource: &str, about: &str, limit: Option<Vec<u8>>, used: Option<(u64, u64)>| {
            let dash = || b"-".to_vec();
            let share = used.filter(|(_, limit)| *limit > 0).map(|(used, limit)| {
                let share = used as f64 * 100. / limit as f64;
                format!("{share:.2}%").into_bytes()
            });
            rows.push(vec![
                ("RESOURCE", resource.into()),
                ("DESCRIPTION", about.into()),
                ("LIMIT", limit.unwrap_or_else(dash)),
                ("USED", used.map_or_else(dash, |(used, _)| used.to_string().into_bytes())),
                ("USE%", share.unwrap_or_else(dash)),
            ]);
        };
        let wanted = |this| kind.is_none() || kind == Some(this);
        let number = |limit: u64| Some(limit.to_string().into_bytes());
        let size = |limit: u64| Some(self.size(limit));
        let (low, high) = (|word: u64| u64::from(word as u32), |word: u64| word >> 32);
        let read = |kind, query| ipc_ctl(kind, 0, query).map(|(_, record)| record);
        if wanted(Kind::Queues) {
            let limit = read(Ipc::Queue, Query::Limits)?;
            let used = read(Ipc::Queue, Query::Usage)?;
            let most = low(limit[2]);
            row("MSGMNI", "Number of System V message queues", number(most), Some((low(used[0]), most)));
            row("MSGMAX", "Max size of System V message (bytes)", size(low(limit[1])), None);
            row("MSGMNB", "Default max size of System V queue (bytes)", size(high(limit[1])), None);
        }
        if wanted(Kind::PosixQueues) {
            // proc_sys_fs(5)
            let limit = |name: &str| -> Option<u64> {
                let path = self.root.join("proc/sys/fs/mqueue").join(name);
                fs::read_to_string(path).ok()?.trim().parse().ok()
            };
            // The original too counts those that the caller may read. FreeBSD and macOS have
            // no folder that shows them.
            let used = match cfg!(any(target_os = "freebsd", target_os = "macos")) {
                true => None,
                false => Some(self.objects(Kind::PosixQueues)?.map_or(0, |queues| queues.len() as u64)),
            };
            let most = limit("queues_max");
            let about = "Number of POSIX message queues";
            row("MQUMNI", about, most.and_then(number), used.map(|used| (used, most.unwrap_or(0))));
            row("MQUMAX", "Max size of POSIX message (bytes)", limit("msgsize_max").and_then(size), None);
            row("MQUMNB", "Number of messages in POSIX message queue", limit("msg_max").and_then(number), None);
        }
        if wanted(Kind::Memory) {
            let limit = read(Ipc::Memory, Query::Limits)?;
            let used = read(Ipc::Memory, Query::Usage)?;
            row("SHMMNI", "Shared memory segments", number(limit[2]), Some((low(used[0]), limit[2])));
            row("SHMALL", "Shared memory pages", number(limit[4]), Some((used[1], limit[4])));
            row("SHMMAX", "Max size of shared memory segment (bytes)", size(limit[0]), None);
            row("SHMMIN", "Min size of shared memory segment (bytes)", size(limit[1]), None);
        }
        if wanted(Kind::Sets) {
            let limit = read(Ipc::Semaphore, Query::Limits)?;
            let used = read(Ipc::Semaphore, Query::Usage)?;
            let (sets, all) = (high(limit[0]), low(limit[1]));
            row("SEMMNI", "Number of semaphore identifiers", number(sets), Some((high(used[3]), sets)));
            row("SEMMNS", "Total number of semaphores", number(all), Some((high(used[4]), all)));
            row("SEMMSL", "Max semaphores per semaphore set.", number(low(limit[2])), None);
            row("SEMOPM", "Max number of operations per semop(2)", number(high(limit[2])), None);
            row("SEMVMX", "Semaphore max value", number(low(limit[4])), None);
        }
        Ok(rows)
    }

    /// The `count` semaphores of a set.
    pub fn elements(&self, id: i32, count: u64) -> io::Result<Table> {
        let right = |name| Column { right: true, ..Column::text(name) };
        let columns = ["SEMNUM", "VALUE", "NCOUNT", "ZCOUNT", "PID", "COMMAND"].map(right).into();
        let mut rows = Vec::new();
        for index in 0..count {
            let [value, more, zero, pid] = semaphore_status(id, index)?;
            let mut row: Vec<_> = [index, value, more, zero, pid].map(|n| n.to_string().into_bytes()).into();
            row.push(self.command(pid as u32));
            rows.push(row);
        }
        Ok(Table { columns, rows, ..Table::default() })
    }
}
