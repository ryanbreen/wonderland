//! scp(1): copy files between this computer and others.
#![forbid(unsafe_code)]

mod options;

use bu_diag::file_error;
use bu_glob::{Text, QUOTED};
use bu_sftp::{
    address::Address,
    copy::{Copy, How},
    did, local,
    meter::Meter,
    paths, pipe, say, shown, stop, Lost, Server, Told,
};
use bu_ssh::{
    log,
    sftp::{Error, Extra, MISSING},
};
use options::{Place, Plan};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sftp::name("scp: ");
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    let text = match words.first().map(Vec::as_slice) {
        Some(b"--help") => Some(include_str!("help.txt").to_owned()),
        Some(b"--version") => {
            let line = bu_diag::version_line("scp", env!("CARGO_PKG_VERSION"));
            Some(line + "\n")
        }
        _ => None,
    };
    if let Some(text) = text {
        let mut out = io::stdout();
        return match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                say(&format!("standard output: {}", file_error(&error)));
                ExitCode::FAILURE
            }
        };
    }
    let plan = match options::read(&words) {
        Ok(plan) => plan,
        Err(status) => return ExitCode::from(status),
    };
    let mut work = Work {
        meter: Meter::new(!plan.quiet, plan.tuning.limit),
        plan: &plan,
        from: None,
        to: None,
    };
    ExitCode::from(match work.all() {
        // The one who stopped it knows why.
        Err(_) if stop::ends() => 1,
        Ok(fine) => u8::from(!fine),
        Err(Stop::Told) => 255,
        Err(Stop::Lost(Lost(error))) => {
            pipe::ended(&error);
            255
        }
    })
}
/// What ends all of the work.
enum Stop {
    /// It has been told.
    Told,
    Lost(Lost),
}
impl From<Lost> for Stop {
    fn from(lost: Lost) -> Self {
        Self::Lost(lost)
    }
}
type Result<T> = std::result::Result<T, Stop>;

