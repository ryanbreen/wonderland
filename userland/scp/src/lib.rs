//! scp(1): copy files between this computer and others.
#![forbid(unsafe_code)]

mod old;
mod options;

use bu_diag::file_error;
use bu_glob::{Text, QUOTED};
use bu_sftp::{
    address::Address,
    copy::{Copy, How},
    did, local,
    meter::Meter,
    paths,
    pipe::{self, Pipe},
    say, shown, stop, Lost, Server, Told,
};
use bu_ssh::{
    log,
    sftp::{Carrier, Error, Extra, MISSING},
};
use old::{begins_here, unquoted, End, Names, Over};
use options::{Far, Place, Plan};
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
        Ok(options::Work::Copy(plan)) => plan,
        Ok(options::Work::Far(far)) => return ExitCode::from(u8::from(!serve(&far))),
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
        let several = plan.sources.len() > 1 || plan.folder;
        if let (true, Place::Here(to)) = (several, &plan.target) {
            let to = Path::new(bu_sys::os_str(to));
            if let Some(error) = no_folder(to) {
                say(&error);
                return Ok(false);
            }
        }
        if plan.old {
            return Ok(self.old().unwrap_or(false));
        }
        // The path of the target at its server, and whether a folder is there.
        let mut there = None;
        let mut fine = true;
        for source in &plan.sources {
            if let (true, Place::There(from), Place::There(to)) =
                (plan.across, source, &plan.target)
            {
                fine &= self.across(from, to)?;
                continue;
            }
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
        let tree = self.plan.how.recurses && own.is_dir();
        let fine = match tree {
            true => copy.put_tree(server, own, &to, 0)?,
            false => copy.put(server, own, &to)?,
        };
        if let (false, Place::There(given)) = (fine || stop::ends(), &self.plan.target) {
            let kind = if tree { "directory" } else { "file" };
            let given = given.path.as_deref().filter(|path| !path.is_empty());
            let given = shown(given.unwrap_or(b"."));
            say(&format!("failed to upload {kind} {} to {given}", local(own)));
        }
        Ok(fine)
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
impl Work<'_> {
    /// Copy all sources with the older protocol.
    fn old(&mut self) -> std::result::Result<bool, Over> {
        let plan = self.plan;
        // One scp at the target takes all that this computer has for it.
        let mut to = None;
        let mut fine = true;
        for source in &plan.sources {
            fine &= match (source, &plan.target) {
                (Place::Here(from), Place::Here(to)) => {
                    here(from, to, plan.how).map_err(|_| Over)?
                }
                (Place::There(from), Place::There(to)) if plan.across => {
                    self.across(from, to).map_err(|_| Over)?
                }
                (Place::Here(from), Place::There(address)) => {
                    let peer = match &mut to {
                        Some(peer) => peer,
                        none => none.insert(self.sink(address)?),
                    };
                    let mut end = self.end(peer);
                    end.give(Path::new(bu_sys::os_str(from)), 0)?;
                    end.fine
                }
                (Place::There(from), _) => self.fetch(from)?,
            };
        }
        Ok(to.is_none_or(|mut to| ended(&mut to)) && fine)
    }
    fn end<'e, C>(&'e mut self, peer: &'e mut C) -> End<'e, C> {
        End {
            peer,
            far: false,
            how: self.plan.how,
            meter: &mut self.meter,
            fine: true,
        }
    }
    /// Start a scp at a server, as the other end of this one.
    fn far(&self, to: &Address, role: &[u8]) -> std::result::Result<Pipe, Over> {
        let path = to.path.as_deref().filter(|path| !path.is_empty());
        let path = path.unwrap_or(b".");
        let end = match unquoted(path).bytes().starts_with(b"-") {
            true => "-- ",
            false => "",
        };
        let line = [&self.command()[..], role, end.as_bytes(), path].concat();
        self.plan.reach.run(to, &line).map_err(|Told| Over)
    }
    /// The command for a server, with the options that it needs too.
    fn command(&self) -> Vec<u8> {
        let mut line = b"scp".to_vec();
        for (letter, given) in [
            (b'v', self.plan.talks),
            (b'r', self.plan.how.recurses),
            (b'p', self.plan.how.keeps),
            (b'd', self.plan.folder || self.plan.sources.len() > 1),
        ] {
            if given {
                line.extend([b' ', b'-', letter]);
            }
        }
        line
    }
    /// The same for a target, once it is ready.
    fn sink(&mut self, to: &Address) -> std::result::Result<Pipe, Over> {
        let mut peer = self.far(to, b" -t ")?;
        match self.end(&mut peer).agreed()? {
            true => Ok(peer),
            false => Err(Over),
        }
    }
    /// Copy what a path of a server names, to this computer or by way of it.
    fn fetch(&mut self, from: &Address) -> std::result::Result<bool, Over> {
        let plan = self.plan;
        let names = match plan.checks {
            true => {
                let names = Names::new(from.path.as_deref().unwrap_or_default());
                Some(names.ok_or_else(|| {
                    say("the braces stand for too many names");
                    Over
                })?)
            }
            false => None,
        };
        // Each asks for its password alone.
        let mut two = match &plan.target {
            Place::There(to) => Some(self.sink(to)?),
            Place::Here(_) => None,
        };
        let mut one = self.far(from, b" -f ")?;
        one.write(&[0]).map_err(|_| Over)?;
        let (mut idle, mut came) = (Meter::default(), true);
        let mut end = self.end(&mut one);
        match (&plan.target, &mut two) {
            (Place::Here(to), _) => {
                came = end.take(Path::new(bu_sys::os_str(to)), names.as_ref())? || !end.fine;
            }
            (_, Some(two)) => {
                let mut other = End {
                    peer: two,
                    far: false,
                    how: plan.how,
                    meter: &mut idle,
                    fine: true,
                };
                end.pass(&mut other, names.as_ref())?;
                end.fine &= other.fine;
            }
            _ => {}
        }
        let fine = end.fine;
        let mut fine = ended(&mut one) && fine;
        if fine && !came {
            say("the server sent nothing");
            fine = false;
        }
        Ok(two.is_none_or(|mut two| ended(&mut two)) && fine)
    }
    /// Have the server of the source copy to the target.
    fn across(&self, from: &Address, to: &Address) -> Result<bool> {
        if to.port.is_some_and(|port| port != 22) {
            say("target port not supported with two remote hosts and the -R option");
            return Err(Stop::Told);
        }
        let own = |address: &Address| match address.path.as_deref() {
            None | Some(b"") => b".".to_vec(),
            Some(path) => path.to_vec(),
        };
        let mut source = own(from);
        // The scp there could take a - in front for an option, and what is before a colon for a host.
        let Some(here) = begins_here(&source) else {
            let source = shown(&source);
            say(&format!(
                "{source}: with -R, name each path alone, or quote the braces for the shell of the server too"
            ));
            return Ok(false);
        };
        if here {
            let blanks = source.len() - source.trim_ascii_start().len();
            source.splice(blanks..blanks, *b"./");
        }
        let mut target = Vec::new();
        if let Some(user) = &to.user {
            target.extend([&user[..], b"@"].concat());
        }
        match to.host.contains(&b':') {
            // The shell there could take [ ] for a pattern.
            true => target.extend([b"\\[", &to.host[..], b"\\]"].concat()),
            false => target.extend(&to.host),
        }
        target.push(b':');
        target.extend(own(to));
        let mut line = self.command();
        if self.plan.old {
            line.extend(b" -O");
        }
        let words = [&line[..], &source, &target];
        let mut command = self.plan.reach.alone(from, &words);
        match command.status() {
            Ok(status) => Ok(status.success()),
            Err(error) => {
                let program = local(command.get_program().as_ref());
                say(&format!("{program}: {}", file_error(&error)));
                Err(Stop::Told)
            }
        }
    }
}
/// Why files cannot go into a folder of this computer.
fn no_folder(path: &Path) -> Option<String> {
    let why = match fs::metadata(path) {
        Ok(status) if status.is_dir() => return None,
        Ok(_) => "Not a directory".to_owned(),
        Err(error) => file_error(&error).to_string(),
    };
    Some(format!("{}: {why}", local(path)))
}
/// Whether a scp at a server, and the ssh that leads to it, end without an error.
fn ended(peer: &mut Pipe) -> bool {
    peer.end().is_some_and(|status| status.success())
}
/// Be the other end of a scp that started this one, and say whether all went well.
fn serve(far: &Far) -> bool {
    let Ok(mut peer) = Pipe::standard() else {
        return false;
    };
    let mut end = End {
        peer: &mut peer,
        far: true,
        how: far.how,
        meter: &mut Meter::default(),
        fine: true,
    };
    let done = match far.takes {
        true => receive(&mut end, far),
        // The other end says when to begin.
        false => end.agreed().and_then(|begins| {
            let mut paths = far.paths.iter().filter(|_| begins);
            paths.try_for_each(|path| end.give(Path::new(bu_sys::os_str(path)), 0))
        }),
    };
    let fine = done.is_ok() && end.fine;
    peer.flush().is_ok() && fine
}
fn receive(end: &mut End<'_, Pipe>, far: &Far) -> std::result::Result<(), Over> {
    let [to] = &far.paths[..] else {
        return end.trouble("ambiguous target");
    };
    let to = Path::new(bu_sys::os_str(to));
    if far.folder {
        if let Some(error) = no_folder(to) {
            return end.trouble(&error);
        }
    }
    end.peer.write(&[0]).map_err(|_| Over)?;
    end.take(to, None).map(drop)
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
