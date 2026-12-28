//! Programs of the far side on the display here (RFC 4254 section 6.3). They get a cookie that is
//! good for nothing but this connection, and the one of the display takes its place here, so that
//! it never leaves this machine.
use crate::{config::Settings, log, options::Plan, place::Place};
use bu_ssh::{config::shown, wire::Put};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, ErrorKind},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt, fs::FileTypeExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The kind of a channel for one connection, and what ChannelTimeout calls it.
pub const X11: &str = "x11";
pub const TIMEOUT: &str = "x11-connection";
/// The request for all of it, as the log calls it.
pub const REQUEST: &str = "X11 forwarding";
/// How connections of the display log in, unless xauth(1) says otherwise.
const COOKIE: &str = "MIT-MAGIC-COOKIE-1";
/// How much longer than here a cookie for untrusted programs is good at the display, in seconds.
const LONGER: u32 = 60;

/// The display that programs of the far side can reach.
pub struct Display {
    pub place: Place,
    screen: u32,
    key: Key,
}
/// How the programs of the far side get in.
#[derive(Clone)]
struct Key {
    method: Vec<u8>,
    /// What the display wants to hear, and what the programs of the far side say.
    real: Vec<u8>,
    fake: Vec<u8>,
    /// When no program that is not trusted gets in any more.
    until: Option<Instant>,
}
impl Key {
    fn is_late(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() >= until)
    }
}
impl Display {
    /// The display of DISPLAY. The log says why there is none.
    pub fn find(plan: &Plan) -> Option<Self> {
        let settings = &plan.settings;
        let name = env::var_os("DISPLAY").unwrap_or_default();
        if name.is_empty() {
            log::debug("X11 forwarding requested but DISPLAY not set");
            return None;
        }
        let Some((place, screen)) = read(name.as_bytes()) else {
            let name = shown(name.as_bytes());
            log::error(&format!(
                "DISPLAY \"{name}\" invalid; disabling X11 forwarding"
            ));
            return None;
        };
        let mut until = None;
        let known = if settings.yes("forwardx11trusted") {
            cookie(settings, None, &name)
        } else {
            let time = settings.number("forwardx11timeout");
            if time > 0 {
                until = Instant::now().checked_add(Duration::from_secs(time.into()));
            }
            let made = made(settings, &name, time);
            if made.is_none() {
                log::error(
                    "Warning: untrusted X11 forwarding setup failed: xauth key data not generated",
                );
                return None;
            }
            made
        };
        if known.is_none() {
            log::error(
                "Warning: No xauth data; using fake authentication data for X11 forwarding.",
            );
        }
        let size = known.as_ref().map_or(16, |(_, real)| real.len());
        let mut fake = vec![0; size];
        if !matches!(bu_sys::random_bytes(&mut fake), Ok(got) if got == size) {
            log::error("Warning: X11 forwarding setup failed: no random bytes");
            return None;
        }
        // A display that asks for no cookie takes this one too.
        let (method, real) = known.unwrap_or_else(|| (COOKIE.into(), fake.clone()));
        Some(Self {
            place,
            screen,
            key: Key {
                method,
                real,
                fake,
                until,
            },
        })
    }
    /// What the request for it says: any number of connections, how they log in, and the screen.
    pub fn request(&self) -> Vec<u8> {
        let mut message = vec![0];
        message.string(&self.key.method);
        let digits = self.key.fake.iter().map(|byte| format!("{byte:02x}"));
        message.string(digits.collect::<String>().as_bytes());
        message.number(self.screen);
        message
    }
    /// Whether its time has an end, and whether that is over.
    pub fn ends(&self) -> bool {
        self.key.until.is_some()
    }
    pub fn is_late(&self) -> bool {
        self.key.is_late()
    }
}

/// Where the display of a name is, and which of its screens the name is for (X(7)).
fn read(name: &[u8]) -> Option<(Place, u32)> {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"-./:_".contains(b);
    if !name.iter().all(plain) {
        return None;
    }
    let at = name.iter().rposition(|b| *b == b':')?;
    let number = |digits: &[u8]| -> Option<u32> {
        let digits = digits.iter().all(u8::is_ascii_digit).then_some(digits)?;
        std::str::from_utf8(digits).ok()?.parse().ok()
    };
    let mut parts = name[at + 1..].splitn(2, |b| *b == b'.');
    let display = number(parts.next()?)?;
    let screen = parts.next().map_or(Some(0), number)?;
    let place = match &name[..at] {
        b"" | b"unix" => Place::Path(format!("/tmp/.X11-unix/X{display}").into_bytes()),
        // launchd(8) of macOS has a socket of its own for each user, and this is its path.
        [b'/', ..] => {
            let kind = Path::new(OsStr::from_bytes(name)).metadata().ok()?;
            kind.file_type().is_socket().then_some(())?;
            Place::Path(name.to_vec())
        }
        host => {
            let port = u16::try_from(display).ok()?.checked_add(6000)?;
            Place::Port(Some(host.to_vec()), port)
        }
    };
    Some((place, screen))
}

