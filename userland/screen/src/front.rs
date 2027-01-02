//! The client: its options, the sockets of sessions, and what it says to the server of one.
use crate::{encoding::Encoding, server::Start};
use bu_mux::{
    front::{self, Front, Lent},
    text,
    wire::{Fields, Kind},
};
use bu_sys::{
    launch, process, shell,
    signal::{self, Sigaction},
    Termios,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, Instant},
};

/// A server says this first, and a client answers with the same. The number goes up when what they say changes.
pub const GREETING: &str = "wonderland screen 3";

// What a client is there for.
pub const ATTACH: u32 = 0;
pub const COMMAND: u32 = 1;
pub const QUERY: u32 = 2;
pub const DETACH: u32 = 3;
/// It only waits until the session is ready.
pub const READY: u32 = 4;

// How it attaches or detaches.
/// The number of the encoding of its terminal is above this bit.
pub const ENCODING: u32 = 24;
/// The displays that are there go away first, and with `POWER` their parents too.
pub const ALONE: u32 = 2;
pub const POWER: u32 = 4;
pub const ADAPT: u32 = 8;
/// It has started the server.
pub const FIRST: u32 = 16;
/// `-R` found nothing, and so there is a new session.
pub const FRESH: u32 = 32;
/// `screen` in a window of the session.
pub const WITHIN: u32 = 64;

const HELP: &str = "\
Sessions:
  -S NAME         give the new session a name, or say which one is meant
  -r [SESSION]    come back to a detached session
  -R [SESSION]    the same, or start one if there is none
  -RR [SESSION]   the same, and take the first if there are several
  -x [SESSION]    use a session beside the terminals that have it now
  -d [SESSION]    detach it from its terminal. With -r, -R, or -RR it comes here
  -D [SESSION]    the same, and end the login there
  -dm, -Dm        start a session without a terminal, in the background or not
  -m              start a session although this is a window of another one
  -ls, -list [SESSION]
                  list the sessions
  -wipe [SESSION] list them, and remove what dead ones left
Commands:
  -X COMMAND      have the session run a command
  -Q COMMAND      the same, and print its answer
  -p WINDOW       the window for that, or the one to begin with
Windows:
  -c FILE         read FILE, and not ~/.screenrc
  -e XY           the command character X, and Y to type it
  -h LINES        keep so many lines of scrollback
  -s SHELL        run SHELL, and not $SHELL
  -t TITLE        the title of a shell's window
  -T TERM         the value of TERM in windows
  -U              the terminal takes UTF-8
  -A              fit all windows to this terminal
  -L              write what the windows show to files
  -Logfile FILE   write it to FILE
  -f, -fn, -fa    flow control on, off, or automatic
  -a              TERM in windows is screen, whatever the terminal is
  -i, -O, -4, -6  taken, although nothing here depends on them
  -q              print no messages
  -v              print the version
  --help          print this
";

/// The name of the program, and its version, for a message.
pub fn version() -> String {
    bu_diag::version_line("screen", env!("CARGO_PKG_VERSION"))
}

fn usage() -> String {
    format!("Usage: screen [OPTION]... [PROGRAM [ARGUMENT]...]\n   or: screen -r [[PID.]NAME]\nRun programs in windows that stay when the terminal goes away.\n\n{HELP}")
}

/// The end of a message, as it is on a terminal that is not cooked.
const END: &str = "\r\n";

fn fail(message: &str) -> ExitCode {
    bu_sys::print!("{message}{END}");
    ExitCode::FAILURE
}

#[derive(Default)]
struct Options {
    start: Start,
    /// `-r` is 1, `-R` 2, and `-RR` 3.
    resume: u8,
    /// `-d` is 1, and `-D` 2.
    detach: u8,
    multi: bool,
    make: bool,
    quiet: bool,
    adapt: bool,
    list: bool,
    wipe: bool,
    utf8: bool,
    pick: Option<String>,
    /// `-S`.
    name: Option<String>,
    /// The session that `-r`, `-d`, `-x`, and `-ls` name.
    wanted: Option<String>,
    /// `COMMAND` or `QUERY`.
    remote: Option<u32>,
}

