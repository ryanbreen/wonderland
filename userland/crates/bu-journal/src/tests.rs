use super::*;
use bu_time::Zone;
use std::{io::Write, os::unix::fs::PermissionsExt};

const B1: &str = "BREENIX-LOG 1 boot=aa-1 source=web limit=262144 archives=4\n";
const B2: &str = "BREENIX-LOG 1 boot=bb-2 source=web limit=262144 archives=4\n";

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bu-journal-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn put(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }
    fn add(&self, name: &str, text: &str) {
        let file = fs::OpenOptions::new().append(true).open(self.0.join(name));
        file.unwrap().write_all(text.as_bytes()).unwrap();
    }
    fn journal(&self) -> Journal {
        Journal::open(&self.0).unwrap()
    }
    fn store(&self) -> PathBuf {
        self.0.join("journal")
    }
    fn writer(&self, boot: &str) -> Writer {
        Writer::new(&self.store(), None, Some(boot.into()), false)
    }
    /// The files of the journal, by the first number in each.
    fn files(&self) -> Vec<PathBuf> {
        let files = record::files(&self.store()).unwrap().into_iter();
        files.map(|(_, path)| path).collect()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn said(text: &str) -> Record<'_> {
    Record {
        text: text.as_bytes(),
        ..Record::default()
    }
}

/// A line of the journal: its number, the boot, the seconds since its start, the time, and the text.
fn line(number: u64, boot: &str, since: i64, at: i64, text: &str) -> String {
    let (since, at) = (Some(since * 1_000_000), Some(at * 1_000_000));
    let mut out = Vec::new();
    Record {
        number,
        boot: Some(boot),
        since,
        at,
        ..said(text)
    }
    .encode(&mut out);
    String::from_utf8(out).unwrap()
}

/// The texts that the journal has, forward or from the end.
fn read(journal: &mut Journal, boot: Option<&str>, back: bool, most: usize) -> Vec<String> {
    let boot = boot.map(Rc::from);
    let ask = Ask {
        logs: &|_| true,
        takes: &|_| true,
        boot,
        back,
        most,
    };
    let entries = journal.read(ask).unwrap().collect::<io::Result<Vec<_>>>();
    texts(&entries.unwrap())
}

fn texts(entries: &[Entry]) -> Vec<String> {
    let text = |e: &Entry| String::from_utf8_lossy(&e.text).into_owned();
    entries.iter().map(text).collect()
}

