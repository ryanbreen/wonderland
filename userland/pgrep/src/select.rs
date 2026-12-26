use super::*;
use std::{io::Read, rc::Rc};

#[test]
fn list_full_keeps_empty_arguments_and_non_utf8() {
    let mut output = Vec::new();
    let argv = [b"tool".to_vec(), vec![], vec![0xff]];
    write_args(&mut output, b"tool", &argv, false).unwrap();
    assert_eq!(output, b" tool  \xff");
}

fn write_args(out: &mut impl Write, comm: &[u8], argv: &[Vec<u8>], quote: bool) -> io::Result<()> {
    if argv.is_empty() {
        out.write_all(b" [")?;
        out.write_all(comm)?;
        out.write_all(b"]")?;
    }
    for arg in argv {
        out.write_all(b" ")?;
        if quote {
            out.write_all(&bu_quote::Style::Shell.quote_bytes(arg))?
        } else {
            out.write_all(arg)?
        }
    }
    Ok(())
}

/// The selector options. In procps 4.0.4 the three commands share the long names, and each
/// has the letters of its own options alone. So pkill and pidwait refuse -l and -a, and
/// take --list-full, for what their -e shows.
pub fn options(name: &str) -> Vec<Spec> {
    let (list, send) = (name == "pgrep", name == "pkill");
    let mut table = vec![
        Spec::new("env", None, Required),
        Spec::new("lightweight", (!send).then_some('w'), Flag),
        Spec::new("logpidfile", Some('L'), Flag),
        Spec::new("queue", send.then_some('q'), Required),
        Spec::new("ignore-ancestors", Some('A'), Flag),
        Spec::new("count", Some('c'), Flag),
        Spec::new("delimiter", list.then_some('d'), Required),
        Spec::new("echo", (!list).then_some('e'), Flag),
        Spec::new("full", Some('f'), Flag),
        Spec::new("pidfile", Some('F'), Required),
        Spec::new("pgroup", Some('g'), Required),
        Spec::new("group", Some('G'), Required),
        Spec::new("require-handler", Some('H'), Flag),
        Spec::new("ignore-case", Some('i'), Flag),
        Spec::new("mrelease", Some('m'), Flag),
        Spec::new("newest", Some('n'), Flag),
        Spec::new("oldest", Some('o'), Flag),
        Spec::new("older", Some('O'), Required),
        // --pid is short for --pidfile there.
        Spec::short_value("pid", 'p'),
        Spec::new("parent", Some('P'), Required),
        Spec::new("runstates", Some('r'), Required),
        Spec::new("session", Some('s'), Required),
        Spec::new("terminal", Some('t'), Required),
        Spec::new("euid", Some('u'), Required),
        Spec::new("uid", Some('U'), Required),
        Spec::new("inverse", None, Flag),
        Spec::new("exact", Some('x'), Flag),
        Spec::new("cgroup", None, Required),
        Spec::new("nslist", None, Required),
        Spec::new("signal", None, Required),
        Spec::new("ns", None, Required),
        Spec::new("list-full", list.then_some('a'), Flag),
        Spec::new("list-name", list.then_some('l'), Flag),
    ];
    if list {
        table.push(Spec::new("shell-quote", Some('Q'), Flag));
        table.push(Spec::new("quiet", None, Flag));
    }
    table
}

pub const HELP: &str =
    "Filter by process name or use -f for the command line. -x requires a whole match.
-i folds case, -A skips ancestors, -n picks the newest and -o the oldest.
-P parent  -p PID  -F PID file  -g group ID  -s session  -t terminal
-u effective user  -U real user  -G real group  -r states  -O minimum age in seconds
-H require a handler for --signal (default TERM)  -c print a count
pgrep: -l show names, -a show arguments, -Q quote them, -d set a separator, --quiet omit output
--env NAME[=VALUE],... selects by environment, --cgroup PATH,... by cgroup v2 path.
--ns PID selects by namespaces: cgroup,ipc,mnt,net,pid,time, or those of --nslist, also user,uts.
The last of a selector that is given twice counts.
-L requires a locked -F file.
pgrep and pidwait: -w selects individual threads, as --lightweight does for pkill.
pkill: -q INTEGER queues a value. -SIGNAL or --signal selects the signal, -e reports deliveries
pidwait: -e names each process first
--list-full makes -e of pkill and pidwait show the command line.
Use --inverse for the complement (-v also works outside pkill).";