fn options(argv: impl Iterator<Item = OsString>) -> Result<Options, ExitCode> {
    let mut argv = argv
        .map(|word| text::from_bytes(word.as_bytes()))
        .peekable();
    let program = argv.next().unwrap_or_else(|| "screen".to_owned());
    let mut own = Options::default();
    own.start.plain = argv.peek().is_none();
    // A login shell with the name of the program gets a session, whichever there is.
    if program.starts_with('-') {
        (own.multi, own.resume) = (true, 3);
    }
    let wrong = |message: &str| {
        bu_sys::print!("{}\nError: {message}\n", usage());
        ExitCode::FAILURE
    };
    let print = |all: bool| {
        if all {
            bu_sys::print!("{}", usage());
        } else {
            bu_sys::println!("{}", version());
        }
        ExitCode::SUCCESS
    };
    while let Some(word) =
        argv.next_if(|word| word.starts_with('-') && word.len() > 1 || word == "-")
    {
        let optional = |argv: &mut std::iter::Peekable<_>| {
            argv.next_if(|word: &String| !word.starts_with('-'))
        };
        match &word[..] {
            "-" | "--" => break,
            "--help" => return Err(print(true)),
            "--version" => return Err(print(false)),
            _ => {}
        }
        let mut letters = &word[1..];
        while let Some(letter) = letters.chars().next() {
            letters = &letters[letter.len_utf8()..];
            let mut value = |missing: &str| argv.next().ok_or_else(|| wrong(missing));
            // Two of them can have their value in the same word.
            let attached = Some(letters)
                .filter(|rest| "ce".contains(letter) && !rest.is_empty())
                .map(str::to_owned);
            if attached.is_some() {
                letters = "";
            }
            match letter {
                '4' | '6' => {}
                'a' => own.start.all_capabilities = true,
                'A' => own.adapt = true,
                'c' => {
                    own.start.config = Some(match attached {
                        Some(path) => path,
                        None => value("Specify an alternate rc-filename with -c")?,
                    })
                }
                'e' => {
                    let keys = match attached {
                        Some(keys) => keys,
                        None => value("Specify command characters with -e")?,
                    };
                    if crate::parse::two_keys(&keys).is_none() {
                        return Err(fail(&format!(
                            "Two characters are required with -e option, not '{keys}'."
                        )));
                    }
                    own.start.escape = Some(keys);
                }
                'f' => {
                    let flow = letters.chars().next();
                    letters = letters.get(1..).unwrap_or_default();
                    own.start.flow = Some(match flow {
                        None | Some('1' | 'n' | '0' | 'y' | 'a') => {
                            flow.map_or('1', |flow| match flow {
                                'y' => '1',
                                'n' => '0',
                                flow => flow,
                            })
                        }
                        Some(flow) => {
                            return Err(wrong(&format!("Unknown flow option -{flow}{letters}")))
                        }
                    });
                }
                'h' if letters == "elp" => return Err(print(true)),
                'h' => match argv.next() {
                    Some(count) => own.start.lines = count.trim().parse().ok().or(Some(0)),
                    None => return Err(print(true)),
                },
                'i' => own.start.interrupt = true,
                't' => own.start.title = Some(value("Specify a new window-name with -t")?),
                'l' => match letters {
                    _ if letters.starts_with('s') || letters == "ist" => {
                        own.list = true;
                        letters = "";
                        own.wanted = optional(&mut argv).or(own.wanted);
                    }
                    // There is no list of logins that a window could be in.
                    _ => {
                        letters = letters
                            .strip_prefix(['n', '0', 'y', '1', 'a'])
                            .unwrap_or(letters)
                    }
                },
                'w' if letters == "ipe" => {
                    (own.list, own.wipe, letters) = (true, true, "");
                    own.wanted = optional(&mut argv).or(own.wanted);
                }
                'L' if letters == "ogfile" => {
                    letters = "";
                    own.start.log_file = Some(value("Specify logfile path with -Logfile")?);
                }
                'L' => own.start.log = true,
                'm' => own.make = true,
                'O' => {}
                'p' => own.pick = Some(value("Specify a window to preselect with -p")?),
                'U' => own.utf8 = true,
                'q' => own.quiet = true,
                'Q' => own.remote = Some(QUERY),
                'X' => own.remote = Some(COMMAND),
                'r' | 'R' | 'x' | 'd' | 'D' => {
                    match letter {
                        'r' => own.resume = own.resume.max(1),
                        'R' => own.resume = if own.resume >= 2 { 3 } else { 2 },
                        'x' => own.multi = true,
                        letter => own.detach = if letter == 'D' { 2 } else { own.detach.max(1) },
                    }
                    if letters.is_empty() {
                        own.wanted = optional(&mut argv).or(own.wanted);
                    }
                }
                's' => own.start.shell = Some(value("Specify shell with -s")?),
                'S' => {
                    let name = value("Specify session-name with -S")?;
                    if name.is_empty() {
                        return Err(wrong("Empty session-name?"));
                    }
                    if name.chars().count() > 80 {
                        return Err(wrong("Session-name is too long (max length is 80 symbols)"));
                    }
                    own.name = Some(name);
                }
                'T' => own.start.term = Some(value("Specify terminal-type with -T")?),
                'v' => return Err(print(false)),
                _ => return Err(wrong(&format!("Unknown option -{letter}"))),
            }
        }
        // With -m, the word after -d begins the command.
        if own.make && own.detach > 0 {
            if let Some(word) = own.wanted.take() {
                own.start.words.push(word);
                break;
            }
        }
    }
    own.start.words.extend(argv);
    Ok(own)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Detached,
    Attached,
    Multi(bool),
    Dead,
}

