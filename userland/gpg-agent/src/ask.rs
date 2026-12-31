//! Questions to the user, which a program of its own asks: the agent has no terminal. It speaks the
//! protocol of the manual of pinentry. One question is on the screen at a time, and one goes away
//! when the program that it was for does.
use crate::{limits, Agent, Result};
use bu_assuan::{
    fault::{self, Fault, AGENT, ASSUAN},
    place::{program, AGENT as SOCKET},
    talk::Talk,
    wire::escaped,
    Client as Asked,
};
use bu_secret::Secret;
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    collections::BTreeMap,
    env,
    io::{self, ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::PoisonError,
};

/// The variables that say where a question can be asked.
pub const NAMES: [&str; 14] = [
    "GPG_TTY",
    "TERM",
    "DISPLAY",
    "XAUTHORITY",
    "XMODIFIERS",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "QT_QPA_PLATFORM",
    "GTK_IM_MODULE",
    "DBUS_SESSION_BUS_ADDRESS",
    "QT_IM_MODULE",
    "INSIDE_EMACS",
    "PINENTRY_USER_DATA",
    "PINENTRY_GEOM_HINT",
];
/// The terminal and the desktop of a program.
#[derive(Clone, Default)]
pub struct Front {
    pub names: BTreeMap<&'static str, String>,
    pub ctype: String,
    pub messages: String,
}
impl Front {
    /// Those of whoever started the agent.
    pub fn here() -> Self {
        let get = |name: &'static str| Some((name, env::var(name).ok()?));
        let own = |name: &str| env::var(name).ok().filter(|own| !own.is_empty());
        let locale = |name: &str| own("LC_ALL").or_else(|| own(name)).or_else(|| own("LANG"));
        Self {
            names: NAMES.into_iter().filter_map(get).collect(),
            ctype: locale("LC_CTYPE").unwrap_or_default(),
            messages: locale("LC_MESSAGES").unwrap_or_default(),
        }
    }
    /// Give a variable another value, or none. False for one that has nothing to do with this.
    pub fn set(&mut self, name: &str, value: Option<String>) -> bool {
        let Some(name) = NAMES.into_iter().find(|own| *own == name) else {
            return false;
        };
        match value {
            Some(own) => drop(self.names.insert(name, own)),
            None => drop(self.names.remove(name)),
        }
        true
    }
}
/// How often the user may be wrong.
const TRIES: usize = 3;

/// What stands in for the user where nobody is to be asked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ask,
    Cancel,
    Error,
    /// The program that needs the passphrase has it.
    Loopback,
}
pub type Line = Talk<Box<dyn Read + Send>, Box<dyn Write + Send>>;
/// The program that something is done for.
pub struct Client {
    /// Commands come here. ssh sends none.
    pub talk: Option<Line>,
    /// This tells when it is gone.
    pub socket: Option<UnixStream>,
    pub front: Front,
    pub mode: Mode,
    /// It wants to know when a question is on the screen.
    pub notify: bool,
    /// It came through a socket for programs elsewhere.
    pub far: bool,
}

/// What a new passphrase is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    Key,
    /// Without one, nothing would hide the message.
    Message,
    /// A program asked for one, and says nothing more.
    Other,
}
#[derive(Clone, Copy, Default)]
pub struct Question<'a> {
    pub about: &'a str,
    pub prompt: &'a str,
    pub error: &'a str,
    /// Under what name another program may remember the answer.
    pub item: Option<(char, &'a str)>,
    /// The answer is typed twice.
    pub twice: bool,
    pub ok: &'a str,
    pub cancel: &'a str,
    /// A no that is not the same as a way out.
    pub no: &'a str,
}

