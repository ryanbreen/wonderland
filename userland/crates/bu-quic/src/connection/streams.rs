//! The streams of a connection and their flow control (RFC 9000 sections 2 to
//! 4).
use super::*;

/// How many bytes a stream may have on their way to a reader of a client. All
/// streams together may have twice that on their way to this side, so one whose
/// reader is slow does not hold up the others.
pub(super) const WINDOW: u64 = 10 << 20;
/// The rank of a stream about which nobody said anything.
const TURNS: u8 = 8;

pub(super) struct Stream {
    pub(super) send: Option<Sender>,
    /// Its place among those that have something to send, the lowest first. Those that go one way
    /// have 0, as they carry little and what the others need. The others are as in `prioritize`.
    pub(super) rank: u8,
    /// How much the other side lets this one send.
    pub(super) limit: u64,
    /// This side ended the stream early, with a code and a size.
    pub(super) reset: Option<(u64, u64)>,
    pub(super) reset_known: bool,
    /// The other side does not want the rest, with its code.
    pub(super) refused: Option<u64>,
    receive: Option<Receiver>,
    read: u64,
    pub(super) window: u64,
    /// How much of it may be on its way or wait here.
    most: u64,
    /// The other side ended the stream early, with its code.
    failed: Option<u64>,
    /// This side does not want the rest, with its code.
    pub(super) stopped: Option<u64>,
    /// The reader knows how the stream ended.
    done: bool,
}
impl Stream {
    /// Whether the other side sends more than what arrived.
    pub(super) fn going(&self) -> bool {
        let end = self.receive.as_ref().is_some_and(|r| r.end.is_some());
        self.receive.is_some() && !end
    }
}

/// What a stream had to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// Some bytes, which are now at the end of the buffer.
    Data,
    /// Nothing yet.
    Wait,
    End,
    /// The other side gave the stream up, with this code.
    Reset(u64),
}

fn one_way(id: u64) -> usize {
    (id >> 1 & 1) as usize
}
impl Connection {
    /// How many more streams the other side allows now.
    pub fn may_open(&self, both: bool) -> u64 {
        let way = usize::from(!both);
        self.may_open[way].saturating_sub(self.opened[way])
    }
    /// Open a stream that goes both ways, or one way. None means that the
    /// other side allows no more of them for now.
    pub fn open_stream(&mut self, both: bool) -> Option<u64> {
        if self.may_open(both) == 0 {
            return None;
        }
        let way = usize::from(!both);
        let id = self.opened[way] << 2 | (way as u64) << 1 | u64::from(self.server);
        self.opened[way] += 1;
        self.add(id, true, both);
        Some(id)
    }
    fn add(&mut self, id: u64, send: bool, receive: bool) {
        let limits = self.remote.as_ref().map_or([0; 3], |remote| {
            [remote.their_stream, remote.own_stream, remote.one_way]
        });
        let own = (id & 1 == 1) == self.server;
        let limit = match (one_way(id), own) {
            (1, _) => limits[2],
            (_, true) => limits[0],
            _ => limits[1],
        };
        let stream = Stream {
            send: send.then(Sender::default),
            rank: if one_way(id) == 1 { 0 } else { TURNS },
            limit,
            reset: None,
            reset_known: false,
            refused: None,
            receive: receive.then(Receiver::default),
            read: 0,
            window: self.windows.0,
            most: self.windows.0,
            failed: None,
            stopped: None,
            done: false,
        };
        self.streams.insert(id, stream);
    }
    /// The next stream that the other side opened.
    pub fn accept(&mut self) -> Option<u64> {
        self.fresh.pop_front()
    }
    /// The streams that have more to read since the last call, or that the other side ended or
    /// refused, for a server.
    pub fn news(&mut self) -> BTreeSet<u64> {
        std::mem::take(&mut self.news)
    }
    /// Find a stream that the other side names, and open its streams up to
    /// that one. None is a stream that is over.
    fn named(&mut self, id: u64) -> Result<Option<&mut Stream>, Fault> {
        let way = one_way(id);
        if (id & 1 == 1) == self.server {
            if id >> 2 >= self.opened[way] {
                let reason = "a stream that no one opened";
                return Err(Fault::Broken(code::STREAM_STATE, reason));
            }
        } else {
            if id >> 2 >= self.allowed[way] {
                return Err(Fault::Broken(code::STREAM_LIMIT, "too many streams"));
            }
            while self.accepted[way] <= id >> 2 {
                let new = self.accepted[way] << 2 | id & 3;
                self.accepted[way] += 1;
                self.add(new, way == 0, true);
                self.fresh.push_back(new);
            }
        }
        Ok(self.streams.get_mut(&id))
    }
    /// A stream on which the other side sends.
    pub(super) fn incoming(&mut self, id: u64) -> Result<Option<&mut Stream>, Fault> {
        if id & 2 != 0 && (id & 1 == 1) == self.server {
            let reason = "data on a stream that goes the other way";
            return Err(Fault::Broken(code::STREAM_STATE, reason));
        }
        self.named(id)
    }
    /// A stream on which this side sends.
    pub(super) fn outgoing(&mut self, id: u64) -> Result<Option<&mut Stream>, Fault> {
        if id & 2 != 0 && (id & 1 == 1) != self.server {
            let reason = "a limit for a stream that goes the other way";
            return Err(Fault::Broken(code::STREAM_STATE, reason));
        }
        self.named(id)
    }

