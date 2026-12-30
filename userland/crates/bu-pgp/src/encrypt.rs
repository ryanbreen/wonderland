//! How a message is written: data in a literal packet, in a compressed one, in an encrypted one,
//! and in armor. Each of these is a [`Target`] that writes into the next one, and none of them is
//! whole before it is told so.
use crate::{
    algorithm::Hash,
    armor::Writer,
    beside::Beside,
    cipher::Cipher,
    decrypt::{about, nonce, SessionKey},
    files::Target,
    packet::{tag, Literal},
    pipe::{pipe, Giver, Taker},
    say::{Failure, Result},
};
use bu_cipher::{modes::Run, ocb::Ocb};
use bu_hash::Digest;
use std::{
    io::{self, Read, Write},
    num::NonZero,
    thread::{self, JoinHandle},
};

type Below = Box<dyn Target>;
const PIECE: usize = 1 << 16;
/// How much is encrypted at once.
const MUCH: usize = 1 << 19;

/// Armor around all that is written.
pub struct Armored {
    writer: Option<Writer>,
    out: Vec<u8>,
    below: Below,
}
impl Armored {
    pub fn new(kind: &'static str, headers: &[String], below: Below) -> Self {
        let mut out = Vec::new();
        let writer = Some(Writer::new(kind, headers, &mut out));
        Self { writer, out, below }
    }
    fn pass(&mut self) -> io::Result<()> {
        self.below.write_all(&self.out)?;
        self.out.clear();
        Ok(())
    }
}
impl Write for Armored {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        if let Some(own) = &mut self.writer {
            own.add(raw, &mut self.out);
        }
        self.pass()?;
        Ok(raw.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.below.flush()
    }
}
impl Target for Armored {
    fn finish(&mut self) -> io::Result<()> {
        if let Some(own) = self.writer.take() {
            own.finish(&mut self.out);
        }
        self.pass()?;
        self.below.finish()
    }
}

/// A packet whose length is not known when it begins: it goes out in parts, or as a whole where it
/// is small.
struct Packet {
    tag: u8,
    begun: bool,
    held: Vec<u8>,
    below: Below,
}
impl Packet {
    fn new(tag: u8, below: Below) -> Self {
        Self {
            tag,
            begun: false,
            held: Vec::with_capacity(PIECE),
            below,
        }
    }
    fn head(&mut self) -> io::Result<()> {
        match std::mem::replace(&mut self.begun, true) {
            true => Ok(()),
            false => self.below.write_all(&[0xc0 | self.tag]),
        }
    }
}
impl Write for Packet {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        // The last part is one with a length of its own, so a full one waits for what follows.
        if self.held.is_empty() && raw.len() > PIECE {
            self.head()?;
            self.below
                .write_all(&[0xe0 | PIECE.trailing_zeros() as u8])?;
            self.below.write_all(&raw[..PIECE])?;
            return Ok(PIECE);
        }
        if self.held.len() == PIECE && !raw.is_empty() {
            self.head()?;
            self.below
                .write_all(&[0xe0 | PIECE.trailing_zeros() as u8])?;
            self.below.write_all(&self.held)?;
            self.held.clear();
        }
        let size = raw.len().min(PIECE - self.held.len());
        self.held.extend(&raw[..size]);
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.below.flush()
    }
}
impl Packet {
    /// Write its last part.
    fn close(&mut self) -> io::Result<()> {
        self.head()?;
        let size = self.held.len();
        let mut head = Vec::new();
        match size {
            0..=191 => head.push(size as u8),
            192..=8383 => head.extend([((size - 192) >> 8) as u8 + 192, (size - 192) as u8]),
            _ => {
                head.push(255);
                head.extend((size as u32).to_be_bytes());
            }
        }
        self.below.write_all(&head)?;
        self.below.write_all(&self.held)
    }
}
impl Target for Packet {
    fn finish(&mut self) -> io::Result<()> {
        self.close()?;
        self.below.finish()
    }
}

