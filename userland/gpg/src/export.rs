//! --export, --export-secret-keys, and --export-secret-subkeys: keys as packets, in armor, or as
//! records for the domain name system.
use crate::{
    filter::{of_key, of_user, Filter},
    options::Exports,
    people::Fit,
    Gpg,
};
use bu_pgp::{
    algorithm::{self, Hash},
    armor::Writer,
    key::PublicKey,
    keyblock::{Keyblock, State, Verdict, ALL, AUTHENTICATES},
    packet::{tag, written},
    private,
    ring::Who,
    say::{hex, shown, unhex, Console, Failure, Result},
    signature::{mailbox, sub, Signature},
    store::Loose,
};
use bu_secret::Secret;
use bu_ssh::{
    key::Key,
    wire::{Fields, Put},
};
use std::{collections::HashMap, ffi::OsString, ops::Range};

const OWN: u32 = 2 << 24;

fn no_ssh(key: &PublicKey) -> Failure {
    match key.algorithm {
        algorithm::ECDSA | algorithm::EDDSA => Failure::new("Unknown elliptic curve", OWN + 188),
        _ => Failure::new("Unsupported algorithm", OWN + 84),
    }
}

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

/// The bodies of the packets with private keys, by the fingerprints of the keys.
type Privates = HashMap<Vec<u8>, Secret>;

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
        if self.set.command == "export" {
            return self.write_out(blocks);
        }
        let count = blocks.len();
        let mut privates = Privates::new();
        let mut secret = 0;
        let mut whole = Vec::new();
        for block in blocks {
            if !self.has_private(&block) {
                continue;
            }
            self.checker().look(&block, 0);
            secret += 1;
            if let Some(own) = self.packets_of(&block)? {
                privates.extend(own);
                whole.push(block);
            }
        }
        self.written_out(whole, Some(privates), [count, secret])
    }
    /// The public key of somebody as a line for ssh: the newest part that logs in, or the one that
    /// was named.
    pub fn export_for_ssh(&self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage("--export-ssh-key <user-id>"));
        };
        let (block, at) = self.part_for_ssh(name)?;
        let key = block.keys().nth(at).ok_or_else(Failure::no_key)?;
        let raw = key.ssh().ok_or_else(|| no_ssh(key))?;
        let kind = raw.get(4..).and_then(|own| own.split(|b| *b == 0).next());
        let kind = String::from_utf8_lossy(kind.unwrap_or_default());
        let text = bu_dns::text::base64(&raw);
        let id = key.long_id();
        let line = format!("{kind} {text} openpgp:0x{}\n", &id[id.len() - 8..]);
        let mut to = self.output(None)?;
        to.write_all(line.as_bytes())?;
        Ok(to.finish()?)
    }
    /// The private key of the same part, as ssh reads it from a file. It has no passphrase there.
    pub fn export_private_for_ssh(&self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage("--export-secret-ssh-key <user-id>"));
        };
        // A bare keygrip looks like a fingerprint.
        let grip = unhex(name.as_encoded_bytes()).filter(|own| own.len() == 20);
        let is_grip = grip.is_some_and(|own| {
            let mut all = self.rings.keys().flat_map(Keyblock::keys);
            all.any(|one| one.keygrip().is_some_and(|one| one[..] == own[..]))
        });
        let name = match is_grip {
            true => OsString::from(format!("&{}", name.to_string_lossy())),
            false => name.clone(),
        };
        let (block, at) = self.part_for_ssh(&name)?;
        let key = block.keys().nth(at).ok_or_else(Failure::no_key)?;
        if key.ssh().is_none() {
            return Err(no_ssh(key));
        }
        let place = self.place(None)?;
        let text = self.private_for_ssh(block, key).map_err(|e| {
            Failure::new(format!("export as ssh key failed: {}", e.text), e.code)
        })?;
        self.con.log("Note: the key in this file has no passphrase. ssh-keygen -p gives it one.");
        if place == "-" || self.set.dry_run {
            let mut to = self.target(&place)?;
            to.write_all(&text)?;
            return Ok(to.finish()?);
        }
        crate::generate::private_file(place.as_ref(), &text)
    }
    fn private_for_ssh(&self, block: &Keyblock, key: &PublicKey) -> Result<Secret> {
        let guarded = match self.store.read(key) {
            Ok(own) => own.is_none_or(|own| own.form.is_guarded()),
            Err(_) => true,
        };
        let own = match guarded && self.agent_opens(key) {
            true => match self.given_away(block, key, &mut String::new(), true)? {
                Loose::Open(own) => own,
                Loose::Locked(_) => return Err(crate::unlock::no_private()),
            },
            false => self.unlocked(block, key)?.0,
        };
        // The fields of RFC 9987, 3.2, of which some are those of the public key.
        let public = key.ssh().ok_or_else(|| no_ssh(key))?;
        let mut fields = Secret(Vec::with_capacity(8192));
        let to = &mut fields.0;
        let numbers = own.numbers();
        match (key.algorithm, numbers) {
            (algorithm::RSA | algorithm::RSA_SIGNS, [d, p, q, u]) => {
                to.string(b"ssh-rsa");
                to.integer(&key.numbers[0]);
                to.integer(&key.numbers[1]);
                // The inverse is that of p here, so p and q change their places.
                [d, u, q, p].iter().for_each(|own| to.integer(own));
            }
            (algorithm::EDDSA, [seed]) => {
                to.extend(&public);
                let point = public.get(public.len().saturating_sub(32)..);
                let seed = private::filled(seed, 32).ok_or_else(Failure::general)?;
                let both = Secret([&seed[..], point.unwrap_or_default()].concat());
                to.string(&both);
            }
            (_, [own]) => {
                to.extend(&public);
                to.integer(own);
            }
            _ => return Err(no_ssh(key)),
        }
        let made = Key::given(&mut Fields(&fields)).ok().flatten();
        let (made, _) = made.ok_or_else(|| no_ssh(key))?;
        let id = key.long_id();
        let note = format!("openpgp:0x{}", &id[id.len() - 8..]);
        let text = bu_ssh::sealed::write(&made, note.as_bytes(), None)?;
        text.map(|own| Secret(own.into_bytes()))
            .ok_or_else(|| no_ssh(key))
    }
    /// The part of a key that ssh uses.
    fn part_for_ssh(&self, name: &OsString) -> Result<(&Keyblock, usize)> {
        self.need_trust()?;
        let raw = name.as_encoded_bytes();
        let fails = |e: Failure| {
            let name = shown(raw);
            self.con
                .log(format_args!("key \"{name}\" not found: {}", e.text));
            e
        };
        let who = Who::read(raw).map_err(fails)?;
        let fits = self.rings.keys().filter(|own| who.fits(own).is_some());
        let mut all: Vec<&Keyblock> = Vec::new();
        for own in fits {
            if all.iter().all(|one| one.primary != own.primary) {
                all.push(own);
            }
        }
        let is_name = !matches!(who, Who::Id(_) | Who::Exactly(_) | Who::Grip(_));
        for own in &all {
            (0..=usize::from(is_name)).for_each(|_| drop(self.checker().look(own, 0)));
        }
        let block = match all[..] {
            [] => return Err(fails(Failure::no_key())),
            [own] => own,
            _ => return Err(fails(Failure::new("Ambiguous name", OWN + 107))),
        };
        let is_exact = matches!(who, Who::Exactly(_) | Who::Grip(_));
        let exactly = who.fits(block).filter(|_| is_exact);
        let state = self.state(block);
        // Whoever names a part knows what for.
        let usage = if exactly.is_some() {
            ALL
        } else {
            AUTHENTICATES
        };
        let Fit::Good(at) = self.fit(block, &state, usage, exactly) else {
            return Err(fails(Failure::new("Unusable public key", OWN + 53)));
        };
        Ok((block, at))
    }
    /// The packets for the private parts of a key. None if one of them could not be had, which is
    /// told.
    fn packets_of(&self, block: &Keyblock) -> Result<Option<Privates>> {
        let only_subkeys = self.set.command == "export-secret-subkeys";
        let mut all = Privates::new();
        let mut nonce = String::new();
        let mut any_fault = false;
        for key in block.keys() {
            let is_primary = key.fingerprint == block.primary.fingerprint;
            let left_out = is_primary && only_subkeys || !self.has(key);
            let own = match left_out {
                true => Ok(private::empty(key)),
                false => self.packet_of(block, key, &mut nonce),
            };
            match own {
                Ok(own) => {
                    all.insert(key.fingerprint.clone(), Secret(own));
                }
                Err(e) if e.code == crate::STOPPED => return Err(e),
                Err(e) => {
                    let grip = key.keygrip().map(|own| hex(&own)).unwrap_or_default();
                    self.con.error(format_args!(
                        "key {grip}: the private key could not be read: {} - skipped",
                        e.text
                    ));
                    self.con
                        .status(format!("ERROR export_keys.secret {}", e.code));
                    any_fault = true;
                    // Whoever does not want to answer is not asked for the next one.
                    if e.code & 0xffff == 99 {
                        break;
                    }
                }
            }
        }
        Ok((!any_fault).then_some(all))
    }
    /// The packet of one private part, with the passphrase that its file has.
    fn packet_of(&self, block: &Keyblock, key: &PublicKey, nonce: &mut String) -> Result<Vec<u8>> {
        let is_guarded = match self.store.read(key) {
            Ok(own) => own.is_none_or(|own| own.form.is_guarded()),
            Err(_) => true,
        };
        if let Some(own) = self.card_of(key) {
            return Ok(private::in_card(key, &own));
        }
        if is_guarded && self.agent_opens(key) {
            return self.exported(block, key, nonce);
        }
        let (own, word) = self.unlocked(block, key)?;
        own.packet(Some(&word), bu_pgp::store::COUNT)
    }
    /// Give keys away, as the options say.
    pub fn write_out(&self, blocks: Vec<Keyblock>) -> Result<()> {
        let count = blocks.len();
        self.written_out(blocks, None, [count, 0])
    }
    /// The same with the private parts, if there are any. The numbers are those of the keys that
    /// were asked for, and of those with a private part.
    fn written_out(
        &self,
        blocks: Vec<Keyblock>,
        privates: Option<Privates>,
        [count, secret]: [usize; 2],
    ) -> Result<()> {
        // Whoever asks is asked before anything else happens.
        let place = self.place(None)?;
        let done = blocks.len();
        let set = &self.set.exports;
        let (raw, names) = self.gathered(blocks, privates.as_ref(), set)?;
        if raw.is_empty() {
            self.con.log("WARNING: nothing exported");
            self.con.status(format!("EXPORT_RES {count} {secret} 0"));
            return Ok(());
        }
        let told = || {
            if self.con.has_status() {
                for (own, _) in &names {
                    self.con.status(format!("EXPORTED {}", own.primary.hex()));
                }
            }
        };
        let mut out = Secret(Vec::with_capacity(raw.len() * 3 / 2 + 4096));
        if set.dane {
            for (block, at) in &names {
                self.records(block, &raw[at.clone()], &mut out.0);
            }
        } else if self.set.armor == Some(true) {
            let kind = match &privates {
                Some(_) => "PRIVATE KEY BLOCK",
                None => "PUBLIC KEY BLOCK",
            };
            let mut own = Writer::new(kind, &self.headers(), &mut out.0);
            own.add(&raw, &mut out.0);
            own.finish(&mut out.0);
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
        self.con
            .status(format!("EXPORT_RES {count} {secret} {done}"));
        Ok(())
    }
    /// Keys as packets, with the place of each one among them.
    fn gathered(
        &self,
        blocks: Vec<Keyblock>,
        privates: Option<&Privates>,
        set: &Exports,
    ) -> Result<(Secret, Vec<(Keyblock, Range<usize>)>)> {
        let [users, subkeys] = Filter::read(&self.set.export_filters, ["keep-uid", "drop-subkey"])
            .map_err(|e| self.dies(e.text))?;
        let all = privates.into_iter().flat_map(HashMap::values);
        let size: usize = all.map(|own| own.len() + 8).sum();
        // Without a passphrase, the numbers of a private key stand in these bytes, so they are
        // never copied to a larger place.
        let mut raw = Secret(Vec::with_capacity(if size > 0 { size + 65536 } else { 0 }));
        let key = |own: &PublicKey, primary: bool, out: &mut Vec<u8>| {
            let body = privates.and_then(|all| all.get(&own.fingerprint));
            let tag = match primary {
                true => tag::SECRET_KEY,
                false => tag::SECRET_SUBKEY,
            };
            match body {
                Some(own) => written(tag, own, out),
                None => own.write(primary, out),
            }
        };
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
            if privates.is_some() {
                let mut size = Vec::new();
                block.write(&mut size);
                let more = size.len() + 65536;
                if raw.0.capacity() - from < more {
                    let mut larger = Secret(Vec::with_capacity(2 * (from + more)));
                    larger.0.extend(&raw[..]);
                    raw = larger;
                }
            }
            block.write_with(&key, &mut raw.0);
            names.push((block, from..raw.len()));
        }
        Ok((raw, names))
    }
    /// A key in armor, as it is given to a server.
    pub fn for_others(&self, block: Keyblock) -> Result<Vec<u8>> {
        let (raw, _) = self.gathered(vec![block], None, &self.set.net_exports)?;
        let mut out = Vec::new();
        let mut own = Writer::new("PUBLIC KEY BLOCK", &self.headers(), &mut out);
        own.add(&raw, &mut out);
        own.finish(&mut out);
        Ok(out)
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
