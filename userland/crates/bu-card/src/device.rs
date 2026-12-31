//! The readers of this system, and the way to one of them.
use super::{
    ccid::{Ccid, Pipe, Shape},
    command::{Card, Link},
    pcsc, Fault, Result,
};
use bu_sys::usb;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::FileTypeExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// A reader that is plugged in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reader {
    /// Vendor, product, serial number, and which of several slots, or the path of a socket, or what
    /// the service of the system calls it.
    pub name: String,
    place: Place,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// The file of a device, and the interface that is the reader.
    Usb(PathBuf, Interface),
    Socket(PathBuf),
    /// One that the system's own service has, which `name` is its name for.
    Service,
}
/// An interface for smart cards of a device on USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface {
    number: u8,
    into: u8,
    out: u8,
    shape: Shape,
}
/// The interfaces for smart cards in a configuration of a device, by its descriptors: class 11
/// (section 4.3 of the specification for readers), the descriptor of the class, and two bulk pipes.
/// The other configurations are not in use, and their pipes may be another interface's in this one.
pub fn interfaces(raw: &[u8], configuration: u8) -> Vec<Interface> {
    const CONFIGURATION: u8 = 2;
    const INTERFACE: u8 = 4;
    const ENDPOINT: u8 = 5;
    const CARDS: u8 = 11;
    let mut out = Vec::new();
    let mut now: Option<(u8, Option<Shape>, [Option<u8>; 2])> = None;
    let mut rest = raw;
    let mut in_use = false;
    let mut end = |own: &mut Option<(u8, Option<Shape>, [Option<u8>; 2])>| {
        if let Some((number, Some(shape), [Some(into), Some(way)])) = own.take() {
            let own = Interface {
                number,
                into,
                out: way,
                shape,
            };
            out.push(own);
        }
    };
    while let [size, kind, ..] = rest {
        let Some((own, next)) = rest.split_at_checked(usize::from(*size).max(2)) else {
            break;
        };
        rest = next;
        match (kind, own) {
            (&CONFIGURATION, _) => {
                end(&mut now);
                in_use = own.get(5) == Some(&configuration);
            }
            (&INTERFACE, [_, _, number, 0, _, CARDS, ..]) if in_use => {
                end(&mut now);
                now = Some((*number, None, [None, None]));
            }
            (&INTERFACE, _) => end(&mut now),
            // The lowest bits of the attributes say that it is a bulk pipe.
            (&ENDPOINT, [_, _, address, way, ..]) if way & 3 == 2 => {
                if let Some((_, _, pipes)) = &mut now {
                    pipes[usize::from(address & 0x80 == 0)].get_or_insert(*address);
                }
            }
            _ => {
                if let (Some((_, shape @ None, _)), Some(own)) = (&mut now, Shape::read(own)) {
                    *shape = Some(own);
                }
            }
        }
    }
    end(&mut now);
    out
}

