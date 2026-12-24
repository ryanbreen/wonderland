//! Where the functions come from: the kernel's /proc/bus/pci with what
//! /sys/bus/pci adds to it (proc(5), sysfs-pci), or a dump of -x that -F names.
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

/// A domain, bus, slot, and function.
type Address = (u32, u8, u8, u8);

pub struct Function {
    pub domain: u32,
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    /// At least the 64 bytes of the standard header, filled up with zeros.
    pub raw: Vec<u8>,
    /// How many of those bytes were really read.
    pub known: usize,
    pub system: System,
}

/// What the kernel says besides the function's own registers.
#[derive(Default)]
pub struct System {
    pub driver: Option<String>,
    pub label: Option<String>,
    pub slot: Option<String>,
    pub numa: Option<String>,
    pub group: Option<String>,
    pub interrupt: Option<u32>,
    /// Start, end, and flags: six base registers, then the expansion ROM.
    pub resources: Option<Vec<[u64; 3]>>,
}

impl Function {
    fn new(address: Address, mut raw: Vec<u8>) -> Self {
        let known = raw.len();
        raw.resize(known.max(64), 0);
        Self {
            domain: address.0,
            bus: address.1,
            slot: address.2,
            function: address.3,
            raw,
            known,
            system: System::default(),
        }
    }
    pub fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.raw[at], self.raw[at + 1]])
    }
    pub fn long(&self, at: usize) -> u32 {
        u32::from(self.word(at)) | u32::from(self.word(at + 2)) << 16
    }
    pub fn chip(&self) -> (u16, u16) {
        (self.word(0), self.word(2))
    }
    pub fn header(&self) -> u8 {
        self.raw[14] & 0x7f
    }
    /// The capabilities below 256 bytes, each offset once, and how the list ended.
    pub fn capabilities(&self) -> (Vec<usize>, Ending) {
        let mut found = Vec::new();
        if self.word(6) & 16 == 0 {
            return (found, Ending::Whole);
        }
        let mut next = self.raw[if self.header() == 2 { 20 } else { 52 }] & !3;
        while next != 0 {
            let at = usize::from(next);
            if self.raw.get(at) == Some(&0xff) {
                return (found, Ending::Broken(at));
            }
            if found.contains(&at) {
                return (found, Ending::Looped(at));
            }
            if at + 4 > self.known {
                return (found, Ending::Denied);
            }
            found.push(at);
            next = self.raw[at + 1] & !3;
        }
        (found, Ending::Whole)
    }
    /// The codes of the board that the chip is on (PCI Local Bus 3.0 section
    /// 6.2.4, and the subsystem capability of a bridge).
    pub fn board(&self) -> Option<(u16, u16)> {
        let at = match self.header() {
            0 => 44,
            1 => {
                let (found, _) = self.capabilities();
                let at = found.into_iter().find(|&at| self.raw[at] == 0x0d)?;
                (at + 8 <= self.known).then_some(at + 4)?
            }
            2 if self.known >= 128 => 64,
            _ => return None,
        };
        let board = (self.word(at), self.word(at + 2));
        (!matches!(board.0, 0 | 0xffff)).then_some(board)
    }
}

pub enum Ending {
    Whole,
    Denied,
    Looped(usize),
    Broken(usize),
}

/// `[domain:]bus:slot.function`, all hexadecimal.
fn address(text: &str) -> Option<Address> {
    let hex = |s: &str, most: usize| {
        (!s.is_empty() && s.len() <= most && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(s, 16).ok())
            .flatten()
    };
    let (rest, function) = text.rsplit_once('.')?;
    let (rest, slot) = rest.rsplit_once(':')?;
    let (domain, bus) = match rest.rsplit_once(':') {
        Some((domain, bus)) => (hex(domain, 8)?, bus),
        None => (0, rest),
    };
    let slot = hex(slot, 2).filter(|&n| n < 32)? as u8;
    let function = hex(function, 1).filter(|&n| n < 8)? as u8;
    Some((domain, hex(bus, 2)? as u8, slot, function))
}

fn sort(functions: &mut [Function]) {
    functions.sort_by_key(|f| (f.domain, f.bus, f.slot, f.function));
}

