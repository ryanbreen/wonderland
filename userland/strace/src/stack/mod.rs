//! The functions that lead to a call, for -k: from where a thread is, through the frames on its stack, to where it began.
//!
//! What a function did to the stack is in the frame records of its file. Where a function has none, the frame pointer and
//! the return address are used as the procedure call standards of the two processors have them: System V Application
//! Binary Interface, AMD64 Architecture Processor Supplement, and Procedure Call Standard for the Arm 64-bit Architecture.
mod frames;
mod image;
#[cfg(test)]
mod tests;

use bu_proc::{Mapping, Proc};
use bu_sys::tracer;
use frames::{evaluate, Frame, Row, Rule, COUNT};
use image::{Image, Source, MACHINE};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

/// The longest name of a function that is shown.
const LONGEST: usize = 4096;
/// Files that are kept in mind.
const MOST: usize = 256;

type Registers = [Option<u64>; COUNT];

/// What differs between the two processors, in the numbers that DWARF gives to the registers.
#[derive(Clone, Copy)]
struct Processor {
    stack: usize,
    /// The frame pointer.
    frame: usize,
    /// The register with the return address after a call, if there is one.
    link: Option<usize>,
    /// The instructions with which a signal handler returns to the kernel, rt_sigreturn(2).
    returns: &'static [&'static [u8]],
    /// Where the registers of the interrupted function are from the stack pointer on, by their numbers, and at the end the
    /// place of its next instruction: struct ucontext and struct sigcontext of the kernel's public headers.
    saved: &'static [(usize, u64)],
    next: u64,
    /// Where the kernel keeps each register, by its number, in what it tells a tracer, and where the next instruction.
    order: &'static [usize],
    instruction: usize,
}
const AMD64: Processor = Processor {
    stack: 7,
    frame: 6,
    link: None,
    returns: &[b"\x48\xc7\xc0\x0f\0\0\0\x0f\x05", b"\xb8\x0f\0\0\0\x0f\x05"],
    saved: &[
        (8, 40), (9, 48), (10, 56), (11, 64), (12, 72), (13, 80), (14, 88), (15, 96), (5, 104), (4, 112), (6, 120),
        (3, 128), (1, 136), (0, 144), (2, 152), (7, 160),
    ],
    next: 168,
    order: &[10, 12, 11, 5, 13, 14, 4, 19, 9, 8, 7, 6, 3, 2, 1, 0],
    instruction: 16,
};
const ARM64: Processor = Processor {
    stack: 31,
    frame: 29,
    link: Some(30),
    returns: &[b"\x68\x11\x80\xd2\x01\0\0\xd4"],
    saved: &{
        // siginfo is 128 bytes, and uc_mcontext begins 176 bytes after it with the address of a fault.
        let mut saved = [(0, 0); 32];
        let mut number = 0;
        while number < 32 {
            saved[number] = (number, 312 + 8 * number as u64);
            number += 1;
        }
        saved
    },
    next: 568,
    order: &{
        let mut order = [0; 32];
        let mut number = 0;
        while number < 32 {
            order[number] = number;
            number += 1;
        }
        order
    },
    instruction: 32,
};
const HERE: Processor = if cfg!(target_arch = "x86_64") { AMD64 } else { ARM64 };

/// The memory of what is traced.
trait Memory {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> usize;
    fn word(&mut self, address: u64) -> Option<u64> {
        let mut bytes = [0; 8];
        (self.read(address, &mut bytes) == 8).then(|| u64::from_le_bytes(bytes))
    }
}
struct Thread {
    id: i32,
    /// A part of its stack, because many words close to each other are read.
    start: u64,
    window: Vec<u8>,
}
impl Memory for Thread {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> usize {
        let at = address.wrapping_sub(self.start);
        let end = at.saturating_add(bytes.len() as u64);
        if let Some(there) = usize::try_from(at).ok().and_then(|at| self.window.get(at..end as usize)) {
            bytes.copy_from_slice(there);
            return bytes.len();
        }
        let mut window = vec![0; 4096];
        let count = tracer::read_memory(self.id, address, &mut window);
        window.truncate(count);
        (self.start, self.window) = (address, window);
        let count = count.min(bytes.len());
        bytes[..count].copy_from_slice(&self.window[..count]);
        count
    }
}

/// Where a thread stopped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// After the instruction of a call.
    Call,
    /// Before the first instruction of a program.
    Program,
}

pub struct Stacks {
    /// The most frames that are shown.
    limit: u64,
    proc: Proc,
    /// The files by where and what they are.
    images: HashMap<(Vec<u8>, (u64, u64), u64), Option<Image>>,
}
impl Stacks {
    pub fn new(limit: u64) -> Self {
        Self { limit, proc: Proc::new("/"), images: HashMap::new() }
    }

