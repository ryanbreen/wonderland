//! Process snapshots per ps(1), proc_pid_stat(5) and proc_pid_status(5).
#![forbid(unsafe_code)]
mod columns;
mod details;
mod help;
mod options;
mod personality;
use bu_bytes::Charset;
use bu_proc::{Names, Proc, Stat};
use bu_time::{Times, Timestamp, Zone};
use columns::Column;
use details::Details;
use options::Options;
use personality::Personality;
use std::ffi::OsString;
use std::rc::Rc;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    time::SystemTime,
};

/// What the terminal and the environment settle before the options.
struct Settings {
    width: Option<usize>,
    height: Option<usize>,
    charset: Charset,
    /// PS_FORMAT.
    format: Option<Vec<u8>>,
    personality: &'static Personality,
}

struct Row {
    tid: u32,
    stat: Stat,
    uid: u32,
    ruid: u32,
    gid: u32,
    rgid: u32,
    user: Vec<u8>,
    ruser: Vec<u8>,
    group: Vec<u8>,
    rgroup: Vec<u8>,
    args: Rc<Vec<u8>>,
    cpu: i64,
    elapsed: i64,
    rss: i64,
    pcpu: f64,
    pmem: f64,
    /// The kernel function a task waits in, empty where there is none to read.
    wchan: Vec<u8>,
    short: Vec<u8>,
    long: Vec<u8>,
    started: String,
    bsdstart: String,
    details: Rc<Details>,
    summary: bool,
    task: bool,
    cumulative: bool,
    page: i64,
}
impl Row {
    fn field(&self, n: usize) -> i64 {
        self.stat.field(n).unwrap_or_default() as i64
    }
}

