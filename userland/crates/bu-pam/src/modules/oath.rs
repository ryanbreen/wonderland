//! pam_oath(8): a code by a file of the administrator that has a line for each user, with the
//! secret in it. A line is `TYPE USER PIN KEY [COUNT [LAST CODE [ITS TIME]]]`.
use super::*;
use crate::codes::hotp;
use crate::engine::{INFO, NOTICE, WARNING};

/// The most codes that a rule can look ahead.
const FAR: u64 = 10_000;

/// The seconds of a step for a type, or nothing for one that counts. A type can end with the number
/// of digits, but what the user types says it anyway.
fn steps(kind: &[u8]) -> Option<Option<u64>> {
    let digits = [b"/6", b"/7", b"/8"].iter().find_map(|end| kind.strip_suffix(&end[..]));
    match digits.unwrap_or(kind) {
        b"HOTP" if digits.is_none() => Some(None),
        b"HOTP/E" => Some(None),
        b"HOTP/T30" => Some(Some(30)),
        b"HOTP/T60" => Some(Some(60)),
        _ => None,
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
fn entry<'a>(line: &'a [u8], user: &[u8]) -> Option<Vec<&'a [u8]>> {
    let words = words(line);
    (words.len() >= 4 && words[1] == user && steps(words[0]).is_some()).then_some(words)
}
/// Whether a word has the form of a time, such as 2026-12-31T23:59:59L.
fn is_time(word: &[u8]) -> bool {
    let form = b"0000-00-00T00:00:00L";
    word.len() == form.len() && word.iter().zip(form).all(|(byte, form)| if *form == b'0' { byte.is_ascii_digit() } else { byte == form })
}
fn has(text: &[u8], user: &[u8]) -> bool {
    text.split(|&byte| byte == b'\n').any(|line| entry(line, user).is_some())
}

/// The new text of the file if a line of the user has this code. An error says why not.
fn take(text: &[u8], user: &[u8], pin: Option<&[u8]>, code: &[u8], window: u64, now: i64, date: &str) -> Result<Secret, String> {
    let mut why = "the code is wrong".to_owned();
    let mut at = 0;
    for line in text.split_inclusive(|&byte| byte == b'\n') {
        let place = at..at + line.len();
        at = place.end;
        let Some(words) = entry(line, user) else {
            continue;
        };
        // A plus stands for a password that another module looks at.
        let is_pin = match (words[2], pin.unwrap_or_default()) {
            (b"+", _) => true,
            (b"-", pin) => pin.is_empty(),
            (own, pin) => bu_mac::same(own, pin),
        };
        if !is_pin {
            continue;
        }
        if words.get(6).is_some_and(|word| !is_time(word)) {
            return Err("the time of the last code is damaged".into());
        }
        let key = bytes_of(words[3]).ok_or("the key is not hexadecimal")?;
        let count = words.get(4).map_or(Some(0), |word| std::str::from_utf8(word).ok()?.parse::<u64>().ok());
        let last = words.get(5).copied();
        let is = |count: u64, code: &[u8]| bu_mac::same(hotp(&key.0, count, code.len()).as_bytes(), code);
        let (found, count) = match steps(words[0]).flatten() {
            None => {
                let count = count.filter(|count| *count < u64::MAX - FAR - 1).ok_or("the count is damaged")?;
                // The count is that of the last code, if there was one.
                let first = count + u64::from(last.is_some());
                let found = (first..=count + window).find(|&count| is(count, code));
                (found, found.unwrap_or(count))
            }
            Some(size) => {
                let step = now.max(0) as u64 / size;
                let range = step.saturating_sub(window)..=step + window;
                // The last code is no good any more, and neither is one before it.
                let used = last.filter(|last| (6..=8).contains(&last.len()));
                let used = used.and_then(|last| range.clone().rev().find(|&step| is(step, last)));
                let found = range.clone().rev().find(|&step| is(step, code));
                if found.is_some() && found <= used {
                    why = "the code was used before, or one after it".into();
                    continue;
                }
                // Nothing reads this. Debian 13's counts how far the codes were from the clock.
                (found, count.unwrap_or(0).saturating_add(found.map_or(0, |found| found.abs_diff(step))))
            }
        };
        if found.is_none() {
            continue;
        }
        let count = count.to_string();
        let mut new = [words[0], words[1], words[2], words[3], count.as_bytes(), code, date.as_bytes()].join(&b'\t');
        new.push(b'\n');
        let new = Secret(new);
        return Ok(Secret([&text[..place.start], &new.0, &text[place.end..]].concat()));
    }
    Err(why)
}

