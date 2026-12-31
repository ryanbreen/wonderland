//! What the arguments of a call are written with: numbers, names, strings, and the memory of the traced program.
//!
//! Nothing that the traced program says is trusted. An address is only ever given to the kernel, which checks it, and
//! what can't be read is shown as its address.
use crate::fds::Task;
use crate::options::{Config, Hex, Names};
use bu_calls::{self as names, Set};
use std::io::Write as _;

/// How a call ended, for what is shown at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub result: i64,
    pub failed: bool,
}

impl Outcome {
    /// Whether a signal came first, and the call may go on where it stopped: ERESTART_RESTARTBLOCK of the kernel.
    pub fn is_interrupted(&self) -> bool {
        self.failed && self.result == -516
    }
}

const PAGE: usize = 4096;

/// How many elements of one list are shown, and how long a line can get before its lists end, whatever -v and -s say.
/// Otherwise a program could make strace take all memory. No call that works has a longer list.
pub const MOST_ELEMENTS: u64 = 1 << 20;
const MOST_TEXT: usize = 64 << 20;

/// The page of the program's memory that was read last. Most calls need one or two.
struct Page {
    bytes: Box<[u8; PAGE]>,
    /// The address of the page, and how much of it could be read.
    start: u64,
    length: usize,
}

pub struct Show<'a> {
    /// The line so far.
    pub text: Vec<u8>,
    pub config: &'a Config,
    pub thread: i32,
    pub number: u32,
    pub arguments: [u64; 6],
    /// The call that the thread made before this one.
    pub previous: Option<u32>,
    /// Where its stack is.
    pub stack: u64,
    /// None while the call begins.
    pub outcome: Option<Outcome>,
    pub names: Names,
    /// Leave parts of large structures out.
    pub short: bool,
    /// Show what a pointer to a structure points to.
    pub follow: bool,
    /// What the end of the line says about the result, such as " (Timeout)".
    pub note: Vec<u8>,
    /// The result is made of flags, so it is shown in hexadecimal.
    pub hex_result: bool,
    /// The result is a descriptor, where that depends on the arguments.
    pub is_descriptor: bool,
    /// The result is the number of a task, for the same reason.
    pub result_task: Option<Task>,
    /// What the call began with, for structures that are shown before and after.
    pub kept: Vec<u8>,
    /// The size of a structure that the caller gave before the call.
    pub given: u64,
    /// Set while the data of a netlink socket is shown.
    pub netlink: Option<crate::fds::Netlink>,
    /// What -y and -Y look up.
    pub facts: crate::fds::Facts,
    page: Page,
}

/// The bytes of a structure. What lies beyond its end is zero.
#[derive(Clone, Copy)]
pub struct Record<'b>(pub &'b [u8]);

impl Record<'_> {
    fn part<const N: usize>(self, at: usize) -> [u8; N] {
        self.0.get(at..at + N).and_then(|part| part.try_into().ok()).unwrap_or([0; N])
    }
    pub fn u8(self, at: usize) -> u8 {
        self.part::<1>(at)[0]
    }
    pub fn u16(self, at: usize) -> u16 {
        u16::from_ne_bytes(self.part(at))
    }
    pub fn i16(self, at: usize) -> i16 {
        i16::from_ne_bytes(self.part(at))
    }
    pub fn u32(self, at: usize) -> u32 {
        u32::from_ne_bytes(self.part(at))
    }
    pub fn i32(self, at: usize) -> i32 {
        i32::from_ne_bytes(self.part(at))
    }
    pub fn u64(self, at: usize) -> u64 {
        u64::from_ne_bytes(self.part(at))
    }
    pub fn i64(self, at: usize) -> i64 {
        i64::from_ne_bytes(self.part(at))
    }
    pub fn bytes(self, at: usize, length: usize) -> Vec<u8> {
        let end = self.0.len().min(at + length);
        self.0.get(at..end).unwrap_or_default().to_vec()
    }
}

