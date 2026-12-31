//! gpgconf(1): tells other programs where gpg and its agent have their files and sockets, changes
//! their options, and starts and ends the agent.
#![forbid(unsafe_code)]

mod file;
mod parts;

use bu_assuan::{
    client::Client,
    place::{self, Home, Sockets},
};
use bu_diag::file_error;
use bu_pgp::{
    files::channel,
    options::{command, flag, parse, value, Given, Known},
    ring::replace,
    say::{now, shown, Console},
};
use file::{changed, changes, escaped, Change};
use parts::{present, Part, PARTS, RUNTIME};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

const TABLE: &[Known] = &[
    command("list-components"),
    command("check-programs"),
    command("list-options"),
    command("change-options"),
    command("check-options"),
    command("apply-defaults"),
    command("apply-profile"),
    command("list-dirs").or('L'),
    command("list-config"),
    command("check-config"),
    command("query-swdb"),
    command("reload").or('R'),
    command("launch"),
    command("kill").or('K'),
    command("create-socketdir"),
    command("remove-socketdir"),
    command("show-versions").or('V'),
    command("show-configs").or('X'),
    command("lock"),
    command("unlock"),
    command("help").or('h'),
    command("version"),
    command("warranty"),
    command("dump-options"),
    value("output").or('o'),
    flag("verbose").or('v'),
    flag("quiet").or('q'),
    flag("dry-run").or('n'),
    flag("runtime").or('r'),
    value("status-fd"),
    value("homedir"),
    flag("null").or('0'),
    flag("no-verbose"),
    flag("show-socket"),
    value("chuid"),
];
/// Why it ends, and how.
type Fault = (String, u8);
type Result<T> = std::result::Result<T, Fault>;

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let con = Console::new("gpgconf");
    let status = |own: std::result::Result<(), Fault>| {
        con.flush();
        let code = match own {
            Ok(()) if con.is_lost() => 2,
            Ok(()) => 0,
            Err((why, code)) => {
                match &why[..] {
                    "" => {}
                    "Component not found" => con.plain(why),
                    _ => con.log(why),
                }
                code
            }
        };
        match code {
            0 => con.status("SUCCESS"),
            code => con.status(format!("FAILURE - {code}")),
        }
        ExitCode::from(code)
    };
    match parse(TABLE, args.skip(1)) {
        Ok((given, operands)) => status(run(&con, &given, &operands)),
        Err(why) => status(Err((why, 2))),
    }
}

struct Conf<'a> {
    con: &'a Console,
    home: Home,
    /// Where results go, if not to standard output.
    output: Option<PathBuf>,
    zeros: bool,
    dry: bool,
    tells: bool,
}

