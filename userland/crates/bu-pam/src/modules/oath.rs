//! pam_oath(8): a code by a file of the administrator that has a line for each user, with the
//! secret in it. A line is `TYPE USER PIN KEY [COUNT [LAST CODE [ITS TIME]]]`.
use super::*;
use crate::codes::hotp;
use crate::engine::{ERROR, INFO, NOTICE, WARNING};
use bu_time::{Timestamp, Zone};

/// The most codes that a rule can look ahead.
const FAR: u64 = 10_000;
/// How far the time zone of the machine can move, in seconds: from UTC-12 to UTC+14, and an hour
/// more for the summer.
const MOVE: i64 = (12 + 14 + 1) * 3600;

/// What a type says.
struct Kind {
    /// The seconds of a step, or nothing for one that counts.
    size: Option<i64>,
    digits: Option<usize>,
}
impl Kind {
    fn read(word: &[u8]) -> Option<Self> {
        let ends = [(&b"/6"[..], 6), (b"/7", 7), (b"/8", 8)];
        let end = ends.iter().find_map(|(end, digits)| Some((word.strip_suffix(*end)?, *digits)));
        let size = match end.map_or(word, |(start, _)| start) {
            b"HOTP" if end.is_none() => None,
            b"HOTP/E" => None,
            b"HOTP/T30" => Some(30),
            b"HOTP/T60" => Some(60),
            _ => return None,
        };
        Some(Self { size, digits: end.map(|(_, digits)| digits) })
    }
}
fn bytes_of(hex: &[u8]) -> Option<Secret> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let pairs = hex.chunks(2).map(|pair| Some((digit(pair[0])? << 4 | digit(*pair.get(1)?)?) as u8));
    pairs.collect::<Option<_>>().map(Secret)
}
fn words(line: &[u8]) -> Vec<&[u8]> {
    line.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()).collect()
}
/// The line of a user, as its words. One without a key is none.
fn entry<'a>(line: &'a [u8], user: &[u8]) -> Option<(Kind, Vec<&'a [u8]>)> {
    let words = words(line);
    let is_own = words.len() >= 4 && words[1] == user;
    Some((Kind::read(words.first()?).filter(|_| is_own)?, words))
}
fn has(text: &[u8], user: &[u8]) -> bool {
    text.split(|&byte| byte == b'\n').any(|line| entry(line, user).is_some())
}
/// The seconds that a clock on the wall counts for a word such as 2026-12-31T23:59:59L.
fn time_of(word: &[u8]) -> Option<i64> {
    let form = b"0000-00-00T00:00:00L";
    let is = |(byte, form): (&u8, &u8)| if *form == b'0' { byte.is_ascii_digit() } else { byte == form };
    if word.len() != form.len() || !word.iter().zip(form).all(is) {
        return None;
    }
    let text = std::str::from_utf8(&word[..form.len() - 1]).ok()?;
    let now = Timestamp::new(0, 0).ok()?;
    Some(Zone::utc().parse(text, now).ok()?.seconds())
}

/// What a rule and the clock say.
struct How {
    /// The digits of a code by the rule, if the rule has them.
    digits: Option<usize>,
    window: u64,
    now: i64,
    zone: Zone,
}

/// The step of the last code of a line. Codes from it on, and before it, are used. It is where the
/// time of the line says, and not where the clock is now: the clock can have gone back.
fn used(key: &[u8], size: i64, last: &[u8], time: Option<i64>, how: &How) -> Option<i64> {
    let is = |step: &i64| *step >= 0 && (6..=8).contains(&last.len()) && bu_mac::same(hotp(key, *step as u64, last.len()).as_bytes(), last);
    let window = how.window as i64;
    let Some(time) = time else {
        // Whoever wrote the line has not told when. The codes that are good now are looked at.
        let step = how.now.div_euclid(size);
        return (step - window..=step + window).rev().find(is);
    };
    // The time is that of the wall, which shows an hour twice when summer ends.
    let told = [None, Some(true), Some(false)].map(|summer| how.zone.told(time, summer, &mut 0).unwrap_or(time));
    let near = told.iter().flat_map(|time| {
        let step = time.div_euclid(size);
        (step - window - 1..=step + window + 1).filter(is)
    });
    near.max().or_else(|| {
        // The time zone was another one, or the window was wider.
        let step = told[0].div_euclid(size);
        let found = (0..=MOVE / size + window).flat_map(|far| [step + far, step - far]).find(is);
        Some(found.unwrap_or(step + window))
    })
}