fn pack(path: &Path) {
    let mut packed = Vec::new();
    let mut plain = File::open(path).unwrap();
    bu_flate::encode(&mut plain, &mut packed, bu_flate::Format::Gzip, 6, None, 0).unwrap();
    let mut name = path.as_os_str().to_owned();
    name.push(".gz");
    fs::write(name, packed).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn a_record_is_read_as_it_was_written() {
    let whole = Record {
        number: 7,
        boot: Some("aa-1"),
        since: Some(5),
        at: Some(-1),
        priority: Some(38),
        pid: Some(4),
        uid: Some(0),
        service: Some("sshd"),
        host: b"here",
        tag: b"sshd",
        tag_pid: Some(9),
        text: b" a  b - \xff",
    };
    for record in [
        whole,
        Record::default(),
        Record {
            host: b"a b",
            ..whole
        },
    ] {
        let mut out = Vec::new();
        record.encode(&mut out);
        let read = Record::decode(out.strip_suffix(b"\n").unwrap()).unwrap();
        let host = if record.host == b"a b" {
            b""
        } else {
            record.host
        };
        assert_eq!(read, Record { host, ..record });
    }
    for bad in ["", "7 a 5", "x - - - - - - - - - - t"] {
        assert_eq!(Record::decode(bad.as_bytes()), None, "{bad}");
    }
    let parts = |text: &'static str| parts(text.as_bytes());
    assert_eq!(
        parts("sshd[9]: x: y"),
        (&b"sshd"[..], Some(9), &b"x: y"[..])
    );
    assert_eq!(parts("no name"), (&b""[..], None, &b"no name"[..]));
}

#[test]
fn numbers_go_on_over_files_and_starts_and_the_oldest_files_go() {
    let folder = Folder::new("write");
    let mut writer = folder.writer("aa-1");
    (0..50).for_each(|n| writer.put(said(&format!("a{n}"))).unwrap());
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    assert_eq!(
        (mode(&folder.store()), mode(&folder.files()[0])),
        (0o750, 0o640)
    );
    let mut writer = folder.writer("bb-2");
    writer.limits = (1000, 5000);
    (0..100).for_each(|n| writer.put(said(&format!("b{n}"))).unwrap());
    let files = folder.files();
    let size: u64 = files
        .iter()
        .map(|path| fs::metadata(path).unwrap().len())
        .sum();
    assert!(files.len() > 2 && size <= 5000, "{size} in {files:?}");
    // The number in the name is that of the first entry.
    let text = fs::read_to_string(&files[1]).unwrap();
    let first = text.lines().nth(1).unwrap().split(' ').next().unwrap();
    assert!(files[1]
        .to_str()
        .unwrap()
        .ends_with(&format!("{first:0>20}")));
    let mut journal = folder.journal();
    let ids: Vec<_> = journal
        .boots
        .iter()
        .map(|boot| boot.id.to_string())
        .collect();
    assert_eq!(ids, ["bb-2"]);
    let all = read(&mut journal, None, false, usize::MAX);
    assert_eq!(all.last().unwrap(), "b99");
    let numbers: Vec<_> = (100 - all.len()..100).map(|n| format!("b{n}")).collect();
    assert_eq!(all, numbers);
}

#[test]
fn the_next_entry_says_how_many_are_missing() {
    let folder = Folder::new("missing");
    let mut writer = folder.writer("aa-1");
    writer.put(said("one")).unwrap();
    let (store, aside) = (folder.store(), folder.0.join("aside"));
    fs::rename(&store, &aside).unwrap();
    fs::write(&store, "in its place").unwrap();
    assert!(writer.put(said("two")).is_err() && writer.put(said("three")).is_err());
    fs::remove_file(&store).unwrap();
    fs::rename(&aside, &store).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    writer.put(said("four")).unwrap();
    writer.put(said("five")).unwrap();
    let all = read(&mut folder.journal(), None, false, usize::MAX);
    assert_eq!([&all[0], &all[2], &all[3]], ["one", "four", "five"]);
    let gap = "2 messages are missing here, which could not be written: ";
    assert!(all.len() == 4 && all[1].starts_with(gap), "{all:?}");
}

#[test]
fn a_file_of_other_rights_or_with_a_broken_end_is_not_continued() {
    let folder = Folder::new("rights");
    fs::create_dir(folder.store()).unwrap();
    let path = record::path(&folder.store(), 3);
    let text = format!("{}{}", record::header(&[]), line(3, "aa-1", 1, 1, "old"));
    fs::write(&path, &text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    folder.writer("aa-1").put(said("new")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    // The start of a line whose end never came.
    let newest = folder.files().pop().unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&newest).unwrap();
    file.write_all(b"5 aa-1 9 9 - -").unwrap();
    folder.writer("aa-1").put(said("newer")).unwrap();
    assert_eq!(folder.files().len(), 3);
    let all = read(&mut folder.journal(), None, false, usize::MAX);
    assert_eq!(all, ["old", "new", "newer"]);
}

#[test]
fn the_old_logs_come_once_and_before_all_others() {
    let folder = Folder::new("import");
    folder.put("syslog.1", "Dec 28 10:00:00 h sshd[4]: old\n");
    folder.put("syslog", "Dec 28 11:00:00 h a: new\nno form\n");
    folder.put("auth.log", "2026-12-26T10:30:00Z sudo[5] result=ok\n");
    let old = Some(&*folder.0);
    for text in ["one", "two"] {
        let mut writer = Writer::new(&folder.store(), old, Some("aa-1".into()), false);
        writer.put(said(text)).unwrap();
    }
    let mut journal = folder.journal();
    let ask = Ask {
        logs: &|_| true,
        takes: &|_| true,
        boot: None,
        back: false,
        most: 99,
    };
    let all: Vec<_> = journal.read(ask).unwrap().map(Result::unwrap).collect();
    assert_eq!(
        texts(&all),
        ["result=ok", "old", "new", "no form", "one", "two"]
    );
    assert_eq!((&*all[1].tag, all[1].tag_pid), (&b"sshd"[..], Some(4)));
    let unknown = (
        all[0].number,
        all[0].pid,
        all[0].boot.clone(),
        all[0].service.clone(),
    );
    assert_eq!(unknown, (None, None, None, None));
    assert_eq!(read(&mut journal, Some("aa-1"), false, 99), ["one", "two"]);
}

#[test]
fn a_clock_that_is_set_changes_no_order() {
    let folder = Folder::new("clock");
    // The clock goes back by two hours in the second start, and the first one was in the future.
    let lines = [
        line(1, "aa-1", 5, 90_000, "one"),
        line(2, "bb-2", 1, 50_000, "two"),
        line(3, "bb-2", 9, 42_800, "four"),
        line(4, "bb-2", 20, 42_811, "six"),
    ];
    fs::create_dir(folder.store()).unwrap();
    let text = record::header(&[]) + &lines.concat();
    fs::write(record::path(&folder.store(), 1), text).unwrap();
    let web =
        "[time] 1970-01-01T13:53:23Z 4.000000\n[stdout] three\n[time] 1970-01-01T11:53:25Z 10.5\n";
    let web = format!("{B2}{web}[time] 1970-01-01T11:53:25Z 10.500000\n[stdout] five\n");
    folder.put("web.log", &web);
    let mut journal = folder.journal();
    let all = ["one", "two", "three", "four", "five", "six"];
    // The line with a time that has no such form is what the service wrote.
    let own = "[time] 1970-01-01T11:53:25Z 10.5";
    let kept = |mut found: Vec<String>| {
        found.retain(|text| text != own);
        found
    };
    assert_eq!(kept(read(&mut journal, None, false, 99)), all);
    assert_eq!(kept(read(&mut journal, Some("bb-2"), false, 99)), all[1..]);
    let mut back = kept(read(&mut journal, None, true, 99));
    back.reverse();
    assert_eq!(back, all);
    assert_eq!(read(&mut journal, None, true, 2), ["six", "five"]);
}

#[test]
fn the_last_messages_need_no_older_file() {
    let folder = Folder::new("tail");
    let mut writer = folder.writer("aa-1");
    writer.limits = (400, ALL);
    (0..40).for_each(|n| writer.put(said(&format!("n{n}"))).unwrap());
    let files = folder.files();
    pack(&files[files.len() - 2]);
    // An older one that nobody can read is not even looked at.
    fs::write(&files[0], [0xff; 9]).unwrap();
    fs::rename(&files[0], files[0].with_extension("gz")).unwrap();
    let mut journal = folder.journal();
    let last: Vec<_> = (30..40).rev().map(|n| format!("n{n}")).collect();
    assert_eq!(read(&mut journal, None, true, 10), last);
    assert_eq!(journal.wrong, Vec::<String>::new());
    let all = read(&mut journal, None, false, 99);
    assert!(all.len() > 20 && all.last().unwrap() == "n39");
    assert_eq!(journal.wrong.len(), 1);
}

#[test]
fn what_is_rotated_and_packed_is_followed_by_its_number() {
    let folder = Folder::new("follow");
    let mut writer = folder.writer("aa-1");
    writer.limits = (400, ALL);
    writer.put(said("n0")).unwrap();
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, None, true, 10), ["n0"]);
    let mut next = 1;
    for count in [1, 3, 25, 0, 40] {
        (next..next + count).for_each(|n| writer.put(said(&format!("n{n}"))).unwrap());
        // All but the one that is written to are packed, and it was packed after half was read too.
        for path in folder.files().iter().rev().skip(1) {
            if path.extension().is_none() {
                pack(path);
            }
        }
        let wanted: Vec<_> = (next..next + count).map(|n| format!("n{n}")).collect();
        assert_eq!(texts(&journal.more(&|_| true).unwrap()), wanted);
        next += count;
    }
}

