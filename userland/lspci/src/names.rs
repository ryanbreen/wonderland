//! Names from the system's pci.ids(5) list, and the spelling of a code with
//! or without one. A code is bare hexadecimal digits with a single -n, and
//! follows its name in brackets with two.
use crate::{lookup::Lookup, read::Function};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::Path,
};

/// Where Debian and the systems that follow the hwdata package put the list.
pub const LISTS: [&str; 4] = [
    "usr/share/misc/pci.ids.gz",
    "usr/share/misc/pci.ids",
    "usr/share/hwdata/pci.ids.gz",
    "usr/share/hwdata/pci.ids",
];

/// What a name belongs to, by its codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Vendor(u16),
    Device(u16, u16),
    Board(u16, u16, u16, u16),
    /// A board that has its name on whichever chip it is. Only the network and the file of
    /// what it said have these.
    AnyBoard(u16, u16),
    Class(u8),
    Subclass(u16),
    Interface(u16, u8),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Names,
    Numbers,
    Both,
}

pub struct Names {
    pub mode: Mode,
    names: HashMap<Key, String>,
}

/// A name after its code and spaces, when the code has exactly `digits`.
fn entry(text: &str, digits: usize) -> Option<(u16, &str)> {
    let (code, rest) = text.split_at_checked(digits)?;
    let name = rest.trim_start_matches([' ', '\t']);
    if name.len() == rest.len() {
        return None;
    }
    if !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((u16::from_str_radix(code, 16).ok()?, name))
}

/// What the indented lines below a line belong to.
#[derive(Clone, Copy)]
enum Above {
    Nothing,
    Vendor(u16, Option<u16>),
    Class(u8, Option<u16>),
}

fn line(text: &str, above: Above) -> Option<(Key, &str, Above)> {
    if let Some(text) = text.strip_prefix("\t\t") {
        return match above {
            Above::Vendor(vendor, Some(device)) => {
                let (board_vendor, rest) = entry(text, 4)?;
                let (board, name) = entry(rest, 4)?;
                Some((Key::Board(vendor, device, board_vendor, board), name, above))
            }
            Above::Class(_, Some(class)) => {
                let (interface, name) = entry(text, 2)?;
                Some((Key::Interface(class, interface as u8), name, above))
            }
            _ => None,
        };
    }
    if let Some(text) = text.strip_prefix('\t') {
        return match above {
            Above::Vendor(vendor, _) => {
                let (device, name) = entry(text, 4)?;
                let above = Above::Vendor(vendor, Some(device));
                Some((Key::Device(vendor, device), name, above))
            }
            Above::Class(base, _) => {
                let (sub, name) = entry(text, 2)?;
                let class = u16::from(base) << 8 | sub;
                Some((Key::Subclass(class), name, Above::Class(base, Some(class))))
            }
            Above::Nothing => None,
        };
    }
    if let Some(text) = text.strip_prefix("C ") {
        let (base, name) = entry(text, 2)?;
        let base = base as u8;
        return Some((Key::Class(base), name, Above::Class(base, None)));
    }
    let (vendor, name) = entry(text, 4)?;
    Some((Key::Vendor(vendor), name, Above::Vendor(vendor, None)))
}

/// The bytes of a list, which may be packed with gzip.
pub fn read(file: &Path) -> io::Result<Vec<u8>> {
    let text = fs::read(file)?;
    if !text.starts_with(b"\x1f\x8b") {
        return Ok(text);
    }
    let mut out = Bounded(Vec::new());
    let mut work = Default::default();
    bu_flate::decode(&mut &text[..], &mut out, bu_flate::Format::Gzip, &mut work)?;
    Ok(out.0)
}

/// A list is not longer than this, whatever a packed one says.
const MOST: usize = 64 << 20;

