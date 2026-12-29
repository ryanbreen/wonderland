//! The time in front of a packet, in the five forms that `-t` has.
use crate::out::Out;
use bu_time::{Timestamp, Zone};

pub struct Stamp {
    /// The number of `-t`.
    form: u8,
    nano: bool,
    zone: Option<Zone>,
    /// The text of one second, as many packets share it.
    known: Option<(i64, Vec<u8>)>,
    before: Option<(i64, u32)>,
}

impl Stamp {
    pub fn new(form: u8, nano: bool, zone: Option<Zone>) -> Self {
        Stamp {
            form,
            nano,
            zone,
            known: None,
            before: None,
        }
    }
    pub fn show(&mut self, o: &mut Out, seconds: i64, fraction: u32) {
        match self.form {
            1 => {}
            0 | 2 | 4 if seconds < 0 => o.s("[timestamp < 1970-01-01 00:00:00 UTC] "),
            2 => {
                o.dec(seconds as u64);
                self.fraction(o, fraction);
            }
            3 | 5 => {
                let now = (seconds, fraction);
                let before = *self.before.get_or_insert(now);
                if self.form == 3 {
                    self.before = Some(now);
                }
                self.difference(o, now, before);
            }
            form => {
                if self.known.as_ref().is_none_or(|known| known.0 != seconds) {
                    let format: &[u8] = if form == 4 {
                        b"%Y-%m-%d %H:%M:%S"
                    } else {
                        b"%H:%M:%S"
                    };
                    self.known = Some((
                        seconds,
                        self.local(seconds, format)
                            .unwrap_or_else(|| b"[no date]".to_vec()),
                    ));
                }
                if let Some((_, text)) = &self.known {
                    o.b(text);
                }
                self.fraction(o, fraction);
            }
        }
    }
    /// A time in the time zone of the user.
    pub fn local(&self, seconds: i64, format: &[u8]) -> Option<Vec<u8>> {
        let time = Timestamp::new(seconds, 0).ok()?;
        self.zone
            .as_ref()?
            .strftime(time, format, &bu_nls::times::C)
            .ok()
    }
    fn fraction(&self, o: &mut Out, fraction: u32) {
        o.c(b'.');
        o.padded(fraction.into(), if self.nano { 9 } else { 6 });
        o.c(b' ');
    }
    /// The hours start again after a day, as the reference has it.
    fn difference(&self, o: &mut Out, now: (i64, u32), before: (i64, u32)) {
        let (late, early) = if now < before {
            (before, now)
        } else {
            (now, before)
        };
        o.c(if now < before { b'-' } else { b' ' });
        // pcapng files can have times at both ends of what the numbers hold.
        let mut seconds = late.0.abs_diff(early.0);
        let mut fraction = i64::from(late.1) - i64::from(early.1);
        if fraction < 0 {
            seconds -= 1;
            fraction += if self.nano { 1_000_000_000 } else { 1_000_000 };
        }
        for (i, part) in [seconds / 3600 % 24, seconds / 60 % 60, seconds % 60]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                o.c(b':');
            }
            o.padded(part, 2);
        }
        self.fraction(o, fraction as u32);
    }
}