fn no_cipher() -> Failure {
    Failure::new("Invalid cipher algorithm", 12)
}
/// What encrypts for a session key. The random bytes in front are new each time.
pub fn encrypted(own: &SessionKey, form: Form, below: Below) -> Result<Below> {
    Ok(match form {
        Form::Digest => Box::new(Feedback::new(own, Packet::new(tag::PROTECTED, below))?),
        Form::Parts(size) => Box::new(Parts::new(own, size, Packet::new(tag::AEAD, below))?),
    })
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Packet 18.
    Digest,
    /// Packet 20, with the size of its parts as it stands there.
    Parts(u8),
}
/// Data for a cipher with feedback, with a digest behind it.
struct Feedback {
    run: Run,
    digest: Option<Beside>,
    held: Vec<u8>,
    below: Packet,
}
impl Feedback {
    fn new(own: &SessionKey, mut below: Packet) -> Result<Self> {
        let block = own.cipher.block();
        let run = own.cipher.stream(&own.key, &[0; 16][..block], true);
        let mut digest = Hash::SHA1.start().map(Beside::new);
        let mut held = Vec::with_capacity(PIECE);
        held.extend(&bu_cipher::random::<16>()?[..block]);
        held.extend_from_within(block - 2..);
        if let Some(own) = &mut digest {
            own.update(&held);
        }
        below.write_all(&[1])?;
        Ok(Self {
            run: run.ok_or_else(no_cipher)?,
            digest,
            held,
            below,
        })
    }
    fn pass(&mut self) -> io::Result<()> {
        self.run.run(&mut self.held);
        self.below.write_all(&self.held)?;
        self.held.clear();
        Ok(())
    }
}
impl Write for Feedback {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        if self.held.len() == MUCH {
            self.pass()?;
        }
        let size = raw.len().min(MUCH - self.held.len());
        self.held.extend(&raw[..size]);
        if let Some(own) = &mut self.digest {
            own.update(&raw[..size]);
        }
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.below.flush()
    }
}
impl Target for Feedback {
    fn finish(&mut self) -> io::Result<()> {
        let digest = self.digest.take();
        let mut digest = digest.ok_or(io::ErrorKind::InvalidInput)?;
        self.write_all(&[0xd3, 0x14])?;
        digest.update(&[0xd3, 0x14]);
        self.write_all(&Box::new(digest).finish())?;
        self.pass()?;
        self.below.finish()
    }
}
impl Drop for Feedback {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.held);
    }
}
/// Data in parts, each with a tag.
struct Parts {
    core: Ocb,
    cipher: Cipher,
    size: u8,
    first: [u8; 15],
    part: u64,
    total: u64,
    held: Vec<u8>,
    below: Packet,
}
impl Parts {
    fn new(own: &SessionKey, size: u8, mut below: Packet) -> Result<Self> {
        let first = bu_cipher::random()?;
        let core = own.cipher.ocb(&own.key).ok_or_else(no_cipher)?;
        below.write_all(&[1, own.cipher.0, 2, size])?;
        below.write_all(&first)?;
        Ok(Self {
            core,
            cipher: own.cipher,
            size,
            first,
            part: 0,
            total: 0,
            held: Vec::new(),
            below,
        })
    }
    fn pass(&mut self) -> io::Result<()> {
        let about = about(0xd4, self.cipher, self.size, self.part);
        let tag = self
            .core
            .seal(&nonce(&self.first, self.part), &about, &mut self.held);
        self.below.write_all(&self.held)?;
        self.below.write_all(&tag)?;
        self.part += 1;
        self.total += self.held.len() as u64;
        self.held.clear();
        Ok(())
    }
}
impl Write for Parts {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        let whole = 1 << (self.size + 6);
        if self.held.len() == whole {
            self.pass()?;
        }
        let size = raw.len().min(whole - self.held.len());
        self.held.extend(&raw[..size]);
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.below.flush()
    }
}
impl Target for Parts {
    fn finish(&mut self) -> io::Result<()> {
        if !self.held.is_empty() {
            self.pass()?;
        }
        let about = about(0xd4, self.cipher, self.size, self.part);
        let about = [&about[..], &self.total.to_be_bytes()].concat();
        let nonce = nonce(&self.first, self.part);
        let tag = self.core.seal(&nonce, &about, &mut []);
        self.below.write_all(&tag)?;
        self.below.finish()
    }
}
impl Drop for Parts {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.held);
    }
}

