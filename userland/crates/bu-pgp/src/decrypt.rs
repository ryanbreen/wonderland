//! What is in an encrypted packet (RFC 9580, 5.7 and 5.13; for packet 20 the draft of LibrePGP,
//! 5.16), as a reader for the packets in it. Whether the data is as it was written is only known
//! at its end: whoever takes it before then has to look at the [`Outcome`].
use crate::{
    algorithm::Hash,
    armor::{Note, Notes},
    beside::Beside,
    cipher::{Cipher, Stretch},
    packet::Bytes,
    say::{Failure, Result},
    sealed::Sealed,
};
use bu_cipher::{ct_eq, modes::Run, ocb::Ocb};
use bu_hash::Digest;
use bu_secret::Secret;
use std::{
    io::{self, BufRead, Read},
    sync::{Arc, Mutex},
};

/// How the data ended.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum End {
    /// Nobody has seen the end yet.
    #[default]
    Open,
    Good,
    /// Somebody changed it.
    Changed,
    Cut,
    /// There is nothing in it that could tell.
    Unknown,
}
#[derive(Clone, Default)]
pub struct Outcome(Arc<Mutex<End>>);
impl Outcome {
    pub fn get(&self) -> End {
        self.0.lock().map_or(End::Changed, |own| *own)
    }
    /// The first one stays.
    fn set(&self, end: End) {
        if let Ok(mut own) = self.0.lock() {
            if *own == End::Open {
                *own = end;
            }
        }
    }
}
/// A key that may be the one of a message, and the cipher that it is for.
pub struct SessionKey {
    pub cipher: Cipher,
    pub key: Secret,
}
/// The kinds of packets with encrypted data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Packet 9, which has no protection at all.
    Plain,
    /// Packet 18, with a digest at its end.
    Digest,
    /// Packet 20, which tells for each part of it.
    Parts,
}
type Input = Box<dyn BufRead + Send>;
/// A reader, and how many bytes are in front of what it gives.
type Opened = Result<(Input, usize)>;

const PIECE: usize = 1 << 16;
/// The digest of packet 18, and the head of its packet.
const TAIL: usize = 22;

