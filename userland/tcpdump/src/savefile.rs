//! Files with packets: pcap-savefile(5) in every form that is met, and pcapng (the draft of the
//! IETF's opsawg group).
use crate::{links, MAX_LENGTH};
use std::io::{self, Read, Write};

/// What is wrong with a file, as the user reads it.
pub type Problem = String;

const MICRO: u32 = 0xa1b2_c3d4;
const NANO: u32 = 0xa1b2_3c4d;
/// A form that some Linux systems wrote long ago, with eight more bytes in front of each packet.
const MODIFIED: u32 = 0xa1b2_cd34;
const SECTION: u32 = 0x0a0d_0d0a;
const INTERFACE: u32 = 1;
const OLD_PACKET: u32 = 2;
const SIMPLE_PACKET: u32 = 3;
const PACKET: u32 = 6;
const BYTE_ORDER: u32 = 0x1a2b_3c4d;
const MOST_BLOCK: usize = 16 << 20;
/// The longest packet of a link type, whatever a file says.
fn most(link: u16) -> usize {
    match link {
        231 => 128 << 20,
        249 => 1 << 20,
        279 => 8 << 20,
        _ => MAX_LENGTH,
    }
}

/// The longest packet of a link type that a reader gives, in either form.
pub fn longest(link: u16) -> usize {
    most(link).max(MOST_BLOCK)
}

/// One packet of a file, or of an interface.
pub struct Record<'a> {
    pub seconds: i64,
    /// Micro- or nanoseconds, as the reader was asked for.
    pub fraction: u32,
    /// How long it was on the wire.
    pub length: usize,
    pub data: &'a [u8],
    /// The data start with a number of four bytes in the other byte order than this machine's.
    pub turned: bool,
}

/// An interface that a section of a pcapng file describes.
#[derive(Clone, Copy)]
struct Source {
    snap: usize,
    /// How many units a second has.
    units: u64,
    offset: i64,
}
enum Form {
    /// The bytes behind the four numbers of each packet, and the units of a second.
    Pcap {
        more: usize,
        units: u64,
    },
    Next {
        sources: Vec<Source>,
    },
}
pub struct Reader {
    input: Input,
    swapped: bool,
    form: Form,
    /// As the file has it.
    link: u32,
    snap: usize,
    /// The units that the user wants.
    units: u64,
}

/// A buffer in front of a file, whose bytes are used where they are.
struct Input {
    from: Box<dyn Read>,
    held: Vec<u8>,
    at: usize,
    end: usize,
}
impl Input {
    /// Have `n` bytes ready, or as many as there are.
    fn fill(&mut self, n: usize) -> Result<usize, Problem> {
        if self.end - self.at >= n {
            return Ok(n);
        }
        self.held.copy_within(self.at..self.end, 0);
        self.end -= self.at;
        self.at = 0;
        while self.end < n {
            // The length is what the file says. Take memory for it only as its bytes come.
            if self.end == self.held.len() {
                self.held
                    .resize((2 * self.end).min(n.next_power_of_two()), 0);
            }
            match self.from.read(&mut self.held[self.end..]) {
                Ok(0) => return Ok(self.end),
                Ok(n) => self.end += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    return Err(format!(
                        "error reading dump file: {}",
                        bu_sys::errno::reason(&error)
                    ));
                }
            }
        }
        Ok(n)
    }
    fn peek(&self, n: usize) -> &[u8] {
        &self.held[self.at..self.at + n]
    }
    fn number(&self, at: usize, swapped: bool) -> u32 {
        let b = &self.held[self.at + at..];
        let bytes = [b[0], b[1], b[2], b[3]];
        if swapped {
            u32::from_ne_bytes(bytes).swap_bytes()
        } else {
            u32::from_ne_bytes(bytes)
        }
    }
}

impl Reader {
    /// Read what stands in front of the first packet. With `nano` the times come in nanoseconds.
    pub fn new(from: Box<dyn Read>, nano: bool) -> Result<Self, Problem> {
        let mut input = Input {
            from,
            held: vec![0; 1 << 18],
            at: 0,
            end: 0,
        };
        let n = input.fill(4)?;
        if n < 4 {
            return Err(format!(
                "truncated dump file; tried to read 4 file header bytes, only got {n}"
            ));
        }
        let magic = input.number(0, false);
        let units = if nano { 1_000_000_000 } else { 1_000_000 };
        let known = |magic| matches!(magic, MICRO | NANO | MODIFIED);
        if known(magic) || known(magic.swap_bytes()) {
            let swapped = !known(magic);
            return Self::pcap(input, swapped, units);
        }
        if magic == SECTION {
            return Self::next_generation(input, units);
        }
        Err("unknown file format".into())
    }

