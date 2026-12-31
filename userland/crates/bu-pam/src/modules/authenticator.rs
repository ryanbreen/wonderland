//! pam_google_authenticator(8): a code from the user's phone, with the secret in a file of the
//! user. The first line is the secret. A line that starts with a quote is an option, and one of
//! eight digits is a code for an emergency. The command google-authenticator(1) writes it.
use super::*;
use std::os::unix::ffi::OsStringExt;
use crate::codes::{from_letters, hotp};
use crate::engine::{DEBUG, INFO, NOTICE, WARNING};

/// How far from the clock a code is looked for to find out that a phone is wrong, in steps.
const FAR: i64 = 1499;
/// The most hosts with a time of grace.
const HOSTS: usize = 10;

/// The lines of the file. What is not known stays as it is.
struct Lines(Secret);
/// Where the line of an option is, and its value.
type Named<'a> = (std::ops::Range<usize>, &'a str);
impl Lines {
    fn each(&self) -> impl Iterator<Item = (usize, &[u8])> {
        let mut at = 0;
        self.0 .0.split_inclusive(|&byte| byte == b'\n').map(move |line| {
            at += line.len();
            (at - line.len(), line)
        })
    }
    fn first(&self) -> &[u8] {
        self.0 .0.split(|&byte| byte == b'\n').next().unwrap_or_default()
    }
    /// What is behind the name of an option, in the first line that has it.
    fn option(&self, name: &str) -> Option<Named<'_>> {
        self.options(name).next()
    }
    fn options<'a, 'b>(&'a self, name: &'b str) -> impl Iterator<Item = Named<'a>> + use<'a, 'b> {
        self.each().filter_map(move |(at, line)| {
            let rest = line.trim_ascii_start().strip_prefix(b"\" ")?.strip_prefix(name.as_bytes())?;
            let rest = rest.strip_suffix(b"\n").unwrap_or(rest);
            let rest = std::str::from_utf8(rest.strip_suffix(b"\r").unwrap_or(rest)).unwrap_or("\0");
            Some((at..at + line.len(), rest.trim_start_matches(' ')))
        })
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.option(name).map(|(_, value)| value)
    }
    /// A new option goes behind the secret, and one that is there twice is there once.
    fn set(&mut self, name: &str, value: &str) {
        let line = format!("\" {name} {value}\n");
        let place = self.option(name).map(|(place, _)| place).unwrap_or_else(|| {
            let end = self.first().len();
            if end == self.0 .0.len() {
                self.0 .0.push(b'\n');
            }
            end + 1..end + 1
        });
        let rest = place.start + line.len();
        self.put(place, line.as_bytes());
        while let Some((place, _)) = self.options(name).last().filter(|(place, _)| place.start >= rest) {
            self.put(place, b"");
        }
    }
    fn put(&mut self, place: std::ops::Range<usize>, new: &[u8]) {
        let old = &self.0 .0;
        self.0 = Secret([&old[..place.start], new, &old[place.end..]].concat());
    }
    /// A number of an option between two others, or the usual one.
    fn number(&self, name: &str, usual: i64, most: i64) -> Result<i64, String> {
        match self.value(name) {
            None => Ok(usual),
            Some(text) => {
                let number = text.trim_end().parse().ok().filter(|number| (1..=most).contains(number));
                number.ok_or_else(|| format!("{name} has to be from 1 to {most}"))
            }
        }
    }

    /// Count an attempt. The answer is whether it is one too many.
    fn is_too_many(&mut self, now: i64) -> Result<bool, String> {
        let Some(value) = self.value("RATE_LIMIT") else {
            return Ok(false);
        };
        let numbers = value.split_whitespace().map(|word| word.parse::<i64>().ok()).collect::<Option<Vec<_>>>();
        let Some([most @ 1..=100, time @ 1..=3600, before @ ..]) = numbers.as_deref().filter(|_| !value.ends_with(' ')) else {
            return Err("RATE_LIMIT is damaged".into());
        };
        let recent = |&&then: &&i64| (now - time..=now).contains(&then);
        let mut times: Vec<i64> = before.iter().filter(recent).copied().chain([now]).collect();
        let over = times.len().saturating_sub(*most as usize);
        times.drain(..over);
        let times: String = times.iter().map(|time| format!(" {time}")).collect();
        self.set("RATE_LIMIT", &format!("{most} {time}{times}"));
        Ok(over > 0)
    }

    /// Whether a login from a host is still in the time that the last one from there gave.
    fn has_grace(&self, host: &str, grace: i64, now: i64) -> bool {
        self.graces().any(|(_, known, time)| known == host && (now - grace + 1..=now).contains(&time))
    }
    fn graces(&self) -> impl Iterator<Item = (String, &str, i64)> {
        (0..HOSTS).filter_map(|at| {
            let name = format!("LAST{at}");
            let (host, time) = self.value(&name)?.split_once(' ')?;
            Some((name, host, time.parse().ok()?))
        })
    }
    fn give_grace(&mut self, host: &str, now: i64) {
        let known: Vec<_> = self.graces().map(|(name, known, time)| (name, known == host, time)).collect();
        let free = || (0..HOSTS).map(|at| format!("LAST{at}")).find(|name| known.iter().all(|(known, ..)| known != name));
        let same = known.iter().find(|(_, is_same, _)| *is_same).map(|(name, ..)| name.clone());
        let oldest = || known.iter().min_by_key(|(.., time)| *time).map(|(name, ..)| name.clone());
        if let Some(name) = same.or_else(free).or_else(oldest) {
            self.set(&name, &format!("{host} {now}"));
        }
    }

    /// Whether a code is right, and take it out of use. An error says why not.
    fn take(&mut self, code: &[u8], how: &How, now: i64) -> Result<(), String> {
        const WRONG: &str = "the code is wrong";
        let key = from_letters(self.first()).filter(|_| !self.0 .0.contains(&0)).ok_or("the secret is damaged")?;
        if code.len() == 8 {
            let spare = |line: &[u8]| {
                let line = line.trim_ascii_start();
                let line = line.strip_suffix(b"\n").unwrap_or(line);
                line.strip_suffix(b"\r").unwrap_or(line) == code
            };
            let place = self.each().skip(1).find(|(_, line)| code[0] != b'0' && spare(line)).map(|(at, line)| at..at + line.len());
            self.put(place.ok_or(WRONG)?, b"");
            return Ok(());
        }
        let is_code = |count: i64| u64::try_from(count).is_ok_and(|count| bu_mac::same(hotp(&key.0, count, 6).as_bytes(), code));
        if let Some(count) = self.value("HOTP_COUNTER") {
            // The last bit is kept free, so that the next number is always one.
            let count = count.trim_end().parse().ok().filter(|count| (1..i64::MAX - 200).contains(count)).ok_or("HOTP_COUNTER is damaged")?;
            let window = self.number("WINDOW_SIZE", 3, 100)?;
            let found = (count..count + window).find(|&count| is_code(count));
            if let Some(next) = found.or((how.counts_wrong && code.len() == 6).then_some(count)) {
                self.set("HOTP_COUNTER", &(next + 1).to_string());
            }
            return found.map(drop).ok_or(WRONG.into());
        }
        if self.value("TOTP_AUTH").is_none() {
            return Err("the file has neither TOTP_AUTH nor HOTP_COUNTER".into());
        }
        let step = now.div_euclid(self.number("STEP_SIZE", 30, 60)?);
        let window = self.number("WINDOW_SIZE", 3, 100)?;
        let skew = self.value("TIME_SKEW").unwrap_or_default();
        let digits = skew.bytes().enumerate().take_while(|(at, sign)| sign.is_ascii_digit() || *at == 0 && matches!(sign, b'+' | b'-')).count();
        let skew = skew[..digits].parse::<i32>().unwrap_or(0);
        let middle = step + i64::from(skew);
        // A code is good once, also where the user has chosen that the original lets it in again.
        let list = if self.value("DISALLOW_REUSE").is_some() { "DISALLOW_REUSE" } else { USED };
        let used = self.value(list).unwrap_or_default();
        let used = used.split(' ').filter(|word| !word.is_empty()).map(str::parse).collect::<Result<Vec<i64>, _>>();
        let mut used = used.map_err(|_| format!("{list} is damaged"))?;
        let mut again = false;
        let mut found = (middle - (window - 1) / 2..=middle + window / 2).find(|step| {
            let is_right = is_code(*step);
            again |= is_right && used.contains(step);
            is_right && !used.contains(step)
        });
        if found.is_none() && again {
            return Err("the code was used before".into());
        }
        let mut middle = middle;
        if found.is_none() && how.adjusts && code.len() == 6 {
            // Codes that somebody saw in use must not turn the clock back to them.
            let newest = used.iter().max().copied().unwrap_or(i64::MIN);
            let is_new = |other: &i64| *other > newest && is_code(*other);
            let other = (0..=FAR).flat_map(|far| [step + far, step - far]).find(is_new);
            if let Some(skew) = other.and_then(|other| self.adjust(step, other - step)) {
                (found, middle) = (other, step + skew);
            }
        }
        let found = found.ok_or(WRONG)?;
        used.retain(|step| step.abs_diff(middle) < window as u64);
        used.push(found);
        let used: Vec<_> = used.iter().map(i64::to_string).collect();
        self.set(list, &used.join(" "));
        Ok(())
    }

    /// Note how far a code is from the clock. Three of them, one soon after the other and as far
    /// from it, are from the user, whose clock is wrong: the answer is by how much.
    fn adjust(&mut self, step: i64, skew: i64) -> Option<i64> {
        let parse = |word: &str| -> Option<(i64, i64)> {
            let sign = word.rfind(['+', '-'])?;
            let number = |text: &str| text.parse().ok().filter(|number: &i64| number.unsigned_abs() < 1 << 40);
            Some((number(&word[..sign])?, number(&word[sign..])?))
        };
        let known = self.value("RESETTING_TIME_SKEW").unwrap_or_default();
        let mut known: Vec<(i64, i64)> = known.split_whitespace().map_while(parse).collect();
        if known.last().is_some_and(|(then, skew_then)| then + skew_then == step + skew) {
            return None;
        }
        known.push((step, skew));
        known.drain(..known.len().saturating_sub(3));
        let is_soon = |two: &[(i64, i64)]| (1..=2).contains(&(two[1].0 - two[0].0));
        if known.len() == 3 && known.windows(2).all(is_soon) && known.iter().all(|(_, other)| other.abs_diff(skew) <= 1) {
            let skew = known.iter().map(|(_, skew)| skew).sum::<i64>() / 3;
            self.set("RESETTING_TIME_SKEW", "");
            self.set("TIME_SKEW", &skew.to_string());
            return Some(skew);
        }
        let known: Vec<_> = known.iter().map(|(step, skew)| format!("{step}{skew:+}")).collect();
        self.set("RESETTING_TIME_SKEW", &known.join(" "));
        None
    }
}
/// The codes that were used, where the user has not asked for DISALLOW_REUSE.
const USED: &str = "USED_CODES";

