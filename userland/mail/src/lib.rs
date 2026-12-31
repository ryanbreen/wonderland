//! mail(1): send messages through sendmail(8), and read the ones that came.
//!
//! The program has no right of its own. It opens mailboxes as the user who runs it, and
//! what is in a message reaches a terminal only as text.
#![forbid(unsafe_code)]
mod attach;
mod html;
mod input;
mod letter;
mod list;
mod mailbox;
mod mime;
mod run;
mod session;
mod settings;
mod store;
mod text;

use bu_opt::{Arg, Spec};
use letter::{Letter, Name};
use session::{read_settings, Fail, Session, Source, Then};
use settings::{Me, Settings};
use std::{ffi::OsString, io, process::ExitCode};

const NAME: &str = "mail";
const OPTIONS: &[Spec] = &[
    Spec::short_value("attach", 'A'),
    Spec::short_value("header", 'a'),
    Spec::short_value("bcc", 'b'),
    Spec::short_value("cc", 'c'),
    Spec::short_only("debug", 'd'),
    Spec::short_only("skipempty", 'E'),
    Spec::short_only("exists", 'e'),
    Spec::short_only("file", 'f'),
    Spec::short_only("headers", 'H'),
    Spec::short_only("interactive", 'I'),
    Spec::short_only("ignore", 'i'),
    Spec::short_only("noheader", 'N'),
    Spec::short_only("nothing", 'n'),
    Spec::short_value("from", 'r'),
    Spec::short_value("subject", 's'),
    Spec::short_value("user", 'u'),
    Spec::short_only("verbose", 'v'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const HELP: &str = "Usage: mail [-dEIinv] [-A FILE] [-a FIELD] [-b NAMES] [-c NAMES] [-r FROM] [-s SUBJECT] NAME...
       mail [-deHIiNnv] [-u USER]
       mail [-deHIiNnv] -f [FILE]
Send a message to NAMEs, or read the messages that came.

  -s SUBJECT   the subject
  -c NAMES     send copies to NAMES
  -b NAMES     send blind copies to NAMES
  -A FILE      attach FILE, and again for each other one
  -a FIELD     add a line \"NAME: VALUE\" to the header
  -r FROM      the sender's address
  -E           send nothing if the message is empty
  -v           show how the message is delivered
  -f           read FILE, or your mbox
  -u USER      read USER's mail
  -e           only tell with the status whether there is mail
  -H           only list the messages
  -N           do not list the messages first
  -I           work as with a terminal, also without one
  -i           ignore interrupts from the terminal
  -n           do not read /etc/mail.rc
  -d           show what would be sent, written, or run, and do none of it
  --help       show this help
  --version    show the version
";
const SYSTEM: &str = "/etc/mail.rc";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    // A command that does not read all of a message must not end the program.
    let _ = bu_sys::ignore_sigpipe();
    let diagnostics = bu_diag::Diagnostics(NAME);
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return diagnostics.usage_os(&e, 1),
    };
    let has = |name: &str| parsed.options.iter().any(|option| option.name == name);
    if has("help") {
        return diagnostics.help(HELP, 0);
    }
    if has("version") {
        return diagnostics.version(env!("CARGO_PKG_VERSION"), 0);
    }
    let values = |name: &'static str| {
        let all = parsed.options.iter().filter(move |option| option.name == name);
        all.filter_map(|option| option.value).map(std::ffi::OsStr::as_encoded_bytes)
    };
    let operands: Vec<_> = parsed.operands.iter().map(|name| name.as_encoded_bytes()).collect();
    let is_sending = !operands.is_empty() && !has("file");
    if !is_sending && ["subject", "cc", "bcc", "from", "header", "attach"].iter().any(|name| has(name)) {
        return diagnostics.error("You must specify to-addr recipients when using -s, -c, -b, or -r", 1);
    }
    if has("file") && operands.len() > 1 {
        return diagnostics.usage("only one file can be read", 1);
    }
    let extra: Vec<_> = values("header").map(text::unfolded).collect();
    if extra.iter().any(|field| text::name(field).is_none()) {
        return diagnostics.usage("-a takes a field, such as \"X-Loop: yes\"", 1);
    }
    let mut files = Vec::new();
    for path in values("attach") {
        match attach::Attachment::read(bu_sys::os_str(path).as_ref()) {
            Ok(file) => files.push(file),
            Err(e) => return diagnostics.error(bu_diag::labeled(text::shown(path), e), 1),
        }
    }
    let Some(me) = Me::new() else {
        return diagnostics.error(format!("user ID {} has no account", bu_sys::user_ids().0), 1);
    };
    let input = match input::Input::new(has("interactive")) {
        Ok(input) => input,
        Err(e) => return diagnostics.error(bu_diag::labeled("standard input", e), 1),
    };
    let mut session = Session::new(Settings::default(), me, input, is_sending);
    let done = settle(&mut session, &has).and_then(|()| {
        if let Some(from) = values("from").last() {
            session.settings.set(b"from", from);
        }
        if is_sending {
            let names = |name| values(name).map(Name::typed).collect();
            let letter = Letter {
                to: operands.iter().map(|name| Name::typed(name)).collect(),
                cc: names("cc"),
                bcc: names("bcc"),
                subject: values("subject").last().map(<[u8]>::to_vec),
                extra,
                files,
                ..Letter::default()
            };
            return session.write(letter, false).map(|()| end(&session));
        }
        let file = has("file").then(|| operands.first().copied().unwrap_or(b"&"));
        read(&mut session, file, values("user").last(), has("exists"), has("headers"))
    });
    match done {
        Ok(status) => status,
        // `mail | head` has seen enough. The mailbox is as it was.
        Err(Fail::Output(e)) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
        Err(Fail::Output(e)) => diagnostics.error(bu_diag::labeled("standard output", e), 1),
        Err(fail) => {
            let _ = session.report(fail);
            ExitCode::FAILURE
        }
    }
}

