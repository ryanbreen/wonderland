//! Why a command stopped. The kind of a failure gives the exit status, and its
//! words are for the reader only, so new words never change a status.
use bu_diag::program;
use bu_messages::{raw, text, Form, Message, Part};
use std::{
    cell::Cell,
    fmt::{self, Display},
};

/// A message that the name of the command belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Words {
    text: Message,
    /// Where the name goes. The originals' messages begin with `%s: `, and a language can have it in
    /// another place or a space before the colon. Nothing for `NAME: text`.
    name: Option<usize>,
}

/// `tr!` for a message of the originals that begins with the name of the command, whose place it keeps.
macro_rules! named {
    ($message:literal $(, $part:expr)* $(,)?) => {{
        let name = $crate::failure::Name::default();
        let text = bu_messages::tr!($message, name $(, $part)*);
        $crate::failure::Words::new(text, &name)
    }};
}
pub(crate) use named;

/// The part that stands for the name of the command, and notes where that is.
#[derive(Default)]
pub(crate) struct Name(Cell<usize>);
impl Part for Name {
    fn put(&self, out: &mut Message, _: Form) {
        self.0.set(out.len());
    }
}
impl Words {
    pub(crate) fn new(text: Message, name: &Name) -> Self {
        match (name.0.get(), text.strip_prefix(": ")) {
            (0, Some(text)) => text.into(),
            (at, _) => Self { text, name: Some(at) },
        }
    }
    /// The whole line.
    pub(crate) fn line(&self, tool: &str) -> Message {
        match self.name {
            Some(at) => self.text.with_part(at, program(tool)) + "\n",
            None => text!("%s: %s\n", program(tool), self.text),
        }
    }
}
/// Without the name.
impl Part for Words {
    fn put(&self, out: &mut Message, form: Form) {
        self.text.put(out, form);
    }
}
impl From<Message> for Words {
    fn from(text: Message) -> Self {
        Self { text, name: None }
    }
}
impl From<String> for Words {
    fn from(text: String) -> Self {
        // A whole message of a command that speaks English.
        raw(text).into()
    }
}
impl From<&'static str> for Words {
    fn from(text: &'static str) -> Self {
        Message::from(text).into()
    }
}

