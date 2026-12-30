//! pam_pwquality(8): whether a new password is a good one, with the settings of
//! pwquality.conf(5). A word of the dictionary counts also with the changes that people make to
//! it. Those, the order of the checks, and the texts are the ones that Debian's shows.
use super::{account, drop_ins, new_password_with, rules, why, Call, Code, ERROR};
use crate::Secret;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

const CONF: &str = "/etc/security/pwquality.conf";
const DICTIONARY: &str = "/var/cache/cracklib/cracklib_dict";
/// The shortest word that is looked for in a password, and the shortest password there is.
const WORD: usize = 4;
const SHORTEST: i32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    difok: i32,
    minlen: i32,
    /// Digits, capital letters, small letters, and others: what each of them is worth at most, or,
    /// below 0, how many there have to be.
    credit: [i32; 4],
    minclass: i32,
    maxrepeat: i32,
    maxsequence: i32,
    maxclassrepeat: i32,
    gecoscheck: i32,
    dictcheck: i32,
    usercheck: i32,
    usersubstr: i32,
    enforcing: i32,
    retry: i32,
    badwords: String,
    dictpath: String,
    enforce_for_root: bool,
    local_users_only: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            difok: 1,
            minlen: 8,
            credit: [0; 4],
            minclass: 0,
            maxrepeat: 0,
            maxsequence: 0,
            maxclassrepeat: 0,
            gecoscheck: 0,
            dictcheck: 1,
            usercheck: 1,
            usersubstr: 0,
            enforcing: 1,
            retry: 1,
            badwords: String::new(),
            dictpath: String::new(),
            enforce_for_root: false,
            local_users_only: false,
        }
    }
}
impl Settings {
    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let key = key.to_ascii_lowercase();
        let number = match &key[..] {
            "difok" => &mut self.difok,
            "minlen" => &mut self.minlen,
            "dcredit" => &mut self.credit[0],
            "ucredit" => &mut self.credit[1],
            "lcredit" => &mut self.credit[2],
            "ocredit" => &mut self.credit[3],
            "minclass" => &mut self.minclass,
            "maxrepeat" => &mut self.maxrepeat,
            "maxsequence" => &mut self.maxsequence,
            "maxclassrepeat" => &mut self.maxclassrepeat,
            "gecoscheck" => &mut self.gecoscheck,
            "dictcheck" => &mut self.dictcheck,
            "usercheck" => &mut self.usercheck,
            "usersubstr" => &mut self.usersubstr,
            "enforcing" => &mut self.enforcing,
            "retry" => &mut self.retry,
            "badwords" => {
                self.badwords = value.to_owned();
                return Ok(());
            }
            "dictpath" => {
                self.dictpath = value.to_owned();
                return Ok(());
            }
            "enforce_for_root" => {
                self.enforce_for_root = true;
                return Ok(());
            }
            "local_users_only" => {
                self.local_users_only = true;
                return Ok(());
            }
            _ => return Err(format!("unknown setting {key}")),
        };
        *number = value.parse().map_err(|_| format!("{key} needs a number"))?;
        Ok(())
    }
    /// Read a file. What stands before a line that is wrong counts, and nothing after it.
    fn read(&mut self, path: &Path) -> Result<(), String> {
        let shown = |error: &str| format!("{}: {error}", path.display());
        let text = rules::bytes(path).map_err(|error| shown(&bu_diag::file_error(&error)))?.unwrap_or_default();
        for line in String::from_utf8_lossy(&text).lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let end = line.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(line.len());
            let (key, value) = line.split_at(end);
            let value = value.trim_start();
            self.set(key, value.strip_prefix('=').unwrap_or(value).trim_start()).map_err(|error| shown(&error))?;
        }
        Ok(())
    }
    /// The settings of the files, and after them those of the rule.
    fn of(call: &Call) -> Self {
        let mut own = Self::default();
        let tell = |what: String| call.log(ERROR, &format!("the rest of a file of settings does not count: {what}"));
        let files = drop_ins("/etc/security/pwquality.conf.d").unwrap_or_else(|error| {
            tell(why("/etc/security/pwquality.conf.d", &error));
            Vec::new()
        });
        for path in files.into_iter().chain([PathBuf::from(CONF)]) {
            if let Err(error) = own.read(&path) {
                tell(error);
                break;
            }
        }
        for arg in call.args {
            let arg = String::from_utf8_lossy(arg);
            let (key, value) = arg.split_once('=').unwrap_or((&arg, ""));
            if !matches!(key, "debug" | "authtok_type" | "use_authtok" | "use_first_pass" | "try_first_pass") {
                if let Err(error) = own.set(key, value) {
                    call.log(ERROR, &error);
                }
            }
        }
        own
    }

    /// What is wrong with a password. `name` and `gecos` are the user's.
    fn judge(&self, new: &[u8], old: Option<&[u8]>, name: &[u8], gecos: &[u8]) -> Result<(), String> {
        let wrong = |what: &str| Err(format!("The password {what}"));
        if new.is_empty() {
            return Err("No password supplied".into());
        }
        if old == Some(new) {
            return wrong("is the same as the old one");
        }
        let low = new.to_ascii_lowercase();
        let old = old.map(<[u8]>::to_ascii_lowercase).filter(|old| self.difok != 0 && !old.is_empty());
        if old.as_ref() == Some(&low) {
            return wrong("differs with case changes only");
        }
        // One that is twice as long is another one.
        if old.as_ref().is_some_and(|old| low.len() < 2 * old.len() && (distance(old, &low) as i64) < i64::from(self.difok)) {
            return wrong("is too similar to the old one");
        }
        let classes: Vec<_> = new.iter().map(|&c| class(c)).collect();
        let counts = [0, 1, 2, 3].map(|kind| classes.iter().filter(|c| **c == kind).count() as i32);
        // Not even Debian's holds signs against each other for a 1.
        if self.maxclassrepeat > 1 && longest(&classes, |a, b| a == b) > at_most(self.maxclassrepeat) {
            return wrong(&format!("contains more than {} characters of the same class consecutively", self.maxclassrepeat));
        }
        for ((credit, count), what) in
            self.credit.iter().zip(counts).zip(["digits", "uppercase letters", "lowercase letters", "non-alphanumeric characters"])
        {
            if count < credit.saturating_neg() {
                return wrong(&format!("contains less than {} {what}", credit.saturating_neg()));
            }
        }
        let worth: i32 = self.credit.iter().zip(counts).map(|(credit, count)| count.min(*credit).max(0)).sum();
        let shortest = self.minlen.max(SHORTEST).saturating_sub(worth);
        if (new.len() as i64) < i64::from(shortest) {
            return wrong(&format!("is shorter than {shortest} characters"));
        }
        if old.is_some_and(|old| holds(&old.repeat(2), &low)) {
            return wrong("is just rotated old one");
        }
        let present = counts.iter().filter(|count| **count > 0).count() as i32;
        let wanted = self.minclass.min(4);
        if present < wanted {
            return wrong(&format!("contains less than {wanted} character classes"));
        }
        if low.iter().eq(low.iter().rev()) {
            return wrong("is a palindrome");
        }
        if longest(new, |a, b| a == b) > at_most(self.maxrepeat) {
            return wrong(&format!("contains more than {} same characters consecutively", self.maxrepeat));
        }
        let up = longest(new, |a, b| a.checked_add(1) == Some(*b));
        if up.max(longest(new, |a, b| b.checked_add(1) == Some(*a))) > at_most(self.maxsequence) {
            return wrong(&format!("contains monotonic sequence longer than {} characters", self.maxsequence));
        }
        if self.usercheck != 0 {
            let name = name.to_ascii_lowercase();
            let part = usize::try_from(self.usersubstr).ok().filter(|part| (WORD..=name.len()).contains(part));
            let is_in = |word: &[u8]| word.len() >= WORD && has_word(&low, word);
            if is_in(&name) || part.is_some_and(|part| name.windows(part).any(is_in)) {
                return wrong("contains the user name in some form");
            }
        }
        let is_wide = |c: &u8| c.is_ascii_whitespace() || *c == b',';
        let has_any = |words: &[u8]| {
            let words = words.to_ascii_lowercase();
            let found = words.split(is_wide).any(|word| word.len() >= WORD && has_word(&low, word));
            found
        };
        if self.gecoscheck != 0 && has_any(gecos) {
            return wrong("contains words from the real name of the user in some form");
        }
        if has_any(self.badwords.as_bytes()) {
            return wrong("contains forbidden words in some form");
        }
        if self.dictcheck != 0 {
            let path = if self.dictpath.is_empty() { DICTIONARY } else { &self.dictpath };
            if let Err(why) = look_up(new, name, gecos, Path::new(path)) {
                return wrong(&format!("fails the dictionary check - {why}"));
            }
        }
        Ok(())
    }
}

