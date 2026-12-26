//! Leap seconds: the file that the IERS publishes, leap-seconds.list. A line
//! has the NTP time from which an offset of TAI from UTC holds. `#$` gives the
//! time of the last change, `#@` that of the file's end, and `#h` the SHA-1 of
//! all these numbers without anything between them.
use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Leaps {
    /// Seconds since 1970, and the offset of TAI from then on.
    pub table: Vec<(i64, i32)>,
    pub expires: i64,
    /// The file has its signature. One that does not fit is an error.
    pub signed: bool,
}

const EPOCH: i64 = 2_208_988_800;

impl Leaps {
    pub fn parse(text: &str) -> io::Result<Self> {
        let bad = |what: &str| io::Error::other(what.to_owned());
        let mut found = Self::default();
        let mut hashed = String::new();
        let mut signature = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("#h") {
                let words: Vec<_> = rest.split_whitespace().map(|w| format!("{w:0>8}")).collect();
                signature = Some(words.concat());
            } else if let Some(rest) = line.strip_prefix("#$").or(line.strip_prefix("#@")) {
                let word = rest.split_whitespace().next().unwrap_or_default();
                hashed.push_str(word);
                if line.starts_with("#@") {
                    let end: i64 = word.parse().map_err(|_| bad("bad date of its end"))?;
                    found.expires = end - EPOCH;
                }
            } else {
                let line = line.split('#').next().unwrap_or_default();
                let mut words = line.split_whitespace();
                let (Some(time), Some(offset)) = (words.next(), words.next()) else {
                    continue;
                };
                hashed.push_str(time);
                hashed.push_str(offset);
                let time: i64 = time.parse().map_err(|_| bad("bad date"))?;
                let offset = offset.parse().map_err(|_| bad("bad offset"))?;
                found.table.push((time - EPOCH, offset));
            }
        }
        let own = bu_mac::hex(&bu_mac::digest("sha1", &[hashed.as_bytes()]));
        found.signed = signature.is_some();
        if signature.is_some_and(|s| s != own) {
            return Err(bad("signature mismatch"));
        }
        if found.table.is_empty() || !found.table.is_sorted() {
            return Err(bad("no table of leap seconds"));
        }
        Ok(found)
    }

    /// The offset of TAI from UTC at a time, or 0 when it is not known.
    pub fn tai(&self, now: i64) -> i32 {
        let before = self.table.iter().rev().find(|(time, _)| *time <= now);
        before.map_or(0, |(_, offset)| *offset)
    }
    /// The next leap: its time, and 1 for a second more or -1 for one less.
    pub fn next(&self, now: i64) -> Option<(i64, i32)> {
        let at = self.table.iter().position(|(time, _)| *time > now)?;
        let before = self.table.get(at.checked_sub(1)?)?.1;
        Some((self.table[at].0, (self.table[at].1 - before).signum()))
    }
    /// The last entry of the table, which can be one to come.
    pub fn last(&self) -> (i64, i32) {
        self.table.last().copied().unwrap_or_default()
    }
}

/// A date as ntpq shows it.
pub(super) fn date(seconds: i64) -> String {
    let time = bu_time::Timestamp::new(seconds, 0).ok();
    let text = time.and_then(|t| bu_time::Zone::utc().format(t, "%Y-%m-%dT%H:%MZ").ok());
    text.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_counts_only_with_its_signature() {
        let body = "#$ 3676924800\n#@ 3991593600\n2272060800 10 # 1 Jan 1972\n3644697600 36\n3692217600\t37\n3991507200 38\n";
        let sum = bu_mac::hex(&bu_mac::digest(
            "sha1",
            &[b"36769248003991593600227206080010364469760036369221760037399150720038"],
        ));
        let words: Vec<_> = (0..5).map(|i| sum[i * 8..i * 8 + 8].trim_start_matches('0')).collect();
        let text = format!("{body}#h {}\n", words.join(" "));
        let leaps = Leaps::parse(&text).unwrap();
        assert_eq!(date(leaps.expires), "2026-06-28T00:00Z");
        assert_eq!(leaps.tai(1_483_228_799), 36);
        assert_eq!(leaps.tai(1_483_228_800), 37);
        assert_eq!(leaps.next(1_483_228_799), Some((1_483_228_800, 1)));
        assert_eq!(leaps.last(), (3_991_507_200 - EPOCH, 38));
        assert_eq!(leaps.next(2_000_000_000), None);
        let broken = text.replace("3692217600", "3692217601");
        assert_eq!(Leaps::parse(&broken).unwrap_err().to_string(), "signature mismatch");
        assert!(leaps.signed && !Leaps::parse(body).unwrap().signed);
        assert!(Leaps::parse("no list").is_err());
    }
}