fn snapshot(proc: &Proc, me: u32, opt: &Options) -> io::Result<Vec<Row>> {
    let users = proc.names(false);
    let groups = proc.names(true);
    let name = |map: &Names, id: u32| map.get(id).unwrap_or_else(|| id.to_string().into_bytes());
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let date = |t, fmt| {
        Timestamp::new(t, 0)
            .and_then(|v| zone.format(v, fmt))
            .unwrap_or_default()
    };
    let times = Times::current();
    let local = |t, fmt: &[u8]| {
        Timestamp::new(t, 0)
            .and_then(|v| zone.strftime(v, fmt, &times))
            .unwrap_or_default()
    };
    let today = date(now, "%Y%m%d");
    // proc_uptime(5) seconds to the 100 Hz ticks of Breenix pid_stat::USER_HZ.
    let uptime = String::from_utf8_lossy(&proc.read("uptime")?)
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .ok_or_else(|| io::Error::other("invalid uptime"))?;
    let ticks = (uptime * 100.).round() as i64;
    let total = proc
        .meminfo()?
        .get(b"MemTotal".as_slice())
        .copied()
        .unwrap_or_default();
    // proc_stat(5) btime dates a start time, as the uptime clock drifts from it.
    let boot = proc
        .system_stat()
        .ok()
        .and_then(|rows| rows.into_iter().find(|(key, _)| key == b"btime"))
        .and_then(|(_, values)| values.first().copied());
    let wants_wchan = opt.needs(&["wchan"]);
    let wants_short = opt.needs(&["stime", "start_time"]);
    let wants_long = opt.needs(&["lstart"]);
    let wants_started = opt.needs(&["start"]);
    let wants_bsdstart = opt.needs(&["bsdstart"]);
    let mut rows = Vec::new();
    let stats = if opt.quick.is_empty() {
        proc.select(|_| true)?
    } else {
        let mut selected = vec![];
        for &pid in &opt.quick {
            match proc.stat(pid) {
                Ok(s) if s.pid == pid && opt.wants(&s) => selected.push(s),
                Ok(_) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        selected
    };
    let mut statuses = BTreeMap::new();
    let empty = Rc::new(Details::default());
    for stat in stats {
        let status = match proc.status(stat.pid) {
            Ok(status) => Rc::new(status),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::PermissionDenied
                        | io::ErrorKind::InvalidData
                ) =>
            {
                continue
            }
            Err(e) => return Err(e),
        };
        let ids = |status: &bu_proc::Status, key: &[u8]| {
            let mut nums = std::str::from_utf8(status.get(key)?)
                .ok()?
                .split_whitespace();
            Some((
                nums.next()?.parse::<u32>().ok()?,
                nums.next()?.parse::<u32>().ok()?,
            ))
        };
        if ids(&status, b"Uid").is_none() || ids(&status, b"Gid").is_none() {
            continue;
        }
        let pid = stat.pid;
        let process_name = stat.comm.clone();
        // Linux keeps the resident set of proc_pid_stat(5) in batches for each
        // processor. The one in proc_pid_status(5) is exact.
        let resident = status
            .get(b"VmRSS".as_slice())
            .and_then(details::decimal)
            .and_then(|kb| i64::try_from(kb).ok());
        let cmdline = Rc::new(proc.cmdline(pid).unwrap_or_default().join(&b' '));
        let mut tids = if opt.threads {
            match proc.tasks(pid) {
                Ok(v) => v,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    if opt.mixed {
                        vec![]
                    } else {
                        continue;
                    }
                }
                Err(e) => return Err(e),
            }
        } else {
            vec![pid]
        };
        // procfs omits terminated tasks. Keep the zombie visible under
        // its PID when there is no longer an LWP to read.
        let read_tasks = opt.threads && !tids.is_empty();
        if tids.is_empty() && (opt.mixed || stat.state == b'Z') {
            tids.push(pid);
        }
        if opt.mixed && read_tasks {
            tids.insert(0, pid)
        }
        let mut leader = Some(stat);
        let page = proc.page() as i64;
        for (index, tid) in tids.into_iter().enumerate() {
            let summary = opt.mixed && index == 0;
            let task = read_tasks && !summary;
            let mut stat = if task {
                match proc.task_stat(pid, tid) {
                    Ok(v) => v,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound
                                | io::ErrorKind::PermissionDenied
                                | io::ErrorKind::InvalidData
                        ) =>
                    {
                        continue
                    }
                    Err(e) => return Err(e),
                }
            } else {
                leader.take().unwrap()
            };
            // Breenix allocates TIDs monotonically and bu-proc sorts them.
            // The leader's scheduler name can predate exec. Use the process
            // command for it, keeping the task's own accounting and LWP.
            if task && index == usize::from(opt.mixed) {
                stat.comm.clone_from(&process_name);
            }
            // Threads can have IDs of their own. Those of the process are the ones of its leader.
            let own = (task && tid != pid)
                .then(|| proc.thread(pid, tid).status(pid).ok())
                .flatten();
            let own = own.filter(|own| ids(own, b"Uid").is_some() && ids(own, b"Gid").is_some());
            let own = own.map_or_else(|| status.clone(), Rc::new);
            let (ruid, uid) = ids(&own, b"Uid").unwrap_or_default();
            let (rgid, gid) = ids(&own, b"Gid").unwrap_or_default();
            statuses.insert((pid, task.then_some(tid)), own);
            // PID filters refer to the thread group, even on a task row.
            stat.pid = pid;
            let f = |n| stat.field(n).unwrap_or_default() as i64;
            let elapsed = (ticks - f(22)).max(0);
            let cpu = f(14) + f(15) + if opt.cumulative { f(16) + f(17) } else { 0 };
            let pcpu = cpu as f64 * 100. / elapsed.max(1) as f64;
            // proc_pid_stat(5) RSS is pages.
            let rss = resident.unwrap_or(f(24) * page / 1024);
            let pmem = rss as f64 * 100. / total.max(1) as f64;
            let start = boot.map_or(now - elapsed / 100, |b| b as i64 + f(22) / 100);
            let short = |start| {
                let day = date(start, "%Y%m%d");
                let format = match () {
                    () if today == day => &b"%H:%M"[..],
                    () if today.get(..4) == day.get(..4) => b"%b%d",
                    () => b"%Y",
                };
                local(start, format)
            };
            let short = wants_short.then(|| short(start)).unwrap_or_default();
            // These two have English names in every locale.
            let is_new = elapsed / 100 < 86400;
            let started = if is_new { "%T" } else { "%b %e" };
            let started = wants_started.then(|| date(start, started));
            let bsdstart = if is_new { "%H:%M" } else { "%b%d" };
            let bsdstart = wants_bsdstart.then(|| date(start, bsdstart));
            let long = opt.date.as_deref().unwrap_or(b"%a %b %e %T %Y");
            let long = wants_long.then(|| local(start, long)).unwrap_or_default();
            let mut args = cmdline.clone();
            if args.is_empty() {
                let mut name = [b"[".as_slice(), &stat.comm, b"]"].concat();
                if stat.state == b'Z' {
                    name.extend(b" <defunct>")
                }
                args = Rc::new(name);
            }
            rows.push(Row {
                tid,
                stat,
                uid,
                ruid,
                gid,
                rgid,
                user: name(&users, uid),
                ruser: name(&users, ruid),
                group: name(&groups, gid),
                rgroup: name(&groups, rgid),
                cpu,
                elapsed,
                rss,
                pcpu,
                pmem,
                wchan: if wants_wchan {
                    proc.wait_channel(pid, task.then_some(tid))
                } else {
                    Vec::new()
                },
                short,
                long,
                started: started.unwrap_or_default(),
                bsdstart: bsdstart.unwrap_or_default(),
                summary,
                task,
                details: empty.clone(),
                cumulative: opt.cumulative,
                page,
                args,
            });
        }
    }
    if opt.quick.is_empty() {
        let caller = rows
            .iter()
            .find(|r| r.stat.pid == me)
            .ok_or_else(|| io::Error::other("missing caller status"))?;
        let (uid, tty) = (caller.uid, caller.stat.tty);
        // In mixed mode select the process once, including differently named tasks.
        let mut selected = false;
        rows.retain(|r| {
            if !opt.mixed || r.summary {
                selected = opt.matches(r, uid, tty);
            }
            selected
        });
    }
    // Read optional files only for selected processes, before sorting.
    let mut details = BTreeMap::new();
    let needs_own = opt.needs_own();
    for row in &mut rows {
        let pid = row.stat.pid;
        let tid = row.task.then_some(row.tid);
        let own = tid.map(|tid| proc.thread(pid, tid));
        let shared = details
            .entry(pid)
            .or_insert_with(|| Rc::new(Details::shared(proc, pid, opt)));
        if !needs_own {
            row.details = shared.clone();
            continue;
        }
        row.details = Rc::new(Details::clone(shared).own(
            own.as_ref().unwrap_or(proc),
            pid,
            opt,
            &statuses[&(pid, tid)],
            &users,
            &groups,
        ));
    }
    if !opt.quick.is_empty() {
        // Without their threads, the processes stay in the order that was asked for.
        if opt.mixed {
            rows.sort_by_key(|row| row.stat.pid);
        }
        return Ok(rows);
    }
    // A mixed listing sorts process summaries and keeps their tasks adjacent.
    let mut tasks = BTreeMap::<u32, Vec<Row>>::new();
    if opt.mixed {
        let (processes, threads): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| !r.task);
        rows = processes;
        for r in threads {
            tasks.entry(r.stat.pid).or_default().push(r)
        }
    }
    rows.sort_by(|a, b| {
        for (col, desc) in &opt.sort {
            let order = col.compare(a, b);
            if !order.is_eq() {
                return if *desc { order.reverse() } else { order };
            }
        }
        if opt.forest {
            a.field(22).cmp(&b.field(22))
        } else {
            std::cmp::Ordering::Equal
        }
    });
    if opt.mixed {
        rows = rows
            .into_iter()
            .flat_map(|r| {
                let children = tasks.remove(&r.stat.pid).unwrap_or_default();
                std::iter::once(r).chain(children)
            })
            .collect();
    }
    Ok(rows)
}

