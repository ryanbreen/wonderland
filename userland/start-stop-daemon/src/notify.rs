//! --notify-await: the part of the readiness protocol of sd_notify(3) that
//! start-stop-daemon(8) names. The program writes `NAME=VALUE` lines to a
//! datagram socket whose path is in NOTIFY_SOCKET.
use crate::{fatal, options::Options, watch, Failure};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::{
        fs::{chown, DirBuilderExt, PermissionsExt},
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The socket, in a directory that only the program's user can enter. Dropping
/// it removes both.
pub struct Listener {
    socket: UnixDatagram,
    pub path: PathBuf,
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        if let Some(directory) = self.path.parent() {
            let _ = fs::remove_dir(directory);
        }
    }
}

/// What one datagram asks for.
#[derive(Debug, PartialEq)]
enum News {
    Ready,
    /// Count the time from now, up to this.
    Extend(Duration),
    /// The program gives up, for the reason that this errno names.
    Failed(i32),
    Nothing,
}

fn read(datagram: &[u8]) -> News {
    let mut news = News::Nothing;
    for line in datagram.split(|&b| b == b'\n') {
        let mut parts = line.splitn(2, |&b| b == b'=');
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let number = std::str::from_utf8(value)
            .ok()
            .and_then(|text| text.parse::<u64>().ok());
        match (name, number) {
            (b"READY", Some(1)) => return News::Ready,
            (b"ERRNO", number) => {
                let errno = number.and_then(|n| i32::try_from(n).ok());
                return News::Failed(errno.unwrap_or(0));
            }
            (b"EXTEND_TIMEOUT_USEC", Some(time)) => {
                news = News::Extend(Duration::from_micros(time));
            }
            _ => {}
        }
    }
    news
}

impl Listener {
    pub fn new(options: &Options) -> Result<Self, Failure> {
        let failed =
            |e: &io::Error| fatal("cannot create notification socket", OsStr::new(""), Some(e));
        // The original uses /run where it can write to it.
        let make = |base: &Path| {
            let mut random = [0; 8];
            bu_sys::random_bytes(&mut random)?;
            let directory = base.join(format!(".s-s-d-notify.{:016x}", u64::from_ne_bytes(random)));
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .map(|()| directory)
        };
        let directory = make(Path::new("/run")).or_else(|_| make(&std::env::temp_dir()));
        let directory = directory.map_err(|e| failed(&e))?;
        let path = directory.join("notify");
        let socket = UnixDatagram::bind(&path).map_err(|e| {
            let _ = fs::remove_dir(&directory);
            failed(&e)
        })?;
        let listener = Self { socket, path };
        let uid = options.run_as.as_ref().map(|user| user.uid);
        let gid = options.group.as_ref().map(|group| group.id);
        let gid = gid.or(options.run_as.as_ref().map(|user| user.gid));
        fs::set_permissions(&listener.path, fs::Permissions::from_mode(0o660))
            .and_then(|()| match (uid, gid) {
                (None, None) => Ok(()),
                _ => chown(&listener.path, uid, gid).and_then(|()| chown(&directory, uid, gid)),
            })
            .map_err(|e| failed(&e))?;
        Ok(listener)
    }

    /// Wait until the program says that it is ready.
    pub fn wait(&self, options: &Options) -> Result<(), Failure> {
        let mut time = options.notify_timeout;
        let mut start = Instant::now();
        let seconds = time.as_secs();
        watch(
            options.level,
            format_args!("Waiting for notifications... (timeout {seconds}sec 0nsec)"),
        );
        let mut buffer = [0; 4096];
        loop {
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(Failure::Fatal(
                    "timed out waiting for a notification".into(),
                ));
            }
            let received = self
                .socket
                .set_read_timeout(Some(left))
                .and_then(|()| self.socket.recv(&mut buffer));
            let length = match received {
                Ok(length) => length,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(e) => {
                    return Err(fatal(
                        "cannot receive notification",
                        OsStr::new(""),
                        Some(&e),
                    ))
                }
            };
            watch(options.level, "Child sent some notification...");
            match read(&buffer[..length]) {
                News::Ready => {
                    watch(options.level, "-> Notification => ready for service.");
                    return Ok(());
                }
                News::Extend(more) => {
                    time = more;
                    start = Instant::now();
                }
                News::Failed(errno) => {
                    let error = (errno != 0).then(|| io::Error::from_raw_os_error(errno));
                    let what = "program failed to initialize";
                    return Err(fatal(what, OsStr::new(""), error.as_ref()));
                }
                News::Nothing => {}
            }
        }
    }
}

/// The variable that names the socket to the program.
pub const VARIABLE: &str = "NOTIFY_SOCKET";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_answer_of_a_datagram_counts() {
        assert_eq!(read(b"READY=1\nSTATUS=ok"), News::Ready);
        assert_eq!(read(b"STATUS=ok\nREADY=1\n"), News::Ready);
        assert_eq!(read(b"READY=0"), News::Nothing);
        assert_eq!(read(b"ERRNO=2"), News::Failed(2));
        assert_eq!(read(b"ERRNO=x"), News::Failed(0));
        assert_eq!(
            read(b"EXTEND_TIMEOUT_USEC=5"),
            News::Extend(Duration::from_micros(5))
        );
        for nothing in [&b""[..], b"READY", b"\xff=1", b"EXTEND_TIMEOUT_USEC=x"] {
            assert_eq!(read(nothing), News::Nothing);
        }
    }

    #[test]
    fn a_socket_and_its_directory_go_with_the_listener() {
        let args: Vec<std::ffi::OsString> = ["-S", "-x", "/bin/sh"].map(Into::into).to_vec();
        let parsed = bu_opt::getopt_native(crate::options::TABLE, &args).unwrap();
        let options = Options::read(&parsed).unwrap();
        let listener = Listener::new(&options).unwrap();
        let path = listener.path.clone();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        let program = UnixDatagram::unbound().unwrap();
        program.send_to(b"READY=1", &path).unwrap();
        listener.wait(&options).unwrap();
        drop(listener);
        assert!(!path.parent().unwrap().exists());
        assert!(path.ends_with("notify"));
    }
}