fn class(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => 0,
        b'A'..=b'Z' => 1,
        b'a'..=b'z' => 2,
        _ => 3,
    }
}
fn at_most(setting: i32) -> usize {
    if setting > 0 { setting as usize } else { usize::MAX }
}
/// The length of the longest part in which each one goes with the next.
fn longest<T>(all: &[T], goes_with: impl Fn(&T, &T) -> bool) -> usize {
    let mut most = 0;
    let mut now = 0;
    for (at, one) in all.iter().enumerate() {
        now = if at > 0 && goes_with(&all[at - 1], one) { now + 1 } else { 1 };
        most = most.max(now);
    }
    most
}
fn holds(text: &[u8], part: &[u8]) -> bool {
    !part.is_empty() && text.windows(part.len()).any(|window| window == part)
}
/// Whether a word is in it, forwards or backwards.
fn has_word(text: &[u8], word: &[u8]) -> bool {
    let back: Vec<u8> = word.iter().rev().copied().collect();
    holds(text, word) || holds(text, &back)
}
/// How many signs have to go, come, or change to make one of the other. One that is the same as
/// the sign beside it comes and goes for nothing.
fn distance(from: &[u8], to: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=to.len()).collect();
    for (at, one) in from.iter().enumerate() {
        let mut before = row[0];
        row[0] = at + 1;
        for (place, other) in to.iter().enumerate() {
            let least = before.min(row[place + 1]).min(row[place]);
            before = row[place + 1];
            row[place + 1] = least + usize::from(one != other);
        }
    }
    row[to.len()]
}

