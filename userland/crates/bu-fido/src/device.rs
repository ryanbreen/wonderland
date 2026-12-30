//! The keys that are plugged in, and the way to one of them.
use super::hid::{Pipe, Report, REPORT};
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{fs::FileTypeExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// Whether the descriptor of a device's reports (HID 1.11, section 6.2.2) says that it is a security
/// key: its first usage is number 1 of the page 0xf1d0 (CTAP, section 11.2.8.2).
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
            0x08 => return page == 0xf1d0 && number == 1,
            _ => {}
        }
    }
    false
}
/// The keys that this system knows. Linux gives each device of HID a file in /dev, and the folder of
/// the same name in /sys/class/hidraw has its descriptor. No other system here has such files.
pub fn all() -> Vec<PathBuf> {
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
    found
}
/// Whether this system has a way to its security keys at all.
pub const HERE: bool = cfg!(target_os = "linux");

/// An open key: a file of /dev, or a socket behind which a program acts as one.
pub enum Device {
    File(File),
    Socket(UnixStream),
}
impl Device {
    pub fn open(path: &Path) -> io::Result<Self> {
        let kind = fs::metadata(path)?.file_type();
        if kind.is_socket() {
            return UnixStream::connect(path).map(Self::Socket);
        }
        // Nothing else in the file system takes reports.
        if !kind.is_char_device() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let file = File::options().read(true).write(true).open(path);
        file.map(Self::File)
    }
    fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::File(own) => own.as_fd(),
            Self::Socket(own) => own.as_fd(),
        }
    }
}
impl Pipe for Device {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        match self {
            Self::File(own) => {
                // The number of the report stands in front, and a key has only number 0.
                let mut out = [0; 1 + REPORT];
                out[1..].copy_from_slice(report);
                own.write_all(&out)
            }
            Self::Socket(own) => own.write_all(report),
        }
    }
    fn receive(&mut self, wait: Duration) -> io::Result<Option<Report>> {
        let mut report = [0; REPORT];
        let mut ready = [Ready::new(self.fd(), true, false)];
        match wait_ready(&mut ready, Some(wait)) {
            Ok(0) => return Ok(None),
            Err(error) if error.kind() == ErrorKind::Interrupted => return Ok(None),
            done => done?,
        };
        match self {
            // A device gives one report for each call, and a shorter one is none of a key.
            Self::File(own) => match own.read(&mut report)? {
                REPORT => {}
                _ => return Err(ErrorKind::InvalidData.into()),
            },
            Self::Socket(own) => own.read_exact(&mut report)?,
        }
        Ok(Some(report))
    }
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