    /// Show the frames of a stopped thread, one in each line, with the innermost first.
    pub fn show(&mut self, id: i32, stop: Stop, out: &mut Vec<u8>) {
        let (Ok(words), Ok(maps)) = (tracer::registers(id), self.proc.maps(id as u32)) else {
            // It was killed, and says so by itself.
            return;
        };
        let mut registers = [None; COUNT];
        for (number, &place) in HERE.order.iter().enumerate() {
            registers[number] = words.get(place).copied();
        }
        let Some(&next) = words.get(HERE.instruction) else {
            return;
        };
        let mut memory = Thread { id, start: 0, window: Vec::new() };
        if self.images.len() >= MOST {
            self.images.clear();
        }
        let images = &mut self.images;
        let mut find = |mapping: &Mapping, memory: &mut Thread, use_image: &mut dyn FnMut(&mut Image)| {
            let key = (mapping.path.clone(), mapping.device, mapping.inode);
            let image = images.entry(key).or_insert_with(|| {
                let source = if mapping.path == b"[vdso]" { code_of_kernel(mapping, memory) } else { open(id, mapping) };
                Image::new(source?, MACHINE)
            });
            if let Some(image) = image {
                use_image(image);
            }
        };
        let mut walk = Walk { processor: HERE, registers, next, is_first: true, is_exact: stop == Stop::Program };
        for _ in 0..self.limit {
            if !walk.frame(&maps, &mut memory, &mut find, out) {
                break;
            }
        }
    }
}

/// The part of the kernel that is in every program: a whole file in memory.
fn code_of_kernel(mapping: &Mapping, memory: &mut Thread) -> Option<Source> {
    let length = mapping.end.checked_sub(mapping.start).filter(|&length| length <= 1 << 20)?;
    let mut bytes = vec![0; length as usize];
    let count = tracer::read_memory(memory.id, mapping.start, &mut bytes);
    (count == bytes.len()).then_some(Source::Memory(bytes))
}
/// The file of a mapping, also if it has no name any more, or if the thread sees other files than strace does.
fn open(id: i32, mapping: &Mapping) -> Option<Source> {
    // O_NONBLOCK, because something else may have the name now.
    let open = |path: &OsStr| OpenOptions::new().read(true).custom_flags(0o4000).open(path);
    let own = |file: std::io::Result<File>| {
        let file = file.ok()?;
        let known = file.metadata().ok().filter(|known| known.is_file())?;
        Some((known.ino(), Source::File(file, known.len())))
    };
    if !mapping.path.starts_with(b"/") {
        return None;
    }
    let mut other = None;
    for root in [String::new(), format!("/proc/{id}/root")] {
        let path = [root.as_bytes(), &mapping.path].concat();
        match own(open(OsStr::from_bytes(&path))) {
            Some((inode, source)) if inode == mapping.inode => return Some(source),
            found => other = other.or(found),
        }
    }
    // Only root may ask for the very file. The one with the name is it as well where the file system has its own numbers.
    let same = own(open(OsStr::new(&format!("/proc/{id}/map_files/{:x}-{:x}", mapping.start, mapping.end))));
    same.or(other).map(|(_, source)| source)
}

/// What gives the file of a mapping to its last argument, if it is one that can be read.
type Find<'a, M> = &'a mut dyn FnMut(&Mapping, &mut M, &mut dyn FnMut(&mut Image));

struct Walk {
    processor: Processor,
    registers: Registers,
    /// The next instruction of this frame.
    next: u64,
    is_first: bool,
    /// The frame did not call the one before it, but was interrupted, or it hasn't begun.
    is_exact: bool,
}
impl Walk {
    /// Show one frame, go on to its caller, and say whether there is one.
    fn frame<M: Memory>(&mut self, maps: &[Mapping], memory: &mut M, find: Find<'_, M>, out: &mut Vec<u8>) -> bool {
        let is_return = self.is_return(memory);
        // The instruction after a call may belong to another function already.
        let back = u64::from(!self.is_exact && (self.is_first || !is_return));
        let place = self.next.wrapping_sub(back);
        let Some(mapping) = maps.iter().find(|mapping| (mapping.start..mapping.end).contains(&place)) else {
            return false;
        };
        if mapping.permissions.get(2) != Some(&b'x') {
            return false;
        }
        let offset = (place - mapping.start).wrapping_add(mapping.offset);
        let is_file = mapping.path.starts_with(b"/");
        let mut address = if is_file { offset } else { place };
        let mut name = Vec::new();
        let mut row = None;
        find(mapping, memory, &mut |image| {
            let Some(found) = image.address(offset) else {
                return;
            };
            address = found;
            if let Some((text, start)) = image.function(address) {
                let text = bu_demangle::demangle(&text[..text.len().min(LONGEST)], true);
                clean(&mut name, &text[..text.len().min(LONGEST)]);
                // Writing to memory does not fail.
                let _ = write!(name, "+{:#x}", address + back - start);
            }
            row = image.row(address);
        });
        out.extend(b" > ");
        clean(out, if mapping.path.is_empty() { b"[anonymous]" } else { &mapping.path });
        out.push(b'(');
        out.extend(name);
        let _ = writeln!(out, ") [{:#x}]", address.wrapping_add(back));
        let before = (self.next, self.registers[self.processor.stack]);
        let went = if is_return {
            self.interrupted(memory)
        } else {
            match row {
                Some(row) => self.caller(&row, memory),
                None => self.guess(maps, memory),
            }
        };
        self.is_first = false;
        went.is_some() && before != (self.next, self.registers[self.processor.stack])
    }

