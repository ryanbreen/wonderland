//! A part of a film, as mp4 gives it (ISO/IEC 14496-12): what is in front of the data is made anew
//! for the samples of that time, and the data go out as they are in the file.
//!
//! A file is a row of boxes, each with its size and its name, and some have others in them. `moov`
//! says of each track how long each sample lasts (`stts`), which ones a player can begin with
//! (`stss`), how much later each is shown than it is read (`ctts`), how large it is (`stsz`), how
//! many are in each chunk (`stsc`), and where the chunks are (`stco` or `co64`). `elst` says what of
//! it is shown when, so that a sound can begin later than the pictures.
use crate::{bytes::Bytes, reply::read};
use std::{fs::File, io};

/// What a client asks for.
pub struct Wish {
    /// Where to begin, and how long to go on, in thousandths of a second.
    pub start: u64,
    pub length: Option<u64>,
    /// Whether the first sample of a picture has to be one that needs no other.
    pub from_key: bool,
}
/// What it gets: these bytes, and then a part of the file.
pub struct Part {
    pub head: Vec<u8>,
    pub from: u64,
    pub to: u64,
}
/// A file to cut, with its name for errors, and how much of it may be in memory.
pub struct Film<'a> {
    pub file: &'a File,
    pub align: usize,
    pub size: u64,
    pub name: &'a str,
    pub most: usize,
}
/// How many boxes a film can have in front of its index and its data, and how large the one is that
/// says of what kind it is. A client waits for each of them, and so do all others of its worker.
const MOST: usize = 1000;
const LARGEST: usize = 1024;
type Name = [u8; 4];
type Boxes<'b> = [(Name, Bytes<'b>)];

