//! The rules of time.conf(5) and group.conf(5): a service, a terminal, a user, and hours.
use super::*;
use crate::engine::ALERT;
use bu_sys::process;

/// The fields of the rules of a file. Blanks count nowhere but in the list of groups, a `#`
/// starts a comment, and a backslash at the end of a line joins it with the next.
fn rows(text: &[u8]) -> Vec<Vec<Vec<u8>>> {
    let mut rows = Vec::new();
    let mut whole = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let comment = line.iter().position(|&b| b == b'#');
        let line = line[..comment.unwrap_or(line.len())].trim_ascii_end();
        let joined = line.strip_suffix(b"\\");
        whole.extend_from_slice(joined.unwrap_or(line));
        if joined.is_none() {
            let row = std::mem::take(&mut whole);
            if !row.trim_ascii().is_empty() {
                rows.push(row.split(|&b| b == b';').map(<[u8]>::to_vec).collect());
            }
        }
    }
    if !whole.is_empty() {
        rows.push(whole.split(|&b| b == b';').map(<[u8]>::to_vec).collect());
    }
    rows
}

/// What a list of words with `!`, `&`, and `|` says, from left to right. Nothing if it is
/// not one, or a word has no answer.
fn logic(list: &[u8], one: &dyn Fn(&[u8]) -> Option<bool>) -> Option<bool> {
    let list: Vec<u8> = list.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut so_far: Option<bool> = None;
    let mut rest = &list[..];
    let mut op = b'|';
    loop {
        let end = rest.iter().position(|b| matches!(b, b'&' | b'|')).unwrap_or(rest.len());
        let word = &rest[..end];
        let (not, word) = match word.strip_prefix(b"!") {
            Some(word) => (true, word),
            None => (false, word),
        };
        if word.is_empty() {
            return None;
        }
        let own = one(word)? != not;
        so_far = Some(match so_far {
            None => own,
            Some(before) if op == b'&' => before && own,
            Some(before) => before || own,
        });
        if end == rest.len() {
            return so_far;
        }
        op = rest[end];
        rest = &rest[end + 1..];
    }
}

/// Whether a name is a word, in which one star stands for anything.
fn named(word: &[u8], name: &[u8]) -> bool {
    match word.iter().position(|&b| b == b'*') {
        None => word == name,
        Some(at) => {
            let (start, end) = (&word[..at], &word[at + 1..]);
            name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end)
        }
    }
}

/// Whether now is in a span such as `MoWe0800-1700`, or nothing if it is not a span.
fn span(word: &[u8], (day, minute): (usize, u32)) -> Option<bool> {
    let digits = word.iter().position(u8::is_ascii_digit)?;
    let (days, hours) = word.split_at(digits);
    if days.is_empty() || days.len() % 2 != 0 {
        return None;
    }
    let mut on = 0u8;
    for name in days.chunks(2) {
        on ^= match &name.to_ascii_lowercase()[..] {
            b"mo" => 0b1,
            b"tu" => 0b10,
            b"we" => 0b100,
            b"th" => 0b1000,
            b"fr" => 0b1_0000,
            b"sa" => 0b10_0000,
            b"su" => 0b100_0000,
            b"wk" => 0b1_1111,
            b"wd" => 0b110_0000,
            b"al" => 0b111_1111,
            _ => return None,
        };
    }
    let time = |text: &[u8]| {
        let number: u32 = std::str::from_utf8(text).ok().filter(|_| text.len() == 4 && text.iter().all(u8::is_ascii_digit))?.parse().ok()?;
        (number / 100 * 60 + number % 100 <= 24 * 60 && number % 100 < 60).then_some(number / 100 * 60 + number % 100)
    };
    let dash = hours.iter().position(|&b| b == b'-')?;
    let (start, end) = (time(&hours[..dash])?, time(&hours[dash + 1..])?);
    let on = |day: usize| on & 1 << day != 0;
    Some(if start < end {
        on(day) && (start..end).contains(&minute)
    } else {
        // It ends on the day after.
        on(day) && minute >= start || on((day + 6) % 7) && minute < end
    })
}

