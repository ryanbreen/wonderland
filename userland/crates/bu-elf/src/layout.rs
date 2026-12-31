//! The two classes and the two byte orders of ELF, gABI chapters 4 and 5.

/// The class and the byte order of a file, which say how its tables are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// ELFCLASS64, whose addresses, offsets, and sizes take eight bytes.
    pub wide: bool,
    /// ELFDATA2LSB, whose numbers start with their low byte.
    pub little: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            wide: true,
            little: true,
        }
    }
}
/// The places of the fields of a header or of an entry: 64 bits, and 32 bits.
pub type Place = (usize, usize);

/// The fields of the file header whose places differ between the classes.
pub mod file {
    use super::Place;
    pub const ENTRY: Place = (24, 24);
    pub const PHOFF: Place = (32, 28);
    pub const SHOFF: Place = (40, 32);
    pub const FLAGS: Place = (48, 36);
    pub const EHSIZE: Place = (52, 40);
    pub const PHENTSIZE: Place = (54, 42);
    pub const PHNUM: Place = (56, 44);
    pub const SHENTSIZE: Place = (58, 46);
    pub const SHNUM: Place = (60, 48);
    pub const SHSTRNDX: Place = (62, 50);
}
/// Those of a section header.
pub mod section {
    use super::Place;
    pub const FLAGS: Place = (8, 8);
    pub const ADDR: Place = (16, 12);
    pub const OFFSET: Place = (24, 16);
    pub const SIZE: Place = (32, 20);
    pub const LINK: Place = (40, 24);
    pub const INFO: Place = (44, 28);
    pub const ALIGN: Place = (48, 32);
    pub const ENTSIZE: Place = (56, 36);
}
/// Those of a program header.
pub mod program {
    use super::Place;
    pub const FLAGS: Place = (4, 24);
    pub const OFFSET: Place = (8, 4);
    pub const VADDR: Place = (16, 8);
    pub const PADDR: Place = (24, 12);
    pub const FILESZ: Place = (32, 16);
    pub const MEMSZ: Place = (40, 20);
    pub const ALIGN: Place = (48, 28);
}
/// Those of a symbol.
pub mod symbol {
    use super::Place;
    pub const INFO: Place = (4, 12);
    pub const OTHER: Place = (5, 13);
    pub const SHNDX: Place = (6, 14);
    pub const VALUE: Place = (8, 4);
    pub const SIZE: Place = (16, 8);
}

// The readers and the writers work on entries whose length has been checked.
impl Layout {
    /// The layout that the first bytes of a file name.
    pub fn of(b: &[u8]) -> Option<Self> {
        let b = b.strip_prefix(b"\x7fELF")?;
        Some(Self {
            wide: match b.first()? {
                1 => false,
                2 => true,
                _ => return None,
            },
            little: match b.get(1)? {
                1 => true,
                2 => false,
                _ => return None,
            },
        })
    }
    pub fn at(self, place: Place) -> usize {
        if self.wide {
            place.0
        } else {
            place.1
        }
    }
    /// Whether a number has room in a field of the size of an address.
    pub fn holds(self, n: u64) -> bool {
        self.wide || n <= u32::MAX.into()
    }
    /// The same for an address. One of 32 bits can stand with its sign.
    pub fn holds_address(self, n: u64) -> bool {
        self.holds(n) || i32::try_from(n as i64).is_ok()
    }
    /// The size of an address, an offset, or a size.
    pub fn address_size(self) -> usize {
        self.at((8, 4))
    }
    pub fn file_header(self) -> usize {
        self.at((64, 52))
    }
    pub fn section_header(self) -> usize {
        self.at((64, 40))
    }
    pub fn program_header(self) -> usize {
        self.at((56, 32))
    }
    pub fn symbol(self) -> usize {
        self.at((24, 16))
    }
    /// The size of a relocation, with or without its addend.
    pub fn relocation(self, addend: bool) -> usize {
        self.address_size() * if addend { 3 } else { 2 }
    }
    pub fn dynamic(self) -> usize {
        self.address_size() * 2
    }
    pub fn compression_header(self) -> usize {
        self.at((24, 12))
    }

    pub fn half(self, b: &[u8], i: usize) -> u16 {
        let b = b[i..i + 2].try_into().unwrap();
        if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    }
    pub fn word(self, b: &[u8], i: usize) -> u32 {
        let b = b[i..i + 4].try_into().unwrap();
        if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    }
    pub fn long(self, b: &[u8], i: usize) -> u64 {
        let b = b[i..i + 8].try_into().unwrap();
        if self.little {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        }
    }
    /// A number of the size of an address.
    pub fn address(self, b: &[u8], i: usize) -> u64 {
        if self.wide {
            self.long(b, i)
        } else {
            self.word(b, i).into()
        }
    }
    /// The same, with its sign.
    pub fn signed(self, b: &[u8], i: usize) -> i64 {
        if self.wide {
            self.long(b, i) as i64
        } else {
            (self.word(b, i) as i32).into()
        }
    }
    /// The symbol and the type that r_info holds.
    pub fn split(self, info: u64) -> (u32, u32) {
        if self.wide {
            ((info >> 32) as u32, info as u32)
        } else {
            ((info >> 8) as u32, (info & 0xff) as u32)
        }
    }
    /// The r_info of a symbol and a type.
    pub fn join(self, symbol: u32, code: u32) -> u64 {
        if self.wide {
            u64::from(symbol) << 32 | u64::from(code)
        } else {
            u64::from(symbol) << 8 | u64::from(code & 0xff)
        }
    }
    /// A number of up to eight bytes.
    pub fn number(self, b: &[u8]) -> u64 {
        let push = |n: u64, b: &u8| n << 8 | u64::from(*b);
        if self.little {
            b.iter().rev().fold(0, push)
        } else {
            b.iter().fold(0, push)
        }
    }

    pub fn put(self, b: &mut [u8], n: u64) {
        let size = b.len();
        if self.little {
            b.copy_from_slice(&n.to_le_bytes()[..size]);
        } else {
            b.copy_from_slice(&n.to_be_bytes()[8 - size..]);
        }
    }
    pub fn put_half(self, b: &mut [u8], i: usize, n: u16) {
        self.put(&mut b[i..i + 2], n.into());
    }
    pub fn put_word(self, b: &mut [u8], i: usize, n: u32) {
        self.put(&mut b[i..i + 4], n.into());
    }
    pub fn put_address(self, b: &mut [u8], i: usize, n: u64) {
        self.put(&mut b[i..i + self.address_size()], n);
    }
}

#[test]
fn numbers_keep_their_order_and_their_size() {
    let layout = |wide, little| Layout { wide, little };
    let mut b = [0; 8];
    for l in [
        layout(true, true),
        layout(true, false),
        layout(false, true),
        layout(false, false),
    ] {
        l.put_address(&mut b, 0, 0x8102_0304);
        assert_eq!(l.address(&b, 0), 0x8102_0304);
        assert_eq!(l.signed(&b, 0) < 0, !l.wide);
        assert_eq!(l.number(&b[..l.address_size()]), 0x8102_0304);
        assert_eq!(l.split(l.join(7, 9)), (7, 9));
    }
    assert_eq!(b[..4], [0x81, 2, 3, 4]);
}
