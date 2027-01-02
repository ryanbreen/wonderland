//! ipcs(1)
#![forbid(unsafe_code)]
use bu_sys::sysinfo::{ipc_ctl, ipc_entries, ipc_key, Ipc, Query};

fn refusal(e: std::io::Error) -> String {
    match cfg!(target_os = "macos") && e.kind() == std::io::ErrorKind::Unsupported {
        true => "not supported on macOS, where /usr/bin/ipcs lists them".into(),
        false => bu_diag::file_error(&e),
    }
}

fn kind(tag: &str) -> Ipc {
    match tag {
        "msg" => Ipc::Queue,
        "shm" => Ipc::Memory,
        "sem" => Ipc::Semaphore,
        _ => unreachable!(),
    }
}
use bu_opt::{Arg::*, Spec};
use std::{ffi::OsString, io::Write};
pub fn main(argv: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = if let Err(e) = run(argv, &mut out) {
        let _ = std::io::stderr()
            .lock()
            .write_all(&[b"ipcs: " as &[u8], e.as_encoded_bytes(), b"\n"].concat());
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    };
    out.finish(&bu_diag::Diagnostics(env!("CARGO_PKG_NAME")), status)
}
fn run(argv: impl Iterator<Item = OsString>, out: &mut bu_diag::Reports) -> Result<(), OsString> {
    let args: Vec<_> = argv.skip(1).collect();
    // The original acts on its options in order, and passes over operands.
    let (parsed, end) = bu_opt::getopt_partial(
        &[
            Spec::new("shmems", Some('m'), Flag),
            Spec::new("queues", Some('q'), Flag),
            Spec::new("semaphores", Some('s'), Flag),
            Spec::new("all", Some('a'), Flag),
            Spec::new("id", Some('i'), Required),
            Spec::new("creator", Some('c'), Flag),
            Spec::new("limits", Some('l'), Flag),
            Spec::new("pid", Some('p'), Flag),
            Spec::new("summary", Some('u'), Flag),
            Spec::new("time", Some('t'), Flag),
            Spec::new("human", None, Flag),
            Spec::new("bytes", Some('b'), Flag),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
    );
    for opt in &parsed.options {
        match opt.name {
            "help" => {
                out.bytes(&[HELP.as_bytes()]);
                return Ok(());
            }
            "version" => {
                out.line(format_args!(
                    "{}",
                    bu_diag::version_line("ipcs", env!("CARGO_PKG_VERSION"))
                ));
                return Ok(());
            }
            _ => {}
        }
    }
    if let Err(mut reason) = end {
        reason.push("\nTry 'ipcs --help' for more information.");
        return Err(reason);
    }
    let mut tags = vec![];
    let mut mode = "";
    let mut id = None;
    let mut unit = Unit::Default;
    for opt in parsed.options {
        match opt.name {
            "all" => tags.extend(["msg", "shm", "sem"]),
            "queues" => tags.push("msg"),
            "shmems" => tags.push("shm"),
            "semaphores" => tags.push("sem"),
            "id" => {
                let value = opt.value.unwrap();
                id = Some(
                    bu_intarg::int32(value)
                        .map_err(|bad| bu_intarg::message("failed to parse id argument", value, bad))?,
                )
            }
            "bytes" => unit = Unit::Bytes,
            "human" => unit = Unit::Human,
            v => mode = v,
        }
    }
    let human = unit == Unit::Human;
    tags.sort_unstable();
    tags.dedup();
    if id.is_some() && tags.len() != 1 {
        return Err("when using an ID, a single resource must be specified".into());
    }
    let zone = if mode == "time" || id.is_some() {
        bu_time::Zone::load(std::env::var("TZ").ok().as_deref()).map_err(|_| "invalid time zone")?
    } else {
        bu_time::Zone::utc()
    };
    let proc = bu_proc::Proc::new("/");
    let (users, groups) = (proc.names(false), proc.names(true));
    let user = |id: u32| users.get(id).unwrap_or_else(|| id.to_string().into_bytes());
    let group = |id: u32| groups.get(id).unwrap_or_else(|| id.to_string().into_bytes());
    if cfg!(target_os = "macos") {
        // Nothing is listed there, so no heading comes before the refusal.
        ipc_entries(Ipc::Memory).map_err(refusal)?;
    }
    for tag in ["msg", "shm", "sem"] {
        if !tags.is_empty() && !tags.contains(&tag) {
            continue;
        }
        if let Some(n) = id {
            // The list has the objects that the caller may not read too.
            let found = ipc_entries(kind(tag)).map_err(refusal)?;
            let Some((_, r)) = found.into_iter().find(|(id, _)| *id == n) else {
                bu_sys::eprintln!("ipcs: id {n} not found");
                return Ok(());
            };
            detail(out, tag, n, &r, &zone, human)?;
            continue;
        }
        if matches!(mode, "limits" | "summary") {
            info(out, tag, mode == "limits", unit).map_err(refusal)?;
            continue;
        }
        if mode == "pid" && tag == "sem" {
            out.line(format_args!(""));
            continue;
        }
        let title = match tag {
            "msg" => "Message Queues",
            "shm" => "Shared Memory Segments",
            _ => "Semaphore Arrays",
        };
        let label = match tag {
            "msg" => "msqid",
            "shm" => "shmid",
            _ => "semid",
        };
        match mode {
            "creator" => {
                let title = if tag == "shm" {
                    "Shared Memory Segment"
                } else {
                    title
                };
                out.line(format_args!("\n------ {title} Creators/Owners --------"));
                out.line(format_args!(
                    "{label:<10} perms      cuid       cgid       uid        gid       "
                ));
            }
            "pid" => {
                let (name, fields) = if tag == "msg" {
                    (title, "lspid      lrpid     ")
                } else {
                    ("Shared Memory Creator/Last-op", "cpid       lpid      ")
                };
                out.line(format_args!("\n------ {name} PIDs --------"));
                out.line(format_args!("{label:<10} owner      {fields}"));
            }
            "time" => {
                let (name,fields)=match tag {
                    "msg"=>("Message Queues Send/Recv/Change","msqid    owner      send                 recv                 change              "),
                    "shm"=>("Shared Memory Attach/Detach/Change","shmid      owner      attached             detached             changed             "),
                    _=>("Semaphore Operation/Change","semid    owner      last-op                    last-changed              ")
                };
                out.line(format_args!("\n------ {name} Times --------\n{fields}"));
            }
            _ => {
                let fields = match (tag, human) {
                    ("msg", true) => "size         messages    ",
                    ("msg", false) => "used-bytes   messages    ",
                    ("shm", true) => "size       nattch     status      ",
                    ("shm", false) => "bytes      nattch     status      ",
                    _ => "nsems     ",
                };
                out.line(format_args!("\n------ {title} --------"));
                out.line(format_args!(
                    "key        {label:<10} owner      perms      {fields}"
                ));
            }
        }
        for (n, r) in ipc_entries(kind(tag)).map_err(refusal)? {
            let key = ipc_key(&r);
            let owner = (r[0] >> 32) as u32;
            let mode_bits = mode_and_state(&r) & 0o777;
            if mode == "creator" {
                out.bytes(&[format!("{n:<10} {mode_bits:<10o}").as_bytes()]);
                for name in [user((r[1] >> 32) as u32), group(r[2] as u32), user(owner), group(r[1] as u32)] {
                    out.bytes(&[b" ", &pad(name)]);
                }
                out.line(format_args!(""));
                continue;
            }
            if matches!((mode, tag), ("time", "msg" | "sem") | ("pid", "msg")) {
                out.bytes(&[format!("{n:<8} ").as_bytes()])
            } else if mode == "pid" || mode == "time" {
                out.bytes(&[format!("{n:<10} ").as_bytes()])
            } else {
                out.bytes(&[format!("0x{key:08x} {n:<10} ").as_bytes()])
            }
            out.bytes(&[&pad(user(owner)), b" "]);
            if mode == "pid" {
                let pair = r[if tag == "msg" { 12 } else { 10 }];
                let (first, last) = (pair as u32, pair >> 32);
                match tag {
                    "msg" => out.line(format_args!(" {first:>5}     {last:>5}")),
                    _ => out.line(format_args!("{first:<10} {last:<10}")),
                }
                continue;
            }
            if mode == "time" {
                let date = |sec| date(&zone, sec, tag == "sem");
                match tag {
                    "msg" => out.line(format_args!(
                        "{:<20} {:<20} {:<20}",
                        date(r[6]),
                        date(r[7]),
                        date(r[8])
                    )),
                    "shm" => out.line(format_args!(
                        "{:<20} {:<20} {:<20}",
                        date(r[7]),
                        date(r[8]),
                        date(r[9])
                    )),
                    _ => out.line(format_args!(
                        " {:<26} {:<26}",
                        date(r[6]),
                        date(r[if cfg!(target_arch = "x86_64") { 8 } else { 7 }])
                    )),
                }
                continue;
            }
            out.bytes(&[format!("{mode_bits:<10o} ").as_bytes()]);
            match tag {
                "msg" if human => out.line(format_args!("{:>6}       {:<12}", size(r[9], true), r[10])),
                "msg" => out.line(format_args!("{:<12} {:<12}", r[9], r[10])),
                "shm" => {
                    let size = if human { format!("{:>6}    ", size(r[6], true)) } else { format!("{:<10}", r[6]) };
                    // shmctl(2): SHM_DEST and SHM_LOCKED.
                    let state = |bit, name| if mode_and_state(&r) & bit != 0 { name } else { "" };
                    out.line(format_args!(
                        "{size} {:<10} {:<6} {:<6}",
                        r[11],
                        state(0o1000, "dest"),
                        state(0o2000, "locked")
                    ))
                }
                _ => out.line(format_args!("{:<10}", sems(&r))),
            }
        }
    }
    out.line(format_args!(""));
    Ok(())
}
/// Text in a column of 10. bu_proc has names as bytes, which `format!` cannot pad.
fn pad(mut name: Vec<u8>) -> Vec<u8> {
    name.resize(name.len().max(10), b' ');
    name
}

fn mode_and_state(r: &[u64; 16]) -> u64 {
    r[2] >> 32
}

/// How to show sizes. The last of -b and --human counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Default,
    Bytes,
    Human,
}