fn run(con: &Console, given: &[Given], operands: &[OsString]) -> Result<()> {
    let has = |name: &str| given.iter().any(|own| own.name == name);
    let text = |name: &str| {
        let mut all = given.iter().rev();
        all.find(|own| own.name == name).map(|own| &*own.value)
    };
    con.quiet.set(has("quiet"));
    con.verbose.set(u8::from(has("verbose")));
    if let Some(own) = text("status-fd") {
        channel("status-fd", own, con).map_err(|why| (why, 2))?;
    }
    if let Some(user) = text("chuid") {
        place::become_user(user).map_err(|why| (why, 1))?;
    }
    let own = Conf {
        con,
        home: Home::find(text("homedir")),
        output: text("output").map(PathBuf::from),
        zeros: has("null"),
        dry: has("dry-run"),
        tells: has("runtime"),
    };
    let is_command = |own: &&Given| {
        TABLE
            .iter()
            .any(|one| one.name == own.name && one.is_command)
    };
    let command = given.iter().rev().find(is_command);
    let one = || match operands.first() {
        Some(own) => part(own),
        None => Err((
            "a command for a program needs its name, as in --kill gpg-agent".into(),
            2,
        )),
    };
    match command.map_or("list-components", |own| own.name) {
        "help" => con.out(include_str!("help.txt")),
        "version" => con.line(bu_diag::version_line(con.name, env!("CARGO_PKG_VERSION"))),
        "warranty" => con.out(bu_diag::LICENSE),
        "dump-options" => TABLE
            .iter()
            .for_each(|own| con.line(format!("--{}", own.name))),
        "list-dirs" => return own.folders(operands),
        "check-programs" => return own.checks(present()),
        "check-options" => return own.checks([one()?].into_iter()),
        "list-options" => return own.options(one()?),
        "change-options" => {
            let part = one()?;
            let mut text = Vec::new();
            let mut from = bu_sys::stdin().map_err(|e| (file_error(&e), 1))?;
            from.read_to_end(&mut text)
                .map_err(|e| (file_error(&e), 1))?;
            if part.rows.is_empty() {
                return Ok(());
            }
            let all = changes(part, &text).map_err(|why| (why, 1))?;
            own.change(part, &all)?;
            return own.checks([part].into_iter());
        }
        "apply-profile" => return own.profile(operands.first()),
        "kill" | "launch" | "reload" => {
            let command = command.map_or("", |own| own.name);
            let all = operands.first().is_none_or(|own| own == "all");
            if operands.is_empty() && command != "reload" {
                one()?;
            }
            if !all {
                return own.serve(command, one()?, true);
            }
            for part in present() {
                own.serve(command, part, false)?;
            }
        }
        "create-socketdir" => return own.make_folder(),
        "remove-socketdir" => {
            let home = own.home.path.clone();
            let own = Sockets::of(&own.home, false);
            // Never the home itself.
            if !own.flaws.no_base && own.wanted != home {
                gone(fs::remove_dir(&own.wanted), &own.wanted)?;
            } else {
                con.info("ignoring request to remove non /run/user socket dir");
            }
        }
        "show-versions" => {
            for part in PARTS
                .iter()
                .filter(|own| own.is_ours && own.path().is_file())
            {
                let own = Command::new(part.path()).arg("--version").output();
                let own = own.map(|own| own.stdout).unwrap_or_default();
                con.line(own.split(|b| *b == b'\n').next().unwrap_or_default());
            }
        }
        "show-configs" => return own.show(),
        "unlock" => {
            let Some(name) = operands.first() else {
                return Err(("--unlock needs a name".into(), 2));
            };
            let mut name = name.clone();
            name.push(".lock");
            let path = own.home.path.join(name);
            fs::remove_file(&path).map_err(|e| match e.kind() {
                ErrorKind::NotFound => ("no lock file found".into(), 1),
                _ => failed(&path, &e),
            })?;
        }
        // No answer can come for a package of other people.
        "query-swdb" => {
            let Some(name) = operands.first() else {
                return Err(("--query-swdb needs a name".into(), 2));
            };
            let version = match operands.get(1) {
                Some(own) => own.to_string_lossy().into_owned(),
                None if name == "gnupg" => env!("CARGO_PKG_VERSION").into(),
                None => String::new(),
            };
            let none = bu_assuan::fault::NO_FILE;
            let name = name.to_string_lossy();
            con.line(format!("{name}:{version}:-::{none}:::::::"));
        }
        "list-config" | "check-config" | "apply-defaults" => {
            let path = Path::new("/etc/gnupg/gpgconf.conf");
            if command.is_some_and(|own| own.name == "apply-defaults") && !path.exists() {
                return Ok(());
            }
            let name = path.display();
            return Err((
                format!("{name} is not read here: gpg and gpg-agent have files of their own"),
                1,
            ));
        }
        "lock" => {
            let why = "--lock is not here: gpg holds a lock only while it runs";
            return Err((why.into(), 1));
        }
        _ => {
            let mut out = Vec::new();
            for part in present() {
                out.extend(front(part, &part.path()));
                out.push(b'\n');
            }
            return own.print(out);
        }
    }
    Ok(())
}
/// The program with a name.
fn part(name: &OsStr) -> Result<&'static Part> {
    let own = PARTS.iter().find(|own| own.name == name);
    own.ok_or_else(|| ("Component not found".into(), 1))
}
fn failed(path: &Path, e: &io::Error) -> Fault {
    let name = shown(path.as_os_str().as_bytes());
    (format!("'{name}': {}", file_error(e)), 1)
}
fn gone(own: io::Result<()>, path: &Path) -> Result<()> {
    match own {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(failed(path, &e)),
        _ => Ok(()),
    }
}
/// The first three columns of every list.
fn front(part: &Part, path: &Path) -> Vec<u8> {
    let path = escaped(path.as_os_str().as_bytes(), false);
    [
        part.name.as_bytes(),
        b":",
        part.about.as_bytes(),
        b":",
        &path,
    ]
    .concat()
}

