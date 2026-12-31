use super::*;
use bu_time::Zone;
use std::{fs, io::Write};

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
        Writer::new(&self.store(), Some(boot.into()), false)
    }
    /// The files of the journal, by the first number in each.
    fn files(&self) -> Vec<PathBuf> {
        let files = record::files(&self.store()).unwrap().into_iter();
        files.map(|first| self.file(first)).collect()
    }
    fn file(&self, first: u64) -> PathBuf {
        record::path(&self.store(), first)
    }
    /// A file of the journal with these lines.
    fn stored(&self, first: u64, lines: &[String]) {
        fs::create_dir_all(self.store()).unwrap();
        fs::write(self.file(first), lines.concat()).unwrap();
    }
    fn wrong(&self, first: u64, what: &str) -> String {
        format!("{}: {what}", self.file(first).display())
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

fn ask(boot: Option<&str>, back: bool, most: usize) -> Ask<'static> {
    Ask {
        logs: &|_| true,
        takes: &|_| true,
        boot: boot.map(Rc::from),
        back,
        most,
        from: None,
    }
}

/// The texts that the journal has, forward or from the end.
fn read(journal: &mut Journal, boot: Option<&str>, back: bool, most: usize) -> Vec<String> {
    let entries: Vec<_> = journal.read(ask(boot, back, most)).unwrap().collect();
    texts(&entries)
}

