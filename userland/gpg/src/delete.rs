//! --delete-keys, one key after the other, each with a question.
use crate::Gpg;
use bu_pgp::{
    ring::{Entry, Who},
    say::{day, shown, Failure, Result},
};
use std::ffi::OsString;

impl Gpg {
    pub fn delete(&mut self, operands: &[OsString]) -> Result<()> {
        let command = self.set.command;
        self.needs(operands, &format!("--{command} [user-ids]"))?;
        for own in operands {
            let done = match command {
                // There are no private keys here. The public one goes in any case, where it may.
                "delete-secret-keys" => {
                    let name = shown(own.as_encoded_bytes());
                    self.con.error(format_args!("key \"{name}\" not found"));
                    Err(Failure::new("Not found", 27))
                }
                _ => self.remove(own),
            };
            if let Err(e) = done {
                if e.code == crate::STOPPED {
                    return Err(e);
                }
                let name = shown(own.as_encoded_bytes());
                self.con
                    .error(format_args!("{name}: delete key failed: {}", e.text));
                break;
            }
        }
        Ok(())
    }
    fn remove(&mut self, name: &OsString) -> Result<()> {
        let who = self.who(name)?;
        let found =
            |own: &(usize, &bu_pgp::ring::Ring)| own.1.keys().any(|own| who.fits(own).is_some());
        let ring = self.rings.0.iter().enumerate().find(found).map(|own| own.0);
        let Some(ring) = ring else {
            let name = shown(name.as_encoded_bytes());
            self.con
                .error(format_args!("key \"{name}\" not found: Not found"));
            self.con.status("DELETE_PROBLEM 1");
            return Err(Failure::new("Not found", 27));
        };
        let own = self.rings.0[ring].entries.iter().find_map(|own| match own {
            Entry::Key(own) if who.fits(&own.block).is_some() => Some(own),
            _ => None,
        });
        let Some((block, has_private)) = own.map(|own| (own.block.clone(), own.has_private()))
        else {
            return Err(Failure::general());
        };
        // Exactly one subkey, or the whole key.
        let subkey = match (&who, who.fits(&block)) {
            (Who::Exactly(_), Some(at)) => at.checked_sub(1),
            _ => None,
        };
        if has_private || self.has_private(&block) {
            let name = shown(name.as_encoded_bytes());
            self.con.error(format_args!(
                "there is a secret key for public key \"{name}\"!"
            ));
            self.con
                .log("this gpg cannot delete it, so the public one stays with it");
            self.con.status("DELETE_PROBLEM 2");
            return Err(Failure::new("", crate::STOPPED));
        }
        let by_print = matches!(&who, Who::Id(own) | Who::Exactly(own) if own.len() >= 20);
        if self.con.batch.get() && !self.set.yes && !by_print {
            self.con
                .error("can't do this in batch mode without \"--yes\"");
            self.con.log("(unless you specify the key by fingerprint)");
            return Err(Failure::new("", crate::STOPPED));
        }
        if !(self.set.yes || self.con.batch.get()) {
            let state = self.checker().look(&block, 0);
            let made = day(block.primary.created.into());
            let (kind, id) = (block.primary.kind(), block.primary.long_id());
            let name = shown(&block.name(&state));
            if !(self.set.no_tty && self.set.commands.is_some()) {
                self.con
                    .plain(format_args!("\npub  {kind}/{id} {made} {name}\n"));
            }
            if !self.agrees("delete_key.okay", "Delete this key from the keyring?")? {
                return Ok(());
            }
        }
        if self.set.dry_run {
            return Ok(());
        }
        let print = &block.primary.fingerprint;
        let gone = subkey.map(|at| &block.subkeys[at].key.fingerprint);
        let own = &mut self.rings.0[ring];
        own.lock()?;
        let mut done = Ok(false);
        own.entries.retain_mut(|own| {
            let Entry::Key(own) = own else { return true };
            if own.block.primary.fingerprint != *print {
                return true;
            }
            let Some(gone) = gone else {
                done = Ok(true);
                return false;
            };
            let mut block = own.block.clone();
            block.subkeys.retain(|own| own.key.fingerprint != *gone);
            if block.subkeys.len() < own.block.subkeys.len() && done.is_ok() {
                done = own.change(block).map(|()| true);
            }
            true
        });
        // Somebody else may have been faster.
        if !done.inspect_err(|_| own.unlock())? {
            own.unlock();
            return Err(Failure::new("Not found", 27));
        }
        own.save()?;
        // Others may have been trusted because of this key.
        let old = self.trust.borrow().given(print).unwrap_or(0);
        if subkey.is_none() && old != 0 {
            self.trust_owner(print, 0)?;
        }
        Ok(())
    }
}
