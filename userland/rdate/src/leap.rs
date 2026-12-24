//! The leap seconds in a TZif file, RFC 9636 section 3.
use std::{fs::File, io::Read};

/// The zone of UTC whose clock counts leap seconds.
const FILE: &str = "/usr/share/zoneinfo/right/UTC";

/// The leap seconds up to a time in seconds since 1970, if the file has any.
pub(crate) fn seconds(time: i64) -> Option<i64> {
    let mut data = Vec::new();
    File::open(FILE)
        .ok()?
        .take(1 << 20)
        .read_to_end(&mut data)
        .ok()?;
    count(&data, time)
}

fn count(data: &[u8], time: i64) -> Option<i64> {
    let header = |at: usize| -> Option<[usize; 6]> {
        let bytes = data.get(at..at + 44).filter(|h| h.starts_with(b"TZif"))?;
        let word = |i: usize| u32::from_be_bytes([0, 1, 2, 3].map(|k| bytes[20 + 4 * i + k]));
        Some([0, 1, 2, 3, 4, 5].map(|i| word(i) as usize))
    };
    // The first block has times of four bytes. From version 2 on, one with
    // eight follows it.
    let size = |[utc, std, leaps, times, types, names]: [usize; 6]| {
        times * 5 + types * 6 + names + leaps * 8 + std + utc
    };
    let second = 44 + size(header(0)?);
    let [_, _, leaps, times, types, names] = header(second)?;
    let start = second + 44 + times * 9 + types * 6 + names;
    let mut total = 0;
    for record in data
        .get(start..start.checked_add(leaps * 12)?)
        .filter(|r| !r.is_empty())?
        .chunks_exact(12)
    {
        let at = i64::from_be_bytes(record[..8].try_into().ok()?);
        // The file's own times count the leap seconds before them.
        if at.checked_sub(total)? > time {
            break;
        }
        total = i64::from(i32::from_be_bytes(record[8..].try_into().ok()?));
    }
    Some(total)
}

#[test]
fn a_leap_second_counts_from_its_own_day() {
    let header = |leaps: u32| {
        let mut h = b"TZif2".to_vec();
        h.resize(20, 0);
        for n in [0, 0, leaps, 0, 1, 4] {
            h.extend(u32::to_be_bytes(n));
        }
        h
    };
    let mut data = header(0);
    data.extend([0; 10]);
    data.extend(header(2));
    data.extend([0; 10]);
    // The ends of June and December 1972, as the leapseconds table has them.
    for (at, total) in [(78_796_800_i64, 1_i32), (94_694_401, 2)] {
        data.extend(at.to_be_bytes());
        data.extend(total.to_be_bytes());
    }
    for (time, leaps) in [
        (0, 0),
        (78_796_799, 0),
        (78_796_800, 1),
        (94_694_399, 1),
        (94_694_400, 2),
    ] {
        assert_eq!(count(&data, time), Some(leaps), "{time}");
    }
    data.pop();
    assert_eq!(count(&data, 0), None);
    assert_eq!(count(b"TZif", 0), None);
}
