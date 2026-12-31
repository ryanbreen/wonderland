//! Readers that the system's own service has: pcscd(8) at its socket, and the one of macOS. It has
//! the drivers, and lets several programs take turns with a card.
use super::{
    atr::{Atr, Protocol},
    block,
    command::Link,
    Fault, Result,
};
use bu_secret::Secret;
use std::io::ErrorKind;

#[cfg(all(test, target_os = "macos"))]
#[allow(dead_code, reason = "the test needs no place of the system")]
mod pcscd;
#[cfg(target_os = "macos")]
#[path = "pcsc/framework.rs"]
mod place;
#[cfg(not(target_os = "macos"))]
#[path = "pcsc/pcscd.rs"]
mod place;
pub use place::readers;

/// What the service answers when it did not do its work (the return values for smart cards in
/// Microsoft's documentation of the interface).
fn fault(code: u32) -> Fault {
    match code {
        0x8010_0009 | 0x8010_0017 | 0x8010_001d | 0x8010_001e | 0x8010_002e => Fault::NoReader,
        0x8010_000c => Fault::Empty,
        SHARED => Fault::Busy,
        0x8010_0003 | 0x8010_0068 | 0x8010_0069 => Fault::Gone,
        0x8010_006a => Fault::Io(ErrorKind::PermissionDenied.into()),
        0x8010_0065..=0x8010_0067 => Fault::Broken("the card does not answer"),
        0x8010_0013 | 0x8010_0016 | 0x8010_002f => Fault::Broken("the card's answer got lost"),
        _ => Fault::Broken("the service for smart cards failed"),
    }
}
/// Another program shares the card already.
const SHARED: u32 = 0x8010_000b;

/// A connection with a card, by which way ever.
trait Way: Send {
    /// Connect with the reader's card, so that no other program has it at the same time.
    fn connect(&mut self) -> Result<()>;
    fn reset(&mut self) -> Result<()>;
    /// The card's answer to its reset. This fails when the card is not the same one any more.
    fn answer(&mut self) -> Result<Vec<u8>>;
    fn has_blocks(&self) -> bool;
    fn transmit(&mut self, command: &[u8]) -> Result<Secret>;
    fn leave(&mut self);
}

/// The card in the reader of this name.
pub fn link(name: &str) -> Result<Box<dyn Link>> {
    Ok(Box::new(Service(place::way(name)?)))
}
struct Service(Box<dyn Way>);
impl Link for Service {
    fn start(&mut self) -> Result<Atr> {
        // Another program can have told the card a PIN.
        let ready = |own: &mut dyn Way| {
            own.connect()?;
            own.reset()?;
            own.answer()
        };
        let raw = ready(&mut *self.0).inspect_err(|_| self.0.leave())?;
        let mut atr = Atr::read(&raw)?;
        atr.protocol = match self.0.has_blocks() {
            true => Protocol::Blocks,
            false => Protocol::Characters,
        };
        Ok(atr)
    }
    fn stop(&mut self) {
        self.0.leave();
    }
    fn holds(&mut self) -> Result<bool> {
        Ok(self.0.answer().is_ok())
    }
    fn long(&self) -> bool {
        self.0.has_blocks()
    }
    fn doubts(&self) -> bool {
        true
    }
    fn exchange(&mut self, command: &[u8]) -> Result<Secret> {
        match self.0.has_blocks() {
            true => self.0.transmit(command),
            false => block::characters(command, &mut |raw: &[u8], _: u8| self.0.transmit(raw)),
        }
    }
}
