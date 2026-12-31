//! Where a partition goes that a user asked for in rough numbers.
use crate::unit::Place;

/// What partitions are aligned to: their starts lie this many sectors behind a multiple of `size`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grain {
    pub offset: u64,
    pub size: u64,
    /// The sectors of a cylinder, where partitions have to be whole ones, or 1. It matters more
    /// than the others.
    pub whole: u64,
    /// How starts are aligned in a DOS table whose partitions end with cylinders.
    pub old: Option<Old>,
}

/// Where partitions start in a DOS table that counts cylinders: with a cylinder, the first one
/// behind the track of the table, and logical ones behind that of their boot record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Old {
    /// The sectors of a track.
    pub track: u64,
    /// Nothing starts before this sector.
    pub least: u64,
    pub logical: bool,
}

impl Grain {
    /// The aligned partition that is closest to one, and starts and ends in these ranges.
    fn both(self, [first, last]: Span, from: Free, to: Free) -> Option<Span> {
        let own = self.closest_start(first, from)?;
        if let Some(behind) = self.closest(last + 1, [to[0].max(own) + 1, to[1] + 1]) {
            return Some([own, behind - 1]);
        }
        // The end leaves no room for this start, but perhaps for an earlier one.
        let behind = self.closest(last + 1, [to[0] + 1, to[1] + 1])?;
        let own = self.closest_start(first, [from[0], from[1].min(behind - 1)])?;
        Some([own, behind - 1])
    }
    pub const NONE: Self = Self { offset: 0, size: 1, whole: 1, old: None };
    pub fn fits(self, at: u64) -> bool {
        at % self.size == self.offset % self.size
    }
    /// The same for the start of a partition.
    fn closest_start(self, to: u64, [low, high]: [u64; 2]) -> Option<u64> {
        let Some(old) = self.old else {
            return self.closest(to, [low, high]);
        };
        let range = [low.max(old.least), high];
        let size = if old.logical { old.track } else { self.size };
        let found = Self { size, ..Self::NONE }.closest(to, range);
        let first = Some(old.track).filter(|at| !old.logical && low <= *at && *at <= high);
        [found, first].into_iter().flatten().min_by_key(|at| at.abs_diff(to))
    }
    /// The aligned sector in a range that is closest to one.
    fn closest(self, to: u64, [low, high]: [u64; 2]) -> Option<u64> {
        if low > high {
            return None;
        }
        let offset = self.offset % self.size;
        let before = |at: u64| at.checked_sub(offset).map(|n| n / self.size * self.size + offset);
        let to = to.clamp(low, high);
        let below = before(to).filter(|at| *at >= low);
        let above = match self.fits(to) {
            true => Some(to),
            false => Some(before(to).map_or(offset, |at| at + self.size)).filter(|at| *at <= high),
        };
        match (below, above) {
            (Some(a), Some(b)) if to - a <= b - to => Some(a),
            (a, b) => b.or(a),
        }
    }
}

/// Free sectors, or others, the first and the last.
pub type Free = [u64; 2];

/// The first and the last sector of a partition.
pub type Span = [u64; 2];

/// Where new partitions can be.
pub struct Room {
    pub free: Vec<Free>,
    /// The free parts as the user sees them, without the sectors that are usually left to the
    /// table.
    pub shown: Vec<Free>,
    /// The sectors of the partitions. What is neither here nor free is for the table.
    pub used: Vec<Free>,
    /// The sectors of the disk.
    pub sectors: u64,
    /// The first sector of the partition around it all, or 0.
    pub outer: u64,
}

/// Why there is no place for a partition.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Another one is there.
    Taken,
    /// The closest place that there is.
    Closest(Span),
}

fn has([from, to]: Free, at: u64) -> bool {
    (from..=to).contains(&at)
}

impl Room {
    fn find(list: &[Free], at: u64) -> Option<Free> {
        list.iter().find(|part| has(**part, at)).copied()
    }
    /// The part of the disk that a sector is in: free, a partition, or for the table.
    fn part(&self, at: u64) -> Free {
        let found = Self::find(&self.shown, at).or_else(|| Self::find(&self.used, at));
        found.unwrap_or_else(|| {
            let all = || self.shown.iter().chain(&self.used);
            let from = all().filter(|[_, to]| *to < at).map(|[_, to]| to + 1).max();
            let to = all().filter(|[from, _]| *from > at).map(|[from, _]| from - 1).min();
            let (from, to) = (from.unwrap_or(0), to.unwrap_or(self.sectors - 1));
            match self.outer {
                outer if at < outer && outer <= to => [from, outer - 1],
                outer => [from.max(outer.min(at)), to],
            }
        })
    }
    /// The free part for a partition that starts at this sector, or next to it.
    fn free_at(&self, at: u64) -> Option<Free> {
        if let Some(free) = Self::find(&self.free, at) {
            return Some(free);
        }
        // The next ones, if no partition is between.
        let before = self.free.iter().rfind(|free| free[1] < at).copied();
        let before = before.filter(|free| !self.used.iter().any(|p| p[0] > free[1] && p[1] < at));
        let next = self.free.iter().find(|free| free[0] > at).copied();
        match Self::find(&self.used, at) {
            // The first sector of a partition means the end of what is before it.
            Some([from, _]) if from == at => before,
            Some(_) => next,
            None => {
                let next = next.filter(|free| !self.used.iter().any(|p| p[0] > at && p[1] < free[0]));
                next.or(before)
            }
        }
    }
}

