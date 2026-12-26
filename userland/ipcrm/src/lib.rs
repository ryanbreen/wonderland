//! ipcrm(1): remove System V and POSIX objects for communication between
//! processes. The messages are util-linux 2.41.5's, observed as a black box.
#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, Reports};
use bu_intarg::{Bad, RANGE_TEXT};
use bu_opt::{Arg::*, Spec};
use bu_sys::{
    posix_ipc::{self, Named},
    sysinfo::{ipc_ctl, ipc_entries, ipc_find, ipc_key_bits, ipc_missing, Ipc, Query},
    OpenFlags,
};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    process::ExitCode,
};

const NAME: &str = "ipcrm";
const HELP: &str = "Usage: ipcrm [OPTION]...
       ipcrm {shm|msg|sem} ID...
Remove objects that processes use to communicate.

  -m, --shmem-id ID           the shared memory segment with this identifier
  -M, --shmem-key KEY         the shared memory segment with this key
      --posix-shmem NAME      the POSIX shared memory with this name
  -q, --queue-id ID           the message queue with this identifier
  -Q, --queue-key KEY         the message queue with this key
      --posix-mqueue NAME     the POSIX message queue with this name
  -s, --semaphore-id ID       the semaphore set with this identifier
  -S, --semaphore-key KEY     the semaphore set with this key
      --posix-semaphore NAME  the POSIX semaphore with this name
  -a, --all[=KIND]            every object, or every one of a kind: shm, pshm,
                              msg, pmsg, sem, or psem, where p is for POSIX
  -v, --verbose               say what is removed
  -h, --help                  show this help and exit
  -V, --version               show the version and exit

KEY is decimal, octal after a 0, or hexadecimal after 0x.
";

