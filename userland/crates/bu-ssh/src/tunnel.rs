//! Tunnels: a network device at each end of a connection, and one channel between them that has a
//! packet in each message. The channel and its data are as the ssh of OpenSSH (10.0p2) has them.
use super::wire::Put;
use std::{
    fs::File,
    io::{self, ErrorKind, IoSlice, Read, Write},
    os::fd::{AsFd, BorrowedFd},
};

/// The kind of the channel, and what ChannelTimeout calls it.
pub const KIND: &str = "tun@openssh.com";
pub const TIMEOUT: &str = "tun-connection";
/// The number of a device that the system chooses.
pub const ANY: u32 = 0x7fff_ffff;
/// What goes ahead of a packet: the family of its addresses, by the numbers of OpenBSD.
const FAMILY: usize = 4;
const FAMILIES: [(u8, u32); 2] = [(4, 2), (6, 24)];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layer {
    /// IP packets, for a tun device.
    Packets,
    /// Ethernet frames, for a tap device.
    Frames,
}
impl Layer {
    /// What Tunnel in the configuration of ssh means. None is for no tunnel.
    pub fn named(word: &[u8]) -> Option<Self> {
        match word {
            b"yes" | b"true" | b"point-to-point" => Some(Self::Packets),
            b"ethernet" => Some(Self::Frames),
            _ => None,
        }
    }
    pub fn of(number: u32) -> Option<Self> {
        match number {
            1 => Some(Self::Packets),
            2 => Some(Self::Frames),
            _ => None,
        }
    }
    /// Whether PermitTunnel has a word for it.
    pub fn is_allowed(self, word: &[u8]) -> bool {
        word == b"yes" || Self::named(word) == Some(self)
    }
}
/// What a client adds to the message that opens the channel.
pub fn wanted(layer: Layer, unit: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.number(match layer {
        Layer::Packets => 1,
        Layer::Frames => 2,
    });
    out.number(unit);
    out
}
/// The number of a device, as an option or a line has it.
pub fn unit(text: &[u8]) -> Option<u32> {
    let digits = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    let number = std::str::from_utf8(text).ok().filter(|_| digits)?;
    number.parse().ok().filter(|number| *number < ANY - 1)
}