    /// Whether this is where a signal handler returns to.
    fn is_return(&self, memory: &mut impl Memory) -> bool {
        self.processor.returns.iter().any(|code| {
            // A thread that makes the call itself is behind it.
            let start = if self.is_first { self.next.wrapping_sub(code.len() as u64) } else { self.next };
            let mut bytes = [0; 16];
            memory.read(start, &mut bytes[..code.len()]) == code.len() && bytes.starts_with(code)
        })
    }
    /// Go on to the function that a signal interrupted.
    fn interrupted(&mut self, memory: &mut impl Memory) -> Option<()> {
        let stack = self.registers[self.processor.stack]?;
        let mut registers = [None; COUNT];
        for &(number, offset) in self.processor.saved {
            registers[number] = memory.word(stack.wrapping_add(offset));
        }
        self.next = memory.word(stack.wrapping_add(self.processor.next))?;
        self.registers = registers;
        self.is_exact = true;
        Some(())
    }

    /// Go on to the caller as the record of the function says.
    fn caller(&mut self, row: &Row, memory: &mut impl Memory) -> Option<()> {
        let old = self.registers;
        let mut word = |address| memory.word(address);
        let frame = match &row.frame {
            Frame::Register(register, offset) => old[*register]?.wrapping_add(*offset as u64),
            Frame::Expression(expression) => evaluate(expression, None, &old, &mut word)?,
        };
        for (number, rule) in row.rules.iter().enumerate() {
            self.registers[number] = match rule {
                Rule::Same if number == self.processor.stack => Some(frame),
                Rule::Same => old[number],
                Rule::Lost => None,
                Rule::At(offset) => word(frame.wrapping_add(*offset as u64)),
                Rule::Is(offset) => Some(frame.wrapping_add(*offset as u64)),
                Rule::Register(other) => old[*other],
                Rule::AtExpression(expression) => {
                    evaluate(expression, Some(frame), &old, &mut word).and_then(&mut word)
                }
                Rule::IsExpression(expression) => evaluate(expression, Some(frame), &old, &mut word),
            };
        }
        self.next = plain(self.registers[row.back]?)?;
        self.is_exact = row.is_signal;
        Some(())
    }

    /// Go on to the caller of a function without a record.
    fn guess(&mut self, maps: &[Mapping], memory: &mut impl Memory) -> Option<()> {
        let is_code = |address: u64| {
            let has = |mapping: &Mapping| (mapping.start..mapping.end).contains(&address.wrapping_sub(1));
            maps.iter().any(|mapping| has(mapping) && mapping.permissions.get(2) == Some(&b'x'))
        };
        let stack = self.registers[self.processor.stack]?;
        let is_first = self.is_first;
        self.is_exact = false;
        if is_first {
            // A short function that makes a call for its caller has no frame.
            let next = match self.processor.link {
                Some(link) => self.registers[link],
                None => memory.word(stack),
            };
            if let Some(next) = next.and_then(plain).filter(|&next| is_code(next)) {
                if self.processor.link.is_none() {
                    self.registers[self.processor.stack] = Some(stack.wrapping_add(8));
                }
                self.next = next;
                return Some(());
            }
        }
        let frame = self.registers[self.processor.frame].filter(|&frame| frame >= stack && frame % 8 == 0)?;
        self.next = plain(memory.word(frame.wrapping_add(8))?).filter(|&next| is_code(next))?;
        self.registers[self.processor.frame] = memory.word(frame);
        self.registers[self.processor.stack] = Some(frame.wrapping_add(16));
        Some(())
    }
}

/// A return address without the signature that ARM64 keeps in the bits above the address. 0 is where a stack ends.
fn plain(address: u64) -> Option<u64> {
    Some(address & 0xffff_ffff_ffff).filter(|&address| address != 0)
}

/// Add text from a file or a path, with the characters that would spoil a line in octal.
fn clean(out: &mut Vec<u8>, text: &[u8]) {
    for &byte in text {
        if byte < b' ' || byte == 0x7f {
            let _ = write!(out, "\\{byte:03o}");
        } else {
            out.push(byte);
        }
    }
}