/// What the program says, for as long as whoever needs it is there.
struct Watched {
    from: ChildStdout,
    asker: Option<UnixStream>,
}
impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(asker) = &self.asker {
            let mut ready = [
                Ready::new(self.from.as_fd(), true, false),
                Ready::new(asker.as_fd(), false, false),
            ];
            loop {
                match wait_ready(&mut ready, None) {
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                    Ok(_) if ready[0].ready => break,
                    Ok(_) if ready[1].ready => return Err(ErrorKind::BrokenPipe.into()),
                    Ok(_) => {}
                }
            }
        }
        self.from.read(buf)
    }
}
/// A program that is waited for.
struct Started(Child);
impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.wait();
    }
}
struct Pin {
    to: Asked<Watched, ChildStdin>,
    /// Behind `to`, so that its input has ended before it is waited for: not every program ends at BYE.
    child: Started,
}
impl Drop for Pin {
    fn drop(&mut self) {
        // One that is left alone has a question on the screen still.
        if self.to.ask("BYE").is_err() {
            let _ = self.child.0.kill();
        }
    }
}
/// A text that fits into a line behind a command.
fn fitting(text: &str) -> String {
    let mut own = escaped(text.as_bytes(), false);
    if own.len() > 960 {
        let mut end = 960;
        while !own.is_char_boundary(end) {
            end -= 1;
        }
        // Not in the middle of what stands for one byte.
        if let Some(at) = own[..end].rfind('%').filter(|at| at + 3 > end) {
            end = at;
        }
        own.truncate(end);
    }
    own
}
impl Pin {
    fn set(&mut self, word: &str, text: &str) -> Result<()> {
        match text {
            "" => Ok(()),
            _ => self.to.ask(format!("{word} {}", fitting(text))).map(drop),
        }
    }
    /// What some programs of this kind do not know.
    fn may(&mut self, line: &str) {
        let _ = self.to.ask(line);
    }
    fn info(&mut self, what: &str) -> String {
        let own = self.to.ask(format!("GETINFO {what}"));
        let own = own.map(|own| String::from_utf8_lossy(&own.data).into_owned());
        own.unwrap_or_default()
    }
}