const LETTERS_FOR: [[(u8, u8); 6]; 4] = {
    const fn table(one: u8, four: u8) -> [(u8, u8); 6] {
        [(b'0', b'o'), (b'1', one), (b'2', b'a'), (b'3', b'e'), (b'4', four), (b'5', b's')]
    }
    [table(b'i', b'a'), table(b'i', b'h'), table(b'l', b'a'), table(b'l', b'h')]
};
/// The words that a password may have been made of. Each has one change taken back.
fn origins(low: &[u8]) -> Vec<Vec<u8>> {
    let mut words = vec![low.to_vec()];
    for count in 1..=3 {
        if let (Some(end), Some(start)) = (low.get(count..), low.len().checked_sub(count).and_then(|left| low.get(..left))) {
            words.extend([end.to_vec(), start.to_vec()]);
        }
    }
    words.push(low.iter().copied().filter(u8::is_ascii_alphanumeric).collect());
    for table in LETTERS_FOR {
        let letter = |c: &u8| match c {
            b'$' => b's',
            c => table.iter().find(|(sign, _)| sign == c).map_or(*c, |(_, letter)| *letter),
        };
        words.push(low.iter().map(letter).collect());
    }
    words
}
/// So many words of the entry in passwd(5) count.
const OWN_WORDS: usize = 32;
/// What the look of a password, the entry of the user in passwd(5), and a dictionary have against it.
fn look_up(new: &[u8], name: &[u8], gecos: &[u8], dictionary: &Path) -> Result<(), &'static str> {
    if new.len() < 4 {
        return Err("it is WAY too short");
    }
    if new.len() < SHORTEST as usize {
        return Err("it is too short");
    }
    let mut signs = new.to_vec();
    signs.sort_unstable();
    signs.dedup();
    if signs.len() < 5 {
        return Err("it does not contain enough DIFFERENT characters");
    }
    let low = new.trim_ascii().to_ascii_lowercase();
    // A longer one may have more neighbors of the alphabet and of the digits in it.
    let steps = low.windows(2).filter(|two| two[0].abs_diff(two[1]) == 1).count();
    if steps * 100 > 300 + low.len() * 9 {
        return Err("it is too simplistic/systematic");
    }
    let (letters, digits) = (|c: &u8| c.is_ascii_alphabetic(), |c: &u8| c.is_ascii_digit());
    if low.len() == 9 && low[..2].iter().all(letters) && low[2..8].iter().all(digits) && letters(&low[8]) {
        return Err("it looks like a National Insurance number.");
    }
    let back: Vec<u8> = low.iter().rev().copied().collect();
    let (ahead, back) = (origins(&low), origins(&back));
    let is = |parts: &[&[u8]]| {
        let word = parts.concat().to_ascii_lowercase();
        !word.is_empty() && ahead.iter().chain(&back).any(|one| *one == word)
    };
    if is(&[name]) || is(&[name, name]) {
        return Err("it is based on your username");
    }
    let own: Vec<_> = gecos.split(|c| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).take(OWN_WORDS).collect();
    if own.iter().any(|word| is(&[word])) {
        return Err("it is based upon your password entry");
    }
    for (at, first) in own.iter().enumerate() {
        for second in &own[at + 1..] {
            if is(&[first, second]) {
                return Err("it is derived from your password entry");
            }
            if is(&[second, first]) {
                return Err("it's derived from your password entry");
            }
            if is(&[&first[..1], second]) {
                return Err("it is derivable from your password entry");
            }
        }
    }
    let mut found = [false; 2];
    let read = each_word(dictionary, |word| {
        found[0] |= ahead.iter().any(|one| one == word);
        found[1] |= back.iter().any(|one| one == word);
    });
    match (read, found) {
        (Err(_), _) => Err("error loading dictionary"),
        (_, [true, _]) => Err("it is based on a dictionary word"),
        (_, [_, true]) => Err("it is based on a (reversed) dictionary word"),
        _ => Ok(()),
    }
}