struct Session {
    /// The number and the name.
    name: String,
    path: PathBuf,
    time: (i64, i64),
    state: State,
}

impl Session {
    fn own_name(&self) -> &str {
        self.name
            .split_once('.')
            .map_or(&self.name, |(_, name)| name)
    }
    fn is_detached(&self) -> bool {
        matches!(self.state, State::Detached | State::Multi(false))
    }
    fn is_attached(&self) -> bool {
        matches!(self.state, State::Attached | State::Multi(true))
    }
}

struct Folder {
    path: PathBuf,
    /// Whose it is, and whether that is someone else.
    uid: u32,
    foreign: bool,
}

fn user_name(uid: u32) -> Option<String> {
    bu_sys::accounts::user_by_id(uid).map(|user| text::from_bytes(&user.name))
}

/// The folder of the sockets, which belongs to the user alone.
fn folder(owner: Option<&str>) -> Result<Folder, String> {
    let mine = bu_sys::user_ids().0;
    // The folder of another user is open to root alone.
    if mine != 0 && owner.is_some_and(|name| user_name(mine).as_deref() != Some(name)) {
        return Err("Must run suid root for multiuser support.".to_owned());
    }
    let uid = match owner {
        Some(name) => bu_sys::accounts::user(&text::to_bytes(name))
            .map(|user| user.uid)
            .ok_or_else(|| format!("Cannot identify account '{name}'."))?,
        None => mine,
    };
    let foreign = uid != mine;
    let given = env::var_os("SCREENDIR").filter(|path| !path.is_empty());
    if foreign && given.is_some() {
        return Err("No $SCREENDIR with multi screens, please.".to_owned());
    }
    let make = |path: &Path| match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(format!(
            "Cannot make directory '{}': {}",
            path.display(),
            bu_diag::file_error(&error)
        )),
        _ => Ok(()),
    };
    let path = match given {
        Some(path) => PathBuf::from(path),
        None => {
            let base = Path::new("/run/screen");
            if !base.is_dir() && mine == 0 && Path::new("/run").is_dir() {
                make(base)?;
                fs::set_permissions(base, fs::Permissions::from_mode(0o1777)).map_err(|error| {
                    format!(
                        "Cannot chmod '{}': {}",
                        base.display(),
                        bu_diag::file_error(&error)
                    )
                })?;
            }
            // A system without that folder has one for each user at home.
            let path = if base.is_dir() {
                base.join(format!(
                    "S-{}",
                    owner
                        .map(str::to_owned)
                        .or_else(|| user_name(uid))
                        .unwrap_or_else(|| uid.to_string())
                ))
            } else {
                env::var_os("HOME")
                    .map_or_else(|| "/tmp".into(), PathBuf::from)
                    .join(".screen")
            };
            if !foreign {
                make(&path)?;
            }
            path
        }
    };
    // The folder itself is looked at. A link could lead elsewhere a moment later, and a slash at the end would follow it.
    let path: PathBuf = path.components().collect();
    let about = fs::symlink_metadata(&path).map_err(|error| {
        format!(
            "Cannot access {}: {}",
            path.display(),
            bu_diag::file_error(&error)
        )
    })?;
    if !about.is_dir() {
        return Err(format!("{} is not a directory.", path.display()));
    }
    if about.uid() != uid {
        return Err(format!("You are not the owner of {}.", path.display()));
    }
    if !foreign && about.mode() & 0o777 != 0o700 {
        return Err(format!("Directory {} must have mode 700.", path.display()));
    }
    Ok(Folder { path, uid, foreign })
}

impl Folder {
    /// The sessions whose number and name, or name alone, begin like this.
    fn sessions(&self, wanted: Option<&str>) -> Vec<Session> {
        let Ok(entries) = fs::read_dir(&self.path) else {
            return Vec::new();
        };
        let mut all: Vec<Session> = entries
            .flatten()
            .filter_map(|entry| {
                let name = text::from_bytes(entry.file_name().as_bytes());
                let about = entry.path().symlink_metadata().ok()?;
                let (number, own) = name.split_once('.')?;
                if !about.file_type().is_socket()
                    || number.is_empty()
                    || !number.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return None;
                }
                if wanted
                    .is_some_and(|wanted| !name.starts_with(wanted) && !own.starts_with(wanted))
                {
                    return None;
                }
                let attached = about.mode() & 0o100 != 0;
                let state = match UnixStream::connect(entry.path()) {
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => State::Dead,
                    _ if about.mode() & 1 != 0 => State::Multi(attached),
                    _ if attached => State::Attached,
                    _ => State::Detached,
                };
                Some(Session {
                    path: entry.path(),
                    name,
                    time: (about.mtime(), about.mtime_nsec()),
                    state,
                })
            })
            .collect();
        all.sort_by_key(|session| {
            (
                session.state == State::Dead,
                std::cmp::Reverse(session.time),
            )
        });
        all
    }
}

