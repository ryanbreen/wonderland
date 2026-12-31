//! gpg and gpg-agent together: who is asked for a passphrase and how often, and where it never is.
//! This program is the agent and pinentry as well, when it is started by one of these names.
mod home;
use bu_testcard::{Card, Level, Reader};
use home::Home;
use std::{
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::symlink,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    process::ExitCode,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const TEXT: &[u8] = b"The cat sat on the mat.\n";
/// Asks nobody, says what is in a file beside it, and counts how often. Without the file, it waits
/// for an answer that never comes, and has something to do when its input ends. With a file that
/// holds it, the answer comes when that is gone. The Admin PIN of a card has a file of its own.
const PINENTRY: &str = r#"#!/bin/sh
echo OK; who=word
while read -r word rest; do case $word in
    SETDESC) case $rest in *Admin*) who=admin;; *) who=word;; esac; echo OK;;
    GETPIN) echo x >> "$0.count"
        while [ -e "$0.hold" ]; do sleep 0.1; done
        [ -e "$0.word" ] || { read -r rest; echo x > "$0.end"; exit; }
        printf 'S PIN_REPEATED\nD %s\nOK\n' "$(cat "$0.$who")";;
    CONFIRM) echo x >> "$0.count"; cat "$0.yes" || echo 'ERR 83886194 Not confirmed';;
    GETINFO) printf 'D 1\nOK\n';;
    *) echo OK;;
esac; done
"#;

struct Lab(Home);
impl Lab {
    fn new(name: &str) -> Self {
        let own = Self(Home::new(name));
        let exe = std::env::current_exe().unwrap();
        symlink(exe, own.0 .0.join("gpg-agent")).unwrap();
        fs::write(own.0 .0.join("ask"), PINENTRY).unwrap();
        let mode = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700);
        fs::set_permissions(own.0 .0.join("ask"), mode).unwrap();
        // The first run makes the folder.
        own.0.good("--batch -k", b"");
        let ask = own.0 .0.join("ask");
        let log = own.0 .0.join("log");
        let set = format!(
            "pinentry-program {}\nlog-file {}\nverbose\nverbose\n",
            ask.display(),
            log.display()
        );
        fs::write(own.0.path("gpg-agent.conf"), set).unwrap();
        own
    }
    fn run(&self, args: &str, input: &[u8]) -> (i32, Vec<u8>, String) {
        let agent = self.0 .0.join("gpg-agent");
        let front = format!("--agent-program {} --status-fd 2", agent.display());
        self.0.raw(&format!("{front} {args}"), input)
    }
    fn good(&self, args: &str, input: &[u8]) -> Vec<u8> {
        let (code, out, err) = self.run(args, input);
        assert_eq!(code, 0, "{args}: {err}");
        out
    }
    /// Ask for a passphrase with these options, and tell which process asks the user for it.
    fn asked(&self, options: &str) -> (UnixStream, i32) {
        let socket = UnixStream::connect(self.0.path("S.gpg-agent")).unwrap();
        // Without this, a fault would have no end.
        let time = Some(Duration::from_secs(60));
        socket.set_read_timeout(time).unwrap();
        let line = format!("{options}OPTION allow-pinentry-notify\nGET_PASSPHRASE X X Word X\n");
        (&socket).write_all(line.as_bytes()).unwrap();
        let line = heard(&socket, "INQUIRE PINENTRY_LAUNCHED ");
        let number = line.split(' ').nth(2).unwrap().parse().unwrap();
        (&socket).write_all(b"END\n").unwrap();
        (socket, number)
    }
    fn answers(&self, word: &str) {
        fs::write(self.0 .0.join("ask.word"), word).unwrap();
    }
    /// How often somebody was asked since the last time.
    fn count(&self) -> usize {
        let path = self.0 .0.join("ask.count");
        let own = fs::read(&path).unwrap_or_default().len() / 2;
        let _ = fs::remove_file(path);
        own
    }
    /// What the agent says to a command.
    fn ask(&self, line: &str) -> Vec<String> {
        let socket = UnixStream::connect(self.0.path("S.gpg-agent")).unwrap();
        (&socket).write_all(line.as_bytes()).unwrap();
        (&socket).write_all(b"\nBYE\n").unwrap();
        let all = BufReader::new(socket).lines().map(Result::unwrap);
        all.skip(1).collect()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        if let Ok(mut socket) = UnixStream::connect(self.0.path("S.gpg-agent")) {
            let _ = socket.write_all(b"KILLAGENT\n");
            // It ends when it is done with this.
            let _ = socket.read_to_end(&mut Vec::new());
        }
    }
}
/// Read until these bytes come, and tell all of it.
fn until(mut from: impl Read, want: &str) -> String {
    let (mut all, mut byte) = (Vec::new(), [0]);
    while !all.ends_with(want.as_bytes()) {
        let count = from.read(&mut byte).unwrap();
        let text = String::from_utf8_lossy(&all);
        assert_eq!(count, 1, "no {want:?} in {text}");
        all.push(byte[0]);
    }
    String::from_utf8_lossy(&all).into_owned()
}
/// The next line with these words in front.
fn heard(socket: &UnixStream, front: &str) -> String {
    loop {
        let line = until(socket, "\n");
        if line.starts_with(front) {
            return line;
        }
    }
}
/// Whether some bytes are in a file of a folder, but for those that the test wrote there itself.
fn has(folder: &Path, word: &[u8]) -> bool {
    fs::read_dir(folder).unwrap().any(|own| {
        let own = own.unwrap();
        let kind = own.file_type().unwrap();
        let is_ours = own.file_name() == "ask.word" || own.file_name() == "ask.admin";
        if kind.is_dir() {
            return has(&own.path(), word);
        }
        let raw = match kind.is_file() && !is_ours {
            true => fs::read(own.path()).unwrap(),
            false => Vec::new(),
        };
        raw.windows(word.len()).any(|own| own == word)
    })
}