/// How many words cracklib's file has from one that is there in full to the next, and the mark of
/// the file beside it.
const BLOCK: u32 = 16;
const MARK: u32 = 0x7077_5631;
/// Go through the words of a dictionary: that of cracklib-packer(8), which is the files PATH.pwd
/// and PATH.pwi, or a file with a word on each line.
fn each_word(path: &Path, mut each: impl FnMut(&[u8])) -> io::Result<()> {
    if path.is_file() {
        let mut list = BufReader::new(File::open(path)?);
        let mut line = Vec::new();
        while list.read_until(b'\n', &mut line)? > 0 {
            each(&line.trim_ascii().to_ascii_lowercase());
            line.clear();
        }
        return Ok(());
    }
    let part = |end: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        File::open(name)
    };
    let mut head = [0; 12];
    part(".pwi")?.read_exact(&mut head)?;
    let [mark, _, block] = [0, 4, 8].map(|at| u32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
    if (mark, block) != (MARK, BLOCK) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    words(BufReader::new(part(".pwd")?), each)
}
/// The words of the file PATH.pwd. The first of a block is there in full. Each other one starts with the
/// number of signs that it has in common with the one before, and ends with a zero like the first.
fn words(mut file: impl BufRead, mut each: impl FnMut(&[u8])) -> io::Result<()> {
    let mut word = Vec::new();
    let mut rest = Vec::new();
    for at in 0u64.. {
        let mut common = 0;
        if at % u64::from(BLOCK) != 0 {
            let mut number = [0];
            if file.read(&mut number)? == 0 {
                break;
            }
            common = number[0].into();
        }
        rest.clear();
        if file.read_until(0, &mut rest)? == 0 {
            break;
        }
        rest.pop();
        // The last block is filled up with empty ones.
        word.truncate(common);
        word.extend_from_slice(&rest);
        if !word.is_empty() {
            each(&word);
        }
    }
    Ok(())
}

