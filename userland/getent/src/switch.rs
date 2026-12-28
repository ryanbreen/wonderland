//! nsswitch.conf(5): the sources of each database in their order, and what follows an answer.
use std::{io, path::Path};

/// Where the entries of a database come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Files,
    /// The files too, with lines that start with a plus or a minus.
    Compat,
    Dns,
    /// The directory service of macOS.
    Directory,
    /// One that this program has nothing of.
    Other,
}
/// What a source says about a key.
#[derive(Debug)]
pub enum Answer<T> {
    Found(T),
    /// It does not have it.
    Absent,
    /// It cannot tell. That is UNAVAIL here, and in Debian 13 also where a name server has no
    /// answer, refuses, or fails: there [TRYAGAIN=return] goes on, and [UNAVAIL=return] ends.
    Away,
}
impl<T> Answer<T> {
    /// What becomes of an entry, or why that failed.
    pub fn map<U>(self, change: impl FnOnce(T) -> io::Result<U>) -> io::Result<Answer<U>> {
        Ok(match self {
            Self::Found(found) => Answer::Found(change(found)?),
            Self::Absent => Answer::Absent,
            Self::Away => Answer::Away,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Return,
    Continue,
    Merge,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub source: Source,
    /// Whether the system's own getent has to ask it.
    pub is_foreign: bool,
    /// What to do on SUCCESS, NOTFOUND, UNAVAIL, and TRYAGAIN.
    actions: [Action; 4],
}
const STATUSES: [&str; 4] = ["SUCCESS", "NOTFOUND", "UNAVAIL", "TRYAGAIN"];
/// The databases of the file. A line for another one is not read.
const NAMES: [&str; 18] = [
    "aliases",
    "ethers",
    "group",
    "group_compat",
    "gshadow",
    "gshadow_compat",
    "hosts",
    "initgroups",
    "netgroup",
    "networks",
    "passwd",
    "passwd_compat",
    "protocols",
    "publickey",
    "rpc",
    "services",
    "shadow",
    "shadow_compat",
];
impl Rule {
    fn new(source: Source) -> Self {
        use Action::{Continue, Return};
        Self {
            source,
            is_foreign: false,
            actions: [Return, Continue, Continue, Continue],
        }
    }
    /// Whether an answer that has nothing is the last word.
    fn ends<T>(&self, answer: &Answer<T>) -> bool {
        let status = match answer {
            Answer::Found(_) => 0,
            Answer::Absent => 1,
            Answer::Away => 2,
        };
        self.actions[status] == Action::Return
    }
}

fn source(db: &str, name: &str) -> Source {
    match name {
        "files" => Source::Files,
        "compat" if ["passwd", "group", "shadow", "initgroups"].contains(&db) => Source::Compat,
        // nsswitch.conf(5) of FreeBSD, which has `services: compat`. Only NIS adds to the file.
        "compat" if cfg!(target_os = "freebsd") => Source::Files,
        "dns" if db == "hosts" => Source::Dns,
        _ => Source::Other,
    }
}
/// Whether a source that is none of ours can have anything for a database on this system.
fn has_entries(db: &str, name: &str) -> bool {
    match name {
        // The files that makedb(1) makes, where Debian and the C library itself have them.
        "db" => ["/var/lib/misc", "/var/db"].iter().any(|own| Path::new(own).join(db.to_owned() + ".db").exists()),
        #[cfg(target_os = "linux")]
        name => bu_sys::accounts::sources::is_set_up(name),
        #[cfg(not(target_os = "linux"))]
        _ => false,
    }
}
/// The actions between two brackets, or None if they make no sense.
fn actions(text: &str, rule: &mut Rule) -> Option<()> {
    let text = text.replace('=', " = ").replace('!', " ! ");
    let mut words = text.split_ascii_whitespace().peekable();
    words.peek()?;
    while let Some(word) = words.next() {
        let (not, word) = match word {
            "!" => (true, words.next()?),
            word => (false, word),
        };
        let status = STATUSES.iter().position(|name| name.eq_ignore_ascii_case(word))?;
        words.next().filter(|word| *word == "=")?;
        let action = match &words.next()?.to_ascii_lowercase()[..] {
            "return" => Action::Return,
            "continue" => Action::Continue,
            "merge" => Action::Merge,
            _ => return None,
        };
        for (at, own) in rule.actions.iter_mut().enumerate() {
            if (at == status) != not {
                *own = action;
            }
        }
    }
    Some(())
}
/// The sources that a line has for a database, or None if it makes no sense.
pub fn rules(db: &str, text: &[u8]) -> Option<Vec<Rule>> {
    let text = String::from_utf8_lossy(text);
    let mut rest = text.trim_ascii();
    let mut rules: Vec<Rule> = Vec::new();
    while !rest.is_empty() {
        if let Some(inside) = rest.strip_prefix('[') {
            let (inside, after) = inside.split_once(']')?;
            actions(inside, rules.last_mut()?)?;
            rest = after.trim_ascii_start();
            continue;
        }
        let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '[');
        let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
        let source = source(db, name);
        rules.push(Rule { is_foreign: source == Source::Other && has_entries(db, name), ..Rule::new(source) });
        rest = after.trim_ascii_start();
    }
    Some(rules)
}
/// The sources of a database here. A line that makes no sense leaves every database without
/// one, as in the original.
pub fn of(etc: &Path, db: &str) -> Vec<Rule> {
    let config = std::fs::read(etc.join("nsswitch.conf")).ok();
    let mut found = None;
    let mut instead = None;
    for line in config.iter().flat_map(|data| data.split(|&b| b == b'\n')) {
        let line = line.trim_ascii_start();
        let Some(colon) = line.iter().position(|&b| b == b':').filter(|_| line[0] != b'#') else {
            continue;
        };
        let name = std::str::from_utf8(line[..colon].trim_ascii_end()).unwrap_or_default();
        if !NAMES.contains(&name) {
            continue;
        }
        let Some(rules) = rules(name, &line[colon + 1..]) else {
            return Vec::new();
        };
        // The last line of a database counts.
        if name == db {
            found = Some(rules);
        } else if (db, name) == ("initgroups", "group") {
            instead = Some(rules);
        }
    }
    let group = matches!(db, "passwd" | "group" | "initgroups");
    found.or(instead).unwrap_or_else(|| {
        let sources = match db {
            "hosts" => &[Source::Files, Source::Dns][..],
            _ if group && cfg!(target_os = "macos") => &[Source::Directory],
            _ => &[Source::Files],
        };
        sources.iter().copied().map(Rule::new).collect()
    })
}

/// Ask each source in its turn until one has the last word. `merge` adds what a later one has
/// to what is there, and without it an entry that is to be merged is not found.
pub fn ask<T>(
    rules: &[Rule],
    merge: Option<fn(&mut T, T)>,
    mut look: impl FnMut(Source) -> Answer<T>,
) -> Option<T> {
    let mut last = None;
    let mut merging = false;
    for rule in rules {
        let answer = match rule.source {
            Source::Other => Answer::Away,
            source => look(source),
        };
        let ends = rule.ends(&answer);
        match answer {
            Answer::Found(more) => {
                match (&mut last, merge) {
                    (Some(own), Some(merge)) if merging => merge(own, more),
                    _ => last = Some(more),
                }
                merging = rule.actions[0] == Action::Merge;
                if merging && merge.is_none() {
                    return None;
                }
            }
            // One that is not there changes nothing about what was found before.
            _ if merging || rule.source == Source::Other => (),
            _ => last = None,
        }
        if ends {
            break;
        }
    }
    last
}
/// The sources for a question that all of them answer.
pub fn all(rules: &[Rule]) -> impl Iterator<Item = Source> + '_ {
    let goes_on = |rule: &&Rule| rule.source != Source::Other || !rule.ends(&Answer::<()>::Away);
    rules.iter().take_while(goes_on).map(|rule| rule.source)
}
/// The sources to list, for a database without a key.
pub fn listed(rules: &[Rule]) -> Vec<Source> {
    let mut sources = Vec::new();
    for rule in rules {
        // As in the original, one that goes on after a success has nothing to show.
        if rule.actions[0] == Action::Continue {
            continue;
        }
        sources.push(rule.source);
        let end = match rule.source {
            Source::Other => Answer::<()>::Away,
            _ => Answer::Absent,
        };
        if rule.ends(&end) {
            break;
        }
    }
    sources
}
#[test]
fn what_follows_an_answer() {
    // The answers of Debian 13 for `getent hosts`, with a name that the first source has, or not.
    for (line, first, expected) in [
        ("files dns", true, Some("files")),
        ("files dns", false, Some("dns")),
        ("files", false, None),
        ("files [NOTFOUND=return] dns", false, None),
        ("files[!success = Return]dns", false, None),
        ("files [SUCCESS=continue] dns", true, Some("dns")),
        ("files [SUCCESS=merge] dns", true, None),
        ("files [!UNAVAIL=return SUCCESS=continue] dns", true, Some("dns")),
        ("nosuch [UNAVAIL=return] files", true, None),
        ("nosuch files", true, Some("files")),
        ("files [SUCCESS=continue] nosuch", true, Some("files")),
        ("", true, None),
    ] {
        let rules = rules("hosts", line.as_bytes()).unwrap();
        let found = ask(&rules, None, |source| match source {
            Source::Dns => Answer::Found("dns"),
            _ if first => Answer::Found("files"),
            _ => Answer::Absent,
        });
        assert_eq!(found, expected, "{line} {first}");
    }
    for line in ["[NOTFOUND=return] files", "files [NOTFOUND", "files []", "files [a=return]"] {
        assert_eq!(rules("hosts", line.as_bytes()), None, "{line}");
    }
}
