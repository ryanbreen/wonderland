//! psmisc killall(1).
use super::*;
use std::{collections::BTreeMap, io::BufRead, os::unix::fs::MetadataExt};

pub fn options() -> Vec<Spec> {
    vec![
        Spec::new("exact", Some('e'), Flag),
        Spec::new("interactive", Some('i'), Flag),
        Spec::new("ignore-case", Some('I'), Flag),
        Spec::new("list", Some('l'), Flag),
        Spec::new("older-than", Some('o'), Required),
        Spec::new("process-group", Some('g'), Flag),
        Spec::new("quiet", Some('q'), Flag),
        Spec::new("regexp", Some('r'), Flag),
        Spec::new("signal", Some('s'), Required),
        Spec::new("user", Some('u'), Required),
        Spec::new("wait", Some('w'), Flag),
        Spec::new("verbose", Some('v'), Flag),
        Spec::new("context", Some('Z'), Required),
        Spec::new("ns", Some('n'), Required),
        Spec::new("younger-than", Some('y'), Required),
    ]
}

pub const HELP: &str = "Usage: killall [-SIGNAL | -s SIGNAL] [-giIeqrvw] [-u USER] [-n PID]
               [-o TIME] [-y TIME] [NAME ...]
       killall -l
Send TERM unless another signal is given. With -u alone, select all processes of USER.
-r reads names as extended expressions, -I ignores case, -e changes nothing: a long name
that nothing tells in full is always skipped, with a message.
-g signals the process group of each match, -n takes only the PID namespace of PID, and
-o and -y only processes that are older or younger than TIME, such as 90s, 5m, or 2h.
-i asks before each signal, -w waits for removal, -v reports success, -q hides missing names.
-l lists the signals.";

enum Target<'a> {
    Pattern(Regex),
    File(fs::Metadata),
    Name(&'a [u8]),
}

impl Target<'_> {
    /// Whether the process is meant, or None if it may be: the kernel keeps 15 bytes of a
    /// name, and nothing tells the rest of this one.
    fn accepts(&self, proc: &Proc, row: &Stat, icase: bool) -> io::Result<Option<bool>> {
        if let Self::File(program) = self {
            let running = proc.metadata(format!("{}/exe", row.pid));
            return Ok(Some(running.is_ok_and(|running| {
                (running.dev(), running.ino()) == (program.dev(), program.ino())
            })));
        }
        let equal = |a: &[u8], b: &[u8]| {
            if icase {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        };
        let full = (row.comm.len() == 15)
            .then(|| full_name(proc, row))
            .flatten();
        let subject = full.as_deref().unwrap_or(&row.comm);
        let cut = full.is_none() && row.comm.len() == 15;
        let found = match self {
            Self::Pattern(re) => matches(re, subject, false)?,
            Self::Name(name) if cut && name.len() >= 15 => equal(&name[..15], subject),
            Self::Name(name) => equal(name, subject),
            Self::File(..) => unreachable!(),
        };
        Ok((!found || !cut).then_some(found))
    }
}

// Prefer the executable when argv has been rewritten. For an interpreter,
// the script is the first operand. Only expand a matching comm prefix.
fn full_name(proc: &Proc, row: &Stat) -> Option<Vec<u8>> {
    if let Ok(path) = proc.read_link(format!("{}/exe", row.pid)) {
        if let Some(name) = path
            .file_name()
            .filter(|n| n.as_bytes().starts_with(&row.comm))
        {
            return Some(name.as_bytes().to_vec());
        }
    }
    let argv = proc.cmdline(row.pid).ok()?;
    let program = argv.first()?;
    let script = argv.iter().skip(1).find(|arg| !arg.starts_with(b"-"));
    std::iter::once(program).chain(script).find_map(|arg| {
        let base = arg.rsplit(|&b| b == b'/').next()?;
        let name = base.strip_prefix(b"-").unwrap_or(base);
        name.starts_with(&row.comm).then(|| name.to_vec())
    })
}

/// The name for a message, which has all of a long one if something tells it.
fn whole_name(proc: &Proc, row: &Stat) -> Vec<u8> {
    let full = (row.comm.len() == 15)
        .then(|| full_name(proc, row))
        .flatten();
    printable(full.as_ref().unwrap_or(&row.comm), false)
}

