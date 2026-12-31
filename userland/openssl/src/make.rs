//! Making and signing certificates and requests (RFC 5280 and RFC 2986).
use super::{
    digests::{self, Kind},
    ext::{self, Own},
    fail, fault, generate, keys,
    pss::Wish,
    Result,
};
use bu_cipher::{
    der::{self, sequence, value, Der},
    private::Private,
    signature::Algorithm,
};
use bu_tls::x509::Signed;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DAY: i64 = 86400;
/// 9999-12-31 23:59:59, the last second that a certificate can name.
const LAST: i64 = 253_402_300_799;

pub fn now() -> i64 {
    let own = SystemTime::now().duration_since(UNIX_EPOCH);
    own.map_or(0, |own| own.as_secs() as i64)
}
/// The year, month, and day of a day since 1970, in the calendar without an end.
fn civil(day: i64) -> (i64, i64, i64) {
    // Years begin in March here, so that a leap day is the last one of its year.
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let part = (5 * of_year + 2) / 153;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let day = of_year - (153 * part + 2) / 5 + 1;
    (year + era * 400 + i64::from(month <= 2), month, day)
}
/// A time as a certificate has it: in two digits for the year through 2049, and in four after
/// that (RFC 5280 section 4.1.2.5).
pub fn time(seconds: i64) -> Vec<u8> {
    let seconds = seconds.clamp(-62_135_596_800, LAST);
    let (year, month, day) = civil(seconds.div_euclid(DAY));
    let left = seconds.rem_euclid(DAY);
    let (hour, minute, second) = (left / 3600, left / 60 % 60, left % 60);
    let rest = format!("{month:02}{day:02}{hour:02}{minute:02}{second:02}Z");
    match year {
        1950..=2049 => value(23, format!("{:02}{rest}", year % 100).as_bytes()),
        _ => value(24, format!("{year:04}{rest}").as_bytes()),
    }
}
/// A time from an option: today, or [CC]YYMMDDHHMMSSZ.
pub fn moment(text: &str) -> Option<i64> {
    if text == "today" {
        return Some(now());
    }
    let tag = match text.len() {
        13 => 23,
        15 => 24,
        _ => return None,
    };
    let raw = value(tag, text.as_bytes());
    Der(&raw).time()
}
/// The seconds that -not_before, -not_after, and -days name.
pub struct Dates {
    pub start: i64,
    pub end: i64,
}
impl Dates {
    pub fn read(start: Option<&str>, end: Option<&str>, days: Option<i64>) -> Result<Self> {
        let when = |text: Option<&str>, which: &str| match text {
            None => Ok(None),
            Some(text) => match moment(text) {
                Some(own) => Ok(Some(own)),
                None => fail(format!(
                    "{which} date is invalid, it should be \"today\" or have format \
                     [CC]YYMMDDHHMMSSZ"
                )),
            },
        };
        let start = when(start, "start")?;
        let end = when(end, "end")?;
        let now = now();
        let days = days.unwrap_or(30).saturating_mul(DAY).saturating_add(now);
        let own = Self {
            start: start.unwrap_or(now),
            end: end.unwrap_or(days.min(LAST)),
        };
        match own.end < own.start {
            true => fail("Error: end date before start date"),
            false => Ok(own),
        }
    }
    /// Validity.
    pub fn der(&self) -> Vec<u8> {
        sequence(&[&time(self.start), &time(self.end)])
    }
}
/// A new serial number of 20 bytes, which is more than zero (RFC 5280 section 4.1.2.2).
pub fn serial() -> Result<Vec<u8>> {
    let mut own = bu_cipher::random::<20>().map_err(|_| no_random())?;
    own[0] = own[0] & 0x7f | 0x40;
    Ok(own.to_vec())
}
pub fn no_random() -> super::Fault {
    fault("The system gives no random numbers")
}
/// The number of an option as what an INTEGER holds.
pub fn given_serial(text: &str) -> Option<Vec<u8>> {
    let own = generate::number(text)?;
    Some(generate::integer(&own)).filter(|own| own.len() <= 1024)
}