impl Film<'_> {
    fn fault(&self, text: &str) -> String {
        format!("\"{}\" mp4 {text}", self.name)
    }
    fn missing(&self, kind: &str) -> String {
        format!("no mp4 {kind} atoms were found in \"{}\"", self.name)
    }
    /// The size of the head of a box, its name, and its whole size, where `left` bytes are left.
    fn head(&self, bytes: Bytes, left: u64) -> Result<(u64, Name, u64), String> {
        let (Some(size), Some(kind)) = (bytes.word(0), bytes.name(4)) else {
            return Err(self.fault("file truncated"));
        };
        let (head, size) = match size {
            // The last box can go on to the end.
            0 => (8, left),
            1 => (
                16,
                bytes.long(8).ok_or_else(|| self.fault("file truncated"))?,
            ),
            size => (8, size),
        };
        if size < head {
            return Err(self.fault(&format!("atom is too small:{size}")));
        }
        if size > left {
            return Err(self.fault(&format!("atom too large:{size}")));
        }
        Ok((head, kind, size))
    }
    /// The boxes in a box.
    fn boxes<'b>(&self, mut bytes: Bytes<'b>) -> Result<Vec<(Name, Bytes<'b>)>, String> {
        let mut out = Vec::new();
        while bytes.size() > 0 {
            let (head, kind, size) = self.head(bytes, bytes.size())?;
            let parts = bytes.split(size);
            let parts = parts.and_then(|(own, rest)| Some((own.split(head)?.1, rest)));
            let (own, rest) = parts.ok_or_else(|| self.fault("file truncated"))?;
            out.push((kind, own));
            bytes = rest;
        }
        Ok(out)
    }
    fn bytes(&self, at: u64, count: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let done = read(self.file, at, count as usize, self.align, &mut out);
        done.map_err(|error: io::Error| {
            crate::log::failure("read()", self.name.as_bytes(), &error)
        })?;
        Ok(out)
    }
    /// Take a box of the file that is kept in memory, and that is there once.
    fn load(
        &self,
        own: &mut Option<Vec<u8>>,
        kind: &str,
        (at, size): (u64, u64),
        most: usize,
    ) -> Result<(), String> {
        if own.is_some() {
            return Err(format!("duplicate mp4 {kind} atom in \"{}\"", self.name));
        }
        if size > most as u64 {
            let text = format!("{kind} atom is too large:{size}");
            return Err(self.fault(&match kind {
                "moov" => format!("{text}, you may want to increase mp4_max_buffer_size"),
                _ => text,
            }));
        }
        *own = Some(self.bytes(at, size)?);
        Ok(())
    }

    /// Cut the film. None stands for the file as it is, whose `moov` is in front already.
    pub fn cut(&self, wish: &Wish) -> Result<Option<Part>, String> {
        let (mut at, mut ftyp, mut moov, mut has_data) = (0, None, None, false);
        let mut count = 0;
        while at < self.size && !(moov.is_some() && has_data) {
            count += 1;
            if count > MOST {
                return Err(self.fault(&format!("has no index within its first {MOST} atoms")));
            }
            let left = self.size - at;
            let bytes = self.bytes(at, left.min(16))?;
            let (head, kind, size) = self.head(Bytes::new(&bytes), left)?;
            let place = (at + head, size - head);
            match &kind {
                b"ftyp" => self.load(&mut ftyp, "ftyp", place, LARGEST)?,
                b"moov" if !has_data && wish.start == 0 && wish.length.is_none() => {
                    return Ok(None);
                }
                b"moov" => self.load(&mut moov, "moov", place, self.most)?,
                b"mdat" => has_data = true,
                _ => (),
            }
            at += size;
        }
        let moov = moov.ok_or_else(|| self.missing("trak"))?;
        if !has_data {
            return Err(format!("no mp4 mdat atom was found in \"{}\"", self.name));
        }
        let boxes = self.boxes(Bytes::new(&moov))?;
        let mut mvhd = None;
        if let Some((_, body)) = boxes.iter().find(|own| own.0 == *b"mvhd") {
            let clock = Clock::of(*body, 16).ok_or_else(|| self.fault("mvhd atom too small"))?;
            if clock.duration < clock.ticks(wish.start) {
                return Err(self.fault("start time exceeds file duration"));
            }
            mvhd = Some(clock);
        }
        let scale = mvhd.as_ref().map_or(0, |clock| clock.scale);
        let (mut tracks, mut count) = (Vec::new(), 0);
        for (_, trak) in boxes.iter().filter(|own| own.0 == *b"trak") {
            if let Some(track) = self.track(*trak, scale, wish)? {
                count += 1;
                tracks.extend(Some(track).filter(|track| !track.offsets.is_empty()));
            }
        }
        if count == 0 {
            return Err(self.missing("trak"));
        }
        let from = tracks.iter().map(|track| track.from).min();
        let to = tracks.iter().map(|track| track.to).max();
        let (Some(from), Some(to)) = (from, to) else {
            let name = self.name;
            return Err(format!(
                "no data between start time and end time in \"{name}\""
            ));
        };
        if to > self.size {
            return Err(self.fault("chunks go beyond the end of the file"));
        }

        let mut out = Vec::new();
        if let Some(ftyp) = ftyp {
            put(&mut out, b"ftyp", &[&ftyp]);
        }
        let mvhd = mvhd.map(|clock| clock.put(wish, 0));
        // The offsets depend on the size of what is in front, and that does not depend on them.
        let make = |shift: Option<u64>| {
            let mut moov = Vec::new();
            if let Some(mvhd) = &mvhd {
                put(&mut moov, b"mvhd", &[mvhd]);
            }
            tracks
                .iter()
                .try_for_each(|track| track.put(&mut moov, shift))?;
            Some(moov)
        };
        let far = || format!("too large chunk offset in \"{}\"", self.name);
        let data = to - from;
        let head = if data + 8 > u64::from(u32::MAX) {
            16
        } else {
            8
        };
        let front = out.len() + 8 + make(None).ok_or_else(far)?.len() + head;
        let shift = (front as u64).wrapping_sub(from);
        put(&mut out, b"moov", &[&make(Some(shift)).ok_or_else(far)?]);
        match head {
            8 => out.extend((data as u32 + 8).to_be_bytes()),
            _ => out.extend(1u32.to_be_bytes()),
        }
        out.extend(b"mdat");
        if head == 16 {
            out.extend((data + 16).to_be_bytes());
        }
        Ok(Some(Part {
            head: out,
            from,
            to,
        }))
    }

    /// The part of a track, or nothing for one that is over by then.
    fn track(&self, trak: Bytes, scale: u64, wish: &Wish) -> Result<Option<Track>, String> {
        let own = self.boxes(trak)?;
        let mut head = None;
        if let Some((_, body)) = find(&own, &[b"tkhd"]) {
            let mut clock = Clock::of(body, 20).ok_or_else(|| self.fault("tkhd atom too small"))?;
            clock.scale = scale;
            if wish.start > 0 && clock.duration <= clock.ticks(wish.start) {
                return Ok(None);
            }
            head = Some(clock);
        }
        let mdia = self.boxes(self.inside(&own, b"mdia")?)?;
        let mdhd = self.inside(&mdia, b"mdhd")?;
        let clock = Clock::of(mdhd, 16).filter(|clock| clock.scale > 0);
        let clock = clock.ok_or_else(|| self.fault("mdhd atom has no time scale"))?;
        let minf = self.boxes(self.inside(&mdia, b"minf")?)?;
        let stbl = self.boxes(self.inside(&minf, b"stbl")?)?;

        // Which samples. Those with a list of what is shown when go by that.
        let durations = self.rows::<2>(self.inside(&stbl, b"stts")?, "stts")?;
        let shifts = match find(&stbl, &[b"ctts"]) {
            Some((_, body)) => {
                let rows = self.rows::<2>(body, "ctts")?;
                body.byte(0).map(|version| (version, rows))
            }
            None => None,
        };
        let scales = [scale, clock.scale];
        let mut edits = self.edits(&own).filter(|_| scale > 0);
        if let Some(edits) = &mut edits {
            let end = time(&durations, u64::MAX);
            *edits = shown(edits, wish, scales, end);
        }
        let (mut start, mut end) = (clock.ticks(wish.start), None);
        if let Some(edits) = &edits {
            let parts = edits.iter().filter_map(|edit| {
                let from = edit.begin?;
                // A picture that stays, or a very short time, takes the sample there too.
                let ticks = edit.ticks(edit.length, scales).max(1);
                Some((from, from.saturating_add(ticks)))
            });
            let Some((from, to)) = parts.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) else {
                return Ok(Some(Track::default()));
            };
            // Each sample is shown so much later than it is read, or earlier.
            let shifts = shifts.iter().flat_map(|(_, shifts)| shifts);
            let shifts = shifts.map(|shift| i64::from(shift[1] as i32));
            let (least, most) = shifts.fold((0, 0), |(a, b), own| (own.min(a), own.max(b)));
            // From the start, all of it is there, since what is shown first can need those ahead.
            start = match wish.start {
                0 => 0,
                _ => from.saturating_sub(most as u64),
            };
            if wish.length.is_some() {
                let (last, more) = place(&durations, to.saturating_add(least.unsigned_abs()));
                end = Some(last + u64::from(more > 0));
            }
        }
        let (mut first, late) = place(&durations, start);
        if late > 0 && first == total(&durations) {
            let name = self.name;
            return Err(format!("start time is out mp4 stts samples in \"{name}\""));
        }
        let keys = find(&stbl, &[b"stss"]);
        let keys = keys.map(|(_, body)| self.rows::<1>(body, "stss"));
        let keys = keys.transpose()?;
        let mut lead = 0;
        if let Some(keys) = keys.as_ref().filter(|_| wish.from_key) {
            let mut keys = keys.iter().rev().map(|key| u64::from(key[0]));
            if let Some(key) = keys.find(|key| (1..=first + 1).contains(key)) {
                lead = time(&durations, first) - time(&durations, key - 1);
                first = key - 1;
            }
        }
        let rest = slice(&durations, first, u64::MAX);
        let count = match (end, wish.length) {
            (Some(end), _) => end.saturating_sub(first).min(total(&rest)),
            (None, Some(length)) => place(&rest, clock.ticks(length).saturating_add(lead)).0,
            (None, None) => total(&rest),
        };
        let sizes = self.sizes(self.inside(&stbl, b"stsz")?)?;
        let out = |what: &str| {
            let name = self.name;
            Err(format!("{what} time is out mp4 stsz samples in \"{name}\""))
        };
        if first > sizes.count() || first == sizes.count() && count > 0 {
            return out("start");
        }
        if wish.length.is_some() && first + count > sizes.count() {
            return out("end");
        }
        let count = count.min(sizes.count() - first);
        let last = first + count;

        // Where they are.
        let (kind, body) = find(&stbl, &[b"stco", b"co64"]).ok_or_else(|| self.missing("stco"))?;
        let is_wide = kind == *b"co64";
        let chunks: Vec<u64> = match is_wide {
            true => {
                let rows = self.rows::<2>(body, "co64")?;
                let long = |row: &[u32; 2]| u64::from(row[0]) << 32 | u64::from(row[1]);
                rows.iter().map(long).collect()
            }
            false => {
                let rows = self.rows::<1>(body, "stco")?;
                rows.iter().map(|row| row[0].into()).collect()
            }
        };
        let plan = self.rows::<3>(self.inside(&stbl, b"stsc")?, "stsc")?;
        let mut track = Track {
            front: Vec::new(),
            is_wide,
            offsets: Vec::new(),
            from: u64::MAX,
            to: 0,
        };
        let mut layout: Vec<[u32; 3]> = Vec::new();
        let mut sample = 0;
        for (number, [from, each, kind]) in plan.iter().enumerate() {
            // The numbers begin at 1, and go up.
            let next = plan.get(number + 1).map(|next| next[0] as usize);
            let until = next.map_or(chunks.len(), |next| next.saturating_sub(1));
            let own = (*from as usize)
                .checked_sub(1)
                .and_then(|from| chunks.get(from..until));
            let (Some(own), 1..) = (own, *each) else {
                return Err(self.fault("stsc atom is wrong"));
            };
            for chunk in own {
                let (from, until) = (sample, sample + u64::from(*each));
                sample = until;
                let (low, high) = (from.max(first), until.min(last));
                if low >= high {
                    continue;
                }
                let far = || self.fault("chunk is out of the file");
                let after = |place: u64, from, to| place.checked_add(sizes.sum(from, to)?);
                let start = after(*chunk, from, low).ok_or_else(far)?;
                let end = after(start, low, high).ok_or_else(far)?;
                (track.from, track.to) = (track.from.min(start), track.to.max(end));
                track.offsets.push(start);
                let own = [track.offsets.len() as u32, (high - low) as u32, *kind];
                if layout.last().is_none_or(|last| last[1..] != own[1..]) {
                    layout.push(own);
                }
            }
        }
        if sample < last {
            let name = self.name;
            return Err(format!("end time is out mp4 stco chunks in \"{name}\""));
        }

        // All of it again, for these samples.
        let mut table = Vec::new();
        if let Some((_, body)) = find(&stbl, &[b"stsd"]) {
            put(&mut table, b"stsd", &[body.all()]);
        }
        put_rows(&mut table, b"stts", 0, &slice(&rest, 0, count));
        if let Some(keys) = keys {
            let keys = keys.iter().map(|key| u64::from(key[0]));
            let keys = keys.filter(|key| (first + 1..=last).contains(key));
            let keys: Vec<_> = keys.map(|key| [(key - first) as u32]).collect();
            put_rows(&mut table, b"stss", 0, &keys);
        }
        if let Some((version, shifts)) = shifts {
            // In version 1, a sample can be shown earlier too.
            put_rows(&mut table, b"ctts", version, &slice(&shifts, first, count));
        }
        put_rows(&mut table, b"stsc", 0, &layout);
        let done = sizes.put(&mut table, first, last);
        done.ok_or_else(|| self.fault("stsz atom too small"))?;
        let mut data = Vec::new();
        for name in [
            &[b"vmhd", b"smhd", b"hmhd", b"sthd", b"nmhd"][..],
            &[b"dinf"],
        ] {
            if let Some((kind, body)) = find(&minf, name) {
                put(&mut data, &kind, &[body.all()]);
            }
        }
        let base = time(&durations, first);
        let mdhd = match &edits {
            Some(_) => clock.set(time(&durations, last) - base),
            None => clock.put(wish, lead),
        };
        let mut front = Vec::new();
        let mut length = 0;
        if let Some(clock) = head {
            length = match &edits {
                Some(edits) => edits
                    .iter()
                    .fold(0, |all, edit| edit.length.saturating_add(all)),
                None => clock.part(wish),
            };
            put(&mut front, b"tkhd", &[&clock.set(length)]);
        }
        let edits = match edits {
            Some(mut edits) => {
                for begin in edits.iter_mut().filter_map(|edit| edit.begin.as_mut()) {
                    *begin = begin.saturating_sub(base);
                }
                edits
            }
            None if lead > 0 => vec![Edit {
                length,
                begin: Some(lead),
                rate: Edit::USUAL,
            }],
            None => Vec::new(),
        };
        if !edits.is_empty() {
            let mut own = Vec::new();
            put(&mut own, b"elst", &[&Edit::list(&edits)]);
            put(&mut front, b"edts", &[&own]);
        }
        let mut media = Vec::new();
        put(&mut media, b"mdhd", &[&mdhd]);
        if let Some((_, body)) = find(&mdia, &[b"hdlr"]) {
            put(&mut media, b"hdlr", &[body.all()]);
        }
        track.front = vec![
            (*b"trak", front),
            (*b"mdia", media),
            (*b"minf", data),
            (*b"stbl", table),
        ];
        Ok(Some(track))
    }

    /// The list of what of a track is shown when. One that is damaged counts as none.
    fn edits(&self, track: &Boxes) -> Option<Vec<Edit>> {
        let own = self.boxes(find(track, &[b"edts"])?.1).ok()?;
        let list = find(&own, &[b"elst"])?.1;
        let edit = |length, begin, rate| {
            Some(Edit {
                length,
                begin,
                // None goes backwards.
                rate: i32::try_from(rate).ok()?.unsigned_abs(),
            })
        };
        let long = |high, low| u64::from(high) << 32 | u64::from(low);
        let edits: Option<Vec<_>> = match list.byte(0)? {
            1 => {
                let row = |[a, b, c, d, rate]: [u32; 5]| {
                    edit(long(a, b), u64::try_from(long(c, d) as i64).ok(), rate)
                };
                list.rows(4)?.into_iter().map(row).collect()
            }
            _ => {
                let row = |[length, begin, rate]: [u32; 3]| {
                    edit(length.into(), u64::try_from(begin as i32).ok(), rate)
                };
                list.rows(4)?.into_iter().map(row).collect()
            }
        };
        edits.filter(|edits| !edits.is_empty())
    }
    /// What is in a box that has to be there.
    fn inside<'b>(&self, boxes: &Boxes<'b>, name: &Name) -> Result<Bytes<'b>, String> {
        let own = find(boxes, &[name]).map(|own| own.1);
        own.ok_or_else(|| self.missing(&String::from_utf8_lossy(name)))
    }
    /// The rows of a table, which come behind its version and their number.
    fn rows<const N: usize>(&self, body: Bytes, kind: &str) -> Result<Vec<[u32; N]>, String> {
        let rows = body.rows(4);
        rows.ok_or_else(|| self.fault(&format!("{kind} atom too small")))
    }
    fn sizes(&self, body: Bytes) -> Result<Sizes, String> {
        let sizes = body.word(4).and_then(|size| match size {
            0 => body.rows(8).map(Sizes::Each),
            size => Some(Sizes::Same(size, body.word(8)?)),
        });
        sizes.ok_or_else(|| self.fault("stsz atom too small"))
    }
}