/// Which of the sessions fit. One with exactly the name is meant, whatever others begin with it.
fn fitting(
    sessions: &[Session],
    wanted: Option<&str>,
    fits: impl Fn(&Session) -> bool,
) -> Vec<usize> {
    let mut all: Vec<usize> = (0..sessions.len())
        .filter(|&at| fits(&sessions[at]))
        .collect();
    let exact = |at: &usize| {
        wanted.is_some_and(|wanted| {
            sessions[*at].name == wanted || sessions[*at].own_name() == wanted
        })
    };
    if all.iter().filter(|at| exact(at)).count() == 1 {
        all.retain(exact);
    }
    all
}

/// A name for a terminal. In the folder of another user there can be anything.
fn shown(name: &str) -> String {
    name.replace(|c: char| c.is_control() || text::byte(c).is_some(), "?")
}

/// Print sessions as `-ls` does. Whether one is dead.
fn show(sessions: &[Session], wiped: bool) -> bool {
    let zone = bu_time::Zone::load(env::var("TZ").ok().as_deref())
        .unwrap_or_else(|_| bu_time::Zone::utc());
    let names = bu_time::Times::current();
    let mut dead = false;
    for session in sessions {
        let state = match session.state {
            State::Detached => "Detached",
            State::Attached => "Attached",
            State::Multi(true) => "Multi, attached",
            State::Multi(false) => "Multi, detached",
            State::Dead if wiped => "Removed",
            State::Dead => {
                dead = true;
                "Dead ???"
            }
        };
        let time = bu_time::Timestamp::new(session.time.0, 0)
            .ok()
            .and_then(|time| zone.strftime(time, b"%m/%d/%y %H:%M:%S", &names).ok())
            .unwrap_or_default();
        bu_sys::println!(
            "\t{}\t({})\t({state})",
            shown(&session.name),
            String::from_utf8_lossy(&time)
        );
    }
    dead
}

fn heading(count: usize) -> &'static str {
    if count == 1 {
        "There is a screen on:"
    } else {
        "There are screens on:"
    }
}

/// `-ls` and `-wipe`.
fn list(own: &Options, folder: &Folder) -> ExitCode {
    let mut sessions = folder.sessions(own.wanted.as_deref().or(own.name.as_deref()));
    let usable = sessions
        .iter()
        .filter(|session| session.state != State::Dead)
        .count();
    if own.wipe && folder.foreign {
        return fail("Only the user of these sessions can remove them.");
    }
    if own.quiet {
        return ExitCode::from(if sessions.is_empty() {
            9
        } else {
            (10 + usable).min(255) as u8
        });
    }
    if sessions.is_empty() {
        bu_sys::print!("No Sockets found in {}.\n{END}", folder.path.display());
        return ExitCode::FAILURE;
    }
    let mut wiped = 0;
    if own.wipe {
        for session in sessions
            .iter()
            .filter(|session| session.state == State::Dead)
        {
            // Another server can have come to the same name since.
            let refused = UnixStream::connect(&session.path)
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused);
            if refused && fs::remove_file(&session.path).is_ok() {
                wiped += 1;
            }
        }
    }
    bu_sys::print!("{}{END}", heading(sessions.len()));
    if show(&sessions, own.wipe) {
        bu_sys::print!("Remove dead screens with 'screen -wipe'.{END}");
    }
    if own.wipe {
        sessions.retain(|session| session.state != State::Dead);
    }
    if wiped > 0 {
        bu_sys::print!(
            "{wiped} socket{} wiped out.{END}",
            if wiped == 1 { "" } else { "s" }
        );
    }
    match sessions.len() {
        0 => bu_sys::print!("No Sockets found in {}.\n{END}", folder.path.display()),
        1 => bu_sys::print!("1 Socket in {}.{END}", folder.path.display()),
        count => bu_sys::print!("{count} Sockets in {}.{END}", folder.path.display()),
    }
    if sessions.is_empty() && wiped == 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The one session that is meant, or what the client ends with. `what` is what cannot be done otherwise.