pub fn check(call: &mut Call) -> Code {
    if super::is_first_round(call) {
        return Code::Success;
    }
    let settings = Settings::of(call);
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let gecos = account(call, &name).map(|user| user.gecos).unwrap_or_default();
    // Like a password that nobody can check, a list of users that nobody can read excuses nobody.
    let is_checked = !settings.local_users_only
        || rules::bytes(Path::new("/etc/passwd"))
            .is_ok_and(|text| text.is_none_or(|text| text.split(|c| *c == b'\n').any(|line| line.split(|c| *c == b':').next() == Some(&name))));
    let is_strict = settings.enforcing != 0 && (call.pam.caller() != 0 || settings.enforce_for_root);
    let given = call.has("use_authtok") || call.has("use_first_pass");
    let kind = String::from_utf8_lossy(call.value("authtok_type=").unwrap_or_default()).into_owned();
    let mut judge = |call: &mut Call, new: &Secret| {
        let old = call.pam.old_token.as_ref().map(|old| &old.0[..]);
        let said = if is_checked { settings.judge(&new.0, old, &name, &gecos) } else { Ok(()) };
        let Err(why) = said else { return true };
        call.talk.tell(true, format!("BAD PASSWORD: {why}").as_bytes());
        !is_strict
    };
    if given || call.has("try_first_pass") && call.pam.token.is_some() {
        let Some(new) = call.pam.token.take() else {
            return Code::AuthtokErr;
        };
        if judge(call, &new) {
            call.pam.token = Some(new);
            return Code::Success;
        }
        return Code::AuthtokErr;
    }
    let tries = settings.retry.max(1);
    for _ in 0..tries {
        match new_password_with(call, &kind, &mut judge) {
            Ok(new) => {
                call.pam.token = Some(new);
                return Code::Success;
            }
            Err(Code::TryAgain) => (),
            Err(code) => return code,
        }
    }
    if tries > 1 { Code::MaxTries } else { Code::AuthtokErr }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_held_against_the_old_one_and_against_words() {
        let folder = std::env::temp_dir().join(format!("bu-pam-words-{}", std::process::id()));
        std::fs::write(&folder, "elephant\nTortoise\nfrog\n").unwrap();
        let settings = |more: &[(&str, &str)]| {
            let mut own = Settings { dictpath: folder.to_str().unwrap().into(), ..Settings::default() };
            more.iter().for_each(|(key, value)| own.set(key, value).unwrap());
            own
        };
        let own = settings(&[]);
        let say = |own: &Settings, new: &str| own.judge(new.as_bytes(), Some(b"Newer-word-9"), b"frederick", b"Ann Smith,,").err().unwrap_or_default();
        for (new, why) in [
            ("xq7zkm9w", ""),
            ("Newer-word-9", "same as"),
            ("newer-WORD-9", "case changes"),
            ("ewer-word-9N", "rotated"),
            ("Newerr-word-99", "similar"),
            ("Newer-word-9Newer-word-9", "rotated"),
            ("kkqKQkqqk7", ""),
            ("xq7zz7qx", "palindrome"),
            ("xq7zkm9", "shorter than 8"),
            ("xq7Frederick", "user name"),
            ("kcirederf77", "user name"),
            ("xq7smith9", ""),
            ("Elephant", "based on a dictionary word"),
            ("tnahpele7", "(reversed)"),
            ("3l3ph4nt", "dictionary word"),
            ("t0r701$3", ""),
            ("t0rt01$3", "dictionary word"),
            ("el-eph-ant", "dictionary word"),
            ("elephant12", "dictionary word"),
            ("elephant1234", ""),
            ("abcdefgh", "systematic"),
            ("xxyyxxyyx7", "DIFFERENT"),
        ] {
            let said = say(&own, new);
            assert!(said.contains(why) && why.is_empty() == said.is_empty(), "{new}: {said}");
        }
        let strict = settings(&[("minlen", "10"), ("dcredit", "1"), ("ucredit", "-1"), ("gecoscheck", "1"), ("badwords", "toad"), ("difok", "4"), ("dictcheck", "0")]);
        for (new, why) in [
            ("Xq7zkm9wj", ""),
            ("Xqzzkmbwj", "shorter than 10"),
            ("xq7zkm9wj", "less than 1 uppercase"),
            ("Xq7smith9zk", "real name"),
            ("Xq7toad9zk", "forbidden"),
            ("Newer-worx-8", "similar"),
        ] {
            let said = say(&strict, new);
            assert!(said.contains(why) && why.is_empty() == said.is_empty(), "{new}: {said}");
        }
        std::fs::remove_file(folder).unwrap();
        assert!(say(&own, "xq7zkm9w").contains("error loading"));
    }

    #[test]
    fn a_damaged_dictionary_ends() {
        let good = b"007bond\0\x0163dyjuy\0\x0170462\0\0elephant\0\x08s\0\0\0\0\0".to_vec();
        let all = |file: &[u8]| {
            let mut found = Vec::new();
            words(file, |word| found.push(String::from_utf8_lossy(word).into_owned())).unwrap();
            found
        };
        assert_eq!(all(&good), ["007bond", "063dyjuy", "070462", "elephant", "elephants"]);
        let mut seed = 5u32;
        for _ in 0..5000 {
            let mut file = good.repeat(3);
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let at = seed as usize / 256 % file.len();
                file[at] = (seed >> 16) as u8;
            }
            file.truncate(seed as usize / 65536 % (file.len() + 1));
            all(&file);
        }
    }
}
