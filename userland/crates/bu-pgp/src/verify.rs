//! What a signature proves, and how a person or a script learns of it. "Good" is only said of a
//! signature that holds over the very bytes that were given out or named, by a key that is
//! allowed to sign; everything else about that key is told in the same breath. A text gets the
//! name of its file when all of the message was there.
use crate::{
    algorithm::{self, Hash},
    armor::{Clear, Line, Note},
    beside::Beside,
    decrypt::{self, End, Form, Locked, Outcome, Secrets, SessionKey},
    files::{self, Target},
    keyblock::{
        concluded, grouped, reason, reject, times_fit, Cross, KeyState, Keyblock, Rules, State,
        Verdict, SIGNS,
    },
    packet::{tag, Content, Literal, OnePass, Packet, Packets, Size},
    ring::{Rings, Who},
    say::{hex, percent, quoted, shown, Console, Failure, Result},
    sealed::Sealed,
    signature::{mailbox, sub, Signature, CLEAR, DETACHED},
    trust::{level, word, Model, Trust},
};
use bu_hash::Digest;
use bu_secret::Secret;
use std::{
    cell::RefCell,
    ffi::OsString,
    io::{self, Read, Write},
};

/// What a person wants to see of a good signature.
#[derive(Clone, Copy, Debug)]
pub struct Shows {
    pub validity: bool,
    pub primary_only: bool,
    pub unusable: bool,
    pub policy: bool,
    pub keyserver: bool,
    /// Remarks with a name that the standard gives, and with others.
    pub standard: bool,
    pub others: bool,
}
impl Default for Shows {
    fn default() -> Self {
        Self {
            validity: true,
            primary_only: false,
            unusable: false,
            policy: true,
            keyserver: true,
            standard: false,
            others: false,
        }
    }
}
/// Who checks signatures: with which keys, and by which rules.
pub struct Checker<'a> {
    pub con: &'a Console,
    pub rules: &'a Rules,
    pub rings: &'a Rings,
    /// None for the program that trusts every key it was given.
    pub trust: Option<&'a RefCell<Trust>>,
    /// Whether what others say of the keys may be looked at again on the way.
    pub renews: bool,
    pub shows: Shows,
    /// Who must have signed, and with what kind of key.
    pub signers: Vec<Vec<u8>>,
    pub kinds: Vec<String>,
    /// How many bytes the text of a message may have.
    pub most: Option<u64>,
    /// None for the program that has no private keys and asks nobody.
    pub secrets: Option<&'a dyn Secrets>,
    /// None for whoever does not look elsewhere for a key.
    pub finds: Option<&'a dyn Finds>,
}
/// Who gets a key that a signature needs and no keyring has. What is found comes in keyrings that
/// have it, with the trust that goes with them.
pub trait Finds {
    fn find(&self, sig: &Signature) -> Option<(Rings, RefCell<Trust>)>;
}
/// The longest line of a text, without its last byte, whose signature can be good.
const LINE: usize = 19_993;

/// A digest over the data, as the signatures want it.
struct Hasher {
    hash: Hash,
    /// Whether all ends of lines count alike. None for text that is that way already.
    text: Option<bool>,
    digest: Beside,
    /// The last byte was a carriage return.
    held: bool,
    /// How much of a line there was so far, how many carriage returns are at the end of this, and
    /// whether programs may differ on what the text is, so that no signature may be good.
    line: usize,
    returns: usize,
    unsettled: bool,
    /// There was a line that is longer than that.
    long: bool,
}
impl Hasher {
    fn new(hash: Hash, text: Option<bool>) -> Option<Self> {
        Some(Self {
            hash,
            text,
            digest: Beside::new(hash.start()?),
            held: false,
            line: 0,
            returns: 0,
            unsettled: false,
            long: false,
        })
    }
    fn update(&mut self, raw: &[u8]) {
        if self.text != Some(true) {
            self.digest.update(raw);
            return;
        }
        for line in raw.split_inclusive(|b| *b == b'\n') {
            if std::mem::take(&mut self.held) && line != b"\n" {
                self.digest.update(b"\r");
            }
            let (own, ends) = match line {
                [own @ .., b'\n'] => (own, true),
                own => (own, false),
            };
            let returns = own.iter().rev().take_while(|b| **b == b'\r').count();
            self.returns = returns
                + if returns == own.len() {
                    self.returns
                } else {
                    0
                };
            self.line += own.len();
            self.long |= self.line > LINE;
            if ends {
                self.unsettled |= self.returns > 1;
                (self.line, self.returns) = (0, 0);
            }
            match line {
                [own @ .., b'\n'] => {
                    self.digest.update(own.strip_suffix(b"\r").unwrap_or(own));
                    self.digest.update(b"\r\n");
                }
                [own @ .., b'\r'] => {
                    self.digest.update(own);
                    self.held = true;
                }
                own => self.digest.update(own),
            }
        }
    }
}
/// Data that the signatures are about, whatever file it came from.
struct Signed {
    hashers: Vec<Hasher>,
    /// What a signature of version 5 has as well.
    about: Vec<u8>,
    /// No signature can be good any more: there was more than one text.
    spoiled: bool,
}
impl Signed {
    fn new(wanted: impl Iterator<Item = (Hash, Option<bool>)>, about: &[u8]) -> Self {
        let mut own = Self {
            hashers: Vec::new(),
            about: about.to_vec(),
            spoiled: false,
        };
        for (hash, text) in wanted {
            let fits = |one: &Hasher| one.hash == hash && one.text == text;
            if !own.hashers.iter().any(fits) {
                own.hashers.extend(Hasher::new(hash, text));
            }
        }
        own
    }
    fn update(&mut self, raw: &[u8]) {
        for own in &mut self.hashers {
            own.update(raw);
        }
    }
    /// All data were there.
    fn settle(&mut self) {
        for own in &mut self.hashers {
            own.digest.settle();
        }
    }
    /// The digest that a signature should have made. An error is one with another hash than was
    /// announced.
    fn digest(&self, sig: &Signature) -> Option<Vec<u8>> {
        let mut own = self.hashers.iter().filter(|own| own.hash == sig.hash);
        let text = own
            .clone()
            .find(|own| own.text.is_none_or(|own| own == sig.is_text()));
        let own = text.or(own.next())?;
        let mut digest = own.digest.twin()?;
        // No byte is left out, whatever it is. A last one that waits for the end of its line has
        // none.
        let settled = !(own.held || own.unsettled || own.long);
        let about = match text.is_some() && settled && !self.spoiled {
            true => &self.about[..],
            // The class of the signature is not the one that was announced, so nothing fits.
            false => {
                digest.update(b"no such text");
                &[]
            }
        };
        sig.finish(&mut *digest, about);
        Some(digest.finish())
    }
}

/// The way of a text to where it goes, which ends after so many bytes.
struct Limited<'a> {
    to: &'a mut dyn Write,
    left: u64,
}
impl Write for Limited<'_> {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        let left = self.left.checked_sub(raw.len() as u64);
        self.left = left.ok_or_else(|| {
            Failure::new(
                "the text is longer than --max-output allows",
                (2 << 24) + 67,
            )
        })?;
        self.to.write_all(raw)?;
        Ok(raw.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}
