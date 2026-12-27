//! ssh-copy-id(1): lets public keys log in to an account on another computer. It runs ssh(1), and
//! sftp(1) with -s, and has no part of their protocol itself.
#![forbid(unsafe_code)]

mod remote;

use bu_ssh::{certificate::Certificate, file, granted, key, log, own::Who, wire::Fields, Agent};
use remote::Remote;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::ExitCode,
};

/// The end of the program with status 1, after it said why.
struct Exit;
type Result<T> = std::result::Result<T, Exit>;

const USAGE: &str = "\
Usage: ssh-copy-id [-h|-?|-f|-n|-s|-x] [-i [identity_file]] [-t target_path] [-F ssh_config] \
[[-o ssh_option] ...] [-p port] [user@]hostname
";

fn usage(text: &str) -> Exit {
    if !text.is_empty() {
        log::plain(text);
    }
    log::raw(USAGE.as_bytes());
    Exit
}
fn info(text: &str) {
    log::plain(&format!("ssh-copy-id: INFO: {text}"));
}
fn fatal(text: &str) -> Exit {
    log::plain(&format!("ssh-copy-id: ERROR: {text}"));
    Exit
}
fn why(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
fn print(text: &[u8]) -> Result<()> {
    let mut out = io::stdout();
    let done = out.write_all(text).and_then(|()| out.flush());
    done.map_err(|error| fatal(&format!("standard output: {}", why(&error))))
}
/// A word as a shell reads it.
fn quoted(word: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for byte in word {
        match byte {
            b'\'' => out.extend(b"'\\''"),
            _ => out.push(*byte),
        }
    }
    out.push(b'\'');
    out
}
/// The same without the quotes, when it can go without them.
fn bare(word: &[u8]) -> Vec<u8> {
    let plain = |byte: &u8| byte.is_ascii_alphanumeric() || b"./_-+,:@%".contains(byte);
    if !word.is_empty() && word.iter().all(plain) {
        word.to_vec()
    } else {
        quoted(word)
    }
}

#[derive(Default)]
struct Options {
    /// -i, with its file.
    identity: Option<Option<PathBuf>>,
    force: bool,
    dry: bool,
    sftp: bool,
    trace: bool,
    target: Option<Vec<u8>>,
    /// -p, -o, and -F, for ssh.
    passed: Vec<(u8, OsString)>,
    host: OsString,
}
impl Options {
    fn read(words: &[Vec<u8>]) -> Result<Self> {
        let mut options = Self::default();
        let mut at = 0;
        while let Some([b'-', letters @ ..]) = words.get(at).map(|word| &word[..]) {
            at += 1;
            if letters == b"-" {
                break;
            }
            let mut letters = letters;
            while let Some((letter, rest)) = letters.split_first() {
                letters = rest;
                match letter {
                    b'f' => options.force = true,
                    b'n' => options.dry = true,
                    b's' => options.sftp = true,
                    b'x' => options.trace = true,
                    b'h' | b'?' => return Err(usage("")),
                    b'i' => {
                        if options.identity.is_some() {
                            return Err(fatal("-i option must not be specified more than once"));
                        }
                        let mut file = Some(rest).filter(|rest| !rest.is_empty());
                        // The last word is the host, and not a file.
                        if file.is_none() && at + 1 < words.len() {
                            file = words.get(at).map(|word| &word[..]);
                            file = file.filter(|word| !word.starts_with(b"-"));
                            at += usize::from(file.is_some());
                        }
                        let file = file.map(|file| OsString::from_vec(file.to_vec()).into());
                        options.identity = Some(file);
                        letters = &[];
                    }
                    b'p' | b'o' | b'F' | b't' => {
                        let value = if rest.is_empty() {
                            at += 1;
                            words.get(at - 1).cloned()
                        } else {
                            Some(rest.to_vec())
                        };
                        let letter = *letter;
                        let value = value.ok_or_else(|| {
                            usage(&format!("No arg for -{} option", char::from(letter)))
                        })?;
                        if letter == b't' {
                            options.target = Some(value);
                        } else {
                            options.passed.push((letter, OsString::from_vec(value)));
                        }
                        letters = &[];
                    }
                    _ => {
                        let letter = log::shown(&String::from_utf8_lossy(&[*letter]));
                        return Err(usage(&format!("Illegal option -{letter}")));
                    }
                }
            }
        }
        let [host] = words.get(at..).unwrap_or_default() else {
            let more = at < words.len();
            return Err(usage(if more {
                "Too many arguments: only one host can be given"
            } else {
                ""
            }));
        };
        // ssh would take it for an option.
        if host.is_empty() || host.starts_with(b"-") {
            return Err(fatal("a host cannot be empty or begin with -"));
        }
        options.host = OsString::from_vec(host.clone());
        Ok(options)
    }
    /// The options that tell ssh or sftp how to reach the server again, for the user.
    fn again(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (letter, value) in &self.passed {
            // The port of sftp is -P, and its -p keeps the times of files.
            let port = if self.sftp { b'P' } else { b'p' };
            out.extend([b'-', if *letter == b'p' { port } else { *letter }, b' ']);
            let write = if *letter == b'p' { bare } else { quoted };
            out.extend(write(value.as_bytes()));
            out.push(b' ');
        }
        out.extend(quoted(self.host.as_bytes()));
        out
    }
}

/// Public keys to be added, and how to find out whether they log in.
struct Key {
    /// Its line, without the end.
    line: Vec<u8>,
    /// What ssh takes with -i: a private key, or the public half of one in the agent.
    try_with: Option<PathBuf>,
    /// Its fingerprint.
    mark: String,
}

/// The newest ~/.ssh/id*.pub that is no certificate.
fn newest(folder: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(folder).ok()?.flatten();
    let mut found: Vec<_> = entries
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.as_bytes();
            name.starts_with(b"id") && name.ends_with(b".pub") && !name.ends_with(b"-cert.pub")
        })
        .filter_map(|entry| Some((fs::metadata(entry.path()).ok()?, entry.path())))
        .filter(|(status, _)| status.is_file())
        .filter_map(|(status, path)| Some((status.modified().ok()?, path)))
        .collect();
    // Of two with the same time, the first name counts on every run.
    found.sort_by(|one, two| two.0.cmp(&one.0).then_with(|| one.1.cmp(&two.1)));
    found.into_iter().next().map(|(_, path)| path)
}
/// The lines and the fingerprints of the keys of the agent, if there is one that has any.
fn of_the_agent() -> Vec<(Vec<u8>, String)> {
    let socket = env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty());
    let Some(Ok(stream)) = socket.map(UnixStream::connect) else {
        return Vec::new();
    };
    let keys = Agent(stream).keys().unwrap_or_default();
    let one = |(blob, comment): (Vec<u8>, Vec<u8>)| {
        // A certificate lets nobody in by its own line.
        if Certificate::is(&blob) {
            return None;
        }
        let mut line = Fields(&blob).string().ok()?.to_vec();
        line.push(b' ');
        line.extend(key::encode(&blob));
        if !comment.is_empty() && !comment.contains(&b'\n') {
            line.push(b' ');
            line.extend(comment);
        }
        Some((line, key::fingerprint(&blob)))
    };
    keys.into_iter().filter_map(one).collect()
}
/// The keys of the file, the name of its private key, which `ssh -i` takes, and that of the file.
fn of_a_file(file: &Path, force: bool) -> Result<(Vec<Key>, PathBuf, String)> {
    let public = if file.as_os_str().as_bytes().ends_with(b".pub") {
        file.to_owned()
    } else {
        file::beside(file, ".pub")
    };
    let shown = log::shown(&public.display().to_string());
    let failed = |file: &str, reason: &str| {
        log::plain("");
        fatal(&format!("failed to open ID file '{file}': {reason}"))
    };
    let text = fs::read(&public).map_err(|error| failed(&shown, &why(&error)))?;
    let mut private = public.clone();
    private.set_extension("");
    // A name without a folder could be taken for one in ~/.ssh.
    if !private.as_os_str().as_bytes().contains(&b'/') {
        private = Path::new(".").join(private);
    }
    // Options can stand in front of a key, and go along with it.
    let own = |line: &[u8]| {
        let key = key::line(line).or_else(|| key::line(granted::split(line).1));
        let key = key.filter(|key| !Certificate::is(key))?;
        Some((line.to_vec(), key::fingerprint(&key)))
    };
    let lines: Vec<_> = key::lines(&text).filter_map(own).collect();
    if lines.is_empty() {
        let what = match key::lines(&text).any(|line| key::line(line).is_some()) {
            true => {
                "has a certificate, which a server takes through its authority, and no plain key"
            }
            false => "has no public key",
        };
        return Err(fatal(&format!("'{shown}' {what}")));
    }
    if !force && !private.exists() {
        let shown_private = log::shown(&private.display().to_string());
        let reason = format!(
            "No such file\n\t(to install the contents of '{shown}' anyway, look at the -f option)"
        );
        return Err(failed(&shown_private, &reason));
    }
    let keys = lines.into_iter().enumerate().map(|(at, (line, mark))| Key {
        line,
        mark,
        // The private key belongs to the first line, and says nothing about others.
        try_with: (at == 0).then(|| private.clone()),
    });
    Ok((keys.collect(), private, shown))
}