fn bad_key() -> Failure {
    Failure::new("Bad session key", 19)
}
/// Read until the buffer has so many bytes. False at the end of the input.
fn fill(from: &mut Input, to: &mut Vec<u8>, size: usize) -> io::Result<bool> {
    while to.len() < size {
        let own = match from.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            own => own?,
        };
        if own.is_empty() {
            return Ok(false);
        }
        let some = own.len().min(size - to.len());
        to.extend(&own[..some]);
        from.consume(some);
    }
    Ok(true)
}
/// Begin with the data behind the head of a packet. The first key that fits is taken.
pub fn open(
    from: Input,
    form: Form,
    keys: &[SessionKey],
    outcome: Outcome,
    notes: Notes,
) -> Opened {
    begun(from, form, keys, outcome, notes).map_err(|e| match &e.text[..] {
        "Unexpected end of file" => Failure::invalid_packet(),
        _ => e,
    })
}
fn begun(
    mut from: Input,
    form: Form,
    keys: &[SessionKey],
    outcome: Outcome,
    notes: Notes,
) -> Opened {
    if form == Form::Parts {
        return parts(from, keys, outcome, notes);
    }
    if form == Form::Digest {
        let mut version = Vec::new();
        fill(&mut from, &mut version, 1)?;
        match version.first() {
            Some(1) => {}
            Some(own) => {
                notes.add(Note::Error(format!(
                    "encrypted_mdc packet with unknown version {own}"
                )));
                return Err(Failure::new("Unknown version", 0));
            }
            None => return Err(Failure::invalid_packet()),
        }
    }
    let mut head = Vec::new();
    for own in keys {
        let block = own.cipher.block();
        fill(&mut from, &mut head, block + 2)?;
        if head.len() < block + 2 {
            return Err(Failure::invalid_packet());
        }
        let zeros = [0; 16];
        let Some(mut run) = own.cipher.stream(&own.key, &zeros[..block], false) else {
            continue;
        };
        let mut first = head[..block + 2].to_vec();
        run.run(&mut first);
        // The last two random bytes are there twice.
        if first[block - 2..block] != first[block..] {
            continue;
        }
        let digest = match form {
            Form::Digest => Hash::SHA1.start().map(Beside::new),
            _ => None,
        };
        let iv = match form {
            Form::Plain => &head[2..block + 2],
            _ => &zeros[..block],
        };
        let Some(run) = own.cipher.stream(&own.key, iv, false) else {
            continue;
        };
        let (skip, raw) = match form {
            // The feedback begins anew behind these bytes.
            Form::Plain => (0, head.split_off(block + 2)),
            _ => (block + 2, head),
        };
        let input = Feedback {
            from,
            run,
            digest,
            raw,
            plain: Vec::new(),
            at: 0,
            end: 0,
            skip,
            over: false,
            outcome,
        };
        let front = block + 2 + usize::from(form == Form::Digest);
        return Ok((Box::new(input), front));
    }
    Err(bad_key())
}
/// Data of a cipher with feedback.
struct Feedback {
    from: Input,
    run: Run,
    digest: Option<Beside>,
    /// Bytes that were read ahead.
    raw: Vec<u8>,
    plain: Vec<u8>,
    /// What of this was taken, and up to where it may be taken.
    at: usize,
    end: usize,
    /// The random bytes in front.
    skip: usize,
    over: bool,
    outcome: Outcome,
}
impl Feedback {
    fn more(&mut self) -> io::Result<()> {
        // What may be the digest waits until there is more behind it.
        let kept = self.plain.len() - self.end;
        self.plain.copy_within(self.end.., 0);
        self.plain.truncate(kept);
        (self.at, self.end) = (0, 0);
        self.plain.append(&mut self.raw);
        let full = match fill(&mut self.from, &mut self.plain, kept + PIECE) {
            Ok(own) => own,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                self.outcome.set(End::Cut);
                false
            }
            Err(e) => return Err(e),
        };
        self.over = !full;
        self.run.run(&mut self.plain[kept..]);
        let tail = if self.digest.is_some() { TAIL } else { 0 };
        let size = self.plain.len();
        if self.over && size < tail + self.skip {
            self.outcome.set(End::Cut);
            self.plain.clear();
            return Ok(());
        }
        self.end = size.saturating_sub(tail);
        if let Some(digest) = &mut self.digest {
            digest.update(&self.plain[..self.end]);
        }
        self.at = std::mem::take(&mut self.skip);
        if self.over {
            let end = match self.digest.take() {
                None => End::Unknown,
                Some(mut digest) => {
                    let (head, own) = self.plain[self.end..].split_at(2);
                    digest.update(head);
                    match head == [0xd3, 0x14] && ct_eq(&Box::new(digest).finish(), own) {
                        true => End::Good,
                        false => End::Changed,
                    }
                }
            };
            self.outcome.set(end);
        }
        Ok(())
    }
}
impl BufRead for Feedback {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.at == self.end && !self.over {
            self.more()?;
        }
        Ok(&self.plain[self.at..self.end])
    }
    fn consume(&mut self, size: usize) {
        self.at += size;
    }
}
impl Read for Feedback {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        crate::packet::copied(self, to)
    }
}
impl Drop for Feedback {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.plain);
    }
}

