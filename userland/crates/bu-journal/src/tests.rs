use super::*;
use std::io::Write;

const B1: &str =
    "BREENIX-LOG 1 boot=aa-1 source=web limit=262144 archives=4\n[time] 2026-12-28T23:20:03Z\n";
const B2: &str =
    "BREENIX-LOG 1 boot=bb-2 source=web limit=262144 archives=4\n[time] 2026-12-30T00:20:01Z\n";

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
        Journal::open(&self.0, Zone::utc(), &[("httpd".into(), "web".into())]).unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn texts(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| String::from_utf8_lossy(&e.text).into_owned())
        .collect()
}

#[test]
fn rotated_and_packed_logs_are_read_in_order_and_by_boot() {
    let folder = Folder::new("order");
    folder.put(
        "web.log.1",
        &format!("{B1}[stdout] one\n[time] 2026-12-28T23:20:09Z\n[stderr] three\n"),
    );
    folder.put("web.log", &format!("{B2}[stdout] four\n"));
    folder.put("other.log", "not one of these\n");
    folder.put("messages", "<30>1 2026-12-28T23:20:05.5+00:00 here httpd 41 - - two\n<11>1 2026-12-30T01:20:02.000001+01:00 here - - - - five\n");
    let mut packed = Vec::new();
    let oldest = format!("{B1}[stdout] zero\n").replace("23:20:03", "23:20:01");
    let gzip = bu_flate::Format::Gzip;
    bu_flate::encode(&mut oldest.as_bytes(), &mut packed, gzip, 6, None, 0).unwrap();
    fs::write(folder.0.join("web.log.2.gz"), packed).unwrap();
    let mut journal = folder.journal();
    let entries = journal.read(&|_| true, None).unwrap();
    assert_eq!(
        texts(&entries),
        ["zero", "one", "two", "three", "four", "five"]
    );
    assert_eq!(
        entries.iter().map(|e| e.boot.unwrap()).collect::<Vec<_>>(),
        [0, 0, 0, 0, 1, 1]
    );
    let two = &entries[2];
    assert_eq!(
        (two.level, two.facility, two.pid),
        (Some(6), Some(3), Some(41))
    );
    assert_eq!(two.service.as_deref(), Some("web"));
    assert_eq!(
        (&*entries[0].host, entries[0].at),
        (&b"here"[..], Some(1_798_500_001_000_000))
    );
    // Only what can have messages of that time or later is read.
    let late = journal
        .read(&|name| name == "web", Some(1_798_590_002_000_000))
        .unwrap();
    assert!(!texts(&late).contains(&"one".into()) && texts(&late).contains(&"four".into()));
}

#[test]
fn a_log_is_followed_over_rotations() {
    let folder = Folder::new("follow");
    folder.put("web.log", &format!("{B1}[stdout] one\n"));
    let mut journal = folder.journal();
    assert_eq!(texts(&journal.read(&|_| true, None).unwrap()), ["one"]);
    let mut more = || texts(&journal.more(&|_| true).unwrap());
    assert!(more().is_empty());
    folder.add("web.log", "[stdout] two\n");
    assert_eq!(more(), ["two"]);
    folder.add("web.log", "[stdout] three\n");
    let path = |name| folder.0.join(name);
    fs::rename(path("web.log"), path("web.log.2")).unwrap();
    folder.put("web.log.1", &format!("{B1}[stdout] four\n"));
    folder.put("web.log", &format!("{B2}[stdout] five\n"));
    assert_eq!(more(), ["three", "four", "five"]);
    assert!(more().is_empty());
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
        "<13>1 x",
        "<999>1 2026-12-30T00:21:54Z h a - - - t",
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
fn messages_are_not_shown_twice() {
    let folder = Folder::new("twice");
    folder.put(
        "syslog",
        "Dec 28 10:00:00 h a: old\nDec 28 11:00:00 h a: new\n",
    );
    folder.put(
        "auth.log",
        "2026-12-28T11:30:00Z sshd[4] result=ok\nDec 28 11:00:01 h sudo: new too\n",
    );
    folder.put("messages", "<13>1 2026-12-28T11:00:00.2Z h a - - - new\n<85>1 2026-12-28T11:00:01.3Z h sudo - - - new too\n");
    let mut journal = folder.journal();
    let changed = File::open(folder.0.join("syslog")).unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_500_000);
    changed.set_modified(time).unwrap();
    let entries = journal.read(&|_| true, None).unwrap();
    assert_eq!(texts(&entries), ["old", "new", "new too", "result=ok"]);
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
    let folder = Folder::new("steer");
    folder.put("web.log", &format!("{B1}[stdout] \x1b[2J\x07\n"));
    let mut journal = folder.journal();
    let entries = journal.read(&|_| true, None).unwrap();
    for (format, all) in [
        (Format::Cat, false),
        (Format::Short, false),
        (Format::Short, true),
        (Format::Verbose, true),
    ] {
        (look.format, look.all) = (format, all);
        let mut out = Vec::new();
        look.show(&mut out, &entries[0], &journal.boots).unwrap();
        assert!(
            !out.iter().any(|&b| b < 0x20 && b != b'\n'),
            "{format:?} {out:?}"
        );
    }
}

#[test]
fn the_last_words_of_a_service_come_before_its_end() {
    let folder = Folder::new("ends");
    let time = "[time] 2026-12-30T00:20:01Z\n";
    let init = "10 [init] web started (PID 7)\n12 [init] web exited (code 3)\n14 [init] web started (PID 8)\n";
    folder.put("init.log", &format!("{B2}{init}"));
    folder.put("web.log", &format!("{B2}[stderr] no database\n{time}"));
    let entries = folder.journal().read(&|_| true, None).unwrap();
    assert_eq!(
        texts(&entries),
        [
            "web started (PID 7)",
            "no database",
            "web exited (code 3)",
            "web started (PID 8)"
        ]
    );
}