/// Seconds in a time such as 90s. The months and years of psmisc 23.7 have 28 and 336 days.
fn seconds(word: &[u8]) -> io::Result<u32> {
    let bad = || invalid("invalid time", word);
    let (unit, count) = word.split_last().ok_or_else(bad)?;
    let unit = match unit {
        b's' => 1,
        b'm' => 60,
        b'h' => 60 * 60,
        b'd' => 24 * 60 * 60,
        b'w' => 7 * 24 * 60 * 60,
        b'M' => 28 * 24 * 60 * 60,
        b'y' => 336 * 24 * 60 * 60,
        _ => return Err(bad()),
    };
    let count = number(count).filter(|&n| n > 0);
    count.and_then(|n| n.checked_mul(unit)).ok_or_else(bad)
}

#[test]
fn times_have_one_number_and_one_unit() {
    for (word, expected) in [
        ("90s", Some(90)),
        ("5m", Some(300)),
        ("2w", Some(1_209_600)),
        ("1M", Some(2_419_200)),
        ("1y", Some(29_030_400)),
        // The original goes by its first number and unit, so that this is one hour there.
        ("1h30m", None),
        ("0s", None),
        ("5", None),
        ("", None),
        ("999y", None),
    ] {
        assert_eq!(seconds(word.as_bytes()).ok(), expected, "{word}");
    }
}

/// The process group of a match, if it is one that kill(2) can signal alone. It takes group 0
/// for that of the caller, and 1 for every process. Containers have both.
fn group_of(row: &Stat) -> Option<i32> {
    i32::try_from(row.field(5)?).ok().filter(|&id| id > 1)
}