/// What came to the logs since.
fn more(journal: &mut Journal) -> Vec<String> {
    texts(&journal.more(&ask(None, false, 0)).unwrap())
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
    drop(writer);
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
    let first = text.lines().next().unwrap().split(' ').next().unwrap();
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
fn a_start_begins_a_file_after_the_last_entry_that_is_known() {
    let folder = Folder::new("start");
    folder.stored(3, &[line(3, "aa-1", 1, 1, "old"), "4 aa-1 9 9 - -".into()]);
    let old = fs::read_to_string(folder.file(3)).unwrap();
    folder.writer("aa-1").put(said("new")).unwrap();
    // It was written to until its end was cut, and nobody writes to it again.
    assert_eq!(fs::read_to_string(folder.file(3)).unwrap(), old);
    // A file that was made, and has no entry yet.
    folder.stored(5, &[]);
    folder.writer("aa-1").put(said("newer")).unwrap();
    // One that cannot be read, which counts by its name.
    fs::create_dir(folder.file(9)).unwrap();
    folder.writer("aa-1").put(said("newest")).unwrap();
    assert_eq!(record::files(&folder.store()).unwrap(), [3, 4, 5, 6, 9, 10]);
    let mut journal = folder.journal();
    let all = read(&mut journal, None, false, usize::MAX);
    assert_eq!(all, ["old", "new", "newer", "newest"]);
    let wrong = [
        folder.wrong(3, "1 entry is missing or damaged"),
        folder.wrong(6, "2 entries are missing or damaged"),
        folder.wrong(9, "Is a directory"),
    ];
    assert_eq!(journal.wrong, wrong);
}

#[test]
fn a_second_writer_is_refused_for_as_long_as_the_first_one_lives() {
    let folder = Folder::new("two");
    let mut first = folder.writer("aa-1");
    first.put(said("one")).unwrap();
    let mut second = folder.writer("aa-1");
    let refused = second.put(said("no")).unwrap_err().to_string();
    assert_eq!(refused, "another syslogd writes this journal");
    first.put(said("two")).unwrap();
    assert_eq!(folder.files().len(), 1);
    drop(first);
    folder.writer("aa-1").put(said("three")).unwrap();
    let all = read(&mut folder.journal(), None, false, 99);
    assert_eq!(all, ["one", "two", "three"]);
}

#[test]
fn the_limits_hold_where_no_file_can_be_made() {
    let folder = Folder::new("limits");
    // The oldest one cannot be removed, so that there is never room for a third one.
    folder.stored(1, &[]);
    fs::remove_file(folder.file(1)).unwrap();
    fs::create_dir(folder.file(1)).unwrap();
    let mut writer = folder.writer("aa-1");
    writer.limits = (400, 800);
    let kept = (0..100).filter(|n| writer.put(said(&format!("n{n}"))).is_ok());
    let kept = kept.count();
    let size = |path: &Path| fs::metadata(path).unwrap().len();
    assert!((2..20).contains(&kept), "{kept}");
    assert!(folder.files().len() == 2 && size(&folder.files()[1]) <= 400);
    fs::remove_dir(folder.file(1)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    writer.put(said("last")).unwrap();
    let all = read(&mut folder.journal(), None, true, 2);
    let gap = format!("{} messages are missing here, ", 100 - kept);
    assert!(all[0] == "last" && all[1].starts_with(&gap), "{all:?}");
}

#[test]
fn what_is_damaged_or_missing_is_counted_and_the_rest_is_read() {
    let folder = Folder::new("damage");
    let good = |number, text| line(number, "aa-1", 1, 1, text);
    let bad = "broken\n".to_string();
    folder.stored(1, &[good(1, "one"), bad.clone(), good(3, "three"), bad]);
    folder.stored(9, &[good(9, "nine"), good(12, "twelve")]);
    folder.stored(13, &[good(13, "thirteen"), "14 aa-1".into()]);
    let wrong = [
        folder.wrong(1, "6 entries are missing or damaged"),
        folder.wrong(9, "2 entries are missing or damaged"),
    ];
    for back in [false, true] {
        let mut journal = folder.journal();
        let mut all = read(&mut journal, None, back, 99);
        journal.wrong.sort();
        if back {
            all.reverse();
        }
        assert_eq!(all, ["one", "three", "nine", "twelve", "thirteen"]);
        // The end of the last file is one that is still written.
        assert_eq!(journal.wrong, wrong);
    }
}

#[test]
fn a_start_of_the_system_is_found_in_any_file() {
    let folder = Folder::new("boots");
    for n in 1..=100 {
        folder.stored(n, &[line(n, &format!("aa-{n}"), 1, n as i64, "up")]);
    }
    let mut journal = folder.journal();
    assert_eq!(journal.boots.len(), 100);
    assert_eq!(read(&mut journal, Some("aa-1"), false, 99), ["up"]);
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
    folder.stored(1, &lines[..1]);
    folder.stored(2, &lines[1..]);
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
    // An older one that nobody can read is not even looked at.
    let files = folder.files();
    fs::remove_file(&files[0]).unwrap();
    fs::create_dir(&files[0]).unwrap();
    let mut journal = folder.journal();
    let last: Vec<_> = (30..40).rev().map(|n| format!("n{n}")).collect();
    assert_eq!(read(&mut journal, None, true, 10), last);
    assert_eq!(journal.wrong, Vec::<String>::new());
    let all = read(&mut journal, None, false, 99);
    assert!(all.len() > 20 && all.last().unwrap() == "n39");
    assert_eq!(journal.wrong.len(), 1);
}

#[test]
fn a_journal_is_followed_from_file_to_file() {
    let folder = Folder::new("follow");
    let mut writer = folder.writer("aa-1");
    writer.limits = (400, ALL);
    writer.put(said("n0")).unwrap();
    let mut journal = folder.journal();
    // Also one of which nothing is asked for yet.
    assert!(read(&mut journal, None, true, 0).is_empty());
    let mut next = 1;
    for count in [1, 3, 25, 0, 40] {
        (next..next + count).for_each(|n| writer.put(said(&format!("n{n}"))).unwrap());
        let wanted: Vec<_> = (next..next + count).map(|n| format!("n{n}")).collect();
        assert_eq!(more(&mut journal), wanted);
        next += count;
    }
    assert_eq!(journal.wrong, Vec::<String>::new());
}

#[test]
fn a_follower_that_stood_still_says_how_many_it_missed() {
    let folder = Folder::new("still");
    let mut writer = folder.writer("aa-1");
    writer.limits = (400, 1200);
    writer.put(said("n0")).unwrap();
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, None, false, 99), ["n0"]);
    (1..100).for_each(|n| writer.put(said(&format!("n{n}"))).unwrap());
    let found = more(&mut journal);
    assert_eq!(found.last().unwrap(), "n99");
    // The file that it had open is read to its end, and all numbers up to the oldest one that is left are missing.
    let numbers: Vec<u64> = found
        .iter()
        .map(|text| text[1..].parse().unwrap())
        .collect();
    let gap = numbers.windows(2).map(|two| two[1] - two[0] - 1).max();
    let wrong = format!("{} entries are missing or damaged", gap.unwrap());
    assert_eq!(journal.wrong, [folder.wrong(1, &wrong)]);
    // Somebody removed the journal, and it begins anew.
    drop(writer);
    fs::remove_dir_all(folder.store()).unwrap();
    folder.writer("aa-1").put(said("anew")).unwrap();
    assert_eq!(more(&mut journal), ["anew"]);
}