fn a_passphrase_is_typed_once() {
    let lab = Lab::new("once");
    let word = "correct horse 1";
    lab.answers(word);
    lab.good("--quick-gen-key una@example.org", b"");
    // It was typed for the key a moment ago.
    assert_eq!(lab.count(), 1);
    lab.ask("RELOADAGENT");
    let signed = lab.good("-s", TEXT);
    assert_eq!(lab.count(), 1);
    lab.good("-s", TEXT);
    let sealed = lab.good("-e -r una@example.org", TEXT);
    // The subkey has the same one.
    assert_eq!(lab.good("-d", &sealed), TEXT);
    assert_eq!(lab.good("-d", &signed), TEXT);
    assert_eq!(lab.count(), 0);

    lab.answers("a wrong word 1");
    assert_eq!(lab.good("-d", &sealed), TEXT);
    lab.ask("RELOADAGENT");
    let (code, out, err) = lab.run("-d", &sealed);
    assert_eq!((code, out.len()), (2, 0), "{err}");
    assert_eq!(lab.count(), 3, "{err}");
    let (code, _, err) = lab.run("--pinentry-mode error -s", TEXT);
    assert_eq!(code, 2, "{err}");
    // A word that is given with the command goes to nobody else.
    let given = format!(
        "--batch --passphrase-file {}/ask.word -d",
        lab.0 .0.display()
    );
    lab.answers(word);
    assert_eq!(lab.good(&given, &sealed), TEXT);
    assert_eq!(lab.count(), 0);

    let log = fs::read_to_string(lab.0 .0.join("log")).unwrap();
    assert!(log.contains("started"), "{log}");
    for own in [word, "a wrong word 1", "636F727265637420"] {
        assert!(!has(&lab.0 .0, own.as_bytes()), "{own} is in a file");
    }
}
fn a_key_goes_from_home_to_home() {
    let [from, to] = ["from", "to"].map(Lab::new);
    from.answers("correct horse 1");
    from.good("--quick-gen-key una@example.org", b"");
    from.ask("RELOADAGENT");
    let raw = from.good("--export-secret-keys", b"");
    // The user has to agree, once for the key with its subkey.
    assert_eq!(from.count(), 2);
    to.answers("correct horse 1");
    to.good("--import", &raw);
    let sealed = from.good("--trust-model always -e -r una@example.org", TEXT);
    assert_eq!(to.good("-d", &sealed), TEXT);

    to.answers("another horse 2");
    to.good("--batch --pinentry-mode loopback --passphrase x -k", b"");
    let names = to.ask("KEYINFO --list");
    assert_eq!(
        names.iter().filter(|own| own.contains("KEYINFO")).count(),
        2
    );
    assert!(!has(&to.0 .0, b"correct horse"));
}
/// A key that wants its user to agree is used by nobody without that, whether there is an agent or
/// not.
fn a_key_asks_at_each_use() {
    let lab = Lab::new("each");
    lab.answers("correct horse 1");
    lab.good("--quick-gen-key una@example.org", b"");
    let folder = lab.0.path("private-keys-v1.d");
    for own in fs::read_dir(folder).unwrap() {
        let mut own = fs::File::options()
            .append(true)
            .open(own.unwrap().path())
            .unwrap();
        own.write_all(b"Confirm: yes\n").unwrap();
    }
    lab.count();
    let (code, _, err) = lab.run("-s", TEXT);
    assert_eq!((code, lab.count()), (2, 1), "{err}");
    fs::write(lab.0 .0.join("ask.yes"), "OK\n").unwrap();
    lab.good("-s", TEXT);
    lab.good("-s", TEXT);
    // The passphrase is typed for the first one alone.
    assert_eq!(lab.count(), 3);

    // With its passphrase, gpg opens the file itself.
    let word = lab.0 .0.join("ask.word");
    let given = format!(
        "--pinentry-mode loopback --passphrase-file {} --command-fd 0 -s",
        word.display()
    );
    let file = lab.0 .0.join("text");
    fs::write(&file, TEXT).unwrap();
    let args = format!("{given} -o - {}", file.display());
    assert_eq!(lab.run(&args, b"n\n").0, 2);
    assert_eq!(lab.run(&args, b"").0, 2);
    let (code, _, err) = lab.run(&args, b"y\n");
    assert_eq!(code, 0, "{err}");
    let batch = args.replace("--command-fd 0", "--batch");
    assert_eq!(lab.run(&batch, b"").0, 2);
    assert_eq!(lab.count(), 0);
}
/// Whoever asks can go away with the question on the screen, which has to be put back.
fn a_question_ends_by_itself() {
    let lab = Lab::new("leaves");
    lab.answers("correct horse 1");
    lab.good("--quick-gen-key una@example.org", b"");
    fs::remove_file(lab.0 .0.join("ask.word")).unwrap();
    let mut socket = UnixStream::connect(lab.0.path("S.gpg-agent")).unwrap();
    lab.count();
    socket.write_all(b"GET_PASSPHRASE X X X X\n").unwrap();
    let start = Instant::now();
    let wait = |name: &str| {
        while !lab.0 .0.join(name).exists() {
            assert!(start.elapsed() < Duration::from_secs(60), "no {name}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait("ask.count");
    drop(socket);
    wait("ask.end");
}
/// Whoever waits for the screen is told so, and can go away.
fn a_question_waits_for_another() {
    let lab = Lab::new("waits");
    lab.answers("correct horse 1");
    lab.good("--quick-gen-key una@example.org", b"");
    fs::remove_file(lab.0 .0.join("ask.word")).unwrap();
    lab.count();
    let (first, _) = lab.asked("OPTION ttyname=/dev/one\n");
    let start = Instant::now();
    let waits = |what: &str| {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    };
    while !lab.0 .0.join("ask.count").exists() {
        waits("no question");
    }
    let (second, number) = lab.asked("OPTION ttyname=/dev/two\n");
    let line = heard(&second, "S PINENTRY_WAITS ");
    assert!(line.contains(" on /dev/one, "), "{line}");
    drop(second);
    while bu_sys::signal::kill(number, 0).is_ok() {
        waits("its program is still there");
    }
    assert!(lab.count() == 1 && !lab.0 .0.join("ask.end").exists());
    drop(first);
}
/// A terminal shows again what is typed, also when nobody can put that back but the agent, which is
/// a daemon with signals of its own.
#[cfg(not(target_os = "breenix"))]
fn a_terminal_is_as_it_was() {
    use bu_sys::{signal, terminal::lflag};
    use std::os::fd::{AsFd, AsRawFd};
    let lab = Lab::new("echo");
    lab.answers("correct horse 1");
    lab.good("--quick-gen-key una@example.org", b"");
    let program = lab.0 .0.join("pinentry");
    symlink(std::env::current_exe().unwrap(), &program).unwrap();
    let set = format!("pinentry-program {}\n", program.display());
    fs::write(lab.0.path("gpg-agent.conf"), set).unwrap();
    lab.ask("RELOADAGENT");
    let (master, slave) = bu_sys::process::terminal_pair().unwrap();
    let modes = || bu_sys::terminal_attributes(slave.as_fd()).unwrap();
    let echoes = || modes().c_lflag & lflag::ECHO != 0;
    let name = bu_sys::identity::session::terminal_name(slave.as_raw_fd()).unwrap();
    let name = Path::new("/dev").join(name);
    for signal in [signal::SIGTERM, signal::SIGKILL] {
        let (socket, number) = lab.asked(&format!("OPTION ttyname={}\n", name.display()));
        until(&master, "Word: ");
        assert!(!echoes());
        signal::kill(number, signal).unwrap();
        heard(&socket, "ERR ");
        assert!(echoes(), "{signal}");
    }
}
#[cfg(target_os = "breenix")]
fn a_terminal_is_as_it_was() {}
/// It goes when its folder does, and nothing else has to end it.
fn it_ends_with_its_home() {
    let lab = Lab::new("ends");
    lab.answers("correct horse 1");
    lab.good("--quick-gen-key una@example.org", b"");
    let answer = lab.ask("GETINFO pid");
    let own: i32 = answer[0].strip_prefix("D ").unwrap().parse().unwrap();
    let is_there = || bu_sys::signal::kill(own, 0).is_ok();
    assert!(is_there());
    fs::remove_dir_all(lab.0.path("")).unwrap();
    let start = Instant::now();
    while is_there() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "it is still there"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// An agent with a new card.
fn with_card(name: &str) -> (Lab, Arc<Mutex<Card>>) {
    let lab = Lab::new(name);
    // A socket has a short name.
    let place = lab.0 .0.join("card");
    let door = UnixListener::bind(&place).unwrap();
    let card = Arc::new(Mutex::new(Card::new()));
    let own = card.clone();
    thread::spawn(move || loop {
        let host = door.accept().unwrap().0;
        let _ = Reader::new(Level::Long, 3072).serve(host, &own);
    });
    let set = format!("reader-port {}\n", place.display());
    fs::write(lab.0.path("scdaemon.conf"), set).unwrap();
    lab.answers("123456");
    fs::write(lab.0 .0.join("ask.admin"), "12345678").unwrap();
    (lab, card)
}
/// A key for logins in the card. The first command starts the agent.
fn makes_login(lab: &Lab) {
    lab.good("--card-status", b"");
    for line in [
        "SCD SETATTR KEY-ATTR 3 22 ed25519",
        "SCD GENKEY --timestamp=20260105T000000 OPENPGP.3",
    ] {
        let own = lab.ask(line);
        assert!(own.iter().any(|own| own == "OK"), "{own:?}");
    }
}
/// What ssh asks the agent, and what that answers.
fn ssh(lab: &Lab) -> UnixStream {
    let socket = UnixStream::connect(lab.0.path("S.gpg-agent.ssh")).unwrap();
    let time = Some(Duration::from_secs(60));
    socket.set_read_timeout(time).unwrap();
    socket
}
fn long(own: &[u8]) -> Vec<u8> {
    [&(own.len() as u32).to_be_bytes()[..], own].concat()
}
fn ssh_says(mut socket: &UnixStream, raw: &[u8]) {
    socket.write_all(&long(raw)).unwrap();
}
fn ssh_hears(mut socket: &UnixStream) -> Vec<u8> {
    let mut size = [0; 4];
    socket.read_exact(&mut size).unwrap();
    let mut own = vec![0; u32::from_be_bytes(size) as usize];
    socket.read_exact(&mut own).unwrap();
    own
}
/// The keys for ssh, of which there is one or none.
fn ssh_key(socket: &UnixStream) -> Option<Vec<u8>> {
    ssh_says(socket, &[11]);
    let own = ssh_hears(socket);
    if own == [12, 0, 0, 0, 0] {
        return None;
    }
    assert_eq!(own[..5], [12, 0, 0, 0, 1]);
    let size = u32::from_be_bytes(own[5..9].try_into().unwrap()) as usize;
    Some(own[9..9 + size].to_vec())
}
/// Somebody takes the card out while a question about it is open.
fn a_card_that_is_gone_has_no_keys() {
    let (lab, card) = with_card("gone");
    makes_login(&lab);
    let hold = lab.0 .0.join("ask.hold");
    fs::write(&hold, "").unwrap();
    lab.count();
    let first = ssh(&lab);
    let blob = ssh_key(&first).unwrap();
    let sign = [&[13][..], &long(&blob), &long(b"a message"), &[0; 4]].concat();
    ssh_says(&first, &sign);
    let start = Instant::now();
    while !lab.0 .0.join("ask.count").exists() {
        assert!(start.elapsed() < Duration::from_secs(60), "no question");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ssh_key(&ssh(&lab)), Some(blob.clone()));
    card.lock().unwrap().out = true;
    let start = Instant::now();
    for _ in 0..2 {
        assert_eq!(ssh_key(&ssh(&lab)), None);
    }
    assert!(start.elapsed() < Duration::from_secs(8), "nobody waits");
    fs::remove_file(&hold).unwrap();
    assert_eq!(ssh_hears(&first), [5]);
    card.lock().unwrap().out = false;
    assert_eq!(ssh_key(&first), Some(blob));
}
/// While the user thinks about a PIN, everyone else gets an answer, and so do signals.
fn a_card_holds_nobody_up() {
    let (lab, _) = with_card("busy");
    let start = Instant::now();
    let waits = |what: &str| {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        thread::sleep(Duration::from_millis(20));
    };
    makes_login(&lab);
    let number: i32 = lab.ask("GETINFO pid")[0][2..].parse().unwrap();
    let hold = lab.0 .0.join("ask.hold");
    fs::write(&hold, "").unwrap();
    lab.count();

    let (first, second) = (ssh(&lab), ssh(&lab));
    let list = |socket: &UnixStream| ssh_key(socket).unwrap();
    let blob = list(&first);
    let sign = [&[13][..], &long(&blob), &long(b"a message"), &[0; 4]].concat();
    ssh_says(&first, &sign);
    while !lab.0 .0.join("ask.count").exists() {
        waits("no question");
    }
    // The question is open now. Another ssh finds the key, and its request waits.
    assert_eq!(list(&second), blob);
    ssh_says(&second, &sign);
    bu_sys::signal::kill(number, bu_sys::signal::SIGHUP).unwrap();
    let is_there = || lab.ask("GETINFO pid")[0] == format!("D {number}");
    assert!(is_there());
    assert_eq!(list(&ssh(&lab)), blob);
    assert_eq!(lab.count(), 1);
    bu_sys::signal::kill(number, bu_sys::signal::SIGTERM).unwrap();
    // It takes nobody else in, and is done when these two are.
    while UnixStream::connect(lab.0.path("S.gpg-agent")).is_ok() {
        waits("the signal waits for the card");
    }
    fs::remove_file(&hold).unwrap();
    for socket in [&first, &second] {
        assert_eq!(ssh_hears(socket)[0], 14);
    }
    // The card was let go of in between, so that it had to hear the PIN again.
    assert_eq!(lab.count(), 1);
    drop((first, second));
    while bu_sys::signal::kill(number, 0).is_ok() {
        waits("it is still there");
    }
}
fn a_card_has_the_keys() {
    let (lab, _) = with_card("card");
    let loose = "--batch --pinentry-mode loopback --passphrase= --quick-generate-key";
    lab.good(&format!("{loose} soft@example.org ed25519 sign"), b"");
    let seen = lab.good("--card-status --with-colons", b"");
    assert!(seen.windows(8).any(|own| own == b"\nserial:"));
    for (at, kind) in ["22 ed25519", "18 cv25519", "22 ed25519"].iter().enumerate() {
        let line = format!("SCD SETATTR KEY-ATTR --force {} {kind}", at + 1);
        assert_eq!(lab.ask(&line)[0], "OK", "{line}");
    }

    // A new key in it, which signs and opens a message.
    let menu = b"admin\ngenerate\nn\n0\nCard Test\ncard@example.org\n\nquit\n";
    let front = "--no-tty --command-fd 0";
    lab.good(&format!("{front} --card-edit"), menu);
    let seen = lab.good("--with-colons -K card@example.org", b"");
    let seen = String::from_utf8(seen).unwrap();
    assert!(seen.contains(":D276000124010304FFFE000004710000:"), "{seen}");
    let user = "--batch --trust-model always -u card@example.org -r card@example.org";
    let sealed = lab.good(&format!("{user} -s -e"), TEXT);
    assert_eq!(lab.good("--batch -d", &sealed), TEXT);

    // A wrong PIN goes to the card once.
    let tries = |lab: &Lab| {
        let own = lab.ask("SCD GETATTR CHV-STATUS");
        let own = own[0].rsplit('+').nth(2).unwrap().to_owned();
        own.parse::<u8>().unwrap()
    };
    assert_eq!(tries(&lab), 3);
    lab.ask("SCD RESET");
    lab.answers("654321");
    lab.count();
    assert_ne!(lab.run(&format!("{user} -s"), TEXT).0, 0);
    assert_eq!((tries(&lab), lab.count()), (2, 1));
    lab.answers("123456");
    lab.good(&format!("{user} -s"), TEXT);
    assert_eq!(tries(&lab), 3);

    // Neither a passphrase for files nor one for a key locks a card, however often it is given.
    lab.ask("SCD DISCONNECT");
    let given = "--batch --pinentry-mode loopback --passphrase wrong-one";
    let file = lab.0 .0.join("sealed.gpg");
    fs::write(&file, &sealed).unwrap();
    let files = format!("{0} {0} {0} {0}", file.display());
    let (code, _, err) = lab.run(&format!("{given} --decrypt-files {files}"), b"");
    assert_ne!(code, 0);
    assert_eq!(tries(&lab), 2, "{err}");
    lab.good("--batch -d", &sealed);

    // A key of this computer goes there, and is not here any more.
    let seen = lab.good("--with-colons --with-keygrip -K soft@example.org", b"");
    let seen = String::from_utf8(seen).unwrap();
    let grip = seen.lines().find_map(|own| own.strip_prefix("grp:::::::::"));
    let grip = grip.unwrap().trim_end_matches(':');
    let file = format!("private-keys-v1.d/{grip}.key");
    assert!(!lab.0.read(&file).windows(8).any(|own| own == b"shadowed"));
    let menu = b"keytocard\ny\n3\ny\nsave\n";
    lab.good(&format!("{front} --edit-key soft@example.org"), menu);
    assert!(lab.0.read(&file).windows(8).any(|own| own == b"shadowed"));
    assert!(!has(&lab.0 .0, b"123456"));
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_default();
    let name = Path::new(&name).file_name().and_then(OsStr::to_str);
    match name {
        Some("gpg-agent") => return gpg_agent::main(std::env::args_os()),
        Some("pinentry") => return pinentry::main(std::env::args_os()),
        _ => {}
    }
    let only = args.find(|own| !own.as_encoded_bytes().starts_with(b"-"));
    let all: [(&str, fn()); 10] = [
        ("a_card_holds_nobody_up", a_card_holds_nobody_up),
        (
            "a_card_that_is_gone_has_no_keys",
            a_card_that_is_gone_has_no_keys,
        ),
        ("a_card_has_the_keys", a_card_has_the_keys),
        ("a_key_asks_at_each_use", a_key_asks_at_each_use),
        ("a_question_ends_by_itself", a_question_ends_by_itself),
        ("a_question_waits_for_another", a_question_waits_for_another),
        ("a_terminal_is_as_it_was", a_terminal_is_as_it_was),
        ("a_passphrase_is_typed_once", a_passphrase_is_typed_once),
        ("a_key_goes_from_home_to_home", a_key_goes_from_home_to_home),
        ("it_ends_with_its_home", it_ends_with_its_home),
    ];
    for (name, test) in all {
        let is_wanted = |own: &std::ffi::OsString| name.contains(&*own.to_string_lossy());
        if only.as_ref().is_none_or(is_wanted) {
            test();
            println!("test {name} ... ok");
        }
    }
    ExitCode::SUCCESS
}