struct How {
    counts_wrong: bool,
    adjusts: bool,
}

/// The arguments of a rule.
struct Own {
    path: PathBuf,
    /// Whose rights read and write the file.
    reader: User,
    allowed: u32,
    any_owner: bool,
    read_only: bool,
    grace: i64,
    how: How,
}
/// The words alone.
const WORDS: [&str; 11] = [
    "debug", "nullok", "no_strict_owner", "allow_readonly", "noskewadj", "no_increment_hotp", "try_first_pass", "use_first_pass", "forward_pass",
    "echo_verification_code", "echo-verification-code",
];
const KEYS: [&str; 5] = ["secret=", "authtok_prompt=", "user=", "allowed_perm=", "grace_period="];

impl Own {
    fn read(call: &Call, user: &User) -> Result<Self, String> {
        let is_known = |arg: &&Vec<u8>| WORDS.iter().any(|word| arg == &word.as_bytes()) || KEYS.iter().any(|key| arg.starts_with(key.as_bytes()));
        if let Some(arg) = call.args.iter().find(|arg| !is_known(arg)) {
            return Err(format!("there is no option {}", arg.escape_ascii()));
        }
        let mut path = call.value("secret=").unwrap_or(b"~/.google_authenticator").to_vec();
        let reader = match call.value("user=") {
            None => user.clone(),
            Some(name) => {
                let id = std::str::from_utf8(name).ok().and_then(|id| id.parse().ok());
                let found = id.map_or_else(|| account(call, name), database::user_by_id);
                found.ok_or_else(|| format!("there is no user {}", name.escape_ascii()))?
            }
        };
        let is_home = path.starts_with(b"~") || find_bytes(&path, b"${HOME}").is_some();
        if is_home && call.value("user=").is_some() {
            return Err("the secret cannot be in a home with user=".into());
        }
        if let Some(rest) = path.strip_prefix(b"~") {
            path = [&user.home[..], rest].concat();
        }
        for (word, value) in [(&b"${HOME}"[..], &user.home), (b"${USER}", &user.name)] {
            while let Some(at) = find_bytes(&path, word).filter(|_| !value.contains(&b'$')) {
                path = [&path[..at], value, &path[at + word.len()..]].concat();
            }
        }
        let allowed = match call.value("allowed_perm=") {
            None => 0o600,
            Some(text) => {
                let mode = std::str::from_utf8(text).ok().and_then(|text| u32::from_str_radix(text, 8).ok()).filter(|mode| *mode < 0o10000);
                mode.ok_or("allowed_perm= is not a mode")?
            }
        };
        let grace = match call.value("grace_period=") {
            None => 0,
            Some(_) => call.number("grace_period=").and_then(|time| u32::try_from(time).ok()).ok_or("grace_period= is not a number")?.into(),
        };
        Ok(Self {
            path: PathBuf::from(std::ffi::OsString::from_vec(path)),
            reader,
            // What others can read is no secret, whatever the rule says.
            allowed: allowed & !0o007,
            any_owner: call.has("no_strict_owner"),
            read_only: call.has("allow_readonly"),
            grace,
            how: How { counts_wrong: !call.has("no_increment_hotp"), adjusts: !call.has("noskewadj") },
        })
    }
    /// Read the file. Nobody else changes it before `what` is done, and what `what` changes is
    /// written before anybody hears the answer.
    fn with<T>(&self, what: impl FnOnce(&mut Lines) -> T) -> io::Result<Option<T>> {
        let is_good = |about: &std::fs::Metadata| match about.mode() & 0o1777 & !self.allowed {
            0 if self.any_owner || about.uid() == self.reader.uid => Ok(()),
            0 => Err(format!("it has to be owned by {}", self.reader.name.escape_ascii())),
            _ => Err(format!("its mode is {:04o}, and no more than {:04o} is allowed", about.mode() & 0o7777, self.allowed)),
        };
        as_user(&self.reader, || {
            if !self.path.is_absolute() {
                return Err(io::Error::other("this is not a whole path"));
            }
            let Some(held) = secrets::hold(&self.path, is_good)? else {
                return Ok(None);
            };
            let mut lines = Lines(Secret(held.text.0.clone()));
            let answer = what(&mut lines);
            if lines.0 .0 != held.text.0 {
                let owner = (self.reader.uid, self.reader.gid);
                let written = secrets::replace(&self.path, &lines.0 .0, 0o400, owner);
                written.or_else(|error| if self.read_only { Ok(()) } else { Err(error) })?;
            }
            Ok(Some(answer))
        })
    }
}
/// Where some bytes are in others.
fn find_bytes(all: &[u8], part: &[u8]) -> Option<usize> {
    all.windows(part.len()).position(|bytes| bytes == part)
}

