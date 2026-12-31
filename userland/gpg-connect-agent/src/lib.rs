//! gpg-connect-agent(1): sends commands to the agent, or to another server with its protocol, and
//! shows the answers.
#![forbid(unsafe_code)]

mod lines;
mod session;
mod words;

use bu_assuan::{
    place::{self, Home, Server as Kind, Step},
    wire,
};
use bu_diag::file_error;
use bu_pgp::{
    options::{command, flag, parse_into, value, Known},
    say::{shown, Console},
};
use bu_sys::shell::{set_limit, Limit};
use lines::Lines;
use session::{Server, Session, Show};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStringExt, net::UnixStream},
    },
    path::Path,
    process::{Command, ExitCode, Stdio},
};

const TABLE: &[Known] = &[
    flag("verbose").or('v'),
    flag("quiet").or('q'),
    flag("hex"),
    flag("decode"),
    flag("dirmngr"),
    flag("keyboxd"),
    value("raw-socket").or('S'),
    value("tcp-socket").or('T'),
    flag("exec").or('E'),
    flag("no-ext-connect"),
    value("run").or('r'),
    flag("subst").or('s'),
    flag("no-autostart"),
    flag("no-verbose"),
    flag("no-history"),
    value("homedir"),
    value("agent-program"),
    value("dirmngr-program"),
    value("keyboxd-program"),
    value("chuid"),
    flag("unbuffered").or('u'),
    command("help").or('h'),
    command("version"),
    command("warranty"),
    command("dump-options"),
];

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let con = Console::new("gpg-connect-agent");
    // What goes through here can be a passphrase.
    let _ = set_limit(Limit::Core, [Some(0); 2]);
    match run(&con, args.skip(1)) {
        Ok(()) if con.is_lost() => ExitCode::from(2),
        Ok(()) => ExitCode::SUCCESS,
        Err((why, code)) => {
            con.flush();
            if !why.is_empty() {
                con.log(why);
            }
            ExitCode::from(code)
        }
    }
}

