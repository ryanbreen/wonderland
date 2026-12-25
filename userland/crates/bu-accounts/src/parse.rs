//! Strict, borrowed records: a bad line is unusable, its neighbours still parse.

/// The longest login name, LOGIN_NAME_MAX of Linux without its NUL.
const NAME_MAX: usize = 255;

/// A name that a new account may get, as useradd(8) describes them: letters,
/// digits, periods, underscores, and hyphens, with a dollar sign at most at the
/// end. It does not start with a hyphen, and it is not a number, `.`, or `..`.
pub fn valid_name(name: &[u8]) -> bool {
    let word = name.strip_suffix(b"$").unwrap_or(name);
    !word.is_empty()
        && name.len() <= NAME_MAX
        && !word.starts_with(b"-")
        && !matches!(word, b"." | b"..")
        && !name.iter().all(u8::is_ascii_digit)
        && word
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
}

/// A name that a record may have. Other tools can write names that a new
/// account does not get here, and their accounts stay usable. A name still
/// cannot leave the directory of a path that ends in it.
pub fn known_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && !name.starts_with(b"-")
        && !name.starts_with(b"+")
        && !matches!(name, b"." | b"..")
        && !name
            .iter()
            .any(|b| b.is_ascii_control() || b":,/".contains(b))
}

/// Whether the second field of passwd(5) is a password, or a lock of one, that comes
/// before that of shadow(5).
pub fn own_password(field: &[u8]) -> bool {
    !matches!(field, b"x" | b"*" | b"!" | b"")
}

pub fn id(text: &[u8]) -> Option<u32> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.iter()
        .try_fold(0u32, |n, b| {
            n.checked_mul(10)?.checked_add((b - b'0') as u32)
        })
        .filter(|n| *n != u32::MAX)
}

pub fn fields<const N: usize>(line: &[u8]) -> Option<[&[u8]; N]> {
    core::str::from_utf8(line).ok()?;
    byte_fields(line)
}

fn byte_fields<const N: usize>(line: &[u8]) -> Option<[&[u8]; N]> {
    if line.iter().any(|b| b.is_ascii_control()) {
        return None;
    }
    let mut out = [&[][..]; N];
    let mut parts = line.split(|b| *b == b':');
    for slot in &mut out {
        *slot = parts.next()?;
    }
    if parts.next().is_some() {
        None
    } else {
        Some(out)
    }
}

pub fn absolute(path: &[u8]) -> bool {
    path.starts_with(b"/")
        && !path.is_empty()
        && (path == b"/"
            || path
                .split(|b| *b == b'/')
                .skip(1)
                .all(|p| !p.is_empty() && p != b"." && p != b".."))
}

/// The home directory and the shell may be empty. An `Account` then has `/` and
/// `/bin/sh`, which passwd(5) gives for the shell.
#[derive(Debug)]
pub struct Passwd<'a> {
    pub fields: [&'a [u8]; 7],
    pub uid: u32,
    pub gid: u32,
}
impl<'a> Passwd<'a> {
    /// A record of a system with shadow(5), whose password field is x.
    pub fn parse(line: &'a [u8]) -> Option<Self> {
        Self::public(line).filter(|row| row.fields[1] == b"x")
    }
    /// The same with any password field, for a caller who needs no password.
    pub fn public(line: &'a [u8]) -> Option<Self> {
        // The name, placeholder, and IDs are ASCII. Only GECOS is opaque.
        let f = byte_fields::<7>(line)?;
        core::str::from_utf8(f[5]).ok()?;
        core::str::from_utf8(f[6]).ok()?;
        let path = |f: &[u8]| f.is_empty() || absolute(f);
        if !known_name(f[0]) || !path(f[5]) || !path(f[6]) {
            return None;
        }
        Some(Self {
            uid: id(f[2])?,
            gid: id(f[3])?,
            fields: f,
        })
    }
}

#[derive(Debug)]
pub struct Group<'a> {
    pub fields: [&'a [u8]; 4],
    pub gid: u32,
}
impl<'a> Group<'a> {
    /// The password field is not looked at: it is x only where there is a gshadow(5),
    /// and its value does not change who is a member.
    pub fn parse(line: &'a [u8]) -> Option<Self> {
        let f = fields::<4>(line)?;
        if !known_name(f[0])
            || (!f[3].is_empty() && !f[3].split(|b| *b == b',').all(known_name))
        {
            return None;
        }
        Some(Self {
            gid: id(f[2])?,
            fields: f,
        })
    }
}

