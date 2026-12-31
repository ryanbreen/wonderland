//! Signatures over data: --sign, --detach-sign, and --clear-sign, and those within a message that
//! is encrypted as well.
use crate::{
    encrypt::Source,
    generate,
    people::{first_of_all, Fit, Person},
    unlock::no_private,
    Gpg,
};
use bu_pgp::{
    algorithm::{self, Hash},
    beside::{Beside, Digest},
    encrypt::{Armored, Data, Packed},
    files::Target,
    key::PublicKey,
    keyblock::{Keyblock, Subkey, User, ENCRYPTS, SIGNS},
    packet::{tag, written},
    ring::Who,
    say::{hex, shown, Failure, Result},
    sign::{self, Draft, Subs},
    signature::{mailbox, sub},
};
use std::{
    ffi::{OsStr, OsString},
    io::{BufRead, BufReader, Write},
};

/// The longest line of a clear text that a program can check.
const LINE: usize = 19_993;

/// A key that signs, and with what.
pub struct Signer {
    pub block: Keyblock,
    /// Which part of the key it is.
    pub at: usize,
    /// The address that somebody called it by.
    pub address: Option<Vec<u8>>,
    pub hash: Hash,
}
impl Signer {
    pub fn key(&self) -> &PublicKey {
        self.block
            .keys()
            .nth(self.at)
            .unwrap_or(&self.block.primary)
    }
}
/// What somebody wants to be said in a signature: a name with a value, or an address of a page.
#[derive(Clone, Debug)]
pub struct Note {
    pub critical: bool,
    pub name: Vec<u8>,
    pub text: Vec<u8>,
}
impl Note {
    /// Into a signature, with the text as it is there.
    pub fn write(&self, text: &[u8], to: &mut Subs) {
        let sizes = [self.name.len() as u16, text.len() as u16].map(u16::to_be_bytes);
        let body = [&[0x80, 0, 0, 0][..], &sizes.concat(), &self.name, text].concat();
        to.any(sub::NOTATION, self.critical, &body);
    }
}
/// The digests that the signatures over some data need.
struct Tally(Vec<(Hash, Beside)>);
impl Tally {
    fn new(signers: &[Signer]) -> Result<Self> {
        let mut own: Vec<(Hash, Beside)> = Vec::new();
        for hash in signers.iter().map(|own| own.hash) {
            if own.iter().all(|one| one.0 != hash) {
                let start = hash.start();
                let start = start.ok_or_else(|| Failure::new("Invalid digest algorithm", 5))?;
                own.push((hash, Beside::new(start)));
            }
        }
        Ok(Self(own))
    }
    fn update(&mut self, raw: &[u8]) {
        self.0.iter_mut().for_each(|own| own.1.update(raw));
    }
    fn settle(&mut self) {
        self.0.iter_mut().for_each(|own| own.1.settle());
    }
    fn of(&self, hash: Hash) -> Option<Box<dyn Digest>> {
        self.0.iter().find(|own| own.0 == hash)?.1.twin()
    }
}
pub fn unusable_secret() -> Failure {
    Failure::new("Unusable secret key", 54)
}
/// What a text for a signature has at its percent signs: the ID and the fingerprint of the key
/// that is signed, the same for the one that signs, and the fingerprint of its primary key.
pub fn expanded(
    text: &[u8],
    over: Option<&PublicKey>,
    by: &PublicKey,
    main: &PublicKey,
) -> Vec<u8> {
    let mut own = Vec::new();
    let mut rest = text.iter();
    let id = |key: &PublicKey| key.long_id().into_bytes();
    while let Some(b) = rest.next() {
        if *b != b'%' {
            own.push(*b);
            continue;
        }
        let next = rest.as_slice().first();
        let part = match next {
            Some(b'k') => id(over.unwrap_or(by)).split_off(8),
            Some(b'K') => id(over.unwrap_or(by)),
            Some(b'f') => over.map_or_else(|| vec![b'0'; 64], |own| own.hex().into_bytes()),
            Some(b's') => id(by).split_off(8),
            Some(b'S') => id(by),
            Some(b'g') => by.hex().into_bytes(),
            Some(b'p') => main.hex().into_bytes(),
            Some(b'%') => vec![b'%'],
            _ => {
                own.push(b'%');
                continue;
            }
        };
        rest.next();
        own.extend(part);
    }
    own
}

