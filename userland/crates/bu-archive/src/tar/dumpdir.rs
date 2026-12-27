//! GNU tar 1.35, appendix E, Dumpdir. Validate the complete instruction
//! stream before using any of it to rename or delete entries.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn records(data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    data.split(|&c| c == 0)
        .filter_map(|row| row.split_first().map(|(&code, name)| (code, name)))
}

pub(crate) fn names(data: &[u8]) -> BTreeMap<&[u8], u8> {
    records(data)
        .filter_map(|(c, n)| matches!(c, b'D' | b'N' | b'Y').then_some((n, c)))
        .collect()
}

pub(crate) fn validate_snapshot(data: &[u8]) -> Result<()> {
    validate(data)?;
    if records(data).any(|(c, _)| !matches!(c, b'D' | b'N' | b'Y')) {
        return Err(bad("rename in snapshot dumpdir"));
    }
    Ok(())
}

/// Read an inventory of `size` bytes. A compressed archive of a few kilobytes can hold gigabytes
/// that are none, so the reading ends at the first record that no inventory can have, and what
/// all of them take in memory, with the sets of their names, is limited.
pub(crate) fn read(r: &mut impl Read, size: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut budget = unpack::METADATA_LIMIT;
    // Where the record starts that has not come to its end.
    let mut start = 0;
    let mut left = size;
    while left > 0 {
        let n = left.min(1 << 16);
        exact(r, &mut data, n)?;
        left -= n;
        while let Some(len) = data[start..].iter().position(|&c| c == 0) {
            let row = &data[start..start + len];
            start += len + 1;
            let last = left == 0 && start == data.len();
            if !last && !matches!(row.first(), Some(b'Y' | b'N' | b'D' | b'X' | b'R' | b'T')) {
                return Err(bad("malformed dumpdir"));
            }
            let taken = budget.checked_sub(96 + len);
            budget = taken.ok_or_else(|| bad("archive metadata too large"))?;
        }
        if data.len() - start > PATH_LIMIT + 1 {
            return Err(bad("malformed dumpdir"));
        }
    }
    Ok(data)
}

#[test]
fn an_inventory_that_is_none_takes_no_memory() {
    /// Counts what is read of an endless run of one record.
    struct Endless(&'static [u8], u64);
    impl Read for Endless {
        fn read(&mut self, data: &mut [u8]) -> Result<usize> {
            for b in data.iter_mut() {
                *b = self.0[self.1 as usize % self.0.len()];
                self.1 += 1;
            }
            Ok(data.len())
        }
    }
    for record in [&b"\0"[..], b"Nname", b"Nname\0?other\0"] {
        let mut data = Endless(record, 0);
        assert!(read(&mut data, 3 << 30).is_err());
        assert!(data.1 <= 1 << 16, "{record:?} {}", data.1);
    }
    let good = b"Yone\0Dtwo\0\0";
    assert_eq!(read(&mut &good[..], good.len() as u64).unwrap(), good);
}

pub(crate) fn validate(data: &[u8]) -> Result<()> {
    let invalid = || bad("malformed dumpdir");
    let body = data.strip_suffix(&[0]).ok_or_else(invalid)?;
    if !body.is_empty()
        && (!body.ends_with(&[0]) || body.starts_with(&[0]) || body.windows(2).any(|w| w == [0, 0]))
    {
        return Err(invalid());
    }
    let mut rows = records(data);
    let mut temporary = false;
    let mut occupied = false;
    let mut seen = BTreeSet::new();
    let path_ok = |p: &[u8]| p.len() <= PATH_LIMIT && !p.split(|&c| c == b'/').any(|p| p == b"..");
    while let Some((code, name)) = rows.next() {
        if !path_ok(name) {
            return Err(invalid());
        }
        match code {
            b'Y' | b'N' | b'D'
                if !name.is_empty()
                    && name != b"."
                    && !name.contains(&b'/')
                    && seen.insert(name) => {}
            b'X' if !temporary && !name.is_empty() => temporary = true,
            b'R' => {
                let Some((b'T', target)) = rows.next() else {
                    return Err(invalid());
                };
                if !path_ok(target) || name == target {
                    return Err(invalid());
                }
                if name.is_empty() {
                    if !occupied {
                        return Err(invalid());
                    }
                    temporary = false;
                    occupied = false;
                } else if target.is_empty() {
                    if !temporary || occupied {
                        return Err(invalid());
                    }
                    occupied = true;
                }
            }
            _ => return Err(invalid()),
        }
    }
    if temporary {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) fn list(data: &[u8], o: &Options) -> Result<()> {
    let mut out = o.messages();
    for (code, name) in records(data) {
        out.write_all(&[code, b' '])?;
        let mut text = Vec::with_capacity(name.len());
        for &c in name {
            match c {
                b'\n' => text.extend_from_slice(b"\\n"),
                b'\t' => text.extend_from_slice(b"\\t"),
                b'\r' => text.extend_from_slice(b"\\r"),
                b'\\' => text.extend_from_slice(b"\\\\"),
                _ => text.push(c),
            }
        }
        out.write_all(&o.plain(&text))?;
        out.write_all(b"\n")?;
    }
    out.write_all(b"\n")
}
