//! A packet socket that gives one packet with each call.
use super::{Counts, Each, Frame, From, Instruction, Wish, ROOM};
use crate::netcfg::packet::{LinkAddress, PacketSocket};
use std::{
    io,
    os::fd::AsFd,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ETH_P_ALL: u16 = 3;

pub struct Capture {
    socket: PacketSocket,
    index: i32,
    snap: usize,
    buffer: Vec<u8>,
    received: u64,
}
impl Capture {
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        // Opened while the program still has the right to. It takes nothing before `start` names
        // a protocol.
        let socket = PacketSocket::capture(wish.whole, 0)?;
        // SOL_SOCKET and SO_RCVBUF. The kernel may give less.
        let room = i32::try_from(wish.buffer).unwrap_or(i32::MAX);
        crate::socket::set_bytes(socket.as_fd(), 1, 8, &room.to_ne_bytes())?;
        Ok(Self {
            socket,
            index: wish.index,
            snap: wish.snap,
            // A packet may be longer than the wire allows, when an interface cuts it up itself.
            buffer: vec![0; ROOM + 1024 + (1 << 18)],
            received: 0,
        })
    }
    pub fn start(&mut self, _: &[Instruction]) -> io::Result<bool> {
        self.socket.bind(&LinkAddress {
            ifindex: self.index,
            protocol: ETH_P_ALL,
            ..LinkAddress::default()
        })?;
        Ok(false)
    }
    pub fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        let socket = &self.socket;
        // Enough to keep up, and still to hear a signal.
        for turn in 0..1024 {
            let (length, from) = match socket.receive_whole(&mut self.buffer[ROOM..]) {
                Ok(found) => found,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && turn == 0 => {
                    match crate::screen::poll_input(Some(socket.as_fd()), wait) {
                        Ok(true) => continue,
                        Ok(false) => return Ok(()),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                        Err(e) => return Err(e),
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                Err(e) => return Err(e),
            };
            self.received += 1;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let mut address = [0; 8];
            let known = from.address.len().min(8);
            address[..known].copy_from_slice(&from.address[..known]);
            let taken = length.min(self.snap).min(self.buffer.len() - ROOM);
            let frame = Frame {
                seconds: now.as_secs() as i64,
                nanos: now.subsec_nanos(),
                length,
                bytes: &mut self.buffer[..ROOM + taken],
                start: ROOM,
                from: From {
                    interface: from.ifindex,
                    protocol: from.protocol,
                    hardware: from.hatype,
                    kind: from.pkttype,
                    length: known as u8,
                    address,
                },
                tag: None,
            };
            if !each(frame) {
                return Ok(());
            }
        }
        Ok(())
    }
    pub fn counts(&mut self) -> io::Result<Counts> {
        Ok(Counts {
            received: self.received,
            dropped: None,
        })
    }
}