/// xauth(1), whose complaints nobody hears.
fn xauth(settings: &Settings) -> Command {
    let path = settings.word("xauthlocation");
    let mut path = Path::new(bu_sys::os_str(path));
    let other = Path::new("/opt/X11/bin/xauth");
    // No program can get into the folder of the usual one there.
    if cfg!(target_os = "macos") && path == Path::new("/usr/bin/xauth") && other.exists() {
        path = other;
    }
    let mut made = Command::new(path);
    made.stdin(Stdio::null()).stderr(Stdio::null());
    made
}
/// How connections to a display log in, as xauth(1) knows, in this file or in that of the user.
fn cookie(settings: &Settings, file: Option<&Path>, name: &OsStr) -> Option<(Vec<u8>, Vec<u8>)> {
    // What the user has is by the name of this machine.
    let near = name.as_bytes().strip_prefix(b"localhost:");
    let near = near.map(|rest| [b"unix:", rest].concat());
    let name = near.as_deref().map_or(name, OsStr::from_bytes);
    let mut command = xauth(settings);
    if let Some(file) = file {
        command.arg("-f").arg(file);
    }
    let told = command.arg("list").arg(name).output().ok()?.stdout;
    let line = told.split(|b| *b == b'\n').next()?;
    let mut words = line
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty());
    let (_, method, digits) = (words.next()?, words.next()?, words.next()?);
    let digit = |b: &u8| (*b as char).to_digit(16).map(|digit| digit as u8);
    let digits: Option<Vec<u8>> = digits.iter().map(digit).collect();
    let digits = digits.filter(|digits| digits.len() % 2 == 0)?;
    let real = digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]);
    Some((method.to_vec(), real.collect()))
}
/// Have the display make a cookie for programs that are not to be trusted. The answer is None if
/// it does not.
fn made(settings: &Settings, name: &OsStr, time: u32) -> Option<(Vec<u8>, Vec<u8>)> {
    let folder = Folder::new().ok()?;
    let file = folder.0.join("xauthfile");
    let mut command = xauth(settings);
    command.arg("-f").arg(&file).arg("generate").arg(name);
    command.args([COOKIE, "untrusted"]);
    // Without a word about it, the display takes 60 seconds. 0 is without an end there too.
    let time = match time {
        0 => 0,
        time => time.saturating_add(LONGER),
    };
    command.args(["timeout", &time.to_string()]);
    let done = command.stdout(Stdio::null()).status().ok()?.success();
    cookie(settings, Some(&file), name).filter(|_| done)
}
/// A folder that is the user's alone, and goes away with all that is in it.
struct Folder(PathBuf);
impl Folder {
    fn new() -> io::Result<Self> {
        loop {
            let mut name = [0; 8];
            if bu_sys::random_bytes(&mut name)? != name.len() {
                return Err(io::Error::other("short random read"));
            }
            let name = format!("ssh-{:016x}", u64::from_ne_bytes(name));
            let path = env::temp_dir().join(name);
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                made => return made.map(|()| Self(path)),
            }
        }
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What looks at the first bytes of a connection to the display: they have to show a cookie that
/// the far side was given, in its time.
pub struct Guard {
    keys: Vec<Key>,
    seen: Vec<u8>,
}
#[derive(Debug, PartialEq)]
pub enum Judged {
    /// More has to come.
    More,
    /// These bytes are for the display, and all that follow them.
    Good(Vec<u8>),
    Wrong,
}
impl Guard {
    pub fn new(displays: &[Display]) -> Self {
        Self {
            keys: displays.iter().map(|one| one.key.clone()).collect(),
            seen: Vec::new(),
        }
    }
    /// Take the next bytes. The first message of X11 has the order of bytes, the version, and the
    /// sizes of a name and of the data for it in 12 bytes, and then both of those, each filled up
    /// to 4 bytes (X Window System Protocol, section 8).
    pub fn hear(&mut self, bytes: &[u8]) -> Judged {
        const HEAD: usize = 12;
        self.seen.extend(bytes);
        let seen = &self.seen;
        let number = |at: usize| -> Option<usize> {
            let pair = [*seen.get(at)?, *seen.get(at + 1)?];
            Some(
                match seen[0] {
                    b'B' => u16::from_be_bytes(pair),
                    _ => u16::from_le_bytes(pair),
                }
                .into(),
            )
        };
        if seen.first().is_some_and(|first| !b"Bl".contains(first)) {
            return Judged::Wrong;
        }
        let (Some(name), Some(data), true) = (number(6), number(8), seen.len() >= HEAD) else {
            return Judged::More;
        };
        let sized = |key: &Key| (name, data) == (key.method.len(), key.fake.len());
        if !self.keys.iter().any(sized) {
            return Judged::Wrong;
        }
        let from = HEAD + name.next_multiple_of(4);
        if seen.len() < from + data.next_multiple_of(4) {
            return Judged::More;
        }
        let fits = |key: &&Key| {
            !key.is_late()
                && seen[HEAD..HEAD + name] == key.method
                && bu_cipher::ct_eq(&seen[from..from + data], &key.fake)
        };
        let Some(key) = self.keys.iter().find(fits) else {
            return Judged::Wrong;
        };
        let mut all = std::mem::take(&mut self.seen);
        all[from..from + data].copy_from_slice(&key.real);
        Judged::Good(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_where_the_display_is() {
        let path = |n: u32| Place::Path(format!("/tmp/.X11-unix/X{n}").into_bytes());
        let port = |host: &str, port| Place::Port(Some(host.into()), port);
        for (name, want) in [
            (":0", Some((path(0), 0))),
            ("unix:12.3", Some((path(12), 3))),
            ("localhost:10.0", Some((port("localhost", 6010), 0))),
            ("::1:1", Some((port("::1", 6001), 0))),
            ("", None),
            ("web", None),
            (":", None),
            (":1x", None),
            (":1.", None),
            ("web:60000", None),
            ("`id`:1", None),
            ("/nowhere/x:0", None),
        ] {
            assert_eq!(read(name.as_bytes()), want, "{name}");
        }
    }

    #[test]
    fn only_the_cookie_of_the_far_side_becomes_the_real_one() {
        let key = |real, first, until| Key {
            method: COOKIE.into(),
            real: vec![real; 16],
            fake: (first..first + 16).collect(),
            until,
        };
        // One session has no end, the time of another is over, and that of a third is not.
        let now = Instant::now();
        let later = now + Duration::from_secs(3600);
        let guard = || Guard {
            keys: vec![
                key(7, 0, None),
                key(8, 100, Some(now)),
                key(9, 200, Some(later)),
            ],
            seen: Vec::new(),
        };
        let first = |order: u8, method: &str, cookie: &[u8]| {
            let size = |n: usize| match order {
                b'B' => (n as u16).to_be_bytes(),
                _ => (n as u16).to_le_bytes(),
            };
            let mut all = vec![order, 0];
            for n in [11, 0, method.len(), cookie.len(), 0] {
                all.extend(size(n));
            }
            for part in [method.as_bytes(), cookie] {
                all.extend(part);
                all.resize(all.len().next_multiple_of(4), 0);
            }
            all
        };
        let fake: Vec<u8> = (0..16).collect();
        let third: Vec<u8> = (200..216).collect();
        assert_eq!(
            guard().hear(&first(b'l', COOKIE, &third)),
            Judged::Good(first(b'l', COOKIE, &[9; 16]))
        );
        let over: Vec<u8> = (100..116).collect();
        assert_eq!(guard().hear(&first(b'l', COOKIE, &over)), Judged::Wrong);
        for order in *b"Bl" {
            let want = first(order, COOKIE, &[7; 16]);
            let mut said = first(order, COOKIE, &fake);
            // In pieces of any size, with more behind it.
            let mut one = guard();
            for byte in &said[..said.len() - 1] {
                assert_eq!(one.hear(&[*byte]), Judged::More);
            }
            assert_eq!(
                one.hear(&said[said.len() - 1..]),
                Judged::Good(want.clone())
            );
            said.extend(b"more");
            assert_eq!(
                guard().hear(&said),
                Judged::Good([&want[..], b"more"].concat())
            );
            let mut near = fake.clone();
            near[15] ^= 1;
            for wrong in [
                first(order, COOKIE, &near),
                first(order, COOKIE, &fake[..8]),
                first(order, "MIT-MAGIC-COOKIE-2", &fake),
                first(order, "", b""),
                first(order, COOKIE, &[7; 16]),
            ] {
                assert_eq!(guard().hear(&wrong), Judged::Wrong);
            }
        }
        assert_eq!(guard().hear(b"GET "), Judged::Wrong);
    }
}