impl<'a> Show<'a> {
    pub fn new(config: &'a Config) -> Self {
        Self {
            text: Vec::with_capacity(512),
            config,
            thread: 0,
            number: 0,
            arguments: [0; 6],
            previous: None,
            stack: 0,
            outcome: None,
            names: config.names,
            short: true,
            follow: true,
            note: Vec::new(),
            hex_result: false,
            is_descriptor: false,
            result_task: None,
            kept: Vec::new(),
            given: 0,
            netlink: None,
            facts: crate::fds::Facts::default(),
            page: Page { bytes: Box::new([0; PAGE]), start: 1, length: 0 },
        }
    }

    /// Look at another thread, or at the same one after it ran.
    pub fn turn_to(&mut self, thread: i32) {
        self.thread = thread;
        // No page starts at an odd address.
        self.page.start = 1;
        self.note.clear();
        self.hex_result = false;
        self.is_descriptor = false;
        self.result_task = None;
        self.netlink = None;
    }

    /// Whether the call ended with an error.
    pub fn failed(&self) -> bool {
        self.outcome.is_some_and(|outcome| outcome.failed)
    }
    /// What the call returned, or 0.
    pub fn result(&self) -> i64 {
        self.outcome.map_or(0, |outcome| outcome.result)
    }
    /// The number of its error, or 0.
    pub fn error(&self) -> i64 {
        if self.failed() {
            -self.result()
        } else {
            0
        }
    }
    /// What `write` shows, apart from the line.
    pub fn aside(&mut self, write: impl FnOnce(&mut Self)) -> Vec<u8> {
        let line = std::mem::take(&mut self.text);
        write(self);
        std::mem::replace(&mut self.text, line)
    }

    // Text.

    pub fn put(&mut self, text: &str) {
        self.text.extend_from_slice(text.as_bytes());
    }
    pub fn write(&mut self, text: std::fmt::Arguments<'_>) {
        // Writing to memory can't fail.
        let _ = self.text.write_fmt(text);
    }
    /// The comma between two members, unless this one is the first.
    pub fn next(&mut self) {
        if !matches!(self.text.last(), Some(b'{' | b'[' | b'(')) {
            self.put(", ");
        }
    }
    /// The name of a member of a structure.
    pub fn field(&mut self, name: &str) {
        self.next();
        self.put(name);
        self.put("=");
    }
    /// The "..." at the end of a structure of which only a part is shown.
    pub fn rest(&mut self) {
        self.next();
        self.put("...");
    }
    /// A line for the result, in brackets after it.
    pub fn say(&mut self, text: &str) {
        self.note.extend_from_slice(text.as_bytes());
    }

    // Numbers.

    pub fn number(&mut self, value: u64) {
        // Most of what is shown is a small number.
        if value < 10 {
            self.text.push(b'0' + value as u8);
        } else {
            self.write(format_args!("{value}"));
        }
    }
    pub fn signed(&mut self, value: i64) {
        if value < 0 {
            self.text.push(b'-');
        }
        self.number(value.unsigned_abs());
    }
    pub fn hex(&mut self, value: u64) {
        if value == 0 {
            return self.put("0");
        }
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        self.put("0x");
        let length = 16 - value.leading_zeros() as usize / 4;
        for at in (0..length).rev() {
            self.text.push(DIGITS[(value >> (at * 4) & 15) as usize]);
        }
    }
    pub fn pointer(&mut self, value: u64) {
        if value == 0 {
            self.put("NULL");
        } else {
            self.hex(value);
        }
    }
    /// The permissions of a file in octal: at least three digits.
    pub fn octal(&mut self, value: u32) {
        self.write(format_args!("0{value:02o}"));
    }
    /// A user or group ID, where -1 is none.
    pub fn id(&mut self, value: u32) {
        self.signed(if value == u32::MAX { -1 } else { i64::from(value) });
    }

    // Names.

    /// Show a value under -X: its number, its name, or both. `name` writes the name.
    pub fn named(&mut self, number: impl FnOnce(&mut Self), name: impl FnOnce(&mut Self)) {
        match self.names {
            Names::Raw => number(self),
            Names::Abbreviated => name(self),
            Names::Verbose => {
                number(self);
                self.put(" /* ");
                self.with_names(name);
                self.put(" */");
            }
        }
    }

    /// Write something that has names in it whatever -X says.
    pub fn with_names(&mut self, write: impl FnOnce(&mut Self)) {
        let names = std::mem::replace(&mut self.names, Names::Abbreviated);
        write(self);
        self.names = names;
    }