/// Where the text of a message goes.
pub type Out<'a> = &'a mut dyn FnMut(&Literal) -> Result<Option<Box<dyn Target>>>;
/// What a program does with an input.
pub enum Task<'a> {
    /// Tell whether it is signed. Without anything that is, this fails.
    Verify(Out<'a>),
    /// Give its text out, signed or not.
    Read(Out<'a>),
    /// Give out what is in the encrypted packet as it stands. Without one, the same as above.
    Unwrap(Out<'a>),
}

/// What was there so far of a message.
#[derive(Default)]
struct Message {
    /// What the one-pass packets announce.
    announced: Vec<OnePass>,
    sigs: Vec<Signature>,
    signed: Option<Signed>,
    /// Whether the text came right behind such packets, or behind signatures.
    fits: bool,
    /// Signatures came before anything else, and how many there were before the text.
    detached: bool,
    before: usize,
    /// It is a clear-signed text.
    clear: bool,
    /// The text could not be written, which was told, so nobody asks who signed it.
    lost: bool,
    any: bool,
    /// Where its text went, unless this went wrong.
    to: Option<Box<dyn Target>>,
    /// How the encrypted data end that it is in.
    sealed: Option<Outcome>,
    opening: Option<Opening>,
}
/// The keys of an encrypted message, as far as its packets and the user gave them.
#[derive(Default)]
pub struct Opening {
    to: Vec<Sealed>,
    keys: Vec<SessionKey>,
    words: usize,
    /// None before anybody asked for the passphrase, and nothing in it where nobody answered.
    word: Option<Option<Secret>>,
}

impl Checker<'_> {
    /// The files that signatures are about, by their names.
    pub fn data(&self, names: &[OsString], special: bool) -> Result<Vec<Box<dyn Read + Send>>> {
        if names.is_empty() {
            self.con.log("no signed data");
            return Err(Failure::new("No data", 58));
        }
        let open = |name: &OsString| {
            files::input(name, special).inspect_err(|_| {
                let name = shown(name.as_encoded_bytes());
                self.con
                    .log(format_args!("can't open signed data '{name}'"));
            })
        };
        names.iter().map(open).collect()
    }
    /// Pass on what the readers had to say. True where they found nothing at all.
    pub fn told(&self, packets: &Packets) -> bool {
        let mut nothing = false;
        for note in packets.notes.take() {
            nothing |= matches!(note, Note::Status("NODATA 1"));
            note.tell(self.con);
        }
        nothing
    }
    /// A packet that has no good place in what was asked for.
    fn unexpected(&self) -> Failure {
        self.con.status("UNEXPECTED 0");
        Failure::unexpected()
    }
    fn unsigned(&self) {
        self.con.error("the signature could not be verified.");
        self.con
            .plain("Please remember that the signature file (.sig or .asc)");
        self.con
            .plain("should be the first file given on the command line.");
    }
    fn signature(&self, raw: &Content) -> Option<Signature> {
        let own = match raw {
            Content::Bytes(own) => Signature::read(own),
            Content::Cut(own) if own.len() < 16 => Err("too short".into()),
            _ => {
                self.con.status("NODATA 3");
                return None;
            }
        };
        match own {
            Ok(own) => {
                if own.has_short_notation() {
                    self.con.error("subpacket of type 20 too short");
                }
                Some(own)
            }
            Err(why) => {
                self.con.error(format_args!("packet(2) {why}"));
                self.con.status("NODATA 3");
                None
            }
        }
    }
    /// Look at the signatures of some data that stands beside them.
    pub fn detached(
        &self,
        packets: &mut Packets,
        data: &mut dyn FnMut() -> Result<Vec<Box<dyn Read + Send>>>,
    ) -> Result<()> {
        let mut sigs = Vec::new();
        let mut any = false;
        let mut end = Ok(());
        loop {
            let next = packets.next();
            let nothing = self.told(packets);
            let next = match next {
                Ok(next) => next,
                Err(e) if e.code == Failure::invalid_packet().code => {
                    self.con.set_failed();
                    self.con.status("NODATA 3");
                    break;
                }
                // What came before a broken end is not told apart from it.
                Err(_) => {
                    self.con.set_failed();
                    sigs.clear();
                    break;
                }
            };
            let Some(next) = next else {
                if packets.signed().is_some() {
                    let text = "clear-signed text not allowed in detached signature";
                    self.con.error(text);
                    end = Err(self.unexpected());
                    self.con.status("NODATA 1");
                    self.con.error("no valid OpenPGP data found.");
                } else if !any {
                    self.con.status("NODATA 2");
                    if !nothing {
                        return Err(Failure::end());
                    }
                    self.unsigned();
                    return Ok(());
                }
                break;
            };
            any = true;
            if next.header.tag == tag::SIGNATURE {
                sigs.extend(self.signature(&next.content));
                continue;
            }
            if next.header.tag == tag::MARKER {
                continue;
            }
            self.con.error(match next.header.size {
                Size::Whole => format!(
                    "indeterminate length packet of type {} in detached signature",
                    next.header.tag
                ),
                _ => format!(
                    "Packet type {} not allowed in detached signature",
                    next.header.tag
                ),
            });
            end = Err(self.unexpected());
            break;
        }
        if sigs.is_empty() {
            if end.is_ok() {
                self.con.status("NODATA 4");
                self.con.error("no signature found");
                self.unsigned();
            }
            return end;
        }
        self.beside(&sigs, data);
        end
    }
    /// Check signatures of data that is somewhere else.
    fn beside(
        &self,
        sigs: &[Signature],
        data: &mut dyn FnMut() -> Result<Vec<Box<dyn Read + Send>>>,
    ) {
        if sigs[0].class > 1 {
            let class = sigs[0].class;
            self.con
                .log(format_args!("standalone signature of class 0x{class:02x}"));
            self.all(sigs, None);
            return;
        }
        let wanted = sigs.iter().map(|own| (own.hash, Some(own.is_text())));
        let mut signed = Signed::new(wanted, DETACHED);
        let fails = |why: &str| self.con.error(format_args!("can't hash datafile: {why}"));
        if sigs.iter().any(|own| own.hash.size() == 0) {
            return fails("Invalid digest algorithm");
        }
        let from = match data() {
            Ok(own) => own,
            // Told already.
            Err(e) if e.text.is_empty() => return self.con.set_failed(),
            Err(e) => return fails(&e.text),
        };
        let mut piece = vec![0; 1 << 18];
        for mut file in from {
            loop {
                match file.read(&mut piece) {
                    Ok(0) => break,
                    Ok(size) => signed.update(&piece[..size]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return fails(&Failure::from(e).text),
                }
            }
        }
        signed.settle();
        if signed.hashers.iter().any(|own| own.long) {
            self.con
                .log("can't handle text lines longer than 19995 characters");
        }
        self.all(sigs, Some(&signed));
    }
    /// Read a message, with a signature or without.
    pub fn message(
        &self,
        packets: &mut Packets,
        mut task: Task<'_>,
        data: &mut dyn FnMut() -> Result<Vec<Box<dyn Read + Send>>>,
    ) -> Result<()> {
        let verifies = matches!(task, Task::Verify(_));
        let mut own = Message::default();
        // What was checked already, of an earlier text.
        let mut checked = false;
        let mut deep = false;
        let mut nothing = false;
        let mut broken = false;
        let mut is_read = true;
        let mut end = Ok(());
        loop {
            let next = packets.next();
            nothing |= self.told(packets);
            let next = match next {
                Ok(next) => next,
                Err(e) => {
                    self.con.set_failed();
                    is_read = false;
                    own.any = true;
                    if e.code == Failure::invalid_packet().code {
                        self.con.status("NODATA 3");
                    } else {
                        broken = true;
                    }
                    break;
                }
            };
            let Some(next) = next else {
                let Some(clear) = packets.signed() else { break };
                if !own.sigs.is_empty() {
                    match own.signed {
                        None if own.announced.is_empty() => self.beside(&own.sigs, data),
                        _ => drop(self.judge(&own)),
                    }
                    checked = true;
                    own.sigs.clear();
                }
                own.any = true;
                if own.signed.is_some() {
                    self.second(&mut own);
                    break;
                }
                let whole = self.clear(&clear, &mut own, packets, &mut task)?;
                self.told(packets);
                if !whole {
                    return Ok(());
                }
                continue;
            };
            // What a keyring says of itself is nothing that a message has.
            own.any |= next.header.tag != tag::TRUST;
            match self.packet(next, packets, &mut own, &mut task, &mut deep) {
                Ok(false) => {}
                Ok(true) => break,
                // The signatures in front of something that does not belong here still count.
                Err(e) if e.code == Failure::unexpected().code && !own.sigs.is_empty() => {
                    end = Err(e);
                    break;
                }
                Err(e) => {
                    self.sealed(own.sealed.as_ref(), packets, Some(&e));
                    return Err(e);
                }
            }
        }
        self.told(packets);
        if let Some(opening) = own.opening.take() {
            // Keys without anything that they could open.
            self.opens(0, packets, opening)?;
        }
        // The end of the input can show that nothing in it counts.
        broken |= packets.notes.is_wrong();
        let mut signs = true;
        if !own.any {
            self.con.status("NODATA 2");
            return match verifies && nothing {
                true => {
                    self.unsigned();
                    Ok(())
                }
                false => Err(Failure::end()),
            };
        }
        if broken {
            own.sigs.clear();
        }
        if !own.sigs.is_empty() {
            match own.signed {
                None if own.announced.is_empty() => self.beside(&own.sigs, data),
                _ => signs = self.judge(&own),
            }
        } else if !checked && (verifies || !broken && (own.clear || !own.announced.is_empty())) {
            signs = !own.clear && own.announced.is_empty();
            if !verifies && !packets.is_whole() && !self.con.is_failed() {
                self.con.error("the input ends before its data does");
            }
            self.con.status("NODATA 4");
            self.con.error("no signature found");
            if !broken {
                self.missing(&own);
            }
            if verifies {
                if deep && !broken {
                    self.con.log("uncompressing failed: No data");
                }
                self.unsigned();
            }
        }
        if packets.notes.has_text_around() && own.signed.is_some() {
            self.con
                .log("WARNING: there is text outside of the message, which nobody signed");
        }
        let fits = self.sealed(own.sealed.as_ref(), packets, None);
        if !(packets.is_whole() && is_read && fits) {
            if !self.con.is_failed() {
                self.con.error("the input ends before its data does");
            }
        } else if let Some(to) = own.to.as_mut().filter(|_| signs) {
            to.finish()?;
        }
        end
    }
    /// A second text in a message. It is not given out, and it spoils the first one.
    fn second(&self, own: &mut Message) {
        self.con.log("WARNING: multiple plaintexts seen");
        self.con.status("ERROR proc_pkt.plaintext 89_BAD_DATA");
        self.con.error("handle plaintext failed: Unexpected error");
        // With a text between the first one and its signatures, nobody knows what they are for.
        own.fits &= !own.sigs.is_empty();
        if let Some(signed) = &mut own.signed {
            signed.spoiled = true;
        }
    }
    /// One packet of a message. True ends the message.
    fn packet(
        &self,
        next: Packet,
        packets: &mut Packets,
        own: &mut Message,
        task: &mut Task<'_>,
        deep: &mut bool,
    ) -> Result<bool> {
        match next.header.tag {
            tag::ONE_PASS => {
                let one = match &next.content {
                    Content::Bytes(raw) => OnePass::read(raw),
                    _ => Err("packet(4) too short".into()),
                };
                match one {
                    Ok(one) if own.announced.len() < 1000 => own.announced.push(one),
                    // Many of them only take time.
                    Ok(_) => {
                        self.con.error("a message with more than 1000 signatures");
                        return Ok(true);
                    }
                    Err(why) => {
                        self.con.error(why);
                        self.con.status("NODATA 3");
                        return Ok(true);
                    }
                }
            }
            tag::SIGNATURE => {
                let Some(sig) = self.signature(&next.content) else {
                    return Ok(false);
                };
                own.detached |= own.signed.is_none() && own.announced.is_empty();
                own.sigs.push(sig);
            }
            tag::LITERAL => {
                if own.signed.is_some() {
                    self.second(own);
                    return Ok(false);
                }
                own.fits = !own.announced.is_empty() || own.detached;
                own.before = own.sigs.len();
                if own.detached && own.announced.is_empty() {
                    self.con.log("old style (PGP 2.x) signature");
                }
                let about = packets.literal(next.header.size);
                self.told(packets);
                let Ok(about) = about else {
                    self.con.status("NODATA 3");
                    return Ok(true);
                };
                let passes = own
                    .announced
                    .iter()
                    .map(|own| (Hash(own.hash), Some(own.class == 1)));
                let before = own.sigs.iter().map(|own| (own.hash, Some(own.is_text())));
                let mut signed = Signed::new(passes.chain(before), &about.head);
                let gone = self.literal(&about, next.header.size, packets, &mut signed, task);
                signed.settle();
                own.signed = Some(signed);
                if let Err(e) = gone.map(|to| own.to = to) {
                    if e.text.is_empty() {
                        // Nobody answered where it should go, which was told already.
                        return Err(e);
                    }
                    self.con
                        .log(format_args!("handle plaintext failed: {}", e.text));
                    // Without a file, the signature that follows is bad, which says enough.
                    if e != Failure::general() || own.announced.is_empty() {
                        self.con.set_failed();
                    }
                    own.lost = e != Failure::general();
                    if let Some(signed) = &mut own.signed {
                        signed.spoiled = true;
                    }
                }
            }
            tag::COMPRESSED => {
                let algorithm = packets.bytes(1)?.0;
                *deep = true;
                if let Err(e) = packets.enter(algorithm.first().copied().unwrap_or(255)) {
                    self.told(packets);
                    self.con
                        .log(format_args!("uncompressing failed: {}", e.text));
                    return Err(e);
                }
            }
            tag::SESSION_KEY | tag::PASSPHRASE | tag::ENCRYPTED | tag::PROTECTED | tag::AEAD => {
                if matches!(task, Task::Verify(_)) {
                    return Err(self.unexpected());
                }
                if matches!(next.header.tag, tag::SESSION_KEY | tag::PASSPHRASE) {
                    let opening = own.opening.get_or_insert_default();
                    self.key_packet(&next, opening)?;
                    return Ok(false);
                }
                if own.sealed.is_some() || own.signed.is_some() {
                    return Err(self.unexpected());
                }
                let opening = own.opening.take().unwrap_or_default();
                own.sealed = self.opens(next.header.tag, packets, opening)?;
                if let (Some(_), Task::Unwrap(out)) = (&own.sealed, &mut *task) {
                    own.to = self.unwrapped(packets, out)?;
                    return Ok(true);
                }
                return Ok(own.sealed.is_none());
            }
            tag::PUBLIC_KEY
            | tag::SECRET_KEY
            | tag::PUBLIC_SUBKEY
            | tag::SECRET_SUBKEY
            | tag::USER_ID
            | tag::ATTRIBUTE => return Err(self.unexpected()),
            tag::MARKER if !matches!(&next.content, Content::Bytes(raw) if raw == b"PGP") => {
                self.con.error("invalid marker packet");
                self.con.status("NODATA 3");
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
    /// Give the text of a literal packet out, and hash it on the way.
    fn literal(
        &self,
        about: &Literal,
        size: Size,
        packets: &mut Packets,
        signed: &mut Signed,
        task: &mut Task<'_>,
    ) -> Result<Option<Box<dyn Target>>> {
        if about.name == b"_CONSOLE" {
            self.con
                .info("Note: sender requested \"for-your-eyes-only\"");
        }
        let verifies = matches!(task, Task::Verify(_));
        if !verifies && !about.name.is_empty() {
            let name = shown(&about.name);
            self.con
                .verbose(format_args!("original file name='{name}'"));
        }
        let (Task::Verify(out) | Task::Read(out) | Task::Unwrap(out)) = task;
        let mut to = verifies.then(|| out(about));
        if let None | Some(Ok(Some(_))) = &to {
            let mut line = format!("PLAINTEXT {:02X} {} ", about.mode, about.time).into_bytes();
            line.extend(percent(&about.name, "%20"));
            self.con.status(line);
            if let Size::Known(size) = size {
                let size = size.saturating_sub(about.head.len() as u64);
                self.con.status(format!("PLAINTEXT_LENGTH {size}"));
            }
        }
        let mut to = to.take().unwrap_or_else(|| out(about))?;
        let text = matches!(about.mode, b't' | b'u');
        let mut held = false;
        let mut total = 0;
        let mut left = self.most.unwrap_or(u64::MAX);
        while packets.pass(|raw| {
            total += raw.len() as u64;
            signed.update(raw);
            let Some(to) = &mut to else { return Ok(()) };
            let mut to = Limited { to, left };
            match text {
                true => plain_lines(raw, &mut held, &mut to)?,
                false => to.write_all(raw)?,
            }
            left = to.left;
            Ok(())
        })? {}
        if held {
            if let Some(to) = &mut to {
                Limited { to, left }.write_all(b"\r")?;
            }
        }
        if let Some(to) = &mut to {
            to.flush()?;
        }
        if packets.is_cut() {
            if let Size::Known(size) = size {
                let left = size.saturating_sub(about.head.len() as u64 + total);
                self.con.log(format_args!(
                    "problem reading source ({left} bytes remaining)"
                ));
            }
            return Err(Failure::new("Unknown system error", u32::MAX));
        }
        Ok(to)
    }
    /// The lines of a text that is signed as it stands. False where they do not end as they should.
    fn clear(
        &self,
        clear: &Clear,
        own: &mut Message,
        packets: &mut Packets,
        task: &mut Task<'_>,
    ) -> Result<bool> {
        let mut signed = Signed::new(clear.hashes.iter().map(|own| (*own, None)), CLEAR);
        let about = Literal {
            mode: b't',
            name: Vec::new(),
            time: 0,
            head: Vec::new(),
        };
        let (Task::Verify(out) | Task::Read(out) | Task::Unwrap(out)) = task;
        let mut to: Option<Option<Box<dyn Target>>> = None;
        let mut first = true;
        let mut left = self.most.unwrap_or(u64::MAX);
        // The end of a line is not signed until there is another line.
        let mut done = Ok(());
        loop {
            let line = packets.text();
            if to.is_none() {
                self.told(packets);
                if matches!(&line, Err(e) if e.code == Failure::armor().code) {
                    self.con.set_bad();
                    return Ok(false);
                }
                let opened = out(&about);
                if matches!(opened, Ok(Some(_))) {
                    self.con.status("PLAINTEXT 74 0 ");
                }
                to = Some(match opened {
                    Ok(own) => own,
                    Err(e) if e.text.is_empty() => return Err(e),
                    Err(e) => {
                        done = Err(e);
                        None
                    }
                });
            }
            let (text, end) = match line {
                Ok(Line::Text(text, end)) => (text, end),
                Ok(Line::Long(text)) => {
                    self.con
                        .log("invalid armor: line longer than 20000 characters");
                    signed.spoiled = true;
                    (text, &b""[..])
                }
                Ok(Line::End) => break,
                Err(e) if e.code == Failure::armor().code => {
                    self.told(packets);
                    self.con.set_bad();
                    return Ok(false);
                }
                Err(_) => {
                    self.told(packets);
                    self.con.set_failed();
                    signed.spoiled = true;
                    break;
                }
            };
            let text = match clear.plain {
                true => &text[..],
                false => text.strip_prefix(b"- ").unwrap_or(&text),
            };
            if !std::mem::take(&mut first) && !clear.plain {
                signed.update(b"\r\n");
            }
            signed.update(text);
            if clear.plain {
                signed.update(end);
            }
            if let (Some(Some(to)), true) = (&mut to, done.is_ok()) {
                let mut to = Limited { to, left };
                let gone = to.write_all(text).and_then(|()| to.write_all(end));
                left = to.left;
                done = gone.map_err(Failure::from);
            }
        }
        if let (Some(Some(to)), true) = (&mut to, done.is_ok()) {
            done = to.flush().map_err(Failure::from);
        }
        match done {
            Ok(()) => own.to = to.flatten(),
            Err(e) => {
                self.con
                    .error(format_args!("handle plaintext failed: {}", e.text));
                own.lost = e != Failure::general();
                signed.spoiled = true;
            }
        }
        own.fits = true;
        own.clear = true;
        signed.settle();
        own.signed = Some(signed);
        Ok(true)
    }
    /// The key that a signature is checked with, and its place there.
    fn signer(&self, sig: &Signature) -> Option<(&Keyblock, usize)> {
        let who = match sig.issuer() {
            Some(own) => own.to_vec(),
            None => sig.issuer_id().to_vec(),
        };
        self.rings.find(&Who::Id(who))
    }
    /// Tell of the signatures that a message announces and does not have. False if there are none.
    fn missing(&self, own: &Message) -> bool {
        // Only the key that checks a signature is the one that was announced, whatever else the
        // signature says of it.
        let by = |sig: &Signature| {
            let key = self.signer(sig).and_then(|(own, at)| own.keys().nth(at));
            key.map_or_else(|| sig.signer_id(), |own| own.id())
        };
        let mut here: Vec<_> = own.sigs.iter().map(by).collect();
        let mut told = Vec::new();
        for one in &own.announced {
            if let Some(at) = here.iter().position(|id| *id == one.issuer) {
                here.swap_remove(at);
            } else if !told.contains(&one.issuer) {
                told.push(one.issuer);
                self.con.error(format_args!(
                    "the message announces a signature by {} key {}, which is not there",
                    algorithm::name(one.algorithm),
                    hex(&one.issuer)
                ));
            }
        }
        !told.is_empty()
    }
    /// The signatures of a message, whose text is gone. False where one is missing.
    fn judge(&self, own: &Message) -> bool {
        // Of each signature there is word before the text, or it stands there itself. A clear text
        // has no such word.
        let wanted = match own.announced.len() {
            0 if own.clear || !own.fits => own.sigs.len(),
            0 => own.before,
            _ if own.clear => 0,
            own => own,
        };
        let missing = self.missing(own);
        if missing || wanted != own.sigs.len() {
            if missing {
                self.con.status("NODATA 4");
            }
            if wanted != own.sigs.len() {
                let text = "number of one-pass packets does not match number of signature packets";
                self.con.log(text);
            }
            self.con.error("can't handle this ambiguous signature data");
            return !missing;
        }
        if own.lost {
            return true;
        }
        if own.fits {
            self.all(&own.sigs, own.signed.as_ref());
            return true;
        }
        if own.announced.is_empty() && !own.signed.as_ref().is_some_and(|own| own.spoiled) {
            self.con.log("old style (PGP 2.x) signature");
        }
        self.con.error("can't handle this ambiguous signature data");
        true
    }
    fn all(&self, sigs: &[Signature], signed: Option<&Signed>) {
        for sig in sigs {
            // A script needs no more than one bad signature.
            if !self.check(sig, signed) && (self.trust.is_none() || self.con.batch.get()) {
                break;
            }
        }
    }
    /// A packet that has the key of a message in it, for somebody.
    pub fn key_packet(&self, own: &Packet, opening: &mut Opening) -> Result<()> {
        let raw = match &own.content {
            Content::Bytes(raw) => &raw[..],
            _ => return Ok(()),
        };
        match (own.header.tag, raw) {
            (tag::SESSION_KEY, _) if opening.to.len() < 1000 => {
                if let Some(own) = Sealed::read(raw) {
                    let id = hex(&own.id);
                    self.con.verbose(format_args!("public key is {id}"));
                    self.con
                        .status(format!("ENC_TO {id} {} 0", own.algorithm));
                    opening.to.push(own);
                }
            }
            // Each of them takes time, so nobody gets many looked at.
            (tag::PASSPHRASE, _) if opening.words < 16 => {
                opening.words += 1;
                self.word(raw, opening)?;
            }
            _ => {}
        }
        Ok(())
    }
    /// Go on with what is in the encrypted packet that comes now. None where nobody here can, which
    /// is told.
    pub fn opens(
        &self,
        tag: u8,
        packets: &mut Packets,
        opening: Opening,
    ) -> Result<Option<Outcome>> {
        let con = self.con;
        let Opening {
            to,
            mut keys,
            words,
            ..
        } = opening;
        if self.secrets.is_some_and(|own| own.only_lists()) {
            con.status("BEGIN_DECRYPTION");
            con.status("END_DECRYPTION");
            return Ok(None);
        }
        let given = self.secrets.and_then(|own| own.given());
        let mut why = Failure::new("No secret key", (2 << 24) + 17);
        match given {
            Some(own) => keys = vec![own],
            None => {
                self.receivers(&to, words);
                if keys.is_empty() && !to.is_empty() {
                    let found = match self.secrets {
                        Some(own) => own.search(&to)?,
                        None => Err(why.clone()),
                    };
                    let at = found.as_ref().ok().map(|own| own.1);
                    for (_, own) in to.iter().enumerate().rev().filter(|own| Some(own.0) != at) {
                        con.status(format!("NO_SECKEY {}", hex(&own.id)));
                    }
                    match found {
                        Ok(own) => keys.push(own.0),
                        Err(e) => {
                            con.log(format_args!("public key decryption failed: {}", e.text));
                            con.status(format!("ERROR pkdecrypt_failed {}", e.code));
                            why = e;
                        }
                    }
                }
            }
        }
        con.status("BEGIN_DECRYPTION");
        let fails = |why: &str| {
            con.status("DECRYPTION_FAILED");
            con.error(format_args!("decryption failed: {why}"));
            con.status("END_DECRYPTION");
            Ok(None)
        };
        let form = match tag {
            tag::ENCRYPTED => Form::Plain,
            tag::PROTECTED => Form::Digest,
            tag::AEAD => Form::Parts,
            _ => return fails("Invalid packet"),
        };
        let bad_word = || con.status("ERROR symkey_decrypt.maybe_error 11_BAD_PASSPHRASE");
        let Some(own) = keys.first() else {
            if to.is_empty() && words > 0 {
                bad_word();
                return fails("Bad session key");
            }
            return fails(&why.text);
        };
        let cipher = own.cipher;
        let (digest, parts, mode) = match form {
            Form::Plain => (0, 0, "CFB"),
            Form::Digest => (2, 0, "CFB"),
            Form::Parts => (0, 2, "OCB"),
        };
        if form == Form::Parts || !to.is_empty() {
            con.verbose(format_args!("{}.{mode} encrypted data", cipher.name()));
        }
        con.status(format!("DECRYPTION_INFO {digest} {} {parts}", cipher.0));
        if self.secrets.is_some_and(|own| own.shows_key()) {
            let own = Secret(format!("{}:{}", cipher.0, hex(&own.key)).into_bytes());
            con.log(format_args!("session key: '{}'", shown(&own)));
            con.status([b"SESSION_KEY ", &own[..]].concat());
        }
        if cipher.key() != Some(own.key.len()) {
            return fails("Invalid key length");
        }
        let outcome = Outcome::default();
        let (shared, notes) = (outcome.clone(), packets.notes.clone());
        let opens = |from| decrypt::open(from, form, &keys, shared, notes);
        if let Err(e) = packets.enter_with(opens) {
            self.told(packets);
            if to.is_empty() && words > 0 && e.text == "Bad session key" {
                bad_word();
            }
            return fails(&e.text);
        }
        Ok(Some(outcome))
    }
    /// The packets within an encrypted one.
    fn unwrapped(&self, packets: &mut Packets, out: Out<'_>) -> Result<Option<Box<dyn Target>>> {
        let mut to = out(&Literal::default())?;
        if let Some(to) = &mut to {
            let left = self.most.unwrap_or(u64::MAX);
            packets.rest(&mut Limited { to, left })?;
        }
        Ok(to)
    }
    /// Tell for whom a message is.
    fn receivers(&self, to: &[Sealed], words: usize) {
        let con = self.con;
        if words > 0 {
            let s = if words == 1 { "" } else { "s" };
            con.info(format_args!("encrypted with {words} passphrase{s}"));
        }
        for own in to.iter().rev() {
            let id = hex(&own.id);
            let Some((block, at)) = self.rings.find(&Who::Id(own.id.to_vec())) else {
                con.info(format_args!(
                    "encrypted with {} key, ID {id}",
                    algorithm::name(own.algorithm)
                ));
                continue;
            };
            let state = self.look(block, 0);
            if let Some(key) = block.keys().nth(at) {
                con.info(format_args!(
                    "encrypted with {} key, ID {id}, created {}",
                    key.kind(),
                    crate::say::day(key.created.into())
                ));
                let name = quoted(&block.name(&state));
                if !con.quiet.get() {
                    con.plain(format_args!("      \"{name}\""));
                }
            }
        }
    }
    /// A packet for whoever knows the passphrase, which is asked for once.
    fn word(&self, raw: &[u8], opening: &mut Opening) -> Result<()> {
        let con = self.con;
        let own = match Locked::read(raw) {
            Ok(own) => own,
            Err(why) => {
                con.error(why);
                con.log("invalid symkey encrypted packet");
                return Ok(());
            }
        };
        let name = own.cipher.name();
        let mode = if own.mode == 0 { "CFB" } else { "OCB" };
        let what = if own.has_key() { "session key" } else { "data" };
        con.info(format_args!("{name}.{mode} encrypted {what}"));
        let (cipher, how) = (own.cipher.0, &own.stretch);
        con.status(format!(
            "NEED_PASSPHRASE_SYM {cipher} {} {}",
            how.mode, how.hash.0
        ));
        if self
            .secrets
            .is_some_and(|own| own.only_lists() || own.given().is_some())
        {
            return Ok(());
        }
        if opening.word.is_none() {
            opening.word = Some(match self.secrets {
                Some(secrets) => secrets.passphrase(how.salt)?,
                None => None,
            });
        }
        let Some(Some(word)) = &opening.word else {
            return Ok(());
        };
        match own.open(word) {
            Ok(own) => opening.keys.push(own),
            Err(e) => {
                let text = "decryption of the symmetrically encrypted session key failed";
                con.log(format_args!("{text}: {}", e.text));
                if let Some(own) = self.secrets {
                    own.was_wrong(how.salt);
                }
                if e.code == 10 {
                    con.status("ERROR symkey_decrypt.maybe_error 11_BAD_PASSPHRASE");
                }
            }
        }
        Ok(())
    }
    /// Tell whether the data of an encrypted message were as somebody wrote them. False where they
    /// do not count.
    pub fn sealed(
        &self,
        outcome: Option<&Outcome>,
        packets: &mut Packets,
        why: Option<&Failure>,
    ) -> bool {
        let Some(outcome) = outcome else {
            return true;
        };
        let con = self.con;
        packets.drain();
        self.told(packets);
        let end = outcome.get();
        let takes = self.secrets.is_some_and(|own| own.takes_unprotected());
        let fits = end == End::Good || end == End::Unknown && takes;
        match end {
            _ if why.is_some() => {}
            End::Good => {
                con.status("DECRYPTION_OKAY");
                con.status("GOODMDC");
            }
            End::Unknown => {
                if takes {
                    con.status("DECRYPTION_OKAY");
                }
                con.log("WARNING: message was not integrity protected");
                if !takes {
                    con.info("(--ignore-mdc-error takes it nevertheless)");
                    con.error("decryption forced to fail!");
                }
            }
            End::Changed => {
                con.error("WARNING: encrypted message has been manipulated!");
                con.status("BADMDC");
            }
            End::Open | End::Cut => con.set_failed(),
        }
        if !fits || why.is_some() {
            con.status("DECRYPTION_FAILED");
        }
        let cut = matches!(end, End::Open | End::Cut);
        let why = why.map(|own| &own.text[..]);
        if let Some(why) = why.or(cut.then_some("Invalid packet")) {
            if !why.is_empty() {
                con.error(format_args!("decryption failed: {why}"));
            }
        }
        con.status("END_DECRYPTION");
        fits
    }

    /// What can be believed of a key, told to a script as well.
    pub fn look(&self, block: &Keyblock, answer: u8) -> State {
        let find = |own: &[u8]| self.rings.key(own);
        let state = block.state(self.rules, &find, self.con);
        state.tell(block, self.rules, answer, self.con);
        state
    }
    /// Check one signature. False for a bad one.
    fn check(&self, sig: &Signature, signed: Option<&Signed>) -> bool {
        let con = self.con;
        let id = hex(&sig.signer_id());
        let by = sig.issuer().map(hex);
        let mail = sig.sub(sub::SIGNER).and_then(mailbox);
        let mail = mail.map(|own| String::from_utf8_lossy(&own).into_owned());
        match &mail {
            Some(mail) => con.status(format!("NEWSIG {mail}")),
            None => con.status("NEWSIG"),
        }
        con.log(format_args!(
            "Signature made {}",
            con.long_time(sig.created.into())
        ));
        con.log(format_args!(
            "               using {} key {}",
            algorithm::name(sig.algorithm),
            by.as_ref().unwrap_or(&id)
        ));
        if let Some(mail) = &mail {
            let mail = quoted(mail.as_bytes());
            con.log(format_args!("               issuer \"{mail}\""));
        }
        let fails = |why: Failure| self.unchecked(sig, &why);
        if sig.class > 1 {
            match sig.class {
                0x10..=0x13 | 0x18 | 0x1f => {
                    let class = sig.class;
                    con.log(format_args!("invalid root packet for sigclass {class:02x}"));
                }
                0x20 => {
                    con.log("standalone revocation - use \"gpg --import\" to apply");
                    return fails(Failure::new("Unusable signature", 52));
                }
                _ => {}
            }
            return fails(crate::keyblock::Why::Class.failure());
        }
        let Some(signed) = signed else {
            return fails(Failure::general());
        };
        let Some(digest) = signed.digest(sig) else {
            con.log("WARNING: signature digest conflict in message");
            return fails(Failure::general());
        };
        if algorithm::counts(sig.algorithm).is_none() {
            return fails(crate::keyblock::Why::Algorithm.failure());
        }
        // The key, which must be allowed to sign.
        if let Some((block, at)) = self.signer(sig) {
            return self.by_key(sig, &digest, block, at);
        }
        if let Some((rings, trust)) = self.finds.and_then(|own| own.find(sig)) {
            let other = Checker {
                rings: &rings,
                trust: Some(&trust),
                signers: self.signers.clone(),
                kinds: self.kinds.clone(),
                finds: None,
                ..*self
            };
            if let Some((block, at)) = other.signer(sig) {
                return other.by_key(sig, &digest, block, at);
            }
        }
        self.rings.complain(con);
        fails(Failure::no_key())
    }
    /// Tell why nobody can say whether a signature is good. This does not make it a bad one.
    fn unchecked(&self, sig: &Signature, why: &Failure) -> bool {
        let con = self.con;
        let id = hex(&sig.signer_id());
        let by = sig.issuer().map(hex);
        con.status(format!(
            "ERRSIG {id} {} {} {:02x} {} {} {}",
            sig.algorithm,
            sig.hash.0,
            sig.class,
            sig.created,
            why.code & 0xffff,
            by.as_deref().unwrap_or("-")
        ));
        if why.code == 9 {
            con.status(format!("NO_PUBKEY {id}"));
        }
        con.set_failed();
        if why.code != 52 {
            con.log(format_args!("Can't check signature: {}", why.text));
        }
        true
    }
    fn by_key(&self, sig: &Signature, digest: &[u8], block: &Keyblock, at: usize) -> bool {
        let con = self.con;
        let id = hex(&sig.signer_id());
        let mail = sig.sub(sub::SIGNER).and_then(mailbox);
        let mail = mail.map(|own| String::from_utf8_lossy(&own).into_owned());
        let fails = |why: Failure| self.unchecked(sig, &why);
        let find = |own: &[u8]| self.rings.key(own);
        let able = |state: &State| match at.checked_sub(1) {
            None => {
                (state.primary.valid || self.rules.unsigned) && state.primary.usage & SIGNS != 0
            }
            Some(at) => {
                let own = &state.subkeys[at];
                let primary = state.primary.valid || self.rules.unsigned;
                primary && own.valid && own.usage & SIGNS != 0
            }
        };
        let quiet = Console::silent();
        let state = block.state(self.rules, &find, &quiet);
        if !able(&state) {
            let now = self.rules.now;
            let signs = |own: &KeyState| {
                own.valid && own.usage & SIGNS != 0 && own.revoked.is_none() && !own.is_expired(now)
            };
            let none = !block.subkeys.is_empty() && !state.subkeys.iter().any(signs);
            let answer = 1 + 2 * u8::from(none);
            self.look(block, answer);
            if sig.issuer().is_some() {
                self.look(block, answer);
            }
            return fails(Failure::no_key());
        }
        self.look(block, 0);
        let key = block.keys().nth(at).unwrap_or(&block.primary);
        if self.rules.weak.contains(&sig.hash) {
            reject(sig.hash, con);
            return fails(crate::keyblock::Why::Hash.failure());
        }
        if !times_fit(key, sig.created, self.rules, con) {
            return fails(crate::keyblock::Why::Time.failure());
        }
        let own = at
            .checked_sub(1)
            .map_or(&state.primary, |at| &state.subkeys[at]);
        // A subkey that never said that it belongs to the key could be somebody else's.
        if self.rules.crossed && at > 0 && own.cross != Cross::Good {
            let id = key.long_id();
            if own.cross == Cross::Bad {
                con.log(format_args!(
                    "WARNING: signing subkey {id} has an invalid cross-certification"
                ));
            } else {
                con.log(format_args!(
                    "WARNING: signing subkey {id} is not cross-certified"
                ));
                con.log(
                    "please see https://gnupg.org/faq/subkey-cross-certify.html for more information",
                );
            }
            return fails(Failure::general());
        }
        let ends = [state.primary.expires, own.expires];
        let ended = ends
            .into_iter()
            .flatten()
            .filter(|own| *own <= self.rules.now);
        let ended = ended.min();
        if let Some(at) = ended {
            con.status(format!("KEYEXPIRED {at}"));
        }
        let verdict = if sig.names_two() {
            con.log("the signature names two keys");
            Verdict::Bad
        } else {
            concluded(key, sig, digest, self.rules, con)
        };
        match verdict {
            Verdict::Good => {}
            Verdict::Bad => {
                let (name, state) = (block.name(&state), &state);
                self.renew();
                con.status_of(format!("BADSIG {id}"), &name);
                let place = state.main.or((!block.users.is_empty()).then_some(0));
                let trust = self.bracket(block, state, place);
                con.log(format_args!(
                    "BAD signature from \"{}\"{trust}",
                    quoted(&name)
                ));
                con.set_bad();
                return false;
            }
            Verdict::Unusable(why) => return fails(why.failure()),
        }
        self.good(sig, block, at, &state, ended, mail.as_deref());
        true
    }
    /// How far a name can be believed, in brackets behind it.
    fn bracket(&self, block: &Keyblock, state: &State, user: Option<usize>) -> String {
        let Some(trust) = self.trust.filter(|_| self.shows.validity) else {
            return String::new();
        };
        let own = match user {
            _ if state.primary.is_expired(self.rules.now) => "expired",
            Some(at) if state.users[at].is_valid() => word(trust.borrow().name(block, at)),
            _ => "uncertain",
        };
        format!(" [{own}]")
    }
    /// Look again at what others say of the keys, if this has to be.
    pub fn renew(&self) {
        let Some(trust) = self.trust else { return };
        let stale = trust.borrow().is_stale(self.rules.now);
        if !stale || !trust.borrow().builds() {
            return;
        }
        if !self.renews {
            self.con.info("the trustdb is old: --check-trustdb renews it");
            return;
        }
        self.con.info("checking the trustdb");
        self.find_out();
    }
    /// The same in any case. This run goes by what it finds out, whether the file has it or not.
    pub fn find_out(&self) {
        let Some(trust) = self.trust else { return };
        let mut trust = trust.borrow_mut();
        if let Err(e) = trust.check(self.rings, self.rules, self.con) {
            let shown = shown(trust.path.as_os_str().as_encoded_bytes());
            self.con
                .error(format_args!("error writing '{shown}': {}", e.text));
        }
    }
    /// Tell of a good signature, and of everything that takes something away from it.
    fn good(
        &self,
        sig: &Signature,
        block: &Keyblock,
        at: usize,
        state: &State,
        ended: Option<u64>,
        mail: Option<&str>,
    ) {
        let con = self.con;
        let day = crate::say::day(sig.created.into());
        con.status(format!("SIG_ID {} {day} {}", sig.number(), sig.created));
        self.renew();
        let key = block.keys().nth(at).unwrap_or(&block.primary);
        let own = at
            .checked_sub(1)
            .map_or(&state.primary, |at| &state.subkeys[at]);
        let old = sig.is_expired(self.rules.now);
        let revoked = state.primary.revoked.as_ref().or(own.revoked.as_ref());
        let status = match () {
            () if old => "EXPSIG",
            () if ended.is_some() => "EXPKEYSIG",
            () if revoked.is_some() => "REVKEYSIG",
            () => "GOODSIG",
        };
        let mut name = block.name(state);
        let place = state.main.or((!block.users.is_empty()).then_some(0));
        let first = format!(
            "{} signature from \"{}\"{}",
            if old { "Expired" } else { "Good" },
            quoted(&name),
            self.bracket(block, state, place)
        );
        if state.main.is_none() && self.trust.is_some() && !block.users.is_empty() {
            name = [b"[uncertain] ", &name[..]].concat();
        }
        con.status_of(format!("{status} {}", key.long_id()), &name);
        con.log(first);
        if !self.shows.primary_only && state.main.is_some() {
            for (at, user) in block.users.iter().enumerate() {
                let seen = state.users[at].is_valid() || self.shows.unusable;
                if Some(at) == state.main || !seen {
                    continue;
                }
                let trust = self.bracket(block, state, Some(at));
                con.log(format_args!(
                    "                aka \"{}\"{trust}",
                    quoted(&user.told())
                ));
            }
        }
        self.remarks(sig);
        let primary = block.primary.hex();
        con.status(format!(
            "VALIDSIG {} {day} {} {} {} 0 {} {} {:02X} {primary}",
            key.hex(),
            sig.created,
            sig.expires().unwrap_or(0),
            sig.version,
            sig.algorithm,
            sig.hash.0,
            sig.class
        ));
        self.asserted(&key.hex(), &primary, &key.kind());
        if self.trust.is_some() {
            self.trusted(block, at, state, ended.is_some(), mail);
        }
        if let Some(end) = sig.expires() {
            let word = if old { "expired" } else { "expires" };
            con.log(format_args!("Signature {word} {}", con.long_time(end)));
        }
        if con.verbose.get() > 0 {
            let kind = if sig.is_text() { "textmode" } else { "binary" };
            con.log(format_args!(
                "{kind} signature, digest algorithm {}, key algorithm {}",
                sig.hash.name(),
                key.kind()
            ));
        }
        // The owner of a key that was taken back does not stand for what it signed.
        if old || revoked.is_some() {
            con.set_bad();
        }
    }
    /// What the owner of the key had to say with the signature.
    fn remarks(&self, sig: &Signature) {
        let con = self.con;
        let shows = |on: bool, what: &str, url: &[u8]| {
            if on && self.trust.is_some() {
                con.log(format_args!("{what}: {}", quoted(url)));
                con.plain("");
            }
        };
        for own in sig.subs().filter(|own| own.kind == sub::POLICY) {
            shows(self.shows.policy, "Signature policy", own.body);
            con.status([b"POLICY_URL ", &percent(own.body, "%20")[..]].concat());
        }
        for own in sig.subs().filter(|own| own.kind == sub::KEYSERVER) {
            shows(self.shows.keyserver, "Preferred keyserver", own.body);
            let flags = if own.critical { 3 } else { 1 };
            let front = format!("SIG_SUBPACKET 24 {flags} {} ", own.body.len());
            con.status([front.as_bytes(), &percent(own.body, "%20")].concat());
        }
        if sig.has_short_notation() {
            return con.error("subpacket of type 20 too short");
        }
        // The last one comes first, as whoever reads the lines is used to.
        let all: Vec<_> = sig.notations().collect();
        for own in all.into_iter().rev() {
            let on = match own.name.contains(&b'@') {
                true => self.shows.others,
                false => self.shows.standard,
            };
            if on && self.trust.is_some() {
                let front = if own.critical {
                    "Critical signature"
                } else {
                    "Signature"
                };
                let value = match own.readable {
                    true => quoted(own.value),
                    false => format!("[ not human readable ({} bytes) ]", own.value.len()),
                };
                con.log(format_args!(
                    "{front} notation: {}={value}",
                    quoted(own.name)
                ));
            }
            con.status([b"NOTATION_NAME ", &percent(own.name, "%20")[..]].concat());
            con.status(format!(
                "NOTATION_FLAGS {} {}",
                u8::from(own.critical),
                u8::from(own.readable)
            ));
            // A long value takes several lines.
            for part in own.value.chunks(250) {
                con.status([b"NOTATION_DATA ", &percent(part, "%20")[..]].concat());
            }
        }
    }
    /// Whether the signer is one of those that must have signed.
    fn asserted(&self, key: &str, primary: &str, kind: &str) {
        let con = self.con;
        if !self.signers.is_empty() {
            let is = |own: &Vec<u8>| {
                own.eq_ignore_ascii_case(key.as_bytes())
                    || own.eq_ignore_ascii_case(primary.as_bytes())
            };
            if self.signers.iter().any(is) {
                con.status(format!("ASSERT_SIGNER {key}"));
                con.info(format_args!("asserted signer '{key}'"));
            } else {
                con.set_bad();
            }
        }
        if !self.kinds.is_empty() {
            let fits = self.kinds.iter().any(|own| is_kind(own, kind));
            let word = if fits { "asserted" } else { "denied" };
            con.status(format!(
                "ASSERT_PUBKEY_ALGO {key} {} {kind}",
                u8::from(fits)
            ));
            con.info(format_args!("{word} signer '{key}' with algo {kind}"));
            if !fits {
                con.set_bad();
            }
        }
    }
    /// Whether the key belongs to whom it says.
    fn trusted(&self, block: &Keyblock, at: usize, state: &State, ended: bool, mail: Option<&str>) {
        let (con, Some(trust)) = (self.con, self.trust) else {
            return;
        };
        // Of a key with several names, the one that the signer goes by counts.
        let named = |at: &usize| match mail {
            Some(mail) => mailbox(&block.users[*at].name).is_some_and(|own| own == mail.as_bytes()),
            None => true,
        };
        let names = (0..block.users.len()).filter(|at| state.users[*at].is_valid());
        let names = names.filter(named);
        let prints = || {
            let own = grouped(&block.primary.fingerprint);
            con.plain(format_args!("Primary key fingerprint: {own}"));
            if let Some(own) = at.checked_sub(1).and_then(|at| block.subkeys.get(at)) {
                let own = grouped(&own.key.fingerprint);
                con.plain(format_args!("     Subkey fingerprint: {own}"));
            }
        };
        let model = trust.borrow().model;
        if model == Model::Always {
            con.info("WARNING: Using untrusted key!");
            return;
        }
        if at > 0 {
            self.look(block, 0);
        }
        let own = at.checked_sub(1).map(|at| &state.subkeys[at]);
        let taken = state.primary.revoked.as_ref();
        let taken = taken.or_else(|| own.and_then(|own| own.revoked.as_ref()));
        if state.maybe_revoked && taken.is_none() {
            con.log("WARNING: this key might be revoked (revocation key not present)");
        }
        if let Some(back) = taken {
            con.status("KEYREVOKED");
            if state.primary.revoked.is_some() {
                con.log(match back.by_other {
                    true => "WARNING: This key has been revoked by its designated revoker!",
                    false => "WARNING: This key has been revoked by its owner!",
                });
                con.log("         This could mean that the signature is forged.");
            } else {
                con.log("WARNING: This subkey has been revoked by its owner!");
            }
            self.look(block, 0);
            if let Some((code, text)) = &back.reason {
                con.log(format_args!("reason for revocation: {}", reason(*code)));
                for line in text.split(|b| *b == b'\n').filter(|own| !own.is_empty()) {
                    con.log(format_args!("revocation comment: {}", shown(line)));
                }
            }
        }
        if ended && taken.is_none() {
            con.log("Note: This key has expired!");
            prints();
            return;
        }
        if let (Some(mail), None) = (mail, names.clone().next()) {
            let mail = quoted(mail.as_bytes());
            con.log(format_args!("issuer \"{mail}\" does not match any User ID"));
        }
        let level = match model {
            Model::Direct => trust.borrow().owner(&block.primary.fingerprint),
            _ => {
                let own = names.map(|at| trust.borrow().name(block, at));
                own.max().unwrap_or(level::UNKNOWN)
            }
        };
        let status = |word: &str| {
            let mail = mail.map(|own| format!(" {own}")).unwrap_or_default();
            con.status(format!("TRUST_{word} 0 {}{mail}", model.name()));
        };
        let subject = match mail {
            Some(_) => "The key's User ID",
            None => "This key",
        };
        match level {
            level::ULTIMATE => status("ULTIMATE"),
            level::FULL => status("FULLY"),
            level::MARGINAL => {
                status("MARGINAL");
                con.log(format_args!(
                    "WARNING: {subject} is not certified with sufficiently trusted signatures!"
                ));
                con.log("         It is not certain that the signature belongs to the owner.");
                prints();
            }
            level::NEVER => {
                status("NEVER");
                con.log("WARNING: We do NOT trust this key!");
                con.log("         The signature is probably a FORGERY.");
                con.set_bad();
                prints();
            }
            _ => {
                status("UNDEFINED");
                con.log(format_args!(
                    "WARNING: {subject} is not certified with a trusted signature!"
                ));
                con.log("         There is no indication that the signature belongs to the owner.");
                prints();
            }
        }
    }
}
/// Whether a kind of key is one that was asked for: a name, or a size with a comparison.
fn is_kind(wanted: &str, kind: &str) -> bool {
    let split = |own: &str| {
        let at = own.find(|c: char| c.is_ascii_digit()).unwrap_or(own.len());
        let size = own[at..].parse().unwrap_or(0_u32);
        (own[..at].to_ascii_lowercase(), size)
    };
    let signs = wanted.chars().take_while(|c| "<>=".contains(*c)).count();
    let (sign, name) = wanted.split_at(signs);
    let ((name, size), (own, has)) = (split(name), split(kind));
    name == own
        && match sign {
            ">=" => has >= size,
            "<=" => has <= size,
            ">" => has > size,
            "<" => has < size,
            _ => wanted[signs..].eq_ignore_ascii_case(kind) || size == 0,
        }
}
/// A text with the ends of lines that this system has.
fn plain_lines(raw: &[u8], held: &mut bool, to: &mut dyn Write) -> io::Result<()> {
    for part in raw.split_inclusive(|b| *b == b'\r') {
        if std::mem::take(held) && !part.starts_with(b"\n") {
            to.write_all(b"\r")?;
        }
        match part {
            [own @ .., b'\r'] => {
                to.write_all(own)?;
                *held = true;
            }
            own => to.write_all(own)?,
        }
    }
    Ok(())
}
