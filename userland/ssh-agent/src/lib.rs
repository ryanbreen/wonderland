//! ssh-agent(1): keeps the private keys of a user in memory, and signs with them.
#![forbid(unsafe_code)]

mod serve;
mod store;

use bu_ssh::{config, door::Door, key::Print, letters, log};
use bu_sys::shell::{self, Fork, Limit};
use std::{
    env,
    ffi::OsString,
    fs::{self, DirBuilder},
    io::{self, ErrorKind, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::DirBuilderExt,
            process::CommandExt,
        },
    },
    path::{absolute, Path, PathBuf},
    process::{Command, ExitCode},
};
use store::{Store, Trust};

/// The end of the program with this status, after it said why.
struct Exit(u8);
type Result<T> = std::result::Result<T, Exit>;

const USAGE: &str = "\
usage: ssh-agent [-c | -s] [-Dd] [-a bind_address] [-E fingerprint_hash]
                 [-O option] [-P allowed_providers] [-t life]
       ssh-agent [-a bind_address] [-E fingerprint_hash] [-O option]
                 [-P allowed_providers] [-t life] command [arg ...]
       ssh-agent [-c | -s] -k
";
fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(1)
}
fn why(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
fn failed(what: &str) -> impl Fn(io::Error) -> Exit + '_ {
    move |error| {
        log::error(&format!("ssh-agent: {what}: {}", why(&error)));
        Exit(1)
    }
}
fn print(text: &str) -> Result<()> {
    let mut out = io::stdout();
    let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    done.map_err(failed("standard output"))
}

struct Options {
    address: Option<PathBuf>,
    /// Lines for csh.
    csh: bool,
    kill: bool,
    /// Stay in the foreground.
    stay: bool,
    life: Option<u32>,
    print: Print,
    trust: Trust,
}
fn options(words: &[Vec<u8>]) -> Result<(Options, usize)> {
    let shell = env::var_os("SHELL").unwrap_or_default();
    let mut options = Options {
        address: None,
        csh: shell.as_bytes().ends_with(b"csh"),
        kill: false,
        stay: false,
        life: None,
        print: Print::USUAL,
        trust: Trust::default(),
    };
    let (given, rest) = letters::read(words, b"cdDks", b"aEOPt").ok_or_else(usage)?;
    let has = |letter: u8| given.iter().any(|one| one.letter == letter);
    let fatal = |text: &str| {
        log::error(text);
        Err(Exit(255))
    };
    let mut lists = [false; 2];
    for one in &given {
        let text = config::shown(one.value);
        match one.letter {
            b'a' => options.address = Some(bu_sys::os_str(one.value).into()),
            b'c' => options.csh = true,
            b's' => options.csh = false,
            b'k' => options.kill = true,
            b'E' => {
                options.print = Print::named(one.value).ok_or_else(|| {
                    log::error(&format!("Invalid hash algorithm \"{text}\""));
                    Exit(255)
                })?;
            }
            b't' => {
                let life = config::seconds(one.value).ok_or_else(|| {
                    log::plain("Invalid lifetime");
                    usage()
                })?;
                options.life = Some(life).filter(|life| *life > 0);
            }
            b'O' => match one.value {
                b"allow-remote-pkcs11" => options.trust.far = true,
                b"no-restrict-websafe" => options.trust.applications = None,
                own => match own.strip_prefix(b"websafe-allow=") {
                    Some(_) if lists[0] => return fatal("websafe-allow already set"),
                    Some(list) => {
                        lists[0] = true;
                        options.trust.applications = Some(list.to_vec());
                    }
                    None => return fatal("Unknown -O option"),
                },
            },
            b'P' if lists[1] => return fatal("-P option already specified"),
            b'P' => {
                lists[1] = true;
                options.trust.providers = one.value.to_vec();
            }
            letter => {
                options.stay = true;
                if letter == b'd' {
                    log::set(log::Level::Debug);
                }
            }
        }
    }
    let alone = [b'c', b's', b'k', b'd', b'D'].into_iter().any(has);
    if has(b'c') && has(b's') || rest < words.len() && alone {
        return Err(usage());
    }
    Ok((options, rest))
}