/// A device that is there as long as this is, unless somebody made it before.
pub struct Tunnel {
    file: File,
    layer: Layer,
    /// The name of its network interface.
    pub name: String,
}
impl Tunnel {
    pub fn open(layer: Layer, unit: u32) -> io::Result<Self> {
        let (file, name) = open(layer, (unit != ANY).then_some(unit))?;
        bu_sys::nonblocking(file.as_fd())?;
        Ok(Self {
            file,
            layer,
            name: String::from_utf8_lossy(&name).into_owned(),
        })
    }
    /// Read a packet to where a message has its data. The size is 0 for one that is too long, or
    /// that is of no known family: such a packet is lost, as on any network.
    pub fn read(&self, room: &mut [u8]) -> io::Result<usize> {
        let ahead = self.ahead();
        // The device can have something in that place too, which is replaced below.
        let start = if OWN_FAMILY.is_some() { 0 } else { ahead };
        let size = match (&self.file).read(&mut room[start..]) {
            // Nobody has given the interface of FreeBSD an address yet.
            Err(e) if cfg!(target_os = "freebsd") && e.raw_os_error() == Some(EHOSTDOWN) => {
                return Err(ErrorKind::WouldBlock.into())
            }
            read => start + read?,
        };
        if size == start {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        // One that fills all of it can have lost its end.
        if size == room.len() {
            return Ok(0);
        }
        if ahead > 0 {
            let Some(family) = room[..size].get(ahead).and_then(|first| family(*first)) else {
                return Ok(0);
            };
            room[..FAMILY].copy_from_slice(&family.to_be_bytes());
        }
        Ok(size)
    }
    /// Give the data of one message to the network here. What the device does not take is lost.
    pub fn write(&self, data: &[u8]) {
        if let Some(packet) = packet(self.layer, data) {
            // A device with a family ahead has its own number for IPv6.
            let own = OWN_FAMILY.filter(|_| self.layer == Layer::Packets);
            let own = own.map(|six| if packet[0] >> 4 == 6 { six } else { 2 }.to_be_bytes());
            let write = || match &own {
                Some(own) => {
                    (&self.file).write_vectored(&[IoSlice::new(own), IoSlice::new(packet)])
                }
                None => (&self.file).write(packet),
            };
            while let Err(e) = write() {
                if e.kind() != ErrorKind::Interrupted {
                    return;
                }
            }
        }
    }
    fn ahead(&self) -> usize {
        match self.layer {
            Layer::Packets => FAMILY,
            Layer::Frames => 0,
        }
    }
}
/// The family of IPv6 for a device of this system, where a device has a family ahead of a packet too.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
const OWN_FAMILY: Option<u32> = Some(bu_sys::packets::IPV6);
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
const OWN_FAMILY: Option<u32> = None;

/// What tun(4) and tap(4) of FreeBSD say while the interface has no address or is down.
const EHOSTDOWN: i32 = 64;

/// An error with the name of the device.
fn named(device: &str, error: io::Error) -> io::Error {
    let why = bu_diag::file_error(&error);
    io::Error::new(error.kind(), format!("{device}: {why}"))
}
/// A device with this number, or with any, and the name of its interface.
#[cfg(target_os = "macos")]
fn open(layer: Layer, unit: Option<u32>) -> io::Result<(File, Vec<u8>)> {
    if layer == Layer::Frames {
        let why = "macOS has no device for Ethernet frames, so a tunnel here is point-to-point";
        return Err(io::Error::new(ErrorKind::Unsupported, why));
    }
    let name = unit.map_or("utun".into(), |unit| format!("utun{unit}"));
    bu_sys::packets::open(unit).map_err(|error| named(&name, error))
}
#[cfg(target_os = "freebsd")]
fn open(layer: Layer, unit: Option<u32>) -> io::Result<(File, Vec<u8>)> {
    let kind = if layer == Layer::Frames { "tap" } else { "tun" };
    let unit_text = unit.map_or(String::new(), |unit| unit.to_string());
    bu_sys::packets::open(layer == Layer::Frames, unit)
        .map_err(|error| named(&format!("/dev/{kind}{unit_text}"), error))
}
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn open(layer: Layer, unit: Option<u32>) -> io::Result<(File, Vec<u8>)> {
    use bu_sys::tuntap::{Device, DEVICE, NO_INFORMATION, TAP, TUN};
    let (prefix, flag) = match layer {
        Layer::Packets => ("tun", TUN),
        Layer::Frames => ("tap", TAP),
    };
    let name = unit.map_or(String::new(), |unit| format!("{prefix}{unit}"));
    let device = Device::open().map_err(|error| named(DEVICE, error))?;
    let name = device.attach(name.as_bytes(), flag | NO_INFORMATION)?;
    Ok((device.into_file(), name))
}
impl AsFd for Tunnel {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}
/// The family of an IP packet, by its first byte.
fn family(first: u8) -> Option<u32> {
    let mut all = FAMILIES.iter();
    all.find_map(|(version, family)| (first >> 4 == *version).then_some(*family))
}
/// The packet in the data of a message, if it is what it says.
fn packet(layer: Layer, data: &[u8]) -> Option<&[u8]> {
    if layer == Layer::Frames {
        return Some(data).filter(|frame| !frame.is_empty());
    }
    let (family, packet) = data.split_first_chunk::<FAMILY>()?;
    let own = self::family(*packet.first()?)?;
    (own == u32::from_be_bytes(*family)).then_some(packet)
}

#[test]
fn a_packet_has_its_family_ahead() {
    let four = [&[0, 0, 0, 2, 0x45][..], &[7; 19]].concat();
    let six = [&[0, 0, 0, 24, 0x60][..], &[7; 39]].concat();
    for data in [&four, &six] {
        assert_eq!(packet(Layer::Packets, data), Some(&data[4..]));
        assert_eq!(packet(Layer::Frames, data), Some(&data[..]));
    }
    // One of another family, one that is none, and none at all.
    let odd = [&four[..4], &six[4..]].concat();
    for data in [&odd[..], &[0, 0, 0, 2, 0x55], &four[..4], &four[..3], b""] {
        assert_eq!(packet(Layer::Packets, data), None);
    }
    assert_eq!(packet(Layer::Frames, b""), None);
}
#[test]
fn a_word_allows_what_it_says() {
    let both = [Layer::Packets, Layer::Frames];
    for (word, want) in [
        (&b"yes"[..], [true, true]),
        (b"point-to-point", [true, false]),
        (b"ethernet", [false, true]),
        (b"no", [false, false]),
    ] {
        assert_eq!(both.map(|layer| layer.is_allowed(word)), want);
    }
    assert_eq!(wanted(Layer::Frames, 4), [0, 0, 0, 2, 0, 0, 0, 4]);
    assert_eq!((unit(b"5"), unit(b"x"), unit(b"")), (Some(5), None, None));
    assert_eq!((unit(b"2147483646"), unit(b"99999999999")), (None, None));
}
