//! The keys that are plugged in, and the way to one of them.
use super::hid::{Pipe, Report, REPORT, SILENCE};
use bu_sys::accounts::session::{wait_ready, Ready};
#[cfg(target_os = "macos")]
use bu_sys::hid;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{fs::FileTypeExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// What the first usage of a security key is: number 1 of the page 0xf1d0 (CTAP, section 11.2.8.2).
const USAGE: [i32; 2] = [0xf1d0, 1];

/// Whether the descriptor of a device's reports (HID 1.11, section 6.2.2) says that it is a security
/// key. macOS looks at it itself.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn is_key(descriptor: &[u8]) -> bool {
    let mut rest = descriptor;
    let mut page = 0;
    while let Some((first, own)) = rest.split_first() {
        let size = [0, 1, 2, 4][usize::from(first & 3)];
        let Some((data, own)) = own.split_at_checked(size) else {
            return false;
        };
        rest = own;
        let number = data.iter().rev().fold(0, |all, b| all << 8 | u32::from(*b));
        match first & !3 {
            // A global item with the tag 0, and a local one with the same.
            0x04 => page = number,
            0x08 => return [page, number] == USAGE.map(|own| own as u32),
            _ => {}
        }
    }
    false
}
/// The keys that this system knows. Linux and Breenix give each device of HID a file in /dev, and the
/// folder of the same name in /sys/class/hidraw has its descriptor.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn all() -> io::Result<Vec<PathBuf>> {
    let list = fs::read_dir("/sys/class/hidraw").into_iter().flatten();
    let mut found: Vec<PathBuf> = list
        .flatten()
        .filter(|one| {
            let file = one.path().join("device/report_descriptor");
            fs::read(file).is_ok_and(|text| is_key(&text))
        })
        .map(|one| Path::new("/dev").join(one.file_name()))
        .collect();
    found.sort();
    Ok(found)
}
/// FreeBSD gives a security key a file in /dev/u2f since version 15. Before, and without u2f(4), it is
/// one of the devices of uhid(4) or hidraw(4), which tell their descriptor, and the same one can have
/// both. Without the right to open one of these, nobody can say what it is.
#[cfg(target_os = "freebsd")]
pub fn all() -> io::Result<Vec<PathBuf>> {
    let list = |folder: &str, start: &str| {
        let list = fs::read_dir(folder).into_iter().flatten().flatten();
        let name = |one: &fs::DirEntry| {
            one.file_name()
                .as_encoded_bytes()
                .starts_with(start.as_bytes())
        };
        let mut list: Vec<PathBuf> = list.filter(name).map(|one| one.path()).collect();
        list.sort();
        list
    };
    let mut refused = None;
    let mut is_key = |path: &PathBuf| {
        let file = File::options().read(true).write(true).open(path);
        match file.and_then(|file| bu_sys::hid::descriptor(file.as_fd())) {
            Ok(text) => is_key(&text),
            Err(error) => {
                if error.kind() == ErrorKind::PermissionDenied {
                    let why = format!("{}: Permission denied", path.display());
                    refused.get_or_insert(io::Error::new(error.kind(), why));
                }
                false
            }
        }
    };
    let mut found = list("/dev/u2f", "");
    for start in ["uhid", "hidraw"] {
        if found.is_empty() {
            found = list("/dev", start);
            found.retain(&mut is_key);
        }
    }
    match refused {
        Some(error) if found.is_empty() => Err(error),
        _ => Ok(found),
    }
}
/// macOS has no files for them. A key is the number that it has in the registry of IOKit, in the form
/// in which "hidutil list" shows it.
#[cfg(target_os = "macos")]
pub fn all() -> io::Result<Vec<PathBuf>> {
    let all = hid::all(USAGE)?;
    Ok(all.iter().map(|own| format!("{own:#x}").into()).collect())
}
/// Whether a name is such a number, and which.
pub fn number(path: &Path) -> Option<u64> {
    let text = path.to_str()?.strip_prefix("0x")?;
    let digits = cfg!(target_os = "macos") && text.bytes().all(|b| b.is_ascii_hexdigit());
    u64::from_str_radix(text, 16).ok().filter(|_| digits)
}