/// A word for the shell that reads our lines, which can be a path that the user chose.
fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,=".contains(c);
    match text.chars().all(plain) {
        true => text.into_owned(),
        // csh has a use for the ! even in quotes.
        false => format!("'{}'", text.replace('\'', "'\\''").replace('!', "'\\!'")),
    }
}
/// The line that sets a variable of the shell.
fn line(csh: bool, name: &str, value: &str) -> String {
    match csh {
        true => format!("setenv {name} {value};\n"),
        false => format!("{name}={value}; export {name};\n"),
    }
}
/// End the agent that the environment names.
fn end(options: &Options) -> Result<()> {
    let Some(value) = env::var_os("SSH_AGENT_PID") else {
        log::plain("SSH_AGENT_PID not set, cannot kill agent");
        return Err(Exit(1));
    };
    let number = value.to_str().and_then(|text| text.parse::<i32>().ok());
    // 0, 1, and what is below are not one process, or no agent.
    let Some(number) = number.filter(|number| *number > 1) else {
        let text = value.to_string_lossy();
        log::plain(&format!(
            "SSH_AGENT_PID=\"{text}\", which is not a good PID: invalid"
        ));
        return Err(Exit(1));
    };
    if let Err(error) = bu_sys::signal::kill(number, bu_sys::signal::SIGTERM) {
        log::plain(&format!("kill: {}", why(&error)));
        return Err(Exit(1));
    }
    let word = if options.csh { "unsetenv" } else { "unset" };
    print(&format!(
        "{word} SSH_AUTH_SOCK;\n{word} SSH_AGENT_PID;\necho Agent pid {number} killed;\n"
    ))
}

/// The socket, and the folder made for it, which goes away after it.
struct Place {
    door: Option<Door>,
    folder: Option<PathBuf>,
    path: PathBuf,
}
impl Drop for Place {
    fn drop(&mut self) {
        self.door = None;
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir(folder);
        }
    }
}
impl Place {
    fn new(options: &Options) -> Result<Self> {
        let (path, folder) = match &options.address {
            Some(path) => (path.clone(), None),
            None => {
                let folder = folder()?;
                let own = format!("agent.{}", std::process::id());
                (folder.join(own), Some(folder))
            }
        };
        let mut place = Self {
            door: None,
            folder,
            path,
        };
        let path = &place.path;
        let door = Door::listen(path).map_err(|error| {
            let path = path.display();
            let text = match error.kind() {
                ErrorKind::InvalidInput => {
                    format!("path \"{path}\" too long for Unix domain socket")
                }
                // This is what a socket says of a name that is taken.
                ErrorKind::AlreadyExists => {
                    format!("cannot bind to path {path}: Address already in use")
                }
                _ => format!("cannot bind to path {path}: {}", why(&error)),
            };
            log::error(&format!("unix_listener: {text}"));
            Exit(1)
        })?;
        place.door = Some(door);
        // Whoever gets the path can be in another folder.
        let whole = absolute(path).ok();
        // In a socket's address, a longer one has no room. The user's own is of use in this folder.
        let whole = whole.filter(|whole| whole.as_os_str().len() < bu_sys::socket::PATH);
        if let Some(whole) = whole {
            place.path = whole;
        }
        Ok(place)
    }
}
/// Make a folder that only the user can enter.
fn folder() -> Result<PathBuf> {
    let above = env::var_os("TMPDIR").filter(|above| !above.is_empty());
    let above = above.map_or("/tmp".into(), PathBuf::from);
    let above = absolute(&above).unwrap_or(above);
    let mut tries = 0;
    loop {
        let random: [u8; 6] = bu_cipher::random().map_err(failed("random numbers"))?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let folder = above.join(format!("ssh-{name}"));
        match DirBuilder::new().mode(0o700).create(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(error) => return Err(failed(&folder.display().to_string())(error)),
        }
    }
}
/// The socket that whoever started this made already, which is descriptor 3 then.
fn handed() -> Result<Option<Door>> {
    let set = |name: &str| env::var(name).ok();
    let (Some(count), Some(pid)) = (set("LISTEN_FDS"), set("LISTEN_PID")) else {
        return Ok(None);
    };
    let bad = |text: String| {
        log::error(&text);
        Exit(255)
    };
    let own = std::process::id();
    if pid != own.to_string() {
        return Err(bad(format!("bad LISTEN_PID: {pid} vs pid {own}")));
    }
    if count != "1" {
        return Err(bad(format!("LISTEN_FDS is \"{count}\", and not \"1\"")));
    }
    let door = shell::duplicate_number(3).and_then(Door::given);
    let door = door.map_err(failed("the socket of LISTEN_FDS"))?;
    shell::close(3);
    Ok(Some(door))
}