const OPTIONS: &[Spec] = &[
    Spec::new("shmem-id", Some('m'), Required),
    Spec::new("shmem-key", Some('M'), Required),
    Spec::new("posix-shmem", None, Required),
    Spec::new("queue-id", Some('q'), Required),
    Spec::new("queue-key", Some('Q'), Required),
    Spec::new("posix-mqueue", None, Required),
    Spec::new("semaphore-id", Some('s'), Required),
    Spec::new("semaphore-key", Some('S'), Required),
    Spec::new("posix-semaphore", None, Required),
    Spec::new("all", Some('a'), Optional),
    Spec::new("verbose", Some('v'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("help", Some('h'), Flag),
];

/// The kinds of objects, in the order in which --all removes them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    SystemV(Ipc),
    Posix(Named),
}
use Kind::{Posix, SystemV};
const KINDS: [(&str, Kind); 6] = [
    ("shm", SystemV(Ipc::Memory)),
    ("pshm", Posix(Named::Memory)),
    ("sem", SystemV(Ipc::Semaphore)),
    ("psem", Posix(Named::Semaphore)),
    ("msg", SystemV(Ipc::Queue)),
    ("pmsg", Posix(Named::Queue)),
];

fn kind(word: &OsStr) -> Option<Kind> {
    KINDS.iter().find(|(name, _)| word == *name).map(|(_, kind)| *kind)
}

/// Why the command ends at once.
enum End {
    Failed(OsString),
    Usage(OsString),
}
impl From<String> for End {
    fn from(reason: String) -> Self {
        Self::Failed(reason.into())
    }
}

#[derive(Default)]
struct Remover {
    out: Reports,
    verbose: bool,
    failed: bool,
}

impl Remover {
    fn complain(&mut self, pieces: &[&[u8]]) {
        self.failed = true;
        let _ = io::stderr().lock().write_all(&[b"ipcrm: ", pieces.concat().as_slice(), b"\n"].concat());
    }

    /// Remove an object by its identifier. The original's message for one that
    /// was found by its key says "key", though it shows the identifier.
    fn id(&mut self, kind: Ipc, id: i32, by_key: bool) -> Result<(), End> {
        if self.verbose {
            let what = match kind {
                Ipc::Memory => "shared memory segment",
                Ipc::Queue => "message queue",
                Ipc::Semaphore => "semaphore",
            };
            self.out.line(format_args!("removing {what} id `{id}'"));
        }
        let label = if by_key { "key" } else { "id" };
        match ipc_ctl(kind, id, Query::Remove) {
            Ok(_) => {}
            Err(e) if ipc_missing(&e) => self.complain(&[format!("invalid {label} ({id})").as_bytes()]),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.complain(&[format!("permission denied for {label} ({id})").as_bytes()]);
            }
            Err(e) => return Err(format!("{label} failed: {}", bu_diag::file_error(&e)).into()),
        }
        Ok(())
    }

    fn key(&mut self, kind: Ipc, text: &OsStr) -> Result<(), End> {
        let number = key(text).map_err(|bad| {
            let reason = if bad == Bad::Range { format!(": {RANGE_TEXT}") } else { String::new() };
            let mut message = OsString::from("failed to parse argument: '");
            message.push(text);
            message.push(format!("'{reason}"));
            End::Failed(message)
        })?;
        if number == 0 {
            self.complain(&[b"illegal key (", text.as_bytes(), b")"]);
            return Ok(());
        }
        // The original drops the bits that a key does not have, and could then
        // remove an object that nobody named.
        let found = match narrow(number, ipc_key_bits(kind)) {
            Some(number) => ipc_find(kind, number),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        match found {
            Ok(id) => self.id(kind, id, true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.complain(&[b"invalid key (", text.as_bytes(), b")"]);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.complain(&[b"permission denied for key (", text.as_bytes(), b")"]);
                Ok(())
            }
            Err(e) => Err(format!("key failed: {}", bu_diag::file_error(&e)).into()),
        }
    }

    fn name(&mut self, kind: Named, name: &[u8], listed: bool) -> Result<(), End> {
        // Anybody may choose the name of an object, so it must not move the cursor.
        let shown = bu_table::escape(name, b"");
        let shown = shown.as_slice();
        if self.verbose {
            let what = match kind {
                Named::Memory => "shared memory",
                Named::Queue => "message queue",
                Named::Semaphore => "semaphore",
            };
            // --all says it twice in the original.
            for _ in 0..=usize::from(listed) {
                self.out.bytes(&[format!("removing POSIX {what} `").as_bytes(), shown, b"'\n"]);
            }
        }
        match posix_ipc::remove(kind, name) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.complain(&[b"name `", shown, b"' not found"]),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.complain(&[b"permission denied for name `", shown, b"'"]);
            }
            // One that cannot go keeps none of the others.
            Err(e) if listed => {
                self.complain(&[b"name `", shown, format!("' failed: {}", bu_diag::file_error(&e)).as_bytes()]);
            }
            Err(e) => return Err(format!("name failed: {}", bu_diag::file_error(&e)).into()),
        }
        Ok(())
    }

    fn all(&mut self, kind: Kind) -> Result<(), End> {
        match kind {
            SystemV(kind) => {
                for (id, _) in ipc_entries(kind).map_err(|e| bu_diag::file_error(&e).to_string())? {
                    self.id(kind, id, false)?;
                }
            }
            Posix(kind) => {
                let folder = if kind == Named::Queue { "/dev/mqueue" } else { "/dev/shm" };
                for name in names(kind, folder).map_err(|e| bu_diag::file_error(&e).to_string())? {
                    self.name(kind, &name, true)?;
                }
            }
        }
        Ok(())
    }
}

/// The POSIX objects of a kind. shm_overview(7), sem_overview(7), and
/// mq_overview(7) say where Linux shows them. A semaphore that the caller may not
/// use and a queue that it may not read are left out, as in the original. So is a
/// directory, where the original ends.
fn names(kind: Named, folder: &str) -> io::Result<Vec<Vec<u8>>> {
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let files = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        files => files?,
    };
    let mut names = Vec::new();
    for file in files {
        let file = file?;
        let name = file.file_name();
        let name = name.as_bytes();
        // One that has gone since needs nothing more.
        let Ok(what) = file.file_type() else { continue };
        // Anybody can put a named pipe or a link there, so only a file is opened.
        let open = |write| -> Option<File> {
            if !what.is_file() {
                return None;
            }
            let flags = (OpenFlags::NONBLOCK | OpenFlags::NOFOLLOW) as i32;
            File::options().read(true).write(write).custom_flags(flags).open(file.path()).ok()
        };
        match (kind, name.strip_prefix(b"sem.")) {
            (Named::Memory, None) if !what.is_dir() => names.push(name.to_vec()),
            (Named::Semaphore, Some(name)) if open(true).is_some_and(semaphore) => names.push(name.to_vec()),
            (Named::Queue, _) if open(false).is_some() => names.push([b"/", name].concat()),
            _ => {}
        }
    }
    Ok(names)
}