#[derive(Debug)]
pub struct Shadow<'a> {
    pub fields: [&'a [u8]; 9],
    pub last_change: Option<u32>,
    pub minimum: Option<u32>,
    pub maximum: Option<u32>,
    pub inactive: Option<u32>,
    pub expire: Option<u32>,
}
fn days(text: &[u8]) -> Option<Option<u32>> {
    if text.is_empty() {
        Some(None)
    } else {
        id(text).map(Some)
    }
}
impl<'a> Shadow<'a> {
    /// The password field can hold any method's hash, or text that no password
    /// matches (shadow(5)). The verifier decides what it can check, and it
    /// refuses an empty field and every other hash.
    pub fn parse(line: &'a [u8]) -> Option<Self> {
        let f = byte_fields::<9>(line)?;
        if !known_name(f[0]) {
            return None;
        }
        days(f[5])?;
        // Reserved, and a number where another tool filled it.
        days(f[8])?;
        Some(Self {
            last_change: days(f[2])?,
            minimum: days(f[3])?,
            maximum: days(f[4])?,
            inactive: days(f[6])?,
            expire: days(f[7])?,
            fields: f,
        })
    }
    pub fn expired(&self, today: u32) -> bool {
        self.expire.is_some_and(|day| day <= today)
    }
    /// Where the password stands in its aging limits, as shadow(5) defines
    /// them. A last change on day 0 asks for a new password at once.
    pub fn password_age(&self, today: u32) -> PasswordAge {
        let Some(last) = self.last_change else {
            return PasswordAge::Current;
        };
        if last == 0 {
            return PasswordAge::ChangeRequired;
        }
        let Some(end) = self.maximum.map(|max| last.saturating_add(max)) else {
            return PasswordAge::Current;
        };
        if today < end {
            return PasswordAge::Current;
        }
        match self.inactive {
            Some(grace) if today >= end.saturating_add(grace) => PasswordAge::Inactive,
            _ => PasswordAge::ChangeRequired,
        }
    }
    /// What a login says of the age of the password: that it has to be changed, or
    /// that it soon will.
    pub fn notice(&self, today: u32) -> Option<String> {
        let required = |why| format!("You are required to change your password immediately ({why}).");
        match self.password_age(today) {
            PasswordAge::Inactive => None,
            PasswordAge::ChangeRequired if self.last_change == Some(0) => Some(required("administrator enforced")),
            PasswordAge::ChangeRequired => Some(required("password expired")),
            PasswordAge::Current => {
                let left = self.last_change?.saturating_add(self.maximum?) - today;
                let days = if left == 1 { "day" } else { "days" };
                (left <= id(self.fields[5])?).then(|| format!("Warning: your password will expire in {left} {days}."))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordAge {
    Current,
    /// Accepted once more, to set a new password.
    ChangeRequired,
    /// The grace period after the maximum age has passed as well.
    Inactive,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_records_disable_only_the_bad_line() {
        let records = b"ok:x:1000:1000::/home/ok:/bin/bsh\n-ad:x:1001:1001::/home/bad:/bin/bsh\nno:x:4294967296:0::/:/bin/sh\nyes:x:1002:1002::/:/bin/sh";
        let names: std::vec::Vec<_> = records
            .split(|b| *b == b'\n')
            .filter_map(Passwd::parse)
            .map(|p| p.fields[0])
            .collect();
        assert_eq!(names, [b"ok".as_slice(), b"yes"]);
        assert!(Group::parse(b"group:x:2100:ok,yes").is_some());
        assert!(Group::parse(b"group:x:2100:ok,,yes").is_none());
        assert!(Passwd::parse(b"bad:x:10:10::/home/../root:/bin/sh").is_none());
        assert!(Passwd::parse(b"bad:x:10:10::/home/bad:/bin/sh\r").is_none());
    }
    #[test]
    fn password_aging_separates_a_required_change_from_a_lapsed_password() {
        let age = |line: &[u8], today| Shadow::parse(line).unwrap().password_age(today);
        assert_eq!(age(b"a:!:0:0:99999:7:::", 20), PasswordAge::ChangeRequired);
        assert_eq!(age(b"a:!:10:0:5:7:::", 14), PasswordAge::Current);
        assert_eq!(age(b"a:!:10:0:5:7:::", 15), PasswordAge::ChangeRequired);
        assert_eq!(age(b"a:!:10:0:5:7:2::", 16), PasswordAge::ChangeRequired);
        assert_eq!(age(b"a:!:10:0:5:7:2::", 17), PasswordAge::Inactive);
        let notice = |today| Shadow::parse(b"a:!:10:0:5:2:2::").unwrap().notice(today);
        assert_eq!(notice(12), None);
        assert_eq!(notice(14).unwrap(), "Warning: your password will expire in 1 day.");
        assert!(notice(15).unwrap().contains("(password expired)"));
        assert_eq!(age(b"a:!::0:5:7:2::", 999), PasswordAge::Current);
    }
    #[test]
    fn shadow_expiration_and_password_locks_are_independent() {
        let locked = Shadow::parse(b"ok:!:10:0:99999:7::20:").unwrap();
        assert!(!locked.expired(19));
        assert!(locked.expired(20));
        assert!(Shadow::parse(b"ok::10:0:99999:7:::").is_some());
        assert!(Shadow::parse(b"ok:!:10:0:x:7:::").is_none());
    }
    #[test]
    fn a_password_field_can_hold_anything() {
        for field in [&b"$6$salt$hash"[..], b"$y$j9T$salt$hash", b"*LK*", b"!", b""] {
            let line = [b"ok:", field, b":10:0:99999:7:::"].concat();
            assert_eq!(Shadow::parse(&line).unwrap().fields[1], field);
        }
    }
    #[test]
    fn new_names_and_names_on_record() {
        let long = [b'a'; 256];
        for name in [
            &b"ann"[..],
            b"John.Smith",
            b"_a",
            b".a",
            b"1a",
            b"0x1",
            b"a-b$",
            &long[1..],
        ] {
            assert!(valid_name(name) && known_name(name), "{name:?}");
        }
        for name in [&b"a@b"[..], b"a b", b"11", b"a$b", b"\xc3\xa9"] {
            assert!(!valid_name(name) && known_name(name), "{name:?}");
        }
        for name in [
            &b""[..],
            b".",
            b"..",
            b"-a",
            b"a/b",
            b"a:b",
            b"a,b",
            b"a\nb",
            &long,
        ] {
            assert!(!valid_name(name) && !known_name(name), "{name:?}");
        }
        assert!(!valid_name(b"$"));
    }
}
