//! What is free on a disk with a table, and where a partition of it can end.
use crate::{
    place::{Free, Room},
    unit::{Place, Shape},
};
use bu_part::Table;

/// The free parts of the disk that are worth showing: those in the extended partition, or
/// those outside.
pub fn shown(shape: &Shape, table: &Table, logical: bool) -> Vec<Free> {
    gaps(shape, table, logical, [table.first as u64, table.last as u64])
}

/// The same, where a GPT has all between these two sectors.
fn gaps(shape: &Shape, table: &Table, logical: bool, usable: Free) -> Vec<Free> {
    let [cylinder, track] = [shape.cylinder(), shape.track];
    let [mut from, last] = match table.extended() {
        _ if table.gpt && logical => return Vec::new(),
        _ if table.gpt => usable,
        _ if !logical => [track, shape.sectors - 1],
        Some((_, p)) => [p.start as u64 + track, p.last() as u64],
        None => return Vec::new(),
    };
    let mut free = Vec::new();
    for [start, end] in used(table, logical) {
        // The rest of the cylinder before a logical partition is for its boot record. That
        // of the first one is where the extended partition starts, and it only has the rest
        // of a cylinder with a whole track.
        let record = start.saturating_sub(1) / cylinder * cylinder;
        let start = match logical && (!is_first(table, start) || start - record >= track) {
            true => record,
            false => start,
        };
        if from < start {
            free.push([from, start - 1]);
        }
        from = from.max(end + 1);
    }
    if from <= last {
        free.push([from, last]);
    }
    free
}

/// Where a new partition can be.
pub fn room(shape: &Shape, table: &Table, logical: bool) -> Room {
    let used = used(table, logical);
    // A number near the end of the disk means the end, also where the table stops before that.
    let low = table.low() as u64;
    let shown = gaps(shape, table, logical, [low, shape.sectors - low]);
    let outer = table.extended().filter(|_| logical).map_or(0, |(_, p)| p.start as u64);
    // A logical partition has a sector for its boot record before it. Only the first of them
    // has it where the extended partition starts.
    let record = u64::from(logical);
    let (mut from, last) = match table.extended() {
        _ if !logical => (table.first as u64, table.last as u64),
        Some((_, p)) => (p.start as u64 + 1 + u64::from(!used.is_empty()), p.last() as u64),
        None => return Room { free: Vec::new(), shown, used, sectors: shape.sectors, outer },
    };
    let mut free = Vec::new();
    for &[start, end] in &used {
        let before = if is_first(table, start) { 0 } else { record };
        if from + before < start {
            free.push([from, start - 1 - before]);
        }
        from = from.max(end + 1 + record);
    }
    if from <= last {
        free.push([from, last]);
    }
    Room { free, shown, used, sectors: shape.sectors, outer }
}

/// The last sector for the partition in this slot, whose end is to be there. IS_SHOWN tells that
/// the user wrote the end as it is shown. Without room, the message says why.
pub fn resized(shape: &Shape, table: &Table, slot: usize, end: &Place, is_shown: bool) -> Result<u64, &'static str> {
    const GONE: &str = "Partition doesn't exist.";
    let own = table.slots.get(slot).and_then(Option::as_ref).ok_or(GONE)?;
    let old = [own.start as u64, own.last() as u64];
    // A rough number that was rounded from the end means that end, and an exact one itself.
    let is_rough = end.range[0] < end.range[1];
    if is_shown && is_rough && (end.range[0]..=end.range[1]).contains(&old[1]) {
        return Ok(old[1]);
    }
    let own_is_outer = !table.gpt && own.extended();
    let logical = table.is_logical(slot);
    // The sectors up to the next partition are its own to take.
    let mut room = room(shape, table, logical);
    room.free.retain(|[from, _]| *from > old[1] && *from <= old[1] + 2);
    let most = room.free.first().map_or(old[1], |[_, to]| *to);
    // What is in an extended partition stays in it.
    let inner = table.parts().filter(|(i, _)| own_is_outer && table.is_logical(i - 1));
    let least = inner.map(|(_, p)| p.last() as u64).max().unwrap_or(old[0]);
    let last = end.at.clamp(least, most.max(least));
    if (end.range[0]..=end.range[1]).contains(&last) {
        return Ok(last);
    }
    let after = |part: &Free| part[0] > most && part[0] <= end.range[0];
    let taken = last < end.range[0] && (logical || room.used.iter().any(after));
    Err(match taken {
        true => "Can't have overlapping partitions.",
        false => "Unable to satisfy all constraints on the partition.",
    })
}