#[derive(Default)]
struct Filter<'a> {
    env: Vec<&'a [u8]>,
    cgroup: Vec<&'a [u8]>,
    parent: Vec<u32>,
    pid: Vec<u32>,
    group: Vec<u32>,
    session: Vec<u32>,
    uid: Vec<u32>,
    euid: Vec<u32>,
    gid: Vec<u32>,
    states: Vec<u8>,
    tty: Vec<&'a [u8]>,
    handler: Option<i32>,
    before: Option<i128>,
    namespaces: Vec<(&'static str, u64)>,
}

/// A name in the list of --nslist, from namespaces(7).
fn space(word: &[u8]) -> io::Result<&'static str> {
    if word.is_empty() {
        return Err(syntax("--nslist has an empty name"));
    }
    ["cgroup", "ipc", "mnt", "net", "pid", "time", "user", "uts"]
        .into_iter()
        .find(|name| name.as_bytes() == word)
        .ok_or_else(|| invalid("invalid namespace", word))
}

/// The arguments of a process, which all its threads have.
type Arguments = Rc<Vec<Vec<u8>>>;

/// The namespace that the process of a command line's word is in.
pub(super) fn namespace(proc: &Proc, word: &[u8], name: &str) -> io::Result<u64> {
    let pid = number(word).ok_or_else(|| invalid("invalid process ID", word))?;
    proc.namespace(pid, name).ok_or_else(|| {
        io::Error::other(format!("cannot read the {name} namespace of process {pid}"))
    })
}

/// What to say of a list without a word. No selector may stand for every process then.
fn without_words(option: &str) -> Option<&'static str> {
    Some(match option {
        "euid" => "-u names no user",
        "uid" => "-U names no user",
        "group" => "-G names no group",
        "parent" => "-P names no process",
        "pid" => "-p names no process",
        "pgroup" => "-g names no process group",
        "session" => "-s names no session",
        "terminal" => "-t names no terminal",
        "runstates" => "-r names no process state",
        "cgroup" => "--cgroup names no cgroup",
        _ => return None,
    })
}

/// The whole seconds of -O. The original drops a fraction too. It also takes 5m for 5 seconds
/// and a word without a number for 0, which is every process.
fn age(raw: &[u8]) -> Option<u32> {
    let raw = raw.trim_ascii_start();
    let raw = raw.strip_prefix(b"+").unwrap_or(raw);
    let mut parts = raw.splitn(2, |&b| b == b'.');
    let whole = parts.next().filter(|digits| !digits.is_empty())?;
    let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    // No process is as old as a number that is too large.
    (digits(whole) && parts.next().is_none_or(digits)).then(|| number(whole).unwrap_or(u32::MAX))
}

fn includes(ids: &[u32], value: Option<u32>) -> bool {
    ids.is_empty() || value.is_some_and(|id| ids.contains(&id))
}

/// The signals that a process or a thread has handlers for, one bit for each. The mask in
/// proc_pid_stat(5) ends before the real-time signals. SigCgt of proc_pid_status(5) has all.
fn caught(proc: &Proc, place: &str, row: &Stat) -> u64 {
    let status = proc.status_at(place).ok();
    let mask = status.as_ref().and_then(|status| status.get(b"SigCgt"));
    mask.and_then(|mask| u64::from_str_radix(std::str::from_utf8(mask).ok()?, 16).ok())
        .or_else(|| row.field(34).map(|mask| mask as u64))
        .unwrap_or_default()
}

