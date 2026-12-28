//! A cookie that tells the clients of a server apart: `userid`.
use crate::{
    conf::{Level, Settings},
    listen::Address,
    log::since_epoch,
    serve::Exchange,
};
use bu_http::auth::{base64, unbase64};
use std::{
    net::IpAddr,
    process,
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        OnceLock,
    },
};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Off,
    /// Only read what comes.
    Log,
    On,
    /// The same with a cookie of the first version.
    V1,
}
/// When a cookie ends.
#[derive(Clone, Copy)]
pub enum End {
    /// With the browser.
    Session,
    Max,
    After(i64),
}
#[derive(Clone, Default)]
pub struct Flags {
    pub is_secure: bool,
    pub is_http_only: bool,
    pub same_site: Option<&'static str>,
}

/// The four words of an identifier: who gave it out, when, the process, and a number.
type Id = [u8; 16];
/// What a request has of it, which it shares with those that the server makes beside it.
#[derive(Clone, Default)]
pub struct Ids {
    /// The name of the cookie, once somebody looked for it.
    name: Option<Vec<u8>>,
    got: Option<Id>,
    /// The character behind that, which says what the cookie was sent with.
    mark: u8,
    /// What goes out, once that is settled.
    set: Option<Option<Id>>,
}

/// How many characters say an identifier. Two more fill up the last group of base64.
const DIGITS: usize = 22;
/// How far one number is from the next. The lowest byte says the version.
const STEP: u32 = 0x100;
static NEXT: AtomicU32 = AtomicU32::new(0x0303_0302);
static NEXT_V1: AtomicU32 = AtomicU32::new(1);

/// What tells one process from another: a part of the time of its first identifier, and its number.
fn process_word() -> u32 {
    static WORD: OnceLock<u32> = OnceLock::new();
    *WORD.get_or_init(|| since_epoch().subsec_micros() << 16 | process::id() & 0xffff)
}

/// The identifier as the variables have it: each word as a number whose lowest byte comes first.
fn show(name: &[u8], id: Id) -> Vec<u8> {
    let mut text = [name, b"="].concat();
    for word in id.chunks_exact(4) {
        text.extend(
            word.iter()
                .rev()
                .flat_map(|byte| format!("{byte:02X}").into_bytes()),
        );
    }
    text
}

/// A date as cookies had it at first, with two digits of the year as long as those are enough.
fn date(time: i64) -> String {
    let date = bu_http::date::format(time);
    let words: Vec<&str> = date.split(' ').collect();
    let [week, day, month, year, clock, zone] = words[..] else {
        return date;
    };
    let year = match year {
        year if year > "2037" => year,
        year => &year[2..],
    };
    format!("{week} {day}-{month}-{year} {clock} {zone}")
}

