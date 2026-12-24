//! The datagrams that a connection sends.
use super::*;
use crate::packet::{Draft, TAG};
use crate::wire::{acknowledge, put, size};

impl Connection {
    /// Build the next datagram, if there is something to send now.
    pub fn send(&mut self, now: Instant, out: &mut Vec<u8>) -> bool {
        out.clear();
        if std::mem::take(&mut self.says) {
            self.farewell(out);
            return !out.is_empty();
        }
        if self.over.is_some() || self.closing.is_some() {
            return false;
        }
        // Section 8.1: a server sends no more than three times what came
        // from an address that could be anyone's.
        let most = self.path.size.max(SMALLEST);
        if self.server && !self.validated && self.counts.1 + most > 3 * self.counts.0 {
            return false;
        }
        self.resume = None;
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
    /// Find out whether the path carries larger datagrams (section 14.3), once
    /// there is so much to send that this helps.
    fn search(&mut self, now: Instant, out: &mut Vec<u8>) -> bool {
        const MUCH: u64 = 65536;
        let Some(&size) = self.path.sizes.front() else {
            return false;
        };
        let fits = self.flying as f64 + size as f64 <= self.congestion.window;
        if self.path.trying || self.sent.0 < MUCH || !fits {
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
        let mut streams = self.streams.values();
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
        if space.keys.is_none() || app && !self.complete {
            return;
        }
        let probe = space.probes > 0;
        let mut data = probe;
        if waits && !probe {
            if (self.flying + most) as f64 > self.congestion.window {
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
        let mut least = if level == Level::Initial { SMALLEST } else { 0 };
        if data {
            let before = items.len();
            self.handshake(level, out, end, &mut items);
            if app {
                if self.controls(out, end, &mut items) {
                    // Section 8.2.2.
                    least = SMALLEST;
                }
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
    /// Append the frames that wait. The result tells whether one of them wants
    /// a full datagram.
    fn controls(&mut self, out: &mut Vec<u8>, end: usize, items: &mut Vec<Item>) -> bool {
        const LARGEST: usize = 1 + 3 * 8;
        let mut full = false;
        while out.len() + LARGEST <= end {
            let Some(control) = self.controls.pop_first() else {
                break;
            };
            if self.control(control, out) {
                items.push(Item::Control(control));
            }
            full |= matches!(control, Control::Response(_));
        }
        full
    }
    /// Append a frame, unless its time is over.
    fn control(&self, control: Control, out: &mut Vec<u8>) -> bool {
        let mut frame = |numbers: &[u64]| numbers.iter().for_each(|n| put(out, *n));
        match control {
            Control::Done => frame(&[30]),
            Control::Response(data) => {
                out.push(27);
                out.extend(data);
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
    /// Append the data of streams. Those that go one way come first, as they
    /// carry little and what the others need. The others take turns.
    fn data(&mut self, out: &mut Vec<u8>, end: usize, items: &mut Vec<Item>) {
        let next = self.served + 1;
        for (one_way, ids) in [(2, 0..u64::MAX), (0, next..u64::MAX), (0, 0..next)] {
            for (&id, stream) in self.streams.range_mut(ids) {
                let Some(send) = stream.send.as_mut().filter(|_| id & 2 == one_way) else {
                    continue;
                };
                loop {
                    let head = 1 + size(id) + size(send.sent()) + 4;
                    let room = end.saturating_sub(out.len() + head);
                    let before = send.sent();
                    let limit = stream.limit.min(before + (self.sent.1 - self.sent.0));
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
                    if one_way == 0 {
                        self.served = id;
                    }
                }
            }
        }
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
        let padded = levels.first() == Some(&Level::Initial);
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