struct Bounded(Vec<u8>);
impl io::Write for Bounded {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if self.0.len() + part.len() > MOST {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(part);
        Ok(part.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Names {
    /// Read a list, or say which line of it is not in the list's format.
    pub fn new(mode: Mode, list: &[u8]) -> Result<Self, usize> {
        let mut names = HashMap::new();
        let mut above = Above::Nothing;
        for (number, text) in String::from_utf8_lossy(list).lines().enumerate() {
            let text = text.trim_end();
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            let (key, name, now) = line(text, above).ok_or(number + 1)?;
            names.insert(key, name.to_owned());
            above = now;
        }
        Ok(Self { mode, names })
    }

    /// Look up the names of these functions that the list does not have, or with `anyway`
    /// also those that it has. With `details` they are those that -v shows too.
    pub fn learn<'a>(
        &mut self,
        functions: impl Iterator<Item = &'a Function>,
        lookup: &mut Lookup,
        (anyway, details): (bool, bool),
    ) {
        if self.mode == Mode::Numbers {
            return;
        }
        let mut asked = HashSet::new();
        for f in functions {
            let (class, (vendor, device)) = (f.word(10), f.chip());
            let mut wanted = vec![
                vec![Key::Subclass(class), Key::Class((class >> 8) as u8)],
                vec![Key::Vendor(vendor)],
                vec![Key::Device(vendor, device)],
            ];
            if details {
                wanted.push(vec![Key::Interface(class, f.raw[9])]);
                if let Some((maker, board)) = f.board() {
                    let own = Key::Board(vendor, device, maker, board);
                    wanted.push(vec![Key::Vendor(maker)]);
                    wanted.push(vec![own, Key::AnyBoard(maker, board)]);
                }
            }
            // The first of the keys that has a name is the one that is shown.
            for keys in wanted {
                for key in keys {
                    let had = self.names.contains_key(&key);
                    if (!had || anyway) && asked.insert(key) {
                        if let Some(name) = lookup.name(&key) {
                            self.names.insert(key, name);
                        }
                    }
                    if self.names.contains_key(&key) {
                        break;
                    }
                }
            }
        }
    }

    fn get(&self, key: Key) -> Option<&str> {
        self.names.get(&key).map(String::as_str)
    }

    /// A code alone: its name, or `kind` and the code.
    fn one(&self, name: Option<&str>, kind: &str, code: &str) -> String {
        match (self.mode, name) {
            (Mode::Numbers, _) => code.into(),
            (Mode::Names, Some(name)) => name.into(),
            (Mode::Names, None) => format!("{kind} {code}"),
            (Mode::Both, name) => format!("{} [{code}]", name.unwrap_or(kind)),
        }
    }

    pub fn class(&self, class: u16) -> String {
        let code = format!("{class:04x}");
        if let Some(name) = self.get(Key::Subclass(class)) {
            return self.one(Some(name), "", &code);
        }
        match (self.mode, self.get(Key::Class((class >> 8) as u8))) {
            (Mode::Names, Some(base)) => format!("{base} [{code}]"),
            (_, base) => self.one(base, "Class", &code),
        }
    }

    pub fn interface(&self, class: u16, interface: u8) -> Option<&str> {
        self.get(Key::Interface(class, interface))
    }

    pub fn vendor(&self, vendor: u16) -> String {
        let name = self.get(Key::Vendor(vendor));
        self.one(name, "Vendor", &format!("{vendor:04x}"))
    }

    pub fn board_vendor(&self, vendor: u16) -> String {
        let name = self.get(Key::Vendor(vendor));
        self.one(name, "Unknown vendor", &format!("{vendor:04x}"))
    }

    pub fn device(&self, vendor: u16, device: u16) -> String {
        let name = self.get(Key::Device(vendor, device));
        self.one(name, "Device", &format!("{device:04x}"))
    }

    /// The board's own name, or the chip's when the board carries its codes.
    fn board_name(&self, chip: (u16, u16), board: (u16, u16)) -> Option<&str> {
        self.get(Key::Board(chip.0, chip.1, board.0, board.1))
            .or_else(|| self.get(Key::AnyBoard(board.0, board.1)))
            .or_else(|| {
                (chip == board)
                    .then(|| self.get(Key::Device(chip.0, chip.1)))
                    .flatten()
            })
    }

    pub fn board(&self, chip: (u16, u16), board: (u16, u16)) -> String {
        let name = self.board_name(chip, board);
        self.one(name, "Device", &format!("{:04x}", board.1))
    }

    fn pair(&self, (vendor, device): (u16, u16), name: Option<&str>) -> String {
        let code = format!("{vendor:04x}:{device:04x}");
        let Some(maker) = self
            .get(Key::Vendor(vendor))
            .filter(|_| self.mode != Mode::Numbers)
        else {
            return self.one(None, "Device", &code);
        };
        match (self.mode, name) {
            (Mode::Names, Some(name)) => format!("{maker} {name}"),
            (Mode::Names, None) => format!("{maker} Device {device:04x}"),
            (_, name) => format!("{maker} {} [{code}]", name.unwrap_or("Device")),
        }
    }

    pub fn vendor_device(&self, chip: (u16, u16)) -> String {
        self.pair(chip, self.get(Key::Device(chip.0, chip.1)))
    }

    pub fn whole_board(&self, chip: (u16, u16), board: (u16, u16)) -> String {
        self.pair(board, self.board_name(chip, board))
    }
}