    fn pcap(mut input: Input, swapped: bool, units: u64) -> Result<Self, Problem> {
        let n = input.fill(24)?;
        if n < 24 {
            return Err(format!(
                "truncated dump file; tried to read 24 file header bytes, only got {}",
                n - 4
            ));
        }
        let magic = input.number(0, swapped);
        let version = input.peek(8);
        let half = |at: usize| {
            let bytes = [version[at], version[at + 1]];
            if swapped {
                u16::from_ne_bytes(bytes).swap_bytes()
            } else {
                u16::from_ne_bytes(bytes)
            }
        };
        let (major, minor) = (half(4), half(6));
        if major < 2 {
            return Err("archaic pcap savefile format".into());
        }
        // The second pair is what a well-known capturer of the past wrote.
        if (major > 2 || minor > 4) && (major, minor) != (543, 0) {
            return Err(format!("unsupported pcap savefile version {major}.{minor}"));
        }
        let link = input.number(20, swapped);
        if link & 0x03ff_0000 != 0 {
            return Err(format!(
                "savefile linktype reserved field not zero (0x{:08x})",
                link & 0x03ff_0000
            ));
        }
        let mut snap = input.number(16, swapped) as i32 as i64;
        if snap <= 0 {
            snap = MAX_LENGTH as i64;
        }
        let more = if magic == MODIFIED { 8 } else { 0 };
        if more > 0 {
            snap += 14;
        }
        input.at += 24;
        let its = if magic == NANO {
            1_000_000_000
        } else {
            1_000_000
        };
        Self::checked(
            link,
            Reader {
                input,
                swapped,
                form: Form::Pcap { more, units: its },
                link,
                snap: snap as usize,
                units,
            },
        )
    }
    fn checked(link: u32, reader: Self) -> Result<Self, Problem> {
        if links::exists(link as u16) {
            Ok(reader)
        } else {
            Err(format!(
                "unknown data link type {} (min 104, max 289)",
                link as u16
            ))
        }
    }

    /// The link type, by the number that this program has for it.
    pub fn link(&self) -> u16 {
        links::canonical(self.link as u16)
    }
    /// What the file says about a checksum behind each frame, for a file that is written from it.
    pub fn link_bits(&self) -> u32 {
        self.link & 0xfc00_0000
    }
    /// The machine that wrote it has the low byte of a number first.
    pub fn is_little(&self) -> bool {
        cfg!(target_endian = "little") != self.swapped
    }
    pub fn snap(&self) -> usize {
        self.snap
    }

