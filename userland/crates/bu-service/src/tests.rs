use super::*;

const SERVICES: &str = "# all\n[sshd]\ncommand = /usr/sbin/sshd -D\n\n# keep\nneeds = entropy, web\n
# the next one\n[web]\ncommand = /bin/sh -c 'exec x'\nuser = nobody\nrestart = never\n[../x]\ncommand = /x\n
[getty-tty2]\ncommand = /usr/sbin/getty tty2\n[cron]\ncommand = /usr/sbin/cron -f\n";
const PUBLISHED: &str = "supervisor pid=1 began=10 entropy=11 network-up=0
service sshd state=running user=root restart=always needs=entropy,web pid=26 starts=2 first=9 since=1147 next=0 \
quick-failures=0 exit=signal:9 output=open enabled=yes reload=yes main=26 started=1147 ended=900
service web state=failed user=nobody restart=never needs=- pid=0 starts=1 first=9 since=1479 next=0 \
quick-failures=0 exit=code:3 output=drained
service gone state=stopped user=root restart=always needs=- pid=0 starts=0 first=0 since=0 next=0 \
quick-failures=0 exit=- output=drained
";

fn system(name: &str) -> (PathBuf, System) {
    let root = std::env::temp_dir().join(format!("bu-service-{name}-{}", std::process::id()));
    fs::create_dir_all(root.join("etc/breenix")).unwrap();
    fs::create_dir_all(root.join("run/breenix")).unwrap();
    fs::write(below(&root, TABLE), SERVICES).unwrap();
    fs::write(below(&root, STATE), PUBLISHED).unwrap();
    fs::write(below(&root, DISABLED), "cron\n").unwrap();
    let system = System::read(&root).unwrap();
    (root, system)
}

#[test]
fn the_table_and_the_state_make_the_services() {
    let (root, system) = system("read");
    let names: Vec<_> = system.services.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["sshd", "web", "getty-tty2", "cron", "gone"]);
    let sshd = system.exact("sshd").unwrap();
    let text = "[sshd]\ncommand = /usr/sbin/sshd -D\n\n# keep\nneeds = entropy, web\n";
    assert_eq!(sshd.definition.as_ref().unwrap().text, text);
    assert_eq!((sshd.active().sub, sshd.result()), ("running", "success"));
    let run = sshd.run.as_ref().unwrap();
    assert_eq!(
        (run.main, run.ended, run.reload),
        (Some(26), Some(900), Some(true))
    );
    let web = system.exact("web").unwrap();
    assert_eq!((web.active().active, web.result()), ("failed", "exit-code"));
    // An older init says nothing of these.
    let run = web.run.as_ref().unwrap();
    assert_eq!((run.main, run.ended, run.reload), (None, None, None));
    assert_eq!(
        ["entropy", "network-up", "sshd", "web"].map(|n| system.holds(n)),
        [true, false, true, false]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn other_names_lead_to_the_same_service() {
    let (root, system) = system("names");
    let found = |word| system.find(word).map(|s| s.name.as_str());
    for (word, name) in [
        ("sshd", Some("sshd")),
        ("ssh.service", Some("sshd")),
        ("crond", Some("cron")),
        ("getty@tty2", Some("getty-tty2")),
        ("nginx", None),
        ("../sshd", None),
        ("/etc/breenix/services", None),
        ("sshd.timer", None),
        ("", None),
    ] {
        assert_eq!(found(word), name, "{word}");
    }
    assert_eq!(system.exact("sshd").unwrap().aliases(&system), ["ssh"]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn enabling_keeps_the_other_names() {
    let (root, system) = system("enable");
    let enabled = || -> Vec<_> {
        let system = System::read(&root).unwrap();
        let names = system.services.iter().filter(|s| s.enabled);
        names.map(|s| s.name.clone()).collect()
    };
    system.enable("web", false).unwrap();
    assert_eq!(enabled(), ["sshd", "getty-tty2", "gone"]);
    for _ in 0..2 {
        system.enable("cron", true).unwrap();
        assert_eq!(enabled(), ["sshd", "getty-tty2", "cron", "gone"]);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_answer_has_its_notes_after_the_first_line() {
    let answered = |reply: &'static str| {
        let (ours, mut init) = UnixStream::pair().unwrap();
        init.write_all(reply.as_bytes()).unwrap();
        init.shutdown(std::net::Shutdown::Write).unwrap();
        exchange(ours, "disable web", None).map_err(|e| e.to_string())
    };
    let done = "disabled web\ndone, but not recorded: No space left on device";
    let reply = "ok disabled web\ndone, but not recorded: No space left on device\n";
    assert_eq!(answered(reply), Ok(Some(done.into())));
    assert_eq!(
        answered("error no service web\n"),
        Err("no service web".into())
    );
    assert!(answered("").is_err());
    let (ours, _init) = UnixStream::pair().unwrap();
    let soon = Some(Duration::from_millis(10));
    assert_eq!(exchange(ours, "start web", soon).unwrap(), None);
}
