//! What syslogd and the administrator's mailbox hear about a call, as the
//! settings of sudoers(5) say. The auth log has its record in any case.
use super::*;
use bu_sys::Signal;
use bu_syslog::Message;
use std::{
    os::unix::net::UnixDatagram,
    process::{Command, Stdio},
};

/// What happened, which decides who hears about it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Matter {
    Allowed,
    /// A command ended with this status, or was killed by this signal.
    Ended(Result<u8, i32>),
    /// The caller has no rule at all, none for this host, none for this
    /// command, or none that -l or -v would need.
    NoUser,
    NoHost,
    NoRule,
    NoListing,
    /// The right password was not given.
    Password,
    /// There was no way to ask for it, or no answer.
    Unasked,
    /// Another setting stands in the way.
    Other,
    /// Something that is between sudo and the caller.
    Private,
}

/// How long syslogd may take to accept a message.
const PATIENCE: Duration = Duration::from_secs(5);
/// What is behind the caller's name in the later parts of a long message.
const CONTINUED: &str = "(command continued) ";

/// Split a message at blanks into parts of at most `limit` bytes, with what
/// comes before the text. A word that no part has room for is cut. 0 is no
/// limit.
fn parts(name: &[u8], text: &[u8], limit: usize) -> Vec<Vec<u8>> {
    let pad = b" ".repeat(8usize.saturating_sub(name.len()));
    let mut start = [&pad, name, b" : "].concat();
    let mut rest = text;
    let mut out = Vec::new();
    loop {
        // Even the lowest limit leaves room for some text.
        let room = limit.saturating_sub(start.len()).max(16);
        if limit == 0 || rest.len() <= room {
            out.push([&start, rest].concat());
            return out;
        }
        let blank = rest[..=room]
            .iter()
            .rposition(|&b| b == b' ')
            .filter(|&at| at > 0);
        let (part, next) = rest.split_at(blank.unwrap_or(room));
        out.push([&start, part].concat());
        rest = if blank.is_some() { &next[1..] } else { next };
        if out.len() == 1 {
            start.extend(CONTINUED.bytes());
        }
    }
}