/// Whether the logical partition that starts here is the first one that was made.
fn is_first(table: &Table, start: u64) -> bool {
    let first = table.slots.get(4).filter(|_| !table.gpt).and_then(Option::as_ref);
    first.is_some_and(|p| p.start as u64 == start)
}

/// The sectors of the partitions in the extended one, or of the others, in their order.
fn used(table: &Table, logical: bool) -> Vec<Free> {
    let parts = table.parts().filter(|(i, _)| table.gpt || (*i > 4) == logical);
    let mut used: Vec<_> = parts.map(|(_, p)| [p.start as u64, p.last() as u64]).collect();
    used.sort_unstable();
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        place::{place, Grain},
        session::partition,
        unit::{read, Unit, UNITS},
    };

    /// What Debian 13's parted 3.6 made of a few hundred numbers. A line has the bytes of a
    /// sector, the sectors, the heads and the sectors of a track, the unit, the steps, and the
    /// partitions after them: "+" is mkpart with a start and an end, and "=" is resizepart with a
    /// number and an end.
    const NUMBERS: &str = include_str!("../tests/numbers.tsv");

    fn after(shape: &Shape, unit: Unit, steps: &str) -> Option<String> {
        let mut table = Table::new(shape.sectors as usize, true, shape.sector as usize).ok()?;
        table.first = table.low();
        let grain = Grain { size: (1 << 20) / shape.sector, ..Grain::NONE };
        for step in steps.split(", ") {
            let words: Vec<_> = step.split(' ').collect();
            let place_of = |word| read(word, unit, shape).ok();
            if words[0] == "+" {
                let start = place_of(words[1])?;
                let end = place_of(words[2])?.end_of(start.at);
                let room = room(shape, &table, false);
                let span = (end.at >= start.at).then(|| place(&room, &start, &end, grain).ok())??;
                let slot = table.slots.iter().position(Option::is_none)?;
                table.slots[slot] = Some(partition(true, span, String::new()).ok()?);
            } else {
                let slot = words[1].parse::<usize>().ok()? - 1;
                let own = table.slots[slot].as_ref()?;
                let (start, old) = (own.start, own.last() as u64);
                let end = place_of(words[2])?.end_of(start as u64);
                let is_shown = shape.show(old, unit) == words[2];
                let last = resized(shape, &table, slot, &end, is_shown).ok()?;
                // A script does not make a partition shorter.
                let last = Some(last as usize).filter(|_| last >= old)?;
                table.slots[slot].as_mut()?.size = (last + 1).checked_sub(start)?;
            }
        }
        let parts: Vec<_> = table.parts().map(|(_, p)| format!("{}-{}", p.start, p.last())).collect();
        Some(parts.join(" "))
    }

    #[test]
    fn numbers_mean_the_sectors_that_scripts_expect() {
        let mut wrong = Vec::new();
        for line in NUMBERS.lines().filter(|line| !line.starts_with('#')) {
            let words: Vec<_> = line.split('\t').collect();
            let number = |i: usize| words[i].parse::<u64>().unwrap();
            let shape = Shape { sector: number(0), sectors: number(1), heads: number(2), track: number(3) };
            let unit = UNITS.iter().find(|(name, _)| *name == words[4]).unwrap().1;
            let found = after(&shape, unit, words[5]).unwrap_or("error".into());
            if found != words[6] {
                wrong.push(format!("{line}: {found}"));
            }
        }
        assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), NUMBERS.lines().count(), wrong.join("\n"));
    }

    /// The end is shown as 200MiB, and is not there.
    #[test]
    fn an_exact_end_moves_one_that_only_looks_the_same() {
        let shape = Shape { sector: 512, sectors: 1048576, heads: 4, track: 32 };
        let unit = Unit::Bytes(1 << 20);
        assert_eq!(shape.show(409087, unit), "200MiB");
        for end in ["200MiB", "200"] {
            let found = after(&shape, unit, &format!("+ 2048s 409087s, = 1 {end}"));
            assert_eq!(found.as_deref(), Some("2048-409599"), "{end}");
        }
    }

    /// A GPT that ends before its disk does, and begins later than it could.
    #[test]
    fn only_what_the_table_can_use_is_free() {
        let shape = Shape { sector: 512, sectors: 1280, heads: 4, track: 32 };
        let mut table = Table::new(640, true, 512).unwrap();
        (table.first, table.last) = (64, 606);
        table.slots[0] = Some(partition(true, [100, 199], String::new()).unwrap());
        assert_eq!(shown(&shape, &table, false), [[64, 99], [200, 606]]);
        assert_eq!(room(&shape, &table, false).free, [[64, 99], [200, 606]]);
    }
}