    /// Take the data of a frame.
    pub(super) fn arrive(
        &mut self,
        id: u64,
        offset: u64,
        data: &[u8],
        end: bool,
    ) -> Result<(), Fault> {
        let left = self.window - self.arrived;
        let Some(stream) = self.incoming(id)? else {
            return Ok(());
        };
        let window = stream.window;
        let failed = stream.failed.is_some();
        let Some(receive) = stream.receive.as_mut().filter(|_| !failed) else {
            return Ok(());
        };
        let to = offset + data.len() as u64;
        if to > window {
            return Err(Fault::Broken(code::FLOW_CONTROL, "too much for a stream"));
        }
        let more = to.saturating_sub(receive.top);
        // Check all limits before the bytes take memory.
        if more > left {
            let reason = "too much for the connection";
            return Err(Fault::Broken(code::FLOW_CONTROL, reason));
        }
        let before = receive.gaps();
        let more = receive.add(offset, data, end)?;
        let after = receive.gaps();
        let is_news = receive.readable() || receive.over();
        let stopped = stream.stopped.is_some();
        self.gaps = self.gaps + after - before;
        self.check_gaps()?;
        self.count(more);
        if self.server && is_news && !stopped {
            self.news.insert(id);
        }
        if stopped {
            self.discard(id);
        }
        Ok(())
    }
    /// The other side gives a stream up (section 19.4).
    pub(super) fn abort(&mut self, id: u64, code: u64, size: u64) -> Result<(), Fault> {
        let left = self.window - self.arrived;
        let Some(stream) = self.incoming(id)? else {
            return Ok(());
        };
        let window = stream.window;
        let Some(receive) = stream.receive.as_mut() else {
            return Ok(());
        };
        let whole = receive.whole();
        receive.finish(size, true)?;
        let more = size - receive.top;
        if size > window || more > left {
            let reason = "a stream that ends after its limit";
            return Err(Fault::Broken(code::FLOW_CONTROL, reason));
        }
        // A stream that arrived with its end needs no reset.
        if stream.failed.is_none() && !whole {
            receive.top = size;
            let gaps = receive.gaps();
            receive.clear();
            stream.failed = Some(code);
            stream.read = size;
            // Without a reader, no one else ends the stream.
            stream.done |= stream.stopped.is_some();
            self.gaps -= gaps;
            if self.server {
                self.news.insert(id);
            }
            self.count(more);
            self.sweep(id);
        }
        Ok(())
    }
    /// Read and forget what a stream has, which this side does not want. The answer is whether that was
    /// the end of it.
    pub fn discard(&mut self, id: u64) -> bool {
        let mut none = Vec::new();
        loop {
            match self.read(id, &mut none) {
                Read::Data => none.clear(),
                Read::Wait => return false,
                Read::End | Read::Reset(_) => return true,
            }
        }
    }
    /// Append what arrived on a stream.
    pub fn read(&mut self, id: u64, out: &mut Vec<u8>) -> Read {
        let Some(stream) = self.streams.get_mut(&id) else {
            return Read::End;
        };
        let Some(receive) = stream.receive.as_mut().filter(|_| !stream.done) else {
            return Read::End;
        };
        if let Some(code) = stream.failed {
            stream.done = true;
            self.sweep(id);
            return Read::Reset(code);
        }
        let count = receive.read(out) as u64;
        if count == 0 {
            if !receive.over() {
                return Read::Wait;
            }
            stream.done = true;
            self.sweep(id);
            return Read::End;
        }
        stream.read += count;
        // Let more come when a quarter of the window was read: what has to wait for that comes in
        // one burst, and the socket has to have room for it.
        if stream.going() && stream.window - stream.read <= stream.most / 4 * 3 {
            stream.window = stream.read + stream.most;
            self.controls.insert(Control::MaxStreamData(id));
        }
        Read::Data
    }
    /// Whether the other side gave a stream up, which `read` tells once.
    pub fn failed(&self, id: u64) -> bool {
        let stream = self.streams.get(&id);
        stream.is_some_and(|stream| stream.failed.is_some())
    }
    /// How many bytes went out on streams, without those that went again.
    pub fn sent(&self) -> u64 {
        self.sent.0
    }
    /// Count bytes that arrived, and let as many more come.
    fn count(&mut self, more: u64) {
        self.arrived += more;
        if self.window - self.arrived < self.windows.1 / 2 {
            self.window = self.arrived + self.windows.1;
            self.controls.insert(Control::MaxData);
        }
    }
    /// Let more of a stream be on its way, for a reader that takes all of it as it comes.
    pub fn widen(&mut self, id: u64, room: u64) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        if room > stream.most {
            stream.most = room;
            if stream.going() {
                stream.window = stream.read + room;
                self.controls.insert(Control::MaxStreamData(id));
            }
        }
    }
    /// Forget a stream that is over for both sides.
    pub(super) fn sweep(&mut self, id: u64) {
        let Some(stream) = self.streams.get(&id) else {
            return;
        };
        let received = stream.receive.is_none() || stream.done;
        let sent = match (&stream.send, stream.reset) {
            (Some(send), _) => send.over(),
            (None, Some(_)) => stream.reset_known,
            (None, None) => true,
        };
        if !received || !sent {
            return;
        }
        self.streams.remove(&id);
        if (id & 1 == 1) != self.server {
            // Let the other side open another one in its place.
            let way = one_way(id);
            self.allowed[way] += 1;
            self.controls.insert(Control::MaxStreams(way == 1));
        }
    }

    /// Whether some of what the other side sends on a stream arrived.
    pub fn begun(&self, id: u64) -> bool {
        let receive = |stream: &Stream| {
            let receive = stream.receive.as_ref();
            stream.failed.is_some() || receive.is_some_and(|r| r.top > 0 || r.end.is_some())
        };
        self.streams.get(&id).is_none_or(receive)
    }
    /// How many more bytes of a stream the other side lets this one send.
    pub fn credit(&self, id: u64) -> usize {
        let stream = self.streams.get(&id);
        let own = stream.and_then(|own| Some(own.limit.saturating_sub(own.send.as_ref()?.top())));
        let all = self.sent.1.saturating_sub(self.wrote);
        usize::try_from(own.unwrap_or(0).min(all)).unwrap_or(usize::MAX)
    }
    /// Give a stream that goes both ways its place. What waits on one with a lower rank goes out
    /// first. Of those with the same, streams with an even rank take turns, and those with an odd
    /// one go out one after the other, as they were opened. At first they all take turns.
    pub fn prioritize(&mut self, id: u64, rank: u8) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(&mut stream.rank, rank.max(1));
        if self.ready.remove(&(old, id)) {
            self.ready.insert((stream.rank, id));
        }
    }
    /// Whether the other side may use a stream by now that it opens.
    pub fn allows(&self, id: u64) -> bool {
        id >> 2 < self.allowed[one_way(id)]
    }
    /// How many bytes did not go out yet of the streams with this rank or a lower one.
    pub fn waiting(&self, rank: u8) -> usize {
        let ready = self.ready.range(..=(rank, u64::MAX));
        let sends = ready.filter_map(|(_, id)| self.streams.get(id)?.send.as_ref());
        sends.map(|send| (send.top() - send.sent()) as usize).sum()
    }
    /// Whether all of a stream went out, or the stream is over.
    pub fn is_out(&self, id: u64) -> bool {
        let stream = self.streams.get(&id);
        let send = stream.and_then(|stream| stream.send.as_ref());
        send.is_none_or(Sender::gone)
    }
    /// Whether each stream that the client opened both ways is over, and the client has all of
    /// its answer.
    pub fn is_settled(&self) -> bool {
        !self.streams.keys().any(|id| id & 2 == 0)
    }
    /// How many bytes a stream takes for now.
    pub fn room(&self, id: u64) -> usize {
        // Twice the window keeps the network busy between two calls.
        let most = (2.0 * self.congestion.window).clamp(262_144.0, 16_777_216.0) as usize;
        let send = self
            .streams
            .get(&id)
            .and_then(|stream| stream.send.as_ref());
        send.map_or(0, |send| most.saturating_sub(send.held()))
    }
    /// Send bytes on a stream, whatever room there is.
    pub fn write(&mut self, id: u64, data: &[u8]) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        if let Some(send) = &mut stream.send {
            send.write(data);
            self.wrote += data.len() as u64;
            self.ready.insert((stream.rank, id));
        }
    }
    /// Say that a stream has no more bytes.
    pub fn finish(&mut self, id: u64) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        if let Some(send) = &mut stream.send {
            send.end();
            self.ready.insert((stream.rank, id));
        }
    }
    /// Whether the other side has all that this one sent on a stream.
    pub fn flushed(&self, id: u64) -> bool {
        let send = self
            .streams
            .get(&id)
            .and_then(|stream| stream.send.as_ref());
        send.is_none_or(|send| send.held() == 0)
    }
    /// The code with which the other side refused the rest of a stream.
    pub fn refused(&self, id: u64) -> Option<u64> {
        self.streams.get(&id)?.refused
    }
    /// End what this side sends on a stream early.
    pub fn reset_stream(&mut self, id: u64, code: u64) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        if let Some(send) = stream.send.take_if(|send| !send.over()) {
            stream.reset = Some((code, send.sent()));
            self.wrote -= send.top() - send.sent();
            self.ready.remove(&(stream.rank, id));
            self.controls.insert(Control::Reset(id));
        }
    }
    pub(super) fn refuse_stream(&mut self, id: u64, code: u64) {
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.refused = Some(code);
        }
        self.reset_stream(id, code);
        if self.server {
            self.news.insert(id);
        }
    }
    /// Read no more of a stream.
    pub fn stop_stream(&mut self, id: u64, code: u64) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        if stream.stopped.is_none() {
            stream.stopped = Some(code);
            if stream.going() {
                self.controls.insert(Control::Stop(id));
            }
            self.discard(id);
        }
    }
    /// How far the bytes of a stream may go for now.
    pub(super) fn limit(&self, stream: &Stream, send: &Sender) -> u64 {
        stream.limit.min(send.sent() + (self.sent.1 - self.sent.0))
    }
}