impl Call<'_> {
    /// Tell those who are to hear about this. The answer is whether it was
    /// mailed.
    pub fn tell(&self, matter: Matter, why: Option<&[u8]>) -> bool {
        match self.verdict {
            // Nobody asked for the password, but no rule allows the call either.
            Some((verdict, text)) if matter == Matter::Unasked => {
                self.tell_too(verdict, Some(text), self.mailed(matter))
            }
            _ => self.tell_too(matter, why, false),
        }
    }
    /// The same for a call without the right password. As in the original, the
    /// records say that no rule allows it, if that is so as well.
    pub fn tell_guesses(&self, count: &[u8]) {
        let (matter, why) = self.verdict.unwrap_or((Matter::Password, count));
        self.tell_too(matter, Some(why), self.mailed(Matter::Password));
    }
    fn tell_too(&self, matter: Matter, why: Option<&[u8]>, mailed: bool) -> bool {
        let Some(event) = self.event.as_ref().filter(|_| matter != Matter::Private) else {
            return false;
        };
        let host = self.defaults.log_host.then(|| self.short());
        let mut text = event.text(why, host, self.tty.as_deref());
        if let Matter::Ended(end) = matter {
            let killed = end.err().and_then(Signal::from_number);
            if let Some(signal) = killed {
                let name = signal.name().trim_start_matches("SIG");
                text.extend(format!(" ; SIGNAL={name}").bytes());
            }
            let status = end.unwrap_or_else(|signal| 128 + signal as u8);
            text.extend(format!(" ; EXIT={status}").bytes());
        }
        let recorded = match matter {
            Matter::Unasked => false,
            Matter::Ended(_) => self.defaults.log_exit_status,
            Matter::Allowed => self.defaults.log_allowed,
            _ => self.defaults.log_denied,
        };
        let mailed = mailed || self.mailed(matter);
        // As in the original, the log file also has what is mailed, if syslogd is asked too.
        if recorded || mailed && self.defaults.syslog.is_some() {
            self.note(&text);
        }
        if recorded {
            self.syslog(matches!(matter, Matter::Allowed | Matter::Ended(_)), &text);
        }
        mailed && self.mail(&text)
    }

    /// Name the mistakes of the policy, to the caller and to those who keep it.
    pub fn own_up(&mut self, mistakes: &[Error], files: &[bu_sudoers::File], general: Defaults) {
        report(mistakes, files);
        if mistakes.is_empty() {
            return;
        }
        // The caller sees the line of a mistake. A record has no room for that.
        let text = |mistake: &Error| match mistake.at {
            Some(_) => mistake.bytes(),
            None => mistake.explain(files),
        };
        let texts: Vec<_> = mistakes.iter().map(text).collect();
        self.defaults = general;
        for text in &texts {
            self.note(text);
            self.syslog(false, text);
        }
        self.mail(&[b"problem parsing sudoers\n", &texts.join(&b"\n"[..])[..]].concat());
    }

    /// Say something about this machine that its administrator should know too.
    pub fn warn(&self, text: &[u8]) {
        say(&[text]);
        self.syslog(false, text);
        self.mail(&[b"problem parsing sudoers\n", text].concat());
    }

    fn syslog(&self, good: bool, text: &[u8]) {
        let settings = &self.defaults;
        let priority = if good {
            settings.syslog_goodpri
        } else {
            settings.syslog_badpri
        };
        let (Some(facility), Some(priority)) = (settings.syslog, priority) else {
            return;
        };
        let pid = std::process::id().to_string();
        let time = logfile::time(false).unwrap_or_default();
        let message = Message {
            pri: facility * 8 + priority,
            stamp: time.as_bytes(),
            host: b"",
            tag: b"sudo",
            pid: if settings.syslog_pid {
                pid.as_bytes()
            } else {
                b""
            },
            modern: false,
        };
        // As with syslog(3), nobody hears of a syslogd that is not there.
        let Ok(socket) = UnixDatagram::unbound() else {
            return;
        };
        let _ = socket.set_write_timeout(Some(PATIENCE));
        for part in parts(&self.caller.person.name, text, settings.syslog_maxlen) {
            let _ = socket.send_to(&message.encode(&part), bu_syslog::SOCKET);
        }
    }

    fn mailed(&self, matter: Matter) -> bool {
        let on = &self.defaults;
        let command = on.mail_always || on.mail_all_cmnds;
        match matter {
            Matter::Allowed => command,
            Matter::Ended(_) => on.mail_always,
            Matter::NoUser => command || on.mail_no_perms || on.mail_no_user,
            Matter::NoHost => command || on.mail_no_perms || on.mail_no_host,
            Matter::NoRule => command || on.mail_no_perms,
            Matter::NoListing => on.mail_always || on.mail_no_perms,
            Matter::Password | Matter::Unasked => on.mail_always || on.mail_badpass,
            Matter::Other | Matter::Private => false,
        }
    }

    /// Give a message to the mailer. It runs as the caller, as in the original,
    /// but with an environment of its own, and nobody waits for it.
    fn mail(&self, text: &[u8]) -> bool {
        let (Some(mailer), Some(to)) = (&self.defaults.mailerpath, &self.defaults.mailto) else {
            return false;
        };
        let mailer = Path::new(OsStr::from_bytes(mailer));
        let there = |meta: fs::Metadata| meta.is_file() && meta.permissions().mode() & 0o111 != 0;
        if !fs::metadata(mailer).is_ok_and(there) {
            return false;
        }
        let name = &self.caller.person.name;
        // The caller of -l can name any host, and a line break in it would
        // start another line of the head.
        let host = self.short().iter().filter(|b| !b.is_ascii_control());
        let host: Vec<u8> = host.copied().collect();
        let mut subject = Vec::new();
        let mut rest = self.defaults.mailsub.iter();
        while let Some(&byte) = rest.next() {
            match if byte == b'%' {
                rest.next()
            } else {
                Some(&byte)
            } {
                Some(b'h') if byte == b'%' => subject.extend(&host),
                Some(b'u') if byte == b'%' => subject.extend(name),
                // As in the original, no other letter means anything.
                other => subject.extend(other),
            }
        }
        let time = logfile::time(self.defaults.log_year).unwrap_or_default();
        let message = [
            b"To: ",
            &to[..],
            b"\nFrom: ",
            self.defaults.mailfrom.as_ref().unwrap_or(name),
            b"\nAuto-Submitted: auto-generated\nSubject: ",
            &subject,
            b"\n\n",
            &host,
            b" : ",
            time.as_bytes(),
            b" : ",
            name,
            b" : ",
            text,
            b"\n\n",
        ]
        .concat();
        let mut command = Command::new(mailer);
        command
            .arg0(mailer.file_name().unwrap_or_default())
            .args(
                self.defaults
                    .mailerflags
                    .split(|b| b.is_ascii_whitespace())
                    .filter(|word| !word.is_empty())
                    .map(OsStr::from_bytes),
            )
            .env_clear()
            .envs(
                session::login_environment(&self.caller.account, None)
                    .iter()
                    .filter_map(|item| item.split_once('=')),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The child of a child is nobody's to wait for, neither this process's
        // nor that of the command that takes its place.
        let Ok(child) = shell::fork() else {
            return false;
        };
        if let Fork::Parent(pid) = child {
            let _ = shell::wait(pid, true, false);
            return true;
        }
        if let Ok(Fork::Child) = shell::fork() {
            let _ = self.deliver(command, &message);
        }
        std::process::exit(0)
    }
    /// Run the mailer from a process that has nothing else to do.
    fn deliver(&self, mut command: Command, message: &[u8]) -> Result<(), String> {
        let text = |e: io::Error| bu_diag::file_error(&e);
        // Away from the keys of the caller's terminal, and from the caller's
        // open files and directory. Whoever reads what sudo prints waits for
        // the last writer to go.
        bu_sys::launch::session(false).map_err(text)?;
        let nothing = File::options().read(true).write(true).open("/dev/null");
        let nothing = nothing.map_err(text)?;
        for stream in 0..3 {
            bu_sys::launch::redirect(&nothing, stream).map_err(text)?;
        }
        drop(nothing);
        bu_sys::accounts::session::close_from(3).map_err(text)?;
        std::env::set_current_dir("/").map_err(text)?;
        for &(limit, values) in self.limits {
            shell::set_limit(limit, values).map_err(text)?;
        }
        session::take_identity(&self.caller.account)?;
        let mut mailer = command.spawn().map_err(text)?;
        if let Some(mut stdin) = mailer.stdin.take() {
            stdin.write_all(message).map_err(text)?;
        }
        mailer.wait().map(drop).map_err(text)
    }
}

