//! --export: keys as packets, in armor, or as records for the domain name system.
use crate::{
    filter::{of_key, of_user, Filter},
    Gpg,
};
use bu_pgp::{
    algorithm::Hash,
    armor::Writer,
    keyblock::{Keyblock, State, Verdict},
    say::{shown, Console, Result},
    signature::{mailbox, sub, Signature},
};
use std::ffi::OsString;

/// Whether a signature is for one place only.
pub fn is_local(sig: &Signature) -> bool {
    matches!(sig.sub(sub::EXPORTABLE), Some([0, ..]))
}
/// Leave out what is of no use to others: names that do not count, and signatures that are not
/// the last word of whoever made them. With `minimal`, all signatures of others go too.
pub fn clean(gpg: &Gpg, block: &mut Keyblock, state: &State, minimal: bool) {
    let mut at = 0;
    let whole = block.clone();
    let quiet = Console::silent();
    block.users.retain_mut(|user| {
        let own = &state.users[at];
        let part = bu_pgp::keyblock::Part::User(at);
        at += 1;
        // Of a name that was taken back, this has to stay known.
        let last = match &own.revoked {
            Some(back) => {
                let fits = |sig: &&Signature| {
                    sig.class == 0x30
                        && sig.created == back.created
                        && gpg.check_sig_to(&whole, part, sig, &quiet) == Some(Verdict::Good)
                };
                user.sigs.iter().find(fits)
            }
            None => own.own.map(|own| &user.sigs[own]),
        };
        let last = last.map(|own| own.body.clone());
        if last.is_none() {
            return false;
        }
        let mut kept: Vec<Signature> = Vec::new();
        for sig in &user.sigs {
            if whole.is_own(sig) {
                if Some(&sig.body) == last.as_ref() {
                    kept.push(sig.clone());
                }
                continue;
            }
            let good = !minimal
                && own.is_valid()
                && gpg.check_sig_to(&whole, part, sig, &quiet) == Some(Verdict::Good);
            if !good {
                continue;
            }
            let same = kept
                .iter()
                .position(|own| !whole.is_own(own) && own.issuer_id() == sig.issuer_id());
            match same {
                Some(at) if kept[at].created <= sig.created => kept[at] = sig.clone(),
                Some(_) => {}
                None => kept.push(sig.clone()),
            }
        }
        user.sigs = kept;
        true
    });
}

impl Gpg {
    pub fn export(&mut self, operands: &[OsString]) -> Result<()> {
        let mut whos = Vec::new();
        for own in operands {
            whos.push(self.who(own)?);
        }
        let mut done: Vec<Vec<u8>> = Vec::new();
        let mut blocks = Vec::new();
        for block in self.rings.keys() {
            let wanted = whos.is_empty() || whos.iter().any(|own| own.fits(block).is_some());
            if wanted && !done.contains(&block.primary.fingerprint) {
                done.push(block.primary.fingerprint.clone());
                blocks.push(block.clone());
            }
        }
        self.write_out(blocks)
    }
    /// Give keys away, as the options say.
    pub fn write_out(&self, blocks: Vec<Keyblock>) -> Result<()> {
        let set = &self.set.exports;
        let [users, subkeys] = Filter::read(&self.set.export_filters, ["keep-uid", "drop-subkey"])
            .map_err(|e| self.dies(e.text))?;
        // Whoever asks is asked before anything else happens.
        let place = self.place(None)?;
        let count = blocks.len();
        let mut raw = Vec::new();
        let mut names = Vec::new();
        for mut block in blocks {
            let state = self.state(&block);
            if set.clean || set.minimal {
                clean(self, &mut block, &state, set.minimal);
            }
            let state = self.state(&block);
            if let Some(own) = &users {
                let whole = block.clone();
                let mut at = 0;
                block.users.retain(|_| {
                    at += 1;
                    own.holds(&|name| of_user(&whole, &state, at - 1, name))
                });
            }
            if let Some(own) = &subkeys {
                let mut at = 0;
                block.subkeys.retain(|subkey| {
                    at += 1;
                    !own.holds(&|name| {
                        of_key(
                            &subkey.key,
                            &state.subkeys[at - 1],
                            false,
                            self.rules.now,
                            name,
                        )
                    })
                });
            }
            if !set.pictures {
                block.users.retain(|own| own.is_name);
            }
            let secret = |sig: &Signature| {
                let mut own = sig.subs().filter(|own| own.kind == sub::REVOKER);
                own.any(|own| own.body.first().is_some_and(|own| own & 0x40 != 0))
            };
            if !set.sensitive {
                block.direct.retain(|own| !secret(own));
            }
            if !set.local {
                let keep = |sigs: &mut Vec<Signature>| sigs.retain(|own| !is_local(own));
                keep(&mut block.direct);
                block.users.iter_mut().for_each(|own| keep(&mut own.sigs));
                block.subkeys.iter_mut().for_each(|own| keep(&mut own.sigs));
            }
            let from = raw.len();
            block.write(&mut raw);
            names.push((block, from..raw.len()));
        }
        if raw.is_empty() {
            self.con.log("WARNING: nothing exported");
            self.con.status("EXPORT_RES 0 0 0");
            return Ok(());
        }
        let told = || {
            if self.con.has_status() {
                for (own, _) in &names {
                    self.con.status(format!("EXPORTED {}", own.primary.hex()));
                }
            }
        };
        let mut out = Vec::new();
        if set.dane {
            for (block, at) in &names {
                self.records(block, &raw[at.clone()], &mut out);
            }
        } else if self.set.armor == Some(true) {
            let mut own = Writer::new("PUBLIC KEY BLOCK", &self.headers(), &mut out);
            own.add(&raw, &mut out);
            own.finish(&mut out);
        } else {
            out = raw;
        }
        // Whoever reads both hears of the keys before they come, but of a file when it is there.
        let is_file = place != "-";
        if !is_file {
            told();
        }
        let mut to = self.target(&place)?;
        to.write_all(&out).and_then(|()| to.finish())?;
        if is_file {
            told();
        }
        self.con.status(format!("EXPORT_RES {count} 0 {count}"));
        Ok(())
    }
    /// A key as the records of RFC 7929, one for each address.
    fn records(&self, block: &Keyblock, raw: &[u8], out: &mut Vec<u8>) {
        let state = self.state(block);
        for (user, own) in block.users.iter().zip(&state.users) {
            let Some(mail) = mailbox(&user.name).filter(|_| user.is_name && own.is_valid()) else {
                continue;
            };
            let at = mail.iter().position(|b| *b == b'@').unwrap_or(0);
            let digest = Hash::SHA256.of(&[&mail[..at]]);
            let hex = |own: &[u8]| own.iter().map(|b| format!("{b:02x}")).collect::<String>();
            let mut text = format!(
                "$ORIGIN _openpgpkey.{}.\n; {}\n; {}\n{} TYPE61 \\# {} (\n",
                shown(&mail[at + 1..]),
                block.primary.hex(),
                shown(&user.name),
                hex(&digest[..28]),
                raw.len()
            );
            for line in raw.chunks(32) {
                text.push_str(&format!("\t{}\n", hex(line)));
            }
            text.push_str("\t)\n\n");
            out.extend(text.bytes());
        }
    }
}