fn run(words: &[Vec<u8>]) -> Result<()> {
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => return print(include_str!("help.txt").as_bytes()),
        Some(b"--version") => {
            let version = env!("CARGO_PKG_VERSION");
            return print(format!("ssh-copy-id (Wonderland) {version}\n").as_bytes());
        }
        _ => {}
    }
    let options = Options::read(words)?;
    let mut remote = Remote::new(&options);
    let mut keys = Vec::new();
    let mut private = None;
    let mut source = String::from("the agent");
    if options.identity.is_none() {
        for (line, mark) in of_the_agent() {
            let try_with = (!options.force).then(|| remote.public(&line)).transpose();
            let try_with = try_with.map_err(|error| fatal(&why(&error)))?;
            keys.push(Key {
                line,
                try_with,
                mark,
            });
        }
    }
    if keys.is_empty() {
        let given = options.identity.clone().flatten();
        let Some(file) = given.or_else(|| newest(&Who::new().folder())) else {
            return Err(fatal("No identities found"));
        };
        let found = of_a_file(&file, options.force)?;
        keys = found.0;
        if options.identity.is_some() {
            private = Some(found.1);
        }
        source = format!("\"{}\"", found.2);
    }
    info(&format!("Source of key(s) to be installed: {source}"));
    if !options.force {
        info("attempting to log in with the new key(s), to filter out any that are already installed");
        let mut left = Vec::new();
        for key in keys {
            let there = match &key.try_with {
                Some(file) => remote.logs_in(file, &key.mark)?,
                None => false,
            };
            if !there {
                left.push(key);
            }
        }
        keys = left;
        if keys.is_empty() {
            log::plain(
                "\nssh-copy-id: WARNING: All keys were skipped because they already exist on the \
                 remote system.\n\t\t(if you think this is a mistake, you may want to use -f \
                 option)\n",
            );
            return Ok(());
        }
        info(&format!(
            "{} key(s) remain to be installed -- if you are prompted now it is to install the new keys",
            keys.len()
        ));
    }
    let mut text = Vec::new();
    for key in &keys {
        text.extend(&key.line);
        text.push(b'\n');
    }
    if options.dry {
        let edge = b"=-=-=-=-=-=-=-=\n";
        let parts = [
            &edge[..],
            b"Would have added the following key(s):\n\n",
            &text,
            edge,
        ];
        return print(&parts.concat());
    }
    if options.sftp {
        remote.add_with_sftp(&text)?;
    } else {
        remote.add(&text)?;
    }
    let program = if options.sftp { "sftp" } else { "ssh" };
    let mut out = format!(
        "\nNumber of key(s) added: {}\n\nNow try logging into the machine, with: \"{program} ",
        keys.len()
    )
    .into_bytes();
    if let Some(private) = private {
        out.extend(b"-i ");
        out.extend(bare(private.as_os_str().as_bytes()));
        out.push(b' ');
    }
    out.extend(options.again());
    out.extend(b"\"\nand check to make sure that only the key(s) you wanted were added.\n\n");
    print(&out)
}

#[test]
fn the_advice_names_the_port_as_the_program_does() {
    let again = |words: &[&str]| {
        let words: Vec<_> = words.iter().map(|word| word.as_bytes().to_vec()).collect();
        Options::read(&words).ok().map(|options| options.again())
    };
    let is = |text: &str| Some(text.as_bytes().to_vec());
    assert_eq!(again(&["-p", "22", "h"]), is("-p 22 'h'"));
    assert_eq!(again(&["-p22", "-s", "h"]), is("-P 22 'h'"));
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    match run(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit) => ExitCode::from(1),
    }
}