/// Whether the first three fields of a rule are about this session. What nobody can judge is
/// `unsure`.
fn about(call: &Call, file: &str, name: &[u8], row: &[Vec<u8>], groups: bool, unsure: bool) -> bool {
    let service = call.pam.service().as_bytes();
    let terminal = terminal(call);
    let is = |list: &[u8], own: &[u8]| logic(list, &|word| Some(named(word, own))).unwrap_or_else(|| {
        call.log(ERROR, &format!("the list {} is wrong", list.escape_ascii()));
        false
    });
    let users = row[2].trim_ascii();
    let user = || match users.first() {
        Some(b'@') => {
            let rule = format!("{file}: {}", row.join(&b';').escape_ascii());
            in_netgroup(call, &rule, &users[1..], None, Some(name)).unwrap_or(unsure)
        }
        Some(b'%') if groups => named_member(call, name, &users[1..]).unwrap_or(unsure),
        _ => is(users, name),
    };
    is(&row[0], service) && is(&row[1], terminal) && user()
}

/// No at an hour at which a rule for the user does not hold.
pub fn time(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let file = String::from_utf8_lossy(call.value("conffile=").unwrap_or(b"/etc/security/time.conf")).into_owned();
    let text = match text(&file) {
        Ok(Some(text)) => text,
        Ok(None) => {
            call.log(ERROR, &why(&file, &io::ErrorKind::NotFound.into()));
            return Code::Success;
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            return Code::PermDenied;
        }
    };
    let now = clock();
    for row in rows(&text) {
        if row.len() != 4 {
            call.log(ERROR, &format!("{file}: a rule has {} fields, and not 4", row.len()));
            continue;
        }
        if about(call, &file, &name, &row, false, true) && logic(&row[3], &|word| span(word, now)) != Some(true) {
            return Code::PermDenied;
        }
    }
    Code::Success
}

/// More groups for the session, which start with the credentials.
pub fn groups(call: &mut Call) -> Code {
    if call.phase != Phase::Establish {
        return Code::Success;
    }
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let file = "/etc/security/group.conf";
    let text = match text(file) {
        Ok(text) => text.unwrap_or_default(),
        Err(error) => {
            call.log(ERROR, &why(file, &error));
            return Code::PermDenied;
        }
    };
    let now = clock();
    let mut more = Vec::new();
    for row in rows(&text) {
        if row.len() != 5 {
            call.log(ERROR, &format!("{file}: a rule has {} fields, and not 5", row.len()));
            continue;
        }
        if about(call, file, &name, &row, true, false) && logic(&row[3], &|word| span(word, now)) == Some(true) {
            for group in row[4].split(|b| b.is_ascii_whitespace() || *b == b',').filter(|group| !group.is_empty()) {
                match database::group(group) {
                    Some(group) => more.push(group.gid),
                    None => call.log(ERROR, &format!("{file}: there is no group {}", group.escape_ascii())),
                }
            }
        }
    }
    if more.is_empty() {
        return Code::Success;
    }
    let mut all = bu_sys::accounts::session::groups();
    for gid in more {
        if !all.contains(&gid) {
            all.push(gid);
        }
    }
    match process::setgroups(&all) {
        Ok(()) => Code::Success,
        Err(error) => {
            call.log(ALERT, &format!("cannot set the groups of {}: {}", name.escape_ascii(), bu_diag::file_error(&error)));
            Code::CredErr
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_and_days() {
        let monday_noon = (0, 12 * 60);
        for (text, expected) in [
            ("Al0000-2400", Some(true)), ("Mo1200-1201", Some(true)), ("Mo1100-1200", Some(false)), ("MoMo0000-2400", Some(false)),
            ("AlMo0000-2400", Some(false)), ("Wk0900-1700", Some(true)), ("Wd0000-2400", Some(false)), ("Su2200-1300", Some(true)),
            ("Mo1300-1100", Some(false)), ("Mo1100-1000", Some(true)), ("Al", None), ("Al25", None), ("0000-2400", None),
            ("Al9900-9999", None), ("A0000-2400", None), ("Xx0000-2400", None), ("Al0000-24000", None),
        ] {
            assert_eq!(span(text.as_bytes(), monday_noon), expected, "{text}");
        }
    }

    #[test]
    fn a_list_that_is_wrong_says_nothing() {
        let is = |list: &str| logic(list.as_bytes(), &|word| Some(named(word, b"tty1")));
        assert_eq!(is("tty* & !ttyp*"), Some(true));
        assert_eq!(is("pts*|tty1"), Some(true));
        assert_eq!(is("!tty*"), Some(false));
        for wrong in ["", "!", "a||b", "a&", "&a", "a|"] {
            assert_eq!(is(wrong), None, "{wrong}");
        }
    }
}