fn run(con: &Console, args: impl Iterator<Item = OsString>) -> Result<(), (String, u8)> {
    let mut given = Vec::new();
    let operands = parse_into(TABLE, args, &mut given).map_err(|why| (why, 2))?;
    for own in &given {
        match own.name {
            "help" => con.out(include_str!("help.txt")),
            "version" => {
                con.line(bu_diag::version_line(con.name, env!("CARGO_PKG_VERSION")));
            }
            "warranty" => con.out(bu_diag::LICENSE),
            "dump-options" => TABLE
                .iter()
                .for_each(|own| con.line(format!("--{}", own.name))),
            "verbose" => con.verbose.set(con.verbose.get().saturating_add(1)),
            "no-verbose" => con.verbose.set(0),
            "quiet" => con.quiet.set(true),
            _ => continue,
        }
        if TABLE
            .iter()
            .any(|one| one.name == own.name && one.is_command)
        {
            con.flush();
            return Ok(());
        }
    }
    let has = |name: &str| given.iter().any(|own| own.name == name);
    let text = |name: &str| {
        let mut all = given.iter().rev();
        all.find(|own| own.name == name).map(|own| &*own.value)
    };
    if let Some(user) = text("chuid") {
        place::become_user(user).map_err(|why| (why, 1))?;
    }
    let home = Home::find(text("homedir"));
    let is_run = has("exec");
    if is_run && operands.is_empty() {
        let why = "option \"--exec\" requires a program and optional arguments";
        return Err((why.into(), 1));
    }
    for name in ["raw-socket", "tcp-socket"] {
        if is_run && has(name) {
            con.info(format_args!(
                "option \"--{name}\" ignored due to \"--exec\""
            ));
        }
    }
    let mut child = None;
    let mut is_agent = false;
    let server = if is_run {
        let (own, started) = started(&operands, has("no-ext-connect"))?;
        child = Some(started);
        own
    } else if let Some(name) = text("raw-socket") {
        let own = UnixStream::connect(name).map_err(|e| {
            let name = shown(name.as_encoded_bytes());
            let why = file_error(&e);
            (format!("can't connect to socket '{name}': {why}"), 1)
        })?;
        con.verbose(format_args!(
            "connection to socket '{}' established",
            shown(name.as_encoded_bytes())
        ));
        socket(own)?
    } else if let Some(name) = text("tcp-socket") {
        far(name)?
    } else {
        let (kind, program) = match (has("dirmngr"), has("keyboxd")) {
            (true, _) => (&place::DIRMNGR, "dirmngr-program"),
            (_, true) => (&place::KEYBOXD, "keyboxd-program"),
            _ => (&place::GPG_AGENT, "agent-program"),
        };
        let starts = (!has("no-autostart")).then(|| text(program).map(Path::new));
        match known(con, &home, kind, starts)? {
            Some(own) => {
                is_agent = kind.socket == place::AGENT;
                own
            }
            None => return Ok(()),
        }
    };
    let show = Show {
        hex: has("hex"),
        decode: has("decode"),
        words: has("subst"),
    };
    let mut session = Session::new(con, server, home.path.as_os_str(), show);
    hello(&mut session)?;
    if is_agent {
        session.greet(&place::surroundings(&|_| None));
    }
    let history = home.path.join(".gpg-connect_history");
    session.read(Lines::input((!has("no-history")).then_some(history)));
    if !is_run {
        let all = operands.into_iter().map(OsString::into_vec);
        session.read(Lines::words(all.collect()));
    }
    if let Some(name) = text("run") {
        let own = File::open(name).map_err(|e| {
            let name = shown(name.as_encoded_bytes());
            let why = file_error(&e);
            (format!("cannot open run file '{name}': {why}"), 1)
        })?;
        session.read(Lines::file(own));
    }
    let done = session.run();
    con.verbose("closing connection to agent");
    drop(session);
    if let Some(mut own) = child {
        let _ = own.wait();
    }
    done.map_err(|e| match e.kind() {
        // Shells say so of a program that the interrupt key ended.
        ErrorKind::Interrupted => (String::new(), 130),
        _ => (format!("error reading a line: {}", file_error(&e)), 1),
    })
}
fn failed(why: String) -> (String, u8) {
    (format!("can't connect to the server: {why}"), 1)
}
/// Wait until the server is ready, and says so.
fn hello(session: &mut Session<'_>) -> Result<(), (String, u8)> {
    let first = loop {
        match session.server.lines.next() {
            Ok(Some(own)) if own.first() == Some(&b'#') => {}
            Ok(Some(own)) => break String::from_utf8_lossy(own).into_owned(),
            Ok(None) => return Err(failed("End of file".into())),
            Err(e) => return Err(failed(file_error(&e))),
        }
    };
    match first == "OK" || first.starts_with("OK ") {
        true => Ok(()),
        false => Err(failed(shown(first.as_bytes()))),
    }
}
fn socket(own: UnixStream) -> Result<Server, (String, u8)> {
    let two = || own.try_clone().map_err(|e| failed(file_error(&e)));
    Ok(Server {
        lines: wire::Lines::new(Box::new(two()?)),
        to: Box::new(two()?),
        socket: Some(own),
    })
}
/// A server at a port, here or elsewhere.
fn far(name: &OsStr) -> Result<Server, (String, u8)> {
    let shown = name.to_string_lossy();
    let own = TcpStream::connect(&*shown).map_err(|e| {
        let why = file_error(&e);
        (format!("can't connect to server '{shown}': {why}"), 1)
    })?;
    let to = own.try_clone().map_err(|e| failed(file_error(&e)))?;
    Ok(Server {
        lines: wire::Lines::new(Box::new(own)),
        to: Box::new(to),
        socket: None,
    })
}
/// One end of a connection with a program that we start. The program ends when we are gone.
struct End(UnixStream);
impl Write for End {
    fn write(&mut self, raw: &[u8]) -> std::io::Result<usize> {
        self.0.write(raw)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
impl Drop for End {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}
/// A program as a server on its standard input and output, which are one socket, or two pipes.
fn started(words: &[OsString], pipes: bool) -> Result<(Server, std::process::Child), (String, u8)> {
    let name = shown(words[0].as_encoded_bytes());
    let why = |e: std::io::Error| (format!("can't run '{name}': {}", file_error(&e)), 1);
    let mut command = Command::new(&words[0]);
    command.args(&words[1..]);
    if pipes {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(why)?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failed("no pipe".into()));
        };
        let server = Server {
            lines: wire::Lines::new(Box::new(from) as Box<dyn Read>),
            to: Box::new(to),
            socket: None,
        };
        return Ok((server, child));
    }
    let (own, theirs) = UnixStream::pair().map_err(why)?;
    let input = theirs.try_clone().map_err(why)?;
    command.stdin(OwnedFd::from(input));
    command.stdout(OwnedFd::from(theirs));
    let child = command.spawn().map_err(why)?;
    // Only the program has the other end now, so its end is seen.
    drop(command);
    let to = End(own.try_clone().map_err(why)?);
    let server = Server {
        to: Box::new(to),
        ..socket(own)?
    };
    Ok((server, child))
}
/// The agent of the home, or another of its servers. None where none runs and none may be started.
fn known(
    con: &Console,
    home: &Home,
    kind: &Kind,
    starts: Option<Option<&Path>>,
) -> Result<Option<Server>, (String, u8)> {
    let name = match kind.name {
        "keyboxd" => "keybox daemon",
        own => own,
    };
    let short = match kind.name {
        "gpg-agent" => "agent",
        own => own,
    };
    let tell = |own: Step<'_>| match own {
        Step::Starts(own) => {
            let own = shown(own.as_os_str().as_encoded_bytes());
            con.info(format_args!("no running {name} - starting '{own}'"));
        }
        Step::Waits(left) => {
            con.info(format_args!(
                "waiting for the {short} to come up ... ({left}s)"
            ));
        }
        Step::Connected => con.info(format_args!("connection to the {short} established")),
    };
    let own = match place::reach(home, kind, starts, &tell) {
        Ok(own) => own,
        Err(_) if starts.is_none() => {
            con.info(format_args!("no {name} running in this session"));
            return Ok(None);
        }
        Err(e) => {
            let why = e.text();
            return Err((format!("can't connect to the {name}: {why}"), 1));
        }
    };
    let server = socket(own)?;
    Ok(Some(server))
}