/// An open key: a file of /dev, a device of macOS, or a socket behind which a program acts as one.
pub enum Device {
    File(File),
    #[cfg(target_os = "macos")]
    Own(hid::Device),
    Socket(Socket),
}
pub struct Socket {
    stream: UnixStream,
    /// What came of a report, and how much of it that is.
    report: Report,
    came: usize,
}
impl Socket {
    fn new(stream: UnixStream) -> io::Result<Self> {
        Ok(Self {
            stream,
            report: [0; REPORT],
            came: 0,
        })
    }
    /// Whoever does not read has as long for all of this as one who does not write. The system's own
    /// limit can start over with each part that is taken, so no write is long.
    fn send(&mut self, mut report: &[u8]) -> io::Result<()> {
        let since = Instant::now();
        while !report.is_empty() {
            let left = SILENCE.saturating_sub(since.elapsed());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.stream.set_write_timeout(Some(left))?;
            match self.stream.write(&report[..report.len().min(REPORT)]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(size) => report = &report[size..],
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    return Err(ErrorKind::TimedOut.into())
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    /// A socket can give a report in pieces, and this is the time for all of them.
    fn receive(&mut self, wait: Duration) -> io::Result<Option<Report>> {
        let since = Instant::now();
        while is_ready(self.stream.as_fd(), wait.saturating_sub(since.elapsed()))? {
            match self.stream.read(&mut self.report[self.came..])? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                size => self.came += size,
            }
            if self.came == REPORT {
                self.came = 0;
                return Ok(Some(self.report));
            }
        }
        Ok(None)
    }
}
impl Device {
    pub fn open(path: &Path) -> io::Result<Self> {
        #[cfg(target_os = "macos")]
        if let Some(number) = number(path) {
            return hid::Device::open(USAGE, number).map(Self::Own);
        }
        let kind = fs::metadata(path)?.file_type();
        if kind.is_socket() {
            return Socket::new(UnixStream::connect(path)?).map(Self::Socket);
        }
        // Nothing else in the file system takes reports.
        if !kind.is_char_device() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let file = File::options().read(true).write(true).open(path)?;
        // From here on, hidraw(4) takes a report as uhid(4) and u2f(4) do. Those two may refuse this.
        #[cfg(target_os = "freebsd")]
        let _ = bu_sys::hid::descriptor(file.as_fd());
        Ok(Self::File(file))
    }
}
impl Pipe for Device {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        match self {
            Self::File(own) => {
                // The number of the report stands in front, and a key has only number 0. FreeBSD wants
                // none for a device that has no numbers.
                let mut out = [0; 1 + REPORT];
                out[1..].copy_from_slice(report);
                let start = usize::from(cfg!(target_os = "freebsd"));
                // It takes a report as a whole, in one call.
                match own.write(&out[start..])? {
                    0 => Err(ErrorKind::WriteZero.into()),
                    _ => Ok(()),
                }
            }
            #[cfg(target_os = "macos")]
            Self::Own(own) => own.send(report),
            Self::Socket(own) => own.send(report),
        }
    }
    fn receive(&mut self, wait: Duration) -> io::Result<Option<Report>> {
        match self {
            // A device gives one report for each call, and a shorter one is none of a key.
            Self::File(own) => {
                if !is_ready(own.as_fd(), wait)? {
                    return Ok(None);
                }
                let mut report = [0; REPORT];
                match own.read(&mut report)? {
                    REPORT => Ok(Some(report)),
                    _ => Err(ErrorKind::InvalidData.into()),
                }
            }
            #[cfg(target_os = "macos")]
            Self::Own(own) => {
                let report = own.receive(wait)?.map(|own| own.try_into());
                report
                    .transpose()
                    .map_err(|_| ErrorKind::InvalidData.into())
            }
            Self::Socket(own) => own.receive(wait),
        }
    }
}
/// Whether there is something to read within this time. A signal ends the wait.
fn is_ready(fd: BorrowedFd<'_>, wait: Duration) -> io::Result<bool> {
    match wait_ready(&mut [Ready::new(fd, true, false)], Some(wait)) {
        Err(error) if error.kind() == ErrorKind::Interrupted => Ok(false),
        ready => Ok(ready? > 0),
    }
}

#[test]
fn a_report_in_pieces_has_the_time_of_a_whole_one() {
    let (own, mut other) = UnixStream::pair().unwrap();
    let mut device = Device::Socket(Socket::new(own).unwrap());
    let soon = Duration::from_millis(50);
    let since = Instant::now();
    other.write_all(&[7]).unwrap();
    assert!(device.receive(soon).unwrap().is_none());
    other.write_all(&[7; 40]).unwrap();
    assert!(device.receive(soon).unwrap().is_none());
    assert!(since.elapsed() < Duration::from_secs(20));
    // Nothing of it is lost, and nothing of the next one is in it.
    other.write_all(&[[7; 23], [8; 23]].concat()).unwrap();
    assert_eq!(device.receive(soon).unwrap(), Some([7; REPORT]));
    assert!(device.receive(soon).unwrap().is_none());
    drop(other);
    assert!(device.receive(soon).is_err());
}
#[test]
fn a_slow_reader_has_one_time_for_all() {
    let (own, mut other) = UnixStream::pair().unwrap();
    let mut socket = Socket::new(own).unwrap();
    // It takes some of it again and again, and never as much as there is.
    let reader = std::thread::spawn(move || {
        let mut some = [0; 4 * REPORT];
        while other.read(&mut some).unwrap() > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let since = Instant::now();
    let error = socket.send(&vec![7; 16 << 20]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(since.elapsed() < SILENCE + Duration::from_secs(20));
    socket.stream.shutdown(std::net::Shutdown::Both).unwrap();
    reader.join().unwrap();
}
#[test]
fn a_key_is_known_by_its_descriptor() {
    // The example of section 11.2.8.2.
    assert!(is_key(super::fixture::DESCRIPTOR));
    // A mouse, and what is cut short.
    assert!(!is_key(&super::bytes("05010902a1010901a100")));
    for size in 0..5 {
        assert!(!is_key(&super::fixture::DESCRIPTOR[..size]));
    }
}