#[test]
fn a_log_of_a_service_is_followed_over_rotations() {
    let folder = Folder::new("service");
    let time = "[time] 2026-12-28T23:20:03Z\n";
    folder.put("web.log", &format!("{B1}{time}[stdout] one\n"));
    folder.put("other.log", "not one of these\n");
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, None, false, 99), ["one"]);
    let mut more = || texts(&journal.more(&|_| true).unwrap());
    assert!(more().is_empty());
    folder.add("web.log", "[stdout] two\n");
    assert_eq!(more(), ["two"]);
    folder.add("web.log", "[stdout] three\n");
    let path = |name| folder.0.join(name);
    fs::rename(path("web.log"), path("web.log.2")).unwrap();
    folder.put("web.log.1", &format!("{B1}{time}[stdout] four\n"));
    folder.put("web.log", &format!("{B2}{time}[stdout] five\n"));
    assert_eq!(more(), ["three", "four", "five"]);
    assert!(more().is_empty());
}

#[test]
fn a_message_that_calls_itself_a_service_is_none_of_it() {
    let entry = |service: Option<&str>, transport, tag: &str, text: &str| Entry {
        service: service.map(Rc::from),
        transport,
        tag: tag.as_bytes().into(),
        text: text.into(),
        ..Entry::default()
    };
    let sshd = |entry: Entry| entry.concerns(&|name| name == b"sshd");
    assert!(sshd(entry(Some("sshd"), "syslog", "login", "x")));
    assert!(sshd(entry(None, OUTPUT, "init", "sshd started (PID 7)")));
    assert!(!sshd(entry(None, "syslog", "sshd", "Accepted publickey")));
    assert!(!sshd(entry(None, "syslog", "init", "sshd started (PID 7)")));
    assert!(!sshd(entry(Some("cron"), "syslog", "sshd", "x")));
}