/// Be the agent until something ends it.
fn agent(options: Options, door: &Door, parent: Option<u32>) -> Result<()> {
    // No copy of the memory, which has the keys, gets into a file or to another process.
    let _ = shell::set_limit(Limit::Core, [Some(0); 2]);
    let _ = bu_sys::privilege::set_dumpable(false);
    let mut store = Store::new(options.life, options.print, options.trust);
    match serve::serve(door, &mut store, parent) {
        Ok(0) => Ok(()),
        Ok(status) => Err(Exit(status)),
        Err(error) => Err(failed("the socket")(error)),
    }
}
/// Leave the terminal, the files, and the folder of whoever started this.
fn leave() -> io::Result<()> {
    bu_sys::process::setsid()?;
    let null = fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    for number in 0..3 {
        bu_sys::launch::redirect(&null.as_fd(), number)?;
    }
    env::set_current_dir("/")
}

fn run(words: &[Vec<u8>]) -> Result<()> {
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => return print(include_str!("help.txt")),
        Some(b"--version") => {
            let line = bu_diag::version_line("ssh-agent", env!("CARGO_PKG_VERSION"));
            return print(&format!("{line}\n"));
        }
        _ => {}
    }
    let (options, rest) = options(words)?;
    if options.kill {
        return end(&options);
    }
    if options.stay && options.address.is_none() {
        if let Some(door) = handed()? {
            return agent(options, &door, None);
        }
    }
    if rest == words.len() {
        // What else whoever started this has open is nothing for a process that stays.
        bu_sys::accounts::session::close_from(3).map_err(failed("cannot close files"))?;
    }
    let mut place = Place::new(&options)?;
    let socket = line(options.csh, "SSH_AUTH_SOCK", &quoted(&place.path));
    let own = std::process::id();
    if options.stay {
        print(&format!("{socket}echo Agent pid {own};\n"))?;
        return match &place.door {
            Some(door) => agent(options, door, None),
            None => Err(Exit(1)),
        };
    }
    let command = &words[rest..];
    let child = match shell::fork().map_err(failed("fork"))? {
        Fork::Child => {
            let parent = (!command.is_empty()).then_some(own);
            leave().map_err(failed("cannot go to the background"))?;
            return match &place.door {
                Some(door) => agent(options, door, parent),
                None => Err(Exit(1)),
            };
        }
        Fork::Parent(child) => child,
    };
    // The socket and its folder are the other process's from here on.
    place.folder = None;
    let path = place.path.clone();
    if let Some(mut door) = place.door.take() {
        door.forget();
    }
    let Some((program, arguments)) = command.split_first() else {
        let number = line(options.csh, "SSH_AGENT_PID", &child.to_string());
        return print(&format!("{socket}{number}echo Agent pid {child};\n"));
    };
    let error = Command::new(bu_sys::os_str(program))
        .args(arguments.iter().map(|word| bu_sys::os_str(word)))
        .env("SSH_AUTH_SOCK", path)
        .env("SSH_AGENT_PID", child.to_string())
        .exec();
    let program = String::from_utf8_lossy(program);
    log::plain(&format!("{program}: {}", why(&error)));
    Err(Exit(1))
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    match run(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}