impl Agent {
    /// Start the program that asks, and tell the one that needs the answer.
    fn pinentry(&self, client: &mut Client) -> Result<Pin> {
        let set = self.settings();
        let none = || Fault::new(AGENT, fault::NO_PINENTRY);
        if set.has("batch") {
            return Err(none());
        }
        let named = set.text("pinentry-program").map(Into::into);
        let path = named.or_else(|| program("pinentry"));
        let path = path.ok_or_else(none)?;
        let mut command = Command::new(&path);
        for name in NAMES {
            command.env_remove(name);
        }
        let mut front = client.front.clone();
        let start = self.front.lock().unwrap_or_else(PoisonError::into_inner);
        if set.has("keep-tty") {
            for name in ["GPG_TTY", "TERM"] {
                front.set(name, start.names.get(name).cloned());
            }
        }
        if set.has("keep-display") {
            front.set("DISPLAY", start.names.get("DISPLAY").cloned());
        }
        drop(start);
        command.envs(&front.names);
        if let Some(own) = front.names.get("DISPLAY") {
            command.args(["--display", own]);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().map_err(|e| {
            let why = bu_diag::file_error(&e);
            self.log(format_args!("can't start '{}': {why}", path.display()));
            none()
        })?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(none());
        };
        let asker = client.socket.as_ref().and_then(|own| own.try_clone().ok());
        let to = Asked::new(Watched { from, asker }, to);
        let to = match to {
            Ok(own) => own,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                self.log(format_args!("'{}' does not answer: {e}", path.display()));
                return Err(none());
            }
        };
        let child = Started(child);
        let mut pin = Pin { to, child };
        pin.may(if set.switch("grab", "no-grab", false) {
            "OPTION grab"
        } else {
            "OPTION no-grab"
        });
        let of = |name: &str| front.names.get(name).cloned().unwrap_or_default();
        let settings = [
            ("ttyname", of("GPG_TTY")),
            ("ttytype", of("TERM")),
            ("lc-ctype", front.ctype.clone()),
            ("lc-messages", front.messages.clone()),
        ];
        for (name, value) in settings.iter().filter(|own| !own.1.is_empty()) {
            pin.may(&format!("OPTION {name}={value}"));
        }
        if !set.has("no-allow-external-cache") {
            pin.may("OPTION allow-external-password-cache");
        }
        if set.has("allow-emacs-pinentry") {
            pin.may("OPTION allow-emacs-prompt");
        }
        for own in [
            "default-ok=_OK",
            "default-cancel=_Cancel",
            "default-yes=_Yes",
            "default-no=_No",
            "default-prompt=PIN:",
            "default-pwmngr=_Save in password manager",
            "default-cf-visi=Show the passphrase on the screen?",
            "default-tt-visi=Show the passphrase",
            "default-tt-hide=Hide the passphrase",
            "default-capshint=Caps Lock is on",
        ] {
            pin.may(&format!("OPTION {own}"));
        }
        let touched = match set.text("pinentry-touch-file") {
            Some(own) => own.to_string_lossy().into_owned(),
            None => self.sockets.path(SOCKET).to_string_lossy().into_owned(),
        };
        if touched != "/dev/null" {
            pin.may(&format!("OPTION touch-file={touched}"));
        }
        if let Some(own) = set.text("pinentry-invisible-char") {
            pin.may(&format!("OPTION invisible-char={}", own.to_string_lossy()));
        }
        if set.has("pinentry-formatted-passphrase") {
            pin.may("OPTION formatted-passphrase");
        }
        let time = set.number("pinentry-timeout", 0);
        if time > 0 {
            pin.may(&format!("SETTIMEOUT {time}"));
        }
        if client.notify {
            let [flavor, version, place] =
                ["flavor", "version", "ttyinfo"].map(|own| pin.info(own));
            let id = pin.child.0.id();
            if let Some(talk) = &mut client.talk {
                let line = format!("PINENTRY_LAUNCHED {id} {flavor} {version} {place}");
                // It is only told, so a client that does not know this may say so.
                match talk.inquire(line.trim_end(), 100) {
                    Err(e) if e.code & 0xffff == fault::READ => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(pin)
    }
    /// A mode in which nobody is asked.
    fn answered(mode: Mode) -> Result<()> {
        match mode {
            Mode::Cancel => Err(Fault::new(AGENT, fault::CANCELLED)),
            Mode::Error => Err(Fault::new(AGENT, fault::NO_PINENTRY)),
            Mode::Ask | Mode::Loopback => Ok(()),
        }
    }
    /// The program that is asked for its passphrase in place of the user.
    pub fn loopback(client: &mut Client, what: &str) -> Result<Secret> {
        let none = || Fault::new(AGENT, fault::NO_PINENTRY);
        let talk = client.talk.as_mut().ok_or_else(none)?;
        let gone = |_| Fault::new(AGENT, fault::WRITE);
        talk.status("INQUIRE_MAXLEN", "255").map_err(gone)?;
        let mut own = talk.inquire(what, 255)?;
        // A text ends where C has its end.
        if let Some(end) = own.iter().position(|b| *b == 0) {
            bu_sys::wipe(&mut own.0[end..]);
            own.0.truncate(end);
        }
        Ok(own)
    }
    /// Ask for a passphrase.
    pub fn word(&self, client: &mut Client, own: &Question<'_>) -> Result<Secret> {
        let done = self.right_word(client, own, &|_| Ok(Some(())))?;
        Ok(done.1)
    }
    /// Ask for the passphrase that opens something, until it does, or the user was wrong too often.
    pub fn right_word<T>(
        &self,
        client: &mut Client,
        own: &Question<'_>,
        opens: &dyn Fn(&[u8]) -> Result<Option<T>>,
    ) -> Result<(T, Secret)> {
        Self::answered(client.mode)?;
        let wrong = Fault::new(AGENT, fault::BAD_WORD);
        if client.mode == Mode::Loopback {
            // A program would say the same again.
            let word = Self::loopback(client, "PASSPHRASE")?;
            return Ok((opens(&word)?.ok_or(wrong)?, word));
        }
        let _screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pin = self.pinentry(client)?;
        match own.item {
            Some((kind, name)) => pin.may(&format!("SETKEYINFO {kind}/{name}")),
            None => pin.may("SETKEYINFO --clear"),
        }
        pin.set("SETDESC", own.about)?;
        let prompt = if own.prompt.is_empty() {
            "Passphrase:"
        } else {
            own.prompt
        };
        pin.set("SETPROMPT", prompt)?;
        pin.set("SETERROR", own.error)?;
        for turn in 2.. {
            let word = self.typed(&mut pin, own.twice, prompt)?;
            if let Some(own) = opens(&word)? {
                return Ok((own, word));
            }
            if turn > TRIES {
                break;
            }
            pin.set(
                "SETERROR",
                &format!("Bad Passphrase (try {turn} of {TRIES})"),
            )?;
        }
        Err(wrong)
    }
    fn typed(&self, pin: &mut Pin, twice: bool, prompt: &str) -> Result<Secret> {
        const DIFFERS: &str = "does not match - try again";
        loop {
            if twice {
                pin.may(&format!("SETREPEATERROR {DIFFERS}"));
                pin.may("SETREPEATOK Passphrases match.");
                pin.may("SETREPEAT Repeat:");
            }
            let mut repeated = false;
            let first = pin.to.talk("GETPIN", &mut |own| {
                if let bu_assuan::client::Heard::Status("PIN_REPEATED", _) = own {
                    repeated = true;
                }
                Ok(bu_assuan::client::Reply::Nothing)
            });
            let first = self.told(first)?;
            if !twice || repeated || first.is_empty() {
                return Ok(first);
            }
            // It knows nothing of a second time.
            pin.set("SETPROMPT", "Repeat:")?;
            let second = pin.to.ask("GETPIN");
            if self.told(second)?[..] == first[..] {
                return Ok(first);
            }
            pin.set("SETPROMPT", prompt)?;
            pin.set("SETERROR", DIFFERS)?;
        }
    }
    /// What the program gave, or why it gave nothing.
    fn told(&self, own: Result<bu_assuan::client::Answer>) -> Result<Secret> {
        match own {
            Ok(own) => Ok(own.data),
            // It is this side that went away, or the program broke.
            Err(e) if e.code >> 24 == ASSUAN => {
                self.log(format_args!("the question got no answer: {e}"));
                Err(Fault::new(AGENT, fault::CANCELLED))
            }
            Err(e) => Err(e),
        }
    }
    /// Ask for a yes.
    pub fn agrees(&self, client: &mut Client, own: &Question<'_>) -> Result<()> {
        Self::answered(client.mode)?;
        if client.mode == Mode::Loopback {
            // The program that has the passphrases asks its user itself.
            let none = || Fault::new(AGENT, fault::NO_PINENTRY);
            let talk = client.talk.as_mut().ok_or_else(none)?;
            let gone = |_| Fault::new(AGENT, fault::WRITE);
            for (word, text) in [
                ("SETDESC", own.about),
                ("SETOK", own.ok),
                (
                    "SETNOTOK",
                    if own.no.is_empty() {
                        own.cancel
                    } else {
                        own.no
                    },
                ),
            ] {
                if !text.is_empty() {
                    talk.status(word, &fitting(text)).map_err(gone)?;
                }
            }
            return talk.inquire("CONFIRM 1", 100).map(drop);
        }
        let _screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pin = self.pinentry(client)?;
        pin.set("SETDESC", own.about)?;
        pin.set("SETOK", own.ok)?;
        pin.set("SETCANCEL", own.cancel)?;
        pin.set("SETNOTOK", own.no)?;
        let done = pin.to.ask("CONFIRM");
        self.told(done).map(drop)
    }
    /// Another program that remembers passphrases is to forget one.
    pub fn forgets(&self, client: &mut Client, item: (char, &str)) {
        if client.mode != Mode::Ask || self.settings().has("no-allow-external-cache") {
            return;
        }
        let _screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(mut pin) = self.pinentry(client) {
            pin.may(&format!("CLEARPASSPHRASE {}/{}", item.0, item.1));
        }
    }
    /// Ask for a new passphrase, twice, until there is one that the settings allow, or that the user
    /// wants all the same. An empty one is for no protection, where that can be.
    pub fn new_word(
        &self,
        client: &mut Client,
        question: &Question<'_>,
        use_: Use,
    ) -> Result<Secret> {
        if client.mode == Mode::Loopback {
            // A program that has it knows best, and types nothing.
            let what = match use_ {
                Use::Key => "NEW_PASSPHRASE",
                _ => "PASSPHRASE",
            };
            return Self::loopback(client, what);
        }
        let mut error = question.error.to_owned();
        loop {
            let question = Question {
                error: &error,
                twice: true,
                ..*question
            };
            let own = self.word(client, &question)?;
            match self.refused(client, &own, use_)? {
                Some(why) => error = why,
                None => return Ok(own),
            }
        }
    }
    /// Why a new passphrase does not do, or None where the settings or the user take it. A user who
    /// wants to type another one knows why.
    fn refused(&self, client: &mut Client, word: &[u8], use_: Use) -> Result<Option<String>> {
        let set = self.settings();
        let strict = set.has("enforce-passphrase-constraints");
        if word.is_empty() && (strict || use_ == Use::Message) {
            let own = "You have not entered a passphrase.\nAn empty passphrase is not allowed.";
            return Ok(Some(own.into()));
        }
        let wrong = limits::wrong(&set, word, use_ == Use::Message);
        if wrong.is_empty() {
            return Ok(None);
        }
        let about = match word.is_empty() {
            true => {
                "You have not entered a passphrase.\n\nWhoever gets a copy of the file can use the \
                 key then."
                    .to_owned()
            }
            false => format!(
                "Warning: You have entered an insecure passphrase.\n\n{}",
                wrong.join("\n")
            ),
        };
        if strict {
            return Ok(Some(about));
        }
        let question = Question {
            about: &about,
            ok: match word.is_empty() {
                true => "Yes, protection is not needed",
                false => "Take this one anyway",
            },
            cancel: "Enter new passphrase",
            ..Question::default()
        };
        match self.agrees(client, &question) {
            Ok(()) => Ok(None),
            // The other button is one of these two.
            Err(e) if [fault::CANCELLED, fault::NOT_CONFIRMED].contains(&e.kind()) => {
                Ok(Some(String::new()))
            }
            Err(e) => Err(e),
        }
    }
}

#[test]
fn a_long_text_fits() {
    let own = fitting(&"%".repeat(999));
    assert!(own.len() <= 960 && own.ends_with("%25") && own.len() % 3 == 0);
    let own = fitting(&"\u{e4}".repeat(999));
    assert!(own.len() <= 960 && own.ends_with('\u{e4}'));
}