struct Work<'a> {
    plan: &'a Plan,
    meter: Meter,
    /// The server of the last source, and that of the target.
    from: Option<(Address, Server)>,
    to: Option<Server>,
}
impl Work<'_> {
    /// Reach a server, and learn how much it takes at once.
    fn open(&self, to: &Address) -> Result<Server> {
        let opened = self.plan.reach.open(to, false);
        let mut server = opened.map_err(|Told| Stop::Told)?;
        self.plan.tuning.fit(&mut server, &self.meter)?;
        Ok(server)
    }
    /// Copy all sources. False says that something of them is missing.
    fn all(&mut self) -> Result<bool> {
        let plan = self.plan;
        let several = plan.sources.len() > 1;
        if let (true, Place::Here(to)) = (several, &plan.target) {
            let to = Path::new(bu_sys::os_str(to));
            let error = match fs::metadata(to) {
                Ok(status) if status.is_dir() => None,
                Ok(_) => Some("Not a directory".to_owned()),
                Err(error) => Some(file_error(&error).to_string()),
            };
            if let Some(error) = error {
                say(&format!("{}: {error}", local(to)));
                return Ok(false);
            }
        }
        // The path of the target at its server, and whether a folder is there.
        let mut there = None;
        let mut fine = true;
        for source in &plan.sources {
            if let Place::Here(own) = source {
                let own = Path::new(bu_sys::os_str(own));
                if let (Place::There(_), Err(error)) = (&plan.target, fs::metadata(own)) {
                    let why = file_error(&error);
                    say(&format!("stat local \"{}\": {why}", local(own)));
                    return Err(Stop::Told);
                }
            }
            if let Place::There(to) = &plan.target {
                if there.is_none() {
                    let mut server = self.open(to)?;
                    let (home, rest) = resolve(&mut server, to)?.ok_or(Stop::Told)?;
                    let path = paths::join(&home, &rest);
                    there = Some((path.clone(), folder(&mut server, &path, several)?));
                    self.to = Some(server);
                }
            }
            if let Place::There(from) = source {
                let last = self.from.as_ref();
                if !last.is_some_and(|(last, _)| same(last, from)) {
                    self.from = None;
                    self.from = Some((from.clone(), self.open(from)?));
                }
            }
            let there = there.as_ref().map(|(path, folder)| (&path[..], *folder));
            fine &= match (source, &plan.target) {
                (Place::Here(from), Place::Here(to)) => here(from, to, plan.how)?,
                (Place::Here(from), Place::There(_)) => {
                    self.put(Path::new(bu_sys::os_str(from)), there)?
                }
                (Place::There(from), _) => self.get(from, there)?,
            };
        }
        let from = self.from.as_mut().map(|(_, server)| server);
        for server in from.into_iter().chain(&mut self.to) {
            server.carrier().end();
        }
        Ok(fine)
    }
    /// Copy a file or a folder of this computer to the server of the target.
    fn put(&mut self, own: &Path, there: Option<(&[u8], bool)>) -> Result<bool> {
        let (Some(server), Some((to, folder))) = (self.to.as_mut(), there) else {
            return Err(Stop::Told);
        };
        let to = match (folder, paths::inner(own.as_os_str().as_bytes())) {
            (true, Some(name)) => paths::join(to, name),
            _ => to.to_vec(),
        };
        let mut copy = Copy {
            how: self.plan.how,
            meter: &mut self.meter,
        };
        Ok(match self.plan.how.recurses && own.is_dir() {
            true => copy.put_tree(server, own, &to, 0)?,
            false => copy.put(server, own, &to)?,
        })
    }
    /// Copy what a path of the last source names, to this computer or to the target's server.
    fn get(&mut self, from: &Address, there: Option<(&[u8], bool)>) -> Result<bool> {
        let Some((_, server)) = self.from.as_mut() else {
            return Err(Stop::Told);
        };
        let Some((home, rest)) = resolve(server, from)? else {
            return Ok(false);
        };
        let text = pattern(&rest);
        // What the server says ~USER is has no patterns, and gives no copy its name.
        let (mut found, mut fine) = paths::find(server, &home, &text)?;
        if found.is_empty() && fine {
            // A pattern that nothing fits can be a name itself.
            let path = paths::join(&home, text.bytes());
            match paths::known(server, &path, false)? {
                Some(_) => found.push(path),
                None => say(&format!("{}: No such file or directory", shown(&path))),
            }
        }
        if found.is_empty() {
            return Ok(false);
        }
        let user = match (&home[..], &rest[..]) {
            (b"", _) => None,
            (_, b"." | b"./") => user(from).filter(|user| paths::is_name(user)),
            _ => None,
        };
        let several = found.len() > 1;
        let how = self.plan.how;
        let mut copy = Copy {
            how,
            meter: &mut self.meter,
        };
        for path in &found {
            // To follow a link to a folder is what a user means who names it.
            let tree = how.recurses && paths::is_folder(server, path)?;
            let name = user.or(paths::inner(path));
            fine &= match (&self.plan.target, there, self.to.as_mut()) {
                (Place::There(_), Some((to, folder)), Some(two)) => {
                    let folder = folder || (several && self::folder(two, to, true)?);
                    let to = match (folder, name) {
                        (true, Some(name)) => paths::join(to, name),
                        _ => to.to_vec(),
                    };
                    match tree {
                        true => copy.pass_tree(server, path, two, &to, 0)?,
                        false => copy.pass(server, path, two, &to)?,
                    }
                }
                (Place::Here(to), ..) => {
                    let mut to = PathBuf::from(bu_sys::os_str(to));
                    if several && !to.is_dir() {
                        if let Err(error) = fs::create_dir(&to) {
                            say(&format!("{}: {}", local(&to), file_error(&error)));
                            return Ok(false);
                        }
                    }
                    if let (true, Some(name)) = (to.is_dir(), name) {
                        to.push(bu_sys::os_str(name));
                    }
                    match tree {
                        true => copy.get_tree(server, path, &to, 0)?,
                        false => copy.get(server, path, &to, None)?,
                    }
                }
                _ => return Err(Stop::Told),
            };
        }
        Ok(fine)
    }
}
/// Whether two addresses lead to the same user of the same server.
fn same(one: &Address, two: &Address) -> bool {
    (&one.user, &one.host, one.port) == (&two.user, &two.host, two.port)
}
/// Whether a path of a server is a folder. It is made if several files have to go there. An error
/// ends the work.
fn folder(server: &mut Server, path: &[u8], several: bool) -> Result<bool> {
    if paths::is_folder(server, path)? {
        return Ok(true);
    }
    if several {
        let made = server.make_dir(path, 0o777);
        let what = || format!("remote mkdir \"{}\"", shown(path));
        did(made, what)?.ok_or(Stop::Told)?;
    }
    Ok(several)
}
/// USER of a path that begins with ~USER.
fn user(address: &Address) -> Option<&[u8]> {
    let path = address.path.as_deref()?.strip_prefix(b"~")?;
    path.split(|b| *b == b'/').next()
}
/// The path of an address, as its server reads it, in two parts: the home folder of ~USER, if it
/// has that, and what the user wrote behind it. ~ is the folder where each session begins. None
/// says that there is no such user.
fn resolve(server: &mut Server, address: &Address) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let path = address.path.as_deref().unwrap_or_default();
    let below = |rest: &[u8]| match rest.iter().position(|b| *b != b'/') {
        Some(start) => rest[start..].to_vec(),
        None => b".".to_vec(),
    };
    Ok(match user(address) {
        None if path.is_empty() => Some((Vec::new(), b".".to_vec())),
        None => Some((Vec::new(), path.to_vec())),
        Some(b"") => Some((Vec::new(), below(&path[1..]))),
        Some(user) => {
            let (start, rest) = path.split_at(1 + user.len());
            let what = || format!("expand {}", shown(start));
            if !server.has(Extra::Expand) {
                say(&format!("{}: the server cannot do that", what()));
                return Ok(None);
            }
            let home = match server.expand(start) {
                Err(Error::Status(MISSING)) => {
                    say(&format!("{}: no such user", what()));
                    None
                }
                // The path would lead to a file of the user who logged in.
                Ok(home) if home.is_empty() => {
                    say(&format!("{}: the server names no folder", what()));
                    None
                }
                home => did(home, what)?,
            };
            home.map(|home| (home, below(rest)))
        }
    })
}
/// A path with patterns, in which a \ takes the meaning of the next byte away.
fn pattern(path: &[u8]) -> Text {
    let mut text = Text::default();
    let mut bytes = path.iter().copied();
    while let Some(byte) = bytes.next() {
        match (byte, bytes.clone().next()) {
            (b'\\', Some(next)) => {
                bytes.next();
                text.push(next, QUOTED);
            }
            (byte, _) => text.push(byte, 0),
        }
    }
    text
}
/// Copy on this computer, for which cp(1) is there.
fn here(from: &[u8], to: &[u8], how: How) -> Result<bool> {
    let mut command = Command::new("cp");
    command.args(how.recurses.then_some("-r"));
    command.args(how.keeps.then_some("-p"));
    command.arg("--").args([from, to].map(bu_sys::os_str));
    match command.status() {
        Ok(status) => Ok(status.success()),
        Err(error) => {
            log::error(&format!("scp: cp: {}", file_error(&error)));
            Err(Stop::Told)
        }
    }
}