    /// A number under -X that is not made of the flags of one set.
    pub fn kinds(&mut self, value: u64, name: impl FnOnce(&mut Self, u64)) {
        self.named(|show| show.hex(value), |show| name(show, value));
    }

    /// A value that is one of a set.
    pub fn choice(&mut self, set: Set, value: u64, unknown: &str) {
        match set.iter().find(|known| known.1 == value) {
            Some((name, _)) => self.named(|show| show.hex(value), |show| show.put(name)),
            None => self.unknown(value, unknown),
        }
    }
    /// The same for values that are written in decimal.
    pub fn choice_in_tens(&mut self, set: Set, value: u64, unknown: &str) {
        match set.iter().find(|known| known.1 == value) {
            Some((name, _)) => self.named(|show| show.number(value), |show| show.put(name)),
            None => {
                self.number(value);
                if self.names != Names::Raw {
                    self.write(format_args!(" /* {unknown} */"));
                }
            }
        }
    }
    /// A value of 32 bits that is one of a set.
    pub fn choice32(&mut self, set: Set, value: u64, unknown: &str) {
        match set.iter().find(|known| known.1 as u32 == value as u32) {
            Some((name, _)) => self.named(|show| show.hex(value & 0xffff_ffff), |show| show.put(name)),
            None => self.unknown(value & 0xffff_ffff, unknown),
        }
    }
    /// The same, where a value without a name is only a number.
    pub fn choice_plain(&mut self, set: Set, value: u64) {
        if set.iter().any(|known| known.1 == value) {
            self.choice(set, value, "");
        } else {
            self.hex(value);
        }
    }
    pub fn unknown(&mut self, value: u64, unknown: &str) {
        self.hex(value);
        if self.names != Names::Raw && !unknown.is_empty() {
            self.put(" /* ");
            self.put(unknown);
            self.put(" */");
        }
    }

    /// A value that is made of flags of a set.
    pub fn flags(&mut self, set: Set, value: u64, unknown: &str) {
        if value == 0 {
            return match set.iter().find(|known| known.1 == 0) {
                Some((name, _)) => self.named(|show| show.put("0"), |show| show.put(name)),
                None => self.put("0"),
            };
        }
        match self.names {
            Names::Raw => self.hex(value),
            Names::Verbose if set.iter().any(|known| known.1 & value != 0) => {
                self.hex(value);
                self.put(" /* ");
                self.flag_names(set, value, unknown);
                self.put(" */");
            }
            _ => self.flag_names(set, value, unknown),
        }
    }
    fn flag_names(&mut self, set: Set, value: u64, unknown: &str) {
        let rest = self.add_flags(set, value, true);
        if rest == value {
            self.unknown(value, unknown);
        } else if rest != 0 {
            self.put("|");
            self.hex(rest);
        }
    }
    /// Write the names of the flags with bars between them, and return the bits that have none.
    pub fn add_flags(&mut self, set: Set, value: u64, mut first: bool) -> u64 {
        let mut rest = value;
        for &(name, bits) in set {
            if bits != 0 && rest & bits == bits {
                if !first {
                    self.put("|");
                }
                first = false;
                self.put(name);
                rest &= !bits;
                if rest == 0 {
                    break;
                }
            }
        }
        rest
    }
    /// The names of flags that follow another one, each with its bar, and the rest as a number.
    pub fn add_all_flags(&mut self, set: Set, value: u64) {
        let rest = self.add_flags(set, value, false);
        if rest != 0 {
            self.put("|");
            self.hex(rest);
        }
    }
    /// Say after the result which flags it has.
    pub fn noted_flags(&mut self, before: &str, set: Set, value: u64) {
        let note = self.aside(|show| show.flags(set, value, ""));
        self.say(" (");
        self.say(before);
        self.note.extend(note);
        self.say(")");
        self.hex_result = true;
    }
    /// Say after the result which of the values it is.
    pub fn noted_choice(&mut self, set: Set, value: u64) {
        let note = self.aside(|show| show.with_names(|show| show.choice(set, value, "")));
        self.say(" (");
        self.note.extend(note);
        self.say(")");
        self.hex_result = true;
    }