/// Where the file is, and with whose rights it is read, if they are the user's.
fn place(call: &Call, name: &[u8]) -> Result<(PathBuf, Option<User>), Code> {
    let Some(path) = call.value("usersfile=") else {
        call.log(ERROR, "the rule has no usersfile=");
        return Err(Code::AuthErr);
    };
    let mut path = String::from_utf8_lossy(path).into_owned();
    let mut user = None;
    if path.contains("${USER}") {
        // The name is from whoever wants in, and must not lead to another folder.
        let word = std::str::from_utf8(name).ok().filter(|name| !name.contains(['/', '$']) && !matches!(*name, "" | "." | ".."));
        path = path.replace("${USER}", word.ok_or(Code::UserUnknown)?);
    }
    if path.contains("${HOME}") {
        let found = account(call, name).ok_or(Code::UserUnknown)?;
        path = path.replace("${HOME}", &String::from_utf8_lossy(&found.home));
        user = Some(found);
    }
    if !path.starts_with('/') {
        call.log(ERROR, "usersfile= is not a whole path");
        return Err(Code::AuthErr);
    }
    Ok((path.into(), user))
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
    let (path, owner) = match place(call, &name) {
        Ok(place) => place,
        Err(code) => return code,
    };
    let file = path.display().to_string();
    let hold = || {
        secrets::hold(&path, |about| match about.mode() & 0o007 {
            0 => Ok(()),
            _ => Err("others than the owner and the group can use it, so its secrets are none: chmod o= helps".into()),
        })
    };
    // The file is not held while somebody types.
    let find = || Ok(hold()?.map(|held| has(&held.text.0, &name)));
    let found = match &owner {
        Some(user) => as_user(user, find),
        None => find(),
    };
    let is_there = match found {
        Ok(Some(true)) => true,
        Ok(Some(false)) => {
            call.log(INFO, &format!("{file} has no line for {shown}"));
            return Code::UserUnknown;
        }
        Ok(None) => {
            call.log(ERROR, &why(&file, &io::ErrorKind::NotFound.into()));
            false
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            false
        }
    };
    let digits = call.number("digits=").filter(|digits| (6..=8).contains(digits)).map(|digits| digits as usize);
    let window = call.value("window=").map_or(5, |_| call.number("window=").unwrap_or(0)).min(FAR);
    let is_first = call.has("use_first_pass");
    let typed = call.pam.token.as_ref().filter(|_| is_first || call.has("try_first_pass"));
    let given = match typed.map(|typed| Secret(typed.0.clone())) {
        Some(typed) => typed,
        None if is_first => return Code::AuthErr,
        None => {
            let prompt = [b"One-time password (OATH) for `", &name[..], b"': "].concat();
            match call.talk.ask(true, &prompt) {
                Ok(given) => given,
                Err(_) => return Code::ConvErr,
            }
        }
    };
    // With digits= a password can stand before the code.
    let parts = match digits {
        Some(digits) => given.0.len().checked_sub(digits).map(|at| (Some(&given.0[..at]), &given.0[at..])),
        None => Some((None, &given.0[..])),
    };
    if let Some((Some(pin), _)) = parts.filter(|(pin, _)| pin.is_some_and(|pin| !pin.is_empty())) {
        call.pam.token = Some(Secret(pin.to_vec()));
    }
    let parts = parts.filter(|(_, code)| (6..=8).contains(&code.len()) && code.iter().all(u8::is_ascii_digit));
    let Some((pin, code)) = parts.filter(|_| is_there) else {
        call.log(NOTICE, &format!("no code of {shown} is accepted"));
        return Code::AuthErr;
    };
    let now = bu_utmp::now();
    let zone = bu_time::Zone::load(None).unwrap_or_else(|_| bu_time::Zone::utc());
    let date = bu_utmp::date(&zone, now, "%Y-%m-%dT%H:%M:%SL");
    let work = || {
        let held = hold()?.ok_or(io::ErrorKind::NotFound)?;
        Ok(match take(&held.text.0, &name, pin, code, window, now, &date) {
            Err(why) => Err(why),
            Ok(text) => Ok(secrets::replace(&path, &text.0, 0o600, (held.about.uid(), held.about.gid()))?),
        })
    };
    let taken = match &owner {
        Some(user) => as_user(user, work),
        None => work(),
    };
    match taken {
        Ok(Ok(())) => {}
        Ok(Err(why)) => {
            call.log(NOTICE, &format!("no code of {shown} is accepted: {why}"));
            return Code::AuthErr;
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            return Code::AuthErr;
        }
    }
    call.pam.keep(SHOWN, Shown(name));
    Code::Success
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "3132333435363738393031323334353637383930";
    fn code(count: u64) -> Vec<u8> {
        hotp(b"12345678901234567890", count, 6).into_bytes()
    }

    #[test]
    fn a_code_is_good_once() {
        for (kind, now) in [("HOTP", 0), ("HOTP/T30", 60), ("HOTP/T60/6", 120)] {
            let mut text = Secret(format!("# ours\nHOTP bob - 00\n{kind} ann - {KEY}\nlast").into_bytes());
            for (count, is_good) in [(1, true), (1, false), (0, false), (3, true), (2, false), (3, false), (4, true)] {
                let taken = take(&text.0, b"ann", None, &code(count), 5, now, "2026-12-31T23:59:59L");
                assert_eq!(taken.is_ok(), is_good, "{kind} {count}");
                text = taken.unwrap_or(text);
            }
            let text = String::from_utf8(text.0.clone()).unwrap();
            assert!(text.starts_with("# ours\nHOTP bob - 00\n") && text.ends_with("L\nlast"), "{text}");
        }
    }

    #[test]
    fn a_damaged_file_lets_nobody_in() {
        let good = [format!("HOTP ann pw {KEY} 5 254676 2026-01-01T00:00:00L\n# more\nHOTP/T30 ann + {KEY}\n").into_bytes()];
        bu_damage::run("oath", 20_000, 1 << 22, &good, |text| {
            let _ = has(text, b"ann");
            let _ = take(text, b"ann", Some(b"pw"), b"000000", 100, i64::MAX, "then");
        });
    }
}