/// The first box with one of these names.
fn find<'b>(boxes: &Boxes<'b>, names: &[&Name]) -> Option<(Name, Bytes<'b>)> {
    boxes.iter().find(|own| names.contains(&&own.0)).copied()
}

/// How large the samples are.
enum Sizes {
    /// All have this size, and there are so many.
    Same(u64, u64),
    Each(Vec<[u32; 1]>),
}
impl Sizes {
    fn count(&self) -> u64 {
        match self {
            Self::Same(_, count) => *count,
            Self::Each(list) => list.len() as u64,
        }
    }
    /// The bytes of the samples from one to before another, if both are there.
    fn sum(&self, from: u64, to: u64) -> Option<u64> {
        match self {
            Self::Same(size, _) => size.checked_mul(to.checked_sub(from)?),
            Self::Each(list) => {
                let list = list.get(from as usize..to as usize)?;
                Some(list.iter().map(|size| u64::from(size[0])).sum())
            }
        }
    }
    fn put(&self, out: &mut Vec<u8>, from: u64, to: u64) -> Option<()> {
        let (size, list) = match self {
            Self::Same(size, _) => (*size as u32, &[][..]),
            Self::Each(list) => (0, list.get(from as usize..to as usize)?),
        };
        let head = [0, size, to.checked_sub(from)? as u32];
        let words = head.iter().chain(list.as_flattened());
        let words: Vec<_> = words.map(|word| word.to_be_bytes()).collect();
        put(out, b"stsz", &[words.as_flattened()]);
        Some(())
    }
}