/// Read a dump: a line that starts with an address, then lines of bytes.
/// Anything else outside a function is passed over.
pub fn dump(text: &[u8]) -> Result<Vec<Function>, ()> {
    let mut found: Vec<(Address, Vec<u8>)> = Vec::new();
    let mut inside = false;
    for line in String::from_utf8_lossy(text).lines() {
        let (first, rest) = line.split_once(' ').unwrap_or(("", ""));
        if let Some(address) = address(first) {
            found.push((address, Vec::new()));
            inside = true;
            continue;
        }
        let offset = first
            .strip_suffix(':')
            .filter(|s| (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if line.is_empty() || !inside {
            inside = false;
            continue;
        }
        let (Some(offset), Some((_, raw))) = (offset, found.last_mut()) else {
            continue;
        };
        let mut at = usize::from_str_radix(offset, 16).map_err(drop)?;
        for byte in rest.split_whitespace() {
            if byte.len() != 2 || at >= 4096 {
                return Err(());
            }
            let byte = u8::from_str_radix(byte, 16).map_err(drop)?;
            raw.resize(raw.len().max(at + 1), 0);
            raw[at] = byte;
            at += 1;
        }
    }
    let mut found: Vec<_> = found
        .into_iter()
        .map(|(address, raw)| Function::new(address, raw))
        .collect();
    sort(&mut found);
    Ok(found)
}

fn text(path: PathBuf) -> Option<String> {
    let text = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&text).trim_end().to_owned())
}

fn link(path: PathBuf) -> Option<String> {
    let to = fs::read_link(path).ok()?;
    Some(to.file_name()?.to_string_lossy().into_owned())
}

/// The numbers of the slots that the machine labels, by domain, bus, and slot.
fn labeled(root: &Path) -> HashMap<String, String> {
    let Ok(slots) = fs::read_dir(root.join("sys/bus/pci/slots")) else {
        return HashMap::new();
    };
    slots
        .flatten()
        .filter_map(|slot| {
            let address = text(slot.path().join("address"))?;
            Some((address, slot.file_name().to_string_lossy().into_owned()))
        })
        .collect()
}

fn system(at: &Path) -> System {
    let resources = text(at.join("resource")).map(|rows| {
        rows.lines()
            .map(|row| {
                let mut row = row.split_whitespace().map(|n| {
                    u64::from_str_radix(n.trim_start_matches("0x"), 16).unwrap_or_default()
                });
                [(); 3].map(|()| row.next().unwrap_or_default())
            })
            .collect()
    });
    System {
        driver: link(at.join("driver")),
        label: text(at.join("label")).filter(|s| !s.is_empty()),
        slot: None,
        numa: text(at.join("numa_node")).filter(|s| !s.starts_with('-')),
        group: link(at.join("iommu_group")),
        interrupt: text(at.join("irq")).and_then(|s| s.parse().ok()),
        resources,
    }
}

/// Breenix names a bus with two digits, and Linux adds the domain where there is one.
pub fn kernel(root: &Path, drivers: bool) -> io::Result<Vec<Function>> {
    let devices = root.join("sys/bus/pci/devices");
    let slots = labeled(root);
    let table = match fs::read_to_string(root.join("proc/breenix/pci-drivers")) {
        Err(e) if drivers && !devices.exists() => return Err(e),
        table => table.unwrap_or_default(),
    };
    let mut found = Vec::new();
    for bus in fs::read_dir(root.join("proc/bus/pci"))? {
        let bus = bus?;
        let bus_name = bus.file_name();
        let Some(bus_name) = bus_name.to_str() else {
            continue;
        };
        if !bus.path().is_dir() {
            continue;
        }
        for file in fs::read_dir(bus.path())? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            let Some(address) = address(&format!("{bus_name}:{name}")) else {
                continue;
            };
            let raw = fs::read(file.path())?;
            if raw.len() < 64 {
                return Err(io::Error::other("short PCI configuration header"));
            }
            let mut function = Function::new(address, raw);
            let (domain, bus, slot, number) = address;
            let place = format!("{domain:04x}:{bus:02x}:{slot:02x}");
            function.system = system(&devices.join(format!("{place}.{number}")));
            function.system.slot = slots.get(&place).cloned();
            let short = format!("{bus:02x}:{slot:02x}.{number} ");
            if let Some(driver) = table.lines().find_map(|line| line.strip_prefix(&short)) {
                function.system.driver = Some(driver.to_owned());
            }
            function
                .system
                .driver
                .take_if(|driver| matches!(driver.as_str(), "" | "-"));
            found.push(function);
        }
    }
    sort(&mut found);
    Ok(found)
}
