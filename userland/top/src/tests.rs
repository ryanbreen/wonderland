use super::{
    fields::{Process, Shared, Value},
    keys::Action,
    sample::{Frame, History},
    *,
};
use bu_proc::Proc;
use bu_screen::{Decoder, Key};
use std::{fs, path::PathBuf, rc::Rc};

fn options(args: &[&str]) -> Options {
    let args: Vec<_> = args.iter().map(|s| s.as_bytes()).collect();
    parse(&args).unwrap()
}
fn error(args: &[&str]) -> String {
    let args: Vec<_> = args.iter().map(|s| s.as_bytes()).collect();
    String::from_utf8(parse(&args).err().unwrap()).unwrap()
}

/// A small system of two processes, one of them with two threads.
struct System {
    root: PathBuf,
    p: Proc,
}
impl Drop for System {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl System {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("top-{}-{name}", std::process::id()));
        let new = Self {
            p: Proc::new(&root),
            root,
        };
        new.write("etc/passwd", "ann:x:34:0::/:/bin/sh\n");
        new.write("etc/group", "staff:x:2:\n");
        new.write(
            "proc/meminfo",
            "MemTotal: 4000 kB\nMemFree: 500 kB\nMemAvailable: 1000 kB\nBuffers: 100 kB\n\
             Cached: 200 kB\nSReclaimable: 10 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        );
        new.write("proc/uptime", "600.00 20.00\n");
        new.write("proc/loadavg", "1.25 0.50 0.25 1/2 9\n");
        new.at(0, 1);
        new
    }
    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    /// Two seconds for each step, of which process 7 has 40 ticks.
    fn at(&self, step: u32, start: u32) {
        let (busy, idle) = (50 * step, 150 * step);
        self.write(
            "proc/stat",
            format!(
                "cpu {} 0 20 {} 0 0 0 0 10 0\ncpu0 {} 0 10 50 0 0 0 0 0 0\n\
                 cpu1 40 0 10 {} 0 0 0 0 0 0\nctxt 100\n",
                80 + busy,
                100 + idle,
                40 + busy,
                50 + idle
            ),
        );
        for (pid, tid, ticks, rss) in [(7, 7, 10 + 40 * step, 10), (7, 8, 5, 10), (9, 9, 20, 100)] {
            let stat = format!(
                "{tid} (worker {tid}) S 1 1 1 0 0 0 0 0 0 0 {ticks} 0 0 0 20 0 2 0 {start} \
                 1048576 {rss}\n"
            );
            if pid == tid {
                self.write(&format!("proc/{pid}/stat"), &stat);
                self.write(&format!("proc/{pid}/cmdline"), b"run\0\xff\x1b[2J\n\0");
                let status = format!("Name:\tw\nPid:\t{pid}\nUid:\t12 34 34 34\n");
                self.write(&format!("proc/{pid}/status"), status);
            }
            self.write(&format!("proc/{pid}/task/{tid}/stat"), stat);
        }
    }
    fn top(&self, args: &[&str]) -> Top {
        self.with(options(args))
    }
    fn with(&self, mut o: Options) -> Top {
        // Sampling looks for the files where a replay would, one level down.
        o.readonly = false;
        let mut history = History::new(Proc::new(&self.root));
        let frame = history.read(&o).unwrap();
        Top { o, history, frame }
    }
}
/// The program, without its terminal.
struct Top {
    o: Options,
    history: History,
    frame: Frame,
}
impl Top {
    fn next(&mut self) {
        self.frame = self.history.read(&self.o).unwrap();
    }
    fn lines(&mut self, width: usize) -> Vec<Vec<u8>> {
        self.frame.lines(&mut self.o, width)
    }
    fn screen(&mut self) -> Vec<String> {
        let view = self.frame.view(&mut self.o, 24, 100);
        view.lines.iter().map(|line| plain(line)).collect()
    }
    /// The first word of each task.
    fn tasks(&mut self) -> Vec<String> {
        let lines = self.lines(400);
        let first = |line: &Vec<u8>| plain(line).split_whitespace().next().unwrap().to_owned();
        lines[7..].iter().map(first).collect()
    }
    fn press(&mut self, key: Key) -> Action {
        self.frame.view(&mut self.o, 24, 100);
        self.o.key(key, &self.frame, (24, 100))
    }
    /// What the last key does.
    fn keys(&mut self, raw: &[u8]) -> Action {
        let mut decoder = Decoder::default();
        decoder.push(raw);
        let mut last = Action::Draw;
        while let Some(key) = decoder.take(true) {
            last = self.press(key);
        }
        last
    }
}
/// A line without its SGR.
fn plain(line: &[u8]) -> String {
    let text = String::from_utf8_lossy(line);
    let mut parts = text.split('\x1b');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(part.split_once('m').map_or("", |(_, rest)| rest));
    }
    out
}
fn said(text: &str) -> Action {
    Action::Say(text.into())
}