/// The time of a box: how many ticks a second has, and how many there are in all.
struct Clock<'b> {
    scale: u64,
    duration: u64,
    is_wide: bool,
    /// What is in front of the duration, and behind it.
    front: Bytes<'b>,
    back: Bytes<'b>,
}
impl<'b> Clock<'b> {
    /// Read it from a box, where the duration is at this place, and the scale in front of it. In
    /// version 1, the two dates ahead of them and the duration are twice as long.
    fn of(body: Bytes<'b>, at: usize) -> Option<Self> {
        let is_wide = body.byte(0)? == 1;
        let (at, size) = if is_wide { (at + 8, 8) } else { (at, 4) };
        let duration = match is_wide {
            true => body.long(at),
            false => body.word(at),
        };
        let (front, rest) = body.split(at as u64)?;
        Some(Self {
            scale: body.word(at - 4)?,
            duration: duration?,
            is_wide,
            front,
            back: rest.split(size)?.1,
        })
    }
    fn ticks(&self, time: u64) -> u64 {
        time.saturating_mul(self.scale) / 1000
    }
    /// How much of the duration is left.
    fn part(&self, wish: &Wish) -> u64 {
        let rest = self.duration.saturating_sub(self.ticks(wish.start));
        wish.length
            .map_or(rest, |length| rest.min(self.ticks(length)))
    }
    /// The box with what is left, and with some more in front.
    fn put(&self, wish: &Wish, lead: u64) -> Vec<u8> {
        self.set(self.part(wish).saturating_add(lead))
    }
    /// The box with this duration.
    fn set(&self, duration: u64) -> Vec<u8> {
        let mut out = self.front.all().to_vec();
        match self.is_wide {
            true => out.extend(duration.to_be_bytes()),
            false => out.extend((duration as u32).to_be_bytes()),
        }
        out.extend(self.back.all());
        out
    }
}

