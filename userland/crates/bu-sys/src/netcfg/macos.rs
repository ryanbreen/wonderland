//! macOS and other hosts: their interface, neighbour, and route requests
//! have other numbers and records, so every request is refused.
use std::io::{ErrorKind, Result};

pub fn ioctl(_: super::Family, _: u32, _: &mut [u8]) -> Result<()> {
    Err(ErrorKind::Unsupported.into())
}

pub fn port(_: &[u8; 16], _: &mut [u8]) -> Result<()> {
    Err(ErrorKind::Unsupported.into())
}

pub fn answers(_: i32) -> bool {
    false
}

pub fn rtnetlink(_: &[u8]) -> Result<Vec<u8>> {
    Err(ErrorKind::Unsupported.into())
}

/// Hands each datagram of an answer on, and returns whether it was the last.
type Take<'a> = &'a mut dyn FnMut(&[u8]) -> Result<bool>;

pub fn netlink(_: i32, _: &[u8], _: Take) -> Result<()> {
    Err(ErrorKind::Unsupported.into())
}

/// This host has no netlink(7) to listen to.
pub enum Listener {}
impl Listener {
    pub fn join(_: i32, _: &[u32]) -> Result<Self> {
        Err(ErrorKind::Unsupported.into())
    }
    pub fn everywhere(&self) -> Result<()> {
        match *self {}
    }
    pub fn namespace(&self) -> Option<u32> {
        match *self {}
    }
    pub fn next(&mut self) -> Result<Vec<u8>> {
        match *self {}
    }
    pub fn waiting(&mut self) -> Result<Option<Vec<u8>>> {
        match *self {}
    }
    pub fn explain(&self) {
        match *self {}
    }
    pub fn reserve(&self, _: usize) {
        match *self {}
    }
    pub fn send(&self, _: &[u8]) -> Result<()> {
        match *self {}
    }
}
