//! The label, which the boot sector and an entry of the root directory both have.
use super::{short::END, tree::LABEL_BIT, Check};
use crate::{
    names::{self, CodePage, LABEL, NO_NAME},
    stamp::Stamp,
};
use std::{collections::HashSet, ffi::OsStr, io::Result, os::unix::ffi::OsStrExt};

fn show(label: &[u8; LABEL], page: &CodePage) -> String {
    let end = label.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
    page.decode(&label[..end])
}
fn is_valid(label: &[u8; LABEL], page: &CodePage) -> bool {
    *label != [b' '; LABEL] && names::validate(&page.singles(*label)).is_ok()
}

impl Check<'_> {
    pub fn labels(&mut self) -> Result<()> {
        self.within(0, Self::check_labels)?;
        Ok(())
    }
    fn check_labels(&mut self) -> Result<()> {
        // Older systems have no label in the boot sector.
        let has_boot = self.volume.has_label();
        let at = self.volume.extension() + 7;
        let page = self.set.page;
        let mut boot: [u8; LABEL] = std::array::from_fn(|i| self.volume.boot[at + i]);
        let (mut node, mut root) = (None, None);
        let place = "stored in root directory";
        for id in self.root_labels()? {
            let label = names::from_entry(self.nodes[id as usize].name);
            let shown = show(&label, &page);
            (node, root) = (Some(id), Some(label));
            if !is_valid(&label, &page) {
                self.ask
                    .say(&format!("Volume label '{shown}' {place} is not valid."))?;
                let choices = ["Remove invalid label", "Set new label"];
                if self.ask.ask(("  Auto-removing label.", 1), &choices)? == 1 {
                    self.delete(id)?;
                    boot = self.set_boot_label(NO_NAME, has_boot)?;
                    // The next one may be the label then.
                    (node, root) = (None, None);
                    continue;
                }
                let new = self.new_label()?;
                self.rename_label(id, new)?;
                root = Some(new);
                boot = self.set_boot_label(new, has_boot)?;
            } else if self.is_low(&label) {
                self.ask.say(&format!(
                    "Volume label '{shown}' {place} contains lowercase characters."
                ))?;
                let Some(new) = self.raise(&label)? else {
                    self.delete(id)?;
                    boot = self.set_boot_label(NO_NAME, has_boot)?;
                    (node, root) = (None, None);
                    continue;
                };
                self.rename_label(id, new)?;
                root = Some(new);
                boot = self.set_boot_label(new, has_boot)?;
            }
            break;
        }
        if !has_boot {
            return Ok(());
        }
        // One that is not valid still says that the two differ.
        if root.is_none() {
            boot = self.check_boot_label(boot)?;
        }
        self.join_labels(node, root, boot)
    }
    /// The labels in front of the end of the root directory, even where files are not.
    fn root_labels(&self) -> Result<Vec<u32>> {
        let slots = self.slots(0)?;
        let front = slots.iter().take_while(|s| s.raw[0] != END);
        let front = front.filter(|s| s.raw[11] & LABEL_BIT != 0);
        let places: HashSet<u64> = front.map(|s| s.pos).collect();
        let is_one = |&id: &u32| {
            let n = &self.nodes[id as usize];
            n.parent == 0 && n.is_label() && !n.is_dir() && !n.is_gone && places.contains(&n.pos)
        };
        Ok((1..self.nodes.len() as u32).filter(is_one).collect())
    }
    /// Ask what a label of the boot sector becomes that no volume may have.
    fn check_boot_label(&mut self, boot: [u8; LABEL]) -> Result<[u8; LABEL]> {
        let place = "stored in boot sector";
        let shown = show(&boot, &self.set.page);
        if boot != NO_NAME && !is_valid(&boot, &self.set.page) {
            self.ask
                .say(&format!("Label '{shown}' {place} is not valid."))?;
            let choices = ["Remove invalid label from boot sector", "Enter new label"];
            let answer = self
                .ask
                .ask(("  Auto-removing label from boot sector.", 1), &choices)?;
            let new = if answer == 1 {
                NO_NAME
            } else {
                self.new_label()?
            };
            return self.set_boot_label(new, true);
        }
        if boot != NO_NAME && self.is_low(&boot) {
            self.ask.say(&format!(
                "Label '{shown}' {place} contains lowercase characters."
            ))?;
            let new = self.raise(&boot)?;
            return self.set_boot_label(new.unwrap_or(NO_NAME), true);
        }
        Ok(boot)
    }

    /// Make the two labels one.
    fn join_labels(
        &mut self,
        node: Option<u32>,
        root: Option<[u8; LABEL]>,
        boot: [u8; LABEL],
    ) -> Result<()> {
        let page = self.set.page;
        let b = show(&boot, &page);
        let copy_down = "Copy volume label from root directory to boot sector";
        let copy_up = "Copy label from boot sector to root directory";
        let auto = "  Auto-copying volume label from root directory to boot sector.";
        match (node, root) {
            (Some(id), Some(label)) if boot == NO_NAME && label != NO_NAME => {
                self.ask.say(&format!(
                    "There is no label in boot sector, but there is volume label '{}' stored in \
                     root directory",
                    show(&label, &page)
                ))?;
                let choices = [copy_down, "Remove volume label from root directory"];
                if self.ask.ask((auto, 1), &choices)? == 1 {
                    self.set_boot_label(label, true)?;
                } else {
                    self.delete(id)?;
                }
            }
            (Some(id), Some(label)) if label != boot => {
                self.ask.say(&format!(
                    "Volume label '{}' stored in root directory and label '{b}' stored in boot \
                     sector and different.",
                    show(&label, &page)
                ))?;
                if self.ask.ask((auto, 1), &[copy_down, copy_up])? == 1 {
                    self.set_boot_label(label, true)?;
                } else if is_valid(&boot, &page) && !self.is_low(&boot) {
                    self.rename_label(id, boot)?;
                } else {
                    let boot = self.check_boot_label(boot)?;
                    return self.join_labels(node, root, boot);
                }
            }
            (_, None) if boot != NO_NAME => {
                self.ask.say(&format!(
                    "Label in boot sector is '{b}', but there is no volume label in root \
                     directory."
                ))?;
                let choices = ["Remove label from boot sector", copy_up];
                let auto = "  Auto-removing label from boot sector.";
                if self.ask.ask((auto, 1), &choices)? == 1 {
                    self.set_boot_label(NO_NAME, true)?;
                } else {
                    self.add_label(boot)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn set_boot_label(&mut self, label: [u8; LABEL], has_boot: bool) -> Result<[u8; LABEL]> {
        let at = self.volume.extension() + 7;
        if has_boot && self.volume.boot[at..at + LABEL] != label {
            self.set_boot(at, &label)?;
        }
        Ok(label)
    }
    /// Whether a label has lowercase letters that an option forbids.
    fn is_low(&self, label: &[u8; LABEL]) -> bool {
        self.set.uppercase && self.set.page.raise(*label) != *label
    }
    /// What becomes of a label with lowercase letters, or `None` to remove it.
    fn raise(&mut self, label: &[u8; LABEL]) -> Result<Option<[u8; LABEL]>> {
        let auto = "  Auto-changing lowercase characters to uppercase";
        let choices = [
            "Change lowercase characters to uppercase",
            "Remove invalid label",
            "Set new label",
        ];
        Ok(match self.ask.ask((auto, 1), &choices)? {
            1 => Some(self.set.page.raise(*label)),
            2 => None,
            _ => Some(self.new_label()?),
        })
    }
    fn new_label(&mut self) -> Result<[u8; LABEL]> {
        loop {
            let line = self.ask.line("New label: ")?;
            let label = names::encode(&self.set.page, OsStr::from_bytes(&line));
            match label {
                Ok(label) if is_valid(&label, &self.set.page) && !self.is_low(&label) => {
                    return Ok(label)
                }
                _ => self.ask.say("New label is invalid")?,
            }
        }
    }
    fn rename_label(&mut self, id: u32, label: [u8; LABEL]) -> Result<()> {
        self.nodes[id as usize].name = names::to_entry(label);
        self.save(id)?;
        let new = entry(label).map_err(|line| crate::volume::fail(1, line))?;
        self.write_entry(self.nodes[id as usize].pos + 22, &new[22..26])?;
        Ok(())
    }
    fn add_label(&mut self, label: [u8; LABEL]) -> Result<()> {
        let mut slots = self.slots(0)?;
        let Some(at) = self.free_slots(0, &mut slots, 1, 0)? else {
            self.is_damage_left = true;
            return self.ask.say("Root directory is full.");
        };
        let raw = entry(label).map_err(|line| crate::volume::fail(1, line))?;
        self.put_slot(&mut slots[at], raw)?;
        self.files += 1;
        Ok(())
    }
}

/// A new entry for a label.
pub fn entry(label: [u8; LABEL]) -> std::result::Result<[u8; 32], String> {
    let now = Stamp::now()?;
    let mut raw = [0; 32];
    raw[..LABEL].copy_from_slice(&names::to_entry(label));
    raw[LABEL] = LABEL_BIT;
    for (at, value) in [
        (14, now.time),
        (16, now.date),
        (18, now.date),
        (22, now.time),
        (24, now.date),
    ] {
        crate::put(&mut raw, at, value.into());
    }
    Ok(raw)
}