impl Filter<'_> {
    /// Whether a process is meant, or a thread of it. `place` is where proc(5) has that one,
    /// because a thread can have user and group IDs, a cgroup, and namespaces of its own.
    fn accepts(&self, proc: &Proc, pid: u32, place: &str, row: &Stat) -> bool {
        // proc_pid_stat(5): pgrp and session. proc_pid_status(5):
        // the first two UID columns are real and effective respectively.
        let field = |n| row.field(n).and_then(|v| u32::try_from(v).ok());
        let own = |key, column| {
            // Only Linux has the status of a thread.
            let whole = || owner(proc, &pid.to_string(), key, column);
            owner(proc, place, key, column).or_else(whole)
        };
        includes(&self.parent, Some(row.ppid))
            && includes(&self.pid, Some(pid))
            && includes(&self.group, field(5))
            && includes(&self.session, field(6))
            && (self.states.is_empty() || self.states.contains(&row.state))
            && (self.tty.is_empty() || self.tty.contains(&bu_proc::terminal(row.tty).as_bytes()))
            && self.before.is_none_or(|limit| start(row) <= limit)
            && self
                .handler
                .is_none_or(|sig| sig > 0 && caught(proc, place, row) >> (sig - 1) & 1 != 0)
            && (self.uid.is_empty() || includes(&self.uid, own(b"Uid", 0)))
            && (self.euid.is_empty() || includes(&self.euid, own(b"Uid", 1)))
            && (self.gid.is_empty() || includes(&self.gid, own(b"Gid", 0)))
            && (self.cgroup.is_empty() || self.in_cgroup(proc, place))
    }
    // cgroups(7): the cgroup v2 line of /proc/PID/cgroup is "0::PATH". An
    // unreadable file names no cgroup, so the process is not selected.
    fn in_cgroup(&self, proc: &Proc, place: &str) -> bool {
        proc.read(format!("{place}/cgroup")).is_ok_and(|data| {
            data.split(|&b| b == b'\n')
                .filter_map(|line| line.strip_prefix(b"0::"))
                .any(|path| self.cgroup.contains(&path))
        })
    }
}

/// The file of -F cannot be read, has no process ID, or lacks the lock that -L wants.
#[derive(Debug)]
pub(super) struct Invalid;
impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("pidfile not valid")
    }
}
impl std::error::Error for Invalid {}

fn locked(file: &fs::File) -> io::Result<bool> {
    if bu_sys::procinfo::record_locked(std::os::fd::AsFd::as_fd(file))? {
        return Ok(true);
    }
    // Shared probes coexist, so concurrent readers cannot validate a stale PID.
    // The fresh description drops its lock on return from pidfile.
    match file.try_lock_shared() {
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
        Ok(()) => Ok(false),
    }
}

fn pidfile(path: &OsStr, require_lock: bool) -> io::Result<Vec<u32>> {
    let mut data = Vec::new();
    if path == "-" {
        if require_lock {
            // Probe a separate description so the caller's stdin lock and
            // current file position are unchanged (proc_pid_fd(5)). macOS
            // and FreeBSD have no proc(5), and their /dev/stdin shares the
            // description, so reopen the file stdin names.
            #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
            let probe = fs::File::open(format!("/proc/{}/fd/0", std::process::id()))?;
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            let probe = match Proc::new("/").read_link("self/fd/0") {
                Ok(path) if path.is_absolute() => fs::File::open(path)?,
                _ => return Err(io::Error::other(Invalid)),
            };
            if !probe.metadata()?.is_file() || !locked(&probe)? {
                return Err(io::Error::other(Invalid));
            }
        }
        io::stdin().read_to_end(&mut data)?;
    } else {
        let mut file = fs::File::open(path)?;
        if require_lock && !locked(&file)? {
            return Err(io::Error::other(Invalid));
        }
        file.read_to_end(&mut data)?;
    }
    // What follows the ID is for its writer, such as the port in the file of a database.
    let first = data
        .split(u8::is_ascii_whitespace)
        .find(|word| !word.is_empty());
    let id = first.and_then(number).filter(|&id| id != 0);
    id.map(|id| vec![id])
        .ok_or_else(|| io::Error::other(Invalid))
}

/// The start time of a process that is `age` seconds old.
pub(super) fn cutoff(proc: &Proc, age: u32) -> io::Result<i128> {
    let uptime = String::from_utf8_lossy(&proc.read("uptime")?).into_owned();
    let seconds = uptime
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or_else(|| io::Error::other("invalid uptime"))?;
    // In the ticks of proc_pid_stat(5) field 22, which it is compared with.
    Ok(((seconds - f64::from(age)) * bu_proc::USER_HZ as f64).round() as i128)
}