/// Whether a file holds a sem_t, as sem_open(3) of a 64-bit Debian leaves it: 32 bytes,
/// which are the value, how many wait, the flag of a semaphore that processes share, and
/// zeros. Shared memory may have such a name too, and nobody asked to remove that.
fn semaphore(file: File) -> bool {
    let mut content = Vec::new();
    let read = file.take(33).read_to_end(&mut content);
    let flag = [0x80u32.to_ne_bytes(), [0; 4]].concat();
    read.is_ok() && content.len() == 32 && content[8..16] == flag && content[16..].iter().all(|&byte| byte == 0)
}

/// strtoul(3) in base 0: spaces and a sign may come first. A number of 64 bits
/// wraps, so that both -1 and 18446744073709551615 are a key with every bit.
fn key(text: &OsStr) -> Result<i64, Bad> {
    let text = text.to_str().ok_or(Bad::Invalid)?;
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, radix) = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None if text.starts_with('0') => (text, 8),
        None => (text, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(Bad::Invalid);
    }
    let number = u64::from_str_radix(digits, radix).map_err(|_| Bad::Range)?;
    Ok(if negative { number.wrapping_neg() } else { number } as i64)
}

/// The key of so many bits that a number stands for, with its sign. ipcs(1)
/// shows the bits, so a number without a sign may be a negative key's.
fn narrow(number: i64, bits: u32) -> Option<i64> {
    let unused = 64 - bits;
    let short = number << unused >> unused;
    (short == number || number as u64 <= u64::MAX >> unused).then_some(short)
}

fn identifier(text: &OsStr) -> Result<i32, End> {
    bu_intarg::int32(text).map_err(|bad| bu_intarg::message("failed to parse argument", text, bad).into())
}

/// ipcrm KIND ID...
fn old_form(remover: &mut Remover, words: &[OsString]) -> Result<(), End> {
    let (word, ids) = words.split_first().ok_or_else(|| End::Usage("bad usage".into()))?;
    let Some(SystemV(kind)) = kind(word) else {
        let mut message = OsString::from("unknown argument: ");
        message.push(word);
        return Err(End::Usage(message));
    };
    if ids.is_empty() {
        return Err(End::Usage("not enough arguments".into()));
    }
    for text in ids {
        match bu_intarg::int32(text) {
            Ok(id) => remover.id(kind, id, false)?,
            Err(_) => remover.complain(&[b"invalid id: ", text.as_bytes()]),
        }
    }
    Ok(())
}

