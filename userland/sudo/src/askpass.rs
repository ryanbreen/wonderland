//! A program that gives the password in place of the terminal, as `-A` asks for
//! it. The caller chooses it, or sudo.conf(5) names one, and it gets no more than
//! the caller has.
use super::*;
use bu_sys::accounts::session as ids;
use std::process::Command;

const CONF: &str = "/etc/sudo.conf";

/// The program that SUDO_ASKPASS names, or else the last `Path askpass FILE` line.
pub fn program() -> Option<OsString> {
    let own = std::env::var_os("SUDO_ASKPASS").filter(|path| !path.is_empty());
    own.or_else(|| {
        let path = root().join(CONF.trim_start_matches('/'));
        if matches!(path.metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return None;
        }
        match bu_sudoers::trusted(&path, false) {
            Ok(text) => named(&text),
            Err(why) => {
                say(&[CONF.as_bytes(), why.as_bytes()]);
                None
            }
        }
    })
}
/// A backslash at the end of a line joins the next one to it.
fn named(text: &[u8]) -> Option<OsString> {
    let mut lines = text.split(|&b| b == b'\n');
    let mut found = None;
    while let Some(line) = lines.next() {
        let mut line = line.to_vec();
        while line.last() == Some(&b'\\') {
            line.pop();
            line.extend(lines.next().unwrap_or_default());
        }
        let word = |text: &[u8]| {
            let end = text.iter().position(u8::is_ascii_whitespace);
            let (word, rest) = text.split_at(end.unwrap_or(text.len()));
            (word.to_ascii_lowercase(), rest.trim_ascii().to_vec())
        };
        let (kind, rest) = word(line.trim_ascii());
        let (name, path) = word(&rest);
        if (&kind[..], &name[..]) == (b"path", b"askpass") {
            found = Some(OsString::from_vec(path)).filter(|path| !path.is_empty());
        }
    }
    found
}

/// A program at work. What it writes first, up to a line end, is the password.
pub struct Helper {
    pid: i32,
    pub answer: Option<io::PipeReader>,
    /// Whether it leads a process group of its own, with all that it starts.
    apart: bool,
    /// When passwd_timeout ends.
    pub deadline: Option<Instant>,
}
impl Helper {
    pub fn start(call: &Call, program: &OsStr, prompt: &[u8], deadline: Option<Instant>) -> io::Result<Self> {
        let (answer, writer) = io::pipe()?;
        // One in the background could not read from the terminal, if there is one.
        let apart = File::open("/dev/tty").is_err();
        let pid = match shell::fork()? {
            Fork::Parent(pid) => pid,
            Fork::Child => {
                if apart {
                    let _ = shell::set_group(0, 0);
                }
                let why = replace(call, program, prompt, writer);
                say(&[b"unable to run ", program.as_bytes(), b": ", why.as_bytes()]);
                std::process::exit(1)
            }
        };
        if apart {
            // The child may not have come to it yet.
            let _ = shell::set_group(pid, pid);
        }
        Ok(Self { pid, answer: Some(answer), apart, deadline })
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        // One that has more to say finds nobody there to read it.
        self.answer = None;
        while matches!(shell::wait(self.pid, false, false), Ok(None)) {
            // One that does not end keeps nobody waiting: not behind the time for
            // the password, and not behind a signal that ends sudo.
            if self.deadline.is_some_and(|end| Instant::now() >= end) || ENDING.iter().any(|&sig| caught(sig) != 0) {
                // A script does not hand the signal on to the dialog that it opened.
                let whom = if self.apart { -self.pid } else { self.pid };
                let _ = bu_sys::signal::kill(whom, SIGTERM);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
/// Returns only on failure, with the reason.
fn replace(call: &Call, program: &OsStr, prompt: &[u8], writer: io::PipeWriter) -> String {
    let ready = || -> io::Result<()> {
        bu_sys::launch::redirect(&writer, 1)?;
        ids::close_from(3)?;
        bu_sys::signal::sigaction(SIGTSTP, Some(&Sigaction::default_action()), None)?;
        call.limits.iter().try_for_each(|&(limit, values)| shell::set_limit(limit, values))
    };
    if let Err(e) = ready() {
        return bu_diag::file_error(&e);
    }
    // The groups that this process has. Those that the account has could be more.
    let account = &call.caller.account;
    if let Err(why) = ids::take_identity(&account.name, account.uid, bu_sys::real_gid(), &ids::groups()) {
        return why;
    }
    bu_sys::replace_umask(call.mask);
    bu_diag::file_error(&Command::new(program).arg(OsStr::from_bytes(prompt)).exec())
}

#[test]
fn the_last_line_with_a_program_counts() {
    for (text, wanted) in [
        ("Path askpass /a\n# Path askpass /b\n", Some("/a")),
        ("  path\taskpass   /a b  \nPath noexec /x\nSet askpass /c\n", Some("/a b")),
        ("Path askpass /a\nPath askpass \\\n/b", Some("/b")),
        ("Path askpass /a\nPath askpass\n", None),
        ("", None),
    ] {
        assert_eq!(named(text.as_bytes()), wanted.map(OsString::from), "{text}");
    }
}