/// How large the pieces are that are packed each by itself, and what each may look back to.
const PACKED: usize = 1 << 20;
const WINDOW: usize = 1 << 15;
/// How many are packed at once at the most.
const THREADS: usize = 8;
/// Data for a compressed packet, or for the next target as they are, which another thread takes on.
pub struct Packed {
    to: Option<Giver>,
    work: Option<JoinHandle<io::Result<Below>>>,
    piece: Vec<u8>,
}
impl Packed {
    /// The algorithm by its number, 0 for none, and a level from 1 to 9.
    pub fn new(algorithm: u8, level: u8, mut below: Below) -> io::Result<Self> {
        // The other thread keeps as many as it packs at once, and one more.
        let (mut to, from) = pipe(2 * THREADS + 2, PACKED);
        let piece = to.piece();
        let work = move || {
            if algorithm > 0 {
                // A packet that goes on to the end of the input.
                below.write_all(&[0x80 | tag::COMPRESSED << 2 | 3, algorithm])?;
            }
            match algorithm {
                0 => {
                    while let Some(own) = from.take() {
                        let own = own?;
                        below.write_all(&own)?;
                        from.done(own);
                    }
                }
                3 => {
                    let pieces = Pieces {
                        from,
                        piece: Vec::new(),
                        at: 0,
                    };
                    bu_bzip2::encode(pieces, &mut below, level)?;
                }
                own => deflate(&from, own == 2, level, &mut *below)?,
            }
            Ok(below)
        };
        Ok(Self {
            to: Some(to),
            work: Some(thread::Builder::new().spawn(work)?),
            piece,
        })
    }
    fn pass(&mut self) -> io::Result<()> {
        let piece = std::mem::take(&mut self.piece);
        if let Some(to) = &mut self.to {
            if to.give(Ok(piece)) {
                self.piece = to.piece();
                return Ok(());
            }
        }
        // The other thread knows why.
        self.end().map(drop)
    }
    fn end(&mut self) -> io::Result<Below> {
        self.to = None;
        let gone = || io::Error::other("a thread ended too soon");
        let own = self.work.take().ok_or_else(gone)?;
        own.join().map_err(|_| gone())?
    }
}
impl Write for Packed {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        if self.piece.len() == PACKED {
            self.pass()?;
        }
        let size = raw.len().min(PACKED - self.piece.len());
        self.piece.extend(&raw[..size]);
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Target for Packed {
    fn finish(&mut self) -> io::Result<()> {
        self.pass()?;
        self.end()?.finish()
    }
}
impl Drop for Packed {
    fn drop(&mut self) {
        // What is not whole ends here, and its file goes with it.
        self.to = None;
        if let Some(own) = self.work.take() {
            let _ = own.join();
        }
    }
}
/// The pieces of the other thread as one input.
struct Pieces {
    from: Taker,
    piece: Vec<u8>,
    at: usize,
}
impl Read for Pieces {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        while self.at == self.piece.len() {
            let Some(next) = self.from.take() else {
                return Ok(0);
            };
            let old = std::mem::replace(&mut self.piece, next?);
            self.from.done(old);
            self.at = 0;
        }
        let own = &self.piece[self.at..];
        let size = own.len().min(to.len());
        to[..size].copy_from_slice(&own[..size]);
        self.at += size;
        Ok(size)
    }
}
/// Deflate (RFC 1951) or its form with a head and a sum (RFC 1950), with a thread for each piece.
/// A piece looks back into the one before it, so that this costs no size.
fn deflate(from: &Taker, sum: bool, level: u8, to: &mut dyn Target) -> io::Result<()> {
    let many = thread::available_parallelism()
        .map_or(1, NonZero::get)
        .min(THREADS);
    let mut before = Vec::new();
    let mut adler = 1;
    let mut first = from.take().transpose()?;
    if let Some(own) = first.take_if(|own| own.len() < PACKED) {
        // All that there is.
        let form = if sum {
            bu_flate::Format::Zlib
        } else {
            bu_flate::Format::Raw
        };
        let mut to = io::BufWriter::new(to);
        bu_flate::encode(&mut &own[..], &mut to, form, level, None, 0)?;
        return to.flush();
    }
    if sum {
        to.write_all(&[0x78, 0x9c])?;
    }
    loop {
        let next = match first.take() {
            None => from.take().transpose()?,
            own => own,
        };
        let Some(first) = next else { break };
        let mut all = vec![first];
        // What is not there yet is not waited for, unless there is more than one piece of it.
        while all.len() < many && all[0].len() == PACKED {
            match from.take() {
                Some(next) => all.push(next?),
                None => break,
            }
        }
        let pack = |at: usize| {
            let old = if at == 0 { &before } else { &all[at - 1] };
            let mut own = bu_flate::Packer::at_level(level);
            own.learn(&old[old.len().saturating_sub(WINDOW)..])?;
            own.pack(&all[at])
        };
        let packed: Vec<io::Result<Vec<u8>>> = thread::scope(|scope| {
            let more: Vec<_> = (1..all.len())
                .map(|at| scope.spawn(move || pack(at)))
                .collect();
            let first = pack(0);
            let gone = || io::Error::other("a thread ended too soon");
            let more = more
                .into_iter()
                .map(|own| own.join().unwrap_or_else(|_| Err(gone())));
            [first].into_iter().chain(more).collect()
        });
        for own in packed {
            to.write_all(&own?)?;
        }
        if sum {
            adler = all.iter().fold(adler, |sum, own| bu_crc::adler32(sum, own));
        }
        let last = all.pop().unwrap_or_default();
        from.done(std::mem::replace(&mut before, last));
        all.into_iter().for_each(|own| from.done(own));
    }
    // The last block, which is empty.
    to.write_all(&[1, 0, 0, 0xff, 0xff])?;
    if sum {
        to.write_all(&adler.to_be_bytes())?;
    }
    Ok(())
}