/// What the tag of each part covers, the number of the part last.
pub(crate) fn about(tag: u8, cipher: Cipher, size: u8, part: u64) -> [u8; 13] {
    let mut own = [tag, 1, cipher.0, 2, size, 0, 0, 0, 0, 0, 0, 0, 0];
    own[5..].copy_from_slice(&part.to_be_bytes());
    own
}
pub(crate) fn nonce(first: &[u8; 15], part: u64) -> [u8; 15] {
    let mut own = *first;
    let number = own[7..].iter_mut().zip(part.to_be_bytes());
    number.for_each(|(a, b)| *a ^= b);
    own
}
fn parts(mut from: Input, keys: &[SessionKey], outcome: Outcome, notes: Notes) -> Opened {
    let mut head = Vec::new();
    if !fill(&mut from, &mut head, 4)? {
        return Err(Failure::invalid_packet());
    }
    let [version, cipher, mode, size] = [0, 1, 2, 3].map(|at| head[at]);
    if version != 1 {
        notes.add(Note::Error(format!(
            "encrypted_aead packet with unknown version {version}"
        )));
        return Err(Failure::new("Unknown version", 0));
    }
    let cipher = Cipher(cipher);
    if mode != 2 {
        notes.add(Note::Log(format!("unsupported AEAD algo {mode}")));
        return Err(Failure::new("Invalid cipher mode", 71));
    }
    // No program may write larger ones, and each has to be in memory as a whole.
    if size > 16 {
        return Err(Failure::new("Invalid packet size", 0));
    }
    let mut iv = Vec::new();
    if !fill(&mut from, &mut iv, 15)? {
        return Err(Failure::invalid_packet());
    }
    let own = keys.iter().filter(|own| own.cipher == cipher);
    let Some(core) = own.filter_map(|own| cipher.ocb(&own.key)).next() else {
        return Err(bad_key());
    };
    let input = Parts {
        from,
        core,
        cipher,
        size,
        first: std::array::from_fn(|at| iv[at]),
        part: 0,
        total: 0,
        data: Vec::new(),
        at: 0,
        end: 0,
        over: false,
        outcome,
    };
    Ok((Box::new(input), 19))
}
/// Data in parts, each with a tag of its own. None is given out before its tag was looked at.
struct Parts {
    from: Input,
    core: Ocb,
    cipher: Cipher,
    size: u8,
    first: [u8; 15],
    part: u64,
    total: u64,
    /// A part, its tag, and the 16 bytes behind that: the last tag, or more.
    data: Vec<u8>,
    at: usize,
    end: usize,
    over: bool,
    outcome: Outcome,
}
impl Parts {
    fn stop(&mut self, end: End) {
        self.outcome.set(end);
        self.over = true;
        (self.at, self.end) = (0, 0);
    }
    fn more(&mut self) -> io::Result<()> {
        let kept = self.data.len().min(16);
        let whole = 1usize << (self.size + 6);
        if self.end > 0 {
            self.data.copy_within(self.end + 16.., 0);
            self.data.truncate(kept);
        }
        (self.at, self.end) = (0, 0);
        match fill(&mut self.from, &mut self.data, whole + 32) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                self.stop(End::Cut);
                return Ok(());
            }
            own => own?,
        };
        let about = about(0xd4, self.cipher, self.size, self.part);
        let nonce = nonce(&self.first, self.part);
        if self.data.len() == 16 {
            let about = [&about[..], &self.total.to_be_bytes()].concat();
            let good = self.core.open(&nonce, &about, &mut [], &self.data);
            self.stop(if good { End::Good } else { End::Changed });
            return Ok(());
        }
        if self.data.len() <= 32 {
            self.stop(End::Cut);
            return Ok(());
        }
        let size = self.data.len() - 32;
        let (data, tag) = self.data.split_at_mut(size);
        if !self.core.open(&nonce, &about, data, &tag[..16]) {
            // What was cut within a part looks the same.
            self.stop(End::Changed);
            bu_sys::wipe(&mut self.data);
            return Ok(());
        }
        self.part += 1;
        self.total += size as u64;
        self.end = size;
        Ok(())
    }
}
impl BufRead for Parts {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.at == self.end && !self.over {
            self.more()?;
        }
        Ok(&self.data[self.at..self.end])
    }
    fn consume(&mut self, size: usize) {
        self.at += size;
    }
}
impl Read for Parts {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        crate::packet::copied(self, to)
    }
}
impl Drop for Parts {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.data);
    }
}