#[test]
fn diagnostics_are_those_of_the_reference() {
    for (id, args) in [
        ("delay", &["-dxyz"][..]),
        ("iterations", &["-n0"]),
        ("pid", &["-pbad"]),
        ("sort", &["-oBAD"]),
        (
            "limit",
            &["-p1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21"],
        ),
        ("short", &["-Z"]),
        ("long", &["--foo"]),
        ("operand", &["-b", "x"]),
        ("missing", &["-b", "-n"]),
        ("negative", &["-d", "-1"]),
        ("empty", &["-p", ""]),
        ("lower", &["-opid"]),
        ("secure", &["-bsd0"]),
        ("conflict", &["-p1", "-u0"]),
        ("dirty", &["-onDRT", "-n0"]),
        ("eq", &["-n=1", "-oBAD"]),
        ("spaced", &["--iterations", "=", "1", "-oBAD"]),
    ] {
        let golden = fs::read_to_string(format!("suite/golden/{id}.err")).unwrap();
        assert_eq!(format!("{{prog}}: {}\n", error(args)), golden, "{id}");
    }
    assert_eq!(
        parse(&[b"-o\xff"]).err().unwrap(),
        b"unrecognized field name '\xff'"
    );
}

#[test]
fn options_combine() {
    for flag in ["--batch-mode", "--batch"] {
        let long = options(&[flag, "--iter=1", "--"]);
        assert!(long.batch);
        assert_eq!(long.frames, Some(1));
    }
    let o = options(&["-bHn2", "--delay=.25", "-p0,9", "--pid", "7", "-o", "-%MEM"]);
    assert!(o.batch && o.threads && o.ascending);
    assert_eq!(o.frames, Some(2));
    assert_eq!(o.delay.as_millis(), 250);
    assert_eq!(o.pids, [std::process::id(), 9, 7]);
    // A width is optional, and the next option is not one.
    let o = options(&["-w", "-c"]);
    assert!(o.args && o.width == Some(0));
    assert_eq!(options(&["-w120"]).dimensions(30, 90), (30, 90));
    assert_eq!(options(&["-w", "60"]).dimensions(30, 90), (30, 60));
}

#[test]
fn shares_and_order_follow_the_samples() {
    let system = System::new("deltas");
    let mut top = system.top(&["-o", "-%MEM"]);
    assert_eq!(top.tasks(), ["7", "9"]);
    system.at(1, 1);
    top.next();
    top.keys(b"P");
    let lines = top.lines(160);
    assert!(plain(&lines[2]).contains("25.0 us"));
    assert!(plain(&lines[8]).contains(" 40.0 "));
    top.keys(b"R");
    assert_eq!(top.tasks(), ["7", "9"]);
    // Another process with the same number starts from nothing.
    system.at(2, 60100);
    top.next();
    let all = plain(&top.lines(160).concat());
    assert!(all.contains(" 90.0 ") && !all.contains(" 40.0 "));
}

#[test]
fn the_first_frame_is_of_recent_activity() {
    let system = System::new("first");
    let o = options(&[]);
    let mut history = History::new(Proc::new(&system.root));
    history
        .resample(&o, |delay| {
            assert_eq!(delay, 200_000_000);
            system.at(1, 1);
            Ok(())
        })
        .unwrap();
    let mut top = Top {
        frame: history.read(&o).unwrap(),
        history,
        o,
    };
    let lines = top.lines(160);
    assert!(plain(&lines[2]).contains("25.0 us"));
    assert!(plain(&lines[7]).contains(" 40.0 "));
}

