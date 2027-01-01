//! The files of the statistics and filegen lines of ntp.conf(5).
use crate::config::{Generation, Span, Statistic};
use bu_sys::Entry;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct Set {
    file: OsString,
    span: Span,
    link: bool,
    enable: bool,
    /// The file that is open, and the suffix of its name.
    open: Option<(String, File)>,
}

pub(super) struct Statistics {
    /// What names start with. It need not end in a slash.
    pub directory: OsString,
    sets: BTreeMap<Statistic, Set>,
    /// The seconds that this daemon ran, for files of the type age.
    pub age: u64,
    /// `enable stats`, which a statistics line turns on too.
    pub on: bool,
    /// The lines that wait until the program has become the account of -u, which opens the files.
    pub held: Option<Vec<(Statistic, String)>>,
}

const NAMES: [(Statistic, &str); 8] = [
    (Statistic::Loop, "loopstats"),
    (Statistic::Peer, "peerstats"),
    (Statistic::Raw, "rawstats"),
    (Statistic::System, "sysstats"),
    (Statistic::Protocol, "protostats"),
    (Statistic::Clock, "clockstats"),
    (Statistic::Nts, "ntsstats"),
    (Statistic::NtsKeys, "ntskestats"),
];

/// Seconds since 1970 as a modified Julian day, whose day 0 was 1858-11-17.
fn julian(seconds: u64) -> u64 {
    seconds / 86400 + 40587
}
/// What follows the name of a file of this span. A week is seven days counted
/// from the first of January.
fn suffix(span: Span, now: u64, age: u64) -> String {
    let date = |format| {
        let time = bu_time::Timestamp::new(now as i64, 0).ok();
        time.and_then(|t| bu_time::Zone::utc().format(t, format).ok()).unwrap_or_default()
    };
    match span {
        Span::None => String::new(),
        Span::Pid => format!(".#{}", std::process::id()),
        Span::Day => date(".%Y%m%d"),
        Span::Week => {
            let day: u32 = date("%j").parse().unwrap_or(1);
            format!("{}{:02}", date(".%YW"), (day - 1) / 7)
        }
        Span::Month => date(".%Y%m"),
        Span::Year => date(".%Y"),
        Span::Age => format!(".a{:08}", age / 86400 * 86400),
    }
}

impl Statistics {
    pub fn new() -> Self {
        let set = |(kind, name): (Statistic, &str)| {
            let set = Set { file: name.into(), span: Span::Day, link: true, enable: false, open: None };
            (kind, set)
        };
        Self {
            directory: "/var/log/ntpsec/".into(),
            sets: NAMES.map(set).into(),
            age: 0,
            on: false,
            held: None,
        }
    }
    pub fn enable(&mut self, kind: Statistic) {
        self.sets.get_mut(&kind).expect("every kind").enable = true;
        self.on = true;
    }
    pub fn change(&mut self, kind: Statistic, new: Generation) {
        let set = self.sets.get_mut(&kind).expect("every kind");
        set.file = new.file.unwrap_or(std::mem::take(&mut set.file));
        set.span = new.span.unwrap_or(set.span);
        set.link = new.link.unwrap_or(set.link);
        set.enable = new.enable.unwrap_or(true);
        set.open = None;
    }
    pub fn close(&mut self) {
        self.sets.values_mut().for_each(|set| set.open = None);
    }
    pub fn wants(&self, kind: Statistic) -> bool {
        self.on && self.sets[&kind].enable
    }

    /// Add a line, after the date and the time of day.
    pub fn write(&mut self, kind: Statistic, text: &str) -> io::Result<()> {
        if !self.wants(kind) {
            return Ok(());
        }
        if let Some(held) = &mut self.held {
            held.push((kind, text.to_owned()));
            return Ok(());
        }
        let set = self.sets.get_mut(&kind).expect("every kind");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let seconds = now.as_secs();
        let wanted = suffix(set.span, seconds, self.age);
        if set.open.as_ref().is_none_or(|(open, _)| *open != wanted) {
            let mut base = self.directory.clone();
            base.push(&set.file);
            let base = PathBuf::from(base);
            let mut name = base.clone().into_os_string();
            name.push(&wanted);
            let name = PathBuf::from(name);
            let (file, folder) = crate::log::open(&name, None)?;
            if let (true, Some(name), Some(base)) = (set.link, name.file_name(), base.file_name()) {
                if name != base {
                    link(&folder, name.as_ref(), base.as_ref());
                }
            }
            set.open = Some((wanted, file));
        }
        let day = now.as_secs_f64() - (seconds / 86400 * 86400) as f64;
        let line = format!("{} {day:.3} {text}\n", julian(seconds));
        let (_, file) = set.open.as_mut().expect("opened above");
        let done = file.write_all(line.as_bytes());
        if done.is_err() {
            set.open = None;
        }
        done
    }
}

/// The name without a suffix leads to the current file. A plain file that has
/// that name and no other is somebody's data, and steps aside.
fn link(folder: &File, file: &Path, name: &Path) {
    let entry = |name| Entry { parent: Some(folder), name };
    if let Ok(old) = entry(name).status() {
        let gone = if old.is_file() && old.st_nlink == 1 {
            let mut aside = name.as_os_str().to_owned();
            aside.push(format!(".C{}", std::process::id()));
            entry(name).rename(&Entry { parent: Some(folder), name: aside.as_ref() })
        } else if old.is_file() {
            entry(name).remove(false)
        } else {
            return;
        };
        if gone.is_err() {
            return;
        }
    }
    let _ = entry(file).link_to(&entry(name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_calendar() {
        // 2024-02-29, 2024-12-31, 2026-12-26, and 2027-03-01.
        for (now, day, month, week) in [
            (1_709_208_000, ".20240229", ".202402", ".2024W08"),
            (1_735_646_400, ".20241231", ".202412", ".2024W52"),
            (1_798_250_000, ".20261226", ".202612", ".2026W51"),
            (1_803_859_200, ".20270301", ".202703", ".2027W08"),
        ] {
            assert_eq!(suffix(Span::Day, now, 0), day);
            assert_eq!(suffix(Span::Month, now, 0), month);
            assert_eq!(suffix(Span::Week, now, 0), week);
        }
        assert_eq!(julian(1_798_250_000), 61400);
        assert_eq!(suffix(Span::Age, 0, 90000), ".a00086400");
    }
}