fn end(session: &Session) -> ExitCode {
    if session.has_failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Read the settings of the system and of the user, and then those of the options.
fn settle(session: &mut Session, has: &dyn Fn(&str) -> bool) -> Result<(), Fail> {
    if !has("nothing") {
        match read_settings(session, SYSTEM.as_ref()) {
            Ok(true) => (),
            Ok(false) => {
                session.commands(settings::COMMON.as_bytes(), Source::Start)?;
            }
            Err(e) => session.report(e)?,
        }
    }
    let own = std::env::var_os("MAILRC").filter(|path| !path.is_empty());
    let own = own.unwrap_or_else(|| session.me.home.join(".mailrc").into());
    // An error in it is told, and what came before it counts.
    if let Err(e) = read_settings(session, &own) {
        session.report(e)?;
    }
    for name in ["debug", "skipempty", "ignore", "noheader", "verbose"] {
        if has(name) {
            session.settings.set(name.as_bytes(), b"");
        }
    }
    if session.settings.has("debug") {
        let line = format!("user = {}, homedir = {}", text::shown(&session.me.name), session.me.home.display());
        session.report(Fail::Say(line))?;
    }
    Ok(())
}

fn read(
    session: &mut Session,
    file: Option<&[u8]>,
    user: Option<&[u8]>,
    is_question: bool,
    is_list: bool,
) -> Result<ExitCode, Fail> {
    let opened = match file {
        Some(file) => session.find(file),
        None => session.incoming(user.unwrap_or(&session.me.name)),
    };
    if is_question {
        let has_mail = opened.is_ok_and(|mailbox| !mailbox.messages.is_empty());
        return Ok(if has_mail { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    let mailbox = opened?;
    let is_empty = mailbox.messages.is_empty();
    session.open(mailbox)?;
    if is_list {
        if !is_empty {
            session.list_all()?;
        }
        return Ok(end(session));
    }
    if !session.settings.has("quiet") {
        let line = format!("{}.  Type ? for help.", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")));
        session.report(Fail::Say(line))?;
    }
    session.banner()?;
    if !is_empty && !session.settings.has("noheader") {
        session.headers(None, 0)?;
    }
    if session.talk()? == Then::Quit {
        session.close()?;
    }
    Ok(end(session))
}