#[test]
fn a_memory_node_is_the_sum_of_its_processors() {
    let system = System::new("nodes");
    for (node, cpus) in [(0, &[0, 2][..]), (3, &[1])] {
        for cpu in cpus {
            let at = format!("sys/devices/system/node/node{node}/cpu{cpu}");
            fs::create_dir_all(system.root.join(at)).unwrap();
        }
    }
    let o = options(&[]);
    let mut history = History::new(Proc::new(&system.root));
    let cpus = |n: [[u64; 2]; 3]| {
        let line =
            |name: &str, [user, idle]: [u64; 2]| format!("{name} {user} 0 0 {idle} 0 0 0 0\n");
        let all = [0, 1].map(|i| n.iter().map(|cpu| cpu[i]).sum());
        let each = (0..3).map(|i| line(&format!("cpu{i}"), n[i]));
        system.write("proc/stat", &(line("cpu", all) + &each.collect::<String>()));
    };
    cpus([[0, 0]; 3]);
    history.read(&o).unwrap();
    cpus([[10, 90], [80, 20], [30, 70]]);
    let frame = history.read(&o).unwrap();
    let mut top = Top { frame, history, o };
    let shown = |top: &mut Top| {
        let lines = top.lines(80);
        let at = lines.iter().position(|l| l.starts_with(b"%")).unwrap();
        let rows = lines[at..].iter().take_while(|l| l.starts_with(b"%"));
        rows.map(|l| plain(l)[..14].to_owned()).collect::<Vec<_>>()
    };
    top.keys(b"2");
    assert_eq!(
        shown(&mut top),
        ["%Cpu(s): 40.0 ", "%Node0 : 20.0 ", "%Node3 : 80.0 "]
    );
    top.keys(b"30\n");
    assert_eq!(
        shown(&mut top),
        ["%Node0 : 20.0 ", "%Cpu0  : 10.0 ", "%Cpu2  : 30.0 "]
    );
    // A number between two nodes is none.
    top.keys(b"31\n");
    assert_eq!(shown(&mut top).len(), 3);
    // The key 1 leaves the node behind, so that 2 shows them all at once.
    top.keys(b"1");
    top.keys(b"2");
    assert_eq!(
        shown(&mut top),
        ["%Cpu(s): 40.0 ", "%Node0 : 20.0 ", "%Node3 : 80.0 "]
    );
}

#[test]
fn keys_that_add_tasks_ask_for_a_new_baseline() {
    let system = System::new("selection");
    for (args, key) in [(&["-p7"][..], b"="), (&[], b"H")] {
        assert_eq!(system.top(args).keys(key), Action::Resample);
    }
    // The tasks of other users are there already.
    let mut top = system.top(&["-u12"]);
    assert!(top.tasks().is_empty());
    top.keys(b"u34\n");
    assert_eq!(top.tasks().len(), 2);
}

#[test]
fn threads_have_rows_and_own_files() {
    let system = System::new("threads");
    let mut top = system.top(&["-H1c", "-p7"]);
    let lines = top.lines(160);
    assert!(lines[1].starts_with(b"Threads:") && lines[3].starts_with(b"%Cpu1"));
    let rows = &lines[8..];
    let ids = [0, 1].map(|i| {
        plain(&rows[i])
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    });
    assert_eq!(ids, ["7", "8"]);
    // The reference has a mark for bytes that are no character, and for controls.
    assert!(rows.iter().all(|r| plain(r).contains("run ??[2J")));

    for (at, id) in [("ns", 100), ("task/7/ns", 100), ("task/8/ns", 200)] {
        let dir = system.p.process(7).join(at);
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(format!("net:[{id}]"), dir.join("net")).unwrap();
    }
    let shared = Rc::new(Shared::new(7));
    let seen = [None, Some(7), Some(8)].map(|tid| {
        let process = Process::new(&system.p, &shared, tid);
        process.own(&system.p).namespace(7, "net").unwrap()
    });
    assert_eq!(seen, [100, 100, 200]);
    system.write("proc/7/task/8/status", "Uid:\t12 56 56 56\n");
    assert_eq!(system.top(&["-H", "-u56"]).tasks(), ["8"]);
}

#[test]
fn a_name_cannot_stand_for_the_lines_of_status() {
    let system = System::new("names");
    system.write(
        "proc/9/status",
        "Name:\tw\nUid:\t0 0 0 0\nPid:\t9\nUid:\t12 56 56 56\n",
    );
    assert_eq!(system.top(&["-u56"]).tasks(), ["9"]);
    assert!(system.top(&["-u0"]).tasks().is_empty());
}

