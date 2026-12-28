//! A part of a film, as mp4 gives it (ISO/IEC 14496-12): what is in front of the data is made anew
//! for the samples of that time, and the data go out as they are in the file.
//!
//! A file is a row of boxes, each with its size and its name, and some have others in them. `moov`
//! says of each track how long each sample lasts (`stts`), which ones a player can begin with
//! (`stss`), how much later each is shown than it is read (`ctts`), how large it is (`stsz`), how
//! many are in each chunk (`stsc`), and where the chunks are (`stco` or `co64`).
use crate::reply::read;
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
type Name = [u8; 4];
type Boxes<'b> = [(Name, &'b [u8])];

fn word(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?).into())
}
fn long(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

impl Film<'_> {
    fn fault(&self, text: &str) -> String {
        format!("\"{}\" mp4 {text}", self.name)
    }
    fn missing(&self, kind: &str) -> String {
        format!("no mp4 {kind} atoms were found in \"{}\"", self.name)
    }
    /// The size of the head of a box, its name, and its whole size, where `left` bytes are left.
    fn head(&self, bytes: &[u8], left: u64) -> Result<(u64, Name, u64), String> {
        let (Some(size), Some(kind)) =
            (word(bytes, 0), bytes.get(4..).and_then(<[u8]>::first_chunk))
        else {
            return Err(self.fault("file truncated"));
        };
        let (head, size) = match size {
            // The last box can go on to the end.
            0 => (8, left),
            1 => (
                16,
                long(bytes, 8).ok_or_else(|| self.fault("file truncated"))?,
            ),
            size => (8, size),
        };
        if size < head {
            return Err(self.fault(&format!("atom is too small:{size}")));
        }
        if size > left {
            return Err(self.fault(&format!("atom too large:{size}")));
        }
        Ok((head, *kind, size))
    }
    /// The boxes in a box.
    fn boxes<'b>(&self, mut bytes: &'b [u8]) -> Result<Vec<(Name, &'b [u8])>, String> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let (head, kind, size) = self.head(bytes, bytes.len() as u64)?;
            let (own, rest) = bytes.split_at(size as usize);
            out.push((kind, &own[head as usize..]));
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
    /// A box of the file that is kept in memory.
    fn load(&self, kind: &str, at: u64, size: u64) -> Result<Vec<u8>, String> {
        if size > self.most as u64 {
            let text = format!("{kind} atom is too large:{size}");
            return Err(self.fault(&match kind {
                "moov" => format!("{text}, you may want to increase mp4_max_buffer_size"),
                _ => text,
            }));
        }
        self.bytes(at, size)
    }

    /// Cut the film. None stands for the file as it is, whose `moov` is in front already.
    pub fn cut(&self, wish: &Wish) -> Result<Option<Part>, String> {
        let (mut at, mut ftyp, mut moov, mut has_data) = (0, None, None, false);
        while at < self.size && !(moov.is_some() && has_data) {
            let left = self.size - at;
            let bytes = self.bytes(at, left.min(16))?;
            let (head, kind, size) = self.head(&bytes, left)?;
            match &kind {
                b"ftyp" => ftyp = Some(self.load("ftyp", at + head, size - head)?),
                b"moov" if !has_data && wish.start == 0 && wish.length.is_none() => {
                    return Ok(None)
                }
                b"moov" => moov = Some(self.load("moov", at + head, size - head)?),
                b"mdat" => has_data = true,
                _ => (),
            }
            at += size;
        }
        let moov = moov.ok_or_else(|| self.missing("trak"))?;
        if !has_data {
            return Err(format!("no mp4 mdat atom was found in \"{}\"", self.name));
        }
        let boxes = self.boxes(&moov)?;
        let mut mvhd = None;
        if let Some((_, body)) = boxes.iter().find(|own| own.0 == *b"mvhd") {
            let clock = Clock::of(body, 16).ok_or_else(|| self.fault("mvhd atom too small"))?;
            if clock.duration < clock.ticks(wish.start) {
                return Err(self.fault("start time exceeds file duration"));
            }
            mvhd = Some((*body, clock));
        }
        let scale = mvhd.as_ref().map_or(0, |own| own.1.scale);
        let (mut tracks, mut count) = (Vec::new(), 0);
        for (_, trak) in boxes.iter().filter(|own| own.0 == *b"trak") {
            if let Some(track) = self.track(trak, scale, wish)? {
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
        let mvhd = mvhd.map(|(body, clock)| clock.put(body, wish, 0));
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
    fn track(&self, trak: &[u8], scale: u64, wish: &Wish) -> Result<Option<Track>, String> {
        let own = self.boxes(trak)?;
        let mut front = Vec::new();
        let mut shown = 0;
        if let Some((_, body)) = find(&own, &[b"tkhd"]) {
            let mut clock = Clock::of(body, 20).ok_or_else(|| self.fault("tkhd atom too small"))?;
            clock.scale = scale;
            if wish.start > 0 && clock.duration <= clock.ticks(wish.start) {
                return Ok(None);
            }
            shown = clock.part(wish);
            put(&mut front, b"tkhd", &[&clock.put(body, wish, 0)]);
        }
        let mdia = self.boxes(self.inside(&own, b"mdia")?)?;
        let mdhd = self.inside(&mdia, b"mdhd")?;
        let clock = Clock::of(mdhd, 16).filter(|clock| clock.scale > 0);
        let clock = clock.ok_or_else(|| self.fault("mdhd atom has no time scale"))?;
        let minf = self.boxes(self.inside(&mdia, b"minf")?)?;
        let stbl = self.boxes(self.inside(&minf, b"stbl")?)?;

        // Which samples.
        let durations = self.rows::<2>(self.inside(&stbl, b"stts")?, "stts")?;
        let start = clock.ticks(wish.start);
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
        let count = match wish.length {
            Some(length) => place(&rest, clock.ticks(length).saturating_add(lead)).0,
            None => total(&rest),
        };
        let sizes = self.sizes(self.inside(&stbl, b"stsz")?)?;
        let last = first + count.min(sizes.count().saturating_sub(first));
        let count = last.saturating_sub(first);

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
                let start = chunk.checked_add(sizes.sum(from, low)).ok_or_else(far)?;
                let end = start.checked_add(sizes.sum(low, high)).ok_or_else(far)?;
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
            put(&mut table, b"stsd", &[body]);
        }
        put_rows(&mut table, b"stts", 0, &slice(&rest, 0, count));
        if let Some(keys) = keys {
            let keys = keys.iter().map(|key| u64::from(key[0]));
            let keys = keys.filter(|key| (first + 1..=last).contains(key));
            let keys: Vec<_> = keys.map(|key| [(key - first) as u32]).collect();
            put_rows(&mut table, b"stss", 0, &keys);
        }
        if let Some((_, body)) = find(&stbl, &[b"ctts"]) {
            let shifts = self.rows::<2>(body, "ctts")?;
            // In version 1, a sample can be shown earlier too.
            put_rows(&mut table, b"ctts", body[0], &slice(&shifts, first, count));
        }
        put_rows(&mut table, b"stsc", 0, &layout);
        sizes.put(&mut table, first, last);
        let mut data = Vec::new();
        for name in [
            &[b"vmhd", b"smhd", b"hmhd", b"sthd", b"nmhd"][..],
            &[b"dinf"],
        ] {
            if let Some((kind, body)) = find(&minf, name) {
                put(&mut data, &kind, &[body]);
            }
        }
        if lead > 0 {
            // The version, the only entry with its two times, and the usual speed.
            let list = [
                &[1, 0, 0, 0, 0, 0, 0, 1][..],
                &shown.to_be_bytes(),
                &lead.to_be_bytes(),
            ];
            let mut own = Vec::new();
            put(&mut own, b"elst", &[&list.concat(), &[0, 1, 0, 0]]);
            put(&mut front, b"edts", &[&own]);
        }
        let mut media = Vec::new();
        put(&mut media, b"mdhd", &[&clock.put(mdhd, wish, lead)]);
        if let Some((_, body)) = find(&mdia, &[b"hdlr"]) {
            put(&mut media, b"hdlr", &[body]);
        }
        track.front = vec![
            (*b"trak", front),
            (*b"mdia", media),
            (*b"minf", data),
            (*b"stbl", table),
        ];
        Ok(Some(track))
    }

    /// What is in a box that has to be there.
    fn inside<'b>(&self, boxes: &Boxes<'b>, name: &Name) -> Result<&'b [u8], String> {
        let own = find(boxes, &[name]).map(|own| own.1);
        own.ok_or_else(|| self.missing(&String::from_utf8_lossy(name)))
    }
    /// The rows of a table, which come behind its version and their number.
    fn rows<const N: usize>(&self, body: &[u8], kind: &str) -> Result<Vec<[u32; N]>, String> {
        let count = word(body, 4).and_then(|count| usize::try_from(count).ok());
        let rows = count.and_then(|count| body.get(8..)?.get(..count.checked_mul(4 * N)?));
        let rows = rows.ok_or_else(|| self.fault(&format!("{kind} atom too small")))?;
        let row = |row: &[u8]| {
            let mut words = row
                .as_chunks()
                .0
                .iter()
                .map(|word| u32::from_be_bytes(*word));
            [(); N].map(|()| words.next().unwrap_or(0))
        };
        Ok(rows.chunks_exact(4 * N).map(row).collect())
    }
    fn sizes(&self, body: &[u8]) -> Result<Sizes, String> {
        let small = || self.fault("stsz atom too small");
        let size = word(body, 4).ok_or_else(small)?;
        if size > 0 {
            return Ok(Sizes::Same(size, word(body, 8).ok_or_else(small)?));
        }
        Ok(Sizes::Each(self.rows(&body[4..], "stsz")?))
    }
}