#[test]
fn the_older_forms_of_the_system_log_are_taken_apart() {
    let changed = 1_798_600_000_000_000; // 2026-12-30
    let found = |line: &str| line::system(line.as_bytes(), &Zone::utc(), changed);
    let cron = found("Dec 29 19:21:53 breenix cron[28]: (CRON) INFO (x)");
    assert_eq!(
        (cron.at, cron.pid, cron.priority),
        (Some(1_798_572_113_000_000), Some(28), None)
    );
    assert_eq!(
        (&*cron.tag, &*cron.text),
        (&b"cron"[..], &b"(CRON) INFO (x)"[..])
    );
    // A day after the last change was in the year before.
    assert_eq!(
        found("Dec 31 23:59:59 h a: b").at,
        Some(1_767_225_599_000_000)
    );
    let plain = found("Dec  9 19:21:53 breenix syslogd (Wonderland 0.1.1): restart");
    assert_eq!(
        (&*plain.tag, &*plain.text),
        (&b""[..], &b"syslogd (Wonderland 0.1.1): restart"[..])
    );
    let audit = found("2026-12-30T00:21:54Z sshd[49] user=ann result=ok");
    assert_eq!(
        (audit.priority, audit.pid, &*audit.text),
        (Some(86), Some(49), &b"user=ann result=ok"[..])
    );
    for text in [
        "",
        "<",
        "Foo 29 19:21:53 h a: b",
        "2026-13-30T00:21:54Z a b",
    ] {
        assert_eq!(
            found(text),
            line::Found {
                text: text.into(),
                ..Default::default()
            }
        );
    }
}

#[test]
fn bytes_that_steer_a_terminal_are_shown() {
    // As journalctl 257 shows them.
    for (text, shown) in [
        (&b"\x1b[31;1mred\x1b[0m\ttab\r"[..], Some("red        tab")),
        (b"osc \x1b]0;title\x07 end", Some("osc  end")),
        (
            b"osc8 \x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\ end",
            Some("osc8 link end"),
        ),
        (
            "\u{202e} caf\u{e9} \u{fffd}".as_bytes(),
            Some("\u{202e} caf\u{e9} \u{fffd}"),
        ),
        (b"bell \x07 end", None),
        (b"csi \x1b[2J", None),
        (b"cr \r end", None),
        ("c1 \u{9b}31m".as_bytes(), None),
        ("\u{ffff}".as_bytes(), None),
        (b"bad \xff", None),
    ] {
        assert_eq!(plain(text).as_deref(), shown.map(str::as_bytes), "{text:?}");
    }
    let mut look = Look::new(Format::Cat, Zone::utc());
    look.terminal = true;
    let entry = Entry {
        text: b"\x1b[2J\x07".to_vec(),
        ..Entry::default()
    };
    for (format, all) in [
        (Format::Cat, false),
        (Format::Short, false),
        (Format::Short, true),
        (Format::Verbose, true),
    ] {
        (look.format, look.all) = (format, all);
        let mut out = Vec::new();
        look.show(&mut out, &entry).unwrap();
        assert!(
            !out.iter().any(|&b| b < 0x20 && b != b'\n'),
            "{format:?} {out:?}"
        );
    }
}

#[test]
fn the_last_words_of_a_service_come_before_its_end() {
    let folder = Folder::new("ends");
    let time = |at: &str, since: &str| format!("[time] 2026-12-30T00:20:{at}Z {since}\n");
    let init = "10 [init] web started (PID 7)\n12 [init] web exited (code 3)\n14 [init] web started (PID 8)\n";
    folder.put("init.log", &format!("{B2}{}{init}", time("01", "0.009000")));
    let web = format!("{B2}{}[stderr] no database\n", time("01", "0.011000"));
    folder.put(
        "web.log",
        &format!("{web}{}[stdout] up\n", time("01", "0.015000")),
    );
    assert_eq!(
        read(&mut folder.journal(), None, false, 99),
        [
            "web started (PID 7)",
            "no database",
            "web exited (code 3)",
            "web started (PID 8)",
            "up"
        ]
    );
}