fn choose(
    own: &Options,
    folder: &Folder,
    wanted: Option<&str>,
    what: &str,
    fits: impl Fn(&Session) -> bool,
) -> Result<Option<Session>, ExitCode> {
    let mut sessions = folder.sessions(wanted);
    let found = fitting(&sessions, wanted, &fits);
    let count = found.len();
    let several = "Type \"screen [-d] -r [pid.]tty.host\" to resume one of them.";
    if count == 1 {
        return Ok(Some(sessions.swap_remove(found[0])));
    }
    if count == 0 {
        if own.resume >= 2 {
            return Ok(None);
        }
        if own.quiet {
            return Err(ExitCode::from(10));
        }
        if !sessions.is_empty() {
            bu_sys::print!("{}{END}", heading(sessions.len()));
            if show(&sessions, false) {
                bu_sys::print!("Remove dead screens with 'screen -wipe'.{END}");
            }
        }
        return Err(fail(&format!(
            "There is no screen to be {what}{}.",
            wanted
                .map(|wanted| format!(" matching {wanted}"))
                .unwrap_or_default()
        )));
    }
    if own.quiet && own.resume < 3 {
        return Err(ExitCode::from((10 + count).min(255) as u8));
    }
    if !own.quiet {
        sessions.retain(|session| session.state == State::Dead || fits(session));
        bu_sys::print!("There are several suitable screens on:{END}");
        if show(&sessions, false) {
            bu_sys::print!("Remove dead screens with 'screen -wipe'.{END}");
        }
    }
    if own.resume < 3 {
        return Err(fail(several));
    }
    // The youngest one.
    Ok(sessions
        .into_iter()
        .filter(fits)
        .max_by_key(|session| session.time))
}

struct Talk {
    task: u32,
    flags: u32,
    pick: Option<String>,
    escape: Option<String>,
    words: Vec<String>,
}

fn terminal_name(number: i32) -> Option<PathBuf> {
    bu_sys::identity::session::terminal_name(number).map(|name| Path::new("/dev").join(name))
}

/// The modes of the terminal are also for the windows of the server.
fn hello(talk: &Talk, before: Option<Termios>) -> Vec<u8> {
    let mut fields = Fields::default();
    fields.put(GREETING.as_bytes());
    fields.number(talk.task);
    fields.number(talk.flags);
    fields.put(env::var_os("TERM").unwrap_or_default().as_bytes());
    fields.put(terminal_name(0).unwrap_or_default().as_os_str().as_bytes());
    fields.put(
        env::current_dir()
            .unwrap_or_default()
            .as_os_str()
            .as_bytes(),
    );
    for number in front::size() {
        fields.number(number);
    }
    // What is missing is an empty field without the mark of one that is there.
    for word in [&talk.pick, &talk.escape] {
        fields.put(
            &word
                .as_ref()
                .map_or(Vec::new(), |word| text::to_bytes(&format!("={word}"))),
        );
    }
    fields.modes(before);
    fields.number(talk.words.len() as u32);
    for word in &talk.words {
        fields.put(&text::to_bytes(word));
    }
    fields.0
}

/// What the client itself has to do for its server. Only what the client's own environment says is ever run, and in the
/// session of another user nothing is.
pub struct Client {
    lock_program: OsString,
    own: bool,
}

impl Front for Client {
    fn is_own(&self) -> bool {
        self.own
    }

    const LOST: &'static [u8] = b"[screen ended unexpectedly]\r\n";
    const ENDED: &'static [u8] = b"[terminated]\r\n";
    const IS_INTERRUPTED: bool = true;

