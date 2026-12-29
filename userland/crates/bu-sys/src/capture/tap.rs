//! A packet socket's options, its filter, and its counts, for the ring and for a call with each
//! packet: packet(7) and socket(7).
use super::{Counts, Instruction, Wish};
use crate::netcfg::packet::{LinkAddress, PacketSocket};
use std::{
    ffi::c_void,
    io,
    os::fd::{AsFd, AsRawFd},
};

pub const SOL_SOCKET: i32 = 1;
const SO_ATTACH_FILTER: i32 = 26;
const SOL_PACKET: i32 = 263;
const PACKET_ADD_MEMBERSHIP: i32 = 1;
const PACKET_STATISTICS: i32 = 6;
const PACKET_MR_PROMISC: u16 = 1;
const ETH_P_ALL: u16 = 3;

// SAFETY: the signatures are those of setsockopt(2) and getsockopt(2).
unsafe extern "C" {
    fn setsockopt(fd: i32, level: i32, name: i32, value: *const c_void, size: u32) -> i32;
    fn getsockopt(fd: i32, level: i32, name: i32, value: *mut c_void, size: *mut u32) -> i32;
}

fn checked(done: i32) -> io::Result<()> {
    match done {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

pub struct Tap {
    pub socket: PacketSocket,
    index: i32,
    counts: [u64; 2],
}
impl Tap {
    /// Opened while the program still has the right to. It takes nothing before `bind`.
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        Ok(Self {
            socket: PacketSocket::capture(wish.whole, 0)?,
            index: wish.index,
            counts: [0; 2],
        })
    }
    /// Set one of the options of packet(7), none of which has an address in it.
    pub fn set(&self, name: i32, value: &[u8]) -> io::Result<()> {
        let fd = self.socket.as_fd().as_raw_fd();
        let size = value.len() as u32;
        // SAFETY: the kernel reads the live value within its length.
        checked(unsafe { setsockopt(fd, SOL_PACKET, name, value.as_ptr().cast(), size) })
    }
    /// Also take what is for other hosts, if that is wished.
    pub fn widen(&self, wish: &Wish<'_>) -> io::Result<()> {
        if !wish.promiscuous || wish.index == 0 {
            return Ok(());
        }
        // struct packet_mreq: the interface, the kind, and an address that is not used.
        let mut member = [0; 16];
        member[..4].copy_from_slice(&wish.index.to_ne_bytes());
        member[4..6].copy_from_slice(&PACKET_MR_PROMISC.to_ne_bytes());
        self.set(PACKET_ADD_MEMBERSHIP, &member)
    }
    /// Have the kernel run the program on each packet.
    pub fn attach(&self, program: &[Instruction]) -> io::Result<()> {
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
        checked(unsafe {
            setsockopt(
                self.socket.as_fd().as_raw_fd(),
                SOL_SOCKET,
                SO_ATTACH_FILTER,
                (&raw const value).cast(),
                size_of::<Program>() as u32,
            )
        })
    }
    /// Take the packets of the interface from now on.
    pub fn bind(&self) -> io::Result<()> {
        self.socket.bind(&LinkAddress {
            ifindex: self.index,
            protocol: ETH_P_ALL,
            ..LinkAddress::default()
        })
    }
    pub fn option<const N: usize>(&self, level: i32, name: i32) -> io::Result<[u8; N]> {
        let mut value = [0; N];
        let mut size = N as u32;
        // SAFETY: the kernel writes at most `size` bytes to the live value, and the size.
        checked(unsafe {
            getsockopt(
                self.socket.as_fd().as_raw_fd(),
                level,
                name,
                value.as_mut_ptr().cast(),
                &mut size,
            )
        })?;
        Ok(value)
    }
    pub fn counts(&mut self) -> io::Result<Counts> {
        // struct tpacket_stats_v3: packets, those that were dropped among them, and how often the
        // ring was full, which is there only with a ring. Asking sets them to zero.
        let words: [u8; 12] = self.option(SOL_PACKET, PACKET_STATISTICS)?;
        for (sum, word) in self.counts.iter_mut().zip(words.as_chunks().0) {
            *sum += u64::from(u32::from_ne_bytes(*word));
        }
        Ok(Counts {
            received: self.counts[0],
            dropped: Some(self.counts[1]),
        })
    }
}
