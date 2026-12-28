//! The ring of packet(7) in its third form, TPACKET_V3. The kernel fills one block after the
//! other with packets of any length, and hands each over when it is full, or when a time has
//! passed. A word in the block says whose it is.
//!
//! The numbers and the places in the records are those of linux/if_packet.h, which the kernel's
//! document on packet_mmap describes.
use super::{plain, Counts, Each, Frame, From, Instruction, Wish, ROOM};
use crate::netcfg::packet::{LinkAddress, PacketSocket};
use std::{
    ffi::c_void,
    io,
    os::fd::{AsFd, AsRawFd},
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

const SOL_SOCKET: i32 = 1;
const SO_ERROR: i32 = 4;
const SO_ATTACH_FILTER: i32 = 26;
const SOL_PACKET: i32 = 263;
const PACKET_ADD_MEMBERSHIP: i32 = 1;
const PACKET_RX_RING: i32 = 5;
const PACKET_STATISTICS: i32 = 6;
const PACKET_VERSION: i32 = 10;
const PACKET_RESERVE: i32 = 12;
const TPACKET_V3: i32 = 2;
const PACKET_MR_PROMISC: u16 = 1;
const ETH_P_ALL: u16 = 3;
/// Whose a block is.
const TP_STATUS_KERNEL: u32 = 0;
const TP_STATUS_USER: u32 = 1;
const TP_STATUS_VLAN_VALID: u32 = 1 << 4;
const TP_STATUS_VLAN_TPID_VALID: u32 = 1 << 6;
const MAP_SHARED: i32 = 1;
const PROT_READ_WRITE: i32 = 3;

/// A block holds a whole packet of the greatest length, with its header.
const BLOCK: usize = 1 << 18;
/// This is needed for a sum that the kernel checks, and says nothing about packets.
const SLOT: u32 = 1 << 11;
/// Where the words of a block's header are, and those of a packet's.
const BLOCK_STATUS: usize = 8;
const BLOCK_PACKETS: usize = 12;
const BLOCK_FIRST: usize = 16;
const PACKET_HEADER: usize = 48;
const ADDRESS: usize = 20;

unsafe extern "C" {
    // SAFETY: the signatures are those of setsockopt(2), getsockopt(2), mmap(2), and munmap(2).
    fn setsockopt(fd: i32, level: i32, name: i32, value: *const c_void, size: u32) -> i32;
    fn getsockopt(fd: i32, level: i32, name: i32, value: *mut c_void, size: *mut u32) -> i32;
    fn mmap(place: *mut u8, size: usize, access: i32, kind: i32, fd: i32, at: i64) -> *mut u8;
    fn munmap(place: *mut u8, size: usize) -> i32;
}

/// The memory that the kernel writes packets to.
struct Map {
    place: NonNull<u8>,
    size: usize,
}
impl Map {
    /// The word of a block that says whose it is.
    fn status(&self, block: usize) -> &AtomicU32 {
        let at = block * BLOCK + BLOCK_STATUS;
        assert!(at + 4 <= self.size);
        // SAFETY: the place is inside the mapping, which lasts as long as self, and a block
        // starts on a page. Both sides only use this word as a whole.
        unsafe { AtomicU32::from_ptr(self.place.as_ptr().add(at).cast()) }
    }
    /// A block, when it is ours. Its first words up to the status are left out, so that nothing
    /// aliases the status.
    fn block(&mut self, block: usize) -> Option<&mut [u8]> {
        if self.status(block).load(Ordering::Acquire) & TP_STATUS_USER == 0 {
            return None;
        }
        let from = block * BLOCK + BLOCK_PACKETS;
        // SAFETY: `status` checked that the block is inside the mapping. The kernel leaves the
        // block alone until `give_back`, which needs self again, so this is the only access.
        Some(unsafe {
            std::slice::from_raw_parts_mut(self.place.as_ptr().add(from), BLOCK - BLOCK_PACKETS)
        })
    }
    fn give_back(&mut self, block: usize) {
        self.status(block)
            .store(TP_STATUS_KERNEL, Ordering::Release);
    }
}
impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: this is the whole mapping of `Ring::new`, and nothing borrows it any more.
        unsafe { munmap(self.place.as_ptr(), self.size) };
    }
}

struct Ring {
    map: Map,
    socket: PacketSocket,
    index: i32,
    blocks: usize,
    at: usize,
    counts: [u64; 2],
}

pub enum Capture {
    Ring(Box<RingCapture>),
    /// A kernel without the ring.
    Plain(plain::Capture),
}
pub struct RingCapture(Ring);

