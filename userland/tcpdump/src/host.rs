//! What this machine says about its interfaces.
use std::io;

const UP: u32 = 1;
const LOOPBACK: u32 = 8;
const RUNNING: u32 = 0x40;
/// The name that stands for all interfaces. Only the packet sockets of Linux and Breenix take
/// from all at once.
pub const ANY: &[u8] = b"any";
pub const HAS_ANY: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

#[derive(Clone, Debug)]
pub struct Device {
    pub name: Vec<u8>,
    pub flags: u32,
    /// Whether something is at the other end, where that is a question.
    pub connected: Option<bool>,
}
impl Device {
    pub fn is_up(&self) -> bool {
        self.flags & UP != 0
    }
    pub fn is_loopback(&self) -> bool {
        self.flags & LOOPBACK != 0
    }
    /// The words after the name in the list of `-D`.
    pub fn words(&self) -> String {
        let mut words = Vec::new();
        for (bit, word) in [(UP, "Up"), (RUNNING, "Running"), (LOOPBACK, "Loopback")] {
            if self.flags & bit != 0 {
                words.push(word);
            }
        }
        match self.connected {
            Some(true) => words.push("Connected"),
            Some(false) => words.push("Disconnected"),
            None => {}
        }
        if words.is_empty() {
            words.push("none");
        }
        format!("[{}]", words.join(", "))
    }
    fn order(&self) -> (bool, bool, bool, u8) {
        let any = self.name == ANY;
        (
            !self.is_up(),
            self.flags & RUNNING == 0,
            self.connected == Some(false),
            match self.flags & LOOPBACK {
                0 if any => 1,
                0 => 0,
                _ => 2,
            },
        )
    }
}

/// All interfaces, with those first that people most likely want.
pub fn devices() -> io::Result<Vec<Device>> {
    let mut found = Vec::new();
    for (name, flags, connected) in system::links()? {
        found.push(Device {
            connected: connected.filter(|_| flags & UP != 0 && flags & LOOPBACK == 0),
            name,
            flags,
        });
    }
    if HAS_ANY {
        found.push(Device {
            name: ANY.into(),
            flags: UP | RUNNING,
            connected: None,
        });
    }
    found.sort_by_key(Device::order);
    Ok(found)
}

/// An interface's first IPv4 address, and its network mask.
pub fn network(name: &[u8]) -> Option<[u32; 2]> {
    use std::net::IpAddr::V4;
    let all = bu_sys::network_interfaces().ok()?;
    all.iter()
        .filter(|entry| entry.name.as_encoded_bytes() == name)
        .find_map(|entry| match (entry.address, entry.mask) {
            (V4(address), V4(mask)) => Some([address.into(), mask.into()]),
            _ => None,
        })
}

pub use system::{index, interface_name, link};

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod system {
    use crate::links;
    use bu_sys::netcfg::{interface, IFREQ};
    use std::io;

    const SIOCGIFNAME: u32 = 0x8910;
    const SIOCGIFFLAGS: u32 = 0x8913;
    const SIOCGIFHWADDR: u32 = 0x8927;
    const SIOCGIFINDEX: u32 = 0x8933;

    fn ask(name: &[u8], request: u32) -> io::Result<[u8; IFREQ]> {
        const ENODEV: i32 = 19;
        let mut record = [0; IFREQ];
        if name.is_empty() || name.len() >= 16 || name.contains(&0) {
            return Err(io::Error::from_raw_os_error(ENODEV));
        }
        record[..name.len()].copy_from_slice(name);
        interface(request, &mut record)?;
        Ok(record)
    }
    /// The name of the interface with this number.
    pub fn interface_name(index: u32) -> Option<Vec<u8>> {
        let mut record = [0; IFREQ];
        record[16..20].copy_from_slice(&index.to_ne_bytes());
        interface(SIOCGIFNAME, &mut record).ok()?;
        let end = record[..16].iter().position(|b| *b == 0)?;
        Some(record[..end].to_vec())
    }
    pub fn index(name: &[u8]) -> io::Result<i32> {
        let record = ask(name, SIOCGIFINDEX)?;
        Ok(i32::from_ne_bytes([
            record[16], record[17], record[18], record[19],
        ]))
    }
    /// The names of all interfaces with their flags, and whether they have a wire that leads
    /// somewhere. The table has a line for each, behind two
    /// lines of titles, and the name ends at the colon.
    pub fn links() -> io::Result<Vec<(Vec<u8>, u32, Option<bool>)>> {
        let table = std::fs::read("/proc/net/dev")?;
        let names = table
            .split(|b| *b == b'\n')
            .skip(2)
            .filter_map(|line| Some(&line[..line.iter().rposition(|b| *b == b':')?]))
            .map(<[u8]>::trim_ascii);
        let mut found = Vec::new();
        for name in names {
            // It can be gone by now.
            if let Ok(record) = ask(name, SIOCGIFFLAGS) {
                let flags = u16::from_ne_bytes([record[16], record[17]]).into();
                found.push((name.to_vec(), flags, Some(flags & super::RUNNING != 0)));
            }
        }
        Ok(found)
    }
    /// The link type that an interface's hardware gives. With `false` its packets are taken
    /// without their header, and get one of ours.
    pub fn link(name: &[u8]) -> io::Result<(u16, bool)> {
        let record = ask(name, SIOCGIFHWADDR)?;
        Ok(match u16::from_ne_bytes([record[16], record[17]]) {
            // Ethernet, and the loopback interface, which has the same header.
            1 | 772 => (links::ETHERNET, true),
            801 => (links::WIFI, true),
            803 => (links::RADIOTAP, true),
            // Tunnels whose packets have no header at all: IPv4, IPv6 in IPv4, and tun(4).
            768 | 776 | 65534 => (links::RAW, true),
            _ => (links::COOKED, false),
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod system {
    use std::io;

    pub fn links() -> io::Result<Vec<(Vec<u8>, u32, Option<bool>)>> {
        bu_sys::interface_flags()
    }
    pub fn index(name: &[u8]) -> io::Result<i32> {
        match links()?.iter().any(|(link, ..)| link == name) {
            true => Ok(0),
            false => Err(io::ErrorKind::NotFound.into()),
        }
    }
    /// Only Linux writes captures that have such numbers.
    pub fn interface_name(_: u32) -> Option<Vec<u8>> {
        None
    }
    /// The device of bpf(4) tells.
    pub fn link(_: &[u8]) -> io::Result<(u16, bool)> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
