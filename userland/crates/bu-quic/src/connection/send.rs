//! The datagrams that a connection sends.
use super::*;
use crate::packet::{Draft, TAG};
use crate::wire::{acknowledge, size};

impl Connection {
    /// Build the next datagram, if there is something to send now.
    pub fn send(&mut self, now: Instant, out: &mut Vec<u8>) -> bool {
        out.clear();
        if std::mem::take(&mut self.says) {
            self.to = self.way;
            self.farewell(out);
            // An address that could be anyone's gets no more than its share, even now.
            if self.server && !self.validated && out.len() > self.share() {
                out.clear();
            }
            self.counts.1 += out.len();
            return !out.is_empty();
        }
        if self.over.is_some() || self.closing.is_some() {
            return false;
        }
        if self.complete && self.lone(now, out) {
            return true;
        }
        self.to = self.way;
        self.resume = None;
        if self.is_held() {
            return false;
        }
        if self.search(now, out) {
            return true;
        }
        for level in [Level::Initial, Level::Handshake, Level::Application] {
            // A packet with a short header ends the datagram. An Initial one
            // fills it, and very little room is not worth a packet.
            const LEAST: usize = 100;
            if out.len() + LEAST > SMALLEST {
                break;
            }
            self.fill(now, level, out);
        }
        self.counts.1 += out.len();
        !out.is_empty()
    }
    /// How many more bytes may go to an address that could be anyone's: three
    /// times what came from there in all (section 8.1).
    fn share(&self) -> usize {
        (3 * self.counts.0).saturating_sub(self.counts.1)
    }
    /// Whether a server has to wait for more of its client before it sends more.
    pub(super) fn is_held(&self) -> bool {
        let most = self.path.size.max(SMALLEST);
        self.server && !self.validated && most > self.share()
    }
    /// Build a datagram about a way, which has nothing else in it: the answers to
    /// the challenges of a datagram, or a challenge (section 8.2). Each fills the
    /// smallest datagram, unless so little came that this would be too much.
    fn lone(&mut self, now: Instant, out: &mut Vec<u8>) -> bool {
        // What a packet needs around its frames, and what each of these takes.
        const AROUND: usize = 1 + 20 + 4 + TAG;
        const FRAME: usize = 1 + 8;
        let mut answers = None;
        while let Some((data, way, came)) = self.answers.pop_front() {
            let size = match (way == self.way, self.validated) {
                (true, true) => SMALLEST,
                // What went there before counts too.
                (true, false) => self.share().min(3 * came),
                (false, _) => 3 * came,
            };
            // The client can ask again if there is no room for the answers.
            if size >= AROUND + data.len() * FRAME {
                self.to = way;
                answers = Some((27, data, size));
                break;
            }
        }
        let (kind, data, size) = if let Some(answers) = answers {
            answers
        } else {
            let left = self.share();
            let fits = left >= AROUND + FRAME;
            let Some(own) = self.tried.as_mut().filter(|own| own.due && fits) else {
                return false;
            };
            own.due = false;
            self.to = self.way;
            (26, vec![own.data], left)
        };
        let draft = self.begin(Level::Application, out);
        for one in data {
            out.push(kind);
            out.extend(one);
        }
        draft.pad(out, size.min(SMALLEST));
        self.end(now, draft, vec![Item::Control(Control::Ping)], out);
        if self.to == self.way {
            self.counts.1 += out.len();
        }
        true
    }
    /// Begin a packet at the end of the datagram.
    fn begin(&self, level: Level, out: &mut Vec<u8>) -> Draft {
        let space = &self.spaces[level as usize];
        let ids = (&self.theirs.list[0].1[..], &self.own[..]);
        let numbers = (space.next, space.acknowledged);
        Draft::begin(out, level, ids, &self.token, numbers, self.turn)
    }
    /// End a packet, and remember what was in it.
    fn end(&mut self, now: Instant, draft: Draft, items: Vec<Item>, out: &mut Vec<u8>) {
        let space = &mut self.spaces[draft.level as usize];
        let Some(keys) = &space.keys else {
            return;
        };
        let size = draft.seal(out, &keys.0);
        space.next = draft.number + 1;
        let answered = items.iter().any(|item| !matches!(item, Item::Ack(_)));
        if answered {
            self.flying += size;
            self.congestion.spend(size);
            space.elicited = Some(now);
            space.open.push_back(Sent {
                number: draft.number,
                at: now,
                size,
                items,
            });
            if !self.asked {
                (self.active, self.asked) = (now, true);
            }
        }
        if draft.level == Level::Application {
            self.sealed += 1;
            let most = keys.0.limits().0;
            // Section 6.5 of RFC 9001: the other side has to know the keys of
            // this phase before the next one starts.
            let known = space.acknowledged.is_some_and(|last| last >= self.phase.1);
            let rest = self.before.as_ref().is_none_or(|(_, until)| now >= *until);
            if self.sealed > most / 2 && known && rest && self.confirmed {
                self.update(now);
            }
        }
        if !self.server && draft.level == Level::Handshake {
            self.drop_keys(Level::Initial);
        }
    }
    /// The size of the datagram that should go out to look for a larger size.
    fn sought(&self) -> Option<usize> {
        const MUCH: u64 = 65536;
        let ready = !self.path.trying && self.validated && self.sent.0 >= MUCH;
        let size = *self.path.sizes.front().filter(|_| ready)?;
        // A large one that gets lost leaves a small window with no room for anything else.
        let more = size.saturating_sub(self.path.size);
        (8.0 * more as f64 <= self.congestion.window).then_some(size)
    }
    /// Find out whether the path carries larger datagrams (section 14.3), once
    /// there is so much to send that this helps.
    fn search(&mut self, now: Instant, out: &mut Vec<u8>) -> bool {
        let Some(size) = self.sought() else {
            return false;
        };
        if self.flying as f64 + size as f64 > self.congestion.window {
            return false;
        }
        self.path.trying = true;
        let draft = self.begin(Level::Application, out);
        out.push(1);
        draft.pad(out, size);
        self.end(now, draft, vec![Item::Probe(size)], out);
        true
    }
    /// Whether a level has more to send than an acknowledgment.
    fn waits(&self, level: Level) -> bool {
        if self.spaces[level as usize].send.waits(u64::MAX) {
            return true;
        }
        let ready = self.ready.iter();
        let mut streams = ready.filter_map(|(_, id)| self.streams.get(id));
        level == Level::Application
            && (!self.controls.is_empty()
                || streams.any(|stream| {
                    let send = stream.send.as_ref();
                    send.is_some_and(|send| send.waits(self.limit(stream, send)))
                }))
    }
    /// Append a packet, if the level has something to send now.
    fn fill(&mut self, now: Instant, level: Level, out: &mut Vec<u8>) {
        let app = level == Level::Application;
        let most = if app { self.path.size } else { SMALLEST };
        let waits = self.waits(level);
        let space = &self.spaces[level as usize];
        if space.keys.is_none() || app && !(self.complete || self.ahead.is_some()) {
            return;
        }
        let probe = space.probes > 0;
        let mut data = probe;
        if waits && !probe {
            // The window of a busy connection has no room for a larger datagram
            // unless some is kept.
            let kept = self.sought().unwrap_or(most);
            if (self.flying + kept) as f64 > self.congestion.window {
                self.full = true;
            } else if let Some(time) = self.congestion.pause(now, &self.trip) {
                (self.full, self.resume) = (true, Some(time));
            } else {
                data = true;
            }
        } else if !waits && app {
            self.full = false;
        }
        let space = &self.spaces[level as usize];
        let due = space.due.is_some_and(|time| now >= time);
        if !data && !due {
            return;
        }
        let start = out.len();
        let draft = self.begin(level, out);
        let first = out.len();
        let end = most - TAG;
        let mut items = Vec::new();
        self.answer(now, level, out, end, &mut items);
        let least = if level == Level::Initial { SMALLEST } else { 0 };
        if data {
            let before = items.len();
            self.handshake(level, out, end, &mut items);
            if app {
                self.controls(out, end, &mut items);
                self.data(out, end, &mut items);
            }
            if items.len() == before && probe {
                out.push(1);
                items.push(Item::Control(Control::Ping));
            }
        }
        if out.len() == first {
            out.truncate(start);
            return;
        }
        let space = self.space(level);
        space.probes = space.probes.saturating_sub(1);
        draft.pad(out, least);
        self.end(now, draft, items, out);
    }
    /// Whether the other side has an answer to come for several packets. One that gets a single
    /// answer for all that it sent cannot tell whether more would fit (section 13.2.2).
    pub fn owes(&self) -> bool {
        self.spaces[Level::Application as usize].owed > 1
    }
    /// Acknowledge what arrived.
    fn answer(
        &mut self,
        now: Instant,
        level: Level,
        out: &mut Vec<u8>,
        end: usize,
        items: &mut Vec<Item>,
    ) {
        let space = self.space(level);
        let Some((largest, then)) = space.newest.filter(|_| space.owed > 0) else {
            return;
        };
        let delay = (now - then).as_micros() as u64 >> EXPONENT;
        acknowledge(out, &space.seen, delay, end.saturating_sub(out.len()));
        (space.owed, space.due) = (0, None);
        items.push(Item::Ack(largest));
    }
    fn handshake(&mut self, level: Level, out: &mut Vec<u8>, end: usize, items: &mut Vec<Item>) {
        let send = &mut self.space(level).send;
        // The kind, the offset, and the length.
        const HEAD: usize = 1 + 8 + 2;
        while out.len() + HEAD < end {
            let room = end - out.len() - HEAD;
            let Some(part) = send.take(room, u64::MAX) else {
                return;
            };
            out.push(6);
            put(out, part.0);
            put(out, part.1 as u64);
            send.copy(part, out);
            items.push(Item::Crypto(part));
        }
    }
    /// Append the frames that wait.
    fn controls(&mut self, out: &mut Vec<u8>, end: usize, items: &mut Vec<Item>) {
        // A token has fewer bytes than this, and all others have less.
        const LARGEST: usize = 128;
        while out.len() + LARGEST <= end {
            let Some(control) = self.controls.pop_first() else {
                break;
            };
            if self.control(control, out) {
                items.push(Item::Control(control));
            }
        }
    }
    /// Append a frame, unless its time is over.
    fn control(&self, control: Control, out: &mut Vec<u8>) -> bool {
        let mut frame = |numbers: &[u64]| numbers.iter().for_each(|n| put(out, *n));
        match control {
            Control::Done => frame(&[30]),
            Control::Name(number) => {
                let own = self.names.iter().find(|name| name.0 == number);
                let Some((_, id, token)) = own else {
                    return false;
                };
                frame(&[24, number, 0, id.len() as u64]);
                out.extend(id);
                out.extend(token);
            }
            Control::Gift => {
                frame(&[7, self.gift.len() as u64]);
                out.extend(&self.gift);
            }
            Control::Retire(number) => frame(&[25, number]),
            Control::MaxData => frame(&[16, self.window]),
            Control::MaxStreamData(id) => {
                let stream = self.streams.get(&id).filter(|stream| stream.going());
                let Some(stream) = stream else {
                    return false;
                };
                frame(&[17, id, stream.window]);
            }
            Control::MaxStreams(one_way) => {
                let way = usize::from(one_way);
                frame(&[18 + way as u64, self.allowed[way]]);
            }
            Control::Reset(id) => {
                let reset = self.streams.get(&id).and_then(|stream| stream.reset);
                let Some((code, size)) = reset else {
                    return false;
                };
                frame(&[4, id, code, size]);
            }
            Control::Stop(id) => {
                let stream = self.streams.get(&id).filter(|stream| stream.going());
                let Some(code) = stream.and_then(|stream| stream.stopped) else {
                    return false;
                };
                frame(&[5, id, code]);
            }
            Control::Ping => frame(&[1]),
        }
        true
    }
    /// Append the data of streams, those of a lower rank first, until the packet is full.
    fn data(&mut self, out: &mut Vec<u8>, end: usize, items: &mut Vec<Item>) {
        let mut from = 0;
        while let Some(&(rank, _)) = self.ready.range((from, 0)..).next() {
            from = rank + 1;
            let has_turns = rank > 0 && rank % 2 == 0;
            let next = if has_turns { self.served + 1 } else { 0 };
            if !self.data_of(rank, next..u64::MAX, out, end, items)
                || !self.data_of(rank, 0..next, out, end, items)
            {
                return;
            }
        }
    }
    /// The same for some streams of one rank. False means that the packet is full.
    fn data_of(
        &mut self,
        rank: u8,
        mut ids: std::ops::Range<u64>,
        out: &mut Vec<u8>,
        end: usize,
        items: &mut Vec<Item>,
    ) -> bool {
        while let Some(&(_, id)) = self.ready.range((rank, ids.start)..(rank, ids.end)).next() {
            ids.start = id + 1;
            let stream = self.streams.get_mut(&id);
            let send = stream.and_then(|own| Some((own.send.as_mut()?, own.limit)));
            let Some((send, own_limit)) = send else {
                self.ready.remove(&(rank, id));
                continue;
            };
            loop {
                let head = 1 + size(id) + size(send.sent()) + 4;
                let room = end.saturating_sub(out.len() + head);
                let before = send.sent();
                if !send.waits(own_limit) {
                    // Nothing goes until there is more, or a higher limit.
                    self.ready.remove(&(rank, id));
                    break;
                }
                let limit = own_limit.min(before + (self.sent.1 - self.sent.0));
                if room == 0 || !send.waits(limit) {
                    break;
                }
                let Some(part) = send.take(room, limit) else {
                    break;
                };
                self.sent.0 += send.sent() - before;
                out.push(8 | 4 | 2 | u8::from(part.2));
                put(out, id);
                put(out, part.0);
                put(out, part.1 as u64);
                send.copy(part, out);
                items.push(Item::Stream(id, part));
                if rank > 0 {
                    self.served = id;
                }
            }
            if end < out.len() + 8 {
                return false;
            }
        }
        true
    }
    /// Say that the connection is over (section 10.2), with every key that the
    /// other side may have.
    fn farewell(&mut self, out: &mut Vec<u8>) {
        let Some((code, application)) = self.closing else {
            return;
        };
        let has = |level: &Level| self.spaces[*level as usize].keys.is_some();
        let levels = [Level::Initial, Level::Handshake, Level::Application];
        let levels: Vec<Level> = levels.into_iter().filter(has).collect();
        // Section 14.1: a server fills only datagrams that ask for an answer.
        let padded = !self.server && levels.first() == Some(&Level::Initial);
        for (at, &level) in levels.iter().enumerate() {
            let draft = self.begin(level, out);
            if application && level == Level::Application {
                put(out, 29);
                put(out, code);
            } else {
                // Section 10.2.3: no one may read these codes yet.
                let code = if application { code::APPLICATION } else { code };
                out.push(28);
                put(out, code);
                put(out, 0);
            }
            put(out, 0);
            let last = at + 1 == levels.len();
            draft.pad(out, if padded && last { SMALLEST } else { 0 });
            let space = &mut self.spaces[level as usize];
            if let Some(keys) = &space.keys {
                draft.seal(out, &keys.0);
                space.next += 1;
            }
        }
    }
}