    /// The next packet, or `None` at the end.
    pub fn next(&mut self) -> Result<Option<Record<'_>>, Problem> {
        match self.form {
            Form::Pcap { more, units } => self.next_pcap(more, units),
            Form::Next { .. } => self.next_block(),
        }
    }
    fn next_pcap(&mut self, more: usize, units: u64) -> Result<Option<Record<'_>>, Problem> {
        let head = 16 + more;
        let n = self.input.fill(head)?;
        if n < head {
            if n == 0 {
                return Ok(None);
            }
            return Err(format!(
                "truncated dump file; tried to read {head} header bytes, only got {n}"
            ));
        }
        let number = |at| self.input.number(at, self.swapped);
        let (seconds, fraction, captured, length) =
            (number(0), number(4), number(8) as usize, number(12));
        let most = most(self.link());
        if captured > most {
            return Err(if captured > self.snap {
                format!(
                    "invalid packet capture length {captured}, bigger than snaplen of {}",
                    self.snap
                )
            } else {
                format!("invalid packet capture length {captured}, bigger than maximum of {most}")
            });
        }
        self.input.at += head;
        let n = self.input.fill(captured)?;
        if n < captured {
            return Err(format!(
                "truncated dump file; tried to read {captured} captured bytes, only got {n}"
            ));
        }
        self.input.at += captured;
        let start = self.input.at - captured;
        let data = start..start + captured.min(self.snap);
        let turned = self.turn(data.clone());
        Ok(Some(Record {
            // The seconds are unsigned here and in every other reader, so that files last until 2106.
            seconds: seconds.into(),
            fraction: convert(fraction.into(), units, self.units),
            length: length as usize,
            data: &self.input.held[data],
            turned,
        }))
    }

    /// Some links have a header in the byte order of the machine that wrote the file. Those of
    /// USB and NFLOG get the order of this one. For NULL the answer is whether it is the other
    /// one: its first number is shown and filtered as it is, and turned when it is written.
    fn turn(&mut self, data: std::ops::Range<usize>) -> bool {
        if !self.swapped {
            return false;
        }
        let link = self.link();
        let data = &mut self.input.held[data];
        match link {
            links::USB | links::USB_MAPPED => turn_usb(data, link == links::USB_MAPPED),
            links::NFLOG => turn_nflog(data),
            _ => {}
        }
        link == links::NULL && data.len() >= 4
    }

    // The other form: blocks, each with its kind and its length.

    fn next_generation(mut input: Input, units: u64) -> Result<Self, Problem> {
        let n = input.fill(12)?;
        if n < 12 {
            return Err(if n < 8 {
                format!(
                    "truncated pcapng dump file; tried to read 8 bytes, only got {}",
                    n - 4
                )
            } else {
                "unknown file format".into()
            });
        }
        let swapped = input.number(8, false) != BYTE_ORDER;
        if swapped && input.number(8, true) != BYTE_ORDER {
            return Err("unknown file format".into());
        }
        let mut reader = Reader {
            input,
            swapped,
            form: Form::Next {
                sources: Vec::new(),
            },
            link: 0,
            snap: 0,
            units,
        };
        // The first interface says what link type the file has.
        loop {
            let Some((kind, size)) = reader.block()? else {
                return Err("the capture file has no Interface Description Blocks".into());
            };
            match kind {
                SECTION => reader.section(size)?,
                INTERFACE => {
                    reader.interface(size)?;
                    return Self::checked(reader.link, reader);
                }
                PACKET | SIMPLE_PACKET | OLD_PACKET => {
                    return Err("the capture file has a packet block before any Interface Description Blocks".into());
                }
                _ => {}
            }
            reader.input.at += size;
        }
    }
    /// Have the next block ready, and say what it is and how long. Its bytes start at the
    /// place of the input.
    fn block(&mut self) -> Result<Option<(u32, usize)>, Problem> {
        let n = self.input.fill(8)?;
        if n < 8 {
            if n == 0 {
                return Ok(None);
            }
            return Err(format!(
                "truncated pcapng dump file; tried to read 8 bytes, only got {n}"
            ));
        }
        let mut kind = self.input.number(0, self.swapped);
        if self.input.number(0, false) == SECTION {
            // A new section can have the other byte order.
            kind = SECTION;
            if self.input.fill(12)? == 12 {
                if self.input.number(8, false) == BYTE_ORDER {
                    self.swapped = false;
                } else if self.input.number(8, true) == BYTE_ORDER {
                    self.swapped = true;
                } else {
                    return Err("unknown file format".into());
                }
            }
        }
        let size = self.input.number(4, self.swapped) as usize;
        if size < 12 {
            return Err(format!(
                "block in pcapng dump file has a length of {size} < 12"
            ));
        }
        if size % 4 != 0 {
            return Err(format!(
                "block in pcapng dump file has a length of {size} that is not a multiple of 4"
            ));
        }
        if size > MOST_BLOCK {
            return Err(format!("pcapng block size {size} > maximum {MOST_BLOCK}"));
        }
        let n = self.input.fill(size)?;
        if n < size {
            // The header of a section is read up to its byte order first.
            let had = if kind == SECTION { 12.min(n) } else { 8 };
            return Err(format!(
                "truncated pcapng dump file; tried to read {} bytes, only got {}",
                size - had,
                n - had
            ));
        }
        if self.input.number(size - 4, self.swapped) as usize != size {
            return Err("block total length in header and trailer don't match".into());
        }
        Ok(Some((kind, size)))
    }
    fn half(&self, at: usize) -> u16 {
        let b = &self.input.peek(at + 2)[at..];
        if self.swapped {
            u16::from_ne_bytes([b[0], b[1]]).swap_bytes()
        } else {
            u16::from_ne_bytes([b[0], b[1]])
        }
    }
    fn section(&mut self, size: usize) -> Result<(), Problem> {
        if size < 28 {
            return Err(short(SECTION));
        }
        let (major, minor) = (self.half(12), self.half(14));
        if major != 1 || !matches!(minor, 0 | 2) {
            return Err(format!(
                "unsupported pcapng savefile version {major}.{minor}"
            ));
        }
        if let Form::Next { sources } = &mut self.form {
            sources.clear();
        }
        Ok(())
    }
    fn interface(&mut self, size: usize) -> Result<(), Problem> {
        if size < 20 {
            return Err(short(INTERFACE));
        }
        let link = u32::from(self.half(8));
        let snap = match self.input.number(12, self.swapped) as i32 {
            ..=0 => MAX_LENGTH,
            snap => snap as usize,
        };
        let mut source = Source {
            snap,
            units: 1_000_000,
            offset: 0,
        };
        let mut at = 16;
        let mut seen = [false; 2];
        while at + 4 <= size - 4 {
            let (code, length) = (self.half(at), usize::from(self.half(at + 2)));
            if code == 0 {
                break;
            }
            if at + 4 + length > size - 4 {
                return Err(short(INTERFACE));
            }
            let value = &self.input.peek(at + 4 + length)[at + 4..];
            let mut one = |which: usize, name: &str, wanted: usize| -> Result<(), Problem> {
                if length != wanted {
                    return Err(format!("Interface Description Block has {name} option with length {length} != {wanted}"));
                }
                if std::mem::replace(&mut seen[which], true) {
                    return Err(format!(
                        "Interface Description Block has more than one {name} option"
                    ));
                }
                Ok(())
            };
            match code {
                9 => {
                    one(0, "if_tsresol", 1)?;
                    let power = u32::from(value[0] & 127);
                    let base = if value[0] & 128 != 0 { 2u64 } else { 10 };
                    source.units = base.checked_pow(power).ok_or_else(|| {
                        format!(
                            "Interface Description Block if_tsresol option resolution {base}^-{power} is too high"
                        )
                    })?;
                }
                14 => {
                    one(1, "if_tsoffset", 8)?;
                    let bytes = value.try_into().unwrap_or_default();
                    let offset = i64::from_ne_bytes(bytes);
                    source.offset = if self.swapped {
                        offset.swap_bytes()
                    } else {
                        offset
                    };
                }
                _ => {}
            }
            at += 4 + length.next_multiple_of(4);
        }
        let Form::Next { sources } = &mut self.form else {
            return Ok(());
        };
        if self.snap == 0 {
            (self.link, self.snap) = (link, snap);
        } else if link != self.link {
            return Err(format!(
                "an interface has a type {link} different from the type of the first interface"
            ));
        } else if snap != self.snap {
            return Err(format!(
                "an interface has a snapshot length {snap} different from the snapshot length of the first interface"
            ));
        }
        sources.push(source);
        self.input.at += size;
        Ok(())
    }
    fn next_block(&mut self) -> Result<Option<Record<'_>>, Problem> {
        loop {
            let Some((kind, size)) = self.block()? else {
                return Ok(None);
            };
            let number = |at| self.input.number(at, self.swapped);
            // Where the packet starts, its captured length, its real one, its interface, and its time.
            let (start, captured, length, which, time) = match kind {
                PACKET | OLD_PACKET => {
                    if size < 32 {
                        return Err(short(kind));
                    }
                    let which = if kind == PACKET {
                        number(8)
                    } else {
                        self.half(8).into()
                    };
                    let time = u64::from(number(12)) << 32 | u64::from(number(16));
                    (28, number(20) as usize, number(24) as usize, which, time)
                }
                SIMPLE_PACKET => {
                    if size < 16 {
                        return Err(short(kind));
                    }
                    let length = number(8) as usize;
                    (12, length.min(self.snap).min(size - 16), length, 0, 0)
                }
                INTERFACE => {
                    self.interface(size)?;
                    continue;
                }
                SECTION => {
                    self.section(size)?;
                    self.input.at += size;
                    continue;
                }
                _ => {
                    self.input.at += size;
                    continue;
                }
            };
            let source = match &self.form {
                Form::Next { sources } => sources.get(which as usize).copied(),
                Form::Pcap { .. } => None,
            };
            let Some(source) = source else {
                return Err(format!(
                    "a packet arrived on interface {which}, but there's no Interface Description Block for that interface"
                ));
            };
            if captured > source.snap {
                return Err(format!(
                    "invalid packet capture length {captured}, bigger than snaplen of {}",
                    source.snap
                ));
            }
            if start + captured > size - 4 {
                return Err(short(kind));
            }
            let start = self.input.at + start;
            self.input.at += size;
            let turned = self.turn(start..start + captured);
            return Ok(Some(Record {
                seconds: ((time / source.units) as i64).wrapping_add(source.offset),
                fraction: convert(time % source.units, source.units, self.units),
                length,
                data: &self.input.held[start..start + captured],
                turned,
            }));
        }
    }
}
/// Turn the number at `at` around, if all of it is there.
fn turn_number(data: &mut [u8], at: usize, size: usize) {
    if let Some(number) = data.get_mut(at..at + size) {
        number.reverse();
    }
}
/// The header that Linux's usbmon gives, as its documentation has it.
fn turn_usb(data: &mut [u8], mapped: bool) {
    for (at, size) in [(0, 8), (12, 2), (16, 8), (24, 4), (28, 4), (32, 4), (36, 4)] {
        turn_number(data, at, size);
    }
    let isochronous = data.get(9) == Some(&0);
    if isochronous {
        turn_number(data, 40, 4);
        turn_number(data, 44, 4);
    }
    if !mapped {
        return;
    }
    for at in [48, 52, 56, 60] {
        turn_number(data, at, 4);
    }
    // The last one counts the descriptors of isochronous transfers, three numbers in 16 bytes.
    let count = match data.get(60..64) {
        Some(b) if isochronous => u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize,
        _ => 0,
    };
    for at in (64..data.len()).step_by(16).take(count) {
        for more in [0, 4, 8] {
            turn_number(data, at + more, 4);
        }
    }
}
/// Records with a length, a kind, and a value that is filled up to a multiple of four.
fn turn_nflog(data: &mut [u8]) {
    // The second byte is the version, and there is only this one.
    if data.get(1) != Some(&0) {
        return;
    }
    let mut at = 4;
    while at + 4 <= data.len() {
        turn_number(data, at, 2);
        turn_number(data, at + 2, 2);
        let size = usize::from(u16::from_ne_bytes([data[at], data[at + 1]]));
        if size < 4 {
            return;
        }
        at += size.next_multiple_of(4);
    }
}
fn short(kind: u32) -> Problem {
    format!("block of type {kind} in pcapng dump file is too short")
}
fn convert(n: u64, from: u64, to: u64) -> u32 {
    if from == to {
        return n as u32;
    }
    (u128::from(n) * u128::from(to) / u128::from(from)) as u32
}

