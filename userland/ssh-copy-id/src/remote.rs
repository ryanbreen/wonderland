//! The account on the other computer, which ssh(1) reaches.
use super::{fatal, quoted, Exit, Options, Result};
use bu_sftp::{pipe::Pipe, reach::ALWAYS, why, Lost, Server, Told};
use bu_ssh::{
    log, own,
    sftp::{Attributes, Error, APPENDS, CREATES, MISSING, WRITES},
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM},
};
use std::{
    collections::HashSet,
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const USUAL: &[u8] = b".ssh/authorized_keys";
/// What the shell of the account runs, with the folder and the file as $1 and $2, and the keys on
/// its standard input. It begins a new line when the last one there has no end.
const ADD: &str = "cd && umask 077 && mkdir -p -- \"$1\" && \
{ if [ -s \"$2\" ] && [ -n \"$(tail -c 1 \"$2\")\" ]; then echo; fi && cat; } >>\"$2\" && \
{ if command -v restorecon >/dev/null 2>&1; then restorecon -F \"$1\" \"$2\"; fi; }";

/// ssh is there for the command that follows, whatever its configuration says.
const PLAIN: [&str; 2] = ["-oRemoteCommand=none", "-oRequestTTY=no"];
/// The most that others can have put behind the old end of a file, in bytes. More is no list of keys.
const MOST: usize = 16 << 20;
/// These end the program, but not before it has cleaned up at both ends.
const ENDS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];

pub struct Remote<'a> {
    options: &'a Options,
    /// A folder of our own on this computer, once it is needed.
    folder: Option<PathBuf>,
    count: usize,
}
/// An error once a signal came that ends the program.
fn go_on() -> Result<()> {
    match ENDS.iter().any(|signal| caught(*signal) > 0) {
        true => Err(Exit),
        false => Ok(()),
    }
}
/// What ssh said about the key with this fingerprint: whether the server takes it, or nothing. Only
/// the last server counts, as others can be on the way to it.
fn taken(text: &str, mark: &str) -> Option<bool> {
    let last = text.rsplit("debug1: Authenticating to ").next()?;
    let said = |what: &str| {
        let mut lines = last.lines().filter_map(|line| line.strip_prefix(what));
        lines.any(|line| line.split(' ').any(|word| word == mark))
    };
    match said("debug1: Server accepts key: ") {
        true => Some(true),
        false => said("debug1: Offering public key: ").then_some(false),
    }
}
/// Whether ssh says this only because it was asked to say more.
fn is_noise(line: &str) -> bool {
    line.starts_with("debug1: ") || line.starts_with("OpenSSH_")
}
/// The folder and the name of a file there.
fn parts(target: &[u8]) -> (&[u8], &[u8]) {
    match target.iter().rposition(|byte| *byte == b'/') {
        Some(0) => (b"/", &target[1..]),
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (b".", target),
    }
}

