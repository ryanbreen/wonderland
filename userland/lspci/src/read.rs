//! Where the functions come from: the kernel's /proc/bus/pci with what
//! /sys/bus/pci adds to it (proc(5), sysfs-pci), or a dump of -x that -F names.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io,
    os::unix::fs::FileExt,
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
    /// What the modules of the kernel match to say that they drive it.
    alias: Option<String>,
    pub modules: Vec<String>,
    /// The file of the vital product data, which takes the device a while.
    pub product: Option<PathBuf>,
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
    /// Read registers that are not known yet, up to `end` or to where the file ends.
    fn read(&mut self, file: &File, mut at: usize, end: usize) -> io::Result<()> {
        self.raw.resize(self.raw.len().max(end), 0);
        while at < end {
            match file.read_at(&mut self.raw[at..end], at as u64) {
                Ok(0) => break,
                Ok(count) => {
                    at += count;
                    self.known = self.known.max(at);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    /// A function takes its time to answer, so read no more than `need` asks for.
    fn fill(&mut self, file: &File, need: Need) -> io::Result<()> {
        self.read(file, 0, 64)?;
        let bytes = match need.bytes {
            // The codes of the board, which only the header of a device holds.
            0..=64 if need.board && self.header() == 1 => 256,
            0..=128 if self.header() == 2 => 128,
            bytes => bytes,
        };
        self.read(file, 64, bytes)?;
        let Some(each) = need.extended else {
            return Ok(());
        };
        let (found, _) = self.capabilities();
        if bytes > 256 || !found.iter().any(|&at| matches!(self.raw[at], 7 | 0x10)) {
            return Ok(());
        }
        // Follow the list from header to header, and pass over what lies between.
        let mut at = 256;
        let mut seen = [false; 1024];
        while at >= 256 && !std::mem::replace(&mut seen[at / 4], true) {
            self.read(file, at, (at + each).min(4096))?;
            match self.long(at) {
                0 | 0xffff_ffff => break,
                header => at = header as usize >> 20 & !3,
            }
        }
        if self.known > 256 {
            self.raw.resize(4096, 0);
            self.known = 4096;
        }
        Ok(())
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

/// What an answer needs.
#[derive(Clone, Copy)]
pub struct Need {
    pub bytes: usize,
    pub board: bool,
    /// How many bytes of each extended capability, where the details are shown.
    pub extended: Option<usize>,
    /// The drivers, and what the machine calls each function.
    pub drivers: bool,
    /// The slots, nodes, and groups.
    pub place: bool,
    pub modules: bool,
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

fn system(at: &Path, need: Need) -> System {
    let mut known = System {
        driver: link(at.join("driver")),
        label: text(at.join("label")).filter(|s| !s.is_empty()),
        alias: text(at.join("modalias"))
            .and_then(|alias| Some(alias.strip_prefix("pci:v")?.to_owned())),
        ..System::default()
    };
    if need.place {
        known.numa = text(at.join("numa_node")).filter(|s| !s.starts_with('-'));
        known.group = link(at.join("iommu_group"));
    }
    if need.extended.is_some() {
        known.interrupt = text(at.join("irq")).and_then(|s| s.parse().ok());
        known.product = Some(at.join("vpd"));
        known.resources = text(at.join("resource")).map(|rows| {
            rows.lines()
                .map(|row| {
                    let mut row = row.split_whitespace().map(|n| {
                        u64::from_str_radix(n.trim_start_matches("0x"), 16).unwrap_or_default()
                    });
                    [(); 3].map(|()| row.next().unwrap_or_default())
                })
                .collect()
        });
    }
    known
}

/// Give each function the modules that say they can drive it, in the kernel's
/// order: a line of modules.alias(5) has a pattern, where `*` stands for any
/// text, and a name. Few patterns name a maker and a chip that the machine has.
fn modules(root: &Path, functions: &mut [Function]) {
    let release = text(root.join("proc/sys/kernel/osrelease")).unwrap_or_default();
    let list = root.join("lib/modules").join(release).join("modules.alias");
    let list = fs::read_to_string(list).unwrap_or_default();
    // The eight digits of the maker, a `d`, and the eight of the chip.
    let chips: HashSet<String> = functions
        .iter()
        .filter_map(|f| Some(f.system.alias.as_ref()?.get(..17)?.to_owned()))
        .collect();
    for line in list.lines() {
        let Some(line) = line.strip_prefix("alias pci:v") else {
            continue;
        };
        if matches!(line.get(..17), Some(chip) if !chip.contains('*') && !chips.contains(chip)) {
            continue;
        }
        let Some((pattern, name)) = line.split_once(' ') else {
            continue;
        };
        for system in functions.iter_mut().map(|f| &mut f.system) {
            let alias = system.alias.as_deref().unwrap_or_default();
            if matches(pattern, alias) && !system.modules.iter().any(|known| known == name) {
                system.modules.push(name.to_owned());
            }
        }
    }
}

fn matches(pattern: &str, mut text: &str) -> bool {
    let Some((first, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(after) = text.strip_prefix(first) else {
        return false;
    };
    text = after;
    let (middle, last) = rest.rsplit_once('*').unwrap_or(("", rest));
    for part in middle.split('*').filter(|part| !part.is_empty()) {
        let Some(at) = text.find(part) else {
            return false;
        };
        text = &text[at + part.len()..];
    }
    text.ends_with(last)
}

/// Breenix names a bus with two digits, and Linux adds the domain where there is one.
pub fn kernel(root: &Path, need: Need) -> io::Result<Vec<Function>> {
    let devices = root.join("sys/bus/pci/devices");
    let slots = match need.place {
        true => labeled(root),
        false => HashMap::new(),
    };
    let table = match fs::read_to_string(root.join("proc/breenix/pci-drivers")) {
        Err(e) if need.drivers && !devices.exists() => return Err(e),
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
            let mut function = Function::new(address, Vec::new());
            function.fill(&File::open(file.path())?, need)?;
            if function.known < 64 {
                return Err(io::Error::other("short PCI configuration header"));
            }
            let (domain, bus, slot, number) = address;
            let place = format!("{domain:04x}:{bus:02x}:{slot:02x}");
            if need.drivers {
                let at = devices.join(format!("{place}.{number}"));
                function.system = system(&at, need);
                function.system.slot = slots.get(&place).cloned();
            }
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
    if need.modules {
        modules(root, &mut found);
    }
    sort(&mut found);
    Ok(found)
}