/// What a track shows for some time (section 8.6.6).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Edit {
    /// How long, in ticks of the film.
    length: u64,
    /// From where on, in ticks of the track, or nothing at all.
    begin: Option<u64>,
    /// How fast, in parts of 65536. With 0, the same picture stays.
    rate: u32,
}
impl Edit {
    const USUAL: u32 = 1 << 16;
    /// How far the track goes in this time, by how many ticks the film and the track have.
    fn ticks(&self, time: u64, [film, track]: [u64; 2]) -> u64 {
        let ticks = u128::from(time) * u128::from(track) * u128::from(self.rate);
        (ticks / u128::from(film) >> 16)
            .try_into()
            .unwrap_or(u64::MAX)
    }
    fn list(edits: &[Self]) -> Vec<u8> {
        let mut out = vec![1, 0, 0, 0];
        out.extend((edits.len() as u32).to_be_bytes());
        for edit in edits {
            out.extend(edit.length.to_be_bytes());
            out.extend(edit.begin.unwrap_or(u64::MAX).to_be_bytes());
            out.extend(edit.rate.to_be_bytes());
        }
        out
    }
}
/// What is left of a list for the time that a client asks for, in a track with so many ticks.
fn shown(edits: &[Edit], wish: &Wish, scales: [u64; 2], end: u64) -> Vec<Edit> {
    let ticks = |time: u64| time.saturating_mul(scales[0]) / 1000;
    let from = ticks(wish.start);
    let to = wish.length.map(|length| from.saturating_add(ticks(length)));
    let (mut at, mut out) = (0u64, Vec::new());
    for (number, edit) in edits.iter().enumerate() {
        let mut edit = *edit;
        // The last one can go on to the end without a word of how long that is.
        if let (0, Some(begin)) = (edit.length, edit.begin) {
            if number + 1 == edits.len() {
                let [film, track] = scales.map(u128::from);
                let left = u128::from(end.saturating_sub(begin)) * film / track;
                edit.length = left.try_into().unwrap_or(u64::MAX);
            }
        }
        let next = at.saturating_add(edit.length);
        let (first, last) = (at.max(from), next.min(to.unwrap_or(u64::MAX)));
        if first < last {
            let skipped = edit.ticks(first - at, scales);
            out.push(Edit {
                length: last - first,
                begin: edit.begin.map(|begin| begin.saturating_add(skipped)),
                ..edit
            });
        }
        at = next;
    }
    out
}

/// A track that is cut. One without chunks has nothing to show.
#[derive(Default)]
struct Track {
    /// What each of its boxes begins with, from the outer one to the inner one.
    front: Vec<(Name, Vec<u8>)>,
    is_wide: bool,
    /// Where its chunks are in the file, and what is between the first and the last byte of them.
    offsets: Vec<u64>,
    from: u64,
    to: u64,
}
impl Track {
    /// Append it, with its chunks so much further on, or nowhere yet. None is a place that has no
    /// room in the table.
    fn put(&self, out: &mut Vec<u8>, shift: Option<u64>) -> Option<()> {
        let mut own = Vec::new();
        let place = |offset: &u64| shift.map_or(0, |shift| offset.wrapping_add(shift));
        let places = self.offsets.iter().map(place);
        let mut table = vec![0; 4];
        table.extend((self.offsets.len() as u32).to_be_bytes());
        if self.is_wide {
            places.for_each(|place| table.extend(place.to_be_bytes()));
        } else {
            for place in places {
                table.extend(u32::try_from(place).ok()?.to_be_bytes());
            }
        }
        put(
            &mut own,
            if self.is_wide { b"co64" } else { b"stco" },
            &[&table],
        );
        for (kind, front) in self.front.iter().rev() {
            let inner = std::mem::take(&mut own);
            put(&mut own, kind, &[front, &inner]);
        }
        out.extend(own);
        Some(())
    }
}