impl<'a> Remote<'a> {
    pub fn new(options: &'a Options) -> Self {
        Self {
            options,
            folder: None,
            count: 0,
        }
    }
    fn folder(&mut self) -> io::Result<&Path> {
        if self.folder.is_none() {
            let random: [u8; 8] = bu_cipher::random()?;
            let name = format!("ssh-copy-id.{:016x}", u64::from_le_bytes(random));
            let path = env::temp_dir().join(name);
            // From now on there is something to remove. The programs that run hear these too.
            for signal in ENDS {
                let _ = sigaction(signal, Some(&Sigaction::counted()), None);
            }
            fs::DirBuilder::new().mode(0o700).create(&path)?;
            self.folder = Some(path);
        }
        Ok(self.folder.as_deref().unwrap_or(Path::new("")))
    }
    /// A file with this public key, which ssh takes for one whose private half the agent has.
    pub fn public(&mut self, line: &[u8]) -> io::Result<PathBuf> {
        self.count += 1;
        let name = format!("key{}.pub", self.count);
        let path = self.folder()?.join(&name);
        own::create(&path, line, 0o600)?;
        Ok(path)
    }
    /// Show a command with -x, before it runs.
    fn show(&self, command: &Command) {
        if self.options.trace {
            let name = command.get_program();
            let mut line = b"+ ".to_vec();
            line.extend(name.as_bytes());
            for word in command.get_args() {
                line.push(b' ');
                line.extend(quoted(word.as_bytes()));
            }
            log::plain(&log::shown(&String::from_utf8_lossy(&line)));
        }
    }
    fn run(&self, command: &mut Command, input: Option<&[u8]>) -> Result<Output> {
        let name = command.get_program().to_owned();
        self.show(command);
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut run = || {
            let mut child = command.spawn()?;
            if let (Some(mut pipe), Some(input)) = (child.stdin.take(), input) {
                // The status says it when the program ended early.
                let _ = pipe.write_all(input);
            }
            child.wait_with_output()
        };
        run().map_err(|error| fatal(&format!("{}: {}", name.display(), super::why(&error))))
    }
    fn ssh(&self, options: &[&str]) -> Command {
        let mut command = Command::new("ssh");
        command.args(["-a", "-x"]).args(options);
        command
    }
    /// With -p, -o, and -F, and the host after them.
    fn there(&self, command: &mut Command) {
        for (letter, value) in &self.options.passed {
            command.arg(format!("-{}", char::from(*letter))).arg(value);
        }
        command.arg(&self.options.host);
    }
    /// Whether the server takes the key already. `mark` is its fingerprint: a login alone says
    /// nothing, because ssh also tries the keys that its configuration names.
    pub fn logs_in(&self, key: &Path, mark: &str) -> Result<bool> {
        // The agent can have another key that logs in before this one is offered. Without an agent
        // this one is the first, and the server says whether it takes it before anybody signs.
        for alone in [false, true] {
            let mut command = self.ssh(&PLAIN);
            command.arg("-i").arg(key);
            // An open connection that is shared would let any key in.
            for option in [
                "ControlPath=none",
                "LogLevel=DEBUG",
                "FingerprintHash=sha256",
                "PreferredAuthentications=publickey",
                "IdentitiesOnly=yes",
            ] {
                command.args(["-o", option]);
            }
            if alone {
                command.args(["-o", "IdentityAgent=none", "-o", "BatchMode=yes"]);
            }
            self.there(&mut command);
            command
                .arg("exit")
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let output = self.run(&mut command, None)?;
            go_on()?;
            let text = String::from_utf8_lossy(&output.stderr);
            let taken = taken(&text, mark);
            if alone || taken == Some(true) {
                return Ok(taken == Some(true));
            }
            // ssh has this status for its own errors, and else that of the command, which ran.
            let failed = output.status.code().is_none_or(|status| status == 255);
            if failed {
                let denied = ["Permission denied", "Too many authentication failures"];
                if denied.iter().any(|words| text.contains(words)) {
                    return Ok(false);
                }
                let lines = text.lines().filter(|line| !is_noise(line));
                let lines: Vec<_> = lines.map(log::shown).collect();
                return Err(fatal(&lines.join("\nERROR: ")));
            }
            if taken.is_some() {
                break;
            }
        }
        Ok(false)
    }
    fn target(&self) -> &[u8] {
        self.options.target.as_deref().unwrap_or(USUAL)
    }
    pub fn add(&self, keys: &[u8]) -> Result<()> {
        let (folder, _) = parts(self.target());
        let mut command = self.ssh(&PLAIN);
        self.there(&mut command);
        let mut words = b"exec sh -c ".to_vec();
        for word in [ADD.as_bytes(), b"sh", folder, self.target()] {
            words.extend(quoted(word));
            words.push(b' ');
        }
        words.pop();
        let output = self.run(command.arg(OsStr::from_bytes(&words)), Some(keys))?;
        if output.status.success() {
            Ok(())
        } else {
            // ssh and the shell there said why.
            Err(fatal("the keys were not added"))
        }
    }
    pub fn add_with_sftp(&self, keys: &[u8]) -> Result<()> {
        bu_sftp::name("ssh-copy-id: ERROR: ");
        let mut command = self.ssh(&ALWAYS);
        command.arg("-s");
        self.there(&mut command);
        command.arg("sftp");
        self.show(&command);
        let none = |Told| fatal("the keys were not added");
        let mut server = Pipe::start(command, false).map_err(none)?;
        let done = append(&mut server, self.target(), keys);
        server.carrier().end();
        go_on()?;
        done.map_err(|why| {
            let target = log::shown(&String::from_utf8_lossy(self.target()));
            fatal(&format!("{target} {why}"))
        })
    }
}
/// Put lines behind what a file at a server has. An error is what to say about the file.
fn append(server: &mut Server, target: &[u8], keys: &[u8]) -> std::result::Result<(), String> {
    let said = |what: &str, error: Error| match why(error) {
        Ok(why) => format!("{what}: {why}"),
        Err(Lost(error)) => format!("{what}: {error}"),
    };
    let is_missing = |found: &bu_ssh::sftp::Result<Attributes>| matches!(found, Err(Error::Status(code)) if *code == MISSING);
    let mode = |mode| Attributes {
        mode: Some(mode),
        ..Attributes::default()
    };
    let (folder, _) = parts(target);
    if is_missing(&server.stat(folder, true)) {
        let made = server.make_dir(folder, 0o700);
        if let Err(error) = made {
            // Another one that runs now could have made it.
            if server.stat(folder, true).is_err() {
                return Err(said("has no folder, and none can be made", error));
            }
        } else if let Err(error) = server.set(folder, &mode(0o700)) {
            // sshd refuses a folder that others can write. The next run is not to find it.
            let _ = server.remove_dir(folder);
            return Err(said("was not made: its new folder took no rights", error));
        }
    }
    let there = server.stat(target, true);
    let new = is_missing(&there);
    let size = match there {
        _ if new => 0,
        Ok(known) => known.size.unwrap_or(0),
        Err(error) => return Err(said("cannot be looked at", error)),
    };
    // From this byte on. Others can have added something by now, or can do so at any time.
    let from = size.saturating_sub(1);
    let unread = "is there, and cannot be read";
    let end = match new {
        true => Vec::new(),
        false => tail(server, target, from, MOST).map_err(|error| said(unread, error))?,
    };
    // The server puts each write behind all that is there then, so that nobody's line gets lost.
    // Another program can add its own between two of them, so that no line is in two.
    let most = server.pace.piece;
    let mut writes = vec![Vec::new()];
    if end.last().is_some_and(|last| *last != b'\n') {
        writes[0].push(b'\n');
    }
    for line in keys.split_inclusive(|byte| *byte == b'\n') {
        if line.len() > most {
            return Err(format!("takes no line of more than {most} bytes"));
        }
        match writes.last_mut() {
            Some(last) if last.len() + line.len() <= most => last.extend(line),
            _ => writes.push(line.to_vec()),
        }
    }
    let handle = server.open(target, WRITES | APPENDS | CREATES, Some(0o600));
    let handle = handle.map_err(|error| said("cannot be written", error))?;
    if new {
        let set = server.set_open(&handle, &mode(0o600));
        set.map_err(|error| said("took no rights", error))?;
    }
    let mut upload = server.upload(handle, from + end.len() as u64);
    let sent = writes.iter().try_for_each(|lines| upload.write(lines));
    let closed = upload.close();
    let done = sent.and(closed);
    done.map_err(|error| said("did not take the keys", error))?;
    // One byte was there, and one can have ended its line.
    let text = tail(server, target, from, MOST + 2 + keys.len());
    let text = text.map_err(|error| {
        said(
            "cannot be read again, to see that the keys are there",
            error,
        )
    })?;
    // Only a whole line is a key.
    let lines = |text| <[u8]>::split_inclusive(text, |byte| *byte == b'\n');
    let there: HashSet<&[u8]> = lines(&text).collect();
    match lines(keys).all(|line| there.contains(line)) {
        true => Ok(()),
        false => Err("was changed by another program, and does not have all the keys now".into()),
    }
}
/// What a file at a server has from one byte on, which cannot be more than `most`.
fn tail(server: &mut Server, path: &[u8], from: u64, most: usize) -> bu_ssh::sftp::Result<Vec<u8>> {
    let (mut file, _) = server.look(path, from)?;
    let mut all = Vec::new();
    loop {
        let piece = file.piece()?;
        if piece.is_empty() {
            file.close()?;
            return Ok(all);
        }
        all.extend(piece);
        if all.len() > most {
            return Err(bu_ssh::Error::Wrong("a file without an end").into());
        }
    }
}
impl Drop for Remote<'_> {
    fn drop(&mut self) {
        if let Some(folder) = self.folder.take() {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[test]
fn the_other_shell_adds_the_keys_after_what_is_there() {
    use std::os::unix::fs::PermissionsExt;
    let random: [u8; 8] = bu_cipher::random().unwrap();
    let home = env::temp_dir().join(format!("copy-id-{:x}", u64::from_le_bytes(random)));
    fs::create_dir(&home).unwrap();
    let add = |keys: &[u8]| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", ADD, "sh", "a b", "a b/keys"]);
        let mut child = command
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(keys).unwrap();
        assert!(child.wait().unwrap().success());
    };
    let (folder, file) = (home.join("a b"), home.join("a b/keys"));
    add(b"one\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
    add(b"two\n");
    fs::write(&file, b"one\ntwo").unwrap();
    add(b"three\n");
    let text = fs::read(&file).unwrap();
    fs::remove_dir_all(&home).unwrap();
    assert_eq!(text, b"one\ntwo\nthree\n");
}

#[test]
fn another_key_that_logs_in_says_nothing_about_this_one() {
    // What ssh of Debian 13 and ours write.
    let old = "debug1: Offering public key: /k/a b ED25519 SHA256:old explicit\n\
        debug1: Server accepts key: /k/a b ED25519 SHA256:old explicit\n\
        Authenticated to web ([192.0.2.1]:22) using \"publickey\".\n";
    let new = "debug1: Offering public key: new ED25519 SHA256:new explicit\n";
    let begin = "debug1: Authenticating to web:22 as 'una'\n";
    let yes = "debug1: Server accepts key: new ED25519 SHA256:new explicit\n";
    let said = |parts: &[&str]| taken(&parts.concat(), "SHA256:new");
    assert_eq!(said(&[begin, new, old]), Some(false));
    assert_eq!(said(&[begin, old]), None);
    assert_eq!(said(&[begin, new, yes]), Some(true));
    // The computer on the way takes it, and the last one does not.
    assert_eq!(said(&[begin, new, yes, begin, new, old]), Some(false));
}