    fn make_raw(modes: &mut Termios) {
        use bu_sys::{
            screen::{BRKINT, DISABLED},
            terminal::{cc, iflag, lflag, oflag},
        };
        modes.c_iflag &=
            !(BRKINT | iflag::ICRNL | iflag::INLCR | iflag::IGNCR | iflag::ISTRIP | iflag::IXON);
        modes.c_oflag &= !oflag::ONLCR;
        modes.c_lflag &= !(lflag::ICANON | lflag::ECHO | lflag::ISIG | lflag::IEXTEN);
        for key in [
            cc::VINTR,
            cc::VQUIT,
            cc::VKILL,
            cc::VSTART,
            cc::VSTOP,
            cc::VSUSP,
            cc::VREPRINT,
            cc::VDISCARD,
            cc::VWERASE,
            cc::VLNEXT,
        ] {
            modes.c_cc[key] = DISABLED;
        }
        (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (1, 0);
    }

    fn heed(
        &mut self,
        stream: &UnixStream,
        lent: &mut Lent,
        kind: Kind,
        _: &[u8],
    ) -> io::Result<Option<ExitCode>> {
        if kind == Kind::Lock {
            let has_program = !self.lock_program.is_empty() && self.lock_program != "builtin";
            if has_program {
                lent.returned(stream);
            }
            if !has_program || !lock_with(&self.lock_program) {
                // Keys are read one by one, and none of them is a signal.
                lent.read_keys(stream);
                crate::lock::wait();
            }
            lent.go_on(stream);
        }
        Ok(None)
    }
}

/// Lock the terminal with the program of `LOCKPRG`, if that does. The terminal is open again only when it ends without an
/// error.
fn lock_with(program: &OsStr) -> bool {
    let mut has_held = false;
    loop {
        let begin = Instant::now();
        let mut child = Command::new(program);
        launch::ordinary(&mut child, 0, None);
        let why = match child.status() {
            Ok(status) if status.success() => return true,
            Ok(status) => status.to_string(),
            Err(error) => bu_diag::file_error(&error).to_string(),
        };
        // One that ended at once locked nothing. One that was ended later did, and whoever is there now makes up no new key.
        has_held |= begin.elapsed() >= Duration::from_secs(2);
        if !has_held {
            bu_sys::print!("{}: {why}\r\n", program.display());
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Say what is to be done, and do what the server says.
fn talk(folder: &Folder, path: &Path, talk: &Talk) -> ExitCode {
    let gone = || fail("[screen ended unexpectedly]");
    let stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(error) => {
            return fail(&format!(
                "{}: connect: {}",
                path.display(),
                bu_diag::file_error(&error)
            ))
        }
    };
    if !front::is_server_of(&stream, folder.uid) {
        return fail(&format!(
            "The server on {} is another user's.",
            path.display()
        ));
    }
    let frames = match front::meet(&stream, GREETING) {
        Ok(Some(frames)) => frames,
        Ok(None) => {
            return fail(&format!(
                "The session on {} is of another screen: resume it with that one.",
                path.display()
            ))
        }
        Err(_) => return gone(),
    };
    let lent = front::Lent::new(Client::make_raw);
    if front::greet(&stream, &hello(talk, lent.before())).is_err() {
        return gone();
    }
    let lock_program = if folder.foreign {
        OsString::new()
    } else {
        env::var_os("LOCKPRG").unwrap_or_default()
    };
    front::lend(
        &mut Client {
            lock_program,
            own: !folder.foreign,
        },
        &stream,
        frames,
        lent,
    )
    .unwrap_or_else(|_| gone())
}

/// The encoding that is in the flags of a client.
pub fn spoken(flags: u32) -> Encoding {
    Encoding::numbered(flags >> ENCODING).unwrap_or(Encoding::LATIN1)
}

/// How the terminal here writes, by the locale.
fn encoding() -> Encoding {
    let ctype = bu_nls::format::CATEGORIES[0];
    let (name, _) = bu_nls::current(ctype.name);
    let installed = bu_nls::find::Locales::new().load(&name, ctype).ok();
    let set = installed
        .as_ref()
        .map(|file| String::from_utf8_lossy(bu_nls::find::codeset(file, ctype)));
    Encoding::of_locale(&name.to_string_lossy(), set.as_deref())
}

/// Whether there is a terminal to attach to.
fn has_terminal() -> bool {
    io::stdin().is_terminal()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut own = match options(argv) {
        Ok(own) => own,
        Err(status) => return status,
    };
    let (owner, name) = match own
        .name
        .as_ref()
        .or(own.wanted.as_ref())
        .and_then(|name| name.split_once('/'))
    {
        Some((owner, name)) => (
            Some(owner.to_owned()).filter(|owner| !owner.is_empty()),
            Some(name.to_owned()),
        ),
        None => (None, None),
    };
    if name.is_some() {
        if own.name.is_some() {
            own.name = name;
        } else {
            own.wanted = name.filter(|name| !name.is_empty());
        }
    }
    let folder = match folder(owner.as_deref()) {
        Ok(folder) => folder,
        Err(message) => return fail(&message),
    };
    if own.list {
        return list(&own, &folder);
    }
    let named = own.wanted.clone().or_else(|| own.name.clone());
    let flags = if own.utf8 { Encoding::UTF8 } else { encoding() }.number() << ENCODING
        | if own.adapt { ADAPT } else { 0 };
    let inside = env::var_os("STY")
        .filter(|name| !name.is_empty())
        .map(|name| text::from_bytes(name.as_bytes()));
    let mut words = std::mem::take(&mut own.start.words);

    if let Some(task) = own.remote {
        if words.is_empty() {
            return fail("Please specify a command.");
        }
        // Which session it is for: the named one, the one that this is in, or the only one.
        let wanted = named.or_else(|| inside.filter(|_| !own.make));
        let fits = |session: &Session| match (own.detach, own.resume) {
            (1.., 0) => session.is_attached(),
            (0, 1..) => session.is_detached(),
            _ => session.state != State::Dead,
        };
        let sessions = folder.sessions(wanted.as_deref());
        return match fitting(&sessions, wanted.as_deref(), fits)[..] {
            [at] => talk(
                &folder,
                &sessions[at].path,
                &Talk {
                    task,
                    flags,
                    pick: own.pick,
                    escape: None,
                    words,
                },
            ),
            [] => {
                if !sessions.is_empty() && !own.quiet {
                    bu_sys::print!("{}{END}", heading(sessions.len()));
                    show(&sessions, false);
                }
                fail("No screen session found.")
            }
            _ => {
                bu_sys::print!("There are several suitable screens on:{END}");
                show(&sessions, false);
                fail("Use -S to specify a session.")
            }
        };
    }

    if own.detach > 0 && !own.make && own.resume == 0 && !own.multi {
        let session = match choose(
            &own,
            &folder,
            named.as_deref(),
            "detached",
            Session::is_attached,
        ) {
            Ok(Some(session)) => session,
            Ok(None) => return ExitCode::FAILURE,
            Err(status) => return status,
        };
        let power = if own.detach == 2 { POWER } else { 0 };
        let status = talk(
            &folder,
            &session.path,
            &Talk {
                task: DETACH,
                flags: power,
                pick: None,
                escape: None,
                words: Vec::new(),
            },
        );
        if !own.quiet && status == ExitCode::SUCCESS {
            bu_sys::print!(
                "[{} {}detached.]\n{END}",
                shown(&session.name),
                if power != 0 { "power " } else { "" }
            );
        }
        return status;
    }

    let alone = match own.detach {
        0 => 0,
        1 => ALONE,
        _ => ALONE | POWER,
    };
    let resumes = (own.resume > 0 || own.multi) && !own.make;
    if (resumes || own.detach == 0) && !has_terminal() {
        return fail("Must be connected to a terminal.");
    }
    let mut fresh = 0;
    if resumes {
        let fits = |session: &Session| {
            if own.multi || own.detach > 0 {
                session.state != State::Dead
            } else {
                session.is_detached() || folder.foreign && session.state != State::Dead
            }
        };
        match choose(
            &own,
            &folder,
            named.as_deref(),
            if own.multi && own.resume == 0 {
                "attached"
            } else {
                "resumed"
            },
            fits,
        ) {
            Ok(Some(session)) => {
                if inside.as_ref() == Some(&session.name) {
                    return fail("Attaching from inside of screen?");
                }
                return talk(
                    &folder,
                    &session.path,
                    &Talk {
                        task: ATTACH,
                        flags: flags | alone,
                        pick: own.pick,
                        escape: own.start.escape,
                        words: Vec::new(),
                    },
                );
            }
            Ok(None) => {
                fresh = FRESH;
                // There was nothing to detach, and this terminal gets the new session.
                own.detach = 0;
                // The session gets the name that was looked for.
                own.name = own.name.or(own.wanted.take());
            }
            Err(status) => return status,
        }
    } else if let Some(session) =
        inside.filter(|_| !own.make && own.detach == 0 && own.name.is_none())
    {
        // Within a session this is one more window of it.
        let path = folder
            .path
            .join(OsStr::from_bytes(&text::to_bytes(&session)));
        if UnixStream::connect(&path).is_ok() {
            let mut command = vec!["screen".to_owned()];
            if let Some(flow) = own.start.flow {
                command.push(format!("-f{flow}"));
            }
            if own.start.log {
                command.push("-L".to_owned());
            }
            let lines = own.start.lines.map(|lines| lines.to_string());
            for (letter, value) in [
                ("-t", &own.start.title),
                ("-T", &own.start.term),
                ("-h", &lines),
            ] {
                if let Some(value) = value {
                    command.extend([letter.to_owned(), value.clone()]);
                }
            }
            command.append(&mut words);
            return talk(
                &folder,
                &path,
                &Talk {
                    task: COMMAND,
                    flags: flags | WITHIN,
                    pick: None,
                    escape: None,
                    words: command,
                },
            );
        }
    }

    if folder.foreign {
        return fail("Cannot start a session for another user.");
    }
    if let Some(path) = own
        .start
        .config
        .as_ref()
        .filter(|path| fs::File::open(OsStr::from_bytes(&text::to_bytes(path))).is_err())
    {
        bu_sys::eprintln!("Unable to open \"{path}\".");
        return if own.detach > 0 {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    begin(own, folder, words, flags | fresh)
}

/// Start a session. This process waits for it, unless it is to be the server itself.
fn begin(own: Options, folder: Folder, words: Vec<String>, flags: u32) -> ExitCode {
    let host = bu_sys::system_fields()
        .map(|[_, node, ..]| text::from_bytes(node.as_bytes()))
        .unwrap_or_default();
    let host = host.split('.').next().unwrap_or_default().to_owned();
    let tty = if own.detach > 0 {
        None
    } else {
        terminal_name(0)
    };
    let name = own.name.unwrap_or_else(|| {
        let tty = tty
            .as_ref()
            .and_then(|tty| tty.strip_prefix("/dev").ok())
            .map(|tty| text::from_bytes(tty.as_os_str().as_bytes()).replace('/', "-"))
            .unwrap_or_default();
        format!("{tty}.{host}")
    });
    let detached = own.detach > 0;
    let mut start = own.start;
    (
        start.words,
        start.folder,
        start.name,
        start.host,
        start.encoding,
        start.detached,
    ) = (
        words,
        folder.path.clone(),
        name,
        host,
        spoken(flags),
        detached,
    );
    start.size = if detached {
        (80, 24)
    } else {
        let [w, h, ..] = front::size();
        (w as usize, h as usize)
    };
    let failed = |error: io::Error| fail(&format!("fork: {}", bu_diag::file_error(&error)));
    let listen = |start: &Start, pid: u32| {
        let path = folder.path.join(OsStr::from_bytes(&text::to_bytes(&format!(
            "{pid}.{}",
            start.name
        ))));
        // Nobody sees the socket before someone listens on it.
        let hidden = folder.path.join(format!(".{pid}"));
        let listener = front::listen(&hidden)?;
        fs::rename(&hidden, &path)
            .map_err(|error| format!("{}: {}", path.display(), bu_diag::file_error(&error)))?;
        Ok::<_, String>((listener, path))
    };
    if own.detach == 2 {
        // This process is the server, and ends with the session. The end of a terminal must not end it, and so one that cannot
        // leave the terminal's session has a child for that, and waits for it.
        if leads_terminal() {
            return stay_for(|| serve(&listen, start));
        }
        return serve(&listen, start);
    }
    let (mut ours, theirs) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(error) => return failed(error),
    };
    match shell::fork() {
        Err(error) => return failed(error),
        Ok(shell::Fork::Child) => {
            drop(ours);
            let result = listen(&start, std::process::id()).and_then(|(listener, path)| {
                let bytes = path.as_os_str().as_bytes().to_vec();
                io::Write::write_all(&mut &theirs, &[b"+", &bytes[..]].concat())
                    .map_err(|error| error.to_string())?;
                drop(theirs);
                front::leave_terminal(listener)
                    .and_then(|listener| crate::server::run(listener, path, start))
                    .map_err(|error| error.to_string())
            });
            std::process::exit(i32::from(result.is_err()));
        }
        Ok(shell::Fork::Parent(_)) => {}
    }
    drop(theirs);
    let mut told = Vec::new();
    let _ = io::Read::read_to_end(&mut ours, &mut told);
    let Some(path) = told
        .strip_prefix(b"+")
        .map(|path| PathBuf::from(OsString::from_vec(path.to_vec())))
    else {
        return fail(&format!(
            "Cannot make a socket in {}.",
            folder.path.display()
        ));
    };
    talk(
        &folder,
        &path,
        &Talk {
            task: if detached { READY } else { ATTACH },
            flags: flags | FIRST,
            pick: own.pick,
            escape: None,
            words: Vec::new(),
        },
    )
}

type Listening = Result<(UnixListener, PathBuf), String>;

/// Be the server until the session ends.
fn serve(listen: &dyn Fn(&Start, u32) -> Listening, start: Start) -> ExitCode {
    let _ = process::setsid();
    let (listener, path) = match listen(&start, std::process::id()) {
        Ok(all) => all,
        Err(message) => return fail(&message),
    };
    match crate::server::run(listener, path, start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Whether this process leads its group, so that it cannot begin a session, and has a terminal that can hang up.
fn leads_terminal() -> bool {
    shell::own_group() == std::process::id() as i32 && fs::File::open("/dev/tty").is_ok()
}

/// Have a child do something, and end as it does. A request to end goes on to the child, and nothing else does.
fn stay_for(run: impl FnOnce() -> ExitCode) -> ExitCode {
    let failed = |error: io::Error| fail(&format!("fork: {}", bu_diag::file_error(&error)));
    let child = match shell::fork() {
        Err(error) => return failed(error),
        Ok(shell::Fork::Child) => return run(),
        Ok(shell::Fork::Parent(child)) => child,
    };
    let _ = signal::sigaction(signal::SIGTERM, Some(&Sigaction::counted()), None);
    loop {
        match shell::wait(child, true, false) {
            Ok(Some((_, status))) => {
                return ExitCode::from(status.code().map_or(1, |code| code as u8))
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                let _ = signal::kill(child, signal::SIGTERM);
            }
            Ok(None) => {}
            Err(error) => return failed(error),
        }
    }
}