/// Append a box.
fn put(out: &mut Vec<u8>, kind: &Name, parts: &[&[u8]]) {
    let size = 8 + parts.iter().map(|part| part.len()).sum::<usize>();
    out.extend((size as u32).to_be_bytes());
    out.extend(kind);
    parts.iter().for_each(|part| out.extend(*part));
}
fn put_rows<const N: usize>(out: &mut Vec<u8>, kind: &Name, version: u8, rows: &[[u32; N]]) {
    let head = [u32::from(version) << 24, rows.len() as u32];
    let words = head.iter().chain(rows.as_flattened());
    let words: Vec<_> = words.map(|word| word.to_be_bytes()).collect();
    put(out, kind, &[words.as_flattened()]);
}

/// How many samples there are in runs of a number and a value.
fn total(runs: &[[u32; 2]]) -> u64 {
    runs.iter().map(|run| u64::from(run[0])).sum()
}
/// The sample at a time, by the runs of durations, and the time from its start on.
fn place(runs: &[[u32; 2]], mut time: u64) -> (u64, u64) {
    let mut sample = 0;
    for [count, each] in runs {
        let all = u64::from(*count) * u64::from(*each);
        if time < all {
            return (sample + time / u64::from(*each), time % u64::from(*each));
        }
        time -= all;
        sample += u64::from(*count);
    }
    (sample, time)
}
/// The time at which a sample begins.
fn time(runs: &[[u32; 2]], sample: u64) -> u64 {
    let part = slice(runs, 0, sample);
    let time = |run: &[u32; 2]| u64::from(run[0]) * u64::from(run[1]);
    part.iter().map(time).fold(0, u64::saturating_add)
}
/// The runs of some of the samples.
fn slice(runs: &[[u32; 2]], mut from: u64, mut count: u64) -> Vec<[u32; 2]> {
    let mut out = Vec::new();
    for [own, value] in runs {
        let own = u64::from(*own);
        let skipped = from.min(own);
        from -= skipped;
        let taken = (own - skipped).min(count);
        count -= taken;
        if taken > 0 {
            out.push([taken as u32, *value]);
        }
    }
    out
}

