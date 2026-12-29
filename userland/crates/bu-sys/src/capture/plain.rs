//! A packet socket that gives one packet with each call.
use super::{
    tap::{Tap, SOL_SOCKET},
    Counts, Each, Frame, From, Instruction, Wish, ROOM,
};
use std::{
    io,
    os::fd::AsFd,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SO_RCVBUF: i32 = 8;
const SO_TIMESTAMPNS: i32 = 35;
const ENOPROTOOPT: i32 = 92;
/// The instruction that ends a program and says how many bytes to take.
const RETURN: u16 = 6;

pub struct Capture {
    tap: Tap,
    snap: usize,
    buffer: Vec<u8>,
    received: u64,
}
impl Capture {
    pub fn open(wish: &Wish<'_>) -> io::Result<Self> {
        let tap = Tap::open(wish)?;
        // The kernel may give less.
        let room = i32::try_from(wish.buffer).unwrap_or(i32::MAX);
        let set = |name, value: i32| {
            crate::socket::set_bytes(tap.socket.as_fd(), SOL_SOCKET, name, &value.to_ne_bytes())
        };
        set(SO_RCVBUF, room)?;
        // An older Breenix has neither. The time is then when the packet is read.
        let _ = set(SO_TIMESTAMPNS, 1);
        match tap.widen(wish) {
            Err(e) if e.raw_os_error() != Some(ENOPROTOOPT) => return Err(e),
            _ => {}
        }
        Ok(Self {
            tap,
            snap: wish.snap,
            // A packet may be longer than the wire allows, when an interface cuts it up itself.
            buffer: vec![0; ROOM + 1024 + (1 << 18)],
            received: 0,
        })
    }
    pub fn start(&mut self, program: &[Instruction]) -> io::Result<bool> {
        // A packet that a program cuts has only its new length, so it stays whole here.
        let whole = |&one: &Instruction| match one.code {
            RETURN if one.k != 0 => Instruction { k: u32::MAX, ..one },
            _ => one,
        };
        let program: Vec<_> = program.iter().map(whole).collect();
        let runs = self.tap.attach(&program).is_ok();
        self.tap.bind()?;
        Ok(runs)
    }
    pub fn read(&mut self, wait: Duration, each: &mut Each<'_>) -> io::Result<()> {
        let socket = &self.tap.socket;
        // Enough to keep up, and still to hear a signal.
        for turn in 0..1024 {
            let (length, from, time) = match socket.receive_whole(&mut self.buffer[ROOM..]) {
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
            let time = time
                .or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).ok())
                .unwrap_or_default();
            let mut address = [0; 8];
            let known = from.address.len().min(8);
            address[..known].copy_from_slice(&from.address[..known]);
            let taken = length.min(self.snap).min(self.buffer.len() - ROOM);
            let frame = Frame {
                seconds: time.as_secs() as i64,
                nanos: time.subsec_nanos(),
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
        // An older Breenix does not count.
        Ok(self.tap.counts().unwrap_or(Counts {
            received: self.received,
            dropped: None,
        }))
    }
}