const HELP: &str = "Usage: ipcs [-mqsa] [-c|-l|-p|-t|-u] [-b|--human]
       ipcs {-m|-q|-s} -i ID
List the System V objects that processes use to communicate.

  -m, --shmems      shared memory segments
  -q, --queues      message queues
  -s, --semaphores  semaphore sets
  -a, --all         all three (the default)
  -i, --id ID       everything about the object with this identifier
  -c, --creator     who made and who owns each object
  -l, --limits      the limits of the system
  -p, --pid         the processes that made an object or used it last
  -t, --time        when an object was used and changed
  -u, --summary     how much is in use
  -b, --bytes       sizes in bytes
      --human       sizes with a unit
  -h, --help        show this help and exit
  -V, --version     show the version and exit
";

// libc crate ipc_perm, msqid_ds, shmid_ds and semid_ds on the two
// little-endian LP64 targets. x86 pads both semaphore timestamps.
fn sems(r: &[u64; 16]) -> u64 {
    r[if cfg!(target_arch = "x86_64") { 10 } else { 8 }]
}
fn detail(
    out: &mut bu_diag::Reports,
    tag: &str,
    id: i32,
    r: &[u64; 16],
    zone: &bu_time::Zone,
    human: bool,
) -> Result<(), String> {
    let uid = r[0] >> 32;
    let gid = r[1] as u32;
    let cuid = r[1] >> 32;
    let cgid = r[2] as u32;
    let mode = mode_and_state(r) & 0xffff;
    let perms = mode & 0o777;
    let time = |i: usize| date(zone, r[i], true);
    match tag {
        "msg" => {
            out.line(format_args!("\nMessage Queue msqid={id}\nuid={uid}\tgid={gid}\tcuid={cuid}\tcgid={cgid}\tmode=0{mode:o}"));
            let unit = if human { "size" } else { "bytes" };
            out.line(format_args!(
                "c{unit}={}\tq{unit}={}\tqnum={}\tlspid={}\tlrpid={}",
                size(r[9], human),
                size(r[11], human),
                r[10],
                r[12] as u32,
                r[12] >> 32
            ));
            out.line(format_args!(
                "send_time={:<26}\nrcv_time={:<26}\nchange_time={:<26}",
                time(6),
                time(7),
                time(8)
            ));
        }
        "shm" => {
            out.line(format_args!("\nShared memory Segment shmid={id}\nuid={uid}\tgid={gid}\tcuid={cuid}\tcgid={cgid}"));
            out.line(format_args!("mode=0{mode:o}\taccess_perms=0{perms:o}"));
            out.line(format_args!(
                "{}={}\tlpid={}\tcpid={}\tnattch={}",
                if human { "size" } else { "bytes" },
                size(r[6], human),
                r[10] >> 32,
                r[10] as u32,
                r[11]
            ));
            out.line(format_args!(
                "att_time={:<26}\ndet_time={:<26}\nchange_time={:<26}",
                time(7),
                time(8),
                time(9)
            ));
        }
        _ => {
            // Only who may read the set may see these, so ask before anything is shown.
            let values = (0..sems(r)).map(|index| bu_sys::sysinfo::semaphore_status(id, index));
            let values = values
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("semctl(GETVAL) failed: {}", bu_diag::file_error(&e)))?;
            out.line(format_args!(
                "\nSemaphore Array semid={id}\nuid={uid}\t gid={gid}\t cuid={cuid}\t cgid={cgid}"
            ));
            out.line(format_args!(
                "mode=0{mode:o}, access_perms=0{perms:o}\nnsems = {}",
                sems(r)
            ));
            out.line(format_args!(
                "otime = {:<26}\nctime = {:<26}",
                time(6),
                time(if cfg!(target_arch = "x86_64") { 8 } else { 7 })
            ));
            out.line(format_args!(
                "semnum     value      ncount     zcount     {:<10}",
                "pid"
            ));
            for (index, [value, ncount, zcount, pid]) in values.into_iter().enumerate() {
                out.line(format_args!(
                    "{index:<10} {value:<10} {ncount:<10} {zcount:<10} {pid:<10}"
                ));
            }
        }
    }
    Ok(())
}
fn info(
    out: &mut bu_diag::Reports,
    tag: &str,
    limits: bool,
    unit: Unit,
) -> std::io::Result<()> {
    let human = unit == Unit::Human;
    // The label names the unit, unless each size does.
    let (bytes, larger, scale) = match unit {
        Unit::Default => (" (bytes)", " (kbytes)", 1024),
        Unit::Bytes => (" (bytes)", " (bytes)", 1),
        Unit::Human => ("", "", 1),
    };
    let (_, r) = ipc_ctl(
        kind(tag),
        0,
        if limits { Query::Limits } else { Query::Usage },
    )?;
    // msgctl(2), semctl(2) pack pairs of int fields in each word.
    match (tag, limits) {
        ("msg", true) => {
            out.line(format_args!("\n------ Messages Limits --------"));
            out.line(format_args!("max queues system wide = {}", r[2] as u32));
            out.line(format_args!(
                "max size of message{bytes} = {}",
                size(r[1] & 0xffff_ffff, human)
            ));
            out.line(format_args!(
                "default max size of queue{bytes} = {}",
                size(r[1] >> 32, human)
            ));
        }
        ("sem", true) => {
            out.line(format_args!("\n------ Semaphore Limits --------"));
            out.line(format_args!("max number of arrays = {}", r[0] >> 32));
            out.line(format_args!("max semaphores per array = {}", r[2] as u32));
            out.line(format_args!("max semaphores system wide = {}", r[1] as u32));
            out.line(format_args!("max ops per semop call = {}", r[2] >> 32));
            out.line(format_args!("semaphore max value = {}", r[4] as u32));
        }
        ("shm", true) => {
            out.line(format_args!("\n------ Shared Memory Limits --------"));
            out.line(format_args!("max number of segments = {}", r[2]));
            out.line(format_args!("max seg size{larger} = {}", size(r[0] / scale, human)));
            let page = bu_sys::configuration::system(30)?.and_then(|n| u64::try_from(n).ok()).unwrap_or(4096);
            out.line(format_args!("max total shared memory{larger} = {}", size(total(r[4], page / scale), human)));
            out.line(format_args!("min seg size{bytes} = {}", size(r[1], human)));
        }
        ("msg", false) => {
            out.line(format_args!("\n------ Messages Status --------"));
            out.line(format_args!(
                "allocated queues = {}\nused headers = {}",
                r[0] as u32,
                r[0] >> 32
            ));
            let used = r[3] & 0xffff_ffff;
            match unit {
                Unit::Default => out.line(format_args!("used space = {used} bytes")),
                _ => out.line(format_args!("used space{bytes} = {}", size(used, human))),
            }
        }
        ("sem", false) => {
            out.line(format_args!("\n------ Semaphore Status --------"));
            out.line(format_args!(
                "used arrays = {}\nallocated semaphores = {}",
                r[3] >> 32,
                r[4] >> 32
            ));
        }
        _ => {
            out.line(format_args!("\n------ Shared Memory Status --------"));
            out.line(format_args!(
                "segments allocated {}\npages allocated {}",
                r[0], r[1]
            ));
            // FreeBSD does not publish these two for a segment.
            let pages = |n: u64| {
                if n == u64::MAX {
                    "unknown".into()
                } else {
                    n.to_string()
                }
            };
            out.line(format_args!(
                "pages resident  {}\npages swapped   {}",
                pages(r[2]),
                pages(r[3])
            ));
            out.line(format_args!(
                "Swap performance: {} attempts\t {} successes",
                r[4], r[5]
            ));
        }
    }
    Ok(())
}

fn date(zone: &bu_time::Zone, sec: u64, full: bool) -> String {
    if sec == 0 {
        return "Not set".into();
    }
    bu_time::Timestamp::new(sec as i64, 0)
        .and_then(|t| zone.format(t, if full { "%a %b %e %T %Y" } else { "%b %e %T" }))
        .unwrap_or_else(|_| sec.to_string())
}

fn size(n: u64, human: bool) -> String {
    if human { bu_table::size(n) } else { n.to_string() }
}

/// The size of so many pages, or the largest that fits in a word. The usual
/// limit on all of the shared memory is more than that.
fn total(pages: u64, page: u64) -> u64 {
    pages.checked_mul(page).unwrap_or(u64::MAX / page * page)
}

#[test]
fn a_limit_in_pages_is_shown_as_a_size() {
    assert_eq!(total(10, 4), 40);
    // Linux's default SHMALL, in ipcs of util-linux 2.41.5.
    let most = 18446744073692774399;
    assert_eq!(total(most, 4), 18446744073709551612);
    assert_eq!(total(most, 4096), 18446744073709547520);
}