#[test]
fn a_cut_entry_comes_when_it_is_whole_and_once() {
    let folder = Folder::new("cut");
    let whole = line(2, "aa-1", 2, 2, "hello world");
    let (start, end) = whole.split_at(whole.len() - 7);
    folder.stored(1, &[line(1, "aa-1", 1, 1, "one"), start.into()]);
    // The folder of the journal itself is asked for, too.
    for path in [&folder.0, &folder.store()] {
        folder.stored(1, &[line(1, "aa-1", 1, 1, "one"), start.into()]);
        let mut journal = Journal::open(path).unwrap();
        assert_eq!(read(&mut journal, None, false, 99), ["one"]);
        assert!(more(&mut journal).is_empty());
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(folder.file(1))
            .unwrap();
        file.write_all(end.as_bytes()).unwrap();
        assert_eq!(more(&mut journal), ["hello world"]);
        assert!(more(&mut journal).is_empty() && journal.wrong.is_empty());
    }
}

#[test]
fn a_filter_holds_for_what_comes_later_too() {
    let folder = Folder::new("filter");
    folder.stored(1, &[line(1, "aa-1", 1, 1, "one")]);
    folder.stored(2, &[line(2, "bb-2", 1, 2, "two")]);
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, Some("aa-1"), false, 99), ["one"]);
    folder.stored(3, &[line(3, "bb-2", 2, 3, "three")]);
    let later = journal.more(&ask(Some("aa-1"), false, 0)).unwrap();
    assert!(later.is_empty(), "{later:?}");
    folder.stored(
        4,
        &[line(4, "bb-2", 3, 4, "no"), line(5, "bb-2", 3, 4, "yes")],
    );
    let yes = Ask {
        takes: &|entry| entry.text == b"yes",
        ..ask(None, false, 0)
    };
    assert_eq!(texts(&journal.more(&yes).unwrap()), ["yes"]);
}