fn line(out: &mut dyn Write, opt: &Options, row: Option<&Row>, prefix: &[u8]) -> io::Result<()> {
    let mut buf = Vec::new();
    // The places that the line takes, which are not its bytes in every language.
    let mut used = 0;
    // A value wider than its column takes the excess from the padding of those after it.
    let mut excess = 0usize;
    let mut gap = "";
    for (i, col) in opt.columns.iter().enumerate() {
        let last = i + 1 == opt.columns.len();
        let filled = !last || col.aix;
        match opt.delimiter {
            Some(delimiter) if i > 0 => {
                buf.push(delimiter);
                used += 1;
            }
            Some(_) => (),
            None => {
                buf.extend(gap.bytes());
                buf.resize(buf.len() + col.before, b' ');
                used += gap.len() + col.before;
            }
        }
        gap = col.after.as_deref().unwrap_or(" ");
        let mut v = match row {
            Some(r) => {
                let room = opt.width.map_or(usize::MAX, |w| w.saturating_sub(used));
                col.render(r, opt, prefix, (!filled).then_some(room))
            }
            None => col.header.clone(),
        };
        let places = match row {
            Some(_) => col.places(),
            None => col.mask,
        };
        if opt.delimiter.is_none() && places > v.len() {
            v.splice(..0, vec![b' '; places - v.len()]);
        }
        let long = columns::places(&v, opt.charset);
        let pad = col.width.saturating_sub(excess + long);
        excess = (excess + long).saturating_sub(col.width);
        // A mask keeps its place at the start of a column that is wider than it.
        let left = col.left || col.mask > 0;
        if !left && opt.delimiter.is_none() {
            buf.resize(buf.len() + pad, b' ');
            used += pad;
        }
        // Fixed fields may exceed the terminal. Only clip trailing text
        // when there is space left for it.
        if row.is_some() && col.left && !filled {
            if let Some(width) = opt.width.filter(|&w| w > used) {
                v.truncate(columns::fitting(&v, width - used, opt.charset));
            }
        }
        buf.extend(v);
        used += long;
        if left && filled && opt.delimiter.is_none() {
            buf.resize(buf.len() + pad, b' ');
            used += pad;
        }
        if last && col.aix && opt.delimiter.is_none() {
            buf.extend(gap.bytes());
        }
    }
    out.write_all(&buf)?;
    out.write_all(b"\n")
}

