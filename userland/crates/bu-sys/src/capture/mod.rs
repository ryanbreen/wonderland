//! Copies of the packets that pass an interface, as tcpdump(8) takes them.
//!
//! Linux writes them into a ring of blocks that this process and the kernel have in common, so
//! that a packet costs no call: packet(7), and the kernel's document on packet_mmap. Where a
//! kernel has no ring, and on Breenix, each packet is one call to recvmsg(2). macOS and FreeBSD
//! have the devices of bpf(4), which fill a buffer with many packets for one read(2).
//!
//! A program for classic BPF picks the packets before they are copied, where the kernel runs
//! one. Whoever calls this knows which system does.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod bpf;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod plain;
#[cfg(target_os = "linux")]
mod ring;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod tap;

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
use bpf as backend;
#[cfg(target_os = "breenix")]
use plain as backend;
#[cfg(target_os = "linux")]
use ring as backend;

use std::{io, time::Duration};

/// One instruction of classic BPF: struct bpf_insn of bpf(4), and struct sock_filter of Linux.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// What to take, and how.
pub struct Wish<'a> {
    /// The interface: its name for bpf(4), and its number for a packet socket, where 0 is all.
    pub name: &'a [u8],
    pub index: i32,
    /// With the header of the link. Without it a packet socket says in [`Frame`] what it had.
    pub whole: bool,
    /// Also packets that are for other hosts.
    pub promiscuous: bool,
    /// Give each packet at once, and not when some time has passed or a block is full.
    pub immediate: bool,
    /// Bytes for the packets that wait.
    pub buffer: usize,
    /// The longest packet to take.
    pub snap: usize,
}

/// What a packet socket says of a packet: struct sockaddr_ll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct From {
    pub interface: i32,
    pub protocol: u16,
    pub hardware: u16,
    /// For this host 0, for all 1, for a group 2, for another host 3, and sent by this one 4.
    pub kind: u8,
    pub length: u8,
    pub address: [u8; 8],
}

/// A packet. It is a loan from the ring, and there are `start` bytes before it that the borrower
/// may use to put a header there.
pub struct Frame<'a> {
    pub seconds: i64,
    pub nanos: u32,
    /// How long it was on the wire.
    pub length: usize,
    pub bytes: &'a mut [u8],
    pub start: usize,
    pub from: From,
    /// A VLAN tag that the interface took out of the frame, behind its Ethernet type.
    pub tag: Option<[u16; 2]>,
}

/// How many packets passed the filter, and how many of them there was no room for, if the kernel
/// counts that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub received: u64,
    pub dropped: Option<u64>,
}

/// The least that is free before a packet of a packet socket.
pub const ROOM: usize = 32;

pub struct Capture(backend::Capture);

impl Capture {
    /// Open the interface. Nothing is taken before [`Capture::start`].
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        backend::Capture::open(wish).map(Capture)
    }
    /// The link types that a device of bpf(4) has for the interface, its own first.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub fn links(&self) -> io::Result<Vec<u32>> {
        self.0.links()
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub fn set_link(&self, link: u32) -> io::Result<()> {
        self.0.set_link(link)
    }
    /// Take only packets that this host sent, or only the others. For a packet socket
    /// [`From`] tells.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub fn only(&self, sent: bool) -> io::Result<()> {
        self.0.only(sent)
    }
    /// Take the packets that the program lets through. `false` means that this kernel does not
    /// run it, and gives all packets.
    pub fn start(&mut self, program: &[Instruction]) -> io::Result<bool> {
        self.0.start(program)
    }
    /// Hand over the packets that are there, or wait for some, until `each` answers `false`. A
    /// signal ends the wait, and so does the time.
    pub fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        self.0.read(wait, each)
    }
    pub fn counts(&mut self) -> io::Result<Counts> {
        self.0.counts()
    }
}
pub type Each<'a> = dyn FnMut(Frame<'_>) -> bool + 'a;