/// The first box with one of these names.
fn find<'b>(boxes: &Boxes<'b>, names: &[&Name]) -> Option<(Name, &'b [u8])> {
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
    /// The bytes of the samples from one to before another, which are both there.
    fn sum(&self, from: u64, to: u64) -> u64 {
        match self {
            Self::Same(size, _) => size * (to - from),
            Self::Each(list) => {
                let list = &list[from as usize..to as usize];
                list.iter().map(|size| u64::from(size[0])).sum()
            }
        }
    }
    fn put(&self, out: &mut Vec<u8>, from: u64, to: u64) {
        match self {
            Self::Same(size, _) => {
                let words = [0, *size as u32, (to - from) as u32].map(u32::to_be_bytes);
                put(out, b"stsz", &[words.as_flattened()]);
            }
            Self::Each(list) => {
                let list = list[from as usize..to as usize].as_flattened();
                let head = [0, 0, list.len() as u32];
                let words: Vec<_> = head
                    .iter()
                    .chain(list)
                    .map(|word| word.to_be_bytes())
                    .collect();
                put(out, b"stsz", &[words.as_flattened()]);
            }
        }
    }
}

/// The time of a box: how many ticks a second has, and how many there are in all.
struct Clock {
    scale: u64,
    duration: u64,
    /// Where the duration is, and how many bytes it has.
    place: (usize, usize),
}
impl Clock {
    /// Read it from a box, where the duration is at this place, and the scale in front of it. In
    /// version 1, the two dates ahead of them and the duration are twice as long.
    fn of(body: &[u8], at: usize) -> Option<Self> {
        let is_wide = *body.first()? == 1;
        let place = if is_wide { (at + 8, 8) } else { (at, 4) };
        let duration = match is_wide {
            true => long(body, place.0),
            false => word(body, place.0),
        };
        Some(Self {
            scale: word(body, place.0 - 4)?,
            duration: duration?,
            place,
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
    fn put(&self, body: &[u8], wish: &Wish, lead: u64) -> Vec<u8> {
        let mut out = body.to_vec();
        let (at, size) = self.place;
        let left = self.part(wish).saturating_add(lead).to_be_bytes();
        out[at..at + size].copy_from_slice(&left[8 - size..]);
        out
    }
}

/// A track that is cut.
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

#[test]
fn sounds_of_one_size() {
    // 9 samples with 2 bytes each in 3 chunks, and 10 samples in a second.
    let words = |list: &[u32]| {
        list.iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let (mut stbl, mut minf, mut mdia, mut trak) = Default::default();
    put_rows(&mut stbl, b"stts", 0, &[[9, 100]]);
    put_rows(&mut stbl, b"stsc", 0, &[[1, 3, 1]]);
    put(&mut stbl, b"stsz", &[&words(&[0, 2, 9])]);
    put_rows(&mut stbl, b"stco", 0, &[[8], [15], [21]]);
    put(&mut minf, b"stbl", &[&stbl]);
    put(&mut mdia, b"mdhd", &[&words(&[0, 0, 0, 1000, 900, 0])]);
    put(&mut mdia, b"minf", &[&minf]);
    put(&mut trak, b"mdia", &[&mdia]);
    let (mut moov, mut bytes) = (Vec::new(), Vec::new());
    put(&mut moov, b"trak", &[&trak]);
    put(&mut bytes, b"mdat", &[b"aabbcc-ddeeffgghhii"]);
    put(&mut bytes, b"moov", &[&moov]);

    let path = std::env::temp_dir().join(format!("teapot-film-{}", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let file = File::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let film = Film {
        file: &file,
        align: 0,
        size: bytes.len() as u64,
        name: "film",
        most: 1000,
    };
    let cut = |start, length| {
        let part = film.cut(&Wish {
            start,
            length,
            from_key: false,
        });
        let part = part.unwrap().unwrap();
        // What a player finds at each place that the table names.
        let out = [&part.head, &bytes[part.from as usize..part.to as usize]].concat();
        let table = part
            .head
            .windows(4)
            .position(|name| name == b"stco")
            .unwrap()
            + 4;
        let count = word(&out, table + 4).unwrap() as usize;
        let place = |number| word(&out, table + 8 + 4 * number).unwrap() as usize;
        let found = (0..count).map(|number| out[place(number)..][..2].to_vec());
        String::from_utf8(found.collect::<Vec<_>>().join(&b' ')).unwrap()
    };
    assert_eq!(cut(0, None), "aa dd gg");
    assert_eq!(cut(100, None), "bb dd gg");
    assert_eq!(cut(500, Some(200)), "ff gg");
}
