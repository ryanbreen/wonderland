//! The Kerberos mechanism of GSS-API (RFC 4121): the first token of a client, the proof
//! that the server answers with, its signature of a text, and the texts that both sides
//! send in tokens after that.
use crate::{
    crypt::Key,
    der::{value, APPLICATION},
    failed,
    message::{self, usage, Claim, Moment, Proof},
    Error, Ticket,
};

/// The object identifier of the mechanism, 1.2.840.113554.1.2.2, with its tag.
pub const MECHANISM: [u8; 11] = [6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x12, 1, 2, 2];
const OPEN: [u8; 2] = [1, 0];
const PROVE: [u8; 2] = [2, 0];
pub(crate) const FAULT: [u8; 2] = [3, 0];
/// The type of the checksum that carries the flags.
pub(crate) const FLAGS_SUM: u32 = 0x8003;
/// What the client wants (RFC 4121 section 4.1.1.1).
pub(crate) mod wish {
    pub const GIVE: u32 = 1;
    pub const MUTUAL: u32 = 2;
    pub const REPLAY: u32 = 4;
    pub const SECRET: u32 = 16;
    pub const WHOLE: u32 = 32;
}
/// The server has to prove itself too.
pub(crate) const MUTUAL: u32 = 1 << 29;

/// The flags of a token (RFC 4121 section 4.2.2).
const BY_SERVER: u8 = 1;
const HIDDEN: u8 = 2;
const SERVER_KEY: u8 = 4;
/// The start of a token with a signature, and of one with a text.
const SIGNED: [u8; 2] = [4, 4];
const WRAPPED: [u8; 2] = [5, 4];
const HEAD: usize = 16;

/// A token with the frame of RFC 2743 section 3.1.
pub(crate) fn frame(kind: [u8; 2], inside: &[u8]) -> Vec<u8> {
    value(APPLICATION, &[&MECHANISM, &kind, inside])
}
/// What is in the frame of a token of this kind.
pub(crate) fn unframe(token: &[u8], kind: [u8; 2]) -> Option<&[u8]> {
    let mut der = bu_cipher::der::Der(token);
    let inside = der.read(APPLICATION)?.strip_prefix(&MECHANISM)?;
    inside.strip_prefix(&kind)
}
/// The digest of a channel binding (RFC 4121 section 4.1.1.2), which knows no addresses.
pub(crate) fn bound(binding: &[u8]) -> Vec<u8> {
    if binding.is_empty() {
        return vec![0; 16];
    }
    let size = (binding.len() as u32).to_le_bytes();
    bu_mac::digest("md5", &[&[0; 16], &size, binding])
}

/// A context with a server.
pub struct Context {
    session: Key,
    own: Key,
    time: Moment,
    proof: Option<Proof>,
    /// Whether this is the server's side.
    serves: bool,
    /// The number of the next token that goes out, and of the next that comes in. Without a
    /// proof, the first one tells where the server starts.
    next: u64,
    due: Option<u64>,
    /// Whether the ticket has a given name, and the one that was asked for.
    pub(crate) exact: bool,
}

