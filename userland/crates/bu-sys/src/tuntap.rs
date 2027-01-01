//! TUN and TAP devices, whose packets a program reads and writes in place of
//! a wire. The requests are those of the kernel's networking/tuntap document
//! and its uapi header linux/if_tun.h, for a descriptor of /dev/net/tun.
//! Breenix has the file too. macOS and FreeBSD have not, so opening it fails there. Theirs
//! are in `packets`.
use crate::calls::ioctl;
use std::{
    fs::{File, OpenOptions},
    io,
    os::fd::AsFd,
    path::Path,
};

pub const DEVICE: &str = "/dev/net/tun";
pub const TUN: u16 = 1;
pub const TAP: u16 = 2;
pub const MULTI_QUEUE: u16 = 0x100;
pub const PERSIST: u16 = 0x800;
/// No packet information before each packet.
pub const NO_INFORMATION: u16 = 0x1000;
pub const ONE_QUEUE: u16 = 0x2000;
pub const VIRTUAL_HEADER: u16 = 0x4000;
/// Refuse a name that is taken.
pub const EXCLUSIVE: u16 = 0x8000;

const SET_INTERFACE: usize = 0x4004_54ca;
const SET_PERSIST: usize = 0x4004_54cb;
const SET_OWNER: usize = 0x4004_54cc;
const SET_GROUP: usize = 0x4004_54ce;

/// A device that lasts as long as this descriptor, unless it persists.
pub struct Device(File);
impl Device {
    /// /dev/net/tun, not yet a device.
    pub fn open() -> io::Result<Self> {
        Self::open_at(DEVICE.as_ref())
    }
    /// The same file by another path.
    pub fn open_at(path: &Path) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map(Self)
    }
    /// The descriptor for its packets.
    pub fn into_file(self) -> File {
        self.0
    }
    /// Become the device of this name, made when there is none. An empty name
    /// lets the kernel choose. Returns the name that the device has.
    pub fn attach(&self, name: &[u8], flags: u16) -> io::Result<Vec<u8>> {
        if name.len() > 15 || name.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut request = [0u8; crate::netcfg::IFREQ];
        request[..name.len()].copy_from_slice(name);
        request[16..18].copy_from_slice(&flags.to_ne_bytes());
        // SAFETY: TUNSETIFF reads and writes one struct ifreq, which is the
        // 40 bytes of this live array.
        unsafe { ioctl(self.0.as_fd(), SET_INTERFACE, request.as_mut_ptr() as usize) }?;
        let name = request[..16].split(|&b| b == 0).next();
        Ok(name.unwrap_or_default().to_vec())
    }
    fn number(&self, request: usize, value: u32) -> io::Result<()> {
        // SAFETY: these requests take a number and no pointer.
        unsafe { ioctl(self.0.as_fd(), request, value as usize) }?;
        Ok(())
    }
    /// Keep the device after the descriptor closes, or let it go.
    pub fn persist(&self, on: bool) -> io::Result<()> {
        self.number(SET_PERSIST, on.into())
    }
    /// The user and the group that may attach to it.
    pub fn owner(&self, user: u32) -> io::Result<()> {
        self.number(SET_OWNER, user)
    }
    pub fn group(&self, group: u32) -> io::Result<()> {
        self.number(SET_GROUP, group)
    }
}