#[test]
fn large_numbers_stay_in_their_columns() {
    let system = System::new("wide");
    let stat = "7 (big) R 1 1 1 0 0 0 0 0 0 0 10 0 0 0 -100 0 1 0 1 12884901888 602931\n";
    system.write("proc/7/stat", stat);
    system.write("proc/7/statm", "3145728 602931 262144\n");
    system.write("proc/meminfo", "MemTotal: 8000000 kB\n");
    let row = plain(&system.top(&["-p7"]).lines(160)[7]);
    assert_eq!(&row[17..48], " rt   0   12.0g   2.3g   1.0g R");
    let o = options(&[]);
    for (name, n, expected) in [
        ("ioW", 532_480_000, "507.8m"),
        ("ioR", 5_324_800, "5.1m"),
        ("ioWop", 130_000, "127k"),
        ("ioRop", 999, "999"),
        ("nMin", 21_232, "21k"),
        ("nMaj", u64::MAX as i128, "16e"),
    ] {
        let field = columns::index(name);
        let text = Value::Number(n).format(field, 6, &o, 0, 1);
        assert_eq!(text, expected.as_bytes(), "{name}");
    }
}

#[test]
fn every_field_with_a_number_sorts_by_it() {
    let system = System::new("fields");
    for (pid, n) in [(7, 1), (9, 2)] {
        let file = |name: &str, text: String| system.write(&format!("proc/{pid}/{name}"), text);
        let stat = format!(
            "{pid} (w) S 1 {n} {n} {n} 9 0 {n} 0 {n} 0 20 0 0 0 20 0 {n} 0 1 1048576 100{} {n}\n",
            " 0".repeat(14)
        );
        file("stat", stat);
        file(
            "status",
            format!("Uid:\t{n} {n} {n} {n}\nGid:\t1 {n} 3 4\n"),
        );
        file("statm", format!("100 20 3 {n} 0 {n} 0\n"));
        file(
            "io",
            format!("read_bytes: {n}\nsyscr: {n}\nwrite_bytes: {n}\nsyscw: {n}\n"),
        );
        let mut smaps = String::new();
        for (i, kind) in [
            "rw-p 0 00:00 0 [heap]",
            "r-xp 0 00:01 1 /app",
            "rw-s 0 00:00 0",
        ]
        .iter()
        .enumerate()
        {
            let anon = if i == 1 { 0 } else { n };
            smaps.push_str(&format!(
                "{0:x}000-{1:x}000 {kind}\nRss: {n} kB\nPss: {n} kB\nAnonymous: {anon} kB\n\
                 Swap: {n} kB\nPrivate_Clean: {n} kB\nPrivate_Dirty: 0 kB\n",
                i + 1,
                i + 2
            ));
        }
        file("smaps", smaps);
    }
    for name in [
        "PGRP", "SID", "TTY", "nMin", "nMaj", "nTH", "UID", "GID", "RUID", "CODE", "DATA", "SWAP",
        "USED", "RSan", "RSfd", "RSsh", "PSan", "PSfd", "PSsh", "RSS", "PSS", "USS", "ioR", "ioW",
        "ioRop", "ioWop",
    ] {
        for (sign, order) in [("+", ["9", "7"]), ("-", ["7", "9"])] {
            let mut top = system.top(&["-o", &format!("{sign}{name}")]);
            assert_eq!(top.tasks(), order, "{sign}{name}");
        }
    }
}

#[test]
fn questions_about_a_task() {
    let system = System::new("questions");
    let mut top = system.top(&["-o-PID"]);
    // No answer is the first task, and then SIGTERM.
    assert_eq!(top.keys(b"k\n\n"), Action::Kill(7, 15));
    assert_eq!(top.keys(b"k42\nhup\n"), Action::Kill(42, 1));
    assert_eq!(top.keys(b"k9\n0\n"), Action::Draw);
    assert_eq!(top.keys(b"k9\nbad\n"), said("Invalid signal"));
    assert_eq!(top.keys(b"kx\n"), said("Unacceptable integer"));
    assert_eq!(top.keys(b"k0\n9\n"), Action::Kill(std::process::id(), 9));
    assert_eq!(top.keys(b"r7\n-1\n"), Action::Nice(7, -1));
    // Nothing for the value leaves it, and Escape leaves the question.
    assert_eq!(top.keys(b"r\n\n"), Action::Draw);
    top.keys(b"k9");
    assert_eq!(top.press(Key::Escape), Action::Draw);
    assert!(top.o.question().is_none());
    assert_eq!(
        top.keys(b"Y12\n"),
        said("unable to inspect, pid 12 not found")
    );
    assert_eq!(top.keys(b"q"), Action::Quit);
}

