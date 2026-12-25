//! Long names (FAT specification, section 7). The parts of one stand in front
//! of its short name, the last part first, each with its number and a sum of
//! the short name.
use super::{
    short::{self, Name, FREE},
    tree::{Slot, LONG},
    Check,
};
use crate::{names::is_hidden, volume::word};
use std::{fmt::Write, io::Result};

/// The number of a part, and the mark of the last one.
const NUMBER: u8 = 0x1f;
const LAST: u8 = 0x40;
/// Where a part keeps the sum, and its 13 characters.
pub const SUM: usize = 13;
const TEXT: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

/// The parts of a long name whose short name has not come yet.
#[derive(Default)]
pub struct Pending {
    slots: Vec<Slot>,
    /// The parts that are still to come.
    left: u8,
}
impl Pending {
    pub fn places(&self) -> impl Iterator<Item = u64> + '_ {
        self.slots.iter().map(|s| s.pos)
    }
    fn text(&self) -> String {
        text(self.slots.iter().rev())
    }
}

/// The characters of the parts, up to the end that a zero marks.
fn text<'a>(slots: impl Iterator<Item = &'a Slot>) -> String {
    let units = slots.flat_map(|s| TEXT.map(|at| word(&s.raw, at)));
    let mut out = String::new();
    for c in char::decode_utf16(units.take_while(|&u| u != 0)) {
        match c.unwrap_or(char::REPLACEMENT_CHARACTER) {
            // One from a slash on would look like a path.
            c if c.is_control() || c == '/' => {
                let _ = write!(out, "\\{:03o}", u32::from(c));
            }
            c if is_hidden(c) => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

const NOT_IN_AUTO: &str = "  Not auto-correcting this.";

impl Check<'_> {
    /// Remove the parts of a long name that names nothing.
    fn delete_long(&mut self, pending: &mut Pending) -> Result<()> {
        for mut slot in std::mem::take(pending).slots {
            let mut raw = [0; 32];
            raw[0] = FREE;
            self.put_slot(&mut slot, raw)?;
        }
        Ok(())
    }

    /// The parts of a long name with no short name behind them.
    pub fn orphan(&mut self, pending: &mut Pending, parts: &mut Vec<u64>) -> Result<()> {
        if pending.slots.is_empty() {
            return Ok(());
        }
        let name = pending.text();
        self.ask
            .say(&format!("Orphaned long file name part \"{name}\""))?;
        let choices = ["Delete", "Leave it"];
        if self.ask.ask(("  Auto-deleting.", 1), &choices)? == 1 {
            self.delete_long(pending)?;
            // Those in front of it would be the next orphans.
            for pos in parts.drain(..) {
                self.volume.write(pos, &[FREE])?;
            }
        }
        *pending = Pending::default();
        Ok(())
    }

    /// Take the next part of a long name.
    pub fn long_part(
        &mut self,
        pending: &mut Pending,
        parts: &mut Vec<u64>,
        slot: &mut Slot,
    ) -> Result<()> {
        self.long_zeros(slot)?;
        let number = slot.raw[0] & NUMBER;
        let is_last = slot.raw[0] & LAST != 0 && number != 0;
        let here = text(std::iter::once(&*slot));
        if !pending.slots.is_empty() && pending.left == 0 {
            // The name before this part was whole.
            self.orphan(pending, parts)?;
        }
        if is_last {
            if !pending.slots.is_empty() {
                self.ask
                    .say("A new long file name starts within an old one.")?;
                let choices = ["Delete previous LFN", "Leave it as it is"];
                if self.ask.ask((NOT_IN_AUTO, 2), &choices)? == 1 {
                    self.delete_long(pending)?;
                }
            }
            *pending = Pending::default();
        } else if pending.slots.is_empty() {
            self.ask.say(&format!(
                "Long filename fragment \"{here}\" found outside a LFN sequence.\n  \
                 (Maybe the start bit is missing on the last fragment)"
            ))?;
            let choices = ["Delete fragment", "Leave it as it is", "Set start bit"];
            let mut raw = slot.raw;
            match self.ask.ask((NOT_IN_AUTO, 2), &choices)? {
                1 => {
                    raw = [0; 32];
                    raw[0] = FREE;
                    return self.put_slot(slot, raw);
                }
                2 => return Ok(()),
                _ => {
                    raw[0] = LAST | number.max(1);
                    self.put_slot(slot, raw)?;
                }
            }
        } else if number != pending.left {
            self.ask.say(&format!(
                "Unexpected long filename sequence number ({number} vs. expected {}).",
                pending.left,
            ))?;
            if slot.raw[SUM] == pending.slots[0].raw[SUM] {
                self.ask.say(&format!(
                    "  It could be that just the number is wrong\n  \
                     if \"{here}\" seems to match \"{}\".",
                    pending.text()
                ))?;
            }
            let choices = [
                "Delete LFN",
                "Leave it as it is (and ignore LFN so far)",
                "Correct sequence number",
            ];
            let mut raw = slot.raw;
            match self.ask.ask((NOT_IN_AUTO, 2), &choices)? {
                1 => {
                    pending.slots.push(*slot);
                    return self.delete_long(pending);
                }
                2 => {
                    *pending = Pending::default();
                    return Ok(());
                }
                _ => {
                    raw[0] = pending.left;
                    self.put_slot(slot, raw)?;
                }
            }
        }
        if let Some(first) = pending.slots.first() {
            let (sum, expected) = (slot.raw[SUM], first.raw[SUM]);
            if sum != expected {
                self.ask.say(&format!(
                    "Checksum in long filename part wrong ({sum:02x} vs. expected {expected:02x})."
                ))?;
                let choices = ["Delete LFN", "Leave it as it is", "Correct checksum"];
                match self.ask.ask((NOT_IN_AUTO, 2), &choices)? {
                    1 => {
                        pending.slots.push(*slot);
                        return self.delete_long(pending);
                    }
                    2 => {}
                    _ => {
                        let mut raw = slot.raw;
                        raw[SUM] = expected;
                        self.put_slot(slot, raw)?;
                    }
                }
            }
        }
        pending.left = (slot.raw[0] & NUMBER) - 1;
        pending.slots.push(*slot);
        Ok(())
    }

    /// Fields of a part that must be zero.
    fn long_zeros(&mut self, slot: &mut Slot) -> Result<()> {
        let reserved = u16::from(slot.raw[12]);
        let start = word(&slot.raw, 26);
        let fields = [
            (reserved, 12..13, "Reserved", format!("0x{reserved:02x}")),
            (start, 26..28, "Start cluster", format!("0x{start:04x}")),
        ];
        for (value, place, name, shown) in fields {
            if value == 0 {
                continue;
            }
            self.ask.say(&format!(
                "{name} field in VFAT long filename slot is not 0 (but {shown})."
            ))?;
            let choices = ["Fix", "Leave it"];
            if self.ask.ask(("Auto-setting to 0.", 1), &choices)? == 1 {
                let mut raw = slot.raw;
                raw[place].fill(0);
                self.put_slot(slot, raw)?;
            }
        }
        Ok(())
    }

    /// The long name that belongs to a short one.
    pub fn long_end(
        &mut self,
        pending: &mut Pending,
        name: &Name,
        shown: &str,
    ) -> Result<Option<Box<str>>> {
        if pending.slots.is_empty() {
            return Ok(None);
        }
        if pending.left != 0 {
            self.ask.say(&format!(
                "Unfinished long file name \"{}\".\n  \
                 (Start may have been overwritten by {shown})",
                pending.text()
            ))?;
            let fix = format!(
                "Fix numbering (truncates long name and attaches it to short name {shown})"
            );
            let choices = ["Delete LFN", "Leave it as it is", &fix];
            match self.ask.ask((NOT_IN_AUTO, 2), &choices)? {
                1 => {
                    self.delete_long(pending)?;
                    return Ok(None);
                }
                2 => {
                    *pending = Pending::default();
                    return Ok(None);
                }
                _ => self.fix_long(pending, name)?,
            }
        }
        let sum = short::sum(name);
        if pending.slots[0].raw[SUM] != sum {
            self.ask.say(&format!(
                "Wrong checksum for long file name \"{}\".\n  \
                 (Short name {shown} may have changed without updating the long name)",
                pending.text()
            ))?;
            let fix = format!("Fix checksum (attaches to short name {shown})");
            let choices = ["Delete LFN", "Leave it as it is", &fix];
            match self.ask.ask((NOT_IN_AUTO, 2), &choices)? {
                1 => {
                    self.delete_long(pending)?;
                    return Ok(None);
                }
                2 => {}
                _ => self.fix_long(pending, name)?,
            }
        }
        let long = std::mem::take(pending).text().into_boxed_str();
        Ok(Some(long))
    }
    /// Number the parts, and give them the sum of the short name.
    fn fix_long(&mut self, pending: &mut Pending, name: &Name) -> Result<()> {
        let count = pending.slots.len();
        for (i, slot) in pending.slots.iter_mut().enumerate() {
            let mut raw = slot.raw;
            raw[0] = (count - i) as u8 | if i == 0 { LAST } else { 0 };
            raw[SUM] = short::sum(name);
            self.put_slot(slot, raw)?;
        }
        pending.left = 0;
        Ok(())
    }

    /// Bring back the deleted parts in front of an undeleted entry whose sum fits.
    pub fn revive_long(
        &mut self,
        pending: &mut Pending,
        slots: &mut [Slot],
        at: usize,
    ) -> Result<()> {
        let sum = short::sum(&slots[at].name());
        let is_part = |s: &&Slot| s.raw[0] == FREE && s.raw[11] == LONG && s.raw[SUM] == sum;
        let count = slots[..at].iter().rev().take_while(is_part).count();
        if !pending.slots.is_empty() || count == 0 || count > 20 {
            return Ok(());
        }
        pending.slots = slots[at - count..at].to_vec();
        let name = slots[at].name();
        self.fix_long(pending, &name)?;
        slots[at - count..at].copy_from_slice(&pending.slots);
        Ok(())
    }
}