#[test]
fn a_log_of_a_service_is_followed_over_rotations() {
    let folder = Folder::new("service");
    let time = "[time] 2026-12-28T23:20:03Z\n";
    folder.put("web.log", &format!("{B1}{time}[stdout] one\n"));
    folder.put("other.log", "not one of these\n");
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, None, false, 99), ["one"]);
    let mut more = || more(&mut journal);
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
fn a_log_that_is_packed_when_it_is_rotated_is_read_to_its_end_first() {
    let folder = Folder::new("packed");
    let time = "[time] 2026-12-28T23:20:03Z\n";
    folder.put("web.log", &format!("{B1}{time}[stdout] one\n"));
    let mut journal = folder.journal();
    assert_eq!(read(&mut journal, None, false, 99), ["one"]);
    folder.add("web.log", "[stdout] two\n");
    let path = |name| folder.0.join(name);
    fs::rename(path("web.log"), path("web.log.1")).unwrap();
    pack(&path("web.log.1"));
    // The new one is not there yet.
    let later = more(&mut journal);
    folder.put("web.log", &format!("{B2}{time}[stdout] three\n"));
    assert_eq!([later, more(&mut journal)].concat(), ["two", "three"]);
    assert!(more(&mut journal).is_empty() && journal.wrong.is_empty());
    let all = read(&mut folder.journal(), None, false, 99);
    assert_eq!(all, ["one", "two", "three"]);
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

/// A later call begins where an earlier one ended, also after a rotation, and finds the time of what is gone.
#[test]
fn a_cursor_finds_its_message_again() {
    let folder = Folder::new("cursor");
    let two = |name: &str, end: &str| {
        let head = format!("BREENIX-LOG 1 boot=aa-1 source={name} limit=1 archives=4\n");
        format!("{head}[time] 2026-12-30T10:00:05Z 5.000000\n[stdout] {name}1\n[stdout] {name}1\n[stdout] {name}2{end}\n")
    };
    folder.put(
        "web.log",
        &two(
            "web",
            "\n[time] 2026-12-30T10:00:09Z 9.000000\n[stdout] late",
        ),
    );
    folder.put("a b.log", &two("a b", ""));
    let at = 1_798_624_800;
    let lines = [
        line(1, "aa-1", 4, at + 4, "one"),
        line(2, "aa-1", 5, at + 5, "two"),
        line(3, "aa-1", 7, at + 7, "three"),
    ];
    folder.stored(1, &lines);
    let all: Vec<_> = folder
        .journal()
        .read(ask(None, false, usize::MAX))
        .unwrap()
        .collect();
    let texts_from = |cursor: &str, inclusive, back| {
        let cursor = Cursor::read(cursor).unwrap();
        let mut journal = folder.journal();
        let ask = Ask {
            from: Some((&cursor, inclusive)),
            ..ask(None, back, usize::MAX)
        };
        let mut found = texts(&journal.read(ask).unwrap().collect::<Vec<_>>());
        if back {
            found.reverse();
        }
        found
    };
    let want = texts(&all);
    assert_eq!(want.len(), 10);
    let cursors: Vec<_> = all.iter().map(Entry::cursor).collect();
    let check = || {
        for (index, cursor) in cursors.iter().enumerate() {
            for back in [false, true] {
                assert_eq!(texts_from(cursor, true, back), want[index..], "{cursor}");
                assert_eq!(
                    texts_from(cursor, false, back),
                    want[index + 1..],
                    "{cursor}"
                );
            }
        }
    };
    check();
    assert_eq!(folder.journal().rotate().unwrap().0, 2);
    assert!(folder.0.join("web.log.1").exists() && !folder.0.join("web.log").exists());
    check();
    // The message is gone, and its time is still there.
    fs::remove_file(folder.0.join("web.log.1")).unwrap();
    let last = cursors
        .iter()
        .zip(&want)
        .find(|(_, text)| *text == "late")
        .unwrap()
        .0;
    assert_eq!(texts_from(last, true, false), [""; 0]);
    let first = cursors
        .iter()
        .find(|cursor| cursor.starts_with("l=web"))
        .unwrap();
    assert!(texts_from(first, false, false).contains(&"three".into()));
    assert_eq!(texts_from("i=1;b=zz-9", true, false).len(), 6);
    for wrong in [
        "",
        "x",
        "i=",
        "i=+1",
        "l=;n=1",
        "l=%4;b=aa-1",
        "q=1",
        "b=aa-1",
        "i=11111111111111111",
    ] {
        assert_eq!(Cursor::read(wrong), None, "{wrong}");
    }
}

#[test]
fn old_files_are_known_and_the_oldest_is_first() {
    let folder = Folder::new("old");
    let head = "BREENIX-LOG 1 boot=aa-1 source=web limit=1 archives=4\n";
    let log = |hour: u32| format!("{head}[time] 2026-12-30T{hour}:00:00Z 5.000000\n[stdout] x\n");
    // Somebody set the clock back after web.log.3.
    for (name, hour) in [
        ("web.log.3", 14),
        ("web.log.2", 12),
        ("web.log.1", 13),
        ("web.log", 15),
    ] {
        folder.put(name, &log(hour));
    }
    folder.put("new.log", head);
    let at = 1_798_624_800;
    folder.stored(1, &[line(1, "aa-1", 4, at + 9000, "one")]);
    folder.stored(2, &[line(2, "aa-1", 5, at + 9001, "two")]);
    let mut journal = folder.journal();
    let names = |journal: &mut Journal| {
        let (old, others) = journal.archived().unwrap();
        let name = |old: &Old| old.path.file_name().unwrap().to_string_lossy().into_owned();
        (old.iter().map(name).collect::<Vec<_>>(), others)
    };
    assert_eq!(
        names(&mut journal),
        (
            vec![
                "web.log.3".into(),
                "web.log.2".into(),
                "messages-00000000000000000001".into(),
                "web.log.1".into()
            ],
            3
        )
    );
    assert_eq!(journal.newest(), Some(2));
    assert_eq!(journal.rotate().unwrap().0, 1);
    assert_eq!(names(&mut journal).0.len(), 5);
    folder.put("web.log", &log(16));
    assert_eq!(journal.rotate().unwrap().0, 1);
    assert_eq!(names(&mut journal).0.len(), 5, "the fifth one goes");
}

/// What has the name of an old file and is none stops the rotation of its log before anything has changed.
#[test]
fn a_rotation_touches_only_logs() {
    let folder = Folder::new("foreign");
    let log = format!("{B1}[time] 2026-12-30T10:00:00Z 5.000000\n[stdout] x\n");
    for name in ["a.log", "a.log.1", "web.log", "web.log.1", "web.log.2"] {
        folder.put(name, &log);
    }
    let web = || {
        let all = fs::read_dir(&folder.0).unwrap().map(|entry| entry.unwrap());
        let names = all.map(|entry| entry.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|name| name.starts_with("web")).collect();
        names.sort();
        names
    };
    let before = web();
    let third = folder.0.join("web.log.3");
    // The other log is turned over all the same.
    let refused = || {
        folder.put("a.log", &log);
        let (done, wrong) = folder.journal().rotate().unwrap();
        assert_eq!((done, wrong.len()), (1, 1));
        let wrong = wrong[0].to_string();
        assert!(
            wrong.ends_with("web.log.3 is not a log of this system"),
            "{wrong}"
        );
        assert!(!folder.0.join("a.log").exists());
        fs::remove_file(&third).unwrap();
        assert_eq!(web(), before);
    };
    fs::write(&third, "a report of mine\n").unwrap();
    refused();
    std::os::unix::fs::symlink(folder.0.join("web.log.1"), &third).unwrap();
    refused();
    // Behind a gap nothing is in the way, and neither is a file with nothing in it.
    folder.put("web.log.4", "a report of mine\n");
    folder.put("web.log.1", "");
    assert_eq!(folder.journal().rotate().unwrap().0, 1);
    assert_eq!(fs::read(folder.0.join("web.log.2")).unwrap(), b"");
    assert_eq!(
        fs::read(folder.0.join("web.log.4")).unwrap(),
        b"a report of mine\n"
    );
    // The oldest one goes only if it is a log.
    folder.put("web.log", &log);
    assert_eq!(folder.journal().rotate().unwrap().1.len(), 1);
    // And no file goes as one of the journal that is none.
    folder.stored(1, &["mine\n".into()]);
    folder.stored(2, &[line(2, "aa-1", 5, 1_798_624_800, "two")]);
    let (old, _) = folder.journal().archived().unwrap();
    let store = folder.store();
    assert!(old.iter().all(|old| !old.path.starts_with(&store)));
}

/// Two messages of init can come in one millisecond, one before a rotation and one after it.
#[test]
fn a_message_after_a_rotation_has_a_cursor_of_its_own() {
    let folder = Folder::new("twice");
    let log = |mark: &str, text: &str| {
        format!("{B1}[time] 2026-12-30T10:00:00Z {mark}\n10 [init] {text}\n")
    };
    folder.put("init.log.1", &log("0.010100", "one"));
    folder.put("init.log", &log("0.010700", "two"));
    let mut journal = folder.journal();
    let all = journal.read(ask(None, false, 9)).unwrap();
    let all: Vec<_> = all.map(|entry| entry.cursor()).collect();
    assert_eq!(all.len(), 2);
    for (cursor, text) in all.iter().zip(["one", "two"]) {
        let cursor = Cursor::read(cursor).unwrap();
        let mut journal = folder.journal();
        let ask = Ask {
            from: Some((&cursor, true)),
            ..ask(None, false, 1)
        };
        let found: Vec<_> = journal.read(ask).unwrap().collect();
        assert_eq!(texts(&found), [text]);
    }
}

/// No cursor makes a program crash.
#[test]
fn damaged_cursors_do_no_harm() {
    let good = [
        b"i=2f;b=aa-1;m=4c4b40;t=6639dc".to_vec(),
        b"l=a%20b;n=3;b=aa-1;m=0;t=1".to_vec(),
    ];
    bu_damage::run("cursors", 100_000, 1 << 20, &good, |text| {
        let _ = Cursor::read(&String::from_utf8_lossy(text));
    });
}