/// What a file says about all of its packets.
#[derive(Clone, Copy)]
pub struct Header {
    pub link: u32,
    pub snap: usize,
    pub nano: bool,
}
impl Header {
    pub const LENGTH: u64 = 24;
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let mut b = [0; Self::LENGTH as usize];
        b[..4].copy_from_slice(&if self.nano { NANO } else { MICRO }.to_ne_bytes());
        b[4..6].copy_from_slice(&2u16.to_ne_bytes());
        b[6..8].copy_from_slice(&4u16.to_ne_bytes());
        b[16..20].copy_from_slice(&(self.snap as u32).to_ne_bytes());
        b[20..].copy_from_slice(&self.link.to_ne_bytes());
        to.write_all(&b)
    }
}
impl Record<'_> {
    /// Put it at the end of a file. The answer is how many bytes that were.
    pub fn write(&self, to: &mut impl Write) -> io::Result<u64> {
        let mut b = [0; 16];
        let numbers = [
            self.seconds as u32,
            self.fraction,
            self.data.len() as u32,
            self.length as u32,
        ];
        for (place, number) in b.chunks_exact_mut(4).zip(numbers) {
            place.copy_from_slice(&number.to_ne_bytes());
        }
        to.write_all(&b)?;
        match self.data {
            [a, b, c, d, rest @ ..] if self.turned => {
                to.write_all(&[*d, *c, *b, *a])?;
                to.write_all(rest)?;
            }
            data => to.write_all(data)?,
        }
        Ok(16 + self.data.len() as u64)
    }
}

#[test]
fn headers_of_another_byte_order_are_turned() {
    let mut usb: Vec<u8> = (0..80).collect();
    usb[9] = 0;
    usb[60..64].copy_from_slice(&1u32.swap_bytes().to_ne_bytes());
    turn_usb(&mut usb, true);
    assert_eq!(
        usb[..16],
        [7, 6, 5, 4, 3, 2, 1, 0, 8, 0, 10, 11, 13, 12, 14, 15]
    );
    assert_eq!(
        usb[60..],
        [1, 0, 0, 0, 67, 66, 65, 64, 71, 70, 69, 68, 75, 74, 73, 72, 76, 77, 78, 79]
    );
    let mut log = [2, 0, 0, 77, 0, 5, 0, 1, 9, 0, 0, 0, 0, 4, 0, 2];
    turn_nflog(&mut log);
    assert_eq!(log, [2, 0, 0, 77, 5, 0, 1, 0, 9, 0, 0, 0, 4, 0, 2, 0]);
}
