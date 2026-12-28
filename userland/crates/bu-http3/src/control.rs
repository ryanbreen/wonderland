//! What goes between the two sides beside the requests: the streams that go one way (RFC 9114
//! section 6.2, and RFC 9204 section 4.2).
use crate::{
    code, ensure, frame, qpack, Buffer, Fault, CANCEL_PUSH, CONTROL, DATA, DECODER, ENCODER,
    GOAWAY, HEADERS, MAX_PUSH_ID, PRIORITY_UPDATE, PUSH, PUSH_PROMISE, SETTINGS,
};
use bu_http::priority::Priority;
use bu_quic::{put, Connection, Input, Read as Part};

/// A stream that the other side opened.
pub(crate) struct Peer {
    pub id: u64,
    pub kind: Option<u64>,
    pub input: Buffer,
    /// The bytes to pass over.
    pub skip: u64,
}

pub(crate) struct Control {
    is_server: bool,
    pub qpack: qpack::Decoder,
    /// A server's table for its answers, and the stream that builds it.
    pub encoder: qpack::Encoder,
    table: Option<u64>,
    /// This side's streams for its settings, and for what the decoder has to say.
    pub own: u64,
    answers: u64,
    peers: Vec<Peer>,
    /// The kinds of control streams that there were, a bit for each.
    kinds: u64,
    pub settled: bool,
    /// The places that a client wants for its answers, which the caller takes away.
    pub ranks: Vec<(u64, Option<Priority>)>,
    /// The number of the last goodbye.
    pub goodbye: Option<u64>,
}
impl Control {
    /// Open this side's streams. A header may have `most` bytes.
    pub fn open(connection: &mut Connection, is_server: bool, most: u64) -> Result<Self, Fault> {
        let mut open = |start: &[u8]| {
            let id = connection.open_stream(false);
            let reason = "the other side allows no control streams";
            let id = id.ok_or(Fault::Protocol(code::MISSING_SETTINGS, reason))?;
            connection.write(id, start);
            Ok::<_, Fault>(id)
        };
        // Section 7.2.4.1, and RFC 9204 section 5.
        let mut settings = Vec::new();
        for (id, value) in [(1, qpack::CAPACITY), (6, most), (7, qpack::BLOCKED)] {
            put(&mut settings, id);
            put(&mut settings, value);
        }
        let mut start = vec![CONTROL as u8];
        frame(&mut start, SETTINGS, &settings);
        let mut qpack = qpack::Decoder::new(qpack::CAPACITY);
        qpack.list = usize::try_from(most).unwrap_or(usize::MAX);
        Ok(Self {
            is_server,
            qpack,
            encoder: qpack::Encoder::default(),
            table: None,
            own: open(&start)?,
            answers: open(&[DECODER as u8])?,
            peers: Vec::new(),
            kinds: 0,
            settled: false,
            ranks: Vec::new(),
            goodbye: None,
        })
    }
    /// Send what the decoder has to say.
    pub fn answer(&mut self, connection: &mut Connection) {
        let answer = self.qpack.answer();
        if !answer.is_empty() {
            connection.write(self.answers, &answer);
        }
    }
    /// The block for the fields of an answer.
    pub fn encode<'a>(
        &mut self,
        connection: &mut Connection,
        fields: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
    ) -> Vec<u8> {
        let block = self.encoder.encode(fields);
        let instructions = self.encoder.instructions();
        if let Some(id) = self.table.filter(|_| !instructions.is_empty()) {
            connection.write(id, &instructions);
        }
        block
    }
    /// Say that this side takes no requests from this one on.
    pub fn leave(&mut self, connection: &mut Connection, end: u64) {
        let (mut payload, mut out) = (Vec::new(), Vec::new());
        put(&mut payload, end);
        frame(&mut out, GOAWAY, &payload);
        connection.write(self.own, &out);
    }
    /// The other side opened this stream.
    pub fn meet(&mut self, id: u64) {
        self.peers.push(Peer {
            id,
            kind: None,
            input: Buffer::default(),
            skip: 0,
        });
    }
    /// Take what arrived on the streams of the other side.
    pub fn take(&mut self, connection: &mut Connection) -> Result<(), Fault> {
        let mut kept = Vec::new();
        for mut peer in std::mem::take(&mut self.peers) {
            if self.other(connection, &mut peer)? {
                kept.push(peer);
            }
        }
        self.peers = kept;
        Ok(())
    }
    /// Take what arrived on one of them, and tell whether it goes on.
    fn other(&mut self, connection: &mut Connection, peer: &mut Peer) -> Result<bool, Fault> {
        let part = connection.read(peer.id, peer.input.room());
        if peer.kind.is_none() {
            if let Some(kind) = peer.input.take(|input| input.number()) {
                if matches!(kind, CONTROL | ENCODER | DECODER) {
                    let new = self.kinds & 1 << kind == 0;
                    ensure(new, code::STREAM_CREATION, "a second control stream")?;
                } else {
                    // Only a server pushes, and only if this side let it.
                    let wrong = [code::ID, code::STREAM_CREATION][usize::from(self.is_server)];
                    ensure(kind != PUSH, wrong, "a pushed reply")?;
                    connection.stop_stream(peer.id, code::STREAM_CREATION);
                    return Ok(false);
                }
                self.kinds |= 1 << kind;
                peer.kind = Some(kind);
            }
        }
        match peer.kind {
            Some(CONTROL) => self.control(connection, peer)?,
            Some(ENCODER) => {
                self.qpack.instructions(peer.input.rest())?;
                peer.input.at = peer.input.bytes.len();
            }
            Some(_) => {
                // A client's encoder has no table that the other side could answer to.
                if self.is_server {
                    self.encoder.answers(peer.input.rest())?;
                }
                peer.input.at = peer.input.bytes.len();
            }
            None => {}
        }
        let over = matches!(part, Part::End | Part::Reset(_));
        let critical = over && peer.kind.is_some();
        let reason = "a control stream that ends";
        ensure(!critical, code::CLOSED_CRITICAL, reason)?;
        Ok(!over)
    }
    pub fn control(&mut self, connection: &mut Connection, peer: &mut Peer) -> Result<(), Fault> {
        // No frame that counts here comes near this size.
        const MOST: u64 = 16384;
        loop {
            let here = peer.input.rest().len() as u64;
            let count = here.min(peer.skip);
            peer.input.at += count as usize;
            peer.skip -= count;
            let start = peer.input.at;
            let Some((kind, size)) = peer.input.head().filter(|_| peer.skip == 0) else {
                return Ok(());
            };
            let first = !self.settled;
            ensure(
                !first || kind == SETTINGS,
                code::MISSING_SETTINGS,
                "the other side did not start with its settings",
            )?;
            match kind {
                SETTINGS | GOAWAY => {
                    ensure(size <= MOST, code::EXCESSIVE, "a frame too large")?;
                }
                MAX_PUSH_ID if self.is_server => {
                    // This side pushes nothing, however much it may.
                    peer.skip = size;
                    continue;
                }
                DATA | HEADERS | PUSH_PROMISE | MAX_PUSH_ID | 2 | 6 | 8 | 9 => {
                    ensure(false, code::FRAME_UNEXPECTED, "a frame in the wrong stream")?;
                }
                CANCEL_PUSH => ensure(false, code::ID, "a push that no one allowed")?,
                _ if PRIORITY_UPDATE.contains(&kind) => {
                    let reason = "a frame in the wrong stream";
                    ensure(self.is_server, code::FRAME_UNEXPECTED, reason)?;
                    ensure(size <= MOST, code::EXCESSIVE, "a frame too large")?;
                }
                _ => {
                    peer.skip = size;
                    continue;
                }
            }
            let Some(payload) = peer.input.rest().get(..size as usize) else {
                peer.input.at = start;
                return Ok(());
            };
            if kind == SETTINGS {
                ensure(first, code::FRAME_UNEXPECTED, "settings that change")?;
                let table = check(payload)?;
                self.settled = true;
                if self.is_server && self.encoder.allow(table) {
                    // Without a stream for it, no entry gets there, and no block names any.
                    self.table = connection.open_stream(false);
                    if let Some(id) = self.table {
                        connection.write(id, &[ENCODER as u8]);
                    }
                }
            } else if kind != GOAWAY {
                let mut input = Input(payload);
                let id = input.number();
                let id = id.ok_or(Fault::Protocol(code::FRAME, "invalid priority"))?;
                // This side pushes nothing, so that there is no other stream to speak of.
                let fits = kind == PRIORITY_UPDATE[0] && id % 4 == 0 && connection.allows(id);
                ensure(fits, code::ID, "a priority for no request")?;
                self.ranks.push((id, Priority::read(input.0)));
            } else {
                let mut input = Input(payload);
                let last = input.number().filter(|_| input.is_empty());
                let last = last.ok_or(Fault::Protocol(code::FRAME, "invalid goodbye"))?;
                // A client names a push, of which there are none.
                let fits = self.is_server || last % 4 == 0;
                ensure(fits, code::ID, "invalid goodbye")?;
                self.goodbye = Some(last);
            }
            peer.input.at += size as usize;
        }
    }
}
/// Look at the settings of the other side. The only one that changes what this side does is how
/// large a table it has for QPACK, which is the result.
fn check(payload: &[u8]) -> Result<u64, Fault> {
    let mut table = 0;
    let bad = Fault::Protocol(code::SETTINGS, "invalid settings");
    let mut input = Input(payload);
    let mut seen = Vec::new();
    while !input.is_empty() {
        let (Some(id), Some(value)) = (input.number(), input.number()) else {
            return Err(Fault::Protocol(code::FRAME, "invalid settings"));
        };
        // Section 7.2.4.1: these belong to HTTP/2.
        if matches!(id, 0 | 2..=5) || seen.contains(&id) || seen.len() == 64 {
            return Err(bad);
        }
        if id == 1 {
            table = value;
        }
        seen.push(id);
    }
    Ok(table)
}