#[test]
fn age_is_measured_in_the_ticks_of_the_start_time() {
    let (proc, _) = fixture("age", "worker");
    fs::write(proc.procfs().join("uptime"), "3600.00 0.00\n").unwrap();
    assert_eq!(cutoff(&proc, 60).unwrap(), 354_000);
    // 1.15 * 100 is less than 115 in binary.
    fs::write(proc.procfs().join("uptime"), "1.15 0.00\n").unwrap();
    assert_eq!(cutoff(&proc, 0).unwrap(), 115);
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

pub fn run(proc: &Proc, name: &str, args: Parsed<'_>, sig: i32) -> io::Result<bool> {
    let list = name == "pgrep";
    let send = name == "pkill";
    let has = |name: &str| args.options.iter().any(|o| o.name == name);
    let threads = has("lightweight");
    let usage = |what: &str| {
        let more = format!("{what}\nTry `{name} --help' for more information.");
        io::Error::new(io::ErrorKind::InvalidInput, more)
    };
    if has("logpidfile") && !has("pidfile") {
        return Err(usage("-L without -F makes no sense"));
    }
    let mut queue = None;
    let mut filter = Filter::default();
    let mut delim = b"\n".as_slice();
    let me = std::process::id();
    let mut criteria = false;
    let mut exclude = BTreeSet::from([me]);
    let mut namespaces_of = None;
    let mut spaces = None;
    let mut file = None;
    // The last of a selector that is given twice counts, as in procps 4.0.4.
    for opt in &args.options {
        let raw = opt.value.unwrap_or_default().as_bytes();
        let all_words = raw.split(|&b| b == b',');
        let words = all_words.clone().filter(|word| !word.is_empty());
        if let Some(message) = without_words(opt.name) {
            if words.clone().next().is_none() {
                return Err(syntax(message));
            }
        }
        match opt.name {
            "env" => {
                filter.env.clear();
                for word in all_words {
                    if word.is_empty() || word.starts_with(b"=") {
                        return Err(syntax("missing environment name"));
                    }
                    filter.env.push(word);
                }
            }
            "queue" if send => {
                queue = Some(
                    std::str::from_utf8(raw)
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                        .ok_or_else(|| syntax("invalid queue value"))?,
                );
                continue;
            }
            "cgroup" => filter.cgroup = words.collect(),
            "mrelease" => return Err(syntax("process_mrelease is unavailable")),
            "delimiter" => {
                delim = raw;
                continue;
            }
            "ignore-ancestors" => {
                exclude = ancestors(proc, me);
                continue;
            }
            "pidfile" => {
                if has("pid") {
                    return Err(syntax("cannot combine -F and -p"));
                }
                file = opt.value;
            }
            "parent" | "pid" | "pgroup" | "session" => {
                let what = match opt.name {
                    "parent" => "not a number",
                    "pid" => "invalid process ID",
                    "pgroup" => "invalid process group",
                    _ => "invalid session id",
                };
                let mut ids = Vec::new();
                for word in words {
                    let mut id = number(word).ok_or_else(|| match too_large(word) {
                        true => invalid("number too large", word),
                        false => invalid(what, word),
                    })?;
                    if id == 0 && matches!(opt.name, "pgroup" | "session") {
                        let field = if opt.name == "pgroup" { 5 } else { 6 };
                        id = proc
                            .stat(me)?
                            .field(field)
                            .ok_or_else(|| io::Error::other("missing process ID"))?
                            as u32
                    }
                    ids.push(id);
                }
                match opt.name {
                    "parent" => filter.parent = ids,
                    "pid" => filter.pid = ids,
                    "session" => filter.session = ids,
                    _ => filter.group = ids,
                }
            }
            "euid" | "uid" | "group" => {
                let id = |word| account(proc, word, opt.name == "group");
                let ids = words.map(id).collect::<io::Result<_>>()?;
                match opt.name {
                    "uid" => filter.uid = ids,
                    "euid" => filter.euid = ids,
                    _ => filter.gid = ids,
                }
            }
            "terminal" => filter.tty = words.collect(),
            // The original needs no commas between the letters either.
            "runstates" => filter.states = words.collect::<Vec<_>>().concat(),
            "require-handler" => filter.handler = Some(sig),
            "older" => {
                let age = age(raw).ok_or_else(|| invalid("invalid age", raw))?;
                // Every process is 0 seconds old, also one that starts now.
                filter.before = (age > 0).then(|| cutoff(proc, age)).transpose()?
            }
            "ns" => namespaces_of = Some(raw),
            "nslist" => {
                spaces = Some(all_words.map(space).collect::<io::Result<Vec<_>>>()?);
                continue;
            }
            "oldest" | "newest" => (),
            _ => continue,
        }
        criteria = true;
    }
    if let Some(path) = file {
        filter.pid = pidfile(path, has("logpidfile")).map_err(|_| io::Error::other(Invalid))?;
    }
    if let Some(word) = namespaces_of {
        let chosen = spaces.is_some();
        // What procps 4.0.4 compares without --nslist.
        let usual = || vec!["ipc", "mnt", "net", "pid", "cgroup", "time"];
        for name in spaces.unwrap_or_else(usual) {
            // Older and smaller kernels lack these two.
            let recent = matches!(name, "cgroup" | "time");
            if !chosen && recent && proc.namespace(me, name).is_none() {
                continue;
            }
            filter.namespaces.push((name, namespace(proc, word, name)?));
        }
    }
    let inverse = has("inverse");
    let newest = has("newest");
    let oldest = has("oldest");
    if [inverse, newest, oldest].into_iter().filter(|&b| b).count() > 1 {
        return Err(syntax("choose only one of -n, -o and --inverse"));
    }
    let re = match args.operands.as_slice() {
        [word] => Some(regex(word.as_bytes(), has("ignore-case"))?),
        [] if criteria => None,
        words => {
            return Err(usage(if words.is_empty() {
                "no matching criteria specified"
            } else {
                "only one pattern can be provided"
            }));
        }
    };
    let full = has("full");
    // Long arguments are kept for a listing alone.
    let listed = match list {
        true => !has("count") && !has("quiet") && (has("list-full") || has("shell-quote")),
        false => has("echo") && has("list-full"),
    };
    let mut rows = Vec::new();
    let mut groups = std::collections::BTreeMap::new();
    for leader in
        proc.select(|s| s.pid > 0 && s.pid <= i32::MAX as u32 && !exclude.contains(&s.pid))?
    {
        let pid = leader.pid;
        // proc_pid_environ(5): only the kernel decides access. An unreadable
        // environment is unknown, even for inverse selection. None is one without an end.
        let env_match = if filter.env.is_empty() {
            Some(true)
        } else {
            let Ok(data) = proc.whole_text(format!("{pid}/environ")) else {
                continue;
            };
            data.map(|data| {
                data.split(|&b| b == 0).any(|entry| {
                    let Some(eq) = entry.iter().position(|&b| b == b'=') else {
                        return false;
                    };
                    filter.env.contains(&entry) || filter.env.contains(&&entry[..eq])
                })
            })
        };
        // What is known in part can match by chance, so it is neither selected nor the
        // opposite of it.
        let unknown = |what| {
            bu_sys::eprintln!("{name}: process {pid} left alone: its {what} are too long to read");
        };
        let candidates = if threads {
            let mut tasks = Vec::new();
            for tid in proc.tasks(pid).unwrap_or_default() {
                if let Ok(task) = proc.task_stat(pid, tid) {
                    if task.pid == tid {
                        groups.insert(tid, pid);
                        tasks.push(task);
                    }
                }
            }
            tasks
        } else {
            vec![leader]
        };
        // What was searched, and the start of it for a listing.
        let mut whole: Option<Arguments> = None;
        let mut start_only: Option<Arguments> = None;
        for row in candidates {
            let place = match threads {
                true => format!("{pid}/task/{}", row.pid),
                false => pid.to_string(),
            };
            // namespaces(7): one that cannot be read is unknown, even for inverse selection.
            let mut same = true;
            let mut known = true;
            for (name, id) in &filter.namespaces {
                let own = proc.namespace_at(&place, name);
                known &= own.is_some();
                same &= own == Some(*id);
            }
            if !known {
                continue;
            }
            let mut selected =
                same && env_match != Some(false) && filter.accepts(proc, pid, &place, &row);
            let named = |argv: &Arguments| {
                // Zombies and the kernel's threads have a name alone.
                if argv.is_empty() {
                    let end: &[u8] = if row.state == b'Z' {
                        b"] <defunct>"
                    } else {
                        b"]"
                    };
                    Rc::new(vec![[b"[", &row.comm[..], end].concat()])
                } else {
                    argv.clone()
                }
            };
            let mut argv = None;
            if let Some(re) = &re {
                if selected {
                    selected = if full {
                        if whole.is_none() {
                            whole = proc.whole_cmdline(pid).unwrap_or(Some(vec![])).map(Rc::new);
                        }
                        let Some(whole) = &whole else {
                            unknown("arguments");
                            continue;
                        };
                        // What was searched is what is listed, with the end of a long one.
                        let words = named(whole);
                        let found = matches(re, &words.join(&b' '), has("exact"))?;
                        argv = Some(words).filter(|_| listed);
                        found
                    } else {
                        matches(re, &row.comm, has("exact"))?
                    }
                }
            }
            if selected && env_match.is_none() {
                unknown("variables");
                continue;
            }
            if selected != inverse {
                if argv.is_none() && listed {
                    let read = || Rc::new(proc.cmdline(pid).unwrap_or_default());
                    argv = Some(named(start_only.get_or_insert_with(read)));
                }
                rows.push((row, argv));
                if newest || oldest {
                    rows.sort_unstable_by_key(|(row, _)| (start(row), row.pid));
                    if newest {
                        rows.reverse()
                    }
                    rows.truncate(1)
                }
            }
        }
    }
    if let [word] = args.operands.as_slice() {
        // proc_pid_comm(5) keeps 15 bytes.
        let word = word.as_bytes();
        if rows.is_empty() && !full && word.len() > 15 && !word.iter().any(|b| b"|[".contains(b)) {
            bu_sys::eprintln!(
                "{name}: pattern that searches for process name longer than 15 characters will \
                 result in zero matches\nTry `{name} -f' option to match against the complete \
                 command line."
            );
        }
    }
    let count = has("count");
    if !send && !list {
        // The wait is what matters, so output that fails is an error after it.
        let written = bu_diag::stdout(|out| {
            if count {
                writeln!(out, "{}", rows.len())?
            }
            for (row, argv) in rows.iter().filter(|_| has("echo")) {
                out.write_all(b"waiting for")?;
                let argv = argv.as_ref().map(|argv| argv.as_slice());
                write_listing(out, &row.comm, argv, false)?;
                writeln!(out, " (pid {})", row.pid)?;
            }
            Ok(())
        });
        if threads {
            // A TID need not be a process ID. Probe its original task directory.
            wait::wait(
                rows.iter()
                    .map(|(r, _)| ((groups[&r.pid], r.pid), start(r)))
                    .collect(),
                |(pid, tid)| match proc.task_stat(pid, tid) {
                    Ok(row) if row.state != b'Z' => Ok(Some(start(&row))),
                    Ok(_) => Ok(None),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e),
                },
                wait_tick,
            )?;
        } else {
            wait_for(
                proc,
                rows.iter().map(|(r, _)| (r.pid as i32, start(r))).collect(),
                true,
            )?;
        }
        return written.map(|()| !rows.is_empty());
    }
    if send {
        let selected = rows.len();
        let mut success = false;
        // A signal for a thread goes to its process, once for each, as in the original.
        let target = |(row, argv): (Stat, _)| {
            let process = groups.get(&row.pid).copied().unwrap_or(row.pid);
            (process, row, argv)
        };
        bu_diag::stdout(|out| {
            success = deliver(
                proc,
                rows.into_iter().map(target).collect(),
                sig,
                has("echo"),
                out,
                |pid, sig| match queue {
                    // macOS lacks sigqueue. SIGKILL cannot have a handler
                    // that observes the payload, so deliver it directly.
                    #[cfg(target_os = "macos")]
                    Some(_) if sig == SIGKILL => kill(pid, sig),
                    Some(value) => bu_sys::procinfo::sigqueue(pid, sig, value),
                    None => kill(pid, sig),
                },
            )?;
            if count {
                writeln!(out, "{selected}")?;
            }
            Ok(())
        })?;
        return Ok(success);
    }
    bu_diag::stdout(|out| {
        if count {
            return writeln!(out, "{}", rows.len());
        }
        if has("quiet") || rows.is_empty() {
            return Ok(());
        }
        for (i, (row, argv)) in rows.iter().enumerate() {
            if i > 0 {
                out.write_all(delim)?
            }
            write!(out, "{}", row.pid)?;
            if let Some(argv) = argv {
                write_listing(out, &row.comm, Some(argv), has("shell-quote"))?;
            } else if has("list-name") {
                write_listing(out, &row.comm, None, false)?;
            }
        }
        writeln!(out)
    })?;
    Ok(!rows.is_empty())
}