fn execute(
    proc: &Proc,
    me: u32,
    args: Vec<&[u8]>,
    settings: &Settings,
    out: &mut dyn Write,
) -> io::Result<bool> {
    let mut opt = Options::read(&args, settings, proc)?;
    opt.height = opt.height.or(settings.height);
    if let Some(warning) = &opt.warning {
        bu_sys::eprintln!("warning: {warning}");
    }
    if opt.list_fields {
        for &(key, header, _, _) in columns::FIELDS {
            writeln!(out, "{key:13}{header:8}")?;
        }
        return Ok(true);
    }
    if let Some(text) = &opt.text {
        writeln!(out, "{text}")?;
        return Ok(true);
    }
    if opt.info {
        let status = proc.status(me)?;
        let info = help::Info {
            width: opt.width,
            height: opt.height.unwrap_or(24),
            user: status
                .get(b"Uid".as_slice())
                .and_then(|v| std::str::from_utf8(v).ok()?.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| io::Error::other("missing caller status"))?,
            terminal: proc.stat(me)?.tty,
            page: proc.page(),
        };
        info.print(options::VERSION.as_str(), out)?;
        return Ok(true);
    }
    let rows = snapshot(proc, me, &opt)?;
    let headings = !opt.hide && opt.columns.iter().any(|c| !c.header.is_empty());
    if headings {
        line(out, &opt, None, b"")?
    }
    let page = opt.height.unwrap_or(24).saturating_sub(1).max(1);
    let mut printed = 0usize;
    let mut emit = |r: &Row, prefix: &[u8]| -> io::Result<()> {
        if headings && opt.repeat && printed > 0 && printed % page == 0 {
            line(out, &opt, None, b"")?
        }
        printed += 1;
        line(out, &opt, Some(r), prefix)
    };
    if !opt.forest {
        for r in &rows {
            emit(r, b"")?
        }
        return Ok(!rows.is_empty());
    }
    let mut children = BTreeMap::<u32, Vec<&Row>>::new();
    let ids: BTreeSet<_> = rows.iter().map(|r| r.stat.pid).collect();
    // FreeBSD's process 0, the kernel, is its own parent, and a root.
    let own_parent = |r: &Row| r.stat.ppid == r.stat.pid;
    for r in &rows {
        if !own_parent(r) {
            children.entry(r.stat.ppid).or_default().push(r)
        }
    }
    let mut seen = BTreeSet::new();
    // Start with the roots that are selected, the last one first, as the original does.
    // A second pass catches cycles due to PID reuse.
    for root in rows
        .iter()
        .filter(|r| own_parent(r) || !ids.contains(&r.stat.ppid))
        .rev()
        .chain(&rows)
    {
        let mut stack = vec![(root, Vec::new(), false, false)];
        while let Some((r, mut indent, child, more)) = stack.pop() {
            if !seen.insert(r.tid) {
                continue;
            }
            if child && opt.indent {
                indent.extend(b"  ");
                emit(r, &indent)?;
            } else if child {
                indent.extend(b" \\_ ");
                emit(r, &indent)?;
                indent.truncate(indent.len() - 4);
                indent.extend(if more { b" |  " } else { b"    " });
            } else {
                emit(r, b"")?
            }
            if r.tid != r.stat.pid {
                continue;
            }
            if let Some(kids) = children.get(&r.stat.pid) {
                for (i, &kid) in kids.iter().enumerate().rev() {
                    stack.push((
                        kid,
                        indent.clone(),
                        // The children of init and of the kernel stand alone.
                        opt.indent || r.stat.pid > 1,
                        i + 1 < kids.len(),
                    ))
                }
            }
        }
    }
    Ok(!rows.is_empty())
}

