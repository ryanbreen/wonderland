//! The search expression of the list mode.
use bu_iolog::Info;
use bu_regex::{Options, Regex};
use bu_time::{Timestamp, Zone};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

const TERMS: [&str; 11] = [
    "and", "command", "cwd", "fromdate", "group", "host", "or", "runas", "todate", "tty", "user",
];

enum Test {
    Command(Regex),
    Dir(Vec<u8>),
    From(i64),
    Group(Vec<u8>),
    Host(Vec<u8>),
    Target(Vec<u8>),
    To(i64),
    Tty(Vec<u8>),
    User(Vec<u8>),
    All(Search),
}
struct Term {
    or: bool,
    not: bool,
    test: Test,
}
/// Terms from the left to the right. `and` does not bind more than `or`, as in
/// the original.
pub struct Search(Vec<Term>);

/// What dates are measured against.
pub struct Clock {
    pub zone: Zone,
    pub now: Timestamp,
}
impl Clock {
    fn date(&self, text: &[u8]) -> Option<i64> {
        const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
        let text = std::str::from_utf8(text).ok()?.to_lowercase();
        let mut words = text.split_whitespace().peekable();
        let mut date = Vec::new();
        while let Some(word) = words.next() {
            let day = words.peek().is_some_and(|w| DAYS.iter().any(|day| w.starts_with(day)));
            match word {
                // An article would be a time zone, but the manual has it too.
                "a" | "an" => date.push("1"),
                // The day in the week after this one.
                "next" if day => date.extend(["this", words.next()?, "7 days"]),
                _ => date.push(word),
            }
        }
        let at = self.zone.parse(&date.join(" "), self.now).ok()?;
        Some(at.seconds())
    }
}

fn told(before: &str, word: &[u8], after: &str) -> Vec<u8> {
    [before.as_bytes(), word, after.as_bytes()].concat()
}

impl Search {
    pub fn parse(words: &[&OsStr], clock: &Clock) -> Result<Self, Vec<u8>> {
        let mut words = words.iter().map(|word| word.as_bytes());
        Self::group(&mut words, clock, false)
    }
    /// Up to the end, or to the `)` of a group.
    fn group<'a>(
        words: &mut dyn Iterator<Item = &'a [u8]>,
        clock: &Clock,
        inner: bool,
    ) -> Result<Self, Vec<u8>> {
        let mut terms = Vec::new();
        let (mut or, mut not) = (false, false);
        let mut closed = false;
        while let Some(word) = words.next() {
            let test = match word {
                b"(" => Test::All(Self::group(words, clock, true)?),
                b")" if inner => {
                    closed = true;
                    break;
                }
                b")" => return Err(b"unmatched ')' in expression".to_vec()),
                b"!" => {
                    not = !not;
                    continue;
                }
                _ => match term(word)? {
                    "and" => continue,
                    "or" => {
                        or = true;
                        continue;
                    }
                    name => {
                        let need = || format!("{name} requires an argument").into_bytes();
                        test(name, words.next().ok_or_else(need)?, clock)?
                    }
                },
            };
            terms.push(Term { or, not, test });
            (or, not) = (false, false);
        }
        if inner && !closed {
            return Err(b"unmatched '(' in expression".to_vec());
        }
        if or || not {
            let word = if not { "!" } else { "or" };
            return Err(format!("illegal trailing \"{word}\"").into_bytes());
        }
        Ok(Self(terms))
    }
    pub fn matches(&self, info: &Info) -> bool {
        self.0.iter().fold(true, |before, term| {
            let hit = term.test.matches(info) != term.not;
            if term.or {
                before || hit
            } else {
                before && hit
            }
        })
    }
}