fn deliver(
    proc: &Proc,
    mut rows: Vec<(u32, Stat, Option<Arguments>)>,
    sig: i32,
    echo: bool,
    out: &mut impl Write,
    mut send_signal: impl FnMut(i32, i32) -> io::Result<()>,
) -> io::Result<bool> {
    let mut sent = BTreeSet::new();
    rows.retain(|(process, row, _)| {
        if !still_selected(proc, *process, row) {
            // Its process may have ended by the signal for another thread.
            return sent.contains(process);
        }
        if let Err(e) = send_signal(*process as i32, sig) {
            let gone = e.raw_os_error() == Some(bu_sys::errno::ESRCH);
            if gone && sent.contains(process) {
                return true;
            }
            let reason = bu_diag::file_error(&e);
            bu_sys::eprintln!("pkill: killing pid {} failed: {reason}", row.pid);
            return false;
        }
        sent.insert(*process);
        true
    });
    if echo {
        for (_, row, argv) in &rows {
            let argv = argv.as_ref().map(|argv| argv.as_slice());
            let mut name = Vec::new();
            write_listing(&mut name, &row.comm, argv, false)?;
            // A listing starts with the space that follows a process ID.
            out.write_all(&name[1..])?;
            writeln!(out, " killed (pid {})", row.pid)?;
        }
    }
    Ok(!rows.is_empty())
}