pub fn authenticate(call: &mut Call) -> Code {
    let refuse = |call: &Call, why: &str| {
        call.log(ERROR, why);
        Code::AuthErr
    };
    let Ok(name) = call.user() else {
        return Code::AuthErr;
    };
    let shown = name.escape_ascii().to_string();
    let Some(user) = account(call, &name) else {
        return refuse(call, &format!("there is no user {shown}"));
    };
    let own = match Own::read(call, &user) {
        Ok(own) => own,
        Err(why) => return refuse(call, &why),
    };
    // A host with other signs than a name or an address has would be more than one word of a line.
    let host = call.item(Item::RemoteHost).and_then(|host| std::str::from_utf8(host).ok().map(str::to_owned));
    let host = host.filter(|host| own.grace > 0 && !host.is_empty() && host.len() < 256 && host.bytes().all(|byte| byte.is_ascii_graphic()));
    enum Now {
        Ask,
        Grace,
        No(String),
    }
    let is_counted = |lines: &mut Lines| match lines.is_too_many(bu_utmp::now()) {
        Ok(false) => Ok(()),
        Ok(true) => Err("there were too many attempts in a short time".to_owned()),
        Err(why) => Err(why),
    };
    let first = own.with(|lines| {
        if host.as_ref().is_some_and(|host| lines.has_grace(host, own.grace, bu_utmp::now())) {
            return Now::Grace;
        }
        let before = Secret(lines.0 .0.clone());
        match is_counted(lines) {
            Err(why) => Now::No(why),
            Ok(()) => {
                // The attempt counts when there is an answer.
                lines.0 = before;
                Now::Ask
            }
        }
    });
    let path = own.path.display().to_string();
    let is_there = match first {
        Ok(Some(Now::Ask)) => true,
        Ok(Some(Now::Grace)) => {
            call.log(INFO, &format!("{shown} needs no code from this host for a while"));
            return Code::Success;
        }
        Ok(Some(Now::No(text))) => return refuse(call, &format!("{path}: {text}")),
        Ok(None) if call.has("nullok") => return Code::Ignore,
        Ok(None) => {
            call.log(NOTICE, &format!("{shown} has no secret for codes"));
            false
        }
        Err(error) => {
            call.log(ERROR, &why(&path, &error));
            false
        }
    };
    let mut counted = false;
    let mut attempt = |call: &mut Call, given: &Secret, is_tail: bool| {
        if !is_there {
            return false;
        }
        // A password can stand before the code.
        let mut length = 0;
        let taken = own.with(|lines| {
            if !std::mem::replace(&mut counted, true) {
                is_counted(lines)?;
            }
            let mut result = Err("this is no code".to_owned());
            for digits in [8, 6] {
                if let Some((before, code)) = secrets::tail(&given.0, digits).filter(|(before, _)| is_tail || before.is_empty()) {
                    length = before.len();
                    result = lines.take(code, &own.how, bu_utmp::now());
                    if result.is_ok() {
                        break;
                    }
                }
            }
            if let (Ok(()), Some(host)) = (&result, &host) {
                lines.give_grace(host, bu_utmp::now());
            }
            result
        });
        let taken = match taken {
            Ok(Some(taken)) => taken,
            Ok(None) => Err("the file is gone".into()),
            Err(error) => Err(bu_diag::file_error(&error).to_string()),
        };
        match taken {
            Ok(()) => {
                call.log(if call.has("debug") { DEBUG } else { INFO }, &format!("the code of {shown} is right"));
                if call.has("forward_pass") {
                    call.pam.token = Some(Secret(given.0[..length].to_vec()));
                }
                call.pam.keep(SHOWN, Shown(name.clone()));
                true
            }
            Err(why) => {
                call.log(WARNING, &format!("no code of {shown} is accepted: {why}"));
                false
            }
        }
    };
    let is_first = call.has("use_first_pass");
    if is_first || call.has("try_first_pass") {
        let typed = call.pam.token.as_ref().map(|typed| Secret(typed.0.clone()));
        if typed.is_some_and(|typed| attempt(call, &typed, true)) {
            return Code::Success;
        }
        if is_first {
            return Code::AuthErr;
        }
    }
    let is_both = call.has("forward_pass");
    let usual: &[u8] = if is_both { b"Password & verification code: " } else { b"Verification code: " };
    let prompt = call.value("authtok_prompt=").unwrap_or(usual);
    let is_shown = call.has("echo_verification_code") || call.has("echo-verification-code");
    match call.talk.ask(!is_shown, prompt) {
        Ok(given) if attempt(call, &given, is_both) => Code::Success,
        _ => Code::AuthErr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOW: How = How { counts_wrong: true, adjusts: true };
    const KEY: &[u8] = b"12345678901234567890";
    fn lines(rest: &str) -> Lines {
        Lines(Secret([&crate::codes::to_letters(KEY).0[..], b"\n", rest.as_bytes()].concat()))
    }
    fn code(count: i64) -> Vec<u8> {
        hotp(KEY, count as u64, 6).into_bytes()
    }

    #[test]
    fn a_code_is_good_once() {
        for list in ["", "\" DISALLOW_REUSE\n"] {
            let mut own = lines(&format!("{list}\" TOTP_AUTH\n12345678\n"));
            for (step, is_good) in [(100, true), (100, false), (101, true), (99, true), (99, false), (100, false), (98, false)] {
                assert_eq!(own.take(&code(step), &How { adjusts: false, ..HOW }, 3000).is_ok(), is_good, "{list} {step}");
            }
            assert!(own.take(b"12345678", &HOW, 3000).is_ok() && own.take(b"12345678", &HOW, 3000).is_err());
        }
        let mut own = lines("\" HOTP_COUNTER 5\n");
        assert!(own.take(&code(7), &HOW, 0).is_ok() && own.take(&code(7), &HOW, 0).is_err());
        assert_eq!(own.value("HOTP_COUNTER"), Some("9"));
    }

    #[test]
    fn a_wrong_clock_is_found_but_not_by_codes_that_were_used() {
        let mut own = lines("\" TOTP_AUTH\n");
        let tries = [100, 101, 102].map(|step| own.take(&code(step + 40), &HOW, step * 30).is_ok());
        assert_eq!((tries, own.value("TIME_SKEW")), ([false, false, true], Some("40")));
        // Whoever saw the codes of 140 to 142 has nothing from them an hour later.
        let tries = [200, 201, 202].map(|step| own.take(&code(step - 60), &HOW, step * 30).is_ok());
        assert_eq!((tries, own.value("TIME_SKEW")), ([false; 3], Some("40")));
    }

    #[test]
    fn attempts_are_limited() {
        let mut own = lines("\" RATE_LIMIT 2 30\n");
        let tries = [100, 110, 120, 200].map(|now| own.is_too_many(now));
        assert_eq!(tries, [Ok(false), Ok(false), Ok(true), Ok(false)]);
        assert_eq!(own.value("RATE_LIMIT"), Some("2 30 200"));
        assert!(lines("\" RATE_LIMIT 0 30\n").is_too_many(1).is_err());
    }

    #[test]
    fn a_host_has_grace() {
        let mut own = lines("");
        for at in 0..12 {
            own.give_grace(&format!("host{at}"), 100 + at);
        }
        assert!(!own.has_grace("host0", 60, 112) && own.has_grace("host11", 60, 112) && !own.has_grace("host11", 1, 112));
        assert!(!own.has_grace("host11", 60, 50), "a time that has not come");
    }

    #[test]
    fn a_damaged_file_lets_nobody_in() {
        let good = b"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\n\" RATE_LIMIT 3 30 100 110\n\" WINDOW_SIZE 17\n\" DISALLOW_REUSE 3 4\n\" TIME_SKEW 5\n\" RESETTING_TIME_SKEW 3+5 4+5\n\" TOTP_AUTH\n\" LAST0 host 5\n12345678\n";
        bu_damage::run("authenticator", 2_000, 1 << 22, &[good.to_vec()], |bytes| {
            let mut own = Lines(Secret(bytes.to_vec()));
            let _ = own.is_too_many(120);
            let _ = (own.has_grace("host", 5, 6), own.give_grace("host", 7));
            assert!(own.take(b"000000", &HOW, 150).is_err() || own.first() != b"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        });
    }
}