#[cfg(test)]
mod tests;

pub fn main(argv: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    // A reader that closes early, such as head, ends ps with status 0 and no
    // message, as with the reference.
    if let Err(e) = bu_sys::ignore_sigpipe() {
        bu_sys::eprintln!("ps: {e}");
        return std::process::ExitCode::FAILURE;
    }
    let args: Vec<_> = argv.skip(1).collect();
    let words: Vec<_> = args.iter().map(|arg| arg.as_encoded_bytes()).collect();
    use std::{io::IsTerminal, os::fd::AsFd};
    let width = std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .or_else(|| {
            io::stdout()
                .is_terminal()
                .then(|| bu_sys::terminal_columns(io::stdout().as_fd()))
                .flatten()
                .filter(|&n| n > 0)
                .map(usize::from)
        });
    // --headers and --info go by the height of the terminal even where the output is a pipe.
    let (stdin, stdout, stderr) = (io::stdin(), io::stdout(), io::stderr());
    let control = std::fs::File::open("/dev/tty").ok();
    let mut terminals = vec![stdout.as_fd(), stderr.as_fd(), stdin.as_fd()];
    terminals.extend(control.as_ref().map(AsFd::as_fd));
    let mut sizes = terminals.into_iter().filter_map(|fd| {
        let size = bu_sys::terminal::window_size(fd).ok()?;
        Some(usize::from(size.ws_row))
    });
    let height = sizes.find(|&rows| rows > 0);
    let variable = |name: &str| std::env::var_os(name).map(OsString::into_encoded_bytes);
    let settings = Settings {
        width,
        height,
        charset: Charset::of_locale(),
        format: variable("PS_FORMAT"),
        personality: Personality::named(variable),
    };
    let mut out = io::BufWriter::with_capacity(1 << 16, bu_sys::stdout());
    let done = execute(
        &Proc::new("/"),
        std::process::id(),
        words,
        &settings,
        &mut out,
    );
    // What was written stands before the message of an error.
    match out.flush().and(done) {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if e.kind() == io::ErrorKind::InvalidInput && e.raw_os_error().is_none() {
                bu_sys::eprintln!("error: {e}\n{}", help::USAGE);
                return std::process::ExitCode::FAILURE;
            }
            if e.kind() == io::ErrorKind::Unsupported && e.raw_os_error().is_none() {
                bu_sys::eprintln!("{e}");
                return std::process::ExitCode::FAILURE;
            }
            bu_diag::Diagnostics("ps").error(e, bu_diag::FAILURE)
        }
    }
}
