//! Tunnels: a network device at each end of a connection, and one channel between them that has a
//! packet in each message. The channel and its data are as the ssh of OpenSSH (10.0p2) has them.
use super::wire::Put;
use bu_sys::tuntap::{Device, DEVICE, NO_INFORMATION, TAP, TUN};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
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
        let named = |error: io::Error| {
            let why = bu_diag::file_error(&error);
            io::Error::new(error.kind(), format!("{DEVICE}: {why}"))
        };
        let (prefix, flag) = match layer {
            Layer::Packets => ("tun", TUN),
            Layer::Frames => ("tap", TAP),
        };
        let name = match unit {
            ANY => String::new(),
            unit => format!("{prefix}{unit}"),
        };
        let device = Device::open().map_err(named)?;
        let name = device.become_one(name.as_bytes(), flag | NO_INFORMATION)?;
        let file = device.into_file();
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
        let size = (&self.file).read(&mut room[ahead..])?;
        if size == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        // One that fills all of it can have lost its end.
        if ahead + size == room.len() {
            return Ok(0);
        }
        if ahead > 0 {
            let Some(family) = family(room[ahead]) else {
                return Ok(0);
            };
            room[..FAMILY].copy_from_slice(&family.to_be_bytes());
        }
        Ok(ahead + size)
    }
    /// Give the data of one message to the network here. What the device does not take is lost.
    pub fn write(&self, data: &[u8]) {
        if let Some(packet) = packet(self.layer, data) {
            while let Err(e) = (&self.file).write(packet) {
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