/// A film with nothing but what a track needs, whose samples last 100 ticks of 1000, and are in three
/// chunks in front of the index, as FRONT is.
#[cfg(test)]
fn example(front: &[u8], sizes: &[u32], edits: &[Edit]) -> Vec<u8> {
    let words = |list: &[u32]| {
        list.iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let (mut stbl, mut minf, mut mdia, mut trak) = Default::default();
    put_rows(&mut stbl, b"stts", 0, &[[9, 100]]);
    put_rows(&mut stbl, b"stsc", 0, &[[1, 3, 1]]);
    put(&mut stbl, b"stsz", &[&words(sizes)]);
    let places = [8, 15, 21].map(|place| [front.len() as u32 + place]);
    put_rows(&mut stbl, b"stco", 0, &places);
    put(&mut minf, b"stbl", &[&stbl]);
    put(&mut mdia, b"mdhd", &[&words(&[0, 0, 0, 1000, 900, 0])]);
    put(&mut mdia, b"minf", &[&minf]);
    if !edits.is_empty() {
        let mut own = Vec::new();
        put(&mut own, b"elst", &[&Edit::list(edits)]);
        put(&mut trak, b"edts", &[&own]);
    }
    put(&mut trak, b"mdia", &[&mdia]);
    let (mut moov, mut bytes) = (Vec::new(), front.to_vec());
    put(&mut moov, b"mvhd", &[&words(&[0, 0, 0, 500, 700, 0])]);
    put(&mut moov, b"trak", &[&trak]);
    put(&mut bytes, b"mdat", &[b"aabbcc-ddeeffgghhii"]);
    put(&mut bytes, b"moov", &[&moov]);
    bytes
}
/// A file with these bytes that has no name any more.
#[cfg(test)]
fn file(bytes: &[u8]) -> File {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let number = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let name = format!("teapot-film-{}-{number}", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, bytes).unwrap();
    let file = File::options().read(true).write(true).open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    file
}
#[cfg(test)]
fn film(file: &File, size: usize) -> Film<'_> {
    Film {
        file,
        align: 0,
        size: size as u64,
        name: "film",
        most: 2000,
    }
}
/// What of a film a player finds at each place that the table names, and the list of what it shows.
#[cfg(test)]
fn cut(bytes: &[u8], start: u64, length: Option<u64>) -> Result<(String, Vec<u8>), String> {
    let wish = Wish {
        start,
        length,
        from_key: false,
    };
    let part = film(&file(bytes), bytes.len()).cut(&wish)?.unwrap();
    let out = [&part.head, &bytes[part.from as usize..part.to as usize]].concat();
    let table = |name: &Name| {
        let place = part.head.windows(4).position(|own| own == name)?;
        let size = Bytes::new(&part.head).word(place - 4).unwrap() as usize;
        Some(&part.head[place + 4..place - 4 + size])
    };
    let places = table(b"stco").unwrap()[8..].chunks_exact(4);
    let found =
        places.map(|place| out[Bytes::new(place).word(0).unwrap() as usize..][..2].to_vec());
    let found = String::from_utf8(found.collect::<Vec<_>>().join(&b' ')).unwrap();
    Ok((found, table(b"elst").unwrap_or_default().to_vec()))
}
#[test]
fn sounds_of_one_size() {
    // 9 samples with 2 bytes each in 3 chunks, and 10 samples in a second.
    let film = example(b"", &[0, 2, 9], &[]);
    let cut = |start, length| cut(&film, start, length).unwrap();
    assert_eq!(cut(0, None), ("aa dd gg".into(), Vec::new()));
    assert_eq!(cut(100, None).0, "bb dd gg");
    assert_eq!(cut(500, Some(200)).0, "ff gg");
}
/// A track that begins later than others still does so, by as much as is left of that time.
#[test]
fn what_is_shown_when() {
    let edit = |length, begin| Edit {
        length,
        begin,
        rate: Edit::USUAL,
    };
    // Half a second with nothing, and then all but the first sample. The film has 500 ticks.
    let film = example(b"", &[0, 2, 9], &[edit(250, None), edit(400, Some(100))]);
    let cut = |start, length| cut(&film, start, length).unwrap();
    for (start, length, places, edits) in [
        (0, None, "aa dd gg", &[(250, None), (400, Some(100))][..]),
        (200, None, "bb dd gg", &[(150, None), (400, Some(0))]),
        // 0.1 s behind the second sample is the third.
        (600, None, "cc dd gg", &[(350, Some(0))]),
        (650, Some(100), "cc dd", &[(50, Some(50))]),
        (300, Some(300), "bb", &[(100, None), (50, Some(0))]),
    ] {
        let edits: Vec<_> = edits.iter().map(|own| edit(own.0, own.1)).collect();
        let want = (places.to_owned(), Edit::list(&edits));
        assert_eq!(cut(start, length), want, "{start}");
    }
    // The last one goes on to the end, and a picture stays while the time goes on.
    let still = Edit {
        rate: 0,
        ..edit(100, Some(300))
    };
    let wish = Wish {
        start: 100,
        length: None,
        from_key: false,
    };
    let left = shown(&[still, edit(0, Some(300))], &wish, [500, 1000], 900);
    assert_eq!(
        left,
        [
            Edit {
                length: 50,
                ..still
            },
            edit(300, Some(300))
        ]
    );
    // A part of the time in which a picture stays has that picture.
    let still = |length, begin| Edit {
        length,
        begin: Some(begin),
        rate: 0,
    };
    let film = example(b"", &[0, 2, 9], &[still(250, 300)]);
    let want = ("dd".to_owned(), Edit::list(&[still(100, 0)]));
    assert_eq!(self::cut(&film, 100, Some(200)).unwrap(), want);
}
#[test]
fn films_that_are_damaged() {
    let wrong = |film: &[u8], start, length| cut(film, start, length).unwrap_err();
    let short = example(b"", &[0, 0, 3, 2, 2, 2], &[]);
    let text = "time is out mp4 stsz samples in \"film\"";
    assert_eq!(wrong(&short, 500, None), format!("start {text}"));
    assert_eq!(wrong(&short, 200, Some(400)), format!("end {text}"));
    assert_eq!(cut(&short, 200, None).unwrap().0, "cc");
    let free = |count| example(&b"\0\0\0\x08free".repeat(count), &[0, 2, 9], &[]);
    assert_eq!(cut(&free(MOST - 2), 0, None).unwrap().0, "aa dd gg");
    assert!(wrong(&free(MOST - 1), 0, None).contains("within its first 1000 atoms"));
    let two = example(b"\0\0\0\x08ftyp\0\0\0\x08ftyp", &[0, 2, 9], &[]);
    assert!(wrong(&two, 0, None).starts_with("duplicate mp4 ftyp atom"));
}

