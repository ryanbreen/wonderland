//! Where the functions come from: the kernel's /proc/bus/pci with what
//! /sys/bus/pci adds to it (proc(5), sysfs-pci), or a dump of -x that -F names.
use crate::newer;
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
            self.read(file, at, at + 4)?;
            let header = self.long(at);
            if matches!(header, 0 | 0xffff_ffff) {
                break;
            }
            let length = each.min(newer::length(header & 0xffff));
            self.read(file, at, (at + length).min(4096))?;
            at = header as usize >> 20 & !3;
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
    /// The most bytes of each extended capability, where the details are shown.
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
fn labeled(sys: &Path) -> HashMap<String, String> {
    let Ok(slots) = fs::read_dir(sys.join("slots")) else {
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

/// A map of modules (modules.pcimap): the name of each, and then in hexadecimal what it
/// drives, as a maker, a chip, the maker and the number of a board, a class, and the bits of
/// the class that count. All bits set match anything.
fn mapped(map: &[u8], functions: &mut [Function]) {
    for line in String::from_utf8_lossy(map).lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next().filter(|name| !name.starts_with('#')) else {
            continue;
        };
        let mut code = || {
            let field = fields.next()?;
            u32::from_str_radix(field.trim_start_matches("0x"), 16).ok()
        };
        let [Some(vendor), Some(device), Some(maker), Some(board), Some(class), Some(mask)] =
            [(); 6].map(|()| code())
        else {
            continue;
        };
        for f in functions.iter_mut() {
            let is = |want: u32, have: u16| want == u32::MAX || want == have.into();
            let own = f.board().unwrap_or_default();
            let kind = f.long(8) >> 8;
            let drives = is(vendor, f.word(0))
                && is(device, f.word(2))
                && is(maker, own.0)
                && is(board, own.1)
                && kind & mask == class & mask;
            if drives && !f.system.modules.iter().any(|known| known == name) {
                f.system.modules.push(name.to_owned());
            }
        }
    }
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

/// Which of the kernel's lists of the functions to read.
#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    /// The one in /proc, with what /sys adds, or that in /sys alone where the other is not
    /// there.
    Any,
    Proc,
    Sys,
}

/// Where the kernel lists the functions.
pub struct Source {
    pub method: Method,
    pub root: PathBuf,
    /// The folders that hold what /proc/bus/pci and /sys/bus/pci do.
    pub proc: PathBuf,
    pub sys: PathBuf,
    /// A map of modules to use in place of the kernel's list.
    pub map: Option<Vec<u8>>,
}

/// The file with the registers of each function.
type Files = Vec<(Address, PathBuf)>;

/// Breenix names a bus with two digits, and Linux adds the domain where there is one.
fn in_proc(proc: &Path) -> io::Result<Files> {
    let mut found = Vec::new();
    for bus in fs::read_dir(proc)? {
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
            if let Some(address) = address(&format!("{bus_name}:{name}")) {
                found.push((address, file.path()));
            }
        }
    }
    Ok(found)
}

fn in_sys(devices: &Path) -> io::Result<Files> {
    let mut found = Vec::new();
    for entry in fs::read_dir(devices)? {
        let entry = entry?;
        if let Some(address) = address(&entry.file_name().to_string_lossy()) {
            found.push((address, entry.path().join("config")));
        }
    }
    Ok(found)
}

/// What the table of /proc/bus/pci/devices says of each function: the bus, the slot, and the
/// function, the codes, the interrupt, seven addresses with their flags, seven sizes, and the
/// driver.
fn table(proc: &Path) -> HashMap<(u8, u8, u8), System> {
    let text = fs::read(proc.join("devices")).unwrap_or_default();
    let line = |line: &str| {
        let mut fields = line.split_whitespace();
        let mut number = || u64::from_str_radix(fields.next()?, 16).ok();
        let place = number()?;
        number()?;
        let interrupt = number()?;
        let mut numbers = [0; 14];
        for place in &mut numbers {
            *place = number()?;
        }
        let rows = (0..7).map(|i| {
            let flags = match numbers[i] {
                port if i < 6 && port & 1 != 0 => 3,
                _ if i < 6 => 15,
                _ => 0x7ff,
            };
            let (start, size) = (numbers[i] & !flags, numbers[i + 7]);
            [start, start.saturating_add(size.saturating_sub(1)), numbers[i] & flags]
        });
        let system = System {
            interrupt: u32::try_from(interrupt).ok(),
            resources: Some(rows.collect()),
            driver: fields.next().map(str::to_owned),
            ..System::default()
        };
        // The slot has five bits of the lower byte, and the function three.
        let (bus, number) = ((place >> 8) as u8, place as u8);
        Some(((bus, number >> 3, number & 7), system))
    };
    String::from_utf8_lossy(&text).lines().filter_map(line).collect()
}

fn cannot_open(file: &Path, e: &io::Error) -> io::Error {
    let text = format!("Cannot open {}: {}", file.display(), bu_diag::file_error(e));
    io::Error::new(e.kind(), text)
}

pub fn kernel(source: &Source, need: Need) -> io::Result<Vec<Function>> {
    let devices = source.sys.join("devices");
    let slots = match need.place && source.method != Method::Proc {
        true => labeled(&source.sys),
        false => HashMap::new(),
    };
    let bound = source.root.join("proc/breenix/pci-drivers");
    let drivers = match fs::read_to_string(&bound) {
        Err(e) if need.drivers && !devices.exists() && source.method == Method::Any => {
            return Err(cannot_open(&bound, &e));
        }
        table => table.unwrap_or_default(),
    };
    let files = match source.method {
        Method::Sys => in_sys(&devices).map_err(|e| cannot_open(&devices, &e))?,
        method => in_proc(&source.proc).or_else(|e| match method {
            Method::Any => in_sys(&devices).map_err(|_| cannot_open(&source.proc, &e)),
            _ => Err(cannot_open(&source.proc, &e)),
        })?,
    };
    let mut table = match source.method {
        Method::Proc if need.drivers => table(&source.proc),
        _ => HashMap::new(),
    };
    let mut found = Vec::new();
    for (address, file) in files {
        let mut function = Function::new(address, Vec::new());
        let registers = File::open(&file).map_err(|e| cannot_open(&file, &e))?;
        function.fill(&registers, need)?;
        if function.known < 64 {
            return Err(io::Error::other("short PCI configuration header"));
        }
        let (domain, bus, slot, number) = address;
        let place = format!("{domain:04x}:{bus:02x}:{slot:02x}");
        if source.method == Method::Proc {
            let listed = table.remove(&(bus, slot, number)).filter(|_| domain == 0);
            function.system = listed.unwrap_or_default();
        } else if need.drivers {
            let at = devices.join(format!("{place}.{number}"));
            function.system = system(&at, need);
            function.system.slot = slots.get(&place).cloned();
        }
        let short = format!("{bus:02x}:{slot:02x}.{number} ");
        if let Some(driver) = drivers.lines().find_map(|line| line.strip_prefix(&short)) {
            function.system.driver = Some(driver.to_owned());
        }
        function
            .system
            .driver
            .take_if(|driver| matches!(driver.as_str(), "" | "-"));
        found.push(function);
    }
    if need.modules {
        match &source.map {
            Some(map) => mapped(map, &mut found),
            None => modules(&source.root, &mut found),
        }
    }
    sort(&mut found);
    Ok(found)
}
