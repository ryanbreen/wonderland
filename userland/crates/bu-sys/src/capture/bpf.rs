//! The devices of bpf(4).
//!
//! The requests are those of the manual page. Their numbers come from the rule that both systems
//! have in sys/ioccom.h: the direction, the size of the argument, the letter B, and the number.
use super::{Counts, Each, Frame, From, Instruction, Wish};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::fd::{AsFd, AsRawFd},
    time::Duration,
};

const NONE: usize = 0x2000_0000;
const OUT: usize = 0x4000_0000;
const IN: usize = 0x8000_0000;
const fn request(way: usize, size: usize, number: usize) -> usize {
    way | size << 16 | (b'B' as usize) << 8 | number
}
const BIOCSBLEN: usize = request(IN | OUT, 4, 102);
const BIOCSETF: usize = request(IN, 16, 103);
const BIOCPROMISC: usize = request(NONE, 0, 105);
const BIOCGDLT: usize = request(OUT, 4, 106);
const BIOCSETIF: usize = request(IN, 32, 108);
const BIOCSRTIMEOUT: usize = request(IN, 16, 109);
const BIOCGSTATS: usize = request(OUT, 8, 111);
const BIOCIMMEDIATE: usize = request(IN, 4, 112);
const BIOCSSEESENT: usize = request(IN, 4, 119);
const BIOCSDLT: usize = request(IN, 4, 120);
const BIOCGDLTLIST: usize = request(IN | OUT, size_of::<List>(), 121);

/// struct bpf_dltlist: how many link types there is room for, and where.
#[cfg_attr(target_os = "macos", repr(C, packed(4)))]
#[cfg_attr(target_os = "freebsd", repr(C))]
struct List {
    count: u32,
    place: *mut u32,
}

/// Where struct bpf_hdr has the lengths, behind a time of two words of four or of eight bytes,
/// and what a header is aligned to.
const LENGTHS: usize = if cfg!(target_os = "macos") { 8 } else { 16 };
const ALIGNED: usize = if cfg!(target_os = "macos") { 4 } else { 8 };

unsafe extern "C" {
    // SAFETY: the signature is that of ioctl(2).
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
}

pub struct Capture {
    device: File,
    buffer: Vec<u8>,
    link: u32,
}