impl Ring {
    fn new(wish: &Wish<'_>) -> io::Result<Self> {
        let socket = PacketSocket::capture(wish.whole, 0)?;
        let set = |name: i32, value: &[u8]| {
            // SAFETY: the kernel reads the live value within its length. None of the options
            // that are set here has an address in it.
            let done = unsafe {
                setsockopt(
                    socket.as_fd().as_raw_fd(),
                    SOL_PACKET,
                    name,
                    value.as_ptr().cast(),
                    value.len() as u32,
                )
            };
            match done {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        };
        set(PACKET_VERSION, &TPACKET_V3.to_ne_bytes())?;
        set(PACKET_RESERVE, &(ROOM as u32).to_ne_bytes())?;
        if wish.promiscuous && wish.index != 0 {
            // struct packet_mreq: the interface, the kind, and an address that is not used.
            let mut member = [0; 16];
            member[..4].copy_from_slice(&wish.index.to_ne_bytes());
            member[4..6].copy_from_slice(&PACKET_MR_PROMISC.to_ne_bytes());
            set(PACKET_ADD_MEMBERSHIP, &member)?;
        }
        let mut blocks = wish.buffer.div_ceil(BLOCK).clamp(2, 1 << 13);
        loop {
            // struct tpacket_req3: the size of a block, how many there are, the size of a slot,
            // how many there are, the time in milliseconds after which a block is handed over,
            // bytes of our own in each block, and features.
            let wait = if wish.immediate { 1 } else { 100 };
            let slots = (BLOCK / SLOT as usize * blocks) as u32;
            let request = [BLOCK as u32, blocks as u32, SLOT, slots, wait, 0, 0];
            match set(PACKET_RX_RING, request.map(u32::to_ne_bytes).as_flattened()) {
                Ok(()) => break,
                // There is less memory than that.
                Err(e) if e.kind() == io::ErrorKind::OutOfMemory && blocks > 2 => blocks /= 2,
                Err(e) => return Err(e),
            }
        }
        let size = blocks * BLOCK;
        // SAFETY: a new mapping of the ring, at a place that the kernel chooses, touches no
        // memory that anything has.
        let place = unsafe {
            mmap(
                std::ptr::null_mut(),
                size,
                PROT_READ_WRITE,
                MAP_SHARED,
                socket.as_fd().as_raw_fd(),
                0,
            )
        };
        if place as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        let place = NonNull::new(place).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self {
            map: Map { place, size },
            socket,
            index: wish.index,
            blocks,
            at: 0,
            counts: [0; 2],
        })
    }
    fn start(&mut self, program: &[Instruction]) -> io::Result<bool> {
        let count = u16::try_from(program.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // struct sock_fprog: how many instructions there are, and where.
        #[repr(C)]
        struct Program {
            count: u16,
            place: *const Instruction,
        }
        let value = Program {
            count,
            place: program.as_ptr(),
        };
        // SAFETY: the kernel reads the live record, and through its address the instructions,
        // whose number is right. Instruction has the layout of struct sock_filter.
        let done = unsafe {
            setsockopt(
                self.socket.as_fd().as_raw_fd(),
                SOL_SOCKET,
                SO_ATTACH_FILTER,
                (&raw const value).cast(),
                size_of::<Program>() as u32,
            )
        };
        if done != 0 {
            return Err(io::Error::last_os_error());
        }
        self.socket.bind(&LinkAddress {
            ifindex: self.index,
            protocol: ETH_P_ALL,
            ..LinkAddress::default()
        })?;
        Ok(true)
    }
    fn option<const N: usize>(&self, level: i32, name: i32) -> io::Result<[u8; N]> {
        let mut value = [0; N];
        let mut size = N as u32;
        // SAFETY: the kernel writes at most `size` bytes to the live value, and the size.
        let done = unsafe {
            getsockopt(
                self.socket.as_fd().as_raw_fd(),
                level,
                name,
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match done {
            0 => Ok(value),
            _ => Err(io::Error::last_os_error()),
        }
    }
    fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        if self.map.block(self.at).is_none() {
            match crate::screen::poll_input(Some(self.socket.as_fd()), wait) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                Err(e) => return Err(e),
            }
            // The wait also ends when something is wrong, such as an interface that went down.
            let error = i32::from_ne_bytes(self.option(SOL_SOCKET, SO_ERROR)?);
            if error != 0 {
                return Err(io::Error::from_raw_os_error(error));
            }
        }
        let Some(block) = self.map.block(self.at) else {
            return Ok(());
        };
        let more = packets(block, each);
        self.map.give_back(self.at);
        self.at = (self.at + 1) % self.blocks;
        match more {
            Some(_) => Ok(()),
            None => Err(io::ErrorKind::InvalidData.into()),
        }
    }
    fn counts(&mut self) -> io::Result<Counts> {
        // struct tpacket_stats_v3: packets, those that were dropped among them, and how often the
        // ring was full. Asking sets them to zero.
        let words: [u8; 12] = self.option(SOL_PACKET, PACKET_STATISTICS)?;
        for (sum, at) in self.counts.iter_mut().zip([0, 4]) {
            *sum += u64::from(word(&words, at).unwrap_or(0));
        }
        Ok(Counts {
            received: self.counts[0],
            dropped: Some(self.counts[1]),
        })
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let found = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_ne_bytes(*found))
}
fn half(bytes: &[u8], at: usize) -> Option<u16> {
    let found = bytes.get(at..)?.first_chunk()?;
    Some(u16::from_ne_bytes(*found))
}

/// Hand over the packets of a block. Nothing means that its numbers lead out of it.
fn packets(block: &mut [u8], each: &mut Each<'_>) -> Option<bool> {
    let count = word(block, 0)?;
    // The numbers count from the start of the block, and the slice starts later.
    let mut at = (word(block, BLOCK_FIRST - BLOCK_PACKETS)? as usize).checked_sub(BLOCK_PACKETS)?;
    for _ in 0..count {
        let header = block.get(at..at.checked_add(PACKET_HEADER + ADDRESS)?)?;
        let next = word(header, 0)? as usize;
        let (seconds, nanos) = (word(header, 4)?, word(header, 8)?);
        let (taken, length) = (word(header, 12)? as usize, word(header, 16)? as usize);
        let status = word(header, 20)?;
        let start = usize::from(half(header, 24)?);
        let tag = (status & TP_STATUS_VLAN_VALID != 0).then_some([
            match status & TP_STATUS_VLAN_TPID_VALID {
                0 => 0x8100,
                _ => half(header, 36)?,
            },
            word(header, 32)? as u16,
        ]);
        // struct sockaddr_ll: the family, the protocol, the interface, the kind of the hardware,
        // the kind of the packet, and an address with its length.
        let from = &header[PACKET_HEADER..];
        let from = From {
            protocol: u16::from_be(half(from, 2)?),
            interface: word(from, 4)? as i32,
            hardware: half(from, 8)?,
            kind: from[10],
            length: from[11],
            address: *from[12..].first_chunk()?,
        };
        let first = at.checked_add(start)?.checked_sub(ROOM)?;
        let frame = Frame {
            // The word has no sign, and lasts until 2106.
            seconds: seconds.into(),
            nanos,
            length,
            bytes: block.get_mut(first..first.checked_add(ROOM + taken)?)?,
            start: ROOM,
            from,
            tag,
        };
        if !each(frame) {
            return Some(false);
        }
        at = at.checked_add(next)?;
    }
    Some(true)
}

impl Capture {
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        const ENOPROTOOPT: i32 = 92;
        match Ring::new(wish) {
            Ok(ring) => Ok(Self::Ring(Box::new(RingCapture(ring)))),
            Err(e) if e.raw_os_error() == Some(ENOPROTOOPT) => {
                plain::Capture::open(wish).map(Self::Plain)
            }
            Err(e) => Err(e),
        }
    }
    pub fn start(&mut self, program: &[Instruction]) -> io::Result<bool> {
        match self {
            Self::Ring(ring) => ring.0.start(program),
            Self::Plain(plain) => plain.start(program),
        }
    }
    pub fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        match self {
            Self::Ring(ring) => ring.0.read(wait, each),
            Self::Plain(plain) => plain.read(wait, each),
        }
    }
    pub fn counts(&mut self) -> io::Result<Counts> {
        match self {
            Self::Ring(ring) => ring.0.counts(),
            Self::Plain(plain) => plain.counts(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two packets of a block, made by the kernel's document, and a block that leads out of
    /// itself.
    #[test]
    fn packets_of_a_block() {
        let mut block = vec![0; 1024];
        let mut put = |at: usize, bytes: &[u8]| {
            block[at - BLOCK_PACKETS..][..bytes.len()].copy_from_slice(bytes)
        };
        put(BLOCK_PACKETS, &2u32.to_ne_bytes());
        put(BLOCK_FIRST, &48u32.to_ne_bytes());
        for (at, next, status) in [(48, 208u32, 1 | 1 << 4 | 1 << 6), (256, 0, 1)] {
            let words = [next, 7, 9, 3, 60, status];
            put(at, words.map(u32::to_ne_bytes).as_flattened());
            put(at + 24, &128u16.to_ne_bytes());
            put(at + 32, &5u32.to_ne_bytes());
            put(at + 36, &0x88a8u16.to_ne_bytes());
            put(at + 50, &0x800u16.to_be_bytes());
            put(at + 128, b"abc");
        }
        let mut found = Vec::new();
        let mut each = |frame: Frame<'_>| {
            found.push((frame.bytes[frame.start..].to_vec(), frame.length, frame.tag));
            assert_eq!(
                (frame.seconds, frame.nanos, frame.from.protocol),
                (7, 9, 0x800)
            );
            true
        };
        assert_eq!(packets(&mut block, &mut each), Some(true));
        let one = |tag| (b"abc".to_vec(), 60, tag);
        assert_eq!(found, [one(Some([0x88a8, 5])), one(None)]);
        block[16 - BLOCK_PACKETS..][..4].copy_from_slice(&5000u32.to_ne_bytes());
        assert_eq!(packets(&mut block, &mut |_| true), None);
    }
}
