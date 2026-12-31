//! The moment that a document is made at: the one that the builder of a package gives
//! in `SOURCE_DATE_EPOCH`, or else the present.
use bu_time::{Timestamp, Zone};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Clock {
    time: Timestamp,
    zone: Zone,
}

impl Clock {
    /// A given moment is told in UTC, and the present in the zone of the place.
    pub fn read() -> Result<Self, String> {
        let (seconds, zone) = match std::env::var_os("SOURCE_DATE_EPOCH") {
            Some(text) => {
                let text = text.to_string_lossy();
                let wrong = |_| format!("$SOURCE_DATE_EPOCH: it is no time: '{text}'");
                (text.trim().parse().map_err(wrong)?, Zone::utc())
            }
            None => {
                let zone = std::env::var_os("TZ").map(|z| z.to_string_lossy().into_owned());
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                (
                    now.map_or(0, |time| time.as_secs() as i64),
                    Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc()),
                )
            }
        };
        let time = Timestamp::new(seconds, 0);
        let time = time.map_err(|_| format!("the time is out of range: {seconds}"))?;
        Ok(Self { time, zone })
    }

    /// The same moment, told in UTC.
    pub fn universal(self) -> Self {
        let zone = Zone::utc();
        Self { zone, ..self }
    }

    /// The moment in a format of strftime(3).
    pub fn format(&self, format: &str) -> String {
        self.zone.format(self.time, format).unwrap_or_default()
    }

    /// The moment as asctime(3) writes it.
    pub fn told(&self) -> String {
        self.format("%a %b %e %H:%M:%S %Y")
    }

    /// The registers of the formatter: `year`, `mo`, `dy`, `dw`, `hours`, `minutes`, and
    /// `seconds`.
    pub(crate) fn registers() -> [i64; 7] {
        let clock = Self::read().map(|clock| clock.format("%Y %m %d %w %H %M %S"));
        let text = clock.unwrap_or_default();
        let mut parts = text.split(' ').map(|part| part.parse().unwrap_or(0));
        let mut all = [0; 7].map(|_| parts.next().unwrap_or(0));
        all[3] += 1;
        all
    }
}