/// Ask a device something. The argument has the size that is part of the request, and no address
/// in it.
fn ask<const N: usize>(device: &File, request: usize, argument: &mut [u8; N]) -> io::Result<()> {
    if request >> 16 & 0x1fff != N {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: the kernel reads or writes as many bytes of the live argument as the request says,
    // and that is all of it.
    match unsafe { ioctl(device.as_raw_fd(), request as _, argument.as_mut_ptr()) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

impl Capture {
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        let open = |name: &str| OpenOptions::new().read(true).open(name);
        // FreeBSD makes a new device each time. macOS has a number of them, and one that
        // another program has open is busy.
        let device = if cfg!(target_os = "freebsd") {
            open("/dev/bpf")?
        } else {
            let mut number = 0;
            loop {
                match open(&format!("/dev/bpf{number}")) {
                    Err(e) if e.kind() == io::ErrorKind::ResourceBusy => number += 1,
                    other => break other?,
                }
            }
        };
        // The buffer can only be set before the interface is. The kernel lowers a size that is
        // too great, and writes back what it took.
        let mut size = (wish.buffer.clamp(1 << 15, 1 << 24) as u32).to_ne_bytes();
        ask(&device, BIOCSBLEN, &mut size)?;
        // struct ifreq: a name of up to 15 bytes, and here nothing else.
        let mut name = [0; 32];
        let room = name[..15].get_mut(..wish.name.len());
        room.ok_or_else(|| io::Error::from_raw_os_error(6))?
            .copy_from_slice(wish.name);
        ask(&device, BIOCSETIF, &mut name)?;
        if wish.promiscuous {
            // SAFETY: the request has no argument.
            if unsafe { ioctl(device.as_raw_fd(), BIOCPROMISC as _) } == -1 {
                return Err(io::Error::last_os_error());
            }
        }
        if wish.immediate {
            ask(&device, BIOCIMMEDIATE, &mut 1u32.to_ne_bytes())?;
        }
        // struct timeval: a tenth of a second, after which a read gives what there is.
        let mut time = [0; 16];
        time[8..12].copy_from_slice(&100_000u32.to_ne_bytes());
        ask(&device, BIOCSRTIMEOUT, &mut time)?;
        let mut link = [0; 4];
        ask(&device, BIOCGDLT, &mut link)?;
        Ok(Self {
            device,
            buffer: vec![0; u32::from_ne_bytes(size) as usize],
            link: u32::from_ne_bytes(link),
        })
    }
    pub fn links(&self) -> io::Result<Vec<u32>> {
        let mut found = vec![0u32; 64];
        let mut list = List {
            count: found.len() as u32,
            place: found.as_mut_ptr(),
        };
        // SAFETY: the kernel reads the live record, writes at most as many words as it says to
        // the live list, and writes back their number.
        let done = unsafe { ioctl(self.device.as_raw_fd(), BIOCGDLTLIST as _, &raw mut list) };
        if done == -1 {
            return Err(io::Error::last_os_error());
        }
        found.truncate(list.count as usize);
        // Its own is the first.
        found.retain(|link| *link != self.link);
        found.insert(0, self.link);
        Ok(found)
    }
    pub fn set_link(&self, link: u32) -> io::Result<()> {
        ask(&self.device, BIOCSDLT, &mut link.to_ne_bytes())
    }
    pub fn only(&self, sent: bool) -> io::Result<()> {
        // FreeBSD has the number 2 for those that go out. macOS cannot leave out the others.
        let way: u32 = match sent {
            true if cfg!(target_os = "macos") => return Err(io::ErrorKind::Unsupported.into()),
            true => 2,
            false => 0,
        };
        ask(&self.device, BIOCSSEESENT, &mut way.to_ne_bytes())
    }
    pub fn start(&mut self, program: &[Instruction]) -> io::Result<bool> {
        // struct bpf_program: how many instructions there are, and where.
        #[repr(C)]
        struct Program {
            count: u32,
            place: *const Instruction,
        }
        let value = Program {
            count: program.len() as u32,
            place: program.as_ptr(),
        };
        // SAFETY: the kernel reads the live record, and through its address the instructions,
        // whose number is right. Instruction has the layout of struct bpf_insn. It also empties
        // the buffer.
        let done = unsafe { ioctl(self.device.as_raw_fd(), BIOCSETF as _, &raw const value) };
        match done {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(true),
        }
    }
    pub fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        match crate::screen::poll_input(Some(self.device.as_fd()), wait) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
            Err(e) => return Err(e),
        }
        let size = match self.device.read(&mut self.buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
            other => other?,
        };
        match packets(&mut self.buffer[..size], each) {
            Some(_) => Ok(()),
            None => Err(io::ErrorKind::InvalidData.into()),
        }
    }
    pub fn counts(&mut self) -> io::Result<Counts> {
        let mut words = [0; 8];
        ask(&self.device, BIOCGSTATS, &mut words)?;
        Ok(Counts {
            received: word(&words, 0).unwrap_or(0).into(),
            dropped: word(&words, 4).map(u64::from),
        })
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let found = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_ne_bytes(*found))
}

/// Hand over the packets of a buffer: each has struct bpf_hdr before it.
fn packets(mut rest: &mut [u8], each: &mut Each<'_>) -> Option<bool> {
    while !rest.is_empty() {
        let (seconds, micros) = match LENGTHS {
            8 => (word(rest, 0)?.into(), word(rest, 4)?),
            _ => (i64::from_ne_bytes(*rest.first_chunk()?), word(rest, 8)?),
        };
        let taken = word(rest, LENGTHS)? as usize;
        let length = word(rest, LENGTHS + 4)? as usize;
        let header: [u8; 2] = *rest.get(LENGTHS + 8..)?.first_chunk()?;
        let header = usize::from(u16::from_ne_bytes(header));
        let end = header.checked_add(taken)?;
        let next = end.next_multiple_of(ALIGNED).min(rest.len());
        if header == 0 || end > rest.len() {
            return None;
        }
        let (this, others) = rest.split_at_mut(next);
        let frame = Frame {
            seconds,
            nanos: micros.saturating_mul(1000),
            length,
            bytes: &mut this[header..end],
            start: 0,
            from: From::default(),
            tag: None,
        };
        if !each(frame) {
            return Some(false);
        }
        rest = others;
    }
    Some(true)
}
