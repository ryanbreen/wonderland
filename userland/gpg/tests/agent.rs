//! gpg and gpg-agent together: who is asked for a passphrase and how often, and where it never is.
//! This program is the agent as well, when gpg starts it by that name.
mod home;
use home::Home;
use std::{
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::symlink, net::UnixStream},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

const TEXT: &[u8] = b"The cat sat on the mat.\n";
/// Asks nobody, says what is in a file beside it, and counts how often.
const PINENTRY: &str = r#"#!/bin/sh
echo OK
while read -r word rest; do case $word in
    GETPIN) echo x >> "$0.count"; printf 'S PIN_REPEATED\nD %s\nOK\n' "$(cat "$0.word")";;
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
/// Whether some bytes are in a file of a folder, but for those that the test wrote there itself.
fn has(folder: &Path, word: &[u8]) -> bool {
    fs::read_dir(folder).unwrap().any(|own| {
        let own = own.unwrap();
        let kind = own.file_type().unwrap();
        let is_ours = own.file_name() == "ask.word";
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

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_default();
    if Path::new(&name).file_name() == Some(OsStr::new("gpg-agent")) {
        return gpg_agent::main(std::env::args_os());
    }
    let only = args.find(|own| !own.as_encoded_bytes().starts_with(b"-"));
    let all: [(&str, fn()); 3] = [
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