#[test]
fn only_a_process_in_view_is_offered() {
    let system = System::new("offered");
    let mut top = system.top(&["-o-PID"]);
    let asked = |top: &mut Top, keys: &[u8]| {
        assert_eq!(top.keys(keys), Action::Draw);
        let question = top
            .o
            .question()
            .map(|text| String::from_utf8(text).unwrap());
        top.press(Key::Escape);
        question
    };
    top.keys(b"A-");
    assert_eq!(asked(&mut top, b"k").unwrap(), "PID to signal/kill ");
    assert_eq!(asked(&mut top, b"r").unwrap(), "PID to renice ");
    assert_eq!(asked(&mut top, b"Y").unwrap(), "inspect at PID ");
    for keys in [&b"k\n"[..], b"k-1\n", b"r\n", b"Y\n"] {
        assert_eq!(asked(&mut top, keys), None);
    }
    assert_eq!(top.keys(b"k7\n\n"), Action::Kill(7, 15));

    // macOS and FreeBSD list the kernel as PID 0, which kill(2) takes for a group.
    let stat = "0 (kernel) S 0 0 0 0 0 0 0 0 0 0 9 0 0 0 20 0 1 0 1 1048576 100\n";
    system.write("proc/0/stat", stat);
    let mut top = system.top(&["-o-PID"]);
    assert_eq!(top.tasks()[0], "0");
    assert_eq!(asked(&mut top, b"k").unwrap(), "PID to signal/kill ");
    assert_eq!(asked(&mut top, b"k\n"), None);
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
#[test]
fn the_number_of_a_thread_is_no_pid() {
    let own = std::process::id();
    let o = options(&["-H", &format!("-p{own}")]);
    let mut history = History::new(Proc::new("/"));
    let frame = history.read(&o).unwrap();
    let thread = frame.rows.iter().map(|row| row.stat.pid);
    let thread = thread.clone().find(|&id| id != own).unwrap();
    let mut top = Top { o, history, frame };
    assert_eq!(top.keys(b"k\n0\n"), Action::Draw);
    assert_eq!(top.keys(b"k\n\n"), Action::Kill(own, 15));
    let refused = said(&format!("{thread} is a thread of PID {own}"));
    assert_eq!(top.keys(format!("r{thread}\n").as_bytes()), refused);
    assert_eq!(top.keys(format!("Y{thread}\n").as_bytes()), refused);
}

#[test]
fn a_number_that_another_process_took_is_left_alone() {
    let system = System::new("taken");
    let mut top = system.top(&[]);
    assert_eq!(top.keys(b"k7\n\n"), Action::Kill(7, 15));
    let ask = |top: &Top, pid| super::run::allowed(&top.o, &top.frame, pid);
    top.o.readonly = false;
    assert!(ask(&top, 7).is_ok() && ask(&top, 4000).is_ok());
    system.at(0, 2);
    assert_eq!(ask(&top, 7).unwrap_err().raw_os_error(), Some(3));
}

// Compared with the reference in both locales.
#[test]
fn what_the_terminal_cannot_show_is_marked() {
    use super::line::cells_in;
    use bu_bytes::Charset;
    let text = b"\xc3\xaf \xe6\xbc\xa2\xff\xc2\x85\x1b";
    let shown = |limit, charset| String::from_utf8(cells_in(text, limit, charset).0).unwrap();
    assert_eq!(shown(80, Charset::Utf8), "\u{ef} \u{6f22}????");
    assert_eq!(shown(80, Charset::Bytes), "?? ??????.");
    assert_eq!(shown(3, Charset::Utf8), "\u{ef} ");
}

#[test]
fn every_screen_fits_in_every_window() {
    let system = System::new("sizes");
    let widths = |step| (1..=140).step_by(step);
    for (keys, step) in [
        (&b"f"[..], 1),
        (b"h", 7),
        (b"hh", 7),
        (b"Z", 7),
        (b"Y9\n", 7),
        (b"Y9\n\n", 7),
        (b"tm1C\x0b", 7),
        (b"ttmmA", 7),
    ] {
        let mut top = system.top(&[]);
        top.keys(keys);
        for (width, height) in widths(step).flat_map(|w| (1..=50).map(move |h| (w, h))) {
            let view = top.frame.view(&mut top.o, height, width);
            let wide = |line: &Vec<u8>| bu_screen::columns(plain(line).as_bytes()) > width;
            assert!(!view.lines.iter().any(wide), "{keys:?} {width} {height}");
        }
    }
}

#[test]
fn the_heading_stays_below_a_tall_summary() {
    // Both measured from the original: what the summary loses in a low window, and how wide
    // its graphs are.
    let system = System::new("tall");
    let mut top = system.top(&["-d1"]);
    top.keys(b"1");
    let view = top.frame.view(&mut top.o, 5, 40);
    assert_eq!(view.message, 3);
    assert!(plain(&view.lines[4]).contains("PID"));
    let widths = |n| [80, 82, 90, 101, 120, 122].map(|width| super::summary::fit(n, width));
    assert_eq!(widths(2).map(|(_, each)| each), [39, 40, 44, 49, 59, 60]);
    assert_eq!(widths(3).map(|(_, each)| each), [25, 26, 28, 32, 38, 39]);
    assert_eq!(widths(4)[3..], [(4, 24), (4, 28), (4, 29)]);
}

#[test]
fn secure_mode_refuses_what_changes_a_task() {
    let system = System::new("secure");
    let mut top = system.top(&["-s"]);
    for key in *b"krds\x12" {
        assert_eq!(
            top.press(Key::Byte(key)),
            said("Unavailable in secure mode")
        );
        assert!(top.o.question().is_none());
    }
    // proc_sys(5): the administrator can set it for all others.
    let etc = system.root.join("etc");
    system.write(
        "etc/toprc",
        "s    # secure mode switch\n5.0  # delay in seconds\n",
    );
    let load = |args: &[&[u8]], root| Options::load(args, None, &etc, root);
    let o = load(&[], false).unwrap();
    assert!(o.secure && o.delay == Duration::from_secs(5));
    assert_eq!(
        load(&[b"-d1"], false).err().unwrap(),
        br#"-d disallowed in "secure" mode"#
    );
    assert!(!load(&[b"-d1"], true).unwrap().secure);
}

#[test]
fn a_command_says_what_is_wrong_with_it() {
    let system = System::new("messages");
    let mut top = system.top(&[]);
    for (keys, text) in [
        (&b"\x01"[..], "Unknown command - try 'h' for help"),
        (b"%", "Unknown command - try 'h' for help"),
        (b"n-1\n", "Invalid maximum"),
        (b"dx\n", "Unacceptable floating point"),
        (b"unosuch\n", "Invalid user"),
        (b"Lnowhere\n", "\"nowhere\" not found"),
        (b"&", "\"nowhere\" not found"),
    ] {
        assert_eq!(top.keys(keys), said(text), "{keys:?}");
    }
}

#[test]
fn the_tree_folds_and_keeps_its_place() {
    let system = System::new("tree");
    let stat = "9 (child) S 7 1 1 0 0 0 0 0 0 0 20 0 150 0 20 0 1 0 1 1048576 100\n";
    system.write("proc/9/stat", stat);
    let mut top = system.top(&["-o%CUU", "-S"]);
    assert!(plain(&top.lines(120)[7]).contains("0:01.70"));
    top.keys(b"V");
    let lines = top.lines(120);
    assert!(lines[7].ends_with(b"worker 7") && lines[8].ends_with(b" `- child"));
    top.keys(b"v");
    assert_eq!(top.tasks(), ["7"]);
    top.keys(b"vV");
    assert_eq!(top.tasks().len(), 2);
    top.keys(b"Lworker\n");
    assert_eq!(top.o.offset, 1);
}

#[test]
fn filters_compare_the_text_of_the_field() {
    for (query, field, expected) in [
        ("PID>9", "10", true),
        ("RES>5000", "13356", true),
        ("VIRT<9000", "63084", false),
        ("%CPU>3.0", "100.0", true),
        ("!NI<-2", "-10", false),
        ("RES>9000", "12.0m", true),
        ("ioW>9000000", "507.8m", true),
        ("nMin<3000", "21k", false),
        ("TIME+>9:00.00", "10:00.00", true),
        ("PID=1", "10", true),
    ] {
        for exact in [false, true] {
            let p = Predicate::parse(query.as_bytes(), exact).unwrap();
            assert_eq!(p.accepts(field.as_bytes()), expected, "{query}");
        }
    }
    // One for a field that is out of view waits until it is shown.
    let system = System::new("filters");
    let mut top = system.top(&["-o-PID"]);
    top.keys(b"oPPID=99999\n");
    assert_eq!(top.tasks().len(), 2);
    top.keys(b"oPID=9\n");
    assert_eq!(top.tasks(), ["9"]);
    top.keys(b"=");
    assert_eq!(top.tasks().len(), 2);
}

#[test]
fn fields_are_shown_moved_and_sorted_by() {
    let system = System::new("move");
    let mut top = system.top(&[]);
    // The mark starts on the field that sorts. Move PID, the first one, below USER.
    top.keys(b"f");
    top.press(Key::Home);
    top.press(Key::Right);
    top.press(Key::Down);
    top.press(Key::Left);
    top.keys(b"sq");
    let heading = plain(&top.lines(100)[6]);
    assert!(heading.starts_with("USER"), "{heading}");
    assert!(heading[..20].contains("PID"), "{heading}");
    assert_eq!(top.o.order, columns::index("PID"));
    assert_eq!(top.tasks(), ["ann", "ann"]);

    // The last column needs room for its name and a space.
    let mut top = system.top(&["-b"]);
    let mut ends =
        |width: usize, name: &str| plain(&top.lines(width)[6]).trim_end().ends_with(name);
    assert!(ends(78, "TIME+") && ends(79, "COMMAND"));
}

#[test]
fn colors_are_as_many_as_the_terminal_has() {
    let system = System::new("colors");
    let mut top = system.top(&[]);
    top.keys(b"ZT0");
    top.press(Key::Down);
    let last = top.o.colors[window::TASK];
    assert!(last >= 7);
    top.press(Key::Up);
    assert_eq!(top.o.colors[window::TASK], 0);
    for (color, sgr) in [
        (3, "\x1b[0;33m"),
        (12, "\x1b[0;94m"),
        (200, "\x1b[0;38;5;200m"),
    ] {
        top.o.colors[window::TASK] = color;
        let screen = top.frame.view(&mut top.o, 24, 100).lines.concat();
        assert!(String::from_utf8_lossy(&screen).contains(sgr), "{color}");
    }
    top.press(Key::Escape);
    assert!(!top.o.color);
}

#[test]
fn each_window_keeps_its_own_settings() {
    let system = System::new("windows");
    let mut top = system.top(&[]);
    top.keys(b"AaGabcd\n");
    let screen = top.screen();
    assert!(screen[0].starts_with("2:abc - "));
    let numbers = ["1  ", "2  ", "3  ", "4  "];
    let headings = screen.iter().filter(|l| l.contains(" PID "));
    for (line, number) in headings.zip(numbers) {
        assert!(line.starts_with(number), "{line}");
    }
    top.keys(b"-wA");
    let screen = top.screen();
    assert!(screen[0].starts_with("top - ") && screen[6].starts_with("    PID USER"));
}

#[test]
fn processors_are_added_up_and_marked_by_kind() {
    let system = System::new("topology");
    system.write(
        "proc/cpuinfo",
        "processor : 0\nphysical id : 0\ncore id : 3\n\nprocessor : 1\nphysical id : 0\n\
         core id : 3\n\nprocessor : 2\nphysical id : 0\ncore id : 4\n",
    );
    system.write(
        "proc/stat",
        "cpu 20 0 0 10 0 0 0 0\ncpu0 10 0 0 0 0 0 0 0\ncpu1 0 0 0 10 0 0 0 0\n\
         cpu2 10 0 0 0 0 0 0 0\n",
    );
    let mut top = system.top(&["-1"]);
    top.keys(b"!");
    let screen = top.screen();
    assert!(
        screen[2].starts_with("0-1    :") && screen[2].contains(" 50.0 us"),
        "{screen:#?}"
    );
    assert!(screen[4].starts_with("MiB"));
    top.keys(b"!!555");
    let screen = top.screen();
    assert!(screen[2].starts_with("%CpE2") && screen[3].starts_with("MiB"));
}

#[test]
fn panels_show_the_first_task_and_mark_its_elements() {
    let system = System::new("panels");
    system.write("proc/9/environ", b"ONE=two words\0TWO=\xff\0");
    system.write("proc/9/cmdline", b"one two\0three\0");
    let mut top = system.top(&["-oPID"]);
    let picked = |top: &mut Top| {
        let lines = top.frame.view(&mut top.o, 24, 80).lines.concat();
        let mark = b"\x1b[0;7m";
        let at = lines.windows(6).rposition(|s| s == mark).unwrap() + 6;
        lines[at..].split(|&b| b == 27).next().unwrap().to_vec()
    };
    for (key, first, next) in [
        (14, &b"ONE=two words"[..], &b"TWO=?"[..]),
        (11, b"one two", b"three"),
    ] {
        top.press(Key::Byte(key));
        assert!(top.screen().iter().any(|l| l.contains("for pid 9")));
        top.keys(b"\t");
        assert_eq!(picked(&mut top), first);
        top.keys(b"\t");
        assert_eq!(picked(&mut top), next);
        // Shift goes back, and around from the first.
        top.keys(b"\x1b[Z");
        assert_eq!(picked(&mut top), first);
        top.keys(b"\x1b[Z");
        assert_eq!(picked(&mut top), next);
        top.press(Key::Byte(key));
        assert!(!top.screen().iter().any(|l| l.contains("for pid 9")));
    }
}

#[test]
fn a_file_can_be_read_and_searched() {
    let system = System::new("inspect");
    let mut top = system.top(&["-o-PID"]);
    top.o.entries = vec![b"file\tStatus\t/proc/%d/status".to_vec()];
    top.keys(b"Y9\n\n");
    let screen = top.screen();
    assert!(screen[0].starts_with("Inspection View at pid: 9, running worker 9."));
    assert!(screen[3].starts_with("Status: 1-3 lines,   1-100 columns, 32 bytes read"));
    assert_eq!(top.keys(b"L34\n"), Action::Draw);
    assert!(top.screen()[4].starts_with("34 34 34"));
    assert_eq!(top.keys(b"Lnone\n"), said("\"none\" not found"));
    top.keys(b"q");
    assert!(top.screen()[0].starts_with("top - "));
}

#[test]
fn settings_are_read_as_they_were_saved() {
    let system = System::new("settings");
    let etc = system.root.join("etc");
    let path = system.root.join("home/toprc");
    let load = |args: &[&[u8]]| Options::load(args, Some(path.clone()), &etc, true);
    load(&[]).unwrap().save(false).unwrap();
    let theirs = fs::read(&path).unwrap();
    load(&[]).unwrap().save(false).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        String::from_utf8(theirs.clone()).unwrap()
    );

    // What the options say is not what was saved, and lines written by hand stay.
    let by_hand = b"\n# mine\npipe\tA\techo\tx\ngarbage\n";
    fs::write(&path, [&theirs, &by_hand[..]].concat()).unwrap();
    let mut top = system.with(load(&[]).unwrap());
    top.keys(b"Ag3\nc1SiGMe\n");
    top.keys(b"OPID>5\n");
    assert_eq!(top.keys(b"W"), Action::Save);
    top.o.save(false).unwrap();
    assert!(fs::read(&path).unwrap().ends_with(by_hand));
    let again = load(&[]).unwrap();
    assert!(again.alternate && again.current == 2 && again.name == b"Me");
    assert_eq!(again.predicates[0].raw, b"PID>5");
    let before = again.windows.iter().map(|w| w.args).collect::<Vec<_>>();
    let after = load(&[b"-c"]).unwrap();
    assert_ne!(before[2], after.windows[2].args);

    // A link stays a link, also before its file is there.
    let link = system.root.join("home/link");
    std::os::unix::fs::symlink("../dots/top/toprc", &link).unwrap();
    let linked = Options::load(&[], Some(link.clone()), &etc, true).unwrap();
    linked.save(false).unwrap();
    linked.save(false).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(
        fs::read(system.root.join("dots/top/toprc")).unwrap(),
        theirs
    );
    // Root does not follow the link of another user, which this one is unless root runs this.
    if bu_sys::user_ids().1 != 0 {
        let error = linked.save(true).unwrap_err();
        assert_eq!(error.to_string(), "The link belongs to another user");
    }
    let device = Options::load(&[b"-A"], Some("/dev/null".into()), &etc, true).unwrap();
    assert_eq!(
        device.save(false).unwrap_err().to_string(),
        "Not a regular file"
    );

    // -A does without the file.
    assert!(!load(&[b"-A"]).unwrap().alternate);
    fs::write(&path, "another\nprogram\n").unwrap();
    let error = String::from_utf8(load(&[]).err().unwrap()).unwrap();
    let name = path.display();
    assert_eq!(
        error,
        format!("incompatible rcfile, you should delete '{name}'")
    );
}