impl Conf<'_> {
    fn print(&self, out: Vec<u8>) -> Result<()> {
        match &self.output {
            Some(path) if path != Path::new("-") => {
                fs::write(path, out).map_err(|e| failed(path, &e))
            }
            _ => {
                self.con.out(out);
                Ok(())
            }
        }
    }
    fn places(&self) -> Vec<(&'static str, Vec<u8>)> {
        let sockets = Sockets::of(&self.home, true);
        let raw = |own: &Path| own.as_os_str().as_bytes().to_vec();
        let mut all = Vec::new();
        for name in ["sysconfdir", "bindir", "libexecdir", "libdir", "datadir"] {
            all.push((name, raw(&place::folder(name).unwrap_or_default())));
        }
        all.push(("localedir", b"/usr/share/locale".into()));
        all.push(("socketdir", raw(&sockets.folder)));
        for (name, socket) in [
            ("dirmngr-socket", place::DIRMNGR.socket),
            ("keyboxd-socket", place::KEYBOXD.socket),
            ("agent-ssh-socket", place::SSH),
            ("agent-extra-socket", place::EXTRA),
            ("agent-browser-socket", place::BROWSER),
            ("agent-socket", place::AGENT),
        ] {
            all.push((name, raw(&sockets.path(socket))));
        }
        all.push(("homedir", raw(&self.home.path)));
        all
    }
    fn folders(&self, names: &[OsString]) -> Result<()> {
        let mut out = Vec::new();
        for (name, path) in self.places() {
            if names.is_empty() {
                out.extend([name.as_bytes(), b":", &escaped(&path, false)].concat());
            } else if names.iter().any(|own| own == name) {
                out.extend(path);
            } else {
                continue;
            }
            out.push(if self.zeros { 0 } else { b'\n' });
        }
        self.print(out)
    }
    /// The file with the options of a program.
    fn file(&self, part: &Part) -> PathBuf {
        self.home.path.join(format!("{}.conf", part.name))
    }
    fn text(&self, part: &Part) -> Result<Vec<u8>> {
        let path = self.file(part);
        match fs::read(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(failed(&path, &e)),
            own => Ok(own.unwrap_or_default()),
        }
    }
    /// Whether a program is there and likes a file with options, or its own. The last one is what
    /// it says about the file.
    fn check(&self, part: &Part, file: Option<&Path>) -> (bool, bool, String) {
        let mut own = Command::new(part.path());
        if part.name == "pinentry" {
            own.arg("--version");
        } else {
            own.arg("--homedir").arg(&self.home.path);
            if let Some(file) = file {
                own.arg("--options").arg(file);
            }
            own.arg("--gpgconf-test");
        }
        own.stdin(Stdio::null()).env_remove("GNUPGHOME");
        match own.output() {
            Ok(own) => {
                let said = String::from_utf8_lossy(&own.stderr).into_owned();
                (true, own.status.success(), said)
            }
            Err(_) => (false, false, String::new()),
        }
    }
    /// Which programs run, with the first fault in the options of each. The status tells whether
    /// one of ours does not.
    fn checks(&self, all: impl Iterator<Item = &'static Part>) -> Result<()> {
        let mut out = Vec::new();
        let mut is_missing = false;
        for part in all {
            let (runs, is_fine, said) = self.check(part, None);
            let wanted = !matches!(part.name, "dirmngr");
            is_missing |= !runs && wanted;
            let mut line = front(part, &part.path());
            line.extend(format!(":{}:{}:", u8::from(runs), u8::from(is_fine)).bytes());
            if runs && !is_fine {
                line.extend(fault_in(&said));
            }
            line.push(b'\n');
            out.extend(line);
        }
        self.print(out)?;
        match is_missing {
            true => Err((String::new(), 1)),
            false => Ok(()),
        }
    }
    fn options(&self, part: &Part) -> Result<()> {
        let text = self.text(part)?;
        if !part.rows.is_empty() {
            let (runs, is_fine, said) = self.check(part, None);
            if runs && !is_fine {
                self.con.plain(said.trim_end());
                return Err((format!("{} cannot read its options", part.name), 1));
            }
        }
        let mut out = Vec::new();
        for row in part.rows {
            let (kind, plain) = row.kind.numbers();
            let line = format!(
                "{}:{}:{}:{}:{kind}:{plain}:{}:{}::",
                row.name, row.flags, row.level, row.about, row.value, row.usual
            );
            out.extend(line.bytes());
            if row.flags & parts::GROUP == 0 {
                out.extend(file::shown(row, &text));
            }
            out.push(b'\n');
        }
        self.print(out)
    }
    /// Write a new file for a program, once the program has seen that it can read it.
    fn change(&self, part: &Part, all: &[Change]) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
        let path = self.file(part);
        let old = self.text(part)?;
        let time = self.con.long_time(now());
        let new = changed(&old, part, all, &time);
        let trial = bu_pgp::ring::beside(&path);
        let write = || {
            let mut how = OpenOptions::new();
            let _ = fs::remove_file(&trial);
            let file = how.write(true).create_new(true).mode(0o600).open(&trial);
            file.and_then(|mut own| own.write_all(&new).and_then(|()| own.sync_all()))
        };
        let done = write().map_err(|e| failed(&trial, &e)).and_then(|()| {
            let (runs, is_fine, said) = self.check(part, Some(&trial));
            if runs && !is_fine {
                let name = trial.to_string_lossy();
                self.con
                    .plain(said.trim_end().replace(&*name, &path.to_string_lossy()));
                let why = format!("{} would not take this, so nothing changed", part.name);
                return Err((why, 1));
            }
            if self.dry {
                return Ok(());
            }
            let done = match path.exists() {
                true => replace(&path, &new).map(drop),
                false => fs::rename(&trial, &path),
            };
            done.map_err(|e| failed(&path, &e))
        });
        let _ = fs::remove_file(&trial);
        done?;
        let is_live = all.iter().any(|own| own.row.flags & RUNTIME != 0);
        match self.tells && !self.dry && is_live {
            true => self.serve("reload", part, false),
            false => Ok(()),
        }
    }
    /// Lines of option files behind the names of their programs, for all of them at once.
    fn profile(&self, name: Option<&OsString>) -> Result<()> {
        let Some(name) = name else {
            return Err(("--apply-profile needs a file".into(), 2));
        };
        let mut path = PathBuf::from(name);
        let is_short = !name.as_bytes().iter().any(|b| b"./".contains(b));
        if is_short {
            let mut own = name.clone();
            own.push(".prf");
            let own = place::folder("datadir").unwrap_or_default().join(own);
            if own.is_file() {
                path = own;
            }
        }
        let text = fs::read(&path).map_err(|e| failed(&path, &e))?;
        let shown_path = shown(path.as_os_str().as_bytes());
        let mut all: Vec<(&'static Part, Vec<Change>)> = Vec::new();
        let mut here: Option<usize> = None;
        let mut skips = false;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            let line = line.trim_ascii();
            let wrong = |why: String| (format!("{shown_path}:{}: {why}", at + 1), 1);
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            if let Some(own) = line
                .strip_prefix(b"[")
                .and_then(|own| own.strip_suffix(b"]"))
            {
                let part = PARTS.iter().find(|one| one.name.as_bytes() == own);
                skips = part.is_none();
                here = part.map(|part| {
                    let found = all.iter().position(|own| own.0.name == part.name);
                    found.unwrap_or_else(|| {
                        all.push((part, Vec::new()));
                        all.len() - 1
                    })
                });
                if skips {
                    let own = shown(own);
                    self.con
                        .info(wrong(format!("there is no program '{own}' here")).0);
                }
                continue;
            }
            if skips {
                continue;
            }
            let Some((part, changes)) = here.map(|at| &mut all[at]) else {
                return Err(wrong("the first line must be the [PROGRAM]".into()));
            };
            let end = line.iter().position(u8::is_ascii_whitespace);
            let (name, value) = line.split_at(end.unwrap_or(line.len()));
            let name = String::from_utf8_lossy(name);
            let row = part.row(&name).ok_or_else(|| {
                wrong(format!(
                    "unknown option {} in [{}]",
                    shown(name.as_bytes()),
                    part.name
                ))
            })?;
            let value = value.trim_ascii().to_vec();
            if value.is_empty() != (row.kind == parts::Kind::Nothing) {
                return Err(wrong(format!("option {name} with or without a value")));
            }
            match changes.iter_mut().find(|own| own.row.name == row.name) {
                Some(own) if row.flags & parts::LIST != 0 => own.values.push(value),
                Some(own) => own.values = vec![value],
                None => changes.push(Change {
                    row,
                    values: vec![value],
                }),
            }
        }
        for (part, own) in &all {
            self.change(part, own)?;
        }
        Ok(())
    }
    /// Tell a server something. One that does not run needs to hear neither its end nor news.
    fn serve(&self, command: &str, part: &Part, is_named: bool) -> Result<()> {
        let Some(server) = part.server else {
            return match is_named && command == "launch" {
                true => Err((format!("{} is not started by itself", part.name), 1)),
                false => Ok(()),
            };
        };
        if command == "launch" {
            let path = part.path();
            if !path.is_file() && !is_named {
                return Ok(());
            }
            let own = place::reach(&self.home, server, Some(Some(&path)), &|_| {});
            let own = own.map_err(|e| {
                let why = e.text();
                (format!("can't start {}: {why}", part.name), 1)
            })?;
            return hello(own)
                .map(drop)
                .map_err(|e| (format!("{} does not answer: {}", part.name, e.text()), 1));
        }
        let Ok(own) = place::reach(&self.home, server, None, &|_| {}) else {
            return Ok(());
        };
        let line = match (command, part.name) {
            ("kill", "gpg-agent") => "KILLAGENT",
            ("kill", "dirmngr") => "KILLDIRMNGR",
            ("kill", _) => "KILLKEYBOXD",
            (_, "gpg-agent") => "RELOADAGENT",
            (_, "dirmngr") => "RELOADDIRMNGR",
            _ => "RELOADKEYBOXD",
        };
        let watch = own.try_clone();
        let done = hello(own).and_then(|mut own| own.ask(line).map(drop));
        done.map_err(|e| (format!("{}: {}", part.name, e.text()), 1))?;
        if let ("kill", Ok(mut own)) = (command, watch) {
            // Its sockets go with it, so whoever starts another one must not come too early.
            let _ = own.set_read_timeout(Some(Duration::from_secs(5)));
            let path = Sockets::of(&self.home, false).path(server.socket);
            let _ = own.read(&mut [0]);
            for _ in 0..100 {
                if !path.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }
    fn make_folder(&self) -> Result<()> {
        let own = Sockets::of(&self.home, true);
        if own.folder == own.wanted && !own.flaws.no_base {
            return Ok(());
        }
        let name = shown(own.wanted.as_os_str().as_bytes());
        let why = match (own.flaws.no_base, own.flaws.rights) {
            (true, _) => "this system has no folder for it below /run/user".to_owned(),
            (_, true) => format!("'{name}', or a folder above it, is not the user's alone"),
            _ => format!("'{name}' cannot be made"),
        };
        Err((format!("no folder for sockets: {why}"), 1))
    }
    /// All that somebody who helps with a problem has to know.
    fn show(&self) -> Result<()> {
        let mut out = format!(
            "# {} on {}\n\n* Folders and sockets\n",
            bu_diag::version_line("gpgconf", env!("CARGO_PKG_VERSION")),
            self.con.long_time(now())
        )
        .into_bytes();
        for (name, path) in self.places() {
            out.extend([b"  ", name.as_bytes(), b":", &escaped(&path, false), b"\n"].concat());
        }
        for part in PARTS.iter().filter(|own| !own.rows.is_empty()) {
            let path = self.file(part);
            let Ok(mut from) = File::open(&path) else {
                continue;
            };
            let name = shown(path.as_os_str().as_bytes());
            out.extend(format!("\n* {name}\n").bytes());
            let mut text = Vec::new();
            from.read_to_end(&mut text).map_err(|e| failed(&path, &e))?;
            for line in text
                .strip_suffix(b"\n")
                .unwrap_or(&text)
                .split(|b| *b == b'\n')
            {
                out.extend([b"  ", line, b"\n"].concat());
            }
        }
        self.print(out)
    }
}
fn hello(own: UnixStream) -> bu_assuan::Result<Client<UnixStream, UnixStream>> {
    let to = own.try_clone();
    let to = to.map_err(|e| bu_assuan::Fault::system(bu_assuan::fault::GNUPG, &e))?;
    Client::new(own, to)
}
/// The file, the line, and the reason in what a program said about its options.
fn fault_in(said: &str) -> Vec<u8> {
    for line in said.lines() {
        let Some((_, rest)) = line.split_once(": ") else {
            continue;
        };
        let Some((place, why)) = rest.split_once(": ") else {
            continue;
        };
        let Some((path, number)) = place.rsplit_once(':') else {
            continue;
        };
        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
            let part = |own: &str| escaped(own.as_bytes(), false);
            return [&part(path)[..], b":", number.as_bytes(), b":", &part(why)].concat();
        }
    }
    Vec::new()
}

#[test]
fn a_fault_in_a_file_has_a_place() {
    let said = "gpg: note\ngpg: /a:b/gpg.conf:12: invalid option\n";
    assert_eq!(fault_in(said), b"/a%3ab/gpg.conf:12:invalid option");
    assert_eq!(fault_in("gpg: something: else\nx\n"), b"");
}
