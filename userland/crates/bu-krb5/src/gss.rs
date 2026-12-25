//! The Kerberos mechanism of GSS-API (RFC 4121): the first token of a client, the proof
//! that the server answers with, and its signature of a text.
use crate::{
    crypt::Key,
    der::{value, APPLICATION},
    failed,
    message::{self, usage, Claim, Moment, Proof},
    Error, Ticket,
};

/// The object identifier of the mechanism, 1.2.840.113554.1.2.2, with its tag.
pub(crate) const MECHANISM: [u8; 11] = [6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x12, 1, 2, 2];
const OPEN: [u8; 2] = [1, 0];
const PROVE: [u8; 2] = [2, 0];
const FAULT: [u8; 2] = [3, 0];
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
}

impl Context {
    pub(crate) fn new(
        ticket: &Ticket,
        gift: Option<&Ticket>,
        binding: &[u8],
        time: Moment,
    ) -> Result<(Self, Vec<u8>), Error> {
        let session = ticket.session()?;
        let mut flags = wish::MUTUAL | wish::REPLAY | wish::SECRET | wish::WHOLE;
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
        let shown = message::show(ticket, &claim, usage::AUTHENTICATOR, MUTUAL)?;
        let context = Self {
            session,
            own,
            time,
            proof: None,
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
        const SIGNED: [u8; 2] = [4, 4];
        const BY_SERVER: u8 = 1;
        const SERVER_KEY: u8 = 4;
        const USAGE: u32 = 23;
        let proof = self.proof.as_ref();
        let number = proof.map_or(0, |proof| proof.number);
        let theirs = proof.and_then(|proof| proof.own.as_ref());
        let chosen = theirs.map_or(0, |_| SERVER_KEY);
        let head = [
            &SIGNED[..],
            &[BY_SERVER | chosen, 0xff, 0xff, 0xff, 0xff, 0xff],
        ]
        .concat();
        let head = [&head[..], &u64::from(number).to_be_bytes()].concat();
        let sum = theirs.unwrap_or(&self.own).sum(USAGE, &[text, &head]);
        [head, sum].concat()
    }
}

/// The server's side.
#[cfg(any(test, feature = "fixture"))]
impl Context {
    pub(crate) fn serving(session: Key, own: Key, proof: Proof) -> Self {
        Self {
            session,
            own,
            time: proof.time,
            proof: Some(proof),
        }
    }
    /// The answer to the first token.
    pub(crate) fn prove(&self) -> Result<Vec<u8>, Error> {
        let shown = message::prove(self.proof.as_ref().ok_or(Error::Without)?, &self.session)?;
        Ok(frame(PROVE, &shown))
    }
}
/// The message in the first token of a client.
#[cfg(any(test, feature = "fixture"))]
pub(crate) fn opened(token: &[u8]) -> Option<&[u8]> {
    unframe(token, OPEN)
}