#[test]
fn broken_echo_does_not_interrupt_delivery() {
    let (proc, row) = fixture("echo", "worker");
    fs::create_dir(proc.process(43)).unwrap();
    fs::write(proc.process(43).join("stat"), "43 (worker) S 7 0 0 0").unwrap();
    let rows = vec![(42, row, None), (43, proc.stat(43).unwrap(), None)];
    let mut sent = Vec::new();
    let result = deliver(&proc, rows, SIGTERM, true, &mut &mut [][..], |pid, _| {
        sent.push(pid);
        Ok(())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
    assert_eq!(sent, [42, 43]);
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// As --lightweight -e --list-full of procps 4.0.4: a line for each thread that was selected,
/// also when its process ends by the first signal.
#[test]
fn a_signal_for_each_thread_goes_to_its_process() {
    let (proc, row) = fixture("each", "worker");
    let task = proc.process(42).join("task/88");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join("stat"), "88 (helper) S 7 0 0 0").unwrap();
    let thread = proc.task_stat(42, 88).unwrap();
    let argv: Arguments = Rc::new(vec![b"work".to_vec(), b"now".to_vec()]);
    let rows = vec![(42, row, None), (42, thread, Some(argv))];
    let (mut sent, mut out) = (Vec::new(), Vec::new());
    let done = deliver(&proc, rows, SIGTERM, true, &mut out, |pid, _| {
        sent.push(pid);
        fs::remove_dir_all(proc.process(42))
    });
    assert!(done.unwrap());
    assert_eq!(sent, [42]);
    assert_eq!(out, b"worker killed (pid 42)\nwork now killed (pid 88)\n");
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

fn write_listing(
    out: &mut impl Write,
    comm: &[u8],
    argv: Option<&[Vec<u8>]>,
    quote: bool,
) -> io::Result<()> {
    if let Some(args) = argv {
        let mut raw = Vec::new();
        write_args(&mut raw, comm, args, quote)?;
        out.write_all(&printable(&raw, !args.is_empty()))
    } else {
        out.write_all(b" ")?;
        out.write_all(&printable(comm, false))
    }
}

#[test]
fn listing_keeps_one_line() {
    let mut output = Vec::new();
    let comm = b"nl\nnm";
    let args = vec![b"cafe".to_vec(), vec![], b"a\nb".to_vec()];
    write_listing(&mut output, comm, Some(&args), false).unwrap();
    write_listing(&mut output, b"nm", None, false).unwrap();
    write_listing(&mut output, b"nm", Some(&[]), false).unwrap();
    assert_eq!(output, b" cafe  a b nm [nm]");
    let odd = "nl\ncafé\x1b[31m".as_bytes();
    let odd = [odd, b"\xff"].concat();
    let shown = |charset| crate::shown(&odd, false, charset);
    assert_eq!(shown(Charset::Utf8), "nl?café?[31m?".as_bytes());
    assert_eq!(shown(Charset::Bytes), b"nl.caf??.[31m?");
}