/// The readers that are plugged in. One that a program can have by itself comes first, and can be
/// there a second time as one of the service.
pub fn readers() -> Vec<Reader> {
    let mut all = devices();
    all.extend(pcsc::readers().into_iter().map(|name| Reader {
        name,
        place: Place::Service,
    }));
    all
}
/// The readers of USB that this system lists. Only Linux and Breenix let a program have a
/// device.
fn devices() -> Vec<Reader> {
    let list = fs::read_dir("/sys/bus/usb/devices").into_iter().flatten();
    let mut out = Vec::new();
    for entry in list.flatten() {
        let place = entry.path();
        let text = |name: &str| {
            let raw = fs::read_to_string(place.join(name)).ok()?;
            Some(raw.trim().to_string())
        };
        let Ok(raw) = fs::read(place.join("descriptors")) else {
            continue;
        };
        let number = |name: &str| text(name)?.parse::<u32>().ok();
        let (Some(bus), Some(device)) = (number("busnum"), number("devnum")) else {
            continue;
        };
        // What the kernel has chosen. A device without a configuration has no text here.
        let chosen = text("bConfigurationValue").and_then(|own| own.parse().ok());
        let Some(chosen) = chosen else {
            continue;
        };
        let file = PathBuf::from(format!("/dev/bus/usb/{bus:03}/{device:03}"));
        let part = |name: &str| text(name).unwrap_or_default();
        let serial = Some(part("serial")).filter(|own| !own.is_empty());
        let serial = serial.unwrap_or_else(|| "X".into());
        for (at, own) in interfaces(&raw, chosen).into_iter().enumerate() {
            let name = format!("{}:{}:{serial}:{at}", part("idVendor"), part("idProduct"));
            out.push(Reader {
                name: name.to_uppercase(),
                place: Place::Usb(file.clone(), own),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}
/// The readers of a name, which is the path of a socket, the name that `readers` gives, or the
/// beginning of one. Without a name these are all.
pub fn named(name: Option<&str>) -> Vec<Reader> {
    if let Some(path) = name.filter(|own| own.starts_with('/')) {
        let kind = fs::metadata(path).map(|own| own.file_type());
        let there = kind.is_ok_and(|own| own.is_socket());
        let own = there.then(|| Reader {
            name: path.into(),
            place: Place::Socket(path.into()),
        });
        return own.into_iter().collect();
    }
    let wanted = name.unwrap_or_default().to_uppercase();
    let mut all = readers();
    all.retain(|own| own.name.to_uppercase().starts_with(&wanted));
    all
}
impl Reader {
    pub fn open(&self) -> Result<Card> {
        let (pipe, shape): (Box<dyn Pipe>, Shape) = match &self.place {
            Place::Usb(file, own) => (Box::new(Usb::open(file, *own)?), own.shape),
            Place::Service => return Card::start(pcsc::link(&self.name)?, self.name.clone()),
            Place::Socket(path) => {
                let mut stream = UnixStream::connect(path)?;
                // A reader that serves someone else says nothing.
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut raw = [0; Shape::SIZE];
                match stream.read_exact(&mut raw) {
                    Err(error) if is_late(&error) => return Err(Fault::Busy),
                    done => done?,
                }
                let shape = Shape::read(&raw).ok_or(Fault::Unsupported)?;
                (Box::new(Socket(stream)), shape)
            }
        };
        let link: Box<dyn Link> = Box::new(Ccid::new(pipe, shape));
        Card::start(link, self.name.clone())
    }
}
fn is_late(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// A program that acts as a reader. It sends its class descriptor, and then only messages.
struct Socket(UnixStream);
impl Pipe for Socket {
    fn send(&mut self, message: &mut [u8]) -> io::Result<()> {
        self.0.set_write_timeout(Some(Duration::from_secs(20)))?;
        self.0.write_all(message)
    }
    fn receive(&mut self, room: &mut [u8], missing: usize, wait: Duration) -> io::Result<usize> {
        self.0.set_read_timeout(Some(wait))?;
        let end = room.len().min(missing);
        match self.0.read(&mut room[..end]) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Err(error) if is_late(&error) => Err(ErrorKind::TimedOut.into()),
            done => done,
        }
    }
}

struct Usb {
    file: File,
    own: Interface,
}
impl Usb {
    fn open(place: &Path, own: Interface) -> Result<Self> {
        const BUSY: i32 = 16;
        let file = File::options().read(true).write(true).open(place)?;
        match usb::claim_interface(file.as_fd(), own.number, true) {
            Err(error) if error.raw_os_error() == Some(BUSY) => return Err(Fault::Busy),
            done => done?,
        }
        Ok(Self { file, own })
    }
}
impl Drop for Usb {
    fn drop(&mut self) {
        let _ = usb::claim_interface(self.file.as_fd(), self.own.number, false);
    }
}
impl Pipe for Usb {
    fn send(&mut self, message: &mut [u8]) -> io::Result<()> {
        let wait = Duration::from_secs(5);
        let mut at = 0;
        while at < message.len() {
            let size = usb::bulk(self.file.as_fd(), self.own.out, &mut message[at..], wait)?;
            if size == 0 {
                return Err(ErrorKind::WriteZero.into());
            }
            at += size;
        }
        // A transfer ends with a packet that is not full (USB 2.0, section 5.8.3). Packets have 64
        // bytes or 512, and an empty one after a full one of 64 does no harm.
        if message.len() % 64 == 0 {
            usb::bulk(self.file.as_fd(), self.own.out, &mut [], wait)?;
        }
        Ok(())
    }
    fn receive(&mut self, room: &mut [u8], _missing: usize, wait: Duration) -> io::Result<usize> {
        usb::bulk(self.file.as_fd(), self.own.into, room, wait)
    }
    fn drain(&mut self) {
        // A program that ended in the middle of an exchange leaves an answer behind.
        let mut room = [0; 512];
        for _ in 0..256 {
            let own = usb::bulk(
                self.file.as_fd(),
                self.own.into,
                &mut room,
                Duration::from_millis(10),
            );
            if !own.is_ok_and(|size| size > 0) {
                break;
            }
        }
    }
}