impl Gpg {
    /// The keys that sign, in the order in which their signatures stand.
    pub fn signers(&self, usage: u8) -> Result<Vec<Signer>> {
        let fails = |name: &OsStr, e: Failure| {
            let raw = name.as_encoded_bytes();
            self.con
                .log(format_args!("skipped \"{}\": {}", shown(raw), e.text));
            self.con.status_of("INV_SGNR 9", raw);
            Err(e)
        };
        let mut all: Vec<Signer> = Vec::new();
        if self.set.users.is_empty() {
            let Some((block, name)) = self.own_key() else {
                self.con.log("no default secret key: No secret key");
                self.con.status("NO_SGNR 0");
                return Err(no_private());
            };
            let print = OsString::from(block.primary.hex());
            let own = self.signer(name.unwrap_or(&print), Some(block), usage);
            match own {
                Ok(own) => all.push(own),
                Err(e) => return fails(&print, e),
            }
        }
        for (at, name) in self.set.users.iter().enumerate().rev() {
            if self.set.users[at + 1..].contains(name) {
                let name = shown(name.as_encoded_bytes());
                self.con
                    .info(format_args!("skipped \"{name}\": duplicated"));
                continue;
            }
            let own = match self.signer(name, None, usage) {
                Ok(own) => own,
                Err(e) => return fails(name, e),
            };
            let is_same = |one: &Signer| one.key().fingerprint == own.key().fingerprint;
            if all.iter().any(is_same) {
                let name = shown(name.as_encoded_bytes());
                self.con
                    .info(format_args!("skipped \"{name}\": duplicated"));
                continue;
            }
            all.push(own);
        }
        all.reverse();
        Ok(all)
    }
    /// The key of a name that can sign, with a private part that is here.
    pub fn signer(&self, name: &OsStr, only: Option<&Keyblock>, usage: u8) -> Result<Signer> {
        let who = Who::read(name.as_encoded_bytes()).map_err(|_| no_private())?;
        let has = |key: &PublicKey| self.has(key);
        let checker = self.checker();
        let mut why = no_private();
        let all = only.into_iter().chain(match only {
            Some(_) => None.into_iter().flatten(),
            None => Some(self.rings.keys()).into_iter().flatten(),
        });
        for block in all {
            let Some(at) = who.fits(block).filter(|_| self.has_private(block)) else {
                continue;
            };
            let state = self.state_of(block);
            let exactly = matches!(who, Who::Exactly(_)).then_some(at);
            let fit = self.fit_of(block, &state, usage, exactly, &has);
            let answer = match fit {
                // The primary key by choice, and not for want of a subkey that is not here.
                Fit::Good(0)
                    if exactly.is_none()
                        && usage == SIGNS
                        && self.fit(block, &state, usage, None) == Fit::Good(0) =>
                {
                    2
                }
                Fit::Good(_) => 0,
                _ if usage != SIGNS => 1,
                Fit::Gone if exactly.is_some_and(|at| !block.keys().nth(at).is_some_and(has)) => 1,
                _ => 3,
            };
            checker.look(block, answer);
            let Fit::Good(at) = fit else {
                why = unusable_secret();
                continue;
            };
            let named = !matches!(who, Who::Id(_) | Who::Exactly(_) | Who::Grip(_));
            let address = mailbox(name.as_encoded_bytes()).or_else(|| mailbox(&block.name(&state)));
            return Ok(Signer {
                block: block.clone(),
                at,
                address: address.filter(|_| named),
                hash: Hash::SHA512,
            });
        }
        Err(why)
    }
    /// Choose the hash of each signature: one that is as strong as its key, and that all who get
    /// the message know, as far as there is a choice.
    pub fn choose_hashes(&self, signers: &mut [Signer], people: Option<&[Person]>) {
        let lists = people.map(|all| all.iter().map(|own| &own.hashes[..]));
        let known = [Hash::SHA1.0];
        if let Some(own) = self.set.digest {
            let shared = lists.map(|all| first_of_all(all, &known, |one| one == own.0));
            if shared == Some(None) {
                self.con.log(format_args!(
                    "WARNING: forcing digest algorithm {} ({}) violates recipient preferences",
                    own.name(),
                    own.0
                ));
            }
            signers.iter_mut().for_each(|one| one.hash = own);
            return;
        }
        let is_exact = |key: &PublicKey| matches!(key.algorithm, algorithm::DSA | algorithm::ECDSA);
        let sizes = signers.iter().map(Signer::key).filter(|own| is_exact(own));
        let size = sizes.map(|own| sign::usual(own).size()).max().unwrap_or(0);
        let liked = &self.set.hashes;
        let shared = lists.and_then(|all| {
            let here = |one: u8| {
                let one = Hash(one);
                one.size() > 0 && (size == 0 || one.size() == size)
            };
            let one = |own: &&Hash| {
                let one = |one: u8| one == own.0 && here(one);
                first_of_all(all.clone(), &known, one).is_some()
            };
            let own = liked.iter().find(one).copied();
            own.or_else(|| first_of_all(all.clone(), &known, here).map(Hash))
        });
        for own in signers {
            let key = own.key();
            let mine = liked.iter().copied().find(|own| sign::fits(key, *own));
            own.hash = match people {
                Some(_) if is_exact(key) => sign::usual(key),
                Some(_) => shared.unwrap_or(sign::usual(key)),
                None => mine.unwrap_or(sign::usual(key)),
            };
        }
    }
    /// How long new signatures hold.
    pub fn end_of(&self, text: Option<&str>, asks: bool, created: u32) -> Result<Option<u32>> {
        let usual = text.unwrap_or("0");
        if !asks || self.con.batch.get() {
            return generate::end(usual, created);
        }
        loop {
            let text = format!(
                "How long shall the signature hold? 0 is without end, and 2w, 3m, or 1y are times \
                 [{usual}]: "
            );
            let own = self.ask("GET_LINE", "siggen.valid", &text)?;
            let own = own.map(|own| own.to_string_lossy().into_owned());
            let own = own.filter(|own| !own.is_empty());
            match generate::end(own.as_deref().unwrap_or(usual), created) {
                Ok(own) => return Ok(own),
                Err(_) => self.person("This is no such time."),
            }
        }
    }
    /// What a signature says besides who made it and when.
    pub fn says(
        &self,
        by: &Signer,
        over: Option<&PublicKey>,
        end: Option<u32>,
        (notes, pages): (&[Note], &[Note]),
    ) -> Subs {
        let mut subs = Subs::default();
        if let Some(own) = end {
            subs.any(sub::EXPIRES, true, &own.to_be_bytes());
        }
        let (key, main) = (by.key(), &by.block.primary);
        for own in notes.iter().rev() {
            own.write(&expanded(&own.text, over, key, main), &mut subs);
        }
        for own in pages.iter().rev() {
            let text = expanded(&own.text, over, key, main);
            subs.any(sub::POLICY, own.critical, &text);
        }
        subs
    }
    fn begins(&self, signers: &[Signer]) {
        let mut all: Vec<u8> = signers.iter().map(|own| own.hash.0).collect();
        all.sort_unstable();
        all.dedup();
        let all: String = all.iter().map(|own| format!(" H{own}")).collect();
        self.con.status(format!("BEGIN_SIGNING{all}"));
    }
    /// The signatures over data that were hashed. `kind` is how a script knows them.
    fn signatures(
        &self,
        signers: &[Signer],
        tally: &mut Tally,
        kind: char,
        end: Option<u32>,
        to: &mut dyn Write,
    ) -> Result<()> {
        tally.settle();
        let created = generate::time();
        let class = u8::from(kind == 'C' || self.set.text);
        for own in signers {
            let done = self.signed(own, tally, (class, created, end));
            let body = done.inspect_err(|e| {
                if e.code != crate::STOPPED {
                    self.con.log(format_args!("signing failed: {}", e.text));
                }
            })?;
            let mut raw = Vec::new();
            written(tag::SIGNATURE, &body, &mut raw);
            to.write_all(&raw)?;
            let key = own.key();
            let state = self.state_of(&own.block);
            self.con.verbose(format_args!(
                "{}/{} signature from: \"{} {}\"",
                algorithm::name(key.algorithm),
                own.hash.name(),
                key.long_id(),
                shown(&own.block.name(&state))
            ));
            self.con.status(format!(
                "SIG_CREATED {kind} {} {} {class:02} {created} {}",
                key.algorithm,
                own.hash.0,
                hex(&key.fingerprint)
            ));
        }
        Ok(())
    }
    fn signed(
        &self,
        by: &Signer,
        tally: &Tally,
        (class, created, end): (u8, u32, Option<u32>),
    ) -> Result<Vec<u8>> {
        if self.rules.weak.contains(&by.hash) {
            self.con.log(format_args!(
                "WARNING: digest algorithm {} is deprecated",
                by.hash.name()
            ));
        }
        let key = by.key();
        let size = matches!(key.algorithm, algorithm::DSA | algorithm::ECDSA);
        if size && !sign::fits(key, by.hash) {
            return Err(Failure::new("Invalid length", (4 << 24) + 139));
        }
        let private = self.private(&by.block, key)?;
        let mut draft = Draft::new(&*private, class, created);
        draft.hash = by.hash;
        draft.subs = self.says(by, None, end, (&self.set.sig_notes, &self.set.sig_pages));
        for own in self.set.sig_servers.iter().rev() {
            draft.subs.any(sub::KEYSERVER, own.critical, &own.text);
        }
        // The address by which a reader can find the key.
        let state = self.state_of(&by.block);
        let has = |own: &&Vec<u8>| {
            let mut names = by.block.users.iter().zip(&state.users);
            names.any(|(name, own_state)| {
                own_state.is_valid() && mailbox(&name.name).as_ref() == Some(*own)
            })
        };
        let senders = &self.set.senders;
        let sender = senders.iter().find(has).or(senders.first());
        let own = by.address.as_ref().or(sender);
        if let Some(own) = own.filter(|_| !self.set.no_signer) {
            draft.subs.add(sub::SIGNER, own);
        }
        if self.set.key_block {
            // What follows the first byte is the key, with one name and what a reader needs of it.
            let own = [vec![0], self.small(&by.block, by.at, own)].concat();
            draft.subs.add(sub::KEY_BLOCK, &own);
        }
        let own = draft.started()?;
        let digest = tally.of(by.hash);
        let mut digest = digest.ok_or_else(|| Failure::new("Invalid digest algorithm", 5))?;
        own.finish(&mut *digest, &[]);
        Ok(draft.ended(own, &digest.finish())?.body)
    }
    /// As much of a key as whoever gets a signature needs to check it, and to answer: one name, the
    /// part `at`, and those that encrypt.
    fn small(&self, block: &Keyblock, at: usize, mail: Option<&Vec<u8>>) -> Vec<u8> {
        let state = self.state_of(block);
        let now = self.rules.now;
        let mut own = Keyblock::new(block.primary.clone());
        let is_it = |user: &&User| user.is_name && mailbox(&user.name).as_ref() == mail;
        let named = mail.and_then(|_| block.users.iter().find(is_it));
        let named = named.or_else(|| block.users.get(state.main?));
        if let Some(user) = named {
            let place = block.users.iter().position(|one| std::ptr::eq(one, user));
            let sig = place.and_then(|at| state.users.get(at)?.own);
            own.users.push(User {
                sigs: sig.map(|at| user.sigs[at].clone()).into_iter().collect(),
                ..user.clone()
            });
        }
        for (place, subkey) in block.subkeys.iter().enumerate() {
            let it = &state.subkeys[place];
            let good = it.valid && it.revoked.is_none() && !it.is_expired(now);
            let sig = it
                .own
                .filter(|_| place + 1 == at || good && it.usage & ENCRYPTS != 0);
            if let Some(sig) = sig {
                own.subkeys.push(Subkey {
                    key: subkey.key.clone(),
                    sigs: vec![subkey.sigs[sig].clone()],
                });
            }
        }
        let mut raw = Vec::new();
        own.write(&mut raw);
        raw
    }
    /// The inside of a message: compressed, and with the signatures around the data.
    pub fn packed(
        &self,
        source: &mut Source,
        (algorithm, level): (u8, u8),
        signers: &[Signer],
        end: Option<u32>,
        to: Box<dyn Target>,
    ) -> Result<()> {
        if !signers.is_empty() {
            self.begins(signers);
        }
        let mut to: Box<dyn Target> = Box::new(Packed::new(algorithm, level, to)?);
        let mut raw = Vec::new();
        for (at, own) in signers.iter().enumerate().rev() {
            let key = own.key();
            let mut body = vec![3, self.set.text.into(), own.hash.0, key.algorithm];
            body.extend(key.id());
            body.push(u8::from(at == 0));
            written(tag::ONE_PASS, &body, &mut raw);
        }
        to.write_all(&raw)?;
        let mut tally = Tally::new(signers)?;
        let size = source.size.filter(|_| !self.set.text);
        let mut data = Data::new(&self.literal(source), size, to)?;
        self.pour(source, |raw| {
            tally.update(raw);
            Ok(data.write_all(raw)?)
        })?;
        let mut to = data.end()?;
        self.signatures(signers, &mut tally, 'S', end, &mut to)?;
        Ok(to.finish()?)
    }
    /// Who signs a message, if anybody does, and how long the signatures hold.
    pub fn data_signers(&self, signs: bool) -> Result<(Vec<Signer>, Option<u32>)> {
        if !signs {
            return Ok((Vec::new(), None));
        }
        let own = self.set.sig_expires.as_deref();
        let end = self.end_of(own, self.set.asks_sig_end, generate::time())?;
        Ok((self.signers(SIGNS)?, end))
    }
    pub fn sign(&self, operands: &[OsString]) -> Result<()> {
        if self.set.detached {
            return self.detach(operands);
        }
        let stores = self.set.command == "store";
        if operands.len() > 1 {
            let word = if stores { "store" } else { "sign" };
            return Err(self.usage(&format!("--{word} [filename]")));
        }
        let (mut signers, end) = self.data_signers(!stores)?;
        self.choose_hashes(&mut signers, None);
        let name = operands.first();
        let mut source = self.source(name)?;
        let packing = self.packing(self.own_packing(), &source);
        let to = self.wrapped(name, [".gpg", ".asc"], "MESSAGE")?;
        self.packed(&mut source, packing, &signers, end, to)
    }
    /// Signatures in a file of their own. Several files are signed as one text.
    fn detach(&self, operands: &[OsString]) -> Result<()> {
        let (mut signers, end) = self.data_signers(true)?;
        self.choose_hashes(&mut signers, None);
        let mut names = operands.iter();
        let mut source = self.source(names.next())?;
        let mut to = self.wrapped(operands.last(), [".sig", ".asc"], "SIGNATURE")?;
        self.begins(&signers);
        let mut tally = Tally::new(&signers)?;
        loop {
            self.pour(&mut source, |raw| {
                tally.update(raw);
                Ok(())
            })?;
            let Some(next) = names.next() else { break };
            source = self.source(Some(next))?;
        }
        self.signatures(&signers, &mut tally, 'D', end, &mut to)?;
        Ok(to.finish()?)
    }
    /// A text that everybody can read, with the signatures behind it (RFC 9580, 7).
    pub fn clear_sign(&self, operands: &[OsString]) -> Result<()> {
        if operands.len() > 1 {
            return Err(self.usage("--clear-sign [filename]"));
        }
        let (mut signers, end) = self.data_signers(true)?;
        self.choose_hashes(&mut signers, None);
        let name = operands.first();
        let source = self.source(name)?;
        let usual = name.filter(|own| *own != "-");
        let usual = usual.map(|own| [own, OsStr::new(".asc")].into_iter().collect());
        let mut to = self.told_target(usual)?;
        self.begins(&signers);
        let mut hashes: Vec<&str> = Vec::new();
        for own in signers.iter().map(|own| own.hash.name()) {
            if !hashes.contains(&own) {
                hashes.push(own);
            }
        }
        let bare = self.set.not_escaped;
        let mut out = format!(
            "-----BEGIN PGP SIGNED MESSAGE-----\nHash: {}\n",
            hashes.join(",")
        );
        if bare {
            out.push_str("NotDashEscaped: You need gpg to verify this message\n");
        }
        out.push('\n');
        let mut out = out.into_bytes();
        let mut tally = Tally::new(&signers)?;
        let mut from = BufReader::with_capacity(1 << 17, source.from);
        let mut line = Vec::new();
        let mut first = true;
        loop {
            line.clear();
            // One that never ends does not fill the memory.
            let most = LINE as u64 + 2;
            if std::io::Read::take(&mut from, most).read_until(b'\n', &mut line)? == 0 && !first {
                break;
            }
            let text = line.strip_suffix(b"\n").unwrap_or(&line);
            if text.len() > LINE {
                return Err(Failure::new(
                    format!("nobody could check a line of more than {LINE} bytes"),
                    97,
                ));
            }
            let is_first = std::mem::take(&mut first);
            if bare {
                // Every byte counts, and a line can be taken for the end of the text.
                if text.starts_with(b"-----") {
                    let own = "with --not-dash-escaped, no line can begin with five dashes";
                    return Err(Failure::new(own, 97));
                }
                tally.update(text);
                tally.update(b"\n");
            } else {
                // The end of a line belongs to the one that follows, and blanks before it to
                // nobody.
                if !is_first {
                    tally.update(b"\r\n");
                }
                let blank = |b: &&u8| matches!(b, b' ' | b'\t' | b'\r');
                let blanks = text.iter().rev().take_while(blank).count();
                tally.update(&text[..text.len() - blanks]);
            }
            let from_line = text.starts_with(b"From ") && !self.set.leaves_from;
            if !bare && (text.starts_with(b"-") || from_line) {
                out.extend(b"- ");
            }
            out.extend(text);
            out.push(b'\n');
            if out.len() > 1 << 16 {
                to.write_all(&out)?;
                out.clear();
            }
        }
        to.write_all(&out)?;
        let mut to = Armored::new("SIGNATURE", &self.headers(), to);
        self.signatures(&signers, &mut tally, 'C', end, &mut to)?;
        Ok(to.finish()?)
    }
}

#[test]
fn percent_signs_stand_for_keys() {
    let key = bu_pgp::private::Make::Curve(algorithm::Curve::named("ed25519").unwrap(), false);
    let [one, two] = [1, 2].map(|_| key.clone().key(1).unwrap().key);
    let own = expanded(b"%k %K %f %s %g %p %% %x %", Some(&one), &two, &two);
    let (id, by) = (one.long_id(), two.long_id());
    let [print, by_print] = [&one, &two].map(PublicKey::hex);
    let want = format!(
        "{} {id} {print} {} {by_print} {by_print} % %x %",
        &id[8..],
        &by[8..]
    );
    assert_eq!(String::from_utf8(own).unwrap(), want);
    let own = expanded(b"%K %f", None, &two, &two);
    assert_eq!(own, format!("{by} {}", "0".repeat(64)).into_bytes());
}