pub(crate) type Result<T, E = Failure> = std::result::Result<T, E>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Anything without a status of its own.
    Other,
    /// An option that the command does not have, or one without its value.
    Option,
    /// Options or operands that do not go together, or a wrong number of them.
    Combination,
    /// Another number of names than the command takes, which its usage tells.
    Names,
    /// A value that an option, or a field of an account, cannot have.
    Value,
    /// A name that a new account cannot have.
    Login,
    /// The user or the group does not exist, or is not where it is looked for.
    Missing,
    /// The user or the group exists.
    Exists,
    /// The user or group ID is taken.
    IdTaken,
    /// The account or the group is in use.
    InUse,
    /// More than one record of a group has the name.
    Twin,
    /// A new member of a group does not exist.
    Member,
    /// The databases changed, and some files of the account did not.
    Files,
    /// Another program has the lock of this database.
    Busy(&'static str),
    /// The input ended before an answer.
    Ended,
    /// Nobody here can check the password that is stored.
    Unchecked,
    /// The status that the manual of the one command concerned gives.
    Status(u8),
}
/// The answer to a caller who is not root, with the status of a lock not taken: that is
/// where the original finds out.
pub(crate) fn denied(tool: &str) -> Failure {
    let kind = match tool {
        "groupadd" | "groupdel" | "groupmod" => Kind::Busy("group"),
        "pwconv" | "pwunconv" | "grpconv" | "grpunconv" | "vipw" | "vigr" => Kind::Status(5),
        _ => Kind::Other,
    };
    kind.with(named!("%s: Permission denied."))
}
impl Kind {
    pub(crate) fn with(self, text: impl Into<Words>) -> Failure {
        Failure {
            kind: self,
            text: text.into(),
            whole: false,
            then: None,
        }
    }
    /// The status of a command that stopped with this kind of failure.
    pub(crate) fn status(self, tool: &str) -> u8 {
        use Kind::*;
        match (tool, self) {
            (_, Status(status)) => status,
            // deluser, addgroup, and delgroup give every status of their own,
            // and 82 for a refusal by what they share with userdel.
            ("addgroup" | "delgroup" | "deluser", _) => super::commands::deluser::FAILED,
            // The manuals of these have no other status for a failure.
            ("lslogins" | "newgrp" | "newusers" | "sg", _) => 1,
            ("pwck" | "grpck", Option | Combination) => 1,
            ("pwck" | "grpck", Busy(_)) => 4,
            // The files have an entry that is wrong.
            ("pwck" | "grpck", _) => 2,
            ("adduser", Option | Combination) => 51,
            ("chage", Value) => 2,
            ("passwd", Option | Value) => 6,
            ("passwd" | "pwconv" | "pwunconv" | "grpconv" | "grpunconv", Busy(_)) => 5,
            ("groupadd" | "groupdel" | "groupmod", Busy(_)) => 10,
            ("useradd" | "userdel" | "usermod", Busy("group" | "gshadow")) => 10,
            ("useradd" | "userdel" | "usermod" | "groupdel" | "groupmod", Twin) => 10,
            ("useradd" | "userdel" | "usermod", Busy("subuid")) => 16,
            ("useradd" | "userdel" | "usermod", Busy("subgid")) => 18,
            ("chage" | "chfn" | "chsh" | "passwd", Missing) => 1,
            ("gpasswd", Missing) => 3,
            ("useradd", Login) => 19,
            (_, Option | Combination | Names) => 2,
            (_, Value | Login) => 3,
            (_, IdTaken) => 4,
            (_, Missing) => 6,
            (_, InUse) => 8,
            (_, Exists) => 9,
            (_, Member) => 10,
            (_, Files) => 12,
            (_, Other | Twin | Busy(_) | Ended | Unchecked) => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub kind: Kind,
    text: Words,
    /// The text is a complete report, which adduser(8) gives without its name.
    whole: bool,
    /// A second line of the report.
    then: Option<Words>,
}
impl Failure {
    /// adduser(8)'s own text, such as "fatal: The user `ann' does not exist."
    pub(crate) fn whole(status: u8, text: impl Into<Words>) -> Self {
        Failure {
            whole: true,
            ..Kind::Status(status).with(text)
        }
    }
    /// The same words for a failure of another kind.
    pub(crate) fn turned(self, kind: Kind) -> Self {
        kind.with(self.text)
    }
    /// The same failure in other words.
    pub(crate) fn said(mut self, words: impl FnOnce(&Message) -> Words) -> Self {
        self.text = words(&self.text.text);
        self
    }
    /// The same with a second line.
    pub(crate) fn and(mut self, line: impl Into<Words>) -> Self {
        self.then = Some(line.into());
        self
    }
    /// Report the failure of `tool`. One without words has been reported.
    pub(crate) fn report(&self, tool: &str) {
        if self.whole {
            text!("%s\n", self).tell();
        } else if !self.text.text.is_empty() {
            self.text.line(tool).tell();
        }
        if let Some(line) = &self.then {
            line.line(tool).tell();
        }
    }
}
/// For the commands that do not speak the user's language.
impl Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text.text.lossy())
    }
}
impl Part for Failure {
    fn put(&self, out: &mut Message, form: Form) {
        self.text.put(out, form);
    }
}
impl<W: Into<Words>> From<W> for Failure {
    fn from(text: W) -> Self {
        Kind::Other.with(text)
    }
}
impl From<bu_accounts::journal::Unopened> for Failure {
    fn from(why: bu_accounts::journal::Unopened) -> Self {
        use bu_accounts::journal::Unopened;
        match why {
            Unopened::Busy { database, path, why } => Failure {
                then: Some(named!("%s: cannot lock %s; try again later.", bu_accounts::shown_path(&path))),
                ..Kind::Busy(database).with(why)
            },
            Unopened::Failed(why) => why.into(),
        }
    }
}
impl From<Failure> for Message {
    fn from(why: Failure) -> Self {
        why.text.text
    }
}