/// What a certificate says ahead of its signature.
pub struct Draft<'a> {
    pub serial: &'a [u8],
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    pub dates: &'a [u8],
    pub info: &'a [u8],
    pub extensions: &'a [Own],
}
impl Draft<'_> {
    pub fn signed(&self, key: &Private, how: &How) -> Result<Vec<u8>> {
        let scheme = how.scheme(key)?;
        let serial = value(2, self.serial);
        let version = match self.extensions.is_empty() {
            true => Vec::new(),
            false => value(0xa0, &der::integer(&[2])),
        };
        let extensions = match self.extensions.is_empty() {
            true => Vec::new(),
            false => value(0xa3, &ext::der(self.extensions)),
        };
        let parts = [
            &version[..],
            &serial,
            &scheme,
            self.issuer,
            self.dates,
            self.subject,
            self.info,
            &extensions,
        ];
        how.sign(key, sequence(&parts))
    }
}
/// A request (RFC 2986 section 4.1).
pub fn request(
    subject: &[u8],
    info: &[u8],
    mut attributes: Vec<Vec<u8>>,
    key: &Private,
    how: &How,
) -> Result<Vec<u8>> {
    attributes.sort();
    let attributes = value(0xa0, &attributes.concat());
    how.sign(
        key,
        sequence(&[&der::integer(&[0]), subject, info, &attributes]),
    )
}

/// The digest and the padding of a signature.
#[derive(Clone, Default)]
pub struct How {
    pub digest: Option<Kind>,
    /// Whether an RSA key makes a signature of RSASSA-PSS, and None when nothing is told.
    pub pss: Option<bool>,
    pub wish: Wish,
    /// The identifier of the signer, which a signature of SM2 has.
    pub id: Option<Vec<u8>>,
}
/// What an option of a signature with SM2 says about the identifier of the signer.
pub fn identifier(name: &str, value: &str) -> Option<Vec<u8>> {
    match name {
        "distid" => Some(value.as_bytes().to_vec()),
        "hexdistid" => generate::hex(value),
        _ => None,
    }
}
/// The identifier that -vfyopt names, which is all that it can say.
pub fn named_signer(options: &[std::borrow::Cow<str>]) -> Result<Option<Vec<u8>>> {
    let mut id = None;
    for text in options {
        let own = text.split_once(':');
        id = own.and_then(|(name, value)| identifier(name, value));
        if id.is_none() {
            return fail(format!("parameter error \"{text}\""));
        }
    }
    Ok(id)
}
/// Whether a key signed something, with this identifier if there is one.
pub fn is_signed(own: &Signed, info: &[u8], id: Option<&[u8]>) -> Option<bool> {
    match id {
        Some(id) => own.made_by_named(info, id),
        None => own.made_by(info),
    }
}
impl How {
    /// Take what -sigopt says.
    pub fn read(digest: Option<Kind>, options: &[std::borrow::Cow<str>]) -> Result<Self> {
        let mut own = Self {
            digest,
            ..Self::default()
        };
        for text in options {
            let taken = match &text[..] {
                "rsa_padding_mode:pss" => {
                    own.pss = Some(true);
                    Some(())
                }
                "rsa_padding_mode:pkcs1" => {
                    own.pss = Some(false);
                    Some(())
                }
                own_text => own_text.split_once(':').and_then(|(name, value)| {
                    if let id @ Some(_) = identifier(name, value) {
                        own.id = id;
                        return Some(());
                    }
                    own.wish.take(name, value)
                }),
            };
            if taken.is_none() {
                return fail(format!("parameter error \"{text}\""));
            }
        }
        Ok(own)
    }
    fn algorithm(&self, key: &Private) -> Result<Algorithm> {
        keys::algorithm(key, self)
    }
    /// The AlgorithmIdentifier of the signature.
    pub fn scheme(&self, key: &Private) -> Result<Vec<u8>> {
        let own = digests::scheme(self.algorithm(key)?);
        own.ok_or_else(|| fault("A signature with this digest is not built"))
    }
    /// What was signed, how, and the signature.
    pub fn sign(&self, key: &Private, text: Vec<u8>) -> Result<Vec<u8>> {
        let id = self.id.as_deref();
        let signature = keys::sign_as(key, self.algorithm(key)?, id, &text)?;
        let signature = value(3, &[&[0], &signature[..]].concat());
        Ok(sequence(&[&text, &self.scheme(key)?, &signature]))
    }
}

#[test]
fn times_go_both_ways() {
    let mut second = -631_152_000;
    while second < LAST {
        assert_eq!(Der(&time(second)).time(), Some(second), "{second}");
        second += 123_456_789;
    }
    for (text, raw) in [
        ("20260101000000Z", &b"\x17\x0d260101000000Z"[..]),
        ("491231235959Z", b"\x17\x0d491231235959Z"),
        ("20500101000000Z", b"\x18\x0f20500101000000Z"),
        ("20240229120000Z", b"\x17\x0d240229120000Z"),
    ] {
        assert_eq!(moment(text).map(time).as_deref(), Some(raw), "{text}");
    }
    for bad in [
        "",
        "2026",
        "20230229120000Z",
        "2026010100000Z",
        "20260101000000",
    ] {
        assert!(moment(bad).is_none(), "{bad}");
    }
}