/// What only the user has.
pub trait Secrets {
    /// The passphrase of a message. None where there is none to be had, which is told already. The
    /// salt is one that no other message has.
    fn passphrase(&self, salt: [u8; 8]) -> Result<Option<Secret>>;
    /// The one that came was not the right one.
    fn was_wrong(&self, _salt: [u8; 8]) {}
    /// Whether data count that nothing protects from changes.
    fn takes_unprotected(&self) -> bool;
    /// Look for a private key that opens one of these packets. An error ends the program.
    fn search(&self, to: &[Sealed]) -> Result<Search>;
    /// The key that somebody named, so that no packet has to have it.
    fn given(&self) -> Option<SessionKey>;
    /// Whether the key of a message is told.
    fn shows_key(&self) -> bool;
    /// Whether nothing is decrypted.
    fn only_lists(&self) -> bool;
}
/// What came of a search: the key and the place of the packet that had it, or why there is none.
pub type Search = std::result::Result<(SessionKey, usize), Failure>;
/// A packet that says how a passphrase becomes the key of a message (RFC 9580, 5.3; for version 5
/// the draft of LibrePGP).
#[derive(Debug, PartialEq)]
pub struct Locked {
    version: u8,
    pub cipher: Cipher,
    pub mode: u8,
    pub stretch: Stretch,
    /// The key of the message, encrypted with that of the passphrase. Without it, the two are one.
    own: Vec<u8>,
}
impl Locked {
    pub fn read(raw: &[u8]) -> std::result::Result<Self, String> {
        let short = || String::from("packet(3) too short");
        let mut own = Bytes(raw);
        let version = own.byte().ok_or_else(short)?;
        if !matches!(version, 4 | 5) {
            return Err(format!("packet(3) with unknown version {version}"));
        }
        let cipher = Cipher(own.byte().ok_or_else(short)?);
        let mode = match version {
            5 => own.byte().ok_or_else(short)?,
            _ => 0,
        };
        let stretch = Stretch::read(&mut own)?;
        // No key is longer.
        if own.0.len() > 100 || version == 5 && own.0.len() < 15 + 16 {
            return Err("packet(3) too short or too long".into());
        }
        Ok(Self {
            version,
            cipher,
            mode,
            stretch,
            own: own.0.to_vec(),
        })
    }
    /// Whether it has the key of the message in it.
    pub fn has_key(&self) -> bool {
        !self.own.is_empty()
    }
    /// The key that a passphrase gives. One that is not in the packet may be wrong.
    pub fn open(&self, passphrase: &[u8]) -> Result<SessionKey> {
        let size = self.cipher.key().ok_or_else(no_cipher)?;
        let key = self.stretch.key(passphrase, size);
        let key = key.ok_or_else(|| Failure::new("Invalid digest algorithm", 5))?;
        let sum = || Failure::new("Checksum error", 10);
        if self.version == 5 {
            if self.mode != 2 {
                return Err(Failure::new("Invalid cipher mode", 71));
            }
            let (nonce, rest) = self.own.split_at(15);
            let (own, tag) = rest.split_at(rest.len() - 16);
            let mut own = Secret(own.to_vec());
            let core = self.cipher.ocb(&key).ok_or_else(no_cipher)?;
            let about = [0xc3, 5, self.cipher.0, self.mode];
            return match core.open(nonce, &about, &mut own.0, tag) {
                true => Ok(SessionKey {
                    cipher: self.cipher,
                    key: own,
                }),
                false => Err(sum()),
            };
        }
        if self.own.is_empty() {
            return Ok(SessionKey {
                cipher: self.cipher,
                key,
            });
        }
        let mut own = Secret(self.own.clone());
        let zeros = [0; 16];
        let run = self
            .cipher
            .stream(&key, &zeros[..self.cipher.block()], false);
        run.ok_or_else(no_cipher)?.run(&mut own.0);
        let cipher = Cipher(own[0]);
        if cipher.key() != Some(own.len() - 1) {
            return Err(sum());
        }
        let key = Secret(own[1..].to_vec());
        Ok(SessionKey { cipher, key })
    }
    /// The packet for a passphrase, which locks a key where there is one. With `parts`, the key is
    /// a new one for data in parts.
    pub fn write(
        cipher: Cipher,
        stretch: &Stretch,
        passphrase: &[u8],
        key: Option<&SessionKey>,
        parts: bool,
        out: &mut Vec<u8>,
    ) -> Result<SessionKey> {
        let size = cipher.key().ok_or_else(no_cipher)?;
        let own = stretch.key(passphrase, size);
        let own = own.ok_or_else(|| Failure::new("Invalid digest algorithm", 5))?;
        let mut body = vec![if parts { 5 } else { 4 }, cipher.0];
        if parts {
            body.push(2);
        }
        stretch.write(&mut body);
        let key = match key {
            Some(key) => SessionKey {
                cipher: key.cipher,
                key: Secret(key.key.to_vec()),
            },
            None if parts => SessionKey::random(cipher)?,
            None => {
                crate::packet::written(crate::packet::tag::PASSPHRASE, &body, out);
                return Ok(SessionKey { cipher, key: own });
            }
        };
        if parts {
            let nonce: [u8; 15] = bu_cipher::random()?;
            let mut data = key.key.to_vec();
            let core = cipher.ocb(&own).ok_or_else(no_cipher)?;
            let tag = core.seal(&nonce, &[0xc3, 5, cipher.0, 2], &mut data);
            body.extend(nonce);
            body.extend(data);
            body.extend(tag);
        } else {
            // The salt is new each time, and so is this key: no other text has it.
            let mut data = vec![key.cipher.0];
            data.extend(&*key.key);
            let zeros = [0; 16];
            let run = cipher.stream(&own, &zeros[..cipher.block()], true);
            run.ok_or_else(no_cipher)?.run(&mut data);
            body.extend(data);
        }
        crate::packet::written(crate::packet::tag::PASSPHRASE, &body, out);
        Ok(key)
    }
}
impl SessionKey {
    pub fn random(cipher: Cipher) -> Result<Self> {
        let size = cipher.key().ok_or_else(no_cipher)?;
        let mut all: [u8; 32] = bu_cipher::random()?;
        let key = Secret(all[..size].to_vec());
        bu_sys::wipe(&mut all);
        Ok(Self { cipher, key })
    }
}
fn no_cipher() -> Failure {
    Failure::new("Invalid cipher algorithm", 12)
}