impl Exchange {
    /// Look for the cookie, once.
    fn seek_id(&mut self, settings: &Settings) {
        if self.ids.name.is_some() {
            return;
        }
        let name = settings.userid_name.to_vec();
        if let Some(rest) = self.request.cookie(&name) {
            let value = rest.split(|byte| *byte == b';').next().unwrap_or_default();
            let digits = value.get(..DIGITS);
            let id = digits.and_then(|digits| unbase64(&[digits, b"=="].concat())?.try_into().ok());
            match id {
                Some(id) => {
                    // The number of one that was given out is never 0.
                    self.ids.got = Some(id).filter(|id: &Id| id[12..] != [0; 4]);
                    self.ids.mark = value.get(DIGITS).copied().unwrap_or_default();
                }
                None => {
                    let what = match digits {
                        Some(_) => "invalid",
                        None => "too short",
                    };
                    let cookie = [&name, &b"="[..], rest].concat();
                    let cookie = crate::log::shown(&cookie);
                    let text = format!("client sent {what} userid cookie \"{cookie}\"");
                    self.log(Level::Error, &text);
                }
            }
        }
        self.ids.name = Some(name);
    }
    pub fn got_id(&mut self) -> Option<Vec<u8>> {
        let settings = self.settings();
        if settings.userid != Mode::Off {
            self.seek_id(&settings);
        }
        Some(show(self.ids.name.as_deref()?, self.ids.got?))
    }
    pub fn set_id(&mut self) -> Option<Vec<u8>> {
        let id = self.settle_id()?;
        Some(show(self.ids.name.as_deref()?, id))
    }
    /// The identifier that goes out, if one does.
    fn settle_id(&mut self) -> Option<Id> {
        let settings = self.settings();
        if self.ids.set.is_none() && matches!(settings.userid, Mode::On | Mode::V1) {
            self.seek_id(&settings);
            let is_reset = self.is_reset(&settings);
            let has_mark = settings
                .userid_mark
                .is_none_or(|mark| mark == self.ids.mark);
            self.ids.set = Some(match self.ids.got {
                Some(_) if !is_reset && has_mark => None,
                Some(got) if !is_reset => Some(got),
                _ => Some(self.new_id(&settings)),
            });
        }
        self.ids.set?
    }
    fn is_reset(&mut self, settings: &Settings) -> bool {
        let word = self.expand(&settings.uid_reset);
        if word == b"log" {
            if let Some(got) = self.got_id() {
                let got = crate::log::shown(&got);
                self.log(Level::Notice, &format!("userid cookie \"{got}\" was reset"));
            }
        }
        !matches!(&word[..], b"" | b"0")
    }
    fn new_id(&self, settings: &Settings) -> Id {
        let is_v1 = settings.userid == Mode::V1;
        let service = match (settings.userid_service, &self.link.address) {
            (Some(service), _) => service,
            (None, Address::Net(address)) if !is_v1 => {
                match self.link.local.unwrap_or(*address).ip().to_canonical() {
                    IpAddr::V4(address) => address.to_bits(),
                    IpAddr::V6(address) => address.to_bits() as u32,
                }
            }
            (None, _) => 0,
        };
        let next = if is_v1 { &NEXT_V1 } else { &NEXT };
        let time = since_epoch().as_secs() as u32;
        let words = [service, time, process_word(), next.fetch_add(STEP, Relaxed)];
        let bytes = words.map(|word| match is_v1 {
            true => word.to_le_bytes(),
            false => word.to_be_bytes(),
        });
        let mut id = Id::default();
        id.copy_from_slice(bytes.as_flattened());
        id
    }
    /// The fields of an answer that give a client its identifier.
    pub fn id_fields(&mut self) -> Vec<(&'static str, Vec<u8>)> {
        if self.is_inner {
            return Vec::new();
        }
        let settings = self.settings();
        let id = self.settle_id();
        // Behind the head, none goes out any more.
        self.ids.set = Some(id);
        let Some(id) = id.filter(|_| matches!(settings.userid, Mode::On | Mode::V1)) else {
            return Vec::new();
        };
        let mut value = base64(&id);
        if let Some(mark) = settings.userid_mark {
            value[DIGITS] = mark;
        }
        let mut text = [&settings.userid_name[..], b"=", &value].concat();
        let end = match settings.userid_expires {
            End::Session => None,
            End::Max => Some("Thu, 31-Dec-37 23:55:55 GMT".into()),
            End::After(time) => Some(date(since_epoch().as_secs() as i64 + time)),
        };
        if let Some(end) = end {
            text.extend(format!("; expires={end}").bytes());
        }
        if let Some(domain) = &settings.userid_domain {
            text.extend([b"; domain=", &domain[..]].concat());
        }
        text.extend([b"; path=", &settings.userid_path[..]].concat());
        let flags = &settings.userid_flags;
        if flags.is_secure {
            text.extend(b"; secure");
        }
        if flags.is_http_only {
            text.extend(b"; httponly");
        }
        if let Some(site) = flags.same_site {
            text.extend(format!("; samesite={site}").bytes());
        }
        let mut fields = vec![("Set-Cookie", text)];
        if let Some(policy) = &settings.userid_p3p {
            fields.push(("P3P", policy.to_vec()));
        }
        fields
    }
}

#[test]
fn years_of_dates() {
    assert_eq!(date(1_829_961_595), "Tue, 28-Dec-27 02:39:55 GMT");
    assert_eq!(date(2_177_452_800), "Sat, 01-Jan-2039 00:00:00 GMT");
}