/// Where the boxes of a film are that is in order, those in others too.
#[cfg(test)]
fn places(film: &[u8], mut at: usize, end: usize, out: &mut Vec<std::ops::Range<usize>>) {
    while at < end {
        let next = at + Bytes::new(film).word(at).unwrap() as usize;
        out.push(at..next);
        if [b"moov", b"trak", b"edts", b"mdia", b"minf", b"stbl"].contains(&&name(film, at)) {
            places(film, at + 8, next, out);
        }
        at = next;
    }
}
#[cfg(test)]
fn name(film: &[u8], at: usize) -> Name {
    Bytes::new(film).name(at + 4).unwrap()
}
/// A film with other bytes at a place, where the boxes around them have the size that fits.
#[cfg(test)]
fn change(film: &[u8], place: std::ops::Range<usize>, bytes: &[u8]) -> Vec<u8> {
    let (mut out, mut boxes) = (film.to_vec(), Vec::new());
    places(film, 0, film.len(), &mut boxes);
    for own in boxes {
        if own.start + 8 <= place.start && place.end <= own.end {
            let size = (own.len() - place.len() + bytes.len()) as u32;
            out[own.start..][..4].copy_from_slice(&size.to_be_bytes());
        }
    }
    out.splice(place, bytes.iter().copied());
    out
}
/// Whatever is in a film, its client gets an answer or an error, and the worker goes on.
#[test]
fn films_with_anything_in_them() {
    use std::os::unix::fs::FileExt;
    let words =
        |list: &[u32]| -> Vec<u8> { list.iter().flat_map(|own| own.to_be_bytes()).collect() };
    // A film with every box that is looked at, and one where they are in their other version.
    let edits = [
        (100, None, 1 << 16),
        (100, Some(300), 0),
        (500, Some(0), 1 << 16),
    ];
    let edits = edits.map(|(length, begin, rate)| Edit {
        length,
        begin,
        rate,
    });
    let sizes = [&[0, 0, 9][..], &[2; 9]].concat();
    let mut narrow = example(b"\0\0\0\x0cftypisom", &sizes, &edits);
    let find = |film: &[u8], kind: &Name| {
        let mut boxes = Vec::new();
        places(film, 0, film.len(), &mut boxes);
        boxes.into_iter().find(|own| name(film, own.start) == *kind)
    };
    for (parent, kind, body) in [
        (b"stbl", b"ctts", &[1 << 24, 2, 4, 100, 5, 0][..]),
        (b"stbl", b"stss", &[0, 2, 1, 4]),
        (b"stbl", b"stsd", &[0, 0]),
        (b"minf", b"vmhd", &[1, 0, 0]),
        (b"minf", b"dinf", &[]),
        (b"mdia", b"hdlr", &[0, 0, 0]),
        (b"trak", b"tkhd", &[0, 0, 0, 1, 0, 700, 0]),
    ] {
        let at = find(&narrow, parent).unwrap().start + 8;
        let mut own = Vec::new();
        put(&mut own, kind, &[&words(body)]);
        narrow = change(&narrow, at..at, &own);
    }
    let mut wide = narrow.clone();
    for (old, kind, body) in [
        (b"mvhd", b"mvhd", &[1 << 24, 0, 0, 0, 0, 500, 0, 700, 0][..]),
        (b"tkhd", b"tkhd", &[1 << 24, 0, 0, 0, 0, 1, 0, 0, 700, 0]),
        (b"mdhd", b"mdhd", &[1 << 24, 0, 0, 0, 0, 1000, 0, 900, 0]),
        (b"stco", b"co64", &[0, 3, 0, 20, 0, 27, 0, 33]),
        (b"stsz", b"stsz", &[0, 2, 9]),
    ] {
        let mut own = Vec::new();
        put(&mut own, kind, &[&words(body)]);
        wide = change(&wide, find(&wide, old).unwrap(), &own);
    }
    let old = [0, 3, 100, u32::MAX, 1 << 16, 100, 300, 0, 500, 0, 1 << 16];
    let mut own = Vec::new();
    put(&mut own, b"elst", &[&words(&old)]);
    narrow = change(&narrow, find(&narrow, b"elst").unwrap(), &own);

    let wishes = [
        (0, None, false),
        (300, Some(200), false),
        (900, Some(300), true),
    ];
    let wishes = wishes.map(|(start, length, from_key)| Wish {
        start,
        length,
        from_key,
    });
    let (mut answers, mut errors) = (0, 0);
    let mut ask = |file: &File, size: usize| {
        for wish in &wishes {
            match film(file, size).cut(wish) {
                Ok(part) => {
                    let is_there = |part: Part| part.from <= part.to && part.to <= size as u64;
                    assert!(part.is_none_or(is_there));
                    answers += 1;
                }
                Err(text) => {
                    assert!(text.contains("\"film\""), "{text}");
                    errors += 1;
                }
            }
        }
        errors
    };
    for good in [narrow, wide] {
        let own = file(&good);
        let before = ask(&own, 0);
        assert_eq!(ask(&own, good.len()), before, "the film itself");
        // Each byte and each four of them, and the end of the file at each.
        for at in 0..good.len() {
            for bytes in [
                &[0][..],
                &[1],
                &[0x7f],
                &[0xff],
                &[0; 4],
                &[0, 0, 0, 1],
                &[0x7f, 0xff, 0xff, 0xff],
                &[0xff; 4],
            ] {
                let bytes = &bytes[..bytes.len().min(good.len() - at)];
                own.write_all_at(bytes, at as u64).unwrap();
                ask(&own, good.len());
                own.write_all_at(&good[at..][..bytes.len()], at as u64)
                    .unwrap();
            }
            ask(&own, at);
        }
        // Each box with less in it, down to nothing, and with nothing but zeros.
        let mut boxes = Vec::new();
        places(&good, 0, good.len(), &mut boxes);
        for place in boxes {
            let body = place.start + 8..place.end;
            for end in body.clone() {
                let less = change(&good, end..place.end, b"");
                ask(&file(&less), less.len());
            }
            let zeros = change(&good, body.clone(), &vec![0; body.len()]);
            ask(&file(&zeros), zeros.len());
        }
    }
    assert!(answers > 1000 && errors > 1000, "{answers} and {errors}");
}