/// The word that this one is the start of.
fn term(word: &[u8]) -> Result<&'static str, Vec<u8>> {
    let fits = |term: &&str| !word.is_empty() && term.as_bytes().starts_with(word);
    let mut terms = TERMS.into_iter().filter(fits);
    match (terms.next(), terms.next()) {
        (Some(term), None) => Ok(term),
        (None, _) => Err(told("unknown search term \"", word, "\"")),
        _ => Err(told("ambiguous expression \"", word, "\"")),
    }
}
fn test(name: &str, value: &[u8], clock: &Clock) -> Result<Test, Vec<u8>> {
    let date = || {
        let date = clock.date(value);
        date.ok_or_else(|| told("could not parse date \"", value, "\""))
    };
    let text = value.to_vec();
    Ok(match name {
        "command" => Test::Command(pattern(value)?),
        "cwd" => Test::Dir(text),
        "fromdate" => Test::From(date()?),
        "group" => Test::Group(text),
        "host" => Test::Host(text),
        "runas" => Test::Target(text),
        "todate" => Test::To(date()?),
        "tty" => Test::Tty(value.strip_prefix(b"/dev/").unwrap_or(value).to_vec()),
        _ => Test::User(text),
    })
}
fn pattern(text: &[u8]) -> Result<Regex, Vec<u8>> {
    let options = Options {
        extended: true,
        ..Options::default()
    };
    Regex::new_bytes(text, options).map_err(|e| {
        let why = format!("\": {}", e.regcomp(text));
        told("invalid regular expression \"", text, &why)
    })
}

impl Test {
    fn matches(&self, info: &Info) -> bool {
        let is = |known: &Option<Vec<u8>>, text: &Vec<u8>| known.as_ref() == Some(text);
        match self {
            // A pattern that takes too long to decide is no match.
            Self::Command(pattern) => pattern.is_match_bytes(&info.line()).unwrap_or(false),
            Self::Dir(dir) => is(&info.dir, dir),
            Self::From(date) => info.time.0 >= *date,
            Self::Group(group) => is(&info.group, group),
            Self::Host(host) => is(&info.host, host),
            Self::Target(user) => info.target == *user,
            Self::To(date) => info.time <= (*date, 0),
            Self::Tty(tty) => crate::terminal(info) == Some(tty),
            Self::User(user) => info.user == *user,
            Self::All(terms) => terms.matches(info),
        }
    }
}

#[test]
fn expressions() {
    let info = Info {
        user: b"al".to_vec(),
        target: b"root".to_vec(),
        command: b"/bin/ls".to_vec(),
        tty: Some(b"/dev/pts/1".to_vec()),
        time: (1_000_000_000, 5),
        ..Info::default()
    };
    let clock = Clock {
        zone: Zone::utc(),
        now: Timestamp::new(1_000_000_000, 0).unwrap(),
    };
    let search = |text: &str| {
        let words: Vec<_> = text.split('/').map(OsStr::new).collect();
        let words = if text.is_empty() { &[][..] } else { &words };
        let search = Search::parse(words, &clock);
        search.map(|s| s.matches(&info)).map_err(|e| String::from_utf8(e).unwrap())
    };
    for (text, hit) in [
        ("", true),
        ("user/al", true),
        ("u/bo", false),
        ("u/al/or/u/al/u/bo", false),
        ("u/bo/u/al/or/runas/root", true),
        ("!/(/u/bo/or/r/bo/)", true),
        ("!/!/u/al", true),
        ("(/)", true),
        ("and/u/al/and/and/co/bin.l", true),
        ("tty/pts", false),
        ("group/x", false),
        ("fromdate/now/!/todate/now", true),
        ("todate/tomorrow", true),
        ("fromdate/a fortnight ago/!/fromdate/tomorrow", true),
        ("fromdate/10:01 am Sep 17, 2009", false),
        // This Sunday is the day.
        ("fromdate/this Sunday/!/todate/Next Sunday/!/fromdate/next sun", false),
        ("todate/next Sunday/!/fromdate/next sun", true),
    ] {
        assert_eq!(search(text), Ok(hit), "{text}");
    }
    for (text, why) in [
        ("x", "unknown search term \"x\""),
        ("t/x", "ambiguous expression \"t\""),
        ("user", "user requires an argument"),
        ("(/u/al", "unmatched '(' in expression"),
        ("u/al/)", "unmatched ')' in expression"),
        ("u/al/or", "illegal trailing \"or\""),
        ("u/al/!", "illegal trailing \"!\""),
        ("f/bogus", "could not parse date \"bogus\""),
        ("com/l[s", "invalid regular expression \"l[s\": Unmatched [, [^, [:, [., or [="),
    ] {
        assert_eq!(search(text), Err(why.into()), "{text}");
    }
    let tty = Search::parse(&["tty", "/dev/pts/1"].map(OsStr::new), &clock);
    assert!(tty.unwrap().matches(&info));
}
