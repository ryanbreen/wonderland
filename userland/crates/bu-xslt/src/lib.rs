//! XSLT 1.0 with XPath 1.0, by the W3C's recommendations of 16 November 1999, on documents of
//! XML 1.0 (fifth edition) with Namespaces in XML 1.0.
//!
//! Documents come from strangers. Nothing here opens a file or an address: who calls it hands
//! over what a style sheet includes, and what document() may read. The memory, the depth, and the
//! time have limits, and nothing calls itself once for each element of a document.
#![forbid(unsafe_code)]
mod compile;
mod names;
mod number;
mod order;
mod run;
mod sheet;
#[cfg(test)]
mod tests;
mod tree;
mod write;
mod xml;
mod xpath;
pub use sheet::{Document, Given, Made, Sheet, Way};
pub use xml::Entities;

use std::{
    cell::Cell,
    fmt,
    time::{Duration, Instant},
};

/// Why there is no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault(pub String);
impl Fault {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How much one transformation may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes for trees and values.
    pub memory: usize,
    /// Elements in each other, and templates that call each other.
    pub depth: usize,
    pub time: Duration,
}
/// What is left of the limits.
#[derive(Debug)]
pub struct Meter {
    left: Cell<usize>,
    pub depth: usize,
    /// How much work is left before the next look at the clock.
    steps: Cell<usize>,
    until: Instant,
}
impl Meter {
    pub fn new(limits: &Limits) -> Self {
        Self {
            left: Cell::new(limits.memory),
            depth: limits.depth,
            steps: Cell::new(PIECE),
            until: Instant::now() + limits.time,
        }
    }
    /// Count bytes, and the work to fill them.
    pub(crate) fn take(&self, bytes: usize) -> Result<(), Fault> {
        self.work(bytes / 64)?;
        match self.left.get().checked_sub(bytes) {
            Some(left) => self.left.set(left),
            None => return Err(Fault::new("it takes more memory than is allowed")),
        }
        Ok(())
    }
    pub(crate) fn give(&self, bytes: usize) {
        self.left.set(self.left.get() + bytes);
    }
    /// Count a small piece of work, and look at the clock now and then.
    #[inline]
    pub(crate) fn step(&self) -> Result<(), Fault> {
        self.work(1)
    }
    /// Count as many small pieces of work.
    #[inline]
    pub(crate) fn work(&self, count: usize) -> Result<(), Fault> {
        match self.steps.get().checked_sub(count) {
            Some(left) => {
                self.steps.set(left);
                Ok(())
            }
            None => self.look(),
        }
    }
    #[cold]
    fn look(&self) -> Result<(), Fault> {
        self.steps.set(PIECE);
        match Instant::now() > self.until {
            true => Err(Fault::new("it takes more time than is allowed")),
            false => Ok(()),
        }
    }
}
/// How much work there is between two looks at the clock.
const PIECE: usize = 20_000;

/// Where documents come from that a style sheet names.
pub trait Library {
    /// The bytes behind an address, which is beside or below the one of BASE, and the name that
    /// addresses in it are beside. Nothing means that there is none, or that it is not allowed.
    fn read(&self, address: &str, base: &str) -> Option<(Vec<u8>, String)>;
    /// Something to say to whoever runs the server: what xsl:message says, and what is wrong in
    /// a style sheet once somebody uses it.
    fn say(&self, text: &str);
}