fn run(remover: &mut Remover, args: &[OsString]) -> Result<Option<&'static str>, End> {
    if args.first().is_none_or(|word| !word.as_bytes().starts_with(b"-")) {
        return old_form(remover, args).map(|()| None);
    }
    let (parsed, end) = bu_opt::getopt_partial(OPTIONS, args);
    let mut all = None;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" | "version" => return Ok(Some(option.name)),
            // From here on, but --all comes last wherever it stands.
            "verbose" => remover.verbose = true,
            "all" => {
                let every: &[_] = &KINDS;
                // The original also takes -a=shm.
                let word = option.value.map(|word| OsStr::from_bytes(word.as_bytes().strip_prefix(b"=").unwrap_or(word.as_bytes())));
                all = Some(match word {
                    None => every,
                    Some(word) => match KINDS.iter().position(|(name, _)| word == *name) {
                        Some(at) => &KINDS[at..=at],
                        None => {
                            let mut message = OsString::from("unknown argument: ");
                            message.push(word);
                            return Err(End::Failed(message));
                        }
                    },
                });
            }
            "shmem-id" => remover.id(Ipc::Memory, identifier(value)?, false)?,
            "queue-id" => remover.id(Ipc::Queue, identifier(value)?, false)?,
            "semaphore-id" => remover.id(Ipc::Semaphore, identifier(value)?, false)?,
            "shmem-key" => remover.key(Ipc::Memory, value)?,
            "queue-key" => remover.key(Ipc::Queue, value)?,
            "semaphore-key" => remover.key(Ipc::Semaphore, value)?,
            "posix-shmem" => remover.name(Named::Memory, value.as_bytes(), false)?,
            "posix-mqueue" => remover.name(Named::Queue, value.as_bytes(), false)?,
            _ => remover.name(Named::Semaphore, value.as_bytes(), false)?,
        }
    }
    end.map_err(End::Usage)?;
    if let Some(extra) = parsed.operands.first() {
        let mut message = OsString::from("unknown argument: ");
        message.push(extra);
        return Err(End::Usage(message));
    }
    for (_, kind) in all.unwrap_or_default() {
        // Only Linux and Breenix show the POSIX objects, so a plain -a leaves them elsewhere.
        let hidden = matches!(kind, Posix(_)) && !cfg!(any(target_os = "linux", target_os = "breenix"));
        if hidden && all.is_some_and(|kinds| kinds.len() > 1) {
            continue;
        }
        remover.all(*kind)?;
    }
    Ok(None)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let diag = Diagnostics(NAME);
    let mut remover = Remover::default();
    let status = match run(&mut remover, &args) {
        Ok(Some("help")) => return diag.help(HELP, 0),
        Ok(Some(_)) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        Ok(None) => u8::from(remover.failed).into(),
        Err(End::Usage(reason)) => diag.usage_os(&reason, 1),
        Err(End::Failed(reason)) => {
            remover.complain(&[reason.as_bytes()]);
            ExitCode::FAILURE
        }
    };
    remover.out.finish(&diag, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What anybody can put beside the objects of a user who removes them all.
    #[test]
    #[cfg(target_os = "linux")]
    fn all_takes_only_objects() {
        let folder = std::env::temp_dir().join(format!("ipcrm-{}", std::process::id()));
        fs::create_dir_all(folder.join("directory")).unwrap();
        let mut semaphore = [0; 32];
        // Shared memory that is named like a semaphore, and is as long as one.
        fs::write(folder.join("sem.memory"), semaphore).unwrap();
        (semaphore[0], semaphore[8]) = (3, 0x80);
        fs::write(folder.join("sem.jobs"), semaphore).unwrap();
        fs::write(folder.join("sem.long"), [semaphore, [0; 32]].concat()).unwrap();
        fs::write(folder.join("memory"), "").unwrap();
        let names = |kind| names(kind, folder.to_str().unwrap()).unwrap();
        assert_eq!(names(Named::Semaphore), [b"jobs"]);
        assert_eq!(names(Named::Memory), [b"memory"]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn keys_are_whole() {
        let key = |text: &str, bits| super::key(OsStr::new(text)).map(|number| narrow(number, bits));
        for bits in [32, 64] {
            for (text, number) in [("42", 42), ("0x2a", 42), ("052", 42), (" +42", 42), ("-1", -1)] {
                assert_eq!(key(text, bits), Ok(Some(number)), "{text}");
            }
            for bad in ["", "08", "0x", "0x5z", "zz"] {
                assert_eq!(key(bad, bits), Err(Bad::Invalid), "{bad}");
            }
            assert_eq!(key("0x1ffffffffffffffff", bits), Err(Bad::Range));
        }
        assert_eq!(key("0xfffffffe", 32), Ok(Some(-2)));
        assert_eq!(key("0xfffffffe", 64), Ok(Some(0xffff_fffe)));
        assert_eq!(key("0xfffffffffffffffe", 64), Ok(Some(-2)));
        // The low half of a wide key is another key, not this one.
        for wide in ["0x10000002a", "4294967338"] {
            assert_eq!(key(wide, 32), Ok(None));
            assert_eq!(key(wide, 64), Ok(Some(0x1_0000_002a)));
        }
    }
}