/// The data themselves with their name and time. Whoever knows how many there are has to write as
/// many.
pub struct Data(Kind);
enum Kind {
    Known(Below, u64),
    Parts(Packet),
}
impl Data {
    pub fn new(own: &Literal, size: Option<u64>, mut below: Below) -> io::Result<Self> {
        let mut head = vec![own.mode, own.name.len() as u8];
        head.extend(&own.name);
        head.extend(own.time.to_be_bytes());
        let whole = size.and_then(|own| u32::try_from(own + head.len() as u64).ok());
        let Some(whole) = whole else {
            let mut own = Packet::new(tag::LITERAL, below);
            own.write_all(&head)?;
            return Ok(Self(Kind::Parts(own)));
        };
        let first = 0x80 | tag::LITERAL << 2;
        match whole {
            0..=0xff => below.write_all(&[first, whole as u8])?,
            0x100..=0xffff => {
                below.write_all(&[first | 1])?;
                below.write_all(&(whole as u16).to_be_bytes())?;
            }
            _ => {
                below.write_all(&[first | 2])?;
                below.write_all(&whole.to_be_bytes())?;
            }
        }
        below.write_all(&head)?;
        Ok(Self(Kind::Known(below, size.unwrap_or(0))))
    }
    pub fn write_all(&mut self, raw: &[u8]) -> io::Result<()> {
        match &mut self.0 {
            Kind::Known(to, left) => {
                let after = left.checked_sub(raw.len() as u64);
                *left = after.ok_or_else(changed)?;
                to.write_all(raw)
            }
            Kind::Parts(to) => to.write_all(raw),
        }
    }
    /// What the data went to, for what stands behind them.
    pub fn end(self) -> io::Result<Below> {
        match self.0 {
            Kind::Known(to, 0) => Ok(to),
            Kind::Known(..) => Err(changed()),
            Kind::Parts(mut to) => {
                to.close()?;
                Ok(to.below)
            }
        }
    }
}
fn changed() -> io::Error {
    Failure::new("the file changed while it was read", 0).into()
}