#[test]
fn long_messages_are_split_at_blanks() {
    let show = |text: &[u8], limit| -> Vec<String> {
        let parts = parts(b"ua", text, limit).into_iter();
        parts.map(|part| String::from_utf8(part).unwrap()).collect()
    };
    assert_eq!(show(b"one two", 0), ["      ua : one two"]);
    assert_eq!(show(b"one two", 18), ["      ua : one two"]);
    // The original's parts for a limit of 960 bytes, and how it goes on.
    let words: Vec<_> = (0..250).map(|n| format!("word{n:04}")).collect();
    let text = format!("PWD=/ ; USER=root ; COMMAND=/bin/true {}", words.join(" "));
    let parts = show(text.as_bytes(), 960);
    assert_eq!(
        parts.iter().map(String::len).collect::<Vec<_>>(),
        [957, 957, 444]
    );
    assert!(parts[0].ends_with(" word0100"));
    assert!(parts[1].starts_with("      ua : (command continued) word0101 "));
    // A word without room for it is cut, and nothing is lost.
    let parts = show(&[b"a ".as_slice(), &[b'b'; 40]].concat(), 47);
    assert_eq!(parts.len(), 4);
    assert_eq!(
        parts
            .iter()
            .map(|part| part.matches('b').count())
            .sum::<usize>(),
        40
    );
}