/// Why a line does not have a code.
enum Why {
    Wrong,
    Used,
    Damaged(&'static str),
}
/// Look for a code in a line. The answer is the count for the line that takes its place.
fn find(kind: &Kind, words: &[&[u8]], code: &[u8], how: &How) -> Result<u64, Why> {
    let time = words.get(6).map(|word| time_of(word).ok_or(Why::Damaged("the time of the last code"))).transpose()?;
    let key = bytes_of(words[3]).ok_or(Why::Damaged("the key"))?;
    let count = words.get(4).map_or(Some(0), |word| std::str::from_utf8(word).ok()?.parse::<u64>().ok());
    let last = words.get(5).copied();
    // It is the file that says how long a code is, and not the one who types. Six digits are easier
    // to guess than eight.
    let known = last.map(<[u8]>::len).filter(|length| (6..=8).contains(length));
    let digits = kind.digits.or(how.digits).or(known).unwrap_or(6);
    let is_code = |count: u64| bu_mac::same(hotp(&key.0, count, digits).as_bytes(), code);
    let Some(size) = kind.size else {
        let count = count.filter(|count| *count < u64::MAX - FAR - 1).ok_or(Why::Damaged("the count"))?;
        // The count is that of the last code, if there was one.
        let first = count + u64::from(last.is_some());
        return (first..=count + how.window).rev().filter(|&count| is_code(count)).last().ok_or(Why::Wrong);
    };
    let (now, window) = (how.now.max(0).div_euclid(size), how.window as i64);
    let used = last.and_then(|last| used(&key.0, size, last, time, how));
    let found = ((now - window).max(0)..=now + window).filter(|&step| is_code(step as u64)).last().ok_or(Why::Wrong)?;
    // The last code is no good any more, and neither is one before it.
    if used.is_some_and(|used| found <= used) {
        return Err(Why::Used);
    }
    // Nothing reads this. Debian 13's counts how far the codes were from the clock.
    Ok(count.unwrap_or(0).saturating_add(found.abs_diff(now)))
}

/// The new text of the file if a line of the user has this code. An error says why not. Each line
/// is looked at to its end, so that the time does not tell which part was right.
fn take(text: &[u8], user: &[u8], pin: Option<&[u8]>, code: &[u8], how: &How) -> Result<Secret, String> {
    let mut why = "the code is wrong".to_owned();
    let mut taken = None;
    let date = bu_utmp::date(&how.zone, how.now, "%Y-%m-%dT%H:%M:%SL");
    let mut at = 0;
    for line in text.split_inclusive(|&byte| byte == b'\n') {
        let place = at..at + line.len();
        at = place.end;
        let Some((kind, words)) = entry(line, user) else {
            continue;
        };
        // A plus stands for a password that another module looks at.
        let is_pin = match (words[2], pin.unwrap_or_default()) {
            (b"+", _) => true,
            (b"-", pin) => pin.is_empty(),
            (own, pin) => bu_mac::same(own, pin),
        };
        let count = match (is_pin, find(&kind, &words, code, how)) {
            (true, Ok(count)) => count,
            (true, Err(Why::Damaged(part))) => return Err(format!("{part} is damaged")),
            (true, Err(Why::Used)) => {
                why = "the code was used before, or one after it".into();
                continue;
            }
            _ => continue,
        };
        if taken.is_none() {
            let count = count.to_string();
            let mut new = [words[0], words[1], words[2], words[3], count.as_bytes(), code, date.as_bytes()].join(&b'\t');
            new.push(b'\n');
            let new = Secret(new);
            taken = Some(Secret([&text[..place.start], &new.0, &text[place.end..]].concat()));
        }
    }
    taken.ok_or(why)
}

/// Where the file is, and with whose rights it is read, if they are the user's.
struct Place {
    path: PathBuf,
    owner: Option<User>,
}
impl Place {
    fn find(call: &Call, name: &[u8]) -> Result<Self, Code> {
        let Some(path) = call.value("usersfile=") else {
            call.log(ERROR, "the rule has no usersfile=");
            return Err(Code::AuthErr);
        };
        let mut path = String::from_utf8_lossy(path).into_owned();
        let mut owner = None;
        if path.contains("${USER}") {
            // The name is from whoever wants in, and must not lead to another folder.
            let word = std::str::from_utf8(name).ok().filter(|name| !name.contains(['/', '$']) && !matches!(*name, "" | "." | ".."));
            path = path.replace("${USER}", word.ok_or(Code::UserUnknown)?);
        }
        if path.contains("${HOME}") {
            let found = account(call, name).ok_or(Code::UserUnknown)?;
            path = path.replace("${HOME}", &String::from_utf8_lossy(&found.home));
            owner = Some(found);
        }
        if !path.starts_with('/') {
            call.log(ERROR, "usersfile= is not a whole path");
            return Err(Code::AuthErr);
        }
        Ok(Self { path: path.into(), owner })
    }
    fn is_good(about: &std::fs::Metadata) -> Result<(), String> {
        match about.mode() & 0o007 {
            0 => Ok(()),
            _ => Err("others than the owner and the group can use it, so its secrets are none: chmod o= helps".into()),
        }
    }
    fn with<T>(&self, what: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        match &self.owner {
            Some(user) => as_user(user, what),
            None => what(),
        }
    }
    /// Whether the user has a line, or nothing if there is no file. Nobody waits for this.
    fn has(&self, name: &[u8]) -> io::Result<Option<bool>> {
        self.with(|| Ok(secrets::look(&self.path, Self::is_good)?.map(|text| has(&text.0, name))))
    }
    /// Take a code out of use. The note of it is on the disk before anybody hears the answer, and
    /// a code that is wrong takes as many steps.
    ///
    /// All users can share the file, so only who has a right code gets its lock. Without the lock
    /// the file is whole too, but another login can take the code before this one has it. So the
    /// code is looked for again in what the file has then.
    fn take(&self, name: &[u8], pin: Option<&[u8]>, code: &[u8], how: &How) -> io::Result<Result<(), String>> {
        self.with(|| {
            let text = secrets::look(&self.path, Self::is_good)?.ok_or(io::ErrorKind::NotFound)?;
            let why = match take(&text.0, name, pin, code, how) {
                Err(why) => why,
                Ok(_) => {
                    let held = secrets::hold(&self.path, Self::is_good)?.ok_or(io::ErrorKind::NotFound)?;
                    match take(&held.text.0, name, pin, code, how) {
                        Err(why) => why,
                        Ok(text) => return secrets::replace(&self.path, &text.0, 0o600, (held.about.uid(), held.about.gid())).map(Ok),
                    }
                }
            };
            secrets::pretend(&self.path, text.0.len() + 32);
            Ok(Err(why))
        })
    }
}

pub fn authenticate(call: &mut Call) -> Code {
    let code = check(call);
    if call.has("alwaysok") && !code.is_success() {
        call.log(WARNING, "alwaysok is set, which lets everybody in");
        return Code::Success;
    }
    code
}

fn check(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let shown = name.escape_ascii().to_string();
    let place = match Place::find(call, &name) {
        Ok(place) => Some(place),
        Err(Code::UserUnknown) => None,
        Err(code) => return code,
    };
    let file = place.as_ref().map_or(String::new(), |place| place.path.display().to_string());
    // The answer for who has no line. Whoever asks for somebody else must not hear it before there
    // was a question, unless the rule goes on without a code.
    let mut refusal = Code::AuthErr;
    match place.as_ref().map_or(Ok(Some(false)), |place| place.has(&name)) {
        Ok(Some(true)) => {}
        Ok(Some(false)) => {
            call.log(INFO, &format!("{file} has no line for {shown}"));
            refusal = Code::UserUnknown;
            if !call.refuses_unknown {
                return refusal;
            }
        }
        Ok(None) => call.log(ERROR, &why(&file, &io::ErrorKind::NotFound.into())),
        Err(error) => call.log(ERROR, &why(&file, &error)),
    }
    let digits = call.number("digits=").filter(|digits| (6..=8).contains(digits)).map(|digits| digits as usize);
    let window = call.value("window=").map_or(5, |_| call.number("window=").unwrap_or(0)).min(FAR);
    let is_first = call.has("use_first_pass");
    let typed = call.pam.token.as_ref().filter(|_| is_first || call.has("try_first_pass"));
    let typed = typed.map(|typed| Secret(typed.0.clone()));
    let attempt = |call: &mut Call, given: &Secret, is_asked: bool| -> Result<(), String> {
        // With digits= a password can stand before the code. The next module looks at that alone.
        let head = digits.and_then(|digits| given.0.get(..given.0.len().checked_sub(digits)?)).filter(|head| !head.is_empty());
        let keep = |call: &mut Call| {
            if let Some(head) = head {
                call.pam.token = Some(Secret(head.to_vec()));
            }
        };
        if is_asked {
            keep(call);
        }
        let parts = match digits {
            Some(digits) => secrets::tail(&given.0, digits).map(|(pin, code)| (Some(pin), code)),
            None => secrets::tail(&given.0, given.0.len()).map(|(_, code)| (None, code)),
        };
        let (pin, code) = parts.filter(|(_, code)| (6..=8).contains(&code.len())).ok_or("this is no code")?;
        let zone = Zone::load(None).unwrap_or_else(|_| Zone::utc());
        let how = How { digits, window, now: bu_utmp::now(), zone };
        let taken = place.as_ref().map(|place| place.take(&name, pin, code, &how));
        let done = match taken {
            None => Err("there is no such user".into()),
            Some(Ok(taken)) => taken,
            Some(Err(error)) => Err(why(&file, &error)),
        };
        if done.is_ok() {
            keep(call);
        }
        done
    };
    // The word that is there already can be the password alone.
    let mut result = typed.as_ref().map(|typed| attempt(call, typed, false));
    if !is_first && !matches!(result, Some(Ok(()))) {
        let prompt = [b"One-time password (OATH) for `", &name[..], b"': "].concat();
        result = match call.talk.ask(true, &prompt) {
            Ok(given) => Some(attempt(call, &given, true)),
            Err(_) => return Code::ConvErr,
        };
    }
    match result.unwrap_or_else(|| Err("nobody has typed one".into())) {
        Ok(()) => {
            call.pam.keep(SHOWN, Shown(name));
            Code::Success
        }
        Err(why) => {
            call.log(NOTICE, &format!("no code of {shown} is accepted: {why}"));
            refusal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "3132333435363738393031323334353637383930";
    fn code(count: u64) -> Vec<u8> {
        long_code(count, 6)
    }
    fn long_code(count: u64, digits: usize) -> Vec<u8> {
        hotp(b"12345678901234567890", count, digits).into_bytes()
    }
    fn at(now: i64) -> How {
        How { digits: None, window: 5, now, zone: Zone::utc() }
    }

    #[test]
    fn a_code_is_good_once() {
        for (kind, now) in [("HOTP", 0), ("HOTP/T30", 60), ("HOTP/T60/6", 120)] {
            let mut text = Secret(format!("# ours\nHOTP bob - 00\n{kind} ann - {KEY}\nlast").into_bytes());
            for (count, is_good) in [(1, true), (1, false), (0, false), (3, true), (2, false), (3, false), (4, true)] {
                let taken = take(&text.0, b"ann", None, &code(count), &at(now));
                assert_eq!(taken.is_ok(), is_good, "{kind} {count}");
                text = taken.unwrap_or(text);
            }
            let text = String::from_utf8(text.0.clone()).unwrap();
            assert!(text.starts_with("# ours\nHOTP bob - 00\n") && text.ends_with("L\nlast"), "{text}");
        }
    }

    #[test]
    fn a_code_stays_used_when_the_clock_goes_back() {
        // It is noon at step 1000, and in the zone it is already summer, and seven hours earlier.
        let zones = [Zone::utc(), Zone::posix("MST7MDT,M3.2.0,M11.1.0").unwrap(), Zone::posix("XXX-14").unwrap(), Zone::posix("XXX12").unwrap()];
        for zone in zones {
            let how = |step: i64| How { zone: zone.clone(), ..at(1_790_000_000 / 30 * 30 + step * 30) };
            let count = |step: i64| (1_790_000_000 / 30 + step) as u64;
            let text = format!("HOTP/T30 ann - {KEY}\n").into_bytes();
            // A code of three steps ahead was the last one.
            let text = take(&text, b"ann", None, &code(count(3)), &how(0)).unwrap();
            for back in [0, 2, 8, 100, 2000] {
                for step in -5..=5 {
                    let step = step - back;
                    let is_good = take(&text.0, b"ann", None, &code(count(step)), &how(-back)).is_ok();
                    assert_eq!(is_good, step > 3, "{step}, {back} steps back");
                }
            }
            // Another zone, and another window, since the last code.
            for to in ["YYY-3", "YYY-14", "YYY12"] {
                let moved = |window| How { window, zone: Zone::posix(to).unwrap(), ..how(0) };
                for window in [2, 5] {
                    assert!(take(&text.0, b"ann", None, &code(count(2)), &moved(window)).is_err(), "{to}");
                    assert!(take(&text.0, b"ann", None, &code(count(3)), &moved(window)).is_err(), "{to}");
                }
                assert!(take(&text.0, b"ann", None, &code(count(4)), &moved(5)).is_ok(), "{to}");
            }
        }
    }

    #[test]
    fn the_file_says_how_long_a_code_is() {
        let good = |line: &str, digits: Option<usize>, length: usize| {
            let how = How { digits, ..at(0) };
            take(format!("{line}\n").as_bytes(), b"ann", None, &long_code(1, length), &how).is_ok()
        };
        for length in 6..=8 {
            assert_eq!(good(&format!("HOTP/E/8 ann - {KEY}"), None, length), length == 8);
            assert_eq!(good(&format!("HOTP/E/8 ann - {KEY}"), Some(6), length), length == 8);
            assert_eq!(good(&format!("HOTP ann - {KEY}"), None, length), length == 6);
            assert_eq!(good(&format!("HOTP ann - {KEY}"), Some(7), length), length == 7);
            assert_eq!(good(&format!("HOTP ann - {KEY} 0 12345678"), None, length), length == 8);
        }
    }

    #[test]
    fn a_damaged_file_lets_nobody_in() {
        let good = [format!("HOTP ann pw {KEY} 5 254676 2026-01-01T00:00:00L\n# more\nHOTP/T30 ann + {KEY} 0 254676 2026-01-01T00:00:00L\n").into_bytes()];
        bu_damage::run("oath", 1_000, 1 << 22, &good, |text| {
            let _ = has(text, b"ann");
            let _ = take(text, b"ann", Some(b"pw"), b"000000", &How { window: 20, ..at(i64::from(i32::MAX)) });
        });
    }
}