impl Context {
    /// Whether the ticket is for the service and the host that were asked for, by these names, and the
    /// name of the host is a given one. A realm can give a ticket for a server that it knows by another
    /// name.
    pub fn is_exact(&self) -> bool {
        self.exact
    }
    /// `mutual` asks the server for a proof at once. Without it, the first token with a text
    /// of the server is one.
    pub(crate) fn new(
        ticket: &Ticket,
        gift: Option<&Ticket>,
        binding: &[u8],
        time: Moment,
        mutual: bool,
    ) -> Result<(Self, Vec<u8>), Error> {
        let session = ticket.session()?;
        let mut flags = wish::REPLAY | wish::SECRET | wish::WHOLE;
        if mutual {
            flags |= wish::MUTUAL;
        }
        let mut more = Vec::new();
        if let Some(gift) = gift {
            flags |= wish::GIVE;
            let gift = message::give(gift, &session, time)?;
            let Ok(size) = u16::try_from(gift.len()) else {
                return failed("the ticket to hand on is too long");
            };
            // The option, its size, and the message.
            more.extend(1u16.to_le_bytes());
            more.extend(size.to_le_bytes());
            more.extend(gift);
        }
        let size = 16u32.to_le_bytes();
        let sum = [&size[..], &bound(binding), &flags.to_le_bytes(), &more].concat();
        let own = Key::random(session.kind())?;
        // Room to count up, for programs that take the number for one with a sign.
        let number = u32::from_be_bytes(bu_cipher::random()?) >> 2;
        let claim = Claim {
            sum: (FLAGS_SUM, &sum),
            own: &own,
            number,
            time,
        };
        let options = if mutual { MUTUAL } else { 0 };
        let shown = message::show(ticket, &claim, usage::AUTHENTICATOR, options)?;
        let context = Self {
            session,
            own,
            time,
            proof: None,
            serves: false,
            next: number.into(),
            due: None,
            exact: false,
        };
        Ok((context, frame(OPEN, &shown)))
    }
    /// Check the server's answer to the first token.
    pub fn finish(&mut self, token: &[u8]) -> Result<(), Error> {
        if let Some(fault) = unframe(token, FAULT).and_then(message::Fault::read) {
            return failed(fault.says(&crate::Principal::default()));
        }
        let proof = unframe(token, PROVE).and_then(|inside| message::proof(inside, &self.session));
        match proof.filter(|proof| proof.time == self.time) {
            Some(proof) => {
                self.due = Some(proof.number.into());
                self.proof = Some(proof);
                Ok(())
            }
            None => failed("the server did not prove that it knows the ticket's key"),
        }
    }
    /// Check the server's signature of a text that both have.
    pub(crate) fn signed(&self, text: &[u8], token: &[u8]) -> bool {
        self.proof.is_some() && bu_mac::same(token, &self.sign(text))
    }
    /// The server's first signature (RFC 4121 section 4.2.6.1).
    pub(crate) fn sign(&self, text: &[u8]) -> Vec<u8> {
        let number = self.proof.as_ref().map_or(0, |proof| proof.number);
        self.mark(text, true, number.into())
    }
    /// A signature of the server or of the client, with its number.
    fn mark(&self, text: &[u8], server: bool, number: u64) -> Vec<u8> {
        let (by, usage) = if server { (BY_SERVER, 23) } else { (0, 25) };
        let (key, chosen) = self.key();
        let head = [
            &SIGNED[..],
            &[by | chosen, 0xff, 0xff, 0xff, 0xff, 0xff],
            &number.to_be_bytes(),
        ]
        .concat();
        let sum = key.sum(usage, &[text, &head]);
        [head, sum].concat()
    }
    /// This side's next signature of a text that both have.
    pub fn vouch(&mut self, text: &[u8]) -> Vec<u8> {
        let number = self.next;
        self.next = number.wrapping_add(1);
        self.mark(text, self.serves, number)
    }
    /// Whether a token is a signature of a text by the other side, and is none that came before.
    pub fn vouched(&mut self, text: &[u8], token: &[u8]) -> bool {
        let Some(number) = token.get(8..HEAD).and_then(|bytes| bytes.try_into().ok()) else {
            return false;
        };
        let number = u64::from_be_bytes(number);
        // One that was for another text may be missing in between.
        let new = self
            .due
            .is_none_or(|due| number.wrapping_sub(due) <= u32::MAX.into());
        let good = new && bu_mac::same(token, &self.mark(text, !self.serves, number));
        if good {
            self.due = Some(number.wrapping_add(1));
        }
        good
    }
    /// The key for the texts, and the flag that names it.
    fn key(&self) -> (&Key, u8) {
        let theirs = self.proof.as_ref().and_then(|proof| proof.own.as_ref());
        theirs.map_or((&self.own, 0), |key| (key, SERVER_KEY))
    }
    /// What the key is for in a token with a text of the server or of the client.
    fn usage(server: bool) -> u32 {
        if server {
            22
        } else {
            24
        }
    }
    /// Put a text in a token (RFC 4121 section 4.2.6.2), which no one can change on the way.
    /// With `hide`, no one can read it either.
    pub fn wrap(&mut self, text: &[u8], hide: bool) -> Result<Vec<u8>, Error> {
        let (key, chosen) = self.key();
        let by = if self.serves { BY_SERVER } else { 0 };
        let hidden = if hide { HIDDEN } else { 0 };
        let number = self.next.to_be_bytes();
        let head = |extra: u16| {
            let [high, low] = extra.to_be_bytes();
            let flags = by | hidden | chosen;
            [&WRAPPED[..], &[flags, 0xff, high, low, 0, 0], &number].concat()
        };
        let usage = Self::usage(self.serves);
        let (first, plain) = (head(0), if hide { &b""[..] } else { text });
        let rest = match hide {
            true => key.seal(usage, &[text, &first].concat())?,
            false => key.sum(usage, &[text, &first]),
        };
        let extra = if hide { 0 } else { rest.len() as u16 };
        self.next = self.next.wrapping_add(1);
        Ok([&head(extra), plain, &rest].concat())
    }
    /// The text in a token of the other side, and whether it was hidden.
    pub fn unwrap(&mut self, token: &[u8]) -> Result<(Vec<u8>, bool), Error> {
        let Some((head, rest)) = token.split_at_checked(HEAD) else {
            return failed("Invalid token was supplied. Token header is malformed or corrupt");
        };
        let (key, chosen) = self.key();
        let word = |at: usize| usize::from(u16::from_be_bytes([head[at], head[at + 1]]));
        let (flags, extra, turned) = (head[2], word(4), word(6));
        let by = if self.serves { 0 } else { BY_SERVER };
        if head[..2] != WRAPPED || head[3] != 0xff || flags & !HIDDEN != by | chosen {
            return failed("Invalid token was supplied. Token header is malformed or corrupt");
        }
        let mut rest = rest.to_vec();
        // The sender can turn it to the right, so that the end comes first.
        let turn = turned % rest.len().max(1);
        rest.rotate_left(turn);
        let mut first = head.to_vec();
        first[6..8].fill(0);
        let usage = Self::usage(!self.serves);
        let hidden = flags & HIDDEN != 0;
        let mut read = || {
            if hidden {
                let mut text = key.open(usage, &rest)?;
                let size = text.len().checked_sub(HEAD)?;
                (text[size..] == first).then_some(())?;
                text.truncate(size.checked_sub(extra)?);
                return Some(text);
            }
            let size = rest.len().checked_sub(extra)?;
            let (text, sum) = rest.split_at(size);
            first[4..6].fill(0);
            bu_mac::same(sum, &key.sum(usage, &[text, &first])).then(|| text.to_vec())
        };
        let Some(text) = read() else {
            return failed("A token had an invalid Message Integrity Check (MIC)");
        };
        let number = u64::from_be_bytes(std::array::from_fn(|at| head[8 + at]));
        if self.due.is_some_and(|due| due != number) {
            return failed("A token came twice, or not in its turn");
        }
        self.due = Some(number.wrapping_add(1));
        Ok((text, hidden))
    }
}

/// The server's side.
impl Context {
    /// Without a proof, the numbers of both start where the client says.
    pub(crate) fn serving(session: Key, own: Key, proof: Option<Proof>, number: u32) -> Self {
        Self {
            session,
            own,
            time: (0, 0),
            next: proof.as_ref().map_or(number, |proof| proof.number).into(),
            proof,
            serves: true,
            due: Some(number.into()),
            exact: false,
        }
    }
    /// The answer to the first token.
    pub(crate) fn prove(&self) -> Result<Vec<u8>, Error> {
        let shown = message::prove(self.proof.as_ref().ok_or(Error::Without)?, &self.session)?;
        Ok(frame(PROVE, &shown))
    }
}
/// The message in the first token of a client.
pub(crate) fn opened(token: &[u8]) -> Option<&[u8]> {
    unframe(token, OPEN)
}