    /// The flags that follow a value of the same argument, each with its bar.
    pub fn more_flags(&mut self, set: Set, value: u64) {
        if value == 0 {
            return;
        }
        if self.names == Names::Abbreviated {
            let rest = self.add_flags(set, value, false);
            if rest != 0 {
                self.put("|");
                self.hex(rest);
            }
        } else {
            self.put("|");
            self.flags(set, value, "");
        }
    }

    // Memory.

    /// Read from the program as far as it can be read.
    pub fn read(&mut self, address: u64, bytes: &mut [u8]) -> usize {
        let mut done = 0;
        while done < bytes.len() {
            let Some(at) = address.checked_add(done as u64) else {
                break;
            };
            let rest = bytes.len() - done;
            if rest >= PAGE {
                let read = bu_sys::tracer::read_memory(self.thread, at, &mut bytes[done..]);
                return done + read;
            }
            let start = at & !(PAGE as u64 - 1);
            if self.page.start != start {
                self.page.length = bu_sys::tracer::read_memory(self.thread, start, &mut self.page.bytes[..]);
                self.page.start = start;
            }
            let from = (at - start) as usize;
            let count = self.page.length.saturating_sub(from).min(rest);
            if count == 0 {
                break;
            }
            bytes[done..done + count].copy_from_slice(&self.page.bytes[from..from + count]);
            done += count;
        }
        done
    }
    /// A whole piece of memory, or nothing.
    pub fn get<const N: usize>(&mut self, address: u64) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        (address != 0 && self.read(address, &mut bytes) == N).then_some(bytes)
    }
    pub fn get_u32(&mut self, address: u64) -> Option<u32> {
        self.get(address).map(u32::from_ne_bytes)
    }
    pub fn get_u64(&mut self, address: u64) -> Option<u64> {
        self.get(address).map(u64::from_ne_bytes)
    }

    /// A structure of a fixed size, in braces. Its address stands for it where it can't be read, or shouldn't be.
    pub fn record<const N: usize>(&mut self, address: u64, members: impl FnOnce(&mut Self, Record<'_>)) {
        if !self.follow {
            return self.pointer(address);
        }
        match self.get::<N>(address) {
            Some(bytes) => {
                self.put("{");
                members(self, Record(&bytes));
                self.put("}");
            }
            None => self.pointer(address),
        }
    }
    /// The same for what a call fills in, which is not there after an error.
    pub fn filled<const N: usize>(&mut self, address: u64, members: impl FnOnce(&mut Self, Record<'_>)) {
        if self.failed() {
            self.pointer(address);
        } else {
            self.record::<N>(address, members);
        }
    }
    /// One value that a pointer points to: [5].
    pub fn pointed<const N: usize>(&mut self, address: u64, value: impl FnOnce(&mut Self, Record<'_>)) {
        if !self.follow {
            return self.pointer(address);
        }
        match self.get::<N>(address) {
            Some(bytes) => {
                self.put("[");
                value(self, Record(&bytes));
                self.put("]");
            }
            None => self.pointer(address),
        }
    }

    /// How many elements of a list are shown.
    fn most(&self) -> u64 {
        if self.short { MOST_ELEMENTS.min(self.config.length as u64) } else { MOST_ELEMENTS }
    }
    /// An array of `count` elements of N bytes.
    pub fn array<const N: usize>(
        &mut self,
        address: u64,
        count: u64,
        mut element: impl FnMut(&mut Self, Record<'_>, usize),
    ) {
        if address != 0 && count == 0 {
            return self.put("[]");
        }
        if address == 0 || !self.follow {
            return self.pointer(address);
        }
        let most = self.most();
        for index in 0..count {
            if index >= most || self.text.len() > MOST_TEXT {
                if index == 0 {
                    self.put("[");
                }
                self.rest();
                break;
            }
            let place = address.wrapping_add(index.wrapping_mul(N as u64));
            let Some(bytes) = self.get::<N>(place) else {
                if index == 0 {
                    return self.pointer(address);
                }
                self.next();
                self.put("... /* ");
                self.pointer(place);
                self.put(" */");
                break;
            };
            if index == 0 {
                self.put("[");
            } else {
                self.put(", ");
            }
            element(self, Record(&bytes), index as usize);
        }
        self.put("]");
    }

    // Strings.

    /// The bytes of a string in quotes, without what stands after them.
    pub fn quoted(&mut self, bytes: &[u8]) {
        self.put("\"");
        self.escaped(bytes, b"\"\\");
        self.put("\"");
    }
    /// The bytes with escapes, also for each of `marks`.
    pub fn escaped(&mut self, bytes: &[u8], marks: &[u8]) {
        let printable = |byte: u8| matches!(byte, 9..=13 | b' '..=b'~');
        let whole = match self.config.hex {
            Hex::All => true,
            Hex::Strings => !bytes.iter().all(|&byte| printable(byte)),
            Hex::None | Hex::Characters => false,
        };
        if whole {
            for byte in bytes {
                self.write(format_args!("\\x{byte:02x}"));
            }
            return;
        }
        for (at, &byte) in bytes.iter().enumerate() {
            match byte {
                b'"' | b'\\' if marks.contains(&byte) => self.text.extend([b'\\', byte]),
                b'\t' => self.put("\\t"),
                b'\n' => self.put("\\n"),
                11 => self.put("\\v"),
                12 => self.put("\\f"),
                b'\r' => self.put("\\r"),
                b' '..=b'~' if !marks.contains(&byte) => self.text.push(byte),
                _ if self.config.hex == Hex::Characters => self.write(format_args!("\\x{byte:02x}")),
                // The shortest form, unless a digit follows that would belong to it.
                _ if bytes.get(at + 1).is_some_and(|next| matches!(next, b'0'..=b'7')) => self.write(format_args!("\\{byte:03o}")),
                _ => self.write(format_args!("\\{byte:o}")),
            }
        }
    }

    /// A name of a file: a whole string, however long it is.
    pub fn path(&mut self, address: u64) {
        let most = 4096;
        self.terminated(address, most);
    }
    /// A string that ends with a zero, cut as -s says.
    pub fn string(&mut self, address: u64) {
        self.terminated(address, self.config.length);
    }
    fn terminated(&mut self, address: u64, most: usize) {
        if address == 0 {
            return self.put("NULL");
        }
        match self.get_string(address, most) {
            Some((bytes, ends)) => {
                self.quoted(&bytes);
                if !ends {
                    self.put("...");
                }
            }
            None => self.hex(address),
        }
    }
    /// The bytes up to the zero, or at most `most` of them, and whether the zero was there.
    pub fn get_string(&mut self, address: u64, most: usize) -> Option<(Vec<u8>, bool)> {
        let mut bytes = Vec::new();
        let mut piece = [0; 256];
        while bytes.len() <= most {
            let at = address.wrapping_add(bytes.len() as u64);
            // Only to the end of a page, because the next one may not be there.
            let room = (PAGE - (at as usize & (PAGE - 1))).min(piece.len()).min(most + 1 - bytes.len());
            let count = self.read(at, &mut piece[..room]);
            if count == 0 {
                return None;
            }
            if let Some(end) = piece[..count].iter().position(|&byte| byte == 0) {
                bytes.extend_from_slice(&piece[..end]);
                return Some((bytes, true));
            }
            bytes.extend_from_slice(&piece[..count]);
        }
        bytes.truncate(most);
        Some((bytes, false))
    }
    /// Data of a length that is known, cut as -s says.
    pub fn data(&mut self, address: u64, length: u64) {
        if address == 0 {
            return self.put("NULL");
        }
        let most = self.config.length;
        let mut bytes = vec![0; most.min(length as usize)];
        if self.read(address, &mut bytes) < bytes.len() {
            return self.hex(address);
        }
        self.quoted(&bytes);
        if length > most as u64 {
            self.put("...");
        }
    }
    /// Data that is no text, all in hexadecimal.
    pub fn data_in_hex(&mut self, address: u64, length: u64) {
        let mut bytes = vec![0; self.config.length.min(length as usize)];
        if address == 0 || self.read(address, &mut bytes) < bytes.len() {
            return self.pointer(address);
        }
        self.all_in_hex(&bytes);
        if length > bytes.len() as u64 {
            self.put("...");
        }
    }
    /// All of the bytes in hexadecimal.
    pub fn all_in_hex(&mut self, bytes: &[u8]) {
        self.put("\"");
        for byte in bytes {
            self.write(format_args!("\\x{byte:02x}"));
        }
        self.put("\"");
    }
    /// The same, cut as -s says.
    pub fn quoted_in_hex(&mut self, bytes: &[u8]) {
        let most = self.config.length.min(bytes.len());
        self.all_in_hex(&bytes[..most]);
        if bytes.len() > most {
            self.put("...");
        }
    }
    /// A string that the call cuts at a length of its own.
    pub fn text_of(&mut self, address: u64, most: usize) {
        self.terminated(address, most.min(self.config.length));
    }
    /// An array of strings that ends with a null pointer.
    pub fn words(&mut self, address: u64) {
        if address == 0 || !self.follow {
            return self.pointer(address);
        }
        let most = self.most();
        for index in 0.. {
            let place = address.wrapping_add(index * 8);
            let Some(word) = self.get_u64(place) else {
                if index == 0 {
                    return self.pointer(address);
                }
                self.put(", ... /* ");
                self.pointer(place);
                self.put(" */");
                break;
            };
            if index == 0 {
                self.put("[");
            }
            if word == 0 {
                break;
            }
            self.next();
            if index >= most || self.text.len() > MOST_TEXT {
                self.put("...");
                break;
            }
            self.string(word);
        }
        self.put("]");
    }
    /// What a caller gave beyond the structure that is known, or nothing if it is all zero.
    pub fn bytes_after(&mut self, address: u64, from: u64, size: u64) -> Option<Vec<u8>> {
        // No structure of the kernel is larger than a page.
        let length = size.checked_sub(from)?.min(PAGE as u64) as usize;
        let mut bytes = vec![0; length];
        let count = self.read(address.wrapping_add(from), &mut bytes);
        if bytes[..count].iter().all(|&byte| byte == 0) {
            return None;
        }
        Some(self.aside(|show| {
            show.write(format_args!("/* bytes {from}..{} */ ", size - 1));
            show.data_in_hex(address.wrapping_add(from), length as u64);
        }))
    }
    pub fn more_bytes(&mut self, address: u64, from: u64, size: u64) {
        if let Some(text) = self.bytes_after(address, from, size) {
            self.next();
            self.text.extend(text);
        }
    }

    /// A string in an array of a structure, which ends with a zero or with the array.
    pub fn held(&mut self, bytes: &[u8]) {
        let end = bytes.iter().position(|&byte| byte == 0);
        self.quoted(&bytes[..end.unwrap_or(bytes.len())]);
        if end.is_none() {
            self.put("...");
        }
    }

    /// The same, cut as -s says.
    pub fn held_in(&mut self, bytes: &[u8]) {
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
        let most = self.config.length.min(end);
        self.quoted(&bytes[..most]);
        if most < end {
            self.put("...");
        }
    }

    // What many calls have.

    pub fn signal(&mut self, number: u64) {
        match signal_name(number) {
            Some(name) => self.named(|show| show.number(number), |show| show.put(&name)),
            None => self.signed(i64::from(number as i32)),
        }
    }
    /// A set of signals. The one of what is not in it is shown where it is shorter.
    pub fn signals(&mut self, address: u64, size: u64) {
        if address == 0 || !self.follow {
            return self.pointer(address);
        }
        match self.get_u64(address).filter(|_| size >= 8) {
            Some(set) => self.signal_set(set),
            None => self.hex(address),
        }
    }
    pub fn signal_set(&mut self, set: u64) {
        let is_full = set.count_ones() >= 64 * 2 / 3;
        self.put(if is_full { "~[" } else { "[" });
        let set = if is_full { !set } else { set };
        let mut first = true;
        for signal in (1..=64).filter(|signal| set >> (signal - 1) & 1 != 0) {
            if !first {
                self.put(" ");
            }
            first = false;
            match signal_name(signal) {
                Some(name) => self.named(|show| show.number(signal), |show| show.put(&name[3..])),
                None => self.number(signal),
            }
        }
        self.put("]");
    }

    /// The type and the permissions of a file.
    pub fn file_mode(&mut self, mode: u32) {
        let kind = names::S_IF.iter().find(|kind| kind.1 as u32 == mode & 0o170_000);
        // Without a type the permissions stand alone.
        if kind.is_none() && mode & 0o170_000 != 0 {
            return self.octal(mode);
        }
        self.named(
            |show| show.write(format_args!("0{mode:o}")),
            |show| {
                if let Some((name, _)) = kind {
                    show.write(format_args!("{name}|"));
                }
                for (bit, name) in [(0o4000, "S_ISUID|"), (0o2000, "S_ISGID|"), (0o1000, "S_ISVTX|")] {
                    if mode & bit != 0 {
                        show.put(name);
                    }
                }
                show.octal(mode & 0o777);
            },
        );
    }
    /// The number of a device.
    pub fn device(&mut self, device: u64) {
        let major = device >> 8 & 0xfff | device >> 32 & !0xfff;
        let minor = device & 0xff | device >> 12 & !0xff & 0xffff_ffff;
        self.named(|show| show.hex(device), |show| show.makedev(major, minor));
    }
    pub fn makedev(&mut self, major: u64, minor: u64) {
        self.put("makedev(");
        self.hex(major);
        self.put(", ");
        self.hex(minor);
        self.put(")");
    }

    /// The members of a struct timespec, or of a struct timeval with "tv_usec".
    pub fn time(&mut self, time: Record<'_>, at: usize, part: &str) {
        self.field("tv_sec");
        self.signed(time.i64(at));
        self.field(part);
        self.signed(time.i64(at + 8));
    }
    /// A whole struct timespec or timeval in an array.
    pub fn time_alone(&mut self, time: Record<'_>, part: &str) {
        self.put("{");
        self.time(time, 0, part);
        self.put("}");
    }
    /// The date and time of a number of seconds since 1970, in a comment.
    pub fn when(&mut self, seconds: i64, nanoseconds: u64) {
        if seconds == 0 && nanoseconds == 0 {
            return;
        }
        let nanoseconds = u32::try_from(nanoseconds).unwrap_or(u32::MAX);
        let text = bu_time::Timestamp::new(seconds, nanoseconds).ok().and_then(|time| {
            let format = if nanoseconds == 0 { "%Y-%m-%dT%H:%M:%S%z" } else { "%Y-%m-%dT%H:%M:%S.%N%z" };
            local_zone().format(time, format).ok()
        });
        if let Some(text) = text {
            self.write(format_args!(" /* {text} */"));
        }
    }
    /// A number of clock ticks, of which there are 100 in a second for programs.
    pub fn ticks(&mut self, value: u64) {
        self.number(value);
        if value != 0 && self.names != Names::Raw {
            self.write(format_args!(" /* {}.{:02} s */", value / 100, value % 100));
        }
    }
    /// A pointer to a struct timespec.
    pub fn timespec(&mut self, address: u64) {
        self.record::<16>(address, |show, time| show.time(time, 0, "tv_nsec"));
    }
    pub fn timeval(&mut self, address: u64) {
        self.record::<16>(address, |show, time| show.time(time, 0, "tv_usec"));
    }
    /// One inside of a structure.
    pub fn time_member(&mut self, name: &str, time: Record<'_>, at: usize, part: &str) {
        self.field(name);
        self.put("{");
        self.time(time, at, part);
        self.put("}");
    }
}

/// SIGINT for 2, and SIGRT_2 for 34. The first two real-time signals are the kernel's 32 and 33.
pub fn signal_name(number: u64) -> Option<std::borrow::Cow<'static, str>> {
    match number {
        32 => Some("SIGRTMIN".into()),
        33..=64 => Some(format!("SIGRT_{}", number - 32).into()),
        _ => names::SIGNAL.iter().find(|signal| signal.1 == number).map(|signal| signal.0.into()),
    }
}

/// The time zone of whoever started the program.
pub fn local_zone() -> &'static bu_time::Zone {
    static ZONE: std::sync::OnceLock<bu_time::Zone> = std::sync::OnceLock::new();
    ZONE.get_or_init(|| {
        let name = std::env::var("TZ").ok();
        bu_time::Zone::load(name.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
    })
}