/// A sector that a rough number means: the border of a part of the disk if one is as close as
/// the number is rough, or the one that the number says.
fn border(place: &Place, borders: [Option<u64>; 2]) -> u64 {
    let near = |at: &u64| has(place.range, *at);
    borders.into_iter().flatten().find(near).unwrap_or(place.at)
}

/// Where the partition goes: aligned if what the user wrote leaves that open, or as written.
pub fn place(room: &Room, start: &Place, end: &Place, grain: Grain) -> Result<Span, Refused> {
    let (a, b) = (room.part(start.at), room.part(end.at));
    let apart = a != b;
    let first = border(start, [Some(a[0]), apart.then_some(a[1] + 1)]);
    let last = border(end, [Some(b[1]), apart.then_some(b[0].saturating_sub(1))]);
    let [low, high] = room.free_at(first).ok_or(Refused::Taken)?;
    let first = first.clamp(low, high);
    let last = last.clamp(first, high);
    let from = [start.range[0].max(low), start.range[1].min(high)];
    let to = [end.range[0].max(low), end.range[1].min(high)];
    let rule = Grain { size: grain.whole, ..Grain::NONE };
    let closest = || {
        // Cylinders are the rule there, and not only better.
        let rule = if grain.whole > 1 { Some(rule) } else { grain.old.map(|_| grain) };
        let whole = rule.and_then(|rule| rule.both([first, last], [low, high], [low, high]));
        Err(Refused::Closest(whole.unwrap_or([first, last])))
    };
    if !has(from, first) || !has(to, last) {
        return closest();
    }
    let best = grain.both([first, last], from, to);
    match best.filter(|[from, to]| rule.fits(*from) && rule.fits(*to + 1)) {
        Some(best) => Ok(best),
        None if grain.whole == 1 => Ok([first, last]),
        None => rule.both([first, last], from, to).map_or_else(closest, Ok),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit::{self, Shape, Unit};

    /// Where a partition goes on a GPT disk of 200 MiB with one from 100 MiB to 120 MiB.
    fn placed(start: &str, end: &str, size: u64) -> Result<Span, Refused> {
        let shape = Shape { sector: 512, sectors: 409600, heads: 255, track: 63 };
        let read = |text| unit::read(text, Unit::Compact, &shape).unwrap();
        let free = vec![[34, 204799], [245760, 409566]];
        let used = vec![[204800, 245759]];
        let room = Room { shown: free.clone(), free, used, sectors: 409600, outer: 0 };
        let start = read(start);
        place(&room, &start, &read(end).end_of(start.at), Grain { size, ..Grain::NONE })
    }

    /// What parted 3.6 did on a Sun label with cylinders of 128 sectors.
    #[test]
    fn whole_cylinders_go_before_what_is_fast() {
        let shape = Shape { sector: 512, sectors: 409600, heads: 4, track: 32 };
        let room = Room { shown: vec![[0, 409599]], free: vec![[0, 409599]], used: Vec::new(), sectors: 409600, outer: 0 };
        let placed = |start: &str, end: &str| {
            let read = |text| unit::read(text, Unit::Compact, &shape).unwrap();
            let start = read(start);
            place(&room, &start, &read(end).end_of(start.at), Grain { size: 2048, whole: 128, ..Grain::NONE })
        };
        assert_eq!(placed("10M", "50M"), Ok([20480, 98303]));
        assert_eq!(placed("70M", "70.4M"), Ok([136704, 137471]));
        assert_eq!(placed("204801s", "300001s"), Err(Refused::Closest([204800, 300031])));
    }

    #[test]
    fn a_rough_number_leaves_room_to_align() {
        assert_eq!(placed("1MB", "50MB", 2048), Ok([2048, 98303]));
        assert_eq!(placed("1MB", "50MB", 1), Ok([1953, 97656]));
        assert_eq!(placed("5000s", "60000s", 2048), Ok([5000, 60000]));
        // The closest aligned sector is too far from the start of the disk.
        assert_eq!(placed("0%", "40MB", 2048), Ok([34, 78125]));
    }

    #[test]
    fn a_rough_number_at_a_border_means_the_border() {
        assert_eq!(placed("50MB", "105MB", 1), Ok([97656, 204799]));
        assert_eq!(placed("126MB", "100%", 1), Ok([245760, 409566]));
    }

    #[test]
    fn what_is_taken_is_not_given_twice() {
        assert_eq!(placed("110MB", "115MB", 1), Err(Refused::Closest([245760; 2])));
        assert_eq!(placed("50MiB", "150MiB", 1), Err(Refused::Closest([102400, 204799])));
    }
}