#[test]
fn a_group_that_stands_for_others_is_left_alone() {
    let (proc, _) = fixture("group", "worker");
    for (group, expected) in [("0", None), ("1", None), ("42", Some(42))] {
        let stat = format!("42 (worker) S 7 {group} {}123", "0 ".repeat(16));
        fs::write(proc.process(42).join("stat"), stat).unwrap();
        assert_eq!(group_of(&proc.stat(42).unwrap()), expected);
    }
    // Signal 0 reaches nobody. The last group has no process.
    fs::write(
        proc.process(42).join("stat"),
        format!("42 (worker) S 7 0 {}123", "0 ".repeat(16)),
    )
    .unwrap();
    let words = ["-g", "worker"].map(OsString::from);
    let (parsed, _) = parse_args("killall", &words).unwrap();
    assert!(!run(&proc, parsed, 0, &mut io::empty(), kill).unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

fn confirm(
    row: &Stat,
    id: &str,
    sig: i32,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> io::Result<bool> {
    out.write_all(if sig == SIGTERM { b"Kill " } else { b"Signal " })?;
    out.write_all(&printable(&row.comm, false))?;
    write!(out, "({id}) ? (y/N) ")?;
    out.flush()?;
    let mut response = Vec::new();
    input.read_until(b'\n', &mut response)?;
    Ok(matches!(response.first(), Some(b'y' | b'Y')))
}

pub fn run(
    proc: &Proc,
    args: Parsed<'_>,
    sig: i32,
    input: &mut dyn BufRead,
    mut send: impl FnMut(i32, i32) -> io::Result<()>,
) -> io::Result<bool> {
    let has = |name: &str| args.options.iter().any(|o| o.name == name);
    let mut uid = None;
    // psmisc 23.7 in the pinned image (bcapture --linux, a host without
    // SELinux): -Z is a selector that no process meets there, so a name
    // gets "no process found" and -Z alone exits 0 without signalling.
    // Breenix processes have no security context either.
    let mut context = false;
    let (mut before, mut after, mut space) = (None, None, None);
    for opt in &args.options {
        match opt.name {
            "context" => context = true,
            "ns" => {
                let word = opt.value.unwrap().as_bytes();
                space = Some(select::namespace(proc, word, "pid")?)
            }
            "older-than" | "younger-than" => {
                let age = seconds(opt.value.unwrap().as_bytes())?;
                let start = Some(select::cutoff(proc, age)?);
                *(if opt.name == "older-than" {
                    &mut before
                } else {
                    &mut after
                }) = start;
            }
            "user" => {
                let word = opt.value.unwrap();
                uid = account(proc, word.as_bytes(), false).ok();
                if uid.is_none() {
                    bu_sys::eprintln!("Cannot find user {}", word.to_string_lossy());
                    return Ok(false);
                }
            }
            _ => (),
        }
    }
    if uid.is_none() && args.operands.is_empty() {
        if context {
            return Ok(true);
        }
        return Err(syntax("specify a name or user"));
    }
    let icase = has("ignore-case");
    let mut targets = Vec::new();
    for arg in &args.operands {
        let name = arg.as_bytes();
        targets.push(if has("regexp") {
            Target::Pattern(regex(name, icase).map_err(|_| {
                let name = arg.to_string_lossy();
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Bad regular expression: {name}"),
                )
            })?)
        } else if name.contains(&b'/') {
            match fs::metadata(arg) {
                Ok(file) => Target::File(file),
                Err(e) => {
                    let name = arg.to_string_lossy();
                    bu_sys::eprintln!("{name}: {}", bu_diag::file_error(&e));
                    return Ok(false);
                }
            }
        } else {
            Target::Name(name)
        })
    }
    let mut hit = vec![false; targets.len()];
    let mut sent = Vec::new();
    let by_group = has("process-group");
    // The groups that were asked about, and whether each is done with. One is not where the
    // match that the question was for has ended since: the answer counts for the next one then.
    let mut groups = BTreeMap::new();
    let me = std::process::id();
    for row in proc.select(|s| s.pid != me && s.pid > 0 && s.pid <= i32::MAX as u32)? {
        if context || (uid.is_some() && owner(proc, &row.pid.to_string(), b"Uid", 0) != uid) {
            continue;
        }
        if before.is_some_and(|limit| start(&row) >= limit)
            || after.is_some_and(|limit| start(&row) <= limit)
            || space.is_some_and(|id| proc.namespace(row.pid, "pid") != Some(id))
        {
            continue;
        }
        // A process counts for the first name that it has.
        let mut matched = None;
        let mut unsure = false;
        for (i, target) in targets.iter().enumerate() {
            match target.accepts(proc, &row, icase)? {
                Some(true) => {
                    matched = Some(i);
                    break;
                }
                Some(false) => (),
                None => unsure = true,
            }
        }
        if !targets.is_empty() && matched.is_none() {
            if unsure && !has("quiet") {
                // The words of the original, which has them for -e with -v.
                let mut err = bu_sys::messages().lock();
                err.write_all(b"killall: skipping partial match ")?;
                err.write_all(&printable(&row.comm, false))?;
                writeln!(err, "({})", row.pid)?;
            }
            continue;
        }
        let mut target = row.pid as i32;
        let mut id = target.to_string();
        let mut asked = false;
        if by_group {
            let Some(group) = group_of(&row) else {
                let name = whole_name(proc, &row);
                let mut err = bu_sys::messages().lock();
                let _ = err.write_all(&name);
                let _ = writeln!(
                    err,
                    "({target}): its process group cannot be signaled alone"
                );
                continue;
            };
            match groups.get(&group) {
                Some(true) => continue,
                known => asked = known.is_some(),
            }
            target = -group;
            id = format!("pgid {group}");
        }
        if has("interactive") && !asked {
            let agreed = confirm(&row, &id, sig, &mut bu_sys::stdout(), input)?;
            if by_group {
                groups.insert(-target, !agreed);
            }
            if !agreed {
                continue;
            }
        }
        // This can take a while, so the process is looked at again after it. Signal 0 does
        // nothing to a process that came in its place.
        let name = whole_name(proc, &row);
        if (sig != 0 || has("interactive")) && !still_selected(proc, row.pid, &row) {
            continue;
        }
        // It can have started another program since, under the same name or the same 15 bytes.
        if let Some(target) = matched.map(|i| &targets[i]) {
            if target.accepts(proc, &row, icase)? != Some(true) {
                continue;
            }
        }
        if by_group {
            groups.insert(-target, true);
        }
        if let Err(e) = send(target, sig) {
            // One that cannot be written does not keep the signal from the others.
            let mut err = bu_sys::messages().lock();
            let _ = err.write_all(&name);
            let _ = writeln!(err, "({}): {}", row.pid, bu_diag::file_error(&e));
            continue;
        }
        if has("verbose") {
            let mut err = bu_sys::messages().lock();
            let _ = err.write_all(b"Killed ");
            let _ = err.write_all(&name);
            let _ = writeln!(err, "({id}) with signal {sig}");
        }
        if let Some(i) = matched {
            hit[i] = true
        }
        sent.push((target, if by_group { 0 } else { start(&row) }));
    }
    // psmisc 23.7 in the pinned image reports a name with no process
    // accepted at the -i prompt, too.
    if !has("quiet") {
        let mut err = bu_sys::messages().lock();
        for (arg, found) in args.operands.iter().zip(&hit) {
            if !found {
                err.write_all(arg.as_bytes())?;
                err.write_all(b": no process found\n")?
            }
        }
    }
    let success = !sent.is_empty() && hit.iter().all(|&v| v);
    if has("wait") {
        wait_for(proc, sent, false)?
    }
    Ok(success)
}

/// The first match of a group ends before its signal. psmisc 23.7 signals the group for the next
/// one, and asks once.
#[test]
fn a_group_outlives_its_first_match() {
    struct Ends(std::path::PathBuf, &'static [u8]);
    impl io::Read for Ends {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let _ = fs::remove_dir_all(&self.0);
            self.1.read(buffer)
        }
    }
    for (answer, expected) in [(&b"y\n"[..], &[(-70, SIGTERM)][..]), (b"n\ny\n", &[])] {
        let (proc, _) = fixture("outlives", "worker");
        for pid in [42, 43, 44] {
            fs::create_dir_all(proc.process(pid)).unwrap();
            let stat = format!("{pid} (worker) S 7 70 {}123", "0 ".repeat(16));
            fs::write(proc.process(pid).join("stat"), stat).unwrap();
        }
        let words = ["-gi", "worker"].map(OsString::from);
        let (parsed, sig) = parse_args("killall", &words).unwrap();
        let mut input = io::BufReader::new(Ends(proc.process(42), answer));
        let mut sent = Vec::new();
        let found = run(&proc, parsed, sig, &mut input, |target, sig| {
            sent.push((target, sig));
            Ok(())
        });
        assert_eq!(found.unwrap(), !expected.is_empty());
        assert_eq!(sent, expected);
        fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
    }
}

/// While the question waits, the process starts another program of the same name.
#[test]
fn another_program_since_the_question_is_not_signaled() {
    struct Starts<'a>(&'a Proc, &'a str);
    impl io::Read for Starts<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let exe = self.0.process(42).join("exe");
            fs::remove_file(&exe)?;
            std::os::unix::fs::symlink(self.0.procfs().join(self.1), exe)?;
            (&b"y\n"[..]).read(buffer)
        }
    }
    let (proc, _) = fixture("since", "worker");
    for name in ["old", "new"] {
        fs::write(proc.procfs().join(name), name).unwrap();
    }
    let old = proc.procfs().join("old");
    for (now, expected) in [("old", &[(42, SIGTERM)][..]), ("new", &[])] {
        let _ = fs::remove_file(proc.process(42).join("exe"));
        std::os::unix::fs::symlink(&old, proc.process(42).join("exe")).unwrap();
        let words = [OsString::from("-i"), old.clone().into()];
        let (parsed, sig) = parse_args("killall", &words).unwrap();
        let mut input = io::BufReader::new(Starts(&proc, now));
        let mut sent = Vec::new();
        run(&proc, parsed, sig, &mut input, |target, sig| {
            sent.push((target, sig));
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, expected, "{now}");
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// psmisc 23.7 in the pinned image asks on stdout, with no newline, and names
// the action "Kill" only for SIGTERM, default or named (bcapture --linux of
// `killall -i peer`, with and without -s TERM and -s KILL, answered y and n,
// against the loopback peer driver running as process 1).
#[test]
fn prompt_names_the_signal_on_stdout() {
    let (proc, row) = fixture("prompt", "worker");
    for (sig, answer, prompt, accepted) in [
        (SIGTERM, &b"y\n"[..], "Kill worker(42) ? (y/N) ", true),
        (SIGKILL, &b"n\n"[..], "Signal worker(42) ? (y/N) ", false),
        (SIGKILL, &b""[..], "Signal worker(42) ? (y/N) ", false),
    ] {
        let mut out = Vec::new();
        assert_eq!(
            confirm(&row, "42", sig, &mut out, &mut &answer[..]).unwrap(),
            accepted
        );
        assert_eq!(String::from_utf8(out).unwrap(), prompt);
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn truncated_prefix_is_not_the_program() {
    let (proc, row) = fixture("prefix", "systemd-resolve");
    let target = Target::Name(&row.comm);
    for (path, meant) in [
        ("/bin/systemd-resolved", false),
        ("/bin/systemd-resolve", true),
    ] {
        fs::write(proc.process(42).join("cmdline"), format!("{path}\0")).unwrap();
        assert_eq!(target.accepts(&proc, &row, false).unwrap(), Some(meant));
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn long_script_and_executable_match_literals_and_patterns() {
    for (case, name, args) in [
        (
            "script",
            "long-running-backup.sh",
            "/bin/sh\0./long-running-backup.sh\0",
        ),
        ("login", "gnome-terminal-server", "-gnome-terminal-server\0"),
        ("title", "gnome-terminal-server", "changed title\0"),
    ] {
        let (proc, row) = fixture(case, &name[..15]);
        fs::write(proc.process(42).join("cmdline"), args).unwrap();
        if case == "title" {
            std::os::unix::fs::symlink(format!("/bin/{name}"), proc.process(42).join("exe"))
                .unwrap();
        }
        let pattern = regex(format!("^{name}$").as_bytes(), false).unwrap();
        for target in [Target::Name(name.as_bytes()), Target::Pattern(pattern)] {
            let meant = target.accepts(&proc, &row, false).unwrap();
            assert_eq!(meant, Some(true), "{case}");
        }
        fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
    }
}

/// While killall asks, the process becomes another program, whose name has the same 15 bytes.
#[test]
fn a_program_that_changed_during_the_answer_is_spared() {
    struct Changes(std::path::PathBuf, &'static str, &'static [u8]);
    impl io::Read for Changes {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            fs::write(&self.0, self.1)?;
            self.2.read(buffer)
        }
    }
    for (then, expected) in [("very-long-worker-b\0", 0), ("very-long-worker-a\0", 1)] {
        let (proc, _) = fixture("changes", "very-long-worke");
        let arguments = proc.process(42).join("cmdline");
        fs::write(&arguments, "very-long-worker-a\0").unwrap();
        let words = ["-ie", "very-long-worker-a"].map(OsString::from);
        let (parsed, sig) = parse_args("killall", &words).unwrap();
        let mut input = io::BufReader::new(Changes(arguments, then, b"y\n"));
        let mut sent = 0;
        run(&proc, parsed, sig, &mut input, |_, _| {
            sent += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, expected, "{then}");
        fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
    }
}

// psmisc 23.7 passes over a process whose arguments have another name, and signals one without
// any that has the first 15 bytes, unless -e is given. Here neither is certain.
#[test]
fn a_cut_name_is_not_certain() {
    let (proc, row) = fixture("cut", "very-long-worke");
    let long = Target::Name(b"very-long-worker-other");
    let pattern = Target::Pattern(regex(b"worke$", false).unwrap());
    for arguments in ["", "python3\0worker.py\0"] {
        fs::write(proc.process(42).join("cmdline"), arguments).unwrap();
        for target in [&long, &pattern] {
            assert_eq!(target.accepts(&proc, &row, false).unwrap(), None);
        }
        let other = Target::Name(b"very-long-other");
        assert_eq!(other.accepts(&proc, &row, false).unwrap(), Some(false));
        let words = ["very-long-worker-other"].map(OsString::from);
        let (parsed, _) = parse_args("killall", &words).unwrap();
        // Signal 0 reaches nobody, whoever has the number 42.
        assert!(!run(&proc, parsed, 0, &mut io::empty(), kill).unwrap());
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}
